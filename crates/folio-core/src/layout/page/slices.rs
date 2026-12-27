//! The backdrops of blocks broken across pages that are cut at their breaks
//! (`backdrop-break: slice`, SPEC §5.3), drawn once every page is laid out.

use std::collections::HashMap;
use std::hash::Hasher;

use ecow::EcoVec;
use folio_component::{Abs, Fragment, FragmentItem, Location, Point, Size};

use super::{Page, assemble, content_hash};
use crate::hash::Fx;

/// Draws the backdrops of the blocks broken across pages that cut them at
/// their breaks (`backdrop-break: slice`, SPEC §5.3): each block's backdrop
/// is fitted to the box its slices make when set one above another, in
/// page order, each slice as wide as itself, and each slice draws the part
/// between its breaks, cut at the break lines only; the first slice draws
/// what lies above the box, and the last what lies below it. Each page's
/// hash takes in what it draws. A block whose last slice a run cut short
/// by `last` does not reach is fitted to the slices the run made, so the
/// preview may draw such a page again once the full run lays out the rest.
pub(super) fn slice_backdrops(
    pages: &mut EcoVec<Page>,
    hashes: &mut EcoVec<u64>,
    sliced: &[(usize, EcoVec<assemble::Slice>)],
) {
    if sliced.is_empty() {
        return;
    }
    // Each block's slices, in page order: their heights, and the corners
    // of the box they make, those of its first and last slice. The parts of
    // an element share its location, one after another at the same depth,
    // and a block's first slice starts it.
    let mut blocks: Vec<(Vec<Abs>, [Abs; 4])> = Vec::new();
    let mut open: HashMap<(Location, usize), usize> = HashMap::new();
    // The block of each slice, and which of its slices it is.
    let mut places = Vec::new();
    for slice in sliced.iter().flat_map(|(_, slices)| slices) {
        let key = (slice.location, slice.depth);
        let block = match open.get(&key) {
            Some(&block) if !slice.starts => block,
            _ => {
                blocks.push(Default::default());
                open.insert(key, blocks.len() - 1);
                blocks.len() - 1
            }
        };
        let (heights, corners) = &mut blocks[block];
        places.push((block, heights.len()));
        heights.push(slice.size.height);
        for (corner, radius) in corners.iter_mut().zip(slice.radii) {
            *corner = (*corner).max(radius);
        }
    }
    let mut places = places.into_iter();
    for (page, slices) in sliced {
        // Its slices' places, taken whether or not the page is there.
        let places: Vec<_> = places.by_ref().take(slices.len()).collect();
        let (Some(page_out), Some(hash)) = (
            pages.make_mut().get_mut(*page),
            hashes.make_mut().get_mut(*page),
        ) else {
            continue;
        };
        let mut mixed = Fx::default();
        mixed.write_u64(*hash);
        for (slice, (block, k)) in slices.iter().zip(places) {
            let (heights, corners) = &blocks[block];
            let offset = heights[..k].iter().fold(Abs::zero(), |a, b| a + *b);
            let total = heights.iter().fold(Abs::zero(), |a, b| a + *b);
            let (grid, backdrop) = slice.backdrop.layers();
            // The later place first, which the other's items then move.
            let corners = corners.map(Abs::to_pt);
            for (layer, index, radii) in [
                (backdrop, slice.index, [0.0; 4]),
                (grid, slice.below, corners),
            ] {
                let Some(layer) = layer else {
                    continue;
                };
                let items = crate::layout::math::grid_slice(
                    &layer,
                    Size::new(slice.size.width, total),
                    offset,
                    slice.size.height,
                    (slice.starts, slice.ends),
                    radii,
                );
                if items.is_empty() {
                    continue;
                }
                let mut drawn = Fragment::new(slice.size);
                for (at, item) in &items {
                    drawn.push(*at, item.clone());
                }
                let found = insert_into(&mut page_out.fragment, slice, slice.depth, index, items);
                debug_assert!(found, "the slice of {:?} is on its page", slice.location);
                if found {
                    mixed.write_u64(content_hash(&drawn));
                }
            }
        }
        *hash = mixed.finish();
    }
}

/// Inserts `items` into the fragment of `fragment`'s tree that is the box
/// of `slice`'s block, as tall and wide as the slice and inside `depth`
/// more boxes of the same instance, at the item `index`; whether it found
/// it. Of an element's parts alike in all of that, the one that goes on
/// from the page before is the first on the page, and the one that goes on
/// to the next page the last.
fn insert_into(
    fragment: &mut Fragment,
    slice: &assemble::Slice,
    depth: usize,
    index: usize,
    items: Vec<(Point, FragmentItem)>,
) -> bool {
    let depth = match fragment.location() == slice.location {
        true if depth == 0 && fragment.size == slice.size => {
            assemble::insert(fragment, index, items);
            return true;
        }
        // Past the page's and its body's, which are the root's too.
        true => depth.saturating_sub(1),
        false => depth,
    };
    let holds = |(_, item): &(Point, FragmentItem)| match item {
        FragmentItem::Group(group) => contains(group, slice, depth),
        _ => false,
    };
    let at = match slice.starts {
        true => fragment.items.iter().rposition(holds),
        false => fragment.items.iter().position(holds),
    };
    match at.map(|at| &mut fragment.items.make_mut()[at].1) {
        Some(FragmentItem::Group(group)) => insert_into(group, slice, depth, index, items),
        _ => false,
    }
}

/// Whether `fragment`'s tree holds the box of `slice`'s block, inside
/// `depth` more boxes of the same instance.
fn contains(fragment: &Fragment, slice: &assemble::Slice, depth: usize) -> bool {
    let depth = match fragment.location() == slice.location {
        true if depth == 0 && fragment.size == slice.size => return true,
        true => depth.saturating_sub(1),
        false => depth,
    };
    fragment.items.iter().any(|(_, item)| match item {
        FragmentItem::Group(group) => contains(group, slice, depth),
        _ => false,
    })
}
