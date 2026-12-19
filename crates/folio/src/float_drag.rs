//! Dragging and resizing floats on the page (SPEC §12.4, "Editing
//! objects"; #150): where a float's handle may be dropped to change its
//! `placement` (the top or the foot of the body, the margin column, or
//! wrapped against a side of the body), and the width a resize handle
//! gives it, each written as the project's mode says through
//! [`crate::style_edit::format_element`]: a layout hint on its call in
//! local mode, its id rule in strict mode.
//!
//! The targets are the page's, from its master: they say where a float
//! may go, not where layout will set it, which the next layout decides
//! (§7.5).

use std::ops::Range;

use ecow::{EcoString, eco_format};
use folio_component::{Abs, Point, Rect, Size};

use crate::PageMaster;
use crate::diag::Files;
use crate::handles::Handles;

/// The regions of a page a float may be dragged to, from its master.
#[derive(Debug, Copy, Clone, PartialEq)]
pub struct Frame {
    /// The body.
    pub body: Rect,
    /// The margin column, if the master has one (§7.6).
    pub margin: Option<Rect>,
}

impl Frame {
    /// The frame of a page laid out on `master`.
    pub fn of(master: &PageMaster) -> Self {
        Self {
            body: master.body,
            margin: master.margin_column(),
        }
    }
}

/// A place a dragged float may be dropped: the properties a drop there
/// sets, and the area of the page that shows it (a line at the body's top
/// or foot, the margin column or a side of the body beside the float).
#[derive(Debug, Clone, PartialEq)]
pub struct FloatTarget {
    /// The properties, in the order they are set, with their values as a
    /// stylesheet writes them.
    pub set: Vec<(&'static str, &'static str)>,
    /// The area, relative to the page's top-left corner.
    pub rect: Rect,
}

/// The places on page `page` where the float `element` may be dropped,
/// for a page laid out in `frame`: none where it is not a float or the
/// page shows no box of it. A wrapped float stands against the left or
/// the right side of the body (`side`); the margin column is offered only
/// where the master has one.
pub fn float_targets(
    handles: &Handles,
    frame: &Frame,
    page: usize,
    element: usize,
) -> Vec<FloatTarget> {
    if element >= handles.len() || !handles.is_float(element) {
        return Vec::new();
    }
    // Its boxes on the page, together.
    let Some(at) = handles
        .boxes(element)
        .filter(|(p, _)| *p == page)
        .map(|(_, r)| r)
        .reduce(|a, b| {
            let x = a.origin.x.min(b.origin.x);
            let y = a.origin.y.min(b.origin.y);
            let right = (a.origin.x + a.size.width).max(b.origin.x + b.size.width);
            let bottom = (a.origin.y + a.size.height).max(b.origin.y + b.size.height);
            Rect::new(Point::new(x, y), Size::new(right - x, bottom - y))
        })
    else {
        return Vec::new();
    };
    let body = frame.body;
    let line = |y: Abs| {
        Rect::new(
            Point::new(body.origin.x, y),
            Size::new(body.size.width, Abs::zero()),
        )
    };
    let mut targets = vec![
        FloatTarget {
            set: vec![("placement", "top")],
            rect: line(body.origin.y),
        },
        FloatTarget {
            set: vec![("placement", "bottom")],
            rect: line(body.origin.y + body.size.height),
        },
    ];
    // Beside the float, as tall as it, within the body.
    let top = at.origin.y.max(body.origin.y);
    let height = at
        .size
        .height
        .min(body.origin.y + body.size.height - top)
        .max(Abs::zero());
    let half = body.size.width / 2.0;
    for (side, x) in [("left", body.origin.x), ("right", body.origin.x + half)] {
        targets.push(FloatTarget {
            set: vec![("placement", "wrap"), ("side", side)],
            rect: Rect::new(Point::new(x, top), Size::new(half, height)),
        });
    }
    if let Some(column) = frame.margin {
        targets.push(FloatTarget {
            set: vec![("placement", "margin")],
            rect: Rect::new(
                Point::new(column.origin.x, top),
                Size::new(column.size.width, height),
            ),
        });
    }
    targets
}

/// The width a float's resize handle gives it when dragged to `width`, as
/// a stylesheet writes it: a whole percentage of the body's width, from
/// 5% to 100%.
pub fn float_width(frame: &Frame, width: Abs) -> EcoString {
    let body = frame.body.size.width.to_pt();
    let share = if body > 0.0 {
        width.to_pt() / body
    } else {
        1.0
    };
    let percent = (share * 100.0).round().clamp(5.0, 100.0);
    eco_format!("{percent}%")
}

/// Where the call of an element is written: its file's project path and
/// the bytes of its node, what [`crate::style_edit::format_element`] finds
/// the element by. `None` where it is not written in a file.
pub fn written(
    files: &dyn Files,
    handles: &Handles,
    element: usize,
) -> Option<(EcoString, Range<usize>)> {
    if element >= handles.len() {
        return None;
    }
    let span = handles.span(element);
    let id = span.id()?;
    let source = files.source(id)?;
    let range = source.find(span)?.range();
    Some((files.path(id)?, range))
}
