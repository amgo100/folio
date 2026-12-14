//! The integration tests of `folio-render`, one module per former test file,
//! in one executable that links once and runs them side by side
//! (#1029). Run one module with
//! `cargo test -p folio-render --test it <module>::`.

mod overlay;
mod render;
mod wire;
