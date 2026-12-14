//! Asset importers (SPEC §3.2): readers a component gives for data
//! formats, such as a data logger's dialect of CSV, which scripts read with
//! `read(path, format: "name")` and pass on, to a plot's
//! `series(data: ..)` or anywhere else a script takes data.

use std::ops::Range;

use ecow::{EcoString, EcoVec};

use crate::names::Name;

/// The formats the core reads itself, by the names of its own readers:
/// a component may not declare an importer of one of these names.
pub const RESERVED_FORMATS: [&str; 6] = ["text", "json", "toml", "csv", "yaml", "bib"];

/// A declaration of an asset importer (SPEC §3.2): the name of the format
/// it reads, which `read(path, format: "name")` names, and the file
/// extensions it reads by default where `format: auto` asks for the format
/// a file's extension gives.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct ImporterDecl {
    /// The format's name, unqualified. A script names it so, or qualified
    /// by the component's namespace (`logger.dlog`) where two components
    /// in use declare the name.
    pub name: Name,
    /// The extensions of the files it reads with `format: auto`, without
    /// the dot and in lower case (`dlog`); none by default.
    pub extensions: EcoVec<EcoString>,
}

impl ImporterDecl {
    /// An importer of the format `name`, which reads no extension by
    /// default.
    pub fn new(name: Name) -> Self {
        Self {
            name,
            extensions: EcoVec::new(),
        }
    }

    /// The importer, reading files with these extensions where `format:
    /// auto` asks for the format a file's extension gives.
    pub fn with_extensions(mut self, extensions: impl IntoIterator<Item = EcoString>) -> Self {
        self.extensions = extensions.into_iter().collect();
        self
    }
}

/// Why an importer could not read a file: a message, and where in the
/// file's bytes it went wrong, if anywhere, which the core shows as a
/// place in the file.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct ImportError {
    /// What is wrong, as a sentence fragment: `a reading without a time`.
    pub message: EcoString,
    /// The bytes of the file it concerns, counted from the start of the
    /// bytes the importer was given.
    pub range: Option<Range<usize>>,
}

impl ImportError {
    /// An error with a message and no place in the file.
    pub fn new(message: impl Into<EcoString>) -> Self {
        Self {
            message: message.into(),
            range: None,
        }
    }

    /// The error, at the bytes `range` of the file.
    pub fn at(mut self, range: Range<usize>) -> Self {
        self.range = Some(range);
        self
    }
}
