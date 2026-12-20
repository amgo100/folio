//! Reference text (SPEC §3.2, D-1586-1): the elements whose text a
//! component sets from all of a build's instances of them at once, such
//! as the citations component's `cite` and `bibliography`.
//!
//! The walk collects the instances in document order, on the variant's
//! selected tree, so an instance the variant hides is not handed over;
//! once the tree is walked, each declaration's component is called once,
//! with the data files the instances name, the document's language and the
//! declared properties' values on the root. An inline instance shows the
//! text the call gives it, a block instance a paragraph per entry.

use std::collections::HashMap;
use std::sync::Arc;

use ecow::{EcoString, EcoVec};
use folio_component::{
    DataFile, ElementKind, FieldType, Instance, Location, Name, QualifiedName, ReferenceInput,
    ReferenceInstance, Registered,
};
use folio_syntax::{DiagSpan, Span};

use crate::db::{Build, Db, component_host, data_file};
use crate::diag;
use crate::project::ProjectPath;
use crate::style::{ComputedStyle, Properties};

/// The UTF-8 byte order mark, which a data file's text starts after.
const BOM: &[u8] = b"\xEF\xBB\xBF";

/// The elements of the components' reference text, by qualified name.
#[derive(Debug, Clone, Default)]
pub(super) struct Elements {
    /// Each element's declaration, by its index in [`Elements::decls`],
    /// and whether it is inline, showing a text, rather than a list.
    by_name: HashMap<QualifiedName, (usize, bool)>,
    /// The declarations: their component's namespace and name.
    decls: Vec<(Name, Name)>,
}

impl Elements {
    /// The reference-text elements of the components a build uses.
    pub(super) fn of(db: &dyn Db, build: Build<'_>) -> Self {
        let mut out = Self::default();
        let Some(host) = component_host(db, build.project(db)).as_ref() else {
            return out;
        };
        for component in host.components() {
            let namespace = component.manifest.namespace();
            for decl in &component.declarations.references {
                let index = out.decls.len();
                out.decls.push((namespace.clone(), decl.name.clone()));
                for element in &decl.elements {
                    let inline = component
                        .element(element.as_str())
                        .is_some_and(|schema| matches!(schema.kind, ElementKind::Inline));
                    let name = QualifiedName::qualified(namespace.clone(), element.clone());
                    out.by_name.insert(name, (index, inline));
                }
            }
        }
        out
    }

    /// Whether the build uses no reference text.
    pub(super) fn is_empty(&self) -> bool {
        self.by_name.is_empty()
    }

    /// The declaration that sets an element, and whether the element shows
    /// a text.
    pub(super) fn get(&self, name: &QualifiedName) -> Option<(usize, bool)> {
        self.by_name.get(name).copied()
    }

    /// The names of the inline elements and of the block elements, each
    /// sorted.
    pub(super) fn names(&self) -> (EcoVec<QualifiedName>, EcoVec<QualifiedName>) {
        let mut inline: Vec<QualifiedName> = Vec::new();
        let mut block: Vec<QualifiedName> = Vec::new();
        for (name, &(_, is_inline)) in &self.by_name {
            match is_inline {
                true => inline.push(name.clone()),
                false => block.push(name.clone()),
            }
        }
        inline.sort_by_key(|n| n.to_string());
        block.sort_by_key(|n| n.to_string());
        (inline.into_iter().collect(), block.into_iter().collect())
    }
}

/// An instance waiting for the whole tree to be walked.
pub(super) struct Pending {
    /// The declaration that sets it.
    pub decl: usize,
    pub instance: Instance,
    pub span: Span,
    /// Whether it is in content that a space only measures (SPEC §6.3).
    pub measured: bool,
}

/// The text of a build's inline instances and the entries of its block
/// instances.
pub(super) type Set = (
    EcoVec<(Location, EcoString)>,
    EcoVec<(Location, EcoVec<EcoString>)>,
);

/// Calls each declaration's component over the instances it sets, and
/// reports what it finds.
pub(super) fn resolve(
    db: &dyn Db,
    build: Build<'_>,
    elements: &Elements,
    pending: &[Pending],
    root: &ComputedStyle,
    props: &Properties,
    lang: &str,
) -> Set {
    let mut set = Set::default();
    if pending.is_empty() {
        return set;
    }
    let project = build.project(db);
    let Some(host) = component_host(db, project).as_ref() else {
        return set;
    };
    for (index, (namespace, name)) in elements.decls.iter().enumerate() {
        let mine: Vec<&Pending> = pending.iter().filter(|p| p.decl == index).collect();
        if mine.is_empty() {
            continue;
        }
        let Some(component) = host
            .components()
            .find(|c| c.manifest.namespace() == *namespace)
        else {
            continue;
        };
        let Some(decl) = component
            .declarations
            .references
            .iter()
            .find(|d| d.name == *name)
        else {
            continue;
        };
        let files = files(db, build, component, &mine);
        let properties = decl.properties.iter().map(|property| {
            let qualified = QualifiedName::qualified(namespace.clone(), property.clone());
            let value = props
                .find(&qualified)
                .and_then(|id| root.value(props, id).cloned())
                .unwrap_or(folio_component::Value::None);
            (property.clone(), value)
        });
        let input = ReferenceInput::new(
            mine.iter()
                .map(|p| ReferenceInstance::new(p.instance.clone(), p.measured)),
            files.iter().map(|(file, _)| file.clone()),
            lang,
        )
        .with_properties(properties);
        let Some(out) = component.references(name.as_str(), &input) else {
            continue;
        };
        let spans: HashMap<Location, Span> =
            mine.iter().map(|p| (p.instance.location, p.span)).collect();
        for found in &out.diagnostics {
            let mut diagnostic = crate::lint::diagnostic(namespace, found, &spans);
            if let Some(place) = &found.file
                && let Some(id) = files
                    .iter()
                    .find(|(file, _)| file.path == place.path)
                    .and_then(|(_, id)| *id)
                && let Some(range) = place.range.clone()
            {
                diagnostic =
                    diagnostic.with_related(DiagSpan::from_range(id, range), "here in the file");
            }
            diag::report(db, diagnostic);
        }
        // Only the instances handed over are set.
        set.0.extend(
            out.texts
                .into_iter()
                .filter(|(at, _)| spans.contains_key(at)),
        );
        set.1.extend(
            out.lists
                .into_iter()
                .filter(|(at, _)| spans.contains_key(at)),
        );
    }
    set
}

/// The data files the instances' fields of type `files` name, each once,
/// in the order they are first named, with their bytes after any byte
/// order mark, as diagnostics count them, and their ids. Evaluation
/// resolved the paths, checked that the files exist and reported the
/// reads.
fn files(
    db: &dyn Db,
    build: Build<'_>,
    component: &Registered,
    pending: &[&Pending],
) -> Vec<(DataFile, Option<folio_syntax::FileId>)> {
    let project = build.project(db);
    let mut out: Vec<(DataFile, Option<folio_syntax::FileId>)> = Vec::new();
    for p in pending {
        let Some(schema) = component.element(p.instance.name.name.as_str()) else {
            continue;
        };
        for field in schema.fields.iter().filter(|f| f.ty == FieldType::Files) {
            let Some(folio_component::Value::Array(paths)) = p.instance.field(field.name.as_str())
            else {
                continue;
            };
            for path in paths {
                let folio_component::Value::Str(path) = path else {
                    continue;
                };
                if out.iter().any(|(file, _)| file.path == *path) {
                    continue;
                }
                let Some(file) = ProjectPath::new(path).and_then(|p| data_file(db, project, p))
                else {
                    continue;
                };
                let bytes = file.bytes(db);
                let bytes: &[u8] = bytes.strip_prefix(BOM).unwrap_or(bytes);
                out.push((
                    DataFile::new(path.clone(), Arc::<[u8]>::from(bytes)),
                    file.id(db),
                ));
            }
        }
    }
    out
}
