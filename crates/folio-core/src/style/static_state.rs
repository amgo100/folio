//! The state dynamic elements show on static targets (SPEC §10.5,
//! D-1712-2): the one `static-state` names, or the one each starts in. The
//! rules on the states of those views restyle the styled tree before Select,
//! as `:step` rules restyle a step's, so that every stage after it, the leak
//! check and the output hold what one state shows and nothing of the others.

use std::collections::{HashMap, HashSet};

use ecow::EcoVec;
use folio_component::{Location, Name, Target, Value};

use super::tree::{StepDecl, styled_with_steps};
use super::{ComputedStyle, Properties, Styled, StyledNode, builtin_id, styles};
use crate::component::ComponentHost;
use crate::db::{Build, Db, component_host};
use crate::eval::Element;

/// Whether a build shows its dynamic elements in their static states: every
/// build but a live one, which runs them. PowerPoint plays some of them by
/// time ([`Build::played`]), each from the state it starts in. A numbering
/// group's common tree is counted with all in their static states
/// ([`crate::variants::common_build`]).
pub(crate) fn shows_static(db: &dyn Db, build: Build<'_>) -> bool {
    build.target(db) != Target::Live
}

/// Whether a build's document holds an element that can be in a state, so that
/// the builds of others run no query for them (#967).
pub(crate) fn holds_dynamic(db: &dyn Db, build: Build<'_>) -> bool {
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
    (shows_static(db, build) && holds_dynamic(db, build))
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

/// The dynamic elements whose states a build's rules read, each with its
/// states as it starts or in its `static-state`, as `is_static` says.
pub(crate) fn read_states(
    db: &dyn Db,
    build: Build<'_>,
    matched: &super::StateStyles,
    is_static: bool,
) -> Option<HashMap<Location, EcoVec<Name>>> {
    let styled = styles(db, build).as_ref()?;
    let host = component_host(db, build.project(db)).as_ref()?;
    let reads: HashSet<Location> = matched
        .groups
        .iter()
        .flat_map(|group| &group.elements)
        .flat_map(|element| &element.rules)
        .flat_map(|rule| &rule.when)
        .flat_map(|when| when.iter().map(|(read, _)| *read))
        .collect();
    let mut states: HashMap<Location, EcoVec<Name>> = HashMap::new();
    if reads.is_empty() {
        return Some(states);
    }
    let root = crate::pipeline::matched_root(db, build)?;
    let mut nodes = HashMap::new();
    super::state::find_nodes(&styled.root, &reads, &mut nodes);
    crate::runtime::walk(root, &mut |element, _| {
        if reads.contains(&element.location) && !states.contains_key(&element.location) {
            let node = nodes.get(&element.location).filter(|_| is_static);
            let named = node.and_then(|node| named(&styled.properties, &node.style));
            let states_of = states_of(db, build, host, element, named);
            states.insert(element.location, states_of);
        }
    });
    Some(states)
}

/// The declarations that a build's rules on component states give its
/// elements, lowest priority first: those of each rule with a way to match
/// its element, which `holds` is asked of, that holds.
pub(crate) fn decls_where(
    matched: &super::StateStyles,
    holds: &dyn Fn(Location, &super::Condition) -> bool,
) -> HashMap<Location, EcoVec<StepDecl>> {
    let mut out: HashMap<Location, EcoVec<StepDecl>> = HashMap::new();
    for element in matched.groups.iter().flat_map(|group| &group.elements) {
        for matched in &element.rules {
            let rule = &matched.rule.rule;
            let order = rule.priority.order;
            if !rule.declarations.is_empty()
                && matched
                    .when
                    .iter()
                    .any(|when| holds(element.location, when))
            {
                out.entry(element.location)
                    .or_default()
                    .extend(rule.declarations.iter().map(|d| (Some(order), d.clone())));
            }
        }
    }
    out
}

/// Whether an element in `states` is in all of `names`.
pub(crate) fn is_in(states: Option<&EcoVec<Name>>, names: &[Name]) -> bool {
    states.is_some_and(|states| names.iter().all(|name| states.contains(name)))
}

/// The declarations that the rules on component states give a build's
/// elements in the static states of its dynamic elements, lowest priority
/// first; in a deck, with those that PowerPoint plays as they start
/// ([`crate::runtime::moments`]).
#[salsa::tracked(returns(ref))]
fn matched_decls(db: &dyn Db, build: Build<'_>) -> HashMap<Location, EcoVec<StepDecl>> {
    if build.played(db).is_some() {
        return crate::runtime::moments(db, build).start.clone();
    }
    let decls = || {
        let matched = super::state_styles(db, build).as_ref()?;
        let states = read_states(db, build, matched, true)?;
        Some(decls_where(matched, &|_, when| {
            when.iter()
                .all(|(read, names)| is_in(states.get(read), names))
        }))
    };
    decls().unwrap_or_default()
}

/// The styled tree of a build ([`styles`]) with the declarations of some
/// states over it.
pub(crate) fn styled_with(
    db: &dyn Db,
    build: Build<'_>,
    decls: &HashMap<Location, EcoVec<StepDecl>>,
) -> Option<StyledNode> {
    let base = styles(db, build).as_ref()?;
    let targets: HashSet<Location> = decls.keys().copied().collect();
    let mut affected = HashSet::new();
    super::state::holding(&base.root, &targets, &mut Vec::new(), &mut affected);
    styled_with_steps(db, build, decls.clone(), &base.root, affected)
}

/// The styles of a build ([`styles`]) with its dynamic elements in their
/// static states; `None` where no rule applies in them.
#[salsa::tracked(returns(ref))]
fn restyled(db: &dyn Db, build: Build<'_>) -> Option<Styled> {
    let root = styled_with(db, build, matched_decls(db, build))?;
    let base = styles(db, build).as_ref()?;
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
