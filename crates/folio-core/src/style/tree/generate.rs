//! Graphic generators in the Style stage (SPEC §3.2, D-1139-2): each
//! instance of an element a component draws is drawn once its style and
//! its children's are computed, and what it draws is styled below it.
//!
//! The build is first styled without what generators draw ([`pre_pass`]),
//! so that the instance and its children are matched before the generated
//! elements exist: a selector on them (`plot:has(gridline)`) does not see
//! them, and nothing a generator draws changes the values it reads. Each
//! instance is then drawn ([`crate::eval::drawing`]), a query keyed by its
//! fields and children, the computed values of the properties its
//! generator declares, the fonts it measures in and which of its children
//! each variant of the numbering group shows, so that variants and targets
//! that agree on them share one drawing and a restyle draws again only the
//! generators that read what it changed. The primitives are joined to the
//! instance's body, and the build is styled again where they stand: the
//! instances, all they hold and their ancestors, every other node kept as
//! the first walk styled it. The document tree with the drawings joined
//! ([`Styled::document`]) is what Select reads.

use super::*;
use crate::eval::{DRAWN_UNIT, DrawInputs, DrawKey, Drawn, Shown, drawing, instance_children};
use crate::style::PropId;

/// A generated instance of the document tree, with its node of the first
/// walk and the locations of its ancestors.
struct Site<'a> {
    element: &'a Element,
    node: &'a StyledNode,
    path: Vec<Location>,
    /// Whether every ancestor shows its content.
    shown: bool,
    /// The `static-state` of the dynamic element it stands in.
    state: Option<Name>,
}

/// An inline dynamic element whose `static-state` names a state, whose text
/// the package gives, with the locations of its ancestors.
struct Worded<'a> {
    element: &'a Element,
    path: Vec<Location>,
    state: Name,
}

/// The styles of a build's document with what its graphic generators draw
/// (see the module docs), from `pre`, the styles of its first walk and the
/// `font` declarations it recorded.
pub(super) fn apply(
    db: &dyn Db,
    build: Build<'_>,
    pre: &(Styled, EcoVec<(Location, Span)>),
) -> StyledDrawn {
    apply_into(db, build, pre, None)
}

/// What [`apply`] gives: the styles, the `font` declarations and how each
/// instance was drawn ([`GeneratedDrawing`]).
pub(super) type StyledDrawn = (Styled, EcoVec<(Location, Span)>, EcoVec<GeneratedDrawing>);

/// The first walk's styles, where nothing is drawn.
fn unchanged((styled, fonts): &(Styled, EcoVec<(Location, Span)>)) -> StyledDrawn {
    (styled.clone(), fonts.clone(), EcoVec::new())
}

/// [`apply`], recording into `explain`, when given, what the style of each
/// element the second walk styles was computed from
/// ([`super::explain_walk`]): those where the drawings stand, and the
/// elements drawn.
pub(super) fn apply_into(
    db: &dyn Db,
    build: Build<'_>,
    pre: &(Styled, EcoVec<(Location, Span)>),
    explain: Option<&mut RecordedStyles>,
) -> StyledDrawn {
    let project = build.project(db);
    let Some(host) = crate::db::component_host(db, project).as_ref() else {
        return unchanged(pre);
    };
    let variant = build.variant(db).clone();
    let version = build.version(db).clone();
    // A document that holds no element a component draws has nothing to
    // draw, which the document model knows without a walk (#967).
    let draws = crate::model::uses(db, project, variant.clone(), version.clone())
        .as_ref()
        .is_some_and(|uses| uses.names.iter().any(|name| host.generates(name)));
    let shows_static = crate::style::static_state::shows_static(db, build);
    let words = shows_static && crate::style::static_state::holds_dynamic(db, build);
    if !draws && !words {
        return unchanged(pre);
    }
    let Some(doc) = document(db, project, variant.clone(), version.clone()).as_ref() else {
        return unchanged(pre);
    };
    let (styled, fonts) = pre;
    let mut sites = Vec::new();
    let mut worded = Vec::new();
    find(
        host,
        props_of(styled),
        &doc.root,
        &styled.root,
        (true, None),
        &mut Vec::new(),
        &mut (&mut sites, &mut worded),
    );
    if !words {
        worded.clear();
    }
    if sites.is_empty() && worded.is_empty() {
        return unchanged(pre);
    }
    let props = &styled.properties;

    // The trees of the other variants of the numbering group, styled
    // without what generators draw, by the locations of their generated
    // instances.
    let others = other_trees(db, build);
    let mut bodies: HashMap<Location, DrawnBody> = HashMap::new();
    let mut generated = EcoVec::new();
    for site in &sites {
        let Some(registered) = host.generator(&site.element.name) else {
            continue;
        };
        let namespace = registered.manifest.namespace();
        let reads: Vec<(EcoString, Option<PropId>)> = registered
            .declarations
            .generators
            .iter()
            .find(|g| g.element == site.element.name.name)
            .map(|g| {
                g.reads
                    .iter()
                    .map(|name| {
                        let id = match &name.namespace {
                            Some(_) => props.find(name),
                            None => props
                                .find(&QualifiedName::qualified(
                                    namespace.clone(),
                                    name.name.clone(),
                                ))
                                .or_else(|| props.find(name)),
                        };
                        if id.is_none() {
                            diag::report(
                                db,
                                Diagnostic::error(
                                    Span::detached(),
                                    eco_format!(
                                        "the generator of `{}` reads the property `{name}`, \
                                         which no component in use and not the core declares",
                                        site.element.name
                                    ),
                                )
                                .with_hint(eco_format!(
                                    "this is in the component `{}`, not in a file of this \
                                     project",
                                    registered.name()
                                )),
                            );
                        }
                        (EcoString::from(name.to_string()), id)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let values = |node: Option<&StyledNode>| -> EcoVec<(EcoString, folio_component::Value)> {
            reads
                .iter()
                .filter_map(|(name, id)| {
                    let value = node
                        .and_then(|n| n.style.value(props, (*id)?).cloned())
                        .unwrap_or(folio_component::Value::None);
                    id.map(|_| (name.clone(), value))
                })
                .collect()
        };
        let children = instance_children(site.element);
        let mut shown = EcoVec::new();
        let mut properties = EcoVec::from([values(Some(site.node))]);
        let mut families = EcoVec::from([font_families(props, &site.node.style)]);
        let mut cases = EcoVec::from([text_case(props, &site.node.style)]);
        for (child, _) in &children {
            let chain = chain_to(site.node, child.location);
            let own = chain
                .as_ref()
                .map(|chain| shows(props, site.node, chain, &child.name));
            let node = chain.as_ref().and_then(|c| c.last().copied());
            properties.push(values(node));
            families.push(node.map_or_else(EcoVec::new, |n| font_families(props, &n.style)));
            cases.push(node.map_or((folio_text::Case::AsWritten, None), |n| {
                text_case(props, &n.style)
            }));
            // Which variants that show the instance show the child.
            let mut considered = 0usize;
            let mut showing = 0usize;
            if site.shown && displayed(props, site.node) {
                considered += 1;
                showing += usize::from(own.unwrap_or(false));
            }
            for tree in &others {
                let Some(instance) = tree.get(&site.element.location) else {
                    continue;
                };
                if !displayed(props, instance) {
                    continue;
                }
                considered += 1;
                let theirs = chain_to(instance, child.location)
                    .is_some_and(|chain| shows(props, instance, &chain, &child.name));
                showing += usize::from(theirs);
            }
            shown.push(if considered == 0 {
                // No variant shows the instance: drawn as the build styles
                // it, which Select then leaves out or keeps the space of.
                if own.unwrap_or(true) {
                    Shown::All
                } else {
                    Shown::None
                }
            } else if showing == 0 {
                Shown::None
            } else if showing == considered {
                Shown::All
            } else {
                Shown::Some
            });
        }
        let inputs = DrawInputs {
            shown,
            properties,
            fonts: families,
            cases,
            // One PowerPoint plays is drawn as it starts.
            state: site.state.clone().filter(|_| {
                let played = build.played(db).as_ref();
                shows_static
                    && !played.is_some_and(|p| site.path.iter().any(|at| p.plays.contains(at)))
                    && site.element.field(crate::eval::dynamic::SUBJECT).is_some()
            }),
        };
        let file = file_of(db, build, site.element.span);
        let key = DrawKey::new(
            db,
            project,
            file.clone(),
            site.element.clone(),
            inputs.clone(),
            None,
        );
        let body = match drawing(db, key) {
            Drawn::Body(body, unit) => Some((body.clone(), unit.clone())),
            Drawn::Nothing => None,
            // A function the generator samples reads the variant: drawn
            // for the build's variant and version alone.
            Drawn::NeedsVariant => {
                let mode = Some((variant.clone(), version.clone()));
                let key = DrawKey::new(
                    db,
                    project,
                    file.clone(),
                    site.element.clone(),
                    inputs.clone(),
                    mode,
                );
                match drawing(db, key) {
                    Drawn::Body(body, unit) => Some((body.clone(), unit.clone())),
                    _ => None,
                }
            }
        };
        if let Some((body, unit)) = body {
            let mut fields = EcoVec::new();
            if let Some(unit) = unit {
                fields.push((DRAWN_UNIT.into(), unit));
            }
            // What it says in words in the state a static target shows.
            if let Some(state) = &inputs.state
                && let Some(alt) = crate::eval::dynamic::alt_in(db, project, site.element, state)
            {
                let alt = alt.unwrap_or_else(|error| {
                    diag::report(db, error.with_related(site.element.span, "it is here"));
                    None
                });
                fields.push(("alt".into(), alt.map_or(Value::None, Value::Str)));
            }
            bodies.insert(site.element.location, (body, fields));
            generated.push(GeneratedDrawing {
                location: site.element.location,
                file,
                inputs,
            });
        }
    }
    // The words of those in a line, in the state a static target shows.
    for of in &worded {
        let body = crate::eval::dynamic::static_text(db, project, of.element, &of.state);
        if let Some(body) = body {
            bodies.insert(of.element.location, (body, EcoVec::new()));
        }
    }
    if bodies.is_empty() {
        return unchanged(pre);
    }

    // The document with each drawing joined to its instance.
    let mut originals: HashMap<Location, &Element> = HashMap::new();
    let mut affected: HashSet<Location> = HashSet::new();
    for site in &sites {
        if let Some((body, _)) = bodies.get(&site.element.location) {
            originals.insert(site.element.location, site.element);
            affected.extend(site.path.iter().copied());
            affected.insert(site.element.location);
            locations_in(body, &mut affected);
        }
    }
    for of in &worded {
        if bodies.contains_key(&of.element.location) {
            affected.extend(of.path.iter().copied());
            affected.insert(of.element.location);
        }
    }
    let root = join(&doc.root, &bodies, &affected);
    let (styled, fonts) = restyle(
        db,
        build,
        (styled, fonts),
        root,
        affected,
        originals,
        explain,
    );
    (styled, fonts, generated)
}

/// The build of `styled`, whose `font` declarations are `fonts`, styled
/// again where `root`, its document with new content joined, differs from
/// the document it styled: the elements in `affected` and all they hold,
/// every other node kept as the first walk styled it. `originals` are the
/// generated instances as written, whose drawings `root` holds.
pub(super) fn restyle(
    db: &dyn Db,
    build: Build<'_>,
    (styled, fonts): (&Styled, &EcoVec<(Location, Span)>),
    root: Element,
    affected: HashSet<Location>,
    originals: HashMap<Location, &Element>,
    explain: Option<&mut RecordedStyles>,
) -> (Styled, EcoVec<(Location, Span)>) {
    let project = build.project(db);
    // The build styled again where the drawings stand.
    let cascade = cascade(db, build);
    let tokens = cascade.tokens();
    let compiler = Compiler::for_cascade(db, project, cascade, &tokens);
    // What the first walk reported, it reported already; a build keeps
    // each diagnostic once.
    compiler.hold_once();
    let mut walker = Walker::new(db, build, cascade, &compiler, true, false);
    let mut found = Vec::new();
    collect_rules(&root, &mut found);
    walker.has_scoped = !found.is_empty();
    for node in found {
        walker.compile_scoped(node);
    }
    let mut reuse = HashMap::new();
    reusable(&styled.root, &affected, &mut reuse);
    walker.reuse = Some((reuse, affected));
    walker.drawn = drawn(&root, &originals);
    walker.originals = originals;
    walker.explain = explain.is_some();
    let node = walker.root(&root);
    walker.styler.finish();
    drop(compiler.take_held());
    if let Some(out) = explain {
        out.extend(std::mem::take(&mut walker.explained));
    }
    let mut fonts = fonts.clone();
    let known: HashSet<Location> = fonts.iter().map(|(l, _)| *l).collect();
    fonts.extend(
        walker
            .font_declarations
            .iter()
            .filter(|(l, _)| !known.contains(l))
            .copied(),
    );
    (
        Styled {
            root: node,
            document: Some(Arc::new(root)),
            ..styled.clone()
        },
        fonts,
    )
}

/// Finds the generated instances of `element`, whose node is `node`, and
/// of all it holds, with the locations of their ancestors. A generated
/// instance inside another is the outer one's.
#[allow(clippy::too_many_arguments)]
fn find<'a>(
    host: &crate::component::ComponentHost,
    props: &Properties,
    element: &'a Element,
    node: &'a StyledNode,
    (shown, state): (bool, Option<&Name>),
    path: &mut Vec<Location>,
    out: &mut (&mut Vec<Site<'a>>, &mut Vec<Worded<'a>>),
) {
    if element.name.namespace.is_some() && host.generates(&element.name) {
        out.0.push(Site {
            element,
            node,
            path: path.clone(),
            shown,
            state: state.cloned(),
        });
        return;
    }
    let shown = shown && displayed(props, node);
    let own = match element.field(crate::eval::dynamic::SUBJECT) {
        Some(_) => crate::style::static_state::named(props, &node.style),
        None => state.cloned(),
    };
    let state = own.as_ref();
    if element.kind == folio_component::ElementKind::Inline
        && element.field(crate::eval::dynamic::SUBJECT).is_some()
        && let Some(state) = state
    {
        out.1.push(Worded {
            element,
            path: path.clone(),
            state: state.clone(),
        });
    }
    path.push(element.location);
    for (child, child_node) in styled_children(element, node) {
        match child {
            Child::Element(inner) => {
                find(host, props, inner, child_node, (shown, state), path, out);
            }
            Child::Part(_, content) => {
                let shown = shown && displayed(props, child_node);
                let mut kids = StyledChildren::new(child_node);
                for inner in content_elements(content) {
                    if let Some(inner_node) = kids.element(inner) {
                        find(host, props, inner, inner_node, (shown, state), path, out);
                    }
                }
            }
        }
    }
    path.pop();
}

fn props_of(styled: &Styled) -> &Properties {
    &styled.properties
}

/// The first-walk trees of the other variants of the build's numbering
/// group: for each, its generated instances' nodes by location.
fn other_trees<'db>(db: &'db dyn Db, build: Build<'db>) -> Vec<HashMap<Location, &'db StyledNode>> {
    let project = build.project(db);
    let Some(variant) = build.variant(db).as_ref() else {
        return Vec::new();
    };
    let Some(group) = project.manifest(db).numbering_group(variant.as_str()) else {
        return Vec::new();
    };
    let Some(host) = crate::db::component_host(db, project).as_ref() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for name in &group.variants {
        if name.v == *variant {
            continue;
        }
        // Each other variant as it builds itself: a deck of a handout's
        // own tree is not theirs.
        let other = Build::with_all(
            db,
            project,
            build.target(db),
            Some(name.v.clone()),
            build.version(db).clone(),
            None,
            None,
            None,
            build.untargeted(db),
            false,
            false,
            None,
        );
        let Some((tree, _)) = pre_pass(db, other).as_ref() else {
            continue;
        };
        let mut nodes = HashMap::new();
        index(host, &tree.properties, &tree.root, &mut nodes);
        out.push(nodes);
    }
    out
}

/// The nodes of a tree's generated instances, by location.
/// Instances under an ancestor that does not show its content are left
/// out: that variant does not show them.
fn index<'a>(
    host: &crate::component::ComponentHost,
    props: &Properties,
    node: &'a StyledNode,
    out: &mut HashMap<Location, &'a StyledNode>,
) {
    if let NodeName::Element(name) = &node.name
        && name.namespace.is_some()
        && host.generates(name)
    {
        out.insert(node.location, node);
        return;
    }
    if !displayed(props, node) {
        return;
    }
    for child in &node.children {
        index(host, props, child, out);
    }
}

/// The nodes from below `instance` down to the element at `location`, the
/// element's last; `None` where the tree has no such element below it.
fn chain_to(instance: &StyledNode, location: Location) -> Option<Vec<&StyledNode>> {
    fn walk<'a>(node: &'a StyledNode, location: Location, out: &mut Vec<&'a StyledNode>) -> bool {
        for child in &node.children {
            if !matches!(child.name, NodeName::Element(_)) {
                continue;
            }
            out.push(child);
            if child.location == location || walk(child, location, out) {
                return true;
            }
            out.pop();
        }
        false
    }
    let mut out = Vec::new();
    walk(instance, location, &mut out).then_some(out)
}

/// Whether a node's `display` shows its content: not `none`, nor a space
/// or a placeholder in its place (`hidden`, `space`,
/// `placeholder(..)`, SPEC §6.3), as Select reads it.
pub(super) fn displayed(props: &Properties, node: &StyledNode) -> bool {
    match node.style.value(props, builtin_id!("display")) {
        Some(folio_component::Value::None) => false,
        Some(folio_component::Value::Keyword(mode)) => !matches!(mode.as_str(), "hidden" | "space"),
        Some(folio_component::Value::Call(name, _)) => name.as_str() != "placeholder",
        _ => true,
    }
}

/// Whether a variant whose instance node is `instance` shows a child named
/// `name` that `chain` reaches: the instance's `show-only` keeps it, and
/// it and every node between them are displayed.
fn shows(
    props: &Properties,
    instance: &StyledNode,
    chain: &[&StyledNode],
    name: &QualifiedName,
) -> bool {
    let only = match instance.style.value(props, builtin_id!("show-only")) {
        None | Some(folio_component::Value::None) => None,
        Some(folio_component::Value::Array(items)) => Some(items.iter().collect::<Vec<_>>()),
        Some(value) => Some(vec![value]),
    };
    if let Some(only) = only {
        let names: Vec<EcoString> = only
            .iter()
            .filter_map(|value| match value {
                folio_component::Value::Keyword(n) => Some(EcoString::from(n.as_str())),
                folio_component::Value::Str(n) => Some(n.clone()),
                _ => None,
            })
            .collect();
        let named = |node_name: &NodeName| match node_name {
            NodeName::Element(n) => names
                .iter()
                .any(|k| k.as_str() == n.name.as_str() || *k == n.to_string()),
            NodeName::Part(n) => names.iter().any(|k| k.as_str() == n.as_str()),
            _ => false,
        };
        // Select keeps a child that is named, or that holds a named
        // element or part, condensed (SPEC §6.3).
        fn holds(node: &StyledNode, named: &dyn Fn(&NodeName) -> bool) -> bool {
            node.children
                .iter()
                .any(|c| named(&c.name) || holds(c, named))
        }
        let kept = match chain.last() {
            Some(child) => named(&NodeName::Element(name.clone())) || holds(child, &named),
            None => false,
        };
        if !kept {
            return false;
        }
    }
    chain.iter().all(|node| displayed(props, node))
}

/// The families of a style's computed `font`, in order.
fn font_families(props: &Properties, style: &ComputedStyle) -> EcoVec<EcoString> {
    let family = |value: &folio_component::Value| match value {
        folio_component::Value::Str(name) => Some(name.clone()),
        folio_component::Value::Keyword(name) => Some(EcoString::from(name.as_str())),
        _ => None,
    };
    match style.value(props, builtin_id!("font")) {
        Some(folio_component::Value::Array(items)) => items.iter().filter_map(family).collect(),
        Some(value) => family(value).into_iter().collect(),
        None => EcoVec::new(),
    }
}

/// The case a style sets letters in (`text-transform`, D-1339-1), with the
/// language of its case mappings where it changes them: what a generator
/// measures text in.
fn text_case(props: &Properties, style: &ComputedStyle) -> (folio_text::Case, Option<Lang>) {
    let case = crate::text::case_of(style.value(props, builtin_id!("text-transform")));
    if case == folio_text::Case::AsWritten {
        return (case, None);
    }
    let lang = match style.value(props, builtin_id!("lang")) {
        Some(folio_component::Value::Str(tag)) => Lang::new(tag),
        _ => None,
    };
    (case, lang)
}

/// The locations of every element `content` holds, at any depth.
pub(super) fn locations_in(content: &Content, out: &mut HashSet<Location>) {
    for element in content_elements(content) {
        out.insert(element.location);
        for (_, value) in element.fields.iter() {
            if let Value::Content(inner) = value {
                locations_in(inner, out);
            }
        }
    }
}

/// What a generated instance's drawing gives it: its body, and fields
/// beside it, such as the scale it is drawn to where the generator gives
/// one ([`DRAWN_UNIT`]); `none` for one it has not.
pub(super) type DrawnBody = (Content, EcoVec<(EcoString, Value)>);

/// `element` with each generated instance's body replaced by its drawing,
/// copying only the elements on the way to one (`affected`).
pub(super) fn join(
    element: &Element,
    drawn: &HashMap<Location, DrawnBody>,
    affected: &HashSet<Location>,
) -> Element {
    if let Some((body, fields)) = drawn.get(&element.location) {
        let mut element = element.clone();
        element
            .fields
            .insert(BODY.into(), Value::Content(body.clone()));
        for (name, value) in fields {
            match value {
                Value::None => {
                    element.fields.remove(name);
                }
                value => element.fields.insert(name.clone(), value.clone()),
            }
        }
        return element;
    }
    let mut element = element.clone();
    let keys: Vec<EcoString> = element
        .fields
        .iter()
        .filter(|(_, v)| matches!(v, Value::Content(c) if holds_affected(c, affected)))
        .map(|(k, _)| k.clone())
        .collect();
    for key in keys {
        let Some(Value::Content(content)) = element.fields.get(&key) else {
            continue;
        };
        let nodes: Vec<Node> = content
            .nodes()
            .iter()
            .map(|node| match node {
                Node::Element(inner) if affected.contains(&inner.location) => {
                    Node::Element(join(inner, drawn, affected))
                }
                other => other.clone(),
            })
            .collect();
        let mut out = Content::new();
        for node in nodes {
            out.extend(Content::node(node));
        }
        element.fields.insert(key, Value::Content(out));
    }
    element
}

fn holds_affected(content: &Content, affected: &HashSet<Location>) -> bool {
    content_elements(content).any(|e| affected.contains(&e.location))
}

/// The nodes a walk of the elements in `affected` may keep: the children
/// of each affected node, found from the root down.
fn reusable<'a>(
    node: &'a StyledNode,
    affected: &HashSet<Location>,
    out: &mut HashMap<Location, &'a StyledNode>,
) {
    for child in &node.children {
        if matches!(child.name, NodeName::Element(_)) {
            out.entry(child.location).or_insert(child);
        }
        if affected.contains(&child.location) {
            reusable(child, affected, out);
        }
    }
}

/// The path of the file a span is in, or the entry file's.
pub(super) fn file_of(db: &dyn Db, build: Build<'_>, span: Span) -> ProjectPath {
    let project = build.project(db);
    span.id()
        .and_then(|id| {
            project
                .sources(db)
                .iter()
                .find(|(_, file)| file.source(db).id() == id)
                .map(|(path, _)| path.clone())
        })
        .unwrap_or_else(|| project.manifest(db).project.entry.v.clone())
}

/// The generated instances of a document tree as written, by location.
pub(super) fn originals<'a>(
    db: &dyn Db,
    build: Build<'_>,
    root: &'a Element,
) -> HashMap<Location, &'a Element> {
    fn walk<'a>(
        host: &crate::component::ComponentHost,
        element: &'a Element,
        out: &mut HashMap<Location, &'a Element>,
    ) {
        if element.name.namespace.is_some() && host.generates(&element.name) {
            out.insert(element.location, element);
            return;
        }
        for (_, value) in element.fields.iter() {
            if let Value::Content(content) = value {
                for inner in content_elements(content) {
                    walk(host, inner, out);
                }
            }
        }
    }
    let mut out = HashMap::new();
    if let Some(host) = crate::db::component_host(db, build.project(db)).as_ref() {
        walk(host, root, &mut out);
    }
    out
}

/// The elements generators drew in `root`, the document with the drawings
/// joined: what each generated instance holds that it did not hold as
/// written.
pub(super) fn drawn(root: &Element, originals: &HashMap<Location, &Element>) -> HashSet<Location> {
    fn walk(
        element: &Element,
        originals: &HashMap<Location, &Element>,
        out: &mut HashSet<Location>,
    ) {
        if let Some(original) = originals.get(&element.location) {
            let mut written = HashSet::new();
            for (_, value) in original.fields.iter() {
                if let Value::Content(content) = value {
                    locations_in(content, &mut written);
                }
            }
            for (_, value) in element.fields.iter() {
                if let Value::Content(content) = value {
                    let mut all = HashSet::new();
                    locations_in(content, &mut all);
                    out.extend(all.difference(&written).copied());
                }
            }
            return;
        }
        for (_, value) in element.fields.iter() {
            if let Value::Content(content) = value {
                for inner in content_elements(content) {
                    walk(inner, originals, out);
                }
            }
        }
    }
    let mut out = HashSet::new();
    if !originals.is_empty() {
        walk(root, originals, &mut out);
    }
    out
}
