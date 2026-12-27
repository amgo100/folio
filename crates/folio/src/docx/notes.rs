//! Notes (SPEC §11.2, §7.6, §7.8): each footnote, sidenote and margin
//! figure becomes what its `docx-note` asks (D-110-1):
//!
//! - `footnote` (the base stylesheet's for footnotes): a Word footnote,
//!   its blocks in `Footnote Text` and the styles based on it, referred
//!   to from its anchor in Word's `footnote reference` style. Word
//!   numbers a footnote whose marker is its number, restarting as the
//!   document restarts them (`page { counter-reset: footnote; }` on each
//!   page, a section's own restarts in each section); any other note
//!   shows its marker as a custom mark, or `*` where it has none. A margin
//!   figure's caption and picture are in the note.
//! - `text-box` (the initial value, so margin notes'): a text box in the
//!   margin column beside the line of its anchor, its paragraphs in the
//!   styles their export names give, else `Normal`, as a table cell's.
//!
//! A note that holds a table, and a note inside a footnote, is written as
//! paragraphs after the paragraph of its anchor, with a warning, as is a
//! footnote anchored in a text box, which Word cannot hold.
//!
//! A block that stands in the margin beside the flow (`placement: margin`,
//! #966) has no anchor in the text. Its text box is anchored at the last
//! paragraph that starts above it on the page where layout sets it, and
//! its footnote's mark starts the paragraph after it, or ends the one
//! before it.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use folio_component::{Abs, Location, MAX_ROMAN, Value, roman};
use folio_core::resolve::{Resolution, Target};
use folio_core::text::{CollectedParagraph, TableRole, TextAnchor, TextBlock, TextFlow};
use folio_ooxml::docx::drawing::{
    Anchored, Distance, Floated, PosAlign, Position, Relative, Wrap, WrapText,
};
use folio_ooxml::docx::{
    Block, Docx, Inline, LineHeight, NoteFormat, NoteMark, NoteNumbering, NoteSeparator, Paragraph,
    ParagraphFormat, Restart, Run, SectionStart, VertAlign,
};
use folio_ooxml::provenance::ProvenanceId;
use folio_syntax::Span;

use super::Cx;
use super::backdrop::in_word;
use super::body::Item;
use super::drawing::Place;
use super::styles::{TextLine, twips};

/// The mark of a note Word cannot number: one without a marker.
const UNMARKED: &str = "*";

/// What the walk records of notes.
#[derive(Debug, Default)]
pub(super) struct State {
    /// What each note of the text stage becomes, by its index.
    plans: HashMap<usize, Plan>,
    /// The footnotes, in the order of their anchors.
    footnotes: Vec<Note>,
    /// The margin notes kept in the margin, in the order of their anchors.
    boxes: Vec<Note>,
    /// The footnotes' blocks, once taken out of the body.
    taken: Vec<Taken>,
    /// How far below the top of its anchor's paragraph in Folio the
    /// paragraph of Word that holds an anchor starts, by the note, where a
    /// paragraph is written line by line ([`super::overlay`]).
    pub(super) tops: HashMap<ProvenanceId, Abs>,
    /// What a placed text box is level with, by its note ([`level`]).
    levels: HashMap<ProvenanceId, Level>,
    /// The margin columns of the notes layout sets in one, with the widths
    /// of the bodies beside them ([`columns`]), once one is written.
    columns: Option<HashMap<Location, (Column, Abs)>>,
    /// Whether the walk is in a note's blocks.
    inside: bool,
    /// Whether it is in the blocks of a note's text box.
    boxing: bool,
}

impl State {
    /// Whether the walk is in the blocks of a note's text box.
    pub(super) fn boxing(&self) -> bool {
        self.boxing
    }

    /// Whether a draft is a note's that leaves the flow: a footnote's or a
    /// text box's.
    pub(super) fn holds(&self, draft: usize) -> bool {
        (self.footnotes.iter().chain(&self.boxes)).any(|n| n.drafts.contains(&draft))
    }

    /// The drafts of the notes written as text boxes in the margin, where
    /// a drawing is its picture, as Word nests no text box in another:
    /// those planned as boxes less those whose drafts hold a table, which
    /// [`take`] leaves in the body (`table` tells a table's draft).
    pub(super) fn boxed(&self, table: impl Fn(usize) -> bool) -> Vec<Range<usize>> {
        self.boxes
            .iter()
            .filter(|b| !b.drafts.clone().any(&table))
            .map(|b| b.drafts.clone())
            .collect()
    }

    /// The drafts of the footnotes, where Word has no text boxes.
    pub(super) fn footnoted(&self) -> Vec<Range<usize>> {
        self.footnotes.iter().map(|f| f.drafts.clone()).collect()
    }
}

/// What a placed text box is level with: paragraphs as indices into the text
/// stage's.
#[derive(Debug)]
struct Level {
    /// The paragraph it is anchored at, unless Word gets that line by line.
    host: Option<usize>,
    /// Where its anchor is in that paragraph's text.
    at: usize,
    /// How far below the place its distance is from layout sets the
    /// baseline of the first line: `None` for a distance from the anchor's
    /// line, which starts with half of its leading.
    baseline: Option<Abs>,
    /// The paragraph it starts with, if it starts with one.
    first: Option<usize>,
    /// How far below the box's top layout sets its first baseline.
    start: Abs,
    /// Where it starts on a later page than the first: how far its top is
    /// below the body's.
    page_top: Option<Abs>,
    /// The width of the body of the page layout sets the box on.
    body: Abs,
}

/// How Word sets the lines of a paragraph.
#[derive(Debug, Copy, Clone)]
enum Lines {
    /// Each this high, in twentieths of a point, as on a baseline grid.
    Exact(u32),
    /// At least as high as this.
    Loose(LineHeight),
}

impl Lines {
    /// How far below its top Word sets the baseline of a line of `text`, in
    /// twentieths of a point: four fifths down an exact one, in every font.
    fn baseline(self, text: TextLine) -> f64 {
        match self {
            Self::Exact(height) => f64::from(height) * super::styles::EXACT_BASELINE,
            Self::Loose(line) => text.word_baseline(line),
        }
    }
}

/// What a note becomes.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
enum Plan {
    /// A Word footnote, by its index in [`State::footnotes`].
    Footnote(usize),
    /// A text box in the margin, by its index in [`State::boxes`].
    Box(usize),
    /// Paragraphs after the paragraph of its anchor.
    After,
}

/// A note written as a footnote or a text box.
#[derive(Debug)]
struct Note {
    /// The drafts of its blocks.
    drafts: Range<usize>,
    location: Location,
    /// The paragraph that anchors it, where layout sets that paragraph
    /// in a box of its own: not one of several paragraphs of an element,
    /// which share its location and box.
    anchor: Option<Location>,
    /// The paragraph that anchors it, as an index into the text stage's,
    /// and where its anchor starts in that paragraph's text.
    paragraph: Option<(usize, usize)>,
    span: Span,
    provenance: ProvenanceId,
    /// For a footnote, the marker Folio sets before its text, which Word's
    /// mark replaces.
    marker: Option<String>,
    /// The mark Word shows in place of its number, if any.
    custom: Option<String>,
    /// For a footnote, its first paragraph, as an index into the text
    /// stage's, and whether it starts with it.
    first: Option<(usize, bool)>,
    /// Folio's text for its mark.
    text: String,
    /// Whether it is a margin note, which layout sets in the margin.
    margin: bool,
    /// Whether it is a block beside the flow, which no paragraph anchors.
    beside: bool,
    /// Whether, as one, it ends its parent's content, so that layout sets
    /// it level with the last line before it (SPEC §7.6).
    ends: bool,
    /// Its element's name.
    element: String,
    /// Its `wrap-gap`, the distance a margin figure that `bleed` lets into
    /// the body keeps from the text beside it (SPEC §7.6).
    gap: Abs,
    /// Its margin column and the width of the body beside it ([`column`]).
    column: (Column, Abs),
}

/// A footnote's blocks, out of the body.
#[derive(Debug, Default)]
struct Taken {
    blocks: Vec<Block>,
    /// Whether it went back into the body (it holds a table).
    kept: bool,
}

/// Whether a block is a margin note's (SPEC §7.6).
pub(super) fn is_margin_note(block: &TextBlock) -> bool {
    block.margin
}

pub(super) fn is_footnote(block: &TextBlock) -> bool {
    block.element.namespace.is_none() && block.element.name.as_str() == "footnote"
}

/// Whether a note holds a table, which a footnote or text box cannot be
/// made with.
fn holds_table(block: &TextBlock) -> bool {
    matches!(block.table, Some(TableRole::Grid { .. }))
        || block.children.iter().any(|child| match child {
            TextFlow::Block(child) => holds_table(child),
            TextFlow::Paragraph(_) => false,
        })
}

/// What a note's `docx-note` asks: a footnote or else a text box.
fn wants_footnote(cx: &Cx<'_>, note: &TextBlock) -> bool {
    matches!(
        note.style.value(cx.props, cx.props.builtin("docx-note")),
        Some(Value::Keyword(k)) if k.as_str() == "footnote"
    )
}

/// Writes what an anchor of a footnote or margin note in a paragraph
/// becomes, where the piece of the paragraph's text from `from` is in it,
/// and returns whether the piece's text is left out: a footnote's mark
/// replaces it. A text box is anchored at the anchor's start, and its
/// marker, if any, stays as raised text.
pub(super) fn at_anchor(
    cx: &mut Cx<'_>,
    paragraph: &CollectedParagraph,
    anchor: &TextAnchor,
    from: usize,
    items: &mut Vec<Item>,
) -> bool {
    let Some(note) = cx.collected.notes.get(anchor.note) else {
        return false;
    };
    let start = from == anchor.range.start;
    let plan = match cx.notes.plans.get(&anchor.note) {
        Some(plan) => *plan,
        None => {
            let plan = plan(cx, paragraph, anchor, note);
            cx.notes.plans.insert(anchor.note, plan);
            plan
        }
    };
    match plan {
        Plan::Footnote(index) => {
            if start {
                let note = &cx.notes.footnotes[index];
                items.push(Item::Inline(reference(note, index)));
            }
            true
        }
        Plan::Box(index) => {
            if start {
                let note = &cx.notes.boxes[index];
                items.push(Item::Inline(empty_box(note)));
            }
            false
        }
        Plan::After => false,
    }
}

/// The text box of a note, at its anchor's line, before [`take`] fills and
/// places it.
fn empty_box(note: &Note) -> Inline {
    Inline::Anchored(Box::new(Anchored {
        content: Floated::TextBox(Vec::new()),
        width: 0,
        height: 0,
        horizontal: Position::Offset(Relative::Margin, 0),
        vertical: Position::Offset(Relative::Line, 0),
        wrap: Wrap::Square(WrapText::Both),
        distance: Distance::default(),
        name: note.element.clone(),
        alt: String::new(),
        // Word moves notes it may not overlap sideways as well as down,
        // into the text (#1064); Folio's stacking keeps them apart where it
        // carries over to Word, a note moved to another page included
        // (D-1101-1).
        overlap: true,
        look: None,
        provenance: note.provenance,
    }))
}

/// The reference of footnote `index` in the text.
fn reference(note: &Note, index: usize) -> Inline {
    let mut mark = NoteMark::new(Some(index), note.provenance);
    mark.custom = note.custom.clone();
    mark.text = note.text.clone();
    Inline::Note(mark)
}

/// The index of `paragraph` in `paragraphs`, which holds it.
fn index_of(paragraphs: &[CollectedParagraph], paragraph: &CollectedParagraph) -> Option<usize> {
    let size = size_of::<CollectedParagraph>().max(1);
    let start = paragraphs.as_ptr() as usize;
    let at = (paragraph as *const CollectedParagraph as usize).checked_sub(start)?;
    let index = at / size;
    (at % size == 0 && index < paragraphs.len()).then_some(index)
}

/// Decides what a note becomes, where its anchor is first written.
fn plan(
    cx: &mut Cx<'_>,
    paragraph: &CollectedParagraph,
    anchor: &TextAnchor,
    note: &TextBlock,
) -> Plan {
    // A note inside a footnote is not placed (SPEC §7.8), and a note
    // that holds a table cannot be made a footnote or text box here.
    if cx.note_style || holds_table(note) {
        return Plan::After;
    }
    let provenance = cx.id(note.span, note.location);
    let text: String = paragraph
        .paragraph
        .text
        .get(anchor.range.clone())
        .unwrap_or_default()
        .chars()
        .filter(|c| *c != folio_text::OBJECT)
        .collect();
    let resolution = folio_core::pipeline::resolution(cx.db, cx.build);
    let column = column(cx, note);
    let mut made = Note {
        drafts: 0..0,
        location: note.location,
        paragraph: index_of(&cx.collected.paragraphs, paragraph).map(|i| {
            let (laid, from) = cx.run_ins.laid(i);
            (laid, from + anchor.range.start)
        }),
        // Kept by [`take`] only where no other paragraph shares it.
        anchor: Some(paragraph.location),
        span: note.span,
        provenance,
        marker: None,
        custom: None,
        first: None,
        text: text.clone(),
        margin: is_margin_note(note),
        beside: false,
        ends: false,
        element: note.element.to_string(),
        gap: wrap_gap(cx, note),
        column,
    };
    if !wants_footnote(cx, note) {
        // A text box (a float out of the flow, [`super::drawing::out_of_flow`],
        // or a note's) holds no text box: the note follows.
        if cx.render.floats.open > 0 {
            return Plan::After;
        }
        cx.notes.boxes.push(made);
        return Plan::Box(cx.notes.boxes.len() - 1);
    }
    // Word numbers a footnote whose marker is its number; any other note
    // shows its marker.
    let numbered = is_footnote(note)
        && !text.is_empty()
        && resolution.is_some_and(|r| {
            r.footnotes.iter().any(|f| {
                f.location == note.location
                    && f.numbered_marker
                    && f.pattern.as_ref().is_some_and(|p| p.counts())
            }) && word_counts(r, note.location)
        });
    if !numbered {
        made.custom = Some(match text.is_empty() {
            true => UNMARKED.to_owned(),
            false => text.clone(),
        });
        if text.is_empty() {
            made.text = UNMARKED.to_owned();
        }
    }
    made.marker = resolution
        .and_then(|r| r.marker(note.location))
        .filter(|m| m.part.is_none())
        .map(|m| m.text.to_string());
    cx.notes.footnotes.push(made);
    Plan::Footnote(cx.notes.footnotes.len() - 1)
}

/// Writes the notes anchored in a paragraph after it: their drafts, which
/// [`take`] makes a footnote or text box, or paragraphs after it.
pub(super) fn after_paragraph<'a>(cx: &mut Cx<'a>, paragraph: &CollectedParagraph) {
    if paragraph.notes.is_empty() {
        return;
    }
    let collected = cx.collected;
    for anchor in &paragraph.notes {
        let Some(note) = collected.notes.get(anchor.note) else {
            continue;
        };
        // A paragraph that is not written sets no mark: its notes follow
        // it as paragraphs.
        let plan = cx
            .notes
            .plans
            .get(&anchor.note)
            .copied()
            .unwrap_or(Plan::After);
        write(cx, note, plan);
    }
}

/// Writes the blocks of `note`, which `plan` makes a footnote, a text box
/// or paragraphs.
fn write<'a>(cx: &mut Cx<'a>, note: &'a TextBlock, plan: Plan) {
    let start = cx.drafts.len();
    let place = std::mem::take(&mut cx.place);
    let width = cx.width;
    let within = std::mem::replace(&mut cx.notes.inside, true);
    // A margin note's pictures, and a text box's, are as wide as the margin
    // column lets them be.
    if is_margin_note(note) || matches!(plan, Plan::Box(_)) {
        cx.width = column(cx, note).0.width;
    }
    match plan {
        Plan::After => {
            warn_after(cx, note.span);
            let inside = cx.note_style || is_footnote(note);
            let outer = std::mem::replace(&mut cx.note_style, inside);
            cx.block(note);
            cx.note_style = outer;
        }
        Plan::Footnote(index) => {
            let outer = std::mem::replace(&mut cx.note_style, true);
            cx.block(note);
            cx.note_style = outer;
            cx.notes.footnotes[index].drafts = start..cx.drafts.len();
            cx.notes.footnotes[index].first = first_paragraph(note);
        }
        Plan::Box(index) => {
            // A text box is a story of its own: none of the blocks around
            // its anchor reaches it, as none reaches a cell.
            let root: &'a TextBlock = &cx.collected.root;
            let enclosing = std::mem::replace(&mut cx.enclosing, vec![root]);
            // Nor does the frame of the document's root.
            let floor = std::mem::replace(&mut cx.frame_floor, 1);
            let around = cx.enter_cell(super::styles::CellEdges::Kept);
            // Its floats, and the margin notes in it, stay in it: a text box
            // holds no text box (`render.floats.open`).
            cx.render.floats.open += 1;
            let boxing = std::mem::replace(&mut cx.notes.boxing, true);
            cx.block(note);
            cx.notes.boxing = boxing;
            cx.render.floats.open -= 1;
            cx.leave_cell(around);
            cx.frame_floor = floor;
            cx.enclosing = enclosing;
            cx.notes.boxes[index].drafts = start..cx.drafts.len();
        }
    }
    cx.notes.inside = within;
    cx.width = width;
    cx.place = place;
}

/// Whether a block stands in the margin and nothing in the text follows it
/// in its parent.
pub(super) fn ends_parent(cx: &Cx<'_>, block: &TextBlock) -> bool {
    if !is_margin_note(block) {
        return false;
    }
    let Some(parent) = cx.enclosing.last() else {
        return false;
    };
    let is_it = |child: &TextFlow| matches!(child, TextFlow::Block(b) if std::ptr::eq(b, block));
    let mut after = parent.children.iter().skip_while(|child| !is_it(child));
    after.next().is_some()
        && after.all(|child| matches!(child, TextFlow::Block(b) if is_margin_note(b)))
}

/// Writes a block that stands in the margin beside the flow it is written
/// in (`placement: margin`, SPEC §7.6, #966) as a margin note, and returns
/// whether it did: not for any other block, nor for the blocks of a note
/// being written. `ends` where it stands beside what is before it.
pub(super) fn beside<'a>(cx: &mut Cx<'a>, block: &'a TextBlock, ends: bool) -> bool {
    if !is_margin_note(block) || block.part.is_some() || cx.notes.inside {
        return false;
    }
    // Where Word can hold no note: in a text box, a table's cell or a
    // footnote.
    let held = cx.note_style || cx.render.floats.open > 0 || !cx.render.cells.is_empty();
    if held || holds_table(block) {
        write(cx, block, Plan::After);
        return true;
    }
    let column = column(cx, block);
    let mut made = Note {
        drafts: 0..0,
        location: block.location,
        anchor: None,
        paragraph: None,
        span: block.span,
        provenance: cx.id(block.span, block.location),
        marker: None,
        custom: None,
        first: None,
        text: String::new(),
        margin: true,
        beside: true,
        ends,
        element: block.element.to_string(),
        gap: wrap_gap(cx, block),
        column,
    };
    let plan = if wants_footnote(cx, block) {
        made.custom = Some(UNMARKED.to_owned());
        made.text = UNMARKED.to_owned();
        cx.notes.footnotes.push(made);
        Plan::Footnote(cx.notes.footnotes.len() - 1)
    } else {
        cx.notes.boxes.push(made);
        Plan::Box(cx.notes.boxes.len() - 1)
    };
    write(cx, block, plan);
    true
}

/// A margin column (SPEC §7.6): its side, width and gap from the body.
#[derive(Debug, Copy, Clone)]
struct Column {
    outer: bool,
    width: Abs,
    gap: Abs,
}

impl Column {
    /// The margin column of a master, or one in its far margin, 5mm from
    /// the body and from the edge, where it has none.
    fn of(master: &folio_core::layout::PageMaster) -> Self {
        match &master.margin_column {
            Some(column) => Self {
                outer: column.outer,
                width: column.width,
                gap: column.gap,
            },
            // Within the margin, however narrow: 5mm from the body and
            // the edge, or a quarter of the margin from each.
            None => {
                let far = master.far.max(Abs::zero());
                let gap = Abs::mm(5.0).min(far / 4.0);
                Self {
                    outer: true,
                    width: (far - gap - gap).max(Abs::zero()),
                    gap,
                }
            }
        }
    }
}

/// The margin column of the page layout sets `note` on, which one moved on
/// from a full column may not share with its anchor (SPEC §7.6), and the
/// width of that page's body: for a note layout sets in no margin, those of
/// the master the blocks being written are on.
fn column(cx: &mut Cx<'_>, note: &TextBlock) -> (Column, Abs) {
    if cx.notes.columns.is_none() {
        cx.notes.columns = Some(columns(cx));
    }
    let set = cx.notes.columns.as_ref();
    if let Some(column) = set.and_then(|columns| columns.get(&note.location)) {
        return *column;
    }
    let master = super::sections::page_master(cx);
    (Column::of(&master), master.body.size.width)
}

/// The margin columns, with the widths of the bodies, of the pages layout
/// sets the build's margin notes on.
fn columns(cx: &Cx<'_>) -> HashMap<Location, (Column, Abs)> {
    fn margin(block: &TextBlock, out: &mut HashSet<Location>) {
        if is_margin_note(block) {
            out.insert(block.location);
        }
        for child in &block.children {
            if let TextFlow::Block(child) = child {
                margin(child, out);
            }
        }
    }
    let mut wanted = HashSet::new();
    margin(&cx.collected.root, &mut wanted);
    for note in cx.collected.notes.iter() {
        margin(note, &mut wanted);
    }
    if wanted.is_empty() {
        return HashMap::new();
    }
    let settled = folio_core::pipeline::settle(cx.db, cx.build).clone();
    let pass = cx.build.pass_of(cx.db, settled);
    let Some(pages) = folio_core::layout::pages(cx.db, pass).as_ref() else {
        return HashMap::new();
    };
    super::drawing::places(pages, &wanted)
        .into_iter()
        .filter_map(|(location, place)| {
            let master = &pages.pages.get(place.page)?.master;
            master.margin_column.as_ref()?;
            Some((location, (Column::of(master), master.body.size.width)))
        })
        .collect()
}

/// Takes the drafts of footnotes and of margin notes in text boxes out of
/// the body's drafts, made into blocks: a footnote's to
/// [`finish`], with Word's mark in place of Folio's marker, and a margin
/// note's into its text box at its anchor. A note whose drafts hold a
/// table stays in the body, its mark raised text.
pub(super) fn take(
    cx: &mut Cx<'_>,
    made: &mut [(Option<usize>, Vec<Block>)],
    floats: &super::drawing::Floats,
) {
    let footnotes = std::mem::take(&mut cx.notes.footnotes);
    let boxes = std::mem::take(&mut cx.notes.boxes);
    // The drafts of tables' cells, where a note would stand in its cell.
    let tables: Vec<Range<usize>> = made
        .iter()
        .enumerate()
        .filter_map(|(at, (mark, _))| Some(at..cx.tables.end((*mark)?)?))
        .collect();
    // The drafts of the body that a note beside the flow is no neighbour
    // of: notes', floats' and a table of contents' entries.
    let apart: HashSet<usize> = match footnotes.iter().chain(&boxes).any(|n| n.beside) {
        false => HashSet::new(),
        true => footnotes
            .iter()
            .chain(&boxes)
            .map(|n| n.drafts.clone())
            .chain(floats.list.iter().map(|f| f.drafts.clone()))
            .flatten()
            .chain(super::fields::entries(cx))
            .collect(),
    };
    let body = floats.body.unwrap_or(made.len()).min(made.len());
    // `mark` for a footnote's mark, which no display formula takes: Word
    // sets one that shares its paragraph with text in the line.
    let neighbour = |made: &[(Option<usize>, Vec<Block>)], note: &Note, mark: bool| {
        let drafts = &note.drafts;
        let hosts = |d: &usize| {
            !apart.contains(d)
                && anchorable(made, &tables, *d)
                && !(mark && holds_display(&made[*d].1))
        };
        let after = || (drafts.end..body).find(hosts).map(|d| (d, true));
        let before = || (0..drafts.start).rev().find(hosts).map(|d| (d, false));
        match note.ends {
            true => before().or_else(after),
            false => after().or_else(before),
        }
    };
    let mut marks: HashMap<usize, usize> = HashMap::new();
    let mut taken = Vec::with_capacity(footnotes.len());
    for (index, note) in footnotes.iter().enumerate() {
        let host = neighbour(made, note, true).filter(|_| note.beside);
        if holds_table_drafts(made, &note.drafts) || (note.beside && host.is_none()) {
            warn_after(cx, note.span);
            unmark(made, index);
            taken.push(Taken {
                blocks: Vec::new(),
                kept: true,
            });
            continue;
        }
        let mut blocks: Vec<Block> = made
            .get_mut(note.drafts.clone())
            .into_iter()
            .flatten()
            .flat_map(|(_, blocks)| std::mem::take(blocks))
            .collect();
        start_note(&mut blocks, note);
        if let Some((draft, start)) = host {
            // After the marks put there before it, in the notes' order.
            let before = marks.entry(draft).or_insert(0);
            let at = start.then_some(*before);
            *before += usize::from(start);
            insert(made, draft, at, reference(note, index));
        }
        taken.push(Taken {
            blocks,
            kept: false,
        });
    }
    cx.notes.taken = taken;
    let footnotes_kept: Vec<Range<usize>> = footnotes.iter().map(|n| n.drafts.clone()).collect();
    // Kept for the numbering ([`finish`]).
    cx.notes.footnotes = footnotes;
    if boxes.is_empty() {
        return;
    }
    if cx.plain.is_some() {
        beside_text(cx, made, boxes, floats, neighbour);
        return;
    }
    // A paragraph that shares its location with others (several
    // paragraphs of one element) has no box of its own in layout.
    let mut shared: HashMap<Location, usize> = HashMap::new();
    for paragraph in cx.collected.paragraphs.iter() {
        *shared.entry(paragraph.location).or_default() += 1;
    }
    let mut boxes = boxes;
    for note in &mut boxes {
        note.anchor = note.anchor.filter(|a| shared.get(a) == Some(&1));
    }
    let found = places(cx, &boxes, floats, &shared);
    let mirrored = mirrored(cx);
    // The drafts no moved note is anchored at: notes' own, floats' set
    // out of the flow, and the entries of a table of contents, which Word
    // writes again (#108).
    let mut own: HashSet<usize> = boxes.iter().flat_map(|n| n.drafts.clone()).collect();
    own.extend(footnotes_kept.iter().flat_map(|d| d.clone()));
    own.extend(
        floats
            .list
            .iter()
            .filter(|f| found.floated.contains(&f.location))
            .flat_map(|f| f.drafts.clone()),
    );
    own.extend(super::fields::entries(cx));
    let mut first_draft: HashMap<usize, usize> = HashMap::new();
    let mut written: Vec<(usize, usize)> =
        floats.paragraphs.iter().map(|(d, p)| (*d, *p)).collect();
    written.sort_unstable();
    for (draft, paragraph) in written {
        if !own.contains(&draft) {
            first_draft.entry(paragraph).or_insert(draft);
        }
    }
    let (places, paragraphs, starts) = (found.notes, found.paragraphs, found.starts);
    for note in &boxes {
        // A block beside the flow is anchored at a paragraph near it, one
        // on the page layout sets it on where there is one (below).
        let near = neighbour(made, note, false).filter(|_| note.beside);
        let kept = holds_table_drafts(made, &note.drafts) || (note.beside && near.is_none());
        if let Some((draft, _)) = near.filter(|_| !kept) {
            insert(made, draft, Some(0), empty_box(note));
        }
        // The paragraph the box starts with: none where that is a display.
        let first = (note.drafts.clone())
            .find(|d| made.get(*d).is_some_and(|(_, blocks)| !blocks.is_empty()))
            .and_then(|d| floats.paragraphs.get(&d).copied());
        let blocks: Vec<Block> = match kept {
            true => Vec::new(),
            false => made
                .get_mut(note.drafts.clone())
                .into_iter()
                .flatten()
                .flat_map(|(_, blocks)| std::mem::take(blocks))
                .collect(),
        };
        if kept {
            warn_after(cx, note.span);
        }
        // Where layout sets it, and as large; else in its column, a line
        // high, growing to fit its text.
        // A footnote's place is at the page's foot, not in the margin.
        let set = places.get(&note.location).filter(|_| note.margin);
        let place = set.map(|set| &set.place);
        let (column, body) = match set {
            Some(set) => (set.column, set.body),
            None => note.column,
        };
        let width = place.map_or(column.width, |place| place.size.width);
        let height = place.map_or(Abs::pt(12.0), |place| place.size.height);
        let horizontal = horizontal(body, mirrored, column, set.map(|s| (&s.place, s.enters)));
        // Down the page: as far below the top of its anchor's paragraph
        // as layout sets it, where both are on one page, so that notes
        // Folio stacks stay stacked; else level with its anchor's line.
        let mut placed = place.is_some();
        let mut baseline = None;
        let mut vertical = place
            .zip(note.anchor.and_then(|anchor| paragraphs.get(&anchor)))
            .filter(|(place, paragraph)| place.page == paragraph.page)
            .map(|(place, paragraph)| {
                let top = cx.notes.tops.get(&note.provenance);
                let top = paragraph.at.y + top.copied().unwrap_or(Abs::zero());
                baseline = Some(paragraph.baseline);
                Position::Offset(Relative::Paragraph, emu(place.at.y - top))
            })
            // A paragraph that began on an earlier page: as far from the
            // top of its anchor's line as layout sets it (D-965-4).
            .unwrap_or_else(|| {
                let line = set
                    .and_then(|set| set.line)
                    .filter(|_| !set.is_some_and(|s| s.moved));
                let from = place.zip(line).map(|(place, line)| place.at.y - line);
                placed = from.is_some();
                Position::Offset(Relative::Line, from.map_or(0, emu))
            });
        // A note layout sets on another page than its anchor's line,
        // moved on from a full column (SPEC §7.6), goes to a paragraph that
        // starts on that page (#1076), as far below that paragraph's top
        // as layout sets it there (D-1101-1): so it keeps
        // its place among the notes layout sets on that page, each by its
        // own paragraph, whatever page Word's own breaks put them on, and
        // never stands over the notes before it. With none, it stays by
        // its anchor, which the export report lists.
        let mut moved = None;
        let mut host = match near {
            Some((draft, _)) => floats.paragraphs.get(&draft).copied(),
            None => note.paragraph.map(|(p, _)| p),
        };
        if let Some(set) = set.filter(|set| set.moved && !kept) {
            // The paragraphs that can anchor it: of the body, starting on
            // its page with a box of their own there.
            let candidates: Vec<(usize, usize, Abs)> = set
                .starting
                .iter()
                .filter(|p| Some(**p) != note.paragraph.map(|(p, _)| p))
                .filter_map(|p| {
                    let draft = first_draft.get(p).copied()?;
                    let start = starts.get(p).filter(|s| s.page == set.place.page)?;
                    anchorable(made, &tables, draft).then_some((*p, draft, start.at.y))
                })
                .collect();
            // The last that starts at or above its top, so that it stands
            // below that paragraph's top, never above it; else the first,
            // the note at its top.
            let target = candidates
                .iter()
                .rev()
                .find(|(_, _, top)| *top <= set.place.at.y)
                .or(candidates.first())
                .copied();
            moved = target.map(|(_, draft, _)| draft);
            match target {
                Some((paragraph, _, top)) => {
                    (host, placed) = (Some(paragraph), true);
                    baseline = starts.get(&paragraph).map(|s| s.baseline);
                    let below = (set.place.at.y - top).max(Abs::zero());
                    vertical = Position::Offset(Relative::Paragraph, emu(below));
                }
                None if note.beside => {
                    placed = false;
                    vertical = Position::Offset(Relative::Paragraph, 0);
                }
                None => {
                    let element = note.element.clone();
                    cx.omitted.push(folio_ooxml::docx::Omitted {
                        property: "margin-column".into(),
                        element,
                        at: Some(note.provenance),
                    });
                }
            }
        }
        if let Some((host, place)) = host.filter(|_| placed).zip(place) {
            let at = note.paragraph.map_or(0, |(_, at)| at);
            // A paragraph written line by line has its place by its lines.
            let by_lines = moved.is_none() && cx.notes.tops.contains_key(&note.provenance);
            let start = match moved {
                Some(_) => starts.get(&host),
                None => note.anchor.and_then(|anchor| paragraphs.get(&anchor)),
            };
            let page_top = start.filter(|s| s.page > 0).map(|s| s.at.y);
            let host = (!by_lines).then_some(host);
            let level = Level {
                host,
                at,
                baseline,
                first,
                start: place.baseline,
                page_top,
                body,
            };
            cx.notes.levels.insert(note.provenance, level);
        }
        // A margin figure that `bleed` lets into the body keeps the text
        // it wraps `wrap-gap` from it, as layout does, on both sides, as
        // Word's pages need not fall on the sides of Folio's.
        let distance = match set.filter(|set| set.enters) {
            Some(_) => {
                let gap = emu(note.gap);
                Distance {
                    left: gap,
                    right: gap,
                    ..Distance::default()
                }
            }
            None => Distance::default(),
        };
        fill(made, note.provenance, |anchored| {
            if kept {
                return false;
            }
            anchored.distance = distance;
            anchored.content = Floated::TextBox(blocks.clone());
            anchored.width = emu(width).max(1);
            anchored.height = emu(height).max(1);
            anchored.horizontal = horizontal;
            anchored.vertical = vertical;
            true
        });
        if let Some(draft) = moved {
            relocate(made, note.provenance, draft);
        }
    }
}

/// Writes the margin notes of an easy-to-edit document as text boxes in the
/// margin, level with the line that anchors them. The notes of one
/// paragraph, and those layout sets right below each other or moves on to
/// the next page as the one before leaves them no room, share a box, so that
/// none stands over another.
fn beside_text(
    cx: &mut Cx<'_>,
    made: &mut [(Option<usize>, Vec<Block>)],
    notes: Vec<Note>,
    floats: &super::drawing::Floats,
    neighbour: impl Fn(&[(Option<usize>, Vec<Block>)], &Note, bool) -> Option<(usize, bool)>,
) {
    let mirrored = mirrored(cx);
    let placed = {
        let settled = super::body::settled(cx);
        let wanted = notes.iter().map(|note| note.location).collect();
        (folio_core::layout::pages(cx.db, settled).as_ref())
            .map(|pages| super::drawing::places(pages, &wanted))
            .unwrap_or_default()
    };
    // Whether layout sets a note on the page after another's, or on its page.
    let next = |note: &Note, other: &Note| {
        let page = |note: &Note| placed.get(&note.location).map(|place| place.page);
        let (note, other) = (page(note), page(other));
        note.is_some() && (note == other || note == other.map(|page| page + 1))
    };
    // The notes that layout sets on another page than their anchor's.
    let moved: HashSet<Location> = places(cx, &notes, floats, &HashMap::new())
        .notes
        .into_iter()
        .filter_map(|(location, set)| set.moved.then_some(location))
        .collect();
    // Whether layout sets a note right below another, pushed down by it.
    let below = |note: &Note, other: &Note| {
        let (Some(note), Some(other)) = (placed.get(&note.location), placed.get(&other.location))
        else {
            return false;
        };
        let gap = note.at.y - (other.at.y + other.size.height);
        note.page == other.page && gap >= Abs::pt(-1.0) && gap < Abs::pt(24.0)
    };
    let mut boxes: Vec<(&Note, &Note, Vec<Block>)> = Vec::new();
    for note in &notes {
        let near = neighbour(made, note, false).filter(|_| note.beside);
        if holds_table_drafts(made, &note.drafts) || (note.beside && near.is_none()) {
            warn_after(cx, note.span);
            fill(made, note.provenance, |_| false);
            continue;
        }
        if let Some((draft, _)) = near {
            insert(made, draft, Some(0), empty_box(note));
        }
        let blocks: Vec<Block> = (made.get_mut(note.drafts.clone()).into_iter().flatten())
            .flat_map(|(_, blocks)| std::mem::take(blocks))
            .collect();
        let blocks = super::plain::in_note_frame(cx, note.location, blocks);
        let after = boxes.len().checked_sub(1);
        let displaced = !note.beside && moved.contains(&note.location);
        let shared = (boxes.iter_mut().enumerate()).find(|(at, (first, last, _))| {
            below(note, last)
                || displaced && Some(*at) == after && next(note, last)
                || note.paragraph.is_some()
                    && note.paragraph.map(|p| p.0) == first.paragraph.map(|p| p.0)
        });
        match shared {
            Some((_, (_, last, content))) => {
                *last = note;
                content.extend(blocks);
                fill(made, note.provenance, |_| false);
            }
            None => boxes.push((note, note, blocks)),
        }
    }
    for (note, _, mut blocks) in boxes {
        // Word ends a text box with a paragraph.
        if matches!(blocks.last(), Some(Block::Table(_))) {
            blocks.push(Block::Paragraph(super::plain::spacer()));
        }
        let (column, body) = note.column;
        fill(made, note.provenance, |anchored| {
            anchored.content = Floated::TextBox(blocks.clone());
            anchored.width = emu(column.width).max(1);
            anchored.height = emu(Abs::pt(12.0));
            anchored.horizontal = horizontal(body, mirrored, column, None);
            anchored.vertical = Position::Offset(Relative::Line, 0);
            true
        });
    }
}

/// Moves the text boxes [`take`] placed by how much lower Word sets the
/// text of their lines than Folio, less how much lower it sets what they
/// start with (#1819), so that they stand level with their lines as layout
/// has them: Word puts the height a line has beyond its text above it,
/// where Folio puts half of its leading on each side, and keeps the space
/// before a box's first paragraph, which layout drops.
pub(super) fn level(cx: &Cx<'_>, docx: &mut Docx) {
    let levels = &cx.notes.levels;
    if levels.is_empty() {
        return;
    }
    let settled = folio_core::pipeline::settle(cx.db, cx.build).clone();
    let pass = cx.build.pass_of(cx.db, settled);
    // One without styles gives the document none of its own.
    let template = (docx.template.as_ref().map(|t| &*t.dotx)).filter(|t| t.styles.is_some());
    let (styles, defaults) = (&docx.styles, &docx.defaults.paragraph);
    let line = |paragraph: &Paragraph| {
        // The nearest that says either says all of it.
        let said = in_word(paragraph, styles, template, |f| {
            (f.line_exact.is_some() || f.line.is_some()).then_some((f.line_exact, f.line))
        });
        match (said, template) {
            (Some((Some(exact), _)), _) => Some(Lines::Exact(exact)),
            (Some((None, line)), _) => line.map(Lines::Loose),
            (None, Some(_)) => Some(Lines::Loose(LineHeight::Multiple(240))),
            (None, None) => defaults.line.map(Lines::Loose),
        }
    };
    let space_before = |paragraph: &Paragraph| {
        in_word(paragraph, styles, template, |f| f.space_before)
            .or(defaults.space_before.filter(|_| template.is_none()))
            .unwrap_or(0)
    };
    let borders = |paragraph: &Paragraph| in_word(paragraph, styles, template, |f| f.borders);
    // The frame Word draws above the text of a paragraph. One that shapes
    // draw has its padding in the space before.
    let frame = |paragraph: &Paragraph| -> f64 {
        borders(paragraph)
            .filter(|borders| !borders.behind || borders.held_top)
            .and_then(|borders| borders.top)
            .map_or(0.0, |top| {
                f64::from(top.space) * 20.0 + f64::from(top.border.width) * 2.5
            })
    };
    let pages = folio_core::layout::pages(cx.db, pass).as_ref();
    // Those that pages break otherwise than the lines of their bodies, and
    // how wide the body is that each paragraph of the pages starts in.
    let mut otherwise: HashSet<usize> = HashSet::new();
    let mut bodies: HashMap<usize, Abs> = HashMap::new();
    for page in pages.iter().flat_map(|pages| pages.pages.iter()) {
        otherwise.extend(page.rebroken.iter().chain(&page.contained).copied());
        for line in &page.lines {
            let width = page.master.body.size.width;
            bodies.entry(line.paragraph).or_insert(width);
        }
    }
    // The line that holds `at` of a paragraph, by the lines of the page it is
    // on: of `body` for one the pages do not list, as in a cell or a note.
    let laid = |index: usize, at: usize, body: Abs| {
        let body = bodies.get(&index).copied().unwrap_or(body);
        let broken = (!otherwise.contains(&index))
            .then(|| folio_core::layout::lines_in(cx.db, pass, body))??;
        (broken.paragraphs.get(index)?.lines.iter()).find(|l| at < l.range.end)
    };
    // The text of a paragraph, with its line that holds `at`, and whether
    // that is all of it: not where the line may hold more than text of the
    // paragraph's own and is broken otherwise.
    let text = |index: usize, at: usize, body: Abs| {
        let paragraph = cx.collected.paragraphs.get(index)?;
        // What runs in to it stands on its lines too.
        let parts = cx.run_ins.parts_of(index);
        let mut segments = parts.iter().flat_map(|&(part, from)| {
            let part = &cx.collected.paragraphs[part];
            (part.paragraph.segments.iter().zip(&part.segments)).map(move |(s, own)| {
                let range = s.range.start + from..s.range.end + from;
                (range, s, own)
            })
        });
        let is_text =
            |s: &folio_text::Segment| matches!(s.kind, folio_text::SegmentKind::Text { .. });
        let text = super::styles::line_height(cx.props, &paragraph.style, cx.faces);
        let Some(line) = laid(index, at, body) else {
            let more = segments.any(|(_, s, own)| {
                let taller = || {
                    let own = super::styles::line_height(cx.props, &own.style, cx.faces);
                    own.baseline() > text.baseline() + 1.0
                };
                match s.kind {
                    folio_text::SegmentKind::Text { .. } => taller(),
                    // The anchor of a note or float draws nothing.
                    folio_text::SegmentKind::Object => !s.is_hidden(),
                }
            });
            return Some((text, !more));
        };
        let on_it = segments.filter(|(range, s, _)| {
            is_text(s) && range.start < line.range.end && range.end > line.range.start
        });
        let text = on_it.fold(text, |text, (_, _, own)| {
            text.beside(super::styles::line_height(cx.props, &own.style, cx.faces))
        });
        Some((text.holding(line.ascent, line.descent), true))
    };
    let runs_in = |b: &Block| matches!(b, Block::Paragraph(p) if p.run_in);
    // How much lower a box's content starts than its top, but for the
    // height of its line where that of the line beside it is not `known`.
    let start = |blocks: &[Block], level: &Level, known: bool| -> f64 {
        let Some(Block::Paragraph(paragraph)) = blocks.first() else {
            return 0.0;
        };
        // Word takes the space, frame and height of a line from what a title
        // runs in to.
        let set = match blocks.iter().find(|b| !runs_in(b)) {
            Some(Block::Paragraph(set)) => set,
            _ => paragraph,
        };
        let space = f64::from(space_before(set));
        // Its frame is as tall in layout, which measures from above it.
        let first = level.first.and_then(|first| text(first, 0, level.body));
        let Some((line, (text, whole))) = line(set).zip(first).filter(|_| known) else {
            return space;
        };
        if !whole {
            return space + line.baseline(text) - text.baseline();
        }
        let mut shown = (paragraph.content.iter())
            .filter(|inline| !matches!(inline, Inline::Mark(_) | Inline::Anchored(_)));
        let alone = match (shown.next(), shown.next()) {
            (Some(Inline::Picture(p) | Inline::FormattedPicture(p, _)), None) => Some(p.height),
            (Some(Inline::Drawing(drawing)), None) => Some(drawing.fallback.height),
            _ => None,
        };
        let ours = level.start.to_pt() * 20.0;
        let lower = match alone {
            // On the foot of its line.
            Some(tall) => {
                let tall = tall as f64 / EMU_PER_TWIP;
                let height = match line {
                    Lines::Exact(height)
                    | Lines::Loose(LineHeight::AtLeast(height) | LineHeight::Exact(height)) => {
                        f64::from(height)
                    }
                    Lines::Loose(LineHeight::Multiple(_)) => 0.0,
                };
                // Its top, which a baseline of its own does not move.
                let up = (level.first.and_then(|first| laid(first, 0, level.body)))
                    .map_or(tall, |l| (l.ascent.to_pt() * 20.0).min(tall));
                (height - tall).max(0.0) - (ours - up)
            }
            None => line.baseline(text) - ours,
        };
        space + frame(set) + lower
    };
    // How tall layout sets the top of the frame of a paragraph's own element.
    let own_frame = |host: usize| {
        let location = cx.collected.paragraphs[host].location;
        frame_above(cx.props, &cx.collected.root, location).map_or(0.0, |top| top.to_pt() * 20.0)
    };
    // How much lower Word sets the lines the boxes are level with, and
    // whether that counts the height of the line.
    let mut lower = HashMap::new();
    let sections: HashSet<usize> = (docx.sections.iter().skip(1))
        .filter(|section| section.start != SectionStart::Continuous)
        .map(|section| section.from)
        .collect();
    each_story(&docx.body, &mut |blocks, body| {
        for (index, block) in blocks.iter().enumerate() {
            let Block::Paragraph(paragraph) = block else {
                continue;
            };
            let boxed = paragraph.content.iter().filter_map(|inline| match inline {
                Inline::Anchored(a) => Some((a.provenance, levels.get(&a.provenance)?)),
                _ => None,
            });
            // What runs in to the paragraph after it stands on its line.
            let set = match blocks[index..].iter().find(|b| !runs_in(b)) {
                Some(Block::Paragraph(set)) => set,
                _ => paragraph,
            };
            for (provenance, level) in boxed {
                let at = level.baseline.map_or(level.at, |_| 0);
                let text = level.host.and_then(|host| text(host, at, level.body));
                // Without them, nothing of how Word sets the line is known.
                let known = text.zip(line(set));
                let by = match level.baseline.filter(|_| level.host.is_some()) {
                    None => known.map_or(0.0, |((text, _), line)| {
                        line.baseline(text) - text.baseline()
                    }),
                    Some(ours) => {
                        // Where its line starts, with what runs in to it.
                        let run_in = blocks[..index].iter().rev().take_while(|b| runs_in(b));
                        let from = index - run_in.count();
                        let breaks = |block: &Block| match block {
                            Block::Paragraph(p) => {
                                in_word(p, styles, template, |f| f.page_break_before) == Some(true)
                            }
                            Block::Table(_) => false,
                        };
                        // In a cell it breaks none.
                        let breaks = body && blocks[from..=index].iter().any(breaks);
                        let starts_page = from == 0 || body && sections.contains(&from) || breaks;
                        let above = match from.checked_sub(1).and_then(|above| blocks.get(above)) {
                            Some(Block::Paragraph(above)) if !starts_page => Some(above),
                            _ => None,
                        };
                        // Below no more than its own frame.
                        let at_top =
                            (level.page_top).is_some_and(|y| y.to_pt() * 20.0 < frame(set) + 0.2);
                        // Word measures from below the space after the
                        // paragraph before, of which and the space before
                        // it takes the larger (#1730). A paragraph that
                        // breaks the page itself has none (#1893), nor has
                        // one that starts a page, but where a section or the
                        // document starts.
                        let before = match breaks || body && at_top && !starts_page {
                            true => 0,
                            false => space_before(set),
                        };
                        let after = above.and_then(|above| {
                            in_word(above, styles, template, |f| f.space_after)
                                .or(defaults.space_after.filter(|_| template.is_none()))
                        });
                        let space = f64::from(before.saturating_sub(after.unwrap_or(0)));
                        // One frame goes round neighbours alike.
                        let sides = |p: &Paragraph| {
                            let indent = |get: fn(&ParagraphFormat) -> Option<i32>| {
                                in_word(p, styles, template, get).unwrap_or(0)
                            };
                            // From the lesser of its indent and first line.
                            let first = indent(|f| f.first_line).min(0) - indent(|f| f.hanging);
                            (
                                borders(p),
                                indent(|f| f.indent_start) + first,
                                indent(|f| f.indent_end),
                            )
                        };
                        let frame = match above.is_some_and(|above| sides(above) == sides(set)) {
                            true => 0.0,
                            false => frame(set),
                        };
                        match known {
                            Some(((text, true), line)) => {
                                space + frame + line.baseline(text) - ours.to_pt() * 20.0
                            }
                            // As a line of its text alone: layout measures
                            // from above the paragraph's own frame too.
                            Some(((text, false), line)) => {
                                let own = level.host.map_or(0.0, own_frame);
                                space + frame - own + line.baseline(text) - text.baseline()
                            }
                            None => space + frame,
                        }
                    }
                };
                lower.insert(provenance, (by, known.is_some()));
            }
        }
    });
    let mut each = |paragraph: &mut Paragraph, _| {
        for inline in &mut paragraph.content {
            if let Inline::Anchored(anchored) = inline
                && let Some(level) = levels.get(&anchored.provenance)
                && let Some(&(lower, known)) = lower.get(&anchored.provenance)
                && let Floated::TextBox(blocks) = &anchored.content
                && let Position::Offset(_, offset) = &mut anchored.vertical
            {
                let by = lower - start(blocks, level, known);
                *offset += (by * EMU_PER_TWIP).round() as i64;
            }
        }
    };
    folio_ooxml::docx::paragraphs_mut(&mut docx.body, &mut each);
}

/// How tall the border and padding at the top of the element at `location`
/// in `block` are, if it is in it.
fn frame_above(
    props: &folio_core::style::Properties,
    block: &TextBlock,
    location: Location,
) -> Option<Abs> {
    if block.location == location {
        let boxed = super::body::frame_box(props, block);
        let border = boxed
            .border
            .top
            .as_ref()
            .map_or(Abs::zero(), |b| b.thickness);
        return Some(boxed.padding.top + border);
    }
    block.children.iter().find_map(|child| match child {
        TextFlow::Block(child) => frame_above(props, child, location),
        TextFlow::Paragraph(_) => None,
    })
}

/// Calls `f` on the blocks of the body and of each cell of its tables, with
/// whether they are the body's.
fn each_story(body: &[Block], f: &mut dyn FnMut(&[Block], bool)) {
    fn cells(blocks: &[Block], f: &mut dyn FnMut(&[Block], bool)) {
        for block in blocks {
            if let Block::Table(table) = block {
                for cell in table.rows.iter().flat_map(|row| &row.cells) {
                    f(&cell.content, false);
                    cells(&cell.content, f);
                }
            }
        }
    }
    f(body, true);
    cells(body, f);
}

/// How many English Metric Units a twentieth of a point is.
const EMU_PER_TWIP: f64 = 635.0;

/// Warns once a build that a note is paragraphs after its anchor's.
fn warn_after(cx: &mut Cx<'_>, span: Span) {
    cx.warn_once(
        "note-after",
        span,
        "Word gets this note as paragraphs after what anchors it, as a footnote or text box \
         cannot hold it there",
    );
}

/// Whether drafts hold a table, which stays in the body.
fn holds_table_drafts(made: &[(Option<usize>, Vec<Block>)], range: &Range<usize>) -> bool {
    made.get(range.clone())
        .is_some_and(|drafts| drafts.iter().any(|(mark, _)| mark.is_some()))
}

/// Where a margin note's text box stands across the page (SPEC §7.6,
/// §11.2): beside a body `body` wide, in a margin `column`, where layout
/// sets it (`place`, with whether it reaches into its page's body), if it
/// does.
///
/// Where margins mirror, Word's pages need not fall on the sides of
/// Folio's, so a note is centred in the outside (or inside) margin of the
/// page Word sets it on, and never stands in the body on either side
/// (#1064); one that layout lets bleed into the body (`bleed`) stands
/// flush with the page's outside (or inside)
/// edge, so that it enters the body by no more than its bleed. Else it
/// stands where layout sets it, from the body's left edge, or beside the
/// body on its column's side.
fn horizontal(
    body: Abs,
    mirrored: bool,
    column: Column,
    place: Option<(&Place, bool)>,
) -> Position {
    match (mirrored, place) {
        // Flush with the page's outside (or inside) edge: into the body
        // by no more than layout lets it bleed, on either side.
        (true, Some((_, true))) => Position::Align(
            Relative::Page,
            match column.outer {
                true => PosAlign::Outside,
                false => PosAlign::Inside,
            },
        ),
        (true, _) => Position::Align(
            match column.outer {
                true => Relative::OutsideMargin,
                false => Relative::InsideMargin,
            },
            PosAlign::Center,
        ),
        (false, Some((place, _))) => Position::Offset(Relative::Margin, emu(place.at.x)),
        (false, None) => Position::Offset(
            Relative::Margin,
            match column.outer {
                true => emu(body + column.gap),
                false => -emu(column.gap + column.width),
            },
        ),
    }
}

/// A length in EMU.
fn emu(abs: Abs) -> i64 {
    (abs.to_pt() * folio_ooxml::content::EMU_PER_PT as f64).round() as i64
}

/// Where layout sets a margin note.
#[derive(Debug, Clone)]
struct NotePlace {
    place: Place,
    /// Its page's margin column.
    column: Column,
    /// The width of its page's body.
    body: Abs,
    /// Whether it reaches into its page's body.
    enters: bool,
    /// Whether layout sets it on another page than its anchor's line.
    moved: bool,
    /// The paragraphs of the text stage that start on its page, in order.
    starting: Vec<usize>,
    /// The top of its anchor's line, where the paragraph began on an
    /// earlier page ([`anchor_line`]).
    line: Option<Abs>,
}

/// What layout says of a build's margin notes.
#[derive(Debug, Default)]
struct Found {
    /// Where it sets each margin note.
    notes: HashMap<Location, NotePlace>,
    /// Where it sets the paragraphs that anchor them.
    paragraphs: HashMap<Location, Place>,
    /// The floats it sets out of the flow, which Word gets as text boxes.
    floated: HashSet<Location>,
    /// Where it sets the paragraphs that start the pages of moved notes,
    /// by their index in the text stage, where each has a box of its own.
    starts: HashMap<usize, Place>,
}

/// The page the anchor of a note stands on: that of the line of its
/// paragraph (`paragraph`, as an index into the text stage's) that holds
/// `offset`, where the pages hold as many lines of the paragraph as the
/// lines of the body it starts in (`lines`, by its width) break it into,
/// else that of its first line. A layout
/// container's paragraph, whose lines the pages number as its regions
/// break them, not as the body's lines do, takes its first line's page
/// (SPEC §3.3, #1185). `None` for a paragraph no page lists.
fn anchor_page<'a>(
    pages: &folio_core::layout::Pages,
    lines: impl Fn(Abs) -> Option<&'a folio_core::layout::Lines>,
    (paragraph, offset): (usize, usize),
) -> Option<usize> {
    let refs: Vec<(usize, usize)> = pages
        .pages
        .iter()
        .enumerate()
        .flat_map(|(index, page)| {
            page.lines
                .iter()
                .filter(move |line| line.paragraph == paragraph)
                .map(move |line| (index, line.line))
        })
        .collect();
    let first = refs.first()?.0;
    if pages.pages[first].contained.contains(&paragraph) {
        return Some(first);
    }
    let lines = lines(pages.pages[first].master.body.size.width);
    let broken = lines.and_then(|l| l.paragraphs.get(paragraph));
    let Some(broken) = broken.filter(|b| b.lines.len() == refs.len()) else {
        return Some(first);
    };
    let line = broken
        .lines
        .iter()
        .position(|l| offset < l.range.end)
        .unwrap_or(broken.lines.len().saturating_sub(1));
    refs.iter()
        .find(|(_, l)| *l == line)
        .map_or(Some(first), |(page, _)| Some(*page))
}

/// The top of the line of text that anchors `note` on page `page`, from the
/// top of the page's body, where the paragraph began on an earlier page:
/// its box there starts with the first of its lines on the page, and they
/// are as far apart as the lines of the body the paragraph starts in
/// (`lines`, by its width). As a paragraph's box does, it
/// starts with half of its `leading`, which the first line on a page drops.
/// `None` where layout broke it otherwise, sets it in a container,
/// or sets its lines on a baseline grid.
fn anchor_line<'a>(
    pages: &folio_core::layout::Pages,
    leading: Abs,
    lines: impl Fn(Abs) -> Option<&'a folio_core::layout::Lines>,
    note: &Note,
    page: usize,
) -> Option<Abs> {
    let (paragraph, offset) = note.paragraph?;
    let on = |page: usize| {
        let lines = pages.pages[page].lines.iter();
        lines.filter(|l| l.paragraph == paragraph).map(|l| l.line)
    };
    let start = (0..pages.pages.len()).find(|p| on(*p).next().is_some())?;
    let lines = lines(pages.pages[start].master.body.size.width)?;
    let broken = lines.paragraphs.get(paragraph)?;
    let count: usize = (0..pages.pages.len()).map(|p| on(p).count()).sum();
    let elsewhere = pages.pages.iter().any(|p| p.rebroken.contains(&paragraph));
    let on_page = &pages.pages[page];
    if count != broken.lines.len()
        || elsewhere
        || on_page.contained.contains(&paragraph)
        || on_page.master.grid.is_some()
    {
        return None;
    }
    let first = on(page).next()?;
    let line = broken.lines.iter().position(|l| offset < l.range.end)?;
    if !on(page).any(|l| l == line) {
        return None;
    }
    let boxed = super::drawing::place_on(pages, page, note.anchor?)?;
    let top = |line: usize| broken.lines[line].baseline - broken.lines[line].ascent;
    Some(boxed.at.y + top(line) - top(first) - leading / 2.0)
}

/// The places layout gives margin notes, and the places of the
/// paragraphs that anchor them and of those that start their pages, of
/// the paragraphs not `shared` with others (by how many share each
/// location).
fn places(
    cx: &Cx<'_>,
    boxes: &[Note],
    floats: &super::drawing::Floats,
    shared: &HashMap<Location, usize>,
) -> Found {
    let mut wanted: HashSet<Location> = boxes.iter().map(|n| n.location).collect();
    wanted.extend(boxes.iter().filter_map(|n| n.anchor));
    wanted.extend(floats.list.iter().map(|f| f.location));
    let settled = folio_core::pipeline::settle(cx.db, cx.build).clone();
    let pass = cx.build.pass_of(cx.db, settled);
    let Some(pages) = folio_core::layout::pages(cx.db, pass).as_ref() else {
        return Found::default();
    };
    // Of the master a paragraph's page is of (#1946).
    let lines = |body: Abs| folio_core::layout::lines_in(cx.db, pass, body);
    let found = super::drawing::places(pages, &wanted);
    // As [`super::body`] anchors floats: those out of the flow
    // ([`super::drawing::out_of_flow`]) that layout places.
    let floated = floats
        .list
        .iter()
        .filter(|f| found.contains_key(&f.location))
        .map(|f| f.location)
        .collect();
    let paragraphs = boxes
        .iter()
        .filter_map(|n| n.anchor)
        .filter_map(|anchor| Some((anchor, *found.get(&anchor)?)))
        .collect();
    let leading = |n: &Note| {
        let paragraph = n
            .paragraph
            .and_then(|(p, _)| cx.collected.paragraphs.get(p));
        paragraph.map_or(Abs::zero(), |p| {
            super::styles::leading(cx.props, &p.style, cx.faces)
        })
    };
    let notes = boxes
        .iter()
        .filter_map(|n| {
            let place = *found.get(&n.location)?;
            let page = pages.pages.get(place.page)?;
            let master = &page.master;
            master.margin_column.as_ref()?;
            // A note `bleed` lets into the body, by its box, not by its
            // column's declared width, which layout may cut at the page.
            let body = master.body.size.width;
            let enters =
                place.at.x < body - Abs::pt(0.5) && place.at.x + place.size.width > Abs::pt(0.5);
            // A block beside the flow has no anchor's line: it goes to a
            // paragraph of its page, as a note moved there does.
            let moved = n.beside
                || n.paragraph
                    .and_then(|p| anchor_page(pages, lines, p))
                    .is_some_and(|anchor| anchor != place.page);
            let starting = page
                .lines
                .iter()
                .filter(|line| line.line == 0)
                .map(|line| line.paragraph)
                .collect();
            let column = Column::of(master);
            Some((
                n.location,
                NotePlace {
                    place,
                    column,
                    body,
                    enters,
                    moved,
                    starting,
                    line: anchor_line(pages, leading(n), lines, n, place.page),
                },
            ))
        })
        .collect::<HashMap<Location, NotePlace>>();
    // The paragraphs a moved note may be anchored at, with a box of their
    // own.
    let candidates: HashMap<Location, usize> = notes
        .values()
        .filter(|set| set.moved)
        .flat_map(|set| set.starting.iter().copied())
        .filter_map(|p| {
            let location = cx.collected.paragraphs.get(p)?.location;
            (shared.get(&location) == Some(&1)).then_some((location, p))
        })
        .collect();
    let starts = match candidates.is_empty() {
        true => HashMap::new(),
        false => super::drawing::places(pages, &candidates.keys().copied().collect())
            .into_iter()
            .filter_map(|(location, place)| Some((*candidates.get(&location)?, place)))
            .collect(),
    };
    Found {
        notes,
        paragraphs,
        floated,
        starts,
    }
}

/// Whether the document's left-hand pages mirror its right-hand ones.
pub(super) fn mirrored(cx: &Cx<'_>) -> bool {
    let Some(styled) = folio_core::pipeline::step_styled(cx.db, cx.build) else {
        return false;
    };
    let default = styled.master(None, false, false);
    matches!(
        default.page.value(cx.props, cx.props.builtin("sides")),
        Some(Value::Keyword(k)) if k.as_str() == "two"
    )
}

/// Calls `f` on the empty text box of the margin note `provenance` names,
/// among the drafts' blocks; one `f` does not fill is taken out.
fn fill(
    made: &mut [(Option<usize>, Vec<Block>)],
    provenance: ProvenanceId,
    mut f: impl FnMut(&mut Anchored) -> bool,
) {
    for (_, blocks) in made.iter_mut() {
        for block in blocks.iter_mut() {
            let Block::Paragraph(paragraph) = block else {
                continue;
            };
            let found = paragraph.content.iter().position(|inline| {
                matches!(inline, Inline::Anchored(a)
                    if a.provenance == provenance
                        && matches!(&a.content, Floated::TextBox(b) if b.is_empty()))
            });
            if let Some(at) = found {
                let keep = match &mut paragraph.content[at] {
                    Inline::Anchored(anchored) => f(anchored),
                    _ => true,
                };
                if !keep {
                    paragraph.content.remove(at);
                }
                return;
            }
        }
    }
}

/// Whether draft `draft` can anchor a moved note: a paragraph of the
/// body, not in a table's cell (`tables`).
fn anchorable(made: &[(Option<usize>, Vec<Block>)], tables: &[Range<usize>], draft: usize) -> bool {
    if tables.iter().any(|t| t.contains(&draft)) {
        return false;
    }
    matches!(made.get(draft), Some((None, blocks)) if matches!(blocks.first(), Some(Block::Paragraph(_))))
}

/// Whether a draft's first paragraph sets a display formula.
fn holds_display(blocks: &[Block]) -> bool {
    matches!(blocks.first(), Some(Block::Paragraph(p))
        if p.content.iter().any(|i| matches!(i, Inline::Math(m) if m.display)))
}

/// Puts `inline` in the first paragraph of draft `draft`, at `at`, or at
/// its end.
fn insert(
    made: &mut [(Option<usize>, Vec<Block>)],
    draft: usize,
    at: Option<usize>,
    inline: Inline,
) {
    if let Some((_, blocks)) = made.get_mut(draft)
        && let Some(Block::Paragraph(paragraph)) = blocks.first_mut()
    {
        let len = paragraph.content.len();
        paragraph.content.insert(at.unwrap_or(len).min(len), inline);
    }
}

/// Moves the text box of the margin note `provenance` names to the start
/// of the first paragraph of draft `draft`.
fn relocate(made: &mut [(Option<usize>, Vec<Block>)], provenance: ProvenanceId, draft: usize) {
    let mut taken = None;
    'find: for (_, blocks) in made.iter_mut() {
        for block in blocks.iter_mut() {
            let Block::Paragraph(paragraph) = block else {
                continue;
            };
            let found = paragraph.content.iter().position(
                |inline| matches!(inline, Inline::Anchored(a) if a.provenance == provenance),
            );
            if let Some(at) = found {
                taken = Some(paragraph.content.remove(at));
                break 'find;
            }
        }
    }
    let Some(inline) = taken else {
        return;
    };
    if let Some((_, blocks)) = made.get_mut(draft)
        && let Some(Block::Paragraph(paragraph)) = blocks.first_mut()
    {
        paragraph.content.insert(0, inline);
    }
}

/// A note's `wrap-gap`.
fn wrap_gap(cx: &Cx<'_>, note: &TextBlock) -> Abs {
    match note.style.value(cx.props, cx.props.builtin("wrap-gap")) {
        Some(Value::Length(gap)) => (*gap).max(Abs::zero()),
        _ => Abs::zero(),
    }
}

/// Makes the reference to footnote `index` raised text, where the note
/// stays in the body.
fn unmark(made: &mut [(Option<usize>, Vec<Block>)], index: usize) {
    for (_, blocks) in made.iter_mut() {
        for block in blocks.iter_mut() {
            let Block::Paragraph(paragraph) = block else {
                continue;
            };
            for inline in &mut paragraph.content {
                if let Inline::Note(mark) = inline
                    && mark.note == Some(index)
                {
                    *inline = Inline::Run(raised(mark));
                }
            }
        }
    }
}

/// A mark as raised text.
fn raised(mark: &NoteMark) -> Run {
    let mut run = Run::new(&mark.text, mark.provenance);
    run.format.vert = Some(VertAlign::Superscript);
    run
}

/// Starts a footnote's first paragraph with Word's mark and a space, in
/// place of the marker Folio sets before its text.
fn start_note(blocks: &mut Vec<Block>, note: &Note) {
    let mut mark = NoteMark::new(None, note.provenance);
    mark.custom = note.custom.clone();
    mark.text = note.text.clone();
    let space = Run::new(" ", note.provenance);
    let first = blocks.iter_mut().find_map(|block| match block {
        Block::Paragraph(paragraph) => Some(paragraph),
        Block::Table(_) => None,
    });
    let Some(paragraph) = first else {
        let mut paragraph = Paragraph::new(folio_ooxml::docx::BuiltinStyle::FootnoteText);
        paragraph.content = vec![Inline::Note(mark), Inline::Run(space)];
        blocks.insert(0, Block::Paragraph(paragraph));
        return;
    };
    if let Some(marker) = &note.marker {
        strip(&mut paragraph.content, marker);
    }
    paragraph
        .content
        .splice(0..0, [Inline::Note(mark), Inline::Run(space)]);
}

/// Takes `prefix` off the text of the runs a paragraph starts with, where
/// they start with it, past the bookmarks among them (#108).
fn strip(content: &mut Vec<Inline>, prefix: &str) {
    let text: String = content
        .iter()
        .filter(|inline| !matches!(inline, Inline::Mark(_)))
        .map_while(|inline| match inline {
            Inline::Run(run) => Some(run.text.as_str()),
            _ => None,
        })
        .collect();
    if prefix.is_empty() || !text.starts_with(prefix) {
        return;
    }
    let mut left = prefix.len();
    let mut at = 0;
    while left > 0 {
        match content.get_mut(at) {
            Some(Inline::Mark(_)) => at += 1,
            Some(Inline::Run(run)) if run.text.len() <= left => {
                left -= run.text.len();
                content.remove(at);
            }
            Some(Inline::Run(run)) => {
                run.text.replace_range(..left, "");
                left = 0;
            }
            _ => return,
        }
    }
}

/// Gives the document its footnotes, numbered by Word as Folio numbers
/// them where Word can, in the order of their marks: each section's and
/// the document's numbering, and Word's footnote reference style. A
/// footnote whose mark is in a text box, which Word cannot hold, is its
/// paragraphs after the mark's, the mark raised text.
pub(super) fn finish(cx: &mut Cx<'_>, docx: &mut Docx) {
    let taken = std::mem::take(&mut cx.notes.taken);
    let pending = std::mem::take(&mut cx.notes.footnotes);
    if taken.is_empty() {
        return;
    }
    let mut notes: Vec<Option<Vec<Block>>> = taken
        .into_iter()
        .map(|t| (!t.kept).then_some(t.blocks))
        .collect();
    // The marks in order, with their sections; new indices in that order.
    let mut marks = Marks {
        notes: &mut notes,
        order: Vec::new(),
        mapped: HashMap::new(),
        moved: Vec::new(),
    };
    let sections: Vec<usize> = docx.sections.iter().map(|s| s.from).collect();
    let body = std::mem::take(&mut docx.body);
    for (index, block) in body.into_iter().enumerate() {
        let section = sections
            .iter()
            .rposition(|&from| from <= index)
            .unwrap_or(0);
        // Outside text boxes, nothing is added: the body keeps its blocks.
        let mut one = vec![block];
        renumber(&mut one, section, false, &mut marks);
        docx.body.extend(one);
    }
    let (order, moved) = (marks.order, marks.moved);
    // A note no mark reached: written nowhere, so warned of.
    let unmarked = notes
        .iter()
        .enumerate()
        .find(|(old, blocks)| blocks.is_some() && !order.iter().any(|&(o, _)| o == *old));
    if let Some(note) = unmarked.and_then(|(old, _)| pending.get(old)) {
        cx.warn_once(
            "note-unmarked",
            note.span,
            "Word gets no footnote for this note, as the text of its mark is not written",
        );
    }
    if let Some(note) = moved.first().and_then(|&old| pending.get(old)) {
        warn_after(cx, note.span);
    }
    let mut footnotes = Vec::with_capacity(order.len());
    for &(old, _) in &order {
        footnotes.push(folio_ooxml::docx::Footnote {
            blocks: notes[old].take().unwrap_or_default(),
        });
    }
    if footnotes.is_empty() {
        return;
    }
    let numbering = numbering(cx, &pending, &order);
    // What Word cannot number as Folio does, for the export report.
    docx.omitted.append(&mut cx.omitted);
    docx.footnotes = footnotes;
    docx.footnote_numbering = numbering;
    let firsts: Vec<Option<(usize, bool)>> = (order.iter())
        .map(|&(old, _)| pending.get(old)?.first)
        .collect();
    // An easy-to-edit document keeps Word's own line above its notes.
    if cx.plain.is_none() {
        docx.footnote_separator = separator(cx, &firsts, docx);
    }
    for section in &mut docx.sections {
        section.footnotes = numbering;
    }
    let reference = folio_ooxml::docx::notes::reference_style();
    if !docx.styles.iter().any(|s| s.id == reference.id) {
        docx.styles.push(reference);
    }
}

/// What [`renumber`] keeps track of.
struct Marks<'n> {
    /// Each note's blocks, by its old index, until a mark takes them.
    notes: &'n mut [Option<Vec<Block>>],
    /// Each new index's old index and the section of its mark.
    order: Vec<(usize, usize)>,
    /// The new index of each old one.
    mapped: HashMap<usize, usize>,
    /// The notes whose marks are in text boxes.
    moved: Vec<usize>,
}

/// Gives the marks of `blocks` their notes' new indices in the order they
/// are met; a mark in a text box is made raised text, its note's blocks
/// set after its paragraph, and so is a mark whose note has no blocks.
fn renumber(blocks: &mut Vec<Block>, section: usize, boxed: bool, marks: &mut Marks<'_>) {
    let mut at = 0;
    // Nothing stands between a run-in element and its paragraph.
    let mut after: Vec<Block> = Vec::new();
    while at < blocks.len() {
        match &mut blocks[at] {
            Block::Paragraph(paragraph) => {
                for inline in &mut paragraph.content {
                    match inline {
                        Inline::Note(mark) => {
                            let Some(old) = mark.note else {
                                continue;
                            };
                            if let Some(&new) = marks.mapped.get(&old).filter(|_| !boxed) {
                                mark.note = Some(new);
                                continue;
                            }
                            // A note another mark took stays with it.
                            let blocks = match marks.mapped.contains_key(&old) {
                                true => None,
                                false => marks.notes.get_mut(old).and_then(Option::take),
                            };
                            match (boxed, blocks) {
                                (false, Some(blocks)) => {
                                    // Kept until the footnotes are made.
                                    marks.notes[old] = Some(blocks);
                                    let new = marks.order.len();
                                    marks.mapped.insert(old, new);
                                    marks.order.push((old, section));
                                    mark.note = Some(new);
                                }
                                (true, blocks) => {
                                    marks.moved.push(old);
                                    after.extend(blocks.unwrap_or_default());
                                    *inline = Inline::Run(raised(mark));
                                }
                                (false, None) => *inline = Inline::Run(raised(mark)),
                            }
                        }
                        Inline::Anchored(anchored) => {
                            if let Floated::TextBox(inner) = &mut anchored.content {
                                renumber(inner, section, true, marks);
                            }
                        }
                        _ => {}
                    }
                }
            }
            Block::Table(table) => {
                for row in &mut table.rows {
                    for cell in &mut row.cells {
                        renumber(&mut cell.content, section, boxed, marks);
                    }
                }
            }
        }
        if matches!(&blocks[at], Block::Paragraph(p) if p.run_in) && at + 1 < blocks.len() {
            at += 1;
            continue;
        }
        let added = after.len();
        blocks.splice(at + 1..at + 1, after.drain(..));
        at += 1 + added;
    }
}

/// The first paragraph in `block`, as an index into the text stage's, and
/// whether `block` starts with it, not with a drawing, say.
fn first_paragraph(block: &TextBlock) -> Option<(usize, bool)> {
    let mut children = block.children.iter().enumerate();
    children.find_map(|(at, child)| match child {
        TextFlow::Paragraph(index) => Some((*index, at == 0)),
        TextFlow::Block(block) => first_paragraph(block).map(|(i, starts)| (i, starts && at == 0)),
    })
}

/// The line above the footnotes where Folio's layout draws it (D-1925-1),
/// for `notes`, the document's footnotes in order. Word has one for the
/// whole document, measured at the first note, and one above a note that
/// goes on from the page before, measured at the first of several lines. As
/// long as Folio's where every section's text is as wide, but at most the
/// two inches Word draws, which is also its length elsewhere.
fn separator(cx: &mut Cx<'_>, notes: &[Option<(usize, bool)>], docx: &Docx) -> NoteSeparator {
    use folio_core::layout::{NOTE_RULE_ABOVE, NOTE_SKIP, note_rule_length};
    let lines = super::grid::lines(cx);
    let settled = folio_core::pipeline::settle(cx.db, cx.build).clone();
    let pass = cx.build.pass_of(cx.db, settled);
    let note_grid = (docx.sections.iter().any(|s| s.grid.is_some()))
        .then(|| folio_core::layout::pages(cx.db, pass).as_ref())
        .flatten()
        .and_then(|pages| pages.master.note_grid)
        .filter(|step| *step > Abs::pt(1.0));
    let run_ins = &cx.run_ins;
    let template = docx.template.as_ref();
    // How far the text of line `line` of note `at` reaches above and below
    // its baseline in Folio.
    let text = |at: usize, line: usize| {
        let (index, _) = notes.get(at)?.filter(|(_, starts)| *starts)?;
        let (laid, _) = run_ins.laid(index);
        let line = lines?.paragraphs.get(laid)?.lines.get(line)?;
        Some((line.ascent, line.descent))
    };
    // What Word sets above that line at the top of the notes and Folio,
    // which drops it there, does not: what the line has above its text, and
    // above a note's first line the space before it.
    let above = |at: usize, line: usize| {
        let Some(Block::Paragraph(paragraph)) =
            (docx.footnotes.get(at)).and_then(|note| note.blocks.first())
        else {
            return 0;
        };
        let dotx = template.map(|t| &*t.dotx);
        let spacing = |f: &ParagraphFormat| {
            (f.line_exact.is_some() || f.line.is_some()).then_some((f.line_exact, f.line))
        };
        let spaced = in_word(paragraph, &docx.styles, dotx, spacing);
        // The document's defaults, but for a template's in place of them.
        let spaced = spaced.or_else(|| match dotx.and_then(|t| t.styles.as_ref()) {
            None => spacing(&docx.defaults.paragraph),
            Some(_) => None,
        });
        let (exact, least) = spaced.unwrap_or_default();
        let extra = text(at, line).map_or(0, |text| {
            let index = notes.get(at).copied().flatten().map(|(index, _)| index);
            let own = index.and_then(|index| cx.collected.paragraphs.get(index));
            let reach = own.map_or(text, |own| {
                super::styles::line_height(cx.props, &own.style, cx.faces).whole(text)
            });
            let (baseline, _) = super::drawing::word_line(reach, exact, least);
            // On a grid of notes, which exact lines carry, Folio's first
            // baseline is a grid line.
            let ascent = match note_grid.filter(|_| exact.is_some()) {
                Some(step) => step * (text.0.to_pt() / step.to_pt() - 1e-6).ceil(),
                None => text.0,
            };
            twips((baseline - ascent).max(Abs::zero()))
        });
        let before = |f: &ParagraphFormat| f.space_before;
        match line {
            0 => {
                let before = in_word(paragraph, &docx.styles, dotx, before);
                extra + before.unwrap_or(0)
            }
            _ => extra,
        }
    };
    let long = (0..notes.len()).find(|at| text(*at, 1).is_some());
    let height = twips(NOTE_SKIP).saturating_sub(above(0, 0));
    let continued = long.map_or(height, |at| twips(NOTE_SKIP).saturating_sub(above(at, 1)));
    // Of the page the file has, which may be its template's.
    let text_width = |mut page: folio_ooxml::docx::PageSetup| {
        if let Some(template) = template {
            template.set_page(&mut page);
        }
        page.text_width()
    };
    let sections = docx.kept_sections();
    let mut widths = sections.iter().map(|s| match &s.columns {
        None => Some(text_width(s.page)),
        Some(_) => None,
    });
    let width = widths.next().flatten();
    let width = width.filter(|width| widths.all(|w| w == Some(*width)));
    let inset = width.map(|width| {
        let width = f64::from(width) / 20.0;
        twips(Abs::pt(width) - note_rule_length(Abs::pt(width)))
    });
    // At the side the first note's language starts at, as in layout.
    let first = notes.first().copied().flatten();
    let right = first
        .and_then(|(index, _)| cx.collected.paragraphs.get(index))
        .and_then(|p| p.paragraph.segments.first()?.lang.as_ref())
        .is_some_and(|lang| lang.dir() == folio_text::Dir::Rtl);
    NoteSeparator {
        height,
        continued,
        rule: twips(NOTE_SKIP - NOTE_RULE_ABOVE),
        right,
        inset,
    }
}

/// How Word numbers the footnotes, as Folio numbers those Word numbers:
/// on each page where Folio restarts them on each page, else through the
/// document or in each section, whichever gives Folio's numbers, with a
/// warning where neither does; in the format of their `numbering`.
fn numbering(cx: &mut Cx<'_>, pending: &[Note], order: &[(usize, usize)]) -> NoteNumbering {
    let Some(resolution) = folio_core::pipeline::resolution(cx.db, cx.build) else {
        return NoteNumbering::default();
    };
    // Folio's value of each footnote Word numbers, with its section.
    let auto: Vec<(&Note, u64, usize)> = order
        .iter()
        .filter_map(|&(old, section)| {
            let note = pending.get(old).filter(|n| n.custom.is_none())?;
            let value = resolution
                .footnotes
                .iter()
                .find(|f| f.location == note.location)?
                .value;
            Some((note, value, section))
        })
        .collect();
    // One format for every footnote, the first's: Word writes the number
    // alone (`(1)` is `1`), and a footnote whose numbering differs keeps
    // the first's, each reported.
    let pattern_of = |note: &Note| {
        resolution
            .footnotes
            .iter()
            .find(|f| f.location == note.location)
            .and_then(|f| f.pattern.as_ref())
    };
    let mut numbering = NoteNumbering::default();
    let first = auto
        .first()
        .and_then(|(note, _, _)| pattern_of(note))
        .and_then(note_format);
    numbering.format = first.unwrap_or_default();
    for (note, value, _) in &auto {
        let Some(pattern) = pattern_of(note) else {
            continue;
        };
        let format = note_format(pattern);
        // Word's sequence may part from Folio's past the first numbers
        // (`chicago` doubles after `§`, where Folio goes on to `¶`).
        let differs = format
            .is_none_or(|f| word_text(f, *value) != pattern.format_trimmed(&[*value]).as_str());
        if format.is_none()
            || format != first
            || differs
            || pattern.format(&[1]) != pattern.format_trimmed(&[1])
        {
            cx.omitted.push(folio_ooxml::docx::Omitted {
                property: "numbering".into(),
                element: "footnote".into(),
                at: Some(note.provenance),
            });
        }
    }
    if resolution.footnotes_per_page {
        numbering.restart = Restart::EachPage;
        return numbering;
    }
    let through = auto
        .iter()
        .enumerate()
        .all(|(i, (_, value, _))| *value == i as u64 + 1);
    if through {
        return numbering;
    }
    let mut count: HashMap<usize, u64> = HashMap::new();
    let each = auto.iter().all(|(_, value, section)| {
        let n = count.entry(*section).or_default();
        *n += 1;
        *value == *n
    });
    if each {
        numbering.restart = Restart::EachSection;
        return numbering;
    }
    if let Some((note, _, _)) = auto.first() {
        cx.warn_once(
            "footnote-restart",
            note.span,
            "Word numbers its footnotes through the document, on each page or in each \
             section, and leaves out notes it gets as text boxes or custom marks, so some \
             footnotes show other numbers in Word than this document gives them",
        );
        cx.omitted.push(folio_ooxml::docx::Omitted {
            property: "counter-reset".into(),
            element: "footnote".into(),
            at: Some(note.provenance),
        });
    }
    numbering
}

/// The text Word shows for number `n` in a format, for the numbers Word
/// writes: roman ones past [`MAX_ROMAN`] are custom marks ([`word_counts`]).
fn word_text(format: NoteFormat, n: u64) -> String {
    // Letters and symbols repeat: a … z, aa … zz; *, †, ‡, §, **, ….
    let repeated = |set: &[&str], n: u64| {
        let len = set.len() as u64;
        let index = ((n.max(1) - 1) % len) as usize;
        let times = ((n.max(1) - 1) / len + 1).min(64) as usize;
        set[index].repeat(times)
    };
    const LETTERS: [&str; 26] = [
        "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q", "r",
        "s", "t", "u", "v", "w", "x", "y", "z",
    ];
    match format {
        NoteFormat::Decimal => n.to_string(),
        NoteFormat::LowerLetter => repeated(&LETTERS, n),
        NoteFormat::UpperLetter => repeated(&LETTERS, n).to_uppercase(),
        NoteFormat::LowerRoman => roman(n).to_lowercase().into(),
        NoteFormat::UpperRoman => roman(n).into(),
        NoteFormat::Symbols => repeated(&["*", "†", "‡", "§"], n),
    }
}

/// Whether Word may count a footnote itself, as [`counts_alike`] says of its
/// number in the format Word has for all footnotes, that of the first it
/// numbers ([`numbering`]).
fn word_counts(resolution: &Resolution, note: Location) -> bool {
    let number = resolution.number(Target::element(note));
    let Some(&value) = number.and_then(|number| number.values.first()) else {
        return true;
    };
    let first = (resolution.footnotes.iter())
        .filter(|f| f.numbered_marker)
        .find_map(|f| f.pattern.as_ref().filter(|p| p.counts()));
    counts_alike(
        first.and_then(note_format),
        value,
        resolution.footnotes_per_page,
    )
}

/// Whether Word counts past `value` in a format as Folio does: not past
/// [`MAX_ROMAN`] in roman numerals, which Word goes on with as `mmmm` where
/// Folio writes digits. Numbers that start again on each page stay small,
/// and Word's own follow its pages, whatever the value.
fn counts_alike(format: Option<NoteFormat>, value: u64, per_page: bool) -> bool {
    let roman = matches!(
        format,
        Some(NoteFormat::LowerRoman | NoteFormat::UpperRoman)
    );
    per_page || value <= MAX_ROMAN || !roman
}

/// The format Word writes a pattern's numbers in, where it has one.
fn note_format(pattern: &folio_core::resolve::Pattern) -> Option<NoteFormat> {
    let shown: Vec<String> = (1..=4)
        .map(|n| pattern.format_trimmed(&[n]).to_string())
        .collect();
    let formats: [(NoteFormat, [&str; 4]); 6] = [
        (NoteFormat::Decimal, ["1", "2", "3", "4"]),
        (NoteFormat::LowerLetter, ["a", "b", "c", "d"]),
        (NoteFormat::UpperLetter, ["A", "B", "C", "D"]),
        (NoteFormat::LowerRoman, ["i", "ii", "iii", "iv"]),
        (NoteFormat::UpperRoman, ["I", "II", "III", "IV"]),
        (NoteFormat::Symbols, ["*", "†", "‡", "§"]),
    ];
    formats
        .iter()
        .find(|(_, expected)| shown.iter().zip(expected).all(|(a, b)| a == b))
        .map(|(format, _)| *format)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_counts_roman_footnotes_to_3999() {
        let roman = Some(NoteFormat::LowerRoman);
        assert!(counts_alike(roman, 3999, false));
        assert!(!counts_alike(roman, 4000, false));
        assert!(!counts_alike(Some(NoteFormat::UpperRoman), 4000, false));
        assert!(counts_alike(roman, 4000, true));
        assert!(counts_alike(Some(NoteFormat::Decimal), 4000, false));
        assert!(counts_alike(None, 4000, false));
    }
}
