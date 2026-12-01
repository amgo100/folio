//! Assembling a page: its leaves, the blocks around them and the bands of
//! grids drawn into a fragment.

use std::sync::Arc;

use folio_component::{
    Abs, Fragment, FragmentItem, Location, ObjectBox, Path, Point, Shape, Size, Stroke,
};

use super::super::flow::{KEEP, Leaf, Note, Part, Walk};
use super::super::footnote::{self, NoteSet};
use super::super::master::BlockBox;
use super::super::set::set_line;
use super::State;
use super::floats::{Area, FloatSet, Step, walk_here};
use super::run::{Break, Piece, Run};
use crate::span_map::source_ref;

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
    /// Its content, positioned from the top-left of the body.
    items: Vec<(Point, FragmentItem)>,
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
    /// The sidenotes anchored in the lines laid, each with its anchor
    /// line's baseline from the top of the body (SPEC §7.6).
    pub(super) margin: Vec<(Arc<Note>, Abs)>,
}

impl Assembler {
    /// Handles a block that ends or starts at `y`.
    fn event(&mut self, part: &Part, y: Abs) {
        match part {
            Part::Open(block, location) => self.open.push(OpenBox {
                block: block.clone(),
                location: *location,
                top: y,
                continued: false,
                items: Vec::new(),
                baselines: None,
            }),
            Part::Close => self.close(y, false),
            _ => {}
        }
    }

    /// Ends the innermost block at `y`: where its box ends, or the foot of
    /// the page's content when it continues on the next page.
    fn close(&mut self, y: Abs, continues: bool) {
        let Some(open) = self.open.pop() else {
            return;
        };
        let y = if self.open.is_empty() {
            y.max(self.floor)
        } else {
            y
        };
        let block = &open.block;
        let top = open.top;
        let height = (y - top).max(Abs::zero());
        let size = Size::new((block.width + self.widen).max(Abs::zero()), height);
        let mut fragment = Fragment::new(size).with_location(open.location);
        decorate(&mut fragment, block, !open.continued, !continues);
        let origin = Point::new(block.x, top);
        for (pos, item) in open.items {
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

    /// Adds an item to the innermost open block, or to the body.
    fn add(&mut self, pos: Point, item: FragmentItem) {
        match self.open.last_mut() {
            Some(open) => open.items.push((pos, item)),
            None => self.items.push((pos, item)),
        }
    }

    /// Records a baseline in every open block and the body.
    fn baseline(&mut self, y: Abs) {
        let mark = |b: &mut Option<(Abs, Abs)>| {
            *b = Some(b.map_or((y, y), |(first, _)| (first, y)));
        };
        for open in &mut self.open {
            mark(&mut open.baselines);
        }
        mark(&mut self.baselines);
    }
}

/// Assembles the body of the page `found` breaks `run` at, with its notes,
/// `notes` placed as it says: the page's master places it (`dress`). With
/// it, how tall its content is: to the foot of the last block it holds, or
/// the whole region where it sets notes at its foot.
pub(super) fn assemble(
    run: &Run<'_>,
    notes: &NoteSet<'_>,
    floats: &FloatSet<'_>,
    found: &Break,
    first: bool,
) -> (Fragment, Abs, Vec<(Arc<Note>, Abs)>) {
    let page = run.page;
    let widen = page.width - page.body;
    let new_asm = || Assembler {
        open: Vec::new(),
        items: Vec::new(),
        baselines: None,
        widen,
        floor: Abs::zero(),
        margin: Vec::new(),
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
        let mut asm = new_asm();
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
        // A note of a float is drawn in the body (D-80-4).
        let anchor = if note.floated { None } else { note.anchor };
        sets.push((anchor, asm.items));
    }

    let mut asm = new_asm();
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
    // The floats the text wraps around (SPEC §7.7), where the page builder
    // placed them, below the floats at the top as the text is.
    for entry in &floats.entries {
        if let Some(Area::Wrap { x, y }) = entry.area {
            let y = floats.top + y;
            if let Some((first, last)) = entry.laid.baselines {
                let (first, last) = (y + first, y + last);
                asm.baselines = Some(match asm.baselines {
                    None => (first, last),
                    Some((f, l)) => (f.min(first), l.max(last)),
                });
            }
            used = used.max(y + entry.laid.height);
            asm.items.extend(
                entry
                    .laid
                    .items
                    .iter()
                    .map(|(pos, item)| (Point::new(pos.x + x, pos.y + y), item.clone())),
            );
        }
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
    (content, used, asm.margin)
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
                    asm.baseline(base + at + first);
                    asm.baseline(base + at + last);
                }
            }
        })
    };
    let head = &run.leaves[0];
    if matches!(start, Walk::Through | Walk::Start) {
        let base = y;
        y += walk(0, start, base, asm);
    } else {
        let stack = &run.flow.items[head.item].stack;
        let continued = stack.len().saturating_sub(head.before.opens());
        for (block, location) in &stack[..continued] {
            asm.open.push(OpenBox {
                block: block.clone(),
                location: *location,
                top: y,
                continued: true,
                items: Vec::new(),
                baselines: None,
            });
        }
        let base = y;
        y += walk(0, Walk::Top, base, asm);
    }
    // The top of the read of a band whose parts are being laid, and the
    // parts laid but not yet drawn.
    let mut band_top: Option<Abs> = None;
    let mut waiting: Vec<usize> = Vec::new();
    for k in 0..end {
        let leaf = &run.leaves[k];
        if let Some(piece) = &leaf.piece {
            // A read of a band is drawn once its last part on the page is
            // reached, and what its parts anchor follows it.
            let top = *band_top.get_or_insert(y);
            let ends = k + 1 == end
                || run.leaves[k + 1]
                    .piece
                    .as_ref()
                    .is_none_or(|next| next.read != piece.read);
            if ends {
                draw_band(run, piece, top, asm);
                draw_rule(piece, top, asm);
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
            let x = stack
                .last()
                .map_or(Abs::zero(), |(block, _)| block.content().0);
            let fragment = &laid.fragment;
            if fragment.first_baseline != Abs::zero() || fragment.last_baseline != Abs::zero() {
                asm.baseline(y + fragment.first_baseline);
                asm.baseline(y + fragment.last_baseline);
            }
            asm.add(Point::new(x, y), FragmentItem::Group(fragment.clone()));
        } else if let Some((paragraph, line)) = &leaf.line {
            let baseline = y + paragraph.layout.lines[*line].ascent;
            let mut runs = Vec::new();
            set_line(paragraph, *line, baseline, &mut runs);
            for (pos, run) in runs {
                asm.add(pos, run);
            }
            asm.baseline(baseline);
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
                        && run.in_margin(&anchor.note)
                    {
                        asm.margin.push((anchor.note.clone(), baseline));
                    }
                }
            }
        } else if let Some(object) = &leaf.object {
            let stack = &run.flow.items[leaf.item].stack;
            let x = stack
                .last()
                .map_or(Abs::zero(), |(block, _)| block.content().0);
            // A ruled line draws its rule at its foot, across its block's
            // content (SPEC §6.3).
            if let (Some(stroke), Some((block, _))) = (&object.rule, stack.last()) {
                let width = (block.content().1 + asm.widen).max(Abs::zero());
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
                    asm.baseline(y + first);
                    asm.baseline(y + last);
                }
                // An empty box, or blank lines, set no baseline.
                None if object.content.as_ref().is_some_and(|c| c.is_empty()) => {}
                None => asm.baseline(y + object.size.height),
            }
        }
        after(k, asm);
        y += leaf.height();
        if k + 1 < end {
            let base = y;
            y += walk(k + 1, Walk::Through, base, asm);
        }
    }
    let base = y;
    y += walk(end, end_walk, base, asm);
    y
}

/// Draws the cells of a read of a band through `piece`, its last part on
/// the page, from `top` (SPEC §7.4): each cell's leaves placed, in its box,
/// which reaches the foot of the band's part where the cell continues or
/// its last row is the band's last, and the bottom of its last row where
/// the read is the band's whole. A header band set again is drawn as a
/// copy, whose boxes name no element instance.
pub(super) fn draw_band(run: &Run<'_>, piece: &Piece, top: Abs, asm: &mut Assembler) {
    let page = run.cell_page();
    let height = piece.to;
    for (c, cell) in piece.band.cells.iter().enumerate() {
        let kept = piece.kept[c];
        let start = &piece.starts[c];
        if kept == 0 {
            // A cell with nothing on this part of a band that it spans
            // still shows its box: one that finished on an earlier page in
            // the band's last row, or one whose next leaf does not fit.
            let finished = piece.total[c] == 0;
            let started = start.state != State::START;
            if !piece.fresh
                && started
                && (cell.last || !finished)
                && let Some((block, location)) =
                    cell.flow.items.first().and_then(|i| i.stack.first())
            {
                let mut sub = Assembler {
                    open: vec![OpenBox {
                        block: block.clone(),
                        location: *location,
                        top: top + start.wait,
                        continued: true,
                        items: Vec::new(),
                        baselines: None,
                    }],
                    items: Vec::new(),
                    baselines: None,
                    widen: Abs::zero(),
                    floor: top + height,
                    margin: Vec::new(),
                };
                sub.close(top + height, !(finished && piece.ends));
                for (pos, item) in sub.items {
                    asm.add(pos, item);
                }
            }
            continue;
        }
        let mut cell_run = Run::new(&page, &cell.flow, start.state.clone(), false);
        // The boundary after the part is the one before the next leaf,
        // which the run gives without reading it, not the flow's end,
        // which closes every block of the cell (#593).
        cell_run.get(kept - 1);
        let complete = kept == piece.total[c];
        let floor = if !complete || (cell.last && !piece.fresh) {
            top + height
        } else if piece.fresh {
            top + cell.bottom.min(height)
        } else {
            Abs::zero()
        };
        let mut sub = Assembler {
            open: Vec::new(),
            items: Vec::new(),
            baselines: None,
            // Cells are laid out in the body of their flow, whatever the
            // page's width.
            widen: Abs::zero(),
            floor,
            margin: Vec::new(),
        };
        let begin = if start.state == State::START {
            Walk::Start
        } else {
            Walk::Top
        };
        let finish = if complete { Walk::End } else { Walk::Bottom };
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
/// border only where the block starts, the bottom one only where it ends.
pub(super) fn decorate(fragment: &mut Fragment, block: &BlockBox, starts: bool, ends: bool) {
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
