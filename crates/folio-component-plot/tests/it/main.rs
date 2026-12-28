//! The integration tests of `folio-component-plot`, one module per former test file,
//! in one executable that links once and runs them side by side
//! (#1029). Run one module with
//! `cargo test -p folio-component-plot --test it <module>::`.

#[path = "../../../folio-component/tests/support/component_dependencies.rs"]
mod dependency_direction;
mod generator;
mod golden;
mod plots;
mod suite;
