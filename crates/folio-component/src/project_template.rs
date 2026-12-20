//! Project templates (SPEC §3.2, §12.1): the projects a component offers
//! to start from, which `folio new` writes into a folder and an editor's
//! New Project dialog lists beside the core's own.

use ecow::{EcoString, EcoVec};

use crate::names::Name;

/// The names of the core's own project templates: a component may not
/// declare a template of one of these names.
pub const RESERVED_TEMPLATES: [&str; 2] = ["notes", "slides"];

/// What stands in a template's files for the version of the compiler that
/// writes it, which a manifest pins as `compiler = "{compiler}"`.
pub const COMPILER_PLACEHOLDER: &str = "{compiler}";

/// The file every project template starts with: its manifest.
pub const TEMPLATE_MANIFEST: &str = "folio.toml";

/// A declaration of a project template (SPEC §3.2): a name, which
/// `folio new <name>` takes, what it makes in a few words, and its files.
///
/// The first file is the manifest, `folio.toml`, which pins the compiler
/// as `compiler = "{compiler}"` and declares the component under
/// `[components]` (`exam = {}`), so that the project it makes uses it.
/// Paths are relative to the project, with `/` between their parts. A
/// template uses only bundled fonts and first-party components, or the
/// component itself, so that it builds without a network.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct ProjectTemplateDecl {
    /// The template's name, which `folio new` takes.
    pub name: Name,
    /// What it makes, in a few words: "a question paper and its mark
    /// scheme".
    pub what: EcoString,
    /// Its files, each a path in the project and its text, the manifest
    /// first.
    pub files: EcoVec<(EcoString, EcoString)>,
}

impl ProjectTemplateDecl {
    /// A template `name` that makes `what`, without files yet.
    pub fn new(name: Name, what: impl Into<EcoString>) -> Self {
        Self {
            name,
            what: what.into(),
            files: EcoVec::new(),
        }
    }

    /// The template, with one more file: its path in the project and its
    /// text.
    pub fn with_file(mut self, path: impl Into<EcoString>, text: impl Into<EcoString>) -> Self {
        self.files.push((path.into(), text.into()));
        self
    }
}

/// Whether a template's path is one a project can hold: relative, with `/`
/// between parts that are neither empty nor `.` or `..`, and without a
/// backslash or a colon, which would name a drive on Windows.
pub(crate) fn is_project_path(path: &str) -> bool {
    !path.is_empty()
        && !path.contains(['\\', ':'])
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}
