//! The leak check (SPEC §6.4): content that a variant does not show never
//! reaches its outputs.
//!
//! The check has two lines:
//!
//! - **Provenance.** Every item the PDF writer is given names where it came
//!   from: each box and image the element instance it is a box of, each
//!   glyph its text node and the innermost instance it is in, each node of
//!   the structure (and so each bookmark and alternate description) its
//!   instance, each destination and link its own, and the metadata the
//!   nodes it was read from ([`folio_pdf::Info::provenance`]). An item that
//!   names an instance or a text node the variant does not show is a leak
//!   (`leak`).
//! - **Text.** The written file is read back as a reader sees it
//!   ([`folio_pdf::extract_text`]: page text through the fonts' `ToUnicode`
//!   maps, and every text string and the XMP metadata), and searched for
//!   the text of what the variant does not show: any six words in a row of
//!   it, or any 30 letters and digits, compared without case, spaces or
//!   punctuation (`leak-text`). A sequence that the variant also shows, as
//!   when an answer repeats the question's words, is not a leak, and
//!   neither is one within a phrase of the project's allowlist (`[leaks]
//!   allow`), a match of letters taken as the whole words it holds
//!   (D-549-1).
//!
//! What a variant does not show is what Select leaves out of its document
//! tree or replaces ([`folio_core::variants::select`]), the speaker notes
//! of a handout (`presentation: handout`) even where a stylesheet shows
//! them (D-1014-4), and what the project's other variants show that it
//! does not, such as an answer written in `#if variant == "markscheme"
//! [..]`: the instances and text nodes of their selected trees, of the
//! same version, that its own selected tree lacks. Instances are told
//! apart by location, which is the same in every variant (D-339-1), so of
//! two instances made from one span, one hidden and one shown, only the
//! hidden one counts.
//!
//! PDF, PPTX and DOCX are checked. In PPTX, every run, picture and shape names
//! its source node and instance (the deck's provenance), the boxes drawn as
//! pictures are checked as a PDF's pages are, and the text searched is the
//! written file's, from the OOXML text model with runs joined
//! ([`folio_ooxml::extract::extract_text`]). DOCX is checked as PPTX is
//! (#114): every run, field result and picture the writer logs names its
//! source node and instance, the text it shows is the text stage's
//! paragraphs piece by piece, the boxes drawn as pictures are checked as
//! pages, and the written file's text is searched wherever the package
//! holds it (runs Word hides, comments, alternate descriptions, field
//! instructions and results, bookmarks, document properties, headers,
//! footers, notes, text boxes and SVG pictures); a bookmark named for a
//! label the variant does not show is a leak by its name (D-606-1). A live
//! build is checked for what a live presentation sends its clients (#138,
//! `live::sent`): the boxes of every step's display list, of its
//! animations' frames and of its pages painted for dynamic elements, by
//! provenance as a PDF's pages are, and the text a client receives,
//! from each glyph run as the wire format carries it and the text sent as
//! text (titles, speaker notes, the accessible mirror's).

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{ElementKind, FragmentItem, Location, Name, SourceRef, Target};
use folio_core::db::{Build, Db, Project};
use folio_core::diag::Diagnostic;
use folio_core::eval::{Content, Element, Node, Value};
use folio_core::fonts::fonts;
use folio_core::lint::{ContentFinder, holds_style_values};
use folio_core::model::document;
use folio_core::pipeline::selected_root;
use folio_core::resolve::replaces;
use folio_core::span_map::{source_ref, span, text_range};
use folio_core::style::{NodeName, PropId, Properties, Styled, StyledNode};
use folio_pdf::{Document, Extracted, Provenance, Tag};
use folio_syntax::{DiagSpan, Source, Span, SubRange, SyntaxKind};

use crate::pipeline::{FontTable, emit, pdf_input};

/// The code of a leak that provenance finds.
pub const LEAK: &str = "leak";

/// The code of hidden text found in an output.
pub const LEAK_TEXT: &str = "leak-text";

/// The code of an output's text that was not searched for leaks, or not
/// all of it: a warning for a file that could not be written, or an Office
/// file parts of which could not be read, and an error for a PDF that was
/// written and could not be read back whole (#1841).
pub const LEAK_UNSEARCHED: &str = "leak-unsearched";

/// How many words in a row of hidden text make a leak.
pub const WORDS: usize = 6;

/// How many letters and digits in a row of hidden text make a leak.
pub const CHARS: usize = 30;

/// Checks a build for leaks (SPEC §6.4): its diagnostics, each an error
/// with the code [`LEAK`] or [`LEAK_TEXT`] at the hidden node: PDF, PPTX,
/// DOCX and live builds. A build that could not be styled or written has
/// nothing to check.
#[salsa::tracked(returns(ref))]
pub(crate) fn leaks(db: &dyn Db, build: Build<'_>) -> EcoVec<Diagnostic> {
    match build.target(db) {
        Target::Pdf => pdf_leaks(db, build).unwrap_or_default(),
        Target::Pptx => pptx_leaks(db, build).unwrap_or_default(),
        Target::Docx => docx_leaks(db, build).unwrap_or_default(),
        Target::Live => live_leaks(db, build).unwrap_or_default(),
    }
}

fn pdf_leaks(db: &dyn Db, build: Build<'_>) -> Option<EcoVec<Diagnostic>> {
    let hidden = Hidden::of(db, build)?;
    if hidden.is_empty() {
        return Some(EcoVec::new());
    }
    let variant = build.variant(db).clone();
    let mut found = Found::new(variant.as_ref().map(|v| v.as_str()));
    // The pages the PDF writes: a deck's step pages too (SPEC §10.4).
    let pages = folio_core::layout::deck_pages(db, build)?;
    let input = pdf_input(db, build).as_ref()?;
    let fonts = FontTable(fonts(db, build.project(db)));
    let document = input.document(pages, &fonts);
    provenance(&hidden, &document, &mut found);
    match emit(db, build).as_ref() {
        Some(bytes) => {
            // The project's allowlist (`[leaks] allow`, SPEC §4.1).
            let allow: Vec<String> = build
                .project(db)
                .manifest(db)
                .leaks
                .allow
                .iter()
                .map(|phrase| normalise(&phrase.v))
                .collect();
            found.files = Some((db, build.project(db)));
            let extracted = folio_pdf::extract_text(bytes);
            search_pdf(&hidden, extracted.as_ref(), &allow, input.whole, &mut found);
        }
        // The build reports why it cannot be written; say that its text
        // was not searched.
        None => found.diagnostics.push(
            Diagnostic::warning(
                input.whole,
                eco_format!(
                    "the PDF of {} was not searched for leaked text, as it could not be written",
                    found.variant
                ),
            )
            .with_code(LEAK_UNSEARCHED),
        ),
    }
    Some(found.diagnostics)
}

/// Searches the text read back from a written PDF as [`search`] does. A
/// file that could not be read (`None`), or a page that could not be read
/// to its end, fails the check with an error at `whole`, the document:
/// hidden text there would pass unseen (#1841).
fn search_pdf(
    hidden: &Hidden,
    extracted: Option<&Extracted>,
    allow: &[String],
    whole: DiagSpan,
    found: &mut Found<'_>,
) {
    if let Some(extracted) = extracted {
        search(hidden, extracted, allow, found);
    }
    let error = match extracted {
        None => Diagnostic::error(
            whole,
            eco_format!(
                "the PDF of {} was not searched for leaked text, as it could not be read back",
                found.variant
            ),
        ),
        Some(Extracted { unread, .. }) if !unread.is_empty() => {
            let pages: Vec<String> = unread.iter().map(|page| (page + 1).to_string()).collect();
            Diagnostic::error(
                whole,
                eco_format!(
                    "the PDF of {} was not all searched for leaked text: page{} {} of the file \
                     {} too much to read back",
                    found.variant,
                    if pages.len() == 1 { "" } else { "s" },
                    pages.join(", "),
                    if pages.len() == 1 { "draws" } else { "draw" },
                ),
            )
            .with_hint("a very detailed drawing takes this much: simplify it, or use a PNG image")
        }
        Some(_) => return,
    };
    found.diagnostics.push(error.with_code(LEAK_UNSEARCHED));
}

/// The leak check of a package's output file of a PDF build (SPEC §6.4,
/// D-1645-1): its text, `text`, searched for the text the variant does not
/// show, as the PDF's text is. What the PDF's pages show counts as shown,
/// so the file leaks only what the PDF does not, and the PDF's own leaks
/// are its check's to report.
pub(crate) fn output_leaks(db: &dyn Db, build: Build<'_>, text: &str) -> EcoVec<Diagnostic> {
    let Some(hidden) = Hidden::of(db, build) else {
        return EcoVec::new();
    };
    if hidden.is_empty() {
        return EcoVec::new();
    }
    let variant = build.variant(db).clone();
    let mut found = Found::of(
        variant.as_ref().map(|v| v.as_str()),
        "package's output file",
    );
    if let Some(extracted) = emit(db, build)
        .as_ref()
        .and_then(|bytes| folio_pdf::extract_text(bytes))
    {
        for page in &extracted.pages {
            found.drawn.push_str(page);
            found.drawn.push(GAP);
        }
    }
    let allow: Vec<String> = build
        .project(db)
        .manifest(db)
        .leaks
        .allow
        .iter()
        .map(|phrase| normalise(&phrase.v))
        .collect();
    found.files = Some((db, build.project(db)));
    search_in(&hidden, &[], &[text.to_owned()], &allow, &mut found);
    found.diagnostics
}

/// The leak check of a PPTX build (#102): the provenance of every run,
/// picture and shape of its deck and of the boxes it draws as pictures,
/// and the text of the written file, read from the OOXML text model with
/// runs joined ([`folio_ooxml::extract::extract_text`]): its slides and
/// notes pages, its other parts, its SVG pictures and its alternate
/// descriptions.
fn pptx_leaks(db: &dyn Db, build: Build<'_>) -> Option<EcoVec<Diagnostic>> {
    // The states its elements are in are those the deck shows.
    let hidden = Hidden::of(db, crate::pipeline::pptx_build(db, build))?;
    if hidden.is_empty() {
        return Some(EcoVec::new());
    }
    let variant = build.variant(db).clone();
    let mut found = Found::of(variant.as_ref().map(|v| v.as_str()), "PowerPoint file");
    let made = crate::pipeline::pptx_made(db, build).as_ref()?;
    let allow: Vec<String> = build
        .project(db)
        .manifest(db)
        .leaks
        .allow
        .iter()
        .map(|phrase| normalise(&phrase.v))
        .collect();
    found.files = Some((db, build.project(db)));
    let written = emit(db, build).as_ref();
    let searched = check_deck(&hidden, made, written.map(|b| &b[..]), &allow, &mut found);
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
                eco_format!("the PowerPoint file of {} was {why}", found.variant),
            )
            .with_code(LEAK_UNSEARCHED),
        );
    }
    Some(found.diagnostics)
}

/// Checks a deck and the file written from it (`written`, `None` where it
/// could not be written) for what `hidden` holds; `allow` as for
/// [`search`]. How many of the file's text parts could not be read, or
/// `None` where its text was not searched at all.
fn check_deck(
    hidden: &Hidden,
    made: &crate::pptx::Made,
    written: Option<&[u8]>,
    allow: &[String],
    found: &mut Found<'_>,
) -> Option<usize> {
    let instance = |location: Location| -> Option<Span> {
        (location != Location::DETACHED && hidden.locations.contains(&location))
            .then(|| span(location.source))
    };
    let node = |source: SourceRef| -> Option<Span> {
        (!source.is_detached() && hidden.sources.contains(&source)).then(|| span(source))
    };
    // What each run, picture and shape names: its paragraph's or its own
    // node and the innermost instance it is in.
    for (at, location) in &made.provenance {
        if let Some(leak) = instance(*location).or_else(|| node(source_ref(*at))) {
            found.provenance(leak, "the text, a picture or a shape of a slide");
        }
    }
    // The text the variant shows, piece by piece as the runs hold it.
    shown_pieces(
        hidden,
        &made.pieces,
        &instance,
        &node,
        "the text of a slide",
        found,
    );
    // The alternate descriptions of pictures, and the text that stands
    // for a picture that could not be drawn, of what the variant shows.
    let shown_id = |id: folio_ooxml::provenance::ProvenanceId| {
        made.provenance
            .get(id.0 as usize)
            .is_some_and(|(at, location)| {
                let source = source_ref(*at);
                instance(*location).is_none()
                    && !hidden.common.contains(&source)
                    && hidden.shown_sources.contains(&source)
            })
    };
    for slide in &made.deck.slides {
        let pictures = slide
            .pictures
            .iter()
            .map(|(p, _)| p)
            .chain(slide.shapes.iter().filter_map(|shape| match shape {
                folio_ooxml::deck::Shape::Picture { picture, .. } => Some(picture),
                // A display formula's picture, where `a14:m` is not read.
                folio_ooxml::deck::Shape::Math { fallback, .. } => match &**fallback {
                    folio_ooxml::deck::Shape::Picture { picture, .. } => Some(picture),
                    _ => None,
                },
                _ => None,
            }));
        for picture in pictures {
            if shown_id(picture.provenance) {
                found.drawn.push_str(&picture.alt);
                found.drawn.push(GAP);
            }
        }
        // Drawings written as shapes (SPEC §9.4): their descriptions and
        // their labels' text, of what the variant shows.
        for shape in slide.shapes.iter().chain(&slide.behind) {
            match shape {
                folio_ooxml::deck::Shape::Drawing { drawing, .. }
                | folio_ooxml::deck::Shape::Group {
                    backdrop: Some(drawing),
                    ..
                } => shown_drawing(drawing, &shown_id, true, found),
                _ => {}
            }
        }
        // The text boxes, a display formula's and its fallback's, and the
        // formulas of the title, the body, groups' panels and tables' cells.
        let mut bodies: Vec<(&folio_ooxml::deck::TextBody, bool)> = Vec::new();
        for shape in &slide.shapes {
            match shape {
                folio_ooxml::deck::Shape::Text { body, .. } => bodies.push((body, true)),
                folio_ooxml::deck::Shape::Math { body, fallback, .. } => {
                    bodies.push((body, true));
                    if let folio_ooxml::deck::Shape::Text { body, .. } = &**fallback {
                        bodies.push((body, true));
                    }
                }
                folio_ooxml::deck::Shape::Group { panels, .. } => {
                    bodies.extend(panels.iter().map(|p| (&p.body, false)));
                }
                folio_ooxml::deck::Shape::Callout { panel, .. } => {
                    bodies.push((&panel.body, false));
                }
                // A table's cells, whose formulas are Office Math as a text
                // box's are (#1068); their runs are pieces already.
                folio_ooxml::deck::Shape::Table { table, .. } => {
                    bodies.extend(table.rows.iter().flat_map(|(_, cells)| cells).filter_map(
                        |cell| match cell {
                            folio_ooxml::deck::TableCell::Cell { body, .. } => Some((body, false)),
                            _ => None,
                        },
                    ));
                }
                _ => {}
            }
        }
        bodies.extend(slide.title.iter().chain(&slide.body).map(|b| (b, false)));
        bodies.extend(slide.areas.iter().map(|a| (&a.body, false)));
        // Its own footer's words, which the stylesheet gives (#1638): not
        // the fields it reads, as a Word header's fields are not counted.
        // The slide's furniture boxes, whose runs hold the stylesheet's
        // words and fields' results alike, are not counted either.
        for piece in slide.footer.iter().flatten() {
            if let folio_ooxml::deck::FooterPiece::Text(text) = piece {
                found.drawn.push_str(text);
                found.drawn.push(GAP);
            }
        }
        for (body, runs) in bodies {
            for paragraph in &body.paragraphs {
                // The placeholders' and panels' runs are pieces already.
                for run in paragraph.runs.iter().filter(|_| runs) {
                    if shown_id(run.provenance) {
                        found.drawn.push_str(&run.text);
                        found.drawn.push(GAP);
                    }
                }
                // Formulas, as the text of their Office Math runs.
                for math in &paragraph.math {
                    if shown_id(math.math.provenance)
                        && let Some(text) = folio_ooxml::omml::text(&math.math)
                    {
                        found.drawn.push_str(&text);
                        found.drawn.push(GAP);
                    }
                }
            }
        }
    }
    // What the slide masters' backdrops say (SPEC §7.1), which the
    // stylesheets give, as they give a page's headers.
    let unhidden = |id: folio_ooxml::provenance::ProvenanceId| {
        made.provenance
            .get(id.0 as usize)
            .is_some_and(|(at, location)| {
                instance(*location).is_none()
                    && node(source_ref(*at)).is_none()
                    && !hidden.common.contains(&source_ref(*at))
            })
    };
    for backdrops in &made.deck.backdrops {
        for shape in backdrops
            .master
            .iter()
            .chain(backdrops.layouts.iter().flatten())
        {
            shown_drawing(&shape.drawing, &unhidden, false, found);
        }
    }
    // And the backdrops of slides that draw their own (#1638), and the
    // drawings of their headers and footers (D-2058-2).
    for shape in made
        .deck
        .slides
        .iter()
        .flat_map(|s| (s.backdrop.iter().flatten()).chain(&s.furniture_drawings))
    {
        shown_drawing(&shape.drawing, &unhidden, false, found);
    }
    // The boxes drawn as pictures, as a PDF's pages are checked.
    exported_boxes(hidden, &made.exported, &instance, &node, found);
    let extracted = written.and_then(folio_ooxml::extract::extract_text)?;
    search_in(hidden, &extracted.pages, &extracted.strings, allow, found);
    Some(extracted.unread)
}

/// Adds to [`Found::drawn`] the description and the labels' text of a
/// drawing written as shapes, where `shown` says the variant shows them:
/// its runs, and its formulas as their Office Math runs and, where the
/// file writes them as a slide's fallback (`readings`), their readings.
fn shown_drawing(
    drawing: &folio_ooxml::shapes::Drawing,
    shown: &dyn Fn(folio_ooxml::provenance::ProvenanceId) -> bool,
    readings: bool,
    found: &mut Found<'_>,
) {
    use folio_ooxml::shapes::Piece;
    if shown(drawing.provenance) {
        found.drawn.push_str(&drawing.alt);
        found.drawn.push(GAP);
    }
    for label in drawing.labels() {
        for piece in &label.pieces {
            match piece {
                Piece::Run {
                    text, provenance, ..
                } if shown(*provenance) => found.drawn.push_str(text),
                Piece::Math { math, fallback, .. } if shown(math.provenance) => {
                    if let Some(text) = folio_ooxml::omml::text(math) {
                        found.drawn.push_str(&text);
                        found.drawn.push(GAP);
                    }
                    if readings {
                        found.drawn.push_str(fallback);
                    }
                }
                _ => {}
            }
            found.drawn.push(GAP);
        }
    }
}

/// Calls `f` on every drawing a Word document's blocks write as shapes:
/// in its paragraphs and the cells of its tables that Word writes (not
/// those a merge continues). A drawing in a text box is written as its
/// picture, Word nesting no text box in another.
fn docx_drawings(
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

/// Adds to [`Found::drawn`] the words a paragraph of a Word header or
/// footer shows, of what `shown` says the variant shows: its runs, the
/// labels of its drawings and the text of its text boxes (#1221), each
/// drawing parted from the text around it.
fn furniture_words(
    paragraph: &folio_ooxml::docx::Paragraph,
    shown: &dyn Fn(folio_ooxml::provenance::ProvenanceId) -> bool,
    found: &mut Found<'_>,
) {
    use folio_ooxml::docx::{Block, Inline, RowMerge, drawing::Floated};
    fn blocks(
        of: &[Block],
        shown: &dyn Fn(folio_ooxml::provenance::ProvenanceId) -> bool,
        found: &mut Found<'_>,
    ) {
        for block in of {
            match block {
                Block::Paragraph(paragraph) => furniture_words(paragraph, shown, found),
                Block::Table(table) => {
                    let cells = table.rows.iter().flat_map(|row| &row.cells);
                    for cell in cells.filter(|c| c.merge != RowMerge::Continue) {
                        blocks(&cell.content, shown, found);
                    }
                }
            }
        }
    }
    for inline in &paragraph.content {
        if let Inline::Run(run) = inline
            && shown(run.provenance)
        {
            found.drawn.push_str(&run.text);
            continue;
        }
        found.drawn.push(GAP);
        match inline {
            Inline::Drawing(drawing) => shown_drawing(&drawing.drawing, shown, false, found),
            Inline::Anchored(anchored) => match &anchored.content {
                Floated::Drawing(drawing) => shown_drawing(&drawing.drawing, shown, false, found),
                Floated::TextBox(boxed) => blocks(boxed, shown, found),
                Floated::Picture(_) => {}
            },
            _ => {}
        }
        found.drawn.push(GAP);
    }
    found.drawn.push(GAP);
}

/// Checks the text pieces the runs of an Office file hold
/// ([`crate::pptx::Piece`]): a piece of a hidden node is a leak by
/// provenance, in `what`, and the text of the variant shows is added to
/// [`Found::drawn`]: a piece of a text node it shows, where it is that
/// node's text, and a piece of another node it shows, which is text it
/// generates (a reference, a marker, a template's words), standing among
/// the rest (#570).
fn shown_pieces(
    hidden: &Hidden,
    pieces: &[crate::pptx::Piece],
    instance: &dyn Fn(Location) -> Option<Span>,
    node: &dyn Fn(SourceRef) -> Option<Span>,
    what: &'static str,
    found: &mut Found<'_>,
) {
    for piece in pieces {
        // A space or a mark holds no letter or digit of anything hidden,
        // as [`shows`] has it for a glyph.
        if !piece.text.chars().any(char::is_alphanumeric) {
            let space = piece.text.is_empty() || piece.text.chars().all(char::is_whitespace);
            if space {
                found.drawn.push(' ');
            }
            continue;
        }
        let source = source_ref(piece.source);
        if let Some(leak) = instance(piece.location).or_else(|| node(source)) {
            found.provenance(leak, what);
            found.drawn.push(GAP);
            continue;
        }
        let shown = !source.is_detached()
            && !hidden.common.contains(&source)
            && match hidden.shown_texts.get(&source) {
                // The bytes of one of the node's texts that the piece
                // names; where it names the node as a whole, the text of a
                // node with one text that holds it.
                Some(texts) => {
                    let drawn = fold(&piece.text);
                    texts.iter().any(|t| match t.get(piece.within.clone()) {
                        Some(part) if piece.exact => fold(part) == drawn,
                        Some(part) => fold(part).contains(&drawn),
                        None => fold(t).contains(&drawn),
                    })
                }
                None => hidden.shown_sources.contains(&source),
            };
        match shown {
            true => found.drawn.push_str(&piece.text),
            // What is not shown splits the shown text around it.
            false => found.drawn.push(GAP),
        }
    }
}

/// The leak check of a live build (#138): what `folio present` sends its
/// clients ([`crate::live::sent`]). Every box it sends (each step of each
/// slide, the frames of its animations, the pages painted for its dynamic
/// elements) is checked by provenance as a PDF's pages are, and the text
/// a client receives is searched: the text of each glyph run of each
/// display list, as the wire format carries it, and the text sent as text
/// (titles, speaker notes, section headings, the accessible mirror's).
fn live_leaks(db: &dyn Db, build: Build<'_>) -> Option<EcoVec<Diagnostic>> {
    let hidden = Hidden::of(db, build)?;
    if hidden.is_empty() {
        return Some(EcoVec::new());
    }
    let variant = build.variant(db).clone();
    let mut found = Found::of(variant.as_ref().map(|v| v.as_str()), LIVE);
    let sent = crate::live::sent::sent(db, build)?;
    let allow: Vec<String> = build
        .project(db)
        .manifest(db)
        .leaks
        .allow
        .iter()
        .map(|phrase| normalise(&phrase.v))
        .collect();
    found.files = Some((db, build.project(db)));
    check_sent(&hidden, &sent, &allow, &mut found);
    for at in &sent.unlaid {
        found.diagnostics.push(
            Diagnostic::warning(
                *at,
                eco_format!(
                    "this slide of {} was not checked for leaks, as it could not be laid out",
                    found.variant
                ),
            )
            .with_code(LEAK_UNSEARCHED),
        );
    }
    Some(found.diagnostics)
}

/// What a live presentation is called in a message.
const LIVE: &str = "live presentation";

/// Checks what a live presentation sends its clients for what `hidden`
/// holds; `allow` as for [`search`].
fn check_sent(
    hidden: &Hidden,
    sent: &crate::live::sent::Sent,
    allow: &[String],
    found: &mut Found<'_>,
) {
    let instance = |location: Location| -> Option<Span> {
        (location != Location::DETACHED && hidden.locations.contains(&location))
            .then(|| span(location.source))
    };
    let node = |source: SourceRef| -> Option<Span> {
        (!source.is_detached() && hidden.sources.contains(&source)).then(|| span(source))
    };
    let mut pages = Vec::with_capacity(sent.boxes.len());
    for (fragment, what) in &sent.boxes {
        found.sending = what;
        exported_boxes(
            hidden,
            std::slice::from_ref(fragment),
            &instance,
            &node,
            found,
        );
        pages.push(list_text(&folio_render::DisplayList::from_fragment(
            fragment,
        )));
    }
    search_in(hidden, &pages, &sent.strings, allow, found);
}

/// The text a client receives in a display list: the text of each of its
/// glyph runs, as the wire format carries it, each line on a line of its
/// own, and the runs of a line joined, with a space between two that stand
/// apart, as cells or columns do.
fn list_text(list: &folio_render::DisplayList) -> String {
    let mut text = String::new();
    // The baseline of the last run and where it ends.
    let mut last: Option<(f32, f32)> = None;
    for item in &list.items {
        let folio_render::Command::Glyphs(glyphs) = &item.command else {
            continue;
        };
        let (x, y) = (glyphs.origin.x, glyphs.origin.y);
        match last {
            Some((baseline, end)) if baseline == y => {
                // A run that starts before the last ends, or past a gap
                // of a quarter of an em, stands apart.
                if x < end - 0.01 || x > end + glyphs.size / 4.0 {
                    text.push(' ');
                }
            }
            _ => text.push('\n'),
        }
        let width: f32 = glyphs.glyphs.iter().map(|g| g.advance).sum();
        last = Some((y, x + width));
        text.push_str(&glyphs.text);
    }
    text
}

/// Checks the boxes of Folio's layout that an Office file draws as
/// pictures, as a PDF's pages are checked.
fn exported_boxes(
    hidden: &Hidden,
    exported: &[folio_component::Fragment],
    instance: &dyn Fn(Location) -> Option<Span>,
    node: &dyn Fn(SourceRef) -> Option<Span>,
    found: &mut Found<'_>,
) {
    let shown = |source: SourceRef| hidden.shown_sources.contains(&source);
    let emptied = |location: Location| -> Option<Span> {
        (location != Location::DETACHED && hidden.emptied.contains(&location))
            .then(|| span(location.source))
    };
    let follow = RefCell::new(Follow::default());
    let shows = |glyph: &folio_component::Glyph, text: &str| {
        shows(hidden, &mut follow.borrow_mut(), glyph, text)
    };
    let check = Check {
        shown: &shown,
        shows: &shows,
        instance,
        node,
        emptied: &emptied,
    };
    for exported in exported {
        fragment(exported, &check, None, false, found);
        found.drawn.push(GAP);
    }
}

/// The leak check of a DOCX build (#114): the provenance of every run,
/// field result and picture the writer logs and of the boxes it draws as
/// pictures, the names of the file's bookmarks, and the text of the
/// written file, read from the OOXML text model with runs joined
/// ([`folio_ooxml::extract::extract_text`]) wherever the package holds it.
fn docx_leaks(db: &dyn Db, build: Build<'_>) -> Option<EcoVec<Diagnostic>> {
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
fn docx_pieces(collected: &folio_core::text::Collected) -> Vec<crate::pptx::Piece> {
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

/// A formula's text as an Office file holds it: the text of its Office
/// Math runs (SPEC §8.3), or its reading where it is too large for them.
fn formula_text(math: &folio_core::text::TextMath, display: bool) -> String {
    let omml = folio_ooxml::omml::Math {
        formula: math.formula.clone(),
        number: math.settings.number,
        vector: math.settings.vector,
        bold: math.settings.bold,
        line: None,
        display,
        // As the DOCX writer has it: the size does not change the text.
        enlarge: math
            .display_style()
            .then_some(folio_ooxml::omml::Enlarge::Word(20)),
        upright_text: false,
        paragraph: display,
        provenance: folio_ooxml::provenance::ProvenanceId(0),
    };
    folio_ooxml::omml::text(&omml)
        .unwrap_or_else(|| math.formula.reading(&math.settings.number).to_string())
}

/// A formula that is one quantity alone, which Office files get as its
/// text (D-969-1).
fn lone_quantity(formula: &folio_math::Formula) -> Option<&folio_math::MathCall> {
    formula.lone_text_call()
}

/// Checks a Word document and the file written from it (`written`, its
/// bytes and the writer's provenance log, `None` where it could not be
/// written) for what `hidden` holds; `allow` as for [`search`], and
/// `labels` the labels of the instances the variant does not show or
/// replaces, by [`bookmark_key`], with where each is ([`hidden_labels`]),
/// read only where the file has bookmarks or links to them. How many of
/// the file's text parts could not be read, or `None` where its text was
/// not searched at all.
fn check_docx(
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
fn bookmark_key(name: &str) -> String {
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
fn hidden_labels(db: &dyn Db, build: Build<'_>, hidden: &Hidden) -> HashMap<String, Span> {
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

/// What a variant does not show: the element instances and text nodes,
/// and the text they hold.
#[derive(Debug, Default)]
pub(crate) struct Hidden {
    /// The element instances the variant does not show.
    locations: HashSet<Location>,
    /// The text nodes (and other nodes that give text, such as a `raw`
    /// element) of which the variant shows no instance.
    sources: HashSet<SourceRef>,
    /// The instances the variant shows whose fields shown other than as
    /// content (a formula's tree, a code block's text, an image) a
    /// placeholder, `hidden` or `space` left out
    /// ([`replaced_field_names`]): their element is kept, as a space or a
    /// placeholder, but nothing drawn from those fields may reach the
    /// output (#564). A code block's glyphs name its own node, as a
    /// placeholder's do, so only the text search finds them.
    emptied: HashSet<Location>,
    /// The text of what the variant does not show, in passages: each
    /// hidden element instance whole, and each run of hidden text in
    /// content shown.
    passages: Vec<Passage>,
    /// The text of what the variant shows.
    shown: String,
    /// The nodes the variant shows: its elements and text nodes. The nodes
    /// inside a formula are never among them.
    shown_sources: HashSet<SourceRef>,
    /// The text of each text node the variant shows: one for each instance
    /// whose text differs, as in a loop.
    shown_texts: HashMap<SourceRef, Vec<EcoString>>,
    /// The shown elements whose text is worked out from the numbering
    /// group's common tree, which other variants' content is in: `#total`
    /// and components' aggregates. What they draw is not counted as shown.
    common: HashSet<SourceRef>,
    /// The instances the variant keeps but whose content it replaces,
    /// shown as `hidden`, `space` or a placeholder (SPEC §6.3):
    /// their label's name, which may tell what they held, reaches no
    /// output, so no named destination may stand at one (D-606-1).
    replaced: HashSet<Location>,
    /// The labels of the instances of [`Hidden::replaced`], which no
    /// destination or link may name.
    replaced_labels: HashSet<EcoString>,
    /// Whether the tree walked is the variant's own document tree, the
    /// only one whose fields Select left out of the variant's (another
    /// variant may give an element a field that this one never had).
    own: bool,
    /// Whether the walk is inside a live region's small multiples that the
    /// variant does not show: their elements are copies, judged by the
    /// text they hold, not by their locations (#1498).
    in_grid: bool,
}

/// A passage of hidden text ([`Hidden::passages`]).
#[derive(Debug, Clone)]
struct Passage {
    /// The node the passage starts at, or for a node with no span (text
    /// with no node, a paragraph), the innermost element around it that has
    /// one.
    at: Span,
    /// The passage's text.
    text: EcoString,
    /// Where the nodes its text comes from start in it, in order: each
    /// text node, or for text with no node and the fields an element shows
    /// other than as content, the innermost element with a span. A leak is
    /// reported at the node of the first word it quotes (#548), narrowed to
    /// the words where the node is a text node (#678).
    marks: Vec<Mark>,
}

/// Where the text of a node starts in a passage ([`Passage::marks`]).
#[derive(Debug, Clone, Copy, PartialEq)]
struct Mark {
    /// The byte the node's text starts at in the passage.
    start: usize,
    /// For a text node, the byte its text ends at; `None` for an element,
    /// whose text in the passage is not the text of its node.
    end: Option<usize>,
    /// The node.
    node: Span,
    /// The outermost element instance around the node that the variant
    /// does not show, which hides it; detached for hidden text in content
    /// the variant shows.
    instance: Span,
}

impl Passage {
    /// The mark of the node that the byte `offset` of the text comes from.
    fn mark_at(&self, offset: usize) -> Mark {
        let i = self.marks.partition_point(|m| m.start <= offset);
        match i.checked_sub(1) {
            Some(i) => self.marks[i],
            None => Mark {
                start: 0,
                end: None,
                node: self.at,
                instance: Span::detached(),
            },
        }
    }
}

/// Hidden text as it is written, with the node each part comes from
/// ([`Passage::marks`]).
struct Writing {
    text: String,
    marks: Vec<Mark>,
    /// The hidden instance being written ([`Mark::instance`]).
    instance: Span,
}

impl Default for Writing {
    fn default() -> Self {
        Self {
            text: String::new(),
            marks: Vec::new(),
            instance: Span::detached(),
        }
    }
}

impl Writing {
    /// Notes that the text written next comes from the element `node`.
    fn mark(&mut self, node: Span) {
        let mark = Mark {
            start: self.text.len(),
            end: None,
            node,
            instance: self.instance,
        };
        let same =
            |last: &Mark| last.end.is_none() && (last.node, last.instance) == (node, mark.instance);
        if node.is_detached() || self.marks.last().is_some_and(same) {
            return;
        }
        self.marks.push(mark);
    }

    /// Writes the text of the text node `node`, or of text with no node
    /// within the element `within`.
    fn text(&mut self, node: Span, within: Span, text: &str) {
        if node.is_detached() {
            self.mark(within);
        } else {
            self.marks.push(Mark {
                start: self.text.len(),
                end: Some(self.text.len() + text.len()),
                node,
                instance: self.instance,
            });
        }
        self.text.push_str(text);
    }

    /// The passage of what was written, starting at `at`, if it holds
    /// anything but spaces.
    fn passage(self, at: Span) -> Option<Passage> {
        (!self.text.trim().is_empty()).then(|| Passage {
            at,
            text: self.text.into(),
            marks: self.marks,
        })
    }
}

/// The hidden passages already noted, which another variant's tree may
/// hold again: an element instance, or a run of text by the span it is
/// placed at ([`Hidden::passages`]) and its text.
type Seen = HashSet<(Location, Span, EcoString)>;

/// What a variant shows: the element instances and the nodes of its
/// selected tree.
#[derive(Default)]
struct Kept {
    locations: HashSet<Location>,
    sources: HashSet<SourceRef>,
    /// The text of each text node, as [`Hidden::shown_texts`].
    texts: HashMap<SourceRef, HashSet<EcoString>>,
    /// The fields Select leaves out of an element it empties
    /// ([`replaced_field_names`]) that the selected tree keeps, by
    /// instance.
    fields: HashSet<(Location, &'static str)>,
    /// Whether speaker notes are never shown, as in a handout, even where
    /// the selected tree keeps them (D-1014-4).
    no_speaker: bool,
    /// The plain fields that an instance's template shows only in nodes the
    /// variant hides (D-880-1).
    withheld: HashMap<Location, EcoVec<Name>>,
}

impl Kept {
    /// Notes a node the variant shows. Text with no node (a placeholder's,
    /// or text a script joins with `+`) all shares
    /// [`SourceRef::DETACHED`], which is never counted as shown: such text
    /// is told shown or hidden by its text alone ([`Kept::texts`], #631).
    fn source(&mut self, source: SourceRef) {
        if !source.is_detached() {
            self.sources.insert(source);
        }
    }

    /// Whether a text node of `source` with the text `text` is one the
    /// variant does not show: its node is not shown, or is shown only with
    /// other text. Text with no node is judged by its text alone.
    fn hides(&self, source: SourceRef, text: &EcoString) -> bool {
        let other = |texts: &HashSet<EcoString>| !texts.contains(text);
        if source.is_detached() {
            return self.texts.get(&source).is_none_or(other);
        }
        !self.sources.contains(&source) || self.texts.get(&source).is_some_and(other)
    }
}

impl Hidden {
    /// What a build's variant does not show, or `None` when its document
    /// could not be styled.
    pub(crate) fn of(db: &dyn Db, build: Build<'_>) -> Option<Self> {
        let build = build.base(db);
        let shown = selected_root(db, build)?;
        // A handout shows no speaker notes, whatever its stylesheets say
        // (D-1014-4): those it shows are leaks.
        let mut kept = Kept {
            no_speaker: folio_core::pipeline::select(db, build)
                .as_ref()
                .is_some_and(|s| {
                    folio_core::variants::select::is_handout(&s.styled.properties, &s.styled.root)
                }),
            ..Kept::default()
        };
        let withheld = folio_core::pipeline::select(db, build)
            .as_ref()
            .map(|selected| &selected.withheld[..])
            .unwrap_or_default();
        for of in withheld {
            kept.withheld.insert(of.location, of.fields.clone());
        }
        let mut text = String::new();
        keep(shown, &mut kept, &mut text);
        // What the builds of a deck's samples show is the variant's too
        // (SPEC §10.6).
        for sample in folio_core::live::shown_samples(db, build) {
            if let Some(root) = selected_root(db, build.with_sample(db, sample)) {
                keep(root, &mut kept, &mut text);
            }
        }
        let mut hidden = Hidden {
            shown: text,
            ..Hidden::default()
        };
        let mut seen = HashSet::new();
        let mut walk = |root: &Element, hidden: &mut Hidden| {
            hidden.element(root, root.span, &kept, &mut seen);
        };
        // What Select leaves out of the variant's own tree.
        let project = build.project(db);
        let version = build.version(db).clone();
        if let Some(doc) =
            document(db, project, build.variant(db).clone(), version.clone()).as_ref()
        {
            hidden.own = true;
            walk(&doc.root, &mut hidden);
            hidden.own = false;
        }
        // What the other variants show.
        let manifest = project.manifest(db);
        for other in &manifest.variants {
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
                walk(root, &mut hidden);
            }
        }
        // The words and plain fields in the nodes of templates it hides.
        for of in withheld {
            let texts = of.text.iter().filter(|text| !text.trim().is_empty());
            hidden.passages.extend(texts.map(|text| Passage {
                at: of.span,
                text: text.clone(),
                marks: Vec::new(),
            }));
        }
        // Moved, not copied: nothing reads the set once the trees are
        // walked.
        hidden.shown_sources = kept.sources;
        hidden.shown_texts = kept
            .texts
            .iter()
            .map(|(&source, texts)| {
                // In a fixed order, as an instance's glyphs follow one by
                // its place.
                let mut texts: Vec<EcoString> = texts.iter().cloned().collect();
                texts.sort();
                (source, texts)
            })
            .collect();
        let host = folio_core::db::component_host(db, project).as_ref();
        let aggregate = |element: &Element| match &element.name.namespace {
            None => element.name.name.as_str() == "total",
            Some(namespace) => host.is_some_and(|host| {
                host.components()
                    .find(|c| &c.manifest.namespace() == namespace)
                    .is_some_and(|c| c.aggregate_decl(element.name.name.as_str()).is_some())
            }),
        };
        common(shown, &aggregate, &mut hidden.common);
        if let Some(selected) = folio_core::pipeline::select(db, build).as_ref() {
            replaced(&selected.styled, &mut hidden.replaced);
        }
        // From the document tree, where a replaced formula still has the
        // labels of its lines.
        if !hidden.replaced.is_empty()
            && let Some(doc) =
                document(db, project, build.variant(db).clone(), version.clone()).as_ref()
        {
            labels(&doc.root, &hidden.replaced, &mut hidden.replaced_labels);
        }
        Some(hidden)
    }

    /// Whether the variant shows everything.
    fn is_empty(&self) -> bool {
        self.locations.is_empty()
            && self.replaced.is_empty()
            && self.sources.is_empty()
            && self.emptied.is_empty()
            && self.passages.is_empty()
    }

    /// Notes what of an element the variant does not show; `seen` holds the
    /// hidden nodes already noted, which another variant's tree may hold
    /// again. `within` is the span of the innermost element around it that
    /// has one, which stands for an element with none, such as a paragraph.
    fn element(&mut self, element: &Element, within: Span, kept: &Kept, seen: &mut Seen) {
        // The renderings a live region's overflow check measures are
        // never drawn (SPEC §10.6).
        if is_check(element) {
            return;
        }
        // A region's small multiples that the variant does not show hold
        // copies of its renderings at the defaults and at its samples,
        // captioned with the inputs' values: their text is judged node by
        // node, as the renderings' own is, not as one passage, which would
        // run the captions of a cell into words the slide shows apart
        // (#1498). Text no rendering the variant shows holds stays hidden.
        if element.location != Location::DETACHED
            && !kept.locations.contains(&element.location)
            && (self.in_grid || is_grid(element))
        {
            self.locations.insert(element.location);
            let within = if element.span.is_detached() {
                within
            } else {
                element.span
            };
            let outer = std::mem::replace(&mut self.in_grid, true);
            for content in contents(element) {
                self.content(content, within, kept, seen);
            }
            self.in_grid = outer;
            return;
        }
        let within = if element.span.is_detached() {
            within
        } else {
            element.span
        };
        if element.location != Location::DETACHED && !kept.locations.contains(&element.location) {
            if seen.insert((element.location, element.span, EcoString::new())) {
                self.locations.insert(element.location);
                // An element with no span of its own names no instance:
                // `within` is a shown element's.
                let mut writing = Writing {
                    instance: element.span,
                    ..Writing::default()
                };
                self.all(element, within, kept, &mut writing);
                self.passages.extend(writing.passage(within));
            }
            return;
        }
        // Fields that a placeholder, `hidden` or `space` left out of
        // a shown element, such as a formula's.
        let dropped = |field: &'static str| {
            element.field(field).is_some() && !kept.fields.contains(&(element.location, field))
        };
        if self.own
            && element.location != Location::DETACHED
            && replaced_field_names(element).iter().any(|&f| dropped(f))
        {
            self.emptied.insert(element.location);
        }
        let mut removed = String::new();
        for &field in shown_field_names(element) {
            if dropped(field) {
                shown_field(element.field(field), &mut removed);
            }
        }
        if !removed.trim().is_empty() {
            let removed: EcoString = removed.into();
            if seen.insert((element.location, element.span, removed.clone())) {
                self.passages.push(Passage {
                    at: within,
                    text: removed,
                    marks: vec![Mark {
                        start: 0,
                        end: None,
                        node: within,
                        instance: Span::detached(),
                    }],
                });
            }
        }
        for content in contents(element) {
            self.content(content, within, kept, seen);
        }
    }

    /// Notes the hidden nodes of content of a shown element: runs of hidden
    /// text and hidden elements, each run a passage. `within` is the span of
    /// the innermost element around it that has one, where a run that
    /// starts at text with no node is placed (#631).
    fn content(&mut self, content: &Content, within: Span, kept: &Kept, seen: &mut Seen) {
        let mut run: Option<(Span, Writing)> = None;
        fn flush(run: &mut Option<(Span, Writing)>, hidden: &mut Hidden, seen: &mut Seen) {
            if let Some((at, writing)) = run.take()
                && let Some(passage) = writing.passage(at)
            {
                // Runs that start at one node, as in a loop, differ by text.
                if seen.insert((Location::DETACHED, at, passage.text.clone())) {
                    hidden.passages.push(passage);
                }
            }
        }
        for node in content.nodes() {
            match node {
                // Hidden text: of a node the variant does not show, or of
                // one it shows only with other text, as a loop's iteration
                // it leaves out, or text with no node that the variant does
                // not show (#631). Only the first is a hidden node: the
                // second's shown instances name the same, and the third
                // names none.
                Node::Text { text, span } if kept.hides(source_ref(*span), text) => {
                    let source = source_ref(*span);
                    if !source.is_detached() && !kept.sources.contains(&source) {
                        self.sources.insert(source);
                    }
                    let at = if span.is_detached() { within } else { *span };
                    let (_, writing) = run.get_or_insert_with(|| (at, Writing::default()));
                    writing.text(*span, within, text);
                }
                Node::Space(_) | Node::Linebreak(_) | Node::Parbreak(_) => {
                    if let Some((_, writing)) = &mut run {
                        writing.text.push(' ');
                    }
                }
                // A quotation mark is no letter, and splits no word.
                Node::Quote { .. } => {}
                // A hidden element joins the run of hidden text around it,
                // so that a sentence with emphasis or a formula in it is
                // searched whole.
                Node::Element(element)
                    if element.location != Location::DETACHED
                        && !kept.locations.contains(&element.location)
                        && !is_check(element)
                        && !self.in_grid
                        && !is_grid(element) =>
                {
                    self.locations.insert(element.location);
                    let at = if element.span.is_detached() {
                        within
                    } else {
                        element.span
                    };
                    let (_, writing) = run.get_or_insert_with(|| (at, Writing::default()));
                    writing.instance = element.span;
                    self.all(element, within, kept, writing);
                    writing.instance = Span::detached();
                }
                Node::Element(element) => {
                    flush(&mut run, self, seen);
                    self.element(element, within, kept, seen);
                }
                Node::Slot(slot) => {
                    flush(&mut run, self, seen);
                    self.content(&slot.body, within, kept, seen);
                }
                Node::Rule(_) => flush(&mut run, self, seen),
                Node::Text { .. } => flush(&mut run, self, seen),
            }
        }
        flush(&mut run, self, seen);
    }

    /// Notes everything of a hidden element, and writes its text. `within`
    /// is the span of the innermost element around it that has one.
    fn all(&mut self, element: &Element, within: Span, kept: &Kept, writing: &mut Writing) {
        let within = if element.span.is_detached() {
            within
        } else {
            element.span
        };
        if element.location != Location::DETACHED && !kept.locations.contains(&element.location) {
            self.locations.insert(element.location);
        }
        let own = source_ref(element.span);
        if !own.is_detached() && !kept.sources.contains(&own) {
            self.sources.insert(own);
        }
        let gap = apart(element);
        if gap {
            writing.text.push(' ');
        }
        writing.mark(within);
        shown_fields(element, &[], &mut writing.text);
        for content in contents(element) {
            self.all_content(content, within, kept, writing);
        }
        if gap {
            writing.text.push(' ');
        }
    }

    fn all_content(&mut self, content: &Content, within: Span, kept: &Kept, writing: &mut Writing) {
        for node in content.nodes() {
            match node {
                Node::Text { text: t, span } => {
                    let source = source_ref(*span);
                    if !source.is_detached() && !kept.sources.contains(&source) {
                        self.sources.insert(source);
                    }
                    writing.text(*span, within, t);
                }
                Node::Space(_) | Node::Linebreak(_) | Node::Parbreak(_) => writing.text.push(' '),
                Node::Element(element) => self.all(element, within, kept, writing),
                Node::Slot(slot) => self.all_content(&slot.body, within, kept, writing),
                Node::Quote { .. } | Node::Rule(_) => {}
            }
        }
    }
}

/// Notes the element instances of a selected styled tree whose content,
/// or a part of it, the variant replaces ([`Hidden::replaced`]).
fn replaced(styled: &Styled, out: &mut HashSet<Location>) {
    fn walk(node: &StyledNode, props: &Properties, display: PropId, out: &mut HashSet<Location>) {
        if matches!(node.name, NodeName::Element(_)) && replaces(node, props, display) {
            out.insert(node.location);
        }
        for child in &node.children {
            walk(child, props, display, out);
        }
    }
    let props = &styled.properties;
    walk(&styled.root, props, props.builtin("display"), out);
    out.remove(&Location::DETACHED);
}

/// Notes the labels of the instances `of` in a tree and of everything
/// inside them, an equation's lines included: none of them has a
/// destination in the variant.
fn labels(element: &Element, of: &HashSet<Location>, out: &mut HashSet<EcoString>) {
    fn walk(element: &Element, of: &HashSet<Location>, inside: bool, out: &mut HashSet<EcoString>) {
        let inside = inside || of.contains(&element.location);
        if inside {
            if let Some(label) = &element.label {
                out.insert(label.clone());
            }
            if let Some(Value::Math(formula)) = element.field("tree") {
                for line in formula.lines() {
                    if let Some(label) = &line.label {
                        out.insert(label.name.clone());
                    }
                }
            }
        }
        for content in contents(element) {
            for node in content.nodes() {
                match node {
                    Node::Element(child) => walk(child, of, inside, out),
                    Node::Slot(slot) => {
                        for node in slot.body.nodes() {
                            if let Node::Element(child) = node {
                                walk(child, of, inside, out);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    walk(element, of, false, out);
}

/// Notes what a variant's selected tree shows, and writes its text.
fn keep(element: &Element, kept: &mut Kept, text: &mut String) {
    if kept.no_speaker && folio_core::model::is_speaker(&element.name) {
        return;
    }
    kept.locations.insert(element.location);
    kept.source(source_ref(element.span));
    for &field in replaced_field_names(element) {
        if element.field(field).is_some() {
            kept.fields.insert((element.location, field));
        }
    }
    let gap = apart(element);
    if gap {
        text.push(' ');
    }
    let withheld = kept.withheld.get(&element.location);
    shown_fields(element, withheld.map_or(&[][..], |names| &names[..]), text);
    for content in contents(element) {
        keep_content(content, kept, text);
    }
    if gap {
        text.push(' ');
    }
}

fn keep_content(content: &Content, kept: &mut Kept, text: &mut String) {
    for node in content.nodes() {
        match node {
            Node::Text { text: t, span } => {
                kept.source(source_ref(*span));
                kept.texts
                    .entry(source_ref(*span))
                    .or_default()
                    .insert(t.clone());
                text.push_str(t);
            }
            Node::Space(_) | Node::Linebreak(_) | Node::Parbreak(_) => text.push(' '),
            Node::Element(element) => keep(element, kept, text),
            Node::Slot(slot) => keep_content(&slot.body, kept, text),
            Node::Quote { .. } | Node::Rule(_) => {}
        }
    }
}

/// Notes the elements of a tree that `aggregate` says take their text from
/// the common tree ([`Hidden::common`]).
fn common(element: &Element, aggregate: &dyn Fn(&Element) -> bool, out: &mut HashSet<SourceRef>) {
    if aggregate(element) {
        out.insert(source_ref(element.span));
    }
    fn walk(content: &Content, aggregate: &dyn Fn(&Element) -> bool, out: &mut HashSet<SourceRef>) {
        for node in content.nodes() {
            match node {
                Node::Element(inner) => common(inner, aggregate, out),
                Node::Slot(slot) => walk(&slot.body, aggregate, out),
                _ => {}
            }
        }
    }
    for inner in contents(element) {
        walk(inner, aggregate, out);
    }
}

/// Whether an element's text stands apart from the text around it, as a
/// block's does: an inline element, such as emphasis, may be part of a
/// word.
fn apart(element: &Element) -> bool {
    element.kind != ElementKind::Inline
}

/// The content an element holds: its content fields, and the content in
/// its arrays and dictionaries, in order.
fn contents(element: &Element) -> Vec<&Content> {
    fn walk<'a>(value: &'a Value, found: &mut ContentFinder, out: &mut Vec<&'a Content>) {
        match value {
            Value::Content(content) => out.push(content),
            // A list or dictionary without content is not walked, as its
            // shared parts could take exponential time (#491).
            _ if !found.holds(value) => {}
            Value::Array(items) => items.iter().for_each(|item| walk(item, found, out)),
            Value::Dict(dict) => dict.iter().for_each(|(_, item)| walk(item, found, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    let mut found = ContentFinder::default();
    for (key, field) in element.fields.iter() {
        // Style values hold no content a document shows (D-735-1).
        if !holds_style_values(element, key) {
            walk(field, &mut found, &mut out);
        }
    }
    out
}

/// The fields a built-in element shows other than as content whose text
/// the search looks for: a code block's text, a formula's tree and LaTeX
/// source, an image's description, a link's address. Select leaves them
/// out with the rest of [`replaced_field_names`]
/// ([`folio_core::variants::select`]).
fn shown_field_names(element: &Element) -> &'static [&'static str] {
    if element.name.namespace.is_some() {
        return &[];
    }
    match element.name.name.as_str() {
        "raw" => &["text"],
        "math" => &["tree", "tex"],
        "image" | "icon" => &["alt"],
        "link" => &["dest"],
        _ => &[],
    }
}

/// The fields a built-in element shows other than as content that Select
/// leaves out with its content ([`shown_field_names`], an image's file, and
/// the value of a number or a date a script shows, whose text its body
/// holds for the search, in the document's language), by which an element
/// kept as a space or a placeholder is emptied.
fn replaced_field_names(element: &Element) -> &'static [&'static str] {
    if element.name.namespace.is_some() {
        return &[];
    }
    match element.name.name.as_str() {
        "image" | "icon" => &["path", "alt"],
        "script-number" | "script-date" => &["value"],
        _ => shown_field_names(element),
    }
}

/// Writes the text of the fields an element shows other than as content:
/// those of a built-in element ([`shown_field_names`]), a formula as its
/// reading, and every string field of a component's element, which its
/// template may show, but those in `withheld`.
fn shown_fields(element: &Element, withheld: &[Name], text: &mut String) {
    if element.name.namespace.is_some() {
        for (key, value) in element.fields.iter() {
            let hidden = withheld.iter().any(|name| name.as_str() == key.as_str());
            if matches!(value, Value::Str(_)) && !hidden {
                shown_field(Some(value), text);
            }
        }
        return;
    }
    for &field in shown_field_names(element) {
        shown_field(element.field(field), text);
    }
}

/// Writes the text of one such field.
fn shown_field(value: Option<&Value>, text: &mut String) {
    match value {
        Some(Value::Str(s)) => {
            text.push(' ');
            text.push_str(s);
            text.push(' ');
        }
        Some(Value::Math(formula)) => {
            text.push(' ');
            text.push_str(&formula.reading(&Default::default()));
            text.push(' ');
        }
        _ => {}
    }
}

/// The leaks found, as diagnostics, one for each hidden node.
struct Found<'a> {
    variant: EcoString,
    /// What the output is called in a message: `PDF`, `PowerPoint file`.
    file: &'static str,
    reported: HashSet<(Span, &'static str, EcoString)>,
    diagnostics: EcoVec<Diagnostic>,
    /// The text of the pages that provenance traces to what the variant
    /// shows ([`shows`]), which the text search counts as shown.
    drawn: String,
    /// The project whose sources a `leak-text` error is narrowed in to
    /// the words it quotes; with none, it is not (#678). Its sources are
    /// read only when an error is reported.
    files: Option<(&'a dyn Db, Project)>,
    /// What a live presentation sends that the boxes checked are of (`a
    /// slide`, `a frame of an animation`), which messages name in place of
    /// a page.
    sending: &'static str,
}

impl<'a> Found<'a> {
    fn new(variant: Option<&str>) -> Self {
        Self::of(variant, "PDF")
    }

    /// What is found in an output called `file` in messages.
    fn of(variant: Option<&str>, file: &'static str) -> Self {
        Self {
            file,
            variant: match variant {
                Some(name) => eco_format!("variant `{name}`"),
                None => "the document".into(),
            },
            reported: HashSet::new(),
            diagnostics: EcoVec::new(),
            drawn: String::new(),
            files: None,
            sending: "a page",
        }
    }

    /// Reports that an item of `what` came from the hidden node `at`.
    fn provenance(&mut self, at: Span, what: &'static str) {
        // In a live presentation, once for each kind of box sent.
        if !self.reported.insert((at, LEAK, self.sending.into())) {
            return;
        }
        // A PowerPoint file's boxes and text of a page are pictures on
        // its slides, a Word document's pictures in it.
        let what: EcoString = match self.file {
            "PDF" => what.into(),
            "Word document" => what
                .replace("on a page", "in a picture in the document")
                .replace("of a page", "of a picture in the document")
                .into(),
            LIVE => what
                .replace("a page", self.sending)
                .replace("an image", &format!("an image on {}", self.sending))
                .into(),
            _ => what
                .replace("on a page", "in a picture on a slide")
                .replace("of a page", "of a picture on a slide")
                .into(),
        };
        let message = eco_format!(
            "content that {} does not show reaches its {}, in {what}",
            self.variant,
            self.file
        );
        self.diagnostics.push(
            Diagnostic::error(at, message)
                .with_code(LEAK)
                .with_hint("this is a bug in Folio or in a component; please report it"),
        );
    }

    /// Reports that the bytes `quote` of a hidden passage, the words
    /// `words`, are in the PDF; `cut` says whether the quote leaves words
    /// out ([`quoted`]). The error is at the node of the first letter or
    /// digit quoted (#548), narrowed to the quoted words in it where the
    /// node's source is its text (#678), with the hidden instance that
    /// hides it as a related span where that is elsewhere.
    fn text(&mut self, passage: &Passage, quote: Range<usize>, words: &str, cut: bool) {
        let mark = passage.mark_at(quote.start);
        if !self.reported.insert((mark.node, LEAK_TEXT, words.into())) {
            return;
        }
        let at = self.narrow(passage, mark, quote);
        let message = eco_format!(
            "text that {} does not show is in its {}: \u{201c}{words}\u{201d}",
            self.variant,
            self.file
        );
        let mut diagnostic = Diagnostic::error(at, message)
            .with_code(LEAK_TEXT)
            .with_hint(if cut {
                "if this text may appear, add the whole passage it quotes the start of to \
                 `[leaks] allow` in folio.toml"
            } else {
                "if this text may appear, add it to `[leaks] allow` in folio.toml"
            });
        if self.elsewhere(mark.instance, mark.node) {
            diagnostic = diagnostic.with_related(
                mark.instance,
                eco_format!("{} does not show this, which holds the text", self.variant),
            );
        }
        self.diagnostics.push(diagnostic);
    }

    /// The bytes `quote` of a passage as a span: those of the text node of
    /// `mark` that the quote starts in, up to the node's end, where the
    /// node's source is its text ([`folio_core::span_map::text_range`]);
    /// else the node of `mark` whole.
    fn narrow(&self, passage: &Passage, mark: Mark, quote: Range<usize>) -> DiagSpan {
        let whole = DiagSpan::from(mark.node);
        let Some(end) = mark.end else {
            return whole;
        };
        let Some(source) = self.source(mark.node) else {
            return whole;
        };
        let to = quote.end.min(end);
        let Some(mut part) = passage.text.get(quote.start..to) else {
            return whole;
        };
        // A quote that runs on past the node ends at its last letter or
        // digit in it.
        if to < quote.end {
            part = part.trim_end_matches(|c: char| !c.is_alphanumeric());
        }
        let part = quote.start - mark.start..quote.start - mark.start + part.len();
        let narrowed = (|| {
            let node = source.find(mark.node)?.range();
            let bytes = text_range(&source, mark.node, part)?;
            if bytes == node {
                return None;
            }
            let sub = SubRange::new(bytes.start - node.start, bytes.end - node.start)?;
            Some(DiagSpan::from_span(mark.node, Some(sub)))
        })();
        narrowed.unwrap_or(whole)
    }

    /// Whether the hidden instance `instance` is elsewhere than `node`,
    /// as where the node is in a `#let` that the instance uses: its source
    /// does not hold the node's. An instance made in a closure, as by a
    /// helper that wraps its argument in an answer, is not named: its span
    /// is the helper's, the same for every answer it makes, and the text
    /// is where the helper is called.
    fn elsewhere(&self, instance: Span, node: Span) -> bool {
        if instance.is_detached() || instance == node {
            return false;
        }
        let Some(outer) = self.source(instance) else {
            return false;
        };
        let Some(made) = outer.find(instance) else {
            return false;
        };
        let mut up = made.parent();
        while let Some(parent) = up {
            if parent.kind() == SyntaxKind::Closure {
                return false;
            }
            up = parent.parent();
        }
        if instance.id() != node.id() {
            return true;
        }
        let Some(inner) = outer.find(node) else {
            return false;
        };
        let (outer, inner) = (made.range(), inner.range());
        !(outer.start <= inner.start && inner.end <= outer.end)
    }

    /// The source of the file that `span` points into, when the project is
    /// known and has it.
    fn source(&self, span: Span) -> Option<Source> {
        let (db, project) = self.files?;
        let id = span.id()?;
        project
            .sources(db)
            .values()
            .map(|file| file.source(db))
            .find(|source| source.id() == id)
            .cloned()
    }
}

/// Whether an element is a rendering that a live region's overflow check
/// measures, which no build draws (SPEC §10.6).
fn is_check(element: &Element) -> bool {
    element.name.namespace.is_none()
        && element.name.name.as_str() == "live-rendering"
        && element.field("check").is_some()
}

/// Whether an element is the rendering of a live region's small
/// multiples (`live-static: grid`, SPEC §10.6).
fn is_grid(element: &Element) -> bool {
    element.name.namespace.is_none()
        && element.name.name.as_str() == "live-rendering"
        && matches!(element.field("grid"), Some(Value::Bool(true)))
}

/// Checks the provenance of everything the PDF writer is given.
fn provenance(hidden: &Hidden, document: &Document<'_>, found: &mut Found<'_>) {
    let instance = |location: Location| -> Option<Span> {
        (location != Location::DETACHED && hidden.locations.contains(&location))
            .then(|| span(location.source))
    };
    let node = |source: SourceRef| -> Option<Span> {
        (!source.is_detached() && hidden.sources.contains(&source)).then(|| span(source))
    };
    // What is drawn from the fields of an instance that a space or a
    // placeholder emptied (#564): the glyphs in its box, or of its
    // instance, that come from a node the variant does not show, as a
    // formula's do (a placeholder's text stands for the element, and a
    // marker set in its box for the item it numbers, both shown), its
    // images and its alternate description.
    let emptied = |location: Location| -> Option<Span> {
        (location != Location::DETACHED && hidden.emptied.contains(&location))
            .then(|| span(location.source))
    };
    let shown = |source: SourceRef| hidden.shown_sources.contains(&source);
    let follow = RefCell::new(Follow::default());
    let shows = |glyph: &folio_component::Glyph, text: &str| {
        shows(hidden, &mut follow.borrow_mut(), glyph, text)
    };
    let check = Check {
        shown: &shown,
        shows: &shows,
        instance: &instance,
        node: &node,
        emptied: &emptied,
    };
    for page in &document.pages {
        fragment(page, &check, None, false, found);
        // Pages are apart: no run of shown text crosses from one to the
        // next.
        found.drawn.push(GAP);
    }
    tag(document.structure, &check, found);
    for destination in &document.navigation.destinations {
        if let Some(at) = instance(destination.location) {
            found.provenance(at, "a named destination");
        } else if hidden.replaced.contains(&destination.location)
            || hidden.replaced_labels.contains(&destination.name)
        {
            found.provenance(
                span(destination.location.source),
                "the name of a named destination",
            );
        }
    }
    for link in &document.navigation.links {
        if let Some(at) = node(link.source) {
            found.provenance(at, "a link");
        } else if link
            .target
            .as_ref()
            .and_then(folio_pdf::LinkTarget::destination)
            .is_some_and(|name| hidden.replaced_labels.contains(name))
        {
            found.provenance(span(link.source), "the destination of a link");
        }
    }
    for Provenance { source, location } in &document.info.provenance {
        if let Some(at) = instance(*location).or_else(|| node(*source)) {
            found.provenance(at, "the document's metadata");
        }
    }
}

/// What [`provenance`] asks of each item: whether an instance, a source
/// node or an emptied instance is hidden, and where to report it.
struct Check<'a> {
    shown: &'a dyn Fn(SourceRef) -> bool,
    /// The text a glyph draws that the variant shows ([`shows`]).
    shows: &'a dyn Fn(&folio_component::Glyph, &str) -> Option<EcoString>,
    instance: &'a dyn Fn(Location) -> Option<Span>,
    node: &'a dyn Fn(SourceRef) -> Option<Span>,
    emptied: &'a dyn Fn(Location) -> Option<Span>,
}

/// Checks a fragment and what it holds; `inside` is the emptied instance
/// whose box holds it, if any, and `in_hidden` whether a hidden box holds
/// it.
fn fragment(
    fragment: &folio_component::Fragment,
    check: &Check<'_>,
    inside: Option<Location>,
    in_hidden: bool,
    found: &mut Found<'_>,
) {
    let Check {
        shown,
        shows,
        instance,
        node,
        emptied,
    } = check;
    // A hidden box's text is not shown, whatever its glyphs name.
    let mut in_hidden = in_hidden;
    if let Some(at) = instance(fragment.location()) {
        found.provenance(at, "a box on a page");
        in_hidden = true;
    }
    let inside = emptied(fragment.location())
        .map(|_| fragment.location())
        .or(inside);
    // The baseline of the last run: the runs of one line, split by style
    // or font, join without a space, as a word may run across them.
    let mut baseline = None;
    for (at, item) in &fragment.items {
        match item {
            FragmentItem::Group(inner) => {
                self::fragment(inner, check, inside, in_hidden, found);
                // What follows a box starts a word of its own.
                baseline = None;
            }
            FragmentItem::Text(run) => {
                if baseline != Some(at.y) {
                    found.drawn.push(' ');
                }
                baseline = Some(at.y);
                let mut clusters: HashSet<&Range<u32>> = HashSet::new();
                for (i, glyph) in run.glyphs.iter().enumerate() {
                    // The glyphs of one cluster share its text, which counts
                    // once, as the PDF's text does, in whatever order they
                    // stand.
                    let repeated = !clusters.insert(&glyph.range);
                    let text = if repeated {
                        ""
                    } else {
                        run.text
                            .get(glyph.range.start as usize..glyph.range.end as usize)
                            .unwrap_or_default()
                    };
                    let at = instance(run.instance(i))
                        .or_else(|| node(glyph.source.0))
                        .or_else(|| {
                            let of = emptied(run.instance(i))
                                .map(|_| run.instance(i))
                                .or(inside)?;
                            let source = glyph.source.0;
                            (!source.is_detached() && !shown(source)).then(|| span(of.source))
                        });
                    let shown = match at {
                        Some(at) => {
                            found.provenance(at, "the text of a page");
                            None
                        }
                        None if !in_hidden
                            && inside.is_none()
                            && emptied(run.instance(i)).is_none() =>
                        {
                            shows(glyph, text)
                        }
                        None => None,
                    };
                    match shown {
                        Some(text) => found.drawn.push_str(&text),
                        // What is not shown splits the shown text around it.
                        None => found.drawn.push(GAP),
                    }
                }
            }
            FragmentItem::Shape { source, .. } => {
                // A formula's rules, as its glyphs.
                let at = node(*source).or_else(|| {
                    let of = inside?;
                    (!source.is_detached() && !shown(*source)).then(|| span(of.source))
                });
                if let Some(at) = at {
                    found.provenance(at, "a shape on a page");
                }
            }
            FragmentItem::Object(object) => {
                if let Some(at) = instance(object.location) {
                    found.provenance(at, "an object on a page");
                }
            }
            FragmentItem::Image(image) => {
                if let Some(at) = instance(image.location).or_else(|| emptied(image.location)) {
                    found.provenance(at, "an image");
                }
            }
            // A kind of item added to the interface later must be checked
            // here before any stage makes it: the check never passes what
            // it cannot see.
            _ => unreachable!("the leak check does not know this kind of item"),
        }
    }
}

fn tag(tag: &Tag, check: &Check<'_>, found: &mut Found<'_>) {
    let location = Location {
        source: tag.source,
        instance: tag.instance,
    };
    let described = matches!(tag.role, folio_pdf::Role::Figure | folio_pdf::Role::Formula)
        && tag.text.is_some();
    if let Some(at) = (check.instance)(location) {
        let what = match tag.role {
            folio_pdf::Role::Heading => "a bookmark and a structure element",
            _ if described => "an alternate description",
            _ => "a structure element",
        };
        found.provenance(at, what);
    } else if described && let Some(at) = (check.emptied)(location) {
        found.provenance(at, "an alternate description");
    }
    for child in &tag.children {
        self::tag(child, check, found);
    }
}

/// What splits the text a variant shows where something it does not show,
/// or a page break, stands between: no run of shown text crosses it.
const GAP: char = '\u{0}';

/// The parts of the texts of a shown text node with several texts (a
/// loop's) that the bytes a glyph names hold, compared as [`fold`] gives
/// them, by node and bytes: worked out once for each, as the glyphs of the
/// loop's instances name the same.
type Parts = HashMap<(SourceRef, Range<u32>), HashMap<String, Vec<usize>>>;

/// What [`shows`] follows from glyph to glyph: the parts of the nodes'
/// texts it has worked out, and the texts of the node the last glyph came
/// from that its glyphs so far match, so that an instance's glyphs follow
/// one text, and letters of different texts at the same places do not
/// make a text the variant never shows.
#[derive(Default)]
struct Follow {
    parts: Parts,
    current: Option<(SourceRef, Vec<usize>)>,
}

/// The text a glyph draws that the variant shows, which the text search
/// counts as shown (SPEC §6.4), given that provenance traced it to nothing
/// hidden:
///
/// - for a glyph from a text node the variant shows, its text where it is
///   the bytes it names of one of that node's texts, or for a glyph that
///   runs across two nodes, the part of the first;
/// - for a glyph from another node the variant shows, such as the element
///   of a reference, a list item's marker or a template's words, its text,
///   which the variant generates;
/// - for any other glyph, none, unless it draws no letter or digit: a
///   space stands as a space, and a mark as nothing.
fn shows(
    hidden: &Hidden,
    follow: &mut Follow,
    glyph: &folio_component::Glyph,
    text: &str,
) -> Option<EcoString> {
    // A space or a mark holds no letter or digit of anything hidden: a
    // space parts words, and a mark, as in `1(a)` or `Newton's`, does not.
    if !text.chars().any(char::is_alphanumeric) {
        let space = !text.is_empty() && text.chars().all(char::is_whitespace);
        return Some(if space { " " } else { "" }.into());
    }
    let (source, range) = &glyph.source;
    let current = follow.current.take();
    if source.is_detached() || hidden.common.contains(source) {
        return None;
    }
    let Some(texts) = hidden.shown_texts.get(source) else {
        return hidden.shown_sources.contains(source).then(|| text.into());
    };
    fn bytes<'a>(t: &'a str, range: &Range<u32>) -> Option<&'a str> {
        t.get(range.start as usize..range.end as usize)
    }
    // The part of a text that the glyph names, as [`fold`] gives it; a
    // range past the node's text stands for the whole node.
    let part = |t: &EcoString| fold(bytes(t, range).unwrap_or(t));
    // Most nodes have one text: compared directly, with nothing kept, and
    // first as bytes.
    if let [t] = texts.as_slice() {
        if bytes(t, range) == Some(text) {
            return Some(text.into());
        }
        let part = part(t);
        let drawn = fold(text);
        return if drawn == part {
            Some(text.into())
        } else {
            // A glyph that runs across two nodes, as a ligature, names the
            // part of the first; the rest is the next node's, which may be
            // hidden.
            (!part.is_empty() && drawn.starts_with(&part)).then(|| part.into())
        };
    }
    // A node with several texts, as a loop's: the texts whose part the
    // glyph draws, among those the instance's glyphs so far match. A glyph
    // that names the node's first bytes starts an instance.
    let parts = follow
        .parts
        .entry((*source, range.clone()))
        .or_insert_with(|| {
            let mut parts: HashMap<String, Vec<usize>> = HashMap::new();
            for (i, t) in texts.iter().enumerate() {
                parts.entry(part(t)).or_default().push(i);
            }
            parts
        });
    let drawn = fold(text);
    let (shown, matching): (EcoString, Vec<usize>) = match parts.get(&drawn) {
        Some(matching) => (text.into(), matching.clone()),
        None => {
            // A ligature into the next node: its longest part here.
            let mut first: Vec<(&String, &Vec<usize>)> = parts
                .iter()
                .filter(|(p, _)| !p.is_empty() && drawn.starts_with(p.as_str()))
                .collect();
            first.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then(a.0.cmp(b.0)));
            let (p, matching) = first.first()?;
            (p.as_str().into(), (*matching).clone())
        }
    };
    let matching: Vec<usize> = match current {
        Some((of, before)) if of == *source && range.start > 0 => matching
            .into_iter()
            .filter(|i| before.contains(i))
            .collect(),
        _ => matching,
    };
    if matching.is_empty() {
        return None;
    }
    follow.current = Some((*source, matching));
    Some(shown)
}

/// Text as [`normalise`] gives it, with case folded so that a capital that
/// is two letters in lower case (`ß` set in capitals as `SS`) compares
/// equal.
fn fold(text: &str) -> String {
    normalise(&text.to_uppercase())
}

/// Searches the text of a PDF for the text the variant does not show.
/// `allow` holds text that may appear, normalised ([`normalise`]).
fn search(hidden: &Hidden, extracted: &Extracted, allow: &[String], found: &mut Found<'_>) {
    search_in(hidden, &extracted.pages, &extracted.strings, allow, found);
}

/// Searches the text of an output, its pages and its strings, for the
/// text the variant does not show; `allow` as for [`search`].
fn search_in(
    hidden: &Hidden,
    pages: &[String],
    strings: &[String],
    allow: &[String],
    found: &mut Found<'_>,
) {
    // Each hidden passage: its words as written, and as compared (words
    // with no letter or digit left out), its compared characters, and
    // where each word starts in them.
    struct Searched<'a> {
        of: &'a Passage,
        written: Vec<&'a str>,
        /// Where each written word starts in the passage's text, by byte.
        offsets: Vec<usize>,
        compared: Vec<String>,
        starts: Vec<usize>,
        all: Vec<char>,
    }
    let passages: Vec<Searched<'_>> = hidden
        .passages
        .iter()
        .map(|passage| {
            let (offsets, written): (Vec<usize>, Vec<&str>) = words_at(&passage.text)
                .filter(|(_, w)| w.chars().any(char::is_alphanumeric))
                .unzip();
            let compared: Vec<String> = written.iter().map(|w| normalise(w)).collect();
            let mut starts = Vec::with_capacity(compared.len());
            let mut all: Vec<char> = Vec::new();
            for word in &compared {
                starts.push(all.len());
                all.extend(word.chars());
            }
            Searched {
                of: passage,
                written,
                offsets,
                compared,
                starts,
                all,
            }
        })
        .collect();
    // The windows of the passages, which the output's and the shown text's
    // are looked up among: the passages are short, and the texts long.
    let mut char_windows = Windows::default();
    let mut word_windows = Windows::default();
    for p in &passages {
        for w in p.all.windows(CHARS) {
            char_windows.add(w);
        }
        let hashes: Vec<u64> = p.compared.iter().map(|w| word_hash(w)).collect();
        for (w, h) in p.compared.windows(WORDS).zip(hashes.windows(WORDS)) {
            word_windows.add_hashed(w, h);
        }
    }
    // Which of them the output holds: its characters, with text of
    // different pages and strings kept apart, and its runs of six words.
    let mut output = Matched::default();
    // The output's parts as compared, with where their words start and
    // end, in which a match is looked for as whole words (D-549-1).
    let mut compared: Vec<OutputPart> = Vec::new();
    for part in pages.iter().chain(strings) {
        let words = words(part);
        let mut text = String::new();
        let mut bounds = vec![0];
        for word in &words {
            text.push_str(word);
            bounds.push(text.len());
        }
        let chars: Vec<char> = text.chars().collect();
        char_windows.scan(&chars, &mut output.chars);
        compared.push(OutputPart { text, bounds });
        word_windows.scan_words(&words, &mut output.words);
    }
    // Which of them the variant shows, which is no leak wherever it
    // appears: its nodes' text, and the text of its pages that provenance
    // traces to what it shows, which holds the text it generates
    // (references, markers, template words, outline and bibliography
    // entries) where it stands among the rest (#570). Its parts apart, as
    // the output's are.
    let mut shown = Matched::default();
    for part in hidden.shown.split(GAP).chain(found.drawn.split(GAP)) {
        if !output.chars.is_empty() {
            let chars: Vec<char> = normalise(part).chars().collect();
            char_windows.scan(&chars, &mut shown.chars);
        }
        if !output.words.is_empty() {
            word_windows.scan_words(&words(part), &mut shown.words);
        }
    }
    let allowed = |text: &str| allow.iter().any(|a| a.contains(text));

    // Whether the output holds a text, starting at the start of a word of
    // its own where `left`, and ending at the end of one where `right`:
    // worked out once for each, as passages repeat.
    let mut held: HashMap<(String, bool, bool), bool> = HashMap::new();
    let mut holds = |text: String, left: bool, right: bool| -> bool {
        *held
            .entry((text, left, right))
            .or_insert_with_key(|(text, left, right)| {
                compared.iter().any(|part| part.holds(text, *left, *right))
            })
    };

    for p in &passages {
        // Where the word `k` ends in the compared characters.
        let end = |k: usize| p.starts.get(k + 1).copied().unwrap_or(p.all.len());
        let text = |from: usize, to: usize| -> String { p.all[from..to].iter().collect() };
        // The words that hold the characters `from..to`, as the first and
        // the last word's index.
        let edges = |from: usize, to: usize| {
            let first = p.starts.partition_point(|&s| s <= from).saturating_sub(1);
            let last = p.starts.partition_point(|&s| s < to).saturating_sub(1);
            (first, last)
        };
        // The words `a..=b` less those at the edges that `drop` says, where
        // what is left still holds a match: whole words, at least `CHARS`
        // letters and digits.
        let trim = |a: usize, b: usize, drop: (bool, bool)| -> Option<(usize, usize)> {
            let a = a + usize::from(drop.0);
            let b = b.checked_sub(usize::from(drop.1))?;
            (a <= b && end(b) - p.starts[a] >= CHARS).then_some((a, b))
        };
        // A match of the characters `from..to` as whole words (D-549-1):
        // the words that hold it, less a word at either edge that the
        // output does not hold whole there, as when the letter before an
        // allowed phrase happens to match, or a word ends another of the
        // output's, as long as what is left is a match itself.
        let mut whole = |from: usize, to: usize| -> (usize, usize) {
            let (first, last) = edges(from, to);
            // Where no word can be left out, as in a run of text without
            // spaces, the output need not be looked through.
            if trim(first, last, (true, false)).is_none()
                && trim(first, last, (false, true)).is_none()
            {
                return (first, last);
            }
            let left = !holds(text(p.starts[first], to), true, false);
            let right = !holds(text(from, end(last)), false, true);
            [(left, right), (left, false), (false, right)]
                .into_iter()
                .find_map(|drop| trim(first, last, drop))
                .unwrap_or((first, last))
        };
        let words = |(a, b): (usize, usize)| text(p.starts[a], end(b));
        // Whether the characters `from..to` are a leak: the output holds
        // them, the variant does not show them, and no allowed phrase
        // holds them as whole words ([`whole`]). Where no phrase holds any
        // of the words they can be taken as, the output is not looked
        // through again.
        let mut leaks = |from: usize, to: usize| -> bool {
            let key = text(from, to);
            if !output.chars.contains(&key) || shown.chars.contains(&key) {
                return false;
            }
            let (first, last) = edges(from, to);
            let mut could = [(false, false), (true, false), (false, true), (true, true)]
                .into_iter()
                .filter_map(|drop| trim(first, last, drop));
            if !could.any(|range| allowed(&words(range))) {
                return true;
            }
            !allowed(&words(whole(from, to)))
        };
        // Any 30 letters and digits in a row, taken as whole words, quoted
        // with the matches that follow it without a break, so that a
        // phrase that covers the words quoted allows each of them: from
        // the first word any of them starts at to the last any ends at,
        // which only those that touch the first or the last word they
        // touch together can widen.
        let mut run: Option<(usize, usize)> = None;
        for i in 0..p.all.len().saturating_sub(CHARS - 1) {
            if leaks(i, i + CHARS) {
                run.get_or_insert((i, i)).1 = i;
            } else if run.is_some() {
                break;
            }
        }
        let hit = run.map(|(i, j)| {
            let window = |k: usize| (k, k + CHARS);
            let (first, _) = edges(i, i + CHARS);
            let (_, last) = edges(j, j + CHARS);
            let a = (i..=j)
                .map(window)
                .take_while(|&(f, t)| edges(f, t).0 == first)
                .map(|(f, t)| whole(f, t).0)
                .min()
                .unwrap_or(first);
            let b = (i..=j)
                .rev()
                .map(window)
                .take_while(|&(f, t)| edges(f, t).1 == last)
                .map(|(f, t)| whole(f, t).1)
                .max()
                .unwrap_or(last);
            (a, b)
        });
        // Any six whole words in a row, quoted in the same way, and with
        // a match of letters that shares words with them, as one.
        let six = |i: usize| {
            let w = &p.compared[i..i + WORDS];
            let key = w.join(" ");
            output.words.contains(&key) && !shown.words.contains(&key) && !allowed(&w.concat())
        };
        let count = p.compared.len().saturating_sub(WORDS - 1);
        let words_hit = (0..count).find(|&i| six(i)).map(|i| {
            let last = (i..count).take_while(|&j| six(j)).last().unwrap_or(i);
            (i, last + WORDS - 1)
        });
        let (hit, words_hit) = match (hit, words_hit) {
            (Some((a, b)), Some((c, d))) if a <= d && c <= b => (Some((a.min(c), b.max(d))), None),
            other => other,
        };
        // Each at the node of the first letter or digit it quotes (#548),
        // narrowed to the words it quotes, up to the last quoted (#678).
        for (a, b) in hit.into_iter().chain(words_hit) {
            let words = &p.written[a..=b];
            let quoted_words = &words[..words.len().min(QUOTED)];
            let first = quoted_words[0].find(char::is_alphanumeric).unwrap_or(0);
            let last = quoted_words[quoted_words.len() - 1];
            let end = last
                .char_indices()
                .rfind(|(_, c)| c.is_alphanumeric())
                .map_or(last.len(), |(i, c)| i + c.len_utf8());
            let quote = p.offsets[a] + first..p.offsets[a + quoted_words.len() - 1] + end;
            found.text(p.of, quote, &quoted(words), words.len() > QUOTED);
        }
    }
}

/// How many words of a match an error quotes at most.
const QUOTED: usize = 12;

/// The words an error quotes: those of the match, up to [`QUOTED`], with an
/// ellipsis where there are more.
fn quoted(words: &[&str]) -> String {
    let mut quote = words[..words.len().min(QUOTED)].join(" ");
    if words.len() > QUOTED {
        quote.push_str(" \u{2026}");
    }
    quote
}

/// A part of the output as the text search compares it: its letters and
/// digits, and where its words start and end in them, by byte.
struct OutputPart {
    text: String,
    /// In order, as they are written.
    bounds: Vec<usize>,
}

impl OutputPart {
    /// Whether the part holds `text`, starting at the start of a word
    /// where `left`, and ending at the end of one where `right`.
    fn holds(&self, text: &str, left: bool, right: bool) -> bool {
        let mut from = 0;
        while let Some(at) = self.text[from..].find(text) {
            let start = from + at;
            let bound = |at: usize| self.bounds.binary_search(&at).is_ok();
            if (!left || bound(start)) && (!right || bound(start + text.len())) {
                return true;
            }
            // Matches may overlap: look again from the next character.
            from = start + self.text[start..].chars().next().map_or(1, char::len_utf8);
        }
        false
    }
}

/// The words of a text split at whitespace, as [`str::split_whitespace`]
/// gives them, each with the byte it starts at.
fn words_at(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut rest = text.char_indices().peekable();
    std::iter::from_fn(move || {
        while rest.next_if(|(_, c)| c.is_whitespace()).is_some() {}
        let (start, _) = rest.next()?;
        let mut end = text.len();
        while let Some(&(i, c)) = rest.peek() {
            if c.is_whitespace() {
                end = i;
                break;
            }
            rest.next();
        }
        Some((start, &text[start..end]))
    })
}

/// The windows of hidden passages found in a text: runs of characters,
/// and runs of words joined by spaces.
#[derive(Default)]
struct Matched {
    chars: HashSet<String>,
    words: HashSet<String>,
}

/// The windows of the hidden passages, by a hash that a text's windows are
/// rolled into one character or word at a time, so that a long text is
/// looked through without hashing each of its windows whole. A hash is
/// only a lead: a window is found where its characters or words are equal.
#[derive(Default)]
struct Windows {
    chars: HashMap<u64, Vec<String>>,
    words: HashMap<u64, Vec<Vec<String>>>,
}

/// The base of the rolling hashes.
const BASE: u64 = 0x100_0000_01b3;

impl Windows {
    /// Adds a window of `CHARS` characters.
    fn add(&mut self, window: &[char]) {
        let key: String = window.iter().collect();
        let list = self.chars.entry(roll(window)).or_default();
        if !list.contains(&key) {
            list.push(key);
        }
    }

    /// Adds a window of `WORDS` words, with their hashes.
    fn add_hashed(&mut self, window: &[String], hashes: &[u64]) {
        let list = self.words.entry(roll_hashes(hashes)).or_default();
        if !list.iter().any(|w| w == window) {
            list.push(window.to_vec());
        }
    }

    /// Notes the windows of characters that `text` holds.
    fn scan(&self, text: &[char], seen: &mut HashSet<String>) {
        if self.chars.is_empty() || text.len() < CHARS {
            return;
        }
        let top = BASE.wrapping_pow(CHARS as u32 - 1);
        let mut hash = roll(&text[..CHARS]);
        for i in 0..=text.len() - CHARS {
            if i > 0 {
                hash = hash
                    .wrapping_sub(u64::from(text[i - 1]).wrapping_mul(top))
                    .wrapping_mul(BASE)
                    .wrapping_add(u64::from(text[i + CHARS - 1]));
            }
            if let Some(list) = self.chars.get(&hash) {
                let window = &text[i..i + CHARS];
                for key in list {
                    if key.chars().eq(window.iter().copied()) {
                        seen.insert(key.clone());
                    }
                }
            }
        }
    }

    /// Notes the windows of words that `text`, a text's words, holds.
    fn scan_words(&self, text: &[String], seen: &mut HashSet<String>) {
        if self.words.is_empty() || text.len() < WORDS {
            return;
        }
        let hashes: Vec<u64> = text.iter().map(|w| word_hash(w)).collect();
        let top = BASE.wrapping_pow(WORDS as u32 - 1);
        let mut hash = roll_hashes(&hashes[..WORDS]);
        for i in 0..=text.len() - WORDS {
            if i > 0 {
                hash = hash
                    .wrapping_sub(hashes[i - 1].wrapping_mul(top))
                    .wrapping_mul(BASE)
                    .wrapping_add(hashes[i + WORDS - 1]);
            }
            if let Some(list) = self.words.get(&hash) {
                let window = &text[i..i + WORDS];
                if list.iter().any(|w| w == window) {
                    seen.insert(window.join(" "));
                }
            }
        }
    }
}

/// The polynomial hash of a window of characters.
fn roll(window: &[char]) -> u64 {
    roll_hashes(&window.iter().map(|&c| u64::from(c)).collect::<Vec<_>>())
}

/// The polynomial hash of a sequence of values.
fn roll_hashes(values: &[u64]) -> u64 {
    values
        .iter()
        .fold(0u64, |hash, &v| hash.wrapping_mul(BASE).wrapping_add(v))
}

/// A word's hash, the same in every run (FNV-1a), as a rolling hash's
/// values must be.
fn word_hash(word: &str) -> u64 {
    word.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, b| {
        (hash ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    })
}

/// The words of a text as the text search compares them: split at
/// whitespace, each [`normalise`]d, and those with no letter or digit left
/// out.
fn words(text: &str) -> Vec<String> {
    text.split_whitespace()
        .map(normalise)
        .filter(|w| !w.is_empty())
        .collect()
}

/// The runs of six words in a row of words, each joined by spaces.
#[cfg(test)]
fn six_words(words: &[String]) -> impl Iterator<Item = String> + '_ {
    words.windows(WORDS).map(|w| w.join(" "))
}

/// Text as the text search compares it: its letters and digits, in lower
/// case, without spaces, punctuation or marks, so that the way an output
/// breaks lines, hyphenates or spaces words does not matter.
pub(crate) fn normalise(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

#[cfg(test)]
mod tests {
    use folio_component::Name;
    use folio_core::layout::pages;
    use folio_pdf::Role;

    use super::*;
    use crate::World;

    const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                            compiler = \"0.0.0\"\nlang = \"en\"\n\
                            styles = [\"paper.fsty\"]\n\n\
                            [variants.exam]\ntargets = [\"pdf\"]\n\n\
                            [variants.markscheme]\ntargets = [\"pdf\"]\n\n\
                            [components]\nexam = {}\n";

    /// The answer the exam hides.
    const ANSWER: &str = "The speed is nineteen point six metres per second downwards";

    fn world() -> World {
        let mut world = World::new(MANIFEST).unwrap();
        world
            .set_source(
                "paper.fsty",
                "figure.answer { display: none; }\n\
                 @variant markscheme { figure.answer { display: block; } }\n",
            )
            .unwrap();
        world
            .set_source(
                "main.fol",
                &format!(
                    "#doc(title: [Forces])\n\n= Question one\n\n\
                     A ball is dropped from rest. Find its speed $v = g t$ after two seconds.\n\n\
                     #figure(class: \"answer\")[{ANSWER}.]\n"
                ),
            )
            .unwrap();
        world
    }

    /// The location of the first `figure` of an element's tree.
    fn figure(element: &Element) -> Option<Location> {
        if element.name.name.as_str() == "figure" {
            return Some(element.location);
        }
        element.fields.iter().find_map(|(_, value)| match value {
            Value::Content(content) => content.nodes().iter().find_map(|node| match node {
                Node::Element(inner) => figure(inner),
                _ => None,
            }),
            _ => None,
        })
    }

    /// Runs `test` on the exam build of [`world`], its hidden content,
    /// the location of the hidden answer, and the writer's input.
    fn exam(test: impl FnOnce(&dyn Db, Build<'_>, &Hidden, Location, PdfInputCopy)) {
        let world = world();
        let db = world.db();
        let variant = Name::new("exam").unwrap();
        let build = Build::new(db, world.project(), Target::Pdf, Some(variant));
        let hidden = Hidden::of(db, build).unwrap();
        let doc = document(db, build.project(db), build.variant(db).clone(), None)
            .as_ref()
            .unwrap();
        let answer = figure(&doc.root).unwrap();
        assert!(hidden.locations.contains(&answer));
        let input = pdf_input(db, build).clone().unwrap();
        test(db, build, &hidden, answer, input);
    }

    type PdfInputCopy = crate::pipeline::PdfInput;

    /// Runs `test` on the exam build of [`world`] as a PowerPoint file: its
    /// hidden content, the location of the hidden answer, its deck, and a
    /// shown text node's provenance as an id of the deck.
    fn deck_exam(
        test: impl FnOnce(&Hidden, Location, crate::pptx::Made, folio_ooxml::provenance::ProvenanceId),
    ) {
        let mut world = world();
        world
            .set_manifest(&MANIFEST.replace("[\"pdf\"]", "[\"pptx\"]"))
            .unwrap();
        world
            .set_source(
                "main.fol",
                &format!(
                    "#doc(title: [Forces])\n\n#slide[\n= Question one\n\n\
                     A ball is dropped from rest. #pause Find its speed after two seconds.\n\n\
                     #figure(class: \"answer\")[{ANSWER}.]\n\n#sidenote[Ask about air.]\n]\n"
                ),
            )
            .unwrap();
        world
            .set_source(
                "paper.fsty",
                "figure.answer { display: none; }\n\
                 @variant markscheme { figure.answer { display: block; } }\n\
                 sidenote { slide-role: notes; }\n",
            )
            .unwrap();
        let db = world.db();
        let variant = Name::new("exam").unwrap();
        let build = Build::new(db, world.project(), Target::Pptx, Some(variant));
        let hidden = Hidden::of(db, build).unwrap();
        let doc = document(db, build.project(db), build.variant(db).clone(), None)
            .as_ref()
            .unwrap();
        let answer = figure(&doc.root).unwrap();
        assert!(hidden.locations.contains(&answer));
        let made = crate::pipeline::pptx_made(db, build).clone().unwrap();
        // The first run's provenance, which the exam shows.
        let shown = made.deck.slides[0].body.as_ref().unwrap().paragraphs[0].runs[0].provenance;
        test(&hidden, answer, made, shown);
    }

    /// The leaks the PPTX check finds in a deck, written as it stands.
    fn deck_leaks(
        hidden: &Hidden,
        made: &crate::pptx::Made,
    ) -> Vec<(EcoString, Option<EcoString>)> {
        let written = made
            .deck
            .write(&folio_ooxml::ZipOptions::default())
            .unwrap();
        let mut found = Found::of(Some("exam"), "PowerPoint file");
        assert_eq!(
            check_deck(hidden, made, Some(&written.bytes), &[], &mut found),
            Some(0)
        );
        found
            .diagnostics
            .iter()
            .map(|d| (d.message.clone(), d.code.clone()))
            .collect()
    }

    /// A run of `text` with the provenance `id`.
    fn run(text: &str, id: folio_ooxml::provenance::ProvenanceId) -> folio_ooxml::deck::Paragraph {
        folio_ooxml::deck::Paragraph::new(vec![folio_ooxml::deck::DeckRun {
            text: text.into(),
            style: Default::default(),
            provenance: id,
        }])
    }

    #[test]
    fn a_deck_that_hides_its_answer_does_not_leak() {
        deck_exam(|hidden, _, made, _| {
            // Two steps, so two slides, and speaker notes.
            assert_eq!(made.deck.slides.len(), 2);
            assert!(made.deck.slides[0].notes.is_some());
            assert_eq!(deck_leaks(hidden, &made), vec![]);
        });
    }

    #[test]
    fn a_hidden_answer_in_speaker_notes_is_caught() {
        deck_exam(|hidden, answer, mut made, shown| {
            // Text that names a node the exam shows: the text search.
            let notes = made.deck.slides[0].notes.as_mut().unwrap();
            notes.paragraphs.push(run(ANSWER, shown));
            let found = deck_leaks(hidden, &made);
            assert_eq!(codes(&found), [LEAK_TEXT], "{found:?}");
            assert!(found[0].0.contains("in its PowerPoint file"), "{found:?}");
            // Text that names the hidden answer: provenance too.
            made.provenance.push((span(answer.source), answer));
            let id = folio_ooxml::provenance::ProvenanceId(made.provenance.len() as u32 - 1);
            let notes = made.deck.slides[0].notes.as_mut().unwrap();
            notes.paragraphs.pop();
            notes.paragraphs.push(run("Nothing like it", id));
            let found = deck_leaks(hidden, &made);
            assert_eq!(codes(&found), [LEAK], "{found:?}");
        });
    }

    #[test]
    fn a_hidden_answer_on_a_step_of_a_split_slide_is_caught() {
        deck_exam(|hidden, _, mut made, shown| {
            // The second step's slide only, its text hidden from view as
            // a step hides text: still in the file.
            let body = made.deck.slides[1].body.as_mut().unwrap();
            let mut paragraph = run(ANSWER, shown);
            paragraph.hidden = true;
            body.paragraphs.push(paragraph);
            let found = deck_leaks(hidden, &made);
            assert_eq!(codes(&found), [LEAK_TEXT], "{found:?}");
        });
    }

    #[test]
    fn a_hidden_answer_in_an_svg_picture_is_caught() {
        deck_exam(|hidden, answer, mut made, shown| {
            let svg = format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\">\
                 <text y=\"5\">{ANSWER}</text></svg>"
            );
            let picture = folio_ooxml::deck::DeckPicture {
                image: folio_ooxml::media::Image::Svg {
                    svg: svg.into_bytes(),
                    fallback: Vec::new().into(),
                },
                width: 12_700,
                height: 12_700,
                alt: "A diagram".into(),
                provenance: shown,
                clip: None,
            };
            let frame = folio_ooxml::deck::Frame {
                x: 0,
                y: 0,
                width: 12_700,
                height: 12_700,
            };
            made.deck.slides[0]
                .shapes
                .push(folio_ooxml::deck::Shape::Picture { frame, picture });
            let found = deck_leaks(hidden, &made);
            assert_eq!(codes(&found), [LEAK_TEXT], "{found:?}");
            // A box of the hidden answer drawn as a picture: provenance.
            made.deck.slides[0].shapes.pop();
            made.exported.push(
                folio_component::Fragment::new(folio_component::Size::zero()).with_location(answer),
            );
            let found = deck_leaks(hidden, &made);
            assert_eq!(codes(&found), [LEAK], "{found:?}");
        });
    }

    /// The leaks that provenance and the text search find in a build
    /// whose writer's input `input` is.
    fn leaks_of(
        db: &dyn Db,
        build: Build<'_>,
        hidden: &Hidden,
        input: &PdfInputCopy,
    ) -> Vec<(EcoString, Option<EcoString>)> {
        let pages = pages(db, build).as_ref().unwrap();
        let fonts = FontTable(fonts(db, build.project(db)));
        let document = input.document(pages, &fonts);
        let mut found = Found::new(Some("exam"));
        provenance(hidden, &document, &mut found);
        let written = folio_pdf::write(&document).unwrap();
        let extracted = folio_pdf::extract_text(&written.bytes).unwrap();
        search(hidden, &extracted, &[], &mut found);
        found
            .diagnostics
            .iter()
            .map(|d| (d.message.clone(), d.code.clone()))
            .collect()
    }

    fn codes(found: &[(EcoString, Option<EcoString>)]) -> Vec<&str> {
        let mut codes: Vec<&str> = found.iter().filter_map(|(_, c)| c.as_deref()).collect();
        codes.sort_unstable();
        codes
    }

    #[test]
    fn a_build_that_hides_its_answer_does_not_leak() {
        exam(|db, build, hidden, _, input| {
            assert_eq!(leaks_of(db, build, hidden, &input), vec![]);
            assert!(leaks(db, build).is_empty());
        });
    }

    /// The first node of a role in a structure.
    fn find(tag: &mut Tag, role: Role) -> Option<&mut Tag> {
        if tag.role == role {
            return Some(tag);
        }
        tag.children.iter_mut().find_map(|child| find(child, role))
    }

    /// The leaks provenance finds in a build whose writer's input `input`
    /// is.
    fn by_provenance(
        db: &dyn Db,
        build: Build<'_>,
        hidden: &Hidden,
        input: &PdfInputCopy,
    ) -> Vec<EcoString> {
        let pages = pages(db, build).as_ref().unwrap();
        let fonts = FontTable(fonts(db, build.project(db)));
        let mut found = Found::new(Some("exam"));
        provenance(hidden, &input.document(pages, &fonts), &mut found);
        found
            .diagnostics
            .iter()
            .map(|d| d.message.clone())
            .collect()
    }

    /// Runs `test` on the exam build of [`world`] as a Word document, its
    /// answer labelled `<speed>`: its hidden content, the location of the
    /// hidden answer, the document made and its text pieces, the file
    /// written from it and its provenance log, and the labels the exam
    /// does not show.
    fn docx_exam(
        test: impl FnOnce(
            &Hidden,
            Location,
            crate::docx::Made,
            &[crate::pptx::Piece],
            Vec<u8>,
            &folio_ooxml::provenance::ProvenanceLog,
            &HashMap<String, Span>,
        ),
    ) {
        let mut world = world();
        world
            .set_manifest(&MANIFEST.replace("[\"pdf\"]", "[\"docx\"]"))
            .unwrap();
        world
            .set_source(
                "main.fol",
                &format!(
                    "#doc(title: [Forces])\n\n= Question one\n\n\
                     A ball is dropped from rest. Find its speed after two seconds.\n\n\
                     #figure(class: \"answer\")[{ANSWER}.] <speed>\n\n\
                     #figure(class: \"answer\")[Twenty.] <2nd>\n"
                ),
            )
            .unwrap();
        let db = world.db();
        let variant = Name::new("exam").unwrap();
        let build = Build::new(db, world.project(), Target::Docx, Some(variant));
        let hidden = Hidden::of(db, build).unwrap();
        let doc = document(db, build.project(db), build.variant(db).clone(), None)
            .as_ref()
            .unwrap();
        let answer = figure(&doc.root).unwrap();
        assert!(hidden.locations.contains(&answer));
        let made = crate::pipeline::docx_made(db, build).clone().unwrap();
        let collected = folio_core::text::collect_text(db, build).as_ref().unwrap();
        let pieces = docx_pieces(collected);
        let written = made
            .docx
            .write(&folio_ooxml::ZipOptions::default())
            .unwrap();
        let labels = hidden_labels(db, build, &hidden);
        assert!(labels.contains_key("speed"), "{labels:?}");
        test(
            &hidden,
            answer,
            made,
            &pieces,
            written.bytes,
            &written.provenance,
            &labels,
        );
    }

    /// The leaks the DOCX check finds in a document and the file `bytes`.
    fn docx_leaks_in(
        hidden: &Hidden,
        made: &crate::docx::Made,
        pieces: &[crate::pptx::Piece],
        bytes: &[u8],
        log: &folio_ooxml::provenance::ProvenanceLog,
        labels: &HashMap<String, Span>,
    ) -> Vec<(EcoString, Option<EcoString>)> {
        let mut found = Found::of(Some("exam"), "Word document");
        let labels = || labels.clone();
        assert_eq!(
            check_docx(
                hidden,
                made,
                pieces,
                Some((bytes, log)),
                &[],
                &labels,
                &mut found
            ),
            Some(0)
        );
        found
            .diagnostics
            .iter()
            .map(|d| (d.message.clone(), d.code.clone()))
            .collect()
    }

    /// A package with its parts changed: `edit` given each part's name and
    /// text, which it may change, and `add`ed parts.
    fn repackaged(
        bytes: &[u8],
        edit: impl Fn(&str, String) -> String,
        add: &[(&str, &str)],
    ) -> Vec<u8> {
        use std::io::{Read, Write};
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
        let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        for i in 0..archive.len() {
            let mut file = archive.by_index(i).unwrap();
            let name = file.name().unwrap().into_owned();
            let mut data = Vec::new();
            file.read_to_end(&mut data).unwrap();
            let data = match String::from_utf8(data) {
                Ok(text) if name.ends_with(".xml") => edit(&name, text).into_bytes(),
                Ok(text) => text.into_bytes(),
                Err(e) => e.into_bytes(),
            };
            out.start_file(name, options).unwrap();
            out.write_all(&data).unwrap();
        }
        for (name, text) in add {
            out.start_file(*name, options).unwrap();
            out.write_all(text.as_bytes()).unwrap();
        }
        out.finish().unwrap().into_inner()
    }

    /// The document's body with `xml` added at its end.
    fn in_body(xml: String) -> impl Fn(&str, String) -> String {
        move |name, text| match name {
            "word/document.xml" => {
                let at = text
                    .rfind("<w:sectPr")
                    .unwrap_or_else(|| text.rfind("</w:body>").unwrap());
                format!("{}{xml}{}", &text[..at], &text[at..])
            }
            _ => text,
        }
    }

    #[test]
    fn a_label_each_variant_gives_its_own_is_not_hidden() {
        let mut world = world();
        world
            .set_source(
                "main.fol",
                "#if variant == \"exam\" [= Short question <q1>] else [= Full answer <q1>]\n\n\
                 #figure(class: \"answer\")[An answer.] <ans-1>\n",
            )
            .unwrap();
        let db = world.db();
        let variant = Name::new("exam").unwrap();
        let build = Build::new(db, world.project(), Target::Docx, Some(variant));
        let hidden = Hidden::of(db, build).unwrap();
        let labels = hidden_labels(db, build, &hidden);
        assert!(!labels.contains_key("q1"), "{labels:?}");
        assert!(labels.contains_key("ans_1"), "{labels:?}");
        // As the writer names it, compared without regard to case.
        let key = |label: &str| bookmark_key(&bookmark_name(label));
        assert_eq!(key("ans-1"), key("Ans_1"));
        assert_ne!(key("ans-1"), key("ans1"));
        // A label that does not start with a letter, and a long one, as
        // the writer names them (#1039).
        assert_eq!(key("2nd"), "_2nd");
        assert_eq!(bookmark_key("_2ND"), key("2nd"));
        // A name a file has that someone wrote otherwise, as Word keeps it.
        assert_eq!(bookmark_key("Ans-1"), key("ans-1"));
        let long = format!("q{}", "a".repeat(50));
        assert_eq!(bookmark_key(&format!("{long}-more")), key(&long));
        assert_eq!(
            key(&format!("9{}", "a".repeat(50))).len(),
            MAX_BOOKMARK_NAME
        );
        assert!(key(&format!("9{}", "a".repeat(50))).starts_with("_9"));
    }

    #[test]
    fn a_document_that_hides_its_answer_does_not_leak() {
        docx_exam(|hidden, _, made, pieces, bytes, log, labels| {
            assert!(!log.entries().is_empty());
            assert_eq!(
                docx_leaks_in(hidden, &made, pieces, &bytes, log, labels),
                vec![]
            );
        });
    }

    #[test]
    fn a_hidden_answer_in_a_hidden_word_run_is_caught() {
        docx_exam(|hidden, _, made, pieces, bytes, log, labels| {
            // A run Word does not show is still in the file.
            let run =
                format!("<w:p><w:r><w:rPr><w:vanish/></w:rPr><w:t>{ANSWER}</w:t></w:r></w:p>");
            let bytes = repackaged(&bytes, in_body(run), &[]);
            let found = docx_leaks_in(hidden, &made, pieces, &bytes, log, labels);
            assert_eq!(codes(&found), [LEAK_TEXT], "{found:?}");
            assert!(found[0].0.contains("in its Word document"), "{found:?}");
        });
    }

    #[test]
    fn a_hidden_answer_in_an_equation_is_caught() {
        docx_exam(|hidden, _, made, pieces, bytes, log, labels| {
            // Office Math's runs are text a reader sees (SPEC §8.3).
            let words: String = ANSWER
                .split(' ')
                .map(|word| format!("<m:r><m:t>{word} </m:t></m:r>"))
                .collect();
            let math = format!(
                "<w:p><m:oMathPara xmlns:m=\"{}\"><m:oMath>{words}</m:oMath></m:oMathPara></w:p>",
                folio_ooxml::omml::NAMESPACE
            );
            let bytes = repackaged(&bytes, in_body(math), &[]);
            let found = docx_leaks_in(hidden, &made, pieces, &bytes, log, labels);
            assert_eq!(codes(&found), [LEAK_TEXT], "{found:?}");
        });
    }

    #[test]
    fn a_hidden_answer_in_a_comment_is_caught() {
        docx_exam(|hidden, _, made, pieces, bytes, log, labels| {
            let comments = format!(
                "<w:comments xmlns:w=\"{}\"><w:comment w:id=\"0\" w:author=\"A\">\
                 <w:p><w:r><w:t>{ANSWER}</w:t></w:r></w:p></w:comment></w:comments>",
                folio_ooxml::ns::WORDML
            );
            let bytes = repackaged(&bytes, |_, t| t, &[("word/comments.xml", &comments)]);
            let found = docx_leaks_in(hidden, &made, pieces, &bytes, log, labels);
            assert_eq!(codes(&found), [LEAK_TEXT], "{found:?}");
        });
    }

    #[test]
    fn a_hidden_answer_in_a_words_alt_text_is_caught() {
        docx_exam(|hidden, _, made, pieces, bytes, log, labels| {
            let drawing = format!(
                "<w:p><w:r><w:drawing><wp:inline><wp:docPr id=\"99\" name=\"Picture\" \
                 descr=\"{ANSWER}\"/></wp:inline></w:drawing></w:r></w:p>"
            );
            let bytes = repackaged(&bytes, in_body(drawing), &[]);
            let found = docx_leaks_in(hidden, &made, pieces, &bytes, log, labels);
            assert_eq!(codes(&found), [LEAK_TEXT], "{found:?}");
        });
    }

    #[test]
    fn hidden_text_in_fields_headers_and_properties_is_caught() {
        docx_exam(|hidden, _, made, pieces, bytes, log, labels| {
            // A field's cached result.
            let field = format!(
                "<w:p><w:r><w:fldChar w:fldCharType=\"begin\"/></w:r>\
                 <w:r><w:instrText> REF speed </w:instrText></w:r>\
                 <w:r><w:fldChar w:fldCharType=\"separate\"/></w:r>\
                 <w:r><w:t>{ANSWER}</w:t></w:r><w:r><w:fldChar w:fldCharType=\"end\"/></w:r></w:p>"
            );
            let bytes_field = repackaged(&bytes, in_body(field), &[]);
            let found = docx_leaks_in(hidden, &made, pieces, &bytes_field, log, labels);
            // Its result, and the hidden answer's label it names.
            assert_eq!(codes(&found), [LEAK, LEAK_TEXT], "{found:?}");
            // A header, a footnote and a custom document property.
            let w = folio_ooxml::ns::WORDML;
            for (name, part) in [
                (
                    "word/header9.xml",
                    format!(
                        "<w:hdr xmlns:w=\"{w}\"><w:p><w:r><w:t>{ANSWER}</w:t></w:r></w:p></w:hdr>"
                    ),
                ),
                (
                    "word/footnotes.xml",
                    format!(
                        "<w:footnotes xmlns:w=\"{w}\"><w:footnote w:id=\"1\"><w:p><w:r>\
                         <w:t>{ANSWER}</w:t></w:r></w:p></w:footnote></w:footnotes>"
                    ),
                ),
                (
                    "docProps/custom.xml",
                    format!(
                        "<Properties xmlns=\"p\" xmlns:vt=\"vt\"><property pid=\"2\" \
                         name=\"Answer\"><vt:lpwstr>{ANSWER}</vt:lpwstr></property></Properties>"
                    ),
                ),
            ] {
                let bytes = repackaged(&bytes, |_, t| t, &[(name, &part)]);
                let found = docx_leaks_in(hidden, &made, pieces, &bytes, log, labels);
                assert_eq!(codes(&found), [LEAK_TEXT], "{name}: {found:?}");
            }
        });
    }

    #[test]
    fn a_bookmark_named_for_a_hidden_label_is_caught() {
        docx_exam(|hidden, _, made, pieces, bytes, log, labels| {
            let bookmark = "<w:p><w:bookmarkStart w:id=\"7\" w:name=\"speed\"/>\
                            <w:bookmarkEnd w:id=\"7\"/></w:p>"
                .to_owned();
            let with_bookmark = repackaged(&bytes, in_body(bookmark), &[]);
            let found = docx_leaks_in(hidden, &made, pieces, &with_bookmark, log, labels);
            assert_eq!(codes(&found), [LEAK], "{found:?}");
            assert!(found[0].0.contains("the name of a bookmark"), "{found:?}");
            // A label that does not start with a letter, as the writer
            // names its bookmark (#1039), in any case.
            for name in ["_2nd", "_2ND"] {
                let bookmark = format!(
                    "<w:p><w:bookmarkStart w:id=\"8\" w:name=\"{name}\"/>\
                     <w:bookmarkEnd w:id=\"8\"/></w:p>"
                );
                let with_bookmark = repackaged(&bytes, in_body(bookmark), &[]);
                let found = docx_leaks_in(hidden, &made, pieces, &with_bookmark, log, labels);
                assert_eq!(codes(&found), [LEAK], "{name}: {found:?}");
            }
            // A link to it, and a field that names it, split across runs.
            for link in [
                "<w:p><w:hyperlink w:anchor=\"speed\"><w:r><w:t>see</w:t></w:r></w:hyperlink></w:p>",
                "<w:p><w:r><w:fldChar w:fldCharType=\"begin\"/></w:r>\
                 <w:r><w:instrText xml:space=\"preserve\"> PAGEREF </w:instrText></w:r>\
                 <w:r><w:instrText>speed \\h</w:instrText></w:r>\
                 <w:r><w:fldChar w:fldCharType=\"separate\"/></w:r><w:r><w:t>2</w:t></w:r>\
                 <w:r><w:fldChar w:fldCharType=\"end\"/></w:r></w:p>",
            ] {
                let linked = repackaged(&bytes, in_body(link.to_owned()), &[]);
                let found = docx_leaks_in(hidden, &made, pieces, &linked, log, labels);
                assert_eq!(codes(&found), [LEAK], "{link}: {found:?}");
                assert!(
                    found[0].0.contains("the destination of a link"),
                    "{found:?}"
                );
            }
        });
    }

    #[test]
    fn a_run_of_the_hidden_answer_is_caught_by_provenance() {
        docx_exam(|hidden, answer, mut made, pieces, _, _, labels| {
            // A run that names the hidden answer, whatever its text.
            made.provenance.push((span(answer.source), answer));
            let id = folio_ooxml::provenance::ProvenanceId(made.provenance.len() as u32 - 1);
            let mut paragraph = folio_ooxml::docx::Paragraph::default();
            paragraph
                .content
                .push(folio_ooxml::docx::Inline::Run(folio_ooxml::docx::Run::new(
                    "Nothing like it",
                    id,
                )));
            made.docx
                .body
                .push(folio_ooxml::docx::Block::Paragraph(paragraph));
            let written = made
                .docx
                .write(&folio_ooxml::ZipOptions::default())
                .unwrap();
            let found = docx_leaks_in(
                hidden,
                &made,
                pieces,
                &written.bytes,
                &written.provenance,
                labels,
            );
            assert_eq!(codes(&found), [LEAK], "{found:?}");
            assert!(found[0].0.contains("of the document"), "{found:?}");
            // A box of the hidden answer drawn as a picture.
            made.docx.body.pop();
            made.exported.push(
                folio_component::Fragment::new(folio_component::Size::zero()).with_location(answer),
            );
            let written = made
                .docx
                .write(&folio_ooxml::ZipOptions::default())
                .unwrap();
            let found = docx_leaks_in(
                hidden,
                &made,
                pieces,
                &written.bytes,
                &written.provenance,
                labels,
            );
            assert_eq!(codes(&found), [LEAK], "{found:?}");
            assert!(
                found[0].0.contains("in a picture in the document"),
                "{found:?}"
            );
        });
    }

    #[test]
    fn a_document_that_cannot_be_read_is_not_searched() {
        docx_exam(|hidden, _, made, pieces, bytes, log, labels| {
            let broken = repackaged(
                &bytes,
                |name, text| match name {
                    "word/document.xml" => text.replace("</w:body>", ""),
                    _ => text,
                },
                &[],
            );
            let mut found = Found::of(Some("exam"), "Word document");
            let labels = || labels.clone();
            assert_eq!(
                check_docx(
                    hidden,
                    &made,
                    pieces,
                    Some((&broken, log)),
                    &[],
                    &labels,
                    &mut found
                ),
                Some(1)
            );
            assert_eq!(
                check_docx(
                    hidden,
                    &made,
                    pieces,
                    Some((b"no zip", log)),
                    &[],
                    &labels,
                    &mut found
                ),
                None
            );
        });
    }

    #[test]
    fn a_hidden_answer_in_alt_text_is_caught() {
        exam(|db, build, hidden, answer, mut input| {
            // The formula's alternate description is the answer.
            let tag = find(&mut input.structure, Role::Formula).unwrap();
            tag.text = Some(ANSWER.into());
            let found = leaks_of(db, build, hidden, &input);
            assert_eq!(codes(&found), [LEAK_TEXT], "{found:?}");
            // A node of the hidden answer, with an alternate description.
            let mut tag = Tag::new(Role::Figure, answer);
            tag.text = Some(ANSWER.into());
            input.structure.children.push(tag);
            let found = by_provenance(db, build, hidden, &input);
            assert_eq!(found.len(), 1, "{found:?}");
            assert!(found[0].contains("an alternate description"), "{found:?}");
        });
    }

    #[test]
    fn a_hidden_answer_in_a_bookmark_is_caught() {
        exam(|db, build, hidden, answer, mut input| {
            // The heading's bookmark shows the answer.
            let tag = find(&mut input.structure, Role::Heading).unwrap();
            tag.text = Some(ANSWER.into());
            let found = leaks_of(db, build, hidden, &input);
            assert_eq!(codes(&found), [LEAK_TEXT], "{found:?}");
            // The heading names the hidden answer as its source.
            let tag = find(&mut input.structure, Role::Heading).unwrap();
            tag.source = answer.source;
            tag.instance = answer.instance;
            let found = by_provenance(db, build, hidden, &input);
            assert_eq!(found.len(), 1, "{found:?}");
            assert!(found[0].contains("a bookmark"), "{found:?}");
        });
    }

    #[test]
    fn a_destination_at_an_answer_shown_as_answer_space_is_caught() {
        // #606, D-606-1: the label of an element whose content the variant
        // replaces reaches no output.
        let mut world = World::new(MANIFEST).unwrap();
        world
            .set_source(
                "paper.fsty",
                "figure.answer { display: space; }\n\
                 @variant markscheme { figure.answer { display: block; } }\n",
            )
            .unwrap();
        world
            .set_source(
                "main.fol",
                &format!("A ball is dropped.\n\n#figure(class: \"answer\")[{ANSWER}.] <ans>\n"),
            )
            .unwrap();
        let db = world.db();
        let build = Build::new(
            db,
            world.project(),
            Target::Pdf,
            Some(Name::new("exam").unwrap()),
        );
        let hidden = Hidden::of(db, build).unwrap();
        let answer = figure(selected_root(db, build).unwrap()).unwrap();
        assert!(hidden.replaced.contains(&answer));
        let input = pdf_input(db, build).clone().unwrap();
        let pages = pages(db, build).as_ref().unwrap();
        let fonts = FontTable(fonts(db, build.project(db)));
        let check = |navigation: &folio_pdf::Navigation| {
            let mut document = input.document(pages, &fonts);
            document.navigation = navigation;
            let mut found = Found::new(Some("exam"));
            provenance(&hidden, &document, &mut found);
            found
                .diagnostics
                .iter()
                .map(|d| d.message.clone())
                .collect::<Vec<_>>()
        };
        // The build itself writes none.
        assert_eq!(
            check(input.document(pages, &fonts).navigation),
            Vec::<EcoString>::new()
        );
        let navigation = folio_pdf::Navigation {
            destinations: vec![folio_pdf::Destination {
                name: "ans".into(),
                location: answer,
            }],
            ..folio_pdf::Navigation::default()
        };
        let found = check(&navigation);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(
            found[0].contains("the name of a named destination"),
            "{found:?}"
        );
        // Nor may a link name it.
        let navigation = folio_pdf::Navigation {
            links: vec![folio_pdf::Link {
                source: SourceRef::DETACHED,
                target: Some(folio_pdf::LinkTarget::Destination("ans".into())),
                text: "Figure 1".into(),
                instances: Vec::new(),
            }],
            ..folio_pdf::Navigation::default()
        };
        let found = check(&navigation);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].contains("the destination of a link"), "{found:?}");
    }

    #[test]
    fn a_hidden_answer_in_the_metadata_is_caught() {
        exam(|db, build, hidden, answer, mut input| {
            input.info.subject = Some(ANSWER.into());
            input.info.provenance.push(Provenance {
                source: answer.source,
                location: answer,
            });
            let found = leaks_of(db, build, hidden, &input);
            assert_eq!(codes(&found), [LEAK, LEAK_TEXT], "{found:?}");
            assert!(
                found.iter().any(|(m, _)| m.contains("metadata")),
                "{found:?}"
            );
            assert!(
                found.iter().any(|(m, _)| m.contains("nineteen point six")),
                "{found:?}"
            );
        });
    }

    #[test]
    fn page_text_is_read_through_the_fonts() {
        let world = world();
        let db = world.db();
        let variant = Name::new("markscheme").unwrap();
        let build = Build::new(db, world.project(), Target::Pdf, Some(variant));
        let bytes = emit(db, build).as_ref().unwrap();
        let extracted = folio_pdf::extract_text(bytes).unwrap();
        let pages = normalise(&extracted.pages.concat());
        assert!(pages.contains(&normalise(ANSWER)), "{:?}", extracted.pages);
        // Whole words, with a space between lines.
        let page_words = words(&extracted.pages.concat());
        let answer: Vec<String> = six_words(&words(ANSWER)).collect();
        let grams: Vec<String> = six_words(&page_words).collect();
        assert!(answer.iter().all(|g| grams.contains(g)), "{page_words:?}");
        // The title is a string of the file: in the Info dictionary.
        assert!(extracted.strings.iter().any(|s| s == "Forces"));
        assert!(!pages.is_empty() && !leaks(db, build).iter().any(|d| d.is_error()));
    }

    #[test]
    fn hidden_text_drawn_on_a_page_is_not_counted_as_shown() {
        // #570: the text of the pages counts as shown only where
        // provenance traces it to what the variant shows. The mark
        // scheme's page, which draws the hidden answer, in the exam.
        exam(|db, build, hidden, _, input| {
            let world_pages = pages(db, build).as_ref().unwrap();
            let markscheme = Build::new(
                db,
                build.project(db),
                Target::Pdf,
                Some(Name::new("markscheme").unwrap()),
            );
            let theirs = pages(db, markscheme).as_ref().unwrap();
            let fonts = FontTable(fonts(db, build.project(db)));
            let mut document = input.document(world_pages, &fonts);
            document.pages[0] = &theirs.pages[0].fragment;
            let mut found = Found::new(Some("exam"));
            provenance(hidden, &document, &mut found);
            assert!(!normalise(&found.drawn).contains("nineteenpointsix"));
            let written = folio_pdf::write(&document).unwrap();
            let extracted = folio_pdf::extract_text(&written.bytes).unwrap();
            search(hidden, &extracted, &[], &mut found);
            let codes: Vec<_> = found
                .diagnostics
                .iter()
                .filter_map(|d| d.code.as_deref())
                .collect();
            assert!(
                codes.contains(&LEAK) && codes.contains(&LEAK_TEXT),
                "{codes:?}"
            );
        });
    }

    #[test]
    fn a_glyph_shows_only_the_bytes_of_its_node() {
        let (text, element, other) = (SourceRef(7), SourceRef(8), SourceRef(9));
        let mut hidden = Hidden::default();
        hidden.shown_texts.insert(
            text,
            ["Find the time.".into(), "Straße".into()]
                .into_iter()
                .collect(),
        );
        hidden.shown_sources.extend([text, element]);
        let glyph = |source: SourceRef, range: Range<u32>| folio_component::Glyph {
            id: 0,
            x_advance: folio_component::Em::new(0.0),
            x_offset: folio_component::Em::new(0.0),
            y_offset: folio_component::Em::new(0.0),
            range: 0..1,
            source: (source, range),
        };
        // Each glyph on its own: the first of an instance.
        let shows = |source, range, drawn: &str| {
            shows(
                &hidden,
                &mut Follow::default(),
                &glyph(source, range),
                drawn,
            )
            .map(|t| t.to_string())
        };
        // A ligature, the same letters in capitals, and a capital that is
        // two letters.
        assert_eq!(shows(text, 0..2, "fi").as_deref(), Some("fi"));
        assert_eq!(shows(text, 0..4, "FIND").as_deref(), Some("FIND"));
        assert_eq!(shows(text, 4..7, "SSE").as_deref(), Some("SSE"));
        // Another text than the node's, as a loop's hidden iteration.
        assert_eq!(shows(text, 0..4, "safe"), None);
        // A ligature into the next node keeps only this node's part.
        assert_eq!(shows(text, 3..4, "dx").as_deref(), Some("d"));
        // A hyphen a break inserts.
        assert_eq!(shows(text, 4..4, "-").as_deref(), Some(""));
        assert_eq!(shows(text, 4..5, " ").as_deref(), Some(" "));
        // Generated text of a shown element, and none of a node the
        // variant does not show or of no node.
        assert_eq!(
            shows(element, 0..0, "Question 1").as_deref(),
            Some("Question 1")
        );
        assert_eq!(shows(other, 0..0, "Question 1"), None);
        assert_eq!(shows(SourceRef::DETACHED, 0..0, "Question 1"), None);
        assert_eq!(
            shows(SourceRef::DETACHED, 0..0, "\u{a0}").as_deref(),
            Some(" ")
        );
    }

    #[test]
    fn an_instances_glyphs_follow_one_text() {
        // A loop shows "cat" and "dog" from one node; "cog", made of their
        // letters at the same places, is not shown.
        let node = SourceRef(7);
        let mut hidden = Hidden::default();
        hidden
            .shown_texts
            .insert(node, vec!["cat".into(), "dog".into()]);
        hidden.shown_sources.insert(node);
        let glyph = |at: u32| folio_component::Glyph {
            id: 0,
            x_advance: folio_component::Em::new(0.0),
            x_offset: folio_component::Em::new(0.0),
            y_offset: folio_component::Em::new(0.0),
            range: 0..1,
            source: (node, at..at + 1),
        };
        let mut follow = Follow::default();
        let mut drawn = |text: &str| -> Vec<Option<EcoString>> {
            text.char_indices()
                .map(|(i, c)| shows(&hidden, &mut follow, &glyph(i as u32), &c.to_string()))
                .collect()
        };
        assert!(drawn("cat").iter().all(Option::is_some));
        assert!(drawn("dog").iter().all(Option::is_some));
        let cog = drawn("cog");
        assert!(cog[0].is_some() && cog[1].is_none(), "{cog:?}");
    }

    #[test]
    fn a_text_shown_only_in_another_iteration_is_a_passage() {
        // The exam shows the loop's first text from the node, and leaves
        // out the second, which is searched for.
        let found = passages(
            "",
            "#for a in (\"public words\", \"the secret worked answer to part b\") {\n  \
             if variant == \"markscheme\" or a == \"public words\" [#a ]\n}\n",
        );
        assert!(
            found.iter().any(|p| p.contains("secret worked answer")),
            "{found:?}"
        );
        assert!(!found.iter().any(|p| p.contains("public")), "{found:?}");
    }

    #[test]
    fn an_aggregate_is_not_counted_as_shown() {
        // Its value comes from the numbering group's common tree, which
        // other variants' content is in.
        let mut world = World::new(MANIFEST).unwrap();
        world.set_source("paper.fsty", "").unwrap();
        world
            .set_source(
                "main.fol",
                "Total: #exam.total-marks().\n\n#question(marks: 2)[Why?\n  \
                 #answer(lines: 2)[Because.]]\n",
            )
            .unwrap();
        let db = world.db();
        let exam = Build::new(
            db,
            world.project(),
            Target::Pdf,
            Some(Name::new("exam").unwrap()),
        );
        let hidden = Hidden::of(db, exam).unwrap();
        let total = named(selected_root(db, exam).unwrap(), "total-marks").unwrap();
        assert!(hidden.common.contains(&total.source));
        let glyph = folio_component::Glyph {
            id: 0,
            x_advance: folio_component::Em::new(0.0),
            x_offset: folio_component::Em::new(0.0),
            y_offset: folio_component::Em::new(0.0),
            range: 0..1,
            source: (total.source, 0..1),
        };
        assert_eq!(shows(&hidden, &mut Follow::default(), &glyph, "2"), None);
        assert!(leaks(db, exam).is_empty(), "{:?}", leaks(db, exam));
    }

    #[test]
    fn a_box_of_hidden_content_is_caught() {
        exam(|db, build, hidden, answer, _| {
            let pages = pages(db, build).as_ref().unwrap();
            let mut page = pages.pages[0].fragment.clone();
            page.push_fragment(
                folio_component::Point::zero(),
                folio_component::Fragment::new(folio_component::Size::zero()).with_location(answer),
            );
            let input = pdf_input(db, build).as_ref().unwrap();
            let fonts = FontTable(fonts(db, build.project(db)));
            let mut document = input.document(pages, &fonts);
            document.pages[0] = &page;
            let mut found = Found::new(Some("exam"));
            provenance(hidden, &document, &mut found);
            assert_eq!(found.diagnostics.len(), 1);
            assert!(found.diagnostics[0].message.contains("a box on a page"));
            assert_eq!(found.diagnostics[0].code.as_deref(), Some(LEAK));
        });
    }

    /// The location of the first element named `name` in an element's
    /// tree.
    fn named(element: &Element, name: &str) -> Option<Location> {
        if element.name.name.as_str() == name {
            return Some(element.location);
        }
        contents(element).into_iter().find_map(|content| {
            content.nodes().iter().find_map(|node| match node {
                Node::Element(inner) => named(inner, name),
                _ => None,
            })
        })
    }

    #[test]
    fn a_formula_whose_element_is_a_space_is_caught() {
        // #564: the exam keeps the formula's element as answer space, so
        // the instance is shown, but its formula is not.
        // Native math, and LaTeX math, whose nodes name its body.
        let mut last = None;
        for formula in ["$ a = 42 $", "$:tex a = 42 $"] {
            let mut world = World::new(MANIFEST).unwrap();
            world
                .set_source(
                    "paper.fsty",
                    "math { display: space; }\n\
                     @variant markscheme { math { display: auto; } }\n",
                )
                .unwrap();
            world
                .set_source("main.fol", &format!("Before.\n\n{formula}\n\nAfter.\n"))
                .unwrap();
            let db = world.db();
            let exam = Build::new(
                db,
                world.project(),
                Target::Pdf,
                Some(Name::new("exam").unwrap()),
            );
            let markscheme = Build::new(
                db,
                world.project(),
                Target::Pdf,
                Some(Name::new("markscheme").unwrap()),
            );
            let hidden = Hidden::of(db, exam).unwrap();
            let math = named(selected_root(db, exam).unwrap(), "math").unwrap();
            assert!(!hidden.locations.contains(&math));
            assert!(hidden.emptied.contains(&math));
            // What the exam writes names nothing hidden.
            let input = pdf_input(db, exam).clone().unwrap();
            assert_eq!(
                by_provenance(db, exam, &hidden, &input),
                Vec::<EcoString>::new()
            );
            // The mark scheme's page, which draws the formula, in the exam.
            let fonts = FontTable(fonts(db, world.project()));
            let theirs = pages(db, markscheme).as_ref().unwrap();
            let ours = pages(db, exam).as_ref().unwrap();
            let mut document = input.document(ours, &fonts);
            document.pages[0] = &theirs.pages[0].fragment;
            let mut found = Found::new(Some("exam"));
            provenance(&hidden, &document, &mut found);
            let messages: Vec<&str> = found
                .diagnostics
                .iter()
                .map(|d| d.message.as_str())
                .collect();
            assert_eq!(messages.len(), 1, "{messages:?}");
            assert!(messages[0].contains("the text of a page"), "{messages:?}");
            // Its alternate description.
            let mut input = input;
            let mut tag = Tag::new(Role::Formula, math);
            tag.text = Some("a equals 42".into());
            input.structure.children.push(tag);
            let found = by_provenance(db, exam, &hidden, &input);
            assert_eq!(found.len(), 1, "{found:?}");
            assert!(found[0].contains("an alternate description"), "{found:?}");
            last = Some(world);
        }
        // A placeholder's text, which comes from no node, is no leak.
        let mut world = last.unwrap();
        world
            .set_source(
                "paper.fsty",
                "math { display: placeholder(\"[formula]\"); }\n\
                 @variant markscheme { math { display: auto; } }\n",
            )
            .unwrap();
        let db = world.db();
        let exam = Build::new(
            db,
            world.project(),
            Target::Pdf,
            Some(Name::new("exam").unwrap()),
        );
        assert!(leaks(db, exam).is_empty(), "{:?}", leaks(db, exam));
    }

    /// A fragment with its glyph runs left out, at every depth.
    fn without_text(fragment: &folio_component::Fragment) -> folio_component::Fragment {
        let mut out = fragment.clone();
        out.items = fragment
            .items
            .iter()
            .filter(|(_, item)| !matches!(item, FragmentItem::Text(_)))
            .map(|(at, item)| match item {
                FragmentItem::Group(inner) => (*at, FragmentItem::Group(without_text(inner))),
                other => (*at, other.clone()),
            })
            .collect();
        out
    }

    #[test]
    fn a_formula_rule_in_a_space_is_caught() {
        // A fraction's bar, drawn where answer space stands, without its
        // glyphs.
        let mut world = World::new(MANIFEST).unwrap();
        world
            .set_source(
                "paper.fsty",
                "math { display: space; }\n\
                 @variant markscheme { math { display: auto; } }\n",
            )
            .unwrap();
        world
            .set_source("main.fol", "Before.\n\n$ a = 1/2 $\n\nAfter.\n")
            .unwrap();
        let db = world.db();
        let build = |name: &str| {
            Build::new(
                db,
                world.project(),
                Target::Pdf,
                Some(Name::new(name).unwrap()),
            )
        };
        let (exam, markscheme) = (build("exam"), build("markscheme"));
        let hidden = Hidden::of(db, exam).unwrap();
        let input = pdf_input(db, exam).clone().unwrap();
        let fonts = FontTable(fonts(db, world.project()));
        let theirs = without_text(&pages(db, markscheme).as_ref().unwrap().pages[0].fragment);
        let mut document = input.document(pages(db, exam).as_ref().unwrap(), &fonts);
        document.pages[0] = &theirs;
        let mut found = Found::new(Some("exam"));
        provenance(&hidden, &document, &mut found);
        let messages: Vec<&str> = found
            .diagnostics
            .iter()
            .map(|d| d.message.as_str())
            .collect();
        assert_eq!(messages.len(), 1, "{messages:?}");
        assert!(messages[0].contains("a shape on a page"), "{messages:?}");
    }

    #[test]
    fn placeholder_code_and_links_are_no_leak() {
        let mut world = World::new(MANIFEST).unwrap();
        world
            .set_source(
                "paper.fsty",
                "raw, link { display: placeholder(\"[left out]\"); }\n\
                 @variant markscheme { raw, link { display: auto; } }\n",
            )
            .unwrap();
        world
            .set_source(
                "main.fol",
                "Before https://example.org today.\n\n\
                 ```\nlet x = 42;\n```\n\nAfter.\n",
            )
            .unwrap();
        let db = world.db();
        let exam = Build::new(
            db,
            world.project(),
            Target::Pdf,
            Some(Name::new("exam").unwrap()),
        );
        let hidden = Hidden::of(db, exam).unwrap();
        let root = selected_root(db, exam).unwrap();
        for name in ["raw", "link"] {
            let at = named(root, name).unwrap_or_else(|| panic!("no {name}"));
            assert!(hidden.emptied.contains(&at), "{name}");
        }
        assert!(leaks(db, exam).is_empty(), "{:?}", leaks(db, exam));
    }

    #[test]
    fn a_script_number_a_placeholder_replaces_is_emptied() {
        // Select leaves out the number's `value` with its body (#655), so the
        // check knows the instance as emptied. Were Select to keep the
        // value, the selected tree would keep it too, and it would not be.
        let mut world = World::new(MANIFEST).unwrap();
        world
            .set_source(
                "paper.fsty",
                "script-number { display: placeholder(\"[n]\"); }\n\
                 @variant markscheme { script-number { display: auto; } }\n",
            )
            .unwrap();
        world
            .set_source("main.fol", "The answer is #(7319) units.\n")
            .unwrap();
        let db = world.db();
        let exam = Build::new(
            db,
            world.project(),
            Target::Pdf,
            Some(Name::new("exam").unwrap()),
        );
        let hidden = Hidden::of(db, exam).unwrap();
        let number = named(selected_root(db, exam).unwrap(), "script-number").unwrap();
        assert!(hidden.emptied.contains(&number));
        assert!(leaks(db, exam).is_empty(), "{:?}", leaks(db, exam));
    }

    #[test]
    fn an_image_whose_file_a_placeholder_left_out_is_emptied() {
        // Without an `alt`, Select leaves out only its file. (An image is
        // inline, so a space leaves it out whole.)
        let mut world = World::new(MANIFEST).unwrap();
        world
            .set_source(
                "paper.fsty",
                "image { display: placeholder(\"[image]\"); }\n\
                 @variant markscheme { image { display: auto; } }\n",
            )
            .unwrap();
        world
            .set_file(
                "wave.svg",
                b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"20\" height=\"10\">\
                  <rect width=\"20\" height=\"10\"/></svg>"
                    .to_vec(),
            )
            .unwrap();
        world
            .set_source(
                "main.fol",
                "Before.\n\n#figure[#image(\"wave.svg\")]\n\nAfter.\n",
            )
            .unwrap();
        let db = world.db();
        let exam = Build::new(
            db,
            world.project(),
            Target::Pdf,
            Some(Name::new("exam").unwrap()),
        );
        let hidden = Hidden::of(db, exam).unwrap();
        let image = named(selected_root(db, exam).unwrap(), "image").unwrap();
        assert!(hidden.emptied.contains(&image));
        assert!(leaks(db, exam).is_empty(), "{:?}", leaks(db, exam));
    }

    /// A hidden passage as [`search`] reads it, against output text.
    fn searched(passages: &[&str], shown: &str, output: &str) -> Vec<EcoString> {
        allowing(passages, shown, output, &[])
    }

    /// As [`searched`], with an allowlist.
    fn allowing(passages: &[&str], shown: &str, output: &str, allow: &[&str]) -> Vec<EcoString> {
        let allow: Vec<String> = allow.iter().map(|a| normalise(a)).collect();
        let hidden = Hidden {
            passages: passages
                .iter()
                .map(|p| Passage {
                    at: Span::detached(),
                    text: EcoString::from(*p),
                    marks: Vec::new(),
                })
                .collect(),
            shown: shown.into(),
            ..Hidden::default()
        };
        let extracted = Extracted {
            pages: vec![output.into()],
            ..Extracted::default()
        };
        let mut found = Found::new(Some("exam"));
        search(&hidden, &extracted, &allow, &mut found);
        found
            .diagnostics
            .iter()
            .map(|d| d.message.clone())
            .collect()
    }

    /// #1841: a PDF that could not be read back, or not to the end of
    /// every page, fails the check, and what was read is still searched.
    #[test]
    fn a_pdf_not_read_whole_fails_the_check() {
        let answer = "one two three four five six seven";
        let hidden = Hidden {
            passages: vec![Passage {
                at: Span::detached(),
                text: answer.into(),
                marks: Vec::new(),
            }],
            ..Hidden::default()
        };
        let check = |extracted: Option<Extracted>| -> Vec<(bool, String, String)> {
            let mut found = Found::new(Some("exam"));
            let whole = DiagSpan::from(Span::detached());
            search_pdf(&hidden, extracted.as_ref(), &[], whole, &mut found);
            found
                .diagnostics
                .iter()
                .map(|d| {
                    (
                        d.is_error(),
                        d.code.as_deref().unwrap_or_default().to_owned(),
                        d.message.to_string(),
                    )
                })
                .collect()
        };
        let read = |text: &str, unread: Vec<usize>| {
            Some(Extracted {
                pages: vec!["a".into(), text.into(), "b".into()],
                unread,
                ..Extracted::default()
            })
        };
        assert_eq!(check(read("nothing", Vec::new())), []);
        let one = check(read("nothing", vec![2]));
        assert_eq!(one.len(), 1, "{one:?}");
        assert!(one[0].0 && one[0].1 == LEAK_UNSEARCHED, "{one:?}");
        assert!(one[0].2.contains("page 3 of the file draws"), "{one:?}");
        let both = check(read(answer, vec![0, 2]));
        assert_eq!(both.len(), 2, "{both:?}");
        assert_eq!(both[0].1, LEAK_TEXT);
        assert!(
            both[1].2.contains("pages 1, 3 of the file draw "),
            "{both:?}"
        );
        let none = check(None);
        assert_eq!(none.len(), 1, "{none:?}");
        assert!(none[0].0 && none[0].1 == LEAK_UNSEARCHED, "{none:?}");
    }

    #[test]
    fn words_are_split_as_split_whitespace_splits_them() {
        for text in ["", "  ", "one", " one  two\tthree\n", "é ü\u{a0}x  ", "a"] {
            let words: Vec<&str> = words_at(text).map(|(_, w)| w).collect();
            assert_eq!(
                words,
                text.split_whitespace().collect::<Vec<_>>(),
                "{text:?}"
            );
            for (at, word) in words_at(text) {
                assert_eq!(&text[at..at + word.len()], word, "{text:?}");
            }
        }
    }

    #[test]
    fn a_letter_matched_before_an_allowed_phrase_is_no_leak() {
        // #549, D-549-1: the `s` of `uses` and of `physics` match, but
        // the output holds neither word whole there.
        let note = "Award the marks only for working that uses the equations of uniformly accelerated motion.";
        let subject = "Year 12 physics: the equations of uniformly accelerated motion";
        let phrase = "the equations of uniformly accelerated motion";
        assert_eq!(
            allowing(&[note], "", subject, &[phrase]),
            Vec::<EcoString>::new()
        );
        // Without the allowlist, the error quotes the words that match
        // whole, which the phrase covers.
        let found = searched(&[note], "", subject);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(
            found[0].contains("\u{201c}the equations of uniformly accelerated"),
            "{found:?}"
        );
        // A phrase that leaves out a word the output holds whole allows
        // nothing.
        let found = allowing(
            &[note],
            "",
            subject,
            &["equations of uniformly accelerated motion"],
        );
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].contains("\u{201c}the equations"), "{found:?}");
        // Where the output holds the word before the phrase whole, it is
        // part of the match, and the phrase does not cover it.
        let found = allowing(
            &[note],
            "",
            "A ball that uses the equations of uniformly accelerated motion",
            &[phrase],
        );
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].contains("that uses the equations"), "{found:?}");
        // A match inside one long word keeps it.
        let found = searched(
            &["pneumonoultramicroscopicsilicovolcanoconiosis"],
            "",
            "xpneumonoultramicroscopicsilicovolcanoconiosisx",
        );
        assert_eq!(found.len(), 1, "{found:?}");
    }

    #[test]
    fn allowing_the_words_an_error_quotes_silences_it() {
        // The quote holds every match that follows the first without a
        // break, so allowing it allows each of them.
        let note = "Award the marks only for working that uses the equations of uniformly accelerated motion.";
        for subject in [
            "Topic 3: the equations of uniformly accelerated motion",
            "Year 12 physics: the equations of uniformly accelerated motion",
            "the equations of uniformly accelerated motion and more",
        ] {
            let found = searched(&[note], "", subject);
            assert_eq!(found.len(), 1, "{subject}: {found:?}");
            let quote = found[0]
                .split('\u{201c}')
                .nth(1)
                .and_then(|q| q.strip_suffix('\u{201d}'))
                .unwrap();
            assert_eq!(
                quote, "the equations of uniformly accelerated motion.",
                "{subject}"
            );
            assert_eq!(
                allowing(&[note], "", subject, &[quote]),
                Vec::<EcoString>::new(),
                "{subject}"
            );
        }
    }

    #[test]
    fn edge_words_left_out_leave_a_match_of_their_own() {
        // Thirty letters of two long words around a short one, neither
        // long word whole in the output: a phrase that holds the short
        // word does not allow them.
        let hidden = "internationalisation of electroencephalogram";
        let output = "ationalisation of electroencephal";
        let found = allowing(&[hidden], "", output, &["the equations of motion"]);
        assert_eq!(found.len(), 1, "{found:?}");
        // A word held only inside a longer one is not held whole.
        let note = "Award the marks only for working that uses the equations of uniformly accelerated motion.";
        let subject = "Year 12 focuses: the equations of uniformly accelerated motion";
        assert_eq!(
            allowing(
                &[note],
                "",
                subject,
                &["the equations of uniformly accelerated motion"]
            ),
            Vec::<EcoString>::new()
        );
    }

    #[test]
    fn a_long_leak_is_quoted_in_part() {
        let answer =
            "one two three four five six seven eight nine ten eleven twelve thirteen fourteen";
        let hidden = Hidden {
            passages: vec![Passage {
                at: Span::detached(),
                text: answer.into(),
                marks: Vec::new(),
            }],
            ..Hidden::default()
        };
        let extracted = Extracted {
            pages: vec![answer.into()],
            ..Extracted::default()
        };
        let mut cut = Found::new(Some("exam"));
        search(&hidden, &extracted, &[], &mut cut);
        assert!(
            cut.diagnostics[0].hints[0].contains("whole passage"),
            "{:?}",
            cut.diagnostics
        );
        let found = searched(&[answer], "", answer);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(
            found[0].contains("\u{201c}one two three four five six seven eight nine ten eleven twelve \u{2026}\u{201d}"),
            "{found:?}"
        );
    }

    #[test]
    fn a_match_of_letters_and_six_words_apart_are_each_reported() {
        let hidden = "Electromagnetic induction explains generators well. Then we go up to it now.";
        let output =
            "Electromagnetic induction explains generators well, and so we go up to it now.";
        let found = searched(&[hidden], "", output);
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(
            found[0].contains("\u{201c}Electromagnetic induction"),
            "{found:?}"
        );
        assert!(
            found[1].contains("\u{201c}we go up to it now.\u{201d}"),
            "{found:?}"
        );
    }

    #[test]
    fn one_edge_word_is_left_out_where_both_cannot_be() {
        // Twenty-eight letters between a letter of `xa` and one of `bob`,
        // neither whole in the output: without `xa`, `bob` keeps the match
        // at 30 letters, which the phrase holds.
        let middle = "abcdefghijklmnopqrstuvwxyzab";
        let hidden = format!("xa {middle} bob");
        let output = format!("za {middle} bobw");
        let phrase = format!("{middle} bob");
        assert_eq!(
            allowing(&[&hidden], "", &output, &[&phrase]),
            Vec::<EcoString>::new()
        );
        assert_eq!(allowing(&[&hidden], "", &output, &[]).len(), 1);
    }

    #[test]
    fn six_words_match_as_whole_words() {
        // Six short words whose letters run together elsewhere are no
        // leak; the same six words are.
        assert!(searched(&["1 B 2 D 3 A"], "", "Q 21 B2 D3 A4 options").is_empty());
        let found = searched(&["1 B 2 D 3 A"], "", "Key: 1 b 2 d 3 a.");
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(
            found[0].contains("\u{201c}1 B 2 D 3 A\u{201d}"),
            "{found:?}"
        );
        // Five words are not enough.
        assert!(searched(&["one two three four five"], "", "one two three four five").is_empty());
        // Nor are six that the variant shows.
        assert!(searched(&["a b c d e f"], "x a b c d e f", "a b c d e f").is_empty());
    }

    #[test]
    fn thirty_letters_match_across_lines_and_hyphens() {
        let answer = "Acceleration is proportional to resultant force";
        let found = searched(
            &[answer],
            "",
            "accelera-\ntion is proportional to resultant forces",
        );
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(
            searched(
                &[answer],
                answer,
                "acceleration is proportional to resultant force"
            )
            .is_empty()
        );
    }

    #[test]
    fn hidden_runs_of_a_loop_are_each_searched() {
        // Two iterations make hidden runs that start at one node.
        let world = {
            let mut world = World::new(MANIFEST).unwrap();
            world.set_source("paper.fsty", "").unwrap();
            world
                .set_source(
                    "main.fol",
                    "#for a in (\"alpha beta gamma delta epsilon zeta\", \"one two three four five six\") {\n\
                     if variant == \"markscheme\" [Answer: #a]\n}\n",
                )
                .unwrap();
            world
        };
        let db = world.db();
        let build = Build::new(
            db,
            world.project(),
            Target::Pdf,
            Some(Name::new("exam").unwrap()),
        );
        let hidden = Hidden::of(db, build).unwrap();
        let text: Vec<&str> = hidden.passages.iter().map(|p| p.text.as_str()).collect();
        assert!(text.iter().any(|t| t.contains("alpha")), "{text:?}");
        assert!(text.iter().any(|t| t.contains("one two")), "{text:?}");
    }

    /// The hidden passages of the exam build of a paper.
    fn passages(style: &str, main: &str) -> Vec<EcoString> {
        let mut world = World::new(MANIFEST).unwrap();
        world.set_source("paper.fsty", style).unwrap();
        world.set_source("main.fol", main).unwrap();
        let db = world.db();
        let build = Build::new(
            db,
            world.project(),
            Target::Pdf,
            Some(Name::new("exam").unwrap()),
        );
        let hidden = Hidden::of(db, build).unwrap();
        hidden.passages.into_iter().map(|p| p.text).collect()
    }

    #[test]
    fn a_hidden_sentence_is_one_passage_whatever_it_holds() {
        let found = passages(
            "",
            "Find the speed. #if variant == \"markscheme\" [The answer is *nineteen point six* \"metres\" per second.]\n",
        );
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(words(&found[0]).len(), 9, "{found:?}");
    }

    #[test]
    fn apostrophes_and_inline_elements_split_no_word() {
        let found = passages(
            "",
            "Find g. #if variant == \"markscheme\" [It's g, it's down, so #emph[un]likely v = gt]\n",
        );
        assert_eq!(found.len(), 1, "{found:?}");
        let words = words(&found[0]);
        assert!(words.contains(&"its".to_string()), "{words:?}");
        assert!(words.contains(&"unlikely".to_string()), "{words:?}");
        // And the six words are found in output that writes them so.
        let hit = searched(
            &[found[0].as_str()],
            "",
            "Its g, its down, so unlikely v = gt",
        );
        assert_eq!(hit.len(), 1, "{hit:?}");
    }

    #[test]
    fn leaks_that_start_at_one_node_are_each_reported() {
        let found = searched(
            &[
                "alpha beta gamma delta epsilon zeta",
                "one two three four five six",
            ],
            "",
            "alpha beta gamma delta epsilon zeta and one two three four five six",
        );
        assert_eq!(found.len(), 2, "{found:?}");
    }

    #[test]
    fn fields_a_placeholder_leaves_out_are_hidden() {
        let found = passages(
            "math { display: placeholder(\"[2 marks]\"); }\n",
            "The speed is $v = 19.6 + 42 + 7$.\n",
        );
        assert!(found.iter().any(|p| p.contains("19.6")), "{found:?}");
    }

    #[test]
    fn text_is_compared_without_case_spaces_or_punctuation() {
        assert_eq!(normalise("Nine-teen  Point,\nSIX"), "nineteenpointsix");
        assert_eq!(normalise("Łódź 9.8 m/s²"), "łódź98ms²");
    }

    /// The exam and mark scheme of [`world`] as a deck for the live
    /// target, the answer also a label of an animated drawing that only
    /// the mark scheme shows.
    fn live_world() -> World {
        let mut world = world();
        world
            .set_manifest(&MANIFEST.replace("[\"pdf\"]", "[\"live\"]"))
            .unwrap();
        world
            .set_source(
                "main.fol",
                &format!(
                    "#doc(title: [Forces])\n\n#slide[\n= Question one\n\n\
                     A ball is dropped from rest. Find its speed after two seconds.\n\n\
                     #animate(from: 0s, to: 1s, duration: 2s, start: on-step(1), t => [\n\
                       #draw(unit: 1cm, alt: \"A falling ball.\")[\n\
                         #shape(circle((0, -4.9 * (t / 1s) * (t / 1s)), 0.2))\n\
                         #in-variant(\"markscheme\")[#label((1, -2))[{ANSWER}]]\n\
                       ]\n\
                     ])\n\n\
                     #figure(class: \"answer\")[{ANSWER}.]\n]\n"
                ),
            )
            .unwrap();
        world
    }

    /// The leaks [`check_sent`] finds in what the exam's presentation
    /// sends, after `change` changes it, given what the mark scheme's
    /// sends.
    fn live_leaks(
        change: impl FnOnce(&mut crate::live::sent::Sent, &crate::live::sent::Sent),
    ) -> EcoVec<Diagnostic> {
        let world = live_world();
        let db = world.db();
        let variant = |name: &str| Some(Name::new(name).unwrap());
        let exam = Build::new(db, world.project(), Target::Live, variant("exam"));
        let markscheme = Build::new(db, world.project(), Target::Live, variant("markscheme"));
        let hidden = Hidden::of(db, exam).unwrap();
        let mut sent = crate::live::sent::sent(db, exam).unwrap();
        let theirs = crate::live::sent::sent(db, markscheme).unwrap();
        // Each step's slide and the animation's frames.
        assert!(sent.boxes.iter().any(|(_, what)| *what == "a slide"));
        assert!(
            sent.boxes
                .iter()
                .any(|(_, what)| *what == "a frame of an animation")
        );
        change(&mut sent, &theirs);
        let mut found = Found::of(Some("exam"), LIVE);
        check_sent(&hidden, &sent, &[], &mut found);
        found.diagnostics
    }

    #[test]
    fn what_a_live_presentation_sends_is_clean() {
        let found = live_leaks(|_, _| {});
        assert!(found.is_empty(), "{found:?}");
        // And the check of the build, which makes the same.
        let world = live_world();
        let exam = Name::new("exam").unwrap();
        let checked = crate::check_leaks(&world, Target::Live, Some(&exam), None).unwrap();
        assert!(checked.is_empty(), "{checked:?}");
    }

    #[test]
    fn hidden_text_inside_an_animated_group_sent_to_a_window_is_caught() {
        // A frame drawn from the mark scheme's tree, as a renderer that
        // lost the variant would draw it: the label inside the animated
        // group is hidden by provenance and by its text.
        let found = live_leaks(|sent, theirs| {
            sent.boxes.extend(
                theirs
                    .boxes
                    .iter()
                    .filter(|(_, what)| *what == "a frame of an animation")
                    .cloned(),
            );
        });
        let codes: HashSet<&str> = found.iter().filter_map(|d| d.code.as_deref()).collect();
        assert_eq!(codes, HashSet::from([LEAK, LEAK_TEXT]), "{found:?}");
        assert!(
            found
                .iter()
                .any(|d| d.message.contains("a frame of an animation")),
            "{found:?}"
        );
        assert!(found.iter().all(|d| d.is_error()));
    }

    #[test]
    fn hidden_text_sent_as_text_is_caught() {
        // Speaker notes or a mirror's label that hold the answer.
        let found = live_leaks(|sent, _| sent.strings.push(format!("Say: {ANSWER}.")));
        // The figure's answer and the label's, each a hidden passage.
        let codes: HashSet<&str> = found.iter().filter_map(|d| d.code.as_deref()).collect();
        assert_eq!(codes, HashSet::from([LEAK_TEXT]), "{found:?}");
        assert!(found[0].message.contains("live presentation"), "{found:?}");
    }
}
