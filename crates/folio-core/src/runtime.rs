//! The checks of dynamic elements and inputs (SPEC §10.5, §10.6), made
//! per build over what its variant shows:
//!
//! - a trigger `on(<label>)` names a dynamic element that publishes a
//!   press count;
//! - a published-value reference, `<timer:task>.remaining`, names a value
//!   its element's signature declares;
//! - a trigger or reference whose element the variant hides follows SPEC
//!   §4.5: an error in strict mode, a warning otherwise, and the trigger
//!   never fires or the value stays at its default;
//! - an input stands on an explicit `#slide` (1.0, §16.1), and an input
//!   scope such as `#inputs` inside one;
//! - two inputs of one scope do not share a name.
//!
//! They read the document tree after Select, as the component lints do
//! (`crate::lint`), and the document before it, which tells an element the
//! variant hides from a label that names nothing.

use std::collections::HashMap;

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{BODY, Registered, RuntimeSignature};
use folio_syntax::Span;

use crate::component::ComponentHost;
use crate::db::{Build, Db, component_host};
use crate::diag::{self, Diagnostic};
use crate::eval::{Content, Element, Node, Value};
use crate::model::document;
use crate::project::FormattingMode;

/// The code of the checks' diagnostics.
pub const CODE: &str = "dynamic-element";

/// Checks the dynamic elements and inputs of a build, whose variant shows
/// the document tree `root`.
pub(crate) fn check(db: &dyn Db, build: Build<'_>, root: &Element) {
    let project = build.project(db);
    let Some(host) = component_host(db, project).as_ref() else {
        return;
    };
    let dynamic = |element: &Element| -> Option<&Registered> {
        let namespace = element.name.namespace.as_ref()?;
        host.components()
            .find(|c| &c.manifest.namespace() == namespace)
            .filter(|c| c.runtime_decl(element.name.name.as_str()).is_some())
    };
    // The labelled elements the variant shows, and every label of the
    // document before Select.
    let mut shown: HashMap<EcoString, &Element> = HashMap::new();
    walk(root, &mut |element, _| {
        if let Some(label) = &element.label {
            shown.entry(label.clone()).or_insert(element);
        }
    });
    let full = document(
        db,
        project,
        build.variant(db).clone(),
        build.version(db).clone(),
    );
    let mut all: HashMap<EcoString, EcoString> = HashMap::new();
    if let Some(doc) = full {
        walk(&doc.root, &mut |element, _| {
            if let Some(label) = &element.label {
                all.entry(label.clone())
                    .or_insert_with(|| element.name.to_string().into());
            }
        });
    }
    let strict = project.manifest(db).formatting.mode.v == FormattingMode::Strict;
    let cx = Cx {
        host,
        shown: &shown,
        all: &all,
        strict,
        variant: build.variant(db).as_ref().map(|v| v.to_string()),
    };

    let mut out = Vec::new();
    // Triggers and references, in every field of every element.
    walk(root, &mut |element, _| {
        for (key, value) in element.fields.iter() {
            if key.as_str() == BODY {
                continue;
            }
            refs(value, &mut |r| out.extend(cx.check(r, element.span)));
        }
    });
    // Inputs and their scopes.
    let mut scopes: HashMap<usize, Vec<(EcoString, Span)>> = HashMap::new();
    let opens_scope = |element: &Element| is_scope(host, element).is_some();
    scope_walk(root, None, &mut 0, &opens_scope, &mut |element, scope| {
        let Some(component) = dynamic(element).or_else(|| is_scope(host, element)) else {
            return;
        };
        let name = &element.name;
        let input_scope = component.is_input_scope(name.name.as_str());
        let input = component
            .runtime_decl(name.name.as_str())
            .is_some_and(|d| d.input);
        if !input && !input_scope {
            return;
        }
        let Some((id, _)) = scope else {
            out.push(
                Diagnostic::error(
                    element.span,
                    if input {
                        eco_format!(
                            "`{name}` is an input, which only an explicit `#slide` can hold in \
                             this version"
                        )
                    } else {
                        eco_format!(
                            "`{name}` groups inputs, which only an explicit `#slide` can hold \
                             in this version"
                        )
                    },
                )
                .with_code(CODE)
                .with_hint("put it in a `#slide[..]`; slides that a `slide-break` rule makes hold no inputs"),
            );
            return;
        };
        if input && let Some(Value::Str(input_name)) = element.field("name") {
            let seen = scopes.entry(id).or_default();
            if let Some((_, first)) = seen.iter().find(|(n, _)| n == input_name) {
                out.push(
                    Diagnostic::error(
                        element.span,
                        eco_format!("two inputs in this scope are named `{input_name}`"),
                    )
                    .with_code(CODE)
                    .with_related(*first, "the first is here")
                    .with_hint(
                        "give each input of a slide, or of an `#inputs[..]`, a name of its own",
                    ),
                );
            } else {
                seen.push((input_name.clone(), element.span));
            }
        }
    });
    for diagnostic in out {
        diag::report(db, diagnostic);
    }
}

/// What the checks of triggers and references read.
struct Cx<'a> {
    host: &'a ComponentHost,
    shown: &'a HashMap<EcoString, &'a Element>,
    all: &'a HashMap<EcoString, EcoString>,
    strict: bool,
    variant: Option<String>,
}

/// A trigger or reference found in a field.
enum Ref<'a> {
    /// `on(<label>)`.
    Presses(&'a EcoString),
    /// `<label>.name`.
    Value(&'a EcoString, &'a str),
}

impl Cx<'_> {
    fn check(&self, r: Ref<'_>, span: Span) -> Option<Diagnostic> {
        let label = match r {
            Ref::Presses(label) | Ref::Value(label, _) => label,
        };
        let Some(element) = self.shown.get(label) else {
            return Some(self.missing(&r, label, span));
        };
        let Some(signature) = self.signature(element) else {
            return Some(
                Diagnostic::error(
                    span,
                    eco_format!(
                        "`<{label}>` labels {}, which publishes no values",
                        a_name(&element.name.to_string())
                    ),
                )
                .with_code(CODE)
                .with_related(element.span, "it is here")
                .with_hint(
                    "triggers and `bind:` read dynamic elements, such as a countdown or an input",
                ),
            );
        };
        match r {
            Ref::Presses(_) if signature.presses().is_none() => Some(
                Diagnostic::error(
                    span,
                    eco_format!(
                        "`on(<{label}>)` starts on a press of `<{label}>`, but `{}` publishes no \
                         press count",
                        element.name
                    ),
                )
                .with_code(CODE)
                .with_related(element.span, "it is here")
                .with_hint(
                    "a button publishes its presses: `#button(\"next\", label: [Next]) <next>`",
                ),
            ),
            Ref::Value(_, value) if signature.get(value).is_none() => {
                let names: Vec<String> = signature
                    .values
                    .iter()
                    .map(|v| format!("`{}`", v.name))
                    .collect();
                let mut diagnostic = Diagnostic::error(
                    span,
                    eco_format!("`{}` publishes no value `{value}`", element.name),
                )
                .with_code(CODE)
                .with_related(element.span, "it is here");
                if !names.is_empty() {
                    diagnostic =
                        diagnostic.with_hint(eco_format!("it publishes {}", names.join(", ")));
                }
                Some(diagnostic)
            }
            _ => None,
        }
    }

    /// The diagnostic of a trigger or reference whose label the variant
    /// does not show.
    fn missing(&self, r: &Ref<'_>, label: &EcoString, span: Span) -> Diagnostic {
        let Some(name) = self.all.get(label) else {
            return Diagnostic::error(span, eco_format!("no element is labelled `<{label}>`"))
                .with_code(CODE);
        };
        let shows = match &self.variant {
            Some(variant) => eco_format!("variant `{variant}`"),
            None => "the document".into(),
        };
        let message = match r {
            Ref::Presses(_) => eco_format!(
                "`<{label}>` names {} that {shows} does not show, so this trigger never fires",
                a_name(name)
            ),
            Ref::Value(_, value) => eco_format!(
                "`<{label}>` names {} that {shows} does not show, so `{value}` stays at its \
                 default",
                a_name(name)
            ),
        };
        let diagnostic = if self.strict {
            Diagnostic::error(span, message)
        } else {
            Diagnostic::warning(span, message)
        };
        diagnostic.with_code(CODE)
    }

    /// The signature of a dynamic element; `None` for another element.
    fn signature(&self, element: &Element) -> Option<RuntimeSignature> {
        let namespace = element.name.namespace.as_ref()?;
        let component = self
            .host
            .components()
            .find(|c| &c.manifest.namespace() == namespace)?;
        let behaviour = component.runtime(element.name.name.as_str())?;
        Some(behaviour.signature(&crate::eval::instance_view(element)))
    }
}

/// The component of an element that is an input scope.
fn is_scope<'h>(host: &'h ComponentHost, element: &Element) -> Option<&'h Registered> {
    let namespace = element.name.namespace.as_ref()?;
    host.components()
        .find(|c| &c.manifest.namespace() == namespace)
        .filter(|c| c.is_input_scope(element.name.name.as_str()))
}

/// The triggers and references in a value.
fn refs<'v>(value: &'v Value, f: &mut impl FnMut(Ref<'v>)) {
    match value {
        Value::Dict(dict) => {
            match (
                dict.get(crate::eval::TRIGGER),
                dict.get("target"),
                dict.get(crate::eval::PUBLISHED),
                dict.get("value"),
            ) {
                (Some(Value::Str(trigger)), Some(Value::Label(label)), _, _) if trigger == "on" => {
                    f(Ref::Presses(label));
                }
                (_, _, Some(Value::Label(label)), Some(Value::Str(name))) => {
                    f(Ref::Value(label, name));
                }
                _ => {
                    for (_, v) in dict.iter() {
                        refs(v, f);
                    }
                }
            }
        }
        Value::Array(items) => {
            for item in items.iter() {
                refs(item, f);
            }
        }
        _ => {}
    }
}

/// Calls `f` on every element of a tree, an element before what it holds,
/// with the element that holds it.
fn walk<'e>(element: &'e Element, f: &mut impl FnMut(&'e Element, Option<&'e Element>)) {
    fn inner<'e>(
        element: &'e Element,
        parent: Option<&'e Element>,
        f: &mut impl FnMut(&'e Element, Option<&'e Element>),
    ) {
        f(element, parent);
        for (_, value) in element.fields.iter() {
            for child in contents(value) {
                for node in child.nodes() {
                    if let Node::Element(inner_element) = node {
                        inner(inner_element, Some(element), f);
                    }
                }
            }
        }
    }
    inner(element, None, f);
}

/// The content a field's value holds.
fn contents(value: &Value) -> EcoVec<&Content> {
    match value {
        Value::Content(content) => EcoVec::from([content]),
        Value::Array(items) => items.iter().flat_map(contents).collect(),
        _ => EcoVec::new(),
    }
}

/// Calls `f` on every element of a tree with its scope of inputs (SPEC
/// §10.6): the innermost input scope or explicit `#slide` around it, by a
/// number of its own and its span; `None` outside every slide.
fn scope_walk<'e>(
    element: &'e Element,
    scope: Option<(usize, Span)>,
    next: &mut usize,
    opens_scope: &impl Fn(&Element) -> bool,
    f: &mut impl FnMut(&'e Element, Option<(usize, Span)>),
) {
    f(element, scope);
    let is_slide = element.name.namespace.is_none() && element.name.name.as_str() == "slide";
    // An input scope opens a scope only inside a slide, where it may
    // stand; one outside is reported, and holds no scope.
    let opens = is_slide || (scope.is_some() && opens_scope(element));
    let inner = if opens {
        *next += 1;
        Some((*next, element.span))
    } else {
        scope
    };
    for (_, value) in element.fields.iter() {
        for content in contents(value) {
            for node in content.nodes() {
                if let Node::Element(child) = node {
                    scope_walk(child, inner, next, opens_scope, f);
                }
            }
        }
    }
}

/// A noun phrase for an element's name: "a `heading`", "an `inputs.slider`".
fn a_name(name: &str) -> String {
    let article = match name.chars().next() {
        Some('a' | 'e' | 'i' | 'o' | 'u') => "an",
        _ => "a",
    };
    format!("{article} `{name}`")
}

/// What a dynamic element shows on a static target, by the stylesheet's
/// `fallback` (SPEC §10.5).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub enum Shown {
    /// Its content: the fallback its component made, which evaluation
    /// lowered into it (`fallback: auto`), or an element that is not
    /// dynamic.
    Own,
    /// Nothing (`fallback: none`).
    Nothing,
    /// Text in its place: a stylesheet's (`fallback: text("5 minutes")`),
    /// or its caption where its own fallback is no caption (`fallback:
    /// caption`).
    Text(EcoString),
}

/// What the dynamic element `element` shows on a static target where its
/// computed `fallback` is `fallback`: for the text stage, which lays it
/// out in PDF, and for the Office writers, which read the styled tree.
pub fn static_fallback(
    db: &dyn Db,
    project: crate::db::Project,
    element: &Element,
    fallback: Option<&folio_component::Value>,
) -> Shown {
    use folio_component::Value as Style;
    let Some(fallback) = fallback.filter(|f| !matches!(f, Style::Auto)) else {
        return Shown::Own;
    };
    let Some(namespace) = element.name.namespace.as_ref() else {
        return Shown::Own;
    };
    let Some(host) = component_host(db, project).as_ref() else {
        return Shown::Own;
    };
    let Some(behaviour) = host
        .components()
        .find(|c| &c.manifest.namespace() == namespace)
        .and_then(|c| c.runtime(element.name.name.as_str()))
    else {
        return Shown::Own;
    };
    match fallback {
        Style::None => Shown::Nothing,
        Style::Str(text) => Shown::Text(text.clone()),
        Style::Call(_, args) => match args.as_slice() {
            [Style::Str(text)] => Shown::Text(text.clone()),
            _ => Shown::Own,
        },
        Style::Keyword(k) if k.as_str() == "caption" => {
            let own = crate::eval::static_fallback(behaviour, element);
            if own.caption {
                return Shown::Own;
            }
            // The label, a colon, and what its fallback shows.
            let label = own
                .label
                .as_ref()
                .and_then(|label| element.field(label.as_str()))
                .and_then(|value| match value {
                    Value::Content(content) => Some(content.plain_text()),
                    Value::Str(s) => Some(s.clone()),
                    _ => None,
                })
                .filter(|label| !label.trim().is_empty());
            let body = match element.field(BODY) {
                Some(Value::Content(content)) => content.plain_text(),
                _ => EcoString::new(),
            };
            match label {
                Some(label) => Shown::Text(eco_format!("{}: {}", label.trim(), body.trim())),
                None => Shown::Own,
            }
        }
        _ => Shown::Own,
    }
}
