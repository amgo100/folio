//! Target mappings of components' elements (SPEC §3.2, §3.5, §11): for a
//! build of a target written from the styled tree (DOCX, PPTX), what each
//! instance of a component's element becomes, by the fallback chain that
//! [`folio_component::resolve_mapping`] works out: the component's own
//! mapping, else the generic mapping it declares (the template export of
//! SPEC §5.3, a picture or its text), else a placeholder.
//!
//! The Office writers read the result per instance ([`TargetMappings`]).
//! A fallback is reported once per build, element and mapping, as a warning
//! at the first instance that takes it, so a teacher sees which elements a
//! document carries to Word or PowerPoint in a lesser form; a missing
//! mapping never fails a build. The project's own elements (SPEC §4.3)
//! have no mapping of their own either, and are exported by the same chain
//! without a warning: they are the author's, and the generic export is all
//! they ask for. A graphic generator's element and its component's
//! elements inside it are part of a drawing ([`Mapping::Drawing`]),
//! exported as the drawing's picture, as `#draw`'s drawings are, which is
//! no fallback (D-948-1).
//!
//! A component's own output for an instance it maps itself
//! ([`component_exports`], decision D-92-1) is ordinary content, which the
//! writers write as they write the document's own.

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};

use ecow::EcoVec;
use ecow::eco_format;
use folio_component::{
    ExportBlock, ExportClass, Instance, MAPPED_TARGETS, Mapping, MappingFacts, Name, Part,
    QualifiedName, Registered, Target, resolve_mapping,
};

use crate::component::ComponentHost;
use crate::db::{Build, Db, component_host};
use crate::diag::{self, Diagnostic};
use crate::eval::{Content, Element, Node, PROJECT, Value};
use crate::locate::Location;
use crate::pipeline::{select, selected_root, step_styled};
use crate::style::{NodeName, OfficeClass, StyledNode};

/// What each instance of a component's element becomes in a build.
#[derive(Debug, Clone, Default, Eq, PartialEq)]
pub struct TargetMappings {
    /// The instances, as [`TargetMappings::instances`] gives them.
    instances: Vec<(Location, Mapping)>,
    /// Where each instance is in `instances`.
    index: HashMap<Location, usize>,
}

impl Hash for TargetMappings {
    fn hash<H: Hasher>(&self, state: &mut H) {
        // The index follows from the instances.
        self.instances.hash(state);
    }
}

impl TargetMappings {
    /// The instances of components' elements in document order, each with
    /// its mapping. Built-in elements are the writer's own, and instances
    /// whose content a variant shows as a space are written as that space:
    /// neither is listed.
    pub fn instances(&self) -> &[(Location, Mapping)] {
        &self.instances
    }

    /// The mapping of the instance at `location`, if it is a listed
    /// instance of a component's element.
    pub fn get(&self, location: &Location) -> Option<Mapping> {
        self.index.get(location).map(|&i| self.instances[i].1)
    }
}

/// The target mappings of a build's components' elements, with a warning
/// for each element and mapping that falls back. `None` for a target that
/// the core lays out (PDF, live), where the layout of an element is its
/// mapping, and for a build that cannot be styled.
#[salsa::tracked(returns(ref))]
pub fn target_mappings(db: &dyn Db, build: Build<'_>) -> Option<TargetMappings> {
    let target = build.target(db);
    if !MAPPED_TARGETS.contains(&target) {
        return None;
    }
    let styled = step_styled(db, build)?;
    let host = component_host(db, build.project(db)).as_ref()?;
    let mut spaces = HashSet::new();
    let mut content = HashMap::new();
    if let Some(root) = selected_root(db, build) {
        instance_content(root, &mut content);
    }
    if let Some(selected) = select(db, build.base(db)) {
        for space in &selected.spaces {
            match space.part {
                None => {
                    spaces.insert(space.location);
                }
                // A part shown as a space shows that space. The space of a
                // template's block has a location of its own, which names
                // no element.
                Some(_) => {
                    content.insert(space.location, true);
                }
            }
        }
    }
    let mut cx = Walk {
        host,
        target,
        spaces,
        content,
        reported: HashSet::new(),
        drawing: None,
        out: TargetMappings::default(),
        diagnostics: Vec::new(),
    };
    cx.node(&styled.root);
    for diagnostic in cx.diagnostics {
        diag::report(db, diagnostic);
    }
    Some(cx.out)
}

/// Walks the styled tree for [`target_mappings`].
struct Walk<'a> {
    host: &'a ComponentHost,
    target: Target,
    /// The elements whose content the variant shows as a space.
    spaces: HashSet<Location>,
    /// Whether each instance of a component's element holds content, in
    /// the document tree the build shows.
    content: HashMap<Location, bool>,
    /// The elements and mappings whose fallback has been reported.
    reported: HashSet<(QualifiedName, Mapping)>,
    /// The namespace of the component whose generated drawing the walk
    /// is inside, if it is inside one (D-948-1).
    drawing: Option<Name>,
    out: TargetMappings,
    diagnostics: Vec<Diagnostic>,
}

impl<'a> Walk<'a> {
    fn node(&mut self, node: &StyledNode) {
        let outer = self.drawing.clone();
        if let NodeName::Element(name) = &node.name
            && let Some(component) = self.component(name)
        {
            let element = name.name.as_str();
            // A generator's element is a drawing, and so are its
            // component's elements inside it: the writers export them as
            // the drawing's picture, as `#draw`'s drawings, whatever
            // targets the component declares (D-948-1). Other components'
            // elements in it take their own chain.
            let namespace = component.manifest.namespace();
            if self.drawing.as_ref() == Some(&namespace) || generates(component, element) {
                // A drawing the variant shows as a space is that space,
                // with nothing inside it written.
                if self.spaces.contains(&node.location) {
                    return;
                }
                self.drawing = Some(namespace);
                let i = self.out.instances.len();
                self.out.index.insert(node.location, i);
                self.out.instances.push((node.location, Mapping::Drawing));
            } else if !self.spaces.contains(&node.location) {
                let project = component.name().as_str() == PROJECT;
                let (targets, fallback) = match project {
                    // The project's elements have no mapping of their own.
                    true => (&[][..], component.mapping(element).1),
                    false => component.mapping(element),
                };
                // An aggregate's element shows its value as text (D-72-1).
                // So does one whose template keeps a space or shows a
                // placeholder for what Select took out (D-880-1).
                let content = component.aggregate_decl(element).is_some()
                    || node.template.as_ref().is_some_and(|t| {
                        !t.spaces().is_empty() || t.withheld.as_ref().is_some_and(|w| w.says)
                    })
                    || self.content.get(&node.location).copied().unwrap_or(false);
                let facts = MappingFacts::new(
                    node.template.as_ref().map(|t| export_class(t.office)),
                    content,
                );
                let mapping = resolve_mapping(self.target, targets, fallback, facts);
                let i = self.out.instances.len();
                self.out.index.insert(node.location, i);
                self.out.instances.push((node.location, mapping));
                if mapping.is_fallback()
                    && !project
                    && self.reported.insert((name.clone(), mapping))
                {
                    self.diagnostics.push(self.fallback(name, node, mapping));
                }
            }
        }
        for child in &node.children {
            self.node(child);
        }
        self.drawing = outer;
    }

    /// The component in use whose element `name` is, if it is one's: the
    /// styled tree qualifies a component's elements with its namespace.
    fn component(&self, name: &QualifiedName) -> Option<&'a Registered> {
        let namespace = name.namespace.as_ref()?;
        let host: &'a ComponentHost = self.host;
        host.components()
            .find(|c| c.manifest.namespace() == *namespace)
    }

    /// The warning that an element falls back on the build's target.
    fn fallback(&self, name: &QualifiedName, node: &StyledNode, mapping: Mapping) -> Diagnostic {
        let format = self.target.as_str().to_uppercase();
        let how = match mapping {
            Mapping::Template(_) => "exported as its render template exports",
            Mapping::Picture => "exported as a picture",
            Mapping::Text => "exported as its text",
            _ => "a placeholder stands in its place, as it holds nothing to show",
        };
        Diagnostic::warning(
            node.span,
            eco_format!("`{name}` has no {format} mapping of its own: {how}"),
        )
        .with_code(if mapping == Mapping::Placeholder {
            "mapping-placeholder"
        } else {
            "mapping-fallback"
        })
        .with_hint(eco_format!(
            "its component maps it to no {format} output of its own; this is said once for \
             the instances of it exported this way"
        ))
    }
}

/// Whether `element` is one of the elements `component` draws (SPEC §3.2).
fn generates(component: &Registered, element: &str) -> bool {
    component
        .declarations
        .generators
        .iter()
        .any(|g| g.element.as_str() == element)
}

/// Records, for each instance of a component's element in `element` and
/// the content inside it, whether it holds content that shows something,
/// as the document the build shows has it (a placeholder's text
/// included).
///
/// A content field or slot counts when it holds text other than spaces, a
/// quotation mark or an element (each is mapped in its own right); spaces,
/// breaks and scoped rules alone do not.
/// Fields stored with a scope (`override@markscheme`) are universal
/// fields, never content, and are skipped.
fn instance_content(element: &Element, out: &mut HashMap<Location, bool>) {
    let mut holds = false;
    for (key, value) in element.fields.iter() {
        if let Value::Content(content) = value
            && !key.contains('@')
        {
            holds |= shows(content, out);
        }
    }
    if element.name.namespace.is_some() {
        out.insert(element.location, holds);
    }
}

/// Whether `content` shows something, recording its elements on the way.
fn shows(content: &Content, out: &mut HashMap<Location, bool>) -> bool {
    let mut shows = false;
    for node in content.nodes() {
        shows |= match node {
            Node::Text { text, .. } => !text.trim().is_empty(),
            Node::Quote { .. } => true,
            // A nested element is mapped in its own right, so it shows
            // something: its text, template, picture or placeholder.
            Node::Element(element) => {
                instance_content(element, out);
                true
            }
            Node::Slot(slot) => self::shows(&slot.body, out),
            Node::Space(_) | Node::Linebreak(_) | Node::Parbreak(_) | Node::Rule(_) => false,
        };
    }
    shows
}

/// The export class of a template's Office class.
fn export_class(office: OfficeClass) -> ExportClass {
    match office {
        OfficeClass::Block => ExportClass::Block,
        OfficeClass::HeaderBody => ExportClass::HeaderBody,
        OfficeClass::Grid => ExportClass::Grid,
        OfficeClass::Graphic => ExportClass::Graphic,
    }
}

/// The output each instance of a component's element that its component
/// maps to the build's target gives (SPEC §3.2; decision D-92-1): ordinary
/// content the writers write, by
/// [`Component::export`](folio_component::Component::export). Instances whose component gives
/// none are not listed and are written as their fallback would write them.
#[derive(Debug, Clone, Default, Eq, PartialEq)]
pub struct ComponentExports {
    /// The instances, in document order, with their output.
    instances: Vec<(Location, EcoVec<ExportBlock>)>,
    /// Where each instance is in `instances`.
    index: HashMap<Location, usize>,
}

impl Hash for ComponentExports {
    fn hash<H: Hasher>(&self, state: &mut H) {
        // The index follows from the instances.
        self.instances.hash(state);
    }
}

impl ComponentExports {
    /// The output of the instance at `location`, if its component gave one.
    pub fn get(&self, location: &Location) -> Option<&EcoVec<ExportBlock>> {
        self.index.get(location).map(|&i| &self.instances[i].1)
    }

    /// Whether no instance has output of its own.
    pub fn is_empty(&self) -> bool {
        self.instances.is_empty()
    }
}

/// The output of every instance a build's components map to its target
/// themselves ([`Mapping::Component`]), or `None` for a target the core
/// lays out and a build that cannot be styled.
#[salsa::tracked(returns(ref))]
pub fn component_exports(db: &dyn Db, build: Build<'_>) -> Option<ComponentExports> {
    let mappings = target_mappings(db, build).as_ref()?;
    let host = component_host(db, build.project(db)).as_ref()?;
    let root = selected_root(db, build)?;
    let target = build.target(db);
    let wanted: HashSet<Location> = mappings
        .instances()
        .iter()
        .filter(|(_, m)| *m == Mapping::Component)
        .map(|(l, _)| *l)
        .collect();
    let mut out = ComponentExports::default();
    if wanted.is_empty() {
        return Some(out);
    }
    for element in elements_at(root, &wanted) {
        let Some(namespace) = element.name.namespace.as_ref() else {
            continue;
        };
        let Some(component) = host
            .components()
            .find(|c| c.manifest.namespace() == *namespace)
        else {
            continue;
        };
        let instance = export_instance(element, component);
        // A package's output is a function of its entry file, which the
        // core calls with the database (#1562).
        let blocks = if crate::package::is_package(db, build.project(db), component) {
            crate::package::export(
                db,
                build.project(db),
                namespace,
                element.name.name.as_str(),
                target,
                &instance,
            )
        } else {
            component.export(element.name.name.as_str(), target, &instance)
        };
        if let Some(blocks) = blocks {
            out.index.insert(element.location, out.instances.len());
            out.instances.push((element.location, blocks));
        }
    }
    Some(out)
}

/// The mappings by which the instances a component maps to a build's target
/// itself without output of its own ([`Component::export`] gave none) are
/// written: their declared fallback (SPEC §3.5), as [`resolve_mapping`]
/// works it out for an instance that holds content (an empty one writes
/// nothing as its text), by the class of the template it is shown with. The
/// component sets such an instance through its styles; no fallback is
/// reported, as it is the component's own mapping.
///
/// [`Component::export`]: folio_component::Component::export
pub fn fallbacks(
    db: &dyn Db,
    build: Build<'_>,
    mappings: Option<&TargetMappings>,
    exports: Option<&ComponentExports>,
) -> HashMap<Location, Mapping> {
    let mut out = HashMap::new();
    let own: HashSet<Location> = mappings
        .iter()
        .flat_map(|mappings| mappings.instances())
        .filter(|(location, mapping)| {
            *mapping == Mapping::Component && exports.is_none_or(|e| e.get(location).is_none())
        })
        .map(|(location, _)| *location)
        .collect();
    if own.is_empty() {
        return out;
    }
    let (Some(styled), Some(host)) = (
        step_styled(db, build),
        component_host(db, build.project(db)).as_ref(),
    ) else {
        return out;
    };
    let target = build.target(db);
    let mut stack = vec![&styled.root];
    while let Some(node) = stack.pop() {
        stack.extend(node.children.iter());
        if !own.contains(&node.location) {
            continue;
        }
        let NodeName::Element(name) = &node.name else {
            continue;
        };
        let Some(component) = name
            .namespace
            .as_ref()
            .and_then(|ns| host.components().find(|c| c.manifest.namespace() == *ns))
        else {
            continue;
        };
        let (_, fallback) = component.mapping(name.name.as_str());
        let class = node.template.as_ref().map(|t| export_class(t.office));
        let facts = MappingFacts::new(class, true);
        out.insert(node.location, resolve_mapping(target, &[], fallback, facts));
    }
    out
}

/// The elements of `wanted` in a document tree, in document order: the
/// instances a writer looks up. Each list and dictionary is walked once
/// whatever shares it, so a value nested in itself (`a = (a, a)` forty
/// times) costs its size, not 2^40 (#491).
pub fn elements_at<'a>(root: &'a Element, wanted: &HashSet<Location>) -> Vec<&'a Element> {
    let mut finder = Finder {
        wanted,
        seen: HashSet::new(),
        out: Vec::new(),
    };
    finder.element(root);
    finder.out
}

/// Each element's parent in a document tree, by location: what a writer
/// needs to know whether an element is inside another, such as the
/// content a step of a slide hides (SPEC §10.1). Each list and dictionary
/// is walked once whatever shares it (#491).
pub fn parents_of(root: &Element) -> HashMap<Location, Location> {
    let mut walk = Parents {
        seen: HashSet::new(),
        out: HashMap::new(),
    };
    walk.element(root);
    walk.out
}

struct Parents {
    seen: HashSet<(usize, usize)>,
    out: HashMap<Location, Location>,
}

impl Parents {
    fn element(&mut self, element: &Element) {
        for (_, value) in element.fields.iter() {
            self.value(element.location, value);
        }
    }

    fn value(&mut self, parent: Location, value: &Value) {
        match value {
            Value::Content(content) => self.content(parent, content),
            Value::Array(items) | Value::Call(_, items)
                if self.seen.insert((items.storage(), items.len())) =>
            {
                for item in items.as_slice() {
                    self.value(parent, item);
                }
            }
            Value::Dict(dict) if self.seen.insert((dict.storage(), dict.len())) => {
                for (_, item) in dict.iter() {
                    self.value(parent, item);
                }
            }
            _ => {}
        }
    }

    fn content(&mut self, parent: Location, content: &Content) {
        for node in content.nodes() {
            match node {
                Node::Element(child) => {
                    self.out.entry(child.location).or_insert(parent);
                    self.element(child);
                }
                Node::Slot(slot) => self.content(parent, &slot.body),
                _ => {}
            }
        }
    }
}

struct Finder<'a, 'w> {
    wanted: &'w HashSet<Location>,
    /// The lists and dictionaries walked, by their storage.
    seen: HashSet<(usize, usize)>,
    out: Vec<&'a Element>,
}

impl<'a> Finder<'a, '_> {
    fn element(&mut self, element: &'a Element) {
        if self.wanted.contains(&element.location) {
            self.out.push(element);
        }
        for (_, value) in element.fields.iter() {
            self.value(value);
        }
    }

    fn value(&mut self, value: &'a Value) {
        match value {
            Value::Content(content) => self.content(content),
            Value::Array(items) | Value::Call(_, items)
                if self.seen.insert((items.storage(), items.len())) =>
            {
                for item in items.as_slice() {
                    self.value(item);
                }
            }
            Value::Dict(dict) if self.seen.insert((dict.storage(), dict.len())) => {
                for (_, item) in dict.iter() {
                    self.value(item);
                }
            }
            _ => {}
        }
    }

    fn content(&mut self, content: &'a Content) {
        for node in content.nodes() {
            match node {
                Node::Element(element) => self.element(element),
                Node::Slot(slot) => self.content(&slot.body),
                _ => {}
            }
        }
    }
}

/// The view of an instance its component's export reads: its fields that
/// are not content, as plain values, and a part, without children, for
/// each content field, slot and body its schema declares.
fn export_instance(element: &Element, component: &Registered) -> Instance {
    let mut instance = Instance::new(element.name.clone(), element.location);
    instance.label = element.label.clone();
    let mut fields = EcoVec::new();
    let mut parts: EcoVec<Part> = EcoVec::new();
    for (key, value) in element.fields.iter() {
        let Some(name) = Name::new(key) else {
            continue;
        };
        match value {
            Value::Content(content) => {
                parts.push(Part::new(name, []).with_empty(content.is_empty()));
            }
            _ if crate::lint::holds_style_values(element, key) => {}
            _ => {
                if let Some(plain) = crate::lint::plain(value) {
                    fields.push((name, plain));
                }
            }
        }
    }
    // Every part the schema declares, empty when the call left it out.
    if let Some(schema) = component.element(element.name.name.as_str()) {
        let mut declared: Vec<Name> = Vec::new();
        match &schema.body {
            folio_component::Body::None => {}
            folio_component::Body::Slots(slots) => {
                declared.extend(slots.iter().map(|s| s.name.clone()));
            }
            folio_component::Body::Content(_) => declared.extend(Name::new(folio_component::BODY)),
        }
        declared.extend(
            schema
                .fields
                .iter()
                .filter(|f| f.ty == folio_component::FieldType::Content)
                .map(|f| f.name.clone()),
        );
        for name in declared {
            if !parts.iter().any(|p| p.name == name) {
                parts.push(Part::new(name, []));
            }
        }
    }
    instance.fields = fields;
    instance.parts = parts;
    instance
}
