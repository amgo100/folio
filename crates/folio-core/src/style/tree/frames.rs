//! Sampled frames of animations in the Style stage (SPEC §10.3,
//! D-1295-1): where an `#animate`'s computed `animation-frames` is *n*,
//! its function is called at `from` and at the *n* − 1 times between
//! that and `to`, each by a query keyed on the instance and the time
//! ([`crate::eval::sampled`]), as graphic generators are drawn
//! (D-1139-2); evaluation made the final state, at `to`, already. Each
//! state is styled in the final state's place, as the animation's body,
//! in a walk of the build that keeps every node the state does not reach
//! ([`generate::restyle`]), so that every rule matches a state as it
//! matches the final one. The tree keeps the final state, so Select,
//! Resolve and the writers see it alone, as without frames; the other
//! states stand beside it ([`Styled::frames`]), for the text stage, which
//! measures the animation's box from them all. A build whose stylesheets
//! ask for no frames samples nothing.

use super::*;
use crate::eval::{Duration, FrameKey, SampledState, sampled};
use crate::style::PropId;

/// What the locations of the elements of a sampled state are derived
/// from, with the state's place in the high bits.
const STATE_SALT: u64 = 0x7374_6174_6500_0000;

/// Whether an element is an animation, `#animate`.
fn is_animate(element: &Element) -> bool {
    crate::eval::is_animation(element)
}

/// An animation that samples frames, as [`find`] finds it.
struct Site<'a> {
    element: &'a Element,
    /// Its number of frames.
    frames: u32,
    /// The locations of its ancestors.
    path: Vec<Location>,
}

/// The states of the animations of the build of `pre`, its first walk and
/// the `font` declarations it recorded, that sample frames, each but its
/// final one, styled where the final one stands. Empty where none does.
/// Warns, once, at an element other than an animation that
/// `animation-frames` is declared on, as it has no effect there.
pub(super) fn states(
    db: &dyn Db,
    build: Build<'_>,
    pre: &(Styled, EcoVec<(Location, Span)>),
) -> EcoVec<AnimationStates> {
    let (styled, fonts) = pre;
    let props = &styled.properties;
    let project = build.project(db);
    let variant = build.variant(db).clone();
    let version = build.version(db).clone();
    // A document without animations has none to sample, which the
    // document model knows without a walk (#967).
    let animates = crate::model::uses(db, project, variant.clone(), version.clone())
        .as_ref()
        .is_some_and(|uses| uses.builtin("animate"));
    if !animates {
        return EcoVec::new();
    }
    let id = builtin_id!("animation-frames");
    report_elsewhere(db, props, &styled.root, id);
    let Some(doc) = document(db, project, variant, version).as_ref() else {
        return EcoVec::new();
    };
    let mut sites = Vec::new();
    find(
        props,
        id,
        &doc.root,
        &styled.root,
        true,
        &mut Vec::new(),
        &mut sites,
    );
    // Each animation's states but its final one, in order.
    let mut sampled_states: Vec<(usize, Vec<Content>)> = Vec::new();
    for (i, site) in sites.iter().enumerate() {
        if let Some(states) = sample(db, build, site.element, site.frames) {
            sampled_states.push((i, states));
        }
    }
    if sampled_states.is_empty() {
        return EcoVec::new();
    }
    let mut out: Vec<AnimationStates> = sampled_states
        .iter()
        .map(|(i, _)| AnimationStates {
            location: sites[*i].element.location,
            states: EcoVec::new(),
        })
        .collect();
    let mut lost = vec![false; out.len()];
    // One walk per state's place: the `k`th state of every animation
    // that has one, each in its final state's place.
    let most = sampled_states
        .iter()
        .map(|(_, s)| s.len())
        .max()
        .unwrap_or(0);
    for k in 0..most {
        let mut bodies: HashMap<Location, generate::DrawnBody> = HashMap::new();
        let mut affected: HashSet<Location> = HashSet::new();
        for (i, states) in &sampled_states {
            let Some(state) = states.get(k) else {
                continue;
            };
            let site = &sites[*i];
            affected.extend(site.path.iter().copied());
            affected.insert(site.element.location);
            generate::locations_in(state, &mut affected);
            bodies.insert(site.element.location, (state.clone(), EcoVec::new()));
        }
        let root = generate::join(&doc.root, &bodies, &affected);
        let (restyled, _) = generate::restyle(
            db,
            build,
            (styled, fonts),
            root.clone(),
            affected,
            HashMap::new(),
            None,
        );
        for (n, (i, states)) in sampled_states.iter().enumerate() {
            if k >= states.len() {
                continue;
            }
            let site = &sites[*i];
            let found = (|| {
                let element = at_path(&root, &site.path, site.element.location)?;
                let node = node_at_path(&restyled.root, &site.path, site.element.location)?;
                Some((element.clone(), node.clone()))
            })();
            // A state not found where it was styled leaves the animation
            // without frames, as each frame is the state at its place.
            match found {
                Some(state) => out[n].states.push(state),
                None => {
                    if !lost[n] {
                        diag::report(
                            db,
                            Diagnostic::warning(
                                site.element.span,
                                "a sampled state of this animation could not be styled in its \
                                 place, so it shows its final state alone, without frames",
                            ),
                        );
                    }
                    lost[n] = true;
                }
            }
        }
    }
    let mut lost = lost.into_iter();
    out.retain(|states| !lost.next().unwrap_or(false) && !states.states.is_empty());
    out.into_iter().collect()
}

/// The element at `location` below `root` along `path`, the locations of
/// its ancestors from the root.
fn at_path<'a>(root: &'a Element, path: &[Location], location: Location) -> Option<&'a Element> {
    let mut here = root;
    for (depth, step) in path.iter().enumerate() {
        if here.location != *step {
            return None;
        }
        let next = path.get(depth + 1).copied().unwrap_or(location);
        here = element_children(here)
            .into_iter()
            .flat_map(|child| match child {
                Child::Element(e) => vec![e],
                Child::Part(_, content) => content_elements(content).collect(),
            })
            .find(|e| e.location == next)?;
    }
    (here.location == location).then_some(here)
}

/// The node of the element at `location` below `root` along `path`, the
/// locations of its ancestors from the root, through the parts between.
fn node_at_path<'a>(
    root: &'a StyledNode,
    path: &[Location],
    location: Location,
) -> Option<&'a StyledNode> {
    fn find(node: &StyledNode, location: Location) -> Option<&StyledNode> {
        // A child element, or one in a part of the node.
        node.children.iter().find_map(|child| match child.name {
            NodeName::Element(_) if child.location == location => Some(child),
            NodeName::Element(_) => None,
            _ => find(child, location),
        })
    }
    let mut here = root;
    for (depth, step) in path.iter().enumerate() {
        if here.location != *step {
            return None;
        }
        let next = path.get(depth + 1).copied().unwrap_or(location);
        here = find(here, next)?;
    }
    (here.location == location).then_some(here)
}

/// Warns at the first element other than an animation whose computed
/// `animation-frames` is a number, as only an animation samples frames
/// (SPEC §10.3). The property is not inherited, so only a declaration
/// gives another element one.
fn report_elsewhere(db: &dyn Db, props: &Properties, root: &StyledNode, id: PropId) {
    fn first(node: &StyledNode, props: &Properties, id: PropId) -> Option<Span> {
        if let NodeName::Element(name) = &node.name
            && !(name.namespace.is_none() && name.name.as_str() == "animate")
            && matches!(
                node.style.value(props, id),
                Some(folio_component::Value::Int(_))
            )
        {
            return Some(node.span);
        }
        node.children
            .iter()
            .find_map(|child| first(child, props, id))
    }
    if let Some(span) = first(root, props, id) {
        diag::report(
            db,
            Diagnostic::warning(
                span,
                "`animation-frames` has no effect here: only an `#animate` samples frames",
            )
            .with_hint("write the rule for `animate`, such as `animate { animation-frames: 6; }`"),
        );
    }
}

/// Finds the animations of `element`, whose node is `node`, and of all it
/// holds, that the build shows (`shown`: every ancestor shows its
/// content) and whose computed `animation-frames` is a number. An
/// animation inside another is sampled as part of the outer one's states.
fn find<'a>(
    props: &Properties,
    id: PropId,
    element: &'a Element,
    node: &'a StyledNode,
    shown: bool,
    path: &mut Vec<Location>,
    out: &mut Vec<Site<'a>>,
) {
    let shown = shown && generate::displayed(props, node);
    if !shown {
        return;
    }
    if is_animate(element) {
        if let Some(folio_component::Value::Int(n)) = node.style.value(props, id)
            && let Ok(frames) = u32::try_from(*n)
            && frames >= 2
        {
            out.push(Site {
                element,
                frames,
                path: path.clone(),
            });
        }
        return;
    }
    path.push(element.location);
    for (child, child_node) in styled_children(element, node) {
        match child {
            Child::Element(inner) => find(props, id, inner, child_node, shown, path, out),
            Child::Part(_, content) => {
                if !generate::displayed(props, child_node) {
                    continue;
                }
                let mut kids = StyledChildren::new(child_node);
                for inner in content_elements(content) {
                    if let Some(inner_node) = kids.element(inner) {
                        find(props, id, inner, inner_node, shown, path, out);
                    }
                }
            }
        }
    }
    path.pop();
}

/// The states of the animation `element` before its final one, for `n`
/// frames: those at `from` and at `from + (to − from) · k / n` for `k` =
/// 1 … `n` − 1, in order. `None` where it has no times, or a state fails,
/// which is reported: it then shows its final state alone.
fn sample(db: &dyn Db, build: Build<'_>, element: &Element, n: u32) -> Option<Vec<Content>> {
    let (from, to) = crate::eval::times(element)?;
    let project = build.project(db);
    let file = generate::file_of(db, build, element.span);
    let mut out = Vec::new();
    for k in 0..n {
        let time = from + (to - from) * f64::from(k) / f64::from(n);
        let salt = STATE_SALT ^ (u64::from(k + 1) << 40);
        let key = |mode| {
            FrameKey::new(
                db,
                project,
                file.clone(),
                element.clone(),
                Duration(time.into()),
                salt,
                mode,
            )
        };
        let state = match sampled(db, key(None)) {
            SampledState::State(state) => state.clone(),
            SampledState::Failed => return None,
            // The function reads the variant: called for the build's
            // variant and version alone.
            SampledState::NeedsVariant => {
                let mode = Some((build.variant(db).clone(), build.version(db).clone()));
                match sampled(db, key(mode)) {
                    SampledState::State(state) => state.clone(),
                    _ => return None,
                }
            }
        };
        out.push(state);
    }
    Some(out)
}
