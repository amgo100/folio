//! The leak check of a PDF build, and of the output files of its packages.

use ecow::{EcoVec, eco_format};
use folio_core::db::{Build, Db};
use folio_core::diag::Diagnostic;
use folio_core::fonts::fonts;
use folio_pdf::Extracted;
use folio_syntax::DiagSpan;

use crate::pipeline::{FontTable, emit, pdf_input};

use super::LEAK_UNSEARCHED;
use super::found::Found;
use super::hidden::Hidden;
use super::provenance::provenance;
use super::search::{GAP, normalise, search, search_in};

pub(super) fn pdf_leaks(db: &dyn Db, build: Build<'_>) -> Option<EcoVec<Diagnostic>> {
    let hidden = Hidden::of(db, build)?;
    if hidden.is_empty() {
        return Some(EcoVec::new());
    }
    let variant = build.variant(db).clone();
    let mut found = Found::new(variant.as_ref().map(|v| v.as_str()));
    // The pages the PDF writes: a deck's step pages too (SPEC §10.4).
    let pages = folio_core::layout::deck_pages(db, build)?;
    let input = pdf_input(db, build).as_ref()?;
    let fonts = FontTable(fonts(db, build.project(db)));
    let document = input.document(pages, &fonts);
    provenance(&hidden, &document, &mut found);
    match emit(db, build).as_ref() {
        Some(bytes) => {
            // The project's allowlist (`[leaks] allow`, SPEC §4.1).
            let allow: Vec<String> = build
                .project(db)
                .manifest(db)
                .leaks
                .allow
                .iter()
                .map(|phrase| normalise(&phrase.v))
                .collect();
            found.files = Some((db, build.project(db)));
            let extracted = folio_pdf::extract_text(bytes);
            search_pdf(&hidden, extracted.as_ref(), &allow, input.whole, &mut found);
        }
        // The build reports why it cannot be written; say that its text
        // was not searched.
        None => found.diagnostics.push(
            Diagnostic::warning(
                input.whole,
                eco_format!(
                    "the PDF of {} was not searched for leaked text, as it could not be written",
                    found.variant
                ),
            )
            .with_code(LEAK_UNSEARCHED),
        ),
    }
    Some(found.diagnostics)
}

/// Searches the text read back from a written PDF as [`search`] does. A
/// file that could not be read (`None`), or a page that could not be read
/// to its end, fails the check with an error at `whole`, the document:
/// hidden text there would pass unseen (#1841).
pub(super) fn search_pdf(
    hidden: &Hidden,
    extracted: Option<&Extracted>,
    allow: &[String],
    whole: DiagSpan,
    found: &mut Found<'_>,
) {
    if let Some(extracted) = extracted {
        search(hidden, extracted, allow, found);
    }
    let error = match extracted {
        None => Diagnostic::error(
            whole,
            eco_format!(
                "the PDF of {} was not searched for leaked text, as it could not be read back",
                found.variant
            ),
        ),
        Some(Extracted { unread, .. }) if !unread.is_empty() => {
            let pages: Vec<String> = unread.iter().map(|page| (page + 1).to_string()).collect();
            Diagnostic::error(
                whole,
                eco_format!(
                    "the PDF of {} was not all searched for leaked text: page{} {} of the file \
                     {} too much to read back",
                    found.variant,
                    if pages.len() == 1 { "" } else { "s" },
                    pages.join(", "),
                    if pages.len() == 1 { "draws" } else { "draw" },
                ),
            )
            .with_hint("a very detailed drawing takes this much: simplify it, or use a PNG image")
        }
        Some(_) => return,
    };
    found.diagnostics.push(error.with_code(LEAK_UNSEARCHED));
}

/// The leak check of a package's output file of a PDF build (SPEC §6.4,
/// D-1645-1): its text, `text`, searched for the text the variant does not
/// show, as the PDF's text is. What the PDF's pages show counts as shown,
/// so the file leaks only what the PDF does not, and the PDF's own leaks
/// are its check's to report.
pub(crate) fn output_leaks(db: &dyn Db, build: Build<'_>, text: &str) -> EcoVec<Diagnostic> {
    let Some(hidden) = Hidden::of(db, build) else {
        return EcoVec::new();
    };
    if hidden.is_empty() {
        return EcoVec::new();
    }
    let variant = build.variant(db).clone();
    let mut found = Found::of(
        variant.as_ref().map(|v| v.as_str()),
        "package's output file",
    );
    if let Some(extracted) = emit(db, build)
        .as_ref()
        .and_then(|bytes| folio_pdf::extract_text(bytes))
    {
        for page in &extracted.pages {
            found.drawn.push_str(page);
            found.drawn.push(GAP);
        }
    }
    let allow: Vec<String> = build
        .project(db)
        .manifest(db)
        .leaks
        .allow
        .iter()
        .map(|phrase| normalise(&phrase.v))
        .collect();
    found.files = Some((db, build.project(db)));
    search_in(&hidden, &[], &[text.to_owned()], &allow, &mut found);
    found.diagnostics
}
