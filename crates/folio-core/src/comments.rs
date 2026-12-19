//! The comments a DOCX build writes as Word comments (SPEC §12.5,
//! D-173-3): what a host passes the world when a build asks for them
//! (`folio build --comments`). No other target reads them, and no build
//! reads the comment files themselves, which are hidden files of the
//! project (SPEC §12.1).

use std::collections::BTreeMap;
use std::ops::Range;

use ecow::{EcoString, EcoVec};

use crate::project::ProjectPath;

/// The comments to export, by the source file they are anchored in.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Exported {
    /// Each file's comments, in the order they are written.
    pub files: BTreeMap<ProjectPath, EcoVec<ExportComment>>,
}

impl Exported {
    /// Whether there are no comments.
    pub fn is_empty(&self) -> bool {
        self.files.values().all(EcoVec::is_empty)
    }
}

/// A comment to export, anchored at bytes of its file's current text.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ExportComment {
    /// The bytes it is anchored to; empty for a place between two bytes.
    pub range: Range<usize>,
    /// The comment itself.
    pub note: ExportNote,
    /// Whether it is resolved.
    pub resolved: bool,
    /// Its replies, in order.
    pub replies: EcoVec<ExportNote>,
}

/// The text of a comment or a reply, with who wrote it and when.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ExportNote {
    /// Who wrote it.
    pub author: EcoString,
    /// When, as an RFC 3339 time, as the host's clock gave it.
    pub created: Option<EcoString>,
    /// Its text, a paragraph per line.
    pub text: EcoString,
}
