//! Reference text (SPEC §3.2, D-1586-1): elements whose text a component
//! sets from all of a build's instances of them at once, such as citations,
//! which a style numbers in the order they are cited, and the bibliography
//! that lists what they cite.

use std::ops::Range;
use std::sync::Arc;

use ecow::{EcoString, EcoVec};

use crate::instance::Instance;
use crate::lint::LintDiagnostic;
use crate::names::Name;
use crate::text::Location;
use crate::value::Value;

/// A declaration of reference text: the elements whose text one call of
/// [`crate::Component::references`] sets, and the component's properties
/// it reads.
///
/// The core collects every instance of the elements in a build, in
/// document order, with the data files their fields of type
/// [`crate::FieldType::Files`] name, and calls the component once, in
/// Resolve, as it resolves `@label` references. An inline element shows the
/// text the call gives it, where a reference's supplement, an outline's
/// title and the text stage read it as they read a reference's; a block
/// element shows a paragraph for each entry of the list the call gives it.
/// An instance the call gives nothing shows `??`, or no entries.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct ReferenceDecl {
    /// The name the core calls the component with, within its namespace:
    /// `citations`.
    pub name: Name,
    /// The component's elements whose text the call sets: `cite` and
    /// `bibliography`.
    pub elements: EcoVec<Name>,
    /// The component's properties whose computed values on the document's
    /// root the call reads: `citation-style`.
    pub properties: EcoVec<Name>,
}

impl ReferenceDecl {
    /// Reference text for these elements, reading no property.
    pub fn new(name: Name, elements: impl IntoIterator<Item = Name>) -> Self {
        Self {
            name,
            elements: elements.into_iter().collect(),
            properties: EcoVec::new(),
        }
    }

    /// The declaration, reading these of the component's properties on the
    /// document's root.
    pub fn reading(mut self, properties: impl IntoIterator<Item = Name>) -> Self {
        self.properties = properties.into_iter().collect();
        self
    }
}

/// What the core hands [`crate::Component::references`]: a build's
/// instances of the declared elements, the data files they name, the
/// document's language and the declared properties' values.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct ReferenceInput {
    /// The instances, in document order.
    pub instances: EcoVec<ReferenceInstance>,
    /// The data files the instances' fields of type
    /// [`crate::FieldType::Files`] name, each once, in the order they are
    /// first named.
    pub files: EcoVec<DataFile>,
    /// The language of the document's root: `en-GB`.
    pub lang: EcoString,
    /// The declared properties' computed values on the document's root, in
    /// the order the declaration lists them; [`Value::None`] where a
    /// property has none.
    pub properties: EcoVec<(Name, Value)>,
}

impl ReferenceInput {
    /// The input of a build with these instances and files, in a language,
    /// reading no property.
    pub fn new(
        instances: impl IntoIterator<Item = ReferenceInstance>,
        files: impl IntoIterator<Item = DataFile>,
        lang: impl Into<EcoString>,
    ) -> Self {
        Self {
            instances: instances.into_iter().collect(),
            files: files.into_iter().collect(),
            lang: lang.into(),
            properties: EcoVec::new(),
        }
    }

    /// The input, with these property values.
    pub fn with_properties(mut self, properties: impl IntoIterator<Item = (Name, Value)>) -> Self {
        self.properties = properties.into_iter().collect();
        self
    }

    /// The value of a declared property, if it has one.
    pub fn property(&self, name: &str) -> Option<&Value> {
        self.properties
            .iter()
            .find(|(n, _)| n.as_str() == name)
            .map(|(_, value)| value)
            .filter(|value| !matches!(value, Value::None))
    }

    /// The file at a project path, if an instance names it.
    pub fn file(&self, path: &str) -> Option<&DataFile> {
        self.files.iter().find(|f| f.path == path)
    }
}

/// An instance of one of the declared elements.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct ReferenceInstance {
    /// Its view: its fields with plain values, without parts. A field of
    /// type [`crate::FieldType::Files`] holds the project paths of its
    /// files, as an array of strings.
    pub instance: Instance,
    /// Whether it stands in content that a `hidden` or `space` display
    /// only measures (SPEC §6.3): it shows text of the width it would
    /// take, and nothing should be reported about it while other
    /// instances can be.
    pub measured: bool,
}

impl ReferenceInstance {
    /// An instance, shown or only measured.
    pub fn new(instance: Instance, measured: bool) -> Self {
        Self { instance, measured }
    }
}

/// A data file of the project, as an instance names it.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct DataFile {
    /// Its project path: `refs.bib`.
    pub path: EcoString,
    /// Its bytes, as they are on disk.
    pub bytes: Arc<[u8]>,
}

impl DataFile {
    /// A file with its bytes.
    pub fn new(path: impl Into<EcoString>, bytes: impl Into<Arc<[u8]>>) -> Self {
        Self {
            path: path.into(),
            bytes: bytes.into(),
        }
    }
}

/// What [`crate::Component::references`] gives: the text of each inline
/// instance, the entries of each block instance, and diagnostics.
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct ReferenceSet {
    /// The text each inline instance shows: `[1]`, `(Newton, 1687)`.
    pub texts: EcoVec<(Location, EcoString)>,
    /// The entries each block instance shows, a paragraph each.
    pub lists: EcoVec<(Location, EcoVec<EcoString>)>,
    /// What is wrong, at instances and, through
    /// [`LintDiagnostic::with_file`], places in the data files; codes are
    /// qualified by the component's namespace as lints' are.
    pub diagnostics: EcoVec<LintDiagnostic>,
}

impl ReferenceSet {
    /// An empty set.
    pub fn new() -> Self {
        Self::default()
    }

    /// The set, with the text of an inline instance.
    pub fn with_text(mut self, at: Location, text: impl Into<EcoString>) -> Self {
        self.texts.push((at, text.into()));
        self
    }

    /// The set, with the entries of a block instance.
    pub fn with_list(mut self, at: Location, entries: impl IntoIterator<Item = EcoString>) -> Self {
        self.lists.push((at, entries.into_iter().collect()));
        self
    }

    /// The set, with a diagnostic.
    pub fn with_diagnostic(mut self, diagnostic: LintDiagnostic) -> Self {
        self.diagnostics.push(diagnostic);
        self
    }
}

/// A place in a data file that a diagnostic concerns: the file's project
/// path and, if it knows, the bytes, counted from the start of
/// [`DataFile::bytes`].
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct FilePlace {
    /// The file's project path.
    pub path: EcoString,
    /// The bytes it concerns.
    pub range: Option<Range<usize>>,
}
