//! Assembling a page: its leaves, the blocks around them and the bands of
//! grids drawn into a fragment.

use std::sync::Arc;

use ecow::EcoVec;
use folio_component::{
    Abs, Fragment, FragmentItem, Location, ObjectBox, Path, PathItem, Point, Shape, Size, Stroke,
};

use super::super::flow::{Item, KEEP, Leaf, Level, Note, Part, Walk};
use super::super::footnote::{self, NoteSet};
use super::super::master::{BlockBox, MAX_RULE_LINES, PageMaster, Radius, unseen};
use super::super::math::from_bez;
use super::super::overlay::Over;
use super::super::set::set_line;
use super::State;
use super::floats::{Area, FloatSet, Step, walk_here};
use super::run::{Break, Piece, Placed, Placing, Reach, Run};
use crate::span_map::source_ref;
use crate::text::TextBackdrop;

/// A stretch of the margin column that a block reaching into it covers,
/// from the top of the body (SPEC §7.6).
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub(in crate::layout) struct Keepout {
    /// The top of the block's margin box.
    pub(in crate::layout) from: Abs,
    /// The foot of its margin box.
    pub(in crate::layout) to: Abs,
    /// The heights of the body's first line below it on the page, if any.
    pub(in crate::layout) next: Option<Level>,
}

/// A slice of a block broken across pages whose backdrop is cut at its
/// breaks (`backdrop-break: slice`, SPEC §5.3): drawn once every page is
/// laid out, when the box its slices make when stacked is known
/// ([`super::slice_backdrops`]).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(in crate::layout) struct Slice {
    /// The element instance whose block it is.
    pub(in crate::layout) location: Location,
    /// How many of the boxes around it are the same instance's: a part of
    /// a template stands in its element's box, at the same location.
    pub(in crate::layout) depth: usize,
    /// The block's backdrop.
    pub(in crate::layout) backdrop: Arc<TextBackdrop>,
    /// The size of the slice's border box.
    pub(in crate::layout) size: Size,
    /// Whether the block starts on the page, and whether it ends there.
    pub(in crate::layout) starts: bool,
    pub(in crate::layout) ends: bool,
    /// Where among the items of the slice's fragment the backdrop goes:
    /// after its background and borders, before its content.
    pub(in crate::layout) index: usize,
    /// Where the block's own grid goes: after its background, below its
    /// borders.
    pub(in crate::layout) below: usize,
    /// The radii of the slice's corners, which the grid keeps inside.
    pub(in crate::layout) radii: [Abs; 4],
}

/// A page's body assembled: its fragment, how tall its content is, the
/// sidenotes anchored in its lines with their anchor lines' baselines, the
/// keepouts of its margin column, the baselines of its lines of text from
/// the top of the body, and the slices whose backdrops wait for every page.
pub(super) type Assembled = (
    Fragment,
    Abs,
    Vec<(Arc<Note>, Level)>,
    Vec<Keepout>,
    Vec<Abs>,
    Vec<Slice>,
    Option<Abs>,
);

/// Items positioned from the top-left of the body.
pub(super) type Items = Vec<(Point, FragmentItem)>;

/// A block open on the page being assembled.
pub(super) struct OpenBox {
    block: Arc<BlockBox>,
    /// The location of the element instance it is the box of.
    location: Location,
    /// The top of its box on the page, from the top of the body.
    top: Abs,
    /// Whether it started on an earlier page.
    continued: bool,
    /// Whether it, or a block around it, takes in the page's margin
    /// column (SPEC §7.1): its box is widened into the column.
    extended: bool,
    /// How the blocks inside it are placed against the flow (#1649).
    inside: Placing,
    /// Its content, positioned from the top-left of the body.
    items: Vec<(Point, FragmentItem)>,
    /// The ruled lines its content lies over (`display: overlay`, SPEC
    /// §6.3), drawn behind it.
    rules: Items,
    /// Where the first of those lines not drawn yet is, once a leaf that
    /// lies over them is laid on the page.
    next_rule: Option<Abs>,
    /// Where it is taken to be while no leaf laid on the page says: a step
    /// below the top of the page.
    rough_rule: Option<Abs>,
    /// Its first and last baselines, from the top of the body.
    baselines: Option<(Abs, Abs)>,
}

/// A page being assembled.
pub(super) struct Assembler {
    open: Vec<OpenBox>,
    /// The body's content.
    items: Vec<(Point, FragmentItem)>,
    baselines: Option<(Abs, Abs)>,
    /// How much wider the page's body is than the master's, and so every
    /// block on it.
    widen: Abs,
    /// Where the outermost box ends at the least, from the top of the
    /// body: the foot of a cell's row (SPEC §7.4); else zero.
    floor: Abs,
    /// Whether the outermost box goes on past the page, though its content
    /// ends on it: a cell's, whose row goes on.
    goes_on: bool,
    /// The sidenotes anchored in the lines laid, each with its anchor
    /// line's baseline from the top of the body (SPEC §7.6).
    pub(super) margin: Vec<(Arc<Note>, Level)>,
    /// How far the blocks that take in the page's margin column reach
    /// into it, and whether the column is in the outer margin (SPEC §7.1);
    /// `None` where blocks keep their widths: in notes and cells, and on a
    /// page without a margin column.
    extent: Option<(Reach, bool)>,
    /// The stretches of the margin column the blocks that reach into it
    /// cover, from their margin boxes' tops to their feet, from the top of
    /// the body: the column's keepouts (SPEC §7.6).
    pub(super) keepouts: Vec<(Abs, Abs)>,
    /// The heights of the body's lines, from the top of the body, where
    /// blocks reach into a margin column: a note moved past a keepout is
    /// level with the first line after it.
    lines: Vec<Level>,
    /// The baselines of the lines of text it sets itself, from the top of
    /// the body, in order (`Page::baselines`), and those of the layout
    /// containers it places: not those of a grid's cells, a display, an
    /// object or a float, which other assemblers set or which are not
    /// lines of text.
    all: Vec<Abs>,
    /// The slices of broken blocks whose backdrops wait for every page to
    /// be laid out (SPEC §5.3), where the assembler records them: in the
    /// body of a page of the main flow. Elsewhere (notes, a layout
    /// container's regions) a slice draws its backdrop whole.
    slices: Option<Vec<Slice>>,
    /// The radii a grid cell's box takes at its grid's rounded corners
    /// ([`super::super::flow::BandCell::outer`]), for the outermost block
    /// opened: the cell's own.
    outer: Option<[Radius; 4]>,
    /// Whether the leaf being laid is one its request seeks the baseline of
    /// ([`super::run::PageRequest::sought`]), and the first found.
    sought: bool,
    point: Option<Abs>,
}

/// A ruled line of `block`, `width` wide.
fn rule(block: &BlockBox, stroke: &Stroke, width: Abs) -> FragmentItem {
    let mut path = Path::new();
    path.move_to(Point::zero());
    path.line_to(Point::new(width, Abs::zero()));
    FragmentItem::shape(Shape::stroked(path, stroke.clone()), source_ref(block.span))
}

/// The ruled lines of `block` (`rule-lines`, SPEC §6.3) that `fragment`, a
/// fragment of the block, draws itself: the left end of each at the foot of
/// its rule, from the fragment's top-left corner, how long it is and its
/// stroke, which tells the lines of an element from those of a part that
/// shares its place in the source. A writer that draws them as shapes of its
/// own reads them here (§11.3).
pub fn ruled_lines<'f>(block: &BlockBox, fragment: &'f Fragment) -> Vec<(Point, Abs, &'f Stroke)> {
    if block.rules.as_ref().is_none_or(|r| r.stroke.is_none()) {
        return Vec::new();
    }
    let source = source_ref(block.span);
    let inset = block.inset();
    let near = |a: Abs, b: Abs| (a - b).to_pt().abs() < 0.01;
    let length = (fragment.size.width - inset.left - inset.right).max(Abs::pt(1.0));
    fragment
        .items
        .iter()
        .filter_map(|(at, item)| {
            // As [`rule`] makes them, where a border starts within its path.
            let FragmentItem::Shape {
                shape, source: of, ..
            } = item
            else {
                return None;
            };
            let (stroke, None) = (shape.stroke.as_ref()?, &shape.fill) else {
                return None;
            };
            let [PathItem::MoveTo(from), PathItem::LineTo(to)] = &shape.path.0[..] else {
                return None;
            };
            let rule = *of == source
                && *from == Point::zero()
                && to.y == Abs::zero()
                && near(to.x, length)
                && near(at.x, inset.left);
            rule.then(|| {
                let foot = Point::new(at.x, at.y + stroke.thickness / 2.0);
                (foot, to.x, stroke)
            })
        })
        .collect()
}

impl Assembler {
    /// Handles a block that ends or starts at `y`.
    fn event(&mut self, part: &Part, y: Abs) {
        match part {
            Part::Open(block, location) => self.open_box(block, *location, y, false),
            Part::Close => self.close(y, false),
            _ => {}
        }
    }

    /// Opens a block at `y`, which started on an earlier page where
    /// `continued`: widened into the margin column where it or a block
    /// around it takes the column in (SPEC §7.1).
    fn open_box(&mut self, block: &Arc<BlockBox>, location: Location, y: Abs, continued: bool) {
        let at = self
            .open
            .last()
            .map_or(Placing::body(self.widen), |o| o.inside);
        let (reach, outer) = self.extent.unwrap_or_default();
        let (block, inside) = at.place(block, reach, |b| {
            self.extent.is_some() && b.extend.covers(outer)
        });
        let extended = inside.extended;
        let block = match self.outer {
            Some(outer) if self.open.is_empty() => rounded_at(&block, outer),
            _ => block,
        };
        self.open.push(OpenBox {
            block,
            location,
            top: y,
            continued,
            extended,
            inside,
            items: Vec::new(),
            rules: Vec::new(),
            next_rule: None,
            rough_rule: None,
            baselines: None,
        });
    }

    /// The innermost of the blocks `stack`, placed as the blocks open on
    /// the page are: widened with the page's body and into the margin
    /// column (SPEC §3.3, §7.1), and placed again where `width` sizes it
    /// (#1649).
    fn innermost(&self, stack: &[(Arc<BlockBox>, Location)]) -> Option<Arc<BlockBox>> {
        self.placed(stack).0
    }

    /// How the blocks inside the innermost of `stack` are placed, as
    /// [`Self::innermost`] places it.
    fn placed(&self, stack: &[(Arc<BlockBox>, Location)]) -> (Option<Arc<BlockBox>>, Placing) {
        let (reach, outer) = self.extent.unwrap_or_default();
        let covers = |b: &BlockBox| self.extent.is_some() && b.extend.covers(outer);
        Placing::of(stack.iter().map(|(b, _)| b), self.widen, reach, covers)
    }

    /// How many items the innermost open block, or the body, holds.
    fn added(&self) -> usize {
        self.open.last().map_or(self.items.len(), |o| o.items.len())
    }

    /// Moves the items added to the innermost open block, or the body,
    /// since it held `mark`, `dx` to the right.
    fn shift_since(&mut self, mark: usize, dx: Abs) {
        if dx == Abs::zero() {
            return;
        }
        let items = match self.open.last_mut() {
            Some(open) => &mut open.items,
            None => &mut self.items,
        };
        for (pos, _) in &mut items[mark..] {
            pos.x += dx;
        }
    }

    /// Ends the innermost block at `y`: where its box ends, or the foot of
    /// the page's content when it continues on the next page.
    fn close(&mut self, y: Abs, continues: bool) {
        let Some(mut open) = self.open.pop() else {
            return;
        };
        // The lines of a cell that has ended do not go on with its box.
        let ruled = continues.then_some(if self.open.is_empty() {
            y.max(self.floor)
        } else {
            y
        });
        let (y, continues) = if self.open.is_empty() {
            (y.max(self.floor), continues || self.goes_on)
        } else if continues {
            // A box inside a cell goes on to the foot of the cell's.
            (y.max(self.floor), true)
        } else {
            (y, false)
        };
        let block = &open.block;
        let top = open.top;
        // The next leaf over its ruled lines is on another page: it draws
        // those down to the foot of this one itself, such as beside what a
        // block in it with a `min-height` leaves empty.
        if let Some(foot) = ruled
            && let Some(grid) = block.lines()
            && let Some(stroke) = block.rules.as_ref().and_then(|r| r.stroke.as_ref())
        {
            let (x, width) = block.content();
            // Without a leaf on the page, such as in a cell that finished on
            // an earlier one, a block that started before it has none.
            let first = (!open.continued).then(|| top + block.inset().top + grid.step);
            let mut next = open.next_rule.or(open.rough_rule).or(first);
            while let Some(line) = next
                && (line - foot).to_pt() <= 1e-6
                && open.rules.len() < MAX_RULE_LINES
            {
                open.rules.push((
                    Point::new(x, line - stroke.thickness / 2.0),
                    rule(block, stroke, width),
                ));
                next = Some(line + grid.step);
            }
        }
        // The outermost block that reaches into the margin column keeps
        // notes out of the column beside its margin box (SPEC §7.6).
        if open.extended && !self.open.last().is_some_and(|o| o.extended) {
            let from = if open.continued {
                top
            } else {
                top - block.space_before
            };
            let to = if continues { y } else { y + block.space_after };
            self.keepouts.push((from.max(Abs::zero()), to));
        }
        let height = (y - top).max(Abs::zero());
        let size = Size::new(block.width.max(Abs::zero()), height);
        let mut fragment = Fragment::new(size).with_location(open.location);
        let (starts, ends) = (!open.continued, !continues);
        // A slice of a block broken across pages cuts its backdrop at its
        // breaks, once the block's other slices are known (SPEC §5.3).
        let waits = !(starts && ends)
            && self.slices.is_some()
            && block.backdrop.as_ref().is_some_and(|b| b.slice);
        decorate(&mut fragment, block, starts, ends, !waits);
        if waits && let (Some(slices), Some(backdrop)) = (&mut self.slices, &block.backdrop) {
            slices.push(Slice {
                location: open.location,
                depth: self
                    .open
                    .iter()
                    .filter(|o| o.location == open.location)
                    .count(),
                backdrop: backdrop.clone(),
                size,
                starts,
                ends,
                index: fragment.items.len(),
                below: usize::from(block.background.is_some()),
                radii: block.radii(size, starts, ends).map(Abs::pt),
            });
        }
        let origin = Point::new(block.x, top);
        for (pos, item) in open.rules.into_iter().chain(open.items) {
            fragment.push(Point::new(pos.x - origin.x, pos.y - origin.y), item);
        }
        if let Some((first, last)) = open.baselines {
            fragment.first_baseline = first - top;
            fragment.last_baseline = last - top;
        }
        fragment.keep_with_next = block.keep_with_next && !continues;
        if fragment.keep_with_next {
            fragment.break_penalty_after = KEEP as i32;
        }
        self.add(origin, FragmentItem::Group(fragment));
    }

    /// Draws the ruled lines that leaf `leaf` of `item`, its top at `y`,
    /// lies over (`display: overlay`, SPEC §6.3), across the content of the
    /// block they are of and behind what is in it; the page starts `lead`
    /// below one ([`Run::lead`]).
    fn rules(&mut self, item: &Item, leaf: &Placed, y: Abs, lead: Abs) {
        let over = item.stack.iter().rposition(|(b, _)| b.lines().is_some());
        let (Some(at), Some(over)) = (item.over, over) else {
            return;
        };
        // Where the leaf's part starts, and where the part before it ends:
        // the leading between two lines is the lower one's.
        let (start, before) = match (&leaf.line, &leaf.piece) {
            (Some((info, line)), _) => {
                let lines = &info.layout.lines;
                let above = line.checked_sub(1).map(|l| &lines[l]);
                (
                    lines[*line].baseline - lines[*line].ascent,
                    above.map(|l| l.baseline + l.descent),
                )
            }
            (None, Some(piece)) if piece.from > Abs::zero() => (piece.from, Some(piece.from)),
            _ => (Abs::zero(), None),
        };
        // The rest of a row or of a layout container from the page before
        // starts on a line.
        let rest = match &leaf.piece {
            Some(piece) => !piece.fresh,
            None => {
                leaf.container.is_some()
                    && self
                        .open
                        .get(over)
                        .is_some_and(|o| o.continued && y <= o.top)
            }
        };
        let around = at.around().filter(|_| !rest);
        self.rules_around(&item.stack[..over], around.map(|a| y - start + a));
        let Some(open) = self.open.get_mut(over) else {
            return;
        };
        let block = &open.block;
        let Some((grid, stroke)) = block
            .lines()
            .zip(block.rules.as_ref().and_then(|r| r.stroke.as_ref()))
        else {
            return;
        };
        // A header band set again starts where those before it end.
        let again = leaf.piece.as_ref().filter(|piece| piece.repeat);
        let at = if let (Some(piece), Leaf::Band(row)) = (again, &item.leaf) {
            let above = row
                .headers_with(&piece.band)
                .iter()
                .take_while(|h| !Arc::ptr_eq(h, &piece.band));
            Over::below_line(above.fold(lead, |sum, h| sum + h.height))
        } else if rest {
            Over::default()
        } else {
            at
        };
        let (x, width) = block.content();
        let end = start + leaf.height();
        open.next_rule = Some(y + at.next(end, grid.step) - start);
        for line in at.lines(before, end, grid.step) {
            let y = y + line - start - stroke.thickness / 2.0;
            if y < open.top {
                continue;
            }
            open.rules
                .push((Point::new(x, y), rule(block, stroke, width)));
        }
    }

    /// Notes where the ruled lines go on, on a page they continue on, of
    /// the blocks `stack` that lie over lines, before any leaf of their own
    /// does: a leaf over the lines of a block in them says so. The content
    /// of the innermost starts at `top`, where that is known; the lines of
    /// any other go on from the top of the page.
    fn rules_around(&mut self, stack: &[(Arc<BlockBox>, Location)], mut top: Option<Abs>) {
        for open in self.open[..stack.len()].iter_mut().rev() {
            let Some(grid) = open.block.lines() else {
                continue;
            };
            let known = top.take();
            if !open.continued {
                continue;
            }
            match known {
                Some(top) if open.next_rule.is_none() => {
                    let above = (open.top - top).to_pt() / grid.step.to_pt();
                    let lines = (above + 1e-6).floor().max(0.0) + 1.0;
                    open.next_rule = Some(top + grid.step * lines);
                }
                Some(_) => {}
                None => open.rough_rule = Some(open.top + grid.step),
            }
        }
    }

    /// Adds an item to the innermost open block, or to the body.
    fn add(&mut self, pos: Point, item: FragmentItem) {
        match self.open.last_mut() {
            Some(open) => open.items.push((pos, item)),
            None => self.items.push((pos, item)),
        }
    }

    /// Records the baseline of a line of text, as [`Self::baseline`] does,
    /// and among the lines a preview checks against the grid
    /// (`Page::baselines`).
    fn line(&mut self, line: Level) {
        self.level(line);
        let y = line.baseline;
        if self.all.last() != Some(&y) {
            self.all.push(y);
        }
    }

    /// Records a baseline in every open block and the body.
    fn baseline(&mut self, y: Abs) {
        self.level(Level::flat(y));
    }

    /// Records the baseline of a line, or of a leaf that stands as one, in
    /// every open block and the body.
    fn level(&mut self, line: Level) {
        let y = line.baseline;
        if self.sought && self.point.is_none() {
            self.point = Some(y);
        }
        let mark = |b: &mut Option<(Abs, Abs)>| {
            *b = Some(b.map_or((y, y), |(first, _)| (first, y)));
        };
        for open in &mut self.open {
            mark(&mut open.baselines);
        }
        mark(&mut self.baselines);
        if self.extent.is_some() {
            self.lines.push(line);
        }
    }
}

/// Assembles the body of the page `found` breaks `run` at, with its notes,
/// `notes` placed as it says: the page's master places it (`dress`). With
/// it, how tall its content is: to the foot of the last block it holds, or
/// the whole region where it sets notes at its foot; the sidenotes its
/// lines anchor; and the stretches of the margin column that its blocks
/// reaching into the column cover (SPEC §7.1, §7.6).
pub(super) fn assemble(
    run: &Run<'_>,
    notes: &NoteSet<'_>,
    floats: &FloatSet<'_>,
    found: &Break,
    first: bool,
) -> Assembled {
    let page = run.page;
    // As much wider as the page's body is than the one the body's flow, or
    // a note's, was built for.
    let new_asm = |run: &Run<'_>| Assembler {
        open: Vec::new(),
        items: Vec::new(),
        baselines: None,
        widen: page.width - run.body,
        floor: Abs::zero(),
        goes_on: false,
        margin: Vec::new(),
        extent: None,
        keepouts: Vec::new(),
        lines: Vec::new(),
        all: Vec::new(),
        slices: None,
        outer: None,
        sought: false,
        point: None,
    };

    // The notes, set from the top of their area at the foot of the body:
    // each the items of its boxes, positioned from the top-left of the
    // body.
    let height = page.region.height;
    let placed = &found.notes;
    let top = height - placed.height;
    let mut y = top + footnote::SKIP;
    // The last note drawn. The notes of hidden content keep their space
    // and draw nothing (SPEC §6.3): the notes drawn are set one after
    // another below the separator, and the space kept is below them.
    let mut last: Option<usize> = None;
    // Whether the language of the first note drawn runs right to left,
    // which sets the separator at the right (#287).
    let mut rtl: Option<bool> = None;
    // Each note's items, with the leaf whose line anchors it.
    let mut sets: Vec<(Option<usize>, Items)> = Vec::new();
    for (i, (note, &m)) in notes.runs.iter().zip(&placed.leaves).enumerate() {
        if m == 0 || note.note.blank {
            continue;
        }
        if let Some(prev) = last {
            y += notes.gap(prev, placed.leaves[prev], i);
        }
        last = Some(i);
        rtl = rtl.or_else(|| {
            let (info, _) = note.run.leaves[..m].iter().find_map(|p| p.line.as_ref())?;
            let lang = info.shaped.paragraph.segments.first()?.lang.as_ref()?;
            Some(lang.dir() == folio_text::Dir::Rtl)
        });
        let mut asm = new_asm(&note.run);
        let start = y;
        y = lay(
            &note.run,
            m,
            Walk::Top,
            Walk::Bottom,
            &mut asm,
            y,
            &mut |_, _| {},
        );
        while !asm.open.is_empty() {
            asm.close(y, true);
        }
        // As tall as the notes took it (SPEC §7.3).
        y = start + notes.whole(y - start);
        // A note of a float is drawn in the body (D-80-4).
        let anchor = if note.floated { None } else { note.anchor };
        sets.push((anchor, asm.items));
    }

    let mut asm = new_asm(run);
    // The body's blocks reach into the margin column (SPEC §7.1).
    if run.is_main() && page.margin.is_some() {
        asm.extent = Some((page.column_reach(), page.margin_outer));
    }
    // The main flow's broken blocks cut their backdrops once every page is
    // laid out (SPEC §5.3).
    if run.is_main() {
        asm.slices = Some(Vec::new());
    }
    let mut used = Abs::zero();
    if found.end > 0 {
        let mut attach = |k: usize, asm: &mut Assembler| {
            for (anchor, items) in &mut sets {
                if *anchor == Some(k) {
                    for (pos, item) in items.drain(..) {
                        asm.add(pos, item);
                    }
                }
            }
        };
        let start = if first { Walk::Through } else { Walk::Top };
        // The body's content stands below the floats at its top.
        let y = lay_with(
            run,
            found.end,
            start,
            Walk::Bottom,
            &mut asm,
            floats.top,
            &mut attach,
            Some(floats),
        );
        while !asm.open.is_empty() {
            asm.close(y, true);
        }
        used = y;
    }
    // The floats at the top and foot of the body (SPEC §7.5): the top
    // ones before its content, the foot ones above its notes.
    let foot = height - placed.height;
    let mut tops = Vec::new();
    for (i, top) in floats.positions(foot) {
        let entry = &floats.entries[i];
        // Top floats stand above the body's lines, and foot floats below.
        if let Some((first, last)) = entry.placed().baselines {
            let (first, last) = (top + first, top + last);
            asm.baselines = Some(match asm.baselines {
                None => (first, last),
                Some((f, l)) => (f.min(first), l.max(last)),
            });
        }
        let items = entry
            .placed()
            .items
            .iter()
            .map(|(pos, item)| (Point::new(pos.x, pos.y + top), item.clone()));
        if entry.area == Some(Area::Top) {
            tops.extend(items);
        } else {
            asm.items.extend(items);
            used = height;
        }
    }
    if !tops.is_empty() {
        used = used.max(floats.top);
        tops.append(&mut asm.items);
        asm.items = tops;
    }
    // The separator, and the notes carried over, which no line on the page
    // anchors.
    if last.is_some() {
        // Notes are set at the region's foot.
        used = height;
        let (pos, rule) = footnote::separator(top, page.width, rtl == Some(true));
        asm.items.push((pos, rule));
    }
    for (_, items) in sets {
        asm.items.extend(items);
    }

    let mut content = Fragment::new(Size::new(page.width, page.region.height));
    for (pos, item) in asm.items {
        content.push(pos, item);
    }
    if let Some((first, last)) = asm.baselines {
        content.first_baseline = first;
        content.last_baseline = last;
    }
    // Each keepout with the first of the body's baselines below it.
    let keepouts = asm
        .keepouts
        .iter()
        .map(|&(from, to)| Keepout {
            from,
            to,
            next: asm
                .lines
                .iter()
                .copied()
                .filter(|l| l.place().to_pt() >= to.to_pt() - 1e-6)
                .min_by(|a, b| a.place().to_pt().total_cmp(&b.place().to_pt())),
        })
        .collect();
    let slices = asm.slices.unwrap_or_default();
    (
        content, used, asm.margin, keepouts, asm.all, slices, asm.point,
    )
}

/// Lays the first `end` leaves of `run` into `asm` from `y`, the top of
/// the first, with the blocks around them, and returns where the last
/// block that ends below them ends. `first` keeps the spaces before the
/// first leaf, as at the start of a document; else the page starts with
/// the padding and borders of the blocks that start there, and the blocks
/// the first leaf is in that started before it continue. `after` is called
/// with each leaf placed.
pub(super) fn lay(
    run: &Run<'_>,
    end: usize,
    start: Walk,
    end_walk: Walk,
    asm: &mut Assembler,
    y: Abs,
    after: &mut dyn FnMut(usize, &mut Assembler),
) -> Abs {
    lay_with(run, end, start, end_walk, asm, y, after, None)
}

/// [`lay`], with the floats of `floats` placed here drawn before the
/// leaves they are anchored at (SPEC §7.5).
#[allow(clippy::too_many_arguments)]
pub(super) fn lay_with(
    run: &Run<'_>,
    end: usize,
    start: Walk,
    end_walk: Walk,
    asm: &mut Assembler,
    mut y: Abs,
    after: &mut dyn FnMut(usize, &mut Assembler),
    floats: Option<&FloatSet<'_>>,
) -> Abs {
    // Walks the boundary before leaf `k` from `base`, with the floats
    // placed here before it.
    let walk = |k: usize, how: Walk, base: Abs, asm: &mut Assembler| -> Abs {
        // The floats the text after the boundary wraps around (SPEC §7.7),
        // where the page builder placed them, drawn before that text as a
        // reader reads them.
        for entry in floats.iter().flat_map(|f| f.entries.iter()) {
            if let (Some(Area::Wrap { x, y }), Some(anchor)) = (entry.area, entry.anchor)
                && anchor == k
            {
                let top = floats.map_or(Abs::zero(), |f| f.top) + y;
                for (pos, item) in &entry.laid.items {
                    asm.add(Point::new(pos.x + x, pos.y + top), item.clone());
                }
                if let Some((first, last)) = entry.laid.baselines {
                    asm.level(float_level(top, entry.laid.height, first));
                    asm.baseline(top + last);
                }
            }
        }
        let boundary = run.boundary(k);
        let here = floats.map(|f| f.here(k)).unwrap_or_default();
        if here.is_empty() {
            return boundary.walk(how, |p, at| asm.event(p, base + at));
        }
        let sizes: Vec<(usize, Abs, Abs, Abs)> = here.iter().map(|(_, e)| e.here()).collect();
        walk_here(boundary, how, &sizes, &mut |step| match step {
            Step::Part(p, at) => asm.event(p, base + at),
            Step::Float(i, at) => {
                let laid = &here[i].1.laid;
                for (pos, item) in &laid.items {
                    asm.add(Point::new(pos.x, base + at + pos.y), item.clone());
                }
                if let Some((first, last)) = laid.baselines {
                    asm.level(float_level(base + at, laid.height, first));
                    asm.baseline(base + at + last);
                }
            }
        })
    };
    let head = &run.leaves[0];
    // The block that goes on after a footnote's mark rather than around it.
    let mut resumed = None;
    if matches!(start, Walk::Through | Walk::Start) {
        let base = y;
        y += walk(0, start, base, asm);
    } else {
        let stack = &run.flow.items[head.item].stack;
        let mut continued = stack.len().saturating_sub(head.before.opens());
        if run.mark_before {
            continued = continued.saturating_sub(1);
            let starts = (run.leaves.get(1)).is_some_and(|next| next.before.opens() > 0);
            resumed = stack.last().filter(|_| !starts);
        }
        for (block, location) in &stack[..continued] {
            asm.open_box(block, *location, y, true);
        }
        let base = y;
        y += walk(0, Walk::Top, base, asm);
    }
    // The top of the read of a band whose parts are being laid, and the
    // parts laid but not yet drawn.
    let mut band_top: Option<Abs> = None;
    let mut waiting: Vec<usize> = Vec::new();
    // Whether the grid last asked about stands whole on the page, with its
    // radii there.
    let mut whole_grid: Option<(Location, Option<[f64; 4]>)> = None;
    let mut top_of_read = y;
    for k in 0..end {
        let leaf = &run.leaves[k];
        // A leaf snapped to the baseline grid stands lower (SPEC §7.3).
        y += leaf.shift;
        asm.rules(&run.flow.items[leaf.item], leaf, y, run.lead);
        if run.is_main() {
            let sought = run.page.sought;
            asm.sought = sought.is_some_and(|(from, to)| (from..to).contains(&leaf.item));
            beside(run, k, end, y, false, asm);
        }
        if let Some(piece) = &leaf.piece {
            // A read of a band is drawn once its last part on the page is
            // reached, and what its parts anchor follows it.
            let top = *band_top.get_or_insert(y);
            top_of_read = top;
            let ends = k + 1 == end
                || run.leaves[k + 1]
                    .piece
                    .as_ref()
                    .is_none_or(|next| next.read != piece.read);
            if ends {
                // Moved with the blocks around it, where the page places
                // them elsewhere than the flow it was laid out for (#1649).
                let (grid, placing) = asm.placed(&run.flow.items[leaf.item].stack);
                let shift = match (&grid, &piece.band.areas) {
                    (Some(grid), None) => grid.content().0 - piece.band.x,
                    _ => placing.fitted(),
                };
                let mark = asm.added();
                let fitted = grid_whole(run, k, end, floats, asm, &mut whole_grid);
                let whole = fitted
                    .as_ref()
                    .and_then(|fitted| Some((&**grid.as_ref()?, fitted)));
                draw_band(run, piece, top, whole, asm);
                // A note moved past a keepout may stand level with a
                // table's top, as with a line (SPEC §7.6).
                if asm.extent.is_some() {
                    asm.lines.push(level_of(run, k, end, top));
                }
                draw_rule(piece, top, asm);
                asm.shift_since(mark, shift);
                band_top = None;
                for waited in waiting.drain(..) {
                    after(waited, asm);
                }
            } else {
                waiting.push(k);
                y += leaf.height();
                if k + 1 < end {
                    let base = y;
                    y += walk(k + 1, Walk::Through, base, asm);
                }
                continue;
            }
        } else if let Some(laid) = &leaf.container {
            // A layout container's part, from the left of its element's
            // content box (SPEC §3.3).
            let stack = &run.flow.items[leaf.item].stack;
            let x = asm
                .innermost(stack)
                .map_or(Abs::zero(), |block| block.content().0);
            let fragment = &laid.fragment;
            if fragment.first_baseline != Abs::zero() || fragment.last_baseline != Abs::zero() {
                asm.level(level_of(run, k, end, y));
                asm.baseline(y + fragment.last_baseline);
            }
            // The sidenotes anchored in its child flow, set in the margin
            // column beside their lines as the body's are (SPEC §3.3,
            // §7.6).
            if run.is_main() {
                for (note, line) in &laid.margin {
                    asm.margin.push((note.clone(), line.lowered(y)));
                }
            }
            // The lines of its child flow, among those a preview checks
            // against the grid (SPEC §7.3).
            for &baseline in &laid.baselines {
                if asm.all.last() != Some(&(y + baseline)) {
                    asm.all.push(y + baseline);
                }
            }
            asm.add(Point::new(x, y), FragmentItem::Group(fragment.clone()));
        } else if let Some((paragraph, line)) = &leaf.line {
            let baseline = y + paragraph.layout.lines[*line].ascent;
            let mut runs = Vec::new();
            set_line(paragraph, *line, baseline, &mut runs);
            for (pos, run) in runs {
                asm.add(pos, run);
            }
            let level = level_of(run, k, end, y);
            asm.line(level);
            // The sidenotes anchored in the line, set in the margin column
            // beside it (SPEC §7.6).
            if run.is_main()
                && let Leaf::Paragraph(info) = &run.flow.items[leaf.item].leaf
            {
                let range = &paragraph.layout.lines[*line].range;
                for anchor in &info.notes {
                    let at = anchor.range.start;
                    if range.start <= at
                        && (at < range.end || at == range.start)
                        && run.is_main()
                        && anchor.note.margin.is_some()
                    {
                        asm.margin.push((anchor.note.clone(), level));
                    }
                }
            }
        } else if let Some(object) = &leaf.object {
            let stack = &run.flow.items[leaf.item].stack;
            let innermost = asm.innermost(stack);
            let x = innermost
                .as_ref()
                .map_or(Abs::zero(), |block| block.content().0);
            // A ruled line draws its rule at its foot, across its block's
            // content (SPEC §6.3).
            if let (Some(stroke), Some(block)) = (&object.rule, &innermost) {
                let width = block.content().1.max(Abs::zero());
                let at = y + object.size.height - stroke.thickness / 2.0;
                let mut path = Path::new();
                path.move_to(Point::new(Abs::zero(), Abs::zero()));
                path.line_to(Point::new(width, Abs::zero()));
                asm.add(
                    Point::new(x, at),
                    FragmentItem::shape(
                        Shape::stroked(path, stroke.clone()),
                        source_ref(block.span),
                    ),
                );
            }
            match &object.content {
                // A display draws its glyphs and rules.
                Some(items) => {
                    for (pos, item) in items {
                        asm.add(Point::new(x + pos.x, y + pos.y), item.clone());
                    }
                }
                // A ruled line draws its rule alone.
                None if object.rule.is_some() => {}
                None => asm.add(
                    Point::new(x, y),
                    FragmentItem::Object(ObjectBox::new(
                        object.size,
                        object.size.height,
                        object.location,
                    )),
                ),
            }
            match object.baselines {
                Some((first, last)) => {
                    asm.level(level_of(run, k, end, y));
                    if last != first {
                        asm.baseline(y + last);
                    }
                }
                // An empty box, or blank lines, set no baseline.
                None if object.content.as_ref().is_some_and(|c| c.is_empty()) => {}
                None => asm.level(level_of(run, k, end, y)),
            }
        }
        if run.is_main() {
            let y = if leaf.piece.is_some() { top_of_read } else { y };
            beside(run, k, end, y, true, asm);
        }
        after(k, asm);
        y += leaf.height();
        if k + 1 < end {
            let base = y;
            y += walk(k + 1, Walk::Through, base, asm);
            if let Some((block, location)) = resumed.take() {
                asm.open_box(block, *location, y, true);
            }
        }
    }
    let base = y;
    y += walk(end, end_walk, base, asm);
    y
}

/// Records the blocks that stand in the margin beside leaf `k` of `run`,
/// whose top, or that of its read of a band, is at `y` (SPEC §7.6): those
/// written before its flow's leaf where it starts it, or, for those
/// `after`, those that end their parent's content after it where it ends
/// it.
fn beside(run: &Run<'_>, k: usize, end: usize, y: Abs, after: bool, asm: &mut Assembler) {
    let leaf = &run.leaves[k];
    let items = &run.flow.items;
    let written = if after {
        let ends = match run.leaves.get(k + 1) {
            Some(next) => next.item != leaf.item,
            None => leaf.item + 1 == items.len() && !run.broken(),
        };
        if !ends {
            return;
        }
        items
            .get(leaf.item + 1)
            .map_or(&run.flow.beside, |next| &next.beside)
    } else {
        let starts = match (&leaf.line, &leaf.piece, &leaf.container) {
            (Some((_, line)), ..) => *line == 0,
            (_, Some(piece), _) => piece.fresh && piece.read == k,
            (.., Some(laid)) => laid.from == State::START,
            _ => true,
        };
        if !starts {
            return;
        }
        &items[leaf.item].beside
    };
    for b in written.iter().filter(|b| b.after == after) {
        asm.margin.push((b.note.clone(), level_of(run, k, end, y)));
    }
}

/// The heights of leaf `k` of the first `end` of `run`, whose top, or that
/// of its read of a band, is at `y`, that a note beside it is level with
/// (SPEC §7.1): those of its line of text, or, of another leaf, its top,
/// its middle, and its first baseline or else its foot.
fn level_of(run: &Run<'_>, k: usize, end: usize, y: Abs) -> Level {
    let leaf = &run.leaves[k];
    if let Some((paragraph, line)) = &leaf.line {
        return Level::line(paragraph, *line, y);
    }
    // A read of a band may be several leaves, each a part of it.
    if let Some(piece) = &leaf.piece {
        let height = run.leaves[piece.read..end]
            .iter()
            .take_while(|l| l.piece.as_ref().is_some_and(|p| p.read == piece.read))
            .fold(Abs::zero(), |sum, l| sum + l.height());
        return Level::boxed(y, height, None);
    }
    let first = match (&leaf.container, &leaf.object) {
        // Without a line of text, both its baselines are zero.
        (Some(laid), _) => Some(laid.fragment.first_baseline)
            .filter(|&first| first != Abs::zero() || laid.fragment.last_baseline != first),
        (_, Some(object)) => object.baselines.map(|(first, _)| first),
        _ => None,
    };
    Level::boxed(y, leaf.height(), first)
}

/// The heights of a float `height` tall whose top is at `y`, with its first
/// baseline `first` below it, for a note moved past a keepout above it: it
/// stands by its top, as a picture does.
fn float_level(y: Abs, height: Abs, first: Abs) -> Level {
    Level {
        text: false,
        ..Level::boxed(y, height, Some(first))
    }
}

/// Whether a cell that ends in the same row as `cell` goes on after `piece`,
/// so that the row does, and the box of `cell` reaches the part's foot.
fn row_goes_on(piece: &Piece, cell: &super::super::flow::BandCell) -> bool {
    (piece.band.cells.iter().zip(&piece.kept).zip(&piece.total)).any(|((other, kept), total)| {
        kept < total && (other.bottom - cell.bottom).to_pt().abs() <= super::EPSILON
    })
}

/// Where the last row of `cell` ends in `piece`, the rest of a band, from
/// the top of the part, while a cell of that row has content in it: at the
/// foot of the part where the row goes on, or else where the next row
/// starts. `pages` are its cells' ([`Run::band_pages`]), and `height` is how tall the part is.
fn row_foot(
    pages: &[super::run::PageRequest<'_>],
    piece: &Piece,
    height: Abs,
    cell: &super::super::flow::BandCell,
) -> Option<Abs> {
    let level = |a: Abs, b: Abs| (a - b).to_pt().abs() <= super::EPSILON;
    let cells = || piece.band.cells.iter().zip(&piece.starts);
    if row_goes_on(piece, cell) {
        return Some(height);
    }
    let mut row = (0..piece.band.cells.len())
        .filter(|&c| piece.total[c] > 0 && level(piece.band.cells[c].bottom, cell.bottom))
        .peekable();
    row.peek()?;
    let next = cells()
        .filter(|(below, at)| level(below.top, cell.bottom) && at.state == State::START)
        .map(|(_, at)| at.wait.min(height))
        .reduce(Abs::min);
    // Where only spanning cells hold the next row, as tall as its cells.
    next.or_else(|| {
        row.filter_map(|c| {
            let start = &piece.starts[c];
            let page = pages.get(c).unwrap_or(&pages[0]);
            let flow = &piece.band.cells[c].flow;
            let mut run = Run::new(page, flow, start.state.clone(), false);
            start.wait_heights(&mut run).last().copied()
        })
        .reduce(Abs::max)
    })
}

/// Draws the cells of a read of a band through `piece`, its last part on
/// the page, from `top` (SPEC §7.4): each cell's leaves placed, in its box,
/// which reaches the foot of the band's part where the cell continues or
/// its last row is the band's last, and the bottom of its last row where
/// the read is the band's whole. A header band set again is drawn as a
/// copy, whose boxes name no element instance. `whole` is the grid's box
/// and its fitted radii where it stands whole on the page, which its cells'
/// rounded corners follow.
pub(super) fn draw_band(
    run: &Run<'_>,
    piece: &Piece,
    top: Abs,
    whole: Option<(&BlockBox, &[f64; 4])>,
    asm: &mut Assembler,
) {
    let pages = run.band_pages(&piece.band);
    // A band in a cell that goes on reaches the foot of that cell's part.
    let height = if piece.ends {
        piece.to
    } else {
        piece.to.max(asm.floor - top)
    };
    // The areas of a slide lie on its page, wherever its flow stands
    // (SPEC §11.3, D-1640-1).
    let top = match &piece.band.areas {
        Some(_) => Abs::zero(),
        None => top,
    };
    for (c, cell) in piece.band.cells.iter().enumerate() {
        let kept = piece.kept[c];
        let start = &piece.starts[c];
        if kept == 0 {
            // A cell with nothing on this part of a band that it spans
            // still shows its box: one that finished on an earlier page in
            // the band's last row, or in a row that has content on this
            // one, or one whose next leaf does not fit.
            let finished = piece.total[c] == 0;
            let foot = if cell.last || !finished {
                Some(height)
            } else {
                row_foot(&pages, piece, height, cell)
            };
            let ended = finished && (piece.ends || !cell.last && !row_goes_on(piece, cell));
            let started = start.state != State::START;
            if !piece.fresh
                && started
                && let Some(foot) = foot
                && let Some((block, location)) =
                    cell.flow.items.first().and_then(|i| i.stack.first())
            {
                let mut sub = Assembler {
                    open: vec![OpenBox {
                        block: rounded_at(block, outer(piece, cell, whole)),
                        location: *location,
                        top: top + start.wait,
                        continued: true,
                        extended: false,
                        inside: Placing::cell(),
                        items: Vec::new(),
                        rules: Vec::new(),
                        // The lines of one that goes on do too.
                        next_rule: block
                            .lines()
                            .filter(|_| !finished)
                            .map(|grid| top + start.wait + grid.step),
                        rough_rule: None,
                        baselines: None,
                    }],
                    items: Vec::new(),
                    baselines: None,
                    widen: Abs::zero(),
                    floor: top + foot,
                    goes_on: false,
                    margin: Vec::new(),
                    extent: None,
                    keepouts: Vec::new(),
                    lines: Vec::new(),
                    all: Vec::new(),
                    slices: None,
                    outer: None,
                    sought: false,
                    point: None,
                };
                sub.close(top + foot, !ended);
                for (pos, item) in sub.items {
                    asm.add(pos, item);
                }
            }
            continue;
        }
        let mut cell_run = Run::new(
            pages.get(c).unwrap_or(&pages[0]),
            &cell.flow,
            start.state.clone(),
            false,
        );
        // The boundary after the part is the one before the next leaf,
        // which the run gives without reading it, not the flow's end,
        // which closes every block of the cell (#593).
        if piece.band.areas.is_some() {
            cell_run.snap_area(kept);
        } else {
            cell_run.get(kept - 1);
        }
        let complete = kept == piece.total[c];
        let floor = if piece.band.areas.is_some() {
            // An area's content is as tall as it is, wherever the area ends.
            Abs::zero()
        } else if !complete || (cell.last && !piece.fresh) || row_goes_on(piece, cell) {
            top + height
        } else if piece.fresh {
            top + cell.bottom.min(height)
        } else {
            row_foot(&pages, piece, height, cell).map_or(Abs::zero(), |foot| top + foot)
        };
        let mut sub = Assembler {
            open: Vec::new(),
            items: Vec::new(),
            baselines: None,
            // Cells are laid out in the body of their flow, whatever the
            // page's width.
            widen: Abs::zero(),
            floor,
            goes_on: row_goes_on(piece, cell) || cell.last && !piece.ends,
            margin: Vec::new(),
            extent: None,
            keepouts: Vec::new(),
            lines: Vec::new(),
            all: Vec::new(),
            slices: None,
            outer: Some(outer(piece, cell, whole)),
            sought: false,
            point: None,
        };
        // An area of a slide starts and ends as a page does (D-1977-1).
        let area = piece.band.areas.is_some();
        let begin = if start.state == State::START && !area {
            Walk::Start
        } else {
            Walk::Top
        };
        let finish = if complete && !area {
            Walk::End
        } else {
            Walk::Bottom
        };
        let y = lay(
            &cell_run,
            kept,
            begin,
            finish,
            &mut sub,
            top + start.wait,
            &mut |_, _| {},
        );
        while !sub.open.is_empty() {
            sub.close(y, true);
        }
        let mut items = sub.items;
        if piece.repeat {
            detach(&mut items);
        }
        for (pos, item) in items {
            asm.add(pos, item);
        }
        if let Some((first, last)) = sub.baselines {
            asm.baseline(first);
            asm.baseline(last);
        }
    }
}

/// The radii `cell`'s box takes at its grid's rounded corners on `piece`,
/// as the grid's box takes them where it stands `whole` on the page or is
/// broken (D-1630-1): none at the top where the piece is a header band set
/// again on a page that continues the grid, whose box has no top corners
/// there.
fn outer(
    piece: &Piece,
    cell: &super::super::flow::BandCell,
    whole: Option<(&BlockBox, &[f64; 4])>,
) -> [Radius; 4] {
    let mut outer = match whole {
        Some((grid, fitted)) => super::super::flow::grid_cell_radii(grid, fitted, cell.corners),
        None => cell.outer,
    };
    if piece.repeat {
        outer[0] = Radius::default();
        outer[1] = Radius::default();
    }
    outer
}

/// The radii of the rounded corners of the grid whose band is `run`'s leaf
/// `k`, fitted to its box, where it stands whole on the page that `run`'s
/// first `end` leaves fill: its box opened on the page, not continued from
/// the one before, and its last band ends there, so that its box closes on
/// the page. A ratio is of the shorter side of its box as laid out there,
/// its rows as tall as the page made them (`grid-snap: rows`, SPEC §7.3),
/// as the grid's own box takes it (D-1630-1, #1668). `known` keeps the
/// answer for the grid last asked about, which its other bands ask again.
fn grid_whole(
    run: &Run<'_>,
    k: usize,
    end: usize,
    floats: Option<&FloatSet<'_>>,
    asm: &Assembler,
    known: &mut Option<(Location, Option<[f64; 4]>)>,
) -> Option<[f64; 4]> {
    let items = &run.flow.items;
    let item = run.leaves[k].item;
    let (block, grid) = items[item].stack.last()?;
    if block.radius.iter().all(Radius::is_zero) {
        return None;
    }
    if let Some((at, whole)) = *known
        && at == *grid
    {
        return whole;
    }
    let depth = items[item].stack.len();
    let within = |i: usize| {
        items
            .get(i)
            .is_some_and(|next| next.stack.get(depth - 1).is_some_and(|(_, l)| l == grid))
    };
    // The grid's first and last bands, and the last read of it on the page.
    let (mut first, mut last) = (item, item);
    while first > 0 && within(first - 1) {
        first -= 1;
    }
    while within(last + 1) {
        last += 1;
    }
    let ends = run.leaves[k..end]
        .iter()
        .rev()
        .find(|leaf| leaf.item == last)
        .and_then(|leaf| leaf.piece.as_ref())
        .is_some_and(|piece| piece.ends);
    let opened = asm
        .open
        .iter()
        .rev()
        .find(|open| open.location == *grid)
        .is_some_and(|open| !open.continued);
    let whole = (ends && opened).then(|| {
        // Its height on the page: its bands as the page laid them, with
        // their shifts onto the baseline grid, what stands between them,
        // floats placed here included, and its border and padding.
        let inset = block.inset();
        // A footnote's mark before the grid is not in it.
        let from = usize::from(run.mark_before);
        let inside = |j: usize| j >= from && (first..=last).contains(&run.leaves[j].item);
        let height = (0..end)
            .filter(|&j| inside(j))
            .fold(inset.top + inset.bottom, |sum, j| {
                let leaf = &run.leaves[j];
                let between = if j > 0 && inside(j - 1) {
                    let here = floats.map(|f| f.here(j)).unwrap_or_default();
                    let sizes: Vec<(usize, Abs, Abs, Abs)> =
                        here.iter().map(|(_, e)| e.here()).collect();
                    walk_here(run.boundary(j), Walk::Through, &sizes, &mut |_| {})
                } else {
                    Abs::zero()
                };
                sum + between + leaf.shift + leaf.height()
            });
        super::super::flow::grid_radii(block, Some(height))
    });
    *known = Some((*grid, whole));
    whole
}

/// `block` with at least the radii `outer` at its corners.
fn rounded_at(block: &Arc<BlockBox>, outer: [Radius; 4]) -> Arc<BlockBox> {
    if outer.iter().all(Radius::is_zero) {
        return block.clone();
    }
    let mut radius = block.radius;
    for (own, at) in radius.iter_mut().zip(outer) {
        if own.is_zero() {
            *own = at;
        }
    }
    Arc::new(BlockBox {
        radius,
        ..(**block).clone()
    })
}

/// Draws the rule under a grid's header rows at the foot of `piece`'s band
/// when the read ends there (D-62-2).
pub(super) fn draw_rule(piece: &Piece, top: Abs, asm: &mut Assembler) {
    let Some((stroke, x, width)) = &piece.band.rule else {
        return;
    };
    if !piece.ends {
        return;
    }
    let at = top + piece.to - stroke.thickness / 2.0;
    let mut path = Path::new();
    path.move_to(Point::new(Abs::zero(), Abs::zero()));
    path.line_to(Point::new(*width, Abs::zero()));
    asm.add(
        Point::new(*x, at),
        FragmentItem::shape(
            Shape::stroked(path, stroke.clone()),
            source_ref(piece.band.span),
        ),
    );
}

/// Marks the boxes among `items` as a copy, such as a header band set
/// again (SPEC §7.4): they keep naming their element instances, for the
/// span map, but are artifacts, and no page-number reference finds them.
pub(super) fn detach(items: &mut [(Point, FragmentItem)]) {
    for (_, item) in items {
        if let FragmentItem::Group(group) = item {
            group.artifact = true;
        }
    }
}

/// Draws a block's background and borders into its fragment: the top
/// border only where the block starts, the bottom one only where it ends,
/// and the corners rounded by `border-radius` that the slice has (SPEC
/// §7.2).
///
/// Its template's backdrop is drawn too where `backdrop`: fitted to this
/// slice, as `backdrop-break: clone` draws it, or as a block that does not
/// break draws it; a slice that cuts it at its breaks waits for the
/// block's other slices ([`Slice`]).
pub(super) fn decorate(
    fragment: &mut Fragment,
    block: &BlockBox,
    starts: bool,
    ends: bool,
    backdrop: bool,
) {
    let size = fragment.size;
    let radii = block.radii(size, starts, ends);
    if !folio_draw::is_square(&radii) {
        rounded(fragment, block, radii, starts, ends);
    } else {
        square(fragment, block, starts, ends);
    }
    // Its template's backdrop, fitted to this slice, behind its content
    // (SPEC §5.3), and its own grid between its background, the first item
    // where it has one, and its borders (SPEC §7.2).
    if let Some(backdrop) = block.backdrop.as_ref().filter(|_| backdrop) {
        let (grid, drawn) = backdrop.layers();
        if let Some(grid) = grid {
            let below = usize::from(block.background.is_some());
            insert(
                fragment,
                below,
                super::super::math::background_grid(&grid, size, radii),
            );
        }
        for (at, item) in drawn
            .iter()
            .flat_map(|drawn| super::super::math::backdrop(drawn, size))
        {
            fragment.push(at, item);
        }
    }
}

/// A block's fragment with its background and borders painted anew for a
/// change of state (SPEC §3.5): as the box `is` draws them, in place of
/// what `was`, its box as laid out, drew. `None` where the fragment does
/// not start with what `was` draws, or nothing changes.
pub(crate) fn redecorated(fragment: &Fragment, was: &BlockBox, is: &BlockBox) -> Option<Fragment> {
    // Whether the block starts and ends on this slice, which its borders
    // tell: the whole block first.
    for (starts, ends) in [(true, true), (true, false), (false, true), (false, false)] {
        let drawn = |block: &BlockBox| {
            let mut box_alone = Fragment::new(fragment.size);
            decorate(&mut box_alone, block, starts, ends, false);
            box_alone.items
        };
        let old = drawn(was);
        if !fragment.items.starts_with(&old) {
            continue;
        }
        let new = drawn(is);
        if old == new {
            return None;
        }
        let mut out = fragment.clone();
        out.items = new
            .into_iter()
            .chain(fragment.items[old.len()..].iter().cloned())
            .collect();
        return Some(out);
    }
    None
}

/// Inserts `items` among a fragment's own, from its item `at` on.
pub(super) fn insert(fragment: &mut Fragment, at: usize, items: Vec<(Point, FragmentItem)>) {
    let at = at.min(fragment.items.len());
    let mut all: Vec<(Point, FragmentItem)> = fragment.items.iter().cloned().collect();
    all.splice(at..at, items);
    fragment.items = all.into_iter().collect();
}

/// Draws a block's background and borders with square corners.
fn square(fragment: &mut Fragment, block: &BlockBox, starts: bool, ends: bool) {
    let source = source_ref(block.span);
    let size = fragment.size;
    if let Some(paint) = &block.background {
        fragment.push(
            Point::zero(),
            FragmentItem::shape(
                Shape::filled(Path::rect(size.width, size.height), paint.clone()),
                source,
            ),
        );
    }
    let (w, h) = (size.width, size.height);
    let mut line = |stroke: &Stroke, from: Point, to: Point| {
        if unseen(stroke) {
            return;
        }
        let mut path = Path::new();
        path.move_to(from);
        path.line_to(to);
        fragment.push(
            Point::zero(),
            FragmentItem::shape(Shape::stroked(path, stroke.clone()), source),
        );
    };
    let half = |s: &Stroke| s.thickness / 2.0;
    if starts && let Some(s) = &block.border.top {
        line(s, Point::new(Abs::zero(), half(s)), Point::new(w, half(s)));
    }
    if ends && let Some(s) = &block.border.bottom {
        line(
            s,
            Point::new(Abs::zero(), h - half(s)),
            Point::new(w, h - half(s)),
        );
    }
    if let Some(s) = &block.border.left {
        line(s, Point::new(half(s), Abs::zero()), Point::new(half(s), h));
    }
    if let Some(s) = &block.border.right {
        line(
            s,
            Point::new(w - half(s), Abs::zero()),
            Point::new(w - half(s), h),
        );
    }
}

/// Draws a block's background and borders with its corners rounded by
/// `radii` (SPEC §7.2): the background filling the rounded border box, and
/// the borders the slice has as lines along their middles, a side's line
/// joined to the next round the corner between them where they are
/// stroked alike.
fn rounded(
    fragment: &mut Fragment,
    block: &BlockBox,
    radii: folio_draw::Radii,
    starts: bool,
    ends: bool,
) {
    let source = source_ref(block.span);
    for shape in rounded_shapes(block, fragment.size, radii, starts, ends) {
        fragment.push(Point::zero(), FragmentItem::shape(shape, source));
    }
}

/// The shapes that draw a slice `size` large of a block's box with its
/// corners rounded by `radii` ([`BlockBox::radii`]), in drawing order: its
/// background, then its borders' lines, the top only where the block
/// `starts` in the slice and the bottom only where it `ends` there. The
/// page builder draws these, and the Word writer draws them behind the
/// text of a block whose corners Word's frames cannot round.
pub fn rounded_shapes(
    block: &BlockBox,
    size: Size,
    radii: folio_draw::Radii,
    starts: bool,
    ends: bool,
) -> Vec<Shape> {
    let mut out = Vec::new();
    let (w, h) = (size.width.to_pt(), size.height.to_pt());
    if let Some(paint) = &block.background {
        let path = from_bez(&folio_draw::rounded_rect(w, h, radii));
        out.push(Shape::filled(path, paint.clone()));
    }
    let b = &block.border;
    let side = |s: &Option<Stroke>, has: bool| -> Option<Stroke> {
        s.clone().filter(|s| has && !unseen(s))
    };
    let strokes = [
        side(&b.top, starts),
        side(&b.right, true),
        side(&b.bottom, ends),
        side(&b.left, true),
    ];
    let sides = [0, 1, 2, 3].map(|i| strokes[i].as_ref().map(|s| (s.thickness.to_pt(), s)));
    for (path, i) in folio_draw::border_paths(w, h, radii, sides) {
        if let Some(stroke) = &strokes[i] {
            out.push(Shape::stroked(from_bez(&path), stroke.clone()));
        }
    }
    out
}

/// Puts the backdrop of a page's master on it (SPEC §7.1): behind all the
/// page shows but its background, which [`fill`](super::fill) draws first.
pub(super) fn insert_backdrop(page: &mut Fragment, master: &PageMaster, backdrop: Fragment) {
    let at = usize::from(master.background.is_some()).min(page.items.len());
    page.items
        .insert(at, (Point::zero(), FragmentItem::Group(backdrop)));
}

impl super::Page {
    /// A page of the master of this one that shows nothing but what the
    /// master puts on it: its background and its backdrop (SPEC §7.1).
    pub fn emptied(&self) -> Self {
        let mut page = Self::empty(self.master);
        if let Some(backdrop) = backdrop_of(self) {
            insert_backdrop(&mut page.fragment, &self.master, backdrop.clone());
        }
        page.regions = self.regions.clone();
        page.master_name = self.master_name.clone();
        page
    }

    /// A black page of the size of page `at` of `pages`, which shows nothing
    /// at all (`#blackout`, SPEC §10.1).
    pub fn black(pages: &super::Pages, at: usize) -> Self {
        let like = pages.pages.get(at);
        let mut page = Self::empty(PageMaster {
            background: Some(folio_component::Color::BLACK),
            ..like.map_or(pages.master, |page| page.master)
        });
        page.master_name = like.and_then(|page| page.master_name.clone());
        page
    }

    /// What the page, or its form with what a state hides
    /// ([`Page::whole`](super::Page::whole)), shows of the document: a
    /// fragment of it without what its master puts on it, which is its
    /// background, its backdrop, and its header and footer (SPEC §7.1).
    pub fn without_master(&self, fragment: &Fragment) -> Fragment {
        let mut own = fragment.clone();
        let mut background = self.master.background.is_some();
        own.items = fragment
            .items
            .iter()
            .filter(|(_, item)| match item {
                FragmentItem::Shape { .. } => !std::mem::take(&mut background),
                FragmentItem::Group(group) => !(group.artifact && group.size == self.master.size),
                _ => true,
            })
            .cloned()
            .collect();
        own
    }

    /// A page of a master that shows nothing but its background.
    pub fn empty(master: PageMaster) -> Self {
        let mut fragment = Fragment::new(master.size);
        super::dress::fill(&mut fragment, &master);
        fragment.push_fragment(master.body.origin, Fragment::new(master.body.size));
        Self {
            fragment,
            lines: EcoVec::new(),
            contained: EcoVec::new(),
            master,
            baselines: EcoVec::new(),
            rebroken: EcoVec::new(),
            beside: EcoVec::new(),
            regions: EcoVec::new(),
            master_name: None,
            number: super::PageNumber::plain(1),
            furniture: EcoVec::new(),
            backdrop: None,
            whole: None,
        }
    }
}

/// The backdrop [`insert_backdrop`] put on a page, if it did: the artifact before
/// the page's body.
pub(super) fn backdrop_of(page: &super::Page) -> Option<&Fragment> {
    page.fragment
        .items
        .iter()
        .find_map(|(_, item)| match item {
            FragmentItem::Group(group) => Some(group),
            _ => None,
        })
        .filter(|group| group.artifact && group.size == page.master.size)
}
