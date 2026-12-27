//! How tall leaves and flows are, unbroken.

use folio_component::Abs;

use super::Flow;
use super::boundary::{Part, Walk};
use super::leaf::Leaf;
use crate::layout::master::BlockBox;

/// How tall a leaf is in the flow as it was built: a paragraph from its
/// first line's ascent to its last line's descent, with the leading
/// between them.
pub(in crate::layout) fn leaf_height(leaf: &Leaf) -> Abs {
    match leaf {
        Leaf::Paragraph(paragraph) => {
            let lines = &paragraph.layout.lines;
            let mut height = Abs::zero();
            for (i, line) in lines.iter().enumerate() {
                height += line.ascent + line.descent;
                if i > 0 {
                    let above = &lines[i - 1];
                    let lead = line.baseline - above.baseline - above.descent - line.ascent;
                    height += lead.max(Abs::zero());
                }
            }
            height
        }
        Leaf::Empty => Abs::zero(),
        Leaf::Box(object) => object.size.height,
        Leaf::Band(band) => band.height,
        Leaf::Container(leaf) => leaf.alone.unwrap_or(leaf.height),
    }
}

/// How tall a flow is, unbroken, from the top of its outermost box to the
/// bottom: what a cell of a band needs.
pub(in crate::layout) fn flow_height(flow: &Flow) -> Abs {
    let mut height = Abs::zero();
    for (i, item) in flow.items.iter().enumerate() {
        height += if i == 0 {
            item.before.walk(Walk::Start, |_, _| {})
        } else {
            item.before.gap()
        };
        height += leaf_height(&item.leaf);
    }
    height + flow.end.walk(Walk::End, |_, _| {})
}

/// The spaces above and below blocks nested in each other, outermost first,
/// that the padding or border of a block around them holds: those a page
/// that the innermost fills has besides their padding and borders (SPEC
/// §7.1).
pub(super) fn held_spaces<'b>(boxes: impl Iterator<Item = &'b BlockBox> + Clone) -> Abs {
    let held = |space: fn(&BlockBox) -> Abs, inset: fn(&BlockBox) -> Abs| {
        let mut inside = false;
        let (mut total, mut pending) = (Abs::zero(), Abs::zero());
        for b in boxes.clone() {
            if inside {
                pending = pending.max(space(b));
            }
            if inset(b) != Abs::zero() {
                total += std::mem::take(&mut pending);
                inside = true;
            }
        }
        total + pending
    };
    held(|b| b.space_before, |b| b.inset().top) + held(|b| b.space_after, |b| b.inset().bottom)
}

/// How tall the child flow of a layout container is, unbroken, in a region
/// of its own (SPEC §3.3): with the spaces that padding or a border holds
/// inside its first and last blocks, which [`flow_height`] leaves out (#1167).
pub(super) fn region_height(flow: &Flow) -> Abs {
    let start = |how| flow.boundary(0).walk(how, |_, _| {});
    let end = |how| flow.end.walk(how, |_, _| {});
    flow_height(flow) - start(Walk::Start) - end(Walk::End)
        + start(Walk::Through)
        + end(Walk::Bottom).max(end(Walk::End))
}

/// How tall a flow is, unbroken, as one block of a page holds it: the
/// spaces that collapse through its top, the height from there to where
/// the spaces that collapse through its bottom start, and those. The
/// spaces between its leaves, and those that padding or a border holds
/// inside a box, are in the height (SPEC §6.3).
pub(super) fn extent(flow: &Flow) -> (Abs, Abs, Abs) {
    fn edge<'a>(parts: impl Iterator<Item = &'a Part>) -> Abs {
        let mut space = Abs::zero();
        for part in parts {
            match part {
                Part::Space(s) => space = space.max(*s),
                Part::Lead(h) | Part::Solid(h) if *h != Abs::zero() => break,
                _ => {}
            }
        }
        space
    }
    let first = flow.boundary(0);
    let before = edge(first.parts.iter());
    let after = edge(flow.end.parts.iter().rev());
    let mut height = first.gap() - before;
    for (i, item) in flow.items.iter().enumerate() {
        if i > 0 {
            height += item.before.gap();
        }
        height += leaf_height(&item.leaf);
    }
    height += flow.end.gap() - after;
    (before, height.max(Abs::zero()), after)
}
