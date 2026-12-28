//! The integration tests of `folio-syntax`, one module per former test file,
//! in one executable that links once and runs them side by side
//! (#1029). Run one module with
//! `cargo test -p folio-syntax --test it <module>::`.

mod broken_reparse;
mod chains;
mod fmt;
mod lines;
mod marker_column;
mod markup;
mod round_trip;
mod scripts;
mod stylesheet;
mod stylesheet_reparse;
