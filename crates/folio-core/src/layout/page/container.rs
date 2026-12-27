//! Laying out a layout container's leaf in a region (SPEC §3.3): the
//! container is called with the space left on the page, and lays its child
//! flow out through the core's [`LayoutCx`], which breaks the child flow as
//! the page builder breaks a page.

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{
    Abs, BlockPeek, ChildFlow, ContainerResult, ContainerState, FloatEdge, FlowPiece, FlowPosition,
    FlowStretch, Fragment, FragmentItem, IntrinsicSizes, LayoutCx, Point, Regions, Size, Value,
};
use folio_syntax::Span;

use std::sync::Arc;

use super::super::container::{ContainerLeaf, ContainerRead, Containers};
use super::super::flow::{Caches, Float, Flow, Item, Leaf, Level, Note};
use super::super::footnote::{Carried, NOTE_SPLIT, item_notes};
use super::super::master::BaselineGrid;
use super::super::overlay::SetOver;
use super::PageLine;
use super::floats::{Edges, Limits, Waiting};
use super::run::{PageRequest, Taller, layout_page};
use super::{CellAt, Reports, State};

/// The data of a [`ContainerState`] that the core gives a container that
/// failed to place anything in a fresh region: the core lays the rest of
/// its flow out itself, as one column, from the state's only position.
const FALLBACK: i64 = i64::MIN;

/// A container's part in a region.
#[derive(Debug, Clone)]
pub(in crate::layout) struct Laid {
    /// What it places, as wide as the element's content box in the region.
    pub(in crate::layout) fragment: Fragment,
    /// Where it continues in the next region, where it breaks.
    pub(in crate::layout) resume: Option<ContainerState>,
    /// The leaves of the child flow it places, wholly or in part, in order:
    /// where the blocks in it are placed (`place`).
    pub(in crate::layout) items: EcoVec<usize>,
    /// For each layout container nested in the child flow that it places
    /// a part of, the path to it, its leaf of the child flow and those of
    /// the containers it is nested in, and the leaves of its own child
    /// flow it places (#1185).
    pub(in crate::layout) nested: EcoVec<(EcoVec<usize>, EcoVec<usize>)>,
    /// What to report: the source of each problem and what it is.
    pub(in crate::layout) reports: EcoVec<(Span, EcoString)>,
    /// What its regions report of what they set.
    pub(in crate::layout) reported: Reports,
    /// Where in the child flow its part starts and where it ends: the
    /// footnotes anchored between them are its (SPEC §7.8).
    pub(in crate::layout) from: State,
    pub(in crate::layout) to: State,
    /// Whether its footnotes go to the foot of the page, rather than to
    /// the foot of the regions it filled, where they are set already.
    pub(in crate::layout) page_notes: bool,
    /// The baselines of the lines of text of the child flow it places,
    /// from the top of its fragment, in order (`Page::baselines`, SPEC
    /// §7.3): those of the parts the core laid out that the container's
    /// fragment holds.
    pub(in crate::layout) baselines: EcoVec<Abs>,
    /// The floats of the child flow it places that it hands back to the
    /// page builder (SPEC §3.3, D-1121-1), each with how far below the top
    /// of its fragment it left the child flow.
    pub(in crate::layout) floats: EcoVec<(Arc<Float>, Abs)>,
    /// The margin notes anchored in the child flow it places, each with
    /// the heights of its anchor line from the top of its fragment, which the
    /// page's margin column sets (SPEC §3.3, §7.6).
    pub(in crate::layout) margin: EcoVec<(Arc<Note>, Level)>,
    /// The lines of the child flow it places, each its leaf of the child
    /// flow, its line and the path into a band's cell, in the order the
    /// container's fragment holds them (`Page::lines`).
    pub(in crate::layout) lines: EcoVec<PageLine>,
    /// The part of the child flow its layout read, which the page cache
    /// compares (#1195); `None` where it read the whole flow.
    pub(in crate::layout) read: Option<ContainerRead>,
    /// Whether notes at the foot of its regions did not fit there.
    pub(in crate::layout) notes_left: bool,
}

/// Lays out `leaf` from `resume` (its start when `None`) in a region
/// `width` wide with `room` left in it and fresh regions `full` high after
/// it; `must` for a fresh region, which the container must place something
/// in. `Err` where nothing fits in a region that is not fresh, with what
/// the container read of its child flow to find that: the leaf moves to
/// the next. A container that places nothing in a fresh region,
/// or breaks without moving on, is a conformance failure: the core lays its
/// flow out itself from there, so that layout always ends (SPEC §3.3).
/// With `grid`, the page's baseline grid as it stands from the region's
/// top, the child flow's lines snap to it, and the notes set in its
/// regions to `note_grid`, the page's grid of notes (SPEC §7.3). `top`
/// where the leaf starts a page whose top drops the spaces before it (any
/// page but the document's first as it starts the flow): the child flow's
/// start drops the spaces before its first leaf there too. `limits` is
/// what the page's master gives floats, which the floats placed in the
/// container's regions keep to, and `body` how tall the page's body is.
#[allow(clippy::too_many_arguments)]
pub(in crate::layout) fn lay_container(
    leaf: &ContainerLeaf,
    caches: Caches<'_>,
    width: Abs,
    room: Abs,
    full: Abs,
    body: Abs,
    must: bool,
    resume: Option<&ContainerState>,
    page_notes: bool,
    top: bool,
    limits: Limits,
    grid: Option<BaselineGrid>,
    note_grid: Option<Abs>,
) -> Result<Laid, ContainerRead> {
    let len = leaf.flow.items.len();
    let from = resume
        .and_then(|s| earliest(s, &leaf.flow))
        .map_or(State::START, |p| decode(&p, len));
    let laid = lay_from(
        leaf, caches, width, room, full, body, must, resume, page_notes, top, limits, grid,
        note_grid,
    )?;
    let to = laid
        .resume
        .as_ref()
        .and_then(|s| earliest(s, &leaf.flow))
        .map_or(State::end(len), |p| decode(&p, len));
    // A state that holds no position the core can read: the part is the
    // leaves the child flow placed.
    let unread =
        |state: Option<&ContainerState>| state.is_some_and(|s| earliest(s, &leaf.flow).is_none());
    let from = match laid.items.first() {
        Some(&first) if unread(resume) => State {
            item: first,
            ..State::START
        },
        _ => from,
    };
    let to = match laid.items.last() {
        Some(&last) if unread(laid.resume.as_ref()) => State::end(last + 1),
        _ => to,
    };
    // A part that ends the flow depends on where the flow ends, and one
    // whose notes go to the page on the notes of the leaves from where it
    // starts to where it ends (SPEC §7.8).
    let read = laid.read.map(|mut read| {
        if laid.resume.is_none() || to.item >= len {
            read.end = true;
        }
        if laid.page_notes {
            read.touch(from.item.min(len), (to.item + 1).min(len));
        }
        read
    });
    Ok(Laid {
        from,
        to,
        read,
        ..laid
    })
}

/// [`lay_container`], without where its part starts and ends.
#[allow(clippy::too_many_arguments)]
fn lay_from(
    leaf: &ContainerLeaf,
    caches: Caches<'_>,
    width: Abs,
    room: Abs,
    full: Abs,
    body: Abs,
    must: bool,
    resume: Option<&ContainerState>,
    page_notes: bool,
    top: bool,
    limits: Limits,
    grid: Option<BaselineGrid>,
    note_grid: Option<Abs>,
) -> Result<Laid, ContainerRead> {
    let containers = caches.containers;
    let mut cx = Cx {
        leaf,
        caches,
        containers,
        reports: EcoVec::new(),
        in_regions: !page_notes,
        top,
        limits,
        body,
        columns: false,
        edges: Some(Edges::default()),
        grid,
        note_grid,
        pieces: Vec::new(),
        read: ContainerRead::NONE,
    };
    // Where the container stood, with the floats and the rests of notes
    // waiting there, which a position names by their anchors.
    for position in resume.iter().flat_map(|s| s.positions.iter()) {
        cx.touch_place(&decode_with(position, &leaf.flow));
    }
    let flow = ChildFlow::new(leaf.location, leaf.trigger.clone(), 0);
    let room = room.max(Abs::zero());
    let size = Size::new(width, room);
    if let Some(state) = resume.filter(|s| s.data.as_slice() == [FALLBACK]) {
        let from = state.positions.first();
        return Ok(fallback(cx, &flow, from, size));
    }
    let Some(container) = containers.get(leaf.index) else {
        // A container its component does not give: laid out as one column.
        let from = resume.and_then(|s| earliest(s, &leaf.flow));
        return Ok(fallback(cx, &flow, from.as_ref(), size));
    };
    let regions = match grid {
        Some(grid) => Regions::new(size, full, must).with_grid(grid.step, grid.offset),
        None => Regions::new(size, full, must),
    };
    // The floats of the child flow stand in the areas the container
    // offers, at the top or foot of its regions; the rest go back to the
    // page builder (D-1121-1).
    let mut edges = Edges::default();
    for area in container.float_areas(&flow, &regions, &cx) {
        match area.edge {
            FloatEdge::Top => edges.top = true,
            FloatEdge::Bottom => edges.bottom = true,
            _ => {}
        }
    }
    cx.edges = Some(edges);
    cx.columns = true;
    let result = container.layout(&flow, &regions, resume, &mut cx);
    let laid = match result {
        ContainerResult::Done(fragment) => Some((fragment, None)),
        ContainerResult::Break {
            fragment,
            resume: next,
        } if !must || Some(&next) != resume => Some((fragment, Some(next))),
        _ => None,
    };
    match laid {
        Some((fragment, resume)) => Ok(cx.finish(fragment, resume)),
        None if !must => Err(cx.read),
        None => {
            // Nothing placed, or no progress, in a fresh region: the core
            // continues from the earliest place the container stood at,
            // or from the start.
            let from = resume.and_then(|s| earliest(s, &leaf.flow));
            let name = containers.name(leaf.index);
            let cx = Cx {
                pieces: Vec::new(),
                reports: EcoVec::from([(
                    leaf.span,
                    eco_format!(
                        "the layout container `{name}` placed nothing on a fresh page; its \
                         content is set as one column from there"
                    ),
                )]),
                columns: false,
                ..cx
            };
            Ok(fallback(cx, &flow, from.as_ref(), size))
        }
    }
}

/// The whole of `leaf` in one region `width` wide, as tall as its content
/// set as one column, where it is not set on the page itself: in a table
/// cell or a note, or to know how tall it is.
/// `page_notes` where its notes go to the foot of the page, not into it,
/// and `top` where its start drops the spaces before its first leaf, and
/// `grid`, the baseline grid from its top, as in [`lay_container`]; one
/// over the lines of a space keeps to theirs. The notes in it stand whole
/// under their columns where that makes it no taller than `most`, the
/// page's body; else they go on from column to column (D-2017-1).
pub(in crate::layout) fn lay_alone(
    leaf: &ContainerLeaf,
    caches: Caches<'_>,
    width: Abs,
    page_notes: bool,
    top: bool,
    grid: Option<BaselineGrid>,
    most: Abs,
) -> Laid {
    let grid = leaf.over.map_or(grid, |over| over.grid);
    // On a slide's grid, as tall as it is there; over the lines of a space,
    // its lines may stand further apart.
    let on_grid = grid.filter(|_| leaf.over.is_none());
    let height = match on_grid {
        Some(_) => {
            let column = lay_column(leaf, caches, width, Abs::inf(), true, top, grid);
            column.fragment.size.height
        }
        None => {
            let spread = |over: SetOver| over.spread(line_count(&leaf.flow));
            leaf.height + leaf.over.map_or(Abs::zero(), spread)
        }
    };
    let mut room = height + Abs::pt(1.0);
    let lay = |room: Abs| {
        lay_container(
            leaf,
            caches,
            width,
            room,
            room,
            most,
            true,
            None,
            page_notes,
            top,
            Limits::DEFAULT,
            grid,
            None,
        )
        .ok()
        .filter(|laid| laid.resume.is_none())
    };
    // The child flow's height leaves out the notes set at a region's foot:
    // where they find no room beside its content, it takes theirs too.
    let whole_in = |laid: &Option<Laid>| laid.as_ref().is_some_and(|laid| !laid.notes_left);
    let mut laid = lay(room);
    let mut notes = Abs::zero();
    if !whole_in(&laid) {
        notes = notes_height(&leaf.flow);
        if notes > Abs::zero() {
            room += notes;
            laid = lay(room).or(laid);
        }
    }
    // The grid may move each line, and each part of the container, by a step
    // more than in one column, and the notes are taller in a region narrower
    // than the body (D-1988-1). Only as much as it needs: notes stand at the
    // region's foot, and a set filled in order fills its first column first.
    let step = match on_grid {
        Some(grid) => grid.step,
        None => notes / 8.0,
    };
    if step > Abs::zero() && !whole_in(&laid) {
        let lines = on_grid.map_or(0, |_| 2 * line_count(&leaf.flow) + 1);
        let taller = (notes.to_pt() * NARROWEST / step.to_pt()).ceil() as usize;
        let last = lines.max(taller);
        let (mut short, mut steps) = (0, 1);
        loop {
            let more = lay(room + step * steps as f64);
            let fits = whole_in(&more);
            laid = more.or(laid);
            if fits || steps == last {
                break;
            }
            short = steps;
            steps = (steps * 2).min(last);
        }
        // The least of the steps between that holds it.
        while whole_in(&laid) && steps - short > 1 {
            let middle = short + (steps - short) / 2;
            let less = lay(room + step * middle as f64);
            if whole_in(&less) {
                (laid, steps) = (less, middle);
            } else {
                short = middle;
            }
        }
    }
    // Taller than the page with its notes whole: split, in the least of ever
    // taller regions that holds it so.
    let height = |laid: &Option<Laid>| {
        let height = laid.as_ref().map(|laid| laid.fragment.size.height);
        height.unwrap_or(Abs::inf())
    };
    if notes > Abs::zero() && most > Abs::zero() && height(&laid) > most {
        let mut room = most;
        for _ in 0..MAX_TALLER {
            if room >= height(&laid) {
                break;
            }
            let split = lay(room);
            if split.is_some() {
                laid = split;
                break;
            }
            room = room * 1.25;
        }
    }
    let laid = laid
        // Its room is the height of the whole child flow.
        .map(|laid| Laid { read: None, ..laid })
        .unwrap_or_else(|| lay_whole(leaf, caches, width, top, grid));
    whole(laid, leaf.over.filter(|_| leaf.alone.is_some()))
}

/// How many times as tall as at the width of the body [`lay_alone`] expects
/// the notes of a narrow region to be at most.
const NARROWEST: f64 = 16.0;

/// How many lines of text `flow` has, a leaf that is no paragraph counted
/// as one, and the leaves of a layout container in it one by one.
fn line_count(flow: &Flow) -> usize {
    let lines = |item: &Item| match &item.leaf {
        Leaf::Paragraph(info) => info.layout.lines.len(),
        Leaf::Container(leaf) => 1 + line_count(&leaf.flow),
        _ => 1,
    };
    flow.items.iter().map(lines).sum()
}

/// How tall the notes anchored in the paragraphs of `flow` are at the
/// width of the body, those in its tables and layout containers among
/// them, with the separator above them; zero where there are none. A
/// container in a table's cell holds its own, as part of its height.
fn notes_height(flow: &Flow) -> Abs {
    fn add(flow: &Flow, in_cell: bool, height: &mut Abs) {
        for item in &flow.items {
            match &item.leaf {
                Leaf::Paragraph(info) => {
                    for anchor in &info.notes {
                        *height += super::super::flow::flow_height(&anchor.note.flow);
                    }
                }
                Leaf::Band(band) => {
                    for cell in &band.cells {
                        add(&cell.flow, true, height);
                    }
                }
                Leaf::Container(leaf) if !in_cell => add(&leaf.flow, false, height),
                _ => {}
            }
        }
    }
    let mut height = Abs::zero();
    add(flow, false, &mut height);
    if height > Abs::zero() {
        height += super::super::footnote::SKIP;
    }
    height
}

/// How tall `leaf`, over the lines of a space, is laid out alone at the
/// width it has in its flow, ending on a line where it has a grid.
pub(in crate::layout) fn alone_height(
    leaf: &ContainerLeaf,
    caches: Caches<'_>,
    page_notes: bool,
) -> Abs {
    let laid = lay_alone(
        leaf,
        caches,
        leaf.width,
        page_notes,
        false,
        None,
        Abs::inf(),
    );
    let over = leaf.over.filter(|over| over.grid.is_some());
    whole(laid, over).fragment.size.height
}

/// `laid`, a part of a container, ending on a line of the space it lies
/// `over`, where it lies over any (SPEC §6.3).
pub(super) fn whole(mut laid: Laid, over: Option<SetOver>) -> Laid {
    if let Some(over) = over {
        let height = &mut laid.fragment.size.height;
        *height = over.whole(*height);
    }
    laid
}

/// The whole of `leaf` as one column `width` wide, without its container:
/// how a container is set inside a table cell or a note, whose flows are
/// read whole, when the container does not fit it in one region as tall
/// as its content set as one column. Its notes stand below its content.
fn lay_whole(
    leaf: &ContainerLeaf,
    caches: Caches<'_>,
    width: Abs,
    top: bool,
    grid: Option<BaselineGrid>,
) -> Laid {
    let lay = |height| lay_column(leaf, caches, width, height, false, top, grid);
    let mut laid = lay(Abs::inf());
    // Notes stand at the foot of the region, which one without an end lacks:
    // in the lowest of regions ever taller that holds all of it.
    if !laid.fragment.size.height.is_finite() {
        let content = lay_column(leaf, caches, width, Abs::inf(), true, top, grid);
        let content = content.fragment.size.height;
        let mut more = notes_height(&leaf.flow) + Abs::pt(1.0);
        for _ in 0..MAX_TALLER {
            laid = lay(content + more);
            if laid.resume.is_none() && !laid.notes_left {
                break;
            }
            more = more * 2.0;
        }
    }
    laid.resume = None;
    laid.read = None;
    laid
}

/// How many regions, each with twice the room for notes of the one before,
/// [`lay_whole`] tries at most.
const MAX_TALLER: usize = 24;

/// `leaf` as one column `width` wide in a region `height` tall, without its
/// container. Its notes stand at the region's foot, or are left out of it
/// with `page_notes`.
fn lay_column(
    leaf: &ContainerLeaf,
    caches: Caches<'_>,
    width: Abs,
    height: Abs,
    page_notes: bool,
    top: bool,
    grid: Option<BaselineGrid>,
) -> Laid {
    let cx = Cx {
        leaf,
        caches,
        containers: caches.containers,
        reports: EcoVec::new(),
        in_regions: !page_notes,
        top,
        limits: Limits::DEFAULT,
        body: Abs::inf(),
        columns: false,
        edges: None,
        grid,
        note_grid: None,
        pieces: Vec::new(),
        read: ContainerRead::NONE,
    };
    let flow = ChildFlow::new(leaf.location, leaf.trigger.clone(), 0);
    fallback(cx, &flow, None, Size::new(width, height))
}

/// The earliest place in the child flow that a container's state holds,
/// of the positions the core gave it, with the floats and the rests of notes
/// that wait in any of them; `None` for the start where it holds none the
/// core can read.
fn earliest(state: &ContainerState, flow: &Flow) -> Option<FlowPosition> {
    let len = flow.items.len();
    let mut read: Vec<Place> = (state.positions.iter())
        .filter(|p| decode_from(&mut p.code.iter().copied()).is_some())
        .map(|p| decode_with(p, flow))
        .collect();
    read.sort_by_key(|p| (p.state.item, p.state.line));
    let mut read = read.into_iter();
    let mut place = read.next()?;
    let first = place.state.clone();
    // What waits at the earliest place waits there. Of what waits at a later
    // one, only the floats and notes anchored before the earliest, or at its
    // leaf where it stands inside that leaf, do: the flow meets the others
    // again from it, and they would be placed twice (#1185). At the flow's
    // end, all still wait.
    let inside = first.line > 0 || !first.band.is_empty() || first.container.is_some();
    let met = |at: Option<(usize, usize)>| {
        first.item >= len
            || at.is_some_and(|(item, _)| item < first.item || item == first.item && inside)
    };
    for later in read {
        for w in later.waiting {
            let known = (place.waiting.iter()).any(|v| Arc::ptr_eq(&v.float, &w.float));
            if !known && met(float_index(flow, &w.float)) {
                place.waiting.push(w);
            }
        }
        for n in later.notes {
            let known = (place.notes.iter()).any(|m| Arc::ptr_eq(&m.note, &n.note));
            if !known && met(note_index(flow, &n.note, first.item)) {
                place.notes.push(n);
            }
        }
    }
    // The end of the flow counts where floats or notes still wait for a
    // region.
    let waits = !place.waiting.is_empty() || !place.notes.is_empty();
    (first.item < len || first.item == len && waits).then(|| encode_with(&place, flow))
}

/// The core's layout of a container's flow from `from` as one column in a
/// region of `size`, taking at least its first line or block.
fn fallback(mut cx: Cx<'_>, flow: &ChildFlow, from: Option<&FlowPosition>, size: Size) -> Laid {
    let piece = cx.flow_into(flow, from, size, true);
    let resume = piece
        .next
        .map(|next| ContainerState::new(EcoVec::from([next]), EcoVec::from([FALLBACK])));
    cx.finish(piece.fragment, resume)
}

/// The core's services to a container laying out one leaf.
struct Cx<'a> {
    leaf: &'a ContainerLeaf,
    caches: Caches<'a>,
    containers: &'a Containers,
    /// What to report beside what its parts of the child flow report.
    reports: EcoVec<(Span, EcoString)>,
    /// Whether the footnotes of the child flow are set at the foot of each
    /// region it fills, rather than at the foot of the page.
    in_regions: bool,
    /// Whether the child flow's start drops the spaces before its first
    /// leaf, as the top of the page the container's leaf starts does.
    top: bool,
    /// What the page's master gives floats, which its regions' floats keep
    /// to (SPEC §7.5).
    limits: Limits,
    /// How tall the page's body is, whatever is left of it.
    body: Abs,
    /// Whether the container arranges the child flow's regions, so that a
    /// column break ends one: not where the core sets the flow as one
    /// column itself (SPEC §3.3, §13.2).
    columns: bool,
    /// The float areas the container offers in its regions, `None` where
    /// the child flow's floats stay in it (SPEC §3.3, D-1121-1).
    edges: Option<Edges>,
    /// The page's baseline grid, from the top of the regions (SPEC §7.3).
    grid: Option<BaselineGrid>,
    /// The page's grid of notes, which the notes set in its regions stand
    /// on (SPEC §7.3).
    note_grid: Option<Abs>,
    /// The parts of the child flow laid out so far, each with what it
    /// holds from its top.
    pieces: Vec<(Fragment, PieceMarks)>,
    /// The part of the child flow read so far (#1195).
    read: ContainerRead,
}

/// What a part of a child flow holds, from its top: the baselines of its
/// lines of text, the floats it hands back to the page builder, and its
/// margin notes with the heights of their anchor lines; and what laying it
/// out found. A container may lay out parts that it does not place, to
/// measure them, so only the parts its fragment holds count.
#[derive(Debug, Clone, Default)]
struct PieceMarks {
    /// The leaves of the child flow it places, wholly or in part.
    items: EcoVec<usize>,
    /// What the containers nested in it place, as [`Laid::nested`] holds
    /// it.
    nested: EcoVec<(EcoVec<usize>, EcoVec<usize>)>,
    /// What to report.
    reports: EcoVec<(Span, EcoString)>,
    /// As [`Laid::reported`].
    reported: Reports,
    /// The rests of notes it starts with, and those it leaves for the
    /// region after it (D-2017-1).
    started: EcoVec<Carried>,
    carried: EcoVec<Carried>,
    /// Whether any notes did not fit in it: carried past it, or taller than
    /// it.
    notes_left: bool,
    baselines: EcoVec<Abs>,
    floats: EcoVec<(Arc<Float>, Abs)>,
    margin: EcoVec<(Arc<Note>, Level)>,
    lines: EcoVec<PageLine>,
}

impl Cx<'_> {
    /// The container's part, with what its child flow's layout found.
    fn finish(mut self, fragment: Fragment, resume: Option<ContainerState>) -> Laid {
        let mut marks = PieceMarks::default();
        piece_marks(&fragment, Abs::zero(), &self.pieces, &mut marks);
        self.reports.extend(marks.reports);
        // The rest of a note that no part it places goes on with, and that
        // does not wait where it continues.
        let waiting: Vec<Carried> = (resume.iter())
            .flat_map(|s| s.positions.iter())
            .flat_map(|p| decode_with(p, &self.leaf.flow).notes)
            .collect();
        let goes_on = |n: &Carried| waiting.contains(n) || marks.started.contains(n);
        if !marks.carried.iter().all(goes_on) {
            let name = self.containers.name(self.leaf.index);
            self.reports.push((
                self.leaf.span,
                eco_format!(
                    "a footnote inside the layout container `{name}` does not fit in its \
                     region, and what does not fit is left out: the container does not go on \
                     with it in another region"
                ),
            ));
        }
        let mut items: Vec<usize> = marks.items.into_iter().collect();
        items.sort_unstable();
        items.dedup();
        let len = self.leaf.flow.items.len();
        let mut baselines: Vec<Abs> = marks.baselines.into_iter().collect();
        baselines.sort_by(|a, b| a.to_pt().total_cmp(&b.to_pt()));
        baselines.dedup_by(|a, b| (a.to_pt() - b.to_pt()).abs() <= 1e-6);
        Laid {
            baselines: baselines.into_iter().collect(),
            floats: marks.floats,
            margin: marks.margin,
            lines: marks.lines,
            fragment,
            resume,
            items: items.into_iter().collect(),
            nested: marks.nested,
            reports: self.reports,
            reported: marks.reported,
            from: State::START,
            to: State::end(len),
            page_notes: !self.in_regions,
            read: Some(self.read),
            notes_left: marks.notes_left,
        }
    }
}

impl Cx<'_> {
    /// Reads where `place` stands and the anchors of the floats and notes
    /// that wait there.
    fn touch_place(&mut self, place: &Place) {
        let flow = &self.leaf.flow;
        let len = flow.items.len();
        let state = &place.state;
        self.touch_item(state.item);
        let floats = (place.waiting.iter()).map(|w| float_index(flow, &w.float));
        let notes = (place.notes.iter()).map(|n| note_index(flow, &n.note, state.item));
        for at in floats.chain(notes) {
            match at {
                Some((item, _)) => self.touch_item(item),
                None => self.read.end = true,
            }
        }
        if state.item >= len {
            self.read.end = true;
        }
    }

    /// Reads leaf `item`, or the flow's end past its last.
    fn touch_item(&mut self, item: usize) {
        if item < self.leaf.flow.items.len() {
            self.read.touch(item, item + 1);
        } else {
            self.read.end = true;
        }
    }

    /// Reads which block a container sees leaf `item` is in, and where it
    /// ends, as the look-ahead tells: the blocks from that block's start,
    /// or from the flow's start before the first, to the next block's
    /// start, or the flow's length after the last.
    fn touch_block(&mut self, item: usize) {
        let blocks = &self.leaf.blocks;
        let i = self.block_of(item);
        let lo = i.map_or(0, |i| blocks[i].0);
        match blocks.get(i.map_or(0, |i| i + 1)) {
            Some((next, ..)) => self.read.touch_peek(lo, next + 1),
            // The last block, which ends at the flow's end: a block that
            // came to start after it would end it.
            None => {
                self.read.touch_peek(lo, self.leaf.flow.items.len() + 1);
                self.read.len = true;
            }
        }
    }

    /// The block of the child flow a container sees that leaf `item` is
    /// in: its index in [`ContainerLeaf::blocks`], if any.
    fn block_of(&self, item: usize) -> Option<usize> {
        let blocks = &self.leaf.blocks;
        blocks
            .partition_point(|(start, ..)| *start <= item)
            .checked_sub(1)
    }

    /// Whether the rests of notes that wait at `place` are a block of their
    /// own as a container sees the flow: before the next block, or after the
    /// last (D-2017-1).
    fn notes_first(&self, place: &Place) -> bool {
        let state = &place.state;
        let starts = state.line == 0 && state.band.is_empty() && state.container.is_none();
        let here = || self.leaf.blocks.iter().any(|b| b.0 == state.item) && starts;
        !place.notes.is_empty() && (state.item >= self.leaf.flow.items.len() || here())
    }

    /// The leaf after the last of block `i`.
    fn block_end(&self, i: usize) -> usize {
        self.leaf
            .blocks
            .get(i + 1)
            .map_or(self.leaf.flow.items.len(), |(start, ..)| *start)
    }

    /// [`LayoutCx::flow_into`], ending the region before leaf `until` at
    /// the latest (D-1126-1), its flow made taller by `taller`.
    fn region(
        &mut self,
        from: Option<&FlowPosition>,
        size: Size,
        force: bool,
        until: Option<usize>,
        taller: Option<Taller>,
    ) -> FlowPiece {
        let leaf = self.leaf;
        let flow = &leaf.flow;
        let place = from.map_or_else(Place::default, |p| decode_with(p, flow));
        self.touch_place(&place);
        let waits = !place.waiting.is_empty() || !place.notes.is_empty();
        let state = &place.state;
        let nothing = |next| {
            let empty = Fragment::new(Size::new(size.width, Abs::zero()));
            FlowPiece::new(empty, next, true)
        };
        if state.item >= flow.items.len() && !waits {
            return nothing(None);
        }
        // A region that starts where it must end places nothing, or only
        // the floats and the rests of notes that wait, in a region of their
        // own, before what follows (SPEC §7.5, §13.2).
        let waiting_only = until.is_some_and(|until| until <= state.item);
        if waiting_only && !waits {
            return nothing(Some(encode_with(&place, flow)));
        }
        let laid_state = if waiting_only {
            State::end(flow.items.len())
        } else {
            state.clone()
        };
        // The child flow was built in a body `body` wide, the content box
        // `width` wide in it: a region as much wider as the column is than
        // the content box makes its blocks and lines the column's width.
        let width = (size.width + (leaf.body - leaf.width)).max(Abs::zero());
        let first = laid_state.item;
        let page = PageRequest {
            flow,
            caches: self.caches,
            region: Size::new(width, size.height),
            full: self.body,
            state: laid_state,
            queue: &place.notes,
            width,
            body: leaf.body,
            reserve: None,
            floats: &place.waiting,
            limits: self.limits,
            margin: None,
            margin_right: false,
            margin_gap: Abs::zero(),
            margin_outer: false,
            grid: self.grid,
            note_grid: self.note_grid,
            note: false,
            sought: None,
            places_notes: self.in_regions,
            in_container: true,
            known: None,
            in_note: self.leaf.in_note,
            outer_right: true,
            ends_spread: false,
            drops_start: self.top,
            container_floats: self.edges,
            column_breaks: self.columns,
            row_breaks: true,
            until,
            end: None,
            taller,
            align: None,
            area_tops: EcoVec::new(),
            area_grid: None,
        };
        let (out, run, read, _) = layout_page(&page);
        // The leaves the region's layout read, with the boundary after the
        // last where it read that (as the page cache records a page).
        match run.leaves.get(read) {
            Some(leaf) => self.read.touch(first.min(leaf.item), leaf.item + 1),
            None => {
                self.read.touch(first, flow.items.len());
                self.read.end = true;
            }
        }
        if (out.overflow.is_some() || out.note_overflow.is_some()) && !force {
            // Nothing fits, or not even the start of a note does: the flow
            // continues where it stood.
            return nothing(Some(encode_with(&place, flow)));
        }
        let mut reports: EcoVec<(Span, EcoString)> = EcoVec::new();
        if let Some((span, by)) = out.overflow {
            reports.push((
                span,
                eco_format!(
                    "this does not fit in its region of a layout container: it is {:.1}pt \
                     taller than the space left for it",
                    by.to_pt()
                ),
            ));
        }
        if let Some((span, by)) = out.note_overflow {
            reports.push((
                span,
                eco_format!(
                    "this footnote does not fit in the region of its anchor: it is {:.1}pt \
                     taller than the space left for it",
                    by.to_pt()
                ),
            ));
        }
        reports.extend(out.reports.iter().cloned());
        // What the containers nested in the region placed, by their leaves
        // of the child flow.
        let mut nested = EcoVec::new();
        for (path, set) in &out.inner {
            let mut path = path.clone();
            if let Some(first) = path.make_mut().first_mut() {
                *first += state.item;
            }
            add_nested(&mut nested, &path, set);
        }
        let mut next = out.next;
        next.item += state.item;
        // A region of what waited alone continues where it started.
        if waiting_only {
            next = state.clone();
        }
        let end = if next.line > 0 || !next.band.is_empty() || next.container.is_some() {
            next.item + 1
        } else {
            next.item
        };
        let items = (state.item..end.min(flow.items.len())).collect();
        // The flow continues while leaves are left, or floats or the rests of
        // notes wait for a region of their own (SPEC §7.5, §13.2).
        let more = next.item < flow.items.len() || !out.floats.is_empty() || !out.queue.is_empty();
        let next = more.then(|| {
            let next = Place {
                state: next,
                waiting: out.floats.iter().cloned().collect(),
                notes: out.queue.iter().cloned().collect(),
            };
            encode_with(&next, flow)
        });
        // The column's content, from the left of the content box, as tall
        // as the part it holds rather than the region; the region where the
        // part overflows it, so the group still holds what it draws.
        let mut inner = out.fragment;
        if out.overflow.is_none() {
            inner.size.height = out.used;
        } else {
            inner.size.height = inner.size.height.max(out.used);
        }
        let mut fragment = Fragment::new(Size::new(size.width, out.used));
        fragment.first_baseline = inner.first_baseline;
        fragment.last_baseline = inner.last_baseline;
        fragment.push_fragment(Point::new(-leaf.x, Abs::zero()), inner);
        // A break that splits a note costs what it does on a page.
        let split = if out.queue.is_empty() {
            0.0
        } else {
            NOTE_SPLIT
        };
        let notes_left = !out.queue.is_empty() || out.note_overflow.is_some() || out.notes_left;
        self.pieces.push((
            fragment.clone(),
            PieceMarks {
                items,
                nested,
                reports,
                reported: out.reported.clone(),
                started: place.notes.iter().cloned().collect(),
                carried: out.queue.clone(),
                notes_left,
                baselines: out.baselines.clone(),
                floats: out.handed.clone(),
                margin: out.margin.clone(),
                lines: out
                    .lines
                    .iter()
                    .map(|(k, line, path)| (state.item + k, *line, path.clone()))
                    .collect(),
            },
        ));
        FlowPiece::new(fragment, next, false)
            .with_break(f64::from_bits(out.cost) + split, out.last_line)
            .with_leading(out.last_leading)
            .with_notes(out.notes_height, notes_left)
    }
}

impl LayoutCx for Cx<'_> {
    fn flow_into(
        &mut self,
        _flow: &ChildFlow,
        from: Option<&FlowPosition>,
        size: Size,
        force: bool,
    ) -> FlowPiece {
        self.region(from, size, force, None, None)
    }

    fn flow_into_before(
        &mut self,
        _flow: &ChildFlow,
        from: Option<&FlowPosition>,
        before: &FlowPosition,
        size: Size,
        force: bool,
    ) -> FlowPiece {
        let until = decode(before, self.leaf.flow.items.len()).item;
        self.region(from, size, force, Some(until), None)
    }

    fn stretches(
        &mut self,
        _flow: &ChildFlow,
        from: Option<&FlowPosition>,
        to: Option<&FlowPosition>,
        width: Abs,
        by: Abs,
    ) -> EcoVec<FlowStretch> {
        // Word and PowerPoint balance their columns themselves.
        if self.leaf.measured {
            return EcoVec::new();
        }
        let flow = &self.leaf.flow;
        let len = flow.items.len();
        let start = from.map_or(State::START, |p| decode(p, len));
        let end = to.map_or(State::end(len), |p| decode(p, len));
        // A part that ends inside a leaf holds the start of that leaf.
        let inside = end.line > 0 || !end.band.is_empty() || end.container.is_some();
        let end = (end.item + usize::from(inside)).min(len);
        // The leaves and what lies between them.
        self.read.touch(start.item, end);
        // The widest spaces first, and of equally wide ones the lowest.
        let mut spaces: Vec<(usize, Abs)> = (start.item + 1..end)
            .map(|k| (k, &flow.items[k].before))
            .filter(|(_, before)| before.penalty <= 0.0)
            .map(|(k, before)| (k, before.space()))
            .filter(|(_, space)| *space > Abs::zero())
            .collect();
        spaces.sort_by(|a, b| b.1.to_pt().total_cmp(&a.1.to_pt()).then(b.0.cmp(&a.0)));
        // The longest paragraphs first, whose lines have the least to
        // stretch: those that start in the part. One that fits a line of
        // the regions stays one.
        let (leaf, caches) = (self.leaf, self.caches);
        let region = (width + (leaf.body - leaf.width)).max(Abs::zero());
        let lines = |k: usize| match &flow.items[k].leaf {
            Leaf::Paragraph(info) if info.on_grid.is_none() => {
                let (info, _) = info.at_width(leaf.body, region, caches);
                info.layout.lines.len()
            }
            _ => 0,
        };
        let first = start.item + usize::from(start.line > 0);
        let mut paragraphs: Vec<(usize, usize)> = (first..end)
            .map(|k| (k, lines(k)))
            .filter(|(_, lines)| *lines > 1)
            .collect();
        paragraphs.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        let spaces =
            (spaces.into_iter()).map(|(k, space)| Taller::Space(k, by).encode(Some(space)));
        let paragraphs = (paragraphs.into_iter()).map(|(k, _)| Taller::Paragraph(k).encode(None));
        (spaces.take(MAX_STRETCHES))
            .chain(paragraphs.take(MAX_STRETCHES))
            .collect()
    }

    fn flow_stretched(
        &mut self,
        _flow: &ChildFlow,
        from: Option<&FlowPosition>,
        before: Option<&FlowPosition>,
        stretch: &FlowStretch,
        size: Size,
        force: bool,
    ) -> FlowPiece {
        let len = self.leaf.flow.items.len();
        let until = before.map(|p| decode(p, len).item);
        self.region(from, size, force, until, Taller::decode(stretch))
    }

    fn flow_block(
        &mut self,
        _flow: &ChildFlow,
        from: Option<&FlowPosition>,
        size: Size,
        force: bool,
    ) -> FlowPiece {
        let len = self.leaf.flow.items.len();
        let place = from.map_or_else(Place::default, |p| decode_with(p, &self.leaf.flow));
        let item = place.state.item;
        self.touch_block(item);
        if self.notes_first(&place) {
            return self.region(from, size, force, Some(item), None);
        }
        let until = self.block_of(item).map_or(len, |i| self.block_end(i));
        self.region(from, size, force, Some(until), None)
    }

    fn peek(&mut self, _flow: &ChildFlow, from: Option<&FlowPosition>) -> Option<BlockPeek> {
        let leaf = self.leaf;
        let place = from.map_or_else(Place::default, |p| decode_with(p, &leaf.flow));
        let state = &place.state;
        // The rests of notes that wait before the next block, or after the
        // last, are a block of their own, so that a container goes on with
        // them in its regions before a block it sets apart (SPEC §13.2).
        if !place.notes.is_empty() {
            self.touch_place(&place);
            let len = leaf.flow.items.len();
            if state.item < len {
                self.touch_block(state.item);
            }
            if self.notes_first(&place) {
                let start = encode_with(&place, &leaf.flow);
                let after = Place {
                    notes: Vec::new(),
                    ..place
                };
                let end = encode_with(&after, &leaf.flow);
                return Some(BlockPeek::new(start, end, EcoVec::new(), true).with_here(true));
            }
        }
        // The block `from` stands at the start of or inside.
        if state.item >= leaf.flow.items.len() {
            self.read.len = true;
            return None;
        }
        self.touch_block(state.item);
        let starts = state.line == 0 && state.band.is_empty() && state.container.is_none();
        let i = self.block_of(state.item).unwrap_or(0);
        let here = leaf.blocks.get(i).is_some_and(|b| b.0 == state.item) && starts;
        let (start, location, style) = leaf.blocks.get(i)?;
        let values = style
            .as_ref()
            .map(|style| self.containers.values(leaf.index, style))
            .unwrap_or_default();
        // Breakable where its box lets a region break it and it holds more
        // than one leaf, or a paragraph, whose lines a narrower region may
        // make more.
        let item = &leaf.flow.items[*start];
        let boxed = match location {
            Some(location) => item.stack.iter().find(|(_, l)| l == location),
            None => item.stack.last(),
        }
        .map(|(b, _)| b);
        let paragraph = matches!(item.leaf, Leaf::Paragraph(_));
        let breakable = boxed.is_none_or(|b| b.breakable && !b.keep_together)
            && (self.block_end(i) > start + 1 || paragraph);
        let at = |item| {
            encode(&State {
                item,
                ..State::START
            })
        };
        Some(BlockPeek::new(at(*start), at(self.block_end(i)), values, breakable).with_here(here))
    }

    fn notes_in_regions(&mut self) {
        self.in_regions = true;
    }

    fn keeps_width(&self) -> bool {
        self.leaf.keeps_width
    }

    fn measure(&mut self, _flow: &ChildFlow) -> IntrinsicSizes {
        // The width the content was built for: tracks are sized before
        // layout, through `grid::Measurer` (SPEC §3.3, §7.4).
        IntrinsicSizes::new(self.leaf.width, self.leaf.width)
    }

    fn value(&self, _flow: &ChildFlow, property: &str) -> Option<Value> {
        self.containers.value(self.leaf, property)
    }
}

/// How many spaces, and how many paragraphs, [`LayoutCx::stretches`]
/// gives at most.
const MAX_STRETCHES: usize = 4;

/// Adds to `nested` the leaves `set` that the container at `path` places,
/// with those it places elsewhere.
fn add_nested(
    nested: &mut EcoVec<(EcoVec<usize>, EcoVec<usize>)>,
    path: &EcoVec<usize>,
    set: &EcoVec<usize>,
) {
    match nested.make_mut().iter_mut().find(|(p, _)| p == path) {
        Some((_, old)) => {
            let mut all: Vec<usize> = old.iter().chain(set.iter()).copied().collect();
            all.sort_unstable();
            all.dedup();
            *old = all.into_iter().collect();
        }
        None => nested.push((path.clone(), set.clone())),
    }
}

/// Adds to `out` what the parts in `pieces` that `fragment` holds, `y`
/// below its top, hold, from the fragment's top: a container places the
/// parts the core laid out where it chooses, as groups, and a part is
/// known by its items, which a group placed unchanged shares.
fn piece_marks(
    fragment: &Fragment,
    y: Abs,
    pieces: &[(Fragment, PieceMarks)],
    out: &mut PieceMarks,
) {
    let same = |piece: &Fragment| {
        !piece.items.is_empty()
            && piece.items.as_ptr() == fragment.items.as_ptr()
            && piece.size == fragment.size
    };
    if let Some((_, marks)) = pieces.iter().find(|(piece, _)| same(piece)) {
        out.baselines.extend(marks.baselines.iter().map(|&b| y + b));
        out.floats
            .extend(marks.floats.iter().map(|(f, at)| (f.clone(), y + *at)));
        out.margin.extend(
            marks
                .margin
                .iter()
                .map(|(n, at)| (n.clone(), at.lowered(y))),
        );
        out.lines.extend(marks.lines.iter().cloned());
        out.items.extend(marks.items.iter().copied());
        for (path, set) in &marks.nested {
            add_nested(&mut out.nested, path, set);
        }
        out.reports.extend(marks.reports.iter().cloned());
        out.reported.add(&marks.reported);
        out.started.extend(marks.started.iter().cloned());
        out.carried.extend(marks.carried.iter().cloned());
        out.notes_left |= marks.notes_left;
        return;
    }
    for (pos, item) in &fragment.items {
        if let FragmentItem::Group(group) = item {
            piece_marks(group, y + pos.y, pieces, out);
        }
    }
}

/// A state of the child flow as a position a container keeps: its leaf,
/// line and width, with the byte its lines start at, then each cell of a band it starts inside, then the
/// state of a container nested in it.
fn encode(state: &State) -> FlowPosition {
    let mut code = EcoVec::new();
    encode_into(state, &mut code);
    FlowPosition::new(code)
}

fn encode_into(state: &State, code: &mut EcoVec<u64>) {
    code.push(state.item as u64);
    code.push(state.line as u64);
    code.push(state.width.to_pt().to_bits());
    code.push(state.start as u64);
    code.push(state.band.len() as u64);
    for cell in &state.band {
        code.push(cell.wait.to_pt().to_bits());
        encode_into(&cell.state, code);
    }
    match &state.container {
        None => code.push(0),
        Some(inner) => {
            code.push(1);
            code.push(inner.positions.len() as u64);
            for position in &inner.positions {
                code.push(position.code.len() as u64);
                code.extend(position.code.iter().copied());
            }
            code.push(inner.data.len() as u64);
            code.extend(inner.data.iter().map(|&d| d as u64));
        }
    }
    code.push(state.sets.len() as u64);
    for (back, height) in &state.sets {
        code.push(*back as u64);
        code.push(height.to_pt().to_bits());
    }
}

/// Where a container stands in its child flow: the place, and what waits
/// there for its next region.
#[derive(Debug, Clone, Eq, PartialEq)]
struct Place {
    state: State,
    /// The floats that wait (SPEC §7.5).
    waiting: Vec<Waiting>,
    /// The rests of the notes that the region before split at its foot, in
    /// order (SPEC §13.2, D-2017-1).
    notes: Vec<Carried>,
}

impl Default for Place {
    fn default() -> Self {
        Self::at(State::START)
    }
}

impl Place {
    /// `state`, where nothing waits.
    fn at(state: State) -> Self {
        Self {
            state,
            waiting: Vec::new(),
            notes: Vec::new(),
        }
    }
}

/// A place in `flow` as a position a container keeps: the state; then,
/// where anything waits, each float by the leaf it is anchored before and
/// its index there, and how many regions it has waited (SPEC §7.5); then,
/// where any do, each note by the leaf that anchors it and its index among
/// that leaf's, and where in its own flow it goes on.
fn encode_with(place: &Place, flow: &Flow) -> FlowPosition {
    let mut code = encode(&place.state).code;
    let floats: Vec<_> = (place.waiting.iter())
        .filter_map(|w| float_index(flow, &w.float).map(|at| (at, w.waited)))
        .collect();
    let notes: Vec<_> = (place.notes.iter())
        .filter_map(|n| note_index(flow, &n.note, place.state.item).map(|at| (at, &n.from)))
        .collect();
    if !floats.is_empty() || !notes.is_empty() {
        code.push(floats.len() as u64);
        for ((item, index), waited) in floats {
            code.push(item as u64);
            code.push(index as u64);
            code.push(waited as u64);
        }
    }
    if !notes.is_empty() {
        code.push(notes.len() as u64);
        for ((item, index), from) in notes {
            code.push(item as u64);
            code.push(index as u64);
            encode_into(from, &mut code);
        }
    }
    FlowPosition::new(code)
}

/// The place in `flow` that a position encodes ([`encode_with`]).
fn decode_with(position: &FlowPosition, flow: &Flow) -> Place {
    let mut code = position.code.iter().copied();
    let Some(state) = decode_from(&mut code) else {
        return Place::at(State::end(flow.items.len()));
    };
    let mut place = Place::at(state);
    let index = |n: u64| usize::try_from(n).unwrap_or(usize::MAX);
    for _ in 0..code.next().unwrap_or(0).min(1 << 16) {
        let (Some(item), Some(at), Some(waited)) = (code.next(), code.next(), code.next()) else {
            break;
        };
        let floats = match flow.items.get(index(item)) {
            Some(item) => &item.floats,
            None => &flow.floats,
        };
        if let Some(float) = floats.get(index(at)) {
            place.waiting.push(Waiting {
                float: float.clone(),
                waited: index(waited),
            });
        }
    }
    for _ in 0..code.next().unwrap_or(0).min(1 << 16) {
        let (Some(item), Some(at)) = (code.next(), code.next()) else {
            break;
        };
        let Some(from) = decode_from(&mut code) else {
            break;
        };
        if let Some(note) = item_notes(flow, index(item)).get(index(at)) {
            place.notes.push(Carried {
                note: (*note).clone(),
                from,
            });
        }
    }
    place
}

/// Where `note` is anchored in `flow`: the leaf (the flow's length for one
/// in a float after its last leaf) and its index among the notes there
/// ([`item_notes`]), sought from leaf `near` back, then after it.
fn note_index(flow: &Flow, note: &Arc<Note>, near: usize) -> Option<(usize, usize)> {
    let len = flow.items.len();
    let near = near.min(len);
    (0..=near).rev().chain(near + 1..=len).find_map(|item| {
        let notes = item_notes(flow, item);
        let at = notes.iter().position(|n| Arc::ptr_eq(n, note))?;
        Some((item, at))
    })
}

/// Where `float` left `flow`: the leaf it is anchored before (the flow's
/// length after its last leaf) and its index among the floats there.
fn float_index(flow: &Flow, float: &Arc<Float>) -> Option<(usize, usize)> {
    let at = |floats: &EcoVec<Arc<Float>>| floats.iter().position(|f| Arc::ptr_eq(f, float));
    flow.items
        .iter()
        .enumerate()
        .find_map(|(i, item)| at(&item.floats).map(|j| (i, j)))
        .or_else(|| at(&flow.floats).map(|j| (flow.items.len(), j)))
}

/// The state a position encodes, or the end of a flow of `len` leaves
/// where it encodes none, as a position a container made up would.
fn decode(position: &FlowPosition, len: usize) -> State {
    let mut code = position.code.iter().copied();
    decode_from(&mut code).unwrap_or(State::end(len))
}

fn decode_from(code: &mut impl Iterator<Item = u64>) -> Option<State> {
    let item = usize::try_from(code.next()?).ok()?;
    let line = usize::try_from(code.next()?).ok()?;
    let width = Abs::pt(f64::from_bits(code.next()?));
    let start = usize::try_from(code.next()?).ok()?;
    let cells = code.next()?;
    let mut band = EcoVec::new();
    for _ in 0..cells.min(1 << 16) {
        let wait = Abs::pt(f64::from_bits(code.next()?));
        let state = decode_from(code)?;
        band.push(CellAt { state, wait });
    }
    let container = match code.next()? {
        0 => None,
        _ => {
            let mut positions = EcoVec::new();
            for _ in 0..code.next()?.min(1 << 16) {
                let len = code.next()?.min(1 << 20);
                let mut inner = EcoVec::new();
                for _ in 0..len {
                    inner.push(code.next()?);
                }
                positions.push(FlowPosition::new(inner));
            }
            let mut data = EcoVec::new();
            for _ in 0..code.next()?.min(1 << 16) {
                data.push(code.next()? as i64);
            }
            Some(ContainerState::new(positions, data))
        }
    };
    let mut sets = EcoVec::new();
    for _ in 0..code.next()?.min(1 << 16) {
        let back = usize::try_from(code.next()?).ok()?;
        sets.push((back, Abs::pt(f64::from_bits(code.next()?))));
    }
    (width.is_finite()).then_some(State {
        item,
        line,
        width,
        start,
        band,
        container,
        slots: EcoVec::new(),
        sets,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_round_trip() {
        let inner = State {
            item: 2,
            line: 1,
            width: Abs::pt(120.5),
            start: 17,
            band: EcoVec::new(),
            container: Some(ContainerState::new(
                EcoVec::from([FlowPosition::new(EcoVec::from([4, 5]))]),
                EcoVec::from([-3]),
            )),
            slots: EcoVec::new(),
            sets: EcoVec::new(),
        };
        let state = State {
            item: 7,
            line: 0,
            width: Abs::zero(),
            start: 0,
            band: EcoVec::from([CellAt {
                state: inner,
                wait: Abs::pt(3.0),
            }]),
            container: None,
            slots: EcoVec::new(),
            sets: EcoVec::from([(2, Abs::pt(48.5))]),
        };
        assert_eq!(decode(&encode(&state), 9), state);
        assert_eq!(
            decode(&FlowPosition::new(EcoVec::from([1])), 9),
            State::end(9)
        );
    }

    /// A flow of `n` empty leaves, with `floats[i]` anchored before leaf
    /// `i`.
    fn flow_of(floats: Vec<EcoVec<Arc<Float>>>) -> Flow {
        use super::super::super::flow::{Boundary, Item};
        Flow {
            items: floats
                .into_iter()
                .map(|floats| Item {
                    before: Boundary::default(),
                    leaf: Leaf::Empty,
                    stack: EcoVec::new(),
                    inside: Boundary::default(),
                    floats,
                    wraps: EcoVec::new(),
                    beside: EcoVec::new(),
                    clears: false,
                    blank: None,
                    over: None,
                    closed: false,
                })
                .collect(),
            end: Default::default(),
            origins: Vec::new(),
            cells: Vec::new(),
            spaces: EcoVec::new(),
            marks: Vec::new(),
            floats: EcoVec::new(),
            rooms: EcoVec::new(),
            beside: EcoVec::new(),
        }
    }

    fn float(name: &str) -> Arc<Float> {
        Arc::new(Float {
            location: folio_component::Location::DETACHED,
            span: Span::detached(),
            flow: flow_of(vec![EcoVec::new()]),
            held: None,
            place: super::super::super::flow::FloatPlace::Auto,
            class: name.into(),
            max_defer: 0,
            page_area: false,
            space_before: Abs::zero(),
            space_after: Abs::zero(),
            head: Default::default(),
            body: Abs::zero(),
            notes: EcoVec::new(),
            no_part: None,
        })
    }

    /// Of a state's positions, the earliest keeps only the floats anchored
    /// before it: a float waiting at a later position whose anchor comes
    /// after the earliest is met again from it, and is not placed twice
    /// (#1185).
    #[test]
    fn the_earliest_position_keeps_only_the_floats_anchored_before_it() {
        let (before, after) = (float("before"), float("after"));
        let flow = flow_of(vec![
            EcoVec::new(),
            EcoVec::from([before.clone()]),
            EcoVec::new(),
            EcoVec::new(),
            EcoVec::from([after.clone()]),
            EcoVec::new(),
            EcoVec::new(),
        ]);
        let at = |item: usize| State {
            item,
            ..State::START
        };
        let waiting = |floats: &[&Arc<Float>]| -> Vec<Waiting> {
            floats
                .iter()
                .map(|f| Waiting {
                    float: (*f).clone(),
                    waited: 0,
                })
                .collect()
        };
        // A column that stands at leaf 3, and one at leaf 6 where both
        // floats wait.
        let state = ContainerState::new(
            EcoVec::from([
                encode_with(&Place::at(at(3)), &flow),
                encode_with(
                    &Place {
                        waiting: waiting(&[&before, &after]),
                        ..Place::at(at(6))
                    },
                    &flow,
                ),
            ]),
            EcoVec::new(),
        );
        let earliest = earliest(&state, &flow).expect("a position");
        let Place {
            state,
            waiting: kept,
            ..
        } = decode_with(&earliest, &flow);
        assert_eq!(state.item, 3);
        let kept: Vec<&str> = kept.iter().map(|w| w.float.class.as_str()).collect();
        assert_eq!(kept, ["before"]);
    }

    /// What waits at the only place a container stands at is kept, the rest
    /// of a note of a float anchored just before that place too, and is read
    /// back as it was (D-2017-1).
    #[test]
    fn a_position_keeps_the_rests_of_notes_that_wait_there() {
        let note = Arc::new(Note {
            location: folio_component::Location::DETACHED,
            span: Span::detached(),
            flow: flow_of(vec![EcoVec::new()]),
            body: Abs::zero(),
            mark: None,
            blank: false,
            margin: None,
            no_part: None,
        });
        let noted = Arc::new(Float {
            notes: EcoVec::from([note.clone()]),
            ..(*float("noted")).clone()
        });
        let flow = flow_of(vec![EcoVec::new(), EcoVec::from([noted])]);
        let rest = State {
            line: 4,
            width: Abs::pt(90.0),
            start: 31,
            ..State::START
        };
        let place = Place {
            notes: vec![Carried { note, from: rest }],
            ..Place::at(State {
                item: 1,
                ..State::START
            })
        };
        let state = ContainerState::new(EcoVec::from([encode_with(&place, &flow)]), EcoVec::new());
        let kept = earliest(&state, &flow).expect("a position");
        assert_eq!(decode_with(&kept, &flow), place);
    }
}
