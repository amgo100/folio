//! Dragging floats and resizing objects on the page (SPEC §12.4,
//! "Editing objects"; #150): where a float's handle may be dropped to
//! change its `placement` (the top or the foot of the body, or wrapped
//! against a side of it), and the width a resize grip gives an image or a
//! drawing, the elements that read `width`, each written as the project's
//! mode says through [`crate::style_edit::format_element_hint`]: a layout
//! hint on its call in local mode, its id rule in strict mode.
//!
//! The targets are the page's, from its master: they say where a float
//! may go, not where layout will set it, which the next layout decides
//! (§7.5).

use std::ops::Range;

use ecow::{EcoString, eco_format};
use folio_component::{Abs, Location, Point, Rect, Size, Value};
use folio_core::text::{TextBlock, TextFlow};

use crate::PageMaster;
use crate::diag::Files;
use crate::handles::Handles;

/// The region of a page a float may be dragged within, from its master.
#[derive(Debug, Copy, Clone, PartialEq)]
pub struct Frame {
    /// The body.
    pub body: Rect,
    /// The margin column, where the master has one (SPEC §7.6).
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
/// or foot, or a side of the body beside the float).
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
/// the right side of the body (`side`). `placement: margin`, which
/// takes a master with a margin column, is not offered.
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
    let Some(at) = page_box(handles, page, element) else {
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
    targets
}

/// Whether an element reads `width`, so that a resize grip on it means
/// something: an image or a drawing (§9).
pub fn resizable(handles: &Handles, element: usize) -> bool {
    element < handles.len() && matches!(handles.name(element), "image" | "draw")
}

/// The width a resize grip gives the image or drawing `element` dragged to
/// `width` on page `page`, as a stylesheet writes it: a whole percentage,
/// from 5% to 100%, of the width of the box around it there (its line's
/// block, as `width` takes a ratio of the line), or of the body's where
/// none shows. In a `wrap` float, whose box is as wide as its pictures are,
/// `wrapped` gives the width its content has in the body
/// ([`wrapped_line`]), which it takes its part of (D-1866-2). `None` for an element that does not read `width` or a page
/// that shows none of it.
pub fn object_width(
    handles: &Handles,
    frame: &Frame,
    page: usize,
    element: usize,
    width: Abs,
    wrapped: Option<Abs>,
) -> Option<EcoString> {
    if !resizable(handles, element) {
        return None;
    }
    page_box(handles, page, element)?;
    let around = wrapped
        .or_else(|| {
            let parent = handles.parent(element)?;
            Some(page_box(handles, page, parent)?.size.width)
        })
        .unwrap_or(frame.body.size.width)
        .to_pt();
    let share = if around > 0.0 {
        width.to_pt() / around
    } else {
        1.0
    };
    let percent = (share * 100.0).round().clamp(5.0, 100.0);
    Some(eco_format!("{percent}%"))
}

/// How wide the content of the `wrap` float around `element` is in the body
/// of a page laid out in `frame`, before the float is made as wide as its
/// pictures (SPEC §7.7, D-1866-2): `None` outside such a float. `text` is
/// the build's text, in the styles of `styled`.
pub fn wrapped_line(
    handles: &Handles,
    frame: &Frame,
    element: usize,
    text: &folio_core::text::Text,
    styled: &folio_core::style::Styled,
) -> Option<Abs> {
    fn find(block: &TextBlock, location: Location) -> Option<&TextBlock> {
        if block.location == location && block.float {
            return Some(block);
        }
        block.children.iter().find_map(|child| match child {
            TextFlow::Block(child) => find(child, location),
            TextFlow::Paragraph(_) => None,
        })
    }
    let props = &styled.properties;
    let mut around = handles.ancestors(element).into_iter();
    let float = around.find(|&i| handles.is_float(i))?;
    let block = find(&text.root, handles.location(float))?;
    let value = |name: &str| block.style.value(props, props.builtin(name));
    if !matches!(value("placement"), Some(Value::Keyword(k)) if k.as_str() == "wrap") {
        return None;
    }
    let body = frame.body.size.width;
    Some(match value("width") {
        Some(Value::Ratio(part)) => body * part.get(),
        Some(Value::Length(width)) => (*width).min(body),
        _ => body,
    })
}

/// An element's boxes on a page, together.
fn page_box(handles: &Handles, page: usize, element: usize) -> Option<Rect> {
    handles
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
