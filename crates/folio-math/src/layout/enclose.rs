//! What encloses, strikes or hides a body: boxes, cancel strokes and
//! phantoms.

use unicode_math_class::MathClass;

use super::font::Constant;
use super::fragment::{Frame, FrameFragment, MathFragment};
use super::{Ctx, Style};
use crate::{Boxed, Cancel, CancelStroke, Phantom};

/// The space between a box's frame and its body, in ems: TeX's `\fboxsep`
/// of 3pt at 10pt.
const BOX_PADDING: f64 = 0.3;

/// How far a cancel stroke reaches beyond its body's box at each end, in
/// ems.
const CANCEL_OVERHANG: f64 = 0.1;

/// Lays out a body in a box: a frame of rules as thick as a fraction's,
/// the padding of TeX's `\fbox` away from it.
pub(crate) fn layout_boxed(
    ctx: &mut Ctx,
    boxed: &Boxed,
    style: Style,
    out: &mut Vec<MathFragment>,
) {
    let body = ctx
        .layout_row(&boxed.body, style, MathClass::Normal)
        .into_frame();
    let size = ctx.font_size(style);
    let rule = ctx.constant(Constant::FractionRuleThickness, style);
    let inset = BOX_PADDING * size + rule;
    let width = body.width + 2.0 * inset;
    let height = body.height + 2.0 * inset;
    let mut frame = Frame::new(width, height);
    frame.baseline = body.ascent() + inset;
    frame.push_frame(inset, inset, body);
    let span = boxed.span;
    frame.push_rule(0.0, 0.0, width, rule, span);
    frame.push_rule(0.0, height - rule, width, rule, span);
    frame.push_rule(0.0, rule, rule, height - 2.0 * rule, span);
    frame.push_rule(width - rule, rule, rule, height - 2.0 * rule, span);
    out.push(FrameFragment::new(frame, size, MathClass::Normal, style.size).into());
}

/// Lays out a body struck through: a stroke across the diagonal of its
/// box, or both diagonals, reaching a little beyond it.
pub(crate) fn layout_cancel(
    ctx: &mut Ctx,
    cancel: &Cancel,
    style: Style,
    class: MathClass,
    out: &mut Vec<MathFragment>,
) {
    let body = ctx.layout_row(&cancel.body, style, class);
    let size = body.font_size().unwrap_or_else(|| ctx.font_size(style));
    let thickness = ctx.font.constant(Constant::FractionRuleThickness) * size;
    let italics = body.italics_correction();
    let text_like = body.is_text_like();
    let body = body.into_frame();
    let (width, height) = (body.width, body.height);
    let mut frame = Frame::new(width, height);
    frame.baseline = body.baseline;
    frame.push_frame(0.0, 0.0, body);
    let length = (width * width + height * height).sqrt();
    if length > 0.0 {
        // The overhang along the diagonal, split into its two directions.
        let over = CANCEL_OVERHANG * size;
        let (ox, oy) = (over * width / length, over * height / length);
        let up = ((-ox, height + oy), (width + 2.0 * ox, -height - 2.0 * oy));
        let down = ((-ox, -oy), (width + 2.0 * ox, height + 2.0 * oy));
        let strokes: &[_] = match cancel.stroke {
            CancelStroke::Up => &[up],
            CancelStroke::Down => &[down],
            CancelStroke::Cross => &[up, down],
        };
        for &(from, by) in strokes {
            frame.push_line(from, by, thickness, cancel.span);
        }
    }
    let mut fragment = FrameFragment::new(frame, size, class, style.size);
    fragment.italics = italics;
    fragment.text_like = text_like;
    out.push(fragment.into());
}

/// Lays out a body that is measured and not drawn: an empty box as wide as
/// the body, as tall and as deep, or both.
pub(crate) fn layout_phantom(
    ctx: &mut Ctx,
    phantom: &Phantom,
    style: Style,
    out: &mut Vec<MathFragment>,
) {
    let body = ctx.layout_row(&phantom.body, style, MathClass::Normal);
    let size = ctx.font_size(style);
    let width = if phantom.width { body.width() } else { 0.0 };
    let (ascent, descent) = if phantom.height {
        (body.ascent(), body.descent())
    } else {
        (0.0, 0.0)
    };
    let mut frame = Frame::new(width, ascent + descent);
    frame.baseline = ascent;
    out.push(FrameFragment::new(frame, size, MathClass::Normal, style.size).into());
}
