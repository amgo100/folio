//! Margin notes (SPEC §7.6): the sidenotes of a page set in its margin
//! column, beside the lines that anchor them.
//!
//! The page builder breaks a page without its margin notes, so a note never
//! moves a body line: it records each sidenote anchored on the page with
//! its anchor line's baseline, and the notes are placed after, page by page,
//! in a column as wide as the master's margin column and as tall as the
//! body:
//!
//! - **Anchoring.** A note's first baseline is level with its anchor line's,
//!   so its top stands that far above.
//! - **Collisions.** The notes are set in order, the notes moved from the
//!   page before at the column's top. A note that would overlap the one
//!   before is pushed down, by the larger of their spaces between. One that
//!   would pass the column's foot moves the notes before it up, none more
//!   than its `note-max-raise` above its anchor nor above the column's top,
//!   so that it ends at the foot.
//! - **Moving on.** Where that is not enough, the note moves to the top of
//!   the next page's column, and its anchor line has a marker in the margin
//!   beside it, `→ p. N`. A note taller than the column, or one that does
//!   not fit on the last page, is set anyway, overflowing the column, so
//!   that every note is placed.
//!
//! The notes do not depend on where a page is in the document, but the
//! marker does, and which notes a page sets depends on the pages before it,
//! so they are placed as the pages are dressed, not in the page cache.

use std::sync::Arc;

use ecow::EcoVec;
use folio_component::{Abs, Fragment, FragmentItem, Point, Rect, Size};
use folio_syntax::Span;

use super::super::flow::{Caches, Note, Part};
use super::floats::Limits;
use super::run::{PageRequest, layout_page};
use super::State;

/// Lengths closer than this, in points, are equal.
const EPSILON: f64 = 1e-6;

/// A note laid out at the margin column's width.
struct Laid {
    note: Arc<Note>,
    items: EcoVec<(Point, FragmentItem)>,
    height: Abs,
    /// Its first baseline, from its top.
    first: Abs,
    /// The space it keeps from the note before it.
    gap: Abs,
}

/// A page's margin notes, placed.
pub(super) struct MarginPage {
    /// The notes, as a group in the page's coordinates, if it sets any.
    pub group: Option<Fragment>,
    /// The baselines of the anchor lines of the notes moved to the next
    /// page, from the top of the body, for their markers.
    pub moved: Vec<Abs>,
    /// The notes moved to the next page, in order.
    pub queue: Vec<Arc<Note>>,
    /// The notes that overflow the column, by their source.
    pub overflow: Vec<Span>,
}

/// Places the margin notes of a page whose margin column is `column`, in
/// the page's coordinates, with its top level with the body's: those moved
/// from the page before (`carried`), then those anchored on the page, each
/// with its anchor line's baseline from the body's top. The notes were
/// built for a body `body` wide. On the last page (`last`) no note moves
/// on.
pub(super) fn place(
    carried: &[Arc<Note>],
    anchored: &[(Arc<Note>, Abs)],
    column: Rect,
    body: Abs,
    caches: Caches<'_>,
    last: bool,
) -> MarginPage {
    let height = column.size.height;
    // Each note with where its top would stand by its anchor, and how far
    // above that it may move.
    let mut wanted: Vec<(Laid, Abs, Abs, Option<Abs>)> = Vec::new();
    for note in carried {
        let laid = lay(note, column.size.width, body, caches);
        wanted.push((laid, Abs::zero(), Abs::zero(), None));
    }
    for (note, baseline) in anchored {
        let laid = lay(note, column.size.width, body, caches);
        let top = (*baseline - laid.first).max(Abs::zero());
        let raise = note.margin.map_or(Abs::zero(), |m| m.max_raise);
        wanted.push((laid, top, raise, Some(*baseline)));
    }
    let mut out = MarginPage {
        group: None,
        moved: Vec::new(),
        queue: Vec::new(),
        overflow: Vec::new(),
    };
    // The notes set: each with its top, the top its anchor asks for and
    // how far above that it may move.
    let mut placed: Vec<(Laid, Abs, Abs, Abs)> = Vec::new();
    for (laid, want, raise, anchor) in wanted {
        let below = placed
            .last()
            .map_or(Abs::zero(), |(prev, top, _, _)| *top + prev.height + laid.gap);
        let top = want.max(below);
        if (top + laid.height).to_pt() <= height.to_pt() + EPSILON {
            placed.push((laid, top, want, raise));
            continue;
        }
        // Ending at the column's foot, the notes before move up as far as
        // they need and may.
        let foot = height - laid.height;
        let lowest = (want - raise).max(Abs::zero());
        let mut tops: Vec<Abs> = placed.iter().map(|(_, t, _, _)| *t).collect();
        let mut fits = foot.to_pt() + EPSILON >= lowest.to_pt();
        let mut next = foot;
        let mut gap = laid.gap;
        for i in (0..placed.len()).rev() {
            if !fits {
                break;
            }
            let (prev, top, prev_want, prev_raise) = &placed[i];
            let limit = next - gap - prev.height;
            if limit.to_pt() + EPSILON >= top.to_pt() {
                break;
            }
            if limit.to_pt() + EPSILON < (*prev_want - *prev_raise).max(Abs::zero()).to_pt() {
                fits = false;
                break;
            }
            tops[i] = limit;
            next = limit;
            gap = prev.gap;
        }
        if fits {
            for (i, t) in tops.into_iter().enumerate() {
                placed[i].1 = t;
            }
            placed.push((laid, foot.max(Abs::zero()), want, raise));
        } else if last || laid.height.to_pt() > height.to_pt() + EPSILON {
            // The last page's column, or a note taller than a whole
            // column: set it anyway.
            out.overflow.push(laid.note.span);
            placed.push((laid, top, want, raise));
        } else {
            if let Some(baseline) = anchor {
                out.moved.push(baseline);
            }
            out.queue.push(laid.note.clone());
        }
    }
    if !placed.is_empty() {
        let mut group = Fragment::new(column.size);
        for (laid, top, _, _) in placed {
            for (pos, item) in laid.items.iter() {
                group.push(Point::new(pos.x, pos.y + top), item.clone());
            }
        }
        out.group = Some(group);
    }
    out
}

/// `note` laid out whole in a column `width` wide: built for a body `body`
/// wide, its paragraphs broken again at the column's width.
fn lay(note: &Arc<Note>, width: Abs, body: Abs, caches: Caches<'_>) -> Laid {
    let request = PageRequest {
        flow: &note.flow,
        caches,
        region: Size::new(width, Abs::inf()),
        state: State::START,
        queue: &[],
        width,
        body,
        reserve: None,
        floats: &[],
        limits: Limits::DEFAULT,
        margin: None,
        places_notes: true,
    };
    let (out, _, _) = layout_page(&request);
    // The space before its first block's box, which parts it from the note
    // above it.
    let gap = note
        .flow
        .items
        .first()
        .map_or(Abs::zero(), |item| {
            item.before
                .parts
                .iter()
                .filter_map(|p| match p {
                    Part::Space(s) => Some(*s),
                    _ => None,
                })
                .fold(Abs::zero(), Abs::max)
        });
    Laid {
        note: note.clone(),
        first: out.fragment.first_baseline,
        items: out.fragment.items.clone(),
        height: out.used,
        gap,
    }
}
