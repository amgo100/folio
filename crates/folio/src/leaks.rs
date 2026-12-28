//! The leak check (SPEC §6.4): content that a variant does not show never
//! reaches its outputs.
//!
//! The check has two lines:
//!
//! - **Provenance.** Every item the PDF writer is given names where it came
//!   from: each box and image the element instance it is a box of, each
//!   glyph its text node and the innermost instance it is in, each node of
//!   the structure (and so each bookmark and alternate description) its
//!   instance, each destination and link its own, and the metadata the
//!   nodes it was read from ([`folio_pdf::Info::provenance`]). An item that
//!   names an instance or a text node the variant does not show is a leak
//!   (`leak`).
//! - **Text.** The written file is read back as a reader sees it
//!   ([`folio_pdf::extract_text`]: page text through the fonts' `ToUnicode`
//!   maps, and every text string and the XMP metadata), and searched for
//!   the text of what the variant does not show: any six words in a row of
//!   it, or any 30 letters and digits, compared without case, spaces or
//!   punctuation (`leak-text`). A sequence that the variant also shows, as
//!   when an answer repeats the question's words, is not a leak, and
//!   neither is one within a phrase of the project's allowlist (`[leaks]
//!   allow`), a match of letters taken as the whole words it holds
//!   (D-549-1).
//!
//! What a variant does not show is what Select leaves out of its document
//! tree or replaces ([`folio_core::variants::select`]), the speaker notes
//! of a handout (`presentation: handout`) even where a stylesheet shows
//! them (D-1014-4), and what the project's other variants show that it
//! does not, such as an answer written in `#if variant == "markscheme"
//! [..]`: the instances and text nodes of their selected trees, of the
//! same version, that its own selected tree lacks. Instances are told
//! apart by location, which is the same in every variant (D-339-1), so of
//! two instances made from one span, one hidden and one shown, only the
//! hidden one counts.
//!
//! PDF, PPTX and DOCX are checked. In PPTX, every run, picture and shape names
//! its source node and instance (the deck's provenance), the boxes drawn as
//! pictures are checked as a PDF's pages are, and the text searched is the
//! written file's, from the OOXML text model with runs joined
//! ([`folio_ooxml::extract::extract_text`]). DOCX is checked as PPTX is
//! (#114): every run, field result and picture the writer logs names its
//! source node and instance, the text it shows is the text stage's
//! paragraphs piece by piece, the boxes drawn as pictures are checked as
//! pages, and the written file's text is searched wherever the package
//! holds it (runs Word hides, comments, alternate descriptions, field
//! instructions and results, bookmarks, document properties, headers,
//! footers, notes, text boxes and SVG pictures); a bookmark named for a
//! label the variant does not show is a leak by its name (D-606-1). A live
//! build is checked for what a live presentation sends its clients (#138,
//! `live::sent`): the boxes of every step's display list, of its
//! animations' frames and of its pages painted for dynamic elements, by
//! provenance as a PDF's pages are, and the text a client receives,
//! from each glyph run as the wire format carries it and the text sent as
//! text (titles, speaker notes, the accessible mirror's).

use ecow::EcoVec;
use folio_component::Target;
use folio_core::db::{Build, Db};
use folio_core::diag::Diagnostic;

mod deck;
mod docx;
mod fields;
mod found;
mod hidden;
mod live;
mod office;
mod pdf;
mod provenance;
mod search;
#[cfg(test)]
mod tests;

use self::deck::pptx_leaks;
use self::docx::docx_leaks;
use self::live::live_leaks;
use self::pdf::pdf_leaks;

#[cfg(test)]
pub(crate) use self::docx::MAX_BOOKMARK_NAME;
pub(crate) use self::docx::{Measured, bookmark_name};
pub(crate) use self::pdf::output_leaks;

/// The code of a leak that provenance finds.
pub const LEAK: &str = "leak";

/// The code of hidden text found in an output.
pub const LEAK_TEXT: &str = "leak-text";

/// The code of an output's text that was not searched for leaks, or not
/// all of it: a warning for a file that could not be written, or an Office
/// file parts of which could not be read, and an error for a PDF that was
/// written and could not be read back whole (#1841).
pub const LEAK_UNSEARCHED: &str = "leak-unsearched";

/// How many words in a row of hidden text make a leak.
pub const WORDS: usize = 6;

/// How many letters and digits in a row of hidden text make a leak.
pub const CHARS: usize = 30;

/// Checks a build for leaks (SPEC §6.4): its diagnostics, each an error
/// with the code [`LEAK`] or [`LEAK_TEXT`] at the hidden node: PDF, PPTX,
/// DOCX and live builds. A build that could not be styled or written has
/// nothing to check.
#[salsa::tracked(returns(ref))]
pub(crate) fn leaks(db: &dyn Db, build: Build<'_>) -> EcoVec<Diagnostic> {
    match build.target(db) {
        Target::Pdf => pdf_leaks(db, build).unwrap_or_default(),
        Target::Pptx => pptx_leaks(db, build).unwrap_or_default(),
        Target::Docx => docx_leaks(db, build).unwrap_or_default(),
        Target::Live => live_leaks(db, build).unwrap_or_default(),
    }
}
