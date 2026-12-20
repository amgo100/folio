//! The accessible mirror of a page (SPEC §12.4, "Accessibility and
//! platforms", #158): what a page of a build shows, as the nodes of the
//! document's semantic tree that hold it, in reading order, so that an
//! editor gives screen readers the page view as a document: its headings,
//! paragraphs, lists, tables, figures and formulas, with their text.
//!
//! It is built from the semantic tree the PDF writer tags the document by
//! ([`folio_pdf::Tag`]): each glyph run of the page is the text of the
//! innermost box around it that is a node of the tree, as the writer marks
//! it, and the nodes that hold none of the page's text are left out. A
//! node's text is its runs' in the order the page draws them; its children
//! follow the tree's order, which is the document's. Figures and formulas
//! read as their alternate descriptions. What the page draws as an
//! artifact is read too, as the page shows it: the earlier steps a deck's
//! step page repeats, a table's header rows set again, and the page's
//! header and footer, which no node holds. A word a line break hyphenated
//! reads whole, without the hyphen layout inserted or the one a Polish
//! line repeats.

use std::collections::{HashMap, HashSet};

use ecow::EcoString;
use std::ops::Range;

use folio_component::{Fragment, FragmentItem, GlyphRun, Location, SourceRef};
use folio_core::project::Target;
use folio_math::speech::SpeechLang;
use folio_pdf::{Role, Tag};

pub use folio_pdf::ListKind;

use crate::{BuildKey, Failed, World, pipeline, stage};

/// What a node of the mirror is, as an accessibility tree knows it.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum MirrorRole {
    /// The document's title as it is shown.
    Title,
    /// A section: a heading and what follows it.
    Section,
    /// A heading, of a level from 1 to 6, by the sections it is in.
    Heading(u8),
    /// A paragraph.
    Paragraph,
    /// A list, with bullets, numbers or terms.
    List(ListKind),
    /// An item of a list.
    ListItem,
    /// The label of a list item, such as a term.
    Label,
    /// A caption.
    Caption,
    /// A note.
    Note,
    /// A block of code.
    Code,
    /// A formula, read as its text.
    Formula,
    /// An image, read as its alternate description.
    Figure,
    /// Any other element.
    Group,
    /// A table.
    Table,
    /// A row of a table.
    Row,
    /// A cell of a table's header rows.
    HeaderCell,
    /// Any other cell of a table.
    Cell,
}

impl MirrorRole {
    /// Its name: `heading`, `paragraph`, `list`, `item`, …
    pub fn name(self) -> &'static str {
        match self {
            Self::Title => "title",
            Self::Section => "section",
            Self::Heading(_) => "heading",
            Self::Paragraph => "paragraph",
            Self::List(_) => "list",
            Self::ListItem => "item",
            Self::Label => "label",
            Self::Caption => "caption",
            Self::Note => "note",
            Self::Code => "code",
            Self::Formula => "formula",
            Self::Figure => "figure",
            Self::Group => "group",
            Self::Table => "table",
            Self::Row => "row",
            Self::HeaderCell => "header-cell",
            Self::Cell => "cell",
        }
    }
}

/// A node of a page's mirror.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct MirrorNode {
    /// What it is.
    pub role: MirrorRole,
    /// Its own text on the page: its runs', without its children's. A
    /// figure's or formula's alternate description, where it has one.
    pub text: String,
    /// The nodes it holds that show something on the page, in reading
    /// order.
    pub children: Vec<MirrorNode>,
    /// Where its element is written: a file of the project and the bytes
    /// of its syntax node, so that an editor can tell which node holds the
    /// caret (#164). `None` for text no element holds, such as furniture.
    pub place: Option<(EcoString, Range<usize>)>,
}

/// Where the element at `location` is written in the sources of `world`.
fn place(world: &World, location: Location) -> Option<(EcoString, Range<usize>)> {
    if location.source.is_detached() {
        return None;
    }
    let span = folio_core::span_map::span(location.source);
    let path = crate::diag::Files::path(world, span.id()?)?;
    let range = world.source(&path)?.find(span)?.range();
    Some((path, range))
}

/// The accessible mirror of page `page` (from 0) of a build: the nodes of
/// the document's semantic tree that hold what the page shows, in reading
/// order. `None` where the page does not exist or the build lays out no
/// pages (DOCX, PPTX, or stages before layout failed). Text on the page
/// that no node of the tree holds, such as a page's header and footer,
/// comes last, a paragraph for each box that holds it.
pub fn page_mirror(
    world: &World,
    key: &BuildKey,
    page: usize,
) -> Result<Option<Vec<MirrorNode>>, Failed> {
    if !matches!(key.target, Target::Pdf | Target::Live) {
        return Ok(None);
    }
    stage(world, || {
        let db = world.db();
        let build = folio_core::db::Build::versioned(
            db,
            world.project(),
            key.target,
            key.variant.clone(),
            key.version.clone(),
        );
        let pages = folio_core::layout::deck_pages(db, build)?;
        let fragment = &pages.pages.get(page)?.fragment;
        let input = pipeline::pdf_input(db, build).as_ref()?;
        let mut read = Reader::default();
        // Formulas are spoken in words, not read as their notation (#164),
        // each in the language of its text. Only a formula the variant
        // shows: one `hidden` or `answer-space` measures is left out, and so
        // is a location two formulas share, which names neither for sure.
        if let Some(text) = folio_core::text::text(db, build).as_ref() {
            let spaces: HashSet<Location> = text.spaces.iter().map(|s| s.location).collect();
            let registry = folio_core::units::registry(db, world.project());
            let mut spoken: HashMap<Location, Option<String>> = HashMap::new();
            for math in &text.maths {
                if math.location == Location::DETACHED || spaces.contains(&math.location) {
                    continue;
                }
                let lang = SpeechLang::from_tag(&math.settings.lang);
                let speech = math
                    .formula
                    .speech_in(&math.settings.number, lang, registry);
                spoken
                    .entry(math.location)
                    .and_modify(|s| {
                        if s.as_deref() != Some(speech.as_str()) {
                            *s = None;
                        }
                    })
                    .or_insert(Some(speech));
            }
            read.speech = spoken
                .into_iter()
                .filter_map(|(location, speech)| Some((location, speech?)))
                .collect();
        }
        collect(&input.structure, None, &mut read);
        read.fragment(fragment, (0.0, 0.0), &mut Vec::new());
        read.settle(None);
        let mut nodes = Vec::new();
        let mut used = HashSet::new();
        mirror(world, &input.structure, 0, &read, &mut used, &mut nodes);
        let mut nodes: Vec<MirrorNode> = nodes.into_iter().map(|(_, node)| node).collect();
        // What no node holds, in the order the page draws it.
        for location in &read.order {
            if used.contains(location) {
                continue;
            }
            if let Some(text) = read.text.get(location)
                && !text.trim().is_empty()
            {
                nodes.push(MirrorNode {
                    role: MirrorRole::Paragraph,
                    text: text.trim().to_owned(),
                    children: Vec::new(),
                    place: None,
                });
            }
        }
        Some(nodes)
    })
}

/// The speech of the formula written around byte `at` of the file
/// `path`, as a build shows it (#155, #164): what a screen reader says of
/// the formula a maths editor has open, in the words of
/// [`folio_math::speech`] and the language of its text. The innermost
/// formula whose source holds `at`; `None` where the build shows none
/// there (content `hidden` or `answer-space` only measures included), where a formula's two instances (content inserted twice, or a
/// loop) read differently, or where stages before the text stage failed.
/// It reads the text stage only, so any target's build answers.
pub fn formula_speech(
    world: &World,
    key: &BuildKey,
    path: &str,
    at: usize,
) -> Result<Option<String>, Failed> {
    stage(world, || {
        let db = world.db();
        let build = folio_core::db::Build::versioned(
            db,
            world.project(),
            key.target,
            key.variant.clone(),
            key.version.clone(),
        );
        let text = folio_core::text::text(db, build).as_ref()?;
        let spaces: HashSet<Location> = text.spaces.iter().map(|s| s.location).collect();
        // Only what the variant shows: content that `hidden` and
        // `answer-space` measure is collected too, but is in no selected
        // tree.
        let selected = folio_core::pipeline::select(db, build).as_ref()?;
        let mut shown = HashSet::new();
        let mut stack = vec![&selected.styled.root];
        while let Some(node) = stack.pop() {
            shown.insert(node.location);
            stack.extend(node.children.iter());
        }
        // The innermost formula's range and its speech; `None` once two
        // instances of it read differently.
        let mut best: Option<(Range<usize>, Option<String>)> = None;
        let registry = folio_core::units::registry(db, world.project());
        for math in &text.maths {
            if math.location == Location::DETACHED
                || spaces.contains(&math.location)
                || !shown.contains(&math.location)
            {
                continue;
            }
            let Some((file, range)) = place(world, math.location) else {
                continue;
            };
            if file != path || !(range.start <= at && at < range.end) {
                continue;
            }
            let lang = SpeechLang::from_tag(&math.settings.lang);
            let speech = math
                .formula
                .speech_in(&math.settings.number, lang, registry);
            match &mut best {
                Some((r, said)) if *r == range => {
                    if said.as_deref() != Some(speech.as_str()) {
                        *said = None;
                    }
                }
                Some((r, _)) if r.len() <= range.len() => {}
                _ => best = Some((range, Some(speech))),
            }
        }
        best.and_then(|(_, said)| said)
    })
}

/// The page's text by the box that holds it.
#[derive(Default)]
struct Reader {
    /// Each formula's speech, by its location.
    speech: HashMap<Location, String>,
    /// The locations that are boxes of the tree's nodes.
    boxes: HashSet<Location>,
    /// The formulas and images in a line of text, by their location, with
    /// the text they read as there.
    inline: HashMap<Location, String>,
    /// The text of each box, in the order the page draws it.
    text: HashMap<Location, String>,
    /// The boxes with text, in the order the page first draws them.
    order: Vec<Location>,
    /// Where on the page each element instance is first drawn: the number
    /// of the item, counted in the order the page draws them.
    first: HashMap<Location, usize>,
    /// Where the page first draws each box's text, counted as `first`.
    text_at: HashMap<Location, usize>,
    /// The count `first` and `text_at` are numbered by.
    tick: usize,
    /// The box and baseline of the last run read, to tell a new line.
    last: Option<(Location, f64)>,
    /// The source of the last glyph read, to tell a repeated hyphen.
    last_glyph: Option<(SourceRef, Range<u32>)>,
    /// Whether the next line goes on the word the last one ended.
    join: bool,
    /// A hyphen that names no text of its source, read once the next run
    /// says whether a line break inserted it: its box, text and baseline.
    hyphen: Option<(Location, EcoString, f64)>,
}

impl Reader {
    fn fragment(&mut self, fragment: &Fragment, at: (f64, f64), around: &mut Vec<Location>) {
        let location = fragment.location();
        // Furniture is drawn as an artifact of no box: what it holds is the
        // page's, not the boxes' around it (a step's copies keep theirs).
        let furniture = fragment.artifact && !self.boxes.contains(&location);
        let pushed = location != Location::DETACHED || furniture;
        if furniture {
            around.push(Location::DETACHED);
        } else if pushed {
            self.seen(location);
            around.push(location);
        }
        for (point, item) in fragment.items.iter() {
            let here = (at.0 + point.x.to_pt(), at.1 + point.y.to_pt());
            match item {
                FragmentItem::Group(inner) if self.inline.contains_key(&inner.location()) => {
                    let height = inner.size.height.to_pt();
                    self.object(inner.location(), around, (here.1, here.1 + height));
                }
                FragmentItem::Group(inner) => self.fragment(inner, here, around),
                FragmentItem::Text(run) => {
                    let owner = self.owner(around);
                    self.glyphs(owner, run, here.1);
                }
                FragmentItem::Object(object) => {
                    let height = object.size.height.to_pt();
                    self.object(object.location, around, (here.1, here.1 + height));
                }
                FragmentItem::Image(image) => {
                    let height = image.size.height.to_pt();
                    self.object(image.location, around, (here.1, here.1 + height));
                }
                _ => {}
            }
        }
        if pushed {
            around.pop();
        }
    }

    /// The innermost box of `around` that the tree knows, or the innermost
    /// box at all, inside the innermost furniture.
    fn owner(&self, around: &[Location]) -> Location {
        // Nothing outside a furniture's artifact owns what it draws.
        let inside = around
            .iter()
            .rposition(|l| *l == Location::DETACHED)
            .map_or(around, |at| &around[at + 1..]);
        inside
            .iter()
            .rev()
            .find(|l| self.boxes.contains(l))
            .or(inside.last())
            .copied()
            .unwrap_or(Location::DETACHED)
    }

    /// Notes where an element instance is first drawn.
    fn seen(&mut self, location: Location) {
        if !self.first.contains_key(&location) {
            self.first.insert(location, self.tick);
            self.tick += 1;
        }
    }

    /// A formula or image, with the top and bottom of its box: one in a
    /// line reads as its text there, once.
    fn object(&mut self, location: Location, around: &[Location], (top, bottom): (f64, f64)) {
        let drawn = self.first.contains_key(&location);
        self.seen(location);
        if drawn {
            return;
        }
        if let Some(text) = self.inline.get(&location).cloned() {
            let owner = self.owner(around);
            self.settle(Some((owner, bottom)));
            // On the line of the text before it where its box takes in
            // that text's baseline.
            let baseline = match self.last {
                Some((box_, y)) if box_ == owner && top - 0.5 <= y && y <= bottom + 0.5 => y,
                _ => bottom,
            };
            self.run(owner, &text, baseline);
        }
    }

    /// The text of a box, made where it is first added to.
    fn add(&mut self, owner: Location) -> &mut String {
        if !self.text.contains_key(&owner) {
            self.order.push(owner);
            self.seen(owner);
            self.text_at.insert(owner, self.tick);
            self.tick += 1;
        }
        self.text.entry(owner).or_default()
    }

    /// Reads a glyph run, but for the hyphens of a word broken across
    /// lines, as the PDF writer tells them: the one a break inserts names
    /// an empty range of its source, and the one a line repeats shows the
    /// bytes of the glyph drawn just before it.
    fn glyphs(&mut self, owner: Location, run: &GlyphRun, baseline: f64) {
        let hyphen = !run.glyphs.is_empty() && matches!(run.text.as_str(), "-" | "\u{2010}");
        let inserted = hyphen && run.glyphs.iter().all(|g| g.source.1.is_empty());
        let repeated = hyphen
            && !inserted
            && self.last_glyph.as_ref().is_some_and(|last| {
                run.glyphs
                    .iter()
                    .all(|g| &g.source == last && g.source.1.len() == run.text.len())
            });
        self.last_glyph = run.glyphs.last().map(|g| g.source.clone());
        self.settle(Some((owner, baseline)));
        if repeated {
            self.join = true;
            return;
        }
        // A break inserted it where the box's text goes on on the next
        // line; else it is text, such as a dash a template prints.
        if inserted {
            self.hyphen = Some((owner, run.text.clone(), baseline));
            return;
        }
        self.run(owner, &run.text, baseline);
    }

    /// Reads the hyphen waiting, before the text drawn next (`None` at the
    /// end of the page): left out where the box's text goes on on another
    /// line, else read as text.
    fn settle(&mut self, next: Option<(Location, f64)>) {
        let Some((owner, text, baseline)) = self.hyphen.take() else {
            return;
        };
        match next {
            Some((box_, y)) if box_ == owner && (y - baseline).abs() > 0.5 => self.join = true,
            _ => self.run(owner, &text, baseline),
        }
    }

    /// Adds a run's text to its box's, a space between lines.
    fn run(&mut self, owner: Location, text: &str, baseline: f64) {
        let new_line = self
            .last
            .is_some_and(|(box_, y)| box_ != owner || (y - baseline).abs() > 0.5);
        self.last = Some((owner, baseline));
        let join = std::mem::take(&mut self.join);
        let out = self.add(owner);
        if new_line
            && !join
            && !out.is_empty()
            && !out.ends_with(char::is_whitespace)
            && !text.starts_with(char::is_whitespace)
        {
            out.push(' ');
        }
        out.push_str(text);
    }
}

/// The location of a node.
fn location(tag: &Tag) -> Location {
    Location {
        source: tag.source,
        instance: tag.instance,
    }
}

/// Collects the locations of the tree's nodes that have boxes, and the
/// formulas and images that stand in a line of text, which read as their
/// text where they stand.
fn collect(tag: &Tag, parent: Option<Role>, read: &mut Reader) {
    if !tag.boxless {
        read.boxes.insert(location(tag));
    }
    let in_line = matches!(
        parent,
        Some(
            Role::Paragraph
                | Role::Heading
                | Role::Title
                | Role::Caption
                | Role::Label
                | Role::Code
        )
    );
    if in_line && matches!(tag.role, Role::Formula | Role::Figure) {
        // Spoken only where the structure describes it, as a formula the
        // variant shows.
        let text = match tag.text.as_deref() {
            Some(alt) => read
                .speech
                .get(&location(tag))
                .cloned()
                .unwrap_or_else(|| alt.to_owned()),
            None => String::new(),
        };
        read.inline.insert(location(tag), text);
    }
    for child in &tag.children {
        collect(child, Some(tag.role), read);
    }
}

/// The mirror of a node and what it holds, added to `out` with where the
/// page first draws it, where it shows something on the page; the
/// document node is left out, its children added in its place.
fn mirror(
    world: &World,
    tag: &Tag,
    sections: u8,
    read: &Reader,
    used: &mut HashSet<Location>,
    out: &mut Vec<(usize, MirrorNode)>,
) {
    let here = location(tag);
    let depth = sections + u8::from(tag.role == Role::Section);
    let mut children = Vec::new();
    for child in &tag.children {
        mirror(world, child, depth, read, used, &mut children);
    }
    if tag.role == Role::Document {
        out.extend(children);
        return;
    }
    // Read where it stands in the line.
    if read.inline.contains_key(&here) {
        return;
    }
    // A box that a node inside it shares, as an element's parts do, is
    // read as the innermost.
    let own = (!tag.boxless && used.insert(here))
        .then(|| read.text.get(&here))
        .flatten();
    let shown = !tag.boxless && read.first.contains_key(&here);
    let first = read.first.get(&here).copied().unwrap_or(usize::MAX);
    let mut text = match tag.role {
        // A display or a figure of its own reads as its description.
        Role::Formula | Role::Figure if shown => read
            .speech
            .get(&here)
            .filter(|_| tag.role == Role::Formula && tag.text.is_some())
            .cloned()
            .or_else(|| tag.text.as_ref().map(EcoString::to_string))
            .or_else(|| own.cloned())
            .unwrap_or_default(),
        Role::Formula | Role::Figure => return,
        _ => own.map(|t| t.trim().to_owned()).unwrap_or_default(),
    };
    let role = match tag.role {
        Role::Title => MirrorRole::Title,
        Role::Section => MirrorRole::Section,
        Role::Heading => MirrorRole::Heading(sections.clamp(1, 6)),
        Role::Paragraph => MirrorRole::Paragraph,
        Role::List(kind) => MirrorRole::List(kind),
        Role::ListItem => MirrorRole::ListItem,
        Role::Label => MirrorRole::Label,
        Role::Caption => MirrorRole::Caption,
        Role::Note => MirrorRole::Note,
        Role::Code => MirrorRole::Code,
        Role::Formula => MirrorRole::Formula,
        Role::Figure => MirrorRole::Figure,
        Role::Table => MirrorRole::Table,
        Role::TableRow => MirrorRole::Row,
        Role::TableHeader(_) => MirrorRole::HeaderCell,
        Role::TableCell(_) => MirrorRole::Cell,
        _ => MirrorRole::Group,
    };
    // A node that holds blocks reads its own text, such as a template's
    // words, as a paragraph where the page draws it among them.
    let holds_blocks = !matches!(
        role,
        MirrorRole::Title
            | MirrorRole::Heading(_)
            | MirrorRole::Paragraph
            | MirrorRole::Label
            | MirrorRole::Caption
            | MirrorRole::Code
            | MirrorRole::Formula
            | MirrorRole::Figure
    );
    if holds_blocks && !text.is_empty() {
        let drawn = read.text_at.get(&here).copied().unwrap_or(first);
        let at = children
            .iter()
            .position(|(f, _)| *f > drawn)
            .unwrap_or(children.len());
        let paragraph = MirrorNode {
            role: MirrorRole::Paragraph,
            text: std::mem::take(&mut text),
            children: Vec::new(),
            // The words of a template, no element's: the node holding
            // them is where the caret is.
            place: None,
        };
        children.insert(at, (drawn, paragraph));
    }
    // A list item's marker, which the text stage sets at the start of its
    // first paragraph, is the item's own text.
    if let (MirrorRole::ListItem, Some(marker)) = (role, &tag.text) {
        let marker = marker.trim();
        if !marker.is_empty() && strip_marker(&mut children, marker) {
            text = marker.to_owned();
        }
    }
    if text.is_empty() && children.is_empty() {
        return;
    }
    let first = children.iter().map(|(f, _)| *f).fold(first, usize::min);
    let children: Vec<MirrorNode> = children.into_iter().map(|(_, node)| node).collect();
    // A group that holds only other nodes is not a node of its own.
    if role == MirrorRole::Group && text.is_empty() {
        out.extend(children.into_iter().map(|node| (first, node)));
        return;
    }
    out.push((
        first,
        MirrorNode {
            role,
            text,
            children,
            place: place(world, here),
        },
    ));
}

/// Takes a list item's marker from the start of the first text of its
/// nodes, where it stands there as a word of its own; whether it did.
fn strip_marker(nodes: &mut [(usize, MirrorNode)], marker: &str) -> bool {
    /// The first node with text, depth first.
    fn first(node: &mut MirrorNode) -> Option<&mut MirrorNode> {
        if !node.text.is_empty() {
            return Some(node);
        }
        node.children.iter_mut().find_map(first)
    }
    let Some(node) = nodes.iter_mut().find_map(|(_, node)| first(node)) else {
        return false;
    };
    match node.text.strip_prefix(marker) {
        Some(rest) if rest.is_empty() || rest.starts_with(char::is_whitespace) => {
            node.text = rest.trim_start().to_owned();
            true
        }
        _ => false,
    }
}
