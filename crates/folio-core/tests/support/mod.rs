//! Evaluating a script in a database of its own, for the tests of the
//! evaluator that need no layout.

use std::collections::BTreeMap;
use std::num::NonZeroU16;
use std::sync::Arc;

use ecow::EcoVec;
use folio_component::Registry;
use folio_core::db::{BuildMode, Db, Project, SourceFile};
use folio_core::diag::Reported;
use folio_core::eval::{Limits, evaluate as evaluate_project};
use folio_core::project::{Lockfile, Manifest, ProjectPath};
use folio_syntax::{FileId, Source};

/// A database for evaluation alone.
#[salsa::db]
#[derive(Clone, Default)]
struct Database {
    storage: salsa::Storage<Self>,
    text: Arc<folio_core::text::Cache>,
    layout: Arc<folio_core::layout::Cache>,
    pages: Arc<folio_core::layout::PageCache>,
    system_faces: Arc<folio_core::fonts::SystemFaces>,
    font_runs: Arc<folio_core::fonts::RunCache>,
    style_interner: Arc<folio_core::style::StyleInterner>,
}

#[salsa::db]
impl salsa::Database for Database {}

#[salsa::db]
impl Db for Database {
    fn text_cache(&self) -> &folio_core::text::Cache {
        &self.text
    }

    fn layout_cache(&self) -> &folio_core::layout::Cache {
        &self.layout
    }

    fn page_cache(&self) -> &folio_core::layout::PageCache {
        &self.pages
    }

    fn system_faces(&self) -> &folio_core::fonts::SystemFaces {
        &self.system_faces
    }

    fn font_runs(&self) -> &folio_core::fonts::RunCache {
        &self.font_runs
    }

    fn style_interner(&self) -> &folio_core::style::StyleInterner {
        &self.style_interner
    }
}

const MANIFEST: &str = "\
[project]
entry = \"main.fol\"
edition = \"2027\"
compiler = \"0.0.0\"
";

/// A database with a project whose entry file is `script`.
#[allow(dead_code, reason = "not every test here needs a project")]
pub(crate) fn project(script: &str, limits: Limits) -> (impl Db, Project) {
    project_with(script, limits, Registry::default())
}

/// A database with a project whose entry file is `script`, hosting the
/// components of `registry`.
#[allow(dead_code, reason = "not every test here needs one")]
pub(crate) fn project_with(script: &str, limits: Limits, registry: Registry) -> (impl Db, Project) {
    let db = Database::default();
    // The project declares the first-party components registered (D-1557-1).
    let declared: String = registry
        .components()
        .map(|c| c.name().as_str())
        .filter(|name| folio_core::project::FIRST_PARTY_COMPONENTS.contains(name))
        .map(|name| format!("{name} = {{}}\n"))
        .collect();
    let text = format!("{MANIFEST}\n[components]\n{declared}");
    let manifest = Manifest::parse(&text, FileId::from_raw(NonZeroU16::MIN)).unwrap();
    let path = ProjectPath::new("main.fol").unwrap();
    let id = FileId::from_raw(NonZeroU16::new(2).unwrap());
    let file = SourceFile::new(&db, path.clone(), Source::new(id, script.into()));
    let project = Project::new(
        &db,
        manifest,
        Lockfile::default(),
        BTreeMap::from([(path, file)]),
        BTreeMap::new(),
        BTreeMap::new(),
        EcoVec::new(),
        EcoVec::new(),
        EcoVec::new(),
        BuildMode::Build,
        registry,
        None,
        limits,
    );
    (db, project)
}

/// Evaluates `script` as a project's entry file within `limits`, and
/// returns the messages of the errors it reports.
#[allow(dead_code, reason = "not every test here evaluates")]
pub(crate) fn evaluate(script: &str, limits: Limits) -> Vec<String> {
    let (db, project) = project(script, limits);
    let _ = evaluate_project(&db, project, None, None);
    evaluate_project::accumulated::<Reported>(&db, project, None, None)
        .into_iter()
        .map(|reported| reported.0.message.to_string())
        .collect()
}
