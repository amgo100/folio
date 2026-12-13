//! Sampled frames of animations in the Style stage (SPEC §10.3,
//! D-1295-1): where an `#animate`'s computed `animation-frames` is *n*,
//! its function is called at `from` and at the *n* − 1 times between
//! that and `to`, each by a query keyed on the instance and the time
//! ([`crate::eval::sampled`]), as graphic generators are drawn
//! (D-1139-2); evaluation made the final state, at `to`, already. Each
//! state is an `animation-frame` element, `frame` its place, joined to
//! the animation's body, and the build is styled again where they stand
//! ([`apply`]), before generators draw, so that what a generator draws in
//! a state is drawn. Then every state but the final one is set beside the
//! tree ([`set_aside`], [`Styled::frames`]): Select, Resolve and the
//! writers see the final state alone, as without frames, and the text
//! stage measures the animation's box from them all and shows the one a
//! page asks for. A build whose stylesheets ask for no frames samples
//! nothing.

use super::*;
use crate::eval::{Duration, FrameKey, Sampled, sampled};
use crate::style::PropId;

/// The element of a sampled state.
pub(crate) const FRAME: &str = "animation-frame";

/// What the location of a state's `animation-frame` element is derived
/// from, with the state's place, beside the animation's location.
const FRAME_SALT: u64 = 0x6672_616d_6500_0000;

/// What the locations of the elements of a sampled state are derived
/// from, with the state's place in the high bits.
const STATE_SALT: u64 = 0x7374_6174_6500_0000;

/// Whether an element is an animation, `#animate`.
fn is_animate(element: &Element) -> bool {
    is_builtin(element, "animate")
}

/// Whether an element is the state of an animation.
pub(crate) fn is_frame(element: &Element) -> bool {
    is_builtin(element, FRAME)
}

/// The build of `pre`, its first walk and the `font` declarations it
/// recorded, with the states of each animation that has frames joined to
/// its body and styled where they stand; `None` where no animation has
/// frames. Warns, once, at an element other than an animation that
/// `animation-frames` is declared on, as it has no effect there.
pub(super) fn apply(
    db: &dyn Db,
    build: Build<'_>,
    pre: &(Styled, EcoVec<(Location, Span)>),
) -> Option<(Styled, EcoVec<(Location, Span)>)> {
    let (styled, fonts) = pre;
    let props = &styled.properties;
    let id = builtin_id!("animation-frames");
    report_elsewhere(db, props, &styled.root, id);
    let project = build.project(db);
    let variant = build.variant(db).clone();
    let version = build.version(db).clone();
    // A document without animations has none to sample, which the
    // document model knows without a walk (#967).
    let animates = crate::model::uses(db, project, variant.clone(), version.clone())
        .as_ref()
        .is_some_and(|uses| uses.builtin("animate"));
    if !animates {
        return None;
    }
    let doc = document(db, project, variant.clone(), version.clone()).as_ref()?;
    let mut sites = Vec::new();
    find(
        props,
        id,
        &doc.root,
        &styled.root,
        &mut Vec::new(),
        &mut sites,
    );
    if sites.is_empty() {
        return None;
    }
    let mut bodies: HashMap<Location, Content> = HashMap::new();
    let mut affected: HashSet<Location> = HashSet::new();
    for (element, n, path) in &sites {
        let Some(body) = states(db, build, element, *n) else {
            continue;
        };
        affected.extend(path.iter().copied());
        affected.insert(element.location);
        generate::locations_in(&body, &mut affected);
        bodies.insert(element.location, body);
    }
    if bodies.is_empty() {
        return None;
    }
    let root = generate::join(&doc.root, &bodies, &affected);
    Some(generate::restyle(
        db,
        build,
        (styled, fonts),
        root,
        affected,
        HashMap::new(),
        None,
    ))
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
/// holds, whose computed `animation-frames` is a number, with that number
/// and the locations of their ancestors. An animation inside another is
/// sampled as part of the outer one's states.
fn find<'a>(
    props: &Properties,
    id: PropId,
    element: &'a Element,
    node: &'a StyledNode,
    path: &mut Vec<Location>,
    out: &mut Vec<(&'a Element, u32, Vec<Location>)>,
) {
    if is_animate(element) {
        if let Some(folio_component::Value::Int(n)) = node.style.value(props, id)
            && let Ok(n) = u32::try_from(*n)
            && n >= 2
        {
            out.push((element, n, path.clone()));
        }
        return;
    }
    path.push(element.location);
    for (child, child_node) in styled_children(element, node) {
        match child {
            Child::Element(inner) => find(props, id, inner, child_node, path, out),
            Child::Part(_, content) => {
                let mut kids = StyledChildren::new(child_node);
                for inner in content_elements(content) {
                    if let Some(inner_node) = kids.element(inner) {
                        find(props, id, inner, inner_node, path, out);
                    }
                }
            }
        }
    }
    path.pop();
}

/// The body of the animation `element` with its `n` frames: the states at
/// `from` and at `from + (to − from) · k / n` for `k` = 1 … `n`, each an
/// `animation-frame` element, the last the final state evaluation made.
/// `None` where it has no function or times, or a state fails, which is
/// reported: it then shows its final state alone.
fn states(db: &dyn Db, build: Build<'_>, element: &Element, n: u32) -> Option<Content> {
    let seconds = |name: &str| match element.field(name) {
        Some(Value::Duration(d)) => Some(d.seconds()),
        _ => None,
    };
    let from = seconds("from").unwrap_or(0.0);
    let to = seconds("to")?;
    let Some(Value::Content(last)) = element.field(BODY) else {
        return None;
    };
    let project = build.project(db);
    let file = generate::file_of(db, build, element.span);
    let mut body = Content::new();
    for k in 0..=n {
        let state = if k == n {
            last.clone()
        } else {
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
            match sampled(db, key(None)) {
                Sampled::State(state) => state.clone(),
                Sampled::Failed => return None,
                // The function reads the variant: called for the build's
                // variant and version alone.
                Sampled::NeedsVariant => {
                    let mode = Some((build.variant(db).clone(), build.version(db).clone()));
                    match sampled(db, key(mode)) {
                        Sampled::State(state) => state.clone(),
                        _ => return None,
                    }
                }
            }
        };
        let mut fields = crate::eval::Dict::new();
        fields.insert("frame".into(), Value::Int(i64::from(k)));
        fields.insert(BODY.into(), Value::Content(state));
        body.extend(Content::node(Node::Element(Element {
            name: QualifiedName::new(FRAME).expect("a name"),
            kind: element.kind,
            fields,
            label: None,
            span: element.span,
            location: crate::locate::derived(element.location, FRAME_SALT ^ u64::from(k + 1)),
            origin: element.origin,
        })));
    }
    Some(body)
}

/// `framed`, a build styled with the states of its animations joined
/// ([`apply`]), with every state but each animation's final one set beside
/// the tree, in [`Styled::frames`].
pub(super) fn set_aside(
    framed: (Styled, EcoVec<(Location, Span)>),
) -> (Styled, EcoVec<(Location, Span)>) {
    let (mut styled, fonts) = framed;
    let Some(root) = styled.document.clone() else {
        return (styled, fonts);
    };
    // Each animation's states but its last, as elements.
    let mut aside: Vec<(Location, Vec<Element>)> = Vec::new();
    let Some(root) = strip(&root, &mut aside) else {
        return (styled, fonts);
    };
    let mut nodes: HashMap<Location, StyledNode> = HashMap::new();
    let wanted: HashSet<Location> = aside
        .iter()
        .flat_map(|(_, states)| states.iter().map(|e| e.location))
        .collect();
    let owners: HashSet<Location> = aside.iter().map(|(l, _)| *l).collect();
    if let Some(stripped) = strip_nodes(&styled.root, &owners, &wanted, &mut nodes) {
        styled.root = stripped;
    }
    styled.document = Some(Arc::new(root));
    styled.frames = aside
        .into_iter()
        .map(|(location, states)| AnimationStates {
            location,
            states: states
                .into_iter()
                .filter_map(|e| {
                    let node = nodes.remove(&e.location)?;
                    Some((e, node))
                })
                .collect(),
        })
        .collect();
    (styled, fonts)
}

/// `element` with the states of each animation it holds but the last left
/// out, which are pushed to `aside` with the animation's location, in
/// document order; `None` where it holds no animation with states. Copies
/// only the elements on the way to one.
fn strip(element: &Element, aside: &mut Vec<(Location, Vec<Element>)>) -> Option<Element> {
    if is_animate(element) {
        let Some(Value::Content(body)) = element.field(BODY) else {
            return None;
        };
        let frames: Vec<&Element> = content_elements(body).filter(|e| is_frame(e)).collect();
        let (last, before) = frames.split_last()?;
        if before.is_empty() {
            return None;
        }
        aside.push((
            element.location,
            before.iter().map(|e| (*e).clone()).collect(),
        ));
        let mut element = element.clone();
        element.fields.insert(
            BODY.into(),
            Value::Content(Content::node(Node::Element((*last).clone()))),
        );
        return Some(element);
    }
    let mut fields: Option<crate::eval::Dict> = None;
    for (key, value) in element.fields.iter() {
        let Value::Content(content) = value else {
            continue;
        };
        let mut nodes: Option<Vec<Node>> = None;
        for (i, node) in content.nodes().iter().enumerate() {
            if let Node::Element(inner) = node
                && let Some(new) = strip(inner, aside)
            {
                nodes.get_or_insert_with(|| content.nodes().to_vec())[i] = Node::Element(new);
            }
        }
        if let Some(nodes) = nodes {
            let mut out = Content::new();
            for node in nodes {
                out.extend(Content::node(node));
            }
            fields
                .get_or_insert_with(|| element.fields.clone())
                .insert(key.clone(), Value::Content(out));
        }
    }
    Some(Element {
        fields: fields?,
        ..element.clone()
    })
}

/// `node` with the nodes of the states in `wanted`, children of the
/// animations in `owners`, taken out into `out`; `None` where it holds
/// none. Copies only the nodes on the way to one.
fn strip_nodes(
    node: &StyledNode,
    owners: &HashSet<Location>,
    wanted: &HashSet<Location>,
    out: &mut HashMap<Location, StyledNode>,
) -> Option<StyledNode> {
    if matches!(node.name, NodeName::Element(_)) && owners.contains(&node.location) {
        if !node.children.iter().any(|c| wanted.contains(&c.location)) {
            return None;
        }
        let mut node = node.clone();
        let children = std::mem::take(&mut node.children);
        for child in children {
            if wanted.contains(&child.location) {
                out.insert(child.location, child);
            } else {
                node.children.push(child);
            }
        }
        return Some(node);
    }
    let mut changed: Option<StyledNode> = None;
    for (i, child) in node.children.iter().enumerate() {
        if let Some(new) = strip_nodes(child, owners, wanted, out) {
            changed
                .get_or_insert_with(|| node.clone())
                .children
                .make_mut()[i] = new;
        }
    }
    changed
}
