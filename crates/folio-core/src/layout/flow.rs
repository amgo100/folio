//! The flow of a build (SPEC §7.1): its blocks and lines flattened into
//! what the page builder breaks.
//!
//! The flow is a sequence of *leaves* (paragraphs, sized content such as
//! displays and the ruled lines of SPEC §6.3, and empty blocks), with
//! a *boundary* before each and one after the last. A boundary says what
//! lies between two leaves: where blocks end and start, their padding,
//! borders and spaces, and half the leading of the paragraphs on either
//! side. It also says what a page break there costs. The page builder
//! breaks each paragraph into lines at the width of the region it starts
//! in ([`ParagraphInfo::at_width`]), and the boundaries between its lines
//! ([`Item::between`]) hold the leading and what a break between them
//! costs. Pages break only at boundaries, so a line is never split, and
//! the page builder decides by these costs alone.
//!
//! **Spaces.** `space-after` and `space-before` meet at a boundary and
//! collapse to the largest of the spaces that meet, unless padding or a
//! border separates them; a block's space lies outside its box. Half the
//! leading of a paragraph lies above its first line and below its last,
//! inside its block, so consecutive paragraphs are a leading apart where
//! no space separates them. At a page break the spaces and the leading of
//! the boundary are dropped, the padding and borders of the blocks that
//! end there stay on the page, and those of the blocks that start there
//! move to the next. The decoration of a block broken across pages is
//! sliced: its top border is drawn where it starts, its bottom border where
//! it ends.
//!
//! **Costs.** A break between the lines of a paragraph that leaves fewer
//! than `orphans` lines on the page or fewer than `widows` on the next
//! costs [`WIDOW`]; a break directly after a block with `keep-with-next`,
//! or inside one with `keep-together`, costs [`KEEP`]; inside a block with
//! `breakable: false`, [`UNBREAKABLE`]; inside one with `keep-on-spread`,
//! [`KEEP`] where the page is the last of its spread; inside one with
//! `break-cost`, that number, up to [`MOST_SOFT`] in all; before the line that
//! closes a template's grid, [`CLOSING`]. A block with `break-before: page`
//! forces a break before it; `odd-page` and `even-page` also ask for a page
//! of that parity, and `column` breaks nothing in a body of one column. Costs add up, and they are costs, not rules: the page
//! builder takes the cheapest break and reports the constraints it had to
//! relax (SPEC §7.2).

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{
    Abs, Color, Em, Fragment, FragmentItem, Location, Mark, Name, Paint, PictureLine, Point, Ratio,
    Scalar, Size, SourceRef, Stroke, Value,
};

// `pub(super)` while `layout::math` still names the hasher through this module.
pub(super) use crate::hash::Fx;
use crate::span_map::source_ref;
use folio_syntax::Span;
use folio_text::{Glyph, ItemKind, Shaped};

use super::cache::Cache;
use super::container::{ContainerLeaf, Containers};
use super::grid::{GridLayout, Measurer, Place, bands, total};
use super::inline::InlineBox;
use super::master::PageMaster;
use super::master::{
    AlignContent, BlockBox, BlockWidth, BreakBefore, Extend, GridSnap, MAX_RULE_LINES, Radius,
    Rules, Sides, length, space_allowance, space_scale,
};
use super::math::{Display, InRow, Lead, LineFit, Maths, display_content, in_row_with, laid_image};
use super::overlay::{OnGrid, Over, Overlay, Spare, Spares, past_line};
use super::page::{Overlaid, Placing, Reach, SizeBlock, SizeObject, SpaceHeight};
use super::paragraph::{
    BoxMetrics, LineSlot, ObjectMetrics, ParagraphInput, ParagraphLayout, ParagraphStyle,
    PicturePlace, SegmentMetrics, text_heights,
};
use super::set::set_line;
use super::{FaceMetrics, Room, input_with};
use crate::fonts::Fonts;
use crate::pipeline::slides::{PlacedArea, SlideAreas};
use crate::style::{ComputedStyle, Properties};
use crate::text::{
    SpaceKind, TableRole, Text, TextBlock, TextFlow, TextImage, TextMath, TextObject,
    TextParagraph, TextRunIn, TextSource, TextSpace,
};

/// The cost of a break that leaves a widow or an orphan (TeX's
/// `\widowpenalty` and `\clubpenalty`).
pub const WIDOW: f64 = 150.0;
/// The cost of a break that separates a block with `keep-with-next` from
/// the next, or breaks one with `keep-together`: more than any page fill
/// costs.
pub const KEEP: f64 = 10_000.0;
/// The cost of a break that leaves a page starting with a line that closes
/// a template's grid, or with a trailer: over [`KEEP`] by more than an empty
/// page and a widow cost, so that where one of the two has to give, a
/// question's total stays with its last part and the text above the part is
/// what is cut off (D-1939-1).
pub(super) const CLOSING: f64 = KEEP + 1_500.0;
/// The cost of a break inside a block with `breakable: false`.
pub const UNBREAKABLE: f64 = 100_000.0;
/// The most that the `break-cost` of the blocks a break falls in cost
/// together, however many are nested (SPEC §7.1): five empty pages, so that
/// with a page's emptiness, and a widow or two, they stay below [`KEEP`].
const MOST_SOFT: f64 = 5_000.0;
/// What a break costs between two blank leaves of hidden content that the
/// content sets with no break between them (#634): more than any break the
/// content has, so that it falls there only where nothing else fits.
const GLUED: f64 = 100.0 * UNBREAKABLE;

/// The width and offset of every paragraph's lines: the content width of
/// the block whose content it is, from the left of the body; and the
/// content width of the block of each display, by its index in
/// [`Text::maths`](crate::text::Text::maths). One walk of the blocks gives
/// both.
///
/// Without a [`Measurer`], the cells of a grid are as wide as the grid:
/// what the sizing of images reads before paragraphs are shaped. With one,
/// grids are laid out (SPEC §7.4), each cell's content is as wide as its
/// tracks, and the third value holds the grids laid out.
#[allow(clippy::too_many_arguments)]
pub(super) fn slots(
    root: &TextBlock,
    notes: &[TextBlock],
    props: &Properties,
    width: Abs,
    count: usize,
    maths: &[TextMath],
    pictures: &[Location],
    containers: &Containers,
) -> (Vec<LineSlot>, Vec<(usize, Abs)>) {
    let regions = GridRegions::Given;
    let (slots, widths, _) = slots_with(
        root, notes, props, width, count, maths, pictures, containers, regions, None,
    );
    (slots, widths)
}

/// Which regions the grids of a build stand in, narrower than their body
/// (D-1955-1).
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub(crate) enum GridRegions {
    /// Those of the layout containers that blocks and the pages of masters
    /// open: the columns of a column set.
    Pages,
    /// Those of the containers that blocks open, in content on no page of
    /// its own.
    Blocks,
    /// None: the width given is the region's own.
    Given,
}

/// The slots of [`slots`], with grids laid out by `measurer` where it is
/// given, and the grids laid out: in the region they are set in, as
/// `regions` says, where a layout container sets their flow in narrower
/// ones (SPEC §7.4, D-1955-1). A block that `fit-content` sizes is as
/// wide as `measurer` measures it, or as wide as it can be without one
/// (D-1632-1).
#[allow(clippy::too_many_arguments)]
pub(super) fn slots_with(
    root: &TextBlock,
    notes: &[TextBlock],
    props: &Properties,
    width: Abs,
    count: usize,
    maths: &[TextMath],
    pictures: &[Location],
    containers: &Containers,
    regions: GridRegions,
    measurer: Option<&mut Measurer<'_>>,
) -> (Vec<LineSlot>, Vec<(usize, Abs)>, Vec<GridLayout>) {
    let mut w = SlotWalk {
        measurer,
        grids: Vec::new(),
        areas: None,
        text_area: None,
        width,
        containers,
        regions,
        top: top_blocks(root),
        props,
        pictures,
        displays: maths
            .iter()
            .enumerate()
            .filter(|(_, m)| m.display)
            .map(|(i, m)| (m.location, i))
            .collect(),
        slots: vec![
            LineSlot {
                offset: Abs::zero(),
                width,
            };
            count
        ],
        widths: Vec::new(),
    };
    let root_box = BlockBox::of(&root.style, props, root.span, Abs::zero(), width);
    w.walk(root, &root_box, root_box.content(), true, None);
    // A footnote's block is as wide as the body (SPEC §7.8).
    for note in notes {
        let note_box = BlockBox::of(&note.style, props, note.span, Abs::zero(), width);
        w.walk(note, &note_box, note_box.content(), false, None);
    }
    (w.slots, w.widths, w.grids)
}

/// The block whose children are the top-level blocks of the build's flow,
/// `root`: the root itself, or the only section it holds, such as a
/// document's of one section (#1120).
fn top_blocks(root: &TextBlock) -> &TextBlock {
    match root.children.as_slice() {
        [TextFlow::Block(b)]
            if b.element.namespace.is_none() && b.element.name.as_str() == "section" =>
        {
            b
        }
        _ => root,
    }
}

/// Whether `block` is a grid or holds one, at any depth.
fn holds_grid(block: &TextBlock) -> bool {
    matches!(block.table, Some(TableRole::Grid { .. }))
        || block
            .children
            .iter()
            .any(|child| matches!(child, TextFlow::Block(b) if holds_grid(b)))
}

/// The walk of [`slots_with`].
struct SlotWalk<'a, 'm, 'p> {
    props: &'a Properties,
    pictures: &'a [Location],
    displays: HashMap<Location, usize>,
    slots: Vec<LineSlot>,
    widths: Vec<(usize, Abs)>,
    measurer: Option<&'m mut Measurer<'p>>,
    grids: Vec<GridLayout>,
    areas: Option<&'a SlideAreas>,
    /// The regions of the slide's container in the area `body`, which it
    /// opens there (D-1640-1), with the area's index.
    text_area: Option<(usize, RegionContent)>,
    width: Abs,
    containers: &'a Containers,
    regions: GridRegions,
    top: &'a TextBlock,
}

/// How a block stands in a region of a layout container that is narrower
/// than its box in the flow's body: the grids in it are sized there.
struct InRegion {
    /// Its box there.
    boxed: Arc<BlockBox>,
    /// The box `align-box: body` stands for there ([`frames`]).
    body: (Abs, Abs),
    /// The container, with the whole width it sets a block across its
    /// regions at, for a block that it sees (#1197).
    sees: Option<(usize, (Abs, Abs))>,
}

/// The content of a block in the regions of a layout container, for the
/// blocks in it ([`InRegion`]).
#[derive(Copy, Clone)]
struct RegionContent {
    content: (Abs, Abs),
    body: (Abs, Abs),
    sees: Option<(usize, (Abs, Abs))>,
}

impl<'a> SlotWalk<'a, '_, '_> {
    /// `body` is the box `align-box: body` stands for ([`frames`]), and
    /// `paged` whether a block here that names a page master starts its
    /// pages, as one in a cell, a float, a note or a container does not.
    /// `region` is how the block stands in a container's narrower region,
    /// where it is in one.
    fn walk(
        &mut self,
        block: &'a TextBlock,
        boxed: &BlockBox,
        body: (Abs, Abs),
        paged: bool,
        region: Option<InRegion>,
    ) {
        // The blocks of a slide in the areas of its layout, each as wide as
        // its area (SPEC §11.3, D-1640-1).
        if let Some(areas) = block.areas.as_deref() {
            self.areas = Some(areas);
            self.text_area = self.text_area(block, areas);
        }
        let (offset, width) = boxed.content();
        if block.part.is_none()
            && let Some(&i) = self.displays.get(&block.location)
        {
            self.widths.push((i, width));
        }
        // A grid is sized at the width of the region it is set in.
        let set = region.as_ref().map_or(boxed, |r| &*r.boxed);
        let grid = match (&block.table, self.measurer.as_deref_mut()) {
            (Some(TableRole::Grid { .. }), Some(measurer)) => Some(measurer.grid(block, set)),
            _ => None,
        };
        if let Some(mut layout) = grid {
            let at = set.content().0;
            layout.dx = at - offset;
            layout.narrowed = region.is_some();
            for (child, place) in block.children.iter().zip(layout.places.iter()) {
                let (x, width) = layout.cell_box(place, at);
                match child {
                    TextFlow::Paragraph(i) => {
                        if let Some(slot) = self.slots.get_mut(*i) {
                            *slot = LineSlot { offset: x, width };
                        }
                    }
                    TextFlow::Block(b) => {
                        let cell = BlockBox::of(&b.style, self.props, b.span, x, width);
                        self.walk(b, &cell, cell.content(), false, None);
                    }
                }
            }
            self.grids.push(layout);
            return;
        }
        // The box of a block whose own master's page opens a container is
        // that container's (#1120).
        let own = self.containers.find(&block.style, self.props);
        let framed = block.float
            || own.is_some()
            || (paged && self.containers.opens_on(&boxed.break_before));
        let (body, inside) = match framed {
            true => ((offset, width), false),
            false => (body, paged),
        };
        let (content, run) = self.contents(block, boxed, paged, own, region);
        for child in &block.children {
            match child {
                TextFlow::Paragraph(i) => {
                    if let Some(slot) = self.slots.get_mut(*i) {
                        *slot = LineSlot { offset, width };
                    }
                }
                // A block in the margin is laid out apart, as wide as the
                // body until its column's width is known (SPEC §7.6).
                TextFlow::Block(b) if b.margin => {
                    let note = BlockBox::of(&b.style, self.props, b.span, Abs::zero(), self.width);
                    self.walk(b, &note, note.content(), false, None);
                }
                TextFlow::Block(b) => {
                    let area = self.areas.and_then(|areas| area_of(areas, b));
                    let text = area.and_then(|(at, _)| {
                        let (index, content) = self.text_area?;
                        (at == index).then_some(content)
                    });
                    let area = area.map(|(_, area)| area_box(block.span, area).content());
                    // An area is the body's box for the blocks in it.
                    let (parent, body, paged) = match area {
                        Some(area) => (area, area, false),
                        None => (boxed.content(), body, inside),
                    };
                    let child = self.child_box(parent, body, b);
                    // A block of the body that names a master of its own is
                    // in no run of its page's container.
                    let content = match run {
                        _ if area.is_some() => text,
                        true if matches!(child.break_before, BreakBefore::Named(_)) => None,
                        _ => content,
                    };
                    // A block of a run stands in the container's flow, as
                    // one with a region does.
                    let in_run = run
                        && area.is_none()
                        && !matches!(child.break_before, BreakBefore::Named(_));
                    let apart = (content.is_some() || in_run) && self.on_page(b);
                    let content = content.filter(|_| !apart);
                    let region = content.map(|content| self.in_region(block, b, content));
                    self.walk(b, &child, body, paged && (!in_run || apart), region);
                }
            }
        }
    }

    /// [`child_box`], measured by the walk's measurer.
    fn child_box(
        &mut self,
        parent: (Abs, Abs),
        body: (Abs, Abs),
        block: &TextBlock,
    ) -> Arc<BlockBox> {
        child_box(
            parent,
            body,
            block,
            self.props,
            self.pictures,
            |b, available| {
                self.measurer
                    .as_deref_mut()
                    .map_or(available, |m| m.block_measures(b, available).max)
            },
        )
    }

    /// Whether `block`, in a layout container's flow, is a float for the
    /// page's float areas (`float-area: page`, SPEC §7.5), as wide as it is
    /// in the body.
    fn on_page(&self, block: &TextBlock) -> bool {
        for_page(block, self.props)
    }

    /// The content of `block` in the narrower regions its children are set
    /// in, where a layout container it opens, `own`, or the page of its
    /// master, or one around it (`region`) has such regions; and whether
    /// the children are the top-level blocks of the body, in runs of their
    /// page's container ([`Builder::body_runs`]).
    fn contents(
        &self,
        block: &TextBlock,
        boxed: &BlockBox,
        paged: bool,
        own: Option<(usize, Value)>,
        region: Option<InRegion>,
    ) -> (Option<RegionContent>, bool) {
        // Without grids to size, nobody asks.
        if self.measurer.is_none() || self.regions == GridRegions::Given {
            return (None, false);
        }
        let around = region.map(|r| RegionContent {
            content: r.boxed.content(),
            body: match block.float || own.is_some() {
                true => r.boxed.content(),
                false => r.body,
            },
            sees: r.sees,
        });
        let named = match &boxed.break_before {
            BreakBefore::Named(name) => Some(name),
            _ => None,
        };
        let pages = paged && self.regions == GridRegions::Pages;
        let (opened, location, style, run) = if let Some((index, trigger)) = own {
            // The slide's area for its text opens the slide's container.
            if self.text_area.is_some() && block.areas.is_some() {
                return (around, false);
            }
            ((index, trigger), block.location, &block.style, false)
        } else if let Some((index, trigger, style)) = named
            .filter(|_| pages)
            .and_then(|name| self.containers.on_master(Some(name)))
        {
            ((index, trigger.clone()), block.location, style, false)
        } else if pages
            && std::ptr::eq(block, self.top)
            && let Some((index, trigger, style)) = self.containers.on_master(named)
        {
            ((index, trigger.clone()), Location::DETACHED, style, true)
        } else {
            return (around, false);
        };
        // Only grids are sized in regions: a flow without any, such as most
        // column sets, needs none.
        if !holds_grid(block) {
            return (None, run);
        }
        let whole = around.map_or(boxed.content(), |r| r.content);
        let inside = self.opened((opened.0, &opened.1), location, style, whole);
        let around = around.map(|r| RegionContent { sees: None, ..r });
        (inside.or(around), run)
    }

    /// The regions that container `index`, opened by `trigger` on an
    /// element at `location` of `style` whose content is `whole`, sets its
    /// flow in, where they are narrower.
    fn opened(
        &self,
        (index, trigger): (usize, &Value),
        location: Location,
        style: &ComputedStyle,
        whole: (Abs, Abs),
    ) -> Option<RegionContent> {
        let width = self
            .containers
            .flow_width(index, trigger, location, style, whole.1)?;
        Some(RegionContent {
            content: (whole.0, width),
            body: (whole.0, width),
            sees: Some((index, whole)),
        })
    }

    /// The regions of the container that slide `block` opens in the area
    /// `body` of its layout, `areas`, with the area's index.
    fn text_area(&self, block: &TextBlock, areas: &SlideAreas) -> Option<(usize, RegionContent)> {
        if self.measurer.is_none() || self.regions == GridRegions::Given || !holds_grid(block) {
            return None;
        }
        let at = areas.body()?;
        let (index, trigger) = self.containers.find(&block.style, self.props)?;
        let whole = area_box(block.span, &areas.areas[at]).content();
        let inside = self.opened((index, &trigger), block.location, &block.style, whole)?;
        Some((at, inside))
    }

    /// How `child` of `block`, whose content in its region is `content`,
    /// stands there.
    fn in_region(
        &mut self,
        block: &TextBlock,
        child: &TextBlock,
        content: RegionContent,
    ) -> InRegion {
        let mut sees = content.sees;
        let (mut parent, mut body) = (content.content, content.body);
        if let Some((index, whole)) = sees {
            if self.containers.spans(index, &child.style) {
                (parent, body, sees) = (whole, whole, None);
            } else if !seen_through(self.containers, self.props, index, child, &block.style) {
                sees = None;
            }
        }
        InRegion {
            boxed: self.child_box(parent, body, child),
            body,
            sees,
        }
    }
}

/// Whether `block` of a slide with the areas `areas` stands in the one for
/// its text, `body`.
pub(super) fn in_text_area(areas: &SlideAreas, block: &TextBlock) -> bool {
    areas.body().is_some() && area_of(areas, block).map(|(at, _)| at) == areas.body()
}

/// Whether `block` is a float for the page's float areas (`float-area:
/// page`, SPEC §7.5).
pub(super) fn for_page(block: &TextBlock, props: &Properties) -> bool {
    let id = super::builtin(props, "float-area");
    block.float
        && matches!(
            block.style.value(props, id),
            Some(Value::Keyword(k)) if k.as_str() == "page"
        )
}

/// Whether a layout container, `index`, looks through `block`, in a block
/// of `parent`, at the blocks it holds (#1197): it draws no box of its own,
/// sets none of the container's component's properties and holds blocks.
fn seen_through(
    containers: &Containers,
    props: &Properties,
    index: usize,
    block: &TextBlock,
    parent: &ComputedStyle,
) -> bool {
    draws_no_box(&block.style, props, block.span)
        && block.table.is_none()
        // A backdrop draws one box around all its children.
        && block.backdrop.is_none()
        && containers.find(&block.style, props).is_none()
        && !containers.sets_any(index, &block.style, parent)
        && block.children.iter().any(|c| matches!(c, TextFlow::Block(_)))
        // Not an element a render template shows, whose pieces are blocks
        // of its own instance.
        && !block
            .children
            .iter()
            .any(|c| matches!(c, TextFlow::Block(c) if c.location == block.location))
}

/// The area among `areas` that `block` stands in, with its index (SPEC
/// §11.3, D-1640-1): `None` for a block in the flow around it, for the
/// block of an element's part, and for a note in the slide's margin.
fn area_of<'a>(areas: &'a SlideAreas, block: &TextBlock) -> Option<(usize, &'a PlacedArea)> {
    if block.part.is_some() || block.margin {
        return None;
    }
    let index = areas.of(block.location)?;
    Some((index, &areas.areas[index]))
}

/// Whether everything `block` holds leaves it for the areas of its slide, as
/// what a step control holds may: it takes no room where it stands.
fn emptied(areas: &SlideAreas, block: &TextBlock) -> bool {
    !block.children.is_empty()
        && block.children.iter().all(|child| match child {
            TextFlow::Block(b) => area_of(areas, b).is_some() || emptied(areas, b),
            TextFlow::Paragraph(_) => false,
        })
}

/// Whether a block of `style` draws no box and keeps nothing together: what
/// it holds would be set the same without it. A `break-cost` does not count,
/// as a cost is no reason to place the block's content elsewhere: a container
/// still looks through the block, and a slide's areas still take its blocks
/// one by one (SPEC §7.1).
pub(crate) fn draws_no_box(style: &ComputedStyle, props: &Properties, span: Span) -> bool {
    let boxed = BlockBox::of(style, props, span, Abs::zero(), Abs::zero());
    let sides = |s: &Sides<Abs>| {
        [s.top, s.right, s.bottom, s.left]
            .iter()
            .all(|v| *v == Abs::zero())
    };
    sides(&boxed.padding)
        && [
            &boxed.border.top,
            &boxed.border.right,
            &boxed.border.bottom,
            &boxed.border.left,
        ]
        .iter()
        .all(|s| s.is_none())
        && boxed.background.is_none()
        && !boxed.keep_with_next
        && !boxed.keep_together
        && !boxed.keep_on_spread
        && boxed.breakable
        && boxed.break_before == BreakBefore::Auto
        && boxed.min_height == Abs::zero()
        && boxed.rules.is_none()
        && !boxed.overlay
        && boxed.extend == Extend::None
        && boxed.grid_snap == GridSnap::Auto
}

/// The box of an area of a slide, from the left of the body.
fn area_box(span: Span, area: &PlacedArea) -> BlockBox {
    plain_box(span, area.rect.origin.x, area.rect.size.width)
}

/// The box of `child`, a block in a block whose content is `parent`: as
/// wide as that content, or as its `width` sizes it, placed by its `align`
/// (SPEC §7.2, D-1632-1); in `body` where its `align-box` says so
/// (D-1646-1). Each is where the content starts, from the left of the body,
/// and how wide it is. The cells of a grid, margin notes and the blocks in
/// `pictures`, whose `width` sizes what they show, take the whole width.
/// `measure` gives a block's max-content width, with its padding and
/// borders, in a width there is, for `fit-content`.
pub(super) fn child_box(
    parent: (Abs, Abs),
    body: (Abs, Abs),
    child: &TextBlock,
    props: &Properties,
    pictures: &[Location],
    measure: impl FnOnce(&TextBlock, Abs) -> Abs,
) -> Arc<BlockBox> {
    let within = in_body(child, props);
    let at = if within { body } else { parent };
    let boxed = match asked_width(child, props, pictures) {
        Some(asked) => {
            BlockBox::fitted_within(at, &child.style, props, child.span, asked, |available| {
                measure(child, available)
            })
        }
        None => BlockBox::within(at, &child.style, props, child.span),
    };
    placed_in(boxed, within, child)
}

/// `boxed`, the box of `block`, with what the page places it again by:
/// whether it stands in the body's box, `within`, and whether its content
/// is that box for the blocks in it (D-1646-1).
fn placed_in(boxed: Arc<BlockBox>, within: bool, block: &TextBlock) -> Arc<BlockBox> {
    if !within && !block.float {
        return boxed;
    }
    Arc::new(BlockBox {
        in_body: within,
        frames: block.float,
        ..(*boxed).clone()
    })
}

/// Whether `block` is as wide as the body and aligned in it, not in its
/// parent's content (`align-box: body`, SPEC §7.2, D-1646-1). The cells of
/// a grid stand in their tracks, and margin notes in their column.
pub fn in_body(block: &TextBlock, props: &Properties) -> bool {
    !matches!(block.table, Some(TableRole::Cell(_)))
        && !block.margin
        && matches!(
            block.style.value(props, super::builtin(props, "align-box")),
            Some(Value::Keyword(k)) if k.as_str() == "body"
        )
}

/// Whether the content box of `block` is the one `align-box: body` stands
/// for in the blocks it holds (D-1646-1): a float's, which stands anywhere
/// on its page, and that of an element that opens a layout container, whose
/// regions are laid out from it. A cell's, a note's and the body's root are
/// the outermost of their flows.
pub(super) fn frames(block: &TextBlock, props: &Properties, containers: &Containers) -> bool {
    block.float || containers.find(&block.style, props).is_some()
}

/// How `width` sizes the box of `block` ([`child_box`]): `None` for a
/// block as wide as its parent's content.
pub(super) fn asked_width(
    block: &TextBlock,
    props: &Properties,
    pictures: &[Location],
) -> Option<BlockWidth> {
    match block.table {
        Some(TableRole::Cell(_)) => None,
        _ if block.margin => None,
        _ => BlockWidth::of(&block.style, props).filter(|_| !pictures.contains(&block.location)),
    }
}

/// A paragraph broken into lines, with what breaking it at another width
/// and setting its lines needs.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(super) struct ParagraphInfo {
    /// The paragraph shaped.
    pub shaped: Arc<Shaped>,
    /// Its lines, broken at the width of `slot`.
    pub layout: Arc<ParagraphLayout>,
    /// The slot its lines are placed in, from the left of the body.
    pub slot: LineSlot,
    /// What the paragraph builder reads of its style.
    pub style: ParagraphStyle,
    /// What the paragraph builder reads of each of its segments.
    pub metrics: EcoVec<SegmentMetrics>,
    /// The space between one line's descent and the next line's ascent.
    pub leading: Abs,
    /// The indent of the first line.
    pub indent: Abs,
    /// The fewest lines that may start a page.
    pub widows: usize,
    /// The fewest lines that may end a page.
    pub orphans: usize,
    /// How each segment of the paragraph is painted.
    pub segments: EcoVec<SegmentPaint>,
    /// Ranges of the text that are the text of a source node, in order.
    pub sources: EcoVec<TextSource>,
    /// The element whose content the paragraph is.
    pub span: Span,
    /// Its objects, in the order of the text, when any has a size; else
    /// none, and its objects are drawn as nothing.
    pub objects: EcoVec<InlineObject>,
    /// Whether the test hook of [`Regions::object`](super::Regions::object)
    /// sized its objects, so that its lines are not those [`lines`](super::lines)
    /// broke.
    pub hooked: bool,
    /// The footnotes anchored in it, in the order of the text (SPEC §7.8).
    pub notes: EcoVec<Anchor>,
    /// Where the `align-end` block trailer it ends with starts in its
    /// text (SPEC §5.1, §5.2), which its line sets flush with the end of
    /// the slot.
    pub trailer: Option<usize>,
    /// The slot of each line, from the left of the body, where text wraps
    /// around a float (SPEC §7.7): the last repeats for the lines past it.
    /// Empty where every line is in `slot`.
    pub line_slots: EcoVec<LineSlot>,
    /// The boxes of its inline elements (SPEC §7.2), drawn behind their
    /// text.
    pub boxes: EcoVec<InlineBox>,
    /// The lines of the space it lies over (`display: overlay`, SPEC §6.3),
    /// which the lines of `layout` stand on.
    pub on_grid: Option<OnGrid>,
    /// The run-in elements it starts with (SPEC §7.2), each set in a box
    /// of its own on each line it is on.
    pub run_ins: EcoVec<TextRunIn>,
}

impl ParagraphInfo {
    /// Whether it holds a picture or drawing in `range` of its text.
    fn has_picture(&self, range: &Range<usize>) -> bool {
        self.picture(range).is_some()
    }

    /// The size of the tallest picture or drawing in `range`, where there
    /// is one.
    fn picture(&self, range: &Range<usize>) -> Option<ObjectMetrics> {
        (self.objects.iter())
            .filter(|o| o.is_picture() && range.contains(&o.at))
            .map(|o| o.metrics.unwrap_or_default())
            .max_by_key(|m| m.ascent)
    }

    /// Whether it holds a formula, or anything else but pictures and spaces
    /// that is not text, in `range`.
    fn has_formula(&self, range: &Range<usize>) -> bool {
        self.objects.iter().any(|o| {
            !o.is_picture()
                && range.contains(&o.at)
                && o.metrics.is_some_and(|m| m.ascent > Abs::zero())
        })
    }
}

/// `layout` on the lines of the space it lies over, where it lies over any.
fn on_grid(grid: Option<&OnGrid>, layout: Arc<ParagraphLayout>) -> Arc<ParagraphLayout> {
    match grid {
        Some(grid) => grid.paragraph(&layout),
        None => layout,
    }
}

/// A footnote anchored in a paragraph: where its anchor is, and its note.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(super) struct Anchor {
    /// The bytes of the paragraph's text that the anchor is.
    pub range: Range<usize>,
    /// The note.
    pub note: Arc<Note>,
}

/// A footnote's note: the flow of its blocks, which the page builder
/// places at the foot of the page of its anchor (SPEC §7.8). It does not
/// depend on where in the document the note is, so that the pages that
/// show it can be found in the page cache wherever an edit moved it.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(super) struct Note {
    /// The `footnote` element instance.
    pub location: Location,
    /// Where it was made.
    pub span: Span,
    /// Its blocks flattened, the footnote's own block the outermost.
    pub flow: Flow,
    /// The width of the body its flow was built for: that of the page it
    /// is anchored on, which the page that sets it may differ from.
    pub body: Abs,
    /// The mark that starts the part of it that runs onto the next page,
    /// a paragraph of one line (*(cont.)*), if it has one.
    pub mark: Option<Arc<ParagraphInfo>>,
    /// Whether it is the note of hidden content (SPEC §6.3), which takes
    /// the space at the page's foot that the note would, but draws
    /// nothing.
    pub blank: bool,
    /// For a sidenote, what places it in the margin column (SPEC §7.6);
    /// `None` for a footnote.
    pub margin: Option<MarginRules>,
    /// The part its `align-point: baseline(..)` names, where it has none
    /// of that name.
    pub no_part: Option<Name>,
}

/// A part sought in the flow of an element: the element's instance, the
/// part's name, and the leaves found.
type SoughtPart = (Location, Name, Rc<Cell<Option<(usize, usize)>>>);

/// The point of an element that is level with a point of what it stands
/// beside (`align-point`, SPEC §7.1, D-965-2).
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub(super) enum AlignPoint {
    /// The first baseline, or, between two blocks, the top where either
    /// side is not text ([`Beside::level`]). A margin figure that starts
    /// with a picture has [`Top`](Self::Top) instead (D-965-1).
    Auto,
    /// The top edge.
    Top,
    /// The middle.
    Center,
    /// The bottom edge.
    Bottom,
    /// The first baseline.
    Baseline,
    /// The first baseline of a part, whose leaves are these of the
    /// element's flow.
    Part(usize, usize),
}

/// The heights of a line, or of another leaf, that the points of an element
/// beside it are level with (SPEC §7.1), from the top of the body.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub(super) struct Level {
    /// The top of the line's capitals.
    pub top: Abs,
    /// Half the height of an "x" above the baseline.
    pub middle: Abs,
    /// The baseline.
    pub baseline: Abs,
    /// Whether it has a line of text; else a note whose `align-point` is
    /// `auto` stands by its top.
    pub text: bool,
}

impl Level {
    /// A line known by its baseline alone.
    pub(super) fn flat(y: Abs) -> Self {
        Self {
            top: y,
            middle: y,
            baseline: y,
            text: true,
        }
    }

    /// Line `line` of `info`, whose top is at `y`: the paragraph as it is
    /// placed, whose pictures may have another size than in the flow.
    pub(super) fn line(info: &ParagraphInfo, line: usize, y: Abs) -> Self {
        let line = &info.layout.lines[line];
        let baseline = y + line.ascent;
        let range = line.range.start..line.content_end;
        let paragraph = &info.shaped.paragraph;
        let segments = &paragraph.segments;
        let heights =
            |raised: bool| text_heights(&paragraph.text, segments, &info.metrics, &range, raised);
        let level = heights(false);
        // A picture's line, whatever raised marks stand by it, has the edges
        // of the tallest picture, which spaces beside it may rise above.
        if level.is_none()
            && !info.has_formula(&range)
            && let Some(picture) = info.picture(&range)
        {
            // Raised text is what the picture's own `align-point` goes by.
            let picture = picture.beside(line.heights);
            let top = baseline - picture.ascent - picture.shift;
            return Self {
                top,
                middle: top + picture.ascent / 2.0,
                baseline,
                text: false,
            };
        }
        // A line that is a formula alone, or empty, has the heights of the
        // text it stands in.
        let (cap_height, x_height) = level.or_else(|| heights(true)).unwrap_or_else(|| {
            let i = segments.partition_point(|s| s.range.end <= range.start);
            let m = info.metrics.get(i).or(info.metrics.last());
            m.map_or((Abs::zero(), Abs::zero()), |m| (m.cap_height, m.x_height))
        });
        Self {
            top: baseline - cap_height,
            middle: baseline - x_height / 2.0,
            baseline,
            text: true,
        }
    }

    /// A leaf that is not a line of text, `height` tall from `y`: its first
    /// baseline is `first` below its top, or else its foot.
    pub(super) fn boxed(y: Abs, height: Abs, first: Option<Abs>) -> Self {
        Self {
            top: y,
            middle: y + height / 2.0,
            baseline: y + first.unwrap_or(height),
            text: first.is_some(),
        }
    }

    /// Where it counts as standing: its baseline, or its top where it has
    /// no line of text.
    pub(super) fn place(self) -> Abs {
        if self.text { self.baseline } else { self.top }
    }

    /// The same heights `y` lower.
    pub(super) fn lowered(self, y: Abs) -> Self {
        Self {
            top: y + self.top,
            middle: y + self.middle,
            baseline: y + self.baseline,
            text: self.text,
        }
    }

    /// The height that `point` is level with.
    pub(super) fn at(self, point: AlignPoint) -> Abs {
        match point {
            AlignPoint::Top => self.top,
            AlignPoint::Center => self.middle,
            AlignPoint::Auto | AlignPoint::Bottom | AlignPoint::Baseline | AlignPoint::Part(..) => {
                self.baseline
            }
        }
    }
}

/// What places a margin note in the margin column (SPEC §7.6): how far
/// above its anchor's line it may move (`note-max-raise`), and the
/// narrowest column it is set in (`note-min-width`), below which it is an
/// error (D-81-1).
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub(super) struct MarginRules {
    /// The point of it that is level with what it stands beside.
    pub point: AlignPoint,
    pub max_raise: Abs,
    pub min_width: Abs,
    /// Whether it is a margin figure, which is an error where it is
    /// taller than its page's whole margin column (D-852-1).
    pub figure: bool,
    /// How far a margin figure reaches into the body (`bleed: body 20mm`),
    /// with the text beside it wrapping around it (SPEC §7.6, D-82-4).
    pub bleed: Abs,
    /// The space between the part in the body and the text beside it.
    pub gap: Abs,
}

impl Note {
    /// The note as hidden content keeps it: as tall, and drawn as nothing.
    fn blank(note: &Arc<Note>) -> Arc<Note> {
        if note.blank {
            return note.clone();
        }
        Arc::new(Note {
            blank: true,
            ..(**note).clone()
        })
    }
}

/// Where a float may be placed (SPEC §7.5, §7.7): its `placement`, of
/// those the page builder makes. A float with `here` or `margin` stays in
/// the flow, the last until margin floats are laid out.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub(super) enum FloatPlace {
    /// Here where it fits, else at the top or foot of a page, or on a page
    /// of floats.
    Auto,
    /// At the top of a page's body.
    Top,
    /// At the foot of a page's body.
    Bottom,
    /// On a page of floats.
    Page,
    /// Beside the text of its anchor's paragraph, which wraps around it
    /// (SPEC §7.7).
    Wrap(WrapRules),
}

/// The width of the widest image or block object of `flow`, whose lines
/// are `body` wide, if it has one: what a `wrap` float holds (D-82-2).
fn content_width(flow: &Flow, body: Abs) -> Option<Abs> {
    let mut widest: Option<Abs> = None;
    let mut see = |w: Abs| widest = Some(widest.map_or(w, |m| m.max(w)));
    for item in &flow.items {
        match &item.leaf {
            Leaf::Paragraph(info) => {
                for object in &info.objects {
                    if let Some(image) = &object.image {
                        see(super::math::image_size(image, info.slot.width, Abs::zero()).width);
                    } else if object.drawing
                        && let Some(metrics) = object.metrics
                    {
                        // A drawing is as wide as it is (SPEC §9).
                        see(metrics.width.min(body));
                    }
                }
            }
            Leaf::Box(object) => see(object.size.width.min(body)),
            _ => {}
        }
    }
    widest
}

/// Keeps the blocks and pictures of a `wrap` float's `flow`, built for a
/// body `body` wide, that take a part of the width around them at the
/// widths they have there, as the float is as wide as its pictures are,
/// `width` (D-1866-2): only where it is narrower than they are, for the
/// text beside it, are they made to fit. `None` where it has none.
fn held_widths(flow: &Flow, body: Abs, width: Abs, cache: &Cache) -> Option<Flow> {
    let part = |o: &InlineObject| {
        o.fit.is_some()
            || (o.image.as_ref()).is_some_and(|i| {
                matches!(i.width, Value::Ratio(_)) || crate::style::number(&i.width).is_some()
            })
    };
    let holds = |item: &Item| {
        item.stack.iter().any(|(b, _)| b.takes_part())
            || matches!(&item.leaf, Leaf::Paragraph(info) if info.objects.iter().any(part))
    };
    if !flow.items.iter().any(holds) {
        return None;
    }
    let mut flow = flow.clone();
    // Equal blocks become one again, as the flow shares each.
    let mut held: HashMap<Arc<BlockBox>, Arc<BlockBox>> = HashMap::new();
    let mut hold = |block: &mut Arc<BlockBox>| {
        if block.takes_part() {
            let kept = held.entry(block.clone()).or_insert_with(|| block.held());
            *block = kept.clone();
        }
    };
    let mut open = |parts: &mut EcoVec<Part>| {
        if parts
            .iter()
            .any(|p| matches!(p, Part::Open(b, _) if b.takes_part()))
        {
            for part in parts.make_mut() {
                if let Part::Open(block, _) = part {
                    hold(block);
                }
            }
        }
    };
    open(&mut flow.end.parts);
    for item in &mut flow.items {
        open(&mut item.before.parts);
    }
    for item in &mut flow.items {
        if item.stack.iter().any(|(b, _)| b.takes_part()) {
            for (block, _) in item.stack.make_mut() {
                hold(block);
            }
        }
        let Leaf::Paragraph(info) = &mut item.leaf else {
            continue;
        };
        if !info.objects.iter().any(part) {
            continue;
        }
        // The width of its lines in the float.
        let stack = item.stack.iter().map(|(b, _)| b);
        let at = Placing::of(stack, width - body, Reach::default(), |_| false).1;
        let most = (info.slot.width + at.dw()).max(Abs::pt(1.0));
        for object in Arc::make_mut(info).objects.make_mut() {
            if part(object) {
                object.hold(most, cache);
            }
        }
    }
    Some(flow)
}

/// How text wraps around a `wrap` float (SPEC §7.7).
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub(super) struct WrapRules {
    /// The side of the body it stands against (`side`).
    pub side: WrapSide,
    /// How wide it is: its content's width, within what leaves the text
    /// beside it `min_line`.
    pub width: Abs,
    /// The distance between it and the text beside it (`wrap-gap`).
    pub gap: Abs,
    /// The narrowest line set beside it (`wrap-min-line` of the body).
    pub min_line: Abs,
    /// Whether text takes both sides of it (`wrap-sides: both`), not only
    /// the wider.
    pub both: bool,
    /// Whether it stands level with its anchor's line rather than the
    /// first of its paragraph (`wrap-align: anchor-line`).
    pub anchor_line: bool,
    /// The point of it that is level with that line (`align-point`, SPEC
    /// §7.1, D-1778-1): `auto` is its top.
    pub point: AlignPoint,
}

/// The side a `wrap` float stands against (`side`).
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub(super) enum WrapSide {
    Left,
    Right,
    Inner,
    Outer,
}

/// A `wrap` float that stands beside a paragraph (SPEC §7.7, D-1778-1):
/// one written in it, or before it.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(super) struct Wrapped {
    /// The float.
    pub float: Arc<Float>,
    /// Where its anchor is in the paragraph's text: at its start for a
    /// float written before it.
    pub at: usize,
}

/// A float that left the flow at its anchor (SPEC §7.5): the flow of its
/// blocks, which the page builder places whole, and how. Like a note, it
/// does not depend on where in the document it is, so that pages that
/// place it can be found in the page cache wherever an edit moved it.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(super) struct Float {
    /// The element instance.
    pub location: Location,
    /// Where it was made.
    pub span: Span,
    /// Its blocks flattened, its own block the outermost, without the
    /// spaces before its box and after it.
    pub flow: Flow,
    /// For a `wrap` float beside its text, the same flow with the widths
    /// it holds there ([`held_widths`]), where it holds any.
    pub held: Option<Arc<Flow>>,
    /// Where it may go.
    pub place: FloatPlace,
    /// Its class, whose floats keep their source order (`float-order`).
    pub class: EcoString,
    /// How many pages it may wait after its anchor's page (`max-defer`).
    pub max_defer: usize,
    /// Whether, in a layout container's child flow, it goes to the page's
    /// float areas rather than the container's (`float-area: page`, SPEC
    /// §7.5, D-1121-1).
    pub page_area: bool,
    /// Its box's `space-before`, which separates it from what is above
    /// it, and its `space-after`.
    pub space_before: Abs,
    pub space_after: Abs,
    /// The boundary before its first leaf as it stands at the top of a
    /// page, which drops the leading above a first line.
    pub head: Boundary,
    /// The width of the body its flow was built for, which its paragraphs
    /// are broken at: a page of another width breaks them again.
    pub body: Abs,
    /// The notes of the footnotes anchored in it, in the order of their
    /// anchors, which go to the foot of the page it is placed on (D-80-4).
    /// Its flow's paragraphs anchor none.
    pub notes: EcoVec<Arc<Note>>,
    /// The part its `align-point: baseline(..)` names, where it has none
    /// of that name.
    pub no_part: Option<Name>,
}

/// An object of a paragraph: where it is, the element instance it stands
/// for, and its size, if it has one.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(super) struct InlineObject {
    /// Where its character is in the paragraph's text.
    pub at: usize,
    /// The element instance.
    pub location: Location,
    /// Its size; `None` for an object whose content is not laid out yet.
    pub metrics: Option<ObjectMetrics>,
    /// What it draws, from the start of its baseline: a chunk of an inline
    /// formula or an image. `None` for an object drawn as its box.
    pub content: Option<EcoVec<(Point, FragmentItem)>>,
    /// For an image, the image, which is sized again in lines of another
    /// width, as its size can depend on theirs.
    pub image: Option<TextImage>,
    /// For an image whose file does not exist, what draws the box in its
    /// place (SPEC §7.2, #1341).
    pub placeholder: Option<Arc<Placeholder>>,
    /// For a drawing or a slide's picture whose size its lines' width
    /// sets, what sizes it again as an image is (#1866).
    pub fit: Option<Arc<LineFit>>,
    /// For a picture, the lines it was last sized in, for a `fit` as
    /// [`LineFit::unindented`] gives them; `None` before its paragraph's
    /// line is known.
    pub line: Option<PictureLine>,
    /// Whether it keeps its size and `line` in any lines ([`Self::hold`]).
    pub held: bool,
    /// For a drawing in a block as wide as its content (`width:
    /// fit-content`), how much wider than its lines those are that `fit`
    /// takes a part of, which fill the width there is around the block
    /// (D-1866-1).
    pub beyond: Abs,
    /// Whether it is a drawing (SPEC §9).
    pub drawing: bool,
    /// Whether it is a render template's drawing, which decorates its
    /// element: drawn as an artifact, its tick numbers included (SPEC
    /// §5.3).
    pub decorative: bool,
}

impl InlineObject {
    /// Object `object` of a paragraph, as `maths` sized it before its
    /// paragraph's line was known ([`Self::resized`]).
    pub(super) fn of(object: &TextObject, maths: &Maths) -> Self {
        let laid = maths.object(object);
        Self {
            at: object.at,
            location: object.location,
            metrics: laid.as_ref().map(|(m, _)| *m),
            content: laid.map(|(_, items)| items.clone()),
            image: object.image.clone(),
            placeholder: maths.placeholder(object),
            fit: maths.fit(object).cloned(),
            line: None,
            held: false,
            beyond: Abs::zero(),
            drawing: object.drawing.is_some(),
            decorative: object.drawing.as_ref().is_some_and(|d| d.decorative),
        }
    }

    /// Whether its size can depend on the width of its lines.
    fn follows_line(&self) -> bool {
        self.image.is_some() || self.fit.is_some()
    }

    /// Whether it is a picture or drawing.
    fn is_picture(&self) -> bool {
        self.image.is_some() || self.drawing
    }

    /// The object in lines `line` wide, in a paragraph whose first line is
    /// indented by `indent`: an image is sized again, and a drawing or a
    /// slide's picture that takes a part of them, as their size can depend
    /// on theirs; any other object is as it was.
    pub(super) fn resized(&self, line: Abs, indent: Abs, cache: &Cache) -> Self {
        if let Some(fit) = &self.fit {
            let width = line;
            let line = line + self.beyond;
            let mut sized = PictureLine::new(fit.unindented(line, indent));
            let mut laid = fit.at(line, indent, cache);
            // The block is no wider than there is room for.
            if self.beyond > Abs::zero()
                && laid.metrics.width > width
                && let Some(least) = fit.line_of(width)
                && least < line
            {
                sized = sized.sized(least);
                laid = fit.at(least, indent, cache);
            }
            return Self {
                metrics: Some(laid.metrics),
                content: Some(laid.items),
                line: Some(sized),
                ..self.clone()
            };
        }
        let Some(image) = &self.image else {
            return self.clone();
        };
        let laid = laid_image(image, self.location, line, indent, place_of(self));
        Self {
            metrics: Some(laid.metrics),
            content: Some(match &self.placeholder {
                Some(placeholder) => placeholder.items(laid.metrics, cache),
                None => laid.items,
            }),
            line: match self.held {
                true => self.line,
                false => Some(PictureLine::new(line)),
            },
            ..self.clone()
        }
    }
}

impl InlineObject {
    /// Keeps a picture whose width is a part of its lines' at the size it
    /// has, in any lines, or makes it `most` wide where it is wider.
    fn hold(&mut self, most: Abs, cache: &Cache) {
        let Some(width) = self.metrics.map(|m| m.width) else {
            return;
        };
        self.held = true;
        if let Some(image) = &mut self.image {
            image.width = Value::Length(width.min(most));
        } else if let Some(fit) = self.fit.take()
            && width > most
            && let Some(line) = fit.line_of(most)
        {
            let laid = fit.at(line, Abs::zero(), cache);
            self.metrics = Some(laid.metrics);
            self.content = Some(laid.items);
            self.line = self.line.map(|l| l.sized(line));
        }
    }
}

/// Where the own points of the picture `object` is are, whatever its size.
fn place_of(object: &InlineObject) -> Option<PicturePlace> {
    object.metrics?.place
}

/// The sizes of a paragraph's objects as the paragraph builder reads them:
/// zero for an object without a size, which adds nothing to its line.
pub(super) fn object_metrics(objects: &[InlineObject]) -> EcoVec<ObjectMetrics> {
    objects
        .iter()
        .map(|o| o.metrics.unwrap_or_default())
        .collect()
}

/// A block of content that is not text, such as a display or an image,
/// sized by the stage that lays it out (SPEC §7.2, §8.2): the content of
/// the block that holds it, placed at the start of the block's content.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(super) struct BlockObject {
    /// Its size.
    pub size: Size,
    /// The element instance it is the content of.
    pub location: Location,
    /// What it draws, from its top-left corner: a display. `None` for a
    /// box drawn as such.
    pub content: Option<EcoVec<(Point, FragmentItem)>>,
    /// The baselines of its first and last lines, from its top; `None` for
    /// a box, whose baseline is its bottom.
    pub baselines: Option<(Abs, Abs)>,
    /// For a display, what lays it out again in a region of another width.
    pub display: Option<DisplayAt>,
    /// For a display, and for a blank leaf at an end of hidden content that
    /// one stands at: the room it takes above it and below it where another
    /// is next to it there (SPEC §8.2, D-1981-1).
    pub in_row: (Option<InRow>, Option<InRow>),
    /// For hidden content, the baseline that its first line shares with the
    /// other cells of its row, from the top ([`row_baseline`]).
    pub first: Option<Abs>,
    /// For a ruled line of a block (SPEC §6.3), the rule drawn at its foot
    /// across the content of its block.
    pub rule: Option<Stroke>,
    /// For a blank leaf of hidden content (SPEC §6.3), the notes of the
    /// footnotes anchored in what it stands for, blank: the page builder
    /// places them at the foot of its page, where they keep the space
    /// the notes would take.
    pub notes: EcoVec<Arc<Note>>,
    /// For a blank line below what lies over a space whose lines the
    /// region sets anew (`display: overlay`, SPEC §6.3), what sizes it.
    pub spare: Option<Spare>,
}

/// A display as a block object: the display, its font size, and the width
/// of the content of its block in a region of the body's width.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(super) struct DisplayAt {
    pub display: Arc<Display>,
    pub size: Abs,
    pub width: Abs,
    /// The markers set beside it, where it starts an element with one.
    pub lead: Option<Arc<Lead>>,
}

impl BlockObject {
    /// The object in a region `width` wide, for one laid out for the
    /// body's width `body`: a display is centred, and its numbers placed,
    /// in its block's content at that width.
    pub(super) fn at_width(object: &Arc<Self>, body: Abs, width: Abs) -> Arc<Self> {
        match &object.display {
            Some(at) if width != body => {
                let content = display_content(
                    &at.display,
                    at.width + (width - body),
                    at.size,
                    at.lead.as_deref(),
                );
                Arc::new(Self {
                    size: content.size,
                    content: Some(content.items),
                    baselines: Some(content.baselines),
                    ..(**object).clone()
                })
            }
            _ => object.clone(),
        }
    }
}

/// How a segment of a paragraph is set.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(super) struct SegmentPaint {
    /// Its face, as an index into [`Fonts::faces`].
    pub face: Option<u32>,
    /// Its font size.
    pub size: Abs,
    /// The space added after every character.
    pub tracking: Abs,
    /// The paint of its glyphs.
    pub fill: Paint,
    /// How far its glyphs are raised above the baseline.
    pub shift: Abs,
    /// How wide it is set where it is a horizontal space (SPEC §4.2).
    pub gap: Option<Abs>,
    /// The hyphens its lines need, inserted ones (`-`) and the explicit
    /// ones Polish repeats: each with its glyphs in the segment's font, in
    /// font units of the units per em they come with.
    pub hyphens: EcoVec<(char, EcoVec<Glyph>, u16)>,
}

impl ParagraphInfo {
    /// The paragraph broken into lines in a region `width` wide, whose
    /// blocks are as much narrower or wider than in the body as the region
    /// is: itself where that is the width it was broken at, or else broken
    /// through the line-break cache, with the hyphens its new lines need,
    /// and shared with the flows that break it at that width too. The
    /// second value says whether it was broken again.
    ///
    /// Blocks are as much narrower as their body because their padding and
    /// borders are lengths; what depends on the body's width (tables, and
    /// images sized by a ratio) is laid out in a flow of that width
    /// instead (SPEC §7.1), or for a table in a block that takes in the
    /// margin column at each width it has ([`Band::others`]), and a row
    /// that continues keeps the flows of its cells. So this serves a
    /// paragraph that continues onto a page of
    /// another width, at the width it started at, and the region widths
    /// that the test hooks give.
    pub(super) fn at_width(
        self: &Arc<Self>,
        body: Abs,
        width: Abs,
        caches: Caches<'_>,
    ) -> (Arc<Self>, bool) {
        if width == body {
            return (self.clone(), false);
        }
        (self.broken_at(body, width, self.style, caches), true)
    }

    /// The rest of the paragraph, from byte `start` of its text, where a
    /// line of it starts, broken as [`Self::at_width`] breaks the whole: its
    /// first line has no indent and no hanging markers (SPEC §7.8,
    /// D-1967-1).
    pub(super) fn rest_at(
        self: &Arc<Self>,
        start: usize,
        body: Abs,
        width: Abs,
        caches: Caches<'_>,
    ) -> Arc<Self> {
        let style = ParagraphStyle {
            from: Some(start),
            indent: Abs::zero(),
            hang: None,
            ..self.style
        };
        let rest = Arc::new(Self {
            style,
            indent: Abs::zero(),
            ..(**self).clone()
        });
        rest.broken_at(body, width, style, caches)
    }

    /// The paragraph as [`Self::at_width`] gives it, set a line longer
    /// where its spaces stretch far enough for that
    /// ([`ParagraphStyle::looser`]).
    pub(super) fn looser_at(
        self: &Arc<Self>,
        body: Abs,
        width: Abs,
        caches: Caches<'_>,
    ) -> Arc<Self> {
        let style = ParagraphStyle {
            looser: true,
            ..self.style
        };
        self.broken_at(body, width, style, caches)
    }

    /// The paragraph broken again in a region `width` wide, as `style`
    /// asks.
    fn broken_at(
        self: &Arc<Self>,
        body: Abs,
        width: Abs,
        style: ParagraphStyle,
        caches: Caches<'_>,
    ) -> Arc<Self> {
        let slot = LineSlot {
            offset: self.slot.offset,
            width: (self.slot.width + (width - body)).max(Abs::zero()),
        };
        // Images are sized again in lines of the new width.
        let objects: EcoVec<InlineObject> = if self.objects.iter().any(InlineObject::follows_line) {
            self.objects
                .iter()
                .map(|o| o.resized(slot.width, self.indent, caches.cache))
                .collect()
        } else {
            self.objects.clone()
        };
        let input = ParagraphInput {
            shaped: &self.shaped,
            style,
            segments: self.metrics.clone(),
            objects: object_metrics(&objects),
            boxes: self.box_metrics(),
        };
        let layout = caches.cache.layout(
            &input,
            &[LineSlot {
                offset: Abs::zero(),
                width: slot.width,
            }],
            None,
        );
        let layout = on_grid(self.on_grid.as_ref(), layout);
        let segments = paints(caches.cache, &self.shaped, &layout, &self.segments);
        let info = Self {
            layout,
            slot,
            segments,
            objects,
            ..(**self).clone()
        };
        caches.shared.paragraph(info, caches.now)
    }

    /// What the paragraph builder reads of its boxes.
    pub(super) fn box_metrics(&self) -> EcoVec<BoxMetrics> {
        super::inline::box_metrics(&self.boxes, &self.shaped)
    }

    /// The slot of line `index`, from the left of the body.
    pub(super) fn line_slot(&self, index: usize) -> LineSlot {
        match self.line_slots.get(index).or(self.line_slots.last()) {
            Some(slot) => *slot,
            None => self.slot,
        }
    }

    /// The paragraph broken again with a slot per line, from the left of
    /// the body (SPEC §7.7), through the line-break cache, with the hyphens
    /// its new lines need.
    pub(super) fn with_slots(
        self: &Arc<Self>,
        slots: &[LineSlot],
        caches: Caches<'_>,
    ) -> Arc<Self> {
        // Images are sized again in its narrowest line, so that they fit
        // whichever line they fall on.
        let narrowest = slots
            .iter()
            .map(|s| s.width)
            .fold(self.slot.width, Abs::min);
        let objects: EcoVec<InlineObject> = if self.objects.iter().any(InlineObject::follows_line) {
            self.objects
                .iter()
                .map(|o| o.resized(narrowest, self.indent, caches.cache))
                .collect()
        } else {
            self.objects.clone()
        };
        let input = ParagraphInput {
            shaped: &self.shaped,
            style: self.style,
            segments: self.metrics.clone(),
            objects: object_metrics(&objects),
            boxes: self.box_metrics(),
        };
        let relative: Vec<LineSlot> = slots
            .iter()
            .map(|s| LineSlot {
                offset: Abs::zero(),
                width: s.width,
            })
            .collect();
        let layout = caches.cache.layout(&input, &relative, None);
        let layout = on_grid(self.on_grid.as_ref(), layout);
        let segments = paints(caches.cache, &self.shaped, &layout, &self.segments);
        let info = Self {
            layout,
            segments,
            objects,
            line_slots: slots.iter().copied().collect(),
            ..(**self).clone()
        };
        caches.shared.paragraph(info, caches.now)
    }

    /// The source of the bytes `range` of the paragraph's text, as a glyph
    /// that shows them names it ([`folio_component::Glyph::source`]): the
    /// node the first byte comes from, with the bytes of its text that the
    /// range shows up to the node's end; or the whole of the paragraph's
    /// element where no node gave the text. An empty range, such as where a
    /// break inserts a hyphen, is a position in the node of the text before
    /// it.
    pub(super) fn source(&self, range: Range<usize>) -> (SourceRef, Range<u32>) {
        let at = range.start;
        let probe = if range.is_empty() {
            at.saturating_sub(1)
        } else {
            at
        };
        let i = self.sources.partition_point(|s| s.range.end <= probe);
        // An empty range stays empty, even where the node's text is not
        // the paragraph's as it is: it is a position, and the PDF writer
        // tells a hyphen a break inserts by it.
        let (span, within) = match self.sources.get(i) {
            Some(source) if source.range.start <= probe => {
                (source.span, source.within(range.clone()))
            }
            _ => (self.span, TextSource::WHOLE),
        };
        let within = if range.is_empty() {
            within.end..within.end
        } else {
            within
        };
        (source_ref(span), offset(within.start)..offset(within.end))
    }
}

fn offset(at: usize) -> u32 {
    u32::try_from(at).unwrap_or(u32::MAX)
}

/// A leaf of the flow.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(super) enum Leaf {
    /// A paragraph, which the page builder breaks into lines.
    Paragraph(Arc<ParagraphInfo>),
    /// A block without lines, which is as tall as its padding and borders.
    Empty,
    /// The sized content of a block that holds no paragraphs.
    Box(Arc<BlockObject>),
    /// A band of a grid (SPEC §7.4): a row, or rows that a cell spans,
    /// with its cells side by side.
    Band(Arc<Band>),
    /// The content of an element that opens a layout container (SPEC
    /// §3.3), which the container lays out region by region.
    Container(Arc<ContainerLeaf>),
}

impl Leaf {
    /// Whether it starts with a line of text or a formula, not a picture or
    /// a drawing: a band, whether one of its cells does.
    pub(super) fn starts_with_text(&self) -> bool {
        match self {
            Self::Paragraph(info) => {
                (info.layout.lines.first()).is_some_and(|line| !info.has_picture(&line.range))
            }
            Self::Box(object) => object.display.is_some(),
            Self::Band(band) => (band.cells.iter())
                .filter_map(|cell| cell.flow.items.first())
                .any(|item| item.leaf.starts_with_text()),
            Self::Empty | Self::Container(_) => false,
        }
    }
}

/// A band of a grid (SPEC §7.4): one row, or the rows that cells spanning
/// rows join, with its cells side by side, each a flow of its own. It is
/// one leaf of the flow; the page builder breaks inside it only where its
/// grid has `row-breakable: true`, or where it fits on no page.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(super) struct Band {
    /// The cells that start in it, in the order of the grid's blocks.
    pub cells: EcoVec<BandCell>,
    /// How tall it is, unbroken: its rows' heights added up.
    pub height: Abs,
    /// Whether a page break may fall inside it at no extra cost.
    pub breakable: bool,
    /// Whether its grid asks for rows of whole grid lines (`grid-snap:
    /// rows`, SPEC §7.4), which the page builder makes them where the page
    /// has a baseline grid.
    pub rows: bool,
    /// For such rows over the lines of a space (`display: overlay`, SPEC
    /// §6.3), how far apart those are: its rows end on them.
    pub step: Option<Abs>,
    /// The grid's element.
    pub span: Span,
    /// Whether it is a header band, set again on every page that
    /// continues its grid.
    pub header: bool,
    /// For a band after a grid's header bands, the header bands, which the
    /// page builder sets again at the top of a page that starts with it.
    pub headers: EcoVec<Arc<Band>>,
    /// For a grid's last header band, its `header-rule`, with where the
    /// grid's content starts from the left of the body and how wide it is:
    /// the rule drawn at the band's foot.
    pub rule: Option<(Stroke, Abs, Abs)>,
    /// The blocks inside its cells, through the grids nested in them, that
    /// ask for a page break where none is made because a row may not break
    /// there (#593), or for a column break in a layout container's child
    /// flow (`true`, #1185): reported on the page that starts the band.
    pub dropped: EcoVec<(Span, bool)>,
    /// For the band of a slide's areas (SPEC §11.3, D-1640-1), the slide and
    /// its areas: each cell is an area's, its box from the top of the page's
    /// body. The band takes no room in the flow.
    pub areas: Option<(Location, Arc<SlideAreas>)>,
    /// Where its grid's content starts from the left of the body and how
    /// wide it is: the width its cells are laid out at.
    pub x: Abs,
    pub width: Abs,
    /// How much wider its grid's columns are than that width.
    pub overflow: Abs,
    /// How wide its grid's columns are together.
    pub columns: Abs,
    /// Whether it is its grid's first band.
    pub starts: bool,
    /// The band at the other widths that the pages give its grid's block,
    /// which takes in a margin column on some (`extend`, SPEC §7.1,
    /// D-851-1): each with the header bands of its grid at that width.
    pub others: EcoVec<Arc<Band>>,
    /// A hash of the rest, for the page cache's lookups.
    pub hash: u64,
}

/// A cell of a band: its flow, and where its box lies in the band.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(super) struct BandCell {
    /// Its blocks flattened, its own box the outermost.
    pub flow: Flow,
    /// The top of its box, from the top of the band: the top of its first
    /// row.
    pub top: Abs,
    /// The bottom of its box: the bottom of its last row.
    pub bottom: Abs,
    /// Whether its last row is the band's last, so that its box reaches
    /// the foot of the band wherever the band is broken.
    pub last: bool,
    /// The radii its box takes at the grid's rounded corners, where it
    /// stands in one (`border-radius`, SPEC §7.2): the grid's, less the
    /// grid's border and padding, so that its background stays inside the
    /// grid's rounded box. Zero at its other corners. A ratio is of the
    /// grid's width, as a broken grid's slices take it (D-1630-1).
    pub outer: [Radius; 4],
    /// Which of the grid's corners its box stands in, top left first,
    /// clockwise: where the grid stands whole on one page, the page builder
    /// gives them the grid's radii with a ratio of the shorter side of the
    /// grid's box as laid out there, as the grid's own box takes it
    /// ([`grid_cell_radii`]).
    pub corners: [bool; 4],
}

impl BandCell {
    /// Whether it ends in a row above the first of `cell`.
    pub(super) fn above(&self, cell: &Self) -> bool {
        // Rows of no height stand at one place, as a cell and itself do.
        self.top < cell.top && self.bottom.to_pt() <= cell.top.to_pt() + 1e-6
    }
}

impl Band {
    /// The band to set where its grid's block has `width` for it: the one
    /// laid out at that width, or else the widest that fits, or the
    /// narrowest.
    pub(super) fn at_width(self: &Arc<Self>, width: Abs) -> &Arc<Self> {
        if self.others.is_empty() {
            return self;
        }
        let fits = |band: &Self| band.width.to_pt() <= width.to_pt() + SAME_WIDTH;
        let mut best = self;
        for band in &self.others {
            let better = match (fits(band), fits(best)) {
                (true, true) => band.width > best.width,
                (false, false) => band.width < best.width,
                (fits, _) => fits,
            };
            if better {
                best = band;
            }
        }
        best
    }

    /// The band with the notes anchored in its cells given to `out`, where
    /// they hold any: those of its first width, as the others hold the same.
    fn without_notes(&self, out: &mut EcoVec<Arc<Note>>) -> Option<Self> {
        let mut cells = self.cells.clone();
        let before = out.len();
        for cell in cells.make_mut() {
            take_notes(&mut cell.flow, out);
        }
        (out.len() != before).then(|| {
            let mut again = EcoVec::new();
            let others = self.others.iter().map(|band| {
                let taken = band.without_notes(&mut again);
                taken.map_or_else(|| band.clone(), Arc::new)
            });
            Self {
                others: others.collect(),
                cells,
                ..self.clone()
            }
        })
    }

    /// Which of the band's widths `band` is it at: zero for its own, then
    /// those of `others`.
    pub(super) fn index_of(&self, band: &Arc<Self>) -> usize {
        let at = self.others.iter().position(|b| Arc::ptr_eq(b, band));
        at.map_or(0, |i| i + 1)
    }

    /// The band at width `index`, as [`Self::index_of`] counts them.
    pub(super) fn variant(&self, index: usize) -> &Self {
        index
            .checked_sub(1)
            .and_then(|i| self.others.get(i))
            .map_or(self, |band| band)
    }

    /// The header bands of its grid, set again above it, at the width that
    /// `header`, one of them, is at.
    pub(super) fn headers_with(&self, header: &Arc<Self>) -> &EcoVec<Arc<Self>> {
        let holds = |band: &&Self| band.headers.iter().any(|h| Arc::ptr_eq(h, header));
        let mut others = self.others.iter().map(|band| &**band);
        others.find(holds).map_or(&self.headers, |b| &b.headers)
    }
}

/// How far apart widths that count as one are, in points.
const SAME_WIDTH: f64 = 0.001;

/// How a page or a container's region sets the blocks of a flow that take
/// in the page's margin column (`extend`, SPEC §7.1), or that stand in one
/// that does: the widths its grids are laid out at beside the flow's own
/// (D-851-1).
#[derive(Debug, Copy, Clone, PartialEq)]
pub(super) struct Setting {
    /// How much wider the region is than the flow's body.
    widen: Abs,
    /// The same for a block that the container sets across its regions.
    across: Abs,
    /// How far a block that takes in the margin column reaches past the
    /// body.
    reach: Reach,
    /// Whether the column stands in the outer margin.
    outer: bool,
}

impl Eq for Setting {}

impl Setting {
    /// That of a region `widen` wider than the flow's body.
    fn wider(widen: Abs) -> Self {
        Self {
            widen,
            across: Abs::zero(),
            reach: Reach::default(),
            outer: false,
        }
    }

    /// The setting of the pages of `master`, where they have a margin
    /// column.
    pub(super) fn of(master: &PageMaster) -> Option<Self> {
        let reach = Reach::of(master);
        (!reach.is_zero()).then(|| Self {
            widen: Abs::zero(),
            across: Abs::zero(),
            reach,
            outer: master.margin_column.is_some_and(|c| c.outer),
        })
    }

    /// The innermost of the blocks `stack` as it stands in it.
    fn placed(&self, stack: &[(Arc<BlockBox>, Location)]) -> Option<Arc<BlockBox>> {
        let covers = |b: &BlockBox| !self.reach.is_zero() && b.extend.covers(self.outer);
        Placing::of(stack.iter().map(|(b, _)| b), self.widen, self.reach, covers).0
    }
}

/// The widths that the pages set notes at beside the body of the flow they
/// are anchored in (D-1988-1): the tables in a note are laid out at each
/// that may hold it ([`Band::others`]), as the note may go on, or move on,
/// to a page of another master.
#[derive(Debug, Clone, Default, Eq, PartialEq)]
pub(super) struct NoteWidths {
    /// Those of the feet of the pages, for footnotes, and of the regions of
    /// the layout containers around their anchors, which may set them.
    foot: EcoVec<Setting>,
    /// The width of each margin column, for margin notes, with the space
    /// between it and the body, which a figure with `bleed` spans too.
    columns: EcoVec<(Abs, Abs)>,
}

impl NoteWidths {
    /// Those on the pages of `masters`, for a flow in a body `body` wide.
    pub(super) fn of(masters: &[PageMaster], body: Abs) -> Self {
        let mut out = Self::default();
        for master in masters {
            let foot = Setting::wider(master.body.size.width - body);
            if master.body.size.width != body && !out.foot.contains(&foot) {
                out.foot.push(foot);
            }
            if let Some(column) = master.margin_column() {
                let width = column.size.width;
                let column = (width, Reach::of(master).total() - width);
                if !out.columns.contains(&column) {
                    out.columns.push(column);
                }
            }
        }
        out
    }

    /// Those of a margin note, for a flow in a body `body` wide: the
    /// columns no narrower than its `note-min-width`, `min`, and with its
    /// `bleed` where it has one.
    fn margin(&self, body: Abs, min: Abs, bleed: Abs) -> EcoVec<Setting> {
        let mut out = EcoVec::new();
        for &(width, gap) in self.columns.iter().filter(|(width, _)| *width >= min) {
            out.push(Setting::wider(width - body));
            if bleed > Abs::zero() {
                out.push(Setting::wider(width + bleed + gap - body));
            }
        }
        out
    }
}

impl Leaf {
    /// A cheap fingerprint for looking it up: equal leaves of the same
    /// shared paragraph have equal ones.
    pub(super) fn fingerprint(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        match self {
            Self::Paragraph(paragraph) => {
                (Arc::as_ptr(&paragraph.layout) as usize).hash(&mut hasher);
                (Arc::as_ptr(&paragraph.shaped) as usize).hash(&mut hasher);
            }
            Self::Empty => 0u8.hash(&mut hasher),
            Self::Box(object) => object.hash(&mut hasher),
            Self::Band(band) => band.hash.hash(&mut hasher),
            // Its own data, not its child flow, which a page of it reads
            // only in part (#1195).
            Self::Container(leaf) => {
                leaf.index.hash(&mut hasher);
                leaf.location.hash(&mut hasher);
                leaf.span.hash(&mut hasher);
                leaf.width.hash(&mut hasher);
                leaf.body.hash(&mut hasher);
            }
        }
        hasher.finish()
    }
}

/// One step of what lies between two leaves.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(super) enum Part {
    /// Leading: kept between leaves, dropped at a page break unless padding
    /// or a border holds it inside a box.
    Lead(Abs),
    /// A block's space: it collapses with the spaces it meets and is
    /// dropped at a page break, as leading is.
    Space(Abs),
    /// Padding and borders: always kept.
    Solid(Abs),
    /// The innermost open block ends.
    Close,
    /// A block starts: its box, and the location of the element instance
    /// it is the box of.
    Open(Arc<BlockBox>, Location),
    /// A run-in element starts, which has no box of its own (SPEC §7.2):
    /// what it asks for before it.
    RunIn(Arc<BlockBox>),
    /// A float left the flow here (SPEC §7.5): its index in the floats of
    /// the leaf after the boundary (or of the flow, after its last leaf),
    /// and the height it takes, zero in the flow. The page builder sets
    /// one placed here at its height, inside the blocks open at it.
    Float(usize, Abs),
}

/// A constraint that a page break goes against.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub(super) enum Constraint {
    /// It leaves fewer than `widows` lines of a paragraph on the next page.
    Widow(Span),
    /// It leaves fewer than `orphans` lines of a paragraph on the page.
    Orphan(Span),
    /// It separates a block with `keep-with-next` from the next.
    KeepWithNext(Span),
    /// It breaks a block with `keep-together`.
    KeepTogether(Span),
    /// It breaks a block with `breakable: false`.
    Unbreakable(Span),
    /// It falls between the ruled lines of a block without
    /// `rule-breakable: true` (SPEC §6.3).
    UnbreakableRules(Span),
    /// It leaves fewer than two of a block's ruled lines on the next page.
    RulesWidow(Span),
    /// It leaves fewer than two of a block's ruled lines on the page.
    RulesOrphan(Span),
    /// It falls inside a row of a grid without `row-breakable: true`
    /// (SPEC §7.4).
    UnbreakableRow(Span),
    /// It falls inside a row of a grid and moves a cell on whole that starts
    /// beside what stays, such as a number (SPEC §7.4, D-1206-2).
    FirstLines(Span),
    /// It falls inside a grid's header rows or directly after them.
    HeaderRows(Span),
    /// It separates the line that closes a template from the last line of
    /// the grid above it (SPEC §5.3, D-1939-1), or a trailer below its
    /// element's content from the content's last line (§5.1, D-2054-1).
    ClosingLine(Span),
}

/// What lies before a leaf, or after the last, and what a page break there
/// costs.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Boundary {
    /// What lies there, in order: the blocks that end, innermost first,
    /// then the blocks that start, outermost first.
    pub parts: EcoVec<Part>,
    /// What a break here costs for the constraints it goes against.
    pub penalty: f64,
    /// How many blocks with `keep-on-spread` a break here falls in: each
    /// costs [`KEEP`] more where the page ends its spread, and nothing
    /// elsewhere (SPEC §7.1). The blocks that cross a spread are reported
    /// once every page is laid out.
    pub spreads: u32,
    /// The `break-cost` of the blocks a break here falls in, added up (SPEC
    /// §7.1): [`Self::cost`] counts it, up to [`MOST_SOFT`].
    pub soft: f64,
    /// Whether a break here is forced.
    pub forced: bool,
    /// Whether a block here asks for a column break (`break-before:
    /// column`) in a layout container's child flow: a container's region
    /// ends here, and the page's own flow ignores it (SPEC §13.2).
    pub column: bool,
    /// Whether the page after a forced break here must be odd (`true`) or
    /// even (`false`), if either.
    pub parity: Option<bool>,
    /// The constraints a break here goes against.
    pub constraints: EcoVec<Constraint>,
}

impl Boundary {
    /// Whether it equals `other`, quickly where they are of one block.
    fn same(&self, other: &Self) -> bool {
        let Self {
            parts,
            penalty,
            spreads,
            soft,
            forced,
            column,
            parity,
            constraints,
        } = self;
        *penalty == other.penalty
            && *spreads == other.spreads
            && *soft == other.soft
            && *forced == other.forced
            && *column == other.column
            && *parity == other.parity
            && shared(parts, &other.parts)
            && shared(constraints, &other.constraints)
    }
}

impl Hash for Boundary {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.parts.hash(state);
        self.penalty.to_bits().hash(state);
        self.spreads.hash(state);
        self.soft.to_bits().hash(state);
        self.forced.hash(state);
        self.column.hash(state);
        self.parity.hash(state);
        self.constraints.hash(state);
    }
}

// Penalties are finite sums of the constants above, and `soft` one of checked
// property values, never NaN.
impl Eq for Boundary {}

/// How tall a run of parts is: kept, or at a page break.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub(super) enum Walk {
    /// Between two leaves on one page: everything.
    Through,
    /// At the bottom of a page: the padding and borders of the blocks
    /// that end, with the spaces and leading they hold inside a box.
    Bottom,
    /// At the top of the next page: the padding and borders of the blocks
    /// that start, with the spaces and leading they hold inside a box.
    Top,
    /// At the top of a cell of a grid: everything but spaces.
    Start,
    /// At the foot of a cell of a grid: everything but spaces.
    End,
}

impl Boundary {
    /// Walks the parts as they lie on a page, calling `f` with each block
    /// that ends (`Close`, at the bottom of its box) or starts (`Open`, at
    /// the top of its box), and returns the height they take. Collapsed
    /// spaces lie outside the boxes they meet. At a page break, those that
    /// padding or a border parts from the break stay, so that a box is as
    /// tall there as elsewhere (SPEC §7.1, D-1166-1).
    pub(super) fn walk(&self, how: Walk, mut f: impl FnMut(&Part, Abs)) -> Abs {
        let mut y = Abs::zero();
        let mut pending = Abs::zero();
        // Blocks that start and wait for the spaces before their tops to
        // be settled.
        let mut opening: Vec<&Part> = Vec::new();
        let first_open = self
            .parts
            .iter()
            .position(|p| matches!(p, Part::Open(..)))
            .unwrap_or(self.parts.len());
        let parts = match how {
            Walk::Through | Walk::Start | Walk::End => &self.parts[..],
            Walk::Bottom => &self.parts[..first_open],
            Walk::Top => &self.parts[first_open..],
        };
        let solid = |p: &Part| matches!(p, Part::Solid(h) if *h != Abs::zero());
        // The parts whose spaces and leading a page break does not drop.
        let held = match how {
            Walk::Top => parts.iter().position(solid).unwrap_or(parts.len())..parts.len(),
            Walk::Bottom => 0..parts.iter().rposition(solid).unwrap_or(0),
            Walk::Through | Walk::Start | Walk::End => 0..parts.len(),
        };
        let settle = |y: &mut Abs,
                      pending: &mut Abs,
                      opening: &mut Vec<&Part>,
                      f: &mut dyn FnMut(&Part, Abs)| {
            *y += *pending;
            *pending = Abs::zero();
            for part in opening.drain(..) {
                f(part, *y);
            }
        };
        for (i, part) in parts.iter().enumerate() {
            match part {
                Part::Space(s) => {
                    if held.contains(&i) && !matches!(how, Walk::Start | Walk::End) {
                        pending = pending.max(*s);
                    }
                }
                Part::Lead(h) => {
                    if held.contains(&i) && *h != Abs::zero() {
                        settle(&mut y, &mut pending, &mut opening, &mut f);
                        y += *h;
                    }
                }
                Part::Solid(h) => {
                    if *h != Abs::zero() {
                        settle(&mut y, &mut pending, &mut opening, &mut f);
                        y += *h;
                    }
                }
                Part::Close => f(part, y),
                Part::Open(..) => opening.push(part),
                Part::RunIn(_) => {}
                Part::Float(_, h) => {
                    if *h != Abs::zero() {
                        settle(&mut y, &mut pending, &mut opening, &mut f);
                        f(part, y);
                        y += *h;
                    }
                }
            }
        }
        settle(&mut y, &mut pending, &mut opening, &mut f);
        y
    }

    /// The height between the leaves on one page.
    pub(super) fn gap(&self) -> Abs {
        self.walk(Walk::Through, |_, _| {})
    }

    /// What a break here costs: for the constraints it goes against, and for
    /// the blocks it falls in that have a `break-cost`.
    pub(super) fn cost(&self) -> f64 {
        self.penalty + self.soft.min(MOST_SOFT)
    }

    /// What a break here costs a page that is the last of its spread more
    /// than [`Self::cost`] (`keep-on-spread`, SPEC §7.1).
    pub(super) fn spread_penalty(&self) -> f64 {
        KEEP * f64::from(self.spreads)
    }

    /// The widest of the spaces before and after blocks here, zero where
    /// there is none.
    pub(super) fn space(&self) -> Abs {
        self.parts
            .iter()
            .fold(Abs::zero(), |space, part| match part {
                Part::Space(s) => space.max(*s),
                _ => space,
            })
    }

    /// The boundary with the widest of its spaces `by` wider, and so its
    /// whole gap.
    pub(super) fn spaced(&self, by: Abs) -> Self {
        let mut out = self.clone();
        let widest = self.space();
        let space = out.parts.make_mut().iter_mut().find_map(|part| match part {
            Part::Space(s) if *s == widest => Some(s),
            _ => None,
        });
        if let Some(space) = space {
            *space += by;
        }
        out
    }

    /// How many blocks start here.
    pub(super) fn opens(&self) -> usize {
        self.parts
            .iter()
            .filter(|p| matches!(p, Part::Open(..)))
            .count()
    }
}

/// A leaf, with the boundary before it and the blocks it is in.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(super) struct Item {
    /// What lies before it.
    pub before: Boundary,
    /// The leaf.
    pub leaf: Leaf,
    /// The blocks it is in, outermost first, each with the location of the
    /// element instance it is the box of.
    pub stack: EcoVec<(Arc<BlockBox>, Location)>,
    /// What a break inside the blocks it is in costs, for a break between
    /// the lines of a paragraph: no parts, only the penalty and
    /// constraints of its `keep-together` and unbreakable blocks.
    pub inside: Boundary,
    /// The floats anchored before it, which left the flow there (SPEC
    /// §7.5), in order.
    pub floats: EcoVec<Arc<Float>>,
    /// For a paragraph, the `wrap` floats that stand beside it, written in
    /// it or before it (SPEC §7.7), in order: they are on the page it
    /// starts on.
    pub wraps: EcoVec<Wrapped>,
    /// The blocks written before it that stand in the margin (SPEC §7.6),
    /// in order, each with the line it is level with.
    pub beside: EcoVec<Beside>,
    /// Whether it is set below the `wrap` floats it meets rather than
    /// beside them (SPEC §7.7).
    pub clears: bool,
    /// For a blank leaf of a hidden block, the leaf of the measured content
    /// it stands for, by its index there: a flow of another width has
    /// another number of blank leaves for it, and a page that starts in
    /// that flow finds its place by it ([`Flow::leaf_in`], #854).
    pub blank: Option<usize>,
    /// Where it lies over the lines of the innermost block around it whose
    /// content does (`display: overlay`, SPEC §6.3).
    pub over: Option<Over>,
    /// For a grid's last band, whether a line that closes the grid's
    /// template follows it (SPEC §5.3, D-1939-1): the band's last line
    /// keeps with that line.
    pub closed: bool,
}

/// Whether the two are equal: at once where they share their elements, as
/// those of a block kept from an earlier flow do.
fn shared<T: PartialEq>(a: &EcoVec<T>, b: &EcoVec<T>) -> bool {
    std::ptr::eq(a.as_slice(), b.as_slice()) || a == b
}

impl Item {
    /// Whether it equals `other`, quickly where they are of one block.
    pub(super) fn same(&self, other: &Self) -> bool {
        let Self {
            before,
            leaf,
            stack,
            inside,
            floats,
            wraps,
            beside,
            clears,
            blank,
            over,
            closed,
        } = self;
        *clears == other.clears
            && *blank == other.blank
            && *over == other.over
            && *closed == other.closed
            && *leaf == other.leaf
            && before.same(&other.before)
            && shared(stack, &other.stack)
            && inside.same(&other.inside)
            && shared(floats, &other.floats)
            && shared(wraps, &other.wraps)
            && shared(beside, &other.beside)
    }

    /// Has the `wrap` floats anchored before it stand beside it (SPEC
    /// §7.7): they are its own, not of the boundary before it.
    fn take_wraps(&mut self) {
        let wraps = |f: &Arc<Float>| matches!(f.place, FloatPlace::Wrap(_));
        if !self.floats.iter().any(wraps) {
            return;
        }
        // The marks of the floats left name them by their new places.
        let mut places = Vec::new();
        let mut left = EcoVec::new();
        for float in std::mem::take(&mut self.floats) {
            if wraps(&float) {
                places.push(None);
                self.wraps.push(Wrapped { float, at: 0 });
            } else {
                places.push(Some(left.len()));
                left.push(float);
            }
        }
        self.floats = left;
        self.before.parts = (self.before.parts.iter())
            .filter_map(|part| match part {
                Part::Float(i, height) => {
                    let place = places.get(*i).copied().flatten()?;
                    Some(Part::Float(place, *height))
                }
                part => Some(part.clone()),
            })
            .collect();
    }

    /// Where it starts below the first place a line may be of the space it
    /// lies over (`display: overlay`, SPEC §6.3), the top of that space's
    /// content but for graph paper with padding, and how far apart the
    /// lines of that space are.
    pub(super) fn over_lines(&self) -> Option<(Abs, Abs)> {
        let grid = self.lined()?.lines()?;
        Some((self.over?.top() - grid.offset, grid.step))
    }

    /// The innermost block it is in whose content lies over lines.
    fn lined(&self) -> Option<&Arc<BlockBox>> {
        let block = self.stack.iter().rfind(|(b, _)| b.lines().is_some());
        block.map(|(b, _)| b)
    }

    /// How far below one of those lines it starts at the top of a page, but
    /// for the padding and borders of the blocks that start before it, so
    /// that the space's lines go on from there; nothing where that space
    /// starts with it.
    pub(super) fn below_line(&self) -> Abs {
        let (Some((top, step)), Some(block)) = (self.over_lines(), self.lined()) else {
            return Abs::zero();
        };
        let mut parts = self.before.parts.iter();
        if parts.any(|p| matches!(p, Part::Open(b, _) if Arc::ptr_eq(b, block))) {
            return Abs::zero();
        }
        past_line(top - self.before.walk(Walk::Top, |_, _| {}), step)
    }

    /// The named master of the leaf's pages (SPEC §7.1): that of the
    /// innermost block it is in with `break-before: page(name)`, or `None`
    /// for the master the document's pages have.
    pub(super) fn master(&self) -> Option<&EcoString> {
        self.stack
            .iter()
            .rev()
            .find_map(|(b, _)| match &b.break_before {
                BreakBefore::Named(name) => Some(name),
                _ => None,
            })
    }

    /// The boundary between lines `line - 1` and `line` of `paragraph`,
    /// this item's paragraph broken into lines: the leading between them,
    /// and what a break there costs.
    pub(super) fn between(&self, paragraph: &ParagraphInfo, line: usize) -> Boundary {
        let lines = &paragraph.layout.lines;
        let (above, below) = (&lines[line - 1], &lines[line]);
        let lead = below.baseline - above.baseline - above.descent - below.ascent;
        let mut out = Boundary::default();
        out.parts.push(Part::Lead(lead.max(Abs::zero())));
        if line < paragraph.orphans {
            out.penalty += WIDOW;
            out.constraints.push(Constraint::Orphan(paragraph.span));
        }
        if lines.len() - line < paragraph.widows {
            out.penalty += WIDOW;
            out.constraints.push(Constraint::Widow(paragraph.span));
        }
        out.penalty += self.inside.penalty;
        out.spreads += self.inside.spreads;
        out.soft += self.inside.soft;
        out.constraints
            .extend(self.inside.constraints.iter().copied());
        out
    }
}

/// Where a leaf comes from, for the pages' line lists.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub(super) enum Origin {
    /// Paragraph `.0` of the build's text.
    Paragraph(usize),
    /// An empty block.
    Empty,
}

/// Where the leaves of the cells of each band come from, by the band's
/// leaf ([`Flow::cells`]).
pub(super) type CellOrigins = Vec<(usize, Vec<CellSource>)>;

/// Where the leaves of a cell come from, and those of the cells of the
/// bands it holds.
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub(super) struct CellSource {
    /// Where each leaf of the cell's flow comes from.
    pub origins: Vec<Origin>,
    /// The same for the bands of grids nested in the cell.
    pub cells: CellOrigins,
}

/// The flow of a build, or of a footnote's note.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(super) struct Flow {
    /// The leaves, with what lies before each; at least one.
    pub items: Vec<Item>,
    /// What lies after the last leaf.
    pub end: Boundary,
    /// Where each leaf comes from.
    pub origins: Vec<Origin>,
    /// Where the leaves of the cells of each band come from, by the band's
    /// leaf, for the pages' line lists: kept out of the bands, so that a
    /// band is equal wherever an edit moved it (SPEC §2.3). Empty in the
    /// flows of notes and cells.
    pub cells: CellOrigins,
    /// The spaces of `hidden` and `space` laid out, with the
    /// heights they keep (SPEC §6.3), in the order they were built. Empty
    /// in the flows of notes and cells, whose spaces their build's flow
    /// holds.
    pub spaces: EcoVec<SpaceHeight>,
    /// The room its own blocks with a `min-height` keep around their
    /// content where their `align-content` moves it (SPEC §7.2).
    pub rooms: EcoVec<Room>,
    /// The running marks its elements set (SPEC §7.8), each with the leaf
    /// it is set at, the first of its element's block, in order. The marks
    /// of cells and containers are set at their band's or container's leaf.
    /// Empty in the flows of notes.
    pub marks: Vec<(usize, Mark)>,
    /// The floats anchored after the last leaf (SPEC §7.5).
    pub floats: EcoVec<Arc<Float>>,
    /// The blocks written after the last leaf that stand in the margin
    /// ([`Item::beside`]), level with it.
    pub beside: EcoVec<Beside>,
}

/// A block that stands in the margin beside the flow it is written in
/// (`placement: margin`, SPEC §7.6), between two leaves.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(super) struct Beside {
    /// Its content, set as a margin note's.
    pub note: Arc<Note>,
    /// Whether it ends its parent's content, and so is level with the last
    /// line of the leaf before it rather than the first line after it.
    pub after: bool,
}

impl Beside {
    /// Sets how it stands level with the leaf beside it, whose line there
    /// is of text alone where `plain`, unless its `align-point` says: by
    /// their baselines where both start with text, else by their tops, as a
    /// picture's baseline is its foot.
    fn level(&mut self, plain: bool) {
        let auto = |m: MarginRules| m.point == AlignPoint::Auto;
        if (plain && starts_with_text(&self.note.flow)) || !self.note.margin.is_some_and(auto) {
            return;
        }
        let mut note = (*self.note).clone();
        if let Some(rules) = &mut note.margin {
            rules.point = AlignPoint::Top;
        }
        self.note = Arc::new(note);
    }
}

/// Whether `flow` starts with text: a paragraph with no picture or drawing
/// before its first words. A picture after them does not count, as which
/// line it is on depends on the width a note is set at.
fn starts_with_text(flow: &Flow) -> bool {
    flow.items.first().is_some_and(|item| match &item.leaf {
        Leaf::Paragraph(info) => {
            let text = info.shaped.text();
            // Anchors before them draw nothing.
            let words = (info.shaped.paragraph).after_anchors(text.len() - text.trim_start().len());
            let first = info.objects.iter().find(|o| o.at >= words);
            !first.is_some_and(|o| o.at == words && o.is_picture())
        }
        _ => false,
    })
}

/// Whether the first line of `leaf`, or its last where `last`, is a line
/// of a paragraph that holds no picture or drawing.
fn plain_line(leaf: &Leaf, last: bool) -> bool {
    let Leaf::Paragraph(info) = leaf else {
        return false;
    };
    let lines = &info.layout.lines;
    let line = if last { lines.last() } else { lines.first() };
    line.is_some_and(|line| !info.has_picture(&line.range))
}

impl Flow {
    /// Flattens a build's blocks and paragraphs. `layouts` and `slots`
    /// hold the lines and line slots of each paragraph of `text` in a body
    /// `width` wide, its objects without sizes; `pages` holds the page
    /// style of each master, the default's named `None`, where one may open
    /// a layout container for the body (#1120), `settings` the margin
    /// columns of its pages ([`Band::others`]) and `notes` the widths they
    /// set notes at; `caches` memoise the hyphens they need and share what earlier flows built. `height` is
    /// the body's height, which bounds `min-height` with the padding and
    /// borders around it ([`Builder::room`]). `sizes` gives objects
    /// sizes, and paragraphs with sized objects are broken again. `check`
    /// runs before each block and may unwind, so that an edit stops the
    /// walk (SPEC §2.3).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        text: &Text,
        caches: Caches<'_>,
        layouts: &[Arc<ParagraphLayout>],
        slots: &[LineSlot],
        props: &Properties,
        fonts: &Fonts,
        width: Abs,
        height: Abs,
        sizes: Sizes<'_>,
        grids: &[GridLayout],
        pages: &[(Option<EcoString>, ComputedStyle)],
        settings: EcoVec<Setting>,
        notes: NoteWidths,
        check: &mut dyn FnMut(),
    ) -> Self {
        let check = RefCell::new(check);
        let check = || (*check.borrow_mut())();
        let Caches {
            cache,
            shared,
            now,
            containers,
        } = caches;
        let grids: HashMap<Location, GridLayout> =
            grids.iter().map(|g| (g.location, g.clone())).collect();
        // The masters whose page opens a layout container for the body.
        let masters: Vec<BodyMaster> = pages
            .iter()
            .filter_map(|(name, style)| {
                let (index, trigger) = containers.find(style, props)?;
                Some((name.clone(), index, trigger, style.clone()))
            })
            .collect();
        let displays = text
            .maths
            .iter()
            .enumerate()
            .filter(|(_, m)| m.display)
            .map(|(i, m)| (m.location, i))
            .collect();
        let displays = Arc::new(displays);
        let spaces = RefCell::new(Vec::new());
        let heights = RefCell::new(HashMap::new());
        let space_at: SpaceIndex = text
            .spaces
            .iter()
            .enumerate()
            .map(|(i, s)| ((s.location, s.part.clone()), i))
            .collect();
        let builder = Builder {
            sizes,
            check: &check,
            displays,
            text,
            cache,
            shared,
            now,
            containers,
            layouts,
            slots,
            props,
            fonts,
            width,
            body: width,
            height,
            outer: Abs::zero(),
            around: EcoVec::new(),
            metrics: FaceMetrics::new(fonts),
            stack: EcoVec::new(),
            header: None,
            pending: Vec::new(),
            prev: None,
            row_above: None,
            items: Vec::new(),
            origins: Vec::new(),
            in_note: false,
            in_cell: false,
            edged: false,
            fills: Vec::new(),
            grids: Grids {
                here: &grids,
                body: &grids,
            },
            cells: Vec::new(),
            spaces: &spaces,
            heights: &heights,
            space_at: &space_at,
            marks: Vec::new(),
            floats: true,
            columns: false,
            masters: &masters,
            anchored: EcoVec::new(),
            beside: EcoVec::new(),
            holder: None,
            clears: Vec::new(),
            over: None,
            regions_over: None,
            sized: 0,
            unextended: false,
            beyond: Abs::zero(),
            narrower: Abs::zero(),
            spanning: None,
            settings,
            notes,
            resized: false,
            frame: None,
            areas: None,
            part: None,
        };
        let mut flow = builder.flow(&text.root);
        // A page break comes where the named master of the pages changes
        // (SPEC §7.1, D-77-2): before a block that asks for another master
        // than the leaf before it, and after the last leaf of such a block.
        for i in 1..flow.items.len() {
            if flow.items[i - 1].master() != flow.items[i].master() {
                flow.items[i].before.forced = true;
            }
        }
        // A note or cell may be built more than once; each space counts
        // once, as last built.
        let mut seen = HashSet::new();
        let mut kept: Vec<SpaceHeight> = spaces
            .into_inner()
            .into_iter()
            .rev()
            .filter(|s| seen.insert((s.location, s.part.clone())))
            .collect();
        kept.reverse();
        flow.spaces = kept.into_iter().collect();
        flow
    }

    /// Where leaf `item` of this flow stands in `other`, a flow of the same
    /// text built for a body of another size (SPEC §7.1): the leaf of the
    /// same paragraph, or the leaf of the same innermost block counted in
    /// order, or its last where `other` holds fewer, as the content that
    /// a hidden block measures may (§6.3): a blank leaf of a hidden block
    /// is found among the blank leaves of the content leaf it stands for
    /// ([`Item::blank`], #854). The end of the flow stands at the end of
    /// `other`.
    pub(super) fn leaf_in(&self, item: usize, other: &Flow) -> usize {
        if item >= self.items.len() {
            return other.items.len();
        }
        let key = |flow: &Flow, i: usize| {
            let item = &flow.items[i];
            (
                flow.origins[i],
                item.stack.last().map(|(_, l)| *l),
                item.blank,
            )
        };
        let wanted = key(self, item);
        // The empty lines below what lies over a space (§6.3) are as many
        // as it leaves, which may differ: as many are left in both.
        let below = |flow: &Flow, i: usize| {
            let block = flow.items[i].stack.last();
            let blank = matches!(&flow.items[i].leaf, Leaf::Box(o) if o.display.is_none());
            blank && block.is_some_and(|(b, _)| b.overlay)
        };
        if below(self, item) {
            let left = |flow: &Flow, from: usize| -> Vec<usize> {
                let blanks = from..flow.items.len();
                blanks
                    .filter(|&i| below(flow, i) && key(flow, i) == wanted)
                    .collect()
            };
            let (here, there) = (left(self, item).len(), left(other, 0));
            if let Some(&first) = there.get(there.len().saturating_sub(here)) {
                return first;
            }
        }
        let nth = (0..item).filter(|&i| key(self, i) == wanted).count();
        let mut last = None;
        for (n, i) in (0..other.items.len())
            .filter(|&i| key(other, i) == wanted)
            .enumerate()
        {
            if n == nth {
                return i;
            }
            last = Some(i);
        }
        last.unwrap_or(item.min(other.items.len()))
    }

    /// The boundary before leaf `i`, or after the last for `i == len`.
    pub(super) fn boundary(&self, i: usize) -> &Boundary {
        self.items.get(i).map_or(&self.end, |item| &item.before)
    }

    /// The boundary before leaf `i`, or after the last, to change.
    fn boundary_mut(&mut self, i: usize) -> &mut Boundary {
        match self.items.get_mut(i) {
            Some(item) => &mut item.before,
            None => &mut self.end,
        }
    }

    /// Grows a block with a `min-height` whose content is shorter (SPEC
    /// §6.3): solid space at the foot of its content, above its padding and
    /// border, in the boundary after its last leaf, or, as its
    /// `align-content` says, some or all of it at the top of its content
    /// (SPEC §7.2, D-1634-1). Its content is measured
    /// with its paragraphs broken as the flow holds them, at the body's
    /// width, so a region of another width keeps the space found there. A
    /// slide the page builder aligns takes the height of its area instead.
    fn fill(&mut self, fill: &Fill) {
        let boxed = self.fill_box(fill);
        if boxed.is_slide() && boxed.align_content != AlignContent::Start {
            return;
        }
        let measured = self.content_height(fill);
        if measured >= fill.min {
            return;
        }
        let Some(at) = self.foot(fill) else {
            return;
        };
        let parts = &mut self.boundary_mut(fill.end).parts;
        parts.insert(at, Part::Solid(fill.min - measured));
        // The space can settle a space after an inner block that otherwise
        // collapsed through the foot, which the content then holds.
        let again = self.content_height(fill);
        if again > fill.min
            && let Some(Part::Solid(h)) = self.boundary_mut(fill.end).parts.make_mut().get_mut(at)
        {
            *h = (*h - (again - fill.min)).max(Abs::zero());
        }
        self.align(fill, at);
    }

    /// Moves the space [`Self::fill`] put at the foot of a block's content,
    /// part `at` of the boundary after its last leaf, to its top, as far as
    /// the block's `align-content` asks. The spaces at the edges of the
    /// content go, as they do at the edges of a page and of a cell, so that
    /// what is placed is what shows.
    fn align(&mut self, fill: &Fill, at: usize) {
        let boxed = self.fill_box(fill);
        let align = boxed.align_content;
        if align == AlignContent::Start {
            return;
        }
        let from = fill.first + fill.header;
        if from >= fill.end {
            return;
        }
        let inset = boxed.inset().top;
        let first = &self.items[from];
        let skip = fill.depth + first.before.opens();
        let top = match fill.header {
            0 => content_top(&first.before, skip - first.stack.len()),
            // After the box of the header.
            _ => (first.before.parts.iter())
                .rposition(|part| matches!(part, Part::Close))
                .map(|close| close + 1),
        };
        let Some(mut top) = top else {
            return;
        };
        let before = &mut self.items[from].before;
        before.parts.insert(top, Part::Solid(Abs::zero()));
        let space = settle_edge(before.parts.make_mut()[top + 1..].iter_mut());
        // Without padding or a border, the space at the top stands above
        // the block's box, which stays where it is.
        if inset == Abs::zero()
            && fill.header == 0
            && let Some(open) = before.parts[..top]
                .iter()
                .rposition(|part| matches!(part, Part::Open(..)))
        {
            before.parts.insert(open, Part::Space(space));
            top += 1;
        }
        let foot = self.boundary_mut(fill.end).parts.make_mut();
        settle_edge(foot[..at].iter_mut().rev());
        foot[at] = Part::Solid(Abs::zero());
        let left = fill.min - self.content_height(fill);
        let above = align.above(left);
        self.items[from].before.parts.make_mut()[top] = Part::Solid(above);
        self.boundary_mut(fill.end).parts.make_mut()[at] = Part::Solid(left - above);
        self.rooms.push(Room {
            location: self.items[fill.first].stack[fill.depth].1,
            part: fill.part.clone(),
            above,
            below: left - above,
        });
    }

    /// The room its blocks keep around their content ([`Self::rooms`]),
    /// and those of its cells, containers, floats and notes, added to
    /// `out`.
    pub(super) fn all_rooms(&self, out: &mut EcoVec<Room>) {
        out.extend(self.rooms.iter().cloned());
        let floats = self.items.iter().flat_map(|item| {
            let wraps = item.wraps.iter().map(|w| &w.float);
            item.floats.iter().chain(wraps)
        });
        for float in floats.chain(&self.floats) {
            float.flow.all_rooms(out);
        }
        for item in &self.items {
            match &item.leaf {
                Leaf::Paragraph(paragraph) => {
                    for anchor in &paragraph.notes {
                        anchor.note.flow.all_rooms(out);
                    }
                }
                Leaf::Band(band) => {
                    for cell in &band.cells {
                        cell.flow.all_rooms(out);
                    }
                }
                Leaf::Container(leaf) => leaf.flow.all_rooms(out),
                Leaf::Empty | Leaf::Box(_) => {}
            }
        }
    }

    /// The box of the block of `fill`.
    fn fill_box(&self, fill: &Fill) -> &BlockBox {
        &self.items[fill.first].stack[fill.depth].0
    }

    /// How tall the content of the block of `fill` is: from the top of its
    /// content box, below its padding and border, to the bottom.
    fn content_height(&self, fill: &Fill) -> Abs {
        let inset = self.fill_box(fill).inset();
        // The block starts in the boundary before its first leaf, where the
        // blocks that start open outermost first.
        let first = &self.items[fill.first];
        let skip = fill.depth + first.before.opens() - first.stack.len();
        let mut opens = 0;
        let mut top = None;
        let total = first.before.walk(Walk::Through, |part, y| {
            if let Part::Open(..) = part {
                if opens == skip {
                    top = Some(y);
                }
                opens += 1;
            }
        });
        let mut height = total - top.unwrap_or(total) - inset.top;
        for i in fill.first..fill.end {
            if i > fill.first {
                height += self.items[i].before.gap();
            }
            height += leaf_height(&self.items[i].leaf);
        }
        // It ends in the boundary after its last leaf, where the blocks
        // that end close innermost first.
        let last = &self.items[fill.end - 1];
        let skip = last.stack.len() - 1 - fill.depth;
        let mut closes = 0;
        let mut bottom = None;
        self.boundary(fill.end).walk(Walk::Through, |part, y| {
            if let Part::Close = part {
                if closes == skip {
                    bottom = Some(y);
                }
                closes += 1;
            }
        });
        height + bottom.map_or(Abs::zero(), |y| y - inset.bottom)
    }

    /// Where the padding and border at the foot of the block of `fill`
    /// are in the parts of the boundary after its last leaf.
    fn foot(&self, fill: &Fill) -> Option<usize> {
        let last = &self.items[fill.end - 1];
        let skip = last.stack.len() - 1 - fill.depth;
        let parts = &self.boundary(fill.end).parts;
        let close = parts
            .iter()
            .enumerate()
            .filter(|(_, p)| matches!(p, Part::Close))
            .nth(skip)?
            .0;
        close.checked_sub(1)
    }
}

/// The paragraphs, blocks and bands of recent flows, so that one equal to a
/// paragraph, block or band of an earlier flow is the same `Arc`. A flow is built
/// anew after every edit; with its unchanged parts shared, the page cache
/// compares the leaves and boundaries a page read by pointer rather than
/// by content. Kept with the page cache, by its clock.
#[derive(Default)]
pub(super) struct Shared {
    paragraphs: Interned<ParagraphInfo>,
    blocks: Interned<BlockBox>,
    bands: Interned<Band>,
    /// What the build's flow made of each top-level block (#831), by a
    /// fingerprint of what it read.
    segments: Interned<Segment>,
    /// How many top-level blocks flows took from earlier ones, and how
    /// many they built.
    reused: AtomicU64,
    built: AtomicU64,
}

/// Values by a hash of their content, each with the clock when a flow last
/// used it.
type Interned<T> = Mutex<HashMap<u64, Vec<(Arc<T>, u64)>>>;

/// The caches a flow is built with.
#[derive(Copy, Clone)]
pub(super) struct Caches<'a> {
    /// Memoises the hyphens that lines need.
    pub cache: &'a Cache,
    /// Shares paragraphs and blocks with earlier flows.
    pub shared: &'a Shared,
    /// The page cache's clock, for `shared`.
    pub now: u64,
    /// The layout containers of the components in use (SPEC §3.3).
    pub containers: &'a Containers,
}

impl Shared {
    /// A paragraph, as the `Arc` of an equal one from a recent flow if
    /// there is one. `now` is the page cache's clock.
    pub(super) fn paragraph(&self, info: ParagraphInfo, now: u64) -> Arc<ParagraphInfo> {
        // The shaped paragraph and its lines are shared by their caches,
        // so they are keyed by pointer, with where the paragraph is; the
        // rest is compared only among paragraphs with that key. Equality
        // still compares the shared parts by content where the pointers
        // differ.
        let mut hasher = Fx::default();
        (Arc::as_ptr(&info.shaped) as usize).hash(&mut hasher);
        (Arc::as_ptr(&info.layout) as usize).hash(&mut hasher);
        info.slot.hash(&mut hasher);
        info.span.hash(&mut hasher);
        intern(&self.paragraphs, hasher.finish(), info, now)
    }

    /// A band of a grid, as the `Arc` of an equal one from a recent flow if
    /// there is one.
    fn band(&self, band: Band, now: u64) -> Arc<Band> {
        intern(&self.bands, band.hash, band, now)
    }

    /// A block's box, as the `Arc` of an equal one from a recent flow if
    /// there is one.
    pub(super) fn block(&self, block: Arc<BlockBox>, now: u64) -> Arc<BlockBox> {
        let mut hasher = Fx::default();
        block.hash(&mut hasher);
        let key = hasher.finish();
        let mut map = lock(&self.blocks);
        let bucket = map.entry(key).or_default();
        if let Some((shared, used)) = bucket.iter_mut().find(|(b, _)| *b == block) {
            *used = (*used).max(now);
            return shared.clone();
        }
        bucket.push((block.clone(), now));
        block
    }

    /// Forgets what no flow has used in the last `age` ticks of the clock.
    pub(super) fn sweep(&self, now: u64, age: u64) {
        fn sweep<T>(map: &Interned<T>, now: u64, age: u64) {
            let mut map = lock(map);
            for bucket in map.values_mut() {
                bucket.retain(|(_, used)| used + age >= now);
            }
            map.retain(|_, bucket| !bucket.is_empty());
        }
        sweep(&self.paragraphs, now, age);
        sweep(&self.blocks, now, age);
        sweep(&self.bands, now, age);
        sweep(&self.segments, now, age);
    }

    /// What a recent flow made of a top-level block that read what `key`
    /// holds, if one did.
    fn segment(&self, key: &SegmentKey, now: u64) -> Option<Arc<Segment>> {
        let mut map = lock(&self.segments);
        let (segment, used) = map
            .get_mut(&key.fingerprint())?
            .iter_mut()
            .find(|(s, _)| s.key == *key)?;
        *used = (*used).max(now);
        self.reused.fetch_add(1, Ordering::Relaxed);
        Some(segment.clone())
    }

    /// How many top-level blocks flows took from earlier flows, and how
    /// many they built (#831).
    pub(super) fn stats(&self) -> FlowStats {
        FlowStats {
            reused: self.reused.load(Ordering::Relaxed),
            built: self.built.load(Ordering::Relaxed),
        }
    }

    /// Keeps what a flow made of a top-level block.
    fn keep_segment(&self, segment: Segment, now: u64) {
        self.built.fetch_add(1, Ordering::Relaxed);
        let fingerprint = segment.key.fingerprint();
        let mut map = lock(&self.segments);
        let bucket = map.entry(fingerprint).or_default();
        bucket.retain(|(s, _)| s.key != segment.key);
        bucket.push((Arc::new(segment), now));
    }
}

/// The `Arc` of a value equal to `value` in `map` under `key`, or of
/// `value`, now kept there.
fn intern<T: Eq>(map: &Interned<T>, key: u64, value: T, now: u64) -> Arc<T> {
    let mut map = lock(map);
    let bucket = map.entry(key).or_default();
    if let Some((shared, used)) = bucket.iter_mut().find(|(v, _)| **v == value) {
        *used = (*used).max(now);
        return shared.clone();
    }
    let value = Arc::new(value);
    bucket.push((value.clone(), now));
    value
}

/// Locks a mutex. A thread that panicked while holding it left its map
/// whole: each insertion or removal is one call.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// How tall a leaf is in the flow as it was built: a paragraph from its
/// first line's ascent to its last line's descent, with the leading
/// between them.
pub(super) fn leaf_height(leaf: &Leaf) -> Abs {
    match leaf {
        Leaf::Paragraph(paragraph) => {
            let lines = &paragraph.layout.lines;
            let mut height = Abs::zero();
            for (i, line) in lines.iter().enumerate() {
                height += line.ascent + line.descent;
                if i > 0 {
                    let above = &lines[i - 1];
                    let lead = line.baseline - above.baseline - above.descent - line.ascent;
                    height += lead.max(Abs::zero());
                }
            }
            height
        }
        Leaf::Empty => Abs::zero(),
        Leaf::Box(object) => object.size.height,
        Leaf::Band(band) => band.height,
        Leaf::Container(leaf) => leaf.alone.unwrap_or(leaf.height),
    }
}

/// A paragraph's text with each inline formula's reading in place of the
/// object character of its first chunk, and its other chunks' left as
/// they are, for a running mark, which shows a formula's text (D-1031-1).
/// Of a run-in element, the bytes `range` of its paragraph (SPEC §7.2).
fn with_formulas(
    paragraph: &TextParagraph,
    range: Option<Range<usize>>,
    maths: &[TextMath],
) -> String {
    let text = paragraph.shaped.text();
    let range = range.unwrap_or(0..text.len());
    let mut out = String::with_capacity(text.len());
    let mut objects = paragraph.objects.iter().peekable();
    for (at, c) in text.char_indices() {
        while objects.next_if(|o| o.at < at).is_some() {}
        let object = objects.next_if(|o| o.at == at);
        if !range.contains(&at) {
            continue;
        }
        match object.and_then(|o| o.math.as_ref()) {
            Some(chunk) if c == folio_text::OBJECT => {
                if chunk.chunk == 0
                    && let Some(math) = maths.get(chunk.formula)
                {
                    let reading = math.formula.reading(&math.settings.number).to_string();
                    out.push_str(&reading.replace(folio_text::OBJECT, ""));
                }
            }
            _ => out.push(c),
        }
    }
    out
}

/// The text of a running mark from its paragraph's text, formulas as
/// their readings ([`with_formulas`]): without the placeholders of other
/// inline objects (images, footnote anchors), and with runs of breakable
/// spaces made one, no-break spaces kept.
fn mark_text(text: &str) -> EcoString {
    let breakable = |c: char| {
        c.is_whitespace() && !matches!(c, '\u{a0}' | '\u{2007}' | '\u{202f}' | '\u{2060}')
    };
    let mut out = EcoString::new();
    let mut space = false;
    for c in text.chars().filter(|&c| c != folio_text::OBJECT) {
        if breakable(c) {
            space = !out.is_empty();
        } else {
            if space {
                out.push(' ');
                space = false;
            }
            out.push(c);
        }
    }
    out
}

/// Whether `block` is the block of a `#slide`.
fn is_slide(block: &TextBlock) -> bool {
    block.element.namespace.is_none() && block.element.name.as_str() == "slide"
}

/// The first paragraph of `block`, in document order, as an index into the
/// build's text.
pub(super) fn first_paragraph(block: &TextBlock) -> Option<usize> {
    block.children.iter().find_map(|child| match child {
        TextFlow::Paragraph(i) => Some(*i),
        TextFlow::Block(b) => first_paragraph(b),
    })
}

/// The first text of `block`, in document order: its paragraph, as an index
/// into the build's text, and for a run-in element (SPEC §7.2), the bytes
/// of the paragraph's text that are the element's.
pub(super) fn first_text(block: &TextBlock) -> Option<(usize, Option<Range<usize>>)> {
    if let Some(run_in) = &block.run_in {
        return Some((run_in.paragraph, Some(run_in.range.clone())));
    }
    block.children.iter().find_map(|child| match child {
        TextFlow::Paragraph(i) => Some((*i, None)),
        TextFlow::Block(b) => first_text(b),
    })
}

/// Whether a block that starts `flow` asks for a column break (`break-before:
/// column`), which a hidden block makes before its space, as the content
/// would (SPEC §6.3, §13.2).
fn column_at_start(flow: &Flow) -> bool {
    flow.items.first().is_some_and(|first| {
        first.before.parts.iter().any(
            |part| matches!(part, Part::Open(block, _) | Part::RunIn(block) if block.break_before == BreakBefore::Column),
        )
    })
}

/// Whether a block that opens at the start of `flow` asks for a page break
/// before it, with the parity of the page after: what a cell's flow, which
/// keeps no break before its first leaf, asks of its row.
fn breaks_at_start(flow: &Flow) -> Option<Option<bool>> {
    let first = flow.items.first()?;
    // Every block that starts there asks, as a boundary forces a break
    // (`Builder::boundary`): a later odd or even page wins (#849).
    let mut own = None;
    for part in first.before.parts.iter() {
        if let Part::Open(block, _) | Part::RunIn(block) = part {
            own = asks(&block.break_before, own);
        }
    }
    // A hidden block that names a master forces the break its content's
    // first block asks for on its first leaf (#854).
    if first.before.forced {
        own = Some(first.before.parity.or(own.flatten()));
    }
    // A grid at the start of the cell asks for what its first row's cells
    // ask for.
    match (&first.leaf, own) {
        (Leaf::Band(band), None) => {
            let mut out = None;
            for request in band.cells.iter().filter_map(|c| breaks_at_start(&c.flow)) {
                out = Some(out.flatten().or(request));
            }
            out
        }
        (_, own) => own,
    }
}

/// The page break that a block asking for `break_before` makes with the one
/// `before` it asks for at the same boundary: forced if either is, on an
/// odd or even page as the later one asks, or else as the earlier.
fn asks(break_before: &BreakBefore, before: Option<Option<bool>>) -> Option<Option<bool>> {
    match break_before {
        BreakBefore::Page => Some(before.flatten()),
        BreakBefore::OddPage => Some(Some(true)),
        BreakBefore::EvenPage => Some(Some(false)),
        BreakBefore::Auto | BreakBefore::Column | BreakBefore::Named(_) => before,
    }
}

/// The parity of the page a break makes when a block that asks for `own`
/// starts with content whose first block asks for `inner`: the inner one's,
/// or else the block's own.
fn asks_after(own: Option<Option<bool>>, inner: Option<bool>) -> Option<bool> {
    inner.or(own.flatten())
}

/// Adds to `out` the blocks of `flow`, a cell's, that ask for a page break
/// no row breaks for: where `breakable` is false, every forced break after
/// the cell's start, and the breaks the grids nested in it drop.
fn dropped(flow: &Flow, breakable: bool, out: &mut EcoVec<(Span, bool)>) {
    for (i, item) in flow.items.iter().enumerate() {
        if i > 0 && item.before.forced && !breakable {
            out.push((forcing_block(item), false));
        } else if i > 0 && item.before.column && !breakable {
            out.push((column_block(item), true));
        }
        if let Leaf::Band(band) = &item.leaf {
            out.extend(band.dropped.iter().copied());
            // A breakable nested grid passes its cells' breaks on to the
            // row around it.
            if band.breakable && !breakable {
                for cell in &band.cells {
                    dropped(&cell.flow, false, out);
                }
            }
        }
    }
}

/// The block whose `break-before: column` asks for the column break before
/// `item`, or the grid whose row does.
fn column_block(item: &Item) -> Span {
    item.before
        .parts
        .iter()
        .rev()
        .find_map(|part| match part {
            Part::Open(block, _) | Part::RunIn(block)
                if block.break_before == BreakBefore::Column =>
            {
                Some(block.span)
            }
            _ => None,
        })
        .or(match &item.leaf {
            Leaf::Band(band) => Some(band.span),
            _ => None,
        })
        .unwrap_or_else(Span::detached)
}

/// The block whose `break-before` forces the break before `item`: the last
/// block that opens there asking for one, or the grid whose row does.
fn forcing_block(item: &Item) -> Span {
    item.before
        .parts
        .iter()
        .rev()
        .find_map(|part| match part {
            Part::Open(block, _) | Part::RunIn(block)
                if matches!(
                    block.break_before,
                    BreakBefore::Page | BreakBefore::OddPage | BreakBefore::EvenPage
                ) =>
            {
                Some(block.span)
            }
            _ => None,
        })
        .or(match &item.leaf {
            Leaf::Band(band) => Some(band.span),
            _ => None,
        })
        .or_else(|| item.stack.last().map(|(b, _)| b.span))
        .unwrap_or_else(Span::detached)
}

/// Settles what stands at an edge of a block's content, `parts` from the
/// edge inwards up to the first that takes room whatever stands around it:
/// spaces go, and half the leading of the line there stays, even at the
/// foot of a page. Returns the largest of the spaces.
fn settle_edge<'a>(parts: impl Iterator<Item = &'a mut Part>) -> Abs {
    let mut largest = Abs::zero();
    for part in parts {
        match part {
            Part::Space(space) => largest = largest.max(std::mem::take(space)),
            Part::Lead(h) => *part = Part::Solid(*h),
            Part::Solid(h) | Part::Float(_, h) if *h != Abs::zero() => break,
            Part::Open(..) | Part::RunIn(_) | Part::Close | Part::Solid(_) | Part::Float(..) => {}
        }
    }
    largest
}

/// Where the content of the block that starts `skip`th in `before` starts
/// among its parts: after the block's box and its padding and border.
pub(super) fn content_top(before: &Boundary, skip: usize) -> Option<usize> {
    let (open, _) = before
        .parts
        .iter()
        .enumerate()
        .filter(|(_, part)| matches!(part, Part::Open(..)))
        .nth(skip)?;
    let inset = matches!(before.parts.get(open + 1), Some(Part::Solid(_)));
    Some(open + 1 + usize::from(inset))
}

/// Places the content of a cell, a flow `height` tall unbroken, in rows
/// `rows` tall as the cell's `align-content` says.
fn align_cell(flow: &mut Flow, height: Abs, rows: Abs) {
    let Some(item) = flow.items.first_mut() else {
        return;
    };
    let align = match item.stack.first() {
        Some((block, _)) => block.align_content,
        None => return,
    };
    let above = align.above(rows - height);
    if above.to_pt() <= 1e-6 {
        return;
    }
    if let Some(top) = content_top(&item.before, 0) {
        item.before.parts.insert(top, Part::Solid(above));
    }
}

/// Sets the first lines of the cells that start in one row on one baseline
/// (SPEC §7.4, D-2057-1): each cell's content moves down to that of the
/// cell whose first baseline is lowest.
fn share_baselines(cells: &mut [(Place, Flow)]) {
    let mut lowest: HashMap<usize, Abs> = HashMap::new();
    let firsts: Vec<Option<Abs>> = cells.iter().map(|(_, flow)| row_baseline(flow)).collect();
    for ((place, _), first) in cells.iter().zip(&firsts) {
        if let Some(first) = *first {
            let row = lowest.entry(place.row).or_insert(first);
            *row = (*row).max(first);
        }
    }
    for ((place, flow), first) in cells.iter_mut().zip(firsts) {
        let Some(down) = first.map(|first| lowest[&place.row] - first) else {
            continue;
        };
        if down.to_pt() > 1e-6
            && let Some(item) = flow.items.first_mut()
            && let Some(top) = content_top(&item.before, 0)
        {
            item.before.parts.insert(top, Part::Solid(down));
        }
    }
}

/// The first baseline of a cell, from the top of its box, where its row
/// shares it: that of a line of text or of a display that starts it. A cell
/// that `align-content` places, one that starts with a picture, a table or
/// a layout container, and one whose first line is in a box drawn inside
/// it, which stays level with the box beside it, have none.
fn row_baseline(flow: &Flow) -> Option<Abs> {
    let item = flow.items.first()?;
    if item.stack.first()?.0.align_content != AlignContent::Start {
        return None;
    }
    Some(item.before.walk(Walk::Start, |_, _| {}) + first_baseline(item, 1)?)
}

/// The first baseline of the leaf of `item`, from its top, where a row of a
/// grid shares it ([`row_baseline`]): the blocks around it but for the
/// `around` outermost draw no box.
fn first_baseline(item: &Item, around: usize) -> Option<Abs> {
    let drawn = |b: &BlockBox| {
        let sides = [
            &b.border.top,
            &b.border.right,
            &b.border.bottom,
            &b.border.left,
        ];
        b.background.is_some() || b.backdrop.is_some() || sides.iter().any(|s| s.is_some())
    };
    if item.stack.iter().skip(around).any(|(b, _)| drawn(b)) {
        return None;
    }
    match &item.leaf {
        Leaf::Paragraph(info) if plain_line(&item.leaf, false) => {
            Some(info.layout.lines.first()?.baseline)
        }
        Leaf::Box(object) => object
            .first
            .or_else(|| object.baselines.map(|(first, _)| first)),
        _ => None,
    }
}

/// How tall a flow is, unbroken, from the top of its outermost box to the
/// bottom: what a cell of a band needs.
pub(super) fn flow_height(flow: &Flow) -> Abs {
    let mut height = Abs::zero();
    for (i, item) in flow.items.iter().enumerate() {
        height += if i == 0 {
            item.before.walk(Walk::Start, |_, _| {})
        } else {
            item.before.gap()
        };
        height += leaf_height(&item.leaf);
    }
    height + flow.end.walk(Walk::End, |_, _| {})
}

/// The spaces above and below blocks nested in each other, outermost first,
/// that the padding or border of a block around them holds: those a page
/// that the innermost fills has besides their padding and borders (SPEC
/// §7.1).
fn held_spaces<'b>(boxes: impl Iterator<Item = &'b BlockBox> + Clone) -> Abs {
    let held = |space: fn(&BlockBox) -> Abs, inset: fn(&BlockBox) -> Abs| {
        let mut inside = false;
        let (mut total, mut pending) = (Abs::zero(), Abs::zero());
        for b in boxes.clone() {
            if inside {
                pending = pending.max(space(b));
            }
            if inset(b) != Abs::zero() {
                total += std::mem::take(&mut pending);
                inside = true;
            }
        }
        total + pending
    };
    held(|b| b.space_before, |b| b.inset().top) + held(|b| b.space_after, |b| b.inset().bottom)
}

/// How tall the child flow of a layout container is, unbroken, in a region
/// of its own (SPEC §3.3): with the spaces that padding or a border holds
/// inside its first and last blocks, which [`flow_height`] leaves out (#1167).
fn region_height(flow: &Flow) -> Abs {
    let start = |how| flow.boundary(0).walk(how, |_, _| {});
    let end = |how| flow.end.walk(how, |_, _| {});
    flow_height(flow) - start(Walk::Start) - end(Walk::End)
        + start(Walk::Through)
        + end(Walk::Bottom).max(end(Walk::End))
}

/// How tall a flow is, unbroken, as one block of a page holds it: the
/// spaces that collapse through its top, the height from there to where
/// the spaces that collapse through its bottom start, and those. The
/// spaces between its leaves, and those that padding or a border holds
/// inside a box, are in the height (SPEC §6.3).
fn extent(flow: &Flow) -> (Abs, Abs, Abs) {
    fn edge<'a>(parts: impl Iterator<Item = &'a Part>) -> Abs {
        let mut space = Abs::zero();
        for part in parts {
            match part {
                Part::Space(s) => space = space.max(*s),
                Part::Lead(h) | Part::Solid(h) if *h != Abs::zero() => break,
                _ => {}
            }
        }
        space
    }
    let first = flow.boundary(0);
    let before = edge(first.parts.iter());
    let after = edge(flow.end.parts.iter().rev());
    let mut height = first.gap() - before;
    for (i, item) in flow.items.iter().enumerate() {
        if i > 0 {
            height += item.before.gap();
        }
        height += leaf_height(&item.leaf);
    }
    height += flow.end.gap() - after;
    (before, height.max(Abs::zero()), after)
}

/// A blank leaf of a hidden block (SPEC §6.3): a line or leaf of the
/// content it measures.
pub(super) struct Blank {
    /// Its height.
    height: Abs,
    /// The height before it, dropped at a page break; zero for the first.
    gap: Abs,
    /// The padding and borders before it of the blocks of the content that
    /// end there, kept at the foot of the page a break there ends (#634).
    /// Those of the blocks that start there are in its `height`, at the top
    /// of the page a break there starts, as in the content.
    solid: Abs,
    /// What a page break before it costs.
    penalty: f64,
    /// What it costs more where a spread ends ([`Boundary::spreads`]).
    spreads: u32,
    /// What it costs for the blocks it falls in ([`Boundary::soft`]).
    soft: f64,
    /// Whether a page break before it is forced.
    forced: bool,
    /// Whether a column break before it is asked for ([`Boundary::column`]).
    column: bool,
    /// For a forced break, the parity of the page it starts, if any.
    parity: Option<bool>,
    /// The notes of the footnotes anchored in it, blank ([`Note::blank`]).
    notes: EcoVec<Arc<Note>>,
    /// For a band of a grid in the content, the band blank
    /// ([`blank_band`]), which breaks as the band does and repeats its
    /// header bands as blank space (#634).
    band: Option<Arc<Band>>,
    /// The named master that the leaf it stands for asks for (SPEC §7.1):
    /// that of the innermost block of the content around it with
    /// `break-before: page(name)` (#854).
    master: Option<EcoString>,
    /// The leaf of the content it stands for, by its index there.
    item: usize,
    /// Whether that leaf is followed by its template's closing line
    /// ([`Item::closed`]).
    closed: bool,
    /// Where it is the first or the last and stands for a display:
    /// [`BlockObject::in_row`] there.
    in_row: (Option<InRow>, Option<InRow>),
    /// Where it is the first, [`BlockObject::first`].
    first: Option<Abs>,
}

impl Blank {
    /// Its leaf: the blank band, or a box `width` wide that draws nothing,
    /// for the element at `location`.
    fn leaf(&self, width: Abs, location: Location) -> Leaf {
        if let Some(band) = &self.band {
            return Leaf::Band(band.clone());
        }
        Leaf::Box(Arc::new(BlockObject {
            size: Size::new(width, self.height),
            location,
            content: Some(EcoVec::new()),
            baselines: None,
            display: None,
            in_row: self.in_row,
            first: self.first,
            rule: None,
            notes: self.notes.clone(),
            spare: None,
        }))
    }
}

/// The notes of the footnotes anchored in `leaf`, in order, blank
/// ([`Note::blank`]): those of a paragraph's lines, of a band's cells, or
/// those a blank leaf already holds.
fn blank_notes(leaf: &Leaf, out: &mut EcoVec<Arc<Note>>) {
    match leaf {
        Leaf::Paragraph(paragraph) => {
            out.extend(paragraph.notes.iter().map(|a| Note::blank(&a.note)));
        }
        Leaf::Box(object) => out.extend(object.notes.iter().cloned()),
        Leaf::Band(band) => {
            for cell in &band.cells {
                for item in &cell.flow.items {
                    blank_notes(&item.leaf, out);
                }
            }
        }
        Leaf::Container(leaf) => {
            for item in &leaf.flow.items {
                blank_notes(&item.leaf, out);
            }
        }
        Leaf::Empty => {}
    }
}

/// The blank leaves that stand for a measured flow: one per line of each
/// paragraph and one per other leaf, with the leading and spaces between
/// them and what a page break between them costs; the first holds what
/// lies above the first leaf inside the flow's box, the last what lies
/// below the last, but for the spaces that collapse through its edges
/// ([`extent`]).
fn blanks_of(flow: &Flow, location: Location) -> Blanks {
    let (before, _, after) = extent(flow);
    let mut out: Vec<Blank> = Vec::new();
    // The blank header bands of the flow's grids, made once each and shared
    // by the bands that set them again, as the shown grid shares them.
    let mut headers: HashMap<usize, Arc<Band>> = HashMap::new();
    for (i, item) in flow.items.iter().enumerate() {
        // What lies before the leaf in the content: the padding and borders
        // of the blocks that end there, kept at the foot of a page that a
        // break there ends, those of the blocks that start, kept at the top
        // of the next, and the rest, dropped (#634).
        let (gap, solid, top, penalty, spreads, soft, forced, column, parity) = match i {
            0 => (
                Abs::zero(),
                Abs::zero(),
                Abs::zero(),
                0.0,
                0,
                0.0,
                false,
                false,
                None,
            ),
            _ => {
                let b = &item.before;
                let bottom = b.walk(Walk::Bottom, |_, _| {});
                let top = b.walk(Walk::Top, |_, _| {});
                let gap = (b.gap() - bottom - top).max(Abs::zero());
                (
                    gap, bottom, top, b.penalty, b.spreads, b.soft, b.forced, b.column, b.parity,
                )
            }
        };
        let from = out.len();
        match &item.leaf {
            Leaf::Paragraph(paragraph) => {
                let lines = &paragraph.layout.lines;
                if lines.is_empty() {
                    // A paragraph with no lines keeps what lies before it.
                    out.push(Blank {
                        height: top,
                        gap,
                        solid,
                        penalty,
                        spreads,
                        soft,
                        forced,
                        column,
                        parity,
                        notes: EcoVec::new(),
                        band: None,
                        master: None,
                        item: 0,
                        closed: false,
                        in_row: (None, None),
                        first: None,
                    });
                }
                for (l, line) in lines.iter().enumerate() {
                    let height = line.ascent + line.descent;
                    // The notes anchored in the line, as the page builder
                    // finds them in a shown paragraph's lines.
                    let range = &line.range;
                    let notes = paragraph
                        .notes
                        .iter()
                        .filter(|a| {
                            let at = a.range.start;
                            range.start <= at && (at < range.end || at == range.start)
                        })
                        .map(|a| Note::blank(&a.note))
                        .collect();
                    if l == 0 {
                        out.push(Blank {
                            height: height + top,
                            gap,
                            solid,
                            penalty,
                            spreads,
                            soft,
                            forced,
                            column,
                            parity,
                            notes,
                            band: None,
                            master: None,
                            item: 0,
                            closed: false,
                            in_row: (None, None),
                            first: None,
                        });
                    } else {
                        let between = item.between(paragraph, l);
                        out.push(Blank {
                            height,
                            gap: between.gap(),
                            solid: Abs::zero(),
                            penalty: between.penalty,
                            spreads: between.spreads,
                            soft: between.soft,
                            forced: false,
                            column: false,
                            parity: None,
                            notes,
                            band: None,
                            master: None,
                            item: 0,
                            closed: false,
                            in_row: (None, None),
                            first: None,
                        });
                    }
                }
            }
            Leaf::Band(band) => {
                // The padding and borders of the blocks that start before
                // the band, such as a grid's top border, stand above it.
                // The content has no break between them and the band, so
                // one here costs more than any break the content has.
                let (gap, solid, penalty) = if top != Abs::zero() {
                    out.push(Blank {
                        height: top,
                        gap,
                        solid,
                        penalty,
                        spreads,
                        soft,
                        forced,
                        column,
                        parity,
                        notes: EcoVec::new(),
                        band: None,
                        master: None,
                        item: 0,
                        closed: false,
                        in_row: (None, None),
                        first: None,
                    });
                    (Abs::zero(), Abs::zero(), GLUED)
                } else {
                    (gap, solid, penalty)
                };
                out.push(Blank {
                    height: band.height,
                    gap,
                    solid,
                    penalty,
                    spreads,
                    soft,
                    forced: forced && top == Abs::zero(),
                    column: column && top == Abs::zero(),
                    parity: if top == Abs::zero() { parity } else { None },
                    notes: EcoVec::new(),
                    band: Some(blank_band(band, location, &mut headers)),
                    master: None,
                    item: 0,
                    closed: false,
                    in_row: (None, None),
                    first: None,
                });
            }
            leaf => {
                let mut notes = EcoVec::new();
                blank_notes(leaf, &mut notes);
                out.push(Blank {
                    height: leaf_height(leaf) + top,
                    gap,
                    solid,
                    penalty,
                    spreads,
                    soft,
                    forced,
                    column,
                    parity,
                    notes,
                    band: None,
                    master: None,
                    item: 0,
                    closed: false,
                    in_row: (None, None),
                    first: None,
                });
            }
        }
        for blank in &mut out[from..] {
            blank.item = i;
            blank.master = item.master().cloned();
            blank.closed = item.closed;
        }
    }
    if out.is_empty() {
        out.push(Blank {
            height: Abs::zero(),
            gap: Abs::zero(),
            solid: Abs::zero(),
            penalty: 0.0,
            spreads: 0,
            soft: 0.0,
            forced: false,
            column: false,
            parity: None,
            notes: EcoVec::new(),
            band: None,
            master: None,
            item: 0,
            closed: false,
            in_row: (None, None),
            first: None,
        });
    }
    // A display at an end of the content stands in a row with one next to
    // the content, as it would be shown.
    let shown = |item: &&Item| !matches!(item.leaf, Leaf::Empty);
    let end = |item: Option<&Item>| match item.map(|item| &item.leaf) {
        Some(Leaf::Box(object)) => object.in_row,
        _ => (None, None),
    };
    let framed = |parts: &mut dyn Iterator<Item = &Part>| {
        // The display's own padding and border come first.
        let mut insets = parts.filter_map(|part| match part {
            Part::Solid(inset) => Some(*inset),
            _ => None,
        });
        insets.next();
        insets.any(|inset| inset != Abs::zero())
    };
    if !framed(&mut flow.boundary(0).parts.iter().rev())
        && let Some(first) = out.first_mut()
    {
        first.in_row.0 = end(flow.items.iter().find(shown)).0;
    }
    if !framed(&mut flow.end.parts.iter())
        && let Some(last) = out.last_mut()
    {
        last.in_row.1 = end(flow.items.iter().rfind(shown)).1;
    }
    if let (Some(first), Some(item)) = (out.first_mut(), flow.items.first()) {
        first.first = first_baseline(item, 0);
    }
    // What lies inside the flow's box above its first leaf and below its
    // last: its padding and borders, the spaces and leading inside them,
    // which the blank leaves' boundaries hold as the content's do, so that
    // a page break there drops and keeps what it would drop and keep in
    // the content. The boxes inside are left out, as nothing is drawn.
    let inside = |parts: &[Part]| -> Vec<Part> {
        parts
            .iter()
            .filter(|p| !matches!(p, Part::Open(..) | Part::Close))
            .cloned()
            .collect()
    };
    let first = flow.boundary(0);
    let open = first
        .parts
        .iter()
        .position(|p| matches!(p, Part::Open(..)))
        .map_or(first.parts.len(), |i| i + 1);
    let close = flow
        .end
        .parts
        .iter()
        .rposition(|p| matches!(p, Part::Close))
        .unwrap_or(0);
    Blanks {
        head: inside(&first.parts[open..]),
        head_gap: (first.gap() - before).max(Abs::zero()),
        leaves: out,
        foot: inside(&flow.end.parts[..close]),
        foot_gap: (flow.end.gap() - after).max(Abs::zero()),
        notes: EcoVec::new(),
        cell: None,
        first_break: None,
    }
}

/// A band of hidden content, blank (#634): its cells' flows blank
/// ([`blank_flow`]), and its header bands too, so that it breaks as the band
/// does, and a page that continues its grid starts with the header bands'
/// space, but draws nothing: no boxes, no header rule, and no page breaks
/// that its blocks asked for to report.
fn blank_band(
    band: &Arc<Band>,
    location: Location,
    headers: &mut HashMap<usize, Arc<Band>>,
) -> Arc<Band> {
    let key = Arc::as_ptr(band) as usize;
    if let Some(blank) = headers.get(&key) {
        return blank.clone();
    }
    let cells = band
        .cells
        .iter()
        .map(|cell| BandCell {
            flow: blank_flow(&cell.flow, location),
            top: cell.top,
            bottom: cell.bottom,
            last: cell.last,
            outer: cell.outer,
            corners: cell.corners,
        })
        .collect();
    let mut out = Band {
        cells,
        height: band.height,
        breakable: band.breakable,
        rows: band.rows,
        step: band.step,
        span: band.span,
        header: band.header,
        headers: band
            .headers
            .iter()
            .map(|h| blank_band(h, location, headers))
            .collect(),
        rule: None,
        dropped: EcoVec::new(),
        areas: band.areas.clone(),
        x: band.x,
        width: band.width,
        overflow: Abs::zero(),
        columns: Abs::zero(),
        starts: true,
        others: EcoVec::new(),
        hash: 0,
    };
    let mut hasher = Fx::default();
    out.hash(&mut hasher);
    out.hash = hasher.finish();
    let out = Arc::new(out);
    if band.header {
        headers.insert(key, out.clone());
    }
    out
}

/// The flow of a cell of hidden content, blank: its blank leaves
/// ([`blanks_of`]) without its boxes, the padding and borders inside its
/// own box above the first and below the last, as the cell's flow has them.
fn blank_flow(flow: &Flow, location: Location) -> Flow {
    let width = flow
        .items
        .first()
        .and_then(|item| item.stack.first())
        .map_or(Abs::zero(), |(b, _)| b.content().1);
    let blanks = blanks_of(flow, location);
    let items: Vec<Item> = blanks
        .leaves
        .iter()
        .enumerate()
        .map(|(i, blank)| {
            let mut before = Boundary::default();
            if i == 0 {
                before.parts.extend(blanks.head.iter().cloned());
            } else {
                if blank.solid != Abs::zero() {
                    before.parts.push(Part::Solid(blank.solid));
                }
                before.parts.push(Part::Lead(blank.gap));
                before.penalty = blank.penalty;
                before.spreads = blank.spreads;
                before.soft = blank.soft;
                before.forced = blank.forced;
                before.column = blank.column;
                before.parity = blank.parity;
            }
            Item {
                before,
                leaf: blank.leaf(width, location),
                stack: EcoVec::new(),
                inside: Boundary::default(),
                floats: EcoVec::new(),
                wraps: EcoVec::new(),
                beside: EcoVec::new(),
                clears: false,
                blank: None,
                over: None,
                closed: blank.closed,
            }
        })
        .collect();
    let origins = vec![Origin::Empty; items.len()];
    Flow {
        items,
        end: Boundary {
            parts: blanks.foot.iter().cloned().collect(),
            ..Boundary::default()
        },
        origins,
        cells: Vec::new(),
        spaces: EcoVec::new(),
        rooms: EcoVec::new(),
        marks: Vec::new(),
        floats: EcoVec::new(),
        beside: EcoVec::new(),
    }
}

/// The blank leaves of answer space that may break across pages (SPEC
/// §6.3): `height` in slices `spacing` tall, but no taller than the body,
/// `body`, the last what is left, where a break that leaves fewer than two
/// on either side costs [`WIDOW`], as between ruled lines with
/// `rule-breakable: true`. Past [`MAX_RULE_LINES`] slices, the space is
/// cut short.
///
/// Where content lies over the first `above` of it (`display: overlay`),
/// the leaves are the rest of it: the space breaks where it would without
/// the content, at the same costs.
fn slices(height: Abs, above: Abs, spacing: Abs, body: Abs) -> Blanks {
    let spacing = spacing.min(body).max(Abs::pt(1.0));
    // A height a whole number of slices tall is that many, not one more.
    let slices = height.to_pt() / spacing.to_pt() - 1e-9;
    let count = (slices.ceil().max(1.0) as usize).min(MAX_RULE_LINES);
    let first = (above.to_pt() / spacing.to_pt() + 1e-9).floor().max(0.0) as usize;
    let leaves = (first..count)
        .map(|i| {
            let below = spacing * i as f64;
            let covered = (above - below).max(Abs::zero());
            let mut penalty = 0.0;
            if (i > 0 || covered > Abs::zero()) && i < 2 {
                penalty += WIDOW;
            }
            if i > 0 && count - i < 2 {
                penalty += WIDOW;
            }
            let slice = if i + 1 == count {
                (height - below).max(Abs::zero()).min(spacing)
            } else {
                spacing
            };
            Blank {
                height: (slice - covered).max(Abs::zero()),
                gap: Abs::zero(),
                solid: Abs::zero(),
                penalty,
                spreads: 0,
                soft: 0.0,
                forced: false,
                column: false,
                parity: None,
                notes: EcoVec::new(),
                band: None,
                master: None,
                item: 0,
                closed: false,
                in_row: (None, None),
                first: None,
            }
        })
        .collect();
    Blanks {
        leaves,
        ..Blanks::default()
    }
}

/// The blank leaves of a hidden block (SPEC §6.3), with what lies above
/// the first and below the last inside the content's box.
#[derive(Default)]
pub(super) struct Blanks {
    /// What lies inside the box above the first leaf: padding, borders,
    /// spaces and leading, without the boxes.
    head: Vec<Part>,
    /// How tall that is, with the spaces that collapse through the box's
    /// top left out.
    head_gap: Abs,
    leaves: Vec<Blank>,
    /// What lies inside the box below the last leaf.
    foot: Vec<Part>,
    /// How tall that is, with the spaces that collapse through the box's
    /// bottom left out.
    foot_gap: Abs,
    /// For a hidden cell, which is a box as tall as its content, the notes
    /// of the footnotes anchored in the content, blank ([`Note::blank`]).
    notes: EcoVec<Arc<Note>>,
    /// For a hidden cell, how tall its content is without its `min-height`,
    /// and its [`BlockObject::first`].
    cell: Option<(Abs, Option<Abs>)>,
    /// For a hidden block that names a master, the page break that its
    /// content's first block asks for, with its parity, which its own box
    /// cannot hold (#854).
    first_break: Option<Option<bool>>,
}

impl Blanks {
    /// How tall they are, with what lies between them.
    fn height(&self) -> Abs {
        let mut sum = self.head_gap + self.foot_gap;
        for (i, b) in self.leaves.iter().enumerate() {
            if i > 0 {
                sum += b.solid + b.gap;
            }
            sum += b.height;
        }
        sum
    }
}

/// What the boundary being built has seen since the last leaf.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
enum Event {
    Close(Arc<BlockBox>),
    Open(Arc<BlockBox>, Location),
    /// A run-in element, whose text the paragraph after it holds (SPEC
    /// §7.2): the space before it and the break it asks for.
    RunIn(Arc<BlockBox>),
    /// What lies inside the box of the content a hidden block measures,
    /// above its first leaf or below its last, without the boxes (SPEC
    /// §6.3).
    Parts(Vec<Part>),
    /// A float left the flow: its index in the floats anchored before the
    /// next leaf.
    Float(usize),
}

/// Test hooks that size objects (SPEC §7.2): until maths and images are
/// laid out, nothing else does.
#[derive(Copy, Clone)]
pub(super) struct Sizes<'a> {
    /// The size of an inline object, by the element it stands for.
    pub inline: Option<&'a SizeObject<'a>>,
    /// The size of the content of a block that holds no paragraphs.
    pub block: Option<&'a SizeBlock<'a>>,
    /// The build's formulas laid out, which size inline formulas and
    /// displays where the hooks do not.
    pub maths: &'a Maths,
}

/// The grids a builder sets, by location (SPEC §7.4).
#[derive(Debug, Copy, Clone)]
struct Grids<'a> {
    /// Those of the content it builds.
    here: &'a HashMap<Location, GridLayout>,
    /// Those of the build as the lines query sized them, for the notes
    /// anchored in cells laid out at another width.
    body: &'a HashMap<Location, GridLayout>,
}

impl<'a> Grids<'a> {
    fn get(self, location: &Location) -> Option<&'a GridLayout> {
        self.here.get(location).or_else(|| self.body.get(location))
    }
}

struct Builder<'a> {
    sizes: Sizes<'a>,
    /// Runs before each block, and may unwind.
    check: &'a dyn Fn(),
    /// The displays of the build, by the location of their element, as
    /// indices into [`Text::maths`].
    displays: Arc<HashMap<Location, usize>>,
    text: &'a Text,
    cache: &'a Cache,
    shared: &'a Shared,
    /// The page cache's clock, for [`Shared`].
    now: u64,
    /// The layout containers of the components in use (SPEC §3.3).
    containers: &'a Containers,
    layouts: &'a [Arc<ParagraphLayout>],
    slots: &'a [LineSlot],
    props: &'a Properties,
    fonts: &'a Fonts,
    /// The width of the body.
    width: Abs,
    /// The width of the page's body, which a footnote's note is as wide
    /// as, also where content is measured in a block of another width.
    body: Abs,
    /// The height of the body: no `min-height` is taller than it, less the
    /// padding and borders around the content box ([`Builder::room`]), so
    /// that a block's foot always fits on a page.
    height: Abs,
    /// The padding and borders, top and bottom, of the blocks open around
    /// the root of a builder of a cell or of measured content, which a
    /// sized block inside it fits within with its own; zero for the
    /// build's flow and a note's.
    outer: Abs,
    /// The blocks around that root, outermost first, whose spaces count in
    /// the room of a page-high box ([`Builder::held`]).
    around: EcoVec<Arc<BlockBox>>,
    metrics: FaceMetrics<'a>,
    /// The blocks open, outermost first, with their locations.
    stack: EcoVec<(Arc<BlockBox>, Location)>,
    /// The blocks that closed and opened since the last leaf.
    pending: Vec<Event>,
    /// The last header of a render template that ended: its element, and how
    /// many leaves and how many of `pending` stood before its end.
    header: Option<(Location, usize, usize)>,
    /// The last leaf.
    prev: Option<Leaf>,
    /// What the last leaf, where it is a display with at most empty
    /// paragraphs below it, takes below it beside another.
    row_above: Option<InRow>,
    items: Vec<Item>,
    origins: Vec<Origin>,
    /// Whether it builds a footnote's note, whose own footnotes are not
    /// placed (the text stage reports them).
    in_note: bool,
    /// The blocks with a `min-height`, to grow once the flow is built.
    fills: Vec<Fill>,
    /// Whether it builds a cell of a grid, whose paragraphs' images are
    /// sized in the cell's width.
    in_cell: bool,
    /// Whether its flow stands between the edges of such a cell, which drop
    /// the spaces of its first and last blocks (SPEC §7.4). A slide's areas
    /// and a container's regions keep those inside padding, as pages do.
    edged: bool,
    /// The grids laid out, by location (SPEC §7.4).
    grids: Grids<'a>,
    /// Where the leaves of each band's cells come from ([`Flow::cells`]).
    cells: CellOrigins,
    /// The spaces laid out so far, shared with the builders of notes and
    /// cells ([`Flow::spaces`]).
    spaces: &'a RefCell<Vec<SpaceHeight>>,
    /// The heights of the contents of blocks over their space, which are
    /// measured inside each other ([`Builder::content_height`]).
    heights: &'a RefCell<HashMap<ContentKey, Abs>>,
    /// The spaces of the text, by element instance and part, as indices
    /// into [`Text::spaces`].
    space_at: &'a SpaceIndex,
    /// The running marks set so far ([`Flow::marks`]).
    marks: Vec<(usize, Mark)>,
    /// Whether floats leave this flow (SPEC §7.5): the build's own and a
    /// layout container's in it, not a note's, a cell's or measured
    /// content's.
    floats: bool,
    /// The page masters whose page opens a layout container for the body
    /// (SPEC §3.3, #1120): each master's name, `None` for the default, with
    /// the container, its trigger's value and the master's page style;
    /// empty but in the build's own flow.
    masters: &'a [BodyMaster],
    /// Whether a block asks for a column break here ([`Boundary::column`]):
    /// in a layout container's child flow, and in the content it measures
    /// for hidden content, so that variants break alike (SPEC §6.3).
    columns: bool,
    /// The floats that left the flow since the last leaf, anchored before
    /// the next ([`Item::floats`], [`Flow::floats`]).
    anchored: EcoVec<Arc<Float>>,
    /// The blocks in the margin written since the last leaf
    /// ([`Item::beside`], [`Flow::beside`]).
    beside: EcoVec<Beside>,
    /// For each block open, whether the leaves in it clear `wrap` floats
    /// (SPEC §7.7): `Some(true)` for a heading, code, a table, display
    /// maths or a layout container with `wrap-clear: block`, `Some(false)`
    /// for one with `wrap-clear: none`, `None` for other blocks.
    clears: Vec<Option<bool>>,
    /// For the block built next, where its anchor is, when it is written in
    /// the text of a paragraph that `wrap` floats may stand beside: the
    /// paragraph's leaf, and the place in its text.
    holder: Option<(usize, usize)>,
    /// The innermost block open whose content lies over the lines of its
    /// space (`display: overlay`, SPEC §6.3).
    over: Option<Overlay>,
    /// For the child flow of a layout container over the lines of a space,
    /// that space: its regions put its lines on them (SPEC §6.3).
    regions_over: Option<Overlay>,
    /// How many of the blocks open ask for a width of their own (SPEC
    /// §7.2, D-1632-1): their paragraphs are broken in the box the builder
    /// gives them, and again where a page places it in another width
    /// ([`Builder::child_box`], #1649).
    sized: usize,
    /// Whether what the builder sets lies inside content over its space
    /// (`display: overlay`, SPEC §6.3) whose box is not on its stack: a
    /// cell's or a child flow's, or the content measured for the space,
    /// where `extend` widens no block as over the space ([`Builder::child_box`]).
    unextended: bool,
    /// Of what is around the root of a builder that measures a block:
    /// [`BlockBox::beyond`].
    beyond: Abs,
    /// How much narrower than its content box a layout container sets the
    /// blocks of the child flow being built, such as a column set's columns
    /// (`LayoutContainer::flow_width`): the flow's paragraphs are broken at
    /// that width, so that the lines counted here, such as an answer's
    /// below its content, are those the regions take (SPEC §6.3, #1679).
    narrower: Abs,
    /// The layout container whose child flow is being built and how much
    /// narrower than its box its columns are, so that a block it sets
    /// across them is counted at their width ([`Builder::block`]).
    spanning: Option<(usize, Abs)>,
    /// How the pages and regions the flow is set in give its blocks other
    /// widths than its body does ([`Band::others`]).
    settings: EcoVec<Setting>,
    /// How they give the notes anchored in it other widths.
    notes: NoteWidths,
    /// Whether it builds the cells of a grid at another width than the
    /// lines and slots of their paragraphs are for: they are broken again
    /// in the boxes the builder gives them.
    resized: bool,
    /// The box `align-box: body` stands for (D-1646-1) in a float, whose
    /// content box it is, and in the flow of a block measured on its own,
    /// where it is that of the flow around it; else `None`, and it is the
    /// content of the outermost open block.
    frame: Option<(Abs, Abs)>,
    /// The areas of the slide the flow is in, whose blocks leave it for
    /// theirs ([`TextBlock::areas`], SPEC §11.3, D-1640-1).
    areas: Option<Arc<SlideAreas>>,
    /// The part of a margin note that its `align-point: baseline(..)`
    /// names, with the note's element instance, and where to put the leaves
    /// it holds once they are made.
    part: Option<SoughtPart>,
}

/// A band of a grid laid out ([`Builder::bands_of`]), with where the leaves
/// of its cells come from and the running marks set in them.
struct LaidBand {
    band: Arc<Band>,
    sources: Vec<CellSource>,
    marks: Vec<Mark>,
}

/// What the box of measured content leaves out (SPEC §6.3).
#[derive(Copy, Clone)]
enum Bare {
    /// Its `min-height`, so that only its content counts, which answer
    /// space scales.
    MinHeight,
    /// What a break inside it costs, which the hidden block that holds the
    /// blank leaves adds itself.
    Keeps,
}

/// The running marks set in `flow`, a cell's, in document order, with those
/// of the child flows of the layout containers in it: a row sets them all
/// where it starts (SPEC §7.8, #1207).
fn marks_in(flow: &Flow) -> Vec<Mark> {
    let mut marks = Vec::new();
    let mut own = flow.marks.iter().peekable();
    for (i, item) in flow.items.iter().enumerate() {
        while let Some((_, mark)) = own.next_if(|(at, _)| *at <= i) {
            marks.push(mark.clone());
        }
        if let Leaf::Container(leaf) = &item.leaf {
            marks.extend(marks_in(&leaf.flow));
        }
    }
    marks.extend(own.map(|(_, mark)| mark.clone()));
    marks
}

/// The spaces of a text by element instance and part.
type SpaceIndex = HashMap<(Location, Option<Name>), usize>;

/// How many top-level blocks of the build's flows the page cache's flows
/// took from earlier flows, and how many they built (#831).
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Hash)]
pub struct FlowStats {
    /// Top-level blocks taken from an earlier flow.
    pub reused: u64,
    /// Top-level blocks built.
    pub built: u64,
}

/// What the build's flow made of one of its top-level blocks (#831): the
/// leaves it added and what they set, with the indices of leaves counted
/// from its first, and the builder's state after it. A later flow whose
/// block reads what [`SegmentKey`] holds, and starts from the same state,
/// makes the same, so it takes these instead of building them again.
pub(super) struct Segment {
    key: SegmentKey,
    items: Vec<Item>,
    origins: Vec<Origin>,
    cells: CellOrigins,
    marks: Vec<(usize, Mark)>,
    fills: Vec<Fill>,
    spaces: Vec<SpaceHeight>,
    pending: Vec<Event>,
    prev: Option<Leaf>,
    row_above: Option<InRow>,
    anchored: EcoVec<Arc<Float>>,
    beside: EcoVec<Beside>,
}

impl PartialEq for Segment {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}

impl Eq for Segment {}

/// Everything a top-level block's leaves depend on (#831): the block and
/// its box, the bodies it is laid out in, the builder's state before it,
/// and the parts of the text and of the earlier stages it reads, each
/// with its index.
#[derive(Clone, Eq, PartialEq)]
struct SegmentKey {
    /// Whether the build's layout only measures, which its containers read.
    measures_only: bool,
    width: Abs,
    body: Abs,
    height: Abs,
    stack: EcoVec<(Arc<BlockBox>, Location)>,
    clears: Vec<Option<bool>>,
    boxed: Arc<BlockBox>,
    block: TextBlock,
    pending: Vec<Event>,
    prev: Option<Leaf>,
    row_above: Option<InRow>,
    last: Option<EcoVec<(Arc<BlockBox>, Location)>>,
    anchored: EcoVec<Arc<Float>>,
    beside: EcoVec<Beside>,
    paragraphs: Vec<(usize, Arc<ParagraphLayout>, LineSlot, TextParagraph)>,
    /// The inline formulas and images of those paragraphs, laid out.
    objects: Vec<Option<LaidObject>>,
    notes: Vec<(usize, TextBlock, Option<usize>)>,
    /// The displays, with their formulas laid out.
    maths: Vec<(usize, TextMath, Option<Arc<Display>>)>,
    /// The inline formulas of those paragraphs, whose readings a running
    /// mark's text holds (D-1031-1).
    inline: Vec<(usize, TextMath)>,
    grids: Vec<GridLayout>,
    /// The other widths they may have; none without grids.
    settings: EcoVec<Setting>,
    /// The same for the notes anchored in it.
    widths: NoteWidths,
    spaces: Vec<(usize, TextSpace)>,
}

impl SegmentKey {
    /// A cheap fingerprint: equal keys of the same shared paragraphs have
    /// equal ones, and keys that differ in what they hold by pointer only
    /// are told apart by equality.
    fn fingerprint(&self) -> u64 {
        let mut hasher = Fx::default();
        self.width.hash(&mut hasher);
        self.body.hash(&mut hasher);
        self.height.hash(&mut hasher);
        self.block.location.hash(&mut hasher);
        self.block.span.hash(&mut hasher);
        self.block.children.len().hash(&mut hasher);
        self.pending.len().hash(&mut hasher);
        self.prev.as_ref().map(Leaf::fingerprint).hash(&mut hasher);
        self.anchored.len().hash(&mut hasher);
        self.beside.len().hash(&mut hasher);
        for (i, layout, slot, paragraph) in &self.paragraphs {
            i.hash(&mut hasher);
            (Arc::as_ptr(layout) as usize).hash(&mut hasher);
            slot.hash(&mut hasher);
            (Arc::as_ptr(&paragraph.shaped) as usize).hash(&mut hasher);
            paragraph.location.hash(&mut hasher);
        }
        self.notes.len().hash(&mut hasher);
        self.maths.len().hash(&mut hasher);
        self.inline.len().hash(&mut hasher);
        self.grids.len().hash(&mut hasher);
        self.spaces.len().hash(&mut hasher);
        hasher.finish()
    }
}

/// An inline formula or image laid out: its size, what it draws and what
/// sizes it in lines of another width.
type LaidObject = (
    ObjectMetrics,
    EcoVec<(Point, FragmentItem)>,
    Option<Arc<LineFit>>,
);

/// The parts of the text a block reads, by index (#831).
#[derive(Default)]
struct Reads {
    paragraphs: BTreeSet<usize>,
    notes: BTreeSet<usize>,
    maths: BTreeSet<usize>,
    grids: Vec<Location>,
    spaces: BTreeSet<usize>,
}

/// A page master whose page opens a layout container for the body (SPEC
/// §3.3, #1120): its name, `None` for the default, the container, its
/// trigger's value, and the master's page style.
pub(super) type BodyMaster = (Option<EcoString>, usize, Value, ComputedStyle);

/// What a layout container opens on (SPEC §3.3): an element's children,
/// with its instance, source and style, or the top-level blocks of a page
/// master's body, with the master's page style (#1120).
struct Opened<'a> {
    children: &'a [TextFlow],
    location: Location,
    span: Span,
    style: ComputedStyle,
}

/// What a space that may break, without ruled lines, has besides the
/// content over it (`display: overlay`, SPEC §6.3).
struct Rest {
    /// How tall the space is.
    full: Abs,
    /// How tall its content is; `None` where it stands on lines, its own
    /// or an outer space's, so that its height is known once it is set.
    content: Option<Abs>,
    /// How tall the slices of what it leaves empty are.
    spacing: Abs,
    /// The room a page has for it.
    room: Abs,
}

/// A block with a `min-height` (SPEC §6.3): the leaves it holds, and how
/// deep it is in their stacks.
#[derive(Clone)]
struct Fill {
    /// Its first leaf.
    first: usize,
    /// The leaf after its last.
    end: usize,
    /// How many of its first leaves are the header its render template
    /// made, which stays at its top as `align-content` moves the rest.
    header: usize,
    /// Its index in the stacks of its leaves.
    depth: usize,
    /// The part its block holds, if it is a part's.
    part: Option<Name>,
    /// The height its content box has at least.
    min: Abs,
}

impl Builder<'_> {
    /// Whether the children of the block being built are the top-level
    /// blocks of the build's own flow: the root's, or those of the root's
    /// only block (#1120).
    fn at_body(&self) -> bool {
        let depth = match self.text.root.children.as_slice() {
            [TextFlow::Block(b)]
                if b.element.namespace.is_none() && b.element.name.as_str() == "section" =>
            {
                2
            }
            _ => 1,
        };
        self.floats
            && !self.in_note
            && !self.in_cell
            && !self.in_container()
            && self.stack.len() == depth
    }

    /// The layout container the page of master `name` opens for the body
    /// (`None` for the default master), with its trigger's value and the
    /// master's page style, which the container reads (SPEC §3.3, #1120).
    fn body_container(&self, name: Option<&EcoString>) -> Option<(usize, Value, ComputedStyle)> {
        self.masters
            .iter()
            .find(|(n, ..)| n.as_ref() == name)
            .map(|(_, index, trigger, style)| (*index, trigger.clone(), style.clone()))
    }

    /// The children of `block`, the top-level blocks of the body, whose
    /// master's page opens a container: each run of them that names no
    /// master of its own one leaf of that container, and each that does
    /// a block of its own, as [`Builder::block`] builds it (#1120).
    fn body_runs(
        &mut self,
        block: &TextBlock,
        boxed: &Arc<BlockBox>,
        (index, trigger, style): (usize, Value, ComputedStyle),
    ) {
        let names = |child: &TextFlow| match child {
            TextFlow::Block(b) => {
                let own = boxed.child(&b.style, self.props, b.span);
                matches!(own.break_before, BreakBefore::Named(_))
            }
            TextFlow::Paragraph(_) => false,
        };
        let children = &block.children;
        let mut i = 0;
        while i < children.len() {
            if names(&children[i]) {
                if let TextFlow::Block(b) = &children[i] {
                    let child = self.child_box(boxed, b);
                    let child = self.shared.block(child, self.now);
                    self.block(b, child);
                }
                i += 1;
                continue;
            }
            let start = i;
            while i < children.len() && !names(&children[i]) {
                i += 1;
            }
            let span = match &children[start] {
                TextFlow::Block(b) => b.span,
                TextFlow::Paragraph(_) => block.span,
            };
            let opened = Opened {
                children: &children[start..i],
                location: Location::DETACHED,
                span,
                style: style.clone(),
            };
            self.container_of(opened, boxed.content(), index, trigger.clone());
        }
    }

    /// Whether this is a layout container's child flow, whose outermost box
    /// is the container's content box, of no element instance.
    fn in_container(&self) -> bool {
        self.stack
            .first()
            .is_some_and(|(_, l)| *l == Location::DETACHED)
    }

    /// Whether the children of the block being built are top-level blocks
    /// of the build's flow, which it takes from earlier flows where they
    /// read the same (#831): the root's, or those of the root's only
    /// block, in the build's own flow, without test hooks that size
    /// objects.
    fn memoises(&self) -> bool {
        // A root that holds one block, such as a document of one section,
        // has that block's children as its top-level blocks.
        let depth = match self.text.root.children.as_slice() {
            [TextFlow::Block(_)] => 2,
            _ => 1,
        };
        self.floats
            && !self.in_note
            && !self.in_cell
            && !self.in_container()
            && self.masters.is_empty()
            && self.stack.len() == depth
            && self.sizes.inline.is_none()
            && self.sizes.block.is_none()
    }

    /// Top-level block `block` with its box `boxed` (#831): its leaves as
    /// an earlier flow made them where the block read the same and the
    /// builder was in the same state, or else built and kept.
    fn segment(&mut self, block: &TextBlock, boxed: Arc<BlockBox>) {
        let key = self.segment_key(block, &boxed);
        if let Some(segment) = self.shared.segment(&key, self.now) {
            (self.check)();
            let base = self.items.len();
            self.items.extend(segment.items.iter().cloned());
            self.origins.extend(segment.origins.iter().copied());
            self.cells.extend(
                segment
                    .cells
                    .iter()
                    .map(|(k, cells)| (base + k, cells.clone())),
            );
            self.marks.extend(
                segment
                    .marks
                    .iter()
                    .map(|(k, mark)| (base + k, mark.clone())),
            );
            self.fills.extend(segment.fills.iter().map(|fill| Fill {
                first: base + fill.first,
                end: base + fill.end,
                ..fill.clone()
            }));
            self.spaces
                .borrow_mut()
                .extend(segment.spaces.iter().cloned());
            self.pending = segment.pending.clone();
            self.prev = segment.prev.clone();
            self.row_above = segment.row_above;
            self.anchored = segment.anchored.clone();
            self.beside = segment.beside.clone();
            return;
        }
        let base = self.items.len();
        let (cells, marks, fills) = (self.cells.len(), self.marks.len(), self.fills.len());
        let spaces = self.spaces.borrow().len();
        self.block(block, boxed);
        let segment = Segment {
            key,
            items: self.items[base..].to_vec(),
            origins: self.origins[base..].to_vec(),
            cells: self.cells[cells..]
                .iter()
                .map(|(k, c)| (k - base, c.clone()))
                .collect(),
            marks: self.marks[marks..]
                .iter()
                .map(|(k, m)| (k - base, m.clone()))
                .collect(),
            fills: self.fills[fills..]
                .iter()
                .map(|fill| Fill {
                    first: fill.first - base,
                    end: fill.end - base,
                    ..fill.clone()
                })
                .collect(),
            spaces: self.spaces.borrow()[spaces..].to_vec(),
            pending: self.pending.clone(),
            prev: self.prev.clone(),
            row_above: self.row_above,
            anchored: self.anchored.clone(),
            beside: self.beside.clone(),
        };
        self.shared.keep_segment(segment, self.now);
    }

    /// What top-level block `block`, with its box `boxed`, reads (#831),
    /// with the builder's state before it.
    fn segment_key(&self, block: &TextBlock, boxed: &Arc<BlockBox>) -> SegmentKey {
        let mut reads = Reads::default();
        self.reads(block, &mut reads);
        let text = self.text;
        SegmentKey {
            measures_only: self.containers.measures_only(),
            width: self.width,
            body: self.body,
            height: self.height,
            stack: self.stack.clone(),
            clears: self.clears.clone(),
            boxed: boxed.clone(),
            block: block.clone(),
            pending: self.pending.clone(),
            prev: self.prev.clone(),
            row_above: self.row_above,
            last: self.items.last().map(|item| item.stack.clone()),
            anchored: self.anchored.clone(),
            beside: self.beside.clone(),
            paragraphs: reads
                .paragraphs
                .iter()
                .map(|&i| {
                    (
                        i,
                        self.layouts[i].clone(),
                        self.slots[i],
                        text.paragraphs[i].clone(),
                    )
                })
                .collect(),
            notes: reads
                .notes
                .iter()
                .map(|&i| {
                    (
                        i,
                        text.notes[i].clone(),
                        text.continued.get(i).copied().flatten(),
                    )
                })
                .collect(),
            objects: reads
                .paragraphs
                .iter()
                .flat_map(|&i| text.paragraphs[i].objects.iter())
                .map(|o| {
                    let maths = self.sizes.maths;
                    let (metrics, items) = maths.object(o)?;
                    Some((metrics, items.clone(), maths.fit(o).cloned()))
                })
                .collect(),
            maths: reads
                .maths
                .iter()
                .map(|&i| {
                    (
                        i,
                        text.maths[i].clone(),
                        self.sizes.maths.display(i).cloned(),
                    )
                })
                .collect(),
            inline: reads
                .paragraphs
                .iter()
                .flat_map(|&i| text.paragraphs[i].objects.iter())
                .filter_map(|o| o.math.as_ref())
                .filter(|chunk| chunk.chunk == 0)
                .filter_map(|chunk| {
                    let math = text.maths.get(chunk.formula)?;
                    Some((chunk.formula, math.clone()))
                })
                .collect(),
            grids: reads
                .grids
                .iter()
                .filter_map(|l| self.grids.get(l).cloned())
                .collect(),
            settings: match reads.grids.is_empty() {
                true => EcoVec::new(),
                false => self.settings.clone(),
            },
            widths: match reads.grids.is_empty() {
                true => NoteWidths::default(),
                false => self.notes.clone(),
            },
            spaces: reads
                .spaces
                .iter()
                .map(|&i| (i, text.spaces[i].clone()))
                .collect(),
        }
    }

    /// Collects what `block` reads of the text (#831): its paragraphs, the
    /// footnotes they anchor and the marks that continue those, its
    /// displays and the paragraphs of their markers, its grids, and the
    /// spaces of its blocks with the content they measure.
    fn reads(&self, block: &TextBlock, out: &mut Reads) {
        if let Some(&i) = self.space_at.get(&(block.location, block.part.clone()))
            && out.spaces.insert(i)
            && let Some(measure) = &self.text.spaces[i].measure
        {
            self.reads(measure, out);
        }
        if let Some(&i) = self.displays.get(&block.location)
            && out.maths.insert(i)
            && let Some(lead) = self.text.maths[i].lead
        {
            self.read_paragraph(lead, out);
        }
        if let Some(TableRole::Grid { .. }) = block.table {
            out.grids.push(block.location);
        }
        // The text of its running mark.
        if let Some(run_in) = &block.run_in {
            self.read_paragraph(run_in.paragraph, out);
        }
        for child in &block.children {
            match child {
                TextFlow::Paragraph(i) => self.read_paragraph(*i, out),
                TextFlow::Block(b) => self.reads(b, out),
            }
        }
    }

    /// Collects paragraph `index` and the footnotes it anchors (#831).
    fn read_paragraph(&self, index: usize, out: &mut Reads) {
        if !out.paragraphs.insert(index) {
            return;
        }
        let text = self.text;
        for anchor in &text.paragraphs[index].notes {
            if out.notes.insert(anchor.note) {
                if let Some(note) = text.notes.get(anchor.note) {
                    self.reads(note, out);
                }
                if let Some(Some(mark)) = text.continued.get(anchor.note) {
                    self.read_paragraph(*mark, out);
                }
            }
        }
    }

    /// The flow of the blocks of `root`, the outermost a box as wide as the
    /// body.
    fn flow(self, root: &TextBlock) -> Flow {
        let root_box = BlockBox::of(&root.style, self.props, root.span, Abs::zero(), self.width);
        self.flow_in(root, root_box)
    }

    /// The flow of the blocks of `root`, the outermost the box `root_box`.
    fn flow_in(mut self, root: &TextBlock, root_box: BlockBox) -> Flow {
        let root_box = self.shared.block(Arc::new(root_box), self.now);
        self.block(root, root_box);
        let end = self.boundary(None);
        let mut flow = Flow {
            items: self.items,
            end,
            origins: self.origins,
            cells: self.cells,
            spaces: EcoVec::new(),
            rooms: EcoVec::new(),
            marks: self.marks,
            floats: std::mem::take(&mut self.anchored),
            beside: std::mem::take(&mut self.beside),
        };
        // Inner blocks first, so that an outer block measures the inner
        // ones grown.
        for fill in &self.fills {
            flow.fill(fill);
        }
        flow
    }

    /// The running mark `block` sets (SPEC §7.8): where its `running-mark`
    /// is `true`, or `auto` on a heading or a section whose first block is
    /// its heading, the text of its first paragraph, with its marker. A
    /// footnote's note sets none.
    fn mark(&self, block: &TextBlock) -> Option<Mark> {
        if self.in_note || block.part.is_some() {
            return None;
        }
        let sets = match block
            .style
            .value(self.props, super::builtin(self.props, "running-mark"))
        {
            // A slide always marks its pages, so that they know it
            // (D-1638-1).
            Some(Value::Bool(sets)) => *sets || is_slide(block),
            _ => {
                block.element.namespace.is_none()
                    && match block.element.name.as_str() {
                        "heading" => true,
                        // A section whose first block is its heading; a
                        // written one without a heading sets none (§4.2).
                        "section" => crate::model::section_sets_mark(block),
                        // A slide, so that its pages know it and the deck
                        // section it is in (#1638).
                        "slide" => true,
                        _ => false,
                    }
            }
        };
        if !sets {
            return None;
        }
        let text = match first_text(block) {
            Some((paragraph, range)) => {
                let paragraph = self.text.paragraphs.get(paragraph)?;
                mark_text(&with_formulas(paragraph, range, &self.text.maths))
            }
            // A slide without text still marks its pages.
            None if is_slide(block) => EcoString::new(),
            None => return None,
        };
        Some(
            Mark::new(block.element.clone(), text, block.location, true)
                .with_number(block.number.clone()),
        )
    }

    /// The note of a footnote, whose block is `block`: a flow of its own.
    /// Its origins are left out, as paragraphs' indices in the build's
    /// text move with edits elsewhere, and a note is the same wherever it
    /// is.
    fn note(&self, block: &TextBlock, continued: Option<usize>) -> Arc<Note> {
        // A declared note is set as a sidenote is (#1334).
        let figure = block.element.namespace.is_none()
            && matches!(block.element.name.as_str(), "marginfigure" | "figure");
        let min_width = length(&block.style, self.props, "note-min-width").max(Abs::zero());
        let bleed = match (block.style).value(self.props, super::builtin(self.props, "bleed")) {
            Some(Value::Array(items)) if figure => match items.as_slice() {
                [Value::Keyword(k), Value::Length(l)] if k.as_str() == "body" => {
                    (*l).clamp(Abs::zero(), self.width / 2.0)
                }
                _ => Abs::zero(),
            },
            _ => Abs::zero(),
        };
        let mut builder = Builder {
            sizes: self.sizes,
            displays: self.displays.clone(),
            text: self.text,
            cache: self.cache,
            shared: self.shared,
            now: self.now,
            containers: self.containers,
            check: self.check,
            layouts: self.layouts,
            slots: self.slots,
            props: self.props,
            fonts: self.fonts,
            width: self.body,
            body: self.body,
            height: self.height,
            outer: Abs::zero(),
            around: EcoVec::new(),
            metrics: FaceMetrics::new(self.fonts),
            stack: EcoVec::new(),
            pending: Vec::new(),
            header: None,
            prev: None,
            row_above: None,
            items: Vec::new(),
            origins: Vec::new(),
            in_note: true,
            in_cell: false,
            edged: false,
            fills: Vec::new(),
            grids: self.grids,
            cells: Vec::new(),
            spaces: self.spaces,
            heights: self.heights,
            space_at: self.space_at,
            marks: Vec::new(),
            floats: false,
            columns: false,
            masters: &[],
            anchored: EcoVec::new(),
            beside: EcoVec::new(),
            holder: None,
            clears: Vec::new(),
            over: None,
            regions_over: None,
            sized: 0,
            unextended: false,
            beyond: Abs::zero(),
            narrower: Abs::zero(),
            spanning: None,
            settings: match block.margin {
                true => self.notes.margin(self.body, min_width, bleed),
                false => self.notes.foot.clone(),
            },
            notes: self.notes.clone(),
            resized: self.resized,
            frame: None,
            areas: None,
            part: None,
        };
        let mark = continued.and_then(|i| builder.paragraph_info(i));
        let part = self.asked_part(block).filter(|_| block.margin);
        let found = Rc::new(Cell::new(None));
        builder.part = part
            .clone()
            .map(|name| (block.location, name, found.clone()));
        let mut flow = builder.flow(block);
        let point = match self.align_point(block, found.get()) {
            // A margin figure that starts with a picture stands level by its
            // top, not by the picture's foot (D-965-1).
            AlignPoint::Auto if figure && !starts_with_text(&flow) => AlignPoint::Top,
            point => point,
        };
        let no_part = part.filter(|_| found.get().is_none());
        flow.origins.clear();
        flow.cells.clear();
        // The mark stands where the note's first paragraph does.
        let first = flow.items.iter().find_map(|item| match &item.leaf {
            Leaf::Paragraph(p) => Some(p.slot),
            _ => None,
        });
        let mark = match (mark, first) {
            (Some(mark), Some(slot)) if mark.slot != slot => Some(self.reslot(&mark, slot)),
            (mark, _) => mark,
        };
        let margin = block.margin.then(|| MarginRules {
            point,
            figure,
            // `auto`: as far as the column's top, as `\marginpar` (D-81-3).
            max_raise: match block
                .style
                .value(self.props, super::builtin(self.props, "note-max-raise"))
            {
                Some(Value::Length(l)) => (*l).max(Abs::zero()),
                _ => Abs::inf(),
            },
            min_width,
            bleed,
            gap: length(&block.style, self.props, "wrap-gap").max(Abs::zero()),
        });
        Arc::new(Note {
            location: block.location,
            span: block.span,
            flow,
            body: self.body,
            mark,
            blank: false,
            margin,
            no_part,
        })
    }

    /// The part of `block` whose first baseline its `align-point:
    /// baseline(..)` takes (SPEC §7.1).
    fn asked_part(&self, block: &TextBlock) -> Option<Name> {
        let asked = (block.style).value(self.props, super::builtin(self.props, "align-point"));
        match asked {
            Some(Value::Call(_, args)) => match args.as_slice() {
                [Value::Keyword(part)] => Some(part.clone()),
                _ => None,
            },
            _ => None,
        }
    }

    /// The point of `block` that its `align-point` names, where the leaves
    /// `found` are those of the part it asks for.
    fn align_point(&self, block: &TextBlock, found: Option<(usize, usize)>) -> AlignPoint {
        let asked = (block.style).value(self.props, super::builtin(self.props, "align-point"));
        match (asked, found) {
            (_, Some((from, to))) => AlignPoint::Part(from, to),
            (Some(Value::Keyword(k)), _) => match k.as_str() {
                "top" => AlignPoint::Top,
                "center" => AlignPoint::Center,
                "bottom" => AlignPoint::Bottom,
                _ => AlignPoint::Baseline,
            },
            (Some(Value::Call(..)), _) => AlignPoint::Baseline,
            _ => AlignPoint::Auto,
        }
    }

    /// `block`, whose box is `boxed`, as a float that leaves the flow
    /// (SPEC §7.5): a block of kind `float` in the build's own flow whose
    /// `placement` the page builder makes other than `here`. A float that
    /// hidden content or answer space keeps in place, or whose content
    /// holds a layout container, stays in the flow ([`holds_container`]).
    /// The notes of the footnotes anchored in it leave its flow with it
    /// ([`Float::notes`]).
    fn float(&self, block: &TextBlock, boxed: &Arc<BlockBox>) -> Option<Arc<Float>> {
        if !self.floats || !block.float {
            return None;
        }
        let value = |name: &str| {
            block
                .style
                .value(self.props, super::builtin(self.props, name))
        };
        let mut place = match value("placement") {
            None | Some(Value::Auto) => FloatPlace::Auto,
            Some(Value::Keyword(k)) => match k.as_str() {
                "float" => FloatPlace::Auto,
                "top" => FloatPlace::Top,
                "bottom" => FloatPlace::Bottom,
                "page" => FloatPlace::Page,
                // Its width is known once its flow is built.
                "wrap" => FloatPlace::Wrap(WrapRules {
                    side: match value("side") {
                        Some(Value::Keyword(k)) => match k.as_str() {
                            "left" => WrapSide::Left,
                            "right" => WrapSide::Right,
                            "inner" => WrapSide::Inner,
                            _ => WrapSide::Outer,
                        },
                        _ => WrapSide::Outer,
                    },
                    width: Abs::zero(),
                    gap: match value("wrap-gap") {
                        Some(Value::Length(l)) => (*l).max(Abs::zero()),
                        _ => Abs::pt(6.0),
                    },
                    min_line: match value("wrap-min-line") {
                        Some(Value::Ratio(r)) => self.width * r.get().clamp(0.0, 1.0),
                        _ => self.width * 0.25,
                    },
                    both: matches!(value("wrap-sides"), Some(Value::Keyword(k)) if k.as_str() == "both"),
                    anchor_line: matches!(
                        value("wrap-align"),
                        Some(Value::Keyword(k)) if k.as_str() == "anchor-line"
                    ),
                    // Known once its flow is built, as its width is.
                    point: AlignPoint::Top,
                }),
                _ => return None,
            },
            Some(_) => return None,
        };
        // Nor does content over a space leave the flow (`display:
        // overlay`): it stands where the space does.
        if boxed.overlay
            || self
                .space_at
                .contains_key(&(block.location, block.part.clone()))
        {
            return None;
        }
        // A `wrap` float inside a layout container stays in its flow: the
        // text it wraps is the column's (SPEC §3.3, §7.7).
        if matches!(place, FloatPlace::Wrap(_)) && self.in_container() {
            return None;
        }
        let class: EcoString = match value("float-order") {
            Some(Value::Str(s)) => s.clone(),
            Some(Value::Keyword(k)) => k.as_str().into(),
            _ => eco_format!("{}", block.element),
        };
        let max_defer = match value("max-defer") {
            Some(Value::Int(n)) => usize::try_from(*n).unwrap_or(0).min(MAX_DEFER),
            _ => 2,
        };
        let page_area =
            matches!(value("float-area"), Some(Value::Keyword(k)) if k.as_str() == "page");
        let part = self
            .asked_part(block)
            .filter(|_| matches!(place, FloatPlace::Wrap(_)));
        let found = Rc::new(Cell::new(None));
        // It is as wide as the regions of the container it stands in, but
        // for one of the page's areas.
        let regions = self.settings.iter().filter(|s| s.reach.is_zero());
        let settings = match page_area {
            true => EcoVec::new(),
            false => regions.copied().collect(),
        };
        let builder = Builder {
            sizes: self.sizes,
            displays: self.displays.clone(),
            text: self.text,
            cache: self.cache,
            shared: self.shared,
            now: self.now,
            containers: self.containers,
            check: self.check,
            layouts: self.layouts,
            slots: self.slots,
            props: self.props,
            fonts: self.fonts,
            width: self.width,
            body: self.body,
            height: self.height,
            outer: Abs::zero(),
            around: EcoVec::new(),
            metrics: FaceMetrics::new(self.fonts),
            stack: EcoVec::new(),
            pending: Vec::new(),
            header: None,
            prev: None,
            row_above: None,
            items: Vec::new(),
            origins: Vec::new(),
            in_note: false,
            in_cell: false,
            edged: false,
            fills: Vec::new(),
            grids: self.grids,
            cells: Vec::new(),
            spaces: self.spaces,
            heights: self.heights,
            space_at: self.space_at,
            marks: Vec::new(),
            floats: false,
            columns: false,
            masters: &[],
            anchored: EcoVec::new(),
            beside: EcoVec::new(),
            holder: None,
            clears: Vec::new(),
            over: None,
            regions_over: None,
            sized: 0,
            unextended: false,
            beyond: self.beyond(),
            narrower: Abs::zero(),
            spanning: None,
            settings,
            notes: self.notes.clone(),
            resized: self.resized,
            frame: None,
            areas: None,
            part: part
                .clone()
                .map(|name| (block.location, name, found.clone())),
        };
        let mut flow = builder.flow_in(block, (**boxed).clone());
        if holds_container(&flow) {
            return None;
        }
        if let FloatPlace::Wrap(rules) = &mut place {
            // As wide as its content, within what leaves the text beside
            // it its narrowest line (D-82-2): the widest of its images and
            // block objects, or half the body where it has none.
            let most = (self.width - rules.gap - rules.min_line).max(Abs::zero());
            let content = content_width(&flow, self.width).unwrap_or(self.width * 0.5);
            rules.width = content.min(most);
            rules.point = match self.align_point(block, found.get()) {
                AlignPoint::Auto => AlignPoint::Top,
                point => point,
            };
        }
        let mut notes = EcoVec::new();
        take_notes(&mut flow, &mut notes);
        // Its origins and marks are left out, as a note's are: a float is
        // the same wherever it is.
        flow.origins.clear();
        flow.marks.clear();
        flow.cells.clear();
        // The spaces around its box separate it from what it is placed
        // next to, which the page builder collapses with theirs: those
        // before the first padding, border or leading, and after the last,
        // as spaces collapse through blocks without padding or borders. Its
        // last line's leading below it stays with it, as kept padding.
        let mut space_before = Abs::zero();
        if let Some(first) = flow.items.first_mut() {
            first.before.parts = strip_spaces(first.before.parts.iter(), &mut space_before);
        }
        let mut space_after = Abs::zero();
        let mut end = strip_spaces(flow.end.parts.iter().rev(), &mut space_after);
        end.make_mut().reverse();
        for part in end.make_mut() {
            if let Part::Lead(h) = part {
                *part = Part::Solid(*h);
            }
        }
        flow.end.parts = end;
        let mut head = flow
            .items
            .first()
            .map(|i| i.before.clone())
            .unwrap_or_default();
        head.parts = head
            .parts
            .iter()
            .filter(|p| !matches!(p, Part::Lead(_)))
            .cloned()
            .collect();
        let held = match &place {
            FloatPlace::Wrap(rules) => {
                held_widths(&flow, self.width, rules.width, self.cache).map(Arc::new)
            }
            _ => None,
        };
        Some(Arc::new(Float {
            location: block.location,
            span: block.span,
            flow,
            held,
            place,
            class,
            max_defer,
            page_area,
            space_before,
            space_after,
            head,
            body: self.width,
            notes,
            no_part: part.filter(|_| found.get().is_none()),
        }))
    }

    /// Adds `block`, whose box is `boxed`. In a layout container's child
    /// flow whose columns are narrower than its box, a block the container
    /// sets across them is counted at their width (#1679).
    fn block(&mut self, block: &TextBlock, boxed: Arc<BlockBox>) {
        let narrower = self.narrower;
        if let Some((index, by)) = self.spanning
            && by > Abs::zero()
            && self.containers.spans(index, &block.style)
        {
            self.narrower = (narrower - by).max(Abs::zero());
            self.spanning = None;
            let across = self.settings.iter().map(|s| Setting {
                widen: s.across,
                ..*s
            });
            let across = across.collect();
            let settings = std::mem::replace(&mut self.settings, across);
            self.own_block(block, boxed);
            self.settings = settings;
            self.spanning = Some((index, by));
        } else {
            self.own_block(block, boxed);
        }
        self.narrower = narrower;
    }

    fn own_block(&mut self, block: &TextBlock, boxed: Arc<BlockBox>) {
        (self.check)();
        let boxed = self.with_backdrop(block, boxed);
        let holder = self.holder.take();
        // A block in the margin leaves the flow where it is written. The
        // blocks of a note are the note's own.
        if block.margin && !self.in_note {
            let note = self.note(block, None);
            self.beside.push(Beside { note, after: false });
            return;
        }
        let boxed = self.unspaced(boxed);
        if let Some(float) = self.float(block, &boxed) {
            // A `wrap` float written in a paragraph stands beside it (SPEC
            // §7.7, D-1778-1).
            if let (FloatPlace::Wrap(_), Some((item, at))) = (float.place, holder) {
                self.items[item].wraps.push(Wrapped { float, at });
                return;
            }
            self.pending.push(Event::Float(self.anchored.len()));
            self.anchored.push(float);
            return;
        }
        if let Some(mark) = self.mark(block) {
            self.marks.push((self.items.len(), mark));
        }
        // A run-in element has no box: its text is in the paragraph after
        // it (SPEC §7.2).
        if block.run_in.is_some() {
            self.pending.push(Event::RunIn(boxed));
            return;
        }
        let (boxed, space) = self.space(block, boxed);
        // Hidden content brings its own spaces.
        let boxed = self.unspaced(boxed);
        let (boxed, rest) = self.overlaid(block, boxed);
        self.stack.push((boxed.clone(), block.location));
        let outer_frame = self.frame;
        if block.float {
            self.frame = Some(boxed.content());
        }
        let sized = asked_width(block, self.props, &self.text.pictures).is_some()
            || in_body(block, self.props);
        self.sized += usize::from(sized);
        let clearing = block.element.namespace.is_none()
            && matches!(
                block.element.name.as_str(),
                "heading" | "raw" | "grid" | "math"
            )
            || block.table.is_some()
            || self.containers.find(&block.style, self.props).is_some();
        let clear = !matches!(
            block
                .style
                .value(self.props, super::builtin(self.props, "wrap-clear")),
            Some(Value::None)
        );
        self.clears.push(clearing.then_some(clear));
        self.pending
            .push(Event::Open(boxed.clone(), block.location));
        let before = self.items.len();
        let inside = self.reached();
        // Its content over its space, in which a float stays where it is
        // written, and over the lines of the space where it has any.
        let floats = self.floats;
        self.floats &= !boxed.overlay;
        let outside = self.over.as_ref().map(|over| over.height);
        let around = Overlay::of(&boxed).map(|over| {
            if let (Some(top), Some(outer)) = (inside, &mut self.over) {
                outer.height = top;
            }
            self.over.replace(over)
        });
        let grid = match block.table {
            Some(TableRole::Grid { .. }) => self.grids.get(&block.location),
            _ => None,
        };
        if let Some(layout) = grid {
            self.grid(block, &boxed, layout);
        }
        if block.areas.is_some() {
            self.areas = block.areas.clone();
        }
        // An element that opens a layout container is one leaf, its
        // content a flow of its own (SPEC §3.3).
        // A block without children keeps its own leaf: a display, sized
        // content or a `min-height` box.
        let container = match (grid, space.as_ref()) {
            // On a slide whose text stands in its layout's `body` area, that
            // area opens the slide's container (D-1640-1).
            (None, None)
                if !block.children.is_empty()
                    && !block
                        .areas
                        .as_ref()
                        .is_some_and(|areas| areas.body().is_some()) =>
            {
                self.containers.find(&block.style, self.props)
            }
            _ => None,
        };
        // A block that starts the pages of a named master whose page opens
        // a layout container: its content is the container's child flow,
        // its box in the flow around it, so its pages are the master's
        // (#1120).
        let master = match (&container, grid, space.as_ref(), &boxed.break_before) {
            (None, None, None, BreakBefore::Named(name)) if !block.children.is_empty() => {
                self.body_container(Some(name))
            }
            _ => None,
        };
        let opens = container.is_some() || master.is_some();
        if let Some((index, trigger)) = container {
            self.container(block, &boxed, index, trigger);
        } else if let Some((index, trigger, style)) = master {
            let opened = Opened {
                children: &block.children,
                location: block.location,
                span: block.span,
                style,
            };
            self.container_of(opened, boxed.content(), index, trigger);
        }
        // The top-level blocks of the body, where the master of their pages
        // opens a layout container: each run of them that names no master
        // of its own its child flow (#1120).
        let mut ran = false;
        if grid.is_none() && !opens && self.at_body() {
            let current = self
                .stack
                .iter()
                .rev()
                .find_map(|(b, _)| match &b.break_before {
                    BreakBefore::Named(name) => Some(name.clone()),
                    _ => None,
                });
            if let Some(body) = self.body_container(current.as_ref()) {
                self.body_runs(block, &boxed, body);
                ran = true;
            }
        }
        // What an area holds of a block at the top of its slide is in the
        // flow of no memoised block.
        let memoises = self.areas.is_none() && self.memoises();
        let mut header = 0;
        // The last paragraph of the block's own text, in which the blocks
        // after it may be anchored: its leaf, and which it is.
        let mut own: Option<(usize, usize)> = None;
        for (n, child) in block
            .children
            .iter()
            .enumerate()
            .filter(|_| grid.is_none() && !opens && !ran)
        {
            match child {
                TextFlow::Paragraph(i) => {
                    let start = self.items.len();
                    self.paragraph(*i);
                    own = (self.items.len() > start).then_some((start, *i));
                }
                TextFlow::Block(b) if self.leaves_flow(b) => {}
                TextFlow::Block(b) => {
                    if b.float
                        && let Some((item, paragraph)) = own
                        && self.wrappable(item)
                    {
                        let objects = &self.text.paragraphs[paragraph].objects;
                        let anchor = objects.iter().find(|o| o.location == b.location);
                        self.holder = anchor.map(|o| (item, o.at));
                    }
                    let child = self.child_box(&boxed, b);
                    let child = self.shared.block(child, self.now);
                    let closes = self.closes_grid(&block.children[..n], b, &child);
                    let start = self.items.len();
                    // One that joins a paragraph built before it is not a
                    // block of its own.
                    if memoises && self.holder.is_none() {
                        self.segment(b, child);
                    } else {
                        self.block(b, child);
                    }
                    if closes {
                        self.close_grid(start, b.span);
                    }
                    if is_trailer(b, block.location, &block.children[..n]) && start > before {
                        self.keep_trailer(start, b.span);
                    }
                    if let Some((of, name, found)) = &self.part
                        && b.part.as_ref() == Some(name)
                        && b.location == *of
                        && found.get().is_none()
                        && self.items.len() > start
                    {
                        found.set(Some((start, self.items.len())));
                    }
                    // The header its template made, which carries its span.
                    if b.span == block.span
                        && b.part
                            .as_ref()
                            .is_some_and(|p| p.as_str() == crate::style::HEADER_PART)
                    {
                        header = self.items.len() - before;
                    }
                }
            }
        }
        if let Some(areas) = &block.areas {
            self.slide_areas(block, areas);
            self.areas = None;
        }
        if let Some(blanks) = space.as_ref().filter(|b| !b.leaves.is_empty()) {
            self.blanks(block, &boxed, blanks);
        }
        if boxed.overlay {
            self.strip_foot(&boxed);
        }
        self.floats = floats;
        // A display's formula comes before its ruled lines, or before what
        // is left of its space.
        if (boxed.rules.is_some() || rest.is_some())
            && space.is_none()
            && self.items.len() == before
            && let Some(object) = self.display(block, &boxed)
        {
            self.leaf(Leaf::Box(Arc::new(object)), Origin::Empty);
        }
        // A block in the margin that ends the content over a space stands
        // beside that content, not beside the empty space below it.
        if boxed.overlay && self.items.len() > before {
            self.end_beside();
        }
        if let Some(rest) = &rest {
            // Over its own lines from their top, over an outer space's from
            // where it starts among them.
            let top = match &around {
                Some(_) => Abs::zero(),
                None => inside.unwrap_or_default(),
            };
            let reached = || self.reached().map(|end| end - top);
            let content = rest.content.or_else(reached).unwrap_or_default();
            if (rest.full - content).to_pt() > 1e-6 {
                let blanks = slices(rest.full, content, rest.spacing, rest.room);
                self.blanks(block, &boxed, &blanks);
            }
        }
        if let Some(outer) = around {
            if let Some(rules) = &boxed.rules {
                self.rules_over(block, &boxed, rules, before);
            }
            let inner = std::mem::replace(&mut self.over, outer);
            if let (Some(outer), Some(inner)) = (&mut self.over, inner) {
                outer.take(&inner);
                let depth = self.stack.len();
                for item in &mut self.items[before..] {
                    if let Some(at) = &mut item.over
                        && item.stack[depth..].iter().all(|(b, _)| b.lines().is_none())
                    {
                        at.within = Some(outer.height - inner.height);
                    }
                }
                // With nothing set in it, the block has yet to open.
                if self.items.len() == before {
                    outer.height = outside.unwrap_or_default();
                }
            }
        } else if let Some(rules) = &boxed.rules {
            self.rules(block, &boxed, rules);
        }
        // What lies over a space keeps its height where the block starts a
        // page: the spaces above its content are part of it.
        if boxed.overlay
            && let Some(first) = self.items.get_mut(before)
        {
            keep_spaces(&mut first.before.parts, &boxed);
        }
        let min_height = boxed.min_height.min(self.room(None));
        if self.items.len() > before {
            self.end_beside();
        }
        if self.items.len() == before {
            let leaf = self.childless(block, &boxed, space.as_ref(), min_height);
            self.leaf(leaf, Origin::Empty);
        }
        if min_height > Abs::zero() {
            self.fills.push(Fill {
                first: before,
                end: self.items.len(),
                header,
                depth: self.stack.len() - 1,
                part: block.part.clone(),
                min: min_height,
            });
            // Over the lines of a space, what follows the block starts
            // below what it grows by.
            if let (Some(top), Some(end)) = (inside, self.reached()) {
                let short = min_height - (end - top);
                if let Some(over) = self.over.as_mut().filter(|_| short > Abs::zero()) {
                    over.lower(short);
                }
            }
        }
        // A grid whose bands end on the lines is placed among them already.
        let banded = matches!(block.table, Some(TableRole::Grid { .. }))
            && self.over.is_some()
            && boxed.grid_snap == GridSnap::Rows;
        let above = match banded {
            true => Abs::zero(),
            false => self.align(before),
        };
        if min_height > Abs::zero()
            && let Some(fill) = self.fills.last_mut()
        {
            // It is no part of what the block's content fills.
            fill.min += above;
        }
        self.stack.pop();
        self.frame = outer_frame;
        self.sized -= usize::from(sized);
        self.clears.pop();
        let boxed = self.keep_lead(block, boxed);
        self.pending.push(Event::Close(boxed));
    }

    /// `boxed`, the box of `block`, which ends now: that of the header of a
    /// render template keeps with what follows it (SPEC §5.3, D-2027-3). A
    /// term without a description (D-1219-1), and a header that nothing
    /// follows in its element, is kept with nothing where `block` is the
    /// item or element it ends.
    fn keep_lead(&mut self, block: &TextBlock, mut boxed: Arc<BlockBox>) -> Arc<BlockBox> {
        if block.template_header {
            Arc::make_mut(&mut boxed).keep_with_next = true;
            self.header = Some((block.location, self.items.len(), self.pending.len()));
            return boxed;
        }
        let at = match self.header {
            // No leaf stands after it: a float or a margin note leaves the
            // flow.
            Some((location, leaves, at))
                if location == block.location
                    && block.part.is_none()
                    && leaves == self.items.len() =>
            {
                Some(at)
            }
            _ if block.is_lone_term() => self.pending.len().checked_sub(1),
            _ => None,
        };
        if let Some(Event::Close(lead)) = at.and_then(|at| self.pending.get_mut(at))
            && lead.keep_with_next
        {
            Arc::make_mut(lead).keep_with_next = false;
        }
        boxed
    }

    /// `boxed`, the box of `block`, with the backdrop its template drew
    /// (SPEC §5.3): a field of the text block, so every key that holds the
    /// block sees it.
    ///
    /// Like [`Self::childless`], apart from [`Self::own_block`] so that the
    /// boxes it makes take no stack at each level of nested blocks.
    fn with_backdrop(&mut self, block: &TextBlock, boxed: Arc<BlockBox>) -> Arc<BlockBox> {
        match &block.backdrop {
            Some(backdrop) if boxed.backdrop.as_ref() != Some(backdrop) => {
                let drawn = Arc::new(BlockBox {
                    backdrop: Some(backdrop.clone()),
                    ..(*boxed).clone()
                });
                self.shared.block(drawn, self.now)
            }
            _ => boxed,
        }
    }

    /// The leaf of `block`, whose box is `boxed` and at least `min_height`
    /// tall, where nothing it holds made one: `space` is its space, where it
    /// is one.
    fn childless(
        &mut self,
        block: &TextBlock,
        boxed: &BlockBox,
        space: Option<&Blanks>,
        min_height: Abs,
    ) -> Leaf {
        let size = self.sizes.block.and_then(|f| f(block));
        let cell = space.and_then(|b| b.cell);
        match size {
            Some(size) => Leaf::Box(Arc::new(BlockObject {
                size,
                location: block.location,
                content: None,
                baselines: None,
                display: None,
                in_row: (None, None),
                first: None,
                rule: None,
                notes: space.map(|b| b.notes.clone()).unwrap_or_default(),
                spare: None,
            })),
            // A space draws no formula: it shares its location with the
            // display measured for it (#564).
            None => match space
                .is_none()
                .then(|| self.display(block, boxed))
                .flatten()
            {
                Some(object) => Leaf::Box(Arc::new(object)),
                // A block with nothing to set and a `min-height` is a
                // box of that height, which a page break does not
                // divide (SPEC §6.3).
                None if min_height > Abs::zero() => Leaf::Box(Arc::new(BlockObject {
                    // A hidden cell's own `min-height` is filled below.
                    size: Size::new(
                        boxed.content().1,
                        cell.map_or(min_height, |(own, _)| own.min(min_height)),
                    ),
                    location: block.location,
                    content: Some(EcoVec::new()),
                    baselines: None,
                    display: None,
                    in_row: (None, None),
                    first: cell.and_then(|(_, first)| first),
                    rule: None,
                    notes: space.map(|b| b.notes.clone()).unwrap_or_default(),
                    spare: None,
                })),
                None => Leaf::Empty,
            },
        }
    }

    /// `boxed` as it is in a block over the lines of a space: what it holds
    /// starts on the next line, whatever the spaces around it (SPEC §6.3).
    fn unspaced(&self, boxed: Arc<BlockBox>) -> Arc<BlockBox> {
        let none = Abs::zero();
        if self.over.is_none() || boxed.space_before == none && boxed.space_after == none {
            return boxed;
        }
        let unspaced = Arc::new(BlockBox {
            space_before: none,
            space_after: none,
            ..(*boxed).clone()
        });
        self.shared.block(unspaced, self.now)
    }

    /// Puts what `grid-snap-align` places above the innermost open block,
    /// which ends now and whose leaves are the items from `first` on, over
    /// the lines of a space (SPEC §6.3): above its first leaf, as on a
    /// page's grid. A block whose lines are on the grid, and one that only
    /// holds others, has nothing to place. Returns how much it placed.
    fn align(&mut self, first: usize) -> Abs {
        let none = Abs::zero();
        let Some(end) = self.reached() else {
            return none;
        };
        let (Some(over), Some((block, _))) = (&mut self.over, self.stack.last()) else {
            return none;
        };
        let depth = self.stack.len();
        let leaves = &mut self.items[first..];
        // Leaves over the block's own lines are placed among those.
        let nested = block.lines().is_some();
        let whole = nested
            || leaves.iter().all(|item| {
                item.stack.len() == depth
                    && !matches!(&item.leaf, Leaf::Paragraph(p) if p.on_grid.is_some())
                    && !matches!(&item.leaf, Leaf::Container(c) if c.over.is_some_and(|over| over.grid.is_some()))
            });
        if leaves.is_empty() || !whole || end <= none {
            return none;
        }
        let above = over.above(block, end + block.inset().bottom);
        if above <= none {
            return none;
        }
        leaves[0].before.parts.push(Part::Lead(above));
        for (i, item) in leaves.iter_mut().enumerate() {
            if let Leaf::Container(leaf) = &mut item.leaf
                && let Some(at) = leaf.over.filter(|_| !nested)
            {
                Arc::make_mut(leaf).over = Some(at.lowered(above));
            }
            let own = item.stack[depth..].iter().all(|(b, _)| b.lines().is_none());
            match &mut item.over {
                Some(at) if !nested => at.shift(above, i == 0),
                Some(Over {
                    within: Some(within),
                    ..
                }) if own => *within += above,
                _ => {}
            }
        }
        over.shift(leaves.len(), above, !nested);
        above
    }

    /// Whether `line`, whose box is `boxed`, is a line that a render
    /// template sets right below a grid of its own that ends `above`, such
    /// as a question's total (SPEC §5.3, D-1939-1): both are blocks the
    /// template of one element makes, and `line` holds one paragraph and
    /// draws no box, or keeps the space of such a line.
    fn closes_grid(&self, above: &[TextFlow], line: &TextBlock, boxed: &BlockBox) -> bool {
        let Some(TextFlow::Block(above)) = above.last() else {
            return false;
        };
        if line.part.is_none() || boxed.shows() || !ends_with_grid(above, line.span) {
            return false;
        }
        let space = (self.space_at.get(&(line.location, line.part.clone())))
            .and_then(|&index| self.text.spaces[index].measure.as_ref());
        let shown = space.unwrap_or(line);
        matches!(shown.children.as_slice(), [TextFlow::Paragraph(_)])
    }

    /// Keeps a trailer set below its element's content, from leaf `start`,
    /// with the last line of the content (SPEC §5.1, D-2054-1), as the line
    /// that closes a template is kept with the grid above it.
    fn keep_trailer(&mut self, start: usize, span: Span) {
        let Some((above, [line, ..])) = self.items.split_at_mut_checked(start) else {
            return;
        };
        if let Some(item) = above.last_mut()
            && matches!(item.leaf, Leaf::Band(_))
        {
            item.closed = true;
        }
        line.before.penalty += CLOSING;
        line.before.constraints.push(Constraint::ClosingLine(span));
    }

    /// Keeps the line that closes a template, leaf `start`, with the last
    /// line of the grid before it (SPEC §5.3, D-1939-1): a break between
    /// them costs [`CLOSING`], and the page builder breaks the grid's last
    /// band where a line of it goes with the closing line.
    fn close_grid(&mut self, start: usize, span: Span) {
        let Some((above, [line, ..])) = self.items.split_at_mut_checked(start) else {
            return;
        };
        let Some(band) = above.last_mut() else {
            return;
        };
        if matches!(band.leaf, Leaf::Band(_)) {
            band.closed = true;
            line.before.penalty += CLOSING;
            line.before.constraints.push(Constraint::ClosingLine(span));
        }
    }

    /// The bands of grid `block`, laid out as `layout` (SPEC §7.4): each
    /// cell a flow of its own, as wide as the tracks it spans; each band
    /// its rows, as tall as their tallest cells, the last row of a cell
    /// that spans rows growing until the cell fits. A break inside the
    /// header bands, or directly after them, costs [`KEEP`].
    ///
    /// Where the pages give its block other widths, each band holds itself
    /// laid out at those too ([`Band::others`], D-851-1).
    fn grid(&mut self, block: &TextBlock, boxed: &BlockBox, layout: &GridLayout) {
        // Its box in the region it is set in, whose tracks `layout` sizes.
        let boxed = &BlockBox {
            x: boxed.x + layout.dx,
            width: boxed.width + (layout.width - boxed.content().1),
            ..boxed.clone()
        };
        // Over the lines of a space, rows of whole lines whose text stands
        // on them (`grid-snap: rows`).
        let over = match (self.reached(), &self.over) {
            (Some(top), Some(over)) if boxed.grid_snap == GridSnap::Rows => {
                Some([over.cell(Some(top)), over.cell(None)])
            }
            _ => None,
        };
        // First those at other widths: a space in a cell counts as last
        // built ([`Flow::new`]).
        let others: Vec<Vec<LaidBand>> = self
            .other_boxes(boxed)
            .iter()
            .map(|other| self.grid_at(block, other, over.as_ref()))
            .collect();
        let laid = self.bands_of(block, boxed, layout, over.as_ref(), &others);
        let first = self.items.len();
        let headers = laid.iter().filter(|l| l.band.header).count();
        for (n, laid) in laid.into_iter().enumerate() {
            let LaidBand {
                band,
                mut sources,
                marks,
            } = laid;
            let others = others.iter().filter_map(|bands| bands.get(n));
            sources.extend(others.flat_map(|other| other.sources.iter().cloned()));
            let at = self.items.len();
            self.cells.push((at, sources));
            self.marks.extend(marks.into_iter().map(|m| (at, m)));
            // A block at the start of a cell that asks for a page break
            // breaks before the row (#593): a cell's own flow keeps no
            // break before its first leaf.
            let mut breaks = None;
            for request in band.cells.iter().filter_map(|c| breaks_at_start(&c.flow)) {
                // A request for an odd or even page wins over a plain one.
                breaks = Some(breaks.flatten().or(request));
            }
            // So does one that asks for a column break, in a layout
            // container's child flow (SPEC §13.2, #1185).
            let column = self.columns && band.cells.iter().any(|c| column_at_start(&c.flow));
            self.leaf(Leaf::Band(band), Origin::Empty);
            if let Some(parity) = breaks
                && self.items.len() > 1
                && let Some(item) = self.items.last_mut()
            {
                item.before.forced = true;
                item.before.parity = item.before.parity.or(parity);
            }
            if column
                && self.items.len() > 1
                && let Some(item) = self.items.last_mut()
            {
                item.before.column = true;
            }
        }
        // A break between the header bands, or directly after them, costs
        // a keep.
        for k in 1..=headers {
            if let Some(item) = self.items.get_mut(first + k) {
                item.before.penalty += KEEP;
                item.before
                    .constraints
                    .push(Constraint::HeaderRows(block.span));
            }
        }
    }

    /// The boxes of the grid whose box is `boxed`, the innermost block
    /// open, on the pages that give it other widths.
    fn other_boxes(&self, boxed: &BlockBox) -> Vec<Arc<BlockBox>> {
        let same = |a: &BlockBox, b: &BlockBox| {
            (a.content().1 - b.content().1).to_pt().abs() <= SAME_WIDTH
        };
        let mut out: Vec<Arc<BlockBox>> = Vec::new();
        for setting in &self.settings {
            if let Some(placed) = setting.placed(&self.stack)
                && !same(&placed, boxed)
                && !out.iter().any(|b| same(&placed, b))
            {
                out.push(placed);
            }
        }
        out
    }

    /// The bands of grid `block` in `boxed`, a box other than the one the
    /// lines query sized its tracks and those of the grids in its cells in.
    fn grid_at(
        &self,
        block: &TextBlock,
        boxed: &Arc<BlockBox>,
        over: Option<&[Overlay; 2]>,
    ) -> Vec<LaidBand> {
        let grids = self.measurer(&|_| None, |measurer| {
            let mut walk = SlotWalk {
                props: self.props,
                pictures: &self.text.pictures,
                displays: HashMap::new(),
                slots: Vec::new(),
                widths: Vec::new(),
                measurer: Some(measurer),
                grids: Vec::new(),
                areas: None,
                text_area: None,
                width: self.body,
                containers: self.containers,
                regions: GridRegions::Blocks,
                top: block,
            };
            let shown = self.with_measured(block);
            walk.walk(&shown, boxed, boxed.content(), false, None);
            walk.grids
        });
        let grids: HashMap<Location, GridLayout> =
            grids.into_iter().map(|g| (g.location, g)).collect();
        let Some(layout) = grids.get(&block.location) else {
            return Vec::new();
        };
        let mut builder = self.cell_builder();
        builder.grids.here = &grids;
        builder.resized = true;
        builder.unextended = self.over_space();
        builder.bands_of(block, boxed, layout, over, &[])
    }

    /// The bands of grid `block`, whose box is `boxed` and whose tracks are
    /// `layout`'s, over the lines of a space where `over` gives its first
    /// row and the others; `others` holds its bands at other widths.
    fn bands_of(
        &self,
        block: &TextBlock,
        boxed: &BlockBox,
        layout: &GridLayout,
        over: Option<&[Overlay; 2]>,
        others: &[Vec<LaidBand>],
    ) -> Vec<LaidBand> {
        let (x, width) = boxed.content();
        let mut nested: Vec<CellOrigins> = Vec::new();
        let mut fills: Vec<Option<Fill>> = Vec::new();
        let cells: Vec<(Place, Flow)> = block
            .children
            .iter()
            .zip(layout.places.iter())
            .map(|(child, place)| {
                let (cell_x, cell_width) = layout.cell_box(place, x);
                let (flow, cells, fill) = self.cell_flow(
                    child,
                    cell_x,
                    cell_width,
                    block,
                    // Every row but the first starts on a line.
                    over.map(|over| over[place.row.min(1)].clone()),
                );
                nested.push(cells);
                fills.push(fill);
                (*place, flow)
            })
            .collect();
        // The cells' origins, kept out of their bands.
        let mut cells = cells;
        let origins: Vec<CellSource> = cells
            .iter_mut()
            .zip(nested)
            .map(|((_, flow), cells)| CellSource {
                origins: std::mem::take(&mut flow.origins),
                cells,
            })
            .collect();
        // The cells' marks, set at their bands' leaves.
        let mut cell_marks: Vec<Vec<Mark>> = cells
            .iter_mut()
            .map(|(_, flow)| {
                let marks = marks_in(flow);
                flow.marks.clear();
                marks
            })
            .collect();
        if over.is_none() {
            share_baselines(&mut cells);
        }
        for ((_, flow), fill) in cells.iter_mut().zip(&fills) {
            if let Some(fill) = fill {
                flow.fill(fill);
            }
        }
        let heights: Vec<Abs> = cells.iter().map(|(_, flow)| flow_height(flow)).collect();
        let breakable = matches!(
            block
                .style
                .value(self.props, super::builtin(self.props, "row-breakable")),
            Some(Value::Bool(true))
        );
        let mut headers: EcoVec<Arc<Band>> = EcoVec::new();
        let mut out: Vec<LaidBand> = Vec::new();
        // Each band's rows and members: rows as tall as their cells, a
        // spanning cell's last row growing until the cell fits, fewest rows
        // first.
        let mut laid: Vec<(usize, usize, Vec<Abs>, Vec<usize>)> = bands(layout)
            .into_iter()
            .map(|(start, end)| {
                let rows = start..end + 1;
                let mut heights_of: Vec<Abs> = rows
                    .clone()
                    .map(|r| layout.row_mins.get(r).copied().unwrap_or_default())
                    .collect();
                let mut members: Vec<usize> = (0..cells.len())
                    .filter(|&i| rows.contains(&cells[i].0.row))
                    .collect();
                members.sort_by_key(|&i| cells[i].0.rowspan);
                for &i in &members {
                    let place = &cells[i].0;
                    let from = place.row - start;
                    let to = (place.row + place.rowspan - 1).min(end) - start;
                    let have = total(&heights_of[from..=to]);
                    if heights[i] > have {
                        heights_of[to] += heights[i] - have;
                    }
                }
                members.sort();
                (start, end, heights_of, members)
            })
            .collect();
        if let Some([start, line]) = over {
            // Each row ends on a line.
            let mut at = start;
            for height in laid.iter_mut().flat_map(|(_, _, heights, _)| heights) {
                *height = at.rows(*height);
                at = line;
            }
        }
        // The grid's rounded corners, for its cells' boxes, with a ratio of
        // its width, as where it breaks (D-1630-1).
        let broken = grid_radii(boxed, None);
        for (start, end, heights_of, members) in laid {
            let band_cells: EcoVec<BandCell> = members
                .iter()
                .map(|&i| {
                    let place = &cells[i].0;
                    let from = place.row - start;
                    let to = (place.row + place.rowspan - 1).min(end) - start;
                    let (top, bottom) = (total(&heights_of[..from]), total(&heights_of[..=to]));
                    let mut flow = cells[i].1.clone();
                    // A cell's content stands in its rows' height as its
                    // `align-content` says (SPEC §7.4, D-1634-1).
                    align_cell(&mut flow, heights[i], bottom - top);
                    BandCell {
                        flow,
                        top,
                        bottom,
                        last: to + start == end,
                        outer: grid_cell_radii(boxed, &broken, grid_corners(layout, place)),
                        corners: grid_corners(layout, place),
                    }
                })
                .collect();
            let header = start < layout.header_rows;
            let last_header = header && end + 1 >= layout.header_rows;
            let rule = if last_header {
                block
                    .style
                    .value(self.props, super::builtin(self.props, "header-rule"))
                    .and_then(|v| Stroke::from_border(v, None))
                    .map(|s| (s, x, width))
            } else {
                None
            };
            let mut band = Band {
                cells: band_cells,
                height: total(&heights_of),
                breakable,
                rows: boxed.grid_snap == GridSnap::Rows && over.is_none(),
                step: over.map(|[_, line]| line.step()),
                span: block.span,
                header,
                headers: if header {
                    EcoVec::new()
                } else {
                    headers.clone()
                },
                rule,
                dropped: EcoVec::new(),
                areas: None,
                x,
                width,
                overflow: layout.overflow,
                columns: Abs::pt(layout.columns.iter().map(|c| c.to_pt()).sum()),
                starts: out.is_empty(),
                others: (others.iter())
                    .filter_map(|bands| Some(bands.get(out.len())?.band.clone()))
                    .collect(),
                hash: 0,
            };
            for cell in &band.cells {
                dropped(&cell.flow, breakable, &mut band.dropped);
            }
            let mut hasher = Fx::default();
            band.hash(&mut hasher);
            band.hash = hasher.finish();
            let band = self.shared.band(band, self.now);
            if header {
                headers.push(band.clone());
            }
            out.push(LaidBand {
                band,
                sources: members.iter().map(|&i| origins[i].clone()).collect(),
                marks: (members.iter())
                    .flat_map(|&i| std::mem::take(&mut cell_marks[i]))
                    .collect(),
            });
        }
        out
    }

    /// The flow of a cell of a grid, whose box is `width` wide at `x` from
    /// the left of the body: a `cell`'s, or another block's standing for a
    /// cell; or a box without decoration around a paragraph. With it, where
    /// the leaves of the cells of the grids nested in it come from, and the
    /// `min-height` still to fill ([`Self::cell`]).
    fn cell_flow(
        &self,
        child: &TextFlow,
        x: Abs,
        width: Abs,
        grid: &TextBlock,
        over: Option<Overlay>,
    ) -> (Flow, CellOrigins, Option<Fill>) {
        let mut builder = self.cell_builder();
        builder.over = over;
        builder.unextended = self.over_space();
        match child {
            TextFlow::Block(b) => {
                let mut boxed = BlockBox::of(&b.style, self.props, b.span, x, width);
                if builder.over.is_some() {
                    // Its text stands on the row's last line.
                    boxed.padding.top = Abs::zero();
                    boxed.padding.bottom = Abs::zero();
                }
                let boxed = Arc::new(boxed);
                let boxed = self.shared.block(boxed, self.now);
                builder.block(b, boxed);
            }
            TextFlow::Paragraph(i) => {
                let boxed = Arc::new(plain_box(grid.span, x, width));
                builder.stack.push((boxed.clone(), Location::DETACHED));
                builder
                    .pending
                    .push(Event::Open(boxed.clone(), Location::DETACHED));
                builder.paragraph(*i);
                if builder.items.is_empty() {
                    builder.leaf(Leaf::Empty, Origin::Empty);
                }
                builder.stack.pop();
                builder.pending.push(Event::Close(boxed));
            }
        }
        builder.cell()
    }

    /// A builder of the flow of a cell of a grid, or of an area of a slide,
    /// in this one.
    fn cell_builder(&self) -> Self {
        Builder {
            sizes: self.sizes,
            displays: self.displays.clone(),
            text: self.text,
            cache: self.cache,
            shared: self.shared,
            now: self.now,
            containers: self.containers,
            check: self.check,
            layouts: self.layouts,
            slots: self.slots,
            props: self.props,
            fonts: self.fonts,
            width: self.width,
            body: self.body,
            height: self.height,
            outer: self.open_insets(),
            around: self.held_around(),
            metrics: FaceMetrics::new(self.fonts),
            stack: EcoVec::new(),
            pending: Vec::new(),
            header: None,
            prev: None,
            row_above: None,
            items: Vec::new(),
            origins: Vec::new(),
            in_note: self.in_note,
            in_cell: true,
            edged: true,
            fills: Vec::new(),
            grids: self.grids,
            cells: Vec::new(),
            spaces: self.spaces,
            heights: self.heights,
            space_at: self.space_at,
            marks: Vec::new(),
            floats: false,
            // A cell of a grid in a layout container's child flow keeps its
            // column breaks, which its band passes to its row (#1185).
            columns: self.columns,
            masters: &[],
            anchored: EcoVec::new(),
            beside: EcoVec::new(),
            holder: None,
            clears: Vec::new(),
            over: None,
            regions_over: None,
            sized: usize::from(self.resized),
            unextended: false,
            beyond: Abs::zero(),
            narrower: Abs::zero(),
            spanning: None,
            settings: EcoVec::new(),
            notes: self.notes.clone(),
            resized: self.resized,
            frame: None,
            areas: None,
            part: None,
        }
    }

    /// The flow a cell's builder ([`Self::cell_builder`]) built, with where
    /// the leaves of the cells of the grids nested in it come from, and the
    /// `min-height` of its own box, for the caller to fill ([`Flow::fill`]).
    fn cell(mut self) -> (Flow, CellOrigins, Option<Fill>) {
        let on_rows = self.over.is_some();
        let end = self.boundary(None);
        // Over the lines of a space, the band draws them, behind its cells;
        // a ruled space inside a cell draws its own.
        if self.over.is_some() {
            for item in &mut self.items {
                if !item
                    .stack
                    .iter()
                    .any(|(b, _)| b.overlay && b.lines().is_some())
                {
                    item.over = None;
                }
            }
        }
        let mut flow = Flow {
            items: self.items,
            end,
            origins: self.origins,
            cells: Vec::new(),
            spaces: EcoVec::new(),
            rooms: EcoVec::new(),
            marks: self.marks,
            floats: EcoVec::new(),
            beside: EcoVec::new(),
        };
        if on_rows {
            // A border below it lies on the last line of its row.
            let solid = |part: &&mut Part| matches!(part, Part::Solid(_));
            if let Some(foot) = flow.end.parts.make_mut().iter_mut().rfind(solid) {
                *foot = Part::Solid(Abs::zero());
            }
        }
        // Its own `min-height`, the last, waits for the text to move down to
        // its row's baseline.
        let own = self.fills.pop_if(|fill| fill.depth == 0);
        for fill in &self.fills {
            flow.fill(fill);
        }
        (flow, self.cells, own)
    }

    /// Whether `block` leaves the flow for an area of its slide (SPEC §11.3,
    /// D-1640-1).
    fn in_area(&self, block: &TextBlock) -> bool {
        self.areas
            .as_ref()
            .is_some_and(|areas| area_of(areas, block).is_some())
    }

    /// Whether `block` leaves nothing in the flow of its slide: it stands in
    /// an area, or holds only blocks that do, as a slide's section may.
    fn leaves_flow(&self, block: &TextBlock) -> bool {
        self.in_area(block)
            || self
                .areas
                .as_ref()
                .is_some_and(|areas| emptied(areas, block))
    }

    /// Adds the areas of a slide (SPEC §11.3, D-1640-1) to the flow of its
    /// element `block`: one leaf that takes no room, with a flow for each
    /// area, of the blocks of the slide that stand in it in the order of the
    /// source.
    fn slide_areas(&mut self, block: &TextBlock, areas: &Arc<SlideAreas>) {
        fn collect<'b>(
            block: &'b TextBlock,
            areas: &SlideAreas,
            props: &Properties,
            out: &mut [Vec<&'b TextBlock>],
        ) {
            for child in &block.children {
                let TextFlow::Block(b) = child else { continue };
                // One whose content is all in areas is there for its box
                // alone, where it draws one.
                let gone = || emptied(areas, b) && draws_no_box(&b.style, props, b.span);
                if let Some((index, _)) = area_of(areas, b).filter(|_| !gone()) {
                    out[index].push(b);
                }
                collect(b, areas, props, out);
            }
        }
        let mut held = vec![Vec::new(); areas.areas.len()];
        collect(block, areas, self.props, &mut held);
        let mut cells = EcoVec::new();
        let mut origins = Vec::new();
        let mut marks = Vec::new();
        let mut dropped_breaks = EcoVec::new();
        for (index, (area, blocks)) in areas.areas.iter().zip(&held).enumerate() {
            let mut builder = self.cell_builder();
            builder.areas = Some(areas.clone());
            builder.edged = false;
            let boxed = Arc::new(area_box(block.span, area));
            builder.stack.push((boxed.clone(), Location::DETACHED));
            builder
                .pending
                .push(Event::Open(boxed.clone(), Location::DETACHED));
            let container = (areas.body() == Some(index))
                .then(|| self.containers.find(&block.style, self.props))
                .flatten();
            if let Some((container, trigger)) = container {
                let children: Vec<TextFlow> =
                    blocks.iter().map(|&b| TextFlow::Block(b.clone())).collect();
                let opened = Opened {
                    children: &children,
                    location: block.location,
                    span: block.span,
                    style: block.style.clone(),
                };
                // The container sets the area's blocks, not its flow.
                builder.areas = None;
                builder.container_of(opened, boxed.content(), container, trigger);
            } else {
                for b in blocks {
                    let child = builder.child_box(&boxed, b);
                    let child = builder.shared.block(child, builder.now);
                    builder.block(b, child);
                }
            }
            if builder.items.is_empty() {
                builder.leaf(Leaf::Empty, Origin::Empty);
            }
            builder.stack.pop();
            builder.pending.push(Event::Close(boxed));
            let (mut flow, nested, fill) = builder.cell();
            if let Some(fill) = &fill {
                flow.fill(fill);
            }
            origins.push(CellSource {
                origins: std::mem::take(&mut flow.origins),
                cells: nested,
            });
            marks.extend(marks_in(&flow));
            flow.marks.clear();
            dropped(&flow, false, &mut dropped_breaks);
            let top = area.rect.origin.y;
            cells.push(BandCell {
                flow,
                top,
                bottom: top + area.rect.size.height,
                last: false,
                outer: Default::default(),
                corners: Default::default(),
            });
        }
        let mut band = Band {
            cells,
            height: Abs::zero(),
            breakable: false,
            rows: false,
            step: None,
            span: block.span,
            header: false,
            headers: EcoVec::new(),
            rule: None,
            dropped: dropped_breaks,
            areas: Some((block.location, areas.clone())),
            x: Abs::zero(),
            width: self.width,
            overflow: Abs::zero(),
            columns: self.width,
            starts: true,
            others: EcoVec::new(),
            hash: 0,
        };
        let mut hasher = Fx::default();
        band.hash(&mut hasher);
        band.hash = hasher.finish();
        let at = self.items.len();
        self.cells.push((at, origins.into_iter().collect()));
        self.marks.extend(marks.into_iter().map(|m| (at, m)));
        let band = self.shared.band(band, self.now);
        self.leaf(Leaf::Band(band), Origin::Empty);
    }

    /// Adds to `out` the blocks of `children` that container `index` sees,
    /// by their instances, with their styles: each, or, for one that draws
    /// no box of its own, sets none of the container's component's
    /// properties and holds blocks, those it holds (#1197).
    fn seen_blocks(
        &self,
        index: usize,
        children: &[TextFlow],
        parent: &ComputedStyle,
        out: &mut HashMap<Location, ComputedStyle>,
    ) {
        for child in children {
            let TextFlow::Block(b) = child else { continue };
            // A float that leaves the flow adds no leaf to it.
            if (b.float && self.floats) || b.margin {
                continue;
            }
            let plain = seen_through(self.containers, self.props, index, b, parent);
            if plain {
                self.seen_blocks(index, &b.children, &b.style, out);
            } else {
                out.insert(b.location, b.style.clone());
            }
        }
    }

    /// The leaf of `block`, whose box is `boxed`, that container `index`
    /// lays out (SPEC §3.3): the block's content as a flow of its own,
    /// built as a cell's is, its outermost box the block's content box.
    fn container(&mut self, block: &TextBlock, boxed: &BlockBox, index: usize, trigger: Value) {
        let opened = Opened {
            children: &block.children,
            location: block.location,
            span: block.span,
            style: block.style.clone(),
        };
        self.container_of(opened, boxed.content(), index, trigger);
    }

    /// The leaf that container `index` lays out of `opened`, its children
    /// in a content box `x` from the left of the body and `width` wide.
    fn container_of(
        &mut self,
        opened: Opened<'_>,
        (x, width): (Abs, Abs),
        index: usize,
        trigger: Value,
    ) {
        let block = &opened;
        let mut builder = Builder {
            sizes: self.sizes,
            displays: self.displays.clone(),
            text: self.text,
            cache: self.cache,
            shared: self.shared,
            now: self.now,
            containers: self.containers,
            check: self.check,
            layouts: self.layouts,
            slots: self.slots,
            props: self.props,
            fonts: self.fonts,
            width: self.width,
            body: self.body,
            height: self.height,
            outer: self.open_insets(),
            around: self.held_around(),
            metrics: FaceMetrics::new(self.fonts),
            stack: EcoVec::new(),
            pending: Vec::new(),
            header: None,
            prev: None,
            row_above: None,
            items: Vec::new(),
            origins: Vec::new(),
            in_note: self.in_note,
            in_cell: self.in_cell,
            edged: false,
            fills: Vec::new(),
            grids: self.grids,
            cells: Vec::new(),
            spaces: self.spaces,
            heights: self.heights,
            space_at: self.space_at,
            marks: Vec::new(),
            floats: self.floats,
            columns: true,
            masters: &[],
            anchored: EcoVec::new(),
            beside: EcoVec::new(),
            holder: None,
            clears: Vec::new(),
            over: None,
            // One that keeps its own spacing, or snaps as a block, has no
            // grid to put its lines on.
            regions_over: (self.over.as_ref())
                .or(self.regions_over.as_ref())
                .filter(|_| {
                    let snap = self.stack.last().map(|(b, _)| b.grid_snap);
                    !matches!(snap, Some(GridSnap::Block | GridSnap::None))
                })
                .cloned(),
            sized: self.sized,
            unextended: self.over_space(),
            beyond: Abs::zero(),
            narrower: Abs::zero(),
            spanning: None,
            settings: EcoVec::new(),
            notes: self.notes.clone(),
            resized: self.resized,
            frame: None,
            areas: self.areas.clone(),
            part: None,
        };
        // Inside the columns of an outer set, the region is as much
        // narrower as they are. A set that `extend` widens on a page is
        // counted at the columns of its unwidened box.
        let outer = self.narrower.min(width);
        let narrower = self
            .containers
            .flow_width(index, &trigger, block.location, &block.style, width - outer)
            .map_or(Abs::zero(), |w| width - outer - w);
        builder.narrower = outer + narrower;
        builder.spanning = Some((index, narrower));
        // The regions of a container in a block that takes in the margin
        // column are as much wider as the block is, and any container may
        // set its flow across its regions, as a column set does a short one
        // (`column-min-lines`, SPEC §13.2).
        let own = Setting::wider(-self.narrower);
        for setting in std::iter::once(&own).chain(&self.settings) {
            let Some(region) = setting.placed(&self.stack).map(|b| b.content().1) else {
                continue;
            };
            let (style, at) = (&block.style, block.location);
            let column = (self.containers)
                .flow_width(index, &trigger, at, style, region)
                .unwrap_or(region);
            for widen in [column - width, region - width] {
                let inside = Setting {
                    widen,
                    across: region - width,
                    ..own
                };
                if !builder.settings.contains(&inside) {
                    builder.settings.push(inside);
                }
                // It may set the notes anchored there in its regions.
                let foot = Setting::wider(widen);
                if !builder.notes.foot.contains(&foot) {
                    builder.notes.foot.push(foot);
                }
            }
        }
        let content = self
            .shared
            .block(Arc::new(plain_box(block.span, x, width)), self.now);
        builder.stack.push((content.clone(), Location::DETACHED));
        builder
            .pending
            .push(Event::Open(content.clone(), Location::DETACHED));
        for (n, child) in block.children.iter().enumerate() {
            match child {
                TextFlow::Paragraph(i) => builder.paragraph(*i),
                TextFlow::Block(b) if self.leaves_flow(b) => {}
                TextFlow::Block(b) => {
                    let child = builder.child_box(&content, b);
                    let child = self.shared.block(child, self.now);
                    let closes = builder.closes_grid(&block.children[..n], b, &child);
                    let start = builder.items.len();
                    builder.block(b, child);
                    if closes {
                        builder.close_grid(start, b.span);
                    }
                    if is_trailer(b, block.location, &block.children[..n]) && start > 0 {
                        builder.keep_trailer(start, b.span);
                    }
                }
            }
        }
        // The blocks a container sees (D-1126-1, #1197): the content's,
        // looking through those that draw no box of their own and hold
        // blocks, such as sections; each by the leaf it starts at.
        let mut seen = HashMap::new();
        self.seen_blocks(index, block.children, &block.style, &mut seen);
        let mut blocks: Vec<(usize, Option<Location>, Option<ComputedStyle>)> = Vec::new();
        let mut last: Option<Option<Location>> = None;
        for (i, item) in builder.items.iter().enumerate() {
            let key = item
                .stack
                .iter()
                .skip(1)
                .find(|(_, l)| seen.contains_key(l))
                .map(|(_, l)| *l);
            // A paragraph in no block the container sees is a block of its
            // own.
            if key.is_none() || last != Some(key) {
                blocks.push((i, key, key.and_then(|l| seen.get(&l).cloned())));
            }
            last = Some(key);
        }
        if builder.items.is_empty() {
            builder.leaf(Leaf::Empty, Origin::Empty);
        }
        builder.end_beside();
        builder.stack.pop();
        builder.pending.push(Event::Close(content));
        let end = builder.boundary(None);
        // Its origins are kept out of the leaf, as a band's cells' are, so
        // that the leaf is equal wherever an edit moved it (SPEC §2.3): the
        // flow's cell origins hold them at the leaf, as the only source,
        // for the pages' line lists (`Page::lines`).
        let origins = std::mem::take(&mut builder.origins);
        let cells = std::mem::take(&mut builder.cells);
        let mut flow = Flow {
            items: builder.items,
            end,
            origins: Vec::new(),
            cells: Vec::new(),
            spaces: EcoVec::new(),
            rooms: EcoVec::new(),
            marks: Vec::new(),
            floats: std::mem::take(&mut builder.anchored),
            beside: std::mem::take(&mut builder.beside),
        };
        // The child flow's marks stay in it: a page sets those of the child
        // leaves it sets (SPEC §7.8, #1120).
        flow.marks = std::mem::take(&mut builder.marks);
        for fill in &builder.fills {
            flow.fill(fill);
        }
        let mut lead = take_leading(&mut flow);
        if self.over.is_some() {
            // It starts on the next line of the space it lies over.
            lead.retain(|part| !matches!(part, Part::Space(_) | Part::Lead(_)));
        }
        // Over a space, its foot stays in it (SPEC §6.3).
        let trail = match self.over {
            Some(_) => Vec::new(),
            None => take_trailing(&mut flow),
        };
        let height = region_height(&flow);
        let mut leaf = ContainerLeaf::new(
            index,
            trigger,
            block.location,
            block.span,
            block.style.clone(),
            blocks,
            flow,
            (x, width, self.width),
            height,
        );
        // Text over a space is broken, and its lines counted, at the width
        // `flow_width` gave (#1679).
        let counted = leaf.flow.items.iter().any(|item| {
            let nested = matches!(&item.leaf, Leaf::Container(inner) if inner.keeps_width);
            nested || item.stack.iter().any(|(b, _)| b.overlay)
        });
        leaf.keeps_width = self.over_space() || counted;
        leaf.in_note = self.in_note;
        leaf.measured = self.containers.measures_only();
        // The spaces and leading before the child flow's first leaf stand
        // before the leaf, inside the element's padding and border, where
        // they collapse with the spaces there as they would without the
        // container, and drop at a page's top; the child flow starts
        // without them, so its first column starts level with the others
        // (#876).
        if !lead.is_empty() {
            self.pending.push(Event::Parts(lead));
        }
        // Over the lines of a space, those of its regions stand on them.
        if let (Some(top), Some(over)) = (self.reached(), &self.over) {
            let snap = self
                .stack
                .last()
                .map_or(GridSnap::Auto, |(b, _)| b.grid_snap);
            let text = leaf.flow.items.iter().find_map(|item| match &item.leaf {
                Leaf::Paragraph(info) => Some(info.clone()),
                _ => None,
            });
            let (metrics, size) = match &text {
                Some(info) => (&info.metrics[..], info.style.font_size),
                None => (&[][..], length(&block.style, self.props, "font-size")),
            };
            let on = over.set(snap, top, metrics, size);
            if on.grid.is_some() {
                leaf.height = on.whole(leaf.height);
            }
            leaf.over = Some(on);
            let caches = Caches {
                cache: self.cache,
                shared: self.shared,
                now: self.now,
                containers: self.containers,
            };
            // Its notes go to the foot of the page, but in a cell or a note.
            let notes = !self.in_cell && !self.in_note;
            let alone = super::page::alone_height(&leaf, caches, notes);
            leaf.alone = Some(alone);
            leaf.over = Some(on.ending(alone));
        }

        let at = self.items.len();
        self.cells.push((at, vec![CellSource { origins, cells }]));
        self.leaf(Leaf::Container(Arc::new(leaf)), Origin::Empty);
        // Those after its last leaf stand after the container's, where they
        // collapse with the spaces there (#1166).
        if !trail.is_empty() {
            self.pending.push(Event::Parts(trail));
        }
    }

    /// The content of the block of a display, as wide as the block's
    /// content box.
    fn display(&mut self, block: &TextBlock, boxed: &BlockBox) -> Option<BlockObject> {
        if block.part.is_some() {
            return None;
        }
        let index = *self.displays.get(&block.location)?;
        let display = self.sizes.maths.display(index)?;
        let size = length(&block.style, self.props, "font-size");
        let width = boxed.content().1;
        let lead = self.lead(index);
        let content = display_content(display, width, size, lead.as_deref());
        let (above, below) =
            in_row_with(&mut self.metrics, &block.style, self.props, content.reach());
        Some(BlockObject {
            size: content.size,
            location: block.location,
            content: Some(content.items),
            baselines: Some(content.baselines),
            display: Some(DisplayAt {
                display: display.clone(),
                size,
                width,
                lead,
            }),
            in_row: (Some(above), Some(below)),
            first: None,
            rule: None,
            notes: EcoVec::new(),
            spare: None,
        })
    }

    /// The markers set beside display `index` (SPEC §4.5, D-326-1): the
    /// first line of their paragraph, from the start of its baseline.
    fn lead(&mut self, index: usize) -> Option<Arc<Lead>> {
        let paragraph = self.text.maths.get(index)?.lead?;
        let info = self.paragraph_info(paragraph)?;
        let line = info.layout.lines.first()?.clone();
        // Drawn from the start of its first line, with its indent, as a
        // text item's marker is, wherever its slot is and however it is
        // aligned. Its width is the line's, with the indent.
        let mut at = (*info).clone();
        at.slot.offset = -line.x;
        let mut items = Vec::new();
        set_line(&at, 0, Abs::zero(), &mut items);
        Some(Arc::new(Lead {
            width: line.width,
            ascent: line.ascent,
            descent: line.descent,
            items: items.into_iter().collect(),
            rtl: info.shaped.level % 2 == 1,
        }))
    }

    /// The box of a block whose content `hidden` or `space` left out
    /// (SPEC §6.3), which holds nothing, or `boxed` for any other block;
    /// and for a space, the blank leaves it holds (a hidden block's, or
    /// the slices of breakable answer space), or `None` for any other
    /// block. The content is measured in a discarded layout at the block's
    /// width.
    ///
    /// A hidden block draws nothing: no padding, border, background or
    /// ruled lines. Its spaces are those that would collapse through the
    /// content's edges, and it holds a blank leaf for each line and leaf of
    /// the content, as tall and as far apart, where a page break costs
    /// what it would there, so that it breaks where the content would. A
    /// hidden cell, which its band sets whole, is a box as tall as the
    /// content. Answer space keeps its box and its ruled lines; without
    /// them, its content box is `space-height` tall, or, for `auto`, as
    /// tall as the content's times `space-allowance`, both times
    /// `space-scale`, and at least its `min-height`.
    fn space(
        &mut self,
        block: &TextBlock,
        boxed: Arc<BlockBox>,
    ) -> (Arc<BlockBox>, Option<Blanks>) {
        let Some(&index) = self.space_at.get(&(block.location, block.part.clone())) else {
            return (boxed, None);
        };
        let space = &self.text.spaces[index];
        // The content measured is the space's block as it would be shown.
        if space
            .measure
            .as_ref()
            .is_some_and(|m| std::ptr::eq(m, block))
        {
            return (boxed, None);
        }
        let mut sized = (*boxed).clone();
        let mut blanks = Blanks::default();
        let height = match space.kind {
            SpaceKind::Hidden => {
                sized.padding = Sides::default();
                sized.border = Sides::default();
                sized.background = None;
                sized.rules = None;
                sized.min_height = Abs::zero();
                if let Some(measure) = &space.measure {
                    let flow = self.measure(measure, &boxed, Bare::Keeps);
                    // The page break the content's first block asks for is
                    // made before the space, as at the boundary where the
                    // content and its first block start (#849), and a cell
                    // asks its row for it (#593).
                    let first_break = breaks_at_start(&flow);
                    // So is the column break it asks for (SPEC §13.2).
                    if sized.break_before == BreakBefore::Auto
                        && first_break.is_none()
                        && column_at_start(&flow)
                    {
                        sized.break_before = BreakBefore::Column;
                    }
                    if !matches!(sized.break_before, BreakBefore::Named(_))
                        && let Some(parity) = first_break
                    {
                        let own = asks(&sized.break_before, None);
                        sized.break_before = match asks_after(own, parity) {
                            Some(true) => BreakBefore::OddPage,
                            Some(false) => BreakBefore::EvenPage,
                            None => BreakBefore::Page,
                        };
                    }
                    if matches!(measure.table, Some(TableRole::Cell(_))) {
                        // As its band sets it: the spaces at its ends
                        // dropped.
                        sized.min_height = flow_height(&flow);
                        let own = match boxed.min_height > Abs::zero() {
                            true => flow_height(&self.measure(measure, &boxed, Bare::MinHeight)),
                            false => sized.min_height,
                        };
                        blanks.cell = Some((own, row_baseline(&flow)));
                        for item in &flow.items {
                            blank_notes(&item.leaf, &mut blanks.notes);
                        }
                    } else {
                        let (before, _, after) = extent(&flow);
                        sized.space_before = before;
                        sized.space_after = after;
                        blanks = blanks_of(&flow, block.location);
                        if matches!(sized.break_before, BreakBefore::Named(_)) {
                            blanks.first_break = first_break;
                        }
                    }
                }
                // A hidden cell is set whole, as tall as the shown cell.
                sized.min_height.min(self.height) + blanks.height()
            }
            // A rendering the overflow check of a live region measures
            // (SPEC §10.6): its height recorded, and no space taken.
            SpaceKind::Measure => {
                sized.padding = Sides::default();
                sized.border = Sides::default();
                sized.background = None;
                sized.rules = None;
                sized.min_height = Abs::zero();
                sized.space_before = Abs::zero();
                sized.space_after = Abs::zero();
                sized.break_before = BreakBefore::Auto;
                let height = space.measure.as_ref().map_or(Abs::zero(), |m| {
                    let (_, height, _) = extent(&self.measure(m, &boxed, Bare::MinHeight));
                    height
                });
                self.spaces.borrow_mut().push(SpaceHeight {
                    location: block.location,
                    part: block.part.clone(),
                    kind: space.kind,
                    height,
                    over: EcoVec::new(),
                    in_row: (None, None),
                    first: None,
                });
                return (self.shared.block(Arc::new(sized), self.now), Some(blanks));
            }
            SpaceKind::Sized if sized.rules.is_some() => {
                let breakable = matches!(
                    block
                        .style
                        .value(self.props, super::builtin(self.props, "space-breakable")),
                    Some(Value::Bool(true))
                );
                let rules = sized.rules.as_mut().expect("checked");
                rules.breakable |= breakable;
                let room = self.room(Some(&sized));
                let rules = sized.rules.as_ref().expect("checked");
                (rules.spacing * rules.count as f64).max(sized.min_height.min(room))
            }
            SpaceKind::Sized => {
                let value = |name: &str| {
                    block
                        .style
                        .value(self.props, super::builtin(self.props, name))
                };
                let height = self.space_height(block, &sized, space.measure.as_ref());
                let full = sized.min_height.max(height);
                if matches!(value("space-breakable"), Some(Value::Bool(true))) && full > Abs::zero()
                {
                    // Slices a page break may fall between, as between
                    // ruled lines with `rule-breakable: true`.
                    let spacing =
                        length(&block.style, self.props, "rule-spacing").max(Abs::pt(1.0));
                    blanks = slices(full, Abs::zero(), spacing, self.room(Some(&sized)));
                    sized.min_height = Abs::zero();
                    blanks.height()
                } else {
                    sized.min_height = full;
                    full.min(self.room(Some(&sized)))
                }
            }
        };
        // Of the content's leaves, only the first and the last say so.
        let in_row = (
            blanks.leaves.first().and_then(|b| b.in_row.0),
            blanks.leaves.last().and_then(|b| b.in_row.1),
        );
        let first = match (&blanks.cell, blanks.leaves.first()) {
            (Some((_, first)), _) => *first,
            (None, blank) => blank.and_then(|b| b.first).map(|y| blanks.head_gap + y),
        };
        self.spaces.borrow_mut().push(SpaceHeight {
            location: block.location,
            part: block.part.clone(),
            kind: space.kind,
            height,
            over: EcoVec::new(),
            in_row,
            first,
        });
        (self.shared.block(Arc::new(sized), self.now), Some(blanks))
    }

    /// The height the content box of a sized block may take (SPEC §6.3):
    /// the body's height, less the padding and borders of the blocks open
    /// around it and of `own`, the block itself where it is not yet open,
    /// so that the block's foot fits on a page with theirs.
    fn room(&self, own: Option<&BlockBox>) -> Abs {
        let inset = own.map_or(Abs::zero(), |b| b.inset().top + b.inset().bottom);
        (self.height - self.open_insets() - inset - self.held(own)).max(Abs::zero())
    }

    /// The spaces that the padding and borders of the blocks open here hold,
    /// with those of `own`, a block not yet open ([`held_spaces`]).
    fn held(&self, own: Option<&BlockBox>) -> Abs {
        let around = self.around.iter().map(|b| &**b);
        // The edges of a cell drop those inside it (SPEC §7.4).
        if self.edged {
            return held_spaces(around);
        }
        let open = self.stack.iter().map(|(b, _)| &**b).chain(own);
        held_spaces(around.chain(open))
    }

    /// The blocks open here whose spaces [`Self::held`] counts, for a builder
    /// of what stands inside them.
    fn held_around(&self) -> EcoVec<Arc<BlockBox>> {
        let mut around = self.around.clone();
        if !self.edged {
            around.extend(self.stack.iter().map(|(b, _)| b.clone()));
        }
        around
    }

    /// The padding and borders, top and bottom, of the blocks open here,
    /// with those around the builder's root.
    fn open_insets(&self) -> Abs {
        self.stack
            .iter()
            .map(|(b, _)| b.inset())
            .fold(self.outer, |sum, i| sum + i.top + i.bottom)
    }

    /// The content box that `align-box: body` stands for (SPEC §7.2,
    /// D-1646-1): the body's, or in a cell, a note, a float or a
    /// container's region that one's.
    fn frame(&self) -> Option<(Abs, Abs)> {
        self.frame.or_else(|| Some(self.stack.first()?.0.content()))
    }

    /// The box of `child`, a block inside the block whose box is `parent`,
    /// as [`child_box`] makes it. A layout container lays its child flow
    /// out in regions of widths the flow does not know, from blocks as
    /// wide as the flow (SPEC §3.3), and a block that `extend` widens into
    /// a margin column on the pages that have one widens the blocks inside
    /// it (§7.1): a block that `width` sizes keeps how it was sized
    /// ([`BlockBox::fit`]), so that the page places it again in the width
    /// there is, and breaks its paragraphs there (#1649).
    ///
    /// Inside content laid over its space (`display: overlay`, SPEC §6.3),
    /// `extend` widens no block: the space's lines do not reach into the
    /// margin column, and the content's lines are those the paper counts
    /// (#1679).
    fn child_box(&self, parent: &BlockBox, child: &TextBlock) -> Arc<BlockBox> {
        let body = self.frame().unwrap_or_else(|| parent.content());
        let within = in_body(child, self.props);
        let at = if within { body } else { parent.content() };
        let own = BlockBox::within(at, &child.style, self.props, child.span);
        let extended = own.extend != Extend::None;
        if extended && !self.over_space() {
            return placed_in(own, within, child);
        }
        let pictures = &self.text.pictures;
        let boxed = child_box(
            parent.content(),
            body,
            child,
            self.props,
            pictures,
            |b, w| self.max_content(b, w),
        );
        match extended {
            true => Arc::new(BlockBox {
                extend: Extend::None,
                ..(*boxed).clone()
            }),
            false => boxed,
        }
    }

    /// Whether what the builder sets now lies inside content over its
    /// space (`display: overlay`, SPEC §6.3).
    fn over_space(&self) -> bool {
        self.unextended || self.stack.iter().any(|(b, _)| b.overlay)
    }

    /// The max-content width of `block`, with its padding and borders, in
    /// a width `available` wide, which `fit-content` sizes it by (SPEC
    /// §7.2, D-1632-1): measured as the lines query measures it, so that
    /// its box is the one its paragraphs were broken in
    /// ([`slots_with`]), the content that hidden content and space leave
    /// out measured as the variant that shows it does (SPEC §6.3).
    fn max_content(&self, block: &TextBlock, available: Abs) -> Abs {
        let block = &*self.with_measured(block);
        // A drawing takes its part of the lines that fill the width there
        // is, as it does once the block is made as wide as its content
        // ([`InlineObject::beyond`]).
        let mut filled = HashMap::new();
        if self.sizes.maths.fitted().next().is_some() {
            self.filled(block, (Abs::zero(), available), &mut filled);
        }
        self.measurer(&|i| filled.get(&i).copied(), |measurer| {
            measurer.block_measures(block, available).max
        })
    }

    /// `block` with the content that its hidden content and spaces leave
    /// out, by which tables and `fit-content` are sized (SPEC §6.3).
    fn with_measured<'b>(&self, block: &'b TextBlock) -> Cow<'b, TextBlock> {
        let spaces: HashMap<(Location, Option<Name>), &TextBlock> = self
            .text
            .spaces
            .iter()
            .filter_map(|s| Some(((s.location, s.part.clone()), s.measure.as_ref()?)))
            .collect();
        match spaces.is_empty() {
            true => Cow::Borrowed(block),
            false => Cow::Owned(super::with_measured(block, &spaces)),
        }
    }

    /// What `f` measures with a measurer as the lines query's, the drawings
    /// that take a part of their line sized in the lines whose width `line`
    /// gives by paragraph.
    fn measurer<T>(
        &self,
        line: &dyn Fn(usize) -> Option<Abs>,
        f: impl FnOnce(&mut Measurer<'_>) -> T,
    ) -> T {
        let text = self.text;
        let maths = self.sizes.maths;
        let metrics = RefCell::new(FaceMetrics::new(self.fonts));
        let paragraph = |i: usize| {
            let paragraph = &text.paragraphs[i];
            let mut input = input_with(paragraph, self.props, &mut metrics.borrow_mut());
            input.objects = maths.metrics(&paragraph.objects);
            if let Some(line) = line(i) {
                let sizes = input.objects.make_mut().iter_mut();
                for (size, object) in sizes.zip(&paragraph.objects) {
                    if object.drawing.is_some()
                        && let Some(fit) = maths.fit(object)
                    {
                        *size = fit.at(line, Abs::zero(), self.cache).metrics;
                    }
                }
            }
            super::paragraph_measures(paragraph, &input, self.cache)
        };
        let display = |location: Location| {
            let i = *self.displays.get(&location)?;
            Some(maths.display(i)?.math.width)
        };
        f(&mut Measurer {
            props: self.props,
            paragraph: &paragraph,
            display: &display,
            grids: HashMap::new(),
            memo: Some((self.cache, &text.paragraphs[..], maths)),
            containers: self.containers,
            measured: HashMap::new(),
            framed: super::paragraph::Measures::default(),
            pictures: &text.pictures,
        })
    }

    /// How much wider than its content that of the innermost open block
    /// would be, were the blocks as wide as their content to fill the width
    /// there is ([`BlockBox::beyond`]).
    fn beyond(&self) -> Abs {
        let blocks = self.stack.iter();
        blocks.fold(self.beyond, |around, (b, _)| b.beyond(around))
    }

    /// The width of the lines of each paragraph in `block`, outside tables,
    /// where it fills the width there is, `at` (from the left, and how
    /// wide), and so do the blocks in it as wide as their content.
    fn filled(&self, block: &TextBlock, at: (Abs, Abs), out: &mut HashMap<usize, Abs>) {
        if block.table.is_some() {
            return;
        }
        let content = BlockBox::within(at, &block.style, self.props, block.span).content();
        for child in &block.children {
            match child {
                TextFlow::Paragraph(i) => {
                    out.insert(*i, content.1);
                }
                TextFlow::Block(child) => {
                    let pictures = &self.text.pictures;
                    let boxed = child_box(
                        content,
                        self.frame().unwrap_or(content),
                        child,
                        self.props,
                        pictures,
                        |_, w| w,
                    );
                    self.filled(child, (boxed.x, boxed.width), out);
                }
            }
        }
    }

    /// The flow of `block` as a block as wide as `boxed`, its box, built on
    /// its own to be measured and discarded (SPEC §6.3), with what `bare` leaves out of
    /// the box of `block` itself.
    fn measure(&self, block: &TextBlock, boxed: &BlockBox, bare: Bare) -> Flow {
        let width = boxed.width;
        // Its box is open where its content is measured from inside it.
        let open = (self.stack.last())
            .is_some_and(|(b, location)| *location == block.location && b.width == width);
        let beyond = match open {
            true => self.beyond(),
            false => boxed.beyond(self.beyond()),
        };
        let mut around = self.held_around();
        if open && !self.edged {
            // It is the root of the builder.
            around.pop();
        }
        let discarded = RefCell::new(Vec::new());
        let unextended = self.over_space();
        let mut builder = Builder {
            sizes: self.sizes,
            displays: self.displays.clone(),
            text: self.text,
            cache: self.cache,
            shared: self.shared,
            now: self.now,
            containers: self.containers,
            check: self.check,
            layouts: self.layouts,
            slots: self.slots,
            props: self.props,
            fonts: self.fonts,
            width,
            body: self.body,
            height: self.height,
            outer: self.open_insets(),
            around,
            metrics: FaceMetrics::new(self.fonts),
            stack: EcoVec::new(),
            pending: Vec::new(),
            header: None,
            prev: None,
            row_above: None,
            items: Vec::new(),
            origins: Vec::new(),
            in_note: self.in_note,
            in_cell: self.in_cell,
            edged: self.edged,
            fills: Vec::new(),
            grids: self.grids,
            cells: Vec::new(),
            spaces: &discarded,
            heights: self.heights,
            space_at: self.space_at,
            marks: Vec::new(),
            floats: false,
            columns: self.columns,
            masters: &[],
            anchored: EcoVec::new(),
            beside: EcoVec::new(),
            holder: None,
            clears: Vec::new(),
            over: None,
            regions_over: None,
            sized: self.sized,
            unextended,
            beyond,
            narrower: self.narrower,
            spanning: self.spanning,
            settings: EcoVec::new(),
            notes: self.notes.clone(),
            resized: self.resized,
            // Its place across the page changes no height.
            frame: self.frame().map(|(_, width)| (Abs::zero(), width)),
            areas: self.areas.clone(),
            part: None,
        };
        let mut root = BlockBox::of(&block.style, self.props, block.span, Abs::zero(), width);
        builder.unextended |= root.overlay;
        match bare {
            Bare::MinHeight => {
                root.min_height = Abs::zero();
                // The content alone, not over the space it sizes.
                root.overlay = false;
            }
            Bare::Keeps => {
                root.keep_together = false;
                root.keep_on_spread = false;
                root.break_cost = Scalar::new(0.0);
                root.breakable = true;
            }
        }
        builder.flow_in(block, root)
    }

    /// `parts`, without their spaces over the lines of a space, where what
    /// a block holds starts on the next line ([`Self::unspaced`]).
    fn without_spaces(&self, parts: &[Part]) -> Vec<Part> {
        let kept = |part: &&Part| self.over.is_none() || !matches!(part, Part::Space(_));
        parts.iter().filter(kept).cloned().collect()
    }

    /// The blank leaves of a hidden block (SPEC §6.3), each as wide as its
    /// content and drawn as nothing, with what lies between them and what
    /// a page break there costs.
    fn blanks(&mut self, block: &TextBlock, boxed: &BlockBox, blanks: &Blanks) {
        if !blanks.head.is_empty() {
            let head = self.without_spaces(&blanks.head);
            self.pending.push(Event::Parts(head));
        }
        // The hidden block's box naming each master the content asks for,
        // made once each.
        let mut named: HashMap<EcoString, Arc<BlockBox>> = HashMap::new();
        for (i, blank) in blanks.leaves.iter().enumerate() {
            let leaf = blank.leaf(boxed.content().1, block.location);
            self.leaf(leaf, Origin::Empty);
            let item = self.items.last_mut().expect("a leaf was added");
            item.blank = Some(blank.item);
            item.closed = blank.closed;
            // The leaf asks for the master its content's leaf asks for: the
            // hidden block, innermost in its stack, names it (#854).
            if let Some(master) = &blank.master
                && item.master() != Some(master)
                && let Some((own, location)) = item.stack.last().cloned()
            {
                let renamed = named
                    .entry(master.clone())
                    .or_insert_with(|| {
                        Arc::new(BlockBox {
                            break_before: BreakBefore::Named(master.clone()),
                            ..(*own).clone()
                        })
                    })
                    .clone();
                let last = item.stack.len() - 1;
                item.stack.make_mut()[last] = (renamed, location);
            }
            if i == 0 {
                // A break that the content's first block asks for, which a
                // box naming a master cannot hold, falls before the first
                // leaf, the later parity winning, unless nothing comes
                // before it; at a cell's start its row reads it
                // ([`breaks_at_start`], #854).
                if let Some(parity) = blanks.first_break
                    && (self.items.len() > 1 || self.in_cell)
                {
                    let before = &mut self.items.last_mut().expect("a leaf was added").before;
                    before.forced = true;
                    before.parity = parity.or(before.parity);
                }
                // Such as below the content over the space it is left of.
                let before = &mut self.items.last_mut().expect("a leaf was added").before;
                before.penalty += blank.penalty;
                before.spreads += blank.spreads;
                before.soft += blank.soft;
                continue;
            }
            let before = &mut self.items.last_mut().expect("a leaf was added").before;
            if blank.solid != Abs::zero() {
                before.parts.push(Part::Solid(blank.solid));
            }
            before.parts.push(Part::Lead(blank.gap));
            before.penalty += blank.penalty;
            before.spreads += blank.spreads;
            before.soft += blank.soft;
            before.forced |= blank.forced;
            before.column |= blank.column;
            before.parity = before.parity.or(blank.parity);
            let by = blank.solid + blank.gap;
            if let Some(over) = &mut self.over {
                over.shift(1, by, true);
                if let Some(at) = self.items.last_mut().and_then(|i| i.over.as_mut()) {
                    at.shift(by, true);
                }
            }
        }
        if !blanks.foot.is_empty() {
            let foot = self.without_spaces(&blanks.foot);
            self.pending.push(Event::Parts(foot));
        }
    }

    /// The ruled lines of a block (SPEC §6.3), after its content: a leaf
    /// per line, as tall as the spacing and as wide as the block's content,
    /// with its rule at its foot. A break between two of them costs
    /// [`UNBREAKABLE`] without `rule-breakable: true`, so that they stay on
    /// one page unless they fit on none; with it, a break that leaves fewer
    /// than two of them on either side costs [`WIDOW`], as a paragraph's
    /// lines do.
    fn rules(&mut self, block: &TextBlock, boxed: &BlockBox, rules: &Rules) {
        let object = Arc::new(BlockObject {
            size: Size::new(boxed.content().1, rules.spacing),
            location: block.location,
            // Blank lines draw nothing.
            content: rules.stroke.is_none().then(EcoVec::new),
            baselines: None,
            display: None,
            in_row: (None, None),
            first: None,
            rule: rules.stroke.clone(),
            notes: EcoVec::new(),
            spare: None,
        });
        let count = rules.count;
        for line in 0..count {
            self.leaf(Leaf::Box(object.clone()), Origin::Empty);
            if line == 0 {
                continue;
            }
            let before = &mut self.items.last_mut().expect("a leaf was added").before;
            // A block around them that may not break already says so.
            let held = before
                .constraints
                .iter()
                .any(|c| matches!(c, Constraint::Unbreakable(_)));
            if held {
                continue;
            }
            if !rules.breakable {
                before.penalty += UNBREAKABLE;
                before
                    .constraints
                    .push(Constraint::UnbreakableRules(boxed.span));
                continue;
            }
            if line < 2 {
                before.penalty += WIDOW;
                before.constraints.push(Constraint::RulesOrphan(boxed.span));
            }
            if count - line < 2 {
                before.penalty += WIDOW;
                before.constraints.push(Constraint::RulesWidow(boxed.span));
            }
        }
    }

    /// The box of `block` whose content lies over its space (`display:
    /// overlay`, SPEC §6.3), or `boxed` for any other: as tall at least as
    /// the space alone would be, and as whole. With it, the slices of a
    /// space that may break, without ruled lines, that its content leaves
    /// empty below it.
    fn overlaid(&self, block: &TextBlock, boxed: Arc<BlockBox>) -> (Arc<BlockBox>, Option<Rest>) {
        if !boxed.overlay {
            return (boxed, None);
        }
        let mut rest = None;
        let breakable = matches!(
            block
                .style
                .value(self.props, super::builtin(self.props, "space-breakable")),
            Some(Value::Bool(true))
        );
        let mut sized = (*boxed).clone();
        match &mut sized.rules {
            Some(rules) => rules.breakable |= breakable,
            None => {
                let height = self.space_height(block, &sized, Some(block));
                let full = sized.min_height.max(height);
                let left = full - self.content_height(block, &sized);
                let least = match breakable {
                    true => left,
                    false => left - (full - self.room(Some(&sized))).max(Abs::zero()),
                };
                self.spaces.borrow_mut().push(SpaceHeight {
                    location: block.location,
                    part: block.part.clone(),
                    kind: SpaceKind::Sized,
                    height: least.max(Abs::zero()),
                    over: EcoVec::new(),
                    in_row: (None, None),
                    first: None,
                });
                // Over the lines of an outer space, its content is set on
                // those, and so is what it leaves empty: a page may break
                // between any two of them (#1679).
                if breakable {
                    let spacing = match &self.over {
                        Some(outer) if sized.lines().is_none() => outer.step(),
                        _ => length(&block.style, self.props, "rule-spacing"),
                    };
                    rest = Some(Rest {
                        full,
                        // On lines, as tall as it turns out.
                        content: match self.over.is_some() || sized.lines().is_some() {
                            true => None,
                            false => Some(self.content_height(block, &sized)),
                        },
                        spacing: spacing.max(Abs::pt(1.0)),
                        room: self.room(Some(&sized)),
                    });
                    sized.min_height = Abs::zero();
                } else {
                    sized.min_height = full;
                    sized.breakable &= breakable;
                }
            }
        }
        (self.shared.block(Arc::new(sized), self.now), rest)
    }

    /// How tall the content of `block`, whose box is `boxed`, is set on one
    /// page, without the spaces that collapse through the edges of its box.
    fn content_height(&self, block: &TextBlock, boxed: &BlockBox) -> Abs {
        let key = (
            block.location,
            block.part.clone(),
            [
                boxed.width,
                self.height,
                self.open_insets() + self.held(None),
                boxed.beyond(self.beyond()),
            ],
        );
        if let Some(height) = self.heights.borrow().get(&key) {
            return *height;
        }
        let inset = boxed.inset();
        let (_, height, _) = extent(&self.measure(block, boxed, Bare::MinHeight));
        let height = (height - inset.top - inset.bottom).max(Abs::zero());
        self.heights.borrow_mut().insert(key, height);
        height
    }

    /// Drops the spaces after the content of the open block `boxed` that
    /// would collapse through its foot: what lies over a space is no taller
    /// than the space (SPEC §6.3).
    fn strip_foot(&mut self, boxed: &BlockBox) {
        if boxed.inset().bottom > Abs::zero() {
            return;
        }
        for event in self.pending.iter_mut().rev() {
            // Those after a layout container or a hidden block that ends the
            // content, but for what padding or a border there holds.
            if let Event::Parts(parts) = event {
                for part in parts.iter_mut().rev() {
                    match part {
                        Part::Solid(h) if *h != Abs::zero() => break,
                        Part::Space(h) => *h = Abs::zero(),
                        _ => {}
                    }
                }
            }
            let Event::Close(block) = event else { break };
            let bottom = block.inset().bottom;
            *block = Arc::new(BlockBox {
                space_after: Abs::zero(),
                ..(**block).clone()
            });
            if bottom > Abs::zero() {
                break;
            }
        }
    }

    /// How tall the content box of `block`'s space without ruled lines is
    /// (SPEC §6.3): its `space-height`, or, for `auto`, as tall as
    /// `content`, the block as it would be shown, times `space-allowance`;
    /// both times `space-scale`.
    fn space_height(
        &self,
        block: &TextBlock,
        boxed: &BlockBox,
        content: Option<&TextBlock>,
    ) -> Abs {
        let value = |name: &str| {
            block
                .style
                .value(self.props, super::builtin(self.props, name))
        };
        let height = match value("space-height") {
            Some(Value::Length(height)) => *height,
            _ => {
                content.map_or(Abs::zero(), |m| self.content_height(m, boxed))
                    * space_allowance(&block.style, self.props)
            }
        };
        height * space_scale(&block.style, self.props)
    }

    /// How far below the top of the content of the open block over lines
    /// the next leaf starts: below its last leaf, the leading after that,
    /// and the padding and borders that ended and started since. `None`
    /// outside one.
    fn reached(&self) -> Option<Abs> {
        let over = self.over.as_ref()?;
        let mut top = over.height;
        if !over.ends.is_empty()
            && let Some(Leaf::Paragraph(paragraph)) = &self.prev
        {
            top += paragraph.leading / 2.0;
        }
        for event in &self.pending {
            match event {
                Event::Open(b, _) if Arc::ptr_eq(b, &over.block) => top = Abs::zero(),
                Event::Open(b, _) => top += b.inset().top,
                Event::Close(b) => top += b.inset().bottom,
                Event::Parts(parts) => {
                    for part in parts {
                        if let Part::Lead(h) | Part::Solid(h) = part {
                            top += *h;
                        }
                    }
                }
                Event::Float(_) | Event::RunIn(_) => {}
            }
        }
        Some(top)
    }

    /// What sizes the blank lines below the items from `first` on, which
    /// take `height` of the ruled lines they lie over in this flow, where a
    /// page may set them on more or fewer: at the width of a layout
    /// container's regions or of a block's extent, or for the columns of a
    /// container among them.
    fn spares(&self, rules: &Rules, first: usize, height: Abs) -> Option<Spares> {
        let items = &self.items[first..];
        let widened = |item: &Item| item.stack.iter().any(|(b, _)| b.extend != Extend::None);
        let set = |item: &Item| matches!(item.leaf, Leaf::Container(_));
        if !self.columns && !items.iter().any(|item| widened(item) || set(item)) {
            return None;
        }
        let changes = |leaf: &Leaf| match leaf {
            Leaf::Paragraph(_) | Leaf::Container(_) => true,
            // A nested space's blank lines take up what changes in it.
            Leaf::Box(object) => object.display.is_some() || object.spare.is_some(),
            Leaf::Empty | Leaf::Band(_) => false,
        };
        let leaves = items.iter().rev().enumerate();
        let leaves = leaves.filter(|(_, item)| changes(&item.leaf));
        let leaves = leaves.map(|(back, item)| {
            let blocks = item.stack.iter().map(|(b, _)| b.clone()).collect();
            (back + 1, item.leaf.clone(), blocks)
        });
        Some(Spares::new(
            rules.spacing,
            rules.count,
            height,
            leaves.collect(),
        ))
    }

    /// Ends the content of `block`, which lies over its ruled lines (SPEC
    /// §6.3, D-1327-1) from item `first` on: the lines the content leaves
    /// empty, as many as `rule-lines` has more than it takes, which the
    /// block's box draws; and what a page break in it costs, which is what
    /// one costs between the same lines of the space alone
    /// ([`Self::rules`]).
    fn rules_over(&mut self, block: &TextBlock, boxed: &BlockBox, rules: &Rules, first: usize) {
        let (Some(top), Some(over)) = (self.reached(), self.over.clone()) else {
            return;
        };
        let blank = |height: Abs| {
            Leaf::Box(Arc::new(BlockObject {
                size: Size::new(boxed.content().1, height),
                location: block.location,
                content: Some(EcoVec::new()),
                baselines: None,
                display: None,
                in_row: (None, None),
                first: None,
                rule: None,
                notes: EcoVec::new(),
                spare: None,
            }))
        };
        // Content that is not on the grid, or padding, may end between two
        // rules: the rest of its last line.
        let lying = self.items[first..]
            .iter()
            .zip(over.tops.iter().zip(&over.ends));
        let lying = lying.filter_map(|(item, (top, end))| match &item.leaf {
            Leaf::Paragraph(info) => Some(Overlaid {
                span: info.span,
                location: Location::DETACHED,
                lines: Some(info.layout.clone()),
                width: info.slot.width,
                top: *top,
                end: *end,
            }),
            Leaf::Box(object) if object.display.is_some() => Some(Overlaid {
                span: Span::detached(),
                location: object.location,
                lines: None,
                width: object.size.width,
                top: *top,
                end: *end,
            }),
            Leaf::Empty => None,
            _ => Some(Overlaid {
                span: Span::detached(),
                location: Location::DETACHED,
                lines: None,
                width: boxed.content().1,
                top: *top,
                end: *end,
            }),
        });
        // The lines of a layout container's content are broken again at the
        // width of its regions, so these are not the pages' (#1679).
        let lying = match self.columns {
            true => EcoVec::new(),
            false => lying.collect(),
        };
        let (mut taken, rest) = over.lines(top);
        let spares = self.spares(rules, first, top);
        if rest > Abs::zero() {
            if spares.is_none() {
                self.leaf(blank(rules.spacing - rest), Origin::Empty);
            }
            taken += 1;
        }
        self.spaces.borrow_mut().push(SpaceHeight {
            location: block.location,
            part: block.part.clone(),
            kind: SpaceKind::Sized,
            height: (rules.spacing * rules.count as f64 - top).max(Abs::zero()),
            over: lying,
            in_row: (None, None),
            first: None,
        });
        // The first of them; a space in the content has its own.
        let blanks = self.items.len() - first;
        if let Some(spares) = spares {
            let of = Arc::new(spares);
            for index in 0..=rules.count {
                let of = of.clone();
                let spare = Spare { of, index };
                if let Leaf::Box(object) = blank(spare.height(top)) {
                    let object = Arc::new(BlockObject {
                        spare: Some(spare),
                        ..(*object).clone()
                    });
                    self.leaf(Leaf::Box(object), Origin::Empty);
                }
            }
        } else if taken < rules.count {
            let line = blank(rules.spacing);
            for _ in taken..rules.count {
                self.leaf(line.clone(), Origin::Empty);
            }
        } else if over.undrawn(taken) && rest == Abs::zero() {
            // The last leaf ends above the foot of its block, whose lines
            // this one draws.
            self.leaf(blank(Abs::zero()), Origin::Empty);
        }

        let Some(ends) = self.over.as_ref().map(|o| o.ends.clone()) else {
            return;
        };
        let total = taken.max(rules.count);
        // A block around them that may not break already says so.
        let held = |b: &Boundary| {
            b.constraints
                .iter()
                .any(|c| matches!(c, Constraint::Unbreakable(_)))
        };
        let cost = |b: &mut Boundary, cost: f64, constraint: Constraint| {
            b.penalty += cost;
            b.constraints.push(constraint);
        };
        // The lines above the item.
        let mut above = 0;
        for (i, (item, end)) in self.items[first..].iter_mut().zip(&ends).enumerate() {
            let below = total.saturating_sub(over.lines(*end).0);
            let whole = Constraint::UnbreakableRules(boxed.span);
            if i > 0 && !held(&item.before) {
                if !rules.breakable {
                    cost(&mut item.before, UNBREAKABLE, whole);
                } else {
                    if above < 2 {
                        let orphan = Constraint::RulesOrphan(boxed.span);
                        cost(&mut item.before, WIDOW, orphan);
                    }
                    // A blank line the page sizes is always as many from
                    // the last, wherever the content ends there.
                    let left = match &item.leaf {
                        Leaf::Box(object) => (object.spare.as_ref())
                            .filter(|spare| i >= blanks && spare.index > 0)
                            .map(|spare| rules.count + 1 - spare.index),
                        _ => None,
                    };
                    if left.unwrap_or(total - above) < 2 {
                        let widow = Constraint::RulesWidow(boxed.span);
                        cost(&mut item.before, WIDOW, widow);
                    }
                }
            }
            if !rules.breakable && !held(&item.inside) {
                cost(&mut item.inside, UNBREAKABLE, whole);
            }
            // Two lines of the block on either side of a break, not of
            // each of its paragraphs.
            if let Leaf::Paragraph(info) = &mut item.leaf {
                *info = self.shared.paragraph(
                    ParagraphInfo {
                        orphans: 2usize.saturating_sub(above).max(1),
                        widows: 2usize.saturating_sub(below).max(1),
                        ..(**info).clone()
                    },
                    self.now,
                );
            }
            above = total - below;
        }
    }

    fn paragraph(&mut self, index: usize) {
        if let Some(info) = self.paragraph_info(index) {
            // Over the lines of a space, its own stand on them.
            let on_grid = self.over.as_ref().and_then(|over| {
                let (block, _) = self.stack.last()?;
                let top = self.reached()?;
                over.paragraph(block.grid_snap, top, &info.metrics, &info.style)
            });
            let in_regions = self.regions_over.as_ref().and_then(|over| {
                let (block, _) = self.stack.last()?;
                over.in_regions(block.grid_snap, &info.metrics, &info.style)
            });
            let info = match (on_grid, in_regions) {
                (None, Some(grid)) => self.shared.paragraph(
                    ParagraphInfo {
                        layout: grid.paragraph(&info.layout),
                        on_grid: Some(grid),
                        ..(*info).clone()
                    },
                    self.now,
                ),
                (Some(grid), _) => self.shared.paragraph(
                    ParagraphInfo {
                        layout: grid.paragraph(&info.layout),
                        leading: Abs::zero(),
                        on_grid: Some(grid),
                        ..(*info).clone()
                    },
                    self.now,
                ),
                (None, None) => info,
            };
            self.leaf(Leaf::Paragraph(info), Origin::Paragraph(index));
        }
    }

    /// A paragraph broken again into lines in another slot.
    fn reslot(&self, info: &ParagraphInfo, slot: LineSlot) -> Arc<ParagraphInfo> {
        let input = ParagraphInput {
            shaped: &info.shaped,
            style: info.style,
            segments: info.metrics.clone(),
            objects: object_metrics(&info.objects),
            boxes: info.box_metrics(),
        };
        let layout = self.cache.layout(
            &input,
            &[LineSlot {
                offset: Abs::zero(),
                width: slot.width,
            }],
            None,
        );
        let layout = on_grid(info.on_grid.as_ref(), layout);
        let segments = paints(self.cache, &info.shaped, &layout, &info.segments);
        Arc::new(ParagraphInfo {
            line_slots: EcoVec::new(),
            layout,
            slot,
            segments,
            ..info.clone()
        })
    }

    /// Paragraph `index` of the text broken into lines, or `None` when it
    /// has none.
    fn paragraph_info(&mut self, index: usize) -> Option<Arc<ParagraphInfo>> {
        let text = self.text;
        let paragraph = &text.paragraphs[index];
        let layout = self.layouts[index].clone();
        if layout.lines.is_empty() {
            return None;
        }
        // Inside a block that asks for a width, the box the builder gives
        // the paragraph: the one it was broken in, but in a layout
        // container's child flow, where it is broken again (D-1632-1).
        let slot = match self.stack.last() {
            Some((boxed, _)) if self.sized > 0 => {
                let (offset, width) = boxed.content();
                LineSlot { offset, width }
            }
            _ => self.slots[index],
        };
        // Over a space in a layout container's child flow, broken at the
        // width its regions set it at, so that the lines the space counts
        // are those its regions take (#1679). Its slot stays the one in
        // the flow's body, which a region breaks it again from, to the same
        // lines.
        let narrowed = if self.narrower > Abs::zero() && self.over_space() {
            // A block that `width` sizes is placed again in the region.
            let stack = self.stack.iter().map(|(b, _)| b);
            let placing = Placing::of(stack, -self.narrower, Reach::default(), |_| false).1;
            (-placing.dw()).max(Abs::zero()).min(slot.width)
        } else {
            Abs::zero()
        };
        let in_body = slot;
        let slot = LineSlot {
            width: slot.width - narrowed,
            ..slot
        };
        let reslotted = slot.width != self.slots[index].width;
        let mut input = input_with(paragraph, self.props, &mut self.metrics);
        let style = input.style;
        let mut objects: EcoVec<InlineObject> = EcoVec::new();
        let maths = self.sizes.maths;
        let hooked = self
            .sizes
            .inline
            .is_some_and(|size| paragraph.objects.iter().any(|o| size(o).is_some()));
        if hooked || paragraph.objects.iter().any(super::math::sized) {
            objects = paragraph
                .objects
                .iter()
                .map(|o| {
                    let object = InlineObject::of(o, maths);
                    match self.sizes.inline.and_then(|size| size(o)) {
                        Some(hook) => InlineObject {
                            metrics: Some(hook),
                            content: None,
                            image: None,
                            fit: None,
                            drawing: false,
                            ..object
                        },
                        None => object,
                    }
                })
                .collect();
        }
        // Images, and drawings that take a part of their line, are sized in
        // the width their paragraph is broken at, which their sizing before
        // paragraphs are shaped does not know: it reads the default
        // master's body, and neither tracks nor blocks sized by `width`
        // (SPEC §7.2, D-1866-1).
        let follows = !hooked && objects.iter().any(InlineObject::follows_line);
        // The lines query broke the others with these sizes.
        let beyond = self.beyond();
        let resized =
            follows && (self.in_cell || reslotted || self.sized > 0 || beyond > Abs::zero());
        if follows {
            for object in objects.make_mut() {
                if object.drawing && object.fit.is_some() {
                    object.beyond = beyond;
                }
            }
            let width = slot.width;
            objects = objects
                .iter()
                .map(|o| o.resized(width, style.indent, self.cache))
                .collect();
        }
        let layout = if !hooked && !resized && !reslotted {
            layout
        } else {
            // Sized objects change the breaks the paragraph had without.
            input.objects = object_metrics(&objects);
            self.cache.layout(
                &input,
                &[LineSlot {
                    offset: Abs::zero(),
                    width: slot.width,
                }],
                None,
            )
        };
        let count = |name: &str| match paragraph
            .style
            .value(self.props, super::builtin(self.props, name))
        {
            Some(Value::Int(n)) => usize::try_from(*n).unwrap_or(0),
            _ => 0,
        };
        let base: EcoVec<SegmentPaint> = paragraph
            .segments
            .iter()
            .zip(&input.segments)
            .map(|(seg, metrics)| SegmentPaint {
                face: seg.face.and_then(|f| u32::try_from(f).ok()),
                size: metrics.size,
                tracking: metrics.tracking,
                fill: fill(&seg.style, self.props),
                shift: metrics.shift,
                gap: metrics.gap,
                hyphens: EcoVec::new(),
            })
            .collect();
        let paints = paints(self.cache, &paragraph.shaped, &layout, &base);
        let notes = if self.in_note {
            EcoVec::new()
        } else {
            paragraph
                .notes
                .iter()
                .map(|anchor| Anchor {
                    range: anchor.range.clone(),
                    note: self.note(
                        &text.notes[anchor.note],
                        text.continued.get(anchor.note).copied().flatten(),
                    ),
                })
                .collect()
        };
        let info = self.shared.paragraph(
            ParagraphInfo {
                line_slots: EcoVec::new(),
                shaped: paragraph.shaped.clone(),
                layout,
                slot: in_body,
                style,
                metrics: input.segments,
                leading: style.leading,
                indent: style.indent,
                widows: count("widows"),
                orphans: count("orphans"),
                segments: paints,
                sources: paragraph.sources.clone(),
                span: paragraph.span,
                objects,
                hooked,
                notes,
                trailer: paragraph.trailer,
                boxes: super::inline::boxes(paragraph, self.props),
                on_grid: None,
                run_ins: paragraph.run_ins.clone(),
            },
            self.now,
        );
        Some(info)
    }

    /// Has the blocks in the margin that end their parent's content stand
    /// beside the leaf before them.
    fn end_beside(&mut self) {
        if self.beside.iter().all(|b| b.after) {
            return;
        }
        let plain = self.prev.as_ref().is_some_and(|l| plain_line(l, true));
        for beside in self.beside.make_mut().iter_mut().filter(|b| !b.after) {
            beside.level(plain);
            beside.after = true;
        }
    }

    fn leaf(&mut self, leaf: Leaf, origin: Origin) {
        // Where it lies over the lines of a space.
        let mut at = None;
        if let Some(top) = self.reached()
            && let Some(over) = &mut self.over
        {
            let lead = match &leaf {
                Leaf::Paragraph(paragraph) => paragraph.leading / 2.0,
                _ => Abs::zero(),
            };
            let top = top + lead;
            let height = match &leaf {
                Leaf::Container(c) => c.alone.unwrap_or(c.height),
                _ => leaf_height(&leaf),
            };
            at = Some(over.leaf(top, top + height));
        }
        let before = self.boundary(Some(&leaf));
        let mut inside = Boundary::default();
        if let Leaf::Paragraph(_) | Leaf::Band(_) | Leaf::Container(_) = leaf {
            for (b, _) in &self.stack {
                breaking(b, &mut inside);
            }
        }
        // A paragraph wraps around a `wrap` float unless a block it is in
        // clears them; another leaf clears them unless the innermost such
        // block says `wrap-clear: none` (SPEC §7.7).
        let named = self.clears.iter().rev().find_map(|c| *c);
        let clears = match leaf {
            // The space it lies over is as wide as its block.
            Leaf::Paragraph(_) => named == Some(true) || self.stack.iter().any(|(b, _)| b.overlay),
            Leaf::Empty => false,
            _ => named != Some(false),
        };
        let mut beside = std::mem::take(&mut self.beside);
        if beside.iter().any(|b| !b.after) {
            let plain = plain_line(&leaf, false);
            for b in beside.make_mut().iter_mut().filter(|b| !b.after) {
                b.level(plain);
            }
        }
        self.items.push(Item {
            before,
            leaf: leaf.clone(),
            stack: self.stack.clone(),
            inside,
            floats: std::mem::take(&mut self.anchored),
            wraps: EcoVec::new(),
            beside,
            clears,
            blank: None,
            over: at,
            closed: false,
        });
        self.origins.push(origin);
        // An empty paragraph, such as that of a `#pause`, leaves two
        // displays in a row.
        self.row_above = match &leaf {
            Leaf::Box(object) => object.in_row.1,
            Leaf::Empty => self.row_above,
            _ => None,
        };
        self.prev = Some(leaf);
        let item = self.items.len() - 1;
        if self.wrappable(item) {
            self.items[item].take_wraps();
        }
    }

    /// Whether `wrap` floats written in or before leaf `item` stand beside
    /// it (SPEC §7.7, D-1778-1): a paragraph that wraps around the floats
    /// it meets, not one that clears them, as in a heading or in a block
    /// that reaches into the margin column.
    fn wrappable(&self, item: usize) -> bool {
        let item = &self.items[item];
        matches!(&item.leaf, Leaf::Paragraph(p) if !p.layout.lines.is_empty())
            && !item.clears
            && item.stack.iter().all(|(b, _)| b.extend == Extend::None)
    }

    /// The boundary between the last leaf and `next`: what closed and
    /// opened since, and its cost.
    fn boundary(&mut self, next: Option<&Leaf>) -> Boundary {
        let events = std::mem::take(&mut self.pending);
        let mut out = Boundary::default();
        let mut in_row = self.in_row(&events, next);
        let prev = self.prev.as_ref();

        if let Some(Leaf::Paragraph(paragraph)) = prev {
            out.parts.push(Part::Lead(paragraph.leading / 2.0));
        }
        for event in &events {
            match event {
                Event::Close(b) => {
                    out.parts.push(Part::Solid(b.inset().bottom));
                    out.parts.push(Part::Close);
                    if let Some(row) = in_row.take() {
                        out.parts.push(Part::Lead(row.lead));
                        out.parts.push(Part::Space(row.space));
                    }
                    out.parts.push(Part::Space(b.space_after));
                    if b.keep_with_next && next.is_some() {
                        out.penalty += KEEP;
                        out.constraints.push(Constraint::KeepWithNext(b.span));
                    }
                }
                Event::Parts(parts) => {
                    // The foot of hidden content that ends with a display:
                    // as below one shown, the row before the spaces.
                    let at = match out.parts.is_empty() {
                        true => parts.iter().position(|p| matches!(p, Part::Space(_))),
                        false => None,
                    };
                    let (inset, rest) = parts.split_at(at.unwrap_or(0));
                    out.parts.extend(inset.iter().cloned());
                    if at.is_some()
                        && let Some(row) = in_row.take()
                    {
                        out.parts.push(Part::Lead(row.lead));
                        out.parts.push(Part::Space(row.space));
                    }
                    out.parts.extend(rest.iter().cloned());
                }
                Event::Float(i) => out.parts.push(Part::Float(*i, Abs::zero())),
                Event::Open(b, location) => {
                    out.parts.push(Part::Space(b.space_before));
                    out.parts.push(Part::Open(b.clone(), *location));
                    out.parts.push(Part::Solid(b.inset().top));
                    if prev.is_some() {
                        self.break_before(&b.break_before, &mut out);
                    }
                }
                Event::RunIn(b) => {
                    out.parts.push(Part::Space(b.space_before));
                    if b.break_before != BreakBefore::Auto {
                        out.parts.push(Part::RunIn(b.clone()));
                    }
                    if prev.is_some() {
                        self.break_before(&b.break_before, &mut out);
                    }
                }
            }
        }
        if let Some(Leaf::Paragraph(paragraph)) = next {
            out.parts.push(Part::Lead(paragraph.leading / 2.0));
        }
        if prev.is_some() && next.is_some() {
            self.keeps(&mut out);
        }
        out
    }

    /// What stands between the boxes of the last leaf and of `next`, but for
    /// the spaces around their blocks, where both are displays, shown or
    /// hidden, and `events` lie between them (SPEC §8.2, D-1981-1): nothing
    /// where another block's padding or border does, nor over the lines of
    /// a space, which place each display themselves.
    fn in_row(&mut self, events: &[Event], next: Option<&Leaf>) -> Option<InRow> {
        let above = self.row_above?;
        let below = match next? {
            Leaf::Box(object) => object.in_row.0,
            Leaf::Empty => None,
            _ => return None,
        };
        // The first to close and the last to open are the displays' own,
        // or an empty block's between them.
        let own = !matches!(self.prev, Some(Leaf::Empty));
        let opens = !matches!(next, Some(Leaf::Empty));
        let framed = events.iter().enumerate().any(|(i, event)| match event {
            Event::Close(b) => !(own && i == 0) && b.inset().bottom != Abs::zero(),
            Event::Open(b, _) => !(opens && i + 1 == events.len()) && b.inset().top != Abs::zero(),
            Event::Parts(_) | Event::Float(_) | Event::RunIn(_) => false,
        });
        if framed || self.over.is_some() {
            self.row_above = None;
            return None;
        }
        Some(above.beside(below?))
    }

    /// Adds the break a block opened at a boundary asks for before it.
    fn break_before(&self, asked: &BreakBefore, out: &mut Boundary) {
        match asked {
            // A master's pages break where the master changes
            // ([`Flow::new`]).
            BreakBefore::Auto | BreakBefore::Named(_) => {}
            // The region of a layout container ends before it, so the
            // container moves to its next region; in the page's own flow it
            // falls where it falls (SPEC §13.2).
            BreakBefore::Column => out.column |= self.columns,
            BreakBefore::Page => out.forced = true,
            BreakBefore::OddPage => {
                out.forced = true;
                out.parity = Some(true);
            }
            BreakBefore::EvenPage => {
                out.forced = true;
                out.parity = Some(false);
            }
        }
    }

    /// Adds the cost of breaking the blocks that stay open across a
    /// boundary: those open both before and after it. `self.stack` holds
    /// the blocks open after it; the ones that opened at it are not yet
    /// part of the stack of a leaf before it.
    fn keeps(&self, out: &mut Boundary) {
        let opened = out.opens();
        let across = self.stack.len().saturating_sub(opened);
        let Some(prev) = self.items.last() else {
            return;
        };
        for ((a, at), (b, bt)) in prev.stack.iter().zip(&self.stack[..across]) {
            // Equal boxes are compared by content, as those of a top-level
            // block an earlier flow made (#831) may be other `Arc`s, and
            // the locations tell two blocks of one loop or call apart.
            if a != b || at != bt {
                break;
            }
            breaking(b, out);
        }
    }
}

/// What the height of a block's content depends on within a build's flow:
/// its instance and part; and its width, the body's height and the padding
/// and borders around it.
type ContentKey = (Location, Option<Name>, [Abs; 4]);

/// Makes the spaces and leading of `parts` after block `opened` starts
/// solid, so that a page break before the block does not drop them; spaces
/// that would collapse count once.
fn keep_spaces(parts: &mut EcoVec<Part>, opened: &Arc<BlockBox>) {
    let open = |part: &Part| matches!(part, Part::Open(b, _) if Arc::ptr_eq(b, opened));
    let Some(start) = parts.iter().position(open) else {
        return;
    };
    // The spaces that would collapse through the top of a box without
    // padding or a border are no part of it.
    let mut edge = true;
    let mut collapsed = Abs::zero();
    for part in parts.make_mut().iter_mut().skip(start + 1) {
        match part {
            Part::Space(_) if edge => *part = Part::Solid(Abs::zero()),
            Part::Space(space) => {
                let more = (*space - collapsed).max(Abs::zero());
                collapsed = collapsed.max(*space);
                *part = Part::Solid(more);
            }
            Part::Lead(lead) => {
                edge = false;
                collapsed = Abs::zero();
                *part = Part::Solid(*lead);
            }
            Part::Solid(solid) if *solid > Abs::zero() => {
                edge = false;
                collapsed = Abs::zero();
            }
            Part::Solid(_) | Part::Close | Part::Open(..) | Part::RunIn(_) | Part::Float(..) => {}
        }
    }
}

/// `parts` without the spaces before the first padding, border or leading
/// among them, the largest of which goes to `space`.
fn strip_spaces<'p>(parts: impl Iterator<Item = &'p Part>, space: &mut Abs) -> EcoVec<Part> {
    let mut solid = false;
    let mut out = EcoVec::new();
    for part in parts {
        match part {
            Part::Space(s) if !solid => *space = (*space).max(*s),
            Part::Lead(h) | Part::Solid(h) if *h != Abs::zero() => {
                solid = true;
                out.push(part.clone());
            }
            _ => out.push(part.clone()),
        }
    }
    out
}

/// The most pages a float may wait (`max-defer`), so that a float page
/// comes in reach of every float.
const MAX_DEFER: usize = 1000;

/// Takes from `flow` the spaces and leading before its first leaf that
/// stand outside what its first blocks show: the spaces before the first
/// padding, border or float, which collapse through the boxes that open
/// before them as the spaces before the flow would, and the leading there
/// unless a box that opens before it shows (a background, a border, a
/// `min-height` or ruled lines), whose top it stands inside.
fn take_leading(flow: &mut Flow) -> Vec<Part> {
    let Some(first) = flow.items.first_mut() else {
        return Vec::new();
    };
    let parts = &mut first.before.parts;
    let end = parts
        .iter()
        .position(|p| {
            matches!(p, Part::Solid(h) if *h != Abs::zero()) || matches!(p, Part::Float(..))
        })
        .unwrap_or(parts.len());
    let mut shown = false;
    let mut taken = Vec::new();
    let mut kept = EcoVec::new();
    for (i, part) in parts.iter().enumerate() {
        if let Part::Open(b, _) = part {
            shown |= b.shows();
        }
        match part {
            Part::Space(_) if i < end => taken.push(part.clone()),
            Part::Lead(_) if i < end && !shown => taken.push(part.clone()),
            _ => kept.push(part.clone()),
        }
    }
    *parts = kept;
    taken
}

/// Takes from `flow` the spaces and leading after its last leaf that no
/// padding or border holds inside a box, which the foot of a container's
/// last region drops, as a page's does.
fn take_trailing(flow: &mut Flow) -> Vec<Part> {
    let parts = &flow.end.parts;
    let start = parts
        .iter()
        .rposition(|p| {
            matches!(p, Part::Solid(h) if *h != Abs::zero()) || matches!(p, Part::Float(..))
        })
        .map_or(0, |i| i + 1);
    let mut taken = Vec::new();
    let mut kept = EcoVec::new();
    for (i, part) in parts.iter().enumerate() {
        match part {
            Part::Space(_) | Part::Lead(_) if i >= start => taken.push(part.clone()),
            _ => kept.push(part.clone()),
        }
    }
    flow.end.parts = kept;
    taken
}

/// Whether a float's content holds a layout container: such a float stays
/// in the flow (SPEC §7.5).
fn holds_container(flow: &Flow) -> bool {
    flow.items.iter().any(|item| match &item.leaf {
        Leaf::Band(band) => band.cells.iter().any(|c| holds_container(&c.flow)),
        Leaf::Container(_) => true,
        _ => false,
    })
}

/// Moves the notes anchored in `flow` or beside its leaves, through the cells of its grids, to
/// `out` in the order of their anchors, so that the flow anchors none.
fn take_notes(flow: &mut Flow, out: &mut EcoVec<Arc<Note>>) {
    for item in &mut flow.items {
        out.extend(std::mem::take(&mut item.beside).into_iter().map(|b| b.note));
        match &mut item.leaf {
            Leaf::Paragraph(p) if !p.notes.is_empty() => {
                out.extend(p.notes.iter().map(|a| a.note.clone()));
                *p = Arc::new(ParagraphInfo {
                    notes: EcoVec::new(),
                    ..(**p).clone()
                });
            }
            Leaf::Box(o) if !o.notes.is_empty() => {
                out.extend(o.notes.iter().cloned());
                *o = Arc::new(BlockObject {
                    notes: EcoVec::new(),
                    ..(**o).clone()
                });
            }
            Leaf::Band(band) => {
                if let Some(taken) = band.without_notes(out) {
                    *band = Arc::new(taken);
                }
            }
            _ => {}
        }
    }
    out.extend(std::mem::take(&mut flow.beside).into_iter().map(|b| b.note));
}

/// Whether `block`, in the block of the element at `location` after its
/// children `above`, is the trailer that this element, or a table or
/// display it follows, sets below its content (`trailer-position: below`,
/// SPEC §5.1).
#[must_use]
pub fn is_trailer(block: &TextBlock, location: Location, above: &[TextFlow]) -> bool {
    (block.part.as_ref()).is_some_and(|part| part.as_str() == crate::style::TRAILER_PART)
        && (block.location == location
            || matches!(above.last(), Some(TextFlow::Block(b)) if b.location == block.location))
}

/// Whether `block` ends with a grid that the template of the element at
/// `span` makes, in blocks of the template or not.
fn ends_with_grid(block: &TextBlock, span: Span) -> bool {
    if block.part.is_none() || block.span != span {
        return false;
    }
    match (&block.table, block.children.last()) {
        (Some(TableRole::Grid { .. }), _) => true,
        (_, Some(TextFlow::Block(last))) => ends_with_grid(last, span),
        _ => false,
    }
}

/// Adds the cost of a break inside block `b` to `out`.
fn breaking(b: &BlockBox, out: &mut Boundary) {
    if !b.breakable {
        out.penalty += UNBREAKABLE;
        out.constraints.push(Constraint::Unbreakable(b.span));
    } else if b.keep_together {
        out.penalty += KEEP;
        out.constraints.push(Constraint::KeepTogether(b.span));
    }
    if b.keep_on_spread {
        out.spreads += 1;
    }
    out.soft += b.break_cost.get();
}

/// A paragraph set on its own lines, apart from any flow: a label of a
/// drawing (SPEC §9.3). Its lines are as long as they need, start-aligned
/// and not indented, and break only where its text forces a break.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(super) struct Alone {
    /// The size of its lines together.
    pub size: Size,
    /// The baseline of its first line, from its top.
    pub baseline: Abs,
    /// The baseline of its last line, from its top.
    pub last_baseline: Abs,
    /// What it draws, from its top-left corner.
    pub items: EcoVec<(Point, FragmentItem)>,
}

/// Sets `paragraph` on its own lines ([`Alone`]), with its objects sized
/// by `maths`; `None` for a paragraph that sets no line.
pub(super) fn set_alone(
    paragraph: &TextParagraph,
    props: &Properties,
    metrics: &mut FaceMetrics<'_>,
    maths: &Maths,
    cache: &Cache,
) -> Option<Alone> {
    let mut input = input_with(paragraph, props, metrics);
    input.style.indent = Abs::zero();
    input.style.hang = None;
    input.style.justify = false;
    input.style.align = super::paragraph::Align::Start;
    let objects: EcoVec<InlineObject> = if paragraph.objects.iter().any(super::math::sized) {
        paragraph
            .objects
            .iter()
            .map(|o| InlineObject::of(o, maths))
            .collect()
    } else {
        EcoVec::new()
    };
    input.objects = object_metrics(&objects);
    let slot = LineSlot {
        offset: Abs::zero(),
        width: Abs::pt(100_000.0),
    };
    let layout = cache.layout(&input, &[slot], None);
    let first = layout.lines.first()?;
    let last = layout.lines.last()?;
    let base: EcoVec<SegmentPaint> = paragraph
        .segments
        .iter()
        .zip(&input.segments)
        .map(|(seg, m)| SegmentPaint {
            face: seg.face.and_then(|f| u32::try_from(f).ok()),
            size: m.size,
            tracking: m.tracking,
            fill: fill(&seg.style, props),
            shift: m.shift,
            gap: m.gap,
            hyphens: EcoVec::new(),
        })
        .collect();
    let segments = paints(cache, &paragraph.shaped, &layout, &base);
    let left = layout.lines.iter().map(|l| l.x).fold(Abs::inf(), Abs::min);
    let right = layout
        .lines
        .iter()
        .map(|l| l.x + l.width)
        .fold(Abs::zero(), Abs::max);
    let top = first.baseline - first.ascent;
    let info = ParagraphInfo {
        shaped: paragraph.shaped.clone(),
        layout: layout.clone(),
        slot: LineSlot {
            offset: -left,
            width: slot.width,
        },
        style: input.style,
        metrics: input.segments.clone(),
        leading: input.style.leading,
        indent: Abs::zero(),
        widows: 1,
        orphans: 1,
        segments,
        sources: paragraph.sources.clone(),
        span: paragraph.span,
        objects,
        hooked: false,
        notes: EcoVec::new(),
        trailer: None,
        line_slots: EcoVec::new(),
        boxes: super::inline::boxes(paragraph, props),
        on_grid: None,
        run_ins: EcoVec::new(),
    };
    let mut items = Vec::new();
    for (index, line) in layout.lines.iter().enumerate() {
        set_line(&info, index, line.baseline - top, &mut items);
    }
    Some(Alone {
        size: Size::new(
            (right - left).max(Abs::zero()),
            (last.baseline + last.descent - top).max(Abs::zero()),
        ),
        baseline: first.baseline - top,
        last_baseline: last.baseline - top,
        items: items.into_iter().collect(),
    })
}

/// What draws the box that stands for an image whose file does not exist
/// (SPEC §7.2, #1341), at whatever size the image's is: its background and
/// borders, and its text on lines as wide as its content.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(super) struct Placeholder {
    /// Its box, but for its width, which is the image's.
    block: BlockBox,
    /// Its text, before it is broken into lines.
    text: Label,
}

/// The text of a [`Placeholder`], as the paragraph builder and
/// [`set_line`] read it.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
struct Label {
    shaped: Arc<Shaped>,
    style: ParagraphStyle,
    metrics: EcoVec<SegmentMetrics>,
    paints: EcoVec<SegmentPaint>,
    sources: EcoVec<TextSource>,
    span: Span,
}

impl Placeholder {
    /// The placeholder of `image` whose text is `paragraph`, with the box
    /// `style` gives it. Where that rounds no corner, its corners are the
    /// image's.
    pub(super) fn new(
        paragraph: &TextParagraph,
        style: &ComputedStyle,
        image: &TextImage,
        props: &Properties,
        metrics: &mut FaceMetrics<'_>,
    ) -> Self {
        let mut block = BlockBox::of(style, props, paragraph.span, Abs::zero(), Abs::zero());
        if block.radius.iter().all(|r| r.is_zero()) {
            block.radius = super::math::image_radii(image);
        }
        let input = input_with(paragraph, props, metrics);
        let paints = paragraph
            .segments
            .iter()
            .zip(&input.segments)
            .map(|(seg, m)| SegmentPaint {
                face: seg.face.and_then(|f| u32::try_from(f).ok()),
                size: m.size,
                tracking: m.tracking,
                fill: fill(&seg.style, props),
                shift: m.shift,
                gap: m.gap,
                hyphens: EcoVec::new(),
            })
            .collect();
        Self {
            block,
            text: Label {
                shaped: paragraph.shaped.clone(),
                style: input.style,
                metrics: input.segments,
                paints,
                sources: paragraph.sources.clone(),
                span: paragraph.span,
            },
        }
    }

    /// What it draws in the box of an image of the size `image`, from the
    /// start of the image's baseline. Its text stands in the middle of the
    /// box, and the lines that do not fit in it are left out, so that the
    /// box keeps the image's size.
    pub(super) fn items(
        &self,
        image: ObjectMetrics,
        cache: &Cache,
    ) -> EcoVec<(Point, FragmentItem)> {
        let size = Size::new(image.width, image.ascent);
        let mut own = Fragment::new(size);
        super::page::decorate(&mut own, &self.block);
        let mut items: Vec<(Point, FragmentItem)> = own.items.into_iter().collect();
        self.set_text(size, cache, &mut items);
        items
            .into_iter()
            .map(|(at, item)| (Point::new(at.x, at.y - size.height), item))
            .collect()
    }

    fn set_text(&self, size: Size, cache: &Cache, out: &mut Vec<(Point, FragmentItem)>) {
        let (padding, border) = (&self.block.padding, &self.block.border);
        let thick = |s: &Option<Stroke>| s.as_ref().map_or(Abs::zero(), |s| s.thickness);
        let left = padding.left + thick(&border.left);
        let top = padding.top + thick(&border.top);
        let width = size.width - left - padding.right - thick(&border.right);
        let height = size.height - top - padding.bottom - thick(&border.bottom);
        if width <= Abs::zero() || height <= Abs::zero() {
            return;
        }
        let text = &self.text;
        let slot = LineSlot {
            offset: left,
            width,
        };
        let input = ParagraphInput {
            shaped: &text.shaped,
            style: text.style,
            segments: text.metrics.clone(),
            objects: EcoVec::new(),
            boxes: EcoVec::new(),
        };
        let (layout, fitting) = fitted_lines(&input, Size::new(width, height), cache);
        let Some(first) = layout.lines.first() else {
            return;
        };
        let from = first.baseline - first.ascent;
        let Some(last) = fitting.checked_sub(1).map(|i| &layout.lines[i]) else {
            return;
        };
        let above = top + (height - (last.baseline + last.descent - from)) / 2.0 - from;
        let info = ParagraphInfo {
            line_slots: EcoVec::new(),
            shaped: text.shaped.clone(),
            layout: layout.clone(),
            slot,
            style: text.style,
            metrics: text.metrics.clone(),
            leading: text.style.leading,
            indent: text.style.indent,
            widows: 1,
            orphans: 1,
            segments: paints(cache, &text.shaped, &layout, &text.paints),
            sources: text.sources.clone(),
            span: text.span,
            objects: EcoVec::new(),
            hooked: false,
            notes: EcoVec::new(),
            trailer: None,
            boxes: EcoVec::new(),
            on_grid: None,
            run_ins: EcoVec::new(),
        };
        for (index, line) in layout.lines.iter().take(fitting).enumerate() {
            set_line(&info, index, line.baseline + above, out);
        }
    }
}

/// A text broken into lines for a box whose content is of the size `room`,
/// and how many of its lines fit there.
fn fitted_lines(
    input: &ParagraphInput<'_>,
    room: Size,
    cache: &Cache,
) -> (Arc<ParagraphLayout>, usize) {
    let slot = LineSlot {
        offset: Abs::zero(),
        width: room.width,
    };
    let layout = cache.layout(input, &[slot], None);
    let from = (layout.lines.first()).map_or(Abs::zero(), |l| l.baseline - l.ascent);
    let slack = Abs::pt(0.01);
    let fitting = layout
        .lines
        .iter()
        .take_while(|l| {
            l.baseline + l.descent - from <= room.height + slack && l.width <= room.width + slack
        })
        .count();
    (layout, fitting)
}

/// The text of the box of a missing image (SPEC §7.2, #1341) for the Office
/// writers, whose programs break it into lines themselves: how much of it
/// layout has room for.
#[derive(Debug, Clone)]
pub struct BoxText {
    shaped: Arc<Shaped>,
    style: ParagraphStyle,
    metrics: EcoVec<SegmentMetrics>,
}

impl BoxText {
    /// The text of a build's paragraph `index`; `None` where it has none.
    pub fn new(
        db: &dyn crate::db::Db,
        build: crate::db::Build<'_>,
        props: &Properties,
        index: usize,
    ) -> Option<Self> {
        let text = crate::text::text(db, build).as_ref()?;
        let paragraph = text.paragraphs.get(index)?;
        let fonts = crate::fonts::fonts(db, build.project(db));
        let input = super::input(paragraph, props, fonts);
        Some(Self {
            shaped: paragraph.shaped.clone(),
            style: input.style,
            metrics: input.segments,
        })
    }

    /// What of it layout shows in a box whose content is of the size
    /// `room`: the text of the lines that fit, how many these are, and how
    /// far apart they stand.
    pub fn fitting(&self, room: Size, cache: &Cache) -> (&str, usize, Abs) {
        let none = ("", 0, Abs::zero());
        if room.width <= Abs::zero() || room.height <= Abs::zero() {
            return none;
        }
        let input = ParagraphInput {
            shaped: &self.shaped,
            style: self.style,
            segments: self.metrics.clone(),
            objects: EcoVec::new(),
            boxes: EcoVec::new(),
        };
        let (layout, count) = fitted_lines(&input, room, cache);
        let lines = &layout.lines[..count];
        let (Some(first), Some(last)) = (lines.first(), lines.last()) else {
            return none;
        };
        let apart = match count {
            1 => Abs::zero(),
            _ => (last.baseline - first.baseline) / (count - 1) as f64,
        };
        let text = self.shaped.text();
        (text.get(..last.content_end).unwrap_or(text), count, apart)
    }
}

/// The paints of a paragraph's segments, `base`, with the hyphens that its
/// lines in `layout` need: an inserted one at a line's end, and the
/// explicit one a line repeats at its start, each in its segment's font.
pub(super) fn paints(
    cache: &Cache,
    shaped: &Shaped,
    layout: &ParagraphLayout,
    base: &EcoVec<SegmentPaint>,
) -> EcoVec<SegmentPaint> {
    let segments = &shaped.paragraph.segments;
    let mut needs: Vec<Vec<char>> = vec![Vec::new(); segments.len()];
    let segment_at = |offset: usize| {
        segments
            .partition_point(|s| s.range.end < offset)
            .min(segments.len().saturating_sub(1))
    };
    let text = shaped.text();
    for line in &layout.lines {
        let mut need = |at: usize, c: char| {
            let list = &mut needs[segment_at(at)];
            if !list.contains(&c) {
                list.push(c);
            }
        };
        if line.hyphen {
            need(line.content_end, '-');
        }
        if line.repeated_hyphen {
            let end = shaped.paragraph.before_anchors(line.range.start);
            if let Some(c) = text[..end].chars().next_back() {
                need(end, c);
            }
        }
    }
    base.iter()
        .enumerate()
        .map(|(i, paint)| SegmentPaint {
            hyphens: needs
                .get(i)
                .into_iter()
                .flatten()
                .filter_map(|&c| {
                    let (glyphs, units) = cache.hyphen(segments.get(i)?, c)?;
                    Some((c, glyphs, units))
                })
                .collect(),
            ..paint.clone()
        })
        .collect()
}

/// The paint of text in a style: its `color`.
pub(super) fn fill(style: &ComputedStyle, props: &Properties) -> Paint {
    match style.value(props, super::builtin(props, "color")) {
        Some(Value::Color(color)) => Paint::Solid(*color),
        _ => Paint::Solid(Color::BLACK),
    }
}

/// A length in font units of a face at a size, as ems.
pub(super) fn em(units: i32, units_per_em: u16) -> Em {
    Em::new(f64::from(units) / f64::from(units_per_em.max(1)))
}

/// Whether an item of a shaped paragraph holds glyphs.
pub(super) fn glyphs(kind: &ItemKind) -> Option<(&EcoVec<Glyph>, u16)> {
    match kind {
        ItemKind::Glyphs {
            glyphs,
            units_per_em,
        } => Some((glyphs, *units_per_em)),
        _ => None,
    }
}

/// The radii of a grid's rounded corners (`border-radius`, SPEC §7.2), in
/// points, fitted to its box as its slices fit them: with a ratio of the
/// shorter side of its box where it stands whole on one page, `height` tall
/// there, and of its width where it is broken across pages, whose slices'
/// heights differ (`None`; D-1630-1).
pub(super) fn grid_radii(grid: &BlockBox, height: Option<Abs>) -> [f64; 4] {
    let width = grid.width.max(Abs::zero());
    let (side, height) = match height {
        Some(height) => {
            let height = height.max(Abs::zero());
            (width.min(height), height.to_pt())
        }
        None => (width, f64::INFINITY),
    };
    let r = grid.radius.map(|r| r.resolve(side).to_pt());
    folio_draw::fit_radii(width.to_pt(), height, r)
}

/// Which of its grid's corners the cell at `place` stands in, top left
/// first, clockwise.
fn grid_corners(layout: &GridLayout, place: &Place) -> [bool; 4] {
    let (top, left) = (place.row == 0, place.column == 0);
    let bottom = place.row + place.rowspan >= layout.rows;
    let right = place.column + place.colspan >= layout.columns.len();
    [top && left, top && right, bottom && right, bottom && left]
}

/// The radii a cell's box takes at the `corners` of its grid it stands in,
/// from the grid's `fitted` radii ([`grid_radii`]): the grid's, less its
/// border and padding on the wider of the corner's two sides, so that the
/// cell's background stays inside the grid's rounded box; none at its
/// other corners.
pub(super) fn grid_cell_radii(
    grid: &BlockBox,
    fitted: &[f64; 4],
    corners: [bool; 4],
) -> [Radius; 4] {
    if grid.radius.iter().all(Radius::is_zero) {
        return [Radius::default(); 4];
    }
    let inset = grid.inset();
    let sides = [
        (inset.left, inset.top),
        (inset.right, inset.top),
        (inset.right, inset.bottom),
        (inset.left, inset.bottom),
    ];
    std::array::from_fn(|i| {
        if corners[i] {
            let (across, down) = sides[i];
            Radius {
                length: (Abs::pt(fitted[i]) - across.max(down)).max(Abs::zero()),
                ratio: Ratio::zero(),
            }
        } else {
            Radius::default()
        }
    })
}

/// A box without spaces, padding, borders or constraints, `width` wide at
/// `x` from the left of the body: the cell of a paragraph that stands in a
/// grid without a block of its own.
fn plain_box(span: Span, x: Abs, width: Abs) -> BlockBox {
    BlockBox {
        span,
        x,
        width,
        space_before: Abs::zero(),
        space_after: Abs::zero(),
        padding: Sides::default(),
        border: Sides::default(),
        background: None,
        radius: Default::default(),
        keep_with_next: false,
        keep_together: false,
        keep_on_spread: false,
        break_cost: Scalar::new(0.0),
        breakable: true,
        break_before: BreakBefore::Auto,
        min_height: Abs::zero(),
        align_content: AlignContent::Start,
        rules: None,
        overlay: false,
        squares: None,
        extend: Default::default(),
        grid_snap: Default::default(),
        grid_align: Default::default(),
        backdrop: None,
        fit: None,
        in_body: false,
        frames: false,
    }
}
