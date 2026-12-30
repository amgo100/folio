//! An easy-to-edit document (`office = "editable"`, SPEC §11.5, D-2031-1):
//! the same blocks as a document that matches the PDF, written with what
//! Word offers someone who writes in it. Each element has one style that
//! holds its whole look; spacing is ordinary line and paragraph spacing;
//! numbers are lists linked to their styles; and nothing is placed by
//! what Folio's layout measured. Decoration without an ordinary form in
//! Word is left out and listed in the export report; content never is.
//!
//! - [`text`]: paragraphs, their styles' names and their numbers.
//! - [`table`]: grids, and the grids of templates that only set a number
//!   beside its text.
//! - [`finish`]: the drafts made blocks.

mod finish;
mod table;
mod text;

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use folio_component::{Abs, Color, Location, Mapping, Paint, Stroke, Value};
use folio_core::layout::BlockBox;
use folio_core::style::{BoxGeometry, ComputedStyle};
use folio_core::text::{SpaceKind, TableRole, TextBlock, TextFlow};
use folio_ooxml::docx::drawing::BoxLook;
use folio_ooxml::docx::{Block, Inline, ParagraphBorders, ParagraphFormat, Rule, Run};
use folio_ooxml::provenance::ProvenanceId;
use folio_ooxml::theme::Rgb;

pub(super) use self::text::at_edge;

use super::body::{Draft, Item, block_box, frame_in, framing_box, stroke_border};
use super::drawing::{self, FloatKind};
use super::styles::plain::{Use, Uses};
use super::styles::{self, CellEdges, StyleSource, points, twips};
use super::{Cx, notes, numbering, rounded, sections, templates};

pub(super) use finish::{finish, spacer};
pub(super) use text::{style, text};

/// The words of the styles that are not named after an element.
const ANSWER_LINE: &str = "Answer Line";
const ANSWER_SPACE: &str = "Answer Space";
const EQUATION: &str = "Equation";

/// What the walk keeps.
#[derive(Debug, Default)]
pub(super) struct State<'a> {
    uses: Uses,
    /// The tables and text boxes, by the index their drafts name them by
    /// ([`Item::Table`]).
    containers: Vec<Container>,
    /// Where the text of the paragraph written now starts and how far
    /// before that its number hangs, which the level of its list takes
    /// ([`numbering`]).
    pub(super) indent: Option<(i32, i32)>,
    /// A number that a template sets in a column of its own, for the next
    /// paragraph.
    number: Option<text::Number<'a>>,
    /// The first of the enclosing blocks that name the paragraphs' styles:
    /// those inside the innermost cell, box or note.
    base: usize,
    /// In a table's cell, whether it is one of a header row.
    cell: Option<bool>,
    /// The table that frames the paragraphs written now.
    framing: Option<Framing>,
    /// The border and fill of the paragraphs written now.
    frame: Option<Frame>,
    /// Whether the next paragraph or table starts a page.
    page_break: bool,
    /// The tables that frame margin notes of more than text, by note, each
    /// with the id of its style once that is made.
    note_frames: Vec<(Location, table::Grid, String)>,
    /// The cells of layout grids that stand in no table, framed as any
    /// other block.
    loose: HashSet<Location>,
    /// The elements whose number a paragraph has.
    numbered: HashSet<Location>,
    /// The drafts that are items of a Word list, by the element they number.
    items: HashMap<Location, usize>,
    /// The totals that name their question's number by a field: the total's
    /// draft, the question's and the field's instruction.
    totals: Vec<(usize, usize, String)>,
    /// The drafts of the body right after what is kept with what follows it
    /// ([`keep_end`]).
    kept: HashSet<usize>,
    /// Whether the empty lines of a space that layout measures are kept on
    /// one page ([`whole_space`]), by its draft.
    whole: HashMap<usize, bool>,
}

/// A border and fill that paragraphs carry themselves.
#[derive(Debug, Clone)]
struct Frame {
    borders: Option<ParagraphBorders>,
    shading: Option<Option<Rgb>>,
    /// The block they are of.
    of: Location,
}

/// A table or text box: the drafts right after its mark, up to `end`, are
/// what it holds.
#[derive(Debug)]
struct Container {
    kind: Kind,
    provenance: ProvenanceId,
    /// Its element.
    of: Location,
    /// Its element's name.
    name: String,
}

#[derive(Debug)]
enum Kind {
    Table(table::Grid),
    /// A text box in the line, which grows with its text.
    Boxed {
        look: BoxLook,
        width: Abs,
    },
    /// A text box that the text beside it wraps around.
    Wrapped {
        kind: FloatKind,
        width: Abs,
        height: Abs,
    },
}

/// The walk's state.
fn state<'s, 'a>(cx: &'s mut Cx<'a>) -> &'s mut State<'a> {
    cx.plain.as_deref_mut().expect("an easy-to-edit document")
}

/// What the walk is in, set aside while it is in a story of its own: a
/// cell, a text box or a note.
struct Story<'a> {
    base: usize,
    cell: Option<bool>,
    frame: Option<Frame>,
    number: Option<text::Number<'a>>,
    page_break: bool,
}

/// Starts a story whose blocks are those entered next.
fn story<'a>(cx: &mut Cx<'a>, cell: Option<bool>) -> Story<'a> {
    let base = cx.enclosing.len();
    let state = state(cx);
    Story {
        base: std::mem::replace(&mut state.base, base),
        cell: std::mem::replace(&mut state.cell, cell),
        frame: state.frame.take(),
        number: state.number.take(),
        page_break: std::mem::take(&mut state.page_break),
    }
}

fn leave_story<'a>(cx: &mut Cx<'a>, story: Story<'a>) {
    text::flush_number(cx);
    let state = state(cx);
    state.base = story.base;
    state.cell = story.cell;
    state.frame = story.frame;
    state.number = story.number;
    state.page_break = story.page_break;
}

/// Whether the walk is in the body's own text, where a table or text box
/// may stand: not in a cell, a box or a note.
fn in_body(cx: &Cx<'_>) -> bool {
    cx.cell.1 == 0 && cx.render.floats.open == 0 && !cx.note_style && !cx.notes.boxing()
}

/// Keeps what the body ends with now with what follows it.
fn keep_end(cx: &mut Cx<'_>) {
    if in_body(cx) {
        let end = cx.drafts.len();
        state(cx).kept.insert(end);
    }
}

/// Writes a block and what it holds.
pub(super) fn block<'a>(cx: &mut Cx<'a>, block: &'a TextBlock) {
    // An edit stops the writer between blocks (SPEC §2.3).
    cx.db.unwind_if_revision_cancelled();
    let ends = notes::ends_parent(cx, block);
    if notes::beside(cx, block, ends) {
        return;
    }
    let note = notes::is_margin_note(block) || notes::is_footnote(block);
    let story = note.then(|| story(cx, None));
    let entered = sections::enter(cx, block);
    let first = cx.enclosing.is_empty() || cx.drafts.is_empty();
    let breaks = matches!(
        block.style.value(cx.props, cx.props.builtin("break-before")),
        Some(Value::Keyword(k)) if k.as_str() == "page"
    );
    if breaks && !first && in_body(cx) {
        state(cx).page_break = true;
    }
    cx.enclosing.push(block);
    let place = cx.place;
    match entered.opened() {
        true => cx.place = Default::default(),
        false => cx.place.enter(cx.props, block),
    }
    numbering::enter(cx, block);
    let start = cx.drafts.len();
    inner(cx, block);
    // A trailer below its element stands with what is above it, and in one
    // piece (SPEC §5.1).
    if text::is_part(block, folio_core::style::TRAILER_PART) && in_body(cx) {
        let parent = cx.enclosing.iter().rev().nth(1);
        let alone = parent.is_none_or(|parent| parent.children.len() < 2);
        let end = cx.drafts.len();
        state(cx).kept.extend(start + usize::from(alone)..end);
    }
    numbering::leave(cx, block);
    if (block.part.as_ref()).is_some_and(|p| p.as_str() == folio_core::style::HEADER_PART) {
        let end = cx.drafts.len();
        if let Some(framing) = &mut state(cx).framing
            && framing.at == block.location
            && framing.titled
        {
            framing.title.get_or_insert(end);
        }
    }
    let kept = styles::paragraph_format(cx.props, &block.style).keep_next == Some(true);
    if kept && cx.drafts.len() > start && !styles::loose_term(&cx.enclosing, false) {
        keep_end(cx);
    }
    cx.place = place;
    // The body's walk ends with its root, before any furniture's.
    if cx.enclosing.len() == 1 {
        text::flush_number(cx);
        cx.render.floats.body.get_or_insert(cx.drafts.len());
    }
    cx.enclosing.pop();
    sections::leave(cx, block, entered);
    if let Some(story) = story {
        leave_story(cx, story);
    }
}

fn inner<'a>(cx: &mut Cx<'a>, block: &'a TextBlock) {
    let own = block.part.is_none();
    let space = cx.spaces.get(&(block.location, block.part.clone()));
    let space = space.map(|space| space.kind);
    match space {
        // What is only measured.
        Some(SpaceKind::Measure) => return,
        // What hidden content leaves shows no frame.
        Some(SpaceKind::Hidden) => {
            empty(cx, block, None);
            return;
        }
        _ => {}
    }
    if space.is_none() {
        if matches!(block.table, Some(TableRole::Grid { .. })) {
            let written = match own {
                true => table::one_column(cx, block),
                false => table::beside_number(cx, block),
            };
            if !written {
                table::grid(cx, block);
            }
            return;
        }
        if !own && block.part.as_ref().is_some_and(|p| p.as_str() == "rule") {
            rule(cx, block);
            return;
        }
        if own && instead(cx, block) {
            return;
        }
        if own
            && in_body(cx)
            && let Some(kind @ FloatKind::Wrap { .. }) = drawing::float_kind(cx, block)
            && let Some(size) = laid(cx, block.location)
        {
            let kind = Kind::Wrapped {
                kind,
                width: size.width,
                height: size.height,
            };
            contained(cx, block, kind, size.width, &|cx, block| framed(cx, block));
            return;
        }
    }
    framed(cx, block);
}

/// The size of the box layout gives an instance.
fn laid(cx: &Cx<'_>, location: Location) -> Option<folio_component::Size> {
    let pages = folio_core::layout::pages(cx.db, super::body::settled(cx)).as_ref()?;
    Some(
        drawing::places(pages, &HashSet::from([location]))
            .get(&location)?
            .size,
    )
}

/// A table that frames a block: a row that Word would move to the next page
/// whole for one paragraph kept with the next. The title of a long one has a
/// row of its own, kept with the text below it.
#[derive(Debug, Clone, Copy)]
struct Framing {
    /// The block.
    at: Location,
    /// Whether its title has a row of its own.
    titled: bool,
    /// The number of drafts at the title's end.
    title: Option<usize>,
}

/// What share of a page of its text layout gives the box at `location`, all
/// its slices together; `None` where the build has no such box.
fn page_share(cx: &Cx<'_>, location: Location) -> Option<f64> {
    let pages = folio_core::layout::pages(cx.db, super::body::settled(cx)).as_ref()?;
    let mut share = None;
    for (n, page) in pages.pages.iter().enumerate() {
        if let Some(height) = drawing::height_on(pages, n, location) {
            let body = page.master.body.size.height.to_pt().max(1.0);
            *share.get_or_insert(0.0) += height.to_pt() / body;
        }
    }
    share
}

/// The greatest share of a page that a text box may take, which Word never
/// breaks across pages: its own lines may take more room than Folio's, and
/// the box grows as it is edited.
const MOST_BOXED: f64 = 0.6;
/// The greatest share of a page of a framing table's one row that is kept
/// whole.
const MOST_WHOLE: f64 = 0.4;

/// Whether the empty lines of a block, such as answer space, are kept on one
/// page, by each line but the last being kept with the next. Word draws the
/// rule between two lines at the top of a page that starts between them, so
/// a part's first line would stand at the foot of a page without its rule
/// (#2027). A space too long for that, or one that may break, keeps its
/// first two lines and its last two; `None` where no line is kept.
fn whole_space(cx: &Cx<'_>, block: &TextBlock) -> Option<bool> {
    // Word would keep a cell's whole row with the next.
    if !in_body(cx) {
        return None;
    }
    let space = cx.spaces.get(&(block.location, block.part.clone()));
    let rules = block_box(cx.props, block).rules;
    let breaks = space.is_some_and(|space| space.kind != SpaceKind::Sized)
        || rules.is_some_and(|rules| rules.breakable)
        || cx.space_breakable(block);
    Some(!breaks && is_short(cx, block.location))
}

/// Whether a block takes little enough of a page to be kept on one.
fn is_short(cx: &Cx<'_>, location: Location) -> bool {
    page_share(cx, location).is_none_or(|share| share <= MOST_WHOLE)
}

/// Whether the line `n` of `count` empty ones is kept with the next.
fn keeps_line(whole: Option<bool>, n: usize, count: usize) -> bool {
    whole.is_some_and(|whole| n + 1 < count && (whole || n == 0 || n + 2 == count))
}

/// Keeps the line written last with the next itself, so that all lines of
/// answer space have one style.
fn keep_line(cx: &mut Cx<'_>, kept: bool) {
    if let Some(line) = cx.drafts.last_mut() {
        line.format.keep_next = kept.then_some(true);
    }
}

/// Lists in the export report a property of `block` that has no form here.
fn omit(cx: &mut Cx<'_>, block: &TextBlock, property: &str) {
    let at = cx.id(block.span, block.location);
    cx.omitted.push(folio_ooxml::docx::Omitted {
        property: property.into(),
        element: block.element.to_string(),
        at: Some(at),
    });
}

/// Writes what stands for an element in place of its blocks: its
/// component's own output, its picture or its name. `false` where its
/// blocks are written.
fn instead<'a>(cx: &mut Cx<'a>, block: &'a TextBlock) -> bool {
    if let Some(blocks) = cx.exports.and_then(|e| e.get(&block.location)) {
        templates::export_blocks(cx, blocks, block);
        return true;
    }
    if cx.shaped.contains(&block.location) {
        cx.dynamic(block);
        return true;
    }
    match cx.mapping(&block.location) {
        Some(Mapping::Picture) => templates::picture(cx, block),
        Some(Mapping::Placeholder) => {
            let provenance = cx.id(block.span, block.location);
            let run = Run::new(&format!("[{}]", block.element), provenance);
            let style = style(cx, &block.style, &[]);
            cx.drafts.push(Draft {
                style,
                format: ParagraphFormat::default(),
                items: vec![Item::Inline(Inline::Run(run))],
            });
        }
        mapping
            if mapping.is_none_or(|m| matches!(m, Mapping::Template(_)))
                && templates::nested(block, block.span, false) =>
        {
            omit(cx, block, "template");
            templates::picture(cx, block);
        }
        _ => return false,
    }
    true
}

/// Writes a block with the frame it draws: a rounded one as a text box
/// that grows with its text, one that holds more than text as a table of
/// one cell, any other as the border and fill of its paragraphs.
fn framed<'a>(cx: &mut Cx<'a>, block: &'a TextBlock) {
    let cell = matches!(block.table, Some(TableRole::Cell(_)))
        && !state(cx).loose.contains(&block.location);
    let boxed = drawn_box(cx, block);
    // The document's own box is the page's.
    let root = cx.enclosing.len() == 1;
    let drawn = boxed.background.is_some() || boxed.border != Default::default();
    // Graph paper is a picture of its whole box.
    let pictured =
        boxed.squares.is_some() && (cx.spaces).contains_key(&(block.location, block.part.clone()));
    if cell || root || pictured || !(drawn || block.backdrop.is_some()) {
        if super::backdrop::edges(cx, block).is_some() {
            omit(cx, block, "backdrop");
        }
        content(cx, block);
        return;
    }
    if !drawn {
        // What its backdrop drew around it is left out: its text keeps a
        // style of its own.
        let outer = state(cx).frame.replace(Frame {
            borders: None,
            shading: None,
            of: block.location,
        });
        content(cx, block);
        state(cx).frame = outer;
        return;
    }
    let body = in_body(cx);
    let rounds = rounded::rounds(&boxed);
    // Answer space draws lines of its own, which a border around each
    // paragraph would replace.
    let space =
        boxed.rules.is_some() || (cx.spaces).contains_key(&(block.location, block.part.clone()));
    let (start, end) = cx.place.framed().unwrap_or_default();
    let width = cx.width + cx.place.beside() - points((start + end).max(0) as u32);
    let line = rounded::outline(&boxed);
    if rounds
        && body
        && let Ok(line) = line
        && !rounded::holds_unboxable(block)
        && !holds(cx, block, &|cx, flow| anchors_note(cx, flow))
        && page_share(cx, block.location).is_none_or(|share| share <= MOST_BOXED)
    {
        let size =
            laid(cx, block.location).unwrap_or(folio_component::Size::new(width, Abs::pt(1000.0)));
        let look = rounded::look_of(&boxed, size, line);
        contained(cx, block, Kind::Boxed { look, width }, width, &content);
        return;
    }
    if rounds {
        rounded::square(cx, block);
    }
    if body && (space || holds(cx, block, &|cx, flow| more_than_text(cx, flow))) {
        let indent = u32::try_from(start).unwrap_or(0);
        let mut grid = table::Grid::callout(callout_name(cx, block), &boxed, twips(width), indent);
        grid.whole = page_share(cx, block.location).is_some_and(|share| share <= MOST_WHOLE);
        // Word ends no row with a table without an empty line below it.
        let title = (block.children.iter()).find_map(|child| match child {
            TextFlow::Block(b) if text::is_part(b, folio_core::style::HEADER_PART) => Some(b),
            _ => None,
        });
        let plain = title.is_some_and(|b| !holds(cx, b, &may_be_table));
        let framing = Framing {
            at: block.location,
            titled: plain && !grid.whole,
            title: None,
        };
        let outer = state(cx).framing.replace(framing);
        contained(cx, block, Kind::Table(grid), width, &content);
        state(cx).framing = outer;
        return;
    }
    if cx.notes.boxing()
        && notes::is_margin_note(block)
        && (space || holds(cx, block, &|cx, flow| more_than_text(cx, flow)))
    {
        let grid = table::Grid::callout(callout_name(cx, block), &boxed, twips(width), 0);
        state(cx)
            .note_frames
            .push((block.location, grid, String::new()));
        content(cx, block);
        return;
    }
    let (borders, shading, _) = frame_in(framing_box(cx.props, block, boxed));
    let frame = Frame {
        borders,
        shading,
        of: block.location,
    };
    let outer = state(cx).frame.replace(frame);
    content(cx, block);
    state(cx).frame = outer;
}

/// The box of a block with what its backdrop draws of an ordinary frame: bars
/// along its sides as borders, and one shape around it all, whatever its
/// corners, as its border and fill. What else a backdrop draws is left out.
fn drawn_box(cx: &mut Cx<'_>, block: &TextBlock) -> BlockBox {
    let mut boxed = BlockBox::for_office(&block.style, cx.props, block.span);
    let Some(backdrop) = &block.backdrop else {
        return boxed;
    };
    let line = |color: Color, thickness| Stroke::solid(Paint::Solid(color), thickness);
    if let Some(sides) = super::backdrop::edges(cx, block) {
        let [top, left, bottom, right] = sides.map(|side| {
            side.map(|(thickness, Rgb(r, g, b))| line(Color { r, g, b, a: 255 }, thickness))
        });
        // The bar stands in the padding, as a border does not.
        for (stroke, padding) in [
            (&top, &mut boxed.padding.top),
            (&left, &mut boxed.padding.left),
            (&bottom, &mut boxed.padding.bottom),
            (&right, &mut boxed.padding.right),
        ] {
            if let Some(stroke) = stroke {
                *padding = (*padding - stroke.thickness).max(Abs::zero());
            }
        }
        let border = &mut boxed.border;
        (border.top, border.left) = (top, left);
        (border.bottom, border.right) = (bottom, right);
        return boxed;
    }
    omit(cx, block, "backdrop");
    let around = (backdrop.items.iter()).find(|item| surrounds(&item.geometry));
    if let Some(look) = around.map(|item| &item.look) {
        if boxed.background.is_none() {
            boxed.background = look.fill.filter(|c| c.a > 0).map(Paint::Solid);
        }
        if let Some((color, thickness)) = look.stroke
            && boxed.border == Default::default()
        {
            let side = || Some(line(color, thickness));
            let border = &mut boxed.border;
            (border.top, border.left) = (side(), side());
            (border.bottom, border.right) = (side(), side());
        }
    }
    boxed
}

/// Whether a backdrop's shape goes around the whole box: its bounds are the
/// box's sides, but for less than a line of text.
fn surrounds(geometry: &BoxGeometry<Abs>) -> bool {
    let points: Vec<_> = match geometry {
        BoxGeometry::Rect(from, to) => vec![from, to],
        BoxGeometry::RoundedRect(from, to, _) => vec![from, to],
        BoxGeometry::Polygon(points) => points.iter().collect(),
        BoxGeometry::Path {
            points,
            closed: true,
            ..
        } => points.iter().collect(),
        _ => return false,
    };
    let reaches = |end: f64, x: bool| {
        points.iter().any(|point| {
            let at = if x { &point.0 } else { &point.1 };
            at.ratio.get() == end && at.length.to_pt().abs() < 12.0
        })
    };
    [true, false]
        .into_iter()
        .all(|x| reaches(0.0, x) && reaches(1.0, x))
}

/// What a margin note holds, in the table that frames it if one does.
pub(super) fn in_note_frame(cx: &mut Cx<'_>, note: Location, blocks: Vec<Block>) -> Vec<Block> {
    let frames = &mut state(cx).note_frames;
    let Some(at) = frames.iter().position(|(of, ..)| *of == note) else {
        return blocks;
    };
    let (_, mut grid, style) = frames.swap_remove(at);
    grid.one_cell(0..0, None);
    let mut blocks = Some(blocks);
    let table = grid.table(style, |_| blocks.take().unwrap_or_default());
    vec![Block::Table(table)]
}

/// The name of a framed block's style.
fn callout_name(cx: &Cx<'_>, block: &TextBlock) -> String {
    styles::export_name(cx.props, &block.style).unwrap_or_else(|| text::title(&block.element))
}

/// Whether `found` holds for something in a block.
fn holds(cx: &Cx<'_>, block: &TextBlock, found: &dyn Fn(&Cx<'_>, &TextFlow) -> bool) -> bool {
    (block.children.iter()).any(|flow| {
        found(cx, flow) || matches!(flow, TextFlow::Block(inner) if holds(cx, inner, found))
    }) || block.children.is_empty() && cx.formulas.display(block.location).is_some()
}

/// Whether a paragraph anchors a note.
fn anchors_note(cx: &Cx<'_>, flow: &TextFlow) -> bool {
    matches!(flow, TextFlow::Paragraph(index)
        if !cx.collected.paragraphs[*index].notes.is_empty())
}

/// Whether a block may be written as a table: a grid, or a box.
fn may_be_table(cx: &Cx<'_>, flow: &TextFlow) -> bool {
    let TextFlow::Block(block) = flow else {
        return false;
    };
    let boxed = block_box(cx.props, block);
    block.table.is_some()
        || boxed.rules.is_some()
        || boxed.background.is_some()
        || boxed.border != Default::default()
        || block.backdrop.is_some()
}

/// Whether a block in a frame is more than a paragraph of text, which a
/// border and fill of paragraphs would draw in pieces: a header, a list, a
/// formula, a grid, a space, text set further in or a frame of its own.
fn more_than_text(cx: &Cx<'_>, flow: &TextFlow) -> bool {
    let TextFlow::Block(block) = flow else {
        return false;
    };
    let boxed = block_box(cx.props, block);
    block.table.is_some()
        || (block.part.as_ref()).is_some_and(|p| p.as_str() == folio_core::style::HEADER_PART)
        || block.element.namespace.is_none()
            && matches!(block.element.name.as_str(), "list-item" | "enum-item")
        || cx.formulas.display(block.location).is_some()
        || cx
            .spaces
            .contains_key(&(block.location, block.part.clone()))
        || boxed.rules.is_some()
        || boxed.padding.left != boxed.padding.right
        || boxed.padding.left > Abs::zero()
        || boxed.background.is_some()
        || boxed.border != Default::default()
        || block.backdrop.is_some()
}

/// Writes a block as the content of a table's one cell or a text box, its
/// text `width` wide less the block's padding.
fn contained<'a>(
    cx: &mut Cx<'a>,
    block: &'a TextBlock,
    kind: Kind,
    width: Abs,
    write: &dyn Fn(&mut Cx<'a>, &'a TextBlock),
) {
    let (padded, before, after) = {
        let boxed = block_box(cx.props, block);
        let inset = boxed.inset();
        let padded = match kind {
            Kind::Wrapped { .. } => Abs::zero(),
            _ => inset.left + inset.right,
        };
        (padded, boxed.space_before, boxed.space_after)
    };
    let table = matches!(kind, Kind::Table(_));
    let (index, start) = open(cx, block, kind, (before, after));
    let story = story(cx, None);
    let around = cx.enter_cell(CellEdges::Kept);
    cx.render.floats.open += 1;
    let place = std::mem::take(&mut cx.place);
    let outer = std::mem::replace(&mut cx.width, (width - padded).max(Abs::pt(1.0)));
    write(cx, block);
    text::flush_number(cx);
    cx.width = outer;
    cx.place = place;
    cx.render.floats.open -= 1;
    cx.leave_cell(around);
    leave_story(cx, story);
    close(cx, index);
    if table {
        let end = cx.drafts.len();
        let title = state(cx).framing.and_then(|framing| framing.title);
        table::one_cell(cx, index, start..end, title);
    }
}

/// Starts a table or text box, whose content the drafts from the one
/// returned beside its index are.
fn open(cx: &mut Cx<'_>, block: &TextBlock, kind: Kind, space: (Abs, Abs)) -> (usize, usize) {
    text::flush_number(cx);
    let table = matches!(kind, Kind::Table(_));
    let provenance = cx.id(block.span, block.location);
    let index = cx.tables.plain.len();
    cx.tables.plain.push(usize::MAX);
    let host = match kind {
        // The paragraph a text box stands in, as wide as the text.
        Kind::Boxed { .. } => {
            let twips = |space: Abs| Some(twips(space.max(Abs::zero())));
            let (start, end) = cx.place.framed().unwrap_or_default();
            Some(ParagraphFormat {
                space_before: twips(space.0),
                space_after: twips(space.1),
                indent_start: Some(start),
                indent_end: Some(end),
                ..ParagraphFormat::default()
            })
        }
        _ => None,
    };
    let broken = match &kind {
        Kind::Wrapped { .. } => false,
        _ => std::mem::take(&mut state(cx).page_break),
    };
    let name = text::title(&block.element);
    state(cx).containers.push(Container {
        kind,
        provenance,
        of: block.location,
        name: block.element.name.to_string(),
    });
    // Word breaks no page before a table: the paragraph above it does.
    if broken && table {
        let format = ParagraphFormat {
            page_break_before: Some(true),
            ..ParagraphFormat::default()
        };
        note(
            cx,
            StyleSource::Named(ANSWER_SPACE.into()),
            format,
            0,
            Vec::new(),
        );
    }
    let items = vec![Item::Table(index)];
    match host {
        Some(mut format) => {
            format.page_break_before = broken.then_some(true);
            let source = StyleSource::Named(format!("{name} Box"));
            note(cx, source, format, 0, items);
        }
        None => cx.drafts.push(Draft {
            style: "Normal".into(),
            format: ParagraphFormat::default(),
            items,
        }),
    }
    (index, cx.drafts.len())
}

/// Ends a table or text box.
fn close(cx: &mut Cx<'_>, index: usize) {
    cx.tables.plain[index] = cx.drafts.len();
}

/// Adds a paragraph of no text of its own in the document's look.
fn note(
    cx: &mut Cx<'_>,
    source: StyleSource,
    format: ParagraphFormat,
    mask: styles::Mask,
    items: Vec<Item>,
) {
    let run = styles::run_format(cx.props, &cx.collected.root.style, &cx.refs);
    note_in(cx, (source, run), format, mask, items);
}

/// Adds a paragraph in a style of the character formatting `run`.
fn note_in(
    cx: &mut Cx<'_>,
    (source, run): (StyleSource, folio_ooxml::docx::RunFormat),
    format: ParagraphFormat,
    mask: styles::Mask,
    items: Vec<Item>,
) {
    let style = state(cx).uses.note(Use {
        source,
        run,
        format,
        mask,
    });
    cx.drafts.push(Draft {
        style,
        format: ParagraphFormat::default(),
        items,
    });
}

/// Writes what a block holds.
fn content<'a>(cx: &mut Cx<'a>, block: &'a TextBlock) {
    let own = block.part.is_none();
    if cx
        .spaces
        .contains_key(&(block.location, block.part.clone()))
    {
        let boxed = block_box(cx.props, block);
        if boxed.squares.is_some() {
            templates::picture(cx, block);
        } else if !ruled(cx, block, &boxed) {
            empty(cx, block, None);
        }
        return;
    }
    // An outline or figure list as a `TOC` field, whose entries carry no
    // comments: Word makes them again.
    if own {
        let suspended = std::mem::replace(&mut cx.comments.suspended, true);
        let start = cx.drafts.len();
        let contents = super::fields::contents(cx, block);
        cx.comments.suspended = suspended;
        if contents {
            if std::mem::take(&mut state(cx).page_break) {
                match cx.drafts.get_mut(start) {
                    Some(draft) => draft.format.page_break_before = Some(true),
                    None => state(cx).page_break = true,
                }
            }
            return;
        }
    }
    let place = cx.place;
    // A component's item without a gutter of its own is a level of Word's
    // lists further in.
    if own
        && block.element.namespace.is_some()
        && folio_core::layout::hanging(&block.style, cx.props).is_none()
        && numbering::is_item(cx, block)
    {
        cx.place.deeper();
    }
    let first = cx.drafts.len();
    for child in &block.children {
        match child {
            TextFlow::Paragraph(index) => text(cx, *index),
            TextFlow::Block(child) => self::block(cx, child),
        }
    }
    cx.place = place;
    if own && let Some(math) = cx.formulas.display(block.location) {
        text::display(cx, math, block);
    }
    let boxed = block_box(cx.props, block);
    // Text over the lines of its space stands without them.
    if cx.drafts.len() > first && boxed.overlay {
        if boxed.squares.is_some() {
            omit(cx, block, "background-grid");
        } else if boxed.rules.as_ref().is_some_and(|r| r.stroke.is_some()) {
            omit(cx, block, "rule-lines");
        }
    }
    // The room of a sized block with nothing in it.
    if cx.drafts.len() == first
        && !ruled(cx, block, &boxed)
        && let height = boxed.min_height
        && height > Abs::zero()
        && !matches!(block.table, Some(TableRole::Cell(_)))
    {
        empty(cx, block, Some(height));
    }
}

/// Writes the ruled lines of a block with `rule-lines`: a paragraph for
/// each, so that Enter adds one. `false` for a block without any.
fn ruled(cx: &mut Cx<'_>, block: &TextBlock, boxed: &BlockBox) -> bool {
    let Some(rules) = &boxed.rules else {
        return false;
    };
    let Some(stroke) = &rules.stroke else {
        // Lines that are not drawn are open space.
        empty(cx, block, Some(rules.spacing * rules.count as f64));
        return true;
    };
    // Where no table can frame them, such as in a cell.
    if state(cx)
        .frame
        .as_ref()
        .is_some_and(|f| f.borders.is_some())
    {
        omit(cx, block, "border");
    }
    let shading = state(cx).frame.as_ref().and_then(|f| f.shading);
    text::flush_number(cx);
    let (start, end) = cx.place.text();
    let border = Rule {
        between: 1,
        space: 1,
        ..Rule::new(stroke_border(stroke))
    };
    let whole = whole_space(cx, block);
    for n in 0..rules.count {
        let page = std::mem::take(&mut state(cx).page_break);
        let format = ParagraphFormat {
            page_break_before: page.then_some(true),
            line_exact: Some(twips(rules.spacing)),
            border_bottom: Some(border),
            shading,
            indent_start: Some(start),
            indent_end: Some(end),
            ..ParagraphFormat::default()
        };
        note(
            cx,
            StyleSource::Named(ANSWER_LINE.into()),
            format,
            0,
            Vec::new(),
        );
        keep_line(cx, keeps_line(whole, n, rules.count));
    }
    true
}

/// Writes the space a block keeps as empty paragraphs: as many as fill
/// `height`, or what layout gives the space, which is known once the
/// document is laid out.
fn empty(cx: &mut Cx<'_>, block: &TextBlock, height: Option<Abs>) {
    text::flush_number(cx);
    let (start, end) = cx.place.text();
    let items = || match height {
        Some(_) => Vec::new(),
        None => vec![Item::Space {
            location: block.location,
            part: block.part.clone(),
        }],
    };
    let count = height.map_or(1, |height| lines_in(cx, height));
    let whole = whole_space(cx, block);
    if let Some(whole) = whole.filter(|_| height.is_none()) {
        let at = cx.drafts.len();
        state(cx).whole.insert(at, whole);
    }
    for n in 0..count {
        let page = std::mem::take(&mut state(cx).page_break);
        let frame = state(cx).frame.clone();
        let (start, end) = match frame {
            Some(_) => cx.place.in_frame(),
            None => (start, end),
        };
        let format = ParagraphFormat {
            page_break_before: page.then_some(true),
            indent_start: Some(start),
            indent_end: Some(end),
            borders: frame.as_ref().and_then(|f| f.borders),
            shading: frame.and_then(|f| f.shading),
            ..ParagraphFormat::default()
        };
        note(
            cx,
            StyleSource::Named(ANSWER_SPACE.into()),
            format,
            0,
            items(),
        );
        keep_line(cx, keeps_line(whole, n, count));
    }
}

/// How many empty paragraphs fill `height`, at least one.
fn lines_in(cx: &Cx<'_>, height: Abs) -> usize {
    let line = styles::line_height(cx.props, &cx.collected.root.style, cx.faces);
    let line = match line.at_least() {
        folio_ooxml::docx::LineHeight::AtLeast(height) => f64::from(height) / 20.0,
        _ => 14.0,
    };
    (height.to_pt() / line.max(1.0)).round().clamp(1.0, 500.0) as usize
}

/// A template's `rule`: an empty paragraph with a line below it.
fn rule(cx: &mut Cx<'_>, block: &TextBlock) {
    let boxed = BlockBox::for_office(&block.style, cx.props, block.span);
    let stroke = boxed.border.top.as_ref().or(boxed.border.bottom.as_ref());
    let Some(stroke) = stroke else { return };
    let (mut above, mut below) = (boxed.space_before, boxed.space_after);
    // The rule of a trailer shares the spaces of the blocks it starts or
    // ends, up to its element, as their margins collapse in layout.
    if templates::in_trailer(cx) {
        let element = (cx.enclosing.iter()).rposition(|b| b.part.is_none());
        let mut from = element.unwrap_or(0);
        // In a cell, those of the blocks in it.
        if let Some(plain) = cx.plain.as_ref().filter(|plain| plain.cell.is_some()) {
            from = from.max(plain.base);
        }
        for around in cx.enclosing.iter().skip(from) {
            let boxed = BlockBox::for_office(&around.style, cx.props, around.span);
            if at_edge(cx.props, around, false, block) {
                above = above.max(boxed.space_before);
            }
            if at_edge(cx.props, around, true, block) {
                below = below.max(boxed.space_after);
            }
        }
    }
    let (start, end) = cx.place.around().text();
    let page = std::mem::take(&mut state(cx).page_break);
    let format = ParagraphFormat {
        page_break_before: page.then_some(true),
        space_before: Some(twips(above.max(Abs::zero()))),
        space_after: Some(twips(below.max(Abs::zero()))),
        border_bottom: Some(Rule::new(stroke_border(stroke))),
        indent_start: Some(start),
        indent_end: Some(end),
        ..ParagraphFormat::default()
    };
    note(cx, StyleSource::Named("Line".into()), format, 0, Vec::new());
}

/// The lines of a computed style as Word offers them: a multiple of single
/// spacing, or a least height where a `line-height` sets one.
fn line(cx: &Cx<'_>, style: &ComputedStyle) -> folio_ooxml::docx::LineHeight {
    use folio_ooxml::docx::LineHeight;
    let line = styles::line_height(cx.props, style, cx.faces);
    if line.exact() {
        return line.at_least();
    }
    match line.multiple() {
        // In steps of 0.05 of a line.
        Some(LineHeight::Multiple(lines)) => LineHeight::Multiple((lines + 6) / 12 * 12),
        _ => LineHeight::Multiple(240),
    }
}

/// The drafts of a container's content.
fn content_of(cx: &Cx<'_>, mark: usize, index: usize) -> Range<usize> {
    mark + 1..cx.tables.end(index).unwrap_or(mark + 1)
}
