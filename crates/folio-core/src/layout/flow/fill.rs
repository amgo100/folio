//! Blocks with a `min-height` (SPEC §6.3), grown once their flow is built.

use folio_component::{Abs, Name};

use super::Flow;
use super::boundary::{Part, Walk, content_top, settle_edge};
use super::heights::leaf_height;
use crate::layout::Room;
use crate::layout::master::{AlignContent, BlockBox};

impl Flow {
    /// Grows a block with a `min-height` whose content is shorter (SPEC
    /// §6.3): solid space at the foot of its content, above its padding and
    /// border, in the boundary after its last leaf, or, as its
    /// `align-content` says, some or all of it at the top of its content
    /// (SPEC §7.2, D-1634-1). Its content is measured
    /// with its paragraphs broken as the flow holds them, at the body's
    /// width, so a region of another width keeps the space found there. A
    /// slide the page builder aligns takes the height of its area instead.
    pub(super) fn fill(&mut self, fill: &Fill) {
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

/// A block with a `min-height` (SPEC §6.3): the leaves it holds, and how
/// deep it is in their stacks.
#[derive(Clone)]
pub(super) struct Fill {
    /// Its first leaf.
    pub(super) first: usize,
    /// The leaf after its last.
    pub(super) end: usize,
    /// How many of its first leaves are the header its render template
    /// made, which stays at its top as `align-content` moves the rest.
    pub(super) header: usize,
    /// Its index in the stacks of its leaves.
    pub(super) depth: usize,
    /// The part its block holds, if it is a part's.
    pub(super) part: Option<Name>,
    /// The height its content box has at least.
    pub(super) min: Abs,
}
