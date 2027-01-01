//! The checks of dynamic elements and inputs (SPEC §10.5, §10.6), made
//! per build over what its variant shows:
//!
//! - a trigger `on(<label>)` names a dynamic element that publishes a
//!   press count;
//! - a published-value reference, `<quiz:score>.points`, names a value
//!   its element's signature declares;
//! - a trigger or reference whose element the variant hides follows SPEC
//!   §4.5: an error in strict mode, a warning otherwise, and the trigger
//!   never fires or the value stays at its default;
//! - an input stands on a `#slide` (1.0, §16.1), and an input
//!   scope such as `#inputs` inside one;
//! - two inputs of one scope do not share a name.
//!
//! They read the document tree after Select, as the component lints do
//! (`crate::lint`), and the document before it, which tells an element the
//! variant hides from a label that names nothing.

use std::collections::{HashMap, HashSet};

use ecow::{EcoString, eco_format};
use folio_component::{Abs, BODY, Name, QualifiedName, Registered, RuntimeSignature};
use folio_syntax::Span;

use crate::component::ComponentHost;
use crate::db::{Build, Db, Project, component_host};
use crate::diag::{self, Diagnostic};
use crate::eval::{Content, Element, Node, Value};
use crate::model::document;
use crate::project::FormattingMode;

mod animate;
mod links;

mod scenes;
mod sites;
mod timed;
mod track;

pub use self::animate::{Animation, Frame, animations, frame, frame_area, paint_frames};
pub use self::scenes::{
    Scene, SceneDrawing, Schedule, clicks, drawn, hidden_at_start, scene, schedule,
};
pub(crate) use self::sites::nested_starts;
pub use self::sites::{
    BindSite, EmbedPicture, LinkSite, Site, StartSite, area, embed_pictures, paint, sites,
};
pub(crate) use self::timed::moments;
pub use self::timed::{follows, left_still, playable, restyled_by};
pub use self::track::live_area;

/// The code of the checks' diagnostics.
pub const CODE: &str = "dynamic-element";

/// Checks the dynamic elements and inputs of a build, whose variant shows
/// the document tree `root`.
pub(crate) fn check(db: &dyn Db, build: Build<'_>, root: &Element) {
    let project = build.project(db);
    let Some(host) = component_host(db, project).as_ref() else {
        return;
    };
    // Nothing to check in a document without triggers, references, live
    // regions, dynamic elements or inputs (#967).
    let Some(uses) = crate::model::uses(
        db,
        project,
        build.variant(db).clone(),
        build.version(db).clone(),
    ) else {
        return;
    };
    let runtime = |name: &QualifiedName| {
        name.namespace.as_ref().is_some_and(|namespace| {
            host.components()
                .find(|c| &c.manifest.namespace() == namespace)
                .is_some_and(|c| {
                    c.runtime_decl(name.name.as_str()).is_some()
                        || c.is_input_scope(name.name.as_str())
                })
        })
    };
    if !uses.refs && !uses.builtin("live") && !uses.names.iter().any(runtime) {
        return;
    }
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
    // Triggers and references, in every field of every element, each
    // list and dictionary an element's fields share looked at once.
    walk(root, &mut |element, _| {
        let mut seen = Seen::new();
        for (key, value) in element.fields.iter() {
            if key.as_str() == BODY {
                continue;
            }
            refs(value, &mut seen, &mut |r| {
                out.extend(cx.check(r, element.span))
            });
        }
        // A component reads a dictionary by keys that are names, so one
        // that isn't would leave its start condition out without a word.
        nested_starts(element, &mut |path, _| {
            if Name::new(path).is_none() {
                out.push(
                    Diagnostic::error(
                        element.span,
                        eco_format!("`{path}` holds a start condition, and its keys must be names"),
                    )
                    .with_code(CODE)
                    .with_hint("write a name of letters, digits and hyphens, such as `from-above`"),
                );
            }
        });
    });
    // Inputs and their scopes.
    let mut scopes: HashMap<usize, Vec<(EcoString, Span)>> = HashMap::new();
    let opens_scope = |element: &Element| is_scope(host, element).is_some();
    scope_walk(root, None, &mut 0, &opens_scope, &mut |element, scope| {
        // A live region reads the inputs of its slide (SPEC §10.6).
        if element.name.namespace.is_none()
            && element.name.name.as_str() == "live"
            && scope.is_none()
        {
            out.push(
                Diagnostic::error(
                    element.span,
                    "a live region reads the inputs of its slide, so only a `#slide` can hold it",
                )
                .with_code(CODE)
                .with_hint("put it in a `#slide[..]`"),
            );
            return;
        }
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
                        eco_format!("`{name}` is an input, which only a `#slide` can hold")
                    } else {
                        eco_format!("`{name}` groups inputs, which only a `#slide` can hold")
                    },
                )
                .with_code(CODE)
                .with_hint("put it in a `#slide[..]`"),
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
    // The dynamic elements of packages, as the build tried them.
    walk(root, &mut |element, _| {
        let Some(found) = crate::eval::dynamic::found(db, project, element) else {
            return;
        };
        if let Some(problem) = &found.problem {
            if !out.contains(problem) {
                out.push(problem.clone());
            }
        } else if let Some(state) = found.missing.first() {
            out.push(
                Diagnostic::error(
                    element.span,
                    eco_format!(
                        "`{}` did not reach its state `{state}` in the events a build tries, so \
                         its slide cannot keep room for it",
                        element.name
                    ),
                )
                .with_code(CODE)
                .with_hint(
                    "a build runs its timed events, clicks on it and sets the values it binds to \
                     the ends of their ranges, 64 events at most; bring the state nearer, or \
                     leave it out of the element's `states`",
                ),
            );
        }
    });
    out.extend(static_states(db, build, host, root));
    if build.target(db) == folio_component::Target::Live {
        let mut live = Vec::new();
        let mut rendered = HashSet::new();
        walk(root, &mut |element, _| {
            let builtin = element.name.namespace.is_none();
            if (dynamic(element).is_some() && is_dynamic(db, project, element))
                || (builtin && matches!(element.name.name.as_str(), "live" | "animate"))
            {
                live.push(element);
            }
            if builtin && element.name.name.as_str() == "live" {
                walk(element, &mut |inner, _| {
                    rendered.insert(inner.location);
                });
                rendered.remove(&element.location);
            }
        });
        out.extend(unseen(db, build, &live));
        let is = |name: &str| live.iter().any(|e| e.name.name.as_str() == name);
        if is("animate") {
            out.extend(animate::unplayed(db, build));
        }
        out.extend(unpainted(db, build, &rendered));
    }
    for diagnostic in out {
        diag::report(db, diagnostic);
    }
}

/// The errors of `static-state` on the elements that a build shows (SPEC
/// §10.5, D-1712-2), at its declaration: a name that is no state the element
/// declares, and a state of a package's element that no event a build tries
/// brings it to; and a warning where the element has no states at all.
fn static_states(
    db: &dyn Db,
    build: Build<'_>,
    host: &ComponentHost,
    root: &Element,
) -> Vec<Diagnostic> {
    let property = crate::style::builtin_id!("static-state");
    let mut out = Vec::new();
    let Some(styled) = crate::style::styles(db, build).as_ref() else {
        return out;
    };
    let mut set = HashMap::new();
    fn find<'a>(
        node: &'a crate::style::StyledNode,
        props: &crate::style::Properties,
        property: crate::style::PropId,
        out: &mut HashMap<folio_component::Location, &'a folio_component::Value>,
    ) {
        if matches!(node.name, crate::style::NodeName::Element(_))
            && let Some(value) = node.style.value(props, property)
            && !matches!(value, folio_component::Value::Auto)
        {
            out.entry(node.location).or_insert(value);
        }
        for child in &node.children {
            find(child, props, property, out);
        }
    }
    find(&styled.root, &styled.properties, property, &mut set);
    if set.is_empty() {
        return out;
    }
    walk(root, &mut |element, _| {
        let Some(value) = set.remove(&element.location) else {
            return;
        };
        let name = &element.name;
        let states: Vec<&str> = name
            .namespace
            .as_ref()
            .and_then(|namespace| {
                host.components()
                    .find(|c| &c.manifest.namespace() == namespace)
            })
            .filter(|c| c.runtime_decl(name.name.as_str()).is_some())
            .map(|c| c.states(name.name.as_str()))
            .unwrap_or_default()
            .iter()
            .map(|state| state.as_str())
            // The core's own, which no package declares.
            .filter(|state| {
                *state != crate::package::dynamic::PAUSED
                    || element.field(crate::eval::dynamic::SUBJECT).is_none()
            })
            .collect();
        let at = || {
            let explained = crate::style::explain(db, build, element.location)?;
            let mut entries = explained.entries.into_iter();
            entries.find(|e| e.property == property)?.declaration
        };
        // Checked where it is computed.
        let folio_component::Value::Keyword(state) = value else {
            return;
        };
        let diagnostic = if states.is_empty() {
            Diagnostic::warning(
                Span::detached(),
                eco_format!("`{name}` has no states, so `static-state` does nothing on it"),
            )
            .with_hint("set it on the element whose state changes")
        } else if states.contains(&state.as_str()) {
            let unmet = element.field(crate::eval::dynamic::SUBJECT).is_some()
                && crate::eval::dynamic::view_in(db, build.project(db), element, state).is_none();
            if !unmet {
                return;
            }
            Diagnostic::error(
                Span::detached(),
                eco_format!(
                    "no event a build tries brings this `{name}` to its state `{state}`, so \
                     nothing can show it there"
                ),
            )
            .with_related(element.span, "it is here")
        } else {
            let listed: Vec<String> = states.iter().map(|state| format!("`{state}`")).collect();
            Diagnostic::error(
                Span::detached(),
                eco_format!("`{name}` has no state `{state}`"),
            )
            .with_hint(eco_format!("its states are {}", listed.join(", ")))
        };
        let mut diagnostic = diagnostic.with_code(CODE);
        diagnostic.span = at().map_or(element.span, |at| at.span).into();
        if !out.contains(&diagnostic) {
            out.push(diagnostic);
        }
    });
    out
}

/// The errors of the elements `live` of a live build, which change on their
/// own, that `visibility: hidden` hides, by a rule or by one on component
/// states (SPEC §10.5, D-1712-1): they would still run and take clicks where
/// nothing is seen.
fn unseen(db: &dyn Db, build: Build<'_>, live: &[&Element]) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    if live.is_empty() {
        return out;
    }
    let Some(selected) = crate::pipeline::select(db, build) else {
        return out;
    };
    let props = &selected.styled.properties;
    let root = &selected.styled.root;
    let hint = "show and hide it with `#only` or `#uncover`, or hide what stands beside it";
    let hidden = crate::style::invisible(props, root, &HashMap::new());
    for element in live.iter().filter(|e| hidden.contains(&e.location)) {
        out.push(
            Diagnostic::error(
                element.span,
                eco_format!(
                    "`visibility: hidden` hides this `{}`, which would still run",
                    element.name
                ),
            )
            .with_code(CODE)
            .with_hint(hint),
        );
    }
    let Some(states) = crate::style::state_styles(db, build) else {
        return out;
    };
    let visibility = crate::style::builtin_id!("visibility");
    let index = |i: usize| u32::try_from(i).unwrap_or(u32::MAX);
    for group in &states.groups {
        for (e, element) in group.elements.iter().enumerate() {
            for (r, rule) in element.rules.iter().enumerate() {
                let mut declarations = rule.rule.rule.declarations.iter();
                let Some(decl) = declarations.rfind(|d| d.prop == visibility) else {
                    continue;
                };
                // What the rule hides alone.
                let alone = [(index(e), index(r))].into_iter().collect();
                let style = crate::style::state_style(db, build, group.root, alone);
                let restyled = style.iter().flat_map(|style| &style.restyled);
                let restyled = restyled.map(|(at, style)| (*at, style)).collect();
                let hides = crate::style::invisible(props, root, &restyled);
                let found = live
                    .iter()
                    .find(|e| hides.contains(&e.location) && !hidden.contains(&e.location));
                let Some(found) = found else {
                    continue;
                };
                let error = Diagnostic::error(
                    decl.span,
                    eco_format!(
                        "this hides a `{}`, which would still run while it is hidden",
                        found.name
                    ),
                )
                .with_code(CODE)
                .with_related(found.span, "it is here")
                .with_hint(hint);
                if !out.contains(&error) {
                    out.push(error);
                }
            }
        }
    }
    out
}

/// A warning for each rule on component states that matches content of a live
/// region, `rendered`: the region shows its own rendering of its values,
/// which no state restyles (SPEC §10.6, D-1712-1).
fn unpainted(
    db: &dyn Db,
    build: Build<'_>,
    rendered: &HashSet<folio_component::Location>,
) -> Vec<Diagnostic> {
    let mut out: Vec<Diagnostic> = Vec::new();
    let Some(states) = crate::style::state_styles(db, build) else {
        return out;
    };
    let elements = states.groups.iter().flat_map(|group| &group.elements);
    for element in elements.filter(|e| rendered.contains(&e.location)) {
        for rule in &element.rules {
            let span = rule.rule.rule.selector_span;
            if out.iter().any(|d| d.span == span.into()) {
                continue;
            }
            out.push(
                Diagnostic::warning(
                    span,
                    "this rule matches content of a live region, which a state does not restyle",
                )
                .with_code(CODE)
                .with_hint("bind the element's value in the region and choose the look there"),
            );
        }
    }
    out
}

/// The state of a dynamic element of a package after an event (SPEC
/// §10.5): what the package's `on` answers, from the element's fields and
/// the state it had. Where the package fails, or draws what the build did
/// not lay out, the state it had, with why in its view's `problem`.
pub fn respond(
    db: &dyn Db,
    project: Project,
    element: &QualifiedName,
    fields: &folio_component::Instance,
    state: &folio_component::StateBlob,
    event: &folio_component::Event,
) -> folio_component::StateBlob {
    match &element.namespace {
        Some(namespace) => crate::eval::dynamic::respond(
            db,
            project,
            namespace,
            &element.name,
            fields,
            state,
            event,
        ),
        None => state.clone(),
    }
}

/// The state of a dynamic element of a package that an edit kept, with the
/// words it shows after the edit; any other element's as it is.
pub fn reworded(
    db: &dyn Db,
    project: Project,
    element: &QualifiedName,
    fields: &folio_component::Instance,
    state: &folio_component::StateBlob,
) -> folio_component::StateBlob {
    match &element.namespace {
        Some(namespace) => {
            crate::eval::dynamic::reworded(db, project, namespace, &element.name, fields, state)
        }
        None => state.clone(),
    }
}

/// Makes a dynamic element of a package ready to answer events: what
/// [`respond`] reads of the build's trying it is worked out now and not at
/// its first event, while an audience waits.
pub fn ready(
    db: &dyn Db,
    project: Project,
    element: &QualifiedName,
    fields: &folio_component::Instance,
) {
    if let Some(namespace) = &element.namespace {
        crate::eval::dynamic::ready(db, project, namespace, &element.name, fields);
    }
}

/// The views a dynamic element of a package was tried in as its document
/// was built, the first the one it starts in; empty for any other element.
pub fn tried_views(db: &dyn Db, project: Project, site: &Site) -> Vec<folio_component::View> {
    crate::eval::dynamic::views(db, project, &site.element)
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
                .with_hint("triggers and `bind:` read dynamic elements, such as an input"),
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
        let view = crate::eval::instance_view(element);
        behaviour.runs(&view).then(|| behaviour.signature(&view))
    }
}

/// The component of an element that is an input scope.
pub(crate) fn is_scope<'h>(host: &'h ComponentHost, element: &Element) -> Option<&'h Registered> {
    let namespace = element.name.namespace.as_ref()?;
    host.components()
        .find(|c| &c.manifest.namespace() == namespace)
        .filter(|c| c.is_input_scope(element.name.name.as_str()))
}

/// The lists and dictionaries a walk has looked at in one element's
/// fields, by their storage: a value shares its parts, and `a = (a, a)`
/// forty times is a list of 2^40 items (#491), so each is looked at once
/// per element. Another element that holds the same list is walked again,
/// so that what it holds is checked in its own place.
type Seen = HashSet<(usize, usize)>;

/// The triggers and references in a value, but in the lists and
/// dictionaries of `seen`, which it adds those it looks at to.
fn refs<'v>(value: &'v Value, seen: &mut Seen, f: &mut impl FnMut(Ref<'v>)) {
    match value {
        Value::Dict(dict) if seen.insert((dict.storage(), dict.len())) => {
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
                        refs(v, seen, f);
                    }
                }
            }
        }
        Value::Array(items) if seen.insert((items.storage(), items.len())) => {
            for item in items.iter() {
                refs(item, seen, f);
            }
        }
        _ => {}
    }
}

/// Calls `f` on every element of a tree, an element before what it holds,
/// with the element that holds it.
pub(crate) fn walk<'e>(element: &'e Element, f: &mut impl FnMut(&'e Element, Option<&'e Element>)) {
    fn inner<'e>(
        element: &'e Element,
        parent: Option<&'e Element>,
        f: &mut impl FnMut(&'e Element, Option<&'e Element>),
    ) {
        f(element, parent);
        let mut seen = Seen::new();
        for (_, value) in element.fields.iter() {
            for child in value.contents_unseen(&mut seen) {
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

/// Calls `f` on every element of a tree with its scope of inputs (SPEC
/// §10.6): the innermost input scope or `#slide` around it, by a
/// number of its own and the element; `None` outside every slide.
fn scope_walk<'e>(
    element: &'e Element,
    scope: Option<(usize, &'e Element)>,
    next: &mut usize,
    opens_scope: &impl Fn(&Element) -> bool,
    f: &mut impl FnMut(&'e Element, Option<(usize, &'e Element)>),
) {
    f(element, scope);
    let is_slide = element.name.namespace.is_none() && element.name.name.as_str() == "slide";
    // An input scope opens a scope only inside a slide, where it may
    // stand; one outside is reported, and holds no scope.
    let opens = is_slide || (scope.is_some() && opens_scope(element));
    let inner = if opens {
        *next += 1;
        Some((*next, element))
    } else {
        scope
    };
    let mut seen = Seen::new();
    for (_, value) in element.fields.iter() {
        for content in value.contents_unseen(&mut seen) {
            for node in content.nodes() {
                if let Node::Element(child) = node {
                    scope_walk(child, inner, next, opens_scope, f);
                }
            }
        }
    }
}

/// An input of a build (SPEC §10.6): where it stands, its name and the
/// scope that its name is unique in, by which a live presentation keeps
/// its value across recompiles ("Values persist across recompiles, keyed
/// by scope and name").
///
/// It is `#[non_exhaustive]`: [`inputs`] makes it.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct InputSite {
    /// The input's element, such as `inputs.slider`.
    pub element: QualifiedName,
    /// Its name, unique in its scope.
    pub name: EcoString,
    /// Where it was made.
    pub span: Span,
    /// Which instance of the document tree it is.
    pub location: folio_component::Location,
    /// Where its scope was made: the innermost input scope or `#slide`
    /// around it, whose node identity a host takes for the scope's.
    pub scope: Span,
    /// Which instance of its scope's node the scope is, counted from 0 in
    /// the order of the document before Select, telling apart the slides
    /// that one loop makes: an edit inside the loop's body, or Select
    /// leaving out an earlier slide, keeps it, while an iteration or call
    /// added before it, or a script condition on `variant` that drops one,
    /// renumbers it. A scope the count did not reach has its location's
    /// instance with the top bit set, which no count reaches.
    pub scope_instance: u64,
}

/// The inputs that a build's variant shows, in document order, each with
/// its scope (SPEC §10.6); an input outside every slide, which the build
/// reports, or without a name, is left out, and so is an input whose
/// name its scope has given an earlier input, which the build reports
/// too. Empty where the document could not be styled.
pub fn inputs(db: &dyn Db, build: Build<'_>) -> Vec<InputSite> {
    let project = build.project(db);
    let Some(host) = component_host(db, project).as_ref() else {
        return Vec::new();
    };
    let Some(root) = crate::pipeline::selected_root(db, build) else {
        return Vec::new();
    };
    let is_input = |element: &Element| {
        let Some(namespace) = element.name.namespace.as_ref() else {
            return false;
        };
        host.components()
            .find(|c| &c.manifest.namespace() == namespace)
            .and_then(|c| c.runtime_decl(element.name.name.as_str()))
            .is_some_and(|d| d.input)
    };
    let opens_scope = |element: &Element| is_scope(host, element).is_some();
    let mut seen: HashSet<(usize, EcoString)> = HashSet::new();
    // Each scope's instance: how many slides or input scopes its node made
    // before it in the document before Select, so that every variant
    // counts alike. A location's own instance mixes in the spans of the
    // loops and calls that made it, which an edit inside them renumbers.
    let mut made: HashMap<Span, u64> = HashMap::new();
    let mut instances: HashMap<folio_component::Location, u64> = HashMap::new();
    let full = document(
        db,
        project,
        build.variant(db).clone(),
        build.version(db).clone(),
    );
    if let Some(doc) = full {
        // The scopes that `scope_walk` opens: slides, and input scopes
        // inside them.
        scope_walk(
            &doc.root,
            None,
            &mut 0,
            &opens_scope,
            &mut |element, scope| {
                let is_slide =
                    element.name.namespace.is_none() && element.name.name.as_str() == "slide";
                if is_slide || (scope.is_some() && opens_scope(element)) {
                    let count = made.entry(element.span).or_default();
                    instances.insert(element.location, *count);
                    *count += 1;
                }
            },
        );
    }
    let mut out = Vec::new();
    scope_walk(root, None, &mut 0, &opens_scope, &mut |element, scope| {
        let Some((id, scope)) = scope else {
            return;
        };
        if !is_input(element) {
            return;
        }
        let Some(Value::Str(name)) = element.field("name") else {
            return;
        };
        if !seen.insert((id, name.clone())) {
            return;
        }
        out.push(InputSite {
            element: element.name.clone(),
            name: name.clone(),
            span: element.span,
            location: element.location,
            scope: scope.span,
            scope_instance: instances
                .get(&scope.location)
                .copied()
                .unwrap_or(scope.location.instance | 1 << 63),
        });
    });
    out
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
    build: Build<'_>,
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
    let Some(host) = component_host(db, build.project(db)).as_ref() else {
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
                .and_then(|label| Some((label.as_str(), element.field(label.as_str())?)))
                .and_then(|(label, value)| match value {
                    Value::Content(content) => Some(field_text(db, build, element, label, content)),
                    Value::Str(s) => Some(s.clone()),
                    _ => None,
                })
                .filter(|label| !label.trim().is_empty());
            let body = match element.field(BODY) {
                Some(Value::Content(content)) => field_text(db, build, element, BODY, content),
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

/// The text of a field of an element as it is shown, with the quotation
/// marks of its language.
fn field_text(
    db: &dyn Db,
    build: Build<'_>,
    element: &Element,
    field: &str,
    content: &Content,
) -> EcoString {
    let at = crate::style::TextPlace::new(element.location, field);
    content.shown_text(crate::style::languages(db, build), &at)
}

/// How many renderings of a dynamic element the box of `reserve: auto` is
/// measured from at most: every combination of its published values'
/// extremes up to this many, and each value's extremes with the others at
/// their defaults beyond (SPEC §10.5).
const MAX_RENDERINGS: usize = 256;

/// Whether `element` is dynamic: whether its component gives it a runtime
/// behaviour (SPEC §10.5).
pub(crate) fn is_dynamic(db: &dyn Db, project: Project, element: &Element) -> bool {
    let Some(namespace) = element.name.namespace.as_ref() else {
        return false;
    };
    component_host(db, project).as_ref().is_some_and(|host| {
        host.components()
            .find(|c| &c.manifest.namespace() == namespace)
            .and_then(|c| c.runtime(element.name.name.as_str()))
            .is_some_and(|behaviour| behaviour.runs(&crate::eval::instance_view(element)))
    })
}

/// The texts a dynamic element shows at the extremes of its published
/// values, its words in the document's language `lang`, as evaluation
/// lowers them, and its numbers in the format `format` of its text and its
/// quantities in the form `keyword` chooses (D-1647-1), as
/// plain text that the text stage measures for `reserve` (SPEC §10.5);
/// `None` for an element that is not dynamic or whose text does not depend
/// on its values. States change paint only (§3.5), so one rendering
/// stands for every state.
pub(crate) fn renderings(
    db: &dyn Db,
    build: Build<'_>,
    element: &Element,
    lang: &str,
    format: &folio_math::NumberFormat,
    keyword: &dyn Fn(&str) -> Option<EcoString>,
) -> Option<Vec<EcoString>> {
    use folio_component::{Value as Plain, ValueKind};
    let project = build.project(db);
    if let Some(texts) = crate::eval::dynamic::tried_texts(db, project, element) {
        return Some(texts);
    }
    let namespace = element.name.namespace.as_ref()?;
    let host = component_host(db, project).as_ref()?;
    let behaviour = host
        .components()
        .find(|c| &c.manifest.namespace() == namespace)?
        .runtime(element.name.name.as_str())?;
    let view = crate::eval::instance_view(element);
    let signature = behaviour.signature(&view);
    // The values each published value is tried at: its default and the
    // ends of its range, both booleans, every option.
    let choices: Vec<(Name, Vec<Plain>)> = signature
        .values
        .iter()
        .map(|value| {
            let mut at = vec![value.default.clone()];
            match (&value.kind, value.range) {
                (ValueKind::Number, Some((lo, hi))) => {
                    at.extend([Plain::Number(lo.into()), Plain::Number(hi.into())]);
                }
                (ValueKind::Duration, Some((lo, hi))) => {
                    at.extend([Plain::Duration(lo.into()), Plain::Duration(hi.into())]);
                }
                (ValueKind::Bool, _) => at.extend([Plain::Bool(false), Plain::Bool(true)]),
                (ValueKind::Choice(options), _) => {
                    at.extend(options.iter().take(MAX_RENDERINGS).cloned().map(Plain::Str));
                }
                _ => {}
            }
            at.dedup();
            (value.name.clone(), at)
        })
        .collect();
    let defaults: Vec<(Name, Plain)> = choices
        .iter()
        .map(|(name, at)| (name.clone(), at[0].clone()))
        .collect();
    let product = choices
        .iter()
        .try_fold(1usize, |n, (_, at)| n.checked_mul(at.len()))
        .filter(|&n| n <= MAX_RENDERINGS);
    let mut combinations: Vec<Vec<(Name, Plain)>> = Vec::new();
    if product.is_some() {
        combinations.push(Vec::new());
        for (name, at) in &choices {
            combinations = combinations
                .into_iter()
                .flat_map(|combination| {
                    at.iter().map(move |value| {
                        let mut next = combination.clone();
                        next.push((name.clone(), value.clone()));
                        next
                    })
                })
                .collect();
        }
    } else {
        for (i, (name, at)) in choices.iter().enumerate() {
            for value in at {
                let mut combination = defaults.clone();
                combination[i] = (name.clone(), value.clone());
                combinations.push(combination);
            }
        }
    }
    let mut texts: Vec<EcoString> = Vec::new();
    for combination in &combinations {
        let pieces = behaviour.text(&view, combination)?;
        let text = plain_pieces(&pieces, element, lang, format, keyword, db, build);
        if !texts.contains(&text) {
            texts.push(text);
        }
    }
    Some(texts)
}

/// Pieces of a dynamic element's text as plain text: a quantity as the
/// maths function `qty` writes it as text (`45°`, `12 m s⁻¹`).
fn plain_pieces(
    pieces: &[folio_component::FallbackPiece],
    element: &Element,
    lang: &str,
    format: &folio_math::NumberFormat,
    keyword: &dyn Fn(&str) -> Option<EcoString>,
    db: &dyn Db,
    build: Build<'_>,
) -> EcoString {
    use folio_component::FallbackPiece;
    let mut out = EcoString::new();
    for piece in pieces {
        match piece {
            FallbackPiece::Text(text) => out.push_str(text),
            FallbackPiece::Field(field) => match element.field(field.as_str()) {
                Some(Value::Content(content)) => {
                    out.push_str(&field_text(db, build, element, field.as_str(), content));
                }
                Some(Value::Str(s)) => out.push_str(s),
                _ => {}
            },
            FallbackPiece::Quantity { value, unit } => {
                if let Some(text) = crate::components_cx::plain_quantity(
                    db,
                    build.project(db),
                    *value,
                    unit.as_deref(),
                    format,
                    keyword,
                ) {
                    out.push_str(&text);
                }
            }
            FallbackPiece::Word(word) => {
                out.push_str(crate::eval::fallback_word(*word, lang));
            }
            _ => {}
        }
    }
    out
}

/// The box `reserve` gives a dynamic element, from its computed value and
/// the width of its string where it is one; `None` for `auto`, the largest
/// rendering's box, which every rendering fits. A single length is a
/// width, two a width and a height.
pub(crate) struct Reserved {
    /// Its width; `None` for a share of the body's width, which the text
    /// stage does not know.
    pub width: Option<Abs>,
    /// Its height, where `reserve` gives one.
    pub height: Option<Abs>,
}

impl Reserved {
    /// The box of a computed `reserve`, with `string` the width of its
    /// string where it is one.
    pub(crate) fn of(
        reserve: Option<&folio_component::Value>,
        string: Option<Abs>,
    ) -> Option<Self> {
        use folio_component::Value as Style;
        let width = |value: &Style| match value {
            Style::Length(width) => Some(Some(*width)),
            Style::Ratio(_) => Some(None),
            _ => None,
        };
        match reserve? {
            Style::Array(items) => match items.as_slice() {
                [w] => Some(Self {
                    width: width(w)?,
                    height: None,
                }),
                [w, Style::Length(height)] => Some(Self {
                    width: width(w)?,
                    height: Some(*height),
                }),
                _ => None,
            },
            Style::Str(_) => Some(Self {
                width: Some(string?),
                height: None,
            }),
            other => Some(Self {
                width: width(other)?,
                height: None,
            }),
        }
    }
}

/// The diagnostic of a dynamic element whose rendering `text`, `width`
/// wide at a font size of `size`, does not fit the box `reserve` gives it
/// (SPEC §10.5): an error under `overflow: error`, nothing under `clip`
/// or `shrink`, which accept it, and a warning otherwise.
pub(crate) fn overflow(
    element: &Element,
    reserved: &Reserved,
    text: &str,
    width: Abs,
    size: Abs,
    overflow: Option<&folio_component::Value>,
) -> Option<Diagnostic> {
    // A hundredth of a point covers the rounding of glyph advances.
    let slack = Abs::pt(0.01);
    let wide = reserved.width.is_some_and(|w| width > w + slack);
    let tall = reserved.height.is_some_and(|h| size > h + slack);
    if !wide && !tall {
        return None;
    }
    let error = match overflow {
        Some(folio_component::Value::Keyword(k)) => match k.as_str() {
            "error" => true,
            "clip" | "shrink" => return None,
            _ => false,
        },
        _ => false,
    };
    let message = if wide {
        eco_format!(
            "`{}` needs {} to show `{text}`, but `reserve` gives it {}",
            element.name,
            points(width),
            points(reserved.width.unwrap_or(width)),
        )
    } else {
        eco_format!(
            "`{}` needs a height of {} to show `{text}`, but `reserve` gives it {}",
            element.name,
            points(size),
            points(reserved.height.unwrap_or(size)),
        )
    };
    let diagnostic = if error {
        Diagnostic::error(element.span, message)
    } else {
        Diagnostic::warning(element.span, message)
    };
    Some(
        diagnostic
            .with_hint(
                "`reserve: auto` takes the box of its largest rendering; a string gives the \
                 width of its widest text",
            )
            .with_code(CODE),
    )
}

/// A length in points, to a tenth.
fn points(length: Abs) -> EcoString {
    let tenths = libm::round(length.to_pt() * 10.0) / 10.0;
    eco_format!("{tenths}pt")
}
