//! Dynamic elements in evaluation (SPEC §10.3, §10.5, §10.6): the values
//! that start conditions and `bind:` write, and the static fallback of a
//! dynamic element, which the core lowers into its content when it
//! evaluates an instance.
//!
//! A start condition is a dictionary with a `trigger` key: `on-step(2)`
//! is `(trigger: "on-step", step: 2)`, `on(<done>)` is `(trigger:
//! "on", target: <done>)`, and `on-click` and `manual` are `(trigger:
//! "on-click")` and `(trigger: "manual")`. A published value is read by
//! its element's label and its name, `<quiz:score>.points`, which is
//! `(published: <quiz:score>, value: "points")`. Both are plain values,
//! so that a component's view holds them (§3.2) and the checks of
//! `crate::runtime` read them from the document.
//!
//! The fallback is lowered once, when an instance is evaluated, for every
//! static target alike: PDF lays it out as the element's content, and the
//! Office writers find it as built-in content, which the generic mapping
//! of SPEC §3.5 exports. A stylesheet's `fallback` property overrides it
//! later, in the build of each target (§10.5).

use ecow::{EcoString, eco_format};
use folio_component::{
    BODY, ElementKind, FallbackPiece, FallbackWord, Location, Name, QualifiedName,
    RuntimeBehaviour, StaticFallback, Target,
};
use folio_syntax::Span;

use super::content::{Content, Element, Node};
use super::error::{EvalError, EvalResult};
use super::library::native;
use super::value::{Arg, Args, Dict, Value};
use super::vm::Vm;
use crate::db::component_host;
use crate::locate::Origin;

/// The key of a start condition that says what starts it.
pub(crate) const TRIGGER: &str = "trigger";
/// The key of a published-value reference that names its element.
pub(crate) const PUBLISHED: &str = "published";

/// The start conditions of SPEC §10.3, after every other meaning of their
/// names, as the track functions of content are: `on-step` and `on` are
/// functions, `on-click` and `manual` values.
pub(super) fn start_condition(name: &str) -> Option<Value> {
    match name {
        "on-step" => Some(native("on-step", on_step)),
        "on" => Some(native("on", on)),
        "on-click" | "manual" => Some(trigger(name, [])),
        _ => None,
    }
}

/// A start condition with its trigger and other keys.
fn trigger<const N: usize>(kind: &str, rest: [(&str, Value); N]) -> Value {
    let mut dict = Dict::new();
    dict.insert(TRIGGER.into(), Value::Str(kind.into()));
    for (key, value) in rest {
        dict.insert(key.into(), value);
    }
    Value::Dict(dict)
}

/// `on-step(n)`: when step `n` of the slide is entered moving forward.
fn on_step(_: &mut Vm<'_>, args: &mut Args) -> EvalResult<Value> {
    let span = args.span;
    let step: i64 = args.expect("step")?;
    if step < 1 {
        return Err(EvalError::new(span, "steps count from 1").into());
    }
    Ok(trigger("on-step", [("step", Value::Int(step))]))
}

/// `on(<label>)`: when the labelled element's press count goes up.
fn on(_: &mut Vm<'_>, args: &mut Args) -> EvalResult<Value> {
    let span = args.span;
    match args.eat() {
        Some(Arg {
            value: Value::Label(label),
            ..
        }) => Ok(trigger("on", [("target", Value::Label(label))])),
        Some(Arg { value, span, .. }) => Err(EvalError::new(
            span,
            eco_format!(
                "`on` takes the label of the element whose presses start it, not {}",
                value.type_name()
            ),
        )
        .with_hint("write the label in angle brackets: `on(<next>)`")
        .into()),
        None => Err(EvalError::new(span, "missing argument: the label of a button").into()),
    }
}

/// The reference to a value that the element labelled `label` publishes:
/// `<quiz:score>.points` (SPEC §10.6).
pub(super) fn published(label: EcoString, name: &str) -> Value {
    let mut dict = Dict::new();
    dict.insert(PUBLISHED.into(), Value::Label(label));
    dict.insert("value".into(), Value::Str(name.into()));
    Value::Dict(dict)
}

/// The label and value name of a published-value reference made by
/// [`published`]; `None` for any other dictionary.
pub(super) fn published_parts(dict: &Dict) -> Option<(EcoString, EcoString)> {
    match (dict.get(PUBLISHED), dict.get("value")) {
        (Some(Value::Label(label)), Some(Value::Str(value))) => {
            Some((label.clone(), value.clone()))
        }
        _ => None,
    }
}

impl Vm<'_> {
    /// The instance `element` with its static fallback as its content,
    /// when it is a dynamic element (SPEC §10.5); else the instance as it
    /// is.
    pub(super) fn lowered(&mut self, mut element: Element) -> EvalResult<Element> {
        let Some(namespace) = element.name.namespace.clone() else {
            return Ok(element);
        };
        let Some(host) = component_host(self.db, self.project) else {
            return Ok(element);
        };
        let Some(component) = host
            .components()
            .find(|c| c.manifest.namespace() == namespace)
        else {
            return Ok(element);
        };
        let Some(behaviour) = component.runtime(element.name.name.as_str()) else {
            return Ok(element);
        };
        // One that its component draws shows its drawing on every target, and
        // keeps the content it is drawn from.
        if host.generates(&element.name)
            && !crate::package::is_package(self.db, self.project, component)
        {
            return Ok(element);
        }
        let span = element.span;
        if let Some(Value::Content(body)) = element.fields.get(BODY)
            && !body.is_empty()
        {
            return Err(EvalError::new(
                span,
                eco_format!(
                    "`{}` takes no content: on a static target it shows what its component \
                     makes of its fields",
                    element.name
                ),
            )
            .with_hint("a stylesheet changes what it shows with `fallback`")
            .into());
        }
        if let Some(body) = self.dynamic(&mut element)? {
            element.fields.insert(BODY.into(), Value::Content(body));
            return Ok(element);
        }
        let view = super::generate::flat(&element);
        let fallback = fallback(behaviour, &view);
        let content = self.fallback_content(&fallback, &element, span)?;
        element.fields.insert(BODY.into(), Value::Content(content));
        Ok(element)
    }

    /// A static fallback as content: its pieces, after its label and a
    /// colon where it is a caption.
    pub(super) fn fallback_content(
        &mut self,
        fallback: &StaticFallback,
        element: &Element,
        span: Span,
    ) -> EvalResult<Content> {
        let mut pieces = Content::new();
        for piece in &fallback.pieces {
            match piece {
                FallbackPiece::Text(t) => pieces.extend(text(t, span)),
                FallbackPiece::Field(field) => {
                    if let Some(content) = field_content(element, field, span) {
                        pieces.extend(content);
                    }
                }
                FallbackPiece::Quantity { value, unit } => {
                    pieces.extend(self.quantity_content(*value, unit.as_deref(), true, span)?);
                }
                FallbackPiece::Word(word) => {
                    let lang = self.project.manifest(self.db).project.lang.v.language();
                    pieces.extend(text(fallback_word(*word, &lang), span));
                }
                FallbackPiece::Picture {
                    file,
                    alt,
                    link,
                    camera,
                } => {
                    pieces.extend(self.fallback_picture(
                        element,
                        file,
                        alt,
                        (link.as_ref(), *camera),
                        span,
                    )?);
                }
                _ => {}
            }
        }
        // A caption: the label, and a colon before the pieces where there
        // are any.
        let label = fallback
            .label
            .as_ref()
            .filter(|_| fallback.caption)
            .and_then(|label| field_content(element, label, span))
            .filter(|content| !content.is_empty());
        let mut out = Content::new();
        if let Some(label) = label {
            out.extend(label);
            if !pieces.is_empty() {
                out.extend(text(": ", span));
            }
        }
        out.extend(pieces);
        // An input that would show nothing shows its name.
        if out.is_empty()
            && let Some(Value::Str(name)) = element.field("name")
        {
            out.extend(text(name, span));
        }
        Ok(out)
    }

    /// The picture of a fallback: an `image` of the file that the field
    /// `file` names, or the box of a missing image where it names none,
    /// which is no fault and so reports nothing; in a `link` where the
    /// picture opens an address, and marked where it stands for a camera's.
    fn fallback_picture(
        &mut self,
        element: &Element,
        file: &Name,
        alt: &EcoString,
        (link, camera): (Option<&EcoString>, bool),
        span: Span,
    ) -> EvalResult<Content> {
        let alt = ("alt", Value::Str(alt.clone()));
        let mut image = match element.field(file.as_str()) {
            Some(Value::Str(path)) => {
                self.builtin("image", [("path", Value::Str(path.clone())), alt], span)?
            }
            _ => Content::node(Node::Element(Element {
                name: QualifiedName::unqualified(Name::new("image").expect("a name")),
                kind: ElementKind::Inline,
                fields: [
                    ("path", Value::Str(EcoString::new())),
                    alt,
                    (super::MISSING, Value::Bool(true)),
                ]
                .into_iter()
                .map(|(name, value)| (name.into(), value))
                .collect(),
                label: None,
                span,
                location: Location::DETACHED,
                origin: Origin::default(),
            })),
        };
        if camera {
            image = mark_camera(image);
        }
        match link {
            Some(dest) => self.builtin(
                "link",
                [
                    ("dest", Value::Str(dest.clone())),
                    (BODY, Value::Content(image)),
                ],
                span,
            ),
            None => Ok(image),
        }
    }
}

/// The content of an `image` marked as a camera's ([`super::CAMERA`]).
fn mark_camera(image: Content) -> Content {
    match image.nodes() {
        [Node::Element(element)] => {
            let mut element = element.clone();
            element
                .fields
                .insert(super::CAMERA.into(), Value::Bool(true));
            Content::node(Node::Element(element))
        }
        _ => image,
    }
}

/// What a dynamic element shows on a static target: its component's
/// fallback, the same for every static target (see the module docs).
pub(crate) fn fallback(
    behaviour: &dyn RuntimeBehaviour,
    view: &folio_component::Instance,
) -> StaticFallback {
    behaviour.fallback(view, Target::Pdf)
}

/// A word of a fallback in a language, English for one the core has no
/// words in.
pub(crate) fn fallback_word(word: FallbackWord, lang: &str) -> &'static str {
    match (word, lang) {
        (FallbackWord::On, "pl") => "wł.",
        (FallbackWord::Off, "pl") => "wył.",
        (FallbackWord::On, _) => "on",
        (FallbackWord::Off, _) => "off",
        _ => "",
    }
}

/// The content of a field of an instance: its content, or a string as
/// text.
fn field_content(element: &Element, field: &Name, span: Span) -> Option<Content> {
    match element.field(field.as_str())? {
        Value::Content(content) => Some(content.clone()),
        Value::Str(s) => Some(text(s, span)),
        _ => None,
    }
}

fn text(t: &str, span: Span) -> Content {
    Content::node(Node::Text {
        text: t.into(),
        span,
    })
}
