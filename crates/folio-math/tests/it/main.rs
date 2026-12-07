//! The integration tests of `folio-math`, one module per former test file,
//! in one executable that links once and runs them side by side
//! (#1029). Run one module with
//! `cargo test -p folio-math --test it <module>::`.

mod golden;
mod layout;
mod quantity;
