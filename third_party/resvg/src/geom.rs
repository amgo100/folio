// Copyright 2023 the Resvg Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

/// Fits the current rect into the specified bounds.
pub fn fit_to_rect(
    r: tiny_skia::IntRect,
    bounds: tiny_skia::IntRect,
) -> Option<tiny_skia::IntRect> {
    let mut left = r.left();
    if left < bounds.left() {
        left = bounds.left();
    }

    let mut top = r.top();
    if top < bounds.top() {
        top = bounds.top();
    }

    let mut right = r.right();
    if right > bounds.right() {
        right = bounds.right();
    }

    let mut bottom = r.bottom();
    if bottom > bounds.bottom() {
        bottom = bounds.bottom();
    }

    tiny_skia::IntRect::from_ltrb(left, top, right, bottom)
}

/// How far from the origin `int_rect` and `pixels` reach.
const FAR: f32 = (1 << 28) as f32;

/// Folio: an offset in whole pixels, cut to a range in which a pixmap drawn
/// there has its edges within the range of an integer; `draw_pixmap` panics
/// otherwise (#377).
pub fn pixels(offset: f32) -> i32 {
    offset.clamp(-FAR, FAR) as i32
}

/// Folio: a rectangle rounded out as `to_int_rect` does, which panics where
/// an edge passes the range of an integer; one so far away is cut to a
/// range in which rectangles can still be moved by each other (#377).
pub fn int_rect(r: tiny_skia::NonZeroRect) -> Option<tiny_skia::IntRect> {
    let near = |v: f32| v.abs() <= FAR;
    if near(r.left()) && near(r.top()) && near(r.right()) && near(r.bottom()) {
        return Some(r.to_int_rect());
    }
    let cut = |v: f32| v.clamp(-FAR, FAR);
    let (left, top) = (cut(r.left()).floor() as i32, cut(r.top()).floor() as i32);
    let (right, bottom) = (cut(r.right()).ceil() as i32, cut(r.bottom()).ceil() as i32);
    tiny_skia::IntRect::from_ltrb(left, top, right.max(left + 1), bottom.max(top + 1))
}
