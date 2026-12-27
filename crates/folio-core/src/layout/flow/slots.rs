//! The slots of a build's paragraphs (SPEC §7.4): how wide each one's lines
//! and each display are, with the build's grids laid out.

use std::collections::HashMap;
use std::sync::Arc;

use folio_component::{Abs, Location, Value};

use super::boxes::{area_box, area_of, child_box, draws_no_box, for_page};
use crate::layout::container::Containers;
use crate::layout::grid::{GridLayout, Measurer};
use crate::layout::master::{BlockBox, BreakBefore};
use crate::layout::paragraph::LineSlot;
use crate::pipeline::slides::SlideAreas;
use crate::style::{ComputedStyle, Properties};
use crate::text::{TableRole, TextBlock, TextFlow, TextMath};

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
pub(in crate::layout) fn slots(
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
pub(in crate::layout) fn slots_with(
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
pub(super) struct SlotWalk<'a, 'm, 'p> {
    pub(super) props: &'a Properties,
    pub(super) pictures: &'a [Location],
    pub(super) displays: HashMap<Location, usize>,
    pub(super) slots: Vec<LineSlot>,
    pub(super) widths: Vec<(usize, Abs)>,
    pub(super) measurer: Option<&'m mut Measurer<'p>>,
    pub(super) grids: Vec<GridLayout>,
    pub(super) areas: Option<&'a SlideAreas>,
    /// The regions of the slide's container in the area `body`, which it
    /// opens there (D-1640-1), with the area's index.
    pub(super) text_area: Option<(usize, RegionContent)>,
    pub(super) width: Abs,
    pub(super) containers: &'a Containers,
    pub(super) regions: GridRegions,
    pub(super) top: &'a TextBlock,
}

/// How a block stands in a region of a layout container that is narrower
/// than its box in the flow's body: the grids in it are sized there.
pub(super) struct InRegion {
    /// Its box there.
    boxed: Arc<BlockBox>,
    /// The box `align-box: body` stands for there ([`frames`](super::boxes::frames)).
    body: (Abs, Abs),
    /// The container, with the whole width it sets a block across its
    /// regions at, for a block that it sees (#1197).
    sees: Option<(usize, (Abs, Abs))>,
}

/// The content of a block in the regions of a layout container, for the
/// blocks in it ([`InRegion`]).
#[derive(Copy, Clone)]
pub(super) struct RegionContent {
    content: (Abs, Abs),
    body: (Abs, Abs),
    sees: Option<(usize, (Abs, Abs))>,
}

impl<'a> SlotWalk<'a, '_, '_> {
    /// `body` is the box `align-box: body` stands for ([`frames`](super::boxes::frames)), and
    /// `paged` whether a block here that names a page master starts its
    /// pages, as one in a cell, a float, a note or a container does not.
    /// `region` is how the block stands in a container's narrower region,
    /// where it is in one.
    pub(super) fn walk(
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
    /// page's container (`Builder::body_runs`).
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

/// Whether a layout container, `index`, looks through `block`, in a block
/// of `parent`, at the blocks it holds (#1197): it draws no box of its own,
/// sets none of the container's component's properties and holds blocks.
pub(super) fn seen_through(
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
