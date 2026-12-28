//! Folio's test infrastructure (SPEC §14): the shared test corpus, layout
//! golden files, the fuzz harnesses, the reference document generator and
//! what the benchmarks build.
//!
//! - [`columns`] holds the prototype column container (SPEC §3.3), which
//!   the container tests of `folio` include and the layout golden files
//!   draw a document with.
//! - [`composed`] makes a deck a host composes from many sources in
//!   memory (#1383), which the benchmarks recompose.
//! - [`corpus`] reads the projects of `tests/corpus`, which the golden,
//!   PDF, determinism and command-line tests all build.
//! - [`golden`] compares output with the files in `tests/golden`, and
//!   writes them when `FOLIO_BLESS` is set. Layout goldens are fragment
//!   dumps ([`golden::dump_pages`]) until the rasteriser of M1 lets them be
//!   page images compared with a perceptual threshold.
//! - [`fuzz`] holds the bodies of the `cargo fuzz` targets in `fuzz/`, so
//!   that the inputs that once failed are replayed on stable Rust by
//!   `cargo test` (`tests/it/fuzz.rs`).
//! - [`fuzz_image`] holds the body of the `image` fuzz target (image files
//!   read, written to PDF and rendered), which [`fuzz`] registers.
//! - [`fuzz_inputs`] holds the bodies of the `data`, `font`, `package` and
//!   `portable` fuzz targets, which [`fuzz`] registers.
//! - [`fuzz_template`] holds the body of the `template` fuzz target (Word
//!   and PowerPoint templates read, and a document written on a Word one),
//!   which [`fuzz`] registers.
//! - [`live_budget`] draws frames of the acceptance lesson's animated
//!   slide and live region for the live target's budgets (SPEC §10.3,
//!   §10.6), which the benchmarks measure.
//! - [`ooxml`] normalises DOCX and PPTX packages into golden text and
//!   gathers the Office outputs of the corpus that `tests/office/check.py`
//!   validates (SPEC §14.2).
//! - [`refdoc`] generates the reference document of SPEC §14.1 and smaller
//!   documents of the same make-up.
//! - [`roundtrip`] makes random sequences of the editor's transactions on
//!   the acceptance documents and checks that they round-trip: the edited
//!   source recompiles to what a fresh world gives, and undo restores the
//!   original bytes (SPEC §12.4, §15).
//! - [`targets`] holds the workloads of the other rows of SPEC §14.1
//!   (#165): structural edits, a reflow, a column set, a cold compile, the
//!   Office exports and an editing session's memory.
//!
//! The benchmarks are in `benches/compile.rs` (instruction counts, the gate
//! of SPEC §14.1) and `src/bin/folio-wall.rs` (wall-clock times). The
//! scripts in `scripts/` run them; `tests/README.md` describes the whole
//! layout.

#![forbid(unsafe_code)]

pub mod columns;
pub mod composed;
pub mod conformance;
pub mod corpus;
pub mod fuzz;
pub mod fuzz_image;
pub mod fuzz_inputs;
pub mod fuzz_template;
pub mod golden;
pub mod live_budget;
pub mod ooxml;
pub mod refdoc;
pub mod roundtrip;
pub mod targets;

use std::path::{Path, PathBuf};

/// The repository's root directory.
pub fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}
