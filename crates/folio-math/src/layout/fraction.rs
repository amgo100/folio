// Derived from typst-layout v0.15.1, crates/typst-layout/src/math/fraction.rs.
// Copyright The Typst Project Developers. Licensed under Apache-2.0
// (third_party/typst/LICENSE). Modified for Folio.

//! Fractions: a numerator over a denominator, with a rule between them;
//! and binomial coefficients, two rows stacked without one.

use unicode_math_class::MathClass;

use super::fenced::push_delimiter;
use super::font::Constant;
use super::fragment::{Frame, FrameFragment, MathFragment};
use super::{Ctx, MathSize, Style};
use crate::{Binom, Frac};

/// The space on each side of a fraction's rule, in ems.
const FRAC_PADDING: f64 = 0.1;

/// Lays out a fraction (TeXbook, appendix G, rule 15).
pub(crate) fn layout_frac(ctx: &mut Ctx, frac: &Frac, style: Style, out: &mut Vec<MathFragment>) {
    let num = ctx
        .layout_row(&frac.num, style.num(), MathClass::Normal)
        .into_frame();
    let den = ctx
        .layout_row(&frac.den, style.den(), MathClass::Normal)
        .into_frame();

    let display = style.size == MathSize::Display;
    let c = |constant| ctx.constant(constant, style);
    let axis = c(Constant::AxisHeight);
    let thickness = c(Constant::FractionRuleThickness);
    let shift_up = c(if display {
        Constant::FractionNumeratorDisplayStyleShiftUp
    } else {
        Constant::FractionNumeratorShiftUp
    });
    let shift_down = c(if display {
        Constant::FractionDenominatorDisplayStyleShiftDown
    } else {
        Constant::FractionDenominatorShiftDown
    });
    let num_min = c(if display {
        Constant::FractionNumDisplayStyleGapMin
    } else {
        Constant::FractionNumeratorGapMin
    });
    let den_min = c(if display {
        Constant::FractionDenomDisplayStyleGapMin
    } else {
        Constant::FractionDenominatorGapMin
    });
    let size = ctx.font_size(style);

    let num_gap = (shift_up - (axis + thickness / 2.0) - num.descent()).max(num_min);
    let den_gap = (shift_down + (axis - thickness / 2.0) - den.ascent()).max(den_min);

    let line_width = num.width.max(den.width);
    let width = line_width + 2.0 * FRAC_PADDING * size;
    let height = num.height + num_gap + thickness + den_gap + den.height;
    let line_y = num.height + num_gap;
    let num_x = (width - num.width) / 2.0;
    let den_x = (width - den.width) / 2.0;

    let mut frame = Frame::new(width, height);
    frame.baseline = line_y + thickness / 2.0 + axis;
    let den_height = den.height;
    frame.push_frame(num_x, 0.0, num);
    frame.push_frame(den_x, height - den_height, den);
    frame.push_rule(
        (width - line_width) / 2.0,
        line_y,
        line_width,
        thickness,
        frac.span,
    );
    out.push(FrameFragment::new(frame, size, MathClass::Normal, style.size).into());
}

/// Lays out a binomial coefficient: its rows stacked without a rule, at
/// the gaps of a stack (TeXbook, appendix G, rule 15 for a fraction whose
/// rule is zero thick), between parentheses that grow with them.
pub(crate) fn layout_binom(
    ctx: &mut Ctx,
    binom: &Binom,
    style: Style,
    out: &mut Vec<MathFragment>,
) {
    let upper = ctx
        .layout_row(&binom.upper, style.num(), MathClass::Normal)
        .into_frame();
    let lower = ctx
        .layout_row(&binom.lower, style.den(), MathClass::Normal)
        .into_frame();

    let display = style.size == MathSize::Display;
    let c = |constant| ctx.constant(constant, style);
    let mut shift_up = c(if display {
        Constant::StackTopDisplayStyleShiftUp
    } else {
        Constant::StackTopShiftUp
    });
    let mut shift_down = c(if display {
        Constant::StackBottomDisplayStyleShiftDown
    } else {
        Constant::StackBottomShiftDown
    });
    let gap_min = c(if display {
        Constant::StackDisplayStyleGapMin
    } else {
        Constant::StackGapMin
    });
    let axis = c(Constant::AxisHeight);
    let size = ctx.font_size(style);

    // Both rows move apart by half of what the gap between them lacks.
    let gap = (shift_up - upper.descent()) - (lower.ascent() - shift_down);
    if gap < gap_min {
        let half = (gap_min - gap) / 2.0;
        shift_up += half;
        shift_down += half;
    }
    let width = upper.width.max(lower.width);
    let ascent = shift_up + upper.ascent();
    let descent = shift_down + lower.descent();
    let mut frame = Frame::new(width, ascent + descent);
    frame.baseline = ascent;
    let lower_y = ascent + shift_down - lower.ascent();
    frame.push_frame((width - upper.width) / 2.0, 0.0, upper);
    frame.push_frame((width - lower.width) / 2.0, lower_y, lower);

    let target = 2.0 * (ascent - axis).max(descent + axis);
    let mut parts = Vec::with_capacity(3);
    push_delimiter(
        ctx,
        Some('('),
        MathClass::Opening,
        target,
        style,
        binom.span,
        &mut parts,
    );
    parts.push(FrameFragment::new(frame, size, MathClass::Normal, style.size).into());
    push_delimiter(
        ctx,
        Some(')'),
        MathClass::Closing,
        target,
        style,
        binom.span,
        &mut parts,
    );
    out.extend(parts);
}
