//! Stylesheet values (SPEC §5.1, Appendix A): evaluating the value of a
//! declaration or token with the shared expression language, and computing
//! it for an element.
//!
//! A value is evaluated once per build, into a [`Declared`] value: numbers,
//! lengths, colours and strings as the evaluator makes them, with the
//! operators and standard library of scripts (`$body-size * 1.2`,
//! `rgb("1f5fa8")`, `calc.max(..)`). Two things differ from scripts, because
//! stylesheets have no variables: a bare word is a keyword (`outer`,
//! `solid`), and a call of a name that is not a function of the standard
//! library is a keyword with arguments (`wipe(from-left)`). Tokens (`$accent`)
//! are looked up in the build's token table.
//!
//! Lengths relative to the font size stay relative until the value is
//! computed for an element ([`compute`]), so `1.2em` follows the element's
//! own font size.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{Abs, Name, PropertyType, QualifiedName, Ratio, Scalar, Value};
use folio_syntax::ast::{self, AstNode};
use folio_syntax::{Span, SyntaxNode};

use super::props::Property;
use super::rules::Origin;
use crate::db::{Db, Project};
use crate::diag;
use crate::eval::{self, Arg, Args, EvalError, Func, ops};
use crate::layout::FILL;
use crate::layout::MAX_ANSWER_SCALE;
use crate::project::ProjectPath;

/// A value as a stylesheet declares it, before it is computed for an
/// element.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub enum Declared {
    /// A value of the expression language.
    Value(eval::Value),
    /// A bare word: `outer`, `solid`.
    Keyword(Name),
    /// A keyword with arguments: `wipe(from-left)`.
    Call(Name, EcoVec<Declared>),
    /// Several items, separated by spaces or commas:
    /// `3mm 4mm`, `"Source Serif 4", "Noto Serif"`.
    List(EcoVec<Declared>),
}

/// The font sizes relative lengths are computed at: the element's, which
/// `em` is, and the root's, which `rem` is (SPEC §4.4, D-1635-1).
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub struct Sizes {
    /// The element's font size.
    pub font: Abs,
    /// The root font size.
    pub root: Abs,
}

impl Sizes {
    /// The sizes of a root, whose font size is the root size too.
    pub fn root(size: Abs) -> Self {
        Self {
            font: size,
            root: size,
        }
    }
}

/// Computes a declared value for an element with a font size, which is
/// the root size too: lengths become absolute, and the result is plain
/// data. [`compute_sized`] takes the root size apart.
pub fn compute(value: &Declared, font_size: Abs) -> Result<Value, EcoString> {
    compute_sized(value, Sizes::root(font_size))
}

/// Computes a declared value for an element at its font sizes: lengths
/// become absolute, and the result is plain data.
pub fn compute_sized(value: &Declared, sizes: Sizes) -> Result<Value, EcoString> {
    Ok(match value {
        // A value nested deeper than any property reads is refused before
        // it is walked: content's values share their parts, so `a = (a,
        // a)` forty times is a value of 2^40 items in a few lines (#491).
        // Every value caches its depth, so this takes constant time.
        Declared::Value(value) if value.depth() > MAX_NESTING => {
            return Err(eco_format!(
                "a property value nests lists, dictionaries and calls at most \
                 {MAX_NESTING} deep"
            ));
        }
        Declared::Value(value) => plain(value, sizes)?,
        Declared::Keyword(word) => Value::Keyword(word.clone()),
        Declared::Call(name, args) => Value::Call(
            name.clone(),
            args.iter()
                .map(|a| compute_sized(a, sizes))
                .collect::<Result<_, _>>()?,
        ),
        Declared::List(items) => Value::Array(
            items
                .iter()
                .map(|a| compute_sized(a, sizes))
                .collect::<Result<_, _>>()?,
        ),
    })
}

/// How deeply a property value may nest lists, dictionaries and keyword
/// calls, as [`eval::Value::depth`] counts it: a list of `repeat(..)` of
/// `minmax(..)`, such as the `column-tracks` value `(repeat(2, minmax(2cm,
/// 1fr)), 1fr)`, nests three deep, the deepest value a property reads.
const MAX_NESTING: u32 = 3;

/// A value of the evaluator as plain data.
fn plain(value: &eval::Value, sizes: Sizes) -> Result<Value, EcoString> {
    use eval::Value as V;
    Ok(match value {
        V::None => Value::None,
        V::Auto => Value::Auto,
        V::Bool(v) => Value::Bool(*v),
        V::Int(v) => Value::Int(*v),
        V::Float(v) => Value::Number(Scalar::new(finite(v.get(), "number")?)),
        // Added as floats, so that a sum that is not a number (`inf - inf`)
        // is not first made zero, as a length makes it.
        V::Length(length) => Value::Length(Abs::pt(bounded(finite(
            length.abs.to_pt()
                + length.em.get() * sizes.font.to_pt()
                + length.rem.get() * sizes.root.to_pt(),
            "length",
        )?)?)),
        V::Angle(angle) => Value::Angle(Scalar::new(finite(angle.0.get(), "angle")?)),
        V::Ratio(ratio) => Value::Ratio(Ratio::new(finite(ratio.get(), "ratio")?)),
        V::Fraction(fr) => Value::Fraction(Scalar::new(finite(fr.0.get(), "fraction")?)),
        V::Duration(d) => Value::Duration(Scalar::new(finite(d.0.get(), "duration")?)),
        V::Color(color) => Value::Color(*color),
        V::Str(text) => Value::Str(text.clone()),
        V::Array(items) => Value::Array(
            items
                .iter()
                .map(|v| plain(v, sizes))
                .collect::<Result<_, _>>()?,
        ),
        V::Dict(dict) => {
            let mut pairs = EcoVec::new();
            for (key, v) in dict.iter() {
                let Some(name) = Name::new(key) else {
                    return Err(eco_format!(
                        "the key {key:?} is not a name, so it cannot be part of a property value"
                    ));
                };
                pairs.push((name, plain(v, sizes)?));
            }
            Value::Dict(pairs)
        }
        // A keyword call from content, as a stylesheet writes it:
        // `minmax(2cm, 1fr)` in a `column-tracks` hint (SPEC §7.4).
        V::Call(name, args) => Value::Call(
            name.clone(),
            args.iter()
                .map(|v| plain(v, sizes))
                .collect::<Result<_, _>>()?,
        ),
        // Resolved only as a whole value or an item of a list (SPEC §5.4).
        V::Token(name) => {
            return Err(eco_format!(
                "`tok.{name}` can be a whole value or an item of a list only, not nested deeper"
            ));
        }
        other => {
            return Err(eco_format!(
                "{} cannot be a property value",
                ops::a_type(other.type_name())
            ));
        }
    })
}

/// A number of a property value, if it is finite: an infinite length or
/// number, such as `1e308pt * 10`, would reach layout and the PDF writer
/// (SPEC §14.2). A declaration whose value is not finite is an error where
/// the stylesheet declares it. Lengths are also [`bounded`], which is what
/// leaves out a value that is too long only at an element's font size.
fn finite(value: f64, what: &str) -> Result<f64, EcoString> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(eco_format!("this {what} is not finite"))
    }
}

/// The longest length a property value may have, in points: 1,000,000pt,
/// about 350 m (SPEC §5.1). It is far beyond any page, so no realistic
/// document reaches it, and wider than PDF's page limit, so it does not
/// tie the other targets to PDF's; within it, nothing layout computes from lengths, products of two
/// included, can overflow.
const MAX_LENGTH: f64 = 1_000_000.0;

/// A length in points, if it is within [`MAX_LENGTH`]. Like a value that is
/// not finite, a longer length is an error where the stylesheet declares
/// it, and is left out where it is longer only at an element's font size.
fn bounded(pt: f64) -> Result<f64, EcoString> {
    if pt.abs() <= MAX_LENGTH {
        Ok(pt)
    } else {
        Err(eco_format!(
            "this length is beyond ±{MAX_LENGTH}pt (about 350 m), the limit of a length"
        ))
    }
}

/// The number a computed value holds, for a property whose type takes a
/// number: an integer is a number too, so `space-scale: 2` reads as
/// `space-scale: 2.0` does. `None` for a value of another kind.
pub(crate) fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(n) => Some(n.get()),
        // Integers within 2^53 are exact as floats; a larger one is a
        // number as far as a float can say.
        Value::Int(n) => Some(*n as f64),
        _ => None,
    }
}

/// The factor a computed value holds, for a property that takes a ratio or
/// a number: `50%` and `0.5` are the same. `None` for a value of another
/// kind.
pub(crate) fn scale(value: &Value) -> Option<f64> {
    match value {
        Value::Ratio(r) => Some(r.get()),
        value => number(value),
    }
}

/// Coerces a computed value to a property's type where it is written in
/// another form: a zero without a unit is a length (`indent: 0`), and a
/// single item of a property that takes a list is a list of one
/// (`font: "Source Serif 4"`). With `content`, a string is also a keyword:
/// content writes hints such as `placement: wrap` as strings (SPEC §4.2),
/// while stylesheets write keywords bare.
pub fn coerce(value: Value, ty: &PropertyType, content: bool) -> Value {
    if ty.accepts(&value) {
        return value;
    }
    let mut candidates = Vec::new();
    match &value {
        Value::Int(0) => candidates.push(Value::Length(Abs::zero())),
        Value::Number(n) if n.get() == 0.0 => candidates.push(Value::Length(Abs::zero())),
        Value::Str(text) if content => {
            if let Some(word) = Name::new(text) {
                candidates.push(Value::Keyword(word));
            }
        }
        _ => {}
    }
    if !matches!(value, Value::Array(_)) {
        let single = candidates.first().cloned().unwrap_or_else(|| value.clone());
        candidates.push(Value::Array(EcoVec::from([value.clone()])));
        candidates.push(Value::Array(EcoVec::from([single])));
    }
    candidates
        .into_iter()
        .find(|c| ty.accepts(c))
        .unwrap_or(value)
}

/// Checks a declared value against a property's type, computed at a
/// nominal font size: only the kind of a length matters. `content` says
/// whether the value comes from content (see [`coerce`]).
pub(super) fn check(
    value: &Declared,
    ty: &PropertyType,
    content: bool,
) -> Result<Value, EcoString> {
    let computed = coerce(compute(value, Abs::pt(10.0))?, ty, content);
    if ty.accepts(&computed) {
        Ok(computed)
    } else if content
        && let Value::Str(text) = &computed
        && Name::new(text).is_some()
        && takes_keywords(ty)
    {
        // Content writes a keyword as a string (SPEC §4.2): this one is not
        // one of the type's.
        Err(eco_format!(
            "expected {ty}, found {text:?}, which is not one of its keywords"
        ))
    } else {
        let found = describe(&computed);
        // The slips of a first stylesheet, each with what to write (#600):
        // a colour by its name, and a length without its unit.
        let color = Value::Color(folio_component::Color::BLACK);
        let length = Value::Length(Abs::pt(1.0));
        let hint = match &computed {
            Value::Keyword(_) if ty.accepts(&color) => {
                "; write a colour as `#hex`, such as `#1f5fa8`, or `rgb(..)`"
            }
            Value::Int(_) | Value::Number(_) if ty.accepts(&length) => {
                "; add a unit, such as `12pt`, `1em` or `5mm`"
            }
            _ => "",
        };
        Err(eco_format!("expected {ty}, found {found}{hint}"))
    }
}

/// Whether a type takes keywords, which content writes as strings.
fn takes_keywords(ty: &PropertyType) -> bool {
    match ty {
        PropertyType::Keyword(_) | PropertyType::Auto | PropertyType::None => true,
        PropertyType::AnyOf(types) => types.iter().any(takes_keywords),
        PropertyType::List(item) => takes_keywords(item),
        _ => false,
    }
}

/// Checks a declared value against its property: its type ([`check`]),
/// then the range and form the property's readers need (SPEC §5.1), so a
/// value that would draw garbage is an error at the declaration.
pub(super) fn check_property(
    value: &Declared,
    property: &Property,
    content: bool,
) -> Result<Value, EcoString> {
    let computed = check(value, &property.ty, content)?;
    if property.name.namespace.is_none()
        && let Some(message) = out_of_range(property.name.name.as_str(), value, &computed, content)
    {
        return Err(message);
    }
    Ok(computed)
}

/// Checks the length of a template's `space(..)` (SPEC §5.3): a length
/// within the limit of lengths that is not negative at any font size.
pub(super) fn check_space(value: &Declared) -> Result<Value, EcoString> {
    let computed = check(value, &PropertyType::Length, false)?;
    match signs(value, &computed) {
        Some((abs, em)) if abs < 0.0 || em < 0.0 => {
            Err("a space must not be negative, whatever the size of the font".into())
        }
        _ => Ok(computed),
    }
}

/// Checks the border of a template's `rule(..)` (SPEC §5.3), as
/// `border-top` takes it.
pub(super) fn check_rule(value: &Declared) -> Result<Value, EcoString> {
    let computed = check(value, &PropertyType::Any, false)?;
    match border("border-top", value, &computed, false) {
        Some(message) => Err(message),
        None => Ok(computed),
    }
}

/// Checks the `width` of a template's `image(..)` (SPEC §5.3) as the
/// property takes it.
pub(super) fn check_width(value: &Declared) -> Result<Value, EcoString> {
    check_property(value, super::props::builtin_property("width"), false)
}

/// A warning about a value its property's readers can use, but not as
/// written: a `lang` whose language is not an ISO 639 code (D-591-1).
pub(super) fn warning(property: &Property, computed: &Value) -> Option<EcoString> {
    match (
        property.name.namespace.is_none(),
        property.name.name.as_str(),
        computed,
    ) {
        (true, "lang", Value::Str(tag)) => crate::locale::unknown_language(tag),
        _ => None,
    }
}

/// The border styles layout draws (`layout::master::stroke`).
const BORDER_STYLES: [&str; 5] = ["solid", "dashed", "dotted", "none", "hidden"];

/// The sign of a length wherever it applies: its absolute and relative
/// parts apart, since an em is the size of the element's font and a rem
/// the root's, which differ between elements. The relative part is the
/// lower of `em` and `rem` where one is negative, else the higher, so that
/// it is negative where either is and zero only where both are. `None` for
/// a value that is not a length.
fn signs(declared: &Declared, computed: &Value) -> Option<(f64, f64)> {
    match declared {
        Declared::Value(eval::Value::Length(l)) => {
            let (em, rem) = (l.em.get(), l.rem.get());
            let relative = if em < 0.0 || rem < 0.0 {
                em.min(rem)
            } else {
                em.max(rem)
            };
            Some((l.abs.to_pt(), relative))
        }
        _ => match computed {
            Value::Length(l) => Some((l.to_pt(), 0.0)),
            _ => None,
        },
    }
}

/// Whether a value holds a length relative to a font size.
fn relative(declared: &Declared) -> bool {
    fn value(v: &eval::Value) -> bool {
        match v {
            eval::Value::Length(l) => l.em.get() != 0.0 || l.rem.get() != 0.0,
            eval::Value::Array(items) => items.iter().any(value),
            _ => false,
        }
    }
    match declared {
        Declared::Value(v) => value(v),
        Declared::List(items) => items.iter().any(relative),
        _ => false,
    }
}

/// The signs of each length of a value that is a length or a list of
/// them, as [`signs`] gives them: the items as written where the value
/// is a list.
fn lengths<'a>(
    declared: &'a Declared,
    computed: &'a Value,
) -> impl Iterator<Item = (f64, f64)> + 'a {
    let items: &[Value] = match computed {
        Value::Array(items) => items,
        single => std::slice::from_ref(single),
    };
    items.iter().enumerate().filter_map(move |(i, item)| {
        let written = match declared {
            Declared::List(list) => list.get(i).cloned(),
            // Content writes a list as an array.
            Declared::Value(eval::Value::Array(list)) => list.get(i).cloned().map(Declared::Value),
            single if items.len() == 1 => Some(single.clone()),
            _ => None,
        };
        match written {
            Some(written) => signs(&written, item),
            None => match item {
                Value::Length(l) => Some((l.to_pt(), 0.0)),
                _ => None,
            },
        }
    })
}

/// Checks a `margin-column` (SPEC §7.6): `none`, or a side (`outer` or
/// `inner`), `width` and a length, and optionally `gap` and a length.
fn margin_column(computed: &Value) -> Option<EcoString> {
    fn flat<'v>(value: &'v Value, out: &mut Vec<&'v Value>) {
        match value {
            Value::Array(items) => items.iter().for_each(|v| flat(v, out)),
            v => out.push(v),
        }
    }
    if matches!(computed, Value::None) {
        return None;
    }
    let mut items = Vec::new();
    flat(computed, &mut items);
    let mut width = false;
    let mut i = 0;
    while i < items.len() {
        match items[i] {
            Value::Keyword(k) if matches!(k.as_str(), "outer" | "inner") => {}
            Value::Keyword(k) if matches!(k.as_str(), "width" | "gap") => match items.get(i + 1) {
                Some(Value::Length(l)) if *l >= Abs::zero() => {
                    width |= k.as_str() == "width" && *l > Abs::zero();
                    i += 1;
                }
                _ => {
                    return Some(eco_format!(
                        "`{k}` in a `margin-column` is followed by a length that is not negative"
                    ));
                }
            },
            _ => {
                return Some(
                    "a `margin-column` is `none`, or a side, `outer` or `inner`, then `width` \
                     and a length, and optionally `gap` and a length"
                        .into(),
                );
            }
        }
        i += 1;
    }
    (!width).then(|| "a `margin-column` needs `width` and a positive length".into())
}

/// What is wrong with a value of the built-in property `name` that its
/// type accepts, if anything: `declared` as written, `computed` at a
/// nominal font size.
fn out_of_range(
    name: &str,
    declared: &Declared,
    computed: &Value,
    content: bool,
) -> Option<EcoString> {
    match name {
        "margin-column" => margin_column(computed),
        // Positive at every font size: no part is negative and one is not
        // zero, so `1em - 8pt`, negative under a small font, is refused.
        "font-size" => match signs(declared, computed) {
            Some((abs, em)) if abs < 0.0 || em < 0.0 || (abs == 0.0 && em == 0.0) => {
                Some("a font size must be positive, whatever the size of the font around it".into())
            }
            _ => None,
        },
        "leading" => match signs(declared, computed) {
            Some((abs, em)) if abs < 0.0 || em < 0.0 => {
                Some("the leading must not be negative, whatever the size of the font".into())
            }
            _ => None,
        },
        "line-height" => {
            let positive = match signs(declared, computed) {
                Some((abs, em)) => abs >= 0.0 && em >= 0.0 && (abs > 0.0 || em > 0.0),
                None => number(computed).is_none_or(|n| n > 0.0),
            };
            (!positive).then(|| {
                "a line height must be positive, whatever the size of the font".into()
            })
        }
        "widows" | "orphans" => match computed {
            Value::Int(n) if *n < 0 => Some(eco_format!(
                "`{name}` counts lines and must not be negative"
            )),
            _ => None,
        },
        // SPEC §11.3 (D-1640-1): an area's name is any name.
        "slide-area" => match computed {
            Value::Auto | Value::Keyword(_) => None,
            Value::Str(name) if Name::new(name).is_some() => None,
            _ => Some("`slide-area` takes `auto` or the name of an area of the layout".into()),
        },
        "static-state" => match computed {
            Value::Auto | Value::Keyword(_) => None,
            _ => Some("`static-state` takes `auto` or the name of a state of the element".into()),
        },
        // SPEC §10.3: an animation samples 2 to 60 frames.
        "animation-frames" => match computed {
            Value::Int(n) if !(2..=60).contains(n) => Some(eco_format!(
                "an animation samples from 2 to 60 frames, not {n}"
            )),
            _ => None,
        },
        "font-weight" => match computed {
            Value::Int(n) if !(1..=1000).contains(n) => {
                Some(eco_format!("a font weight is from 1 to 1000, not {n}"))
            }
            _ => None,
        },
        "padding" => match computed {
            Value::Array(items) if items.is_empty() || items.len() > 4 => Some(eco_format!(
                "`padding` takes one to four lengths, not {}",
                items.len()
            )),
            _ if lengths(declared, computed).any(|(abs, em)| abs < 0.0 || em < 0.0) => {
                Some("padding must not be negative, whatever the size of the font".into())
            }
            _ => None,
        },
        // SPEC §7.2 (#1630): one to four radii, none negative.
        "border-radius" => match computed {
            Value::Array(items) if items.is_empty() || items.len() > 4 => Some(eco_format!(
                "`border-radius` takes one to four radii, not {}",
                items.len()
            )),
            Value::Ratio(r) if r.get() < 0.0 => {
                Some("a corner's radius must not be negative".into())
            }
            Value::Array(items)
                if items
                    .iter()
                    .any(|item| matches!(item, Value::Ratio(r) if r.get() < 0.0)) =>
            {
                Some("a corner's radius must not be negative".into())
            }
            _ if lengths(declared, computed).any(|(abs, em)| abs < 0.0 || em < 0.0) => {
                Some("a corner's radius must not be negative, whatever the size of the font".into())
            }
            _ => None,
        },
        // An image's box's width over its height (#1633).
        "aspect-ratio" => match computed {
            Value::Ratio(r) if r.get() <= 0.0 => {
                Some("`aspect-ratio` must be greater than 0".into())
            }
            v @ (Value::Int(_) | Value::Number(_))
                if number(v).is_some_and(|n| n <= 0.0) =>
            {
                Some("`aspect-ratio` must be greater than 0".into())
            }
            _ => None,
        },
        // Where an image stands across its box and down it (#1633).
        "object-position" => match computed {
            Value::Array(items) if items.is_empty() || items.len() > 2 => Some(eco_format!(
                "`object-position` takes a place across the box and one down it, not {} values",
                items.len()
            )),
            Value::Array(items)
                if matches!(items.first(), Some(Value::Keyword(k)) if matches!(k.as_str(), "top" | "bottom"))
                    || matches!(items.get(1), Some(Value::Keyword(k)) if matches!(k.as_str(), "left" | "right")) =>
            {
                Some("`object-position` takes the place across the box first: `left top`, not `top left`".into())
            }
            _ => None,
        },
        // The box a dynamic element occupies (SPEC §10.5): a width and a
        // height, neither negative.
        "reserve" => match computed {
            Value::Array(items) if items.len() != 2 => Some(eco_format!(
                "`reserve` takes a width and a height, not {} lengths",
                items.len()
            )),
            Value::Array(items) if matches!(items.get(1), Some(Value::Ratio(_))) => {
                Some("`reserve` takes its height as a length: `(100%, 7cm)`".into())
            }
            Value::Ratio(r) if r.get() < 0.0 => Some("`reserve` must not be negative".into()),
            Value::Array(items)
                if items
                    .iter()
                    .any(|item| matches!(item, Value::Ratio(r) if r.get() < 0.0)) =>
            {
                Some("`reserve` must not be negative".into())
            }
            _ if lengths(declared, computed).any(|(abs, em)| abs < 0.0 || em < 0.0) => {
                Some("`reserve` must not be negative, whatever the size of the font".into())
            }
            _ => None,
        },
        // What a dynamic element shows on a static target (SPEC §10.5):
        // `text(..)` holds one string.
        "fallback" => match computed {
            Value::Call(_, args) if !matches!(args.as_slice(), [Value::Str(_)]) => Some(
                "`text(..)` takes the text to show, as one string: `text(\"5 minutes\")`".into(),
            ),
            _ => None,
        },
        // The levels of a grid (SPEC §7.2, §9.2, D-1337-1).
        "grid-levels" | "background-grid" => {
            // Lengths in `em` are ordered at the element's own font size,
            // which the text stage checks.
            if relative(declared) {
                None
            } else {
                folio_component::GridLevel::list(computed).err()
            }
        }
        // A symbol and optionally its size (SPEC §9.2).
        "symbol" => match computed {
            Value::Array(items)
                if items
                    .iter()
                    .filter(|v| matches!(v, Value::Keyword(_)))
                    .count()
                    != 1
                    || items
                        .iter()
                        .filter(|v| matches!(v, Value::Length(_)))
                        .count()
                        > 1 =>
            {
                Some("`symbol` takes a kind of symbol and optionally its size: `cross 3pt`".into())
            }
            _ if lengths(declared, computed).any(|(abs, em)| abs < 0.0 || em < 0.0) => {
                Some("a symbol's size must not be negative, whatever the size of the font".into())
            }
            _ => None,
        },
        "symbol-size" => match signs(declared, computed) {
            Some((abs, em)) if abs < 0.0 || em < 0.0 => {
                Some("`symbol-size` must not be negative, whatever the size of the font".into())
            }
            _ => None,
        },
        "padding-start" | "padding-end" => match signs(declared, computed) {
            Some((abs, em)) if abs < 0.0 || em < 0.0 => Some(eco_format!(
                "`{name}` must not be negative, whatever the size of the font"
            )),
            _ => None,
        },
        "min-height" => match signs(declared, computed) {
            Some((abs, em)) if abs < 0.0 || em < 0.0 => {
                Some("`min-height` must not be negative, whatever the size of the font".into())
            }
            _ => None,
        },
        "rule-spacing" => match signs(declared, computed) {
            Some((abs, em)) if abs < 0.0 || em < 0.0 || (abs == 0.0 && em == 0.0) => Some(
                "`rule-spacing` must be positive, whatever the size of the font: ruled lines \
                 need room to write on"
                    .into(),
            ),
            _ => None,
        },
        // SPEC §7.3: a fraction of the baseline grid, a finer grid.
        "grid-snap" => match computed {
            Value::Ratio(r) if !(r.get() > 0.0 && r.get() <= 1.0) => Some(eco_format!(
                "`grid-snap` as a fraction of the grid is above 0% and at most 100%, not {}%",
                // As written, without the float's last digits.
                (r.get() * 100.0 * 1e6).round() / 1e6
            )),
            Value::Int(_) | Value::Number(_) => match number(computed) {
                Some(n) if !(n > 0.0 && n <= 1.0) => Some(eco_format!(
                    "`grid-snap` as a fraction of the grid is above 0 and at most 1, not {n}"
                )),
                _ => None,
            },
            _ => None,
        },
        // SPEC §7.3: the step of the grid of notes.
        "footnote-grid" => match computed {
            Value::Length(l) if *l <= Abs::zero() => Some(eco_format!(
                "`{name}` is the distance between two lines of a grid and must be positive"
            )),
            _ => None,
        },
        // SPEC §6.3, D-640-1, D-1336-1: scales of the space for writing.
        "space-allowance" | "space-scale" => {
            let percent = matches!(computed, Value::Ratio(_));
            match scale(computed) {
                Some(n) if n > 0.0 && n <= MAX_ANSWER_SCALE => None,
                Some(n) if percent => Some(eco_format!(
                    "`{name}` is above 0% and at most {}%, not {}%",
                    MAX_ANSWER_SCALE * 100.0,
                    // As written, without the float's last digits.
                    (n * 100.0 * 1e6).round() / 1e6
                )),
                Some(n) => Some(eco_format!(
                    "`{name}` is above 0 and at most {MAX_ANSWER_SCALE}, not {n}"
                )),
                None => None,
            }
        }
        // D-640-1: a number of line widths or a ratio of the width
        // available; zero or less lays the image out with no width.
        "width" => match computed {
            Value::Int(_) | Value::Number(_) => match number(computed) {
                Some(n) if n <= 0.0 => Some(eco_format!(
                    "a `width` given as a number of line widths must be above 0, not {n}"
                )),
                _ => None,
            },
            Value::Ratio(r) if r.get() <= 0.0 => {
                Some("a `width` given as a ratio must be above 0%".into())
            }
            // A length too: no part negative and one not zero.
            Value::Length(_) => match signs(declared, computed) {
                Some((abs, em)) if abs < 0.0 || em < 0.0 || (abs == 0.0 && em == 0.0) => Some(
                    "a `width` given as a length must be positive, whatever the size of the font"
                        .into(),
                ),
                _ => None,
            },
            _ => None,
        },
        // SPEC §7.1: a part of what an empty page costs.
        "break-cost" => match number(computed) {
            Some(n) if !(0.0..=FILL).contains(&n) => Some(eco_format!(
                "`break-cost` is at least 0, for nothing, and at most {FILL}, what an empty \
                 page costs, not {n}"
            )),
            _ => None,
        },
        "rule-lines" => match computed {
            Value::Int(n) if *n < 0 => Some(eco_format!(
                "`rule-lines` counts lines and must not be negative, not {n}"
            )),
            _ => None,
        },
        "lang" => match computed {
            Value::Str(tag) if folio_text::Lang::new(tag).is_none() => Some(eco_format!(
                "`{tag}` is not a language tag: write a BCP 47 tag, such as `en`, `pl` or `en-GB`"
            )),
            _ => None,
        },
        "features" => match computed {
            Value::Array(items) => items.iter().find_map(|item| match item {
                Value::Str(text) if folio_text::Feature::parse(text).is_none() => {
                    Some(eco_format!(
                        "`{text}` is not an OpenType feature setting: write a tag of up to \
                         four characters, such as `smcp`, `-liga` or `ss01=2`"
                    ))
                }
                _ => None,
            }),
            _ => None,
        },
        "border" | "border-top" | "border-right" | "border-bottom" | "border-left"
        | "header-rule" => border(name, declared, computed, content),
        "page-size" => page_size(computed),
        "page-count-multiple" => match computed {
            Value::Int(1 | 2 | 4) => None,
            Value::Int(n) => Some(eco_format!(
                "`page-count-multiple` is 2, for leaves printed on both sides, 4, for \
                 booklets, or 1, not {n}"
            )),
            _ => None,
        },
        "page-numbering" => match computed {
            Value::Str(pattern) if crate::resolve::PagePattern::parse(pattern).is_none() => {
                Some(eco_format!(
                    "`page-numbering` holds a counting symbol, `1`, `i`, `I`, `a`, `A` or \
                     `*`, as in `\"i\"` or `\"A-1\"`, or is `none`, not `\"{pattern}\"`"
                ))
            }
            _ => None,
        },
        "align-point" => match computed {
            Value::Call(_, args) => match args.as_slice() {
                [Value::Keyword(_)] => None,
                _ => Some(
                    "`baseline(..)` names one part of the element, such as \
                     `baseline(caption)`"
                        .into(),
                ),
            },
            _ => None,
        },
        "break-before" => match computed {
            Value::Call(_, args) => match args.as_slice() {
                [Value::Keyword(_)] => None,
                _ => Some("`page(..)` names one page master, such as `page(landscape)`".into()),
            },
            _ => None,
        },
        "content" => {
            let items = match computed {
                Value::Array(items) => items.as_slice(),
                single => std::slice::from_ref(single),
            };
            items.iter().find_map(|item| match item {
                // A running mark names one element (SPEC §7.8).
                Value::Call(name, args) if matches!(name.as_str(), "first-mark" | "last-mark") => {
                    match args.as_slice() {
                        [Value::Keyword(_)] => None,
                        [Value::Str(element)] if QualifiedName::new(element).is_some() => None,
                        _ => Some(eco_format!(
                            "`{name}(..)` names one element, such as `{name}(section)` or \
                             `{name}(\"exam.question\")`"
                        )),
                    }
                }
                // A qualified furniture call records its component as its
                // one argument (SPEC §3.2).
                Value::Call(_, args) if crate::component::furniture_namespace(args).is_some() => {
                    None
                }
                // A document field and a styled piece (D-1331-1), a word
                // (D-2127-1) and a graphic primitive (D-2058-1).
                Value::Call(name, _) if matches!(
                    name.as_str(),
                    "field"
                        | "piece"
                        | folio_component::WORD_FURNITURE
                        | folio_component::DRAWING_FURNITURE
                ) =>
                {
                    None
                }
                Value::Call(name, args) if !args.is_empty() => {
                    Some(eco_format!("`{name}()` takes no arguments"))
                }
                _ => None,
            })
        }
        _ => None,
    }
}

/// What is wrong with a page size (D-77-3): a paper size, a paper size
/// followed by `landscape` or `portrait`, or a width and a height.
fn page_size(computed: &Value) -> Option<EcoString> {
    let paper = |v: &Value| matches!(v, Value::Keyword(k) if super::props::PAPER_SIZES.contains(&k.as_str()));
    let turn = |v: &Value| matches!(v, Value::Keyword(k) if matches!(k.as_str(), "landscape" | "portrait"));
    let length = |v: &Value| matches!(v, Value::Length(_) | Value::Em(_));
    let wrong = || {
        Some(EcoString::from(
            "a page size is a paper size (`A4`), a paper size turned (`A4 landscape`), \
             or a width and a height (`210mm 297mm`)",
        ))
    };
    match computed {
        Value::Keyword(_) => None,
        Value::Length(_) | Value::Em(_) => Some(
            "a page size needs a width and a height, such as `100mm 150mm`: one length \
             does not say which"
                .into(),
        ),
        Value::Array(items) => match items.as_slice() {
            [a, b] if paper(a) && turn(b) => None,
            [a, b] if length(a) && length(b) => None,
            _ => wrong(),
        },
        _ => wrong(),
    }
}

/// What is wrong with a border or rule: a width, a style and a colour,
/// each at most once and in any order, or `none`; a side may also be
/// `auto`. Content writes the style as a string (SPEC §4.2).
fn border(name: &str, declared: &Declared, computed: &Value, content: bool) -> Option<EcoString> {
    let items: &[Value] = match computed {
        Value::Array(items) => items,
        Value::None => return None,
        Value::Auto if name.starts_with("border-") => return None,
        single => std::slice::from_ref(single),
    };
    // The width's parts as written, for its sign at every font size.
    let declared_items: Vec<Declared> = match declared {
        Declared::List(items) => items.iter().cloned().collect(),
        // Content writes a list as an array.
        Declared::Value(eval::Value::Array(items)) => {
            items.iter().cloned().map(Declared::Value).collect()
        }
        single => vec![single.clone()],
    };
    let (mut width, mut style, mut colour) = (false, false, false);
    for (i, item) in items.iter().enumerate() {
        let word = match item {
            Value::Keyword(k) => Some(k.as_str()),
            Value::Str(text) if content => Some(text.as_str()),
            Value::None => Some("none"),
            _ => None,
        };
        let seen = match (item, word) {
            (Value::Length(_), _) => {
                let negative = match declared_items.get(i).and_then(|d| signs(d, item)) {
                    Some((abs, em)) => abs < 0.0 || em < 0.0,
                    None => matches!(item, Value::Length(l) if l.to_pt() < 0.0),
                };
                if negative {
                    return Some("a border's width must not be negative".into());
                }
                &mut width
            }
            (Value::Color(_), _) => &mut colour,
            (_, Some(word)) if BORDER_STYLES.contains(&word) => &mut style,
            (_, Some(word)) => {
                return Some(eco_format!(
                    "`{word}` is not a border style: the styles are `solid`, `dashed`, \
                     `dotted`, `none` and `hidden`"
                ));
            }
            (other, None) => {
                return Some(eco_format!(
                    "a border is a width, a style and a colour, not {}",
                    describe(other)
                ));
            }
        };
        if std::mem::replace(seen, true) {
            return Some("a border takes one width, one style and one colour".into());
        }
    }
    None
}

/// A short description of a value for errors: `keyword decimal`, `length`.
fn describe(value: &Value) -> EcoString {
    match value {
        Value::Keyword(word) => eco_format!("keyword `{word}`"),
        Value::Call(name, _) => eco_format!("`{name}(..)`"),
        Value::Array(items) => {
            let items: Vec<_> = items.iter().map(describe).collect();
            eco_format!("a list ({})", items.join(", "))
        }
        other => other.type_name().into(),
    }
}

/// Why a value could not be evaluated.
#[derive(Debug)]
pub(super) enum Fail {
    /// An error to report.
    Error(EvalError),
    /// An error that was reported already, in a token's definition.
    Reported,
}

impl From<EvalError> for Fail {
    fn from(error: EvalError) -> Self {
        Self::Error(error)
    }
}

type VResult<T> = Result<T, Fail>;

fn bail<T>(span: Span, message: impl Into<EcoString>) -> VResult<T> {
    Err(Fail::Error(EvalError::new(span, message)))
}

/// A token definition: `$accent: #1f5fa8;`.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(super) struct TokenDef {
    /// The `TokenDecl` node.
    pub(super) node: SyntaxNode,
    /// The stylesheet it is in.
    pub(super) file: ProjectPath,
    /// The origin of the stylesheet or block it is in: a definition from a
    /// higher origin wins over one from a lower origin (SPEC §5.1).
    pub(super) origin: Origin,
    /// The namespace of the component whose stylesheet it is in: the
    /// names its value writes resolve there.
    pub(super) component: Option<Name>,
}

/// The tokens that the rules an element matches set for its subtree, by
/// name, with their values there (SPEC §5.1, D-1636-1): `slide.solo {
/// $mode: $mode-solo; }`. Each value is kept with the stylesheet of the
/// definition it sets, as the setting rule's stylesheet resolves the name:
/// a component's default sheet that defines a token of the same name for
/// itself keeps its own (D-385-1).
pub type TokenScope = std::collections::BTreeMap<EcoString, (ProjectPath, Declared)>;

/// The token names a definition uses, directly or through others.
type Reach = std::sync::Arc<std::collections::BTreeSet<EcoString>>;

/// The tokens of a build, evaluated when first used.
pub(super) struct Tokens {
    /// Every definition, by origin and then in source order, so that the
    /// later of two is the one that wins.
    table: Vec<(EcoString, TokenDef)>,
    /// The definition of each name that wins in the build, in the table.
    defs: HashMap<EcoString, usize>,
    /// The same among the definitions in no component's stylesheet.
    project: HashMap<EcoString, usize>,
    /// The same among those and the definitions in one component's
    /// stylesheets, for each name the component defines, by its namespace
    /// and the name (SPEC §5.1, D-385-1).
    own: HashMap<(Name, EcoString), usize>,
    /// The values of the definitions used, by their stylesheet and name.
    values: RefCell<HashMap<(ProjectPath, EcoString), Option<Declared>>>,
    /// The namespace of the component whose sheet each stylesheet is, if
    /// it is one, found when first asked.
    components: RefCell<HashMap<ProjectPath, Option<Name>>>,
    /// The definitions being evaluated, by stylesheet and name, to find
    /// cycles.
    active: RefCell<Vec<(ProjectPath, EcoString)>>,
    /// The definitions in terms of themselves, by stylesheet and name,
    /// sorted ([`Self::cycles`]).
    cyclic: Vec<(ProjectPath, EcoString)>,
    /// The names each definition uses, directly or through the definitions
    /// it uses, by stylesheet and name, found when first asked
    /// ([`Self::reach`]).
    reached: RefCell<HashMap<(ProjectPath, EcoString), Reach>>,
}

impl Tokens {
    /// The tokens defined by `defs`, in source order. Of the definitions
    /// of a name, the one from the highest origin wins, and among those
    /// the last (SPEC §5.1).
    pub(super) fn new(defs: impl IntoIterator<Item = (EcoString, TokenDef)>) -> Self {
        let mut table: Vec<_> = defs.into_iter().collect();
        // A stable sort keeps source order within an origin, so a later
        // definition replaces an earlier one as the maps are built.
        table.sort_by_key(|(_, def)| def.origin);
        let mut defs = HashMap::new();
        let mut project = HashMap::new();
        let mut own = HashMap::new();
        for (i, (name, def)) in table.iter().enumerate() {
            defs.insert(name.clone(), i);
            match &def.component {
                Some(component) => own.insert((component.clone(), name.clone()), i),
                None => project.insert(name.clone(), i),
            };
        }
        for ((_, name), i) in &mut own {
            *i = (*i).max(project.get(name).copied().unwrap_or(0));
        }
        let mut this = Self {
            table,
            defs,
            project,
            own,
            components: RefCell::default(),
            values: RefCell::default(),
            active: RefCell::default(),
            cyclic: Vec::new(),
            reached: RefCell::default(),
        };
        // A token in a cycle has no value: [`Self::report_cycles`] reports
        // it where it is defined, so a use of it says nothing more. Most
        // tables have no token that names another, and are not searched.
        this.cyclic = this.cycles();
        for key in &this.cyclic {
            this.values.borrow_mut().insert(key.clone(), None);
        }
        this
    }

    /// The definitions in terms of themselves, directly or through others
    /// (`$d: $e; $e: $d;`), by stylesheet and name, sorted. Found from the
    /// names their definitions write, each resolved as that definition's
    /// stylesheet sees it ([`Self::resolve`]), without evaluating them.
    fn cycles(&self) -> Vec<(ProjectPath, EcoString)> {
        fn names(node: &SyntaxNode, out: &mut Vec<EcoString>) {
            if let Some(token) = node.cast::<ast::TokenName<'_>>() {
                out.push(token.get().into());
            }
            for child in node.children() {
                names(child, out);
            }
        }
        type Key = (ProjectPath, EcoString);
        // Every definition that a stylesheet can see: the build's, and
        // each component's own.
        let mut nodes: HashMap<Key, &TokenDef> = HashMap::new();
        for &i in (self.defs.values())
            .chain(self.project.values())
            .chain(self.own.values())
        {
            let (name, def) = &self.table[i];
            nodes.insert((def.file.clone(), name.clone()), def);
        }
        let uses: HashMap<&Key, Vec<Key>> = nodes
            .iter()
            .map(|(key, def)| {
                let mut written = Vec::new();
                // The definition's values, not its own name.
                if let Some(decl) = def.node.cast::<ast::TokenDecl<'_>>() {
                    for value in decl.values() {
                        names(value.to_untyped(), &mut written);
                    }
                }
                let scope = def.component.as_ref();
                let targets = written
                    .iter()
                    .filter_map(|n| {
                        self.resolve(scope, n)
                            .map(|target| (target.file.clone(), n.clone()))
                    })
                    .collect();
                (key, targets)
            })
            .collect();
        // A definition is in a cycle when it reaches itself; each search
        // visits a definition once, so this is quadratic at worst.
        let mut out: Vec<Key> = uses
            .keys()
            .filter(|&&start| {
                let mut seen = std::collections::HashSet::new();
                let mut stack: Vec<&Key> = uses[start].iter().collect();
                while let Some(key) = stack.pop() {
                    if key == start {
                        return true;
                    }
                    if seen.insert(key)
                        && let Some(next) = uses.get(key)
                    {
                        stack.extend(next.iter());
                    }
                }
                false
            })
            .map(|&key| key.clone())
            .collect();
        out.sort();
        out
    }

    /// Whether a stylesheet in which `cx` evaluates values sees a
    /// definition of `name`.
    pub(super) fn defines(&self, cx: &Values<'_>, name: &str) -> bool {
        self.definition(cx, name).is_some()
    }

    /// The stylesheet of the definition a name stands for in `cx`'s file.
    pub(super) fn definition(&self, cx: &Values<'_>, name: &str) -> Option<ProjectPath> {
        let scope = self.component_of(cx, &cx.file);
        self.resolve(scope.as_ref(), name)
            .map(|def| def.file.clone())
    }

    /// The token names a value written in `file` uses, directly or through
    /// the definitions it names, each resolved as that file sees it: what
    /// a token that a rule sets for a subtree changes there (D-1636-1).
    pub(super) fn uses_in(
        &self,
        cx: &Values<'_>,
        node: &SyntaxNode,
        file: &ProjectPath,
    ) -> std::collections::BTreeSet<EcoString> {
        let mut out = std::collections::BTreeSet::new();
        let scope = self.component_of(cx, file);
        for name in token_names(node) {
            if let Some(def) = self.resolve(scope.as_ref(), &name) {
                out.extend(self.reach(def, &name).iter().cloned());
            }
            out.insert(name);
        }
        out
    }

    /// The names a definition uses, directly or through the definitions
    /// it uses (its own among them where it is in a cycle).
    fn reach(
        &self,
        def: &TokenDef,
        name: &str,
    ) -> std::sync::Arc<std::collections::BTreeSet<EcoString>> {
        let key = (def.file.clone(), EcoString::from(name));
        if let Some(found) = self.reached.borrow().get(&key) {
            return found.clone();
        }
        let mut out = std::collections::BTreeSet::new();
        let mut seen = std::collections::HashSet::new();
        let mut stack = vec![(def.clone(), key.clone())];
        while let Some((def, key)) = stack.pop() {
            if !seen.insert(key) {
                continue;
            }
            let scope = def.component.as_ref();
            for value in def
                .node
                .cast::<ast::TokenDecl<'_>>()
                .into_iter()
                .flat_map(|decl| decl.values())
            {
                for used in token_names(value.to_untyped()) {
                    if let Some(next) = self.resolve(scope, &used) {
                        stack.push((next.clone(), (next.file.clone(), used.clone())));
                    }
                    out.insert(used);
                }
            }
        }
        let out = std::sync::Arc::new(out);
        self.reached.borrow_mut().insert(key, out.clone());
        out
    }

    /// Reports each token defined in terms of itself where it is defined,
    /// whether or not a rule uses it (SPEC §5.1, #591).
    pub(super) fn report_cycles(&self, db: &dyn Db) {
        for (file, name) in &self.cyclic {
            let last = (self.table.iter()).rfind(|(n, def)| n == name && def.file == *file);
            let Some((_, def)) = last else {
                continue;
            };
            diag::report(
                db,
                EvalError::new(
                    def.node.span(),
                    eco_format!("token `${name}` is defined in terms of itself"),
                )
                .into(),
            );
        }
    }

    /// The value of a token, evaluated and reported once.
    fn get(&self, cx: &Values<'_>, name: &str, span: Span) -> VResult<Declared> {
        self.get_as(cx, name, span, "$")
    }

    /// [`Self::get`], with an unknown token named as `prefix` writes it:
    /// `$` in a stylesheet, `tok.` in content (SPEC §5.4).
    fn get_as(&self, cx: &Values<'_>, name: &str, span: Span, prefix: &str) -> VResult<Declared> {
        // A token a rule sets for the element's subtree (D-1636-1), where
        // the name here stands for the definition it sets.
        let scope = self.component_of(cx, &cx.file);
        let scope = scope.as_ref();
        let def = self.resolve(scope, name);
        if let Some((file, value)) = cx.scope.as_ref().and_then(|scope| scope.get(name))
            && def.is_some_and(|def| def.file == *file)
        {
            return Ok(value.clone());
        }
        let Some(def) = def else {
            // A rule that does not apply leaves the value out quietly: the
            // token may be defined where the rule applies.
            if !cx.applies {
                return Err(Fail::Reported);
            }
            let mut error = EvalError::new(span, eco_format!("unknown token `{prefix}{name}`"));
            // Only a name the stylesheet can see is a suggestion.
            let seen = self
                .defs
                .keys()
                .filter(|k| k.as_str() != name && self.resolve(scope, k).is_some());
            if let Some(close) = closest(name, seen) {
                error = error.with_hint(eco_format!("did you mean `{prefix}{close}`?"));
            }
            return Err(error.into());
        };
        let key = (def.file.clone(), EcoString::from(name));
        // A definition that uses a token the element's subtree sets is
        // evaluated again there, quietly: its errors are the definition's,
        // reported where it is evaluated for the whole build.
        let scoped = cx.scope.as_ref().filter(|scope| {
            let reach = self.reach(def, name);
            scope.keys().any(|set| reach.contains(set))
        });
        if let Some(scope) = scoped {
            if self.active.borrow().contains(&key) {
                return Err(Fail::Reported);
            }
            let decl = def
                .node
                .cast::<ast::TokenDecl<'_>>()
                .expect("a token definition");
            let inner = Values {
                file: def.file.clone(),
                applies: true,
                sheet: cx.sheet_of(&def.file),
                scope: Some(scope.clone()),
                // A token holds no drawing.
                drawings: Cell::new(None),
                ..cx.clone()
            };
            self.active.borrow_mut().push(key);
            let result = inner.items([decl.values().collect()].into(), decl.to_untyped().span());
            self.active.borrow_mut().pop();
            return result.map_err(|_| Fail::Reported);
        }
        if let Some(value) = self.values.borrow().get(&key) {
            return value.clone().ok_or(Fail::Reported);
        }
        if self.active.borrow().contains(&key) {
            return bail(
                span,
                eco_format!("token `${name}` is defined in terms of itself"),
            );
        }
        self.active.borrow_mut().push(key.clone());
        let decl = def
            .node
            .cast::<ast::TokenDecl<'_>>()
            .expect("a token definition");
        // A token's definition is the build's whichever rule uses it, and
        // its value is kept for every rule: its errors are reported.
        let inner = Values {
            db: cx.db,
            project: cx.project,
            tokens: cx.tokens,
            file: def.file.clone(),
            applies: true,
            // The definition's errors name the sheet it is in.
            sheet: cx.sheet_of(&def.file),
            scope: None,
            quiet: false,
            drawings: Cell::new(None),
        };
        let result = inner.items([decl.values().collect()].into(), decl.to_untyped().span());
        self.active.borrow_mut().pop();
        let value = match result {
            Ok(value) => Some(value),
            Err(Fail::Error(error)) => {
                inner.report_diagnostic(error.into());
                None
            }
            Err(Fail::Reported) => None,
        };
        self.values.borrow_mut().insert(key, value.clone());
        value.ok_or(Fail::Reported)
    }

    /// The namespace of the component whose stylesheet, or templates, are
    /// at `file`
    /// ([`sheet_component`](crate::component::ComponentHost::sheet_component)).
    fn component_of(&self, cx: &Values<'_>, file: &ProjectPath) -> Option<Name> {
        if let Some(found) = self.components.borrow().get(file) {
            return found.clone();
        }
        let found = crate::db::component_host(cx.db, cx.project)
            .as_ref()
            .and_then(|host| host.sheet_component(file));
        self.components
            .borrow_mut()
            .insert(file.clone(), found.clone());
        found
    }

    /// The definition that `$name` means in a stylesheet: in a sheet of
    /// the component with the namespace `component`, the project's
    /// definition if it has one (a project re-themes a component), else the
    /// component's own, as another component's definition of the same name
    /// never reaches it (SPEC §5.1, D-385-1); elsewhere (`None`), the
    /// build's.
    fn resolve(&self, component: Option<&Name>, name: &str) -> Option<&TokenDef> {
        let i = match component {
            Some(namespace) => (self.own)
                .get(&(namespace.clone(), EcoString::from(name)))
                .or_else(|| self.project.get(name)),
            None => self.defs.get(name),
        }?;
        Some(&self.table[*i].1)
    }
}

/// The token names a syntax node writes, in order.
fn token_names(node: &SyntaxNode) -> Vec<EcoString> {
    fn walk(node: &SyntaxNode, out: &mut Vec<EcoString>) {
        if let Some(token) = node.cast::<ast::TokenName<'_>>() {
            out.push(token.get().into());
        }
        for child in node.children() {
            walk(child, out);
        }
    }
    let mut out = Vec::new();
    walk(node, &mut out);
    out
}

/// The name among `names` closest to `name`, if one is close.
pub(super) fn closest<'a>(
    name: &str,
    names: impl Iterator<Item = &'a EcoString>,
) -> Option<&'a EcoString> {
    names
        .map(|n| (distance(name, n), n))
        .filter(|(d, _)| *d <= 2)
        .min()
        .map(|(_, n)| n)
}

/// The edit distance between two names.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != *cb);
            let next = (prev + cost).min(row[j] + 1).min(row[j + 1] + 1);
            prev = row[j + 1];
            row[j + 1] = next;
        }
    }
    row[b.len()]
}

/// Evaluates the values of one stylesheet.
#[derive(Copy, Clone)]
pub(super) struct ValuesCx<'a> {
    pub(super) db: &'a dyn Db,
    pub(super) project: Project,
    pub(super) tokens: &'a Tokens,
}

/// [`ValuesCx`] in a file.
#[derive(Clone)]
pub(super) struct Values<'a> {
    pub(super) db: &'a dyn Db,
    pub(super) project: Project,
    pub(super) tokens: &'a Tokens,
    /// The stylesheet, which function calls see as theirs.
    pub(super) file: ProjectPath,
    /// Whether the rule whose values are evaluated applies to the build. A
    /// rule of another variant or target may use a token that only its
    /// stylesheets define, so an unknown token there is not reported
    /// (SPEC §5.1, #389); its other errors are.
    pub(super) applies: bool,
    /// The component's text whose values are evaluated: its default
    /// stylesheet or one of its render templates, which what is reported
    /// about them names (#386, #777).
    pub(super) sheet: Option<crate::component::ComponentText>,
    /// The tokens the element's subtree sets, where the values are
    /// evaluated for one element (D-1636-1).
    pub(super) scope: Option<std::sync::Arc<TokenScope>>,
    /// Whether errors go unreported: values evaluated again at an element
    /// whose subtree sets tokens, whose errors their evaluation for the
    /// whole build reports (D-1636-1).
    pub(super) quiet: bool,
    /// In the `content` of page furniture, how many graphic primitives its
    /// value holds so far (D-2058-1); `None` elsewhere, where a primitive
    /// is no value.
    drawings: Cell<Option<usize>>,
}

impl<'a> Values<'a> {
    pub(super) fn new(cx: ValuesCx<'a>, file: ProjectPath) -> Self {
        Self {
            db: cx.db,
            project: cx.project,
            tokens: cx.tokens,
            file,
            applies: true,
            sheet: None,
            scope: None,
            quiet: false,
            drawings: Cell::new(None),
        }
    }

    /// The same, for an element in a subtree that sets tokens.
    pub(super) fn in_scope(mut self, scope: Option<std::sync::Arc<TokenScope>>) -> Self {
        self.scope = scope;
        self
    }

    /// The same, reporting no errors ([`Self::quiet`]).
    pub(super) fn quietly(mut self) -> Self {
        self.quiet = true;
        self
    }

    /// Evaluates a token definition's value at an element without
    /// reporting errors, which its evaluation for the whole build reports.
    pub(super) fn token_value_quietly(&self, decl: ast::TokenDecl<'_>) -> Option<Declared> {
        self.items([decl.values().collect()].into(), decl.to_untyped().span())
            .ok()
    }

    /// Evaluates a token definition's value, reporting errors, at an
    /// element ([`Self::in_scope`]).
    pub(super) fn token_value(&self, decl: ast::TokenDecl<'_>) -> Option<Declared> {
        let result = self.items([decl.values().collect()].into(), decl.to_untyped().span());
        self.report(result)
    }

    /// The same, for the values of a component's default stylesheet or
    /// one of its render templates.
    pub(super) fn in_sheet(mut self, sheet: Option<crate::component::ComponentText>) -> Self {
        self.sheet = sheet;
        self
    }

    /// Reports a diagnostic, naming the component and the place in its
    /// default stylesheet or template when it is about one (#386, #777).
    fn report_diagnostic(&self, diagnostic: diag::Diagnostic) {
        if self.quiet {
            return;
        }
        let diagnostic = match &self.sheet {
            Some(text) => text.locate(diagnostic),
            None => diagnostic,
        };
        diag::report(self.db, diagnostic);
    }

    /// The default stylesheet at `file`: this one, or that of the component
    /// whose sheet the cascade gives the path `folio-component-<namespace>.fsty`.
    /// A template has the same path as its component's sheet, so a token
    /// that a template uses is the sheet's, not the template's.
    fn sheet_of(&self, file: &ProjectPath) -> Option<crate::component::ComponentText> {
        if *file == self.file
            && let Some(sheet) = self.sheet.as_ref().filter(|s| s.is_sheet())
        {
            return Some(sheet.clone());
        }
        let namespace = file
            .as_str()
            .strip_prefix("folio-component-")?
            .strip_suffix(".fsty")
            .and_then(Name::new)?;
        let host = crate::db::component_host(self.db, self.project).as_ref()?;
        crate::component::ComponentText::sheet(host, &namespace)
    }

    /// The same, for a rule that applies to the build or not.
    pub(super) fn applying(mut self, applies: bool) -> Self {
        self.applies = applies;
        self
    }

    /// Evaluates a declaration's value, reporting errors: items separated
    /// by spaces within groups separated by commas. `None` after an error.
    pub(super) fn declaration(&self, decl: ast::Declaration<'_>) -> Option<Declared> {
        let groups = decl.groups();
        self.report(self.items(groups, decl.to_untyped().span()))
    }

    /// Evaluates the `content` of page furniture, reporting errors, and
    /// whether it holds graphic primitives (D-2058-1): each is a call of
    /// [`DRAWING_FURNITURE`](folio_component::DRAWING_FURNITURE) with its
    /// place among those of the declaration, which
    /// [`furniture_drawings`](super::template::furniture_drawings) gives.
    pub(super) fn content(&self, decl: ast::Declaration<'_>) -> Option<(Declared, bool)> {
        self.drawings.set(Some(0));
        let value = self.declaration(decl);
        let drawings = self.drawings.take();
        Some((value?, drawings.is_some_and(|n| n > 0)))
    }

    /// Evaluates one expression, as an attribute test's value, reporting
    /// errors.
    pub(super) fn single(&self, expr: ast::Expr<'_>) -> Option<Declared> {
        self.report(self.expr(expr))
    }

    /// The value of a token that content names (`tok.warn`, SPEC §5.4),
    /// for an element at `span`. An error is reported at `at`: where in
    /// the content the reference was written, worked out only when there
    /// is one.
    pub(super) fn token(&self, name: &str, span: Span, at: &dyn Fn() -> Span) -> Option<Declared> {
        let result = self.tokens.get_as(self, name, span, "tok.");
        self.report(result.map_err(|fail| match fail {
            Fail::Error(mut error) if error.span == span => {
                error.span = at();
                Fail::Error(error)
            }
            other => other,
        }))
    }

    fn report(&self, result: VResult<Declared>) -> Option<Declared> {
        match result {
            Ok(value) => Some(value),
            Err(Fail::Error(error)) => {
                self.report_diagnostic(error.into());
                None
            }
            Err(Fail::Reported) => None,
        }
    }

    fn items(&self, groups: Vec<Vec<ast::Expr<'_>>>, span: Span) -> VResult<Declared> {
        let mut out = EcoVec::new();
        for group in &groups {
            let mut items = EcoVec::new();
            for &expr in group {
                items.push(self.expr(expr)?);
            }
            out.push(match items.len() {
                0 => return bail(span, "a value is missing"),
                1 => items.into_iter().next().expect("one item"),
                _ => Declared::List(items),
            });
        }
        Ok(match out.len() {
            0 => return bail(span, "a value is missing"),
            1 => out.into_iter().next().expect("one group"),
            _ => Declared::List(out),
        })
    }

    fn expr(&self, expr: ast::Expr<'_>) -> VResult<Declared> {
        let span = expr.span();
        let value = |v| Ok(Declared::Value(v));
        match expr {
            ast::Expr::None(_) => value(eval::Value::None),
            ast::Expr::Auto(_) => value(eval::Value::Auto),
            ast::Expr::Bool(v) => value(eval::Value::Bool(v.get())),
            ast::Expr::Int(v) => value(eval::Value::Int(v.get())),
            ast::Expr::Float(v) => value(eval::Value::Float(Scalar::new(v.get()))),
            ast::Expr::Numeric(v) => {
                let (number, unit) = v.get();
                value(eval::numeric(number, unit))
            }
            ast::Expr::Str(s) => value(eval::Value::Str(s.get())),
            ast::Expr::Color(color) => {
                let [r, g, b, a] = color.rgba();
                value(eval::Value::Color(folio_component::Color::rgba(r, g, b, a)))
            }
            ast::Expr::Ratio(ratio) => {
                let (a, b) = ratio.get();
                let number = |v| Declared::Value(eval::Value::Float(Scalar::new(v)));
                Ok(Declared::List(EcoVec::from([number(a), number(b)])))
            }
            ast::Expr::TokenName(token) => self.tokens.get(self, token.get(), span),
            ast::Expr::Ident(ident) => Ok(Declared::Keyword(keyword(ident.get(), span)?)),
            ast::Expr::Parenthesized(p) => self.expr(p.expr()),
            ast::Expr::Array(array) => {
                let mut items = EcoVec::new();
                for item in array.items() {
                    match item {
                        ast::ArrayItem::Pos(expr) => items.push(self.expr(expr)?),
                        ast::ArrayItem::Spread(spread) => {
                            return bail(spread.span(), "a stylesheet value cannot spread");
                        }
                    }
                }
                Ok(collect(items))
            }
            ast::Expr::Dict(dict) => {
                let mut out = eval::Dict::new();
                for item in dict.items() {
                    match item {
                        ast::DictItem::Named(named) => {
                            let v = self.operand(named.expr())?;
                            out.insert(named.name().get().clone(), v);
                        }
                        ast::DictItem::Keyed(keyed) => {
                            let ast::Expr::Str(key) = keyed.key() else {
                                return bail(keyed.key().span(), "a key must be a string");
                            };
                            let v = self.operand(keyed.expr())?;
                            out.insert(key.get(), v);
                        }
                        ast::DictItem::Spread(spread) => {
                            return bail(spread.span(), "a stylesheet value cannot spread");
                        }
                    }
                }
                value(eval::Value::Dict(out))
            }
            ast::Expr::Unary(unary) => {
                let operand = self.operand(unary.expr())?;
                let result = match unary.op() {
                    ast::UnOp::Pos => ops::pos(operand),
                    ast::UnOp::Neg => ops::neg(operand),
                    ast::UnOp::Not => ops::not(operand),
                };
                result
                    .map(Declared::Value)
                    .map_err(|m| EvalError::new(span, m).into())
            }
            ast::Expr::Binary(binary) => self.binary(binary),
            ast::Expr::FieldAccess(access) => {
                // A name before a dot is a module of the standard library:
                // `calc.max`.
                let target = match access.target() {
                    // Content names a token `tok.warn`; a stylesheet, and a
                    // scoped rule, write `$warn` (SPEC §5.4).
                    ast::Expr::Ident(ident) if ident.get() == "tok" => {
                        let name = access.field();
                        return Err(EvalError::new(
                            span,
                            eco_format!("`tok.{}` names a token in content only", name.get()),
                        )
                        .with_hint(eco_format!("write `${}` here", name.get()))
                        .into());
                    }
                    ast::Expr::Ident(ident) => {
                        match eval::globals(self.db, self.project).get(ident.get()) {
                            Some(module @ eval::Value::Module(_)) => module.clone(),
                            _ => {
                                return bail(
                                    ident.span(),
                                    eco_format!("unknown module `{}`", ident.get()),
                                );
                            }
                        }
                    }
                    target => self.operand(target)?,
                };
                let field = access.field();
                match target {
                    eval::Value::Module(module) => match module.scope().get(field.get()) {
                        Some(v) => value(v.clone()),
                        None => bail(
                            field.span(),
                            eco_format!("module `{}` has no `{}`", module.name(), field.get()),
                        ),
                    },
                    other => bail(
                        span,
                        eco_format!(
                            "{} has no field `{}`",
                            ops::a_type(other.type_name()),
                            field.get()
                        ),
                    ),
                }
            }
            ast::Expr::FuncCall(call) => self.call(call),
            ast::Expr::TemplateBlock(_)
            | ast::Expr::Sequence(_)
            | ast::Expr::Guarded(_)
            | ast::Expr::Conditional(_) => Err(EvalError::new(span, "this is a render template")
                .with_hint(
                    "templates are values of template properties, such as `trailer` and `header`",
                )
                .into()),
            _ => Err(EvalError::new(span, "this cannot be a stylesheet value")
                .with_hint(
                    "a value is a number, length, colour, string, keyword, token or function call",
                )
                .into()),
        }
    }

    /// Evaluates an operand of an operator or function: it must be a value
    /// of the expression language, not a keyword.
    fn operand(&self, expr: ast::Expr<'_>) -> VResult<eval::Value> {
        match self.expr(expr)? {
            Declared::Value(v) => Ok(v),
            Declared::Keyword(word) => bail(
                expr.span(),
                eco_format!("the keyword `{word}` cannot be computed with"),
            ),
            Declared::Call(name, _) => bail(
                expr.span(),
                eco_format!("`{name}(..)` is a keyword, so it cannot be computed with"),
            ),
            Declared::List(_) => bail(expr.span(), "a list of values cannot be computed with"),
        }
    }

    fn binary(&self, binary: ast::Binary<'_>) -> VResult<Declared> {
        use ast::BinOp::*;
        let span = binary.span();
        let op = binary.op();
        let lhs = self.operand(binary.lhs())?;
        let rhs = self.operand(binary.rhs())?;
        let result = match op {
            Add => ops::add(lhs, rhs),
            Sub => ops::sub(lhs, rhs),
            Mul => ops::mul(lhs, rhs),
            Div => ops::div(lhs, rhs),
            Eq => Ok(eval::Value::Bool(ops::equal(&lhs, &rhs))),
            Neq => Ok(eval::Value::Bool(!ops::equal(&lhs, &rhs))),
            Lt | Leq | Gt | Geq => ops::compare(&lhs, &rhs).map(|ord| {
                eval::Value::Bool(match op {
                    Lt => ord.is_lt(),
                    Leq => ord.is_le(),
                    Gt => ord.is_gt(),
                    _ => ord.is_ge(),
                })
            }),
            _ => return bail(span, "this operator cannot be used in a stylesheet value"),
        };
        result
            .map(Declared::Value)
            .map_err(|m| EvalError::new(span, m).into())
    }

    /// A call of a page-furniture function qualified with its component's
    /// namespace (SPEC §3.2), as the call of its name with the argument
    /// that records the namespace ([`crate::component::furniture_namespace`]),
    /// or `None` when `target` is no component's namespace, or the
    /// component declares no such function but has an element of that name.
    /// A namespace close to that of a component with furniture functions,
    /// or a function the component does not declare, is an error that names
    /// close matches; another unknown name is left to the module lookup.
    fn furniture_call(
        &self,
        target: ast::Ident<'_>,
        field: ast::Ident<'_>,
        call: ast::FuncCall<'_>,
    ) -> VResult<Option<Declared>> {
        let host = crate::db::component_host(self.db, self.project);
        let components: Vec<&folio_component::Registered> =
            host.iter().flat_map(|h| h.components()).collect();
        let namespace = target.get().as_str();
        let Some(component) = components
            .iter()
            .find(|c| c.manifest.namespace().as_str() == namespace)
        else {
            if namespace == "tok"
                || eval::globals(self.db, self.project)
                    .get(namespace)
                    .is_some()
            {
                return Ok(None);
            }
            // A first-party component the project does not declare
            // (D-1557-1).
            if let Some(undeclared) = host
                .as_ref()
                .and_then(|h| h.undeclared_namespace(namespace))
            {
                let undeclared =
                    undeclared.at(crate::db::component_insertion(self.db, self.project).as_ref());
                let message = undeclared.message(None, namespace);
                return Err(EvalError::undeclared(target.span(), &undeclared, message).into());
            }
            let names: Vec<String> = components
                .iter()
                .filter(|c| !c.declarations.furniture.is_empty())
                .map(|c| c.manifest.namespace().to_string())
                .collect();
            let candidates: Vec<&str> = names.iter().map(String::as_str).collect();
            // A name close to a component's is that component, misspelt.
            let Some(close) = crate::project::suggest(namespace, &candidates) else {
                return Ok(None);
            };
            return Err(EvalError::new(
                target.span(),
                eco_format!("no component in use has the namespace `{namespace}`"),
            )
            .with_hint(eco_format!("did you mean `{close}`?"))
            .into());
        };
        let function = field.get().as_str();
        let declared: Vec<&str> = component
            .declarations
            .furniture
            .iter()
            .map(|f| f.name.as_str())
            .collect();
        if !declared.contains(&function) && component.element(function).is_some() {
            return Ok(None);
        }
        if !declared.contains(&function) {
            let mut error = EvalError::new(
                field.span(),
                eco_format!(
                    "component `{}` declares no page-furniture function `{function}`",
                    component.name()
                ),
            );
            error = match crate::project::suggest(function, &declared) {
                Some(close) => {
                    error.with_hint(eco_format!("did you mean `{namespace}.{close}()`?"))
                }
                None if declared.is_empty() => error,
                None => error.with_hint(eco_format!(
                    "it declares {}",
                    declared
                        .iter()
                        .map(|f| format!("`{namespace}.{f}()`"))
                        .collect::<Vec<_>>()
                        .join(", ")
                )),
            };
            return Err(error.into());
        }
        if call.args().items().next().is_some() {
            return bail(
                call.args().span(),
                eco_format!("`{namespace}.{function}()` takes no arguments"),
            );
        }
        let name = keyword(function, field.span())?;
        let marker = Declared::Call(
            Name::new(crate::component::FURNITURE_NAMESPACE).expect("an identifier"),
            EcoVec::from([Declared::Keyword(component.manifest.namespace())]),
        );
        Ok(Some(Declared::Call(name, EcoVec::from([marker]))))
    }

    /// `field(doc.<name>)` and `field(slide.<name>)`: a field of the
    /// document's `#doc` call (D-1331-1) or of the slide a page shows
    /// (D-1638-1), which page furniture prints.
    fn doc_field(&self, call: ast::FuncCall<'_>) -> VResult<Declared> {
        let mut args = call.args().items();
        let (Some(ast::Arg::Pos(ast::Expr::FieldAccess(access))), None) =
            (args.next(), args.next())
        else {
            return bail(
                call.args().span(),
                "`field(..)` names a field of the document or of the slide, such as \
                 `field(doc.title)` or `field(slide.eyebrow)`",
            );
        };
        // The document's `#doc` call, or the slide the page shows
        // (D-1638-1), whose name is the call's second argument.
        let of = match access.target() {
            ast::Expr::Ident(of) if of.get() == "doc" => None,
            ast::Expr::Ident(of) if of.get() == "slide" => Some("slide"),
            other => {
                return bail(
                    other.span(),
                    "`field(..)` names a field of the document or of the slide, such as \
                     `field(doc.title)` or `field(slide.eyebrow)`",
                );
            }
        };
        let field = keyword(access.field().get(), access.field().span())?;
        let mut args = EcoVec::from([Declared::Keyword(field)]);
        if let Some(of) = of {
            args.push(Declared::Keyword(Name::new(of).expect("a name")));
        }
        Ok(Declared::Call(Name::new("field").expect("a name"), args))
    }

    /// `piece(text, class: "..")`: text of page furniture that rules on
    /// `page header piece.<class>` style (D-1331-1). The text and its
    /// classes, separated by spaces, as two strings.
    fn piece(&self, call: ast::FuncCall<'_>) -> VResult<Declared> {
        let mut items = EcoVec::new();
        let mut classes = None;
        let wrong = |span| {
            bail(
                span,
                "`piece(..)` takes text in quotes, fields, words, components' furniture \
                 functions and graphic primitives, and its class: \
                 `piece(\"TEACHER COPY\", class: \"stamp\")`",
            )
        };
        for arg in call.args().items() {
            match arg {
                ast::Arg::Pos(expr) => {
                    let parts: Vec<_> = match expr {
                        ast::Expr::Sequence(seq) => seq.items().collect(),
                        single => vec![single],
                    };
                    for part in parts {
                        items.push(self.piece_item(part, &wrong)?);
                    }
                }
                ast::Arg::Named(named) if named.name().get() == "class" && classes.is_none() => {
                    match self.operand(named.expr())? {
                        eval::Value::Str(c) => classes = Some(c),
                        _ => return wrong(named.expr().span()),
                    }
                }
                _ => return wrong(call.args().span()),
            }
        }
        // One item stands alone, several as a list.
        let shown = match items.len() {
            0 => return wrong(call.args().span()),
            1 => items.into_iter().next().expect("one item"),
            _ => Declared::List(items),
        };
        let classes = classes.unwrap_or_default();
        Ok(Declared::Call(
            Name::new("piece").expect("a name"),
            EcoVec::from([shown, Declared::Value(eval::Value::Str(classes))]),
        ))
    }

    /// What a piece shows: text, a field (D-1638-1), as in
    /// `piece(field(slide.mode), class: "chip")`, a word or the text of a
    /// component's furniture function (D-2127-1), or a graphic primitive
    /// (D-2058-1).
    fn piece_item(
        &self,
        expr: ast::Expr<'_>,
        wrong: &dyn Fn(Span) -> VResult<Declared>,
    ) -> VResult<Declared> {
        let shown = self.expr(expr)?;
        let Declared::Call(name, args) = &shown else {
            return match shown {
                Declared::Value(eval::Value::Str(_)) => Ok(shown),
                _ => wrong(expr.span()),
            };
        };
        match name.as_str() {
            "field" | folio_component::WORD_FURNITURE | folio_component::DRAWING_FURNITURE => {
                Ok(shown)
            }
            // `check` sees the calls of the `content` itself, not those
            // inside a piece.
            function if self.declares_furniture(function) => {
                // The one argument of a call qualified with its component
                // is the compiler's own.
                let qualified = matches!(args.as_slice(), [Declared::Call(marker, _)]
                    if marker.as_str() == crate::component::FURNITURE_NAMESPACE);
                if !args.is_empty() && !qualified {
                    return bail(expr.span(), eco_format!("`{name}()` takes no arguments"));
                }
                Ok(shown)
            }
            _ => wrong(expr.span()),
        }
    }

    /// Whether a component in use declares the page-furniture function
    /// `name` (SPEC §3.2).
    fn declares_furniture(&self, name: &str) -> bool {
        crate::db::component_host(self.db, self.project)
            .iter()
            .flat_map(|host| host.components())
            .any(|c| {
                c.declarations
                    .furniture
                    .iter()
                    .any(|f| f.name.as_str() == name)
            })
    }

    /// `word(key)` in the `content` of page furniture (D-2127-1): the call
    /// with its key and, for a component's word, the component's namespace.
    /// `word(theme.key)` names the component. Else a component's stylesheet
    /// takes its own word; then come the words of the project's elements,
    /// the core's, and those of the first component in use that gives one.
    /// Styling a page sets the word in the language of its text.
    fn furniture_word(&self, call: ast::FuncCall<'_>) -> VResult<Declared> {
        let mut args = call.args().items();
        let (Some(ast::Arg::Pos(written)), None) = (args.next(), args.next()) else {
            return bail(
                call.args().span(),
                "`word` takes one key, such as `word(page)`",
            );
        };
        let host = crate::db::component_host(self.db, self.project);
        let components: Vec<&folio_component::Registered> =
            host.iter().flat_map(|h| h.components()).collect();
        let gives = |c: &folio_component::Registered, key: &Name| {
            c.declarations.locale_strings.iter().any(|s| s.key == *key)
        };
        let word = |key: Name, component: Option<Name>| {
            let args = std::iter::once(key).chain(component);
            Ok(Declared::Call(
                Name::new(folio_component::WORD_FURNITURE).expect("a name"),
                args.map(Declared::Keyword).collect(),
            ))
        };
        let (key, at, among) = match written {
            ast::Expr::Ident(key) => {
                let name = keyword(key.get(), key.span())?;
                let own = self.tokens.component_of(self, &self.file);
                let of = |namespace: &str| {
                    (components.iter().copied())
                        .find(|c| c.manifest.namespace().as_str() == namespace)
                        .filter(|c| gives(c, &name))
                };
                let first = own.as_ref().map_or(eval::PROJECT, Name::as_str);
                if let Some(component) = of(first) {
                    return word(name, Some(component.manifest.namespace()));
                }
                if crate::locale::word(&folio_text::Lang::english(), name.as_str()).is_some() {
                    return word(name, None);
                }
                match own {
                    // A component's sheet names another's word by its
                    // component, as it does its elements.
                    Some(own) => {
                        let own = components.iter().filter(|c| c.manifest.namespace() == own);
                        (name, key.span(), own.copied().collect())
                    }
                    None => {
                        if let Some(component) = components.iter().find(|c| gives(c, &name)) {
                            return word(name, Some(component.manifest.namespace()));
                        }
                        (name, key.span(), components)
                    }
                }
            }
            ast::Expr::FieldAccess(access) if let ast::Expr::Ident(target) = access.target() => {
                let namespace = target.get().as_str();
                let Some(component) = (components.iter().copied())
                    .find(|c| c.manifest.namespace().as_str() == namespace)
                else {
                    // A first-party component the project does not declare
                    // (D-1557-1).
                    if let Some(undeclared) = host
                        .as_ref()
                        .and_then(|h| h.undeclared_namespace(namespace))
                    {
                        let at = crate::db::component_insertion(self.db, self.project);
                        let undeclared = undeclared.at(at.as_ref());
                        let message = undeclared.message(None, namespace);
                        return Err(
                            EvalError::undeclared(target.span(), &undeclared, message).into()
                        );
                    }
                    return bail(
                        target.span(),
                        eco_format!("no component in use has the namespace `{namespace}`"),
                    );
                };
                let key = keyword(access.field().get(), access.field().span())?;
                if gives(component, &key) {
                    return word(key, Some(component.manifest.namespace()));
                }
                (key, access.field().span(), vec![component])
            }
            other => {
                return bail(
                    other.span(),
                    "`word` takes the key of a word, such as `word(page)` or \
                     `word(theme.listen)`",
                );
            }
        };
        let known: Vec<&str> = among
            .iter()
            .flat_map(|c| &c.declarations.locale_strings)
            .map(|s| s.key.as_str())
            .collect();
        let error = EvalError::new(at, eco_format!("no word `{key}`"));
        Err(match crate::project::suggest(key.as_str(), &known) {
            Some(close) => error.with_hint(eco_format!("did you mean `{close}`?")),
            None => error.with_hint(
                "a package gives its words in `[words.<key>]` of its manifest, and an \
                 `#element` in its `words` (SPEC §4.5)",
            ),
        }
        .into())
    }

    /// The call that stands for the graphic primitive `name` in the
    /// `content` of page furniture (D-2058-1), counted; `None` for any
    /// other name, and elsewhere.
    fn drawing(&self, name: &str) -> Option<Declared> {
        let n = self.drawings.get()?;
        if !super::template::is_graphic(name) {
            return None;
        }
        self.drawings.set(Some(n + 1));
        Some(Declared::Call(
            Name::new(folio_component::DRAWING_FURNITURE).expect("an identifier"),
            EcoVec::from([Declared::Value(eval::Value::Int(n as i64))]),
        ))
    }

    /// A call: of a function of the standard library, or a keyword with
    /// arguments.
    fn call(&self, call: ast::FuncCall<'_>) -> VResult<Declared> {
        let span = call.span();
        let callee = call.callee();
        // Page furniture's document fields and styled pieces (SPEC §7.8,
        // D-1331-1): `field(doc.title)`, `piece("TEACHER COPY", class:
        // "stamp")`.
        if let ast::Expr::Ident(ident) = callee {
            match ident.get().as_str() {
                "field" => return self.doc_field(call),
                "piece" => return self.piece(call),
                folio_component::WORD_FURNITURE => return self.furniture_word(call),
                name => {
                    if let Some(drawing) = self.drawing(name) {
                        return Ok(drawing);
                    }
                }
            }
        }
        // A page-furniture function qualified with its component:
        // `exam.turn-over()` (SPEC §3.2).
        if let ast::Expr::FieldAccess(access) = callee
            && let ast::Expr::Ident(target) = access.target()
            && let Some(found) = self.furniture_call(target, access.field(), call)?
        {
            return Ok(found);
        }
        let func = match callee {
            ast::Expr::Ident(ident) => {
                match eval::globals(self.db, self.project).get(ident.get()) {
                    Some(eval::Value::Func(
                        func @ (Func::Native(_) | Func::Closure(_) | Func::With(_)),
                    )) => Some(func.clone()),
                    _ => None,
                }
            }
            other => match self.operand(other)? {
                eval::Value::Func(func) => Some(func),
                v => {
                    return bail(
                        other.span(),
                        eco_format!("{} is not a function", ops::a_type(v.type_name())),
                    );
                }
            },
        };

        let Some(func) = func else {
            let ast::Expr::Ident(ident) = callee else {
                unreachable!("other callees are functions");
            };
            let name = keyword(ident.get(), ident.span())?;
            // The argument by which a qualified furniture call records its
            // component is the compiler's own.
            if name.as_str() == folio_component::DRAWING_FURNITURE {
                return bail(
                    ident.span(),
                    eco_format!(
                        "`{name}(..)` is not a value a stylesheet writes; write the graphic \
                         primitive itself, such as `shape(circle((0, 0), 1))`"
                    ),
                );
            }
            if name.as_str() == crate::component::FURNITURE_NAMESPACE {
                return bail(
                    ident.span(),
                    eco_format!(
                        "`{name}(..)` is not a value a stylesheet writes; call a component's \
                         furniture function by its namespace, such as `exam.turn-over()`"
                    ),
                );
            }
            // A page-furniture function of a first-party component the
            // project does not declare (D-1557-1).
            if let Some(host) = crate::db::component_host(self.db, self.project)
                && let Some(undeclared) = host.undeclared_furniture(name.as_str())
            {
                let undeclared =
                    undeclared.at(crate::db::component_insertion(self.db, self.project).as_ref());
                let message = undeclared
                    .message_of(&eco_format!("`{name}()` is a page-furniture function of"));
                return Err(EvalError::undeclared(ident.span(), &undeclared, message).into());
            }
            let mut args = EcoVec::new();
            for arg in call.args().items() {
                match arg {
                    ast::Arg::Pos(expr) => args.push(self.expr(expr)?),
                    _ => {
                        return bail(
                            arg.to_untyped().span(),
                            eco_format!("`{name}(..)` takes values by position only"),
                        );
                    }
                }
            }
            return Ok(Declared::Call(name, args));
        };

        let mut items = EcoVec::new();
        for arg in call.args().items() {
            match arg {
                ast::Arg::Pos(expr) => items.push(Arg {
                    span: expr.span(),
                    name: None,
                    scope: None,
                    value: self.operand(expr)?,
                    spelling: eval::float_spelling(expr),
                }),
                ast::Arg::Named(named) => items.push(Arg {
                    span: named.span(),
                    name: Some(named.name().get().clone()),
                    scope: None,
                    value: self.operand(named.expr())?,
                    spelling: eval::float_spelling(named.expr()),
                }),
                ast::Arg::Spread(spread) => {
                    return bail(spread.span(), "a stylesheet value cannot spread");
                }
            }
        }
        let args = Args::new(span, items);
        eval::call_function(self.db, self.project, self.file.clone(), func, args, span)
            .map(Declared::Value)
            .map_err(Fail::Error)
    }
}

/// A word as a keyword.
fn keyword(text: &str, span: Span) -> VResult<Name> {
    match Name::new(text) {
        Some(name) => Ok(name),
        None => bail(span, eco_format!("`{text}` is not a keyword")),
    }
}

/// Array items: one array value if they are all values, a list otherwise.
fn collect(items: EcoVec<Declared>) -> Declared {
    if items.iter().all(|i| matches!(i, Declared::Value(_))) {
        Declared::Value(eval::Value::Array(
            items
                .into_iter()
                .map(|i| match i {
                    Declared::Value(v) => v,
                    _ => unreachable!(),
                })
                .collect(),
        ))
    } else {
        Declared::List(items)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edit_distance() {
        assert_eq!(distance("accent", "acent"), 1);
        assert_eq!(distance("a", "b"), 1);
        assert_eq!(distance("", "abc"), 3);
    }

    #[test]
    fn coercion_and_checks() {
        let placement = PropertyType::Keyword(EcoVec::from([Name::new("wrap").unwrap()]));
        assert_eq!(
            coerce(Value::Str("wrap".into()), &placement, true),
            Value::Keyword(Name::new("wrap").unwrap())
        );
        let numbering = PropertyType::AnyOf(EcoVec::from([PropertyType::None, PropertyType::Str]));
        let decimal = Declared::Keyword(Name::new("decimal").unwrap());
        assert_eq!(
            check(&decimal, &numbering, false).unwrap_err(),
            "expected none | str, found keyword `decimal`"
        );
        // Stylesheets write keywords bare.
        assert!(
            check(
                &Declared::Value(eval::Value::Str("wrap".into())),
                &placement,
                false
            )
            .is_err()
        );
        let font = PropertyType::List(Box::new(PropertyType::Str));
        assert_eq!(
            coerce(Value::Str("A".into()), &font, false),
            Value::Array(EcoVec::from([Value::Str("A".into())]))
        );
        let em = Declared::Value(eval::Value::Length(eval::Length::em(
            folio_component::Em::new(2.0),
        )));
        assert_eq!(
            compute(&em, Abs::pt(11.0)).unwrap(),
            Value::Length(Abs::pt(22.0))
        );
        // `rem` is the root's font size, whatever the element's.
        let mut mixed = eval::Length::rem(folio_component::Em::new(1.5));
        mixed.em = folio_component::Em::new(1.0);
        let mixed = Declared::Value(eval::Value::Length(mixed));
        let sizes = Sizes {
            font: Abs::pt(8.0),
            root: Abs::pt(10.0),
        };
        assert_eq!(
            compute_sized(&mixed, sizes).unwrap(),
            Value::Length(Abs::pt(23.0))
        );
    }

    /// A `rem` part counts in the sign checks as an `em` part does: a font
    /// size of `1rem - 1em` may be negative, so it is refused.
    #[test]
    fn rem_lengths_are_checked_for_sign() {
        let range = |declared: &Declared| {
            let computed = check(declared, &PropertyType::Length, false).unwrap();
            out_of_range("font-size", declared, &computed, false)
        };
        let mut length = eval::Length::rem(folio_component::Em::new(1.0));
        length.em = folio_component::Em::new(-1.0);
        assert!(range(&Declared::Value(eval::Value::Length(length))).is_some());
        let rem = eval::Length::rem(folio_component::Em::new(1.2));
        assert!(range(&Declared::Value(eval::Value::Length(rem))).is_none());
    }

    #[test]
    fn lengths_are_bounded() {
        let length = |pt: f64, em: f64| {
            let mut length = eval::Length::em(folio_component::Em::new(em));
            length.abs = Abs::pt(pt);
            Declared::Value(eval::Value::Length(length))
        };
        let size = Abs::pt(10.0);
        for pt in [MAX_LENGTH, -MAX_LENGTH, 0.0] {
            assert_eq!(
                compute(&length(pt, 0.0), size).unwrap(),
                Value::Length(Abs::pt(pt))
            );
        }
        let error = "this length is beyond ±1000000pt (about 350 m), the limit of a length";
        for pt in [MAX_LENGTH + 1.0, -MAX_LENGTH - 1.0, 1e300, -1e300] {
            assert_eq!(compute(&length(pt, 0.0), size).unwrap_err(), error);
        }
        // An `em` length is bounded at the font size it is computed at.
        let em = length(0.0, 100_000.0);
        assert!(compute(&em, size).is_ok());
        assert_eq!(compute(&em, Abs::pt(11.0)).unwrap_err(), error);
        // Inside lists too.
        let list = Declared::List(EcoVec::from([length(1.0, 0.0), length(2e6, 0.0)]));
        assert_eq!(compute(&list, size).unwrap_err(), error);
    }
}
