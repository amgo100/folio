//! The children of a drawing as what stands in space: bodies, lines, dots
//! and labels, read from their fields.

use ecow::{EcoString, eco_format};
use folio_component::{Graphic, GraphicCx, Instance, Value};

use crate::cover::{ROUND, ring};
use crate::space::{P2, P3, convex_pieces};
use crate::{AXES, CONE, CUBOID, CURVE, CYLINDER, FACE, SPHERE, SPOT, SURFACE, VECTOR};

/// How many pieces a curve given by a function is drawn in.
const CURVE_PIECES: usize = 240;
/// How many squares a surface has along each side unless `squares` says.
const SQUARES: usize = 20;
/// The most squares along a side of a surface.
const MOST_SQUARES: usize = 60;
/// The most points of a curve or a face.
const MOST_POINTS: usize = 2000;

/// What a drawing holds, in its own coordinates.
#[derive(Debug, Default)]
pub(crate) struct Scene {
    pub bodies: Vec<Body>,
    pub lines: Vec<Line>,
    pub dots: Vec<Dot>,
    pub labels: Vec<Label>,
}

/// A thing with faces.
#[derive(Debug)]
pub(crate) struct Body {
    pub child: usize,
    pub form: Form,
    /// Its colour lets nothing through.
    pub opaque: bool,
    /// It is opaque, and every variant shows it, so that it hides what is
    /// behind it.
    pub hides: bool,
    /// It is filled at all.
    pub filled: bool,
    /// How much light shades it, from 0 to 1.
    pub shading: f64,
}

/// What a body is.
#[derive(Debug)]
pub(crate) enum Form {
    /// A flat outline, cut into convex pieces, each given by the places of its
    /// points.
    Flat {
        points: Vec<P3>,
        pieces: Vec<Vec<usize>>,
        normal: P3,
    },
    /// A convex body with flat faces, each counterclockwise from outside.
    Solid {
        faces: Vec<Vec<P3>>,
    },
    /// A cylinder, or a cone where its top is one point.
    Round {
        foot: Vec<P3>,
        top: Vec<P3>,
        axis: P3,
        radius: f64,
    },
    Ball {
        center: P3,
        radius: f64,
    },
}

impl Form {
    /// Points it reaches to, each with how far it reaches around it.
    pub(crate) fn reach(&self) -> Vec<(P3, f64)> {
        let at = |points: &[P3]| points.iter().map(|p| (*p, 0.0)).collect();
        match self {
            Self::Flat { points, .. } => at(points),
            Self::Solid { faces } => at(&faces.concat()),
            Self::Round { foot, top, .. } => at(&[foot.as_slice(), top].concat()),
            Self::Ball { center, radius } => vec![(*center, *radius)],
        }
    }
}

/// Lines of one child, drawn alike.
#[derive(Debug)]
pub(crate) struct Line {
    pub child: usize,
    pub class: Option<&'static str>,
    pub rows: Vec<Vec<P3>>,
    /// The body whose edges they are.
    pub of: Option<usize>,
    /// Whether they have the head and tail their style asks for.
    pub ends: bool,
    /// What the style says of its hidden parts.
    pub hidden: Hidden,
    /// Whether it shows the sign for its direction where it is seen end on.
    pub sign: bool,
}

/// Which hidden parts of lines are drawn (`hidden-lines`).
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub(crate) enum Hidden {
    /// Those a body that can be seen through hides of its own edges.
    Auto,
    Dashed,
    None,
}

/// A point marked with its symbol.
#[derive(Debug)]
pub(crate) struct Dot {
    pub child: usize,
    pub at: P3,
    pub hidden: Hidden,
}

/// A label beside a point.
#[derive(Debug)]
pub(crate) struct Label {
    pub child: usize,
    pub at: P3,
    /// The way it stands from the point; `None` for up and to the right.
    pub along: Option<P3>,
    /// Beside a line that runs `along`, rather than beyond its end.
    pub beside: bool,
    /// What it names, with which it is hidden.
    pub of: Named,
    pub text: Text,
}

/// What a label names: a line or a dot of the scene, by its place there.
#[derive(Debug, Copy, Clone)]
pub(crate) enum Named {
    Line(usize),
    Dot(usize),
}

/// What a label says.
#[derive(Debug)]
pub(crate) enum Text {
    /// What the child's field `label` holds.
    Own,
    /// A symbol of maths.
    Symbol(EcoString),
}

/// Reads the children of a drawing. What a child gets wrong is reported and
/// the child left out.
pub(crate) fn scene(instance: &Instance, cx: &mut dyn GraphicCx, out: &mut Graphic) -> Scene {
    let mut scene = Scene::default();
    for (i, child) in instance.children().enumerate() {
        let mut reader = Reader {
            i,
            child,
            cx: &mut *cx,
            scene: &mut scene,
        };
        if let Err(message) = reader.read() {
            out.problem(Some(i), message);
        }
    }
    scene
}

struct Reader<'a> {
    i: usize,
    child: &'a Instance,
    cx: &'a mut dyn GraphicCx,
    scene: &'a mut Scene,
}

type Read<T> = Result<T, EcoString>;

impl Reader<'_> {
    fn read(&mut self) -> Read<()> {
        match self.child.name.name.as_str() {
            VECTOR => self.vector(),
            CURVE => self.curve(),
            FACE => self.face(),
            CUBOID => self.cuboid(),
            SPHERE => self.sphere(),
            CYLINDER => self.cylinder(),
            CONE => self.cone(),
            SURFACE => self.surface(),
            SPOT => self.spot(),
            AXES => self.axes(),
            _ => Ok(()),
        }
    }

    /// A field that holds a point.
    fn point(&self, field: &str) -> Read<P3> {
        self.child
            .field(field)
            .and_then(point)
            .ok_or_else(|| eco_format!("`{field}` is a point in space, such as `(1, 0, 2)`"))
    }

    /// A field that holds a radius.
    fn radius(&self) -> Read<f64> {
        self.child
            .field("radius")
            .and_then(number)
            .filter(|r| *r > 0.0)
            .ok_or_else(|| "`radius` is a number above 0".into())
    }

    /// A field that holds the two ends of a range.
    fn range(&self, field: &str) -> Read<(f64, f64)> {
        match self.child.field(field) {
            Some(Value::Array(ends)) => match ends.as_slice() {
                [a, b] => number(a).zip(number(b)).filter(|(a, b)| a != b),
                _ => None,
            },
            _ => None,
        }
        .ok_or_else(|| eco_format!("`{field}` is a range of numbers, such as `(0, 5)`"))
    }

    fn hidden(&self) -> Hidden {
        match self.cx.property(Some(self.i), crate::HIDDEN_LINES) {
            Some(Value::Keyword(k)) if k.as_str() == "dashed" => Hidden::Dashed,
            Some(Value::None) => Hidden::None,
            _ => Hidden::Auto,
        }
    }

    fn body(&mut self, form: Form) -> usize {
        let property = |name| self.cx.property(Some(self.i), name);
        let solid_paint = !matches!(property("opacity"), Some(Value::Ratio(r)) if r.get() < 1.0)
            && !property("opacity")
                .as_ref()
                .and_then(number)
                .is_some_and(|n| n < 1.0);
        let (filled, opaque) = match property("fill") {
            Some(Value::Color(color)) => (color.a > 0, color.a == 255 && solid_paint),
            Some(Value::Keyword(k)) if k.as_str() == "palette" => (true, solid_paint),
            _ => (false, false),
        };
        let shading = property(crate::SHADING)
            .as_ref()
            .and_then(number)
            .unwrap_or(0.0);
        self.scene.bodies.push(Body {
            child: self.i,
            form,
            opaque,
            hides: opaque && !self.cx.in_some_variants(self.i),
            filled,
            shading: shading.clamp(0.0, 1.0),
        });
        self.scene.bodies.len() - 1
    }

    fn line(&mut self, rows: Vec<Vec<P3>>, of: Option<usize>, ends: bool) {
        let sign = self.cx.property(Some(self.i), crate::END_ON);
        // A curve has no one direction.
        let straight = matches!(rows.as_slice(), [row] if row.len() == 2);
        self.scene.lines.push(Line {
            sign: ends
                && straight
                && matches!(sign, Some(Value::Keyword(k)) if k.as_str() == "sign"),
            child: self.i,
            class: None,
            rows,
            of,
            ends,
            hidden: self.hidden(),
        });
    }

    /// The child's own label `label-at` of the way along a line, or beyond
    /// its end.
    fn label_along(&mut self, points: &[P3]) -> Read<()> {
        let along = match self.child.field("label-at") {
            None | Some(Value::None) => 1.0,
            Some(value) => ratio(value)
                .filter(|t| (0.0..=1.0).contains(t))
                .ok_or("`label-at` is how far along the line its label stands, from 0 to 1")?,
        };
        let total: f64 = points.windows(2).map(|w| (w[1] - w[0]).length()).sum();
        let mut left = along * total;
        for (n, w) in points.windows(2).enumerate() {
            let long = (w[1] - w[0]).length();
            if left <= long || n + 2 == points.len() {
                let t = if long > 0.0 {
                    (left / long).min(1.0)
                } else {
                    0.0
                };
                self.scene.labels.push(Label {
                    child: self.i,
                    at: w[0].towards(w[1], t),
                    along: Some((w[1] - w[0]) * if along == 0.0 { -1.0 } else { 1.0 }),
                    beside: along > 0.0 && along < 1.0,
                    // The child's line, which is read next.
                    of: Named::Line(self.scene.lines.len()),
                    text: Text::Own,
                });
                return Ok(());
            }
            left -= long;
        }
        Ok(())
    }

    fn vector(&mut self) -> Read<()> {
        let points = vec![self.point("from")?, self.point("to")?];
        // One of no length draws nothing, and keeps its place among what the
        // others draw: a field that grows from zero is one drawing.
        self.label_along(&points)?;
        self.line(vec![points], None, true);
        Ok(())
    }

    fn curve(&mut self) -> Read<()> {
        let written = self.points("points")?;
        let mut rows: Vec<Vec<P3>> = Vec::new();
        if written.is_empty() {
            let given = self.cx.has_function(self.i, "fn");
            let (from, to) = self.range("domain").ok().filter(|_| given).ok_or(
                "a curve has `points`, or a function `fn` of a number to a point and the \
                 `domain` of that number, such as `(0, 6.28)`",
            )?;
            let mut row = Vec::new();
            let mut fails = true;
            for n in 0..=CURVE_PIECES {
                let t = from + (to - from) * n as f64 / CURVE_PIECES as f64;
                let sampled = self.cx.sample_at(self.i, "fn", &[t]);
                fails &= sampled.is_none();
                match sampled.as_deref() {
                    Some(&[x, y, z]) => row.push(P3::new(x, y, z)),
                    // A gap where the function fails.
                    _ => rows.push(std::mem::take(&mut row)),
                }
            }
            rows.push(row);
            rows.retain(|row| row.len() > 1);
            if fails {
                // Reported where it was called.
                return Ok(());
            }
        } else {
            rows.push(written);
        }
        if rows.iter().all(|row| row.len() < 2) {
            return Err("a curve goes through two points or more, each `(x, y, z)`".into());
        }
        if matches!(self.child.field("closed"), Some(Value::Bool(true)))
            && let [row] = rows.as_mut_slice()
        {
            row.push(row[0]);
        }
        if let Some(last) = rows.last().cloned() {
            self.label_along(&last)?;
        }
        self.line(rows, None, true);
        Ok(())
    }

    /// A field that holds points; none where it is not given.
    fn points(&self, field: &str) -> Read<Vec<P3>> {
        let points = match self.child.field(field) {
            None | Some(Value::None) => return Ok(Vec::new()),
            Some(Value::Array(points)) => points.iter().map(point).collect::<Option<Vec<P3>>>(),
            _ => None,
        };
        let points = points
            .ok_or_else(|| eco_format!("`{field}` lists points in space, each `(x, y, z)`"))?;
        if points.len() > MOST_POINTS {
            return Err(eco_format!("`{field}` lists at most {MOST_POINTS} points"));
        }
        Ok(points)
    }

    fn face(&mut self) -> Read<()> {
        let points = self.points("points")?;
        let normal = normal_of(&points);
        if points.len() < 3 || normal == P3::default() {
            return Err("a face has three points or more that are not in one line".into());
        }
        let size = points
            .iter()
            .map(|p| (*p - points[0]).length())
            .fold(0.0, f64::max);
        let middle = points.iter().fold(P3::default(), |a, p| a + *p) * (1.0 / points.len() as f64);
        if points
            .iter()
            .any(|p| (*p - middle).dot(normal).abs() > size * 1e-3)
        {
            return Err("the points of a face are all in one plane".into());
        }
        let mut row = points.clone();
        row.push(points[0]);
        let body = self.body(flat(points, normal));
        self.line(vec![row], Some(body), false);
        Ok(())
    }

    fn cuboid(&mut self) -> Read<()> {
        let (a, b) = (self.point("from")?, self.point("to")?);
        let lo = P3::new(a.x.min(b.x), a.y.min(b.y), a.z.min(b.z));
        let hi = P3::new(a.x.max(b.x), a.y.max(b.y), a.z.max(b.z));
        if lo.x == hi.x || lo.y == hi.y || lo.z == hi.z {
            return Err(
                "a cuboid goes between two opposite corners, apart in `x`, `y` and `z`".into(),
            );
        }
        let corner = |n: usize| {
            P3::new(
                if n & 1 == 0 { lo.x } else { hi.x },
                if n & 2 == 0 { lo.y } else { hi.y },
                if n & 4 == 0 { lo.z } else { hi.z },
            )
        };
        let faces = [
            [0, 2, 3, 1],
            [4, 5, 7, 6],
            [0, 1, 5, 4],
            [2, 6, 7, 3],
            [0, 4, 6, 2],
            [1, 3, 7, 5],
        ]
        .map(|face| face.map(corner).to_vec())
        .to_vec();
        let edges = (0..8usize)
            .flat_map(|n| [1, 2, 4].map(|bit| (n, n | bit)))
            .filter(|(a, b)| a != b)
            .map(|(a, b)| vec![corner(a), corner(b)])
            .collect();
        let body = self.body(Form::Solid { faces });
        self.line(edges, Some(body), false);
        Ok(())
    }

    fn sphere(&mut self) -> Read<()> {
        let form = Form::Ball {
            center: self.point("center")?,
            radius: self.radius()?,
        };
        let body = self.body(form);
        // Its outline, which the view gives.
        self.line(Vec::new(), Some(body), false);
        Ok(())
    }

    fn cylinder(&mut self) -> Read<()> {
        let (from, to, radius) = (self.point("from")?, self.point("to")?, self.radius()?);
        self.round(from, to, radius, radius)
    }

    fn cone(&mut self) -> Read<()> {
        let (from, to, radius) = (self.point("from")?, self.point("to")?, self.radius()?);
        self.round(from, to, radius, 0.0)
    }

    fn round(&mut self, from: P3, to: P3, radius: f64, at_top: f64) -> Read<()> {
        let axis = (to - from).unit();
        if axis == P3::default() {
            return Err("`from` and `to` are the two ends of its axis, apart".into());
        }
        let foot: Vec<P3> = ring(from, axis, radius, ROUND).collect();
        let top: Vec<P3> = if at_top > 0.0 {
            ring(to, axis, at_top, ROUND).collect()
        } else {
            vec![to]
        };
        let closed = |ring: &[P3]| ring.iter().chain(ring.first()).copied().collect::<Vec<_>>();
        let mut rims = vec![closed(&foot)];
        if top.len() > 1 {
            rims.push(closed(&top));
        }
        let body = self.body(Form::Round {
            foot,
            top,
            axis,
            radius,
        });
        self.line(rims, Some(body), false);
        Ok(())
    }

    fn surface(&mut self) -> Read<()> {
        let (x, y) = (self.range("x")?, self.range("y")?);
        let count = match self.child.field("squares") {
            None | Some(Value::None) => SQUARES,
            Some(Value::Int(n)) if (1..=MOST_SQUARES as i64).contains(n) => *n as usize,
            _ => {
                return Err(eco_format!(
                    "`squares` is how many squares it has along each side, from 1 to {MOST_SQUARES}"
                ));
            }
        };
        let mut heights = Vec::with_capacity((count + 1) * (count + 1));
        let mut fails = true;
        for n in 0..(count + 1) * (count + 1) {
            let (i, j) = (n % (count + 1), n / (count + 1));
            let at =
                |(from, to): (f64, f64), i: usize| from + (to - from) * i as f64 / count as f64;
            let (x, y) = (at(x, i), at(y, j));
            let z = self.cx.sample_at(self.i, "fn", &[x, y]);
            fails &= z.is_none();
            heights.push(match z.as_deref() {
                Some(&[z]) => Some(P3::new(x, y, z)),
                _ => None,
            });
        }
        if fails && self.cx.has_function(self.i, "fn") {
            return Ok(());
        }
        if heights.iter().all(Option::is_none) {
            return Err(
                "a surface has a function `fn` of `x` and `y` to its height, such as \
                 `(x, y) => x * y`"
                    .into(),
            );
        }
        let at = |i: usize, j: usize| heights[j * (count + 1) + i];
        for j in 0..count {
            for i in 0..count {
                let square = [at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)];
                let [Some(a), Some(b), Some(c), Some(d)] = square else {
                    continue;
                };
                self.body(Form::Flat {
                    points: vec![a, b, c, d],
                    pieces: vec![vec![0, 1, 2], vec![0, 2, 3]],
                    normal: normal_of(&[a, b, c, d]),
                });
            }
        }
        // Its lines, broken where it has no height.
        let mut rows: Vec<Vec<P3>> = Vec::new();
        for n in 0..=count {
            for across in [false, true] {
                let mut row = Vec::new();
                for m in 0..=count {
                    match if across { at(n, m) } else { at(m, n) } {
                        Some(p) => row.push(p),
                        None => rows.push(std::mem::take(&mut row)),
                    }
                }
                rows.push(row);
            }
        }
        rows.retain(|row| row.len() > 1);
        self.line(rows, None, false);
        Ok(())
    }

    fn spot(&mut self) -> Read<()> {
        let at = self.point("at")?;
        self.scene.dots.push(Dot {
            child: self.i,
            at,
            hidden: self.hidden(),
        });
        self.scene.labels.push(Label {
            child: self.i,
            at,
            along: None,
            beside: false,
            of: Named::Dot(self.scene.dots.len() - 1),
            text: Text::Own,
        });
        Ok(())
    }

    fn axes(&mut self) -> Read<()> {
        let names = match self.child.field("labels") {
            Some(Value::None) => Vec::new(),
            Some(Value::Array(names)) => names
                .iter()
                .map(|name| match name {
                    Value::Str(name) => Ok(name.clone()),
                    _ => Err("`labels` lists the names of the three axes, or is `none`"),
                })
                .collect::<Result<Vec<_>, _>>()?,
            _ => ["x", "y", "z"].map(EcoString::from).to_vec(),
        };
        for (n, (field, way)) in [
            ("x", P3::new(1.0, 0.0, 0.0)),
            ("y", P3::new(0.0, 1.0, 0.0)),
            ("z", P3::new(0.0, 0.0, 1.0)),
        ]
        .into_iter()
        .enumerate()
        {
            // An axis from the origin, or between two values.
            let (from, to) = match self.child.field(field) {
                Some(Value::None) => continue,
                Some(value) if number(value).is_some_and(|to| to != 0.0) => {
                    (0.0, number(value).unwrap_or(1.0))
                }
                _ => self.range(field).map_err(|_| {
                    eco_format!("`{field}` is how far the axis goes, or a range such as `(-1, 3)`")
                })?,
            };
            self.line(vec![vec![way * from, way * to]], None, true);
            if let Some(name) = names.get(n).filter(|name| !name.is_empty()) {
                self.scene.labels.push(Label {
                    child: self.i,
                    at: way * to,
                    along: Some(way * (to - from)),
                    beside: false,
                    of: Named::Line(self.scene.lines.len() - 1),
                    text: Text::Symbol(name.clone()),
                });
            }
        }
        Ok(())
    }
}

/// A flat body, cut into convex pieces as it is seen along its normal.
fn flat(points: Vec<P3>, normal: P3) -> Form {
    // Seen along the axis nearest its normal, where its outline is as it is.
    let (x, y, z) = (normal.x.abs(), normal.y.abs(), normal.z.abs());
    let outline: Vec<P2> = points
        .iter()
        .map(|p| {
            let (x, y) = if z >= x && z >= y {
                (p.x, p.y)
            } else if y >= x {
                (p.x, p.z)
            } else {
                (p.y, p.z)
            };
            P2 { x, y }
        })
        .collect();
    Form::Flat {
        pieces: convex_pieces(&outline),
        points,
        normal,
    }
}

/// The direction a flat outline faces: the one its points go round
/// counterclockwise.
fn normal_of(points: &[P3]) -> P3 {
    let Some(&o) = points.first() else {
        return P3::default();
    };
    points
        .windows(2)
        .fold(P3::default(), |sum, w| sum + (w[0] - o).cross(w[1] - o))
        .unit()
}

/// A point in space.
pub(crate) fn point(value: &Value) -> Option<P3> {
    match value {
        Value::Array(xyz) => match xyz.as_slice() {
            [x, y, z] => Some(P3::new(number(x)?, number(y)?, number(z)?)),
            _ => None,
        },
        _ => None,
    }
}

/// A finite number.
pub(crate) fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Int(n) => Some(*n as f64),
        Value::Number(n) => Some(n.get()).filter(|n| n.is_finite()),
        _ => None,
    }
}

/// A part of a whole: a number or a percentage.
fn ratio(value: &Value) -> Option<f64> {
    match value {
        Value::Ratio(r) => Some(r.get()),
        value => number(value),
    }
}
