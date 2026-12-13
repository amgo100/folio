//! The integration tests of `folio-component-inputs`, one module per former test file,
//! in one executable that links once and runs them side by side
//! (#1029). Run one module with
//! `cargo test -p folio-component-inputs --test it <module>::`.

mod controls;
mod dependency_direction;
mod golden;
mod live;
mod suite;
