//! The document model (SPEC §1.5, §4.2, §4.3): the built-in elements and
//! their schemas, and the typed document tree that the later stages read.
//!
//! Evaluation makes element instances and checks each against its schema
//! as it makes it, so fields have their declared types and defaults, and
//! bodies fit their content models. The [`document`] query then gives the
//! evaluated content its structure: the `doc` element at the root, inline
//! content grouped into paragraphs, list items into lists, and the blocks
//! after each heading into nested sections.
//!
//! This is the stage that becomes `folio-model` (SPEC §2.2) once its
//! interface settles.

mod builtins;
pub(crate) mod collected;
mod link;
pub(crate) mod listed;
mod tree;
mod usage;

use folio_component::{ElementSchema, QualifiedName};

pub use self::builtins::{
    Builtin, GRAPHIC_PRIMITIVES, builtin, builtins, is_blackout, is_block, is_speaker,
};
pub use self::link::{link_text, reading, reading_runs};
pub use self::tree::{Document, document, section_sets_mark};
pub(crate) use self::tree::{is_builtin_named, is_made_section, visit_origins};
pub use self::usage::{Uses, uses};

use crate::db::{Db, Project, component_host};

/// The word for an element in a language, as a template's `term()` shows it:
/// the word of its reference key (SPEC §4.5).
pub fn term(
    db: &dyn Db,
    project: Project,
    name: &QualifiedName,
    lang: &folio_text::Lang,
) -> Option<ecow::EcoString> {
    let key = schema(db, project, name)?.ref_key.clone()?;
    let word = match &name.namespace {
        None => crate::locale::word(lang, key.as_str())?,
        Some(_) => {
            let host = component_host(db, project).as_ref()?;
            let component = host.element(name).ok()?.component;
            crate::locale::component_word(component, lang, key.as_str())?
        }
    };
    Some(word.text.into())
}

/// The schema of an element: a built-in element for an unqualified name, a
/// component's element for a qualified one. Calls of component elements are
/// always qualified once evaluated, whether or not the source qualified
/// them, because the global scope resolves unqualified names (SPEC §3.6).
pub fn schema<'a>(
    db: &'a dyn Db,
    project: Project,
    name: &QualifiedName,
) -> Option<&'a ElementSchema> {
    match &name.namespace {
        None => builtin(name.name.as_str()).map(|b| &b.schema),
        Some(_) => component_host(db, project)
            .as_ref()?
            .element(name)
            .ok()
            .map(|resolved| resolved.item),
    }
}

/// Whether `field` of the built-in `#doc` call is one the document says of
/// itself (D-2053-1): not one every element has, a target's copy of one
/// (`override@pptx`), nor one of its schema's.
pub fn is_doc_own_field(element: &QualifiedName, field: &str) -> bool {
    element.namespace.is_none()
        && element.name.as_str() == "doc"
        && crate::pipeline::slides::is_own_field(builtin("doc").map(|b| &b.schema), field)
}

/// The schema of an element as an editor offers its fields: [`schema`],
/// with the project's switches as fields of `#in-variant` and
/// `#except-variant`, each a choice of its values, as a call writes them
/// (`audience: "teacher"`, SPEC §6.2), beside the field `switches` that
/// evaluation gathers them in.
pub fn editing_schema<'a>(
    db: &'a dyn Db,
    project: Project,
    name: &QualifiedName,
) -> Option<&'a ElementSchema> {
    let schema = schema(db, project, name)?;
    if name.namespace.is_none()
        && let Some(with_switches) = crate::variants::condition::editing_schemas(db, project)
            .iter()
            .find(|s| s.name == name.name)
    {
        return Some(with_switches);
    }
    Some(schema)
}
