//! The integration tests of `folio-ooxml`, one module per former test file,
//! in one executable that links once and runs them side by side
//! (#1029). Run one module with
//! `cargo test -p folio-ooxml --test it <module>::`.

mod deck;
mod docx_drawing;
mod docx_notes;
mod docx_sections;
mod dotx;
mod extract;
mod omml;
mod packages;
mod picture;
mod tables;
mod template;
