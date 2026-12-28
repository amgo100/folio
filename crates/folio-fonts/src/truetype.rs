//! CFF outlines as TrueType ones, for embedding in Office files, which
//! ignore faces with CFF outlines (SPEC §2.5, D-1077-1).
//!
//! Every glyph is converted, in font units: its cubic curves become
//! quadratic splines within [`TOLERANCE`], found as fonttools' cu2qu finds
//! them (`kurbo::CubicBez::approx_spline`), its points are rounded to whole
//! units and its contours reversed, since TrueType fills to the right of
//! them. PostScript hints are dropped. The glyphs keep their numbers, so
//! every other table of the face stays as it is, but those that describe
//! the outlines.
//!
//! The arithmetic is `f64`'s own (no function of the platform's maths
//! library), so the same face gives the same tables everywhere (SPEC §2.4).

use kurbo::{CubicBez, Point, QuadBez};
use skrifa::instance::{LocationRef, Size};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::raw::TableProvider;
use skrifa::{FontRef, GlyphId, MetadataProvider, Tag};

/// How far a converted curve may be from its own, in thousandths of an em,
/// before its points are rounded to font units.
const TOLERANCE: f64 = 0.5;

/// The most points a face's outlines may draw together, those that come to
/// nothing included: a crafted font could give each of its glyphs as many
/// as a glyph can hold (SPEC §14.3). Large CJK faces have some 4 million.
const MAX_POINTS: usize = 1 << 24;

/// The tables of a face that describe its outlines, as TrueType keeps
/// them. They replace the face's own of the same tags; its `CFF `, `CFF2`
/// and `VORG` tables go.
pub(crate) type Tables = Vec<([u8; 4], Vec<u8>)>;

/// The tables that only a face with CFF outlines has.
pub(crate) const CFF_TABLES: [[u8; 4]; 3] = [*b"CFF ", *b"CFF2", *b"VORG"];

/// The program run at each size: drop-out control at all sizes, which
/// Windows leaves off without it, so that thin strokes of faces without
/// hints stay whole (`PUSHW 511, SCANCTRL, PUSHB 4, SCANTYPE`).
const PREP: [u8; 7] = [0xB8, 0x01, 0xFF, 0x85, 0xB0, 0x04, 0x8D];

/// Smooth in both directions at every size, as a face without hints needs.
const GASP: [u8; 8] = [0, 1, 0, 1, 0xFF, 0xFF, 0, 0x0F];

/// The outline tables of a face with CFF outlines, converted to TrueType,
/// at the default instance of a variable face; or why it has none.
pub(crate) fn outline_tables(face: &FontRef<'_>) -> Result<Tables, String> {
    let count = face
        .maxp()
        .map_err(|_| "it has no maxp table")?
        .num_glyphs();
    let own = |tag: &[u8; 4], least: usize| {
        face.table_data(Tag::new(tag))
            .map(|data| data.as_bytes().to_vec())
            .filter(|data| data.len() >= least)
            .ok_or_else(|| format!("it has no {} table", String::from_utf8_lossy(tag)))
    };
    let mut head = own(b"head", 54)?;
    let mut hhea = own(b"hhea", 36)?;
    let hmtx = face.hmtx().map_err(|_| "it has no hmtx table")?;
    let units = f64::from(u16::from_be_bytes([head[18], head[19]]).max(1));
    let outlines = face.outline_glyphs();

    let mut glyf: Vec<u8> = Vec::new();
    let mut loca: Vec<u8> = Vec::new();
    let mut bearings = Vec::with_capacity(usize::from(count));
    let mut whole = Extent::default();
    let mut drawn = 0;
    let (mut max_points, mut max_contours) = (0u16, 0u16);
    let mut offset = |glyf: &Vec<u8>| {
        // At most MAX_POINTS points of 5 bytes, and the glyphs' headers.
        loca.extend_from_slice(&u32::try_from(glyf.len()).unwrap_or(u32::MAX).to_be_bytes());
    };
    for id in 0..count {
        offset(&glyf);
        let mut pen = Pen::new(TOLERANCE * units / 1000.0);
        // A face whose outlines cannot be read has none of its glyphs here:
        // embedded, its text would be invisible.
        let outline = outlines
            .get(GlyphId::from(id))
            .ok_or_else(|| format!("it has no outline for its glyph {id}"))?;
        let settings = DrawSettings::unhinted(Size::unscaled(), LocationRef::default());
        outline
            .draw(settings, &mut pen)
            .map_err(|e| format!("its glyph {id} is unreadable: {e}"))?;
        let glyph = pen
            .finish()
            .ok_or_else(|| format!("its glyph {id} is too large"))?;
        drawn += glyph.drawn;
        if drawn > MAX_POINTS {
            return Err("its outlines are too large".to_owned());
        }
        max_points = max_points.max(glyph.points);
        max_contours = max_contours.max(glyph.contours);
        let advance = i32::from(hmtx.advance(GlyphId::from(id)).unwrap_or(0));
        if let Some(b) = glyph.bounds {
            whole.add(b, advance);
        }
        // TrueType sets a glyph so that its left edge is at its bearing.
        bearings.push(glyph.bounds.map_or(0, |b| b[0]));
        glyf.extend_from_slice(&glyph.data);
    }
    offset(&glyf);

    let long = u16::from_be_bytes([hhea[34], hhea[35]]).clamp(1, count.max(1));
    let mut metrics = Vec::with_capacity(usize::from(count) * 4);
    for (id, bearing) in (0..count).zip(&bearings) {
        if id < long {
            let advance = hmtx.advance(GlyphId::from(id)).unwrap_or(0);
            metrics.extend_from_slice(&advance.to_be_bytes());
        }
        metrics.extend_from_slice(&bearing.to_be_bytes());
    }

    let mut put = |at: usize, value: i16| hhea[at..at + 2].copy_from_slice(&value.to_be_bytes());
    put(12, whole.left_bearing);
    put(14, whole.right_bearing);
    put(16, whole.bounds[2]);
    hhea[34..36].copy_from_slice(&long.to_be_bytes());

    // The left edge of every glyph is at its bearing.
    head[17] |= 0x02;
    for (i, value) in whole.bounds.into_iter().enumerate() {
        head[36 + 2 * i..38 + 2 * i].copy_from_slice(&value.to_be_bytes());
    }
    head[50..54].copy_from_slice(&[0, 1, 0, 0]);

    // Version 1.0: no composite glyphs, one zone, a stack of one number for
    // the program, and nothing else.
    let mut maxp = vec![0, 1, 0, 0];
    for value in [
        count,
        max_points,
        max_contours,
        0,
        0,
        1,
        0,
        0,
        0,
        0,
        1,
        0,
        0,
        0,
    ] {
        maxp.extend_from_slice(&value.to_be_bytes());
    }

    Ok(vec![
        (*b"glyf", glyf),
        (*b"loca", loca),
        (*b"head", head),
        (*b"hhea", hhea),
        (*b"hmtx", metrics),
        (*b"maxp", maxp),
        (*b"prep", PREP.to_vec()),
        (*b"gasp", GASP.to_vec()),
    ])
}

/// The bounds of a face's glyphs together, and their least bearings.
#[derive(Default)]
struct Extent {
    met: bool,
    bounds: [i16; 4],
    left_bearing: i16,
    right_bearing: i16,
}

impl Extent {
    fn add(&mut self, [left, bottom, right, top]: [i16; 4], advance: i32) {
        let bearing = (advance - i32::from(right)).clamp(i16::MIN.into(), i16::MAX.into());
        let bearing = i16::try_from(bearing).unwrap_or(0);
        if !self.met {
            self.met = true;
            self.bounds = [left, bottom, right, top];
            self.left_bearing = left;
            self.right_bearing = bearing;
            return;
        }
        let b = self.bounds;
        self.bounds = [
            b[0].min(left),
            b[1].min(bottom),
            b[2].max(right),
            b[3].max(top),
        ];
        self.left_bearing = self.left_bearing.min(left);
        self.right_bearing = self.right_bearing.min(bearing);
    }
}

/// A point of a TrueType contour.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
struct Dot {
    x: i16,
    y: i16,
    on: bool,
}

/// A glyph as the `glyf` table keeps it.
struct Glyph {
    data: Vec<u8>,
    /// How many points it was drawn with, those dropped included.
    drawn: usize,
    points: u16,
    contours: u16,
    /// Left, bottom, right and top, unless the glyph is empty.
    bounds: Option<[i16; 4]>,
}

/// Collects a glyph's outline as TrueType contours.
struct Pen {
    tolerance: f64,
    at: Point,
    contour: Vec<Dot>,
    contours: Vec<Vec<Dot>>,
    /// How many points it was given.
    points: usize,
    /// Whether the glyph is beyond what TrueType can hold.
    failed: bool,
}

impl Pen {
    fn new(tolerance: f64) -> Self {
        Self {
            tolerance,
            at: Point::ZERO,
            contour: Vec::new(),
            contours: Vec::new(),
            points: 0,
            failed: false,
        }
    }

    fn push(&mut self, point: Point, on: bool) {
        let whole = |v: f64| {
            let v = (v + 0.5).floor();
            (f64::from(i16::MIN)..=f64::from(i16::MAX))
                .contains(&v)
                .then_some(v as i16)
        };
        let (Some(x), Some(y)) = (whole(point.x), whole(point.y)) else {
            self.failed = true;
            return;
        };
        self.points += 1;
        if self.points > usize::from(u16::MAX) {
            self.failed = true;
            return;
        }
        let dot = Dot { x, y, on };
        // Lines that rounding has left without a length.
        if !(on && self.contour.last() == Some(&dot)) {
            self.contour.push(dot);
        }
    }

    /// Ends the contour, back at its first point.
    fn end(&mut self) {
        let mut contour = std::mem::take(&mut self.contour);
        if contour.len() > 1 && contour.first() == contour.last() {
            contour.pop();
        }
        // Two points hold no area.
        if contour.len() > 2 {
            contour[1..].reverse();
            self.contours.push(contour);
        }
    }

    /// The glyph, or `None` where TrueType cannot hold it.
    fn finish(mut self) -> Option<Glyph> {
        self.end();
        if self.failed {
            return None;
        }
        let dots = || self.contours.iter().flatten();
        let Some(first) = dots().next() else {
            return Some(Glyph {
                data: Vec::new(),
                drawn: self.points,
                points: 0,
                contours: 0,
                bounds: None,
            });
        };
        let bounds = dots().fold([first.x, first.y, first.x, first.y], |b, dot| {
            [
                b[0].min(dot.x),
                b[1].min(dot.y),
                b[2].max(dot.x),
                b[3].max(dot.y),
            ]
        });
        // The number of contours is signed in the file.
        let contours = i16::try_from(self.contours.len()).ok()?;
        let points = u16::try_from(dots().count()).ok()?;
        let mut data = Vec::new();
        data.extend_from_slice(&contours.to_be_bytes());
        for value in bounds {
            data.extend_from_slice(&value.to_be_bytes());
        }
        let mut end = 0;
        for contour in &self.contours {
            end += contour.len();
            data.extend_from_slice(&u16::try_from(end - 1).ok()?.to_be_bytes());
        }
        // No instructions.
        data.extend_from_slice(&[0, 0]);
        self.write_points(&mut data);
        data.resize(data.len().next_multiple_of(2), 0);
        Some(Glyph {
            data,
            drawn: self.points,
            points,
            contours: contours.unsigned_abs(),
            bounds: Some(bounds),
        })
    }

    /// The flags of the points, a run of equal ones written once with its
    /// length, then their steps in x and in y.
    fn write_points(&self, data: &mut Vec<u8>) {
        const REPEAT: u8 = 0x08;
        let mut flags: Vec<(u8, u8)> = Vec::new();
        let (mut xs, mut ys) = (Vec::new(), Vec::new());
        let (mut x, mut y) = (0, 0);
        for dot in self.contours.iter().flatten() {
            let flag = u8::from(dot.on)
                | step(i32::from(dot.x) - x, 0x02, 0x10, &mut xs)
                | step(i32::from(dot.y) - y, 0x04, 0x20, &mut ys);
            (x, y) = (i32::from(dot.x), i32::from(dot.y));
            match flags.last_mut() {
                Some((last, more)) if *last == flag && *more < u8::MAX => *more += 1,
                _ => flags.push((flag, 0)),
            }
        }
        for (flag, more) in flags {
            if more == 0 {
                data.push(flag);
            } else {
                data.extend_from_slice(&[flag | REPEAT, more]);
            }
        }
        data.append(&mut xs);
        data.append(&mut ys);
    }
}

/// Writes a step along an axis in as few bytes as it takes, and gives its
/// flags: `short` for one byte, whose sign is `same`; without `short`,
/// `same` for no step, which takes no bytes.
fn step(by: i32, short: u8, same: u8, out: &mut Vec<u8>) -> u8 {
    if by == 0 {
        return same;
    }
    if let Ok(size) = u8::try_from(by.unsigned_abs()) {
        out.push(size);
        return if by > 0 { short | same } else { short };
    }
    // Readers add steps in 16 bits, wrapping around.
    out.extend_from_slice(&(by as i16).to_be_bytes());
    0
}

fn point(x: f32, y: f32) -> Point {
    Point::new(f64::from(x), f64::from(y))
}

impl OutlinePen for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.end();
        self.line_to(x, y);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.at = point(x, y);
        self.push(self.at, true);
    }

    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        let quad = QuadBez::new(self.at, point(cx0, cy0), point(x, y));
        self.push(quad.p1, false);
        self.push(quad.p2, true);
        self.at = quad.p2;
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        let cubic = CubicBez::new(self.at, point(cx0, cy0), point(cx1, cy1), point(x, y));
        self.at = cubic.p3;
        // A glyph that has failed is drawn to its end, at no cost.
        if self.failed {
            return;
        }
        let Some(spline) = cubic.approx_spline(self.tolerance) else {
            self.failed = true;
            return;
        };
        let points = spline.points();
        for (i, p) in points.iter().enumerate().skip(1) {
            self.push(*p, i + 1 == points.len());
        }
    }

    fn close(&mut self) {
        self.end();
    }
}

#[cfg(test)]
mod tests {
    use kurbo::{BezPath, ParamCurve, ParamCurveNearest, PathSeg, Shape};

    use super::*;
    use crate::{Font, FontData, FontHash, OfficeStyle, bundled, office_face};

    /// Every bundled face with CFF outlines, with the font made of it.
    fn converted() -> Vec<(Font, Font)> {
        let made: Vec<_> = bundled()
            .iter()
            .flat_map(|file| file.faces().map(<[Font]>::to_vec).unwrap_or_default())
            .filter(|f| f.font_ref().table_data(Tag::new(b"CFF ")).is_some())
            .map(|f| {
                let data = office_face(&f, "Folio Test", OfficeStyle::Regular)
                    .unwrap_or_else(|e| panic!("{}: {e}", f.info().postscript_name));
                assert_eq!(&data[..4], [0, 1, 0, 0]);
                let font = Font::new(FontData::from(data), 0).expect("a font");
                (f, font)
            })
            .collect();
        assert_eq!(made.len(), 17, "faces");
        made
    }

    #[derive(Default)]
    struct Path(BezPath);

    impl OutlinePen for Path {
        fn move_to(&mut self, x: f32, y: f32) {
            self.0.move_to(point(x, y));
        }
        fn line_to(&mut self, x: f32, y: f32) {
            self.0.line_to(point(x, y));
        }
        fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
            self.0.quad_to(point(cx0, cy0), point(x, y));
        }
        fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
            self.0
                .curve_to(point(cx0, cy0), point(cx1, cy1), point(x, y));
        }
        fn close(&mut self) {
            self.0.close_path();
        }
    }

    fn path(face: &FontRef<'_>, id: GlyphId) -> BezPath {
        let mut path = Path::default();
        if let Some(outline) = face.outline_glyphs().get(id) {
            let settings = DrawSettings::unhinted(Size::unscaled(), LocationRef::default());
            outline.draw(settings, &mut path).expect("an outline");
        }
        path.0
    }

    /// The converted faces have the characters, advances and glyph shapes
    /// of their own: every glyph has the same box within a unit, and the
    /// same area, turned the other way.
    #[test]
    fn converted_glyphs_keep_their_shapes() {
        for (own, made) in converted() {
            let name = &own.info().postscript_name;
            assert_eq!(own.coverage(), made.coverage(), "{name}");
            let (own, made) = (own.font_ref(), made.font_ref());
            assert!(made.table_data(Tag::new(b"CFF ")).is_none(), "{name}");
            let count = own.maxp().unwrap().num_glyphs();
            assert_eq!(made.maxp().unwrap().num_glyphs(), count, "{name}");
            let (own_metrics, metrics) = (own.hmtx().unwrap(), made.hmtx().unwrap());
            for id in (0..count).map(GlyphId::from) {
                assert_eq!(own_metrics.advance(id), metrics.advance(id), "{name} {id}");
                let (a, b) = (path(&own, id), path(&made, id));
                if b.is_empty() {
                    assert!(a.area().abs() < 1.0, "{name} {id}");
                    continue;
                }
                let (x, y) = (a.bounding_box(), b.bounding_box());
                for (p, q) in [(x.x0, y.x0), (x.y0, y.y0), (x.x1, y.x1), (x.y1, y.y1)] {
                    assert!((p - q).abs() <= 1.1, "{name} {id}: {x:?} {y:?}");
                }
                // Half a unit along the outline.
                let slack = 0.5 * a.perimeter(1.0) + 1.0;
                assert!((a.area() + b.area()).abs() <= slack, "{name} {id}");
            }
        }
    }

    /// Every point of a letter's outline is within the tolerance and the
    /// rounding of its points of the converted one, and the other way.
    #[test]
    fn converted_curves_are_close() {
        for (own, made) in converted() {
            let name = &own.info().postscript_name;
            let (own, made) = (own.font_ref(), made.font_ref());
            for c in "agSQ&8".chars() {
                let id = own.charmap().map(c).expect("a letter");
                let (a, b) = (path(&own, id), path(&made, id));
                let segments = |p: &BezPath| p.segments().collect::<Vec<PathSeg>>();
                let (a, b) = (segments(&a), segments(&b));
                for (from, to) in [(&a, &b), (&b, &a)] {
                    for segment in from.iter() {
                        for t in [0.0, 0.25, 0.5, 0.75] {
                            let p = segment.eval(t);
                            let far = to
                                .iter()
                                .map(|s| s.nearest(p, 1e-3).distance_sq)
                                .fold(f64::MAX, f64::min);
                            assert!(far.sqrt() <= TOLERANCE + 0.72, "{name} {c}: {far}");
                        }
                    }
                }
            }
        }
    }

    /// A glyph's left edge is at its bearing, since TrueType moves it
    /// there, and the header's bounds hold every glyph.
    #[test]
    fn bearings_are_the_left_edges() {
        for (own, made) in converted() {
            let name = &own.info().postscript_name;
            let face = made.font_ref();
            let (glyf, loca) = (face.glyf().unwrap(), face.loca(None).unwrap());
            let head = face.head().unwrap();
            let maxp = face.maxp().unwrap();
            for id in (0..maxp.num_glyphs()).map(GlyphId::from) {
                let glyph = loca.get_glyf(id, &glyf).expect("a glyph");
                let bearing = face.hmtx().unwrap().side_bearing(id);
                let Some(glyph) = glyph else {
                    assert_eq!(bearing, Some(0), "{name} {id}");
                    continue;
                };
                assert_eq!(bearing, Some(glyph.x_min()), "{name} {id}");
                assert!(head.x_min() <= glyph.x_min() && glyph.x_max() <= head.x_max());
                assert!(head.y_min() <= glyph.y_min() && glyph.y_max() <= head.y_max());
            }
        }
    }

    /// The bytes of two faces, which must be the same on every platform.
    #[test]
    fn converted_faces_are_pinned() {
        let hashes: Vec<String> = converted()
            .iter()
            .filter(|(own, _)| {
                ["SourceSans3-Regular", "NewCM10-Regular"]
                    .contains(&own.info().postscript_name.as_str())
            })
            .map(|(own, made)| {
                let hash = FontHash::of(made.data());
                format!("{} {hash}", own.info().postscript_name)
            })
            .collect();
        assert_eq!(
            hashes,
            [
                "NewCM10-Regular \
                 sha256:5c1124c9eed7dc255199cef0b7f4073f09199debce5e29ce17ad7a0ffdb0bcde",
                "SourceSans3-Regular \
                 sha256:34e0c6caf7422a8d4324a005eb0660ac8570e13cc19774990cd84ff2129b225c",
            ]
        );
    }

    /// A square with a curved side, drawn as a pen is: reversed, closed
    /// once, its flags and steps as short as they can be.
    #[test]
    fn writes_glyphs() {
        let mut pen = Pen::new(0.5);
        pen.move_to(0.0, 0.0);
        pen.line_to(300.0, 0.0);
        pen.line_to(300.0, 100.4);
        pen.line_to(0.0, 100.0);
        pen.line_to(0.0, 0.0);
        pen.close();
        // A contour without an area goes.
        pen.move_to(5.0, 5.0);
        pen.line_to(6.0, 6.0);
        pen.close();
        let glyph = pen.finish().expect("a glyph");
        assert_eq!((glyph.points, glyph.contours, glyph.drawn), (4, 1, 7));
        assert_eq!(glyph.bounds, Some([0, 0, 300, 100]));
        let expected = [
            &[0, 1, 0, 0, 0, 0, 1, 44, 0, 100, 0, 3, 0, 0][..],
            &[0x31, 0x35, 0x21, 0x15],
            &[1, 44],
            &[100, 100],
        ]
        .concat();
        assert_eq!(glyph.data, expected);
    }

    /// A face whose outlines cannot be read is refused, not embedded with
    /// empty glyphs.
    #[test]
    fn refuses_unreadable_outlines() {
        let files = bundled();
        let faces = files.iter().filter_map(|file| file.faces().ok());
        let own = faces
            .flatten()
            .find(|f| f.info().postscript_name == "SourceSans3-Regular")
            .expect("a bundled face");
        let mut data = own.data().to_vec();
        let record = (12..)
            .step_by(16)
            .find(|at| &data[*at..at + 4] == b"CFF ")
            .expect("a CFF table");
        let offset = u32::from_be_bytes(data[record + 8..record + 12].try_into().unwrap());
        let offset = usize::try_from(offset).unwrap();
        data[offset..offset + 64].fill(0xFF);
        let font = Font::new(FontData::from(data), 0).expect("a font");
        assert!(matches!(
            office_face(&font, "F", OfficeStyle::Regular),
            Err(crate::EmbedError::Malformed(_))
        ));
    }

    /// Outlines beyond what TrueType holds are refused.
    #[test]
    fn refuses_what_truetype_cannot_hold() {
        let mut pen = Pen::new(0.5);
        pen.move_to(0.0, 0.0);
        pen.line_to(40_000.0, 0.0);
        assert!(pen.finish().is_none());
        let mut pen = Pen::new(0.5);
        for i in 0..70_000 {
            pen.line_to((i % 7) as f32, (i % 5) as f32);
        }
        assert!(pen.finish().is_none());
    }
}
