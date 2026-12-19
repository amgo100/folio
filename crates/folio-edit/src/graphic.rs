//! Graphic editing (SPEC §9.6, §12.4, #156): the points a graphic
//! primitive's call writes as literals, and the operations that drag them.
//!
//! A drawing's geometry is content (§9.5): `#arrow((1.5, 0), (1.5, -1.5))`
//! holds its points as array literals, which an editor writes back when a
//! point is dragged. [`primitive`] reads a primitive's call: its element
//! and each point it gives, in the order the primitive draws them, with
//! the point's bytes and, where it is a literal of two numbers, its value.
//! A point written any other way (a variable, an expression, a loop's
//! item) is shown but not dragged.
//!
//! [`Transaction::graphic_set_point`] writes a point's new coordinates in
//! place of its literal, and [`Transaction::graphic_move`] moves every
//! point of a primitive by the same amount, as dragging a whole shape
//! does. Coordinates are written as short decimals ([`coordinate`]): a
//! drag snapped to a grid writes `(1.5, 3)`, not `(1.4999999, 3.0000001)`.
//!
//! Which points a primitive gives:
//!
//! - `path`, `arrow`: each positional point, or the items of `points:`.
//! - `label`, `axis`: their positional points (a label's place, an axis's
//!   two ends).
//! - `shape`: the points of its geometry call: `rect`'s two corners,
//!   `polygon`'s and `polyline`'s points, the centre of a `circle` or an
//!   `ellipse` (their radii are numbers, not points); or the items of
//!   `points:` where it writes `geometry:` and `points:` itself.

use std::ops::Range;

use ecow::{EcoString, eco_format};
use folio_syntax::fmt::Edits;
use folio_syntax::{LinkedNode, SyntaxKind, SyntaxNode};

use crate::EditError;
use crate::patch::check_range;
use crate::transaction::Transaction;

/// The graphic primitives whose calls write points (SPEC §9.1).
pub const PRIMITIVES: [&str; 5] = ["shape", "path", "arrow", "label", "axis"];

/// The most a coordinate may be, as evaluation checks it (SPEC §9.1).
const MAX_COORDINATE: f64 = 1.0e6;

/// A graphic primitive's call, as [`primitive`] reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct PrimitiveSource {
    /// The call's bytes.
    pub call: Range<usize>,
    /// The element called: `arrow`, `shape`, ...
    pub element: EcoString,
    /// For a shape, its geometry: `rect`, `circle`, `ellipse`, `polygon`
    /// or `polyline`, where the call names it.
    pub geometry: Option<EcoString>,
    /// Its points, in the order the primitive draws them.
    pub points: Vec<PointSource>,
}

impl PrimitiveSource {
    /// Whether every point is a literal, so that the whole primitive can
    /// be moved.
    pub fn movable(&self) -> bool {
        !self.points.is_empty() && self.points.iter().all(|p| p.value.is_some())
    }
}

/// A point a primitive's call writes.
#[derive(Debug, Clone, PartialEq)]
pub struct PointSource {
    /// Its bytes.
    pub range: Range<usize>,
    /// Its coordinates, where it is a literal of two numbers, `(1.5, -3)`;
    /// `None` for a point written any other way, which is not dragged.
    pub value: Option<[f64; 2]>,
}

/// Reads the call of a graphic primitive whose call is at, or around,
/// `range` in a source's tree: the innermost call of a primitive that
/// holds the range, or that starts after the `#` the range starts at.
/// `None` where there is none.
pub fn primitive(root: &SyntaxNode, range: Range<usize>) -> Option<PrimitiveSource> {
    let root = LinkedNode::new(root);
    let call = innermost_call(&root, &range).or_else(|| {
        let hash = root.leaf_at(range.start + 1, folio_syntax::Side::Before)?;
        (hash.kind() == SyntaxKind::Hash && hash.range().start == range.start).then_some(())?;
        let after = range.start + 1..range.end.max(range.start + 1);
        innermost_call(&root, &after)
    })?;
    read_call(&call)
}

/// The innermost call of a primitive that holds `range`.
fn innermost_call<'a>(node: &LinkedNode<'a>, range: &Range<usize>) -> Option<LinkedNode<'a>> {
    let r = node.range();
    if !(r.start <= range.start && range.end <= r.end) {
        return None;
    }
    for child in node.children() {
        if let Some(found) = innermost_call(&child, range) {
            return Some(found);
        }
    }
    (node.kind() == SyntaxKind::FuncCall
        && callee(node).is_some_and(|c| PRIMITIVES.contains(&c.as_str())))
    .then(|| node.clone())
}

/// The name a call's callee writes: `arrow`, or the last name of
/// `draw.arrow`.
fn callee(call: &LinkedNode<'_>) -> Option<EcoString> {
    let first = call.children().next()?;
    match first.kind() {
        SyntaxKind::Ident => Some(first.leaf_text().clone()),
        SyntaxKind::FieldAccess => first
            .children()
            .rfind(|c| c.kind() == SyntaxKind::Ident)
            .map(|c| c.leaf_text().clone()),
        _ => None,
    }
}

/// The arguments of a call: positional ones and named ones by name.
fn args<'a>(call: &LinkedNode<'a>) -> (Vec<LinkedNode<'a>>, Vec<(EcoString, LinkedNode<'a>)>) {
    let mut positional = Vec::new();
    let mut named = Vec::new();
    let Some(args) = call.children().find(|c| c.kind() == SyntaxKind::Args) else {
        return (positional, named);
    };
    for child in args.children() {
        match child.kind() {
            SyntaxKind::Named => {
                let mut parts = child.children().filter(|c| !c.kind().is_trivia());
                let name = parts.next();
                let value = parts.rfind(|c| c.kind() != SyntaxKind::Colon);
                if let (Some(name), Some(value)) = (name, value) {
                    named.push((name.leaf_text().clone(), value));
                }
            }
            SyntaxKind::LeftParen
            | SyntaxKind::RightParen
            | SyntaxKind::Comma
            | SyntaxKind::ContentBlock => {}
            kind if kind.is_trivia() => {}
            // A spread is kept among the positional arguments: points it
            // gives are not written, so the call reads as not all literal.
            _ => positional.push(child),
        }
    }
    (positional, named)
}

/// The items of an array literal.
fn items<'a>(array: &LinkedNode<'a>) -> Option<Vec<LinkedNode<'a>>> {
    if array.kind() != SyntaxKind::Array {
        return None;
    }
    let mut out = Vec::new();
    for child in array.children() {
        match child.kind() {
            SyntaxKind::LeftParen | SyntaxKind::RightParen | SyntaxKind::Comma => {}
            SyntaxKind::Named | SyntaxKind::Spread => return None,
            kind if kind.is_trivia() => {}
            _ => out.push(child),
        }
    }
    Some(out)
}

/// The value of a number literal, with a sign before it.
fn number(node: &LinkedNode<'_>) -> Option<f64> {
    match node.kind() {
        SyntaxKind::Int => node.leaf_text().parse::<i64>().ok().map(|v| v as f64),
        SyntaxKind::Float => node.leaf_text().parse::<f64>().ok(),
        SyntaxKind::Unary => {
            let mut parts = node.children().filter(|c| !c.kind().is_trivia());
            let sign = parts.next()?;
            let value = number(&parts.next()?)?;
            match sign.kind() {
                SyntaxKind::Minus => Some(-value),
                SyntaxKind::Plus => Some(value),
                _ => None,
            }
        }
        SyntaxKind::Parenthesized => {
            let inner = node.children().find(|c| {
                !c.kind().is_trivia()
                    && !matches!(c.kind(), SyntaxKind::LeftParen | SyntaxKind::RightParen)
            })?;
            number(&inner)
        }
        _ => None,
    }
    .filter(|v| v.is_finite())
}

/// A point as written: its bytes and, for a literal of two numbers, its
/// value.
fn point(node: &LinkedNode<'_>) -> PointSource {
    let value = items(node).and_then(|items| match items.as_slice() {
        [x, y] => Some([number(x)?, number(y)?]),
        _ => None,
    });
    PointSource {
        range: node.range(),
        value,
    }
}

/// The points an array of points writes, `((0, 0), (3, 1.5))`; a value
/// that is no array literal gives none.
fn points_of(node: &LinkedNode<'_>) -> Vec<PointSource> {
    items(node).map_or_else(Vec::new, |items| items.iter().map(point).collect())
}

fn read_call(call: &LinkedNode<'_>) -> Option<PrimitiveSource> {
    let element = callee(call)?;
    let (positional, named) = args(call);
    let named_points = named.iter().find(|(n, _)| n == "points").map(|(_, v)| v);
    let mut geometry = named
        .iter()
        .find(|(n, _)| n == "geometry")
        .and_then(|(_, v)| {
            (v.kind() == SyntaxKind::Str).then(|| v.leaf_text().trim_matches('"').into())
        });
    let points = match element.as_str() {
        "shape" => match (positional.first(), named_points) {
            (Some(geo), _) if geo.kind() == SyntaxKind::FuncCall => {
                let name = callee(geo);
                let (inner, _) = args(geo);
                let points: Vec<PointSource> = match name.as_deref() {
                    Some("circle" | "ellipse") => inner.first().map(point).into_iter().collect(),
                    _ => inner.iter().map(point).collect(),
                };
                geometry = name;
                points
            }
            (_, Some(points)) => match geometry.as_deref() {
                Some("circle" | "ellipse") => points_of(points).into_iter().take(1).collect(),
                _ => points_of(points),
            },
            _ => Vec::new(),
        },
        "path" | "arrow" => match named_points {
            Some(points) => points_of(points),
            None => positional.iter().map(point).collect(),
        },
        "label" => positional.first().map(point).into_iter().collect(),
        "axis" => positional.iter().take(2).map(point).collect(),
        _ => return None,
    };
    Some(PrimitiveSource {
        call: call.range(),
        element,
        geometry,
        points,
    })
}

/// A coordinate as a drag writes it: rounded to four decimal places, with
/// no trailing zeros, `-0` as `0`: `1.5`, `3`, `-0.125`.
pub fn coordinate(value: f64) -> EcoString {
    let rounded = (value * 10_000.0).round() / 10_000.0;
    if rounded == 0.0 {
        return "0".into();
    }
    eco_format!("{rounded}")
}

/// A point as a drag writes it: `(1.5, 3)`.
pub fn point_text(x: f64, y: f64) -> EcoString {
    eco_format!("({}, {})", coordinate(x), coordinate(y))
}

/// Checks that coordinates are ones a drawing takes.
fn check(x: f64, y: f64) -> Result<(), EditError> {
    if [x, y]
        .iter()
        .all(|v| v.is_finite() && v.abs() <= MAX_COORDINATE)
    {
        Ok(())
    } else {
        Err(EditError::InvalidValue {
            field: "points".into(),
            message: eco_format!("a coordinate is a number within ±{MAX_COORDINATE}"),
        })
    }
}

impl Transaction<'_> {
    /// The primitive whose call is at or around `range`.
    fn primitive_at(&self, range: &Range<usize>) -> Result<PrimitiveSource, EditError> {
        check_range(self.text(), range)?;
        primitive(self.source().root(), range.clone()).ok_or(EditError::NotAPrimitive(range.start))
    }

    /// Writes new coordinates for the point whose literal is at `point`,
    /// one of a primitive's points that [`primitive`] reads as a literal.
    /// Fails with [`EditError::NotAPoint`] where those bytes are not such
    /// a point.
    pub fn graphic_set_point(
        &mut self,
        point: Range<usize>,
        x: f64,
        y: f64,
    ) -> Result<(), EditError> {
        check(x, y)?;
        let primitive = self.primitive_at(&point)?;
        if !primitive
            .points
            .iter()
            .any(|p| p.range == point && p.value.is_some())
        {
            return Err(EditError::NotAPoint(point.start));
        }
        let mut edits = Edits::new();
        edits.replace(point, point_text(x, y));
        self.edit_checked(edits)
    }

    /// Moves every point of the primitive whose call is at or around
    /// `call` by `dx` and `dy` in the drawing's units, as dragging the
    /// whole primitive does. Fails with [`EditError::NotAPoint`] where a
    /// point is not a literal.
    pub fn graphic_move(&mut self, call: Range<usize>, dx: f64, dy: f64) -> Result<(), EditError> {
        let primitive = self.primitive_at(&call)?;
        if !primitive.movable() {
            return Err(EditError::NotAPoint(
                primitive
                    .points
                    .iter()
                    .find(|p| p.value.is_none())
                    .map_or(primitive.call.start, |p| p.range.start),
            ));
        }
        let mut edits = Edits::new();
        for p in &primitive.points {
            let [x, y] = p.value.expect("a literal point");
            let (x, y) = (x + dx, y + dy);
            check(x, y)?;
            edits.replace(p.range.clone(), point_text(x, y));
        }
        self.edit_checked(edits)
    }
}
