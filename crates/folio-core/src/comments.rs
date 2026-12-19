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

/// A comment to export, with its anchor as its comment file keeps it: the
/// build finds it again in the file's text as it is then, so that edits
/// made after the comments were handed over move it as they move the file.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ExportComment {
    /// Its anchor.
    pub anchor: ExportAnchor,
    /// The comment itself.
    pub note: ExportNote,
    /// Whether it is resolved.
    pub resolved: bool,
    /// Its replies, in order.
    pub replies: EcoVec<ExportNote>,
}

/// Where a comment is anchored, as its comment file keeps it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ExportAnchor {
    /// The bytes it held when it was last placed; empty for a place.
    pub range: Range<usize>,
    /// Their text.
    pub quote: EcoString,
    /// The text just before them.
    pub before: EcoString,
    /// The text just after them.
    pub after: EcoString,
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
