//! Margin notes (SPEC §7.6): the sidenotes of a page set in its margin
//! column, beside the lines that anchor them.
//!
//! The page builder breaks a page without its margin notes, so a note never
//! moves a body line: it records each sidenote anchored on the page with
//! the heights of its anchor line, and the notes are placed after, page by page,
//! in a column as wide as the master's margin column and as tall as the
//! body:
//!
//! - **Anchoring.** A note's alignment point (`align-point`, SPEC §7.1) is
//!   level with its partner on the anchor line: by default its first
//!   baseline with the line's, so its top stands that far above, or a
//!   margin figure's top with the top of the line's capitals.
//! - **Collisions.** The notes are set in order, the notes moved from the
//!   page before at the column's top. A note that would overlap the one
//!   before is pushed down, by the larger of their spaces between. One that
//!   would pass the column's foot moves the notes before it up, none more
//!   than its `note-max-raise` above its anchor nor above the column's top,
//!   so that it ends at the foot.
//! - **Moving on.** Where that is not enough, the note moves to the top of
//!   the next column, on the next page that has one, and so do the notes
//!   after it; its anchor line has a marker in the margin beside it,
//!   `→ p. N`, naming that page. A note taller than the column, or one that does
//!   not fit on the last page, is set anyway, overflowing the column, so
//!   that every note is placed.
//!
//! The notes do not depend on where a page is in the document, but the
//! marker does, and which notes a page sets depends on the pages before it,
//! so they are placed as the pages are dressed, not in the page cache.

use std::sync::Arc;

use ecow::EcoVec;
use folio_component::{Abs, Fragment, FragmentItem, Name, Point, Rect, Size};
use folio_syntax::Span;
use folio_text::Shaped;

use super::super::flow::{
    AlignPoint, BlockObject, Caches, Flow, Leaf, Level, Note, ParagraphInfo, Part, object_metrics,
};
use super::super::furniture::Furnisher;
use super::super::master::PageMaster;
use super::super::math::{OVERFULL_DISPLAY, display_overflow};
use super::super::paragraph::{ObjectMetrics, ParagraphLayout};
use super::assemble::Keepout;
use super::lookahead::Frame;
use super::placements::Unplaced;
use super::run::{PageRequest, item_widen, layout_page, placed_band};
use super::{Overfull, PageOut, Reports};
use crate::locate::Location;

use crate::style::ComputedStyle;
use crate::text::TextParagraph;

/// The space between a moved note's marker and a note above it.
const MARKER_GAP: Abs = Abs::pt(2.0);

/// Lengths closer than this, in points, are equal.
const EPSILON: f64 = 1e-6;

/// A note laid out at the margin column's width.
pub(super) struct Laid {
    note: Arc<Note>,
    items: EcoVec<(Point, FragmentItem)>,
    pub(super) height: Abs,
    /// The top and foot of its box, below the space before it.
    edges: (Abs, Abs),
    /// Its first baseline, from its top.
    pub(super) first: Abs,
    /// The first baseline of the part its `align-point` names, from its
    /// top.
    part: Option<Abs>,
    /// The space it keeps from the note before it.
    gap: Abs,
    /// How far it reaches into the body, for a margin figure with `bleed`.
    bleed: Abs,
    /// What it reports at the column's width.
    reported: Reports,
    /// The margin notes anchored inside it, which no margin column sets.
    nested: Vec<Span>,
}

impl Laid {
    /// How far below its top its point `point` is (SPEC §7.1).
    fn point(&self, point: AlignPoint) -> Abs {
        match point {
            AlignPoint::Top => self.edges.0,
            AlignPoint::Center => (self.edges.0 + self.edges.1) / 2.0,
            AlignPoint::Bottom => self.edges.1,
            AlignPoint::Part(..) => self.part.unwrap_or(self.first),
            AlignPoint::Auto | AlignPoint::Baseline => self.first,
        }
    }

    /// Where its top stands for its alignment point to be level with
    /// `line`.
    fn beside(&self, line: Level) -> Abs {
        let point = match self.note.margin.map(|m| m.point) {
            Some(AlignPoint::Auto) | None if !line.text => AlignPoint::Top,
            Some(point) => point,
            None => AlignPoint::Auto,
        };
        line.at(point) - self.point(point)
    }
}

/// A paragraph of a note as its page or column breaks it, with what names
/// it in the build's text: its element's source and its own text.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(in crate::layout) struct NoteLines {
    span: Span,
    shaped: Arc<Shaped>,
    pub layout: Arc<ParagraphLayout>,
    /// The sizes of its objects, where any has one.
    pub objects: EcoVec<ObjectMetrics>,
    /// Whether they are set again, in a header row of a table that goes on.
    pub(super) repeat: bool,
}

impl NoteLines {
    /// Those of `paragraph` as it is broken.
    pub(super) fn of(paragraph: &ParagraphInfo, repeat: bool) -> Self {
        Self {
            span: paragraph.span,
            shaped: paragraph.shaped.clone(),
            layout: paragraph.layout.clone(),
            objects: object_metrics(&paragraph.objects),
            repeat,
        }
    }

    /// Whether they are the lines of `paragraph`.
    pub(super) fn is(&self, paragraph: &TextParagraph) -> bool {
        self.span == paragraph.span && self.shaped.text() == paragraph.shaped.text()
    }
}

/// Gives `out` what `flow`, of a note, built for a body `body` wide and set
/// in a region `width` wide, reports there: its paragraphs, where `repeat`
/// those of a header row set again, and its displays, but for those in
/// layout containers, whose regions report them.
pub(super) fn note_flow(
    flow: &Flow,
    body: Abs,
    width: Abs,
    repeat: bool,
    caches: Caches<'_>,
    out: &mut Reports,
) {
    for item in &flow.items {
        let widen = item_widen(item, width - body);
        match &item.leaf {
            Leaf::Paragraph(info) => {
                let set = info.at_width(body, body + widen, caches).0;
                out.lines.push((None, NoteLines::of(&set, repeat)));
            }
            Leaf::Box(object) => note_display(object, widen, out),
            Leaf::Band(band) => {
                // Its cells are as wide as they are set.
                for cell in &placed_band(item, band, width - body).cells {
                    note_flow(&cell.flow, body, body, repeat, caches, out);
                }
            }
            _ => {}
        }
    }
}

/// Gives `out` the display that `object`, of a note, is, where it is wider
/// than its space in a region `widen` wider than the one it was laid out
/// for.
pub(super) fn note_display(object: &BlockObject, widen: Abs, out: &mut Reports) {
    if let Some(at) = &object.display {
        let lead = at.lead.as_ref().map_or(Abs::zero(), |lead| lead.width);
        let by = display_overflow(&at.display, at.width + widen, lead);
        if by.to_pt() > OVERFULL_DISPLAY {
            out.displays.push((object.location, by));
        }
    }
}

/// A page's margin notes, placed.
pub(super) struct MarginPage {
    /// The notes, as a group in the page's coordinates, if it sets any.
    pub group: Option<Fragment>,
    /// The notes anchored on the page and moved on, each with the
    /// heights of its anchor line, for its marker.
    pub moved: Vec<(Arc<Note>, Level)>,
    /// The notes moved to the next page, in order.
    pub queue: Vec<Arc<Note>>,
    /// The notes that overflow the column, by their source.
    pub overflow: Vec<Span>,
    /// The margin figures taller than the whole column, which it does not
    /// set, by their element instance and source: errors (D-852-1).
    pub too_tall: Vec<(Location, Span)>,
    /// What the notes it sets report (SPEC §7.9).
    pub reported: Reports,
    /// The margin notes anchored inside the notes it sets, which no margin
    /// column sets (SPEC §7.6, D-81-1).
    pub nested: Vec<Span>,
    /// The tops and feet of the notes it sets, on the page.
    pub occupied: Vec<(Abs, Abs)>,
    /// The notes anchored on the page that it sets past a keepout, or
    /// below the block that reaches into the column beside their anchors
    /// (SPEC §7.6), by their source.
    pub displaced: Vec<Span>,
    /// The notes it sets that have no part of the name their `align-point`
    /// gives, by their source, each with the name.
    pub no_part: Vec<(Span, Name)>,
}

/// What the margin columns of the pages pass on from page to page, and what
/// they report (SPEC §7.6).
#[derive(Default)]
pub(super) struct MarginNotes<'s> {
    /// The notes moved on to the next page.
    queue: Vec<Arc<Note>>,
    /// The markers of notes moved on, until a page sets them.
    pub markers: Vec<Pending<'s>>,
    /// The notes that no margin column sets, and why.
    pub errors: Vec<(Span, Unplaced)>,
    /// The notes that overflow their column.
    pub overflow: Vec<Span>,
    /// The notes set past a keepout.
    pub displaced: Vec<Span>,
    /// The notes, and the floats beside text, without the part that their
    /// `align-point` names.
    pub no_part: Vec<(Span, Name)>,
    /// The tables wider than their space in the notes set.
    pub overfull: Vec<Overfull>,
}

/// The margin column of a page, and the page as its notes need it.
pub(super) struct Column<'p, 's> {
    pub rect: Rect,
    /// The index of the page.
    pub page: usize,
    pub master: &'p PageMaster,
    pub frame: &'p Frame,
    /// The style of the page.
    pub style: &'s ComputedStyle,
    /// Whether the page is the last with content.
    pub last: bool,
}

impl<'s> MarginNotes<'s> {
    /// The notes anchored on the page `out` that its margin column, `width`
    /// wide where it has one, may set. The others are errors: those that ask
    /// for a wider column (`note-min-width`, D-81-1), those moved on from the
    /// pages before among them, and those anchored where none sets them.
    pub(super) fn sort(&mut self, out: &PageOut, width: Option<Abs>) -> Vec<(Arc<Note>, Level)> {
        let (anchored, missing): (Vec<_>, Vec<_>) =
            out.margin.iter().cloned().partition(|(note, _)| {
                width.is_some_and(|w| note.margin.is_some_and(|m| w >= m.min_width))
            });
        let why = match width {
            Some(_) => Unplaced::Narrow,
            None => Unplaced::NoColumn,
        };
        self.errors
            .extend(missing.iter().map(|(note, _)| (note.span, why)));
        // The notes moved on wait for a page that has a column.
        let (fitting, narrow): (Vec<_>, Vec<_>) = std::mem::take(&mut self.queue)
            .into_iter()
            .partition(|note| width.is_none_or(|w| note.margin.is_none_or(|m| w >= m.min_width)));
        self.queue = fitting;
        self.errors
            .extend(narrow.iter().map(|note| (note.span, Unplaced::Narrow)));
        self.errors
            .extend((out.margin_unplaced.iter()).map(|&span| (span, Unplaced::Nested)));
        anchored
    }

    /// Whether notes moved on from the pages before wait.
    pub(super) fn waits(&self) -> bool {
        !self.queue.is_empty()
    }

    /// Sets in `column` the notes moved on from the pages before, then those
    /// `anchored` on the page `out`; what the column holds, which
    /// [`Self::release`] and [`Self::go_on`] then take in.
    pub(super) fn set(
        &self,
        anchored: &[(Arc<Note>, Level)],
        out: &PageOut,
        column: &Column<'_, '_>,
        caches: Caches<'_>,
    ) -> MarginPage {
        place(
            &self.queue,
            anchored,
            column.rect,
            caches,
            column.frame.note_grid,
            column.last,
            &out.bleeds,
            column.frame.margin_right,
            column.frame.margin_gap,
            &out.keepouts,
        )
    }

    /// The markers, on the pages before, of the notes that `set` sets. A
    /// figure that turned out too tall for its column is set nowhere, and its
    /// marker, which names no page, is dropped.
    pub(super) fn release(&mut self, set: &MarginPage) -> Vec<Pending<'s>> {
        let (waiting, mut released): (Vec<_>, Vec<_>) = std::mem::take(&mut self.markers)
            .into_iter()
            .partition(|marker| set.queue.iter().any(|n| n.location == marker.note));
        self.markers = waiting;
        released.retain(|marker| set.too_tall.iter().all(|(l, _)| *l != marker.note));
        released
    }

    /// Moves on the notes that `set` did not, each with a marker at its
    /// anchor line, and keeps what it reports.
    pub(super) fn go_on(&mut self, set: MarginPage, out: &PageOut, column: &Column<'_, 's>) {
        let Rect { origin, size } = column.rect;
        for (note, line) in set.moved {
            // The marker stands clear of the notes the page sets and of the
            // blocks that reach into the column.
            let keepouts = (out.keepouts.iter()).map(|k| (origin.y + k.from, origin.y + k.to));
            self.markers.push(Pending {
                note: note.location,
                page: column.page,
                at: Point::new(origin.x, column.master.body.origin.y + line.place()),
                text: line.text,
                width: size.width,
                style: column.style,
                occupied: set.occupied.iter().copied().chain(keepouts).collect(),
                column: (origin.y, origin.y + size.height),
            });
        }
        self.queue = set.queue;
        self.displaced.extend(set.displaced);
        self.no_part.extend(set.no_part);
        self.overfull.extend(set.reported.overfull.iter().copied());
        self.overflow.extend(set.overflow);
        self.errors
            .extend(set.nested.iter().map(|&span| (span, Unplaced::Nested)));
        let too_tall = Unplaced::TooTall(size.height);
        self.errors
            .extend(set.too_tall.iter().map(|&(_, span)| (span, too_tall)));
    }

    /// The notes that wait for a page after the last.
    pub(super) fn lost(&self) -> Vec<Span> {
        self.queue.iter().map(|note| note.span).collect()
    }
}

/// Places the margin notes of a page whose margin column is `column`, in
/// the page's coordinates, with its top level with the body's: those moved
/// from the page before (`carried`), then those anchored on the page, each
/// with the heights of its anchor line from the body's top. On the last
/// page (`last`) no note moves on. No note stands in the column's
/// `keepouts`, the stretches that blocks reaching into the column cover,
/// from the column's top: a note moved past one is level with the first
/// line below it.
#[allow(clippy::too_many_arguments)]
pub(super) fn place(
    carried: &[Arc<Note>],
    anchored: &[(Arc<Note>, Level)],
    column: Rect,
    caches: Caches<'_>,
    note_grid: Option<Abs>,
    last: bool,
    bleeds: &[(Location, Abs)],
    right: bool,
    gutter: Abs,
    keepouts: &[Keepout],
) -> MarginPage {
    let height = column.size.height;
    let free = free_intervals(height, keepouts);
    // Each note with where its top would stand by its anchor, and how far
    // above that it may move.
    let mut wanted: Vec<(Laid, Abs, Abs, Option<Level>)> = Vec::new();
    for note in carried {
        let laid = lay(note, column.size.width, caches, note_grid);
        wanted.push((laid, Abs::zero(), Abs::zero(), None));
    }
    for (note, line) in anchored {
        // A margin figure that reaches into the body is as much wider, and
        // stands level with the top of the paragraph it starts, as the text
        // beside it wraps around it there (SPEC §7.6).
        let at = bleeds
            .iter()
            .find(|(l, _)| *l == note.location)
            .map(|(_, top)| *top);
        // It spans the space between the column and the body too.
        let bleed = match at {
            Some(_) => note.margin.map_or(Abs::zero(), |m| m.bleed) + gutter,
            None => Abs::zero(),
        };
        let mut laid = lay(note, column.size.width + bleed, caches, note_grid);
        laid.bleed = bleed;
        let top = at.unwrap_or_else(|| laid.beside(*line).max(Abs::zero()));
        let raise = note.margin.map_or(Abs::zero(), |m| m.max_raise);
        wanted.push((laid, top, raise, Some(*line)));
    }
    let mut out = MarginPage {
        group: None,
        moved: Vec::new(),
        queue: Vec::new(),
        overflow: Vec::new(),
        too_tall: Vec::new(),
        reported: Reports::default(),
        nested: Vec::new(),
        occupied: Vec::new(),
        displaced: Vec::new(),
        no_part: Vec::new(),
    };
    // The notes set: each with its top, the top its anchor asks for and
    // how far above that it may move.
    let mut placed: Vec<(Laid, Abs, Abs, Abs)> = Vec::new();
    for (laid, want, raise, anchor) in wanted {
        // A margin figure taller than this page's whole column, the one
        // it is anchored on or the one it moved to, is an error, and not
        // set (D-852-1); the notes anchored inside it are errors of their
        // own as ever.
        if laid.note.margin.is_some_and(|m| m.figure)
            && laid.height.to_pt() > height.to_pt() + EPSILON
        {
            out.too_tall.push((laid.note.location, laid.note.span));
            out.nested.extend(laid.nested.iter().copied());
            continue;
        }
        // Notes keep their order: after one moves on, the rest follow it.
        if !out.queue.is_empty() {
            if let Some(line) = anchor {
                out.moved.push((laid.note.clone(), line));
            }
            out.queue.push(laid.note);
            continue;
        }
        let below = placed.last().map_or(Abs::zero(), |(prev, top, _, _)| {
            *top + prev.height + laid.gap
        });
        // A margin figure that reaches into the body stands where the text
        // around it leaves it room: the notes before move up as far as they
        // need and may, and where they cannot, it stands over them.
        if laid.bleed > Abs::zero() {
            let floor = free
                .iter()
                .rev()
                .find(|(from, ..)| from.to_pt() <= want.to_pt() + EPSILON)
                .map_or(Abs::zero(), |(from, ..)| *from);
            if let Some(tops) = raise_before(&placed, want, laid.gap, floor) {
                for (i, t) in tops.into_iter().enumerate() {
                    placed[i].1 = t;
                }
            }
            placed.push((laid, want, want, raise));
            continue;
        }
        // In the free stretch of the column it reaches, or the first after
        // it: one that ends at a keepout ends there as at the column's foot.
        let mut top = want.max(below);
        let mut displaced = false;
        let mut at = None;
        // A note anchored inside a block that reaches into the column has
        // no place beside its anchor: it stands in the first free stretch
        // after the block, level with the first line there.
        let mut jump = false;
        let stands = anchor.map(Level::place);
        if let Some(cut) = stands.and_then(|place| {
            keepouts.iter().find(|k| {
                k.from.to_pt() <= place.to_pt() + EPSILON && place.to_pt() <= k.to.to_pt() + EPSILON
            })
        }) {
            top = top.max(cut.to);
            jump = true;
        }
        // One whose anchor is below a keepout stays below it, however far
        // above its line its point puts its top.
        else if let Some((from, ..)) = stands.and_then(|place| {
            (free.iter().rev()).find(|(from, ..)| from.to_pt() <= place.to_pt() + EPSILON)
        }) {
            top = top.max(*from);
        }
        // A note whose top would pass the foot of the last stretch tries
        // that stretch, moving the notes before it up.
        let mut i = free
            .iter()
            .position(|(_, to, _)| top.to_pt() + EPSILON < to.to_pt())
            .or(free.len().checked_sub(1));
        while let Some(j) = i {
            let (from, to, _) = free[j];
            if jump || top.to_pt() + EPSILON < from.to_pt() {
                top = level(free[j], &laid).max(top);
                displaced = anchor.is_some();
                jump = false;
            }
            if (top + laid.height).to_pt() <= to.to_pt() + EPSILON {
                at = Some(top);
                break;
            }
            // Ending at the stretch's foot, the notes before in it move up
            // as far as they need and may.
            let foot = to - laid.height;
            let lowest = if displaced {
                from
            } else {
                (want - raise).max(from)
            };
            let raised = (foot.to_pt() + EPSILON >= lowest.to_pt())
                .then(|| raise_before(&placed, foot, laid.gap, from))
                .flatten();
            if let Some(tops) = raised {
                for (i, t) in tops.into_iter().enumerate() {
                    placed[i].1 = t;
                }
                at = Some(foot.max(from));
                break;
            }
            i = (j + 1 < free.len()).then_some(j + 1);
            if let Some(next) = i {
                top = level(free[next], &laid);
                displaced = anchor.is_some();
            }
        }
        if let Some(top) = at {
            if displaced {
                out.displaced.push(laid.note.span);
            }
            placed.push((laid, top, want, raise));
        } else if last || laid.height.to_pt() > height.to_pt() + EPSILON {
            // The last page's column, or a note taller than a whole
            // column: set it anyway.
            out.overflow.push(laid.note.span);
            if displaced {
                out.displaced.push(laid.note.span);
            }
            placed.push((laid, top, want, raise));
        } else {
            if let Some(line) = anchor {
                out.moved.push((laid.note.clone(), line));
            }
            out.queue.push(laid.note);
        }
    }
    if !placed.is_empty() {
        let mut group = Fragment::new(column.size);
        for (laid, top, _, _) in placed {
            out.occupied
                .push((column.origin.y + top, column.origin.y + top + laid.height));
            // A figure that reaches into the body on the left of a column
            // on the right starts that far before the column.
            let shift = if right { -laid.bleed } else { Abs::zero() };
            out.reported.add(&laid.reported);
            out.nested.extend(laid.nested.iter().copied());
            if let Some(part) = &laid.note.no_part {
                out.no_part.push((laid.note.span, part.clone()));
            }
            for (pos, item) in laid.items.iter() {
                group.push(Point::new(pos.x + shift, pos.y + top), item.clone());
            }
        }
        out.group = Some(group);
    }
    out
}

/// The tops of the notes `placed` when the next note's top is `next`,
/// `gap` below the last: each moved up as far as it needs to end above the
/// one after it, none more than its `note-max-raise` above where its anchor
/// puts it nor above the column's top; `None` where they cannot.
fn raise_before(
    placed: &[(Laid, Abs, Abs, Abs)],
    mut next: Abs,
    mut gap: Abs,
    floor: Abs,
) -> Option<Vec<Abs>> {
    let mut tops: Vec<Abs> = placed.iter().map(|(_, t, _, _)| *t).collect();
    for i in (0..placed.len()).rev() {
        let (prev, top, prev_want, prev_raise) = &placed[i];
        // The notes above the stretch's top are parted from it by a
        // keepout, and stay.
        if top.to_pt() + EPSILON < floor.to_pt() {
            break;
        }
        let limit = next - gap - prev.height;
        if limit.to_pt() + EPSILON >= top.to_pt() {
            break;
        }
        if limit.to_pt() + EPSILON < (*prev_want - *prev_raise).max(floor).to_pt() {
            return None;
        }
        tops[i] = limit;
        next = limit;
        gap = prev.gap;
    }
    Some(tops)
}

/// The free stretches of a column `height` tall, from its top, between
/// its `keepouts` (SPEC §7.6), in order: each with its top and foot, and
/// the heights of the body's first line in it below a keepout.
fn free_intervals(height: Abs, keepouts: &[Keepout]) -> Vec<(Abs, Abs, Option<Level>)> {
    let mut cuts: Vec<Keepout> = keepouts.to_vec();
    cuts.sort_by(|a, b| a.from.to_pt().total_cmp(&b.from.to_pt()));
    let mut out = Vec::new();
    let mut start = Abs::zero();
    let mut line = None;
    for cut in cuts {
        let from = cut.from.min(height);
        if from.to_pt() > start.to_pt() + EPSILON {
            out.push((start, from, line));
        }
        if cut.to.to_pt() > start.to_pt() {
            start = cut.to;
            line = cut.next;
        }
    }
    if height.to_pt() > start.to_pt() + EPSILON {
        out.push((start, height, line));
    }
    out
}

/// Where the top of `laid` stands in a free stretch below a keepout: its
/// alignment point level with the stretch's first line, where that leaves
/// it in the stretch, or else at the stretch's top.
fn level(stretch: (Abs, Abs, Option<Level>), laid: &Laid) -> Abs {
    let (from, _, line) = stretch;
    match line {
        Some(line) if laid.beside(line).to_pt() + EPSILON >= from.to_pt() => laid.beside(line),
        _ => from,
    }
}

/// `note` laid out whole in a column `width` wide: its paragraphs broken
/// again at the column's width, whatever the body of the page it is
/// anchored on, and its lines on the page's grid of notes, `note_grid`
/// apart, where it has one (SPEC §7.3): from its first line, which stands
/// level with its anchor.
pub(super) fn lay(
    note: &Arc<Note>,
    width: Abs,
    caches: Caches<'_>,
    note_grid: Option<Abs>,
) -> Laid {
    let request = PageRequest {
        note_grid,
        note: true,
        sought: match note.margin.map(|m| m.point) {
            Some(AlignPoint::Part(from, to)) => Some((from, to)),
            _ => None,
        },
        ..PageRequest::new(&note.flow, caches, Size::new(width, Abs::inf()), note.body)
    };
    let (out, ..) = layout_page(&request);
    // The space before its first block's box, which parts it from the note
    // above it; padding or a border holds those after it in the box.
    let gap = note.flow.items.first().map_or(Abs::zero(), |item| {
        item.before
            .parts
            .iter()
            .take_while(|p| !matches!(p, Part::Solid(h) if *h != Abs::zero()))
            .filter_map(|p| match p {
                Part::Space(s) => Some(*s),
                _ => None,
            })
            .fold(Abs::zero(), Abs::max)
    });
    let mut reported = out.reported.clone();
    note_flow(&note.flow, note.body, width, false, caches, &mut reported);
    reported.name(note.location);
    let nested = out
        .margin
        .iter()
        .map(|(n, _)| n.span)
        .chain(out.margin_unplaced.iter().copied())
        .collect();
    let boxed = out.fragment.items.iter().find_map(|(at, item)| match item {
        FragmentItem::Group(group) => Some((at.y, at.y + group.size.height)),
        _ => None,
    });
    Laid {
        edges: boxed.unwrap_or((Abs::zero(), out.used)),
        bleed: Abs::zero(),
        reported,
        nested,
        note: note.clone(),
        first: out.fragment.first_baseline,
        part: out.point,
        items: out.fragment.items.clone(),
        height: out.used,
        gap,
    }
}

/// The marker of a note moved on from the page it is anchored on, waiting
/// for the page that sets the note, whose number it shows.
pub(super) struct Pending<'s> {
    /// The note.
    pub note: Location,
    /// The index of the page of its anchor.
    pub page: usize,
    /// Where the marker's line starts on that page: the margin column's
    /// left edge, and the anchor line's baseline, or the top of a leaf
    /// without text.
    pub at: Point,
    /// Whether that is a baseline, which the marker's own is level with;
    /// else its top is.
    pub text: bool,
    /// The margin column's width.
    pub width: Abs,
    /// The style of that page, which the marker is set in.
    pub style: &'s ComputedStyle,
    /// The tops and feet of the notes that page sets in its margin column,
    /// on the page: the marker stands clear of them.
    pub occupied: Vec<(Abs, Abs)>,
    /// The top and foot of that page's margin column, on the page.
    pub column: (Abs, Abs),
}

/// A marker that points to page `number`, `→ p. N` in the document's
/// language `lang`, or `→` to a page without a number, as a group with where
/// it stands on its page.
pub(super) fn marker(
    furnisher: &Furnisher<'_, '_>,
    pending: &Pending<'_>,
    number: &str,
    lang: &str,
) -> Option<(Point, Fragment)> {
    let polish = lang
        .split('-')
        .next()
        .is_some_and(|l| l.eq_ignore_ascii_case("pl"));
    let word = if polish { "s." } else { "p." };
    let text = match number {
        "" => "\u{2192}".into(),
        _ => ecow::eco_format!("\u{2192}\u{a0}{word}\u{a0}{number}"),
    };
    let shaped = (furnisher.furnish)(pending.style, None, &text)?;
    let (items, height) = furnisher.set(shaped, pending.width);
    let mut group = Fragment::new(Size::new(pending.width, height));
    for (pos, item) in &items {
        group.push(*pos, item.clone());
    }
    group.artifact = true;
    // Its baseline level with the anchor line's, or its top with the top of
    // a picture or a table row.
    let first = items
        .iter()
        .find_map(|(pos, item)| matches!(item, FragmentItem::Text(_)).then_some(pos.y))
        .unwrap_or(height);
    // Beside the anchor line, or else just below the notes that stand
    // there, or just above them where that passes the column's foot.
    let (head, foot) = pending.column;
    let beside = match pending.text {
        true => pending.at.y - first,
        // Inside the column, where the leaf is lower than the marker.
        false => pending.at.y.min(foot - height).max(head),
    };
    let mut boxes = pending.occupied.clone();
    boxes.sort_by(|a, b| a.0.to_pt().total_cmp(&b.0.to_pt()));
    let clear = |top: Abs| {
        boxes
            .iter()
            .all(|&(from, to)| !(top < to && top + height > from))
    };
    let mut below = beside;
    for &(from, to) in &boxes {
        if below < to && below + height > from {
            below = to + MARKER_GAP;
        }
    }
    let top = if below + height <= foot {
        below
    } else {
        let mut above = beside;
        for &(from, to) in boxes.iter().rev() {
            if above < to && above + height > from {
                above = from - MARKER_GAP - height;
            }
        }
        if above >= head && clear(above) {
            above
        } else {
            beside
        }
    };
    Some((Point::new(pending.at.x, top), group))
}
