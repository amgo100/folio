//! Motion paths (SPEC §10.3, #128): a shape that a continuous animation
//! moves by a translation, as PowerPoint plays it.
//!
//! PowerPoint moves a shape along a path at a uniform speed in path
//! units, which are fractions of the slide's width and height, and each
//! path is relative to the shape's original position, not to where an
//! earlier path left it (the Office fixtures, `tests/office`, §16.2). So a
//! single path reproduces a trajectory but not its timing. The writer
//! splits the motion into segments of equal time, chained "after
//! previous", each a cubic Bézier from where the shape is at its start to
//! where it is at its end, with the tangents of the motion there, written
//! relative to the original position ([`fit`]). PowerPoint's playback is
//! predictable, so [`fit`] takes the fewest segments that keep the shape
//! within a tolerance of its true position all along.

use crate::xml::XmlWriter;

/// The most segments a motion is split into.
pub const MAX_SEGMENTS: usize = 120;

/// How far, in points, PowerPoint's playback may stray from the true
/// position (SPEC §10.3).
pub const TOLERANCE: f64 = 1.0;

/// How many times per segment [`fit`] checks the playback against the
/// true position.
const CHECKS: usize = 16;

/// How many pieces of a Bézier its arc length is measured over.
const PIECES: usize = 64;

/// A shape's motion on a slide, as PowerPoint plays it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Motion {
    /// The shape that moves.
    pub target: super::effects::Target,
    /// What starts it.
    pub begin: Begin,
    /// Its segments, in order, played one after another.
    pub segments: Vec<Segment>,
}

/// What starts a motion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Begin {
    /// The click of the slide's build sequence of this number, from 1, or
    /// 0 for the start of the slide, with nothing to click.
    Click(u32),
}

/// A segment of a motion: a cubic Bézier relative to the shape's original
/// position, in millionths of the slide's width and height (`y` down),
/// played in `duration` milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Segment {
    /// Its start, its two control points and its end.
    pub points: [[i64; 2]; 4],
    /// How long it plays, in milliseconds, at least 1.
    pub duration: u32,
}

impl Segment {
    /// The path PowerPoint's `p:animMotion` takes: `M x y C x y x y x y E`.
    pub fn path(&self) -> String {
        let n = |v: i64| {
            let sign = if v < 0 { "-" } else { "" };
            let v = v.unsigned_abs();
            format!("{sign}{}.{:06}", v / 1_000_000, v % 1_000_000)
        };
        let [p0, c1, c2, p3] = self.points;
        format!(
            "M {} {} C {} {} {} {} {} {} E",
            n(p0[0]),
            n(p0[1]),
            n(c1[0]),
            n(c1[1]),
            n(c2[0]),
            n(c2[1]),
            n(p3[0]),
            n(p3[1])
        )
    }
}

/// The segments PowerPoint plays a motion as: `position(u)` is where the
/// shape is, in points from its original position (`y` down), when a
/// fraction `u` of the motion's time has passed; `slide` is the slide's
/// width and height in points, and `duration` the motion's in
/// milliseconds. The fewest segments of equal time whose playback stays
/// within [`TOLERANCE`] of `position`, or the closest of at most
/// [`MAX_SEGMENTS`] where none does; no more segments than milliseconds,
/// so that each takes one at least and together they take `duration`.
pub fn fit(position: &dyn Fn(f64) -> [f64; 2], slide: [f64; 2], duration: u32) -> Vec<Segment> {
    let mut best: Option<(f64, Vec<Curve>)> = None;
    let most = MAX_SEGMENTS.min(duration.max(1) as usize);
    for n in 1..=most {
        let curves = curves(position, n);
        let off = deviation(position, &curves, slide);
        if off <= TOLERANCE {
            best = Some((off, curves));
            break;
        }
        if best.as_ref().is_none_or(|(b, _)| off < *b) {
            best = Some((off, curves));
        }
    }
    let curves = best.map(|(_, c)| c).unwrap_or_default();
    let n = curves.len().max(1) as u64;
    let duration = u64::from(duration.max(1));
    curves
        .iter()
        .enumerate()
        .map(|(k, curve)| {
            // Rounded at the boundaries, so that the segments add up to the
            // motion's duration.
            let at = |k: u64| (duration * k + n / 2) / n;
            let k = k as u64;
            Segment {
                points: curve.map(|p| {
                    [
                        units(p[0] / slide[0].max(f64::MIN_POSITIVE)),
                        units(p[1] / slide[1].max(f64::MIN_POSITIVE)),
                    ]
                }),
                duration: u32::try_from(at(k + 1) - at(k)).unwrap_or(u32::MAX),
            }
        })
        .collect()
}

/// A fraction of the slide in millionths.
fn units(fraction: f64) -> i64 {
    let v = (fraction * 1_000_000.0).round();
    if v.is_finite() {
        v.clamp(-1.0e12, 1.0e12) as i64
    } else {
        0
    }
}

/// A cubic Bézier in points.
type Curve = [[f64; 2]; 4];

/// The motion as `n` Béziers of equal time: each from the position at its
/// start to the position at its end, its control points a third of the way
/// along the tangents there, so that a motion of constant acceleration,
/// such as a projectile's, is exact.
fn curves(position: &dyn Fn(f64) -> [f64; 2], n: usize) -> Vec<Curve> {
    let dt = 1.0 / n as f64;
    (0..n)
        .map(|k| {
            let (u0, u1) = (k as f64 * dt, (k + 1) as f64 * dt);
            let (p0, p3) = (position(u0), position(u1));
            let (v0, v1) = (velocity(position, u0), velocity(position, u1));
            [
                p0,
                [p0[0] + v0[0] * dt / 3.0, p0[1] + v0[1] * dt / 3.0],
                [p3[0] - v1[0] * dt / 3.0, p3[1] - v1[1] * dt / 3.0],
                p3,
            ]
        })
        .collect()
}

/// The velocity at `u`, per unit of `u`: a central difference, or a
/// one-sided one of the same order at the ends, both exact for a motion of
/// constant acceleration.
fn velocity(position: &dyn Fn(f64) -> [f64; 2], u: f64) -> [f64; 2] {
    const H: f64 = 1.0 / 4096.0;
    let p = |u: f64| position(u.clamp(0.0, 1.0));
    let (weights, at): ([f64; 3], [f64; 3]) = if u - H < 0.0 {
        ([-3.0, 4.0, -1.0], [u, u + H, u + 2.0 * H])
    } else if u + H > 1.0 {
        ([3.0, -4.0, 1.0], [u, u - H, u - 2.0 * H])
    } else {
        ([1.0, -1.0, 0.0], [u + H, u - H, u])
    };
    let mut v = [0.0, 0.0];
    for (w, u) in weights.iter().zip(at) {
        if *w != 0.0 {
            let q = p(u);
            v[0] += w * q[0];
            v[1] += w * q[1];
        }
    }
    [v[0] / (2.0 * H), v[1] / (2.0 * H)]
}

/// How far, in points, PowerPoint's playback of `curves` strays from
/// `position` at most: each played at a uniform speed in path units
/// (fractions of the slide's width and height) over an equal share of
/// the time.
fn deviation(position: &dyn Fn(f64) -> [f64; 2], curves: &[Curve], slide: [f64; 2]) -> f64 {
    let n = curves.len() as f64;
    let mut worst: f64 = 0.0;
    for (k, curve) in curves.iter().enumerate() {
        let played = Played::new(curve, slide);
        for j in 0..=CHECKS {
            let s = j as f64 / CHECKS as f64;
            let at = played.at(s);
            let truth = position((k as f64 + s) / n);
            let (dx, dy) = (at[0] - truth[0], at[1] - truth[1]);
            let d = (dx * dx + dy * dy).sqrt();
            worst = worst.max(d);
        }
    }
    worst
}

/// A Bézier as PowerPoint plays it: at a uniform speed in path units.
struct Played {
    curve: Curve,
    /// The arc length in path units at each of [`PIECES`] + 1 even steps of
    /// the curve's parameter.
    lengths: Vec<f64>,
}

impl Played {
    fn new(curve: &Curve, slide: [f64; 2]) -> Self {
        let mut lengths = Vec::with_capacity(PIECES + 1);
        lengths.push(0.0);
        let mut last = bezier(curve, 0.0);
        for i in 1..=PIECES {
            let p = bezier(curve, i as f64 / PIECES as f64);
            let (dx, dy) = ((p[0] - last[0]) / slide[0], (p[1] - last[1]) / slide[1]);
            let prev = lengths[i - 1];
            lengths.push(prev + (dx * dx + dy * dy).sqrt());
            last = p;
        }
        Self {
            curve: *curve,
            lengths,
        }
    }

    /// Where the shape is when a fraction `s` of the segment's time has
    /// passed.
    fn at(&self, s: f64) -> [f64; 2] {
        let total = self.lengths[PIECES];
        if total.is_nan() || total <= 0.0 {
            return self.curve[0];
        }
        let wanted = s.clamp(0.0, 1.0) * total;
        let i = self
            .lengths
            .partition_point(|&l| l < wanted)
            .clamp(1, PIECES);
        let (a, b) = (self.lengths[i - 1], self.lengths[i]);
        let f = if b > a { (wanted - a) / (b - a) } else { 0.0 };
        bezier(&self.curve, (i as f64 - 1.0 + f) / PIECES as f64)
    }
}

fn bezier(c: &Curve, t: f64) -> [f64; 2] {
    let m = 1.0 - t;
    let (a, b, cc, d) = (m * m * m, 3.0 * m * m * t, 3.0 * m * t * t, t * t * t);
    [
        a * c[0][0] + b * c[1][0] + cc * c[2][0] + d * c[3][0],
        a * c[0][1] + b * c[1][1] + cc * c[2][1] + d * c[3][1],
    ]
}

/// The position at a fraction `u` of the time between samples taken at
/// even steps of it, from the first at 0 to the last at 1: a cubic
/// through the samples around it, with the tangents of their neighbours
/// (Catmull–Rom), so that smooth motion between samples stays smooth.
pub fn interpolate(samples: &[[f64; 2]], u: f64) -> [f64; 2] {
    match samples {
        [] => return [0.0, 0.0],
        [only] => return *only,
        _ => {}
    }
    let last = samples.len() - 1;
    let x = u.clamp(0.0, 1.0) * last as f64;
    let i = (x.floor() as usize).min(last - 1);
    let f = x - i as f64;
    let at = |k: isize| samples[k.clamp(0, last as isize) as usize];
    let (p0, p1, p2, p3) = (
        at(i as isize - 1),
        at(i as isize),
        at(i as isize + 1),
        at(i as isize + 2),
    );
    // Tangents by the neighbours, one-sided at the ends.
    let tangent =
        |a: [f64; 2], b: [f64; 2], span: f64| [(b[0] - a[0]) / span, (b[1] - a[1]) / span];
    let m1 = if i == 0 {
        tangent(p1, p2, 1.0)
    } else {
        tangent(p0, p2, 2.0)
    };
    let m2 = if i + 1 == last {
        tangent(p1, p2, 1.0)
    } else {
        tangent(p1, p3, 2.0)
    };
    let (f2, f3) = (f * f, f * f * f);
    let h00 = 2.0 * f3 - 3.0 * f2 + 1.0;
    let h10 = f3 - 2.0 * f2 + f;
    let h01 = -2.0 * f3 + 3.0 * f2;
    let h11 = f3 - f2;
    [
        h00 * p1[0] + h10 * m1[0] + h01 * p2[0] + h11 * m2[0],
        h00 * p1[1] + h10 * m1[1] + h01 * p2[1] + h11 * m2[1],
    ]
}

/// Writes a motion's segments as stages of the click group being written,
/// each starting where the one before ends: `first` is the node type of
/// the first segment's effect, the rest playing "after previous". `next`
/// gives each time node its id, and `group` each segment's build group on
/// the shape `spid`, one each, as PowerPoint keeps one effect per build
/// group of a whole shape.
pub(crate) fn write_stages(
    w: &mut XmlWriter,
    motion: &Motion,
    spid: u32,
    first: &str,
    next: &mut dyn FnMut() -> String,
    group: &mut dyn FnMut() -> usize,
) {
    let spid = spid.to_string();
    let mut offset: u64 = 0;
    for (k, segment) in motion.segments.iter().enumerate() {
        w.start("p:par", &[]);
        let stage = next();
        w.start("p:cTn", &[("id", &stage), ("fill", "hold")]);
        w.start("p:stCondLst", &[]);
        w.empty("p:cond", &[("delay", &offset.to_string())]);
        w.end("p:stCondLst");
        w.start("p:childTnLst", &[]);
        w.start("p:par", &[]);
        let id = next();
        let grp = group().to_string();
        let node = if k == 0 { first } else { "afterEffect" };
        w.start(
            "p:cTn",
            &[
                ("id", &id),
                ("presetID", "0"),
                ("presetClass", "path"),
                ("presetSubtype", "0"),
                ("fill", "hold"),
                ("grpId", &grp),
                ("nodeType", node),
            ],
        );
        w.start("p:stCondLst", &[]);
        w.empty("p:cond", &[("delay", "0")]);
        w.end("p:stCondLst");
        w.start("p:childTnLst", &[]);
        let path = segment.path();
        w.start(
            "p:animMotion",
            &[
                ("origin", "layout"),
                ("path", &path),
                ("pathEditMode", "relative"),
                ("ptsTypes", ""),
            ],
        );
        w.start("p:cBhvr", &[]);
        let behaviour = next();
        let duration = segment.duration.max(1).to_string();
        w.empty(
            "p:cTn",
            &[("id", &behaviour), ("dur", &duration), ("fill", "hold")],
        );
        w.start("p:tgtEl", &[]);
        w.empty("p:spTgt", &[("spid", &spid)]);
        w.end("p:tgtEl");
        w.start("p:attrNameLst", &[]);
        w.text_element("p:attrName", &[], "ppt_x");
        w.text_element("p:attrName", &[], "ppt_y");
        w.end("p:attrNameLst");
        w.end("p:cBhvr");
        w.end("p:animMotion");
        w.end("p:childTnLst");
        w.end("p:cTn");
        w.end("p:par");
        w.end("p:childTnLst");
        w.end("p:cTn");
        w.end("p:par");
        offset += u64::from(segment.duration.max(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The projectile of the Office fixture `motion-chain.pptx` (§16.2):
    /// 12 m/s at 50°, its flight played over 4s on a 960 × 540pt slide,
    /// 0.045 slide widths per metre.
    fn projectile(u: f64) -> [f64; 2] {
        // sin 50° and cos 50°.
        let (speed, g) = (12.0, 9.81);
        let (sin, cos) = (0.766_044_443_118_978, 0.642_787_609_686_539);
        let flight = 2.0 * speed * sin / g;
        let t = u * flight;
        let (x, y) = (speed * cos * t, speed * sin * t - g * t * t / 2.0);
        let scale = 0.045 * 960.0;
        [x * scale, -y * scale]
    }

    const SLIDE: [f64; 2] = [960.0, 540.0];

    #[test]
    fn a_projectile_takes_fifteen_segments() {
        // The fixture measured 3.2pt for 8 segments and 0.8pt for 16.
        let curves8 = curves(&projectile, 8);
        let d8 = deviation(&projectile, &curves8, SLIDE);
        assert!((d8 - 3.2).abs() < 0.3, "{d8}");
        let curves16 = curves(&projectile, 16);
        let d16 = deviation(&projectile, &curves16, SLIDE);
        assert!((d16 - 0.8).abs() < 0.1, "{d16}");
        let one = deviation(&projectile, &curves(&projectile, 1), SLIDE);
        assert!((one - 43.9).abs() < 1.0, "{one}");
        // Fewer than 16 already keep within a point: 15.
        let fourteen = deviation(&projectile, &curves(&projectile, 14), SLIDE);
        assert!(fourteen > TOLERANCE, "{fourteen}");
        let segments = fit(&projectile, SLIDE, 4000);
        assert_eq!(segments.len(), 15);
        // Their durations add up to the motion's.
        let total: u32 = segments.iter().map(|s| s.duration).sum();
        assert_eq!(total, 4000);
        // Chained: each starts where the one before ends, from the
        // original position.
        assert_eq!(segments[0].points[0], [0, 0]);
        for pair in segments.windows(2) {
            assert_eq!(pair[0].points[3], pair[1].points[0]);
        }
    }

    #[test]
    fn a_line_at_constant_speed_is_one_segment() {
        let line = |u: f64| [300.0 * u, -120.0 * u];
        let segments = fit(&line, SLIDE, 1500);
        assert_eq!(segments.len(), 1);
        assert_eq!(segments[0].duration, 1500);
        assert_eq!(segments[0].points[3], [312_500, -222_222]);
        assert_eq!(
            segments[0].path(),
            "M 0.000000 0.000000 C 0.104167 -0.074074 0.208333 -0.148148 0.312500 -0.222222 E"
        );
    }

    #[test]
    fn a_shape_that_speeds_up_on_a_line_splits() {
        // Uniform speed per segment cannot follow acceleration in one.
        let falling = |u: f64| [0.0, 400.0 * u * u];
        let segments = fit(&falling, SLIDE, 2000);
        assert!(segments.len() > 1);
        let worst = deviation(
            &falling,
            &segments
                .iter()
                .map(|s| {
                    s.points
                        .map(|p| [p[0] as f64 / 1e6 * SLIDE[0], p[1] as f64 / 1e6 * SLIDE[1]])
                })
                .collect::<Vec<_>>(),
            SLIDE,
        );
        assert!(worst <= TOLERANCE + 0.01, "{worst}");
    }

    #[test]
    fn a_short_motion_takes_no_longer_than_it_lasts() {
        let falling = |u: f64| [0.0, 400.0 * u * u];
        let segments = fit(&falling, SLIDE, 5);
        assert!(segments.len() <= 5);
        assert!(segments.iter().all(|s| s.duration >= 1));
        assert_eq!(segments.iter().map(|s| s.duration).sum::<u32>(), 5);
    }

    #[test]
    fn interpolation_passes_through_the_samples() {
        let samples: Vec<[f64; 2]> = (0..=10)
            .map(|k| {
                let u = k as f64 / 10.0;
                [u * 100.0, u * u * 50.0]
            })
            .collect();
        for (k, s) in samples.iter().enumerate() {
            assert_eq!(interpolate(&samples, k as f64 / 10.0), *s);
        }
        // Between them, close to the parabola they sample.
        let mid = interpolate(&samples, 0.55);
        assert!((mid[0] - 55.0).abs() < 1e-9, "{mid:?}");
        assert!((mid[1] - 0.55 * 0.55 * 50.0).abs() < 0.01, "{mid:?}");
        assert_eq!(interpolate(&[], 0.5), [0.0, 0.0]);
        assert_eq!(interpolate(&[[1.0, 2.0]], 0.5), [1.0, 2.0]);
    }

    #[test]
    fn stages_chain_after_the_first() {
        let motion = Motion {
            target: super::super::effects::Target::Shape(0),
            begin: Begin::Click(0),
            segments: vec![
                Segment {
                    points: [[0, 0], [1, 1], [2, 2], [3, 3]],
                    duration: 500,
                },
                Segment {
                    points: [[3, 3], [4, 4], [5, 5], [6, 6]],
                    duration: 500,
                },
            ],
        };
        let mut w = XmlWriter::new();
        let mut id = 10;
        let mut next = || {
            id += 1;
            id.to_string()
        };
        let mut grp = 0;
        let mut group = || {
            grp += 1;
            grp - 1
        };
        write_stages(&mut w, &motion, 7, "afterEffect", &mut next, &mut group);
        let xml = String::from_utf8(w.finish()).unwrap_or_default();
        assert_eq!(xml.matches("presetClass=\"path\"").count(), 2);
        assert_eq!(xml.matches("nodeType=\"afterEffect\"").count(), 2);
        assert!(xml.contains("<p:cond delay=\"500\"/>"));
        assert!(xml.contains("grpId=\"1\""));
        assert!(xml.contains(
            "path=\"M 0.000003 0.000003 C 0.000004 0.000004 0.000005 0.000005 0.000006 0.000006 E\""
        ));
        assert!(xml.contains("<p:spTgt spid=\"7\"/>"));
    }
}
