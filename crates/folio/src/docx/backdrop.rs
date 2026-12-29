//! Block decorations in Word (SPEC §5.3, §11.2): an element's backdrop as
//! a group of shapes behind its text, which stays paragraphs or the
//! one-cell table of a header and a body.
//!
//! Each slice of the element's box that Folio's layout sets on a page is a
//! group of its own, sized as layout sets the slice and holding what the
//! backdrop draws in it (`backdrop-break: clone`, §5.3), or with `slice`
//! its primitives the slice holds whole, those a break cuts a picture of
//! their parts beside it, anchored behind
//! the text (`behindDoc`, no wrap) at the slice's first paragraph: the
//! element's first, or the first of its paragraphs that starts on the
//! slice's page; around a one-cell table, in its cell. A later slice alone
//! at the top of its page is placed from the top of the page's body, and
//! anchored in the middle of the text it holds, inside a paragraph where
//! none starts on the page: Word draws it on the page of that text (#1727).
//!
//! Where it stands down the page is the one choice that #1142's probes in
//! Word settled ([`ANCHORING`]): from its paragraph, so that it moves with
//! its text where Word sets the paragraph elsewhere (the first slice up by
//! the element's top border and padding, a later one from the top of the
//! first paragraph that starts on its page less how far below the slice's
//! top layout sets it, over what goes on from the page before), rather
//! than every slice on its
//! page as layout sets it, which holds only where Word paginates as Folio
//! does. Either way Word neither grows nor shrinks a group, so a block
//! that Word sets taller or shorter than Folio's layout does keeps a
//! backdrop of Folio's size. So its frame follows Folio's pages, which
//! the export report says of each decorated element (D-1241-1).
//!
//! A block's own grid (`background-grid`, §7.2) goes the same way, a shape
//! for each level whose lines end at the slice's breaks, over the
//! background and below the borders; behind the room an answer space
//! keeps, which Word sets as one line, it is one group.
//!
//! The element's background is a rectangle at the back of each group, not
//! shading, which Word draws over a group behind the text; and a backdrop
//! of only rectangles along the box's edges is no group but the element's
//! borders ([`edges`]), its background then shading (#1228).

use std::collections::HashMap;
use std::ops::Range;

use ecow::EcoVec;
use folio_component::{Abs, Fragment, FragmentItem, Location, Paint, Point, Size};
use folio_core::layout::resolved::ResolvedDrawing;
use folio_core::layout::{BlockBox, Pages};
use folio_core::style::Properties;
use folio_core::text::{BackdropItem, TextBackdrop, TextBlock, TextFlow};
use folio_ooxml::content::{EMU_PER_PT, Picture};
use folio_ooxml::docx::dotx::{Dotx, DotxStyleKind};
use folio_ooxml::docx::drawing::{
    Anchored, Distance, Floated, InlineDrawing, Position, Relative, Wrap,
};
use folio_ooxml::docx::{Block, FrameSide, Inline, Paragraph, ParagraphFormat, ParagraphStyle};
use folio_ooxml::provenance::ProvenanceId;
use folio_ooxml::shapes;
use folio_syntax::Span;

use super::Cx;
use super::body::{Draft, Item, frame_of, in_effect};
use crate::office_shapes::emu;

/// How a slice's group is placed down the page.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
enum Anchoring {
    /// Each slice from the top of the paragraph it is anchored at, the
    /// first less the element's top border and padding.
    Paragraph,
    /// Every slice on its page, where layout sets it.
    #[allow(
        dead_code,
        reason = "the other choice of the switch, which #1142's probes turned down"
    )]
    Page,
}

/// The choice #1142's Word probe confirmed: Word keeps a group placed from
/// its paragraph on that paragraph when it paginates otherwise than Folio
/// (three paragraphs inserted before a decorated block move its group
/// with it, within 0.5pt; `tests/office/README.md`), as SPEC §11.2 chose.
const ANCHORING: Anchoring = Anchoring::Paragraph;

/// An element with a backdrop the walk wrote, with the drafts it made.
#[derive(Debug)]
pub(super) struct Decorated<'a> {
    pub(super) block: &'a TextBlock,
    pub(super) drafts: Range<usize>,
}

/// A side of a block's box that a rectangle of its backdrop draws along:
/// the rectangle's thickness across the side and its colour.
pub(super) type Edge = Option<(Abs, folio_ooxml::theme::Rgb)>;

/// The sides of a block's box its backdrop draws as Word borders (SPEC
/// §11.2): a backdrop of only rectangles, each filled with an opaque
/// colour and with no line, lying along one side of the box from corner
/// to corner, inside it, as thick as a Word border can be (a whole number
/// of eighths of a point, from a quarter to twelve points), each side
/// once, on an element with no borders of its own whose frame Word writes
/// whole ([`super::templates::bordered`]). Read from the
/// backdrop's geometry in ratios of the box and lengths, so it holds
/// whatever size layout gives the box. Top, left, bottom, right.
pub(super) fn edges(cx: &Cx<'_>, block: &TextBlock) -> Option<[Edge; 4]> {
    use folio_core::style::{BoxGeometry, BoxLen};
    let drawn = block.backdrop.as_ref()?;
    if drawn.items.is_empty() || block.part.is_some() || !super::templates::bordered(cx, block) {
        return None;
    }
    let boxed = BlockBox::for_office(&block.style, cx.props, block.span);
    let own = &boxed.border;
    if own.top.is_some() || own.left.is_some() || own.bottom.is_some() || own.right.is_some() {
        return None;
    }
    // A length at `ratio` of a side plus `length` points.
    let at = |l: &BoxLen<Abs>, ratio: f64| l.ratio.get() == ratio;
    // The two ends of a span along an axis, in order: from one corner to
    // the other, or a band of a thickness at one end.
    let full = |a: &BoxLen<Abs>, b: &BoxLen<Abs>| {
        let (a, b) = if a.ratio.get() <= b.ratio.get() {
            (a, b)
        } else {
            (b, a)
        };
        at(a, 0.0) && a.length == Abs::zero() && at(b, 1.0) && b.length == Abs::zero()
    };
    // The thickness of a band at the start of an axis (`end` 0) or its
    // end (`end` 1): one bound at the end itself, the other the
    // thickness in from it.
    let band = |a: &BoxLen<Abs>, b: &BoxLen<Abs>, end: f64| {
        let flush = |l: &BoxLen<Abs>| at(l, end) && l.length == Abs::zero();
        let inner = match (flush(a), flush(b)) {
            (true, false) => b,
            (false, true) => a,
            _ => return None,
        };
        if !at(inner, end) {
            return None;
        }
        let t = if end == 0.0 {
            inner.length
        } else {
            -inner.length
        };
        let eighths = t.to_pt() * 8.0;
        ((2.0..=96.0).contains(&eighths.round()) && (eighths - eighths.round()).abs() < 1e-6)
            .then_some(t)
    };
    let mut sides: [Edge; 4] = [None; 4];
    for item in &drawn.items {
        let look = &item.look;
        let fill = look.fill.filter(|c| c.a == 255)?;
        if item.element.namespace.is_some()
            || item.element.name.as_str() != "shape"
            || look.stroke.is_some()
            || look.hatch.is_some()
            || look.symbol.is_some()
        {
            return None;
        }
        let BoxGeometry::Rect((x0, y0), (x1, y1)) = &item.geometry else {
            return None;
        };
        // `y` goes up from the foot: the top is at ratio 1.
        let side = if full(y0, y1) {
            match (band(x0, x1, 0.0), band(x0, x1, 1.0)) {
                (Some(t), _) => (1, t),
                (_, Some(t)) => (3, t),
                _ => return None,
            }
        } else if full(x0, x1) {
            match (band(y0, y1, 1.0), band(y0, y1, 0.0)) {
                (Some(t), _) => (0, t),
                (_, Some(t)) => (2, t),
                _ => return None,
            }
        } else {
            return None;
        };
        if sides[side.0].is_some() {
            return None;
        }
        sides[side.0] = Some((side.1, folio_ooxml::theme::Rgb(fill.r, fill.g, fill.b)));
    }
    Some(sides)
}

/// Where an element's backdrop goes in Word, decided before the element
/// is written, as the background of one Word anchors is a shape at the
/// back of the backdrop's group rather than shading.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub(super) enum Placement {
    /// It has none, or it is not a group: its element's borders
    /// ([`edges`]), or a component's own output.
    None,
    /// In a float's or a note's text box, or a table's cell, where Word
    /// anchors no drawing of its own: left out with a warning, unless the
    /// element is written as a picture of its box, which shows it.
    Boxed,
    /// Anchored behind the element's text in the body's flow.
    Anchored,
}

/// Where Word puts an element's backdrop ([`Placement`]).
pub(super) fn placement(cx: &Cx<'_>, block: &TextBlock) -> Placement {
    // A rounded block's corners drawn behind its text are a group as a
    // backdrop is ([`super::rounded`]), whether or not it has one.
    // But one Word breaks across pages itself has no backdrop, and Word
    // draws its background.
    if cx.flowing.contains_key(&block.location) {
        return Placement::None;
    }
    // So is the frame of one that holds a display formula or ruled lines
    // ([`super::framing`]).
    let rounded = block.part.is_none() && cx.behind.contains(&block.location)
        || super::framing::drawn(cx, block);
    if !rounded && (block.part.is_some() || block.backdrop.is_none() || edges(cx, block).is_some())
    {
        return Placement::None;
    }
    if cx.exports.is_some_and(|e| e.get(&block.location).is_some()) {
        return Placement::None;
    }
    let boxed = super::drawing::out_of_flow(cx, block).is_some()
        || cx.render.floats.open > 0
        || !cx.render.cells.is_empty()
        || cx.note_style
        || cx.enclosing.iter().any(|b| {
            super::notes::is_margin_note(b)
                || b.element.namespace.is_none() && b.element.name.as_str() == "footnote"
        });
    match boxed {
        true => Placement::Boxed,
        false => Placement::Anchored,
    }
}

/// Notes an element written from `start` on whose backdrop Word anchors
/// ([`placement`]), unless it is written as a picture of its box, which
/// shows its backdrop; and warns, once per build, of one left out of a
/// text box or a cell.
pub(super) fn note<'a>(cx: &mut Cx<'a>, block: &'a TextBlock, start: usize, placed: Placement) {
    // A part's own grid: Word frames the parts of an element with it, and
    // no group stands behind one alone.
    if block.part.is_some() && block.backdrop.is_some() {
        let at = Some(cx.id(block.span, block.location));
        cx.omitted.push(folio_ooxml::docx::Omitted {
            property: "background-grid".into(),
            element: block.element.to_string(),
            at,
        });
    }
    if placed == Placement::None {
        return;
    }
    let end = cx.drafts.len();
    // Written as a picture of its box, as a dynamic element with a backdrop is.
    let pictured = cx.drafts[start..end].iter().any(|d| {
        d.items.iter().any(|i| {
            matches!(i, Item::Laid { location, .. } | Item::Dynamic(location, _)
                    if *location == block.location)
        })
    });
    if pictured {
        return;
    }
    if placed == Placement::Boxed {
        cx.warn_once(
            "backdrop-boxed",
            block.span,
            "Word anchors no drawing in a float, a note or a table's cell, so this element's \
             backdrop is left out of the Word file",
        );
        return;
    }
    if end > start {
        cx.backdrops.push(Decorated {
            block,
            drafts: start..end,
        });
    }
}

/// Warns, once per build, of a backdrop's slice left out of the Word file,
/// with the element's background drawn with it: where layout sets no box
/// for the element, or the slice's picture, its group's fallback, cannot
/// be made.
fn skipped(cx: &mut Cx<'_>, block: &TextBlock) {
    cx.warn_once(
        "backdrop-skipped",
        block.span,
        "a part of this element's backdrop cannot be written to the Word file, so it is left out, \
         with the background drawn with it",
    );
}

/// The slices of each wanted element's box, in order: each its page,
/// where its top-left corner stands on the page, and its fragment. Each
/// outermost fragment of a box is a slice: one a page, or one a region
/// where a layout container sets it in several, such as columns.
pub(super) fn slices<'p>(
    pages: &'p Pages,
    wanted: &[Location],
) -> HashMap<Location, Vec<(usize, Point, &'p Fragment)>> {
    fn walk<'p>(
        fragment: &'p Fragment,
        at: Point,
        page: usize,
        wanted: &[Location],
        out: &mut HashMap<Location, Vec<(usize, Point, &'p Fragment)>>,
    ) {
        if fragment.artifact {
            return;
        }
        let location = fragment.location();
        if wanted.contains(&location) {
            out.entry(location).or_default().push((page, at, fragment));
            return;
        }
        for (offset, item) in &fragment.items {
            if let FragmentItem::Group(group) = item {
                walk(group, at + *offset, page, wanted, out);
            }
        }
    }
    let mut out = HashMap::new();
    for (index, page) in pages.pages.iter().enumerate() {
        walk(&page.fragment, Point::zero(), index, wanted, &mut out);
    }
    out
}

/// How much more room Word leaves above the first line of text that `page`
/// has of the element of drafts `range`, broken across pages, than Folio,
/// which drops half the leading of a line at the top of a page (D-1780-1):
/// all of it above lines at least as high as Folio's, and none above a
/// multiple of single spacing. At the element's own start (`first`), where
/// the margin of its cell or its frame's edge makes up for the side Word
/// sets it on, the half that Folio drops. An exact line has as much more
/// above its text as Word sets that lower, twice which is its `extra`.
/// Where a box holds the line inside padding or a border (`held`), Folio
/// keeps that half too (D-1166-1).
fn page_leading(
    (cx, made): (&Cx<'_>, &super::styles::Made),
    drafts: &[Draft],
    pages: &Pages,
    paragraphs: &HashMap<usize, usize>,
    (range, page, first): (&Range<usize>, usize, bool),
    held: impl Fn(usize) -> bool,
) -> Abs {
    let on_page = |d: &usize| {
        let paragraph = paragraphs.get(d);
        let lines = &pages.pages[page].lines;
        paragraph.is_some() && lines.iter().any(|l| Some(&l.paragraph) == paragraph)
    };
    let Some(draft) = range.clone().find(on_page) else {
        return Abs::zero();
    };
    let style = &drafts[draft].style;
    let leading = cx.styles.extra(style);
    let starts = |p: &usize| {
        let lines = &pages.pages[page].lines;
        held(*p) && lines.iter().any(|l| l.paragraph == *p && l.line == 0)
    };
    let kept = paragraphs.get(&draft).is_some_and(starts);
    let lower = leading / 2;
    super::styles::points(match cx.styles.dropped(style) {
        Some(dropped) => {
            let dropped = if kept { 0 } else { dropped };
            dropped + if first { 0 } else { lower }
        }
        None => match (first, made.spaced_below(style)) {
            (true, _) if kept => 0,
            (true, _) => lower,
            (false, false) if kept => leading - lower,
            (false, false) => leading,
            (false, true) => 0,
        },
    })
}

/// Whether the padding or border of `block`, or of a block in it, stands
/// above the first line of `paragraph` where that starts a page, and so
/// holds the leading there.
fn held_in(props: &Properties, block: &TextBlock, paragraph: usize) -> bool {
    /// Whether `paragraph` starts `block`, and whether such an inset is
    /// between the two.
    fn starts(props: &Properties, block: &TextBlock, paragraph: usize) -> Option<bool> {
        let boxed = BlockBox::for_office(&block.style, props, block.span);
        let inset = boxed.padding.top > Abs::zero() || boxed.border.top.is_some();
        match block.children.first()? {
            TextFlow::Paragraph(p) => (*p == paragraph).then_some(inset),
            TextFlow::Block(child) => starts(props, child, paragraph).map(|held| held || inset),
        }
    }
    starts(props, block, paragraph).unwrap_or_else(|| {
        (block.children.iter()).any(|child| match child {
            TextFlow::Block(child) => held_in(props, child, paragraph),
            TextFlow::Paragraph(_) => false,
        })
    })
}

/// Anchors each noted element's backdrop at its drafts, as the module
/// docs say; `floats` holds the text boxes, and the paragraph of the text
/// stage each draft of the body was made from.
pub(super) fn anchor(
    cx: &mut Cx<'_>,
    drafts: &mut [Draft],
    pages: &Pages,
    floats: &super::drawing::Floats,
    made: &super::styles::Made,
) {
    let written = Written {
        pages,
        floats,
        made,
    };
    let decorated = std::mem::take(&mut cx.backdrops);
    let wanted: Vec<Location> = decorated.iter().map(|d| d.block.location).collect();
    let all = slices(pages, &wanted);
    for element in decorated {
        let block = element.block;
        // A rounded block's corners are drawn behind its text with its
        // backdrop, or alone ([`super::rounded`]), and so is the frame of
        // one that holds a display formula ([`super::framing`]).
        let drawn_frame = super::framing::drawn(cx, block);
        let rounded = cx.behind.contains(&block.location) || drawn_frame;
        if block.backdrop.is_none() && !rounded {
            continue;
        }
        let Some(laid) = all.get(&block.location) else {
            skipped(cx, block);
            continue;
        };
        let element = Element::new(cx, drafts, written, element, laid, (rounded, drawn_frame));
        // Each slice after the first is anchored after the one before.
        let mut after = element.range.start;
        let mut above = Abs::zero();
        // Whether a slice of it is anchored, which the export report says
        // follows Folio's pages (D-1241-1).
        let mut framed = false;
        for k in 0..element.laid.len() {
            let mut slice = element.slice(k, above);
            above += slice.size.height;
            let Some(spot) = element.spot(cx, drafts, &slice, after) else {
                element.unanchored(cx, &slice);
                continue;
            };
            after = spot.after;
            element.reach_down(&mut slice, &spot);
            framed |= element.anchor(cx, drafts, &slice, &spot);
        }
        if framed {
            cx.from_pages
                .push((block.element.name.to_string(), element.id));
        }
    }
}

/// What the document's backdrops are anchored by: its pages as Folio lays
/// them out, its text boxes and its styles.
#[derive(Clone, Copy)]
struct Written<'p> {
    pages: &'p Pages,
    floats: &'p super::drawing::Floats,
    made: &'p super::styles::Made,
}

/// A slice of an element's box: its page, where its top-left corner stands
/// there, and its fragment ([`slices`]).
type Laid<'p> = (usize, Point, &'p Fragment);

/// An element whose backdrop is anchored, and what holds for all its slices.
struct Element<'p> {
    block: &'p TextBlock,
    /// Its drafts.
    range: Range<usize>,
    written: Written<'p>,
    /// Its slices as Word has them: one, of an answer space Word sets whole.
    laid: &'p [Laid<'p>],
    /// The height of each of them ([`slice_heights`]).
    heights: Vec<Abs>,
    /// The size of all the slices layout sets, stacked.
    stacked: Size,
    /// Whether layout sets in several slices what Word sets in this one.
    joined: bool,
    /// Whether each slice draws its part of the backdrop fitted to the
    /// slices stacked (`backdrop-break: slice`), cut at the breaks: the
    /// primitives a slice holds whole are shapes, those a break cuts, which
    /// Word cannot cut, a picture of their parts. A stack too tall draws each
    /// slice whole, as layout does.
    sliced: bool,
    boxed: BlockBox,
    /// The block's own grid, below its borders.
    grid: Option<TextBackdrop>,
    /// What its template draws, above them.
    drawn: TextBackdrop,
    /// Whether shapes draw its background and borders.
    rounded: bool,
    /// Whether they draw the frame of one that holds a display formula.
    drawn_frame: bool,
    /// Whether it is a one-cell table.
    in_cell: bool,
    /// The top margin of that table's body, which Word sets at the top of
    /// each page the cell goes on to.
    cell_top: Abs,
    /// Whether it holds only kept space.
    rooms: bool,
    /// Its drafts whose paragraphs hold no anchored drawings ([`unheld`]).
    away: Vec<usize>,
    /// The drafts in the cells of the tables it holds.
    celled: Vec<Range<usize>>,
    /// The ruled lines of its own that each slice holds.
    ruled: Vec<Range<usize>>,
    id: ProvenanceId,
    /// The name of its drawings.
    name: String,
}

/// A slice of an [`Element`] whose drawings are anchored.
struct Slice<'p> {
    /// Which it is of the element's.
    k: usize,
    /// Whether it is the first and the last.
    ends: (bool, bool),
    page: usize,
    /// Where it stands on its page.
    at: Point,
    fragment: &'p Fragment,
    size: Size,
    /// How far down the slices stacked it starts.
    offset: Abs,
    /// Whether it is a later slice that starts its page's body, the only one
    /// on the page: placed from the body's top, wherever Word breaks the
    /// lines that stand on the page (#1727).
    at_top: bool,
    /// The ruled lines of its own the slice holds.
    lines: Range<usize>,
}

/// Where the drawings of a slice are anchored.
struct Spot {
    /// The draft of the paragraph.
    draft: usize,
    stands: Stands,
    /// The draft after which the next slice is anchored.
    after: usize,
}

/// How a paragraph that holds a slice's drawings stands to the slice.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stands {
    /// It starts in it, and the slice is placed from it.
    Starts,
    /// The slice is placed from the top of its page's body, and anchored in
    /// this line of the paragraph.
    Line(usize),
    /// It is outside the element, on the page of the slice.
    Beside,
}

/// What an [`Element`] draws in a slice.
struct Drawing {
    /// Its backdrop resolved for the slice, the primitives a break cuts
    /// aside, and where its origin stands in the slice.
    resolved: ResolvedDrawing,
    origin: Point,
    /// The primitives a break cuts, which a picture draws.
    cut: Vec<(Span, Location)>,
    /// A rounded block's own box as Folio draws it in the slice: its
    /// background and borders, and its header's.
    decorations: Vec<(Point, folio_component::Shape)>,
    /// The lines of its grid, inside the corners the block is drawn with.
    lines: Vec<shapes::Item>,
    radii: folio_draw::Radii,
}

/// The element whose space a draft keeps.
fn space(draft: &Draft) -> Option<Location> {
    draft.items.iter().find_map(|i| match i {
        Item::Space { location, .. } => Some(*location),
        _ => None,
    })
}

/// The table whose mark a draft is.
fn table_at(drafts: &[Draft], at: usize) -> Option<usize> {
    match drafts.get(at)?.items.as_slice() {
        [Item::Table(table)] => Some(*table),
        _ => None,
    }
}

/// The drafts of `range`, an element's, whose paragraphs hold no anchored
/// drawings: those in a text box inside it, a note or the row of an item that
/// is a formula.
fn unheld(cx: &Cx<'_>, floats: &super::drawing::Floats, range: &Range<usize>) -> Vec<usize> {
    let boxed_in: Vec<&Range<usize>> = (floats.list.iter())
        .map(|f| &f.drafts)
        .filter(|f| f.start >= range.start && f.end <= range.end && *f != range)
        .collect();
    (range.clone())
        .filter(|d| {
            cx.notes.holds(*d)
                || boxed_in.iter().any(|f| f.contains(d))
                || super::tables::in_item(cx, *d)
        })
        .collect()
}

/// How tall Word's groups of the slices `laid` of `block`, whose drafts are
/// `range`, are: taller than the slices by what Word leaves above the first
/// line of a page and Folio does not, but for kept space (`rooms`).
fn slice_heights(
    cx: &Cx<'_>,
    drafts: &[Draft],
    written: Written<'_>,
    laid: &[Laid<'_>],
    (block, range): (&TextBlock, &Range<usize>),
    rooms: bool,
) -> Vec<Abs> {
    let Written {
        pages,
        floats,
        made,
    } = written;
    (laid.iter().enumerate())
        .map(|(k, &(page, at, slice))| {
            let height = slice.size.height;
            let body = pages.pages[page].master.body;
            let starts = (at.y - body.origin.y).to_pt().abs() < 0.01;
            let more = match laid.len() > 1 && !rooms && starts {
                true => {
                    let on = (range, page, k == 0);
                    page_leading((cx, made), drafts, pages, &floats.paragraphs, on, |p| {
                        held_in(cx.props, block, p)
                    })
                }
                false => Abs::zero(),
            };
            height.max((height + more).min(body.size.height))
        })
        .collect()
}

impl<'p> Element<'p> {
    /// The element `decorated`, set in the slices `laid`. Shapes draw the
    /// background and borders of one that is `rounded`, and the frame of one
    /// that holds a display formula where `drawn_frame`.
    fn new(
        cx: &mut Cx<'_>,
        drafts: &[Draft],
        written: Written<'p>,
        decorated: Decorated<'p>,
        laid: &'p [Laid<'p>],
        (rounded, drawn_frame): (bool, bool),
    ) -> Self {
        let Decorated {
            block,
            drafts: range,
        } = decorated;
        let (grid, drawn) = block.backdrop.as_ref().map_or((None, None), |b| b.layers());
        let drawn = drawn.unwrap_or(TextBackdrop {
            items: EcoVec::new(),
            slice: block.backdrop.as_ref().is_some_and(|b| b.slice),
        });
        // An element shown with a header and a body is a one-cell table:
        // its first draft marks the table, the next its cell's first
        // paragraph.
        // So is a rounded block drawn behind its text, with or without one,
        // and an answer over its space ([`super::overlay`]).
        let table = table_at(drafts, range.start).filter(|_| {
            rounded
                || cx.framing.contains(&block.location)
                || super::templates::template_header(block).is_some()
        });
        let in_cell = table.is_some();
        // An answer space: Word sets the room it keeps as one line, which
        // no page breaks, so its slices are one box there. A block of
        // several spaces has a paragraph for each, between which Word's
        // pages can break: its box is one only where Folio's is.
        let room = |d: &Draft| d.items.iter().any(|i| matches!(i, Item::Space { .. }));
        // The mark of its own one-cell table is none of what it holds.
        let kept = drafts
            .get(range.start + usize::from(in_cell)..range.end)
            .unwrap_or_default();
        let rooms = !kept.is_empty() && kept.iter().all(room);
        let whole_room = rooms && (kept.len() == 1 || laid.len() == 1);
        let boxed = BlockBox::for_office(&block.style, cx.props, block.span);
        let away = unheld(cx, written.floats, &range);
        let id = cx.id(block.span, block.location);
        let heights = slice_heights(cx, drafts, written, laid, (block, &range), rooms);
        let stacked = Size::new(
            laid.iter()
                .map(|(_, _, slice)| slice.size.width)
                .fold(Abs::zero(), Abs::max),
            heights
                .iter()
                .fold(Abs::zero(), |sum, height| sum + *height),
        );
        let sliced = drawn.slice
            && laid.len() > 1
            && !whole_room
            && stacked.height.to_pt() <= folio_core::layout::MAX_BACKDROP_STACK;
        let joined = whole_room && laid.len() > 1;
        let laid = match joined {
            true => &laid[..1],
            false => laid,
        };
        // The padding of a block broken across pages, drawn once, but on a
        // baseline grid, whose rows are padded to it.
        if let Some(table) = table
            && !rooms
            && laid.len() > 1
            && laid
                .iter()
                .all(|(page, ..)| written.pages.pages[*page].master.grid.is_none())
        {
            super::tables::part_padding(cx, table);
        }
        let cell_top = table.map_or(Abs::zero(), |table| {
            super::styles::points(super::tables::body_top(cx, table))
        });
        let celled = (range.start + usize::from(in_cell)..range.end)
            .filter_map(|d| Some(d + 1..super::tables::end(cx, table_at(drafts, d)?)?))
            .collect();
        let ruled = match cx.lined.get(&block.location).filter(|_| drawn_frame) {
            Some(lined) => ruled_slices(&boxed, laid, lined),
            None => Vec::new(),
        };
        Self {
            name: format!("{} backdrop", block.element.name),
            block,
            range,
            written,
            laid,
            heights,
            stacked,
            joined,
            sliced,
            boxed,
            grid,
            drawn,
            rounded,
            drawn_frame,
            in_cell,
            cell_top,
            rooms,
            away,
            celled,
            ruled,
            id,
        }
    }

    /// The `k`th slice, `above` down the slices stacked.
    fn slice(&self, k: usize, above: Abs) -> Slice<'p> {
        let (page, at, fragment) = self.laid[k];
        let body = self.written.pages.pages[page].master.body;
        Slice {
            k,
            ends: (k == 0, k + 1 == self.laid.len()),
            page,
            at,
            fragment,
            size: match self.joined {
                true => self.stacked,
                false => Size::new(fragment.size.width, self.heights[k]),
            },
            offset: above,
            at_top: k > 0
                && !self.rooms
                && (at.y - body.origin.y).to_pt().abs() < 0.01
                && self.laid.iter().filter(|(p, ..)| *p == page).count() == 1,
            lines: self.ruled.get(k).cloned().unwrap_or(0..0),
        }
    }

    /// Whether a slice can be anchored at a draft: a paragraph of text, not a
    /// table's mark nor a space `hidden` or `space` keeps, unless the
    /// block holds nothing else.
    fn holds(&self, draft: &Draft) -> bool {
        !draft
            .items
            .iter()
            .any(|i| matches!(i, Item::Table(_)) || !self.rooms && matches!(i, Item::Space { .. }))
    }

    /// Whether a slice can be anchored at the element's draft `d`.
    fn anchorable(&self, drafts: &[Draft], d: usize) -> bool {
        !self.away.contains(&d) && self.holds(&drafts[d])
    }

    /// Whether a draft keeps room: a space of no height is no paragraph
    /// in Word, and what is anchored at it is not there either.
    fn tall(&self, draft: &Draft) -> bool {
        draft.items.iter().any(|i| match i {
            Item::Space { location, part } => (self.written.pages.spaces.iter())
                .any(|s| s.location == *location && s.part == *part && s.height > Abs::zero()),
            _ => false,
        })
    }

    /// Whether the paragraph of the draft `d` starts on `page`.
    fn starts_on(&self, page: usize, d: usize) -> bool {
        let paragraph = self.written.floats.paragraphs.get(&d);
        (self.written.pages.pages[page].lines.iter())
            .any(|l| l.line == 0 && paragraph == Some(&l.paragraph))
    }

    /// Where the drawings of `slice` are anchored, after the draft `after`;
    /// `None` where no paragraph can hold them.
    fn spot(&self, cx: &Cx<'_>, drafts: &[Draft], slice: &Slice<'_>, after: usize) -> Option<Spot> {
        let mut held = self.held(drafts, slice, after);
        // Whether it holds a paragraph of text that starts there, which
        // holds the drawings.
        let texts = !slice.lines.is_empty()
            || match slice.at_top {
                true => !held.is_empty(),
                false => (after + 1..self.range.end)
                    .any(|d| self.anchorable(drafts, d) && self.starts_on(slice.page, d)),
            };
        if slice.k > 0
            && !self.rooms
            && !texts
            && let Some(alone) = (self.formula(cx, drafts, slice, after))
                .or_else(|| self.formula_row(cx, slice, after))
        {
            if let Some(draft) = self.beside(cx, drafts, slice) {
                return Some(Spot {
                    draft,
                    stands: Stands::Beside,
                    after: alone,
                });
            }
            let own = match self.away.contains(&alone) {
                true => self.foot(drafts, slice, after),
                false => Some(alone),
            };
            if let Some(d) = own.filter(|_| slice.at_top) {
                held = vec![(d, 0)];
            }
        }
        if let Some((draft, line)) = middle(&held) {
            return Some(Spot {
                draft,
                stands: Stands::Line(line),
                after: draft,
            });
        }
        let draft = self.first_in(cx, drafts, slice, after)?;
        Some(Spot {
            draft,
            stands: Stands::Starts,
            after: draft,
        })
    }

    /// The lines of the element's paragraphs that a slice placed from the
    /// body's top holds, those of a table's cells in it aside, from which
    /// Word measures: each its draft and its place in the paragraph.
    fn held(&self, drafts: &[Draft], slice: &Slice<'_>, after: usize) -> Vec<(usize, usize)> {
        if !slice.at_top {
            return Vec::new();
        }
        let paragraphs = &self.written.floats.paragraphs;
        (self.written.pages.pages[slice.page].lines.iter())
            .filter_map(|l| {
                let draft = (after..self.range.end).find(|d| {
                    paragraphs.get(d) == Some(&l.paragraph)
                        && self.anchorable(drafts, *d)
                        && !self.celled.iter().any(|c| c.contains(d))
                })?;
                Some((draft, l.line))
            })
            .chain(slice.lines.clone().map(|d| (d, 0)))
            .collect()
    }

    /// Where the slice holds no text, only display formulas, the paragraph of
    /// text that starts next on the page after the element: Word
    /// keeps a formula on a line of its own only alone in its
    /// paragraph, so one of them holds the slice only where none does
    /// (measured, #1767).
    fn beside(&self, cx: &Cx<'_>, drafts: &[Draft], slice: &Slice<'_>) -> Option<usize> {
        (self.range.end..drafts.len())
            .take_while(|d| table_at(drafts, *d).is_none())
            .find(|d| {
                self.starts_on(slice.page, *d)
                    && self.holds(&drafts[*d])
                    && !cx.displays.contains_key(d)
                    && !cx.notes.holds(*d)
                    && !(self.written.floats.list.iter()).any(|f| f.drafts.contains(d))
            })
    }

    /// The first display formula in the slice whose paragraph can hold it.
    fn formula(
        &self,
        cx: &Cx<'_>,
        drafts: &[Draft],
        slice: &Slice<'_>,
        after: usize,
    ) -> Option<usize> {
        (after + 1..self.range.end)
            .find(|d| shows_display(cx, slice, *d) && self.anchorable(drafts, *d))
    }

    /// The first row in the slice of an item that is a formula, which holds
    /// no drawings at all.
    fn formula_row(&self, cx: &Cx<'_>, slice: &Slice<'_>, after: usize) -> Option<usize> {
        (after + 1..self.range.end)
            .find(|d| shows_display(cx, slice, *d) && super::tables::in_item(cx, *d))
    }

    /// The empty paragraph below the last row, which holds the last slice
    /// where nothing beside it does ([`super::framing::foot`]).
    fn foot(&self, drafts: &[Draft], slice: &Slice<'_>, after: usize) -> Option<usize> {
        (after + 1..self.range.end)
            .rev()
            .find(|&d| self.anchorable(drafts, d))
            .filter(|&d| slice.ends.1 && drafts[d].items.is_empty())
    }

    /// The first draft that starts in the slice, from which it is placed.
    fn first_in(
        &self,
        cx: &Cx<'_>,
        drafts: &[Draft],
        slice: &Slice<'_>,
        after: usize,
    ) -> Option<usize> {
        let k = slice.k;
        let mut all = self.range.clone();
        let mut later = after + 1..self.range.end;
        match (k, self.rooms) {
            (0, true) => all.find(|&d| self.tall(&drafts[d])),
            (0, false) => all.find(|&d| self.anchorable(drafts, d)),
            // The first space the slice before does not hold too.
            (_, true) => later.find(|&d| {
                self.tall(&drafts[d])
                    && space(&drafts[d]).is_some_and(|l| {
                        top_of(slice.fragment, l).is_some()
                            && top_of(self.laid[k - 1].2, l).is_none()
                    })
            }),
            (_, false) => later
                .find(|&d| self.anchorable(drafts, d) && self.starts_on(slice.page, d))
                .or_else(|| self.formula(cx, drafts, slice, after))
                .or_else(|| slice.lines.clone().next()),
        }
    }

    /// Says that `slice` has nothing to be anchored at, where it draws
    /// anything.
    fn unanchored(&self, cx: &mut Cx<'_>, slice: &Slice<'_>) {
        // Nothing to draw behind.
        if slice.size.height <= Abs::zero() {
            return;
        }
        let message = match slice.k {
            0 => {
                "this element has no paragraph in the Word file to anchor its backdrop at, \
                 so the backdrop is left out of it, with the background drawn with it"
            }
            _ => {
                "no paragraph of this element starts on a page Folio breaks it onto, so \
                 the backdrop of that page's part has nothing to anchor at and is left \
                 out of the Word file, with the background drawn with it"
            }
        };
        cx.warn_once("backdrop-unanchored", self.block.span, message);
    }

    /// Makes the last slice reach further down by its cell's margin, which
    /// stands above its text too, a backdrop of its own aside.
    fn reach_down(&self, slice: &mut Slice<'_>, spot: &Spot) {
        let from_top = match spot.stands {
            Stands::Starts => false,
            Stands::Line(_) => true,
            Stands::Beside => slice.at_top,
        };
        if slice.ends.1 && from_top && self.drawn.items.is_empty() && self.grid.is_none() {
            let body = self.written.pages.pages[slice.page].master.body;
            slice.size.height = (slice.size.height + self.cell_top).min(body.size.height);
        }
    }

    /// Anchors what the element draws in `slice` at `spot`, and returns
    /// whether it draws anything there.
    fn anchor(
        &self,
        cx: &mut Cx<'_>,
        drafts: &mut [Draft],
        slice: &Slice<'_>,
        spot: &Spot,
    ) -> bool {
        let Some(drawing) = self.drawing(cx, slice) else {
            // A backdrop that draws nothing, over a background then
            // drawn by none.
            if self.boxed.background.is_some() {
                skipped(cx, self.block);
            }
            return false;
        };
        let shapes = self.shapes(cx, slice, &drawing);
        let below = self.below(cx, drafts, slice, spot);
        let at_place = self.place(cx, slice, spot, below);
        let mut anchors = Vec::new();
        if !shapes.items.is_empty() {
            let Some(group) = self.group(cx, slice, &drawing, shapes) else {
                skipped(cx, self.block);
                return false;
            };
            anchors.push(anchored_at(
                group, slice.size, at_place, &self.name, self.id,
            ));
        }
        if !drawing.cut.is_empty() {
            let cut = |i: &BackdropItem| drawing.cut.contains(&(i.span, i.location));
            match self.picture(cx, slice, &self.part(slice, &drawing, &cut, false)) {
                Some(picture) => anchors.push(anchored_at(
                    Floated::Picture(picture),
                    slice.size,
                    at_place,
                    &format!("{} cut", self.name),
                    self.id,
                )),
                None => skipped(cx, self.block),
            }
        }
        if anchors.is_empty() {
            return false;
        }
        // A slice placed from the page's top stands where it is.
        if !self.in_cell && spot.stands == Stands::Starts {
            let raised = self.raised(cx, drafts, slice, spot.draft, below);
            cx.raised.push(raised);
        }
        let index = match spot.stands {
            Stands::Line(line) if line > 0 => {
                let paragraph = self.written.floats.paragraphs.get(&spot.draft);
                let of = (self.written.pages.pages.iter())
                    .flat_map(|p| p.lines.iter())
                    .filter(|l| Some(&l.paragraph) == paragraph)
                    .map(|l| l.line + 1)
                    .max();
                at_line(&mut drafts[spot.draft].items, line, of.unwrap_or(line + 1))
            }
            _ => 0,
        };
        // In drawing order: the group, then the cut parts above it.
        for anchored in anchors.into_iter().rev() {
            drafts[spot.draft]
                .items
                .insert(index, Item::Inline(Inline::Anchored(Box::new(anchored))));
        }
        true
    }

    /// How far below the slice's top its anchor paragraph starts: a
    /// later slice's, below what goes on from the page before, such
    /// as the lines of a paragraph broken across the pages, which
    /// the group must reach up over (#1241).
    fn below(&self, cx: &Cx<'_>, drafts: &[Draft], slice: &Slice<'_>, spot: &Spot) -> Abs {
        let draft = spot.draft;
        if slice.k == 0 || spot.stands != Stands::Starts {
            return Abs::zero();
        }
        if slice.lines.contains(&draft) {
            return line_top(&self.boxed, slice.fragment, &self.ruled, slice.k);
        }
        let paragraph = || {
            let index = *self.written.floats.paragraphs.get(&draft)?;
            Some(cx.collected.paragraphs.get(index)?.location)
        };
        space(&drafts[draft])
            .or_else(paragraph)
            .or_else(|| cx.displays.get(&draft).copied())
            .and_then(|l| top_of(slice.fragment, l))
            .unwrap_or(Abs::zero())
    }

    /// What the element draws in `slice`; `None` for nothing.
    fn drawing(&self, cx: &Cx<'_>, slice: &Slice<'_>) -> Option<Drawing> {
        // The backdrop resolved for the slice: fitted to the slice with
        // `clone`; with `slice`, fitted to the slices stacked, moved up
        // by the slices above, the primitives the slice holds whole
        // kept as shapes and those a break cuts drawn as a picture of
        // their parts, which Word cannot cut.
        let fitted = match self.sliced {
            true => self.stacked,
            false => slice.size,
        };
        let (starts, ends) = slice.ends;
        let decorations = match self.rounded {
            true => super::rounded::decorations(
                cx,
                self.block,
                slice.fragment,
                slice.size,
                starts,
                ends,
            ),
            false => Vec::new(),
        };
        let resolved = match self.drawn.items.is_empty() {
            true => None,
            false => folio_core::layout::resolve_backdrop(&self.drawn, fitted),
        };
        let radii = self.radii(slice, fitted);
        let lines = self.grid.as_ref().map_or_else(Vec::new, |grid| {
            let slice = self.sliced.then_some((slice.offset, slice.size.height));
            crate::office_shapes::background_grid(grid, fitted, radii, slice, self.id)
        });
        if resolved.is_none() && !self.rounded && lines.is_empty() {
            return None;
        }
        let (resolved, mut origin) =
            resolved.unwrap_or_else(|| (ResolvedDrawing::empty(), Point::zero()));
        if self.sliced {
            origin.y -= slice.offset;
        }
        let mut drawing = Drawing {
            resolved,
            origin,
            cut: Vec::new(),
            decorations,
            lines,
            radii,
        };
        if self.sliced {
            self.cut_at_breaks(slice, &mut drawing);
        }
        Some(drawing)
    }

    /// The radii of the corners the element is drawn with in `slice`, its
    /// backdrop `fitted` to that size.
    fn radii(&self, slice: &Slice<'_>, fitted: Size) -> folio_draw::Radii {
        let boxed = &self.boxed;
        if !self.rounded && super::rounded::rounds(boxed) {
            return [0.0; 4];
        }
        match (self.sliced, self.laid) {
            // As its first and last slices are rounded.
            (true, [first, .., last]) => {
                let first = boxed.radii(first.2.size, true, false);
                let last = boxed.radii(last.2.size, false, true);
                std::array::from_fn(|i| first[i].max(last[i]))
            }
            _ => boxed.radii(fitted, slice.ends.0, slice.ends.1),
        }
    }

    /// Keeps of `drawing`'s primitives those `slice` holds whole, and notes
    /// those its breaks cut.
    fn cut_at_breaks(&self, slice: &Slice<'_>, drawing: &mut Drawing) {
        let (first, last) = slice.ends;
        let top = (!first).then_some(Abs::zero());
        let bottom = (!last).then_some(slice.size.height);
        let origin = drawing.origin;
        let cut = &mut drawing.cut;
        let mut kept = EcoVec::new();
        // Whether a primitive the slice keeps comes after one a
        // break cuts, which a picture above the group would cover.
        let mut covered = false;
        for item in drawing.resolved.items.iter() {
            match extent(item).map(|(y0, y1)| (y0 + origin.y, y1 + origin.y)) {
                // Wholly above or below the slice: drawn elsewhere.
                Some((_, y1)) if top.is_some_and(|t| y1 <= t) => {}
                Some((y0, _)) if bottom.is_some_and(|b| y0 >= b) => {}
                Some((y0, y1)) if top.is_none_or(|t| y0 >= t) && bottom.is_none_or(|b| y1 <= b) => {
                    covered |= !cut.is_empty();
                    kept.push(item.clone())
                }
                Some(_) => cut.push((item.provenance.span, item.provenance.location)),
                None => {}
            }
        }
        drawing.resolved.items = kept;
        // Out of drawing order, the slice is one picture of its part.
        if covered {
            drawing.resolved.items = EcoVec::new();
            drawing.cut = (self.drawn.items.iter())
                .map(|i| (i.span, i.location))
                .collect();
        }
    }

    /// The shapes of `drawing`, but for the primitives a break cuts, over the
    /// element's background and its grid.
    fn shapes(&self, cx: &mut Cx<'_>, slice: &Slice<'_>, drawing: &Drawing) -> shapes::Drawing {
        let (size, id) = (slice.size, self.id);
        let ids: HashMap<(Span, Location), _> = self
            .drawn
            .items
            .iter()
            .map(|item| ((item.span, item.location), cx.id(item.span, item.location)))
            .collect();
        let mut provenance = |span, location| ids.get(&(span, location)).copied().unwrap_or(id);
        let mut shapes = crate::office_shapes::drawing(
            &drawing.resolved,
            size,
            drawing.origin,
            &self.name,
            id,
            &mut crate::office_shapes::Names {
                id: &mut provenance,
                label: &mut |_| None,
            },
        );
        let lines = drawing.lines.iter().cloned();
        // The element's background, at the back of the group, as
        // Word draws a group behind the text below the text's shading
        // (SPEC §11.2): the slice's box filled.
        // A rounded block's, as Folio draws it. The block's grid lies
        // over it and below the borders.
        let element = &self.block.element.name;
        let mut back = Vec::new();
        if self.rounded {
            back.extend(drawing.decorations.iter().filter_map(|(offset, shape)| {
                let at = |p: Point| -> shapes::Pt { (emu(p.x + offset.x), emu(p.y + offset.y)) };
                let name = format!("{element} border");
                crate::office_shapes::mark_shape(shape, name, id, &at).map(shapes::Item::Shape)
            }));
        } else if let Some(Paint::Solid(color)) = &self.boxed.background {
            back.push(shapes::Item::Shape(shapes::Shape {
                name: format!("{element} background"),
                geometry: shapes::Geometry::Preset {
                    kind: shapes::Preset::Rect,
                    at: (0, 0),
                    width: emu(size.width),
                    height: emu(size.height),
                },
                fill: Some(shapes::Rgba::opaque(folio_ooxml::theme::Rgb(
                    color.r, color.g, color.b,
                ))),
                line: None,
                text: None,
                provenance: id,
            }));
        }
        shapes.items.splice(0..0, back);
        let filled = usize::from(self.boxed.background.is_some());
        let over = filled.min(shapes.items.len());
        shapes.items.splice(over..over, lines);
        shapes
    }

    /// The `shapes` of `drawing` as Word holds them: a group with its
    /// picture, the fallback of applications that do not read Word's
    /// groups, or that picture where it cannot be shapes. `None` where it
    /// cannot be drawn.
    fn group(
        &self,
        cx: &mut Cx<'_>,
        slice: &Slice<'_>,
        drawing: &Drawing,
        shapes: shapes::Drawing,
    ) -> Option<Floated> {
        // Of the primitives it holds, not the cut ones above it.
        let uncut = |i: &BackdropItem| !drawing.cut.contains(&(i.span, i.location));
        let picture = self.picture(cx, slice, &self.part(slice, drawing, &uncut, true))?;
        Some(match shapes::coverage(&shapes) {
            Ok(()) => Floated::Drawing(Box::new(InlineDrawing {
                drawing: shapes,
                fallback: picture,
                position: None,
            })),
            Err(uncovered) => {
                cx.pictures.push(shapes::Fallback {
                    element: self.block.element.name.to_string(),
                    uncovered,
                });
                Floated::Picture(picture)
            }
        })
    }

    /// What the backdrop draws in the slice, of the primitives
    /// `keep` keeps, over the background and the grid where `filled`.
    fn part(
        &self,
        slice: &Slice<'_>,
        drawing: &Drawing,
        keep: &dyn Fn(&BackdropItem) -> bool,
        filled: bool,
    ) -> Fragment {
        let backdrop = TextBackdrop {
            items: self
                .drawn
                .items
                .iter()
                .filter(|i| keep(i))
                .cloned()
                .collect(),
            slice: self.drawn.slice,
        };
        let mut fragment = Fragment::new(slice.size);
        if filled {
            self.fill(slice, drawing, &mut fragment);
        }
        let (starts, ends) = slice.ends;
        fragment.items.extend(match self.sliced {
            true => folio_core::layout::backdrop_slice_items(
                &backdrop,
                self.stacked,
                slice.offset,
                slice.size.height,
                starts,
                ends,
            ),
            false => folio_core::layout::backdrop_items(&backdrop, slice.size),
        });
        fragment
    }

    /// Draws in `fragment` the element's background, its grid and, of a
    /// rounded block, its borders.
    fn fill(&self, slice: &Slice<'_>, drawing: &Drawing, fragment: &mut Fragment) {
        let (size, radii) = (slice.size, drawing.radii);
        let source = || folio_core::span_map::source_ref(self.block.span);
        let grid = match (&self.grid, self.sliced) {
            (Some(grid), true) => folio_core::layout::grid_slice(
                grid,
                self.stacked,
                slice.offset,
                size.height,
                slice.ends,
                radii,
            ),
            (Some(grid), false) => folio_core::layout::background_grid(grid, size, radii),
            (None, _) => Vec::new(),
        };
        if self.rounded {
            let fills = usize::from(self.boxed.background.is_some());
            let (back, over) = (drawing.decorations).split_at(fills.min(drawing.decorations.len()));
            for (offset, shape) in back {
                fragment.push(*offset, FragmentItem::shape(shape.clone(), source()));
            }
            fragment.items.extend(grid);
            for (offset, shape) in over {
                fragment.push(*offset, FragmentItem::shape(shape.clone(), source()));
            }
            return;
        }
        if let Some(paint) = &self.boxed.background {
            let path = folio_component::Path::rect(size.width, size.height);
            let shape = folio_component::Shape::filled(path, paint.clone());
            fragment.push(Point::zero(), FragmentItem::shape(shape, source()));
        }
        fragment.items.extend(grid);
    }

    /// `fragment` as a picture of `slice`'s size.
    fn picture(&self, cx: &mut Cx<'_>, slice: &Slice<'_>, fragment: &Fragment) -> Option<Picture> {
        let image = cx.render.exporter.svg_of(fragment, Some(""))?;
        Some(Picture {
            image,
            width: emu(slice.size.width),
            height: emu(slice.size.height),
            alt: String::new(),
            provenance: self.id,
            clip: None,
            link: None,
        })
    }

    /// Where Word places the drawings of `slice`, anchored at `spot`, whose
    /// paragraph starts `below` its top.
    fn place(
        &self,
        cx: &Cx<'_>,
        slice: &Slice<'_>,
        spot: &Spot,
        below: Abs,
    ) -> (Position, Position) {
        // Beside the element, where layout sets the slice on its page.
        if spot.stands == Stands::Beside {
            let body = self.written.pages.pages[slice.page].master.body;
            return (
                Position::Offset(Relative::Page, emu(slice.at.x)),
                Position::Offset(Relative::Margin, emu(slice.at.y - body.origin.y)),
            );
        }
        let boxed = &self.boxed;
        let thickness =
            |s: &Option<folio_component::Stroke>| s.as_ref().map_or(Abs::zero(), |s| s.thickness);
        let inset_top = thickness(&boxed.border.top) + boxed.padding.top;
        let inset_left = thickness(&boxed.border.left) + boxed.padding.left;
        // A cell without a header aligns its content, which then stands
        // below the room `align-content` leaves above it.
        let room = match self.in_cell && super::templates::template_header(self.block).is_none() {
            true => cx
                .aligned_box(self.block)
                .map_or(Abs::zero(), |(_, room)| room.above),
            false => Abs::zero(),
        };
        let (k, at) = (slice.k, slice.at);
        let mut at_place = place(self.in_cell, inset_left, inset_top + room, below, at, k);
        if let Stands::Line(_) = spot.stands {
            at_place.1 = Position::Offset(Relative::Margin, -emu(self.cell_top));
        }
        // The cell's top margin is not its padding, by what Word sets the
        // text further down or up in its lines (D-1780-1), and the
        // paragraph may stand in a cell of a table the element holds.
        if k == 0 {
            let (right, down) = super::tables::inset(cx, &self.range, self.in_cell, spot.draft);
            if let Position::Offset(Relative::Column, offset) = &mut at_place.0 {
                *offset -= emu(right);
            }
            if let Position::Offset(Relative::Paragraph, offset) = &mut at_place.1 {
                *offset -= emu(down);
            }
        }
        at_place
    }

    /// What [`settle`] places the drawings of `slice` by, anchored at
    /// `draft`, which starts `below` its top.
    fn raised(
        &self,
        cx: &Cx<'_>,
        drafts: &[Draft],
        slice: &Slice<'_>,
        draft: usize,
        below: Abs,
    ) -> Raised {
        let first = slice.k == 0;
        let top = self.written.pages.pages[slice.page].master.body.origin.y;
        Raised {
            draft,
            first,
            drawn: self.drawn_frame,
            strut: first && self.drawn_frame && drafts[draft].items.is_empty(),
            provenance: self.id,
            frame: match first && !starts_framed(cx.props, self.block) {
                true => frame_of(cx.props, self.block).0.and_then(|b| b.top),
                false => None,
            },
            page_top: match first {
                true => slice.page > 0 && (slice.at.y - top).to_pt() < 0.01,
                false => below <= Abs::zero(),
            },
        }
    }
}

/// Whether the draft `d` is a display formula that `slice` shows.
fn shows_display(cx: &Cx<'_>, slice: &Slice<'_>, d: usize) -> bool {
    let display = cx.displays.get(&d);
    display.is_some_and(|l| top_of(slice.fragment, *l).is_some())
}

/// Of the lines `held` by a slice, the first of the paragraph that starts
/// nearest the slice's middle, which is on the page in Word too where its
/// breaks are a few lines off; else the middle line of the one paragraph on
/// the page.
fn middle(held: &[(usize, usize)]) -> Option<(usize, usize)> {
    let middle = held.len() / 2;
    held.iter()
        .enumerate()
        .filter(|(_, (_, line))| *line == 0)
        .min_by_key(|(i, _)| i.abs_diff(middle))
        .map(|(_, held)| *held)
        .or_else(|| held.get(middle).copied())
}

/// Where the `k`th slice of an element's box stands, `at` on its page:
/// across the page where layout sets it, or in a one-cell table's cell
/// from the cell less the element's left border and padding; down the page
/// as [`ANCHORING`] says, a later slice from the top of its paragraph less
/// `below`, how far below the slice's top layout sets that paragraph: the
/// slice starts at the page's top with no border or padding of its own,
/// and above its paragraph stands what goes on from the page before, such
/// as the rest of a paragraph broken across the pages (#1241).
fn place(
    in_cell: bool,
    inset_left: Abs,
    inset_top: Abs,
    below: Abs,
    at: Point,
    k: usize,
) -> (Position, Position) {
    let horizontal = match in_cell {
        true => Position::Offset(Relative::Column, -emu(inset_left)),
        false => Position::Offset(Relative::Page, emu(at.x)),
    };
    let vertical = match (ANCHORING, k) {
        (Anchoring::Paragraph, 0) => Position::Offset(Relative::Paragraph, -emu(inset_top)),
        (Anchoring::Paragraph, _) => Position::Offset(Relative::Paragraph, -emu(below)),
        (Anchoring::Page, _) => Position::Offset(Relative::Page, emu(at.y)),
    };
    (horizontal, vertical)
}

/// Which of the drafts `lined`, the ruled lines of the block whose box is
/// `boxed`, the last thing it holds, each of its slices `laid` holds: as many
/// as layout draws in it, or, of blank lines, as it has room for.
fn ruled_slices(
    boxed: &BlockBox,
    laid: &[(usize, Point, &Fragment)],
    lined: &Range<usize>,
) -> Vec<Range<usize>> {
    let Some(rules) = &boxed.rules else {
        return Vec::new();
    };
    let mut end = lined.end;
    let mut out: Vec<Range<usize>> = (laid.iter().rev())
        .enumerate()
        .map(|(k, (_, _, slice))| {
            let count = match rules.stroke {
                Some(_) => folio_core::layout::ruled_lines(boxed, slice).len(),
                // Only the last slice has the border and padding below.
                None => {
                    let foot = if k == 0 {
                        boxed.inset().bottom
                    } else {
                        Abs::zero()
                    };
                    let room = (slice.size.height - foot).to_pt();
                    (room / rules.spacing.to_pt().max(1.0) + 0.01).max(0.0) as usize
                }
            };
            let start = end.saturating_sub(count).max(lined.start);
            start..std::mem::replace(&mut end, start)
        })
        .collect();
    out.reverse();
    out
}

/// How far below the top of `slice`, the one at `k`, the first of the ruled
/// lines it holds starts, of the block whose box is `boxed`, whose slices
/// hold `ruled`.
fn line_top(boxed: &BlockBox, slice: &Fragment, ruled: &[Range<usize>], k: usize) -> Abs {
    let Some(rules) = &boxed.rules else {
        return Abs::zero();
    };
    let spacing = rules.spacing;
    let foot = match rules.stroke {
        Some(_) => (folio_core::layout::ruled_lines(boxed, slice).first()).map(|(at, ..)| at.y),
        // Blank lines go on at the top, or end the slice below its text.
        None if ruled[..k].iter().any(|r| !r.is_empty()) => None,
        None => {
            let below = match k + 1 == ruled.len() {
                true => boxed.inset().bottom,
                false => Abs::zero(),
            };
            Some(slice.size.height - below - spacing * (ruled[k].len() - 1) as f64)
        }
    };
    foot.map_or(Abs::zero(), |foot| (foot - spacing).max(Abs::zero()))
}

/// Whether the first block in `block` has a frame, or starts with one that
/// has: Word draws the innermost frame alone.
fn starts_framed(props: &Properties, block: &TextBlock) -> bool {
    match block.children.first() {
        Some(TextFlow::Block(child)) => {
            frame_of(props, child).0.is_some() || starts_framed(props, child)
        }
        _ => false,
    }
}

/// A slice of an element's box whose backdrop is anchored at a paragraph of
/// the body.
#[derive(Debug)]
pub(super) struct Raised {
    draft: usize,
    /// Whether it is the element's first slice.
    first: bool,
    /// Whether its shapes draw its frame ([`super::framing`]).
    drawn: bool,
    /// Whether that is the empty paragraph that stands for its border and
    /// padding above a formula ([`super::framing::strut`]).
    strut: bool,
    /// The element's.
    provenance: ProvenanceId,
    /// The top of the element's own frame, where the slice starts with it.
    frame: Option<FrameSide>,
    /// Whether layout sets it at the top of its page, where Word leaves out
    /// the space before it unless a section starts there.
    page_top: bool,
}

/// Tells the styles which paragraphs start an element with a backdrop, whose
/// first slice is anchored there.
pub(super) fn anchors(cx: &mut Cx<'_>, drafts: &[Draft]) {
    for decorated in &cx.backdrops {
        if let Some(draft) = drafts.get(decorated.drafts.start) {
            cx.styles.anchor(&draft.style);
        }
    }
}

/// Moves the backdrops anchored at paragraphs of `body` to where Word sets
/// those paragraphs. Word measures from above the space before a paragraph
/// and above its frame, but below the space after the one before it, of
/// which it takes the larger: what the first is larger by comes on top, and
/// the element's own frame starts there, not its border and padding above.
/// Measured in Word on `tests/office/docx/answer-space.docx` (#1730).
pub(super) fn settle(
    cx: &mut Cx<'_>,
    grid: &super::grid::Grid<'_>,
    styles: &[ParagraphStyle],
    template: Option<&Dotx>,
    body: &mut [Block],
) {
    for raised in std::mem::take(&mut cx.raised) {
        let block_of = &cx.sections.block_of;
        let Some(&first) = block_of.get(raised.draft) else {
            continue;
        };
        // A block below a `wrap` float has a paragraph before its own that
        // clears the float.
        let anchored = |inline: &Inline| matches!(inline, Inline::Anchored(a) if a.provenance == raised.provenance);
        let holds = |b: &Block| matches!(b, Block::Paragraph(p) if p.content.iter().any(anchored));
        let Some(at) = (first..body.len().min(first + 2)).find(|&at| holds(&body[at])) else {
            continue;
        };
        // What runs in to the paragraph after it stands on that one's line,
        // whose space before and frame Word takes for all of it.
        let runs_in = |b: &Block| matches!(b, Block::Paragraph(p) if p.run_in);
        let line = (at..body.len()).find(|&k| !runs_in(&body[k]));
        let said = match line.and_then(|k| body.get(k)) {
            Some(Block::Paragraph(line)) => (
                in_word(line, styles, template, |f| f.space_before),
                in_word(line, styles, template, |f| f.borders),
            ),
            _ => (None, None),
        };
        let Some((Block::Paragraph(paragraph), above)) = body[..=at].split_last_mut() else {
            continue;
        };
        // A section starts a page without a word of its paragraph's.
        let last = (0..raised.draft).rfind(|&d| block_of[d] < first);
        let section = grid.starts_section(last, raised.draft);
        let breaks = in_word(paragraph, styles, template, |f| f.page_break_before) == Some(true);
        let starts_page = section || breaks;
        let after = match above.last() {
            Some(Block::Paragraph(above)) if !starts_page => {
                in_word(above, styles, template, |f| f.space_after).unwrap_or(0)
            }
            _ => 0,
        };
        // Nor has a paragraph that breaks the page itself any (measured,
        // #1893).
        let before = match breaks || raised.page_top && !section {
            true => 0,
            false => said.0.unwrap_or(0),
        };
        let extra = i64::from(before.saturating_sub(after)) * EMU_PER_PT / 20;
        // Word draws the innermost frame alone, which may be that of a
        // block inside the element.
        let borders = said.1;
        // The border and padding of a frame these shapes draw are in the
        // space before its first paragraph, or its top holds them.
        let held = (borders.filter(|b| b.behind && raised.first))
            .map(|b| i64::from(b.below_top) * EMU_PER_PT / 20);
        let drawn = borders.and_then(|b| b.top);
        // The space inside a frame is in its border's distance from the text,
        // too (#1740).
        let line = |side: Option<FrameSide>| side.map(|s| s.border);
        let framed = drawn.is_some() && line(drawn) == line(raised.frame);
        for inline in &mut paragraph.content {
            if let Inline::Anchored(anchored) = inline
                && anchored.provenance == raised.provenance
                && let Position::Offset(Relative::Paragraph, offset) = &mut anchored.vertical
            {
                *offset = match (held, framed) {
                    _ if raised.strut => extra,
                    (Some(above), _) if raised.drawn => extra - above,
                    // An element around the one whose frame they draw.
                    (Some(above), _) => *offset + extra - above,
                    (None, true) => extra,
                    (None, false) => *offset + extra,
                };
            }
        }
    }
}

/// What `get` reads of a paragraph's formatting as Word will have it: its
/// own, or else its style's, which is `template`'s where that has one of
/// its name.
pub(super) fn in_word<T>(
    paragraph: &Paragraph,
    styles: &[ParagraphStyle],
    template: Option<&Dotx>,
    get: impl Fn(&ParagraphFormat) -> Option<T>,
) -> Option<T> {
    let Some(theirs) = template.and_then(|t| t.styles.as_ref()) else {
        return in_effect(paragraph, styles, get);
    };
    let mut found = get(&paragraph.format);
    let mut id = Some(paragraph.style.as_str());
    // As deep as styles are read in both files.
    for _ in 0..16 {
        let Some(at) = id.filter(|_| found.is_none()) else {
            break;
        };
        let own = styles.iter().find(|s| s.id == at);
        let name = own.map_or(at, |s| s.name.as_str());
        if let Some(mut style) = theirs.named(DotxStyleKind::Paragraph, name) {
            for _ in 0..16 {
                found = get(&style.paragraph);
                match style.based_on.as_deref().and_then(|id| theirs.by_id(id)) {
                    Some(based) if found.is_none() => style = based,
                    _ => break,
                }
            }
            break;
        }
        found = own.and_then(|s| get(&s.paragraph));
        id = match own.and_then(|s| s.based_on.as_deref()) {
            None if at != "Normal" => Some("Normal"),
            based => based,
        };
    }
    found.or_else(|| get(&theirs.paragraph))
}

/// How far below the top of `slice` the first box of the element instance
/// `location` inside it starts, in the order its boxes are painted; `None`
/// where no box inside it is that instance's.
fn top_of(slice: &Fragment, location: Location) -> Option<Abs> {
    fn walk(fragment: &Fragment, y: Abs, location: Location) -> Option<Abs> {
        for (offset, item) in &fragment.items {
            if let FragmentItem::Group(group) = item {
                if group.artifact {
                    continue;
                }
                if group.location() == location {
                    return Some(y + offset.y);
                }
                if let Some(found) = walk(group, y + offset.y, location) {
                    return Some(found);
                }
            }
        }
        None
    }
    walk(slice, Abs::zero(), location).map(|y| y.max(Abs::zero()))
}

/// A slice's drawing anchored behind the text, `size` large, where
/// [`place`] puts it.
fn anchored_at(
    content: Floated,
    size: Size,
    (horizontal, vertical): (Position, Position),
    name: &str,
    provenance: ProvenanceId,
) -> Anchored {
    Anchored {
        content,
        width: emu(size.width),
        height: emu(size.height),
        horizontal,
        vertical,
        wrap: Wrap::Behind,
        distance: Distance::default(),
        name: name.to_owned(),
        alt: String::new(),
        overlap: true,
        look: None,
        provenance,
    }
}

/// The index among `items` at which a drawing is anchored in the middle of
/// line `line` of the `of` lines layout sets them in, a run split there at a
/// space: Word sets the drawing on the page of the text it stands in. By
/// share of the text, near enough for the middle of what a page holds; not
/// inside a field, whose result Word writes again.
fn at_line(items: &mut Vec<Item>, line: usize, of: usize) -> usize {
    use folio_ooxml::docx::Mark;
    let long = |item: &Item| match item {
        Item::Styled { run, math, .. } if math.is_none() => run.text.chars().count(),
        Item::Inline(Inline::Anchored(_) | Inline::Mark(_)) => 0,
        _ => 1,
    };
    let all: usize = items.iter().map(long).sum();
    let mut left = all * (2 * line + 1) / (2 * of.max(1));
    let mut fields = 0usize;
    for index in 0..items.len() {
        match &items[index] {
            Item::Inline(Inline::Mark(Mark::FieldBegin { .. })) => fields += 1,
            Item::Inline(Inline::Mark(Mark::FieldEnd { .. })) => fields = fields.saturating_sub(1),
            _ => {}
        }
        let length = long(&items[index]);
        if length <= left {
            left -= length;
            continue;
        }
        if fields > 0 {
            left = 0;
            continue;
        }
        let Item::Styled {
            run, math: None, ..
        } = &mut items[index]
        else {
            return index;
        };
        let from = run.text.char_indices().nth(left).map_or(0, |(at, _)| at);
        let Some(space) = run.text[from..].find(' ') else {
            return index + 1;
        };
        let rest = run.text.split_off(from + space + 1);
        if rest.is_empty() {
            return index + 1;
        }
        let mut tail = items[index].clone();
        if let Item::Styled { run, .. } = &mut tail {
            run.text = rest;
        }
        items.insert(index + 1, tail);
        return index + 1;
    }
    items.len()
}

/// How far down a primitive paints, from the drawing's origin: the top and
/// foot of its marks, grown by the reach of their strokes; `None` for one
/// that paints nothing.
fn extent(item: &folio_core::layout::resolved::ResolvedItem) -> Option<(Abs, Abs)> {
    fn grow(out: &mut Option<(Abs, Abs)>, y0: Abs, y1: Abs) {
        *out = Some(match *out {
            None => (y0, y1),
            Some((a, b)) => (a.min(y0), b.max(y1)),
        });
    }
    let mut out: Option<(Abs, Abs)> = None;
    let mut last = Point::zero();
    for mark in &item.marks {
        let reach = mark.stroke.as_ref().map_or(Abs::zero(), |s| {
            s.thickness / 2.0 * s.miter_limit.get().max(std::f64::consts::SQRT_2)
        });
        for path_item in mark.path.0.iter() {
            let points: &[Point] = match path_item {
                folio_component::PathItem::MoveTo(p) | folio_component::PathItem::LineTo(p) => {
                    std::slice::from_ref(p)
                }
                // A curve by points along it, not its control points, as
                // layout measures it.
                folio_component::PathItem::CubicTo(a, b, c) => {
                    let p0 = last;
                    for step in 1..=16 {
                        let t = f64::from(step) / 16.0;
                        let u = 1.0 - t;
                        let y = p0.y * (u * u * u)
                            + a.y * (3.0 * u * u * t)
                            + b.y * (3.0 * u * t * t)
                            + c.y * (t * t * t);
                        grow(&mut out, y - reach, y + reach);
                    }
                    last = *c;
                    &[]
                }
                folio_component::PathItem::ClosePath => &[],
            };
            for p in points {
                grow(&mut out, p.y - reach, p.y + reach);
                last = *p;
            }
        }
    }
    out
}
