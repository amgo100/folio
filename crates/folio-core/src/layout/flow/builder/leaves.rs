//! The leaves the builder adds, paragraphs among them, and the boundaries
//! before them.

use std::sync::Arc;

use ecow::EcoVec;
use folio_component::{Abs, Value};

use super::super::boundary::{Boundary, Constraint, Part, breaking};
use super::super::heights::leaf_height;
use super::super::leaf::{Item, Leaf};
use super::super::notes::Anchor;
use super::super::objects::{InlineObject, object_metrics};
use super::super::paragraph::{ParagraphInfo, SegmentPaint, fill, on_grid, paints, plain_line};
use super::super::{KEEP, Origin};
use super::{Builder, Event};
use crate::layout::input_with;
use crate::layout::master::{BreakBefore, Extend};
use crate::layout::math::InRow;
use crate::layout::page::{Placing, Reach};
use crate::layout::paragraph::{LineSlot, ParagraphInput};

impl Builder<'_> {
    pub(super) fn paragraph(&mut self, index: usize) {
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
                (None, Some(grid)) => self.cx.shared.paragraph(
                    ParagraphInfo {
                        layout: grid.paragraph(&info.layout),
                        on_grid: Some(grid),
                        ..(*info).clone()
                    },
                    self.cx.now,
                ),
                (Some(grid), _) => self.cx.shared.paragraph(
                    ParagraphInfo {
                        layout: grid.paragraph(&info.layout),
                        leading: Abs::zero(),
                        on_grid: Some(grid),
                        ..(*info).clone()
                    },
                    self.cx.now,
                ),
                (None, None) => info,
            };
            self.leaf(Leaf::Paragraph(info), Origin::Paragraph(index));
        }
    }

    /// A paragraph broken again into lines in another slot.
    pub(super) fn reslot(&self, info: &ParagraphInfo, slot: LineSlot) -> Arc<ParagraphInfo> {
        let input = ParagraphInput {
            shaped: &info.shaped,
            style: info.style,
            segments: info.metrics.clone(),
            objects: object_metrics(&info.objects),
            boxes: info.box_metrics(),
        };
        let layout = self.cx.cache.layout(
            &input,
            &[LineSlot {
                offset: Abs::zero(),
                width: slot.width,
            }],
            None,
        );
        let layout = on_grid(info.on_grid.as_ref(), layout);
        let segments = paints(self.cx.cache, &info.shaped, &layout, &info.segments);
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
    pub(super) fn paragraph_info(&mut self, index: usize) -> Option<Arc<ParagraphInfo>> {
        let text = self.cx.text;
        let paragraph = &text.paragraphs[index];
        let layout = self.cx.layouts[index].clone();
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
            _ => self.cx.slots[index],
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
        let reslotted = slot.width != self.cx.slots[index].width;
        let mut input = input_with(paragraph, self.cx.props, &mut self.metrics);
        let style = input.style;
        let mut objects: EcoVec<InlineObject> = EcoVec::new();
        let maths = self.cx.sizes.maths;
        let hooked = self
            .cx
            .sizes
            .inline
            .is_some_and(|size| paragraph.objects.iter().any(|o| size(o).is_some()));
        if hooked || paragraph.objects.iter().any(crate::layout::math::sized) {
            objects = paragraph
                .objects
                .iter()
                .map(|o| {
                    let object = InlineObject::of(o, maths);
                    match self.cx.sizes.inline.and_then(|size| size(o)) {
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
        let resized = follows
            && (self.in_cell
                || reslotted
                || self.sized > 0
                || beyond > Abs::zero()
                || self.smaller.is_some());
        if follows {
            for object in objects.make_mut() {
                if object.drawing && object.fit.is_some() {
                    object.beyond = beyond;
                }
            }
            let width = slot.width;
            objects = objects
                .iter()
                .map(|o| o.resized(width, style.indent, self.cx.cache))
                .collect();
            if let Some(part) = self.smaller {
                for object in objects.make_mut().iter_mut().filter(|o| o.follows_line()) {
                    let whole = object.metrics.map_or(Abs::zero(), |m| m.width);
                    object.hold(whole * part, self.cx.cache);
                    *object = object.resized(width, style.indent, self.cx.cache);
                }
            }
        }
        let layout = if !hooked && !resized && !reslotted {
            layout
        } else {
            // Sized objects change the breaks the paragraph had without.
            input.objects = object_metrics(&objects);
            self.cx.cache.layout(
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
            .value(self.cx.props, crate::layout::builtin(self.cx.props, name))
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
                fill: fill(&seg.style, self.cx.props),
                shift: metrics.shift,
                gap: metrics.gap,
                hyphens: EcoVec::new(),
            })
            .collect();
        let paints = paints(self.cx.cache, &paragraph.shaped, &layout, &base);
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
        let info = self.cx.shared.paragraph(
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
                boxes: crate::layout::inline::boxes(paragraph, self.cx.props),
                on_grid: None,
                run_ins: paragraph.run_ins.clone(),
            },
            self.cx.now,
        );
        Some(info)
    }

    /// Has the blocks in the margin that end their parent's content stand
    /// beside the leaf before them.
    pub(super) fn end_beside(&mut self) {
        if self.beside.iter().all(|b| b.after) {
            return;
        }
        let plain = self.prev.as_ref().is_some_and(|l| plain_line(l, true));
        for beside in self.beside.make_mut().iter_mut().filter(|b| !b.after) {
            beside.level(plain);
            beside.after = true;
        }
    }

    pub(super) fn leaf(&mut self, leaf: Leaf, origin: Origin) {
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
            blank_top: Abs::zero(),
            over: at,
            closed: false,
            fewest: EcoVec::new(),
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
    pub(super) fn wrappable(&self, item: usize) -> bool {
        let item = &self.items[item];
        matches!(&item.leaf, Leaf::Paragraph(p) if !p.layout.lines.is_empty())
            && !item.clears
            && item.stack.iter().all(|(b, _)| b.extend == Extend::None)
    }

    /// The boundary between the last leaf and `next`: what closed and
    /// opened since, and its cost.
    pub(super) fn boundary(&mut self, next: Option<&Leaf>) -> Boundary {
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
