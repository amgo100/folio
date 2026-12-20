//! Citations and bibliographies in a build of Folio without the feature
//! `citations` (D-1565-1): each `cite` and `bibliography` the variant shows
//! is an error that says this build cannot set it, a citation shows
//! [`UNRESOLVED`] and a bibliography lists nothing. `bib()` fails with the
//! same words.

use ecow::EcoVec;
use folio_text::Lang;

use super::{Bibliography, Citation, LibraryError, PendingBib, PendingCite, Summary};
use crate::db::{Build, Db};
use crate::diag::{self, Diagnostic};
use crate::resolve::UNRESOLVED;

/// What the errors say.
pub(crate) const UNAVAILABLE: &str = "this build of Folio cannot set citations and bibliographies";

/// The hint beside them.
const HINT: &str = "it was built without the Cargo feature `citations`; \
     use a build of Folio that has it, such as the `folio` command";

/// No bibliography file can be read.
#[derive(Debug, Clone)]
pub(crate) enum Library {}

impl Library {
    /// Fails: this build reads no bibliography files.
    pub(crate) fn parse(_path: &str, _bytes: &[u8]) -> Result<Self, LibraryError> {
        Err(LibraryError::new(UNAVAILABLE))
    }

    /// Never called: no library exists.
    pub(crate) fn summaries(&self) -> Vec<Summary> {
        match *self {}
    }
}

/// Reports each shown citation and bibliography as unavailable.
pub(in crate::resolve) fn resolve(
    db: &dyn Db,
    _build: Build<'_>,
    _style: Option<&str>,
    _lang: &Lang,
    cites: &[PendingCite],
    bibs: &[PendingBib],
) -> (EcoVec<Citation>, EcoVec<Bibliography>) {
    let spans = cites
        .iter()
        .filter(|c| !c.quiet)
        .map(|c| c.span)
        .chain(bibs.iter().filter(|b| !b.quiet).map(|b| b.span));
    for span in spans {
        diag::report(
            db,
            Diagnostic::error(span, UNAVAILABLE)
                .with_code("citations-unavailable")
                .with_hint(HINT),
        );
    }
    let citations = cites
        .iter()
        .map(|cite| Citation {
            location: cite.location,
            key: cite.key.clone(),
            text: UNRESOLVED.into(),
        })
        .collect();
    let bibliographies = bibs
        .iter()
        .map(|bib| Bibliography {
            location: bib.location,
            entries: EcoVec::new(),
        })
        .collect();
    (citations, bibliographies)
}
