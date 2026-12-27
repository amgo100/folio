//! The floats that leave a flow (SPEC §7.5, §7.7), and the width of what
//! they hold.

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::Arc;

use ecow::{EcoString, EcoVec};
use folio_component::{Abs, Location, Name, Value};
use folio_syntax::Span;

use super::Flow;
use super::boundary::{Boundary, Part};
use super::leaf::{Item, Leaf};
use super::notes::{AlignPoint, Note};
use super::objects::InlineObject;
use crate::layout::cache::Cache;
use crate::layout::master::BlockBox;
use crate::layout::page::{Placing, Reach};

/// Where a float may be placed (SPEC §7.5, §7.7): its `placement`, of
/// those the page builder makes. A float with `here` or `margin` stays in
/// the flow, the last until margin floats are laid out.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub(in crate::layout) enum FloatPlace {
    /// Here where it fits, else at the top or foot of a page, or on a page
    /// of floats.
    Auto,
    /// At the top of a page's body.
    Top,
    /// At the foot of a page's body.
    Bottom,
    /// On a page of floats.
    Page,
    /// Beside the text of its anchor's paragraph, which wraps around it
    /// (SPEC §7.7).
    Wrap(WrapRules),
}

/// The width of the widest image or block object of `flow`, whose lines
/// are `body` wide, if it has one: what a `wrap` float holds (D-82-2).
pub(super) fn content_width(flow: &Flow, body: Abs) -> Option<Abs> {
    let mut widest: Option<Abs> = None;
    let mut see = |w: Abs| widest = Some(widest.map_or(w, |m| m.max(w)));
    for item in &flow.items {
        match &item.leaf {
            Leaf::Paragraph(info) => {
                for object in &info.objects {
                    if let Some(image) = &object.image {
                        see(
                            crate::layout::math::image_size(image, info.slot.width, Abs::zero())
                                .width,
                        );
                    } else if object.drawing
                        && let Some(metrics) = object.metrics
                    {
                        // A drawing is as wide as it is (SPEC §9).
                        see(metrics.width.min(body));
                    }
                }
            }
            Leaf::Box(object) => see(object.size.width.min(body)),
            _ => {}
        }
    }
    widest
}

/// Keeps the blocks and pictures of a `wrap` float's `flow`, built for a
/// body `body` wide, that take a part of the width around them at the
/// widths they have there, as the float is as wide as its pictures are,
/// `width` (D-1866-2): only where it is narrower than they are, for the
/// text beside it, are they made to fit. `None` where it has none.
pub(super) fn held_widths(flow: &Flow, body: Abs, width: Abs, cache: &Cache) -> Option<Flow> {
    let part = |o: &InlineObject| {
        o.fit.is_some()
            || (o.image.as_ref()).is_some_and(|i| {
                matches!(i.width, Value::Ratio(_)) || crate::style::number(&i.width).is_some()
            })
    };
    let holds = |item: &Item| {
        item.stack.iter().any(|(b, _)| b.takes_part())
            || matches!(&item.leaf, Leaf::Paragraph(info) if info.objects.iter().any(part))
    };
    if !flow.items.iter().any(holds) {
        return None;
    }
    let mut flow = flow.clone();
    // Equal blocks become one again, as the flow shares each.
    let mut held: HashMap<Arc<BlockBox>, Arc<BlockBox>> = HashMap::new();
    let mut hold = |block: &mut Arc<BlockBox>| {
        if block.takes_part() {
            let kept = held.entry(block.clone()).or_insert_with(|| block.held());
            *block = kept.clone();
        }
    };
    let mut open = |parts: &mut EcoVec<Part>| {
        if parts
            .iter()
            .any(|p| matches!(p, Part::Open(b, _) if b.takes_part()))
        {
            for part in parts.make_mut() {
                if let Part::Open(block, _) = part {
                    hold(block);
                }
            }
        }
    };
    open(&mut flow.end.parts);
    for item in &mut flow.items {
        open(&mut item.before.parts);
    }
    for item in &mut flow.items {
        if item.stack.iter().any(|(b, _)| b.takes_part()) {
            for (block, _) in item.stack.make_mut() {
                hold(block);
            }
        }
        let Leaf::Paragraph(info) = &mut item.leaf else {
            continue;
        };
        if !info.objects.iter().any(part) {
            continue;
        }
        // The width of its lines in the float.
        let stack = item.stack.iter().map(|(b, _)| b);
        let at = Placing::of(stack, width - body, Reach::default(), |_| false).1;
        let most = (info.slot.width + at.dw()).max(Abs::pt(1.0));
        for object in Arc::make_mut(info).objects.make_mut() {
            if part(object) {
                object.hold(most, cache);
            }
        }
    }
    Some(flow)
}

/// How text wraps around a `wrap` float (SPEC §7.7).
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub(in crate::layout) struct WrapRules {
    /// The side of the body it stands against (`side`).
    pub side: WrapSide,
    /// How wide it is: its content's width, within what leaves the text
    /// beside it `min_line`.
    pub width: Abs,
    /// The distance between it and the text beside it (`wrap-gap`).
    pub gap: Abs,
    /// The narrowest line set beside it (`wrap-min-line` of the body).
    pub min_line: Abs,
    /// Whether text takes both sides of it (`wrap-sides: both`), not only
    /// the wider.
    pub both: bool,
    /// Whether it stands level with its anchor's line rather than the
    /// first of its paragraph (`wrap-align: anchor-line`).
    pub anchor_line: bool,
    /// The point of it that is level with that line (`align-point`, SPEC
    /// §7.1, D-1778-1): `auto` is its top.
    pub point: AlignPoint,
}

/// The side a `wrap` float stands against (`side`).
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub(in crate::layout) enum WrapSide {
    Left,
    Right,
    Inner,
    Outer,
}

/// A `wrap` float that stands beside a paragraph (SPEC §7.7, D-1778-1):
/// one written in it, or before it.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(in crate::layout) struct Wrapped {
    /// The float.
    pub float: Arc<Float>,
    /// Where its anchor is in the paragraph's text: at its start for a
    /// float written before it.
    pub at: usize,
}

/// A float that left the flow at its anchor (SPEC §7.5): the flow of its
/// blocks, which the page builder places whole, and how. Like a note, it
/// does not depend on where in the document it is, so that pages that
/// place it can be found in the page cache wherever an edit moved it.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(in crate::layout) struct Float {
    /// The element instance.
    pub location: Location,
    /// Where it was made.
    pub span: Span,
    /// Its blocks flattened, its own block the outermost, without the
    /// spaces before its box and after it.
    pub flow: Flow,
    /// For a `wrap` float beside its text, the same flow with the widths
    /// it holds there ([`held_widths`]), where it holds any.
    pub held: Option<Arc<Flow>>,
    /// Where it may go.
    pub place: FloatPlace,
    /// Its class, whose floats keep their source order (`float-order`).
    pub class: EcoString,
    /// How many pages it may wait after its anchor's page (`max-defer`).
    pub max_defer: usize,
    /// Whether, in a layout container's child flow, it goes to the page's
    /// float areas rather than the container's (`float-area: page`, SPEC
    /// §7.5, D-1121-1).
    pub page_area: bool,
    /// Its box's `space-before`, which separates it from what is above
    /// it, and its `space-after`.
    pub space_before: Abs,
    pub space_after: Abs,
    /// The boundary before its first leaf as it stands at the top of a
    /// page, which drops the leading above a first line.
    pub head: Boundary,
    /// The width of the body its flow was built for, which its paragraphs
    /// are broken at: a page of another width breaks them again.
    pub body: Abs,
    /// The notes of the footnotes anchored in it, in the order of their
    /// anchors, which go to the foot of the page it is placed on (D-80-4).
    /// Its flow's paragraphs anchor none.
    pub notes: EcoVec<Arc<Note>>,
    /// The part its `align-point: baseline(..)` names, where it has none
    /// of that name.
    pub no_part: Option<Name>,
}

/// The most pages a float may wait (`max-defer`), so that a float page
/// comes in reach of every float.
pub(super) const MAX_DEFER: usize = 1000;

/// Whether a float's content holds a layout container: such a float stays
/// in the flow (SPEC §7.5).
pub(super) fn holds_container(flow: &Flow) -> bool {
    flow.items.iter().any(|item| match &item.leaf {
        Leaf::Band(band) => band.cells.iter().any(|c| holds_container(&c.flow)),
        Leaf::Container(_) => true,
        _ => false,
    })
}
