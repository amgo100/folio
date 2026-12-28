//! The boundaries between leaves: what lies there, and what a page break
//! costs.

use std::hash::{Hash, Hasher};
use std::sync::Arc;

use ecow::EcoVec;
use folio_component::{Abs, Location};
use folio_syntax::Span;

use super::leaf::shared;
use super::{Flow, KEEP, MOST_SOFT, UNBREAKABLE};
use crate::layout::master::BlockBox;

/// One step of what lies between two leaves.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(in crate::layout) enum Part {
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
pub(in crate::layout) enum Constraint {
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
    /// It leaves fewer lines of a block than its `break-min-lines` on the
    /// next page (SPEC §7.1).
    BlockWidow(Span),
    /// It leaves fewer than that on the page.
    BlockOrphan(Span),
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
pub(in crate::layout) struct Boundary {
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
    pub(super) fn same(&self, other: &Self) -> bool {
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
pub(in crate::layout) enum Walk {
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
    pub(in crate::layout) fn walk(&self, how: Walk, mut f: impl FnMut(&Part, Abs)) -> Abs {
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
    pub(in crate::layout) fn gap(&self) -> Abs {
        self.walk(Walk::Through, |_, _| {})
    }

    /// What a break here costs: for the constraints it goes against, and for
    /// the blocks it falls in that have a `break-cost`.
    pub(in crate::layout) fn cost(&self) -> f64 {
        self.penalty + self.soft.min(MOST_SOFT)
    }

    /// What a break here costs a page that is the last of its spread more
    /// than [`Self::cost`] (`keep-on-spread`, SPEC §7.1).
    pub(in crate::layout) fn spread_penalty(&self) -> f64 {
        KEEP * f64::from(self.spreads)
    }

    /// The widest of the spaces before and after blocks here, zero where
    /// there is none.
    pub(in crate::layout) fn space(&self) -> Abs {
        self.parts
            .iter()
            .fold(Abs::zero(), |space, part| match part {
                Part::Space(s) => space.max(*s),
                _ => space,
            })
    }

    /// The boundary with the widest of its spaces `by` wider, and so its
    /// whole gap.
    pub(in crate::layout) fn spaced(&self, by: Abs) -> Self {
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
    pub(in crate::layout) fn opens(&self) -> usize {
        self.parts
            .iter()
            .filter(|p| matches!(p, Part::Open(..)))
            .count()
    }
}

/// Settles what stands at an edge of a block's content, `parts` from the
/// edge inwards up to the first that takes room whatever stands around it:
/// spaces go, and half the leading of the line there stays, even at the
/// foot of a page. Returns the largest of the spaces.
pub(super) fn settle_edge<'a>(parts: impl Iterator<Item = &'a mut Part>) -> Abs {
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
pub(in crate::layout) fn content_top(before: &Boundary, skip: usize) -> Option<usize> {
    let (open, _) = before
        .parts
        .iter()
        .enumerate()
        .filter(|(_, part)| matches!(part, Part::Open(..)))
        .nth(skip)?;
    let inset = matches!(before.parts.get(open + 1), Some(Part::Solid(_)));
    Some(open + 1 + usize::from(inset))
}

/// Makes the spaces and leading of `parts` after block `opened` starts
/// solid, so that a page break before the block does not drop them; spaces
/// that would collapse count once.
pub(super) fn keep_spaces(parts: &mut EcoVec<Part>, opened: &Arc<BlockBox>) {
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
pub(super) fn strip_spaces<'p>(
    parts: impl Iterator<Item = &'p Part>,
    space: &mut Abs,
) -> EcoVec<Part> {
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

/// Takes from `flow` the spaces and leading before its first leaf that
/// stand outside what its first blocks show: the spaces before the first
/// padding, border or float, which collapse through the boxes that open
/// before them as the spaces before the flow would, and the leading there
/// unless a box that opens before it shows (a background, a border, a
/// `min-height` or ruled lines), whose top it stands inside.
pub(super) fn take_leading(flow: &mut Flow) -> Vec<Part> {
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
pub(super) fn take_trailing(flow: &mut Flow) -> Vec<Part> {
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

/// Adds the cost of a break inside block `b` to `out`.
pub(super) fn breaking(b: &BlockBox, out: &mut Boundary) {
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
