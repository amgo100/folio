//! The page and column breaks that blocks ask for where a flow starts or
//! inside a cell, and the blocks that ask.

use folio_syntax::Span;

use super::Flow;
use super::boundary::Part;
use super::leaf::{Item, Leaf};
use crate::layout::master::BreakBefore;

/// Whether a block that starts `flow` asks for a column break (`break-before:
/// column`), which a hidden block makes before its space, as the content
/// would (SPEC §6.3, §13.2).
pub(super) fn column_at_start(flow: &Flow) -> bool {
    flow.items.first().is_some_and(|first| {
        first.before.parts.iter().any(
            |part| matches!(part, Part::Open(block, _) | Part::RunIn(block) if block.break_before == BreakBefore::Column),
        )
    })
}

/// Whether a block that opens at the start of `flow` asks for a page break
/// before it, with the parity of the page after: what a cell's flow, which
/// keeps no break before its first leaf, asks of its row.
pub(super) fn breaks_at_start(flow: &Flow) -> Option<Option<bool>> {
    let first = flow.items.first()?;
    // Every block that starts there asks, as a boundary forces a break
    // (`Builder::boundary`): a later odd or even page wins (#849).
    let mut own = None;
    for part in first.before.parts.iter() {
        if let Part::Open(block, _) | Part::RunIn(block) = part {
            own = asks(&block.break_before, own);
        }
    }
    // A hidden block that names a master forces the break its content's
    // first block asks for on its first leaf (#854).
    if first.before.forced {
        own = Some(first.before.parity.or(own.flatten()));
    }
    // A grid at the start of the cell asks for what its first row's cells
    // ask for.
    match (&first.leaf, own) {
        (Leaf::Band(band), None) => {
            let mut out = None;
            for request in band.cells.iter().filter_map(|c| breaks_at_start(&c.flow)) {
                out = Some(out.flatten().or(request));
            }
            out
        }
        (_, own) => own,
    }
}

/// The page break that a block asking for `break_before` makes with the one
/// `before` it asks for at the same boundary: forced if either is, on an
/// odd or even page as the later one asks, or else as the earlier.
pub(super) fn asks(
    break_before: &BreakBefore,
    before: Option<Option<bool>>,
) -> Option<Option<bool>> {
    match break_before {
        BreakBefore::Page => Some(before.flatten()),
        BreakBefore::OddPage => Some(Some(true)),
        BreakBefore::EvenPage => Some(Some(false)),
        BreakBefore::Auto | BreakBefore::Column | BreakBefore::Named(_) => before,
    }
}

/// The parity of the page a break makes when a block that asks for `own`
/// starts with content whose first block asks for `inner`: the inner one's,
/// or else the block's own.
pub(super) fn asks_after(own: Option<Option<bool>>, inner: Option<bool>) -> Option<bool> {
    inner.or(own.flatten())
}

/// The block whose `break-before: column` asks for the column break before
/// `item`, or the grid whose row does.
pub(super) fn column_block(item: &Item) -> Span {
    item.before
        .parts
        .iter()
        .rev()
        .find_map(|part| match part {
            Part::Open(block, _) | Part::RunIn(block)
                if block.break_before == BreakBefore::Column =>
            {
                Some(block.span)
            }
            _ => None,
        })
        .or(match &item.leaf {
            Leaf::Band(band) => Some(band.span),
            _ => None,
        })
        .unwrap_or_else(Span::detached)
}

/// The block whose `break-before` forces the break before `item`: the last
/// block that opens there asking for one, or the grid whose row does.
pub(super) fn forcing_block(item: &Item) -> Span {
    item.before
        .parts
        .iter()
        .rev()
        .find_map(|part| match part {
            Part::Open(block, _) | Part::RunIn(block)
                if matches!(
                    block.break_before,
                    BreakBefore::Page | BreakBefore::OddPage | BreakBefore::EvenPage
                ) =>
            {
                Some(block.span)
            }
            _ => None,
        })
        .or(match &item.leaf {
            Leaf::Band(band) => Some(band.span),
            _ => None,
        })
        .or_else(|| item.stack.last().map(|(b, _)| b.span))
        .unwrap_or_else(Span::detached)
}
