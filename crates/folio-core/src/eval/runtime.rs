//! Dynamic elements in evaluation (SPEC §10.3, §10.5, §10.6): the values
//! that start conditions and `bind:` write, and the static fallback of a
//! dynamic element, which the core lowers into its content when it
//! evaluates an instance.
//!
//! A start condition is a dictionary with a `trigger` key: `on-step(2)`
//! is `(trigger: "on-step", step: 2)`, `on(<timer:task>)` is `(trigger:
//! "on", target: <timer:task>)`, and `on-click` and `manual` are `(trigger:
//! "on-click")` and `(trigger: "manual")`. A published value is read by
//! its element's label and its name, `<timer:task>.remaining`, which is
//! `(published: <timer:task>, value: "remaining")`. Both are plain values,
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
    BODY, FallbackElement, FallbackPiece, FallbackWord, Name, RuntimeBehaviour, StaticFallback,
    Target,
};
use folio_syntax::Span;

use super::content::{Content, Element, Node};
use super::error::{EvalError, EvalResult};
use super::generate::{START_STATES, flat, state_list};
use super::library::native;
use super::value::{Arg, Args, Dict, Value};
use super::vm::Vm;
use crate::db::component_host;
use crate::package::from_plain;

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
/// `<timer:task>.remaining` (SPEC §10.6).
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
        let view = flat(&element);
        let fallback = fallback(behaviour, &view);
        let content = self.fallback_content(&fallback, &element, span)?;
        // A field whose content the fallback puts in an element it makes is
        // that element's: it stands in the document once, so that what it
        // holds is numbered once. The field keeps an empty array, which shows
        // nothing, by which a rule (`timer[after]`) and a query see that it
        // was given.
        let mut moved = Vec::new();
        for piece in &fallback.pieces {
            moved_fields(piece, false, &mut moved);
        }
        for field in moved {
            if matches!(element.fields.get(field), Some(Value::Content(c)) if !c.is_empty()) {
                element
                    .fields
                    .insert(field.into(), Value::Array(Default::default()));
            }
        }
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
        let mut pieces = self.fallback_pieces(&fallback.pieces, element, span)?;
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
        out.extend(std::mem::take(&mut pieces));
        // An input that would show nothing shows its name.
        if out.is_empty()
            && let Some(Value::Str(name)) = element.field("name")
        {
            out.extend(text(name, span));
        }
        Ok(out)
    }

    /// The pieces of a static fallback as content.
    fn fallback_pieces(
        &mut self,
        from: &[FallbackPiece],
        element: &Element,
        span: Span,
    ) -> EvalResult<Content> {
        let mut pieces = Content::new();
        for piece in from {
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
                FallbackPiece::Locale(key) => {
                    let lang = self.project.manifest(self.db).project.lang.v.clone();
                    if let Some(word) =
                        locale_word(self.db, self.project, element, lang.as_str(), key)
                    {
                        pieces.extend(text(&word, span));
                    }
                }
                FallbackPiece::Element(made) => {
                    pieces.extend(self.fallback_element(made, element, span)?);
                }
                _ => {}
            }
        }
        Ok(pieces)
    }

    /// An element of the component that the fallback of `owner` makes.
    fn fallback_element(
        &mut self,
        made: &FallbackElement,
        owner: &Element,
        span: Span,
    ) -> EvalResult<Content> {
        let Some(namespace) = owner.name.namespace.clone() else {
            return Ok(Content::new());
        };
        let arg = |name: EcoString, value: Value| Arg {
            span,
            name: Some(name),
            scope: None,
            value,
            spelling: None,
        };
        let mut args = Vec::new();
        for (name, value) in &made.fields {
            args.push(arg(name.as_str().into(), from_plain(value)));
        }
        for (name, pieces) in &made.texts {
            let text = self.fallback_pieces(pieces, owner, span)?.plain_text();
            args.push(arg(name.as_str().into(), Value::Str(text)));
        }
        if !made.body.is_empty() {
            let body = self.fallback_pieces(&made.body, owner, span)?;
            // An element for content the instance does not give, such as a
            // field left out, is left out with it.
            if body.is_empty() {
                return Ok(Content::new());
            }
            args.push(arg(BODY.into(), Value::Content(body)));
        }
        let name = folio_component::QualifiedName::qualified(namespace, made.element.clone());
        let args = Args::new(span, args.into_iter().collect());
        let mut content = self.instantiate(&name, args, span)?;
        // It starts in the states its dynamic element starts in, and a
        // drawing is given what a face reads (SPEC §10.5).
        let host = component_host(self.db, self.project).as_ref();
        let behaviour = host
            .and_then(|host| {
                host.components()
                    .find(|c| Some(&c.manifest.namespace()) == owner.name.namespace.as_ref())
            })
            .and_then(|c| c.runtime(owner.name.name.as_str()));
        if let (Some(behaviour), Some(element)) = (behaviour, content.last_element_mut()) {
            let fields = flat(owner);
            let start = behaviour.view(&fields, &behaviour.init(&fields));
            element
                .fields
                .insert(START_STATES.into(), state_list(&start.states));
            if host.is_some_and(|host| host.generates(&element.name)) {
                element.fields.insert(
                    super::face::SUBJECT.into(),
                    super::face::subject(owner, &start, &behaviour.schedule(&fields)),
                );
            }
        }
        Ok(content)
    }
}

/// The fields whose content a piece of a fallback puts in an element it
/// makes, where it stands `inside` one.
fn moved_fields<'a>(piece: &'a FallbackPiece, inside: bool, out: &mut Vec<&'a str>) {
    match piece {
        FallbackPiece::Field(field) if inside => out.push(field.as_str()),
        FallbackPiece::Element(made) => {
            for piece in made
                .body
                .iter()
                .chain(made.texts.iter().flat_map(|(_, t)| t))
            {
                moved_fields(piece, true, out);
            }
        }
        _ => {}
    }
}

/// A word of the component of `element` in a language, by its key.
pub(crate) fn locale_word(
    db: &dyn crate::db::Db,
    project: crate::db::Project,
    element: &Element,
    lang: &str,
    key: &Name,
) -> Option<EcoString> {
    let namespace = element.name.namespace.as_ref()?;
    let component = component_host(db, project)
        .as_ref()?
        .components()
        .find(|c| &c.manifest.namespace() == namespace)?;
    let lang = folio_text::Lang::new(lang).unwrap_or_else(folio_text::Lang::english);
    crate::locale::component_word(component, &lang, key.as_str()).map(|word| word.text.into())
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
