//! The graphic primitives in content (SPEC §9.1): the geometry functions
//! (`rect`, `circle`, `ellipse`, `polygon`, `polyline`), the arguments of
//! primitive calls spread into their fields, and the checks of their
//! points.
//!
//! Geometry is content (§9.5): a shape's geometry and points are fields
//! like any other, so a query lists them and an editor can write them
//! back (§9.6). `#shape(rect((0, 0), (3, 1.5)))` and
//! `#shape(geometry: "rect", points: ((0, 0), (3, 1.5)))` make the same
//! instance.

use ecow::{EcoString, eco_format};
use folio_component::QualifiedName;
use folio_syntax::Span;

use super::error::{EvalError, EvalResult, Stop, StrResult, bail};
use super::library::native as native_value;
use super::ops::a_type;
use super::value::{Arg, Args, Array, Dict, Value};
use super::vm::Vm;

/// The geometry functions, for a name no binding, global or element
/// takes, as the track functions are: so that a document's own `rect` or
/// `line` keeps its meaning.
pub(super) fn geometry_function(name: &str) -> Option<Value> {
    Some(match name {
        "rect" => native_value("rect", rect),
        "circle" => native_value("circle", circle),
        "ellipse" => native_value("ellipse", ellipse),
        "polygon" => native_value("polygon", polygon),
        "polyline" => native_value("polyline", polyline),
        _ => return None,
    })
}

/// The value a geometry function gives for `args`, for a render template,
/// whose values no script evaluates (SPEC §5.3); `None` for a name that is
/// no geometry function. Arguments it leaves are an error, as in content.
pub(crate) fn geometry_value(name: &str, mut args: Args) -> Option<Result<Value, EvalError>> {
    let span = args.span;
    let value = match name {
        "rect" => rect_of(&mut args),
        "circle" => circle_of(&mut args),
        "ellipse" => ellipse_of(&mut args),
        "polygon" => polygon_of(&mut args),
        "polyline" => polyline_of(&mut args),
        _ => return None,
    };
    Some(
        value
            .and_then(|value| {
                args.finish()?;
                Ok(value)
            })
            .map_err(|stop| plain(stop, span)),
    )
}

/// The error a geometry function or a primitive's check stops with: they
/// read no file and no variant, so it is always an error of their own.
fn plain(stop: Stop, span: Span) -> EvalError {
    match stop {
        Stop::Error(error) => *error,
        Stop::Reported | Stop::NeedsVariant => EvalError::new(span, "this value cannot be drawn"),
    }
}

/// The largest coordinate, radius or value a drawing takes, in its units.
const MAX_COORDINATE: f64 = 1.0e6;

/// Whether an element is a built-in graphic primitive.
pub(crate) fn is_primitive(name: &QualifiedName) -> bool {
    name.namespace.is_none() && crate::model::GRAPHIC_PRIMITIVES.contains(&name.name.as_str())
}

/// `rect((0, 0), (3, 1.5))`: a rectangle between two opposite corners.
fn rect(_: &mut Vm<'_>, args: &mut Args) -> EvalResult<Value> {
    rect_of(args)
}

fn rect_of(args: &mut Args) -> EvalResult<Value> {
    let points = take_points(args, Some(2), "two corners")?;
    Ok(geometry("rect", points, None))
}

/// `circle((0, 0), 1)`: a circle by its centre and radius.
fn circle(_: &mut Vm<'_>, args: &mut Args) -> EvalResult<Value> {
    circle_of(args)
}

fn circle_of(args: &mut Args) -> EvalResult<Value> {
    let center = take_points(args, Some(1), "a centre")?;
    let radius = take_number(args, "a radius")?;
    Ok(geometry("circle", center, Some(("radius", radius))))
}

/// `ellipse((0, 0), 2, 1)`: an ellipse by its centre and its radii along
/// `x` and `y`.
fn ellipse(_: &mut Vm<'_>, args: &mut Args) -> EvalResult<Value> {
    ellipse_of(args)
}

fn ellipse_of(args: &mut Args) -> EvalResult<Value> {
    let center = take_points(args, Some(1), "a centre")?;
    let rx = take_number(args, "a radius along x")?;
    let ry = take_number(args, "a radius along y")?;
    let radii: Array = [rx, ry].into_iter().collect();
    Ok(geometry(
        "ellipse",
        center,
        Some(("radii", Value::Array(radii))),
    ))
}

/// `polygon((0, 0), (1, 0), (0, 1))`: a closed polygon by its corners.
fn polygon(_: &mut Vm<'_>, args: &mut Args) -> EvalResult<Value> {
    polygon_of(args)
}

fn polygon_of(args: &mut Args) -> EvalResult<Value> {
    let points = take_points(args, None, "three corners or more")?;
    if points.as_slice().len() < 3 {
        bail!(args.span, "a polygon needs three corners or more");
    }
    Ok(geometry("polygon", points, None))
}

/// `polyline((0, 0), (1, 1), (2, 0))`: an open line through its points.
fn polyline(_: &mut Vm<'_>, args: &mut Args) -> EvalResult<Value> {
    polyline_of(args)
}

fn polyline_of(args: &mut Args) -> EvalResult<Value> {
    let points = take_points(args, None, "two points or more")?;
    if points.as_slice().len() < 2 {
        bail!(args.span, "a polyline needs two points or more");
    }
    Ok(geometry("polyline", points, None))
}

/// The value a geometry function gives: the fields of a shape.
fn geometry(kind: &str, points: Array, extra: Option<(&str, Value)>) -> Value {
    let mut dict = Dict::new();
    dict.insert("geometry".into(), Value::Str(kind.into()));
    dict.insert("points".into(), Value::Array(points));
    if let Some((key, value)) = extra {
        dict.insert(key.into(), value);
    }
    Value::Dict(dict)
}

/// The positional arguments that are points, from the front: `count` of
/// them, or all of them.
fn take_points(args: &mut Args, count: Option<usize>, what: &str) -> EvalResult<Array> {
    let mut out = Array::new();
    while count.is_none_or(|n| out.as_slice().len() < n) {
        let Some(at) = args
            .items
            .iter()
            .position(|arg| arg.name.is_none() && (count.is_some() || is_point(&arg.value)))
        else {
            break;
        };
        let arg = args.items.remove(at);
        out.push(point(arg.value).map_err(|e| EvalError::new(arg.span, e))?);
    }
    if count.is_some_and(|n| out.as_slice().len() < n) {
        bail!(args.span, "missing argument: {what}");
    }
    Ok(out)
}

fn take_number(args: &mut Args, what: &str) -> EvalResult<Value> {
    let Some(at) = args.items.iter().position(|arg| arg.name.is_none()) else {
        bail!(args.span, "missing argument: {what}");
    };
    let arg = args.items.remove(at);
    match arg.value {
        Value::Int(_) | Value::Float(_) => Ok(arg.value),
        other => bail!(
            arg.span,
            "expected a number for {what}, found {}",
            a_type(other.type_name())
        ),
    }
}

/// Whether a value is a point: an array of two numbers.
fn is_point(value: &Value) -> bool {
    matches!(value, Value::Array(items)
        if items.as_slice().len() == 2
            && items.as_slice().iter().all(|v| matches!(v, Value::Int(_) | Value::Float(_))))
}

/// A point, checked: an array of two numbers.
fn point(value: Value) -> StrResult<Value> {
    if is_point(&value) {
        return Ok(value);
    }
    Err(match &value {
        Value::Array(items) => eco_format!(
            "a point is an array of two numbers, `(x, y)`, not of {} items",
            items.as_slice().len()
        ),
        other => eco_format!(
            "expected a point, `(x, y)`, found {}",
            a_type(other.type_name())
        ),
    })
}

impl Vm<'_> {
    /// The arguments of a primitive call with its geometry spread into
    /// fields ([`spread`]).
    pub(super) fn graphic_args(&mut self, name: &QualifiedName, args: Args) -> EvalResult<Args> {
        Ok(spread(name, args))
    }
}

/// The arguments of a primitive call with its geometry spread into fields:
/// a geometry function's value given to `shape` by position becomes its
/// `geometry`, `points` and radii, and the points given by position to
/// `path`, `arrow`, `axis` and `grid-paper` become their `points`.
fn spread(name: &QualifiedName, args: Args) -> Args {
    {
        let mut items: Vec<Arg> = args.items.iter().cloned().collect();
        match name.name.as_str() {
            "shape" => {
                if let Some(at) = items.iter().position(|arg| arg.name.is_none())
                    && let Value::Dict(dict) = &items[at].value
                    && dict.get("geometry").is_some()
                {
                    let arg = items.remove(at);
                    let Value::Dict(dict) = arg.value else {
                        unreachable!("checked above")
                    };
                    for (key, value) in dict.iter() {
                        items.insert(
                            at,
                            Arg {
                                span: arg.span,
                                name: Some(key.clone()),
                                scope: None,
                                value: value.clone(),
                                spelling: None,
                            },
                        );
                    }
                }
            }
            "path" | "arrow" | "axis" | "grid-paper" => {
                let given: Vec<usize> = items
                    .iter()
                    .enumerate()
                    .filter(|(_, arg)| arg.name.is_none() && is_point(&arg.value))
                    .map(|(i, _)| i)
                    .collect();
                if let Some(&first) = given.first() {
                    let span = items[first].span;
                    let points: Array = given.iter().map(|&i| items[i].value.clone()).collect();
                    for &i in given.iter().rev() {
                        items.remove(i);
                    }
                    items.insert(
                        first,
                        Arg {
                            span,
                            name: Some("points".into()),
                            scope: None,
                            value: Value::Array(points),
                            spelling: None,
                        },
                    );
                }
            }
            _ => {}
        }
        Args::new(args.span, items.into_iter().collect())
    }
}

/// The fields of a graphic primitive that a render template calls (SPEC
/// §5.3), from its arguments, which the template's values already are:
/// spread as content's are, checked against the primitive's schema, in its
/// canonical order, and checked as a drawing's primitives are. `class` and
/// the template's own arguments are not among them.
pub(crate) fn template_fields(name: &QualifiedName, args: Args) -> Result<Dict, EvalError> {
    let span = args.span;
    fields_of(name, args).map_err(|stop| plain(stop, span))
}

fn fields_of(name: &QualifiedName, args: Args) -> EvalResult<Dict> {
    let schema = &crate::model::builtin(name.name.as_str())
        .expect("a graphic primitive is a built-in element")
        .schema;
    let span = args.span;
    let args = spread(name, args);
    let mut fields = Dict::new();
    for arg in args.items.iter() {
        let Some(key) = &arg.name else {
            bail!(arg.span, "`{}` takes no more values by position", name.name);
        };
        let Some(decl) = schema
            .fields
            .iter()
            .find(|decl| decl.name.as_str() == key.as_str())
        else {
            bail!(arg.span, "`{}` has no argument `{key}`", name.name);
        };
        if fields.get(key).is_some() {
            bail!(arg.span, "`{key}` is given twice");
        }
        let value = super::element::coerce(&decl.ty, arg.value.clone(), arg.span)
            .map_err(|message| EvalError::new(arg.span, message))?;
        fields.insert(key.clone(), value);
    }
    for decl in &schema.fields {
        if decl.default.is_none() && fields.get(decl.name.as_str()).is_none() {
            bail!(span, "`{}` needs `{}`", name.name, decl.name);
        }
    }
    let fields = super::element::canonical_fields(schema, fields);
    check(name, &fields, span, false)?;
    Ok(fields)
}

/// How many times its size a point of an image may be from its edge.
const MAX_SHARE: f64 = 10.0;

/// Checks the `center` and `baseline` of an `image` or `icon` (SPEC §7.1,
/// D-965-3): shares of its width from the left and of its height from the
/// top, up to [`MAX_SHARE`] of them outside it.
pub(super) fn check_image_points(fields: &Dict, span: Span) -> EvalResult<()> {
    let share = |v: &Value| matches!(v, Value::Ratio(r) if r.get().abs() <= MAX_SHARE);
    match fields.get("center") {
        None | Some(Value::None) => {}
        Some(Value::Array(xy)) if xy.as_slice().len() == 2 && xy.as_slice().iter().all(share) => {}
        Some(_) => {
            return Err(EvalError::new(
                span,
                "an image's `center` is two shares of it, from its left and from its top, \
                 within ±1,000%",
            )
            .with_hint("write it as `center: (35%, 50%)`")
            .into());
        }
    }
    match fields.get("baseline") {
        None | Some(Value::None) => Ok(()),
        Some(v) if share(v) => Ok(()),
        Some(_) => Err(EvalError::new(
            span,
            "an image's `baseline` is a share of its height, from its top, within ±1,000%",
        )
        .with_hint("write it as `baseline: 80%`")
        .into()),
    }
}

/// Checks the points of a primitive's fields: each a pair of numbers,
/// and as many as its geometry needs.
/// `unbounded` lifts the bound on coordinates for primitives a generator
/// drew, in the units of its data.
pub(super) fn check(
    name: &QualifiedName,
    fields: &Dict,
    span: Span,
    unbounded: bool,
) -> EvalResult<()> {
    let points: &[Value] = match fields.get("points") {
        Some(Value::Array(points)) => points.as_slice(),
        _ => &[],
    };
    for p in points {
        if let Err(message) = point(p.clone()) {
            bail!(span, "{message}");
        }
    }
    // A drawing's own centre (SPEC §7.1).
    if let Some(center) = fields.get("center").filter(|c| **c != Value::None)
        && let Err(message) = point(center.clone())
    {
        bail!(span, "`center`: {message}");
    }
    // Coordinates within the range lengths have (SPEC §5.1), so that a
    // drawing's geometry stays finite on the page.
    let numbers = points
        .iter()
        .chain(fields.get("at"))
        .chain(fields.get("center"))
        .flat_map(|p| match p {
            Value::Array(xy) => xy.as_slice().to_vec(),
            _ => Vec::new(),
        })
        .chain(
            ["radius", "step", "baseline"]
                .iter()
                .filter_map(|k| fields.get(k).cloned()),
        )
        .chain(
            ["radii", "range", "ticks", "minor"]
                .iter()
                .flat_map(|k| match fields.get(k) {
                    Some(Value::Array(items)) => items.as_slice().to_vec(),
                    _ => Vec::new(),
                }),
        );
    let bound = if unbounded { f64::MAX } else { MAX_COORDINATE };
    for n in numbers {
        if number(&n).is_some_and(|n| !n.is_finite() || n.abs() > bound) {
            bail!(
                span,
                "a drawing's coordinates and sizes lie within ±1,000,000 of its units"
            );
        }
    }
    if let Some(Value::Length(unit)) = fields.get("unit") {
        let (abs, em, rem) = (unit.abs.to_pt(), unit.em.get(), unit.rem.get());
        if abs < 0.0
            || em < 0.0
            || rem < 0.0
            || (abs == 0.0 && em == 0.0 && rem == 0.0)
            || abs > 1000.0
            || em > 100.0
            || rem > 100.0
        {
            bail!(
                span,
                "a drawing's `unit` is a positive length of at most 1000pt, such as `1cm`"
            );
        }
    }
    let n = points.len();
    let need: Option<(bool, EcoString)> = match name.name.as_str() {
        "arrow" => Some((n >= 2, "two points or more".into())),
        // A path of one point shows its symbol.
        "path" => Some((n >= 1, "one point or more".into())),
        "axis" => Some((n == 2, "two points, its ends".into())),
        "grid-paper" => Some((n == 2, "two points, opposite corners".into())),
        "shape" => match fields.get("geometry") {
            Some(Value::Str(kind)) => match kind.as_str() {
                "rect" => Some((n == 2, "two corners".into())),
                "circle" => {
                    if !matches!(fields.get("radius"), Some(Value::Int(_) | Value::Float(_))) {
                        bail!(span, "a circle needs a `radius`");
                    }
                    Some((n == 1, "one point, its centre".into()))
                }
                "ellipse" => {
                    let radii = match fields.get("radii") {
                        Some(Value::Array(r)) => r.as_slice().len(),
                        _ => 0,
                    };
                    if radii != 2 {
                        bail!(span, "an ellipse needs `radii`: its radii along x and y");
                    }
                    Some((n == 1, "one point, its centre".into()))
                }
                "polygon" => Some((n >= 3, "three corners or more".into())),
                _ => Some((n >= 2, "two points or more".into())),
            },
            _ => None,
        },
        "label" => {
            if let Some(Value::Array(at)) = fields.get("at")
                && let Err(message) = point(Value::Array(at.clone()))
            {
                bail!(span, "{message}");
            }
            None
        }
        _ => None,
    };
    if let Some((false, what)) = need {
        let kind = match (name.name.as_str(), fields.get("geometry")) {
            ("shape", Some(Value::Str(kind))) => EcoString::from(kind.as_str()),
            (other, _) => other.into(),
        };
        let article = if kind.starts_with(['a', 'e', 'i', 'o', 'u']) {
            "an"
        } else {
            "a"
        };
        bail!(span, "{article} {kind} needs {what}, not {n}");
    }
    if let Some(Value::Array(range)) = fields.get("range")
        && range.as_slice().len() != 2
    {
        bail!(
            span,
            "an axis's `range` is its two end values, such as `(0, 10)`"
        );
    }
    if let Some(step) = fields.get("step")
        && number(step) == Some(0.0)
    {
        bail!(span, "an axis's `step` must not be zero");
    }
    Ok(())
}

/// A number's value, from an integer or a float.
pub(crate) fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Int(n) => Some(*n as f64),
        Value::Float(x) => Some(x.get()),
        _ => None,
    }
}
