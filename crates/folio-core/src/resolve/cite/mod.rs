//! Citations and bibliographies (SPEC §4.5): `#cite(<key>)` cites an entry
//! of the files that `#bibliography("refs.bib")` names, and the
//! bibliography lists the entries the variant cites.
//!
//! Hayagriva sets both in a style of its bundled archive, which the
//! inherited property `citation-style` names on `doc` (D-61-3), in the
//! language of the document. Files are BibTeX (`.bib`) or CSL-JSON
//! (`.json`); a document reads one format, because hayagriva sets entries
//! of one type at a time. Folio never reads a user's CSL file (D-61-1).
//!
//! Citations are set in document order, on the variant's selected tree,
//! so a citation the variant hides is not in its bibliography. The text is
//! plain: the style's italics and bold are not kept.

//!
//! The setting itself, with hayagriva, is in `set`, behind the feature
//! `citations`; without it, `off` reports each citation and bibliography
//! as unavailable (D-1565-1).

#[cfg(feature = "citations")]
use std::ops::Range;

use ecow::{EcoString, EcoVec};
use folio_component::Location;
use folio_syntax::Span;

#[cfg(feature = "citations")]
mod set;
#[cfg(feature = "citations")]
pub(crate) use set::Library;
#[cfg(feature = "citations")]
pub(super) use set::resolve;

#[cfg(not(feature = "citations"))]
mod off;
#[cfg(not(feature = "citations"))]
pub(super) use off::resolve;
#[cfg(not(feature = "citations"))]
pub(crate) use off::unavailable;

/// The citation style where `citation-style` names none (D-61-3).
pub const DEFAULT_STYLE: &str = "ieee";

/// A citation, set.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Citation {
    /// The `cite` element instance.
    pub location: Location,
    /// The key it cites.
    pub key: EcoString,
    /// The text it shows: `[1]`, `(Newton, 1687)`, or [`UNRESOLVED`](crate::resolve::UNRESOLVED)
    /// where no entry has the key.
    pub text: EcoString,
}

/// A bibliography, set: the entries the variant cites, in the style's
/// order.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Bibliography {
    /// The `bibliography` element instance.
    pub location: Location,
    /// Its entries.
    pub entries: EcoVec<BibEntry>,
}

/// An entry of a bibliography.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct BibEntry {
    /// The entry's key.
    pub key: EcoString,
    /// Its text, as the style sets it.
    pub text: EcoString,
}

/// A `cite` element instance, waiting for the whole tree to be walked.
pub(super) struct PendingCite {
    pub location: Location,
    pub key: EcoString,
    pub span: Span,
    /// Whether it is in content a space only measures (SPEC §6.3): it
    /// shows the text of a citation of its key elsewhere, and reports
    /// nothing.
    pub quiet: bool,
}

/// A `bibliography` element instance, waiting for the whole tree.
pub(super) struct PendingBib {
    pub location: Location,
    /// The project paths of its files.
    #[cfg_attr(not(feature = "citations"), expect(dead_code))]
    pub sources: Vec<EcoString>,
    pub span: Span,
    pub quiet: bool,
}

/// Why a bibliography file could not be read.
#[cfg(feature = "citations")]
#[derive(Debug, Clone)]
pub(crate) struct LibraryError {
    /// What is wrong.
    pub message: EcoString,
    /// The bytes of the file it is about, if it knows.
    pub range: Option<Range<usize>>,
}

#[cfg(feature = "citations")]
impl LibraryError {
    fn new(message: impl Into<EcoString>) -> Self {
        Self {
            message: message.into(),
            range: None,
        }
    }
}

/// What a script sees of an entry: `bib("refs.bib")` (D-61-4).
#[cfg(feature = "citations")]
#[derive(Debug, Clone)]
pub(crate) struct Summary {
    pub key: EcoString,
    /// The entry type: `article`, `book`, …
    pub kind: EcoString,
    pub title: Option<EcoString>,
    /// The authors, each given name first.
    pub authors: Vec<EcoString>,
    pub year: Option<i64>,
}
