// Folio: this file is Folio's own (Folio's SPEC §14.3, #1814).

//! Limits on what reading a drawing takes, as a drawing is a file Folio does
//! not trust: its masks, patterns, clip paths, filters and markers can use
//! each other, so that a short file asks for a tree that has no end.
//!
//! The meter is of the thread that reads: a drawing nested in another's
//! `data:` URL is read on the same thread, and counts with it. Once a limit
//! is reached, nothing more is converted and the outermost drawing is an
//! error (`Error::TooMuchWork`).

use std::cell::Cell;

use super::svgtree::{AId, NodeKind, SvgNode};

/// What converting may take beyond converting each element of the outermost
/// drawing once, in elements ([`cost`]): its masks, patterns, clip paths and
/// filters converted again for each shape that uses them, its markers drawn
/// at each point, and the drawings nested in it. An element takes about a
/// kilobyte.
const MAX_AGAIN: u64 = 1 << 20;

/// The steps of the searches whose time grows with the square of the file:
/// for links that go in a circle, along chains of `href`, and for the result
/// that a filter primitive reads.
const MAX_STEPS: u64 = 1 << 27;

/// The steps of matching the rules of style sheets with elements: about
/// three seconds, or a thousand rules for each of 170,000 elements.
const MAX_MATCHES: u64 = 1 << 28;

/// How deep elements may be converted inside each other, where a mask,
/// pattern, clip path, filter or marker used by an element is inside it and
/// counts for [`LINK`]. The parser allows 1,024 elements.
const MAX_DEPTH: u32 = 1280;

/// What a link to a mask, pattern, clip path, filter or marker counts for in
/// [`MAX_DEPTH`], by the stack it takes.
pub(crate) const LINK: u32 = 8;

/// What a drawing nested in another's `data:` URL counts for in
/// [`MAX_DEPTH`], by the stack that reading it takes.
const NESTED: u32 = 64;

#[derive(Clone, Copy)]
struct Meter {
    /// The drawings being read, one inside another.
    level: u32,
    left: u64,
    steps: u64,
    depth: u32,
    over: bool,
}

const FRESH: Meter = Meter {
    level: 0,
    left: MAX_AGAIN,
    steps: MAX_STEPS,
    depth: 0,
    over: false,
};

thread_local! {
    static METER: Cell<Meter> = const { Cell::new(FRESH) };
    /// What is left of [`MAX_MATCHES`], apart from the rest as it is counted
    /// so often.
    static MATCHES: Cell<u64> = const { Cell::new(MAX_MATCHES) };
}

fn update<T>(change: impl FnOnce(&mut Meter) -> T) -> T {
    METER.with(|cell| {
        let mut meter = cell.get();
        let out = change(&mut meter);
        cell.set(meter);
        if meter.over {
            MATCHES.set(0);
        }
        out
    })
}

/// A drawing being read.
pub(crate) struct Reading {
    inside: Option<Inside>,
}

impl Drop for Reading {
    fn drop(&mut self) {
        self.inside = None;
        update(|meter| {
            meter.level -= 1;
            if meter.level == 0 {
                *meter = FRESH;
                MATCHES.set(MAX_MATCHES);
            }
        });
    }
}

/// Starts to read a drawing; past a limit, [`over`] says so.
pub(crate) fn read() -> Reading {
    let level = update(|meter| {
        meter.level += 1;
        meter.level
    });
    let inside = if level > 1 { inside(NESTED) } else { None };
    Reading { inside }
}

/// Lets the outermost drawing convert each of its elements once.
pub(crate) fn allow(root: SvgNode) {
    if update(|meter| meter.level == 1) {
        let own = root.descendants().map(|node| cost(&node)).sum::<u64>();
        update(|meter| meter.left = meter.left.saturating_add(own));
    }
}

/// Puts the meter aside while a drawing that has limits of its own is read:
/// a COLR glyph's.
#[cfg(feature = "text")]
pub(crate) fn apart<T>(read: impl FnOnce() -> T) -> T {
    /// Puts the meter back, after a panic too.
    struct Back(Meter, u64);
    impl Drop for Back {
        fn drop(&mut self) {
            METER.set(self.0);
            MATCHES.set(self.1);
        }
    }
    let _back = Back(METER.replace(FRESH), MATCHES.replace(MAX_MATCHES));
    read()
}

/// What an element takes to convert, or a text node: more for a long value,
/// such as a path's data or an image's.
fn cost(node: &SvgNode) -> u64 {
    let long = match node.kind_ref() {
        NodeKind::Element { .. } => {
            let values = node.attributes().iter().map(|a| a.value.len());
            values.sum::<usize>() / 64
        }
        NodeKind::Text(text) => text.len() / 4,
        NodeKind::Root => 0,
    };
    1 + long as u64
}

/// How deep in its drawing an element may be before the way up from it, which
/// each inherited attribute takes, counts as steps.
const SHALLOW: u64 = 64;

/// Counts an element converted; `false` once the limit is reached.
pub(crate) fn element(node: &SvgNode) -> bool {
    let up = node.ancestors().count() as u64;
    (up <= SHALLOW || step(4 * up)) && take(cost(node))
}

/// Counts a value that is read again for an element, of the element itself
/// or one that it inherits from: a long one, as a list of a megabyte takes
/// a tenth of a second.
pub(crate) fn value(value: &str) -> bool {
    value.len() < 256 || take(value.len() as u64 / 16)
}

/// Counts a node that a search visits, and the attribute it reads there.
pub(crate) fn search(node: &SvgNode, aid: AId) -> bool {
    let value = node.attributes().iter().find(|a| a.name == aid);
    step(1 + value.map_or(0, |a| a.value.len() as u64 / 4))
}

/// Counts an element converted with all that is in it.
pub(crate) fn whole(node: &SvgNode) -> bool {
    !over() && node.descendants().all(|node| element(&node))
}

/// Counts what takes as much as `elements`.
pub(crate) fn take(elements: u64) -> bool {
    update(|meter| {
        // Outside of reading a drawing, nothing is counted.
        if meter.level == 0 {
            return true;
        }
        if meter.over || meter.left < elements {
            meter.over = true;
            return false;
        }
        meter.left -= elements;
        true
    })
}

/// Counts steps of a search.
pub(crate) fn step(steps: u64) -> bool {
    update(|meter| {
        if meter.level == 0 {
            return true;
        }
        if meter.over || meter.steps < steps {
            meter.over = true;
            return false;
        }
        meter.steps -= steps;
        true
    })
}

/// Counts steps of matching a style sheet's rules, while a drawing is read.
/// `false` once any limit is reached.
pub(crate) fn matches(steps: u64) -> bool {
    let left = MATCHES.get();
    if left < steps {
        update(|meter| meter.over = true);
        return false;
    }
    MATCHES.set(left - steps);
    true
}

/// Whether a limit was reached.
pub(crate) fn over() -> bool {
    METER.get().over
}

/// Being inside an element or a link.
pub(crate) struct Inside(u32);

impl Drop for Inside {
    fn drop(&mut self) {
        update(|meter| meter.depth -= self.0);
    }
}

/// Goes into an element (1) or a link ([`LINK`]); `None` past the limit.
pub(crate) fn inside(depth: u32) -> Option<Inside> {
    update(|meter| {
        if meter.over || meter.depth + depth > MAX_DEPTH {
            meter.over = true;
            return None;
        }
        meter.depth += depth;
        Some(Inside(depth))
    })
}
