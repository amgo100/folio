//! Faces (SPEC §3.2, §10.5, D-1641-1): the drawing of a dynamic element,
//! such as a timer, made by a function of a package.
//!
//! The element a dynamic element's fallback makes for its drawing carries
//! the [`subject`] of the drawing: the dynamic element's plain fields and
//! the states it passes through, each with the values it publishes as it
//! enters it. Where a stylesheet's `face` names a package's face, the core
//! calls the face's function once for each of those states, and the drawing
//! holds the primitives of all of them, each marked with its state: those
//! of the state shown are drawn, and the others are held back, with their
//! room kept. A live presentation calls it again for the view it shows,
//! and moves the primitives of that state to where they then stand; it
//! lays nothing out.
//!
//! The function runs in the evaluator's sandbox with its limits, and knows
//! the time only from the values the element publishes.

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{BODY, Moment, Name, View};
use folio_syntax::Span;

use super::content::{Content, Element, Node};
use super::error::{EvalResult, Stop};
use super::generate::{HELD_BACK, SHOWN_IN, flat, state_list};
use super::graphic::is_primitive;
use super::value::{Arg, Args, Dict, Func, Value};
use super::vm::Vm;
use crate::diag::{self, Diagnostic};
use crate::package::from_plain;

/// The field the core gives the drawing a dynamic element's fallback makes:
/// what a face draws it from ([`subject`]). It is the core's own, which no
/// schema declares and no markup writes.
pub(crate) const SUBJECT: &str = "drawn-of";

/// The keys of a [`subject`]: the fields and the states, and of a state:
/// its names, its values and when it is entered.
const FIELDS: &str = "fields";
const MOMENTS: &str = "moments";
const STATES: &str = "states";
const VALUES: &str = "values";
const AT: &str = "at";

/// What a face draws the dynamic element `owner` from: its plain fields,
/// and the states it passes through, the one it starts in (`start`) among
/// them.
pub(super) fn subject(owner: &Element, start: &View, schedule: &[Moment]) -> Value {
    let mut fields = Dict::new();
    for (name, value) in &flat(owner).fields {
        fields.insert(name.as_str().into(), from_plain(value));
    }
    let known = schedule.iter().any(|m| m.view.states == start.states);
    let moments = schedule
        .iter()
        .cloned()
        .chain((!known).then(|| Moment::unscheduled(start.clone())))
        .map(|moment| {
            let mut dict = Dict::new();
            dict.insert(STATES.into(), state_list(&moment.view.states));
            dict.insert(VALUES.into(), Value::Dict(values(&moment.view)));
            dict.insert(
                AT.into(),
                moment.at.map_or(Value::None, |at| {
                    Value::Duration(super::value::Duration(folio_component::Scalar::new(
                        at.as_secs_f64(),
                    )))
                }),
            );
            Value::Dict(dict)
        })
        .collect();
    let mut subject = Dict::new();
    subject.insert(FIELDS.into(), Value::Dict(fields));
    subject.insert(MOMENTS.into(), Value::Array(moments));
    Value::Dict(subject)
}

/// The values a view publishes, as a script reads them.
fn values(view: &View) -> Dict {
    let mut dict = Dict::new();
    for (name, value) in &view.values {
        dict.insert(name.as_str().into(), from_plain(value));
    }
    dict
}

/// The names of a state of a [`subject`].
fn names(value: Option<&Value>) -> EcoVec<EcoString> {
    match value {
        Some(Value::Array(names)) => names
            .as_slice()
            .iter()
            .filter_map(|name| match name {
                Value::Str(name) => Some(name.clone()),
                _ => None,
            })
            .collect(),
        _ => EcoVec::new(),
    }
}

impl Vm<'_> {
    /// What the face `face` (a package's namespace and the face's name)
    /// draws of `element`, the drawing of a dynamic element: the
    /// primitives of each state it passes through, those of the state of
    /// `shown`, or as laid out of the state it starts in, drawn and the
    /// others held back. `None` where the view is in a state the element's
    /// schedule leaves out, or where the function draws other primitives
    /// for it than for its state as laid out.
    pub(super) fn face(
        &mut self,
        element: &Element,
        (namespace, face): &(Name, Name),
        shown: Option<&View>,
    ) -> EvalResult<Option<Content>> {
        let span = element.span;
        let Some(Value::Dict(subject)) = element.field(SUBJECT) else {
            return Ok(None);
        };
        let Some(Value::Array(moments)) = subject.get(MOMENTS) else {
            return Ok(None);
        };
        let current = match shown {
            Some(view) => view.states.iter().map(|s| s.as_str().into()).collect(),
            None => super::generate::state_names(element, super::generate::START_STATES),
        };
        let mut out = Content::new();
        let mut known = false;
        for moment in moments.as_slice() {
            let Value::Dict(moment) = moment else {
                continue;
            };
            let states = names(moment.get(STATES));
            let entered = match moment.get(VALUES) {
                Some(Value::Dict(values)) => values.clone(),
                _ => Dict::new(),
            };
            let is_current = states == current;
            known |= is_current;
            let laid = self.face_in(
                namespace,
                face,
                subject,
                &states,
                &entered,
                (span, shown.is_none()),
            )?;
            let mut drawn = match shown {
                Some(view) if is_current => {
                    let now = self.face_in(
                        namespace,
                        face,
                        subject,
                        &states,
                        &values(view),
                        (span, false),
                    )?;
                    if !same_shape(&laid, &now) {
                        return Ok(None);
                    }
                    now
                }
                _ => laid,
            };
            mark(&mut drawn, &states, !is_current);
            out.extend(drawn);
        }
        Ok(known.then_some(out))
    }

    /// The primitives a face draws in a state, with the values published.
    /// An error is reported at the face while the drawing is laid out, not
    /// for a live view, which then keeps the page as it is.
    fn face_in(
        &mut self,
        namespace: &Name,
        face: &Name,
        subject: &Dict,
        states: &EcoVec<EcoString>,
        published: &Dict,
        (span, reports): (Span, bool),
    ) -> EvalResult<Content> {
        let packages = crate::package::packages(self.db, self.project);
        let Some((package, decl)) = packages
            .iter()
            .find(|p| &p.namespace() == namespace)
            .and_then(|p| Some((p, p.manifest.faces.iter().find(|f| f.name.v == *face)?)))
        else {
            return Ok(Content::new());
        };
        let what = eco_format!(
            "package `{}`: face `{namespace}.{face}`",
            package.manifest.name.v
        );
        let db = self.db;
        let failed = |mut error: Diagnostic| {
            error.message = eco_format!("{what}: {}", error.message);
            if error.span.is_detached() {
                error.span = decl.function.span;
            }
            if reports {
                diag::report(db, error);
            }
            Stop::Reported
        };
        let closure = super::decl::package_closure(
            self.db,
            self.project,
            &package.entry,
            decl.function.v.as_str(),
        )
        .map_err(failed)?;
        // The element's fields, and over them what it publishes.
        let mut view = match subject.get(FIELDS) {
            Some(Value::Dict(fields)) => fields.clone(),
            _ => Dict::new(),
        };
        for (name, value) in published.iter() {
            view.insert(name.clone(), value.clone());
        }
        let state = states.first().cloned().map_or(Value::None, Value::Str);
        view.insert("state".into(), state);
        view.insert(
            "states".into(),
            Value::Array(states.iter().cloned().map(Value::Str).collect()),
        );
        let lang = self.project.manifest(self.db).project.lang.v.as_str();
        view.insert("lang".into(), Value::Str(lang.into()));
        let args = Args::new(
            span,
            [Arg {
                span,
                name: None,
                scope: None,
                value: Value::Dict(view),
                spelling: None,
            }]
            .into_iter()
            .collect(),
        );
        // Unmemoised: in a live presentation the values differ every tick.
        let unmemoised = std::mem::replace(&mut self.unmemoised, true);
        let called = self.call(Func::Closure(closure), args, span);
        self.unmemoised = unmemoised;
        let hint = "a face's function returns drawing primitives, as the body of `#draw` holds \
                    them, such as `[#path(..) #label(..)]`";
        let content = match called {
            Ok(Value::Content(content)) => content,
            Ok(Value::None) => Content::new(),
            Ok(other) => {
                let message =
                    eco_format!("{} is not a drawing", super::ops::a_type(other.type_name()));
                return Err(failed(
                    Diagnostic::error(decl.function.span, message).with_hint(hint),
                ));
            }
            Err(Stop::Error(error)) => return Err(failed((*error).into())),
            Err(stop) => return Err(stop),
        };
        primitives(content, span).map_err(|message| {
            failed(Diagnostic::error(decl.function.span, message).with_hint(hint))
        })
    }
}

/// The primitives of what a face's function returns, with what lies
/// between them left out, each from the place of the dynamic element: a
/// step that hides the element hides its drawing, and a click on it finds
/// it. An error message for anything else.
fn primitives(content: Content, span: Span) -> Result<Content, EcoString> {
    let mut out = Content::new();
    for node in content.nodes() {
        match node {
            Node::Space(_) | Node::Parbreak(_) => {}
            Node::Text { text, .. } if text.trim().is_empty() => {}
            Node::Element(element) if is_primitive(&element.name) => {
                let mut element = element.clone();
                if element.name.name.as_str() == "group"
                    && let Some(Value::Content(body)) = element.fields.get(BODY)
                {
                    let body = primitives(body.clone(), span)?;
                    element.fields.insert(BODY.into(), Value::Content(body));
                }
                element.span = span;
                out.extend(Content::node(Node::Element(element)));
            }
            Node::Element(element) => {
                return Err(eco_format!("`{}` is not a drawing primitive", element.name));
            }
            _ => return Err("text is not a drawing primitive".into()),
        }
    }
    Ok(out)
}

/// Marks each primitive with the states it is shown in, all of them at once,
/// as one name (a view in some of them draws other primitives), and whether
/// the view it was drawn for is in others.
fn mark(content: &mut Content, states: &EcoVec<EcoString>, held_back: bool) {
    for element in content.elements_mut() {
        if element.name.name.as_str() == "group" {
            element.fields.update(BODY, false, |body| {
                if let Value::Content(body) = body {
                    mark(body, states, held_back);
                }
            });
            continue;
        }
        element.fields.insert(
            SHOWN_IN.into(),
            Value::Array(std::iter::once(Value::Str(states.join(" ").into())).collect()),
        );
        element
            .fields
            .insert(HELD_BACK.into(), Value::Bool(held_back));
    }
}

/// Whether two drawings hold the same primitives, which may stand in other
/// places and, for a label, show other text: a live view of one is painted
/// from the layout of the other.
fn same_shape(a: &Content, b: &Content) -> bool {
    let elements = |content: &Content| -> Vec<Element> {
        content
            .nodes()
            .iter()
            .filter_map(|node| match node {
                Node::Element(element) => Some(element.clone()),
                _ => None,
            })
            .collect()
    };
    let (a, b) = (elements(a), elements(b));
    a.len() == b.len()
        && a.iter().zip(&b).all(|(a, b)| {
            let group = a.name.name.as_str() == "group";
            a.name == b.name
                && a.fields.len() == b.fields.len()
                && a.fields
                    .iter()
                    .zip(b.fields.iter())
                    .all(|((name, x), (other, y))| {
                        name == other
                            && match (x, y) {
                                (Value::Content(x), Value::Content(y)) if group => same_shape(x, y),
                                // A label's words, and where a primitive
                                // stands.
                                (Value::Content(_), Value::Content(_)) => true,
                                (Value::Array(_), Value::Array(_)) => true,
                                (Value::Float(_), Value::Float(_)) => true,
                                (Value::Int(_), Value::Int(_)) => true,
                                (Value::Float(_), Value::Int(_)) => true,
                                (Value::Int(_), Value::Float(_)) => true,
                                (x, y) => x == y,
                            }
                    })
        })
}
