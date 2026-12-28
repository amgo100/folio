//! Footnotes in the page builder (SPEC §7.8): the queue of notes a page
//! places at its foot, and how much of each it places.
//!
//! A footnote's note is a flow of its own ([`Note`]). As the page builder
//! considers where a page could end, the notes anchored in the lines above
//! that break join the page's notes, after the notes that earlier pages
//! carried over, and the space they take at the page's foot comes off the
//! space the body leaves for the flow (§7.1). For each break considered,
//! the notes are placed in order, each whole while it fits ([`NoteSet::place`]):
//!
//! - A note that does not fit whole is split between two of its lines,
//!   after as many as fit, and continues on the next page, where the notes
//!   carried over come first. Only the last note on a page is split, as in
//!   TeX, so the page ends at the first break whose notes are split.
//! - A note always starts on the page of its anchor: a break whose notes
//!   include one that cannot start, as none of its lines fits, is not
//!   taken, and the anchor's line moves to the next page. A note carried
//!   over that does not fit at all waits for the next page.
//! - A page must take its first line. If the notes anchored in it cannot
//!   start even when the notes carried over wait, the first line of each is
//!   placed anyway, overflowing the page, with a warning.
//!
//! The queue a page leaves for the next ([`Carried`]) is part of the layout
//! part of the flow state (§2.3): it decides the next page's breaks, so it
//! keys the page cache with where the page starts. A note is the same
//! wherever it is, so an unchanged page with notes is found in the cache
//! after an edit before it.
//!
//! The notes are set at the foot of the body, below a separator rule, each
//! as its block's boxes; the boxes of a note that starts on the page are
//! drawn inside the box of the paragraph it is anchored in, so that its
//! structure follows its anchor (§11.1), and those of a continued note in
//! the body.
//!
//! The queue holds positions and small data only, never fragments. The
//! notes anchored in a layout container's child flow join a page's notes
//! at the container's leaf, and `run::break_page` lays the container out
//! again in less room where they do not fit (§3.3); a container that asks
//! for its notes in its regions (`LayoutCx::notes_in_regions`) has another
//! set of notes placed against each region's height, and the rest of a note
//! goes on in the region after it, with the place where that one starts
//! (D-2017-1).

use folio_syntax::Span;
use std::sync::Arc;

use ecow::EcoVec;

use folio_component::{Abs, Color, FragmentItem, Paint, Path, Point, Shape, SourceRef, Stroke};

use super::flow::{Band, Boundary, Float, Flow, Item, Leaf, Note, Walk};
use super::master::BaselineGrid;
use super::page::{PageRequest, Run, State};

/// The space between the body's content and the first note: the separator
/// rule stands in it.
pub const SKIP: Abs = Abs::pt(9.0);

/// How far above the top of the first note the separator rule's middle is.
pub const RULE_ABOVE: Abs = Abs::pt(3.0);

/// How thick the separator rule is.
const RULE: Abs = Abs::pt(0.5);

/// The cost of a page break whose notes are split: a note is easier to
/// read on one page (TeX's `\interfootnotelinepenalty`).
pub(super) const NOTE_SPLIT: f64 = 100.0;

/// Lengths closer than this, in points, are equal.
const EPSILON: f64 = 1e-6;

/// A note that a page carries over to the next: what is left of it starts
/// there, before the notes anchored on that page.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(super) struct Carried {
    /// The note.
    pub note: Arc<Note>,
    /// Where in its flow it continues.
    pub from: State,
}

/// The notes of a page: those carried over, then those anchored in the
/// lines the page builder has read, in order.
pub(super) struct NoteSet<'a> {
    page: &'a PageRequest<'a>,
    pub(super) runs: Vec<NoteRun<'a>>,
    /// How many of the runs were carried over.
    carried: usize,
    /// The margin notes anchored where no margin column sets them, in a
    /// table cell or a note, or a layout container inside one: they are
    /// not placed, and never at the page's foot (SPEC §7.6, D-81-1).
    pub(super) unplaced: Vec<(usize, Span)>,
}

/// A note of a page, from where it starts on the page.
pub(super) struct NoteRun<'a> {
    /// The note.
    pub note: &'a Arc<Note>,
    /// The leaf of the body's run whose line anchors it, or `None` for a
    /// note carried over.
    pub anchor: Option<usize>,
    /// Where in its flow it starts on the page.
    pub from: State,
    /// Its leaves from there, all read.
    pub run: Run<'a>,
    /// How tall its first `j + 1` leaves are, by `j`: from the padding and
    /// borders of the blocks that start before the first to those of the
    /// blocks that end after the last.
    heights: Vec<Abs>,
    /// The space between it and the note before it on the page.
    gap: Abs,
    /// Whether its first leaf is the mark of a continued note, which is
    /// never placed alone.
    marked: bool,
    /// For a note anchored in a band of a grid, where in the band: the
    /// band's leaf in the flow, the cells and leaves that lead to the line,
    /// the line, and the anchor's place in it. The notes of a band are in
    /// this order, which is the order of their numbers, whichever part of
    /// the band reads them (SPEC §7.4). Those of a paragraph with floats
    /// beside it, and of those floats, are in the order of its text.
    key: Option<BandKey>,
    /// Whether it is anchored in a float placed on the page (D-80-4): it is
    /// drawn in the body, and where it cannot start it waits for the next
    /// page as a note carried over does.
    pub floated: bool,
}

/// Where in a band a note is anchored ([`NoteRun::key`]).
type BandKey = (usize, Vec<(usize, usize)>, usize, usize);

/// How much of each note of a set a page places.
#[derive(Debug, Clone, Default)]
pub(super) struct Placement {
    /// How many leaves of each note it places, in the order of the set's
    /// runs when it was made; the runs past the end place none. The notes
    /// of a band may be put before notes read earlier
    /// ([`NoteSet::insert`]), so a placement made at an earlier break fits
    /// the set once the notes anchored after that break are left out
    /// ([`NoteSet::keep_before`]).
    pub leaves: Vec<usize>,
    /// How tall the notes are with the separator: zero when none is placed.
    pub height: Abs,
    /// Whether every note anchored on the page starts on it.
    pub ok: bool,
    /// Whether a note is split, or a note carried over waits: the page can
    /// take no more lines.
    pub split: bool,
    /// How far the notes reach below the page's foot.
    pub overflow: Abs,
}

impl<'a> NoteSet<'a> {
    /// The notes that `page` starts with: those carried over.
    pub(super) fn new(page: &'a PageRequest<'a>) -> Self {
        let mut set = Self {
            page,
            runs: Vec::new(),
            carried: 0,
            unplaced: Vec::new(),
        };
        for carried in page.queue {
            set.push(&carried.note, carried.from.clone(), None);
        }
        set.carried = set.runs.len();
        set
    }

    /// Adds the notes anchored in leaf `k` of the body's run `body`: in the
    /// line it is.
    pub(super) fn anchor(&mut self, body: &Run<'a>, k: usize) {
        let leaf = &body.leaves[k];
        // A part of a band of a grid anchors the notes of the lines of its
        // cells it places, in the order of the cells (SPEC §7.4).
        if let Some(piece) = &leaf.piece {
            let flow: &'a Flow = body.flow;
            let Leaf::Band(band) = &flow.items[leaf.item].leaf else {
                return;
            };
            if piece.repeat {
                return;
            }
            // At the width the page sets it at.
            let band = band.variant(band.index_of(&piece.band));
            for cell_line in &piece.lines {
                // Through the bands of grids nested in the cells.
                let mut band: &'a Band = band;
                let mut found = None;
                for (n, &(cell, item)) in cell_line.path.iter().enumerate() {
                    let Some(leaf) = band.cells.get(cell).and_then(|c| c.flow.items.get(item))
                    else {
                        break;
                    };
                    match &leaf.leaf {
                        Leaf::Band(inner) if n + 1 < cell_line.path.len() => {
                            band = inner;
                        }
                        leaf if n + 1 == cell_line.path.len() => found = Some(leaf),
                        _ => break,
                    }
                }
                let info = match (found, cell_line.line) {
                    (Some(Leaf::Paragraph(info)), Some(_)) => info,
                    // A blank leaf of hidden content in the cell (SPEC §6.3).
                    (Some(Leaf::Box(object)), None) => {
                        for note in &object.notes {
                            let key = (leaf.item, cell_line.path.to_vec(), 0, 0);
                            self.insert(note, k, key);
                        }
                        continue;
                    }
                    _ => continue,
                };
                let Some(range) = cell_line
                    .line
                    .and_then(|line| info.layout.lines.get(line))
                    .map(|l| l.range.clone())
                else {
                    continue;
                };
                let line = cell_line.line.unwrap_or(0);
                for anchor in &info.notes {
                    let at = anchor.range.start;
                    if range.start <= at && (at < range.end || at == range.start) {
                        let key = (leaf.item, cell_line.path.to_vec(), line, at);
                        self.insert(&anchor.note, k, key);
                    }
                }
            }
            return;
        }
        // A layout container's part anchors the notes of the child flow
        // between where it starts and where it ends, which go to the foot
        // of the page (SPEC §3.3, §7.8).
        if let (Some(laid), Leaf::Container(container)) =
            (&leaf.container, &body.flow.items[leaf.item].leaf)
        {
            if laid.page_notes {
                for note in notes_between(
                    &container.flow,
                    &laid.from,
                    &laid.to,
                    container.body,
                    self.page,
                ) {
                    // Its margin notes go to the margin column with their
                    // lines (`Laid::margin`).
                    if note.margin.is_none() {
                        self.push(note, State::START, Some(k));
                    }
                }
            }
            // Where no margin column sets them, in a cell or a note, they
            // are errors, as a cell's own are (SPEC §7.6, D-81-1).
            if !body.is_main() {
                for (note, _) in &laid.margin {
                    self.unplaced.push((k, note.span));
                }
            }
            return;
        }
        // A blank leaf of hidden content anchors the blank notes of what it
        // stands for (SPEC §6.3), but for margin notes, which take no room
        // at the page's foot.
        if let Leaf::Box(object) = &body.flow.items[leaf.item].leaf {
            for note in &object.notes {
                if note.margin.is_some() {
                    continue;
                }
                self.push(note, State::START, Some(k));
            }
            return;
        }
        let Some((paragraph, line)) = &leaf.line else {
            return;
        };
        let range = &paragraph.layout.lines[*line].range;
        // The notes of the flow's paragraph, which outlives the run: a
        // paragraph broken again at another width has the same.
        let Leaf::Paragraph(info) = &body.flow.items[leaf.item].leaf else {
            return;
        };
        for anchor in &info.notes {
            let at = anchor.range.start;
            // A margin note in the body is set in the margin column, or is
            // an error where the page has none (SPEC §7.6, D-81-1); never
            // at the foot.
            if range.start <= at
                && (at < range.end || at == range.start)
                && !(body.is_main() && anchor.note.margin.is_some())
            {
                // Among the notes of the floats beside it, in the order of
                // the text (D-1778-1).
                if body.flow.items[leaf.item].wraps.is_empty() {
                    self.push(&anchor.note, State::START, Some(k));
                } else {
                    self.insert(&anchor.note, k, (leaf.item, Vec::new(), 0, at));
                }
            }
        }
    }

    /// Adds the notes of a `wrap` float placed beside the paragraph that is
    /// leaf `item` of the flow and starts at leaf `k` of the body's run,
    /// whose anchor is at `at` in its text: before the notes of the lines
    /// after the anchor, which are read later (D-1778-1).
    pub(super) fn beside(
        &mut self,
        notes: &'a EcoVec<Arc<Note>>,
        k: usize,
        item: usize,
        at: usize,
    ) {
        let from = self.runs.len();
        self.float(notes, k);
        for run in &mut self.runs[from..] {
            run.key = Some((item, Vec::new(), 0, at));
        }
    }

    /// Adds the notes of a float placed on the page (D-80-4), anchored in
    /// leaf `k` of the body's run, or the page's first for a float placed
    /// as the page starts.
    pub(super) fn float(&mut self, notes: &'a EcoVec<Arc<Note>>, k: usize) {
        for note in notes {
            let mut run = self.run(note, State::START, Some(k));
            run.floated = true;
            self.runs.push(run);
            self.link(self.runs.len() - 1);
        }
    }

    fn push(&mut self, note: &'a Arc<Note>, from: State, anchor: Option<usize>) {
        if note.margin.is_some() {
            self.unplaced.push((anchor.unwrap_or(0), note.span));
            return;
        }
        let run = self.run(note, from, anchor);
        self.runs.push(run);
        self.link(self.runs.len() - 1);
    }

    /// Adds a note anchored in leaf `k`, a part of a band, at `key`: after
    /// the notes of the band anchored on the page before it, and before
    /// those after it, whichever part read them.
    fn insert(&mut self, note: &'a Arc<Note>, k: usize, key: BandKey) {
        if note.margin.is_some() {
            self.unplaced.push((k, note.span));
            return;
        }
        let mut run = self.run(note, State::START, Some(k));
        let at = (self.carried..self.runs.len())
            .find(|&i| {
                self.runs[i]
                    .key
                    .as_ref()
                    .is_some_and(|other| other.0 == key.0 && *other > key)
            })
            .unwrap_or(self.runs.len());
        run.key = Some(key);
        self.runs.insert(at, run);
        self.link(at);
        if at + 1 < self.runs.len() {
            self.link(at + 1);
        }
    }

    /// Leaves out the notes anchored in leaf `end` of the body's run or
    /// after it, which belong to the next page, and spaces the rest again.
    pub(super) fn keep_before(&mut self, end: usize) {
        let before = self.runs.len();
        self.runs.retain(|run| run.anchor.is_none_or(|k| k < end));
        self.unplaced.retain(|(k, _)| *k < end);
        if self.runs.len() != before {
            for i in 0..self.runs.len() {
                self.link(i);
            }
        }
    }

    /// Computes the space between note `i` and the note before it.
    fn link(&mut self, i: usize) {
        let gap = match (
            i.checked_sub(1).map(|p| &self.runs[p]),
            self.runs[i].run.leaves.first(),
        ) {
            (Some(prev), Some(first)) => between(&prev.note.flow.end, &first.before),
            _ => Abs::zero(),
        };
        self.runs[i].gap = gap;
    }

    /// A note of the page from `from`, anchored in leaf `anchor` of the
    /// body's run, with its leaves read and their heights.
    fn run(&self, note: &'a Arc<Note>, from: State, anchor: Option<usize>) -> NoteRun<'a> {
        let mut run = Run::of_note(self.page, note, from.clone());
        run.note_grid = self.grid();
        let mut n = 0;
        while run.get(n).is_some() {
            n += 1;
        }
        // What is left of a note carried over starts with its mark; a note
        // of a float that waited starts whole.
        let marked = anchor.is_none() && from != State::START && n > 0 && note.mark.is_some();
        if let Some(mark) = note.mark.as_ref().filter(|_| marked) {
            run.prepend(mark);
            n += 1;
        }
        let mut heights = Vec::with_capacity(n);
        let mut y = match run.leaves.first() {
            Some(first) => first.before.walk(Walk::Top, |_, _| {}),
            None => Abs::zero(),
        };
        for j in 0..n {
            // Its lines on the grid of notes, from its top (SPEC §7.3).
            y += run.snap(j, y, false);
            y += run.leaves[j].height();
            heights.push(self.whole(y + run.boundary(j + 1).walk(Walk::Bottom, |_, _| {})));
            if j + 1 < n {
                y += run.boundary(j + 1).gap();
            }
        }
        NoteRun {
            note,
            anchor,
            from,
            run,
            heights,
            gap: Abs::zero(),
            marked,
            key: None,
            floated: false,
        }
    }

    /// Places the notes in `space`, the height the body leaves below its
    /// content. With `force`, for a page's first leaf, which it must take,
    /// the notes anchored in it start even where they do not fit: the
    /// notes carried over wait for them, or else they overflow the page.
    pub(super) fn place(&self, space: Abs, force: bool) -> Placement {
        if self.runs.is_empty() {
            return Placement {
                ok: true,
                ..Placement::default()
            };
        }
        let placed = self.try_place(space, false, false);
        if placed.ok || !force {
            return placed;
        }
        let placed = self.try_place(space, true, false);
        if placed.ok {
            return placed;
        }
        self.try_place(space, true, true)
    }

    /// Places the notes in order in `space`: whole while they fit, then the
    /// next split after as many leaves as fit. With `defer`, the notes
    /// carried over wait for the next page; with `overflow`, a note
    /// anchored on the page places its first leaf even where it does not
    /// fit.
    fn try_place(&self, space: Abs, defer: bool, overflow: bool) -> Placement {
        let avail = space - SKIP;
        let mut out = Placement {
            ok: true,
            ..Placement::default()
        };
        let mut used = Abs::zero();
        // The last note placed, which the next is spaced from.
        let mut last: Option<usize> = None;
        for (i, run) in self.runs.iter().enumerate() {
            let carried = i < self.carried;
            if defer && carried {
                // It waits for the next page; the notes anchored here start.
                out.leaves.push(0);
                continue;
            }
            if out.split && (carried || !overflow) {
                out.leaves.push(0);
                out.ok &= carried;
                continue;
            }
            let gap = last.map_or(Abs::zero(), |prev| self.gap(prev, out.leaves[prev], i));
            let n = run.heights.len();
            let fits = |h: Abs| (used + gap + h).to_pt() <= avail.to_pt() + EPSILON;
            if n == 0 {
                out.leaves.push(0);
                continue;
            }
            if fits(run.heights[n - 1]) {
                used += gap + run.heights[n - 1];
                out.leaves.push(n);
                last = Some(i);
                continue;
            }
            let mut m = 0;
            while m + 1 < n && fits(run.heights[m]) {
                m += 1;
            }
            if run.marked && m == 1 {
                m = 0;
            }
            if m == 0 && !carried {
                if overflow {
                    m = 1;
                    out.overflow = out.overflow.max(used + gap + run.heights[0] - avail);
                } else {
                    out.ok = false;
                }
            }
            if m > 0 {
                used += gap + run.heights[m - 1];
                last = Some(i);
            }
            out.leaves.push(m);
            out.split = true;
        }
        if defer && self.carried > 0 {
            // The notes that wait leave the page no room for more lines.
            out.split = true;
        }
        if last.is_some() {
            out.height = SKIP + used;
        }
        out
    }

    /// The space between note `prev`, of which the page places `placed`
    /// leaves, and note `next`, both on the page: the gap computed against
    /// the note before `next` when that is `prev` and whole, else the
    /// boundary after `prev`'s last leaf placed joined with `next`'s first.
    pub(super) fn gap(&self, prev: usize, placed: usize, next: usize) -> Abs {
        let before = &self.runs[prev];
        let whole = placed == before.heights.len();
        if prev + 1 == next && whole {
            return self.whole(self.runs[next].gap);
        }
        self.whole(match self.runs[next].run.leaves.first() {
            Some(first) => between(before.run.boundary(placed), &first.before),
            None => Abs::zero(),
        })
    }

    /// The grid of the page's notes (`footnote-grid`, SPEC §7.3): its
    /// lines from the top of each note, every note and the space between
    /// two a whole number of its steps tall, so that the lines of notes
    /// stand on it from the foot of the body up.
    fn grid(&self) -> Option<BaselineGrid> {
        self.page.note_grid.map(|step| BaselineGrid {
            step,
            offset: Abs::zero(),
        })
    }

    /// `height` as the notes take it: rounded up to whole steps of the
    /// grid of notes, where the page has one.
    pub(super) fn whole(&self, height: Abs) -> Abs {
        match self.grid() {
            Some(grid) => grid.whole(height),
            None => height,
        }
    }

    /// The first leaf of the first note, which a page that holds nothing
    /// else must take even where it overflows the page, `space` high.
    pub(super) fn place_first(&self, space: Abs) -> Placement {
        let mut leaves = vec![0; self.runs.len()];
        let Some(run) = self.runs.first().filter(|r| !r.heights.is_empty()) else {
            return Placement {
                ok: true,
                leaves,
                ..Placement::default()
            };
        };
        // A mark goes with the line after it.
        let take = if run.marked { 2 } else { 1 }.min(run.heights.len());
        leaves[0] = take;
        let height = SKIP + run.heights[take - 1];
        Placement {
            leaves,
            height,
            ok: true,
            split: true,
            overflow: (height - space).max(Abs::zero()),
        }
    }

    /// The notes that a page placed as `placed` carries over to the next:
    /// those it split, and those carried over that waited, in order.
    pub(super) fn carried(&self, placed: &Placement) -> Vec<Carried> {
        let mut out = Vec::new();
        for (i, run) in self.runs.iter().enumerate() {
            let m = placed.leaves.get(i).copied().unwrap_or(0);
            if m == run.heights.len() && m > 0 {
                continue;
            }
            if m == 0 && run.anchor.is_some() && !run.floated && !run.heights.is_empty() {
                // A note that cannot start is left to its anchor's page.
                continue;
            }
            if run.heights.is_empty() {
                continue;
            }
            out.push(Carried {
                note: run.note.clone(),
                from: if m == 0 {
                    run.from.clone()
                } else {
                    run.run.state_at(m, &run.from)
                },
            });
        }
        out
    }
}

/// The notes anchored in `flow`, a layout container's child flow built
/// for a body `body` wide, from `from` to `to`, in the order of their
/// anchors: in the lines of a paragraph the part starts or ends inside,
/// broken at the width the part broke it at, those of the lines between;
/// of a band or nested container the part starts with, all.
fn notes_between<'a>(
    flow: &'a Flow,
    from: &State,
    to: &State,
    body: Abs,
    page: &PageRequest<'_>,
) -> Vec<&'a Arc<Note>> {
    let mut out = Vec::new();
    let end = to.item.min(flow.items.len());
    let inside =
        |state: &State| state.line > 0 || !state.band.is_empty() || state.container.is_some();
    let last = if inside(to) { end + 1 } else { end };
    for i in from.item..last.min(flow.items.len()) {
        let continued = i == from.item && inside(from);
        match &flow.items[i].leaf {
            Leaf::Paragraph(info) => {
                let lo = if i == from.item { from.line } else { 0 };
                let hi = if i == to.item && to.line > 0 {
                    Some(to.line)
                } else {
                    None
                };
                if lo == 0 && hi.is_none() {
                    out.extend(info.notes.iter().map(|a| &a.note));
                    continue;
                }
                let width = if hi.is_some() { to.width } else { from.width };
                let (broken, _) = info.at_width(body, width, page.caches);
                let lines = &broken.layout.lines;
                let hi = hi.unwrap_or(lines.len()).min(lines.len());
                let (Some(start), Some(stop)) = (
                    lines.get(lo).map(|l| l.range.start),
                    hi.checked_sub(1)
                        .and_then(|h| lines.get(h))
                        .map(|l| l.range.end),
                ) else {
                    continue;
                };
                out.extend(
                    info.notes
                        .iter()
                        .filter(|a| start <= a.range.start && a.range.start < stop.max(start + 1))
                        .map(|a| &a.note),
                );
            }
            leaf if !continued => all_notes(leaf, &mut out),
            _ => {}
        }
    }
    out
}

/// The notes anchored anywhere in `leaf`, in order.
fn all_notes<'a>(leaf: &'a Leaf, out: &mut Vec<&'a Arc<Note>>) {
    match leaf {
        Leaf::Paragraph(info) => out.extend(info.notes.iter().map(|a| &a.note)),
        Leaf::Box(object) => out.extend(object.notes.iter()),
        // A container in a cell sets its notes in its own region.
        Leaf::Band(band) => {
            for cell in &band.cells {
                for item in &cell.flow.items {
                    if !matches!(item.leaf, Leaf::Container(_)) {
                        all_notes(&item.leaf, out);
                    }
                }
            }
        }
        Leaf::Container(container) => {
            for item in &container.flow.items {
                all_notes(&item.leaf, out);
            }
        }
        Leaf::Empty => {}
    }
}

/// The notes anchored in leaf `item` of `flow`, in its grid at every width
/// and in the floats beside it and before it, or for the flow's length in the
/// floats after its last leaf, in a fixed order: how a place in a container's
/// child flow names a note.
pub(super) fn item_notes(flow: &Flow, item: usize) -> Vec<&Arc<Note>> {
    fn floats<'a>(floats: impl Iterator<Item = &'a Arc<Float>>, out: &mut Vec<&'a Arc<Note>>) {
        out.extend(floats.flat_map(|float| float.notes.iter()));
    }
    fn band<'a>(of: &'a Band, out: &mut Vec<&'a Arc<Note>>) {
        for inner in of.cells.iter().flat_map(|cell| &cell.flow.items) {
            add(inner, out);
        }
        for other in &of.others {
            band(other, out);
        }
    }
    fn add<'a>(item: &'a Item, out: &mut Vec<&'a Arc<Note>>) {
        match &item.leaf {
            Leaf::Paragraph(info) => out.extend(info.notes.iter().map(|a| &a.note)),
            Leaf::Box(object) => out.extend(object.notes.iter()),
            Leaf::Band(of) => band(of, out),
            Leaf::Container(container) => {
                for inner in &container.flow.items {
                    add(inner, out);
                }
                floats(container.flow.floats.iter(), out);
            }
            Leaf::Empty => {}
        }
        floats(item.floats.iter(), out);
        floats(item.wraps.iter().map(|wrap| &wrap.float), out);
    }
    let mut out = Vec::new();
    match flow.items.get(item) {
        Some(item) => add(item, &mut out),
        None => floats(flow.floats.iter(), &mut out),
    }
    out
}

/// The space between the end of one note and the start of the next on a
/// page, besides the padding and borders that each note's height counts:
/// the spaces of their blocks, collapsed, and the leading around them.
fn between(end: &Boundary, start: &Boundary) -> Abs {
    let mut joined = end.clone();
    joined.parts.extend(start.parts.iter().cloned());
    joined.gap() - end.walk(Walk::Bottom, |_, _| {}) - start.walk(Walk::Top, |_, _| {})
}

/// Whether `item` is the separator rule of a body `width` wide, as
/// [`separator`] draws it: by what it is, not by where it stands, so that a
/// rule or background in the flow is not taken for it.
pub(super) fn is_separator(item: &FragmentItem, width: Abs) -> bool {
    *item == separator(Abs::zero(), width, false).1
}

/// How long the separator rule is above the notes of a body `width` wide.
pub fn rule_length(width: Abs) -> Abs {
    width / 3.0
}

/// The separator rule above the notes whose top is at `top`, for a body
/// `width` wide: a third of it, from its start, which is its right edge
/// when the notes' language runs right to left (`rtl`).
pub(super) fn separator(top: Abs, width: Abs, rtl: bool) -> (Point, FragmentItem) {
    let y = top + SKIP - RULE_ABOVE;
    let mut path = Path::new();
    path.move_to(Point::new(Abs::zero(), Abs::zero()));
    path.line_to(Point::new(rule_length(width), Abs::zero()));
    let stroke = Stroke::solid(Paint::Solid(Color::BLACK), RULE);
    let x = if rtl {
        width - rule_length(width)
    } else {
        Abs::zero()
    };
    (
        Point::new(x, y),
        FragmentItem::shape(Shape::stroked(path, stroke), SourceRef::DETACHED),
    )
}
