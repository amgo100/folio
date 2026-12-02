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
//! they ask for.

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};

use ecow::eco_format;
use folio_component::{
    ExportClass, MAPPED_TARGETS, Mapping, MappingFacts, QualifiedName, Registered, Target,
    resolve_mapping,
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
                // A part shown as a space shows that space.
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
    out: TargetMappings,
    diagnostics: Vec<Diagnostic>,
}

impl Walk<'_> {
    fn node(&mut self, node: &StyledNode) {
        if let NodeName::Element(name) = &node.name
            && let Some(component) = self.component(name)
            && !self.spaces.contains(&node.location)
        {
            let element = name.name.as_str();
            let project = component.name().as_str() == PROJECT;
            let (targets, fallback) = match project {
                // The project's elements have no mapping of their own.
                true => (&[][..], component.mapping(element).1),
                false => component.mapping(element),
            };
            // An aggregate's element shows its value as text (D-72-1).
            let content = component.aggregate_decl(element).is_some()
                || self.content.get(&node.location).copied().unwrap_or(false);
            let facts = MappingFacts::new(
                node.template.as_ref().map(|t| export_class(t.office)),
                content,
            );
            let mapping = resolve_mapping(self.target, targets, fallback, facts);
            let i = self.out.instances.len();
            self.out.index.insert(node.location, i);
            self.out.instances.push((node.location, mapping));
            if mapping.is_fallback() && !project && self.reported.insert((name.clone(), mapping)) {
                self.diagnostics.push(self.fallback(name, node, mapping));
            }
        }
        for child in &node.children {
            self.node(child);
        }
    }

    /// The component in use whose element `name` is, if it is one's: the
    /// styled tree qualifies a component's elements with its namespace.
    fn component(&self, name: &QualifiedName) -> Option<&Registered> {
        let namespace = name.namespace.as_ref()?;
        self.host
            .components()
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
