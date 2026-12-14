//! Editor overlays (SPEC §12.2, §12.4): what an editor draws over a page's
//! display list that is not the page's own content: the caret, a selection,
//! block handles with the names of their elements, breadcrumb anchors, drag
//! handles and snap targets, markers of local overrides and the marks of
//! diagnostics.
//!
//! An [`Overlay`] is sent beside the page's list ([`wire::encode_overlay`])
//! and changes without it: moving the caret sends a new overlay, never the
//! page again. [`render_overlay`](crate::render_overlay) draws a page with
//! its overlay on top.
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
