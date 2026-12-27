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

use folio_component::{Abs, Fragment, FragmentItem, Location, Point, Size};
use folio_core::style::Properties;
use folio_core::text::{TextBlock, TextFlow};
use folio_ooxml::content::{EMU_PER_PT, Picture};
use folio_ooxml::docx::dotx::{Dotx, DotxStyleKind};
use folio_ooxml::docx::drawing::{
    Anchored, Distance, Floated, InlineDrawing, Position, Relative, Wrap,
};
use folio_ooxml::docx::{Block, FrameSide, Inline, Paragraph, ParagraphFormat, ParagraphStyle};
use folio_ooxml::provenance::ProvenanceId;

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
    let boxed = folio_core::layout::BlockBox::for_office(&block.style, cx.props, block.span);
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
    pages: &'p folio_core::layout::Pages,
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
    pages: &folio_core::layout::Pages,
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
        let boxed = folio_core::layout::BlockBox::for_office(&block.style, props, block.span);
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
    pages: &folio_core::layout::Pages,
    floats: &super::drawing::Floats,
    made: &super::styles::Made,
) {
    let paragraphs = &floats.paragraphs;
    let decorated = std::mem::take(&mut cx.backdrops);
    let wanted: Vec<Location> = decorated.iter().map(|d| d.block.location).collect();
    let all = slices(pages, &wanted);
    for Decorated {
        block,
        drafts: range,
    } in decorated
    {
        // A rounded block's corners are drawn behind its text with its
        // backdrop, or alone ([`super::rounded`]), and so is the frame of
        // one that holds a display formula ([`super::framing`]).
        let drawn_frame = super::framing::drawn(cx, block);
        let rounded = cx.behind.contains(&block.location) || drawn_frame;
        if block.backdrop.is_none() && !rounded {
            continue;
        }
        // The block's own grid, below its borders, and what its template
        // draws, above them.
        let nothing = folio_core::text::TextBackdrop {
            items: ecow::EcoVec::new(),
            slice: block.backdrop.as_ref().is_some_and(|b| b.slice),
        };
        let (grid, drawn) = block.backdrop.as_ref().map_or((None, None), |b| b.layers());
        let drawn = drawn.unwrap_or(nothing);
        let Some(laid) = all.get(&block.location) else {
            skipped(cx, block);
            continue;
        };
        // An element shown with a header and a body is a one-cell table:
        // its first draft marks the table, the next its cell's first
        // paragraph.
        // So is a rounded block drawn behind its text, with or without one,
        // and an answer over its space ([`super::overlay`]).
        let in_cell = (rounded
            || cx.framing.contains(&block.location)
            || super::templates::template_header(block).is_some())
            && drafts
                .get(range.start)
                .is_some_and(|d| matches!(d.items.as_slice(), [Item::Table(_)]));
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
        // A draft a slice can be anchored at: a paragraph of text, not a
        // table's mark nor a space `hidden` or `space` keeps, unless the
        // block holds nothing else.
        let holds = |d: &Draft| {
            !d.items
                .iter()
                .any(|i| matches!(i, Item::Table(_)) || !rooms && matches!(i, Item::Space { .. }))
        };
        // Nor one in a text box, a note or the row of an item that is a
        // formula, whose paragraphs hold no anchored
        // drawings.
        let boxed_in: Vec<Range<usize>> = (floats.list.iter())
            .map(|f| f.drafts.clone())
            .filter(|f| f.start >= range.start && f.end <= range.end && *f != range)
            .collect();
        let away: Vec<usize> = (range.clone())
            .filter(|d| {
                cx.notes.holds(*d)
                    || boxed_in.iter().any(|f| f.contains(d))
                    || super::tables::in_item(cx, *d)
            })
            .collect();
        let anchorable = |drafts: &[Draft], d: usize| !away.contains(&d) && holds(&drafts[d]);
        // Whether a draft keeps room: a space of no height is no paragraph
        // in Word, and what is anchored at it is not there either.
        let tall = |d: &Draft| {
            d.items.iter().any(|i| match i {
                Item::Space { location, part } => pages
                    .spaces
                    .iter()
                    .any(|s| s.location == *location && s.part == *part && s.height > Abs::zero()),
                _ => false,
            })
        };
        // The element whose space a draft keeps.
        let space = |d: &Draft| {
            d.items.iter().find_map(|i| match i {
                Item::Space { location, .. } => Some(*location),
                _ => None,
            })
        };
        // Each slice after the first is anchored after the one before.
        let mut after = range.start;
        let boxed = folio_core::layout::BlockBox::for_office(&block.style, cx.props, block.span);
        let thickness =
            |s: &Option<folio_component::Stroke>| s.as_ref().map_or(Abs::zero(), |s| s.thickness);
        let inset_top = thickness(&boxed.border.top) + boxed.padding.top;
        let inset_left = thickness(&boxed.border.left) + boxed.padding.left;
        let id = cx.id(block.span, block.location);
        let name = format!("{} backdrop", block.element.name);
        // With `backdrop-break: slice`, a block broken across pages draws
        // in each slice its part of the backdrop fitted to the slices
        // stacked, cut at the breaks: the primitives a slice holds whole
        // are shapes, those a break cuts, which Word cannot cut, a picture
        // of their parts. A stack too tall draws each slice whole, as
        // layout does.
        // Taller by what Word leaves above the first line of a page and
        // Folio does not.
        let heights: Vec<Abs> = (laid.iter().enumerate())
            .map(|(k, &(page, at, slice))| {
                let height = slice.size.height;
                let body = pages.pages[page].master.body;
                let starts = (at.y - body.origin.y).to_pt().abs() < 0.01;
                let more = match laid.len() > 1 && !rooms && starts {
                    true => {
                        let on = (&range, page, k == 0);
                        page_leading((cx, made), drafts, pages, paragraphs, on, |p| {
                            held_in(cx.props, block, p)
                        })
                    }
                    false => Abs::zero(),
                };
                height.max((height + more).min(body.size.height))
            })
            .collect();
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
            false => &laid[..],
        };
        // The padding of a block broken across pages, drawn once, but on a
        // baseline grid, whose rows are padded to it.
        if let Some([Item::Table(table)]) = drafts.get(range.start).map(|d| d.items.as_slice())
            && in_cell
            && !rooms
            && laid.len() > 1
            && laid
                .iter()
                .all(|(page, ..)| pages.pages[*page].master.grid.is_none())
        {
            super::tables::part_padding(cx, *table);
        }
        // The top margin of its one-cell table's body, which Word sets at the
        // top of each page the cell goes on to.
        let cell_top = match drafts.get(range.start).map(|d| d.items.as_slice()) {
            Some([Item::Table(table)]) if in_cell => {
                super::styles::points(super::tables::body_top(cx, *table))
            }
            _ => Abs::zero(),
        };
        // The drafts in the cells of the tables it holds.
        let celled: Vec<Range<usize>> = (range.start + usize::from(in_cell)..range.end)
            .filter_map(|d| match drafts[d].items.as_slice() {
                [Item::Table(table)] => Some(d + 1..super::tables::end(cx, *table)?),
                _ => None,
            })
            .collect();
        let ruled = match cx.lined.get(&block.location).filter(|_| drawn_frame) {
            Some(lined) => ruled_slices(&boxed, laid, lined),
            None => Vec::new(),
        };
        let mut above = Abs::zero();
        let last = laid.len().saturating_sub(1);
        // Whether a slice of it is anchored, which the export report says
        // follows Folio's pages (D-1241-1).
        let mut framed = false;
        for (k, &(page, at, slice)) in laid.iter().enumerate() {
            let mut size = match joined {
                true => stacked,
                false => Size::new(slice.size.width, heights[k]),
            };
            // A later slice that starts its page's body, the only one on the
            // page: placed from the body's top, wherever Word breaks the
            // lines that stand on the page (#1727).
            let body = pages.pages[page].master.body;
            let at_top = k > 0
                && !rooms
                && (at.y - body.origin.y).to_pt().abs() < 0.01
                && laid.iter().filter(|(p, ..)| *p == page).count() == 1;
            let offset = above;
            above += size.height;
            // The ruled lines of its own the slice holds.
            let lines = ruled.get(k).cloned().unwrap_or(0..0);
            // The lines of the element's paragraphs the slice holds, those
            // of a table's cells in it aside, from which Word measures.
            let held: Vec<(usize, usize)> = match at_top {
                false => Vec::new(),
                true => pages.pages[page]
                    .lines
                    .iter()
                    .filter_map(|l| {
                        let draft = (after..range.end).find(|d| {
                            paragraphs.get(d) == Some(&l.paragraph)
                                && anchorable(drafts, *d)
                                && !celled.iter().any(|c| c.contains(d))
                        })?;
                        Some((draft, l.line))
                    })
                    .chain(lines.clone().map(|d| (d, 0)))
                    .collect(),
            };
            // The paragraph that starts nearest the slice's middle, which is
            // on the page in Word too where its breaks are a few lines off;
            // else the middle line of the one paragraph on the page.
            let starts = |d: &usize| {
                (pages.pages[page].lines.iter())
                    .any(|l| l.line == 0 && paragraphs.get(d) == Some(&l.paragraph))
            };
            // Where it holds no text, only display formulas, the paragraph of
            // text that starts next on the page after the element: Word
            // keeps a formula on a line of its own only alone in its
            // paragraph, so one of them holds it only where none does
            // (measured, #1767).
            let beside = |drafts: &[Draft]| {
                (range.end..drafts.len())
                    .take_while(|d| !matches!(drafts[*d].items.as_slice(), [Item::Table(_)]))
                    .find(|d| {
                        starts(d)
                            && holds(&drafts[*d])
                            && !cx.displays.contains_key(d)
                            && !cx.notes.holds(*d)
                            && !floats.list.iter().any(|f| f.drafts.contains(d))
                    })
            };
            let formula = |drafts: &[Draft]| {
                (after + 1..range.end).find(|d| {
                    let at = cx.displays.get(d).and_then(|l| top_of(slice, *l));
                    at.is_some() && anchorable(drafts, *d)
                })
            };
            // Whether it holds one that starts there, which holds it.
            let texts = match at_top {
                true => !held.is_empty(),
                false => (after + 1..range.end).any(|d| anchorable(drafts, d) && starts(&d)),
            } || !lines.is_empty();
            // The rows of items that are formulas hold none at all.
            let row = |_: &[Draft]| {
                (after + 1..range.end).find(|d| {
                    let at = cx.displays.get(d).and_then(|l| top_of(slice, *l));
                    at.is_some() && super::tables::in_item(cx, *d)
                })
            };
            let alone = (k > 0 && !rooms && !texts)
                .then(|| formula(drafts).or_else(|| row(drafts)))
                .flatten();
            let outside = alone.and_then(|_| beside(drafts));
            // The empty paragraph below the last row holds the last slice
            // where nothing beside it does ([`super::framing::foot`]).
            let foot = || {
                (after + 1..range.end)
                    .rev()
                    .find(|&d| anchorable(drafts, d))
                    .filter(|&d| k == last && drafts[d].items.is_empty())
            };
            let own = alone.filter(|_| at_top && outside.is_none());
            let held = match own.and_then(|d| match away.contains(&d) {
                true => foot(),
                false => Some(d),
            }) {
                Some(d) => vec![(d, 0)],
                None => held,
            };
            let middle = held.len() / 2;
            let inside = held
                .iter()
                .enumerate()
                .filter(|(_, (_, line))| *line == 0)
                .min_by_key(|(i, _)| i.abs_diff(middle))
                .or_else(|| held.iter().enumerate().nth(middle))
                .map(|(_, held)| *held);
            // Its cell's margin stands above the text of its last slice too,
            // which reaches so much further down, a backdrop of its own aside.
            if k == last
                && (inside.is_some() || at_top && outside.is_some())
                && drawn.items.is_empty()
                && grid.is_none()
            {
                size.height = (size.height + cell_top).min(body.size.height);
            }
            // The draft the slice's group is anchored at.
            let draft = match k {
                _ if outside.is_some() => outside,
                _ if inside.is_some() => inside.map(|(draft, _)| draft),
                0 if rooms => (range.start..range.end).find(|&d| tall(&drafts[d])),
                0 => (range.start..range.end).find(|&d| anchorable(drafts, d)),
                // The first space the slice before does not hold too.
                _ if rooms => (after + 1..range.end).find(|&d| {
                    tall(&drafts[d])
                        && space(&drafts[d]).is_some_and(|l| {
                            top_of(slice, l).is_some() && top_of(laid[k - 1].2, l).is_none()
                        })
                }),
                _ => (after..range.end)
                    .find(|&d| {
                        d > after
                            && anchorable(drafts, d)
                            && paragraphs.get(&d).is_some_and(|p| {
                                pages.pages[page]
                                    .lines
                                    .iter()
                                    .any(|l| l.paragraph == *p && l.line == 0)
                            })
                    })
                    .or_else(|| formula(drafts))
                    .or_else(|| lines.clone().next()),
            };
            let Some(draft) = draft else {
                // Nothing to draw behind.
                if size.height <= Abs::zero() {
                    continue;
                }
                let message = match k {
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
                cx.warn_once("backdrop-unanchored", block.span, message);
                continue;
            };
            // The next slice is after what this one holds.
            after = alone.filter(|_| outside.is_some()).unwrap_or(draft);
            // How far below the slice's top its anchor paragraph starts: a
            // later slice's, below what goes on from the page before, such
            // as the lines of a paragraph broken across the pages, which
            // the group must reach up over (#1241).
            let below = match k {
                _ if inside.is_some() || outside.is_some() => Abs::zero(),
                0 => Abs::zero(),
                _ if lines.contains(&draft) => line_top(&boxed, slice, &ruled, k),
                _ => space(&drafts[draft])
                    .or_else(|| {
                        let p = cx.collected.paragraphs.get(*paragraphs.get(&draft)?)?;
                        Some(p.location)
                    })
                    .or_else(|| cx.displays.get(&draft).copied())
                    .and_then(|l| top_of(slice, l))
                    .unwrap_or(Abs::zero()),
            };
            // The backdrop resolved for the slice: fitted to the slice with
            // `clone`; with `slice`, fitted to the slices stacked, moved up
            // by the slices above, the primitives the slice holds whole
            // kept as shapes and those a break cuts drawn as a picture of
            // their parts, which Word cannot cut.
            let fitted = if sliced { stacked } else { size };
            // A rounded block's own box as Folio draws it in the slice:
            // its background and borders, and its header's.
            let decorations = match rounded {
                true => super::rounded::decorations(cx, block, slice, size, k == 0, k == last),
                false => Vec::new(),
            };
            let resolved = match drawn.items.is_empty() {
                true => None,
                false => folio_core::layout::resolve_backdrop(&drawn, fitted),
            };
            // The grid's lines, inside the corners the block is drawn with.
            let ends = (k == 0, k == last);
            let radii = match rounded || !super::rounded::rounds(&boxed) {
                // As its first and last slices are rounded.
                true if sliced => {
                    let first = boxed.radii(laid[0].2.size, true, false);
                    let end = boxed.radii(laid[last].2.size, false, true);
                    std::array::from_fn(|i| first[i].max(end[i]))
                }
                true => boxed.radii(fitted, ends.0, ends.1),
                false => [0.0; 4],
            };
            let lines = grid.as_ref().map_or_else(Vec::new, |grid| {
                let slice = sliced.then_some((offset, size.height));
                crate::office_shapes::background_grid(grid, fitted, radii, slice, id)
            });
            let Some((mut resolved, origin)) = resolved.or_else(|| {
                (rounded || !lines.is_empty()).then(|| {
                    (
                        folio_core::layout::resolved::ResolvedDrawing::empty(),
                        Point::zero(),
                    )
                })
            }) else {
                // A backdrop that draws nothing, over a background then
                // drawn by none.
                if boxed.background.is_some() {
                    skipped(cx, block);
                }
                continue;
            };
            let origin = match sliced {
                true => Point::new(origin.x, origin.y - offset),
                false => origin,
            };
            let mut cut = Vec::new();
            if sliced {
                let (top, bottom) = (
                    (k != 0).then_some(Abs::zero()),
                    (k != last).then_some(size.height),
                );
                let mut kept = ecow::EcoVec::new();
                // Whether a primitive the slice keeps comes after one a
                // break cuts, which a picture above the group would cover.
                let mut covered = false;
                for item in resolved.items.iter() {
                    match extent(item).map(|(y0, y1)| (y0 + origin.y, y1 + origin.y)) {
                        // Wholly above or below the slice: drawn elsewhere.
                        Some((_, y1)) if top.is_some_and(|t| y1 <= t) => {}
                        Some((y0, _)) if bottom.is_some_and(|b| y0 >= b) => {}
                        Some((y0, y1))
                            if top.is_none_or(|t| y0 >= t) && bottom.is_none_or(|b| y1 <= b) =>
                        {
                            covered |= !cut.is_empty();
                            kept.push(item.clone())
                        }
                        Some(_) => cut.push((item.provenance.span, item.provenance.location)),
                        None => {}
                    }
                }
                resolved.items = kept;
                // Out of drawing order, the slice is one picture of its part.
                if covered {
                    resolved.items = ecow::EcoVec::new();
                    cut = drawn.items.iter().map(|i| (i.span, i.location)).collect();
                }
            }
            let ids: HashMap<(folio_syntax::Span, Location), _> = drawn
                .items
                .iter()
                .map(|item| ((item.span, item.location), cx.id(item.span, item.location)))
                .collect();
            let mut provenance = |span, location| ids.get(&(span, location)).copied().unwrap_or(id);
            let mut label = |_: &folio_core::layout::resolved::ResolvedLabel| None;
            let mut shapes = crate::office_shapes::drawing(
                &resolved,
                size,
                origin,
                &name,
                id,
                &mut crate::office_shapes::Names {
                    id: &mut provenance,
                    label: &mut label,
                },
            );
            // The element's background, at the back of the group, as
            // Word draws a group behind the text below the text's shading
            // (SPEC §11.2): the slice's box filled.
            // A rounded block's, as Folio draws it. The block's grid lies
            // over it and below the borders.
            let filled = usize::from(boxed.background.is_some());
            if rounded {
                let at = |p: Point| -> folio_ooxml::shapes::Pt { (emu(p.x), emu(p.y)) };
                let drawn: Vec<_> = decorations
                    .iter()
                    .filter_map(|(offset, shape)| {
                        let at = |p: Point| at(p + *offset);
                        crate::office_shapes::mark_shape(
                            shape,
                            format!("{} border", block.element.name),
                            id,
                            &at,
                        )
                    })
                    .map(folio_ooxml::shapes::Item::Shape)
                    .collect();
                shapes.items.splice(0..0, drawn);
                let at = filled.min(shapes.items.len());
                shapes.items.splice(at..at, lines);
            } else {
                shapes.items.splice(0..0, lines);
                if let Some(folio_component::Paint::Solid(color)) = &boxed.background {
                    shapes.items.insert(
                        0,
                        folio_ooxml::shapes::Item::Shape(folio_ooxml::shapes::Shape {
                            name: format!("{} background", block.element.name),
                            geometry: folio_ooxml::shapes::Geometry::Preset {
                                kind: folio_ooxml::shapes::Preset::Rect,
                                at: (0, 0),
                                width: emu(size.width),
                                height: emu(size.height),
                            },
                            fill: Some(folio_ooxml::shapes::Rgba::opaque(folio_ooxml::theme::Rgb(
                                color.r, color.g, color.b,
                            ))),
                            line: None,
                            text: None,
                            provenance: id,
                        }),
                    );
                }
            }
            // What the backdrop draws in the slice, of the primitives
            // `keep` keeps, over the background where `filled`.
            let part = |keep: &dyn Fn(&folio_core::text::BackdropItem) -> bool, filled: bool| {
                let backdrop = folio_core::text::TextBackdrop {
                    items: drawn.items.iter().filter(|i| keep(i)).cloned().collect(),
                    slice: drawn.slice,
                };
                let mut fragment = Fragment::new(size);
                let grid = || match (&grid, sliced) {
                    (Some(grid), true) => folio_core::layout::grid_slice(
                        grid,
                        stacked,
                        offset,
                        size.height,
                        (k == 0, k == last),
                        radii,
                    ),
                    (Some(grid), false) => folio_core::layout::background_grid(grid, size, radii),
                    (None, _) => Vec::new(),
                };
                if filled && rounded {
                    let fills = usize::from(boxed.background.is_some());
                    for (i, (offset, shape)) in decorations.iter().enumerate() {
                        if i == fills {
                            fragment.items.extend(grid());
                        }
                        fragment.push(
                            *offset,
                            FragmentItem::shape(
                                shape.clone(),
                                folio_core::span_map::source_ref(block.span),
                            ),
                        );
                    }
                    if decorations.len() <= fills {
                        fragment.items.extend(grid());
                    }
                } else if filled {
                    if let Some(paint) = &boxed.background {
                        fragment.push(
                            Point::zero(),
                            FragmentItem::shape(
                                folio_component::Shape::filled(
                                    folio_component::Path::rect(size.width, size.height),
                                    paint.clone(),
                                ),
                                folio_core::span_map::source_ref(block.span),
                            ),
                        );
                    }
                    fragment.items.extend(grid());
                }
                fragment.items.extend(match sliced {
                    true => folio_core::layout::backdrop_slice_items(
                        &backdrop,
                        stacked,
                        offset,
                        size.height,
                        k == 0,
                        k == last,
                    ),
                    false => folio_core::layout::backdrop_items(&backdrop, size),
                });
                fragment
            };
            let picture_of = |cx: &mut Cx<'_>, fragment: &Fragment| {
                cx.render
                    .exporter
                    .svg_of(fragment, Some(""))
                    .map(|image| Picture {
                        image,
                        width: emu(size.width),
                        height: emu(size.height),
                        alt: String::new(),
                        provenance: id,
                        clip: None,
                    })
            };
            // A cell without a header aligns its content, which then stands
            // below the room `align-content` leaves above it.
            let room = match in_cell && super::templates::template_header(block).is_none() {
                true => cx
                    .aligned_box(block)
                    .map_or(Abs::zero(), |(_, room)| room.above),
                false => Abs::zero(),
            };
            let mut at_place = place(in_cell, inset_left, inset_top + room, below, at, k);
            if inside.is_some() {
                at_place.1 = Position::Offset(Relative::Margin, -emu(cell_top));
            }
            // The cell's top margin is not its padding, by what Word sets the
            // text further down or up in its lines (D-1780-1), and the
            // paragraph may stand in a cell of a table the element holds.
            if k == 0 {
                let (right, down) = super::tables::inset(cx, &range, in_cell, draft);
                if let Position::Offset(Relative::Column, offset) = &mut at_place.0 {
                    *offset -= emu(right);
                }
                if let Position::Offset(Relative::Paragraph, offset) = &mut at_place.1 {
                    *offset -= emu(down);
                }
            }
            // Beside the element, where layout sets the slice on its page.
            if outside.is_some() {
                at_place = (
                    Position::Offset(Relative::Page, emu(at.x)),
                    Position::Offset(Relative::Margin, emu(at.y - body.origin.y)),
                );
            }
            let mut anchors = Vec::new();
            if !shapes.items.is_empty() {
                // Its picture, the fallback of applications that do not read
                // Word's groups, and its whole where it cannot be shapes.
                // Of the primitives it holds, not the cut ones above it.
                let uncut =
                    |i: &folio_core::text::BackdropItem| !cut.contains(&(i.span, i.location));
                let Some(picture) = picture_of(cx, &part(&uncut, true)) else {
                    skipped(cx, block);
                    continue;
                };
                let content = match folio_ooxml::shapes::coverage(&shapes) {
                    Ok(()) => Floated::Drawing(Box::new(InlineDrawing {
                        drawing: shapes,
                        fallback: picture,
                        position: None,
                    })),
                    Err(uncovered) => {
                        cx.pictures.push(folio_ooxml::shapes::Fallback {
                            element: block.element.name.to_string(),
                            uncovered,
                        });
                        Floated::Picture(picture)
                    }
                };
                anchors.push(anchored_at(content, size, at_place, &name, id));
            }
            let cut_picture = match cut.is_empty() {
                true => None,
                false => {
                    let picture =
                        picture_of(cx, &part(&|i| cut.contains(&(i.span, i.location)), false));
                    if picture.is_none() {
                        skipped(cx, block);
                    }
                    picture
                }
            };
            if let Some(picture) = cut_picture {
                let name = format!("{name} cut");
                anchors.push(anchored_at(
                    Floated::Picture(picture),
                    size,
                    at_place,
                    &name,
                    id,
                ));
            }
            framed |= !anchors.is_empty();
            // A slice placed from the page's top stands where it is.
            if !anchors.is_empty() && !in_cell && inside.is_none() && outside.is_none() {
                let top = pages.pages[page].master.body.origin.y;
                cx.raised.push(Raised {
                    draft,
                    first: k == 0,
                    drawn: drawn_frame,
                    strut: k == 0 && drawn_frame && drafts[draft].items.is_empty(),
                    provenance: id,
                    frame: match k {
                        0 if !starts_framed(cx.props, block) => {
                            frame_of(cx.props, block).0.and_then(|b| b.top)
                        }
                        _ => None,
                    },
                    page_top: match k {
                        0 => page > 0 && (at.y - top).to_pt() < 0.01,
                        _ => below <= Abs::zero(),
                    },
                });
            }
            // In drawing order: the group, then the cut parts above it.
            let index = match inside {
                Some((_, line)) if line > 0 => {
                    let of = pages
                        .pages
                        .iter()
                        .flat_map(|p| p.lines.iter())
                        .filter(|l| Some(&l.paragraph) == paragraphs.get(&draft))
                        .map(|l| l.line + 1)
                        .max();
                    at_line(&mut drafts[draft].items, line, of.unwrap_or(line + 1))
                }
                _ => 0,
            };
            for anchored in anchors.into_iter().rev() {
                drafts[draft]
                    .items
                    .insert(index, Item::Inline(Inline::Anchored(Box::new(anchored))));
            }
        }
        if framed {
            cx.from_pages.push((block.element.name.to_string(), id));
        }
    }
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
    boxed: &folio_core::layout::BlockBox,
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
fn line_top(
    boxed: &folio_core::layout::BlockBox,
    slice: &Fragment,
    ruled: &[Range<usize>],
    k: usize,
) -> Abs {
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
