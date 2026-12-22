// Copyright 2020 the Resvg Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use std::collections::VecDeque;

use super::ImageRefMut;
use rgb::RGBA8;
use usvg::filter::MorphologyOperator;

/// Applies a morphology filter.
///
/// `src` pixels should have a **premultiplied alpha**.
///
/// # Allocations
///
/// This method will allocate a line of the `src` image and four queues.
pub fn apply(operator: MorphologyOperator, rx: f32, ry: f32, src: ImageRefMut) {
    // No point in making matrix larger than image.
    // Folio: saturating, as a radius can be any number (#377).
    let columns = std::cmp::min((rx.ceil() as u32).saturating_mul(2), src.width);
    let rows = std::cmp::min((ry.ceil() as u32).saturating_mul(2), src.height);
    let target_x = (columns as f32 / 2.0).floor() as u32;
    let target_y = (rows as f32 / 2.0).floor() as u32;

    // Folio: the least or greatest value of a rectangle is that of its rows'
    // least or greatest, so the rows are reduced first and then the columns,
    // each in time that does not depend on the radius (Folio's SPEC §14.3,
    // #377). The result is the one of visiting the whole rectangle.
    let (width, height) = (src.width as usize, src.height as usize);
    let mut line = vec![RGBA8::default(); width.max(height)];
    let mut queues: [VecDeque<(usize, u8)>; 4] = Default::default();
    for row in src.data.chunks_exact_mut(width) {
        line[..width].copy_from_slice(row);
        let window = (target_x as usize, columns as usize);
        reduce(operator, &line[..width], window, &mut queues, |x, p| {
            row[x] = p;
        });
    }
    for x in 0..width {
        for y in 0..height {
            line[y] = src.data[y * width + x];
        }
        let window = (target_y as usize, rows as usize);
        reduce(operator, &line[..height], window, &mut queues, |y, p| {
            src.data[y * width + x] = p;
        });
    }
}

// Folio: gives, for each place `i` of a line, the least (`Erode`) or
// greatest (`Dilate`) value of each channel among the `len` places from
// `i - before` that are on the line, with a queue per channel of the places
// that can still be one.
fn reduce(
    operator: MorphologyOperator,
    line: &[RGBA8],
    (before, len): (usize, usize),
    queues: &mut [VecDeque<(usize, u8)>; 4],
    mut put: impl FnMut(usize, RGBA8),
) {
    let erode = operator == MorphologyOperator::Erode;
    queues.iter_mut().for_each(VecDeque::clear);
    let mut next = 0;
    for i in 0..line.len() {
        // The window's end, past its last place.
        let end = (i + len).saturating_sub(before).min(line.len());
        while next < end {
            let p = line[next];
            for (queue, value) in queues.iter_mut().zip([p.r, p.g, p.b, p.a]) {
                while queue
                    .back()
                    .is_some_and(|&(_, v)| if erode { v >= value } else { v <= value })
                {
                    queue.pop_back();
                }
                queue.push_back((next, value));
            }
            next += 1;
        }
        let start = i.saturating_sub(before);
        let mut of = |channel: usize| {
            let queue = &mut queues[channel];
            while queue.front().is_some_and(|&(at, _)| at < start) {
                queue.pop_front();
            }
            // An empty window keeps the value the search starts from.
            queue
                .front()
                .map_or(if erode { 255 } else { 0 }, |&(_, v)| v)
        };
        let p = RGBA8::new(of(0), of(1), of(2), of(3));
        put(i, p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rectangle visited whole, as resvg did.
    fn whole(operator: MorphologyOperator, rx: f32, ry: f32, data: &[RGBA8], w: i32) -> Vec<RGBA8> {
        let h = data.len() as i32 / w;
        let columns = (rx.ceil() as i32 * 2).min(w);
        let rows = (ry.ceil() as i32 * 2).min(h);
        let erode = operator == MorphologyOperator::Erode;
        let pick = |a: u8, b: u8| if erode { a.min(b) } else { a.max(b) };
        let mut out = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let start = if erode { 255 } else { 0 };
                let mut best = RGBA8::new(start, start, start, start);
                for ty in y - rows / 2..y - rows / 2 + rows {
                    for tx in x - columns / 2..x - columns / 2 + columns {
                        if (0..w).contains(&tx) && (0..h).contains(&ty) {
                            let p = data[(ty * w + tx) as usize];
                            best.r = pick(best.r, p.r);
                            best.g = pick(best.g, p.g);
                            best.b = pick(best.b, p.b);
                            best.a = pick(best.a, p.a);
                        }
                    }
                }
                out.push(best);
            }
        }
        out
    }

    #[test]
    fn rows_then_columns_give_the_whole_rectangle() {
        let mut seed = 7u32;
        let mut byte = || {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) as u8
        };
        for (w, h) in [(1, 1), (1, 9), (7, 1), (13, 11)] {
            let data: Vec<_> = (0..w * h)
                .map(|_| RGBA8::new(byte(), byte(), byte(), byte()))
                .collect();
            for operator in [MorphologyOperator::Erode, MorphologyOperator::Dilate] {
                for (rx, ry) in [(0.3, 0.3), (1.0, 2.5), (4.0, 1.0), (50.0, 3.0), (9.0, 90.0)] {
                    let mut out = data.clone();
                    apply(operator, rx, ry, ImageRefMut::new(w, h, &mut out));
                    assert_eq!(
                        out,
                        whole(operator, rx, ry, &data, w as i32),
                        "{w} × {h}, {rx}, {ry}"
                    );
                }
            }
        }
    }
}
