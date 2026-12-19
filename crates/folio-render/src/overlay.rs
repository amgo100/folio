//! Editor overlays (SPEC §12.2, §12.4): what an editor draws over a page's
//! display list that is not the page's own content: the caret, a selection,
//! block handles with the names of their elements, breadcrumb anchors, drag
//! handles and snap targets, markers of local overrides and the marks of
//! diagnostics.
//!
//! An [`Overlay`] is sent beside the page's list ([`wire::encode_overlay`])
//! and changes without it: moving the caret sends a new overlay, never the
//! page again. [`render_overlay`](crate::render_overlay) draws a page with
//! its overlay on top; [`overlay_svg`] writes an overlay as an SVG document
//! to stack over the page's, and [`svg_with_overlay`](crate::svg_with_overlay)
//! writes both as one.
//!
//! [`wire::encode_overlay`]: crate::wire::encode_overlay

use ecow::EcoString;
use folio_component::Color;

use crate::list::{Rect, Span, Unknown};

/// The marks an editor draws over one page, in painting order, in the
/// page's coordinates (points, from its top-left corner, `y` down).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Overlay {
    /// The marks.
    pub marks: Vec<Mark>,
}

/// One mark of an [`Overlay`].
#[derive(Debug, Clone, PartialEq)]
pub enum Mark {
    /// The caret: a vertical bar whose top is at `x`, `y`.
    Caret {
        /// Where it stands across the page.
        x: f32,
        /// Its top.
        y: f32,
        /// Its height: its line's.
        height: f32,
    },
    /// One rectangle of a selection.
    Selection(Rect),
    /// A handle of an element's block, drawn around or beside its box.
    Handle(Handle),
    /// A local override (SPEC §5.4) in the box of the element it styles.
    Override {
        /// The box.
        rect: Rect,
        /// The element instance it is set on.
        span: Span,
    },
    /// A diagnostic's mark under the text or box it is reported at.
    Diagnostic {
        /// The box.
        rect: Rect,
        /// How severe it is.
        severity: Severity,
    },
    /// A word the spell checker marks, a squiggle under its box (SPEC
    /// §12.4).
    Misspelling {
        /// The box.
        rect: Rect,
    },
    /// A mark of a kind a later version of the wire format added. Nothing
    /// is drawn. Only the decoder makes one.
    Unknown(Unknown),
}

/// A handle of an element on the page ([`Mark::Handle`]).
#[derive(Debug, Clone, PartialEq)]
pub struct Handle {
    /// What the handle is for.
    pub kind: HandleKind,
    /// The element's box, or for a snap target the line it snaps to (a
    /// rectangle of no width or no height).
    pub rect: Rect,
    /// The element instance, sent back when the handle is used.
    pub span: Span,
    /// The element's name, as a label beside the handle shows it.
    pub element: EcoString,
}

/// What a [`Handle`] is for.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum HandleKind {
    /// The block the caret is in, outlined with its name.
    Block,
    /// An ancestor of that block, as a breadcrumb lists it: where the
    /// breadcrumb's entry points.
    Breadcrumb,
    /// The grip that drags the block.
    Drag,
    /// A place a dragged block may be dropped.
    Snap,
}

/// The severity of a [`Mark::Diagnostic`].
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum Severity {
    /// An error.
    Error,
    /// A warning.
    Warning,
    /// A note or a hint.
    Info,
}

/// The colour of a selection's rectangles: a translucent blue.
pub const SELECTION: Color = Color::rgba(0x33, 0x88, 0xff, 0x55);
/// The colour of the caret, handles and their grips.
pub const ACCENT: Color = Color::rgba(0x1a, 0x5f, 0xd0, 0xff);
/// The colour of a misspelling's squiggle: a red apart from an error's.
pub const MISSPELLING: Color = Color::rgba(0xe0, 0x30, 0x60, 0xff);
/// The colour of an override marker.
pub const OVERRIDE: Color = Color::rgba(0xe0, 0x8a, 0x00, 0xff);

impl Severity {
    /// The colour of its marks.
    pub fn color(self) -> Color {
        match self {
            Self::Error => Color::rgba(0xd0, 0x1f, 0x1f, 0xff),
            Self::Warning => Color::rgba(0xc8, 0x8a, 0x00, 0xff),
            Self::Info => Color::rgba(0x1a, 0x5f, 0xd0, 0xff),
        }
    }
}

/// The side of a handle's grip, in points.
const GRIP: f32 = 6.0;
/// The thickness of a handle's outline and of a snap target's line, in
/// points.
const OUTLINE: f32 = 1.0;

/// Draws one mark on a page's pixmap at a scale.
pub(crate) fn draw(pixmap: &mut tiny_skia::Pixmap, mark: &Mark, scale: f32) {
    match mark {
        Mark::Caret { x, y, height } => {
            // One pixel wide at least, centred on its place.
            let width = (1.0 / scale).max(0.75);
            fill(
                pixmap,
                rect(x - width / 2.0, *y, width, *height),
                ACCENT,
                scale,
            );
        }
        Mark::Selection(r) => fill(pixmap, *r, SELECTION, scale),
        Mark::Handle(handle) => {
            let r = handle.rect;
            match handle.kind {
                HandleKind::Block => {
                    outline(pixmap, r, ACCENT, None, scale);
                    fill(
                        pixmap,
                        rect(r.x - GRIP / 2.0, r.y - GRIP / 2.0, GRIP, GRIP),
                        ACCENT,
                        scale,
                    );
                }
                HandleKind::Breadcrumb => {
                    outline(pixmap, r, ACCENT, Some(vec![3.0, 2.0]), scale);
                }
                HandleKind::Drag => {
                    let top = r.y + (r.height - 2.0 * GRIP).max(0.0) / 2.0;
                    let h = r.height.min(2.0 * GRIP);
                    fill(pixmap, rect(r.x - GRIP - 2.0, top, GRIP, h), ACCENT, scale);
                }
                HandleKind::Snap => {
                    let (w, h) = (r.width.max(OUTLINE), r.height.max(OUTLINE));
                    let (x, y) = (r.x - (w - r.width) / 2.0, r.y - (h - r.height) / 2.0);
                    fill(pixmap, rect(x, y, w, h), ACCENT, scale);
                }
            }
        }
        Mark::Override { rect: r, .. } => {
            fill(pixmap, rect(r.x - 4.0, r.y, 2.0, r.height), OVERRIDE, scale);
        }
        Mark::Diagnostic { rect: r, severity } => squiggle(pixmap, *r, severity.color(), scale),
        Mark::Misspelling { rect: r } => squiggle(pixmap, *r, MISSPELLING, scale),
        Mark::Unknown(_) => {}
    }
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

fn paint(color: Color) -> tiny_skia::Paint<'static> {
    let mut paint = tiny_skia::Paint::default();
    paint.set_color_rgba8(color.r, color.g, color.b, color.a);
    paint.anti_alias = true;
    paint
}

fn fill(pixmap: &mut tiny_skia::Pixmap, r: Rect, color: Color, scale: f32) {
    if let Some(r) = tiny_skia::Rect::from_xywh(r.x, r.y, r.width, r.height) {
        let transform = tiny_skia::Transform::from_scale(scale, scale);
        pixmap.fill_rect(r, &paint(color), transform, None);
    }
}

fn stroke(
    pixmap: &mut tiny_skia::Pixmap,
    path: &tiny_skia::Path,
    color: Color,
    dash: Option<Vec<f32>>,
    scale: f32,
) {
    let stroke = tiny_skia::Stroke {
        width: OUTLINE,
        dash: dash.and_then(|d| tiny_skia::StrokeDash::new(d, 0.0)),
        ..tiny_skia::Stroke::default()
    };
    let transform = tiny_skia::Transform::from_scale(scale, scale);
    pixmap.stroke_path(path, &paint(color), &stroke, transform, None);
}

fn outline(
    pixmap: &mut tiny_skia::Pixmap,
    r: Rect,
    color: Color,
    dash: Option<Vec<f32>>,
    scale: f32,
) {
    // Outside the box, so that the outline covers none of its content.
    let half = OUTLINE / 2.0;
    let Some(r) = tiny_skia::Rect::from_xywh(
        r.x - half,
        r.y - half,
        r.width + OUTLINE,
        r.height + OUTLINE,
    ) else {
        return;
    };
    stroke(
        pixmap,
        &tiny_skia::PathBuilder::from_rect(r),
        color,
        dash,
        scale,
    );
}

/// A wavy line under a box, as editors mark a diagnostic.
fn squiggle(pixmap: &mut tiny_skia::Pixmap, r: Rect, color: Color, scale: f32) {
    const STEP: f32 = 2.0;
    const DEPTH: f32 = 1.5;
    let y = r.y + r.height + 1.0;
    let mut builder = tiny_skia::PathBuilder::new();
    builder.move_to(r.x, y);
    let mut x = r.x;
    let mut down = true;
    while x < r.x + r.width {
        x = (x + STEP).min(r.x + r.width);
        builder.line_to(x, if down { y + DEPTH } else { y });
        down = !down;
    }
    if let Some(path) = builder.finish() {
        stroke(pixmap, &path, color, None, scale);
    }
}

/// The size of an element's name beside its block handle, in points.
const LABEL_SIZE: f32 = 7.0;

/// An overlay as an SVG document as large as its page (`width` by
/// `height` points, one unit per point), to stack over the page's own SVG
/// ([`crate::svg`]) or image: for a host that draws pages as SVG, such as
/// one that shows them in an HTML page without a canvas. Its marks are as
/// [`crate::render_overlay`] draws them, and a block handle also has its
/// element's name in a tab above it, as `@folio/viewer` draws it. Each
/// handle and override marker is a group with `data-kind`, `data-span`
/// (the node and instance, as `node:instance` in decimal) and, for a
/// handle, `data-element` attributes, so that the host finds what a click
/// on it means. Numbers are written to three decimals, so the same
/// overlay gives the same text everywhere.
pub fn overlay_svg(overlay: &Overlay, width: f32, height: f32) -> String {
    use crate::svg::num;
    let mut out = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}pt\" height=\"{h}pt\" \
         viewBox=\"0 0 {w} {h}\">",
        w = num(width),
        h = num(height)
    );
    out.push_str(&svg_marks(overlay));
    out.push_str("</svg>\n");
    out
}

/// The marks of an overlay as SVG elements, in painting order.
pub(crate) fn svg_marks(overlay: &Overlay) -> String {
    use std::fmt::Write as _;

    use crate::svg::{escape, hex, num};
    let mut out = String::new();
    let paint = |color: Color| {
        let mut text = format!("fill=\"{}\"", hex(color));
        if color.a != 255 {
            text.push_str(&format!(
                " fill-opacity=\"{}\"",
                num(f32::from(color.a) / 255.0)
            ));
        }
        text
    };
    let rect = |out: &mut String, r: Rect, color: Color| {
        let _ = write!(
            out,
            "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" {}/>",
            num(r.x),
            num(r.y),
            num(r.width.max(0.0)),
            num(r.height.max(0.0)),
            paint(color)
        );
    };
    let outline = |out: &mut String, r: Rect, dash: bool| {
        let half = OUTLINE / 2.0;
        let _ = write!(
            out,
            "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" fill=\"none\" stroke=\"{}\" \
             stroke-width=\"{}\"{}/>",
            num(r.x - half),
            num(r.y - half),
            num(r.width + OUTLINE),
            num(r.height + OUTLINE),
            hex(ACCENT),
            num(OUTLINE),
            if dash {
                " stroke-dasharray=\"3 2\""
            } else {
                ""
            }
        );
    };
    let span = |s: &Span| format!("{}:{}", s.source.0, s.instance);
    for mark in &overlay.marks {
        match mark {
            Mark::Caret { x, y, height } => {
                rect(&mut out, self::rect(x - 0.375, *y, 0.75, *height), ACCENT);
            }
            Mark::Selection(r) => rect(&mut out, *r, SELECTION),
            Mark::Handle(handle) => {
                let kind = match handle.kind {
                    HandleKind::Block => "block",
                    HandleKind::Breadcrumb => "breadcrumb",
                    HandleKind::Drag => "drag",
                    HandleKind::Snap => "snap",
                };
                let _ = write!(
                    out,
                    "<g data-kind=\"{kind}\" data-span=\"{}\" data-element=\"{}\">",
                    span(&handle.span),
                    escape(&handle.element).replace('"', "&quot;")
                );
                let r = handle.rect;
                match handle.kind {
                    HandleKind::Block => {
                        outline(&mut out, r, false);
                        rect(
                            &mut out,
                            self::rect(r.x - GRIP / 2.0, r.y - GRIP / 2.0, GRIP, GRIP),
                            ACCENT,
                        );
                        // The name in a tab above the box's top-left corner.
                        let pad = 2.0;
                        let tab = LABEL_SIZE + 2.0 * pad;
                        let (x, y) = (r.x - OUTLINE, (r.y - OUTLINE - tab).max(0.0));
                        let _ = write!(
                            out,
                            "<text x=\"{}\" y=\"{}\" font-family=\"sans-serif\" font-size=\"{}\" \
                             fill=\"#ffffff\" stroke=\"{}\" stroke-width=\"{}\" \
                             paint-order=\"stroke\">{}</text>",
                            num(x + pad),
                            num(y + pad + LABEL_SIZE * 0.8),
                            num(LABEL_SIZE),
                            hex(ACCENT),
                            num(tab - LABEL_SIZE),
                            escape(&handle.element)
                        );
                    }
                    HandleKind::Breadcrumb => outline(&mut out, r, true),
                    HandleKind::Drag => {
                        let top = r.y + (r.height - 2.0 * GRIP).max(0.0) / 2.0;
                        let h = r.height.min(2.0 * GRIP);
                        rect(&mut out, self::rect(r.x - GRIP - 2.0, top, GRIP, h), ACCENT);
                    }
                    HandleKind::Snap => {
                        let (w, h) = (r.width.max(OUTLINE), r.height.max(OUTLINE));
                        let (x, y) = (r.x - (w - r.width) / 2.0, r.y - (h - r.height) / 2.0);
                        rect(&mut out, self::rect(x, y, w, h), ACCENT);
                    }
                }
                out.push_str("</g>");
            }
            Mark::Override { rect: r, span: s } => {
                let _ = write!(out, "<g data-kind=\"override\" data-span=\"{}\">", span(s));
                rect(
                    &mut out,
                    self::rect(r.x - 4.0, r.y, 2.0, r.height),
                    OVERRIDE,
                );
                out.push_str("</g>");
            }
            Mark::Diagnostic { rect: r, severity } => {
                svg_squiggle(&mut out, *r, severity.color());
            }
            Mark::Misspelling { rect: r } => svg_squiggle(&mut out, *r, MISSPELLING),
            Mark::Unknown(_) => {}
        }
    }
    out
}

/// A wavy line under a box as an SVG path, as [`squiggle`] draws it.
fn svg_squiggle(out: &mut String, r: Rect, color: Color) {
    use std::fmt::Write as _;

    use crate::svg::{hex, num};
    const STEP: f32 = 2.0;
    const DEPTH: f32 = 1.5;
    let y = r.y + r.height + 1.0;
    let mut d = format!("M{} {}", num(r.x), num(y));
    let mut x = r.x;
    let mut down = true;
    while x < r.x + r.width {
        x = (x + STEP).min(r.x + r.width);
        let _ = write!(d, "L{} {}", num(x), num(if down { y + DEPTH } else { y }));
        down = !down;
    }
    let _ = write!(
        out,
        "<path d=\"{d}\" fill=\"none\" stroke=\"{}\" stroke-width=\"{}\"/>",
        hex(color),
        num(OUTLINE)
    );
}
