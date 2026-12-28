//! Lists and numbers (SPEC §11.2): headings, list items and the numbers a
//! render template places with `counter()` (questions, parts) as items of
//! multi-level lists in `numbering.xml`, which Word numbers; figure
//! numbers as `SEQ` fields ([`super::fields`]).
//!
//! The walk notes each numbered paragraph with a provisional reference
//! and leaves out the marker the text stage set; [`finish`] then numbers
//! the body as Word will read it, in document order: where Word's count
//! would part from Folio's (a gap a numbering group leaves, a list that
//! starts again), the item starts a new list instance with start
//! overrides for its level and every level above it, as the fixture of
//! `tests/office` verified (instance boundaries of §11.2); and a `SEQ`
//! field that would part from Folio's number takes a reset switch.
//!
//! A heading that is counted but shows no number of Word's, such as an
//! unnumbered one above headings numbered 1.2.1, is an item too, of a level
//! whose label is empty ([`count_unseen`]): Word takes a level a label
//! shows from the last paragraph of that level and not from a start
//! override, so without it 1.2.1 would be 1.1.1. Where no paragraph gives
//! a level its value, the item starts a list of its own whose definition
//! does ([`Counts`]).
//!
//! A number Word's formats cannot express (Folio's letters past z, its
//! symbols, a pattern whose levels disagree) keeps its marker as text,
//! listed in the export report.

use std::collections::HashMap;
use std::ops::Range;

use folio_component::{Abs, Location, Value};
use folio_core::resolve::{Chapter, NBSP, Resolution, Target};
use folio_core::style::Properties;
use folio_core::text::{CollectedParagraph, TableRole, TextBlock, TextFlow};
use folio_ooxml::docx::{
    AbstractList, Block, BuiltinStyle, Field, Inline, Instance, Level, NumFormat, NumRef,
    Numbering, ParagraphFormat, ParagraphStyle, Run, RunFormat, Suffix, paragraphs_mut,
};
use folio_ooxml::provenance::ProvenanceId;
use folio_ooxml::report::DirectReason;

pub(super) use folio_ooxml::docx::numbering::LIST_INDENT;

use super::Cx;
use super::styles::twips;

/// The deepest level of Word's lists, from 0.
const MAX_LEVEL: usize = 8;

/// What starts a field's provisional instruction, before [`finish`] gives
/// the field its switches.
const PROVISIONAL: char = '\u{1}';

/// What follows [`PROVISIONAL`] in the instruction of a chapter's number,
/// before the index of the `SEQ` field it stands before.
const CHAPTER: char = 'c';

/// Whether a block is a list item's own block, which nests what it holds
/// a level deeper: a list's item, or the element of a component that maps
/// it to DOCX itself (an exam's part in Word) whose marker starts its
/// first paragraph, or stands beside the formula below it, which [`start`]
/// makes an item of a list.
pub(super) fn is_item(cx: &Cx<'_>, block: &TextBlock) -> bool {
    match &block.element.namespace {
        None => matches!(
            block.element.name.as_str(),
            "list-item" | "enum-item" | "terms-item"
        ),
        Some(_) => {
            if block.part.is_some() || !cx.fallbacks.contains_key(&block.location) {
                return false;
            }
            let Some(marker) = folio_core::pipeline::resolution(cx.db, cx.build)
                .and_then(|r| r.marker(block.location))
                .filter(|m| m.part.is_none())
            else {
                return false;
            };
            // Its first paragraph, in a block of its own or not.
            let mut children = &block.children;
            loop {
                match children.first() {
                    Some(TextFlow::Paragraph(index)) => {
                        let first = &cx.collected.paragraphs[*index];
                        let marker = marker.text.as_str();
                        // Its marks alone take the number of a formula below.
                        break first.paragraph.text.starts_with(marker)
                            || first.trailer == Some(0)
                                && beside_formula(cx, &[(block.location, false)], marker)
                                    .is_some();
                    }
                    Some(TextFlow::Block(inner)) => children = &inner.children,
                    None => break false,
                }
            }
        }
    }
}

/// Where the text of a paragraph whose markers hang (SPEC §4.5) starts in
/// Folio's layout, from the start of the outermost list, or element whose
/// markers hang, among `blocks` (outermost first): the start padding and
/// border of each block from there in, the gutters among them. Word's
/// `w:ind` and PowerPoint's `marL` take it, with the gutter as the first
/// line's hang (D-1332-4).
pub(crate) fn hanging_start<'b>(
    props: &Properties,
    blocks: impl Iterator<Item = &'b TextBlock>,
) -> Abs {
    // A run-in element's box is an inline element's: it moves no paragraph.
    let blocks: Vec<&TextBlock> = blocks.filter(|b| b.run_in.is_none()).collect();
    // A block aligned in the body's box leaves the lists around it
    // (D-1646-1).
    let body = |b: &&TextBlock| folio_core::layout::in_body(b, props);
    let blocks = &blocks[blocks.iter().rposition(body).unwrap_or(0)..];
    let from = blocks
        .iter()
        .position(|b| is_list(props, b))
        .unwrap_or(blocks.len());
    blocks[from..]
        .iter()
        .map(|b| content_start(props, b))
        .fold(Abs::zero(), |a, b| a + b)
}

/// How far in from a block's box its content starts: its start border and
/// padding, the gutter of its markers among them.
pub(crate) fn content_start(props: &Properties, block: &TextBlock) -> Abs {
    folio_core::layout::BlockBox::of(
        &block.style,
        props,
        block.span,
        Abs::zero(),
        Abs::pt(14_400.0),
    )
    .content()
    .0
}

/// Where the blocks being written stand in what is around them, as layout
/// sets them: in the padding and borders of the blocks around (D-1752-1)
/// and in lists (D-1741-1). Word's paragraphs take their indents from it.
/// A cell, a note, a text box, a column set and a block aligned in the
/// body's box start anew.
#[derive(Debug, Copy, Clone, Default, PartialEq)]
pub(super) struct Place {
    /// Whether they are in a list, or an element whose markers hang.
    within: bool,
    /// Where their text starts, and how far before the end of the column it
    /// ends.
    left: Abs,
    right: Abs,
    /// How much of `left` is the padding and borders of blocks outside any
    /// list, which the paragraphs' styles say; the rest is their own.
    outside: Abs,
    /// How much of `left` is a level of Word's lists that layout does not
    /// have ([`Self::deeper`]).
    levels: Abs,
    /// How much of `left` is the room of numbers beside the text
    /// ([`Self::shift`]), by which the width of the blocks written is less
    /// than their column's.
    beside: Abs,
    /// Where the box of the innermost block starts and ends.
    edge: (Abs, Abs),
    /// [`Self::outside`] where that box starts.
    outside_edge: Abs,
    /// The box of the innermost block that has a border or a fill, whose
    /// border and padding Word's frame adds to the indents of its
    /// paragraphs itself.
    frame: Option<FramePlace>,
}

/// Where a block with a border or a fill stands ([`Place`]).
#[derive(Debug, Copy, Clone, Default, PartialEq)]
struct FramePlace {
    left: Abs,
    right: Abs,
    /// [`Place::outside`] where it starts.
    outside: Abs,
    /// Its border and padding at each side, without the gutter of its
    /// marker.
    inset: (Abs, Abs),
}

impl Place {
    /// Enters `block`, whose border and padding move its text in, the
    /// gutter of a list's markers among them.
    pub(super) fn enter(&mut self, props: &Properties, block: &TextBlock) {
        // A run-in element's box is an inline element's: it moves no
        // paragraph.
        if block.run_in.is_some() {
            return;
        }
        // A block aligned in the body's box leaves what is around it
        // (D-1646-1).
        if folio_core::layout::in_body(block, props) {
            *self = Self {
                beside: self.beside,
                ..Self::default()
            };
        }
        self.within |= is_list(props, block);
        let boxed = super::body::block_box(props, block);
        let inset = boxed.inset();
        self.edge = (self.left - self.levels, self.right);
        self.outside_edge = self.outside;
        // A template's rule is a line in the frame around it, not one.
        let rule = block.children.is_empty()
            && (block.part.as_ref()).is_some_and(|part| part.as_str() == "rule");
        if !rule && (boxed.border != Default::default() || boxed.background.is_some()) {
            self.frame = Some(FramePlace {
                left: self.left,
                right: self.right,
                outside: self.outside,
                inset: (
                    super::body::frame_box(props, block).inset().left,
                    inset.right,
                ),
            });
        }
        self.left += inset.left;
        self.right += inset.right;
        if !self.within {
            self.outside += inset.left;
        }
    }

    /// The place of `block` in a table's cell of its own, whose margins are
    /// its padding: entered, its text starts at the cell's.
    pub(super) fn cell(props: &Properties, block: &TextBlock) -> Self {
        let inset = super::body::block_box(props, block).inset();
        Self {
            left: Abs::zero() - inset.left,
            right: Abs::zero() - inset.right,
            outside: Abs::zero() - inset.left,
            ..Self::default()
        }
    }

    /// Enters an item a level deeper that has no box of its own to say
    /// where its text starts, as an exam's part in Word.
    pub(super) fn deeper(&mut self) {
        let level = super::styles::points(LIST_INDENT as u32);
        self.left += level;
        self.levels += level;
    }

    /// Moves in by `gutter` twentieths of a point, the room of a number
    /// beside the text.
    pub(super) fn shift(&mut self, gutter: i32) {
        let gutter = super::styles::points(gutter.max(0) as u32);
        self.left += gutter;
        self.beside += gutter;
        self.edge.0 = self.left;
    }

    /// The room of the numbers beside the text in it. A place in Word is
    /// counted from the column's side, so it is this much farther out than
    /// the width of the blocks written says.
    pub(super) fn beside(&self) -> Abs {
        self.beside
    }

    /// Where the text in it starts, and how far before the end of the column
    /// it ends, in twentieths of a point.
    pub(super) fn text(&self) -> (i32, i32) {
        (signed(self.left), signed(self.right))
    }

    /// Where the box of the innermost block starts, and how far before the
    /// end of the column it ends, as layout sets it: a table's place.
    pub(super) fn edge(&self) -> (Abs, Abs) {
        self.edge
    }

    /// Where the box of the innermost block with a frame or a fill starts,
    /// and how far before the end of the column it ends, in twentieths of a
    /// point.
    pub(super) fn framed(&self) -> Option<(i32, i32)> {
        let frame = self.frame?;
        Some((signed(frame.left), signed(frame.right)))
    }

    /// Where paragraphs that a frame or fill of their own stands around
    /// start and end, in twentieths of a point, without what Word adds for
    /// it.
    pub(super) fn in_frame(&self) -> (i32, i32) {
        let inset = self.frame.map(|frame| frame.inset).unwrap_or_default();
        (signed(self.left - inset.0), signed(self.right - inset.1))
    }

    /// The place of the box of the innermost block, which a picture of it
    /// takes.
    pub(super) fn around(&self) -> Self {
        Self {
            left: self.edge.0 + self.levels,
            right: self.edge.1,
            outside: self.outside_edge,
            ..*self
        }
    }

    /// The gutter of an item in a level of Word's lists that layout does not
    /// have ([`Self::deeper`]), in twentieths of a point; 0 elsewhere.
    pub(super) fn level(&self) -> i32 {
        match self.levels > Abs::zero() {
            true => LIST_INDENT,
            false => 0,
        }
    }

    /// The place of a paragraph in a cell that holds only the number of an
    /// item, its gutter the cell's width: a `level` of Word's lists where
    /// layout has none ([`Self::deeper`]).
    pub(super) fn number_cell(level: bool) -> Self {
        let mut place = Self::default();
        if level {
            place.deeper();
        }
        place
    }

    /// The indents from the start and the end that the style of the
    /// paragraphs in it gives them, in twentieths of a point (D-1752-1);
    /// where it draws a frame or a fill (`drawn`), those of its box.
    pub(super) fn sides(&self, drawn: bool) -> (i32, i32) {
        let (start, end) = match self.frame.filter(|_| drawn) {
            // The frame of a block that is a cell of its own, such as a
            // template's header, goes no farther out than the cell's text.
            Some(frame) => (frame.outside.max(Abs::zero()), frame.right.max(Abs::zero())),
            None => (self.outside, self.right),
        };
        (signed(start), signed(end))
    }

    /// The indent of the paragraphs in it, in twentieths of a point, whose
    /// style draws `borders` or a `fill`; none where it is their style's.
    pub(super) fn indent(&self, borders: bool, fill: bool) -> Option<i32> {
        let inset = match self.frame {
            Some(frame) if borders => frame.inset.0,
            _ => Abs::zero(),
        };
        self.own(self.left - inset, borders || fill)
    }

    /// The indent of a display formula in it outside a frame, which stands
    /// in the middle of its line: without the levels layout does not have.
    pub(super) fn display_indent(&self) -> Option<i32> {
        self.own(self.left - self.levels, false)
    }

    /// `at` as a paragraph's own indent. An item of a list always says its
    /// own: a style's would not stand beside its number's.
    fn own(&self, at: Abs, drawn: bool) -> Option<i32> {
        let at = signed(at);
        Some(at).filter(|at| *at != self.sides(drawn).0 || self.within && *at != 0)
    }

    /// How far before the end of the box around them the text in it ends
    /// that a paragraph in a frame cannot say: Word draws one frame around
    /// paragraphs only where they end together.
    pub(super) fn end_in_frame(&self) -> Abs {
        self.frame.map_or(Abs::zero(), |frame| {
            self.right - frame.right - frame.inset.1
        })
    }

    /// How far the frame or fill around the paragraphs in it starts before
    /// their text, in twentieths of a point, as [`Self::indent`] counts it.
    fn past_frame(&self) -> i32 {
        let frame = self.frame.unwrap_or_default();
        twips(self.left - frame.inset.0 - frame.left) as i32
    }

    /// Whether a label that hangs by `gutter` stands inside the frame or
    /// fill around the paragraphs in it, not at its edge.
    fn label_inside(&self, gutter: i32) -> bool {
        self.past_frame() > gutter
    }

    /// Hangs the first line of an item whose label is `tabbed` from the
    /// edge of the frame or fill around it: Word starts a paragraph's frame
    /// at the first of its lines, and draws one frame around paragraphs
    /// only where theirs start together. The tab in the label takes it to
    /// its place, and one after the label its text to the indent.
    pub(super) fn hang(&self, format: &mut ParagraphFormat) {
        let gutter = format.hanging.replace(self.past_frame()).unwrap_or(0);
        format.label_tab = Some(self.past_frame() - gutter);
    }

    /// Hangs the first line of a paragraph without a label from the edge of
    /// the frame or fill around it, for the reason [`Self::hang`] gives
    /// (D-1759-1), and returns how many tabs take its text from there to
    /// `first` past its indent, or before it where that is negative. Word
    /// stops a tab at the indent of the lines below too. None for text that
    /// starts at the edge.
    pub(super) fn lead(&self, format: &mut ParagraphFormat, first: i32) -> usize {
        let past = self.past_frame();
        if past <= 0 || past + first <= 0 {
            return 0;
        }
        format.hanging = Some(past);
        if first != 0 {
            format.text_tab = Some(format.indent_start.unwrap_or(0) + first);
        }
        match first > 0 {
            true => 2,
            false => 1,
        }
    }
}

/// Twentieths of a point, before the edge where negative.
fn signed(abs: Abs) -> i32 {
    (abs.to_pt() * 20.0).round().clamp(-31_680.0, 31_680.0) as i32
}

/// Whether a block is a list, or an element whose markers hang.
fn is_list(props: &Properties, block: &TextBlock) -> bool {
    block.part.is_none()
        && ((block.element.namespace.is_none()
            && matches!(block.element.name.as_str(), "list" | "enum" | "terms"))
            || folio_core::layout::hanging(&block.style, props).is_some())
}

/// What the walk keeps track of for lists and numbers.
#[derive(Debug, Default)]
pub(super) struct State {
    /// The markers waiting for the next paragraph, outermost first: the
    /// element instance, and whether the marker is of its caption.
    waiting: Vec<(Location, bool)>,
    /// The lists, by their index.
    lists: Vec<List>,
    /// The lists whose first level each counter's items are, in the
    /// order they were made.
    roots: HashMap<String, Vec<usize>>,
    /// The element instances numbered as items of a list.
    items: HashMap<Location, Item>,
    /// The numbered paragraphs, by the provisional instance their
    /// reference names.
    pending: Vec<Item>,
    /// The `SEQ` fields, by the index their provisional instruction
    /// names.
    seqs: Vec<Seq>,
}

/// A list being made.
#[derive(Debug, Clone, Default)]
struct List {
    /// The counter of each level's items.
    counters: Vec<Option<String>>,
    /// The number format of each level, which the labels of deeper levels
    /// show too.
    formats: Vec<Option<NumFormat>>,
    /// Each level's definition, once an item has it.
    levels: Vec<Option<Level>>,
}

impl List {
    fn new() -> Self {
        Self {
            counters: vec![None; MAX_LEVEL + 1],
            formats: vec![None; MAX_LEVEL + 1],
            levels: vec![None; MAX_LEVEL + 1],
        }
    }
}

/// An item of a list.
#[derive(Debug, Clone)]
struct Item {
    list: usize,
    level: u8,
    /// Folio's values of its level and every level above it, from 0.
    values: Vec<u64>,
    /// The first level whose value its label shows.
    shows: u8,
    /// Whether it is a bullet, which shows no value.
    bullet: bool,
    /// Whether it is a heading Word only counts, whose list and level's
    /// definition [`hide_levels`] chooses.
    unseen: bool,
    /// Its element, for the export report.
    element: String,
    provenance: ProvenanceId,
}

/// A `SEQ` field.
#[derive(Debug, Clone)]
struct Seq {
    identifier: String,
    format: NumFormat,
    value: u64,
    /// The chapter whose number stands before it.
    chapter: Option<SeqChapter>,
}

/// The chapter whose number stands before a `SEQ` field (D-1007-2).
#[derive(Debug, Clone)]
struct SeqChapter {
    /// Its heading and the heading's level where Word can show the
    /// heading's number as Folio does.
    heading: Option<(Location, u8)>,
    /// The element the number is of, for the export report.
    element: String,
}

/// Whether a field is the number of a chapter before a `SEQ` field, not yet
/// given its instruction.
pub(super) fn is_chapter(field: &Field) -> bool {
    field
        .instruction
        .strip_prefix(PROVISIONAL)
        .is_some_and(|index| index.starts_with(CHAPTER))
}

/// What a paragraph's start becomes: the bytes of its marker left out,
/// and the number in it written as a field.
#[derive(Debug, Default)]
pub(super) struct Start {
    /// The bytes of the paragraph's text before this are the marker Word
    /// draws as the label of a list item.
    pub(super) skip: usize,
    /// The bytes of the number a field shows in their place.
    pub(super) field: Option<(Range<usize>, Vec<Inline>)>,
    /// Whether the paragraph is a list item's, written even where nothing
    /// is left of its text, as a number in a cell of its own is.
    pub(super) numbered: bool,
    /// Whether its label starts with a tab, for [`Place::hang`].
    pub(super) tabbed: bool,
    /// The paragraph of the marker, where it is none of this one's text:
    /// beside the formula below it.
    pub(super) lead: Option<usize>,
}

/// Notes the markers a block's paragraph will start with: its element's,
/// or, for a caption, its figure's.
pub(super) fn enter(cx: &mut Cx<'_>, block: &TextBlock) {
    let Some(resolution) = folio_core::pipeline::resolution(cx.db, cx.build) else {
        return;
    };
    if let Some(marker) = resolution.marker(block.location)
        && marker.part == block.part
    {
        cx.numbers
            .waiting
            .push((block.location, block.part.is_some()));
    }
}

/// Forgets a block's marker that no paragraph took.
pub(super) fn leave(cx: &mut Cx<'_>, block: &TextBlock) {
    let caption = block.part.is_some();
    cx.numbers
        .waiting
        .retain(|w| *w != (block.location, caption));
}

/// The element whose one marker the next paragraph takes: `None` where
/// none waits, or several, which stay text together.
pub(super) fn waits<'a>(cx: &Cx<'a>) -> Option<&'a TextBlock> {
    match cx.numbers.waiting[..] {
        [(location, false)] => own_block(cx, location),
        _ => None,
    }
}

/// Whether no marker waits for a paragraph: one written before has it.
pub(super) fn marked_already(cx: &Cx<'_>) -> bool {
    cx.numbers.waiting.is_empty()
}

/// Notes in the export report that the markers which layout sets beside a
/// display have no place in Word: over ruled lines and in notes, where the
/// formula is a paragraph ([`super::tables::formula_item`]).
pub(super) fn unmarked(cx: &mut Cx<'_>, math: &folio_core::text::TextMath) {
    if math.lead.is_none() {
        return;
    }
    for (location, _) in std::mem::take(&mut cx.numbers.waiting) {
        if let Some(block) = own_block(cx, location) {
            let provenance = cx.id(block.span, location);
            omit(cx, block, provenance);
        }
    }
}

/// Plans the start of a paragraph about to be written: a list item's
/// marker made its numbering, or a figure's number made a field. `framed`
/// says whether its style draws a frame or a fill.
pub(super) fn start(
    cx: &mut Cx<'_>,
    paragraph: &CollectedParagraph,
    format: &mut ParagraphFormat,
    framed: bool,
) -> Start {
    let start = marked(cx, paragraph, format, framed);
    if format.numbering.is_none() {
        count_unseen(cx, paragraph, format);
    }
    start
}

/// Makes the first paragraph of a heading whose number is not Word's label
/// an item that Word only counts, for the numbers of the headings below it.
/// [`hide_levels`] keeps it one where such a number shows its value.
fn count_unseen(cx: &mut Cx<'_>, paragraph: &CollectedParagraph, format: &mut ParagraphFormat) {
    // Word shows the number of the first paragraph on a line alone.
    if cx.note_style || cx.run_ins.follows() {
        return;
    }
    let heading = |b: &&&TextBlock| {
        b.part.is_none() && b.element.namespace.is_none() && b.element.name.as_str() == "heading"
    };
    let Some(block) = cx.enclosing.iter().rev().find(heading).copied() else {
        return;
    };
    let location = block.location;
    let Some(number) = folio_core::pipeline::resolution(cx.db, cx.build)
        .and_then(|r| r.number(Target::element(location)))
    else {
        return;
    };
    let values = number.values.to_vec();
    if values.is_empty()
        || values.len() > MAX_LEVEL + 1
        || values.contains(&0)
        || cx.numbers.items.contains_key(&location)
    {
        return;
    }
    let level = (values.len() - 1) as u8;
    let item = Item {
        list: usize::MAX,
        level,
        values,
        shows: level,
        bullet: false,
        unseen: true,
        element: block.element.to_string(),
        provenance: cx.id(paragraph.span, location),
    };
    cx.numbers.items.insert(location, item.clone());
    cx.numbers.pending.push(item);
    format.numbering = Some(NumRef {
        instance: (cx.numbers.pending.len() - 1) as u32,
        level,
    });
}

/// Gives the headings Word only counts their list: the first whose items
/// below them show their level's value and that has no items of its own at
/// that level, which gets an empty label. The others stay out of the lists.
fn hide_levels(state: &mut State) {
    let headings = state.roots.get("heading").cloned().unwrap_or_default();
    let mut lists: [Option<usize>; MAX_LEVEL + 1] = [None; MAX_LEVEL + 1];
    for (level, chosen) in lists.iter_mut().enumerate() {
        let shown = |list: usize| {
            state.pending.iter().any(|i| {
                i.list == list
                    && usize::from(i.level) > level
                    && usize::from(i.shows) <= level
                    && !i.unseen
            })
        };
        *chosen = headings
            .iter()
            .copied()
            .find(|l| state.lists[*l].levels[level].is_none() && shown(*l));
    }
    for item in state.pending.iter_mut().filter(|i| i.unseen) {
        let level = usize::from(item.level);
        let Some(list) = lists[level] else {
            continue;
        };
        item.list = list;
        let list = &mut state.lists[list];
        list.levels[level] = Some(Level {
            format: list.formats[level].unwrap_or(NumFormat::Decimal),
            text: String::new(),
            start: 1,
            style: None,
            suffix: Suffix::Nothing,
            indent: None,
            run: RunFormat::default(),
        });
    }
}

/// The start of a paragraph by the markers it starts with.
fn marked(
    cx: &mut Cx<'_>,
    paragraph: &CollectedParagraph,
    format: &mut ParagraphFormat,
    framed: bool,
) -> Start {
    let waiting = std::mem::take(&mut cx.numbers.waiting);
    // Footnotes go to their own part (#110), and furniture has none.
    if cx.note_style {
        return Start::default();
    }
    let Some(resolution) = folio_core::pipeline::resolution(cx.db, cx.build) else {
        return Start::default();
    };
    let text = paragraph.paragraph.text.as_str();
    let joined: String = waiting
        .iter()
        .filter_map(|(location, _)| resolution.marker(*location))
        .map(|m| m.text.as_str())
        .collect();
    let beside = match text.starts_with(&joined) {
        true => None,
        false => beside_formula(cx, &waiting, &joined),
    };
    // The marks of an item that starts with a formula stand on a line of
    // their own above it, which takes the number, as on the page.
    let marks = beside.filter(|_| waiting.len() == 1 && paragraph.trailer == Some(0));
    if (joined.is_empty() || !text.starts_with(&joined)) && marks.is_none() {
        // Another paragraph of the item comes first: the marker is beside
        // the formula that starts it.
        if beside.is_some() {
            cx.numbers.waiting = waiting;
        }
        // A render template sets no marker: it places the number itself.
        return counter_cell(cx, paragraph, format);
    }
    // Word gives a paragraph one label: markers that start one together
    // stay text.
    let [(location, caption)] = waiting[..] else {
        return Start::default();
    };
    let Some(block) = own_block(cx, location) else {
        return Start::default();
    };
    if caption {
        return caption_field(cx, paragraph, block, &joined);
    }
    let kind = match (&block.element.namespace, block.element.name.as_str()) {
        (None, "heading") => Kind::Heading,
        (None, "list-item") => Kind::Bullet,
        (None, "enum-item") => Kind::Item,
        (Some(_), _) => Kind::Item,
        _ => return Start::default(),
    };
    let provenance = cx.id(paragraph.span, location);
    // Word shows the number of the first paragraph on a line alone.
    if cx.run_ins.follows() {
        // Beside its formula it can still be text.
        if marks.is_some() {
            cx.numbers.waiting = waiting;
            return Start::default();
        }
        omit(cx, block, provenance);
        return Start::default();
    }
    let gutter = match paragraph.hang {
        Some(hang) => twips(hang.gutter) as i32,
        None if block.element.namespace.is_some() => LIST_INDENT,
        None => 0,
    };
    let tabbed = framed && kind != Kind::Heading && cx.place.label_inside(gutter);
    // Word's label in the look of the marker (D-2050-1), which where it
    // stands beside a formula is a paragraph of its own.
    let set = marks.map_or(paragraph, |lead| &cx.collected.paragraphs[lead]);
    let look = Look {
        run: match set.segments.first() {
            // Without a rule for it, it follows its paragraph.
            Some(segment) if segment.style != block.style => {
                marker_run(cx, set, &set.style, block, provenance)
            }
            _ => RunFormat::default(),
        },
        tabbed,
    };
    match plan(cx, block, kind, &joined, look, provenance) {
        Some(reference) => {
            format.numbering = Some(reference);
            // A component's item hangs its number in its level's indent; a
            // list's stands where layout sets it, with its lines after the
            // first below it (SPEC §4.5).
            if block.element.namespace.is_some() && format.indent_start.is_some() {
                format.hanging = Some(LIST_INDENT);
            }
            Start {
                skip: if marks.is_some() { 0 } else { joined.len() },
                lead: marks,
                field: None,
                numbered: true,
                tabbed,
            }
        }
        None if marks.is_some() => {
            cx.numbers.waiting = waiting;
            Start::default()
        }
        None => {
            omit(cx, block, provenance);
            Start::default()
        }
    }
}

/// Whether two styles differ in one of the properties `names`.
pub(crate) fn differ(
    props: &Properties,
    one: &folio_core::style::ComputedStyle,
    other: &folio_core::style::ComputedStyle,
    names: &[&str],
) -> bool {
    let value = |style: &folio_core::style::ComputedStyle, name: &str| {
        style.value(props, props.builtin(name)).cloned()
    };
    (names.iter()).any(|name| value(one, name) != value(other, name))
}

/// What the marker of `block` that starts `paragraph` has beyond text styled
/// `text`, that of the paragraph, where a rule for its part `marker` gives it a look
/// of its own (SPEC §4.5, D-2050-1): the run properties of Word's label.
/// The tracking and font features a rule gives it are left out, as in all
/// text, and named in the export report.
fn marker_run(
    cx: &mut Cx<'_>,
    paragraph: &CollectedParagraph,
    text: &folio_core::style::ComputedStyle,
    block: &TextBlock,
    at: ProvenanceId,
) -> RunFormat {
    let Some(segment) = paragraph.segments.first() else {
        return RunFormat::default();
    };
    if differ(cx.props, &segment.style, text, &["tracking", "features"]) {
        cx.omitted.push(folio_ooxml::docx::Omitted {
            property: "marker".into(),
            element: block.element.to_string(),
            at: Some(at),
        });
    }
    let own = super::styles::run_format(cx.props, &segment.style, &cx.refs);
    let text = super::styles::run_format(cx.props, text, &cx.refs);
    fn beyond<T: PartialEq>(own: Option<T>, text: Option<T>) -> Option<T> {
        own.filter(|own| Some(own) != text.as_ref())
    }
    RunFormat {
        font: beyond(own.font, text.font),
        size: beyond(own.size, text.size),
        color: beyond(own.color, text.color),
        bold: beyond(own.bold, text.bold),
        italic: beyond(own.italic, text.italic),
        vert: beyond(own.vert, text.vert),
        caps: beyond(own.caps, text.caps),
        ..RunFormat::default()
    }
}

/// The paragraph of the markers `waiting`, whose text is `joined`, where
/// they stand beside a display formula that starts the innermost of their
/// elements
/// ([`super::tables::formula_item`]).
fn beside_formula(cx: &Cx<'_>, waiting: &[(Location, bool)], joined: &str) -> Option<usize> {
    fn holds(block: &TextBlock, at: Location) -> bool {
        block.location == at
            || (block.children.iter()).any(|child| match child {
                TextFlow::Block(child) => holds(child, at),
                TextFlow::Paragraph(_) => false,
            })
    }
    let block = waiting.last().and_then(|w| own_block(cx, w.0))?;
    if joined.is_empty() {
        return None;
    }
    let beside = cx.formulas.led().iter().find(|(lead, math)| {
        let text = &cx.collected.paragraphs[*lead].paragraph.text;
        text.starts_with(joined) && holds(block, math.location)
    });
    beside.map(|&(lead, _)| lead)
}

/// The element's own block among the blocks being written.
fn own_block<'a>(cx: &Cx<'a>, location: Location) -> Option<&'a TextBlock> {
    cx.enclosing
        .iter()
        .rev()
        .find(|b| b.location == location && b.part.is_none())
        .copied()
}

/// Notes in the export report that an element's number stays text.
fn omit(cx: &mut Cx<'_>, block: &TextBlock, at: ProvenanceId) {
    cx.omitted.push(folio_ooxml::docx::Omitted {
        property: "numbering".into(),
        element: block.element.to_string(),
        at: Some(at),
    });
}

/// What a numbered element is in a list.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
enum Kind {
    /// A heading, a level of the list `heading` by its values.
    Heading,
    /// A list item or a component's element, a level below the item it
    /// is in.
    Item,
    /// A bullet, which shows no value.
    Bullet,
    /// The number a render template places in a cell of its own.
    Cell,
}

/// The paragraph of a number a render template places with `counter()`,
/// alone in its paragraph (the cell of a question's number), made an
/// item of a list with nothing after its label.
fn counter_cell(
    cx: &mut Cx<'_>,
    paragraph: &CollectedParagraph,
    format: &mut ParagraphFormat,
) -> Start {
    let location = paragraph.location;
    let in_template = cx
        .enclosing
        .iter()
        .any(|b| b.location == location && b.part.is_some());
    if !in_template {
        return Start::default();
    }
    // Another figure that happens to be the same, such as a point's marks,
    // stands in a later cell.
    let first = |cells: &[&TextBlock]| {
        !matches!(cells[1].table, Some(TableRole::Cell(_)))
            || matches!(cells[0].children.first(), Some(TextFlow::Block(b)) if std::ptr::eq(b, cells[1]))
    };
    if cx.plain.is_some() && !cx.enclosing.windows(2).all(first) {
        return Start::default();
    }
    let Some(block) = own_block(cx, location) else {
        return Start::default();
    };
    let Some(resolution) = folio_core::pipeline::resolution(cx.db, cx.build) else {
        return Start::default();
    };
    let text = paragraph.paragraph.text.as_str();
    let Some(number) = resolution
        .number(Target::element(location))
        .and_then(|n| n.number.clone())
    else {
        return Start::default();
    };
    if text != number.as_str()
        || paragraph.sources.is_empty()
        || paragraph.sources.iter().any(|s| s.span != block.span)
    {
        return Start::default();
    }
    // The label in the number's weight and slant.
    let run = paragraph
        .segments
        .first()
        .map(|s| super::styles::run_format(cx.props, &s.style, &cx.refs))
        .unwrap_or_default();
    let label = Look {
        run: RunFormat {
            bold: run.bold.filter(|b| *b),
            italic: run.italic.filter(|i| *i),
            ..RunFormat::default()
        },
        tabbed: false,
    };
    let provenance = cx.id(paragraph.span, location);
    let marker = format!("{number}{NBSP}");
    match plan(cx, block, Kind::Cell, &marker, label, provenance) {
        Some(reference) => {
            format.numbering = Some(reference);
            Start {
                lead: None,
                skip: text.len(),
                field: None,
                numbered: true,
                tabbed: false,
            }
        }
        None => {
            omit(cx, block, provenance);
            Start::default()
        }
    }
}

/// How the label of an item looks beyond its number.
struct Look {
    run: RunFormat,
    /// Whether it starts with a tab ([`Place::hang`]).
    tabbed: bool,
}

/// Makes an element an item of a list, its level defined by its numbering
/// pattern and `marker` (its number and the space after it), and returns
/// the provisional reference its paragraph takes; `None` where Word
/// cannot show its number.
fn plan(
    cx: &mut Cx<'_>,
    block: &TextBlock,
    kind: Kind,
    marker: &str,
    label: Look,
    provenance: ProvenanceId,
) -> Option<NumRef> {
    let resolution = folio_core::pipeline::resolution(cx.db, cx.build)?;
    let location = block.location;
    let (counter, values, number) = match kind {
        Kind::Bullet => ("list-item".to_owned(), vec![1], None),
        _ => {
            let number = resolution.number(Target::element(location))?;
            let shown = number.number.clone()?;
            if marker != format!("{shown}{NBSP}") {
                return None;
            }
            (
                number.counter.to_string(),
                number.values.to_vec(),
                Some(shown),
            )
        }
    };
    if values.contains(&0) || values.is_empty() {
        return None;
    }
    if kind != Kind::Heading && values.len() != 1 {
        // Counted within another element: Word's list has no level for
        // that element's number.
        return None;
    }
    let pattern = match kind {
        Kind::Bullet => None,
        _ => {
            let pattern = Pattern::parse(&pattern_of(cx, block)?);
            if pattern.format(&values).as_deref() != number.as_deref() {
                return None;
            }
            Some(pattern)
        }
    };
    // Where it may stand: a heading at the level of its values, another
    // item a level below the item around it, in that item's list, or
    // else at the first level of a list of its counter's; the first
    // whose levels its label agrees with, else a new list.
    let mut candidates: Vec<(Option<usize>, usize, Vec<u64>)> = Vec::new();
    let roots = cx.numbers.roots.get(&counter).cloned().unwrap_or_default();
    match kind {
        Kind::Heading => {
            let level = values.len() - 1;
            if level > MAX_LEVEL {
                return None;
            }
            candidates.extend(roots.iter().map(|l| (Some(*l), level, values.clone())));
            candidates.push((None, level, values.clone()));
        }
        _ => {
            let parent = cx
                .enclosing
                .iter()
                .rev()
                .filter(|b| b.location != location)
                .find_map(|b| Some((b, cx.numbers.items.get(&b.location)?)))
                // In an easy-to-edit document a question's list is linked
                // to its styles, and a list in it is one of its own.
                .filter(|(b, _)| {
                    cx.plain.is_none() || b.element.namespace == block.element.namespace
                })
                .map(|(_, item)| item)
                .filter(|i| !i.unseen);
            if let Some(parent) = parent
                && usize::from(parent.level) < MAX_LEVEL
            {
                let mut all = parent.values.clone();
                all.push(values[0]);
                candidates.push((Some(parent.list), usize::from(parent.level) + 1, all));
            }
            candidates.extend(roots.iter().map(|l| (Some(*l), 0, values.clone())));
            candidates.push((None, 0, values.clone()));
        }
    }
    let n = match kind {
        Kind::Heading => values.len(),
        _ => 1,
    };
    // A hanging number is followed by a tab to its text, at the
    // paragraph's indent (SPEC §4.5).
    // Nothing hangs from a run-in element (SPEC §7.2).
    let hangs =
        block.run_in.is_none() && folio_core::layout::hanging(&block.style, cx.props).is_some();
    let suffix = match kind {
        Kind::Heading if !hangs => Suffix::Space,
        Kind::Heading => Suffix::Tab,
        Kind::Cell => Suffix::Nothing,
        Kind::Item | Kind::Bullet if hangs || block.element.namespace.is_some() => Suffix::Tab,
        // As in Folio's lines, a space after the marker (D-1741-1).
        Kind::Item | Kind::Bullet => Suffix::Space,
    };
    // In an easy-to-edit document the level places its number and text.
    let indent = cx.plain.as_ref().and_then(|plain| plain.indent);
    let suffix = match (cx.plain.is_some(), kind) {
        (false, _) => suffix,
        (true, Kind::Heading) if !hangs => Suffix::Space,
        (true, _) if indent.is_some() => Suffix::Tab,
        (true, _) => suffix,
    };
    // Each depth of the core's lists has its own place; a component's
    // items stand where the first does.
    let placed = cx.plain.is_none() || block.element.namespace.is_none();
    for (list, level, all) in candidates {
        let (text, formats) = match &pattern {
            None => (
                marker.trim_end_matches(NBSP).to_owned(),
                vec![NumFormat::Bullet],
            ),
            Some(pattern) => match pattern.level_text(n, level) {
                Some(found) => found,
                None => continue,
            },
        };
        let Some(&format) = formats.last() else {
            continue;
        };
        // LibreOffice shows only the first character of a bullet, so one
        // after a tab is a number whose text has no value.
        let (text, format) = match (label.tabbed, format) {
            (false, _) => (text, format),
            (true, NumFormat::Bullet) => (format!("\t{text}"), NumFormat::Decimal),
            (true, _) => (format!("\t{text}"), format),
        };
        let definition = Level {
            format,
            text,
            start: 1,
            style: None,
            suffix,
            indent,
            run: label.run.clone(),
        };
        let state = &mut cx.numbers;
        let list = match list {
            Some(list) => list,
            None => {
                let mut fresh = List::new();
                if level == 0 || kind == Kind::Heading {
                    fresh.counters[0] = Some(counter.clone());
                }
                state.lists.push(fresh);
                let list = state.lists.len() - 1;
                state.roots.entry(counter.clone()).or_default().push(list);
                list
            }
        };
        let list_def = &mut state.lists[list];
        // The levels it shows must be formatted as their own items are,
        // and its own level be defined as its other items define it.
        let first = level + 1 - formats.len();
        let agrees =
            formats.iter().enumerate().all(|(offset, f)| {
                list_def.formats[first + offset].is_none_or(|known| known == *f)
            }) && list_def.levels[level].as_ref().is_none_or(|known| {
                let indent = if placed {
                    definition.indent
                } else {
                    known.indent
                };
                *known
                    == Level {
                        indent,
                        ..definition.clone()
                    }
            }) && list_def.counters[level]
                .as_ref()
                .is_none_or(|c| *c == counter);
        if !agrees {
            continue;
        }
        for (offset, f) in formats.iter().enumerate() {
            list_def.formats[first + offset] = Some(*f);
        }
        list_def.levels[level].get_or_insert(definition);
        list_def.counters[level] = Some(counter.clone());
        let item = Item {
            list,
            level: level as u8,
            values: all,
            shows: first as u8,
            bullet: kind == Kind::Bullet,
            unseen: false,
            element: block.element.to_string(),
            provenance,
        };
        state.items.insert(location, item.clone());
        state.pending.push(item);
        return Some(NumRef {
            instance: (state.pending.len() - 1) as u32,
            level: level as u8,
        });
    }
    None
}

/// The numbering pattern of an element's block: its own `numbering`, or
/// for an `enum` item without one, its enum's.
fn pattern_of(cx: &Cx<'_>, block: &TextBlock) -> Option<String> {
    let numbering = |b: &TextBlock| match b.style.value(cx.props, cx.props.builtin("numbering")) {
        Some(Value::Str(text)) => Some(text.to_string()),
        _ => None,
    };
    numbering(block).or_else(|| {
        cx.enclosing
            .iter()
            .rev()
            .find(|b| {
                b.part.is_none()
                    && b.element.namespace.is_none()
                    && b.element.name.as_str() == "enum"
            })
            .and_then(|b| numbering(b))
    })
}

/// The start of a figure's caption: its number, in the marker the text
/// stage set (`Figure 2: `), a `SEQ` field.
fn caption_field(
    cx: &mut Cx<'_>,
    paragraph: &CollectedParagraph,
    block: &TextBlock,
    marker: &str,
) -> Start {
    let location = block.location;
    let provenance = cx.id(paragraph.span, location);
    match seq_field(cx, Target::element(location), provenance) {
        Some((shown, mut fields)) => {
            // The number stands after the word and its no-break space, or
            // starts the marker where there is no word.
            let at = match marker.starts_with(shown.full.as_str()) {
                true => Some(0),
                false => marker
                    .find(&format!("{NBSP}{}", shown.full))
                    .map(|i| i + NBSP.len_utf8()),
            };
            let Some(at) = at else {
                // Not where it was looked for: the marker stays text.
                cx.numbers.seqs.pop();
                return Start::default();
            };
            // In the look of the marker, as the text beside it (D-2050-1).
            let look = marker_run(cx, paragraph, &paragraph.style, block, provenance);
            for inline in &mut fields {
                match inline {
                    Inline::Field(field) => field.format = look.clone(),
                    Inline::Run(run) => run.format = look.clone(),
                    _ => {}
                }
            }
            let from = at + shown.prefix;
            Start {
                lead: None,
                skip: 0,
                field: Some((from..from + shown.value.len(), fields)),
                numbered: false,
                tabbed: false,
            }
        }
        None => {
            omit(cx, block, provenance);
            Start::default()
        }
    }
}

/// A number as a field shows it: the whole number its pattern formats,
/// how many bytes of text stand before what fields show, and that: its
/// value, after its chapter's number where it has one.
pub(super) struct Shown {
    pub(super) full: String,
    pub(super) prefix: usize,
    pub(super) value: String,
}

/// A `SEQ` field for the number of `target`, of the sequence named after
/// its counter (`Figure`, `Equation`), with Folio's number as its result,
/// in the run formatting of its paragraph's style; `None` where its
/// pattern has no field format. A number counted within a chapter by
/// `counters-within` is its chapter's number as a field, the text between
/// them and the `SEQ` field. The fields' switches are set once the body is in order
/// ([`finish`]). For a display equation's number (#109) and a figure's.
pub(super) fn seq_field(
    cx: &mut Cx<'_>,
    target: Target,
    provenance: ProvenanceId,
) -> Option<(Shown, Vec<Inline>)> {
    // Those of notes are no part of the body that [`finish`] walks.
    if cx.note_style {
        return None;
    }
    let resolution = folio_core::pipeline::resolution(cx.db, cx.build)?;
    let number = resolution.number(target)?;
    let full = number.number.clone()?;
    let levels = number.chapter.as_ref().map_or(0, |c| c.levels);
    let [value] = number.values[levels..] else {
        return None;
    };
    let block = own_block(cx, target.location);
    let pattern = match block?.style.value(cx.props, cx.props.builtin("numbering")) {
        Some(Value::Str(text)) => Pattern::parse(text),
        _ => return None,
    };
    if pattern.foreign {
        return None;
    }
    let (prefix, format, chapter) = match (&number.chapter, &pattern.pieces[..]) {
        (None, [(prefix, format)]) => (prefix, *format, None),
        (Some(chapter), [(prefix, _), ..]) => {
            // As `folio_core::resolve::Pattern::within` reads it.
            let (separator, format) = pattern.piece(pattern.pieces.len())?;
            (prefix, format, Some((chapter, separator)))
        }
        _ => return None,
    };
    let own = format.format(value)?;
    let shown = match chapter {
        Some((chapter, separator)) => format!("{}{separator}{own}", chapter.text),
        None => own.clone(),
    };
    if format!("{prefix}{shown}{}", pattern.suffix) != full.as_str() {
        return None;
    }
    let identifier = identifier(&number.counter);
    cx.numbers.seqs.push(Seq {
        identifier,
        format,
        value,
        chapter: chapter.map(|(chapter, _)| SeqChapter {
            heading: shown_heading(resolution, chapter),
            element: block.map(|b| b.element.to_string()).unwrap_or_default(),
        }),
    });
    let index = cx.numbers.seqs.len() - 1;
    let field = |instruction: String, result: &str| {
        Inline::Field(Field {
            instruction,
            result: result.to_owned(),
            format: RunFormat::default(),
            provenance,
        })
    };
    let mut fields = Vec::new();
    if let Some((chapter, separator)) = chapter {
        fields.push(field(
            format!("{PROVISIONAL}{CHAPTER}{index}"),
            &chapter.text,
        ));
        fields.push(Inline::Run(Run::new(separator, provenance)));
    }
    fields.push(field(format!("{PROVISIONAL}{index}"), &own));
    Some((
        Shown {
            full: full.to_string(),
            prefix: prefix.len(),
            value: shown,
        },
        fields,
    ))
}

/// The heading that is `chapter`, and its level, where a `STYLEREF` field with
/// `\s` shows its number as Folio does: Word leaves out of it the words of
/// the heading's label and its final full stop. `None` for another element,
/// and where the heading of the level is missing, whose number is 0.
fn shown_heading(resolution: &Resolution, chapter: &Chapter) -> Option<(Location, u8)> {
    let heading = resolution.number(Target::element(chapter.location))?;
    if heading.counter != "heading" || heading.values.len() != chapter.levels {
        return None;
    }
    let level = u8::try_from(chapter.levels).ok().filter(|l| *l <= 9)?;
    let label = heading.number.as_deref()?;
    let label = label.strip_suffix('.').unwrap_or(label);
    let words = label.strip_suffix(chapter.text.as_str())?;
    words
        .chars()
        .all(|c| c.is_alphabetic() || c.is_whitespace())
        .then_some((chapter.location, level))
}

/// The name of a counter's sequence: its element's name, capitalised and
/// without its component's namespace or other characters a field's
/// identifier may not have (`figure` is `Figure`).
pub(super) fn identifier(counter: &str) -> String {
    let name = counter.rsplit('.').next().unwrap_or(counter);
    let mut out: String = name.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    if let Some(first) = out.get(0..1) {
        let upper = first.to_ascii_uppercase();
        out.replace_range(0..1, &upper);
    }
    if out.is_empty() || !out.starts_with(|c: char| c.is_ascii_alphabetic()) {
        out.insert_str(0, "Seq");
    }
    out
}

/// A numbering pattern (SPEC §5.1) in Word's terms: each counting symbol
/// with the text before it, and the text after the last, as
/// `folio_core::resolve::numbering` reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Pattern {
    pieces: Vec<(String, NumFormat)>,
    suffix: String,
    /// Whether it has a symbol Word has no format for (`*`).
    foreign: bool,
}

impl Pattern {
    fn parse(text: &str) -> Self {
        let mut pieces = Vec::new();
        let mut current = String::new();
        let mut foreign = false;
        let chars: Vec<char> = text.chars().collect();
        for (i, &c) in chars.iter().enumerate() {
            let letter = |j: Option<usize>| {
                j.and_then(|j| chars.get(j))
                    .is_some_and(|c| c.is_alphabetic())
            };
            let in_word = c.is_alphabetic() && (letter(i.checked_sub(1)) || letter(Some(i + 1)));
            let symbol = match c {
                _ if in_word => None,
                '1' => Some(NumFormat::Decimal),
                'a' => Some(NumFormat::LowerLetter),
                'A' => Some(NumFormat::UpperLetter),
                'i' => Some(NumFormat::LowerRoman),
                'I' => Some(NumFormat::UpperRoman),
                '*' => {
                    foreign = true;
                    Some(NumFormat::Decimal)
                }
                _ => None,
            };
            match symbol {
                Some(symbol) => pieces.push((std::mem::take(&mut current), symbol)),
                None => current.push(c),
            }
        }
        Self {
            pieces,
            suffix: current,
            foreign,
        }
    }

    /// The text before each value and its format: the piece's, or past
    /// the pieces the separator and the last symbol.
    fn piece(&self, i: usize) -> Option<(&str, NumFormat)> {
        let (last_prefix, last) = self.pieces.last()?;
        let separator = if self.pieces.len() > 1 && !last_prefix.is_empty() {
            last_prefix.as_str()
        } else {
            "."
        };
        Some(match self.pieces.get(i) {
            Some((prefix, symbol)) => (prefix.as_str(), *symbol),
            None => (separator, *last),
        })
    }

    /// The values formatted as Word formats them, or `None` where Word's
    /// formats cannot show them as Folio does.
    fn format(&self, values: &[u64]) -> Option<String> {
        if self.foreign || self.pieces.is_empty() {
            return None;
        }
        let mut out = String::new();
        for (i, &value) in values.iter().enumerate() {
            let (prefix, symbol) = self.piece(i)?;
            out.push_str(prefix);
            out.push_str(&symbol.format(value)?);
        }
        out.push_str(&self.suffix);
        Some(out)
    }

    /// The label of an item at `level` showing `n` values, its own the
    /// last, as Word's `w:lvlText` writes it (`%1.%2.`), with each value's
    /// format; `None` where its text holds a `%`, which Word reads as a
    /// value.
    fn level_text(&self, n: usize, level: usize) -> Option<(String, Vec<NumFormat>)> {
        if self.foreign || n == 0 || n > level + 1 {
            return None;
        }
        let first = level + 1 - n;
        let mut text = String::new();
        let mut formats = Vec::with_capacity(n);
        for i in 0..n {
            let (prefix, symbol) = self.piece(i)?;
            if prefix.contains('%') {
                return None;
            }
            text.push_str(prefix);
            text.push_str(&format!("%{}", first + i + 1));
            formats.push(symbol);
        }
        if self.suffix.contains('%') {
            return None;
        }
        text.push_str(&self.suffix);
        Some((text, formats))
    }
}

/// Word's count of a list, and of the list of its own that stands in for
/// it where a label shows a level at a value no paragraph gave it.
#[derive(Debug, Clone, Default)]
struct Counts {
    main: Count,
    own: Option<(usize, Count)>,
}

impl Counts {
    /// The instance an item names, as [`place`] gives it, in the list
    /// whose count shows the levels above the item at Folio's values:
    /// its own, the one that stands in for it, or a new one, which `begin`
    /// makes with the item's values as the starts of its levels.
    fn place(
        &mut self,
        instances: &mut Vec<Instance>,
        item: &Item,
        boxed: bool,
        begin: impl FnOnce(&Item) -> usize,
    ) -> u32 {
        // Word may count a text box's items in another order.
        if boxed || self.main.shows(item) {
            return place(&mut self.main, instances, item, boxed);
        }
        if self.own.as_ref().is_none_or(|(_, own)| !own.shows(item)) {
            self.own = Some((begin(item), Count::starting(item)));
        }
        let (list, own) = self.own.as_mut().expect("a list of its own is open");
        let item = Item {
            list: *list,
            ..item.clone()
        };
        place(own, instances, &item, false)
    }
}

/// Word's count of one list as the body numbers it.
#[derive(Debug, Clone, Default)]
struct Count {
    /// The instance the last item named, if any.
    instance: Option<u32>,
    /// The level from which the instance's start overrides hold down to
    /// the top: an item above it ends the instance.
    from: usize,
    /// The instance's start overrides, by level.
    starts: HashMap<usize, u64>,
    /// Each level's last value.
    values: [u64; MAX_LEVEL + 1],
    /// Whether a level starts again at its next item.
    fresh: [bool; MAX_LEVEL + 1],
    /// The value a label shows for each level: its last paragraph's in any
    /// instance of the list, since the last of a level above it, or
    /// `None` for the start the list's definition gives the level. A start
    /// override gives a level no value until a paragraph has it.
    shown: [Option<u64>; MAX_LEVEL + 1],
    /// The starts of the levels in the definition of a list that stands in
    /// for another, for as long as it lasts; 1 for the levels past them.
    begins: Vec<u64>,
    /// Whether an item in a text box was numbered since the last, which
    /// Word may count in another order: the next starts an instance.
    boxed: bool,
}

impl Count {
    /// The count of a list whose definition starts at an item's values.
    fn starting(item: &Item) -> Self {
        Self {
            begins: item.values.clone(),
            ..Self::default()
        }
    }

    /// The start the list's definition gives a level.
    fn begin(&self, level: usize) -> u64 {
        self.begins.get(level).copied().unwrap_or(1)
    }

    /// Whether the levels above an item that its label shows have Folio's
    /// values.
    fn shows(&self, item: &Item) -> bool {
        (usize::from(item.shows)..usize::from(item.level).min(MAX_LEVEL)).all(|l| {
            self.shown[l].unwrap_or(self.begin(l)) == item.values.get(l).copied().unwrap_or(1)
        })
    }
}

/// How far a sequence of `SEQ` fields has come.
#[derive(Debug, Default)]
struct SeqCount {
    last: Option<u64>,
    /// Whether a field in a text box came since, which Word may count in
    /// another order.
    dirty: bool,
    /// [`Headings::count`] at its last field.
    seen: [usize; MAX_LEVEL + 1],
}

impl SeqCount {
    fn at(&self, level: u8) -> usize {
        self.seen[usize::from(level) - 1]
    }
}

/// The headings so far in the styles *Heading 1* to *Heading 9*
/// themselves: `STYLEREF` finds no paragraph of a style based on them.
#[derive(Debug, Default)]
struct Headings {
    /// The last of each level; none where Word shows no number for it.
    last: [Option<Location>; MAX_LEVEL + 1],
    /// How many there have been of each level.
    count: [usize; MAX_LEVEL + 1],
}

impl Headings {
    /// Passes a paragraph, that of the element `numbered` where Word shows
    /// its number.
    fn enter(&mut self, style: &str, boxed: bool, numbered: Option<Location>) {
        let Some(BuiltinStyle::Heading(level)) = BuiltinStyle::from_id(style) else {
            return;
        };
        if boxed {
            return;
        }
        let i = usize::from(level) - 1;
        self.last[i] = numbered;
        self.count[i] += 1;
    }

    /// The level of the heading whose number a `STYLEREF` field here shows
    /// for `chapter`; `None` where it would show another. In a text box
    /// Word may look for it elsewhere.
    fn level(&self, chapter: &SeqChapter, boxed: bool) -> Option<u8> {
        let (heading, level) = chapter.heading.filter(|_| !boxed)?;
        (self.last[usize::from(level) - 1] == Some(heading)).then_some(level)
    }

    fn seen(&self, level: u8) -> usize {
        self.count[usize::from(level) - 1]
    }
}

/// Numbers the body: each provisional reference made an instance and
/// level of its list, each provisional `SEQ` field given its switches,
/// and each list level linked to the style all its paragraphs and no
/// others have, where the document has no template. Returns the lists.
pub(super) fn finish(
    cx: &mut Cx<'_>,
    body: &mut [Block],
    styles: &mut [ParagraphStyle],
    template: bool,
) -> Numbering {
    let mut state = std::mem::take(&mut cx.numbers);
    hide_levels(&mut state);
    let mut instances: Vec<Instance> = Vec::new();
    let mut counts: Vec<Counts> = vec![Counts::default(); state.lists.len()];
    // The lists that stand in for others: the list and the starts of its
    // levels.
    let mut own: Vec<(usize, Vec<u64>)> = Vec::new();
    // The numbered paragraphs: their item and style, in order.
    let mut numbered: Vec<(usize, String)> = Vec::new();
    let mut seq_last: HashMap<String, SeqCount> = HashMap::new();
    // The headings in Word's own styles, which `STYLEREF` and the chapter
    // switch of `SEQ` find.
    let mut headings = Headings::default();
    let mut style_uses: HashMap<String, usize> = HashMap::new();
    paragraphs_mut(body, &mut |paragraph, boxed| {
        *style_uses.entry(paragraph.style.clone()).or_default() += 1;
        if let Some(reference) = paragraph.format.numbering {
            let index = reference.instance as usize;
            let item = &state.pending[index];
            let shown = (!item.unseen).then(|| super::fields::location_of(cx, item.provenance));
            headings.enter(&paragraph.style, boxed, shown);
            // A heading whose value no number shows has no list.
            paragraph.format.numbering = counts.get_mut(item.list).map(|count| {
                let id = count.place(&mut instances, item, boxed, |item| {
                    own.push((item.list, item.values.clone()));
                    state.lists.len() + own.len() - 1
                });
                numbered.push((index, paragraph.style.clone()));
                NumRef {
                    instance: id,
                    level: item.level,
                }
            });
        } else {
            headings.enter(&paragraph.style, boxed, None);
        }
        for inline in &mut paragraph.content {
            let Inline::Field(field) = inline else {
                continue;
            };
            let Some(index) = field.instruction.strip_prefix(PROVISIONAL) else {
                continue;
            };
            if let Some(index) = index.strip_prefix(CHAPTER) {
                let Some(chapter) = index
                    .parse::<usize>()
                    .ok()
                    .and_then(|i| state.seqs[i].chapter.as_ref())
                else {
                    continue;
                };
                match headings.level(chapter, boxed) {
                    Some(level) => {
                        field.instruction = folio_ooxml::docx::fields::chapter_number(level);
                    }
                    // Word would show another heading's number, or none.
                    None => {
                        cx.omitted.push(folio_ooxml::docx::Omitted {
                            property: "numbering".into(),
                            element: chapter.element.clone(),
                            at: Some(field.provenance),
                        });
                        let mut run = Run::new(&field.result, field.provenance);
                        run.format = field.format.clone();
                        *inline = Inline::Run(run);
                    }
                }
                continue;
            }
            let Ok(index) = index.parse::<usize>() else {
                continue;
            };
            let seq = &state.seqs[index];
            let level = (seq.chapter.as_ref()).and_then(|c| headings.level(c, boxed));
            let count = seq_last.entry(seq.identifier.clone()).or_default();
            // With the chapter switch it starts again after each heading of
            // the level.
            let restarted = level.is_some_and(|level| headings.seen(level) != count.at(level));
            let expected = match count.last {
                Some(last) if !restarted => last + 1,
                _ => 1,
            };
            let reset = (boxed || count.dirty || seq.value != expected).then_some(seq.value);
            if boxed {
                count.dirty = true;
            } else {
                *count = SeqCount {
                    last: Some(seq.value),
                    dirty: false,
                    seen: headings.count,
                };
            }
            field.instruction =
                folio_ooxml::docx::fields::seq(&seq.identifier, seq.format, level, reset);
        }
    });

    // The lists, each level linked to its paragraphs' style where that
    // style is theirs alone.
    let mut lists: Vec<AbstractList> = state
        .lists
        .iter()
        .enumerate()
        .map(|(id, list)| AbstractList {
            id: id as u32,
            name: list.counters[0]
                .as_deref()
                .map(list_name)
                .unwrap_or_default(),
            levels: {
                let defined = list
                    .levels
                    .iter()
                    .rposition(Option::is_some)
                    .map_or(0, |i| i + 1);
                list.levels[..defined]
                    .iter()
                    .enumerate()
                    .map(|(i, level)| {
                        level.clone().unwrap_or_else(|| Level {
                            format: list.formats[i].unwrap_or(NumFormat::Decimal),
                            text: format!("%{}", i + 1),
                            start: 1,
                            style: None,
                            suffix: Suffix::Tab,
                            indent: None,
                            run: RunFormat::default(),
                        })
                    })
                    .collect()
            },
        })
        .collect();
    for (id, (list, starts)) in own.into_iter().enumerate() {
        let mut list = lists[list].clone();
        list.id = (state.lists.len() + id) as u32;
        for (level, start) in list.levels.iter_mut().zip(starts) {
            level.start = u32::try_from(start).unwrap_or(u32::MAX);
        }
        lists.push(list);
    }
    let mut linked: HashMap<(usize, u8), (String, u32)> = HashMap::new();
    if !template {
        let mut by_level: HashMap<(usize, u8), Vec<&str>> = HashMap::new();
        for (index, style) in &numbered {
            let item = &state.pending[*index];
            by_level
                .entry((item.list, item.level))
                .or_default()
                .push(style.as_str());
        }
        let mut keys: Vec<(usize, u8)> = by_level.keys().copied().collect();
        keys.sort_unstable();
        let mut taken: Vec<String> = Vec::new();
        for key in keys {
            let uses = &by_level[&key];
            // The style the others are based on: a main style and its
            // variants (`Heading 1`, `Heading 1 2`).
            let Some(style) = uses
                .iter()
                .copied()
                .find(|main| uses.iter().all(|s| based_on(styles, s, main)))
            else {
                continue;
            };
            if taken.iter().any(|t| t == style) {
                continue;
            }
            // Every paragraph in the style, or one based on it, is an item
            // of this level.
            let derived: Vec<&str> = styles
                .iter()
                .filter(|s| based_on(styles, &s.id, style))
                .map(|s| s.id.as_str())
                .collect();
            let all: usize = derived
                .iter()
                .map(|s| style_uses.get(*s).copied().unwrap_or(0))
                .sum();
            let defined = styles.iter().any(|s| {
                s.id == style && s.kind == folio_ooxml::docx::styles::StyleKind::Paragraph
            });
            if !defined || all != uses.len() {
                continue;
            }
            let Some(first) = instances.iter().find(|i| i.list == key.0 as u32) else {
                continue;
            };
            taken.push(style.to_owned());
            linked.insert(key, (style.to_owned(), first.id));
        }
        for ((list, level), (style, instance)) in &linked {
            if let Some(definition) = lists[*list].levels.get_mut(usize::from(*level)) {
                definition.style = Some(style.clone());
            }
            if let Some(defined) = styles.iter_mut().find(|s| s.id == *style) {
                defined.paragraph.numbering = Some(NumRef {
                    instance: *instance,
                    level: *level,
                });
            }
        }
    }
    // A paragraph whose style gives its numbering says nothing of it;
    // any other's reference is direct formatting, reported.
    let mut at = 0;
    paragraphs_mut(body, &mut |paragraph, _| {
        let Some(reference) = paragraph.format.numbering else {
            return;
        };
        let (index, _) = &numbered[at];
        at += 1;
        let item = &state.pending[*index];
        match linked.get(&(item.list, item.level)) {
            Some((_, instance)) if *instance == reference.instance => {
                paragraph.format.numbering = None;
            }
            _ => cx.direct.push(folio_ooxml::docx::Direct {
                property: "numbering".into(),
                element: item.element.clone(),
                reason: DirectReason::NoStyleEquivalent,
                at: item.provenance,
            }),
        }
    });
    // A level no item has keeps its place with a plain label.
    lists.retain(|list| !list.levels.is_empty());
    Numbering { lists, instances }
}

/// Whether the style `id` is `base` or based on it.
fn based_on(styles: &[ParagraphStyle], id: &str, base: &str) -> bool {
    let mut at = id;
    for _ in 0..64 {
        if at == base {
            return true;
        }
        match styles
            .iter()
            .find(|s| s.id == at)
            .and_then(|s| s.based_on.as_deref())
        {
            Some(next) => at = next,
            None => return false,
        }
    }
    false
}

/// The name of a counter's list, as Word's list dialogs show it.
fn list_name(counter: &str) -> String {
    let name = counter.rsplit('.').next().unwrap_or(counter);
    match name {
        "heading" => "Headings".into(),
        "enum-item" => "Numbered list".into(),
        "list-item" => "Bulleted list".into(),
        other => {
            let mut out = identifier(other);
            out.push('s');
            out
        }
    }
}

/// The instance an item names, as Word counts: the list's current one
/// where Word's count gives Folio's value, else a new one with start
/// overrides for its level and every level above it.
fn place(count: &mut Count, instances: &mut Vec<Instance>, item: &Item, boxed: bool) -> u32 {
    let level = usize::from(item.level).min(MAX_LEVEL);
    let value = item.values.get(level).copied().unwrap_or(1);
    let mut new = |overrides: bool| {
        let id = instances.len() as u32 + 1;
        let starts = match overrides {
            true => (0..=level)
                .map(|l| {
                    (
                        l as u8,
                        u32::try_from(item.values.get(l).copied().unwrap_or(1)).unwrap_or(u32::MAX),
                    )
                })
                .collect(),
            false => Vec::new(),
        };
        instances.push(Instance {
            id,
            list: item.list as u32,
            starts,
        });
        id
    };
    if boxed {
        // Its own instance, which says every value it shows; the next item
        // in the body starts another.
        count.boxed = true;
        return new(true);
    }
    let start = |count: &Count, l: usize| count.starts.get(&l).copied().unwrap_or(count.begin(l));
    let predicted = match count.instance {
        Some(_) if !count.fresh[level] => count.values[level] + 1,
        _ => start(count, level),
    };
    let first = count.instance.is_none();
    let parts = count.boxed || level < count.from || (!item.bullet && predicted != value) || first;
    if parts {
        // The first instance needs no overrides where Word's count starts
        // as Folio's does.
        let plain =
            first && (!count.begins.is_empty() || level == 0 && (item.bullet || value == 1));
        let id = new(!plain);
        *count = Count {
            instance: Some(id),
            // A list that stands in for another had no paragraph at the
            // levels above: the first there says its value.
            from: match plain && count.begins.is_empty() {
                true => 0,
                false => level,
            },
            starts: match plain {
                true => HashMap::new(),
                false => (0..=level)
                    .map(|l| (l, item.values.get(l).copied().unwrap_or(1)))
                    .collect(),
            },
            fresh: [true; MAX_LEVEL + 1],
            shown: count.shown,
            begins: std::mem::take(&mut count.begins),
            ..Count::default()
        };
        for l in 0..level {
            count.values[l] = item.values.get(l).copied().unwrap_or(1);
            count.fresh[l] = false;
        }
    }
    count.values[level] = if item.bullet { 1 } else { value };
    count.fresh[level] = false;
    count.shown[level] = Some(count.values[level]);
    for fresh in &mut count.fresh[level + 1..] {
        *fresh = true;
    }
    for shown in &mut count.shown[level + 1..] {
        *shown = None;
    }
    count.instance.expect("an instance is open")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(level: u8, values: &[u64]) -> Item {
        Item {
            list: 0,
            level,
            values: values.to_vec(),
            shows: level,
            bullet: false,
            unseen: false,
            element: "exam.question".into(),
            provenance: ProvenanceId(0),
        }
    }

    /// The fixture's exam (`tests/office/generate.py`, list Z): 1 (a) (b)
    /// 2 (a), Question 3 hidden, 4 (a), part 4(b) hidden, (c), 5 (a),
    /// Question 6 hidden, 7 (a).
    #[test]
    fn gaps_start_instances_as_the_fixture_verified() {
        let items = [
            item(0, &[1]),
            item(1, &[1, 1]),
            item(1, &[1, 2]),
            item(0, &[2]),
            item(1, &[2, 1]),
            item(0, &[4]),
            item(1, &[4, 1]),
            item(1, &[4, 3]),
            item(0, &[5]),
            item(1, &[5, 1]),
            item(0, &[7]),
            item(1, &[7, 1]),
        ];
        let mut count = Count::default();
        let mut instances = Vec::new();
        let ids: Vec<u32> = items
            .iter()
            .map(|i| place(&mut count, &mut instances, i, false))
            .collect();
        assert_eq!(ids, [1, 1, 1, 1, 1, 2, 2, 3, 4, 4, 5, 5]);
        let starts: Vec<Vec<(u8, u32)>> = instances.iter().map(|i| i.starts.clone()).collect();
        assert_eq!(
            starts,
            [
                vec![],
                vec![(0, 4)],
                vec![(0, 4), (1, 3)],
                vec![(0, 5)],
                vec![(0, 7)],
            ]
        );
    }

    #[test]
    fn a_list_that_starts_again_is_an_instance() {
        let mut count = Count::default();
        let mut instances = Vec::new();
        for v in [1, 2, 1, 2] {
            place(&mut count, &mut instances, &item(0, &[v]), false);
        }
        assert_eq!(instances.len(), 2);
        assert_eq!(instances[1].starts, vec![(0, 1)]);
    }

    #[test]
    fn an_item_in_a_text_box_has_its_own_instance() {
        let mut count = Count::default();
        let mut instances = Vec::new();
        let a = place(&mut count, &mut instances, &item(0, &[1]), false);
        let b = place(&mut count, &mut instances, &item(0, &[2]), true);
        let c = place(&mut count, &mut instances, &item(0, &[3]), false);
        assert_eq!((a, b, c), (1, 2, 3));
        assert_eq!(instances[2].starts, vec![(0, 3)]);
    }

    /// Headings 1, 1.1.1 and 1.2.1 to 1.2.2 where nothing in the file is
    /// 1.1 or 1.2, then 2 and 2.1.1: Word shows 1 for a level no
    /// paragraph has, whatever an override says (#1729).
    #[test]
    fn a_level_no_paragraph_has_starts_a_list_of_its_own() {
        let heading = |values: &[u64]| Item {
            shows: 0,
            ..item(values.len() as u8 - 1, values)
        };
        let items = [
            heading(&[1]),
            heading(&[1, 1, 1]),
            heading(&[1, 2, 1]),
            heading(&[1, 2, 2]),
            heading(&[2]),
            heading(&[2, 1, 1]),
        ];
        let mut counts = Counts::default();
        let mut instances = Vec::new();
        let mut own = Vec::new();
        let ids: Vec<u32> = items
            .iter()
            .map(|i| {
                counts.place(&mut instances, i, false, |i| {
                    own.push(i.values.clone());
                    own.len()
                })
            })
            .collect();
        assert_eq!(ids, [1, 1, 2, 2, 1, 1]);
        assert_eq!(own, [[1, 2, 1]]);
        assert_eq!((instances[1].list, &instances[1].starts), (1, &vec![]));
    }

    /// 2.3.2, 2.4, 2.4.1, 2.5 and 2.5.1, with 2, 2.3 and 2.3.1 hidden: the
    /// list of its own begins its third level at 2 for as long as it
    /// lasts, so 2.5.1 needs an override as 2.4.1 does.
    #[test]
    fn a_list_of_its_own_keeps_its_starts() {
        let heading = |values: &[u64]| Item {
            shows: 0,
            ..item(values.len() as u8 - 1, values)
        };
        let items = [
            [2, 3, 2].as_slice(),
            &[2, 4],
            &[2, 4, 1],
            &[2, 5],
            &[2, 5, 1],
        ];
        let mut counts = Counts::default();
        let mut instances = Vec::new();
        for values in items {
            counts.place(&mut instances, &heading(values), false, |_| 1);
        }
        assert!(instances.iter().all(|i| i.list == 1));
        let starts: Vec<_> = instances.into_iter().map(|i| i.starts).collect();
        assert_eq!(
            starts,
            [
                vec![],
                vec![(0, 2), (1, 4)],
                vec![(0, 2), (1, 4), (2, 1)],
                vec![(0, 2), (1, 5)],
                vec![(0, 2), (1, 5), (2, 1)],
            ]
        );
    }

    #[test]
    fn patterns_as_word_labels() {
        let heading = Pattern::parse("1.");
        assert_eq!(
            heading.level_text(2, 1),
            Some(("%1.%2.".into(), vec![NumFormat::Decimal; 2]))
        );
        assert_eq!(heading.format(&[2, 3]).as_deref(), Some("2.3."));
        let part = Pattern::parse("(a)");
        assert_eq!(
            part.level_text(1, 1),
            Some(("(%2)".into(), vec![NumFormat::LowerLetter]))
        );
        assert_eq!(part.format(&[28]), None);
        assert_eq!(
            Pattern::parse("Task 1.").level_text(1, 0),
            Some(("Task %1.".into(), vec![NumFormat::Decimal]))
        );
        assert_eq!(Pattern::parse("*").format(&[1]), None);
        assert_eq!(
            Pattern::parse("1.a").level_text(3, 2).map(|(t, _)| t),
            Some("%1.%2.%3".into())
        );
    }

    #[test]
    fn identifiers() {
        assert_eq!(identifier("figure"), "Figure");
        assert_eq!(identifier("exam.question"), "Question");
        assert_eq!(identifier("enum-item"), "Enumitem");
    }
}
