//! The leak check of a DOCX build (#114), and the names of its bookmarks.

use std::collections::{HashMap, HashSet};

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{Location, Name, SourceRef};
use folio_core::db::{Build, Db};
use folio_core::diag::Diagnostic;
use folio_core::eval::{Element, Node, Value};
use folio_core::model::document;
use folio_core::pipeline::selected_root;
use folio_core::span_map::{source_ref, span};
use folio_syntax::{DiagSpan, Span};

use super::LEAK_UNSEARCHED;
use super::deck::shown_drawing;
use super::fields::contents;
use super::found::Found;
use super::hidden::Hidden;
use super::office::{exported_boxes, formula_text, furniture_words, lone_quantity, shown_pieces};
use super::search::{GAP, normalise, search_in};

/// Calls `f` on every drawing a Word document's blocks write as shapes:
/// in its paragraphs and the cells of its tables that Word writes (not
/// those a merge continues). A drawing in a text box is written as its
/// picture, Word nesting no text box in another.
pub(super) fn docx_drawings(
    blocks: &[folio_ooxml::docx::Block],
    f: &mut dyn FnMut(&folio_ooxml::shapes::Drawing),
) {
    use folio_ooxml::docx::{Block, Inline, RowMerge, drawing::Floated};
    for block in blocks {
        match block {
            Block::Paragraph(paragraph) => {
                for inline in &paragraph.content {
                    match inline {
                        Inline::Drawing(drawing) => f(&drawing.drawing),
                        // A backdrop behind the text (SPEC §5.3).
                        Inline::Anchored(anchored) => {
                            if let Floated::Drawing(drawing) = &anchored.content {
                                f(&drawing.drawing);
                            }
                        }
                        _ => {}
                    }
                }
            }
            Block::Table(table) => {
                for row in &table.rows {
                    for cell in row.cells.iter().filter(|c| c.merge != RowMerge::Continue) {
                        docx_drawings(&cell.content, f);
                    }
                }
            }
        }
    }
}

/// The leak check of a DOCX build (#114): the provenance of every run,
/// field result and picture the writer logs and of the boxes it draws as
/// pictures, the names of the file's bookmarks, and the text of the
/// written file, read from the OOXML text model with runs joined
/// ([`folio_ooxml::extract::extract_text`]) wherever the package holds it.
pub(super) fn docx_leaks(db: &dyn Db, build: Build<'_>) -> Option<EcoVec<Diagnostic>> {
    let hidden = Hidden::of(db, build)?;
    if hidden.is_empty() {
        return Some(EcoVec::new());
    }
    let variant = build.variant(db).clone();
    let mut found = Found::of(variant.as_ref().map(|v| v.as_str()), "Word document");
    let made = crate::pipeline::docx_made(db, build).as_ref()?;
    let collected = folio_core::text::collect_text(db, build).as_ref()?;
    let pieces = docx_pieces(collected);
    let allow: Vec<String> = build
        .project(db)
        .manifest(db)
        .leaks
        .allow
        .iter()
        .map(|phrase| normalise(&phrase.v))
        .collect();
    found.files = Some((db, build.project(db)));
    let written = crate::pipeline::docx_written(db, build)
        .as_ref()
        .map(|(bytes, log)| (&bytes[..], log));
    let labels = || hidden_labels(db, build, &hidden);
    let searched = check_docx(&hidden, made, &pieces, written, &allow, &labels, &mut found);
    let why = match searched {
        None => Some("not searched for leaked text, as it could not be written or read"),
        Some(0) => None,
        Some(_) => Some("not all searched for leaked text, as parts of it could not be read"),
    };
    if let Some(why) = why {
        let at = folio_core::pipeline::step_styled(db, build)
            .map_or(DiagSpan::from(Span::detached()), |s| s.root.span.into());
        found.diagnostics.push(
            Diagnostic::warning(
                at,
                eco_format!("the Word document of {} was {why}", found.variant),
            )
            .with_code(LEAK_UNSEARCHED),
        );
    }
    Some(found.diagnostics)
}

/// What the text stage collects that no writer writes: the content a
/// space of `hidden` or `space` measures (`TextSpace::measure`),
/// whose height layout needs but whose text no output holds (#1012,
/// #1034). The leak check and the fonts of Office files both leave it
/// out.
#[derive(Debug, Default)]
pub(crate) struct Measured {
    /// The paragraphs of the measured blocks, as indices into
    /// [`Collected::paragraphs`](folio_core::text::Collected::paragraphs), with those of the footnotes anchored in
    /// them and the marks of their parts continued on a next page.
    pub paragraphs: HashSet<usize>,
    /// The footnotes anchored in measured paragraphs, as indices into
    /// [`Collected::notes`](folio_core::text::Collected::notes).
    pub notes: HashSet<usize>,
}

impl Measured {
    /// What `collected` holds only for measuring.
    pub(crate) fn of(collected: &folio_core::text::Collected) -> Self {
        let mut out = Self::default();
        for space in &collected.spaces {
            if let Some(block) = &space.measure {
                out.block(block, collected);
            }
        }
        out
    }

    fn block(
        &mut self,
        block: &folio_core::text::TextBlock,
        collected: &folio_core::text::Collected,
    ) {
        for child in &block.children {
            match child {
                folio_core::text::TextFlow::Block(child) => self.block(child, collected),
                folio_core::text::TextFlow::Paragraph(index) => {
                    self.paragraphs.insert(*index);
                    let paragraph = collected.paragraphs.get(*index);
                    // The text of the box of a missing image, in no block.
                    let boxes = paragraph.into_iter().flat_map(|p| &p.objects);
                    let boxes = boxes.filter_map(|o| Some(o.placeholder.as_ref()?.paragraph));
                    self.paragraphs.extend(boxes);
                    let anchors = paragraph.map(|p| &p.notes);
                    for anchor in anchors.into_iter().flatten() {
                        if self.notes.insert(anchor.note)
                            && let Some(note) = collected.notes.get(anchor.note)
                        {
                            self.block(note, collected);
                            // And the mark of its part continued on the
                            // next page, which carries its instance.
                            if let Some(Some(mark)) = collected.continued.get(anchor.note) {
                                self.paragraphs.insert(*mark);
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The text the DOCX writer is given, piece by piece: each paragraph of
/// the text stage but those of the content a space of `hidden` or
/// `space` only measures, and of the footnotes anchored in it
/// (#1012), cut where its sources change, each piece with its node
/// and the innermost instance it is in, a paragraph ending with an empty
/// piece; an inline formula, in its place, as the writer writes it, a
/// quantity alone its text (D-969-1), any other the text of its Office
/// Math runs (SPEC §8.3), or its reading where it is too large for them;
/// and each display formula of a block the writer writes, as the text of
/// its Office Math runs, a paragraph of its own. A display too large for
/// Office Math is a picture, checked as a box ([`exported_boxes`]).
pub(super) fn docx_pieces(collected: &folio_core::text::Collected) -> Vec<crate::pptx::Piece> {
    use crate::pptx::Piece;
    // The content a space of `hidden` or `space` measures, which
    // the writer does not write (#1012).
    let Measured {
        paragraphs: measured,
        notes: measured_notes,
    } = Measured::of(collected);
    // The blocks the writer writes: of the document and of the notes it
    // writes, but not those whose space `hidden` or `space` keeps
    // without their content.
    let kept: HashSet<(Location, Option<&Name>)> = collected
        .spaces
        .iter()
        .map(|s| (s.location, s.part.as_ref()))
        .collect();
    let mut written: HashSet<Location> = HashSet::new();
    fn walk<'a>(
        block: &'a folio_core::text::TextBlock,
        kept: &HashSet<(Location, Option<&'a Name>)>,
        out: &mut HashSet<Location>,
    ) {
        if kept.contains(&(block.location, block.part.as_ref())) {
            return;
        }
        if block.part.is_none() {
            out.insert(block.location);
        }
        for child in &block.children {
            if let folio_core::text::TextFlow::Block(child) = child {
                walk(child, kept, out);
            }
        }
    }
    let notes = collected
        .notes
        .iter()
        .enumerate()
        .filter(|(i, _)| !measured_notes.contains(i))
        .map(|(_, note)| note);
    for root in std::iter::once(&collected.root).chain(notes) {
        walk(root, &kept, &mut written);
    }
    let mut pieces = Vec::new();
    let end = || Piece {
        source: Span::detached(),
        location: Location::DETACHED,
        within: 0..0,
        exact: false,
        text: EcoString::new(),
    };
    for (index, paragraph) in collected.paragraphs.iter().enumerate() {
        if measured.contains(&index) {
            continue;
        }
        let text = paragraph.paragraph.text.as_str();
        let mut cuts: Vec<usize> = vec![0, text.len()];
        for source in &paragraph.sources {
            cuts.extend([source.range.start, source.range.end]);
        }
        cuts.extend(paragraph.objects.iter().flat_map(|o| {
            let width = text
                .get(o.at..)
                .and_then(|t| t.chars().next())
                .map_or(0, char::len_utf8);
            [o.at, o.at + width]
        }));
        cuts.retain(|&at| at <= text.len() && text.is_char_boundary(at));
        cuts.sort_unstable();
        cuts.dedup();
        // The formulas whose text is placed, as a formula's chunks are
        // objects of their own.
        let mut placed: Vec<usize> = Vec::new();
        for cut in cuts.windows(2) {
            let (from, to) = (cut[0], cut[1]);
            for object in paragraph
                .objects
                .iter()
                .filter(|o| o.at >= from && o.at < to)
            {
                let Some(chunk) = object.math else {
                    continue;
                };
                if placed.contains(&chunk.formula) {
                    continue;
                }
                placed.push(chunk.formula);
                let Some(math) = collected.maths.get(chunk.formula) else {
                    continue;
                };
                let text: String = match lone_quantity(&math.formula) {
                    Some(quantity) => quantity
                        .plain_pieces(&math.settings.number)
                        .unwrap_or_default()
                        .iter()
                        .map(|p| p.text.as_str())
                        .collect(),
                    None => formula_text(math, false),
                };
                pieces.push(Piece {
                    source: math.span,
                    location: math.location,
                    within: 0..usize::MAX,
                    exact: false,
                    text: text.into(),
                });
            }
            let piece: String = text[from..to]
                .chars()
                .filter(|c| *c != folio_text::OBJECT)
                .collect();
            if piece.is_empty() {
                continue;
            }
            let source = paragraph
                .sources
                .iter()
                .find(|s| s.range.start <= from && from < s.range.end);
            let location = source
                .map(|s| s.location)
                .filter(|l| *l != Location::DETACHED)
                .unwrap_or(paragraph.location);
            pieces.push(match source {
                Some(source) => {
                    let exact = source.within.len() == source.range.len();
                    let within = match exact {
                        true => {
                            let at = source.within.start + (from - source.range.start);
                            at..at + (to - from)
                        }
                        false => source.within.clone(),
                    };
                    Piece {
                        source: source.span,
                        location,
                        within,
                        exact,
                        text: piece.into(),
                    }
                }
                // Text that names no node, which is not counted as shown.
                None => Piece {
                    source: Span::detached(),
                    location,
                    within: 0..usize::MAX,
                    exact: false,
                    text: piece.into(),
                },
            });
        }
        pieces.push(end());
    }
    // The display formulas, as their paragraphs: of the blocks written.
    for math in &collected.maths {
        if math.display
            && written.contains(&math.location)
            && folio_ooxml::omml::fits(&math.formula)
        {
            pieces.push(Piece {
                source: math.span,
                location: math.location,
                within: 0..usize::MAX,
                exact: false,
                text: formula_text(math, true).into(),
            });
            pieces.push(end());
        }
    }
    pieces
}

/// Checks a Word document and the file written from it (`written`, its
/// bytes and the writer's provenance log, `None` where it could not be
/// written) for what `hidden` holds; `allow` as for [`search`](super::search::search), and
/// `labels` the labels of the instances the variant does not show or
/// replaces, by [`bookmark_key`], with where each is ([`hidden_labels`]),
/// read only where the file has bookmarks or links to them. How many of
/// the file's text parts could not be read, or `None` where its text was
/// not searched at all.
pub(super) fn check_docx(
    hidden: &Hidden,
    made: &crate::docx::Made,
    pieces: &[crate::pptx::Piece],
    written: Option<(&[u8], &folio_ooxml::provenance::ProvenanceLog)>,
    allow: &[String],
    labels: &dyn Fn() -> HashMap<String, Span>,
    found: &mut Found<'_>,
) -> Option<usize> {
    let instance = |location: Location| -> Option<Span> {
        (location != Location::DETACHED && hidden.locations.contains(&location))
            .then(|| span(location.source))
    };
    let node = |source: SourceRef| -> Option<Span> {
        (!source.is_detached() && hidden.sources.contains(&source)).then(|| span(source))
    };
    // What each run, field result and picture names: its paragraph's or
    // its own node and the innermost instance it is in. The ids the file
    // holds, where it was written, else every id the document made.
    let named = |id: folio_ooxml::provenance::ProvenanceId| made.provenance.get(id.0 as usize);
    let check = |(at, location): &(Span, Location), found: &mut Found<'_>| {
        if let Some(leak) = instance(*location).or_else(|| node(source_ref(*at))) {
            found.provenance(
                leak,
                "the text, a field, a picture or a shape of the document",
            );
        }
    };
    match written {
        Some((_, log)) => {
            for entry in log.entries() {
                if let Some(named) = named(entry.provenance) {
                    check(named, found);
                }
            }
        }
        None => {
            for named in &made.provenance {
                check(named, found);
            }
        }
    }
    shown_pieces(
        hidden,
        pieces,
        &instance,
        &node,
        "the text of the document",
        found,
    );
    // The alternate descriptions of pictures of what the variant shows.
    let shown_id = |id: folio_ooxml::provenance::ProvenanceId| {
        named(id).is_some_and(|(at, location)| {
            let source = source_ref(*at);
            instance(*location).is_none()
                && !hidden.common.contains(&source)
                && hidden.shown_sources.contains(&source)
        })
    };
    if let Some((_, log)) = written {
        for entry in log.entries() {
            if let folio_ooxml::provenance::Emitted::Picture { alt } = &entry.emitted
                && shown_id(entry.provenance)
            {
                found.drawn.push_str(alt);
                found.drawn.push(GAP);
            }
        }
    }
    // Drawings written as shapes (SPEC §9.4): their labels' text, of what
    // the variant shows.
    let notes = made.docx.footnotes.iter().map(|note| &note.blocks[..]);
    for blocks in std::iter::once(&made.docx.body[..]).chain(notes) {
        docx_drawings(blocks, &mut |drawing| {
            shown_drawing(drawing, &shown_id, false, found)
        });
    }
    // And the words a stylesheet's `content` gives the headers and
    // footers, which are no content: the variant shows them, as it does
    // the words of a template (SPEC §6.4). Their fields' results, page
    // numbers and running marks, are not counted.
    let unhidden = |id: folio_ooxml::provenance::ProvenanceId| {
        named(id).is_some_and(|(at, location)| {
            instance(*location).is_none()
                && node(source_ref(*at)).is_none()
                && !hidden.common.contains(&source_ref(*at))
        })
    };
    for section in &made.docx.sections {
        for furniture in [&section.headers, &section.footers] {
            let paragraphs = furniture
                .default
                .iter()
                .chain(&furniture.first)
                .chain(&furniture.even);
            for paragraph in paragraphs {
                furniture_words(paragraph, &unhidden, found);
            }
        }
    }
    // The boxes drawn as pictures, as a PDF's pages are checked.
    exported_boxes(hidden, &made.exported, &instance, &node, found);
    let extracted = written.and_then(|(bytes, _)| folio_ooxml::extract::extract_text(bytes))?;
    // The headers and footers of the Word template the document is
    // written on (`docx-template`): the school's words, which the variant
    // shows as it shows a stylesheet's.
    for (page, part) in extracted.pages.iter().zip(&extracted.page_parts) {
        if part.starts_with("word/templateHeader") || part.starts_with("word/templateFooter") {
            found.drawn.push_str(page);
            found.drawn.push(GAP);
        }
    }
    // A bookmark named for a label the variant does not show, or of
    // content it replaces, which the name may tell, and a link or field
    // that names one (D-606-1): by name, as the writer names it and Word
    // may write it ([`bookmark_name`], [`bookmark_key`]). A Word
    // template's own bookmarks are the school's, not the document's.
    let template = |part: &str| {
        part.starts_with("word/templateHeader") || part.starts_with("word/templateFooter")
    };
    if !extracted.bookmarks.is_empty() || !extracted.links.is_empty() {
        let labels = labels();
        let named = |part: &str, name: &str| {
            (!template(part))
                .then(|| labels.get(&bookmark_key(name)).copied())
                .flatten()
        };
        for (part, name) in &extracted.bookmarks {
            if let Some(at) = named(part, name) {
                found.provenance(at, "the name of a bookmark");
            }
        }
        for (part, name) in &extracted.links {
            if let Some(at) = named(part, name) {
                found.provenance(at, "the destination of a link or field");
            }
        }
    }
    search_in(hidden, &extracted.pages, &extracted.strings, allow, found);
    Some(extracted.unread)
}

/// The longest bookmark name Word keeps.
pub(crate) const MAX_BOOKMARK_NAME: usize = 40;

/// A label as a bookmark's name (SPEC §6.4): letters, digits and
/// underscores, each other character an underscore, at most 40, starting
/// with an underscore where the label does not start with a letter, which
/// a Word bookmark's name must. The DOCX writer names its bookmarks so,
/// and the leak check compares the names of a file's bookmarks with those
/// of the labels the variant does not show so ([`bookmark_key`], #1039).
pub(crate) fn bookmark_name(label: &str) -> String {
    let mut name: String = label
        .chars()
        .map(|c| match c.is_alphanumeric() {
            true => c,
            false => '_',
        })
        .collect();
    if !name.starts_with(char::is_alphabetic) {
        name.insert(0, '_');
    }
    name.chars().take(MAX_BOOKMARK_NAME).collect()
}

/// What a bookmark's name, as a file has it or as [`bookmark_name`] makes
/// it, is compared by: as Word may write it, of letters, digits and
/// underscores, each other character an underscore, at most 40, without
/// regard to case. A name [`bookmark_name`] made is kept as it is but for
/// its case; one a file has that someone wrote otherwise is read as Word
/// would keep it.
pub(super) fn bookmark_key(name: &str) -> String {
    name.chars()
        .take(MAX_BOOKMARK_NAME)
        .map(|c| match c.is_alphanumeric() {
            true => c,
            false => '_',
        })
        .flat_map(char::to_lowercase)
        .collect()
}

/// The labels of the instances a build's variant does not show or
/// replaces, and of everything inside them, an equation's lines included,
/// by the [`bookmark_key`] of their [`bookmark_name`], each with the
/// span of its element, the first in the order of the trees: from the
/// variant's own document tree and the other variants' selected trees, as
/// [`Hidden::of`] reads them, less the names of those its own selected
/// tree shows: a label is unique in a variant, not across them.
pub(super) fn hidden_labels(
    db: &dyn Db,
    build: Build<'_>,
    hidden: &Hidden,
) -> HashMap<String, Span> {
    /// The names of an element's own label and of its formula's lines.
    fn names(element: &Element) -> Vec<&EcoString> {
        let mut names: Vec<&EcoString> = element.label.iter().collect();
        if let Some(Value::Math(formula)) = element.field("tree") {
            names.extend(
                formula
                    .lines()
                    .iter()
                    .filter_map(|line| line.label.as_ref().map(|l| &l.name)),
            );
        }
        names
    }
    /// Calls `f` on each element of a tree with whether it is inside an
    /// instance the variant does not show or replaces, in document order.
    fn walk(element: &Element, hidden: &Hidden, inside: bool, f: &mut dyn FnMut(&Element, bool)) {
        let inside = inside
            || hidden.locations.contains(&element.location)
            || hidden.replaced.contains(&element.location);
        f(element, inside);
        for content in contents(element) {
            for node in content.nodes() {
                match node {
                    Node::Element(child) => walk(child, hidden, inside, f),
                    Node::Slot(slot) => {
                        for node in slot.body.nodes() {
                            if let Node::Element(child) = node {
                                walk(child, hidden, inside, f);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    let mut out: HashMap<String, Span> = HashMap::new();
    let mut hide = |element: &Element, inside: bool| {
        if inside {
            for name in names(element) {
                out.entry(bookmark_key(&bookmark_name(name)))
                    .or_insert(element.span);
            }
        }
    };
    let build = build.base(db);
    let project = build.project(db);
    let version = build.version(db).clone();
    if let Some(doc) = document(db, project, build.variant(db).clone(), version.clone()).as_ref() {
        walk(&doc.root, hidden, false, &mut hide);
    }
    for other in &project.manifest(db).variants {
        let name = &other.name.v;
        if Some(name) == build.variant(db).as_ref() {
            continue;
        }
        let target = other
            .targets
            .iter()
            .map(|t| t.v)
            .find(|&t| t == build.target(db))
            .or_else(|| other.targets.first().map(|t| t.v))
            .unwrap_or(build.target(db));
        let theirs = Build::versioned(db, project, target, Some(name.clone()), version.clone());
        if let Some(root) = selected_root(db, theirs) {
            walk(root, hidden, false, &mut hide);
        }
    }
    // The labels the variant shows, of instances it neither leaves out
    // nor replaces.
    if let Some(root) = selected_root(db, build) {
        walk(root, hidden, false, &mut |element, inside| {
            if !inside {
                for name in names(element) {
                    out.remove(&bookmark_key(&bookmark_name(name)));
                }
            }
        });
    }
    out
}
