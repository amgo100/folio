//! Layout containers (SPEC §3.3) and the areas of slides (SPEC §11.3), whose
//! blocks are laid out as flows of their own.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::sync::Arc;

use ecow::{EcoString, EcoVec};
use folio_component::{Abs, Location, Value};
use folio_syntax::Span;

use super::super::band::{Band, BandCell, dropped};
use super::super::boundary::{Part, Walk, take_leading, take_trailing};
use super::super::boxes::{area_box, area_of, draws_no_box, emptied, plain_box};
use super::super::heights::{flow_height, region_height};
use super::super::leaf::Leaf;
use super::super::setting::Setting;
use super::super::shared::Caches;
use super::super::slots::seen_through;
use super::super::{CellSource, Flow, Origin};
use super::grid::marks_in;
use super::{Builder, Event, is_trailer};
use crate::hash::Fx;
use crate::layout::container::ContainerLeaf;
use crate::layout::footnote::SKIP;
use crate::layout::master::{BlockBox, BreakBefore, GridSnap, PageMaster, length};
use crate::layout::page::notes_height;
use crate::layout::paragraph::Line;
use crate::pipeline::slides::SlideAreas;
use crate::style::{ComputedStyle, Properties};
use crate::text::{TextBlock, TextFlow};

/// What a layout container opens on (SPEC §3.3): an element's children,
/// with its instance, source and style, or the top-level blocks of a page
/// master's body, with the master's page style (#1120).
pub(super) struct Opened<'a> {
    pub(super) children: &'a [TextFlow],
    pub(super) location: Location,
    pub(super) span: Span,
    pub(super) style: ComputedStyle,
}

impl Builder<'_> {
    /// The layout container the page of master `name` opens for the body
    /// (`None` for the default master), with its trigger's value and the
    /// master's page style, which the container reads (SPEC §3.3, #1120).
    pub(super) fn body_container(
        &self,
        name: Option<&EcoString>,
    ) -> Option<(usize, Value, ComputedStyle)> {
        self.masters
            .iter()
            .find(|(n, ..)| n.as_ref() == name)
            .map(|(_, index, trigger, style)| (*index, trigger.clone(), style.clone()))
    }

    /// The children of `block`, the top-level blocks of the body, whose
    /// master's page opens a container: each run of them that names no
    /// master of its own one leaf of that container, and each that does
    /// a block of its own, as [`Builder::block`] builds it (#1120).
    pub(super) fn body_runs(
        &mut self,
        block: &TextBlock,
        boxed: &Arc<BlockBox>,
        (index, trigger, style): (usize, Value, ComputedStyle),
    ) {
        let names = |child: &TextFlow| match child {
            TextFlow::Block(b) => {
                let own = boxed.child(&b.style, self.cx.props, b.span);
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
                    let child = self.cx.shared.block(child, self.cx.now);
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
    pub(super) fn in_container(&self) -> bool {
        self.stack
            .first()
            .is_some_and(|(_, l)| *l == Location::DETACHED)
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
    pub(super) fn leaves_flow(&self, block: &TextBlock) -> bool {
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
    pub(super) fn slide_areas(&mut self, block: &TextBlock, areas: &Arc<SlideAreas>) {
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
        collect(block, areas, self.cx.props, &mut held);
        let mut cells = EcoVec::new();
        let mut origins = Vec::new();
        let mut marks = Vec::new();
        let mut dropped_breaks = EcoVec::new();
        for (index, (area, blocks)) in areas.areas.iter().zip(&held).enumerate() {
            let boxed = Arc::new(area_box(block.span, area));
            let heights = RefCell::default();
            let mut builder = self.area_builder(&boxed, areas);
            let container = (areas.body() == Some(index))
                .then(|| self.cx.containers.find(&block.style, self.cx.props))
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
                // The container sets the area's blocks, not its flow; those
                // in them that have an area of their own leave them.
                let top = |at: &Location| blocks.iter().any(|b| b.location == *at);
                let others = areas.blocks.iter().filter(|(at, _)| !top(at));
                builder.areas = Some(Arc::new(SlideAreas {
                    areas: areas.areas.clone(),
                    blocks: others.cloned().collect(),
                }));
                builder.container_of(opened, boxed.content(), container, trigger);
            } else {
                if area.name.as_str() == "picture" {
                    builder.smaller = self.smaller_pictures(block, areas, &held, index);
                }
                // What it measures again, it measures with them.
                if builder.smaller.is_some() {
                    builder.cx.heights = &heights;
                }
                builder.area_blocks(&boxed, blocks);
            }
            builder.end_area(boxed);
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
        let band = self.cx.shared.band(band, self.cx.now);
        self.leaf(Leaf::Band(band), Origin::Empty);
    }

    /// A builder for the content of an area of a slide, one of `areas`,
    /// whose box is `boxed`.
    fn area_builder(&self, boxed: &Arc<BlockBox>, areas: &Arc<SlideAreas>) -> Self {
        let mut builder = self.cell_builder();
        builder.areas = Some(areas.clone());
        builder.edged = false;
        builder.stack.push((boxed.clone(), Location::DETACHED));
        builder
            .pending
            .push(Event::Open(boxed.clone(), Location::DETACHED));
        builder
    }

    /// Sets `blocks` in the area whose box is `boxed`.
    fn area_blocks(&mut self, boxed: &Arc<BlockBox>, blocks: &[&TextBlock]) {
        for b in blocks {
            let child = self.child_box(boxed, b);
            let child = self.cx.shared.block(child, self.cx.now);
            self.block(b, child);
        }
    }

    /// Ends the area whose box is `boxed`.
    fn end_area(&mut self, boxed: Arc<BlockBox>) {
        if self.items.is_empty() {
            self.leaf(Leaf::Empty, Origin::Empty);
        }
        self.stack.pop();
        self.pending.push(Event::Close(boxed));
    }

    /// The flow of `blocks` in the area of a slide whose box is `boxed`, on
    /// their own, its pictures as wide as `smaller` says.
    fn area_flow(
        &self,
        boxed: &Arc<BlockBox>,
        areas: &Arc<SlideAreas>,
        blocks: &[&TextBlock],
        smaller: Option<Rc<HashMap<Location, Abs>>>,
    ) -> Flow {
        let (spaces, heights) = (RefCell::default(), RefCell::default());
        let mut builder = Builder {
            smaller,
            ..self.area_builder(boxed, areas)
        };
        builder.cx.spaces = &spaces;
        builder.cx.heights = &heights;
        builder.area_blocks(boxed, blocks);
        builder.end_area(boxed.clone());
        let (mut flow, _, fill) = builder.cell();
        if let Some(fill) = &fill {
            flow.fill(fill);
        }
        flow
    }

    /// The widths that the pictures in the area `at` of the slide `block`
    /// are made, by one ratio, so that it holds them with their captions
    /// (SPEC §11.3, D-2227-1), `held` being the blocks of each of its
    /// `areas`: `None` where they fit; where they would be less than a
    /// quarter of the area's height, as then other content is what is too
    /// tall; and where a layout container sets some of the content, whose
    /// height only the page knows.
    fn smaller_pictures(
        &self,
        block: &TextBlock,
        areas: &Arc<SlideAreas>,
        held: &[Vec<&TextBlock>],
        at: usize,
    ) -> Option<Rc<HashMap<Location, Abs>>> {
        // What lies beside a picture may move as it gets smaller.
        const TRIES: usize = 8;
        // The room, in points, that is left below pictures made smaller.
        const SLACK: f64 = 0.01;
        let boxed = |area: usize| Arc::new(area_box(block.span, &areas.areas[area]));
        let own = boxed(at);
        let flow = self.area_flow(&own, areas, &held[at], None);
        let mut widths = HashMap::new();
        if !pictures(&flow, &mut widths) || widths.is_empty() {
            return None;
        }
        let rect = areas.areas[at].rect;
        let master = (self.stack.iter().rev()).find_map(|(b, _)| match &b.break_before {
            BreakBefore::Named(name) => Some(name),
            _ => None,
        });
        let master = (self.cx.pages.iter())
            .find(|(name, _)| name.as_ref() == master)
            .map(|(_, style)| PageMaster::of(style, self.cx.props));
        let mut room = rect.size.height;
        // The notes at the slide's foot take their room first.
        if !self.cx.text.notes.is_empty()
            && let Some(master) = &master
        {
            let of_area = |i: usize| match i == at {
                true => notes_height(&flow),
                false => notes_height(&self.area_flow(&boxed(i), areas, &held[i], None)),
            };
            let notes = (0..held.len()).map(of_area);
            let notes = notes.filter(|h| *h > Abs::zero());
            // Each counts the separator above them.
            let notes = notes.reduce(|a, b| a + b - SKIP).unwrap_or_default();
            room = room.min(master.body.size.height - notes - rect.origin.y);
        }
        // On a baseline grid each leaf may move down to its next line.
        if let Some(grid) = master.and_then(|master| master.grid) {
            room -= grid.step * flow.items.len() as f64;
        }
        let mut flow = flow;
        let mut part = 1.0;
        // The try before this one, and how much too tall it was.
        let mut before: Option<(f64, f64)> = None;
        for _ in 0..TRIES {
            // An area starts and ends as a page does (D-1977-1).
            let start = |how| flow.boundary(0).walk(how, |_, _| {});
            let end = |how| flow.end.walk(how, |_, _| {});
            let dropped =
                start(Walk::Start) - start(Walk::Top) + end(Walk::End) - end(Walk::Bottom);
            let over = flow_height(&flow) - dropped - room;
            let made = |part: f64| {
                let made = widths.iter().map(|(at, width)| (*at, *width * part));
                Rc::new(made.collect::<HashMap<_, _>>())
            };
            // One that fits but for rounding fits, as for the page.
            if over.to_pt() <= 1e-6 {
                return (part < 1.0).then(|| made(part));
            }
            let height = pictures_height(&flow, &widths);
            let left = height - over;
            if left < rect.size.height / 4.0 {
                return None;
            }
            // The labels of a drawing keep their size, so its height is no
            // multiple of its width: two tries tell how they go together.
            let (tried, over) = (part, over.to_pt());
            let slope = match before {
                Some((p, o)) if o > over && p > part => (o - over) / (p - part),
                _ => height.to_pt() / part,
            };
            part -= (over + SLACK) / slope;
            if part <= 0.0 {
                return None;
            }
            before = Some((tried, over));
            flow = self.area_flow(&own, areas, &held[at], Some(made(part)));
        }
        None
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
            let plain = seen_through(self.cx.containers, self.cx.props, index, b, parent);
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
    pub(super) fn container(
        &mut self,
        block: &TextBlock,
        boxed: &BlockBox,
        index: usize,
        trigger: Value,
    ) {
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
    pub(super) fn container_of(
        &mut self,
        opened: Opened<'_>,
        (x, width): (Abs, Abs),
        index: usize,
        trigger: Value,
    ) {
        let block = &opened;
        let mut builder = Builder {
            outer: self.open_insets(),
            around: self.held_around(),
            in_note: self.in_note,
            in_cell: self.in_cell,
            floats: self.floats,
            columns: true,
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
            areas: self.areas.clone(),
            ..self.nested()
        };
        // Inside the columns of an outer set, the region is as much
        // narrower as they are. A set that `extend` widens on a page is
        // counted at the columns of its unwidened box.
        let outer = self.narrower.min(width);
        let narrower = self
            .cx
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
            let column = (self.cx.containers)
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
            .cx
            .shared
            .block(Arc::new(plain_box(block.span, x, width)), self.cx.now);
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
                    let child = self.cx.shared.block(child, self.cx.now);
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
        leaf.measured = self.cx.containers.measures_only();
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
                None => (&[][..], length(&block.style, self.cx.props, "font-size")),
            };
            let on = over.set(snap, top, metrics, size);
            if on.grid.is_some() {
                leaf.height = on.whole(leaf.height);
            }
            leaf.over = Some(on);
            let caches = Caches {
                cache: self.cx.cache,
                shared: self.cx.shared,
                now: self.cx.now,
                containers: self.cx.containers,
            };
            // Its notes go to the foot of the page, but in a cell or a note.
            let notes = !self.in_cell && !self.in_note;
            let alone = crate::layout::page::alone_height(&leaf, caches, notes);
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
}

/// How tall the pictures of `flow` whose element instances are in `widths`
/// are, one below the other: the tallest of each line, and of the cells of a
/// row. One made smaller no longer follows its line.
fn pictures_height(flow: &Flow, widths: &HashMap<Location, Abs>) -> Abs {
    let of_leaf = |leaf: &Leaf| match leaf {
        Leaf::Paragraph(p) => {
            let of_line = |line: &Line| {
                (p.objects.iter())
                    .filter(|o| widths.contains_key(&o.location) && line.range.contains(&o.at))
                    .filter_map(|o| o.metrics)
                    .map(|m| m.ascent + m.descent)
                    .fold(Abs::zero(), Abs::max)
            };
            (p.layout.lines.iter()).fold(Abs::zero(), |sum, line| sum + of_line(line))
        }
        Leaf::Band(band) => (band.cells.iter())
            .map(|cell| pictures_height(&cell.flow, widths))
            .fold(Abs::zero(), Abs::max),
        Leaf::Empty | Leaf::Box(_) | Leaf::Container(_) => Abs::zero(),
    };
    (flow.items.iter()).fold(Abs::zero(), |sum, item| sum + of_leaf(&item.leaf))
}

/// Records the widths of the pictures of `flow` that can be made smaller, by
/// their element instances. Whether no layout container sets any of it.
fn pictures(flow: &Flow, out: &mut HashMap<Location, Abs>) -> bool {
    flow.items.iter().all(|item| match &item.leaf {
        Leaf::Paragraph(p) => {
            for object in p.objects.iter().filter(|o| o.follows_line()) {
                if let Some(metrics) = object.metrics {
                    out.insert(object.location, metrics.width);
                }
            }
            true
        }
        Leaf::Band(band) => band.cells.iter().all(|cell| pictures(&cell.flow, out)),
        Leaf::Container(_) => false,
        Leaf::Empty | Leaf::Box(_) => true,
    })
}
