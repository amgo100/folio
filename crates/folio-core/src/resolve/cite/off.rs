//! Citations and bibliographies in a build of Folio without the feature
//! `citations` (D-1565-1): each `cite` and `bibliography` the variant shows
//! is an error that says this build cannot set it, a citation shows
//! [`UNRESOLVED`] and a bibliography lists nothing. `bib()` fails with the
//! same error ([`unavailable`]).

use ecow::EcoVec;
use folio_syntax::Span;
use folio_text::Lang;

use super::{Bibliography, Citation, PendingBib, PendingCite};
use crate::db::{Build, Db};
use crate::diag::{self, Diagnostic};
use crate::eval::EvalError;
use crate::resolve::UNRESOLVED;

/// What the errors say.
const UNAVAILABLE: &str = "this build of Folio cannot set citations and bibliographies";

/// The hint beside them.
const HINT: &str = "it was built without the Cargo feature `citations`; \
     use a build of Folio that has it, such as the `folio` command";

/// The error of `bib()` at `span`.
pub(crate) fn unavailable(span: Span) -> EvalError {
    EvalError::new(span, UNAVAILABLE)
        .with_code("citations-unavailable")
        .with_hint(HINT)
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
