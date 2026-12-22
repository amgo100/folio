//! The state dynamic elements show on static targets (SPEC §10.5,
//! D-1712-2): the one `static-state` names, or the one each starts in. The
//! rules on the states of those views restyle the styled tree before Select,
//! as `:step` rules restyle a step's, so that every stage after it, the leak
//! check and the output hold what one state shows and nothing of the others.

use std::collections::{HashMap, HashSet};

use ecow::EcoVec;
use folio_component::{Location, Name, Target, Value};

use super::tree::{StepDecl, styled_with_steps};
use super::{ComputedStyle, Properties, Styled, builtin_id, styles};
use crate::component::ComponentHost;
use crate::db::{Build, Db, component_host};
use crate::eval::Element;

/// Whether a build shows its dynamic elements in their static states: a PDF
/// or a Word build. A live build runs them. PowerPoint shows no element in a
/// state until it plays what states restyle (#1712), and what every target shares, a common tree
/// styled without target overlays, does not depend on one.
pub(crate) fn shows_static(db: &dyn Db, build: Build<'_>) -> bool {
    matches!(build.target(db), Target::Pdf | Target::Docx) && !build.untargeted(db)
}

/// Whether a build shows static states and its document holds an element that
/// can be in one, so that others run no query for them (#967).
fn applies(db: &dyn Db, build: Build<'_>) -> bool {
    if !shows_static(db, build) {
        return false;
    }
    let project = build.project(db);
    let (variant, version) = (build.variant(db).clone(), build.version(db).clone());
    let (Some(host), Some(uses)) = (
        component_host(db, project).as_ref(),
        crate::model::uses(db, project, variant, version),
    ) else {
        return false;
    };
    uses.names.iter().any(|name| {
        name.namespace.as_ref().is_some_and(|namespace| {
            host.components()
                .find(|c| &c.manifest.namespace() == namespace)
                .is_some_and(|c| c.runtime_decl(name.name.as_str()).is_some())
        })
    })
}

/// The declarations of [`matched_decls`] for a build that they apply to.
pub(crate) fn static_decls<'db>(
    db: &'db dyn Db,
    build: Build<'db>,
) -> Option<&'db HashMap<Location, EcoVec<StepDecl>>> {
    applies(db, build)
        .then(|| matched_decls(db, build))
        .filter(|decls| !decls.is_empty())
}

/// The state a style's `static-state` names; `None` for `auto`.
pub(crate) fn named(props: &Properties, style: &ComputedStyle) -> Option<Name> {
    match style.value(props, builtin_id!("static-state")) {
        Some(Value::Keyword(state)) => Some(state.clone()),
        _ => None,
    }
}

/// The states a dynamic element is in as it starts, or in `named`, which it
/// declares. Empty where none is met.
fn states_of(
    db: &dyn Db,
    build: Build<'_>,
    host: &ComponentHost,
    element: &Element,
    named: Option<Name>,
) -> EcoVec<Name> {
    let project = build.project(db);
    if element.field(crate::eval::dynamic::SUBJECT).is_some() {
        let view = match named {
            Some(state) => crate::eval::dynamic::view_in(db, project, element, &state),
            None => crate::eval::dynamic::first_view(element),
        };
        return view.map(|view| view.states).unwrap_or_default();
    }
    let name = element.name.name.as_str();
    let Some(component) = element.name.namespace.as_ref().and_then(|namespace| {
        host.components()
            .find(|c| &c.manifest.namespace() == namespace)
    }) else {
        return EcoVec::new();
    };
    match named {
        Some(state) if component.states(name).contains(&state) => EcoVec::from([state]),
        Some(_) => EcoVec::new(),
        None => component
            .runtime(name)
            .map(|behaviour| {
                let fields = crate::eval::instance_view(element);
                behaviour.view(&fields, &behaviour.init(&fields)).states
            })
            .unwrap_or_default(),
    }
}

/// The declarations that the rules on component states give a build's
/// elements in the static states of its dynamic elements, lowest priority
/// first.
#[salsa::tracked(returns(ref))]
fn matched_decls(db: &dyn Db, build: Build<'_>) -> HashMap<Location, EcoVec<StepDecl>> {
    let mut out: HashMap<Location, EcoVec<StepDecl>> = HashMap::new();
    let (Some(matched), Some(styled), Some(host)) = (
        super::state_styles(db, build).as_ref(),
        styles(db, build).as_ref(),
        component_host(db, build.project(db)).as_ref(),
    ) else {
        return out;
    };
    let reads: HashSet<Location> = matched
        .groups
        .iter()
        .flat_map(|group| &group.elements)
        .flat_map(|element| &element.rules)
        .flat_map(|rule| &rule.when)
        .flat_map(|when| when.iter().map(|(read, _)| *read))
        .collect();
    if reads.is_empty() {
        return out;
    }
    let Some(root) = crate::pipeline::matched_root(db, build) else {
        return out;
    };
    let mut nodes = HashMap::new();
    super::state::find_nodes(&styled.root, &reads, &mut nodes);
    let mut states: HashMap<Location, EcoVec<Name>> = HashMap::new();
    crate::runtime::walk(root, &mut |element, _| {
        if reads.contains(&element.location) && !states.contains_key(&element.location) {
            let node = nodes.get(&element.location);
            let named = node.and_then(|node| named(&styled.properties, &node.style));
            let states_of = states_of(db, build, host, element, named);
            states.insert(element.location, states_of);
        }
    });
    let states: HashMap<Location, &[Name]> =
        states.iter().map(|(at, states)| (*at, &**states)).collect();
    for group in &matched.groups {
        for (element, rule) in &group.active(&states) {
            let element = &group.elements[*element as usize];
            let rule = &element.rules[*rule as usize].rule.rule;
            let order = rule.priority.order;
            if !rule.declarations.is_empty() {
                out.entry(element.location)
                    .or_default()
                    .extend(rule.declarations.iter().map(|d| (Some(order), d.clone())));
            }
        }
    }
    out
}

/// The styles of a build ([`styles`]) with its dynamic elements in their
/// static states; `None` where no rule applies in them.
#[salsa::tracked(returns(ref))]
fn restyled(db: &dyn Db, build: Build<'_>) -> Option<Styled> {
    let decls = matched_decls(db, build);
    let base = styles(db, build).as_ref()?;
    let targets: HashSet<Location> = decls.keys().copied().collect();
    let mut affected = HashSet::new();
    super::state::holding(&base.root, &targets, &mut Vec::new(), &mut affected);
    let root = styled_with_steps(db, build, decls.clone(), &base.root, affected)?;
    Some(Styled {
        root,
        ..base.clone()
    })
}

/// The styles that Select and the stages after it read for a build: those of
/// [`styles`], with its dynamic elements in their static states where its
/// target shows them so.
pub fn shown_styles<'db>(db: &'db dyn Db, build: Build<'db>) -> Option<&'db Styled> {
    if static_decls(db, build).is_some()
        && let Some(restyled) = restyled(db, build).as_ref()
    {
        return Some(restyled);
    }
    styles(db, build).as_ref()
}
