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
//! [`Transaction::graphic_add`] gives a drawing a new primitive
//! ([`NewPrimitive`]: a rectangle, a circle, a path, an arrow or a label),
//! written on a line of its own at the end of the `#draw` call's body, and
//! [`Transaction::graphic_delete`] takes a primitive's call away, with its
//! line where it stands alone on it and with a call around it that shows
//! nothing else (`#only("2-")[#arrow(..)]`).
//!
//! A drawing's own centre and baseline (SPEC §7.1) are fields of its `#draw`
//! call: [`own_points`] reads them, and [`Transaction::graphic_set_center`]
//! and [`Transaction::graphic_set_baseline`] write them, adding the field
//! where the call does not give it.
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
use folio_syntax::{LinkedNode, Side, SyntaxKind, SyntaxNode};

use crate::EditError;
use crate::patch::check_range;
use crate::transaction::Transaction;

/// The graphic primitives whose calls write points (SPEC §9.1).
pub const PRIMITIVES: [&str; 6] = ["shape", "path", "arrow", "label", "axis", "grid-paper"];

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
        let hash = root.leaf_at(range.start + 1, Side::Before)?;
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
        "axis" | "grid-paper" => positional.iter().take(2).map(point).collect(),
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

/// The own points a `#draw` call gives (SPEC §7.1), as [`own_points`] reads
/// them: for each, `None` where the call does not give it, so that a drag
/// adds it, else whether it is a literal, which a drag replaces. One that a
/// spread (`draw(..options)`) may give is no literal, nor is either of a
/// drawing that no call of `draw` itself makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OwnPoints {
    /// `center: (x, y)`.
    pub center: Option<bool>,
    /// `baseline: y`.
    pub baseline: Option<bool>,
}

/// Reads the own points of the `#draw` call at or around `draw` in a
/// source's tree and text.
pub fn own_points(root: &SyntaxNode, text: &str, draw: Range<usize>) -> OwnPoints {
    let root = LinkedNode::new(root);
    let Some(call) = draw_call(&root, text, &(draw.start..draw.start)) else {
        return OwnPoints {
            center: Some(false),
            baseline: Some(false),
        };
    };
    let (positional, named) = args(&call);
    let spread = (positional.iter().any(|a| a.kind() == SyntaxKind::Spread)).then_some(false);
    let field = |name: &str| named.iter().find(|(n, _)| n == name).map(|(_, v)| v);
    OwnPoints {
        center: field("center").map(|v| point(v).value.is_some()).or(spread),
        baseline: field("baseline").map(|v| number(v).is_some()).or(spread),
    }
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

/// A primitive a drawing gains ([`Transaction::graphic_add`]), in the
/// drawing's units, `y` growing upwards.
#[derive(Debug, Clone, PartialEq)]
pub enum NewPrimitive {
    /// `#shape(rect((x, y), (x, y)))`: a rectangle between two corners.
    Rect {
        /// One corner.
        from: [f64; 2],
        /// The opposite corner.
        to: [f64; 2],
    },
    /// `#shape(circle((x, y), r))`: a circle about its centre.
    Circle {
        /// Its centre.
        centre: [f64; 2],
        /// Its radius, more than zero.
        radius: f64,
    },
    /// `#path((x, y), ..)`: a line through two points or more.
    Path {
        /// Its points, in order.
        points: Vec<[f64; 2]>,
    },
    /// `#arrow((x, y), (x, y))`: an arrow from one point to another.
    Arrow {
        /// Where it starts.
        from: [f64; 2],
        /// Where its head is.
        to: [f64; 2],
    },
    /// `#label((x, y))[text]`: text at a point.
    Label {
        /// Where it stands.
        at: [f64; 2],
        /// Its text, written as it reads: what markup would read otherwise
        /// is escaped.
        text: EcoString,
    },
}

impl NewPrimitive {
    /// The call that writes it, without its `#`: `shape(rect((0, 0), (2, 1)))`.
    pub fn call(&self) -> Result<EcoString, EditError> {
        let point = |[x, y]: [f64; 2]| -> Result<EcoString, EditError> {
            check(x, y)?;
            Ok(point_text(x, y))
        };
        Ok(match self {
            Self::Rect { from, to } => {
                eco_format!("shape(rect({}, {}))", point(*from)?, point(*to)?)
            }
            Self::Circle { centre, radius } => {
                if !(radius.is_finite() && *radius > 0.0 && *radius <= MAX_COORDINATE) {
                    return Err(EditError::InvalidValue {
                        field: "radius".into(),
                        message: "a radius is a number more than zero".into(),
                    });
                }
                eco_format!(
                    "shape(circle({}, {}))",
                    point(*centre)?,
                    coordinate(*radius)
                )
            }
            Self::Path { points } => {
                if points.len() < 2 {
                    return Err(EditError::InvalidValue {
                        field: "points".into(),
                        message: "a path goes through two points or more".into(),
                    });
                }
                let points: Vec<EcoString> =
                    points.iter().map(|p| point(*p)).collect::<Result<_, _>>()?;
                eco_format!("path({})", points.join(", "))
            }
            Self::Arrow { from, to } => eco_format!("arrow({}, {})", point(*from)?, point(*to)?),
            Self::Label { at, text } => {
                if text.contains(['\n', '\r']) {
                    return Err(EditError::LineBreakInText);
                }
                let text = if text.trim().is_empty() {
                    "Label"
                } else {
                    text.trim()
                };
                eco_format!("label({})[{}]", point(*at)?, escape(text))
            }
        })
    }
}

/// Text as markup reads it back: every ASCII punctuation character that
/// markup could take for syntax escaped, and the full stop of a number
/// that starts it (`1\. Force`), which would start a numbered item.
fn escape(text: &str) -> EcoString {
    let mut out = EcoString::new();
    for (i, c) in text.char_indices() {
        // `1.` at the start reads as a numbered item.
        let numbered = c == '.' && i > 0 && text[..i].bytes().all(|b| b.is_ascii_digit());
        // `...` reads as an ellipsis.
        let ellipsis = text[i..].starts_with("...");
        if numbered || ellipsis || "\\[]#*_$@<>`~/=-+'\"|".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// The innermost `#draw` call that holds `range`, or that starts after the
/// `#` the range starts at.
fn draw_call<'a>(
    root: &LinkedNode<'a>,
    text: &str,
    range: &Range<usize>,
) -> Option<LinkedNode<'a>> {
    fn inner<'a>(node: &LinkedNode<'a>, range: &Range<usize>) -> Option<LinkedNode<'a>> {
        let r = node.range();
        // A node that ends where the range starts does not hold it.
        if !(r.start <= range.start && range.end <= r.end && range.start < r.end) {
            return None;
        }
        node.children()
            .find_map(|child| inner(&child, range))
            .or_else(|| {
                (node.kind() == SyntaxKind::FuncCall && callee(node).as_deref() == Some("draw"))
                    .then(|| node.clone())
            })
    }
    // At the `#` of a call, the call after it, never a drawing around it.
    if text.as_bytes().get(range.start) == Some(&b'#') {
        let after = range.start + 1..range.end.max(range.start + 1);
        return inner(root, &after);
    }
    inner(root, range)
}

/// The bytes [`Transaction::graphic_delete`] takes away for the primitive
/// whose call is at or around `call`, or why it refuses: an editor asks
/// before it offers the deletion (`folio::graphic`'s `Part::deletable`).
pub fn deleted_range(
    root: &SyntaxNode,
    text: &str,
    call: Range<usize>,
) -> Result<Range<usize>, EditError> {
    check_range(text, &call)?;
    let primitive = primitive(root, call.clone()).ok_or(EditError::NotAPrimitive(call.start))?;
    single(root, primitive.call.start)?;
    let mut range = {
        let root = LinkedNode::new(root);
        let mut node =
            innermost_call(&root, &primitive.call).ok_or(EditError::NotAPrimitive(call.start))?;
        // A body that holds only this call goes with its own call.
        while let Some(markup) = node
            .parent()
            .filter(|p| p.kind() == SyntaxKind::Markup)
            .cloned()
        {
            let alone = markup.children().all(|c| {
                c.range() == node.range()
                    || (c.kind() == SyntaxKind::Hash && c.range().end == node.range().start)
                    || c.kind().is_trivia()
                    || c.kind() == SyntaxKind::Space
                    || (c.kind() == SyntaxKind::Text && c.leaf_text().trim().is_empty())
                    // Its own label, which goes with it.
                    || (c.kind() == SyntaxKind::Label && c.range().start >= node.range().end)
            });
            // Only a call whose one content argument this body is: another
            // (`#alt[..][..]`) may hold other parts.
            let Some(outer) = markup
                .parent()
                .filter(|b| b.kind() == SyntaxKind::ContentBlock)
                .and_then(|block| block.parent())
                .filter(|args| {
                    args.children()
                        .filter(|c| c.kind() == SyntaxKind::ContentBlock)
                        .count()
                        == 1
                })
                .and_then(|args| args.parent())
                .filter(|c| c.kind() == SyntaxKind::FuncCall)
                .cloned()
            else {
                break;
            };
            if !alone || callee(&outer).as_deref() == Some("draw") {
                break;
            }
            node = outer;
        }
        node.range()
    };
    // The body of the drawing it is in, which keeps a part at least.
    let body = {
        let root = LinkedNode::new(root);
        draw_call(&root, text, &(range.start..range.start))
            .and_then(|draw| {
                draw.children()
                    .find(|c| c.kind() == SyntaxKind::Args)
                    .and_then(|args| {
                        args.children()
                            .rfind(|c| c.kind() == SyntaxKind::ContentBlock)
                    })
                    .map(|b| b.range())
            })
            .filter(|b| b.start < range.start && range.end < b.end)
    };
    // Only a part written in a drawing's own body: one a function
    // elsewhere makes is that function's.
    let Some(body) = body else {
        return Err(EditError::InvalidValue {
            field: "call".into(),
            message: "this part is not written in the drawing's body: edit the source instead"
                .into(),
        });
    };
    if range.start > 0 && text.as_bytes()[range.start - 1] == b'#' {
        range.start -= 1;
    }
    // A label after it, `<arrow:1>`, goes with it.
    let after = &text[range.end..];
    let gap = after.len() - after.trim_start_matches([' ', '\t']).len();
    if let Some(rest) = after[gap..].strip_prefix('<')
        && let Some(end) = rest.find('>')
        && rest[..end]
            .chars()
            .all(|c| c.is_alphanumeric() || "_-.:".contains(c))
        && end > 0
    {
        range.end += gap + end + 2;
    }
    // Another part written in the body (a call or a variable shown in
    // its markup, or in the markup of a call around it); text,
    // comments, rules and `#let` draw none.
    fn parts_outside(node: &LinkedNode<'_>, skip: &Range<usize>) -> bool {
        let r = node.range();
        if skip.start <= r.start && r.end <= skip.end || draws_nothing(node.kind()) {
            return false;
        }
        if node.kind() == SyntaxKind::Markup {
            let mut embedded = false;
            for c in node.children() {
                let cr = c.range();
                if embedded
                    && (cr.end <= skip.start || cr.start >= skip.end)
                    && matches!(
                        c.kind(),
                        SyntaxKind::FuncCall | SyntaxKind::Ident | SyntaxKind::FieldAccess
                    )
                {
                    return true;
                }
                embedded = c.kind() == SyntaxKind::Hash;
            }
        }
        node.children().any(|c| parts_outside(&c, skip))
    }
    fn draws_nothing(kind: SyntaxKind) -> bool {
        matches!(
            kind,
            SyntaxKind::LetBinding | SyntaxKind::ScopedRule | SyntaxKind::ModuleImport
        )
    }
    let others = {
        let root = LinkedNode::new(root);
        body_node(&root, &body).is_some_and(|b| parts_outside(&b, &range))
    };
    if !others {
        return Err(EditError::InvalidValue {
            field: "body".into(),
            message: "a drawing keeps one part at least: delete the drawing instead".into(),
        });
    }
    // Its line, where nothing else stands on it.
    let line_start = text[..range.start].rfind('\n').map_or(0, |i| i + 1);
    let line_end = text[range.end..]
        .find('\n')
        .map_or(text.len(), |i| range.end + i + 1);
    if text[line_start..range.start].trim().is_empty()
        && text[range.end..line_end].trim().is_empty()
    {
        range = line_start..line_end;
    }
    Ok(range)
}

/// The content block at exactly `range` under `node`.
fn body_node<'a>(node: &LinkedNode<'a>, range: &Range<usize>) -> Option<LinkedNode<'a>> {
    let r = node.range();
    if r == *range && node.kind() == SyntaxKind::ContentBlock {
        return Some(node.clone());
    }
    if r.start > range.start || r.end < range.end {
        return None;
    }
    node.children().find_map(|c| body_node(&c, range))
}

/// Whether the code at `range` may make more than one element: it is
/// written inside a function, a loop or a `#let` (whose value the file may
/// show twice). A new or deleted part there would change every drawing that
/// code makes, so editors only drag, add and delete parts written once
/// (D-156-3).
pub fn repeats(root: &SyntaxNode, range: Range<usize>) -> bool {
    let root = LinkedNode::new(root);
    let Some(mut node) = root.leaf_at(range.start, Side::After) else {
        return false;
    };
    loop {
        if crate::repeats(&node) {
            return true;
        }
        match node.parent() {
            Some(parent) => node = parent.clone(),
            None => return false,
        }
    }
}

/// Refuses an edit at `at` where code around it may make it more than
/// once ([`repeats`]).
fn single(root: &SyntaxNode, at: usize) -> Result<(), EditError> {
    if repeats(root, at..at) {
        return Err(EditError::InvalidValue {
            field: "draw".into(),
            message: "this drawing is made by a function, loop or `#let`, so a part added or \
                      deleted here would change every drawing it makes: edit the source instead"
                .into(),
        });
    }
    Ok(())
}

/// The indentation of the line `at` is on.
fn indent_at(text: &str, at: usize) -> &str {
    let start = text[..at].rfind('\n').map_or(0, |i| i + 1);
    let line = &text[start..];
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

impl Transaction<'_> {
    /// Sets the own centre of the drawing whose `#draw` call is at or around
    /// `draw`, in its units (`center: (1.5, 0)`, SPEC §7.1). Refused where
    /// the call gives one that is no literal, and for a drawing made more
    /// than once ([`repeats`]).
    pub fn graphic_set_center(
        &mut self,
        draw: Range<usize>,
        x: f64,
        y: f64,
    ) -> Result<(), EditError> {
        check(x, y)?;
        self.set_own_point(draw, "center", |own| own.center, &point_text(x, y))
    }

    /// Sets the own baseline of the drawing whose `#draw` call is at or
    /// around `draw`, a height in its units (`baseline: 0.5`), as
    /// [`Self::graphic_set_center`] sets its centre.
    pub fn graphic_set_baseline(&mut self, draw: Range<usize>, y: f64) -> Result<(), EditError> {
        check(0.0, y)?;
        self.set_own_point(draw, "baseline", |own| own.baseline, &coordinate(y))
    }

    fn set_own_point(
        &mut self,
        draw: Range<usize>,
        field: &str,
        written: impl Fn(OwnPoints) -> Option<bool>,
        value: &str,
    ) -> Result<(), EditError> {
        check_range(self.text(), &draw)?;
        single(self.source().root(), draw.start)?;
        if written(own_points(self.source().root(), self.text(), draw.clone())) == Some(false) {
            return Err(EditError::NotAPoint(draw.start));
        }
        let call = {
            let root = LinkedNode::new(self.source().root());
            draw_call(&root, self.text(), &(draw.start..draw.start))
                .and_then(|node| self.id_of(node.span()))
                .ok_or(EditError::NotADrawing(draw.start))?
        };
        self.set_field(call, field, value)
    }

    /// Writes a new primitive at the end of the body of the `#draw` call
    /// at or around `draw`, on a line of its own at the indentation of the
    /// body's lines. Answers the bytes of its call (without its `#`), as a
    /// part's `call` gives them. Fails with [`EditError::NotADrawing`]
    /// where no `#draw` call with a body is there.
    pub fn graphic_add(
        &mut self,
        draw: Range<usize>,
        primitive: &NewPrimitive,
    ) -> Result<Range<usize>, EditError> {
        check_range(self.text(), &draw)?;
        let call = primitive.call()?;
        single(self.source().root(), draw.start)?;
        let text = self.text();
        let (open, close, own_indent) = {
            let root = LinkedNode::new(self.source().root());
            // By its start: a host's range may run past the call (a label after it).
            let node = draw_call(&root, text, &(draw.start..draw.start))
                .ok_or(EditError::NotADrawing(draw.start))?;
            let body = node
                .children()
                .find(|c| c.kind() == SyntaxKind::Args)
                .and_then(|args| {
                    args.children()
                        .rfind(|c| c.kind() == SyntaxKind::ContentBlock)
                })
                .ok_or(EditError::NotADrawing(draw.start))?;
            // A body whose `]` is missing (being typed) takes nothing.
            if body.children().next_back().map(|c| c.kind()) != Some(SyntaxKind::RightBracket) {
                return Err(EditError::NotADrawing(draw.start));
            }
            let range = body.range();
            (
                range.start,
                range.end - 1,
                indent_at(text, node.range().start).to_owned(),
            )
        };
        let inner = &text[open + 1..close];
        // The body's lines' indentation: its first line's, else two spaces
        // past the call's.
        let indent: String = inner
            .strip_prefix('\n')
            .or_else(|| inner.strip_prefix("\r\n"))
            .and_then(|rest| rest.lines().find(|l| !l.trim().is_empty()))
            .map(|l| l[..l.len() - l.trim_start_matches([' ', '\t']).len()].to_owned())
            .unwrap_or_else(|| format!("{own_indent}  "));
        let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
        let line_start = text[..close].rfind('\n').map_or(0, |i| i + 1);
        let mut edits = Edits::new();
        let at;
        if inner.trim().is_empty() {
            edits.replace(
                open + 1..close,
                eco_format!("{nl}{indent}#{call}{nl}{own_indent}"),
            );
            at = open + 1 + nl.len() + indent.len() + 1;
        } else if line_start > open && text[line_start..close].trim().is_empty() {
            edits.insert(line_start, eco_format!("{indent}#{call}{nl}"));
            at = line_start + indent.len() + 1;
        } else {
            edits.insert(close, eco_format!("{nl}{indent}#{call}{nl}{own_indent}"));
            at = close + nl.len() + indent.len() + 1;
        }
        self.edit_checked(edits)?;
        Ok(at..at + call.len())
    }

    /// Takes away the primitive whose call is at or around `call`, with its
    /// `#` and a label after it; with its line where nothing else stands on
    /// it, and with each call around it inside the drawing whose body then
    /// shows nothing (`#only("2-")[#arrow(..)]`). A drawing's last part is
    /// refused ([`EditError::InvalidValue`]), as a drawing with no part has
    /// no box to edit on the page.
    pub fn graphic_delete(&mut self, call: Range<usize>) -> Result<(), EditError> {
        let range = deleted_range(self.source().root(), self.text(), call)?;
        let mut edits = Edits::new();
        edits.delete(range);
        self.edit_checked(edits).map(|_| ())
    }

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
        self.edit_checked(edits).map(|_| ())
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
        self.edit_checked(edits).map(|_| ())
    }
}
