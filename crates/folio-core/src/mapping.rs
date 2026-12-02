//! Target mappings of components' elements (SPEC §3.2, §3.5, §11): for a
//! build of a target written from the styled tree (DOCX, PPTX), what each
//! instance of a component's element becomes, by the fallback chain that
//! [`folio_component::resolve_mapping`] works out: the component's own
//! mapping, else the generic mapping it declares (the template export of
//! SPEC §5.3, a picture or its text), else a placeholder.
//!
//! The Office writers read the result per instance ([`TargetMappings`]).
//! A fallback is reported once per build and element, as a warning at its
//! first instance, so a teacher sees which elements a document carries to
//! Word or PowerPoint in a lesser form; a missing mapping never fails a
//! build.

use std::collections::HashSet;

use ecow::{EcoVec, eco_format};
use folio_component::{
    Body, ElementSchema, ExportClass, FieldType, MAPPED_TARGETS, Mapping, MappingFacts,
    QualifiedName, Registered, Target, resolve_mapping,
};

use crate::component::ComponentHost;
use crate::db::{Build, Db, component_host};
use crate::diag::{self, Diagnostic};
use crate::locate::Location;
use crate::pipeline::step_styled;
use crate::style::{NodeName, OfficeClass, StyledNode};

/// What each instance of a component's element becomes in a build.
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub struct TargetMappings {
    /// The instances of components' elements in document order, each with
    /// its mapping. Built-in elements are the writer's own, and are not
    /// listed.
    pub instances: EcoVec<(Location, Mapping)>,
}

impl TargetMappings {
    /// The mapping of the instance at `location`, if it is one of a
    /// component's elements.
    pub fn get(&self, location: &Location) -> Option<Mapping> {
        self.instances
            .iter()
            .find(|(l, _)| l == location)
            .map(|&(_, mapping)| mapping)
    }
}

/// The target mappings of a build's components' elements, with a warning
/// once per element that falls back. `None` for a target that the core
/// lays out (PDF, live), where the layout of an element is its mapping,
/// and for a build that cannot be styled.
#[salsa::tracked(returns(ref))]
pub fn target_mappings(db: &dyn Db, build: Build<'_>) -> Option<TargetMappings> {
    let target = build.target(db);
    if !MAPPED_TARGETS.contains(&target) {
        return None;
    }
    let styled = step_styled(db, build)?;
    let host = component_host(db, build.project(db)).as_ref()?;
    let mut cx = Walk {
        host,
        target,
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
    /// The elements whose fallback has been reported.
    reported: HashSet<QualifiedName>,
    out: TargetMappings,
    diagnostics: Vec<Diagnostic>,
}

impl Walk<'_> {
    fn node(&mut self, node: &StyledNode) {
        if let NodeName::Element(name) = &node.name
            && let Some(component) = self.component(name)
        {
            let (targets, fallback) = component.mapping(name.name.as_str());
            let facts = MappingFacts::new(
                node.template.as_ref().map(|t| export_class(t.office)),
                component
                    .element(name.name.as_str())
                    .is_some_and(holds_content),
            );
            let mapping = resolve_mapping(self.target, targets, fallback, facts);
            self.out.instances.push((node.location.clone(), mapping));
            if mapping.is_fallback() && self.reported.insert(name.clone()) {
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
            "its component maps it to no {format} output of its own; every instance of \
             it is exported the same way"
        ))
    }
}

/// Whether an element holds content that its text can be flattened from:
/// a body, slots or a content field. The styled tree has no text nodes, so
/// this is read from the schema, for every instance alike.
fn holds_content(element: &ElementSchema) -> bool {
    element.body != Body::None || element.fields.iter().any(|f| f.ty == FieldType::Content)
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
