//! The integration tests of `folio-component-multicol`, one module per
//! former test file, in one executable that links once and runs them side
//! by side (#1029). Run one module with
//! `cargo test -p folio-component-multicol --test it <module>::`.

mod balance;
mod conformance;
#[path = "../../../folio-component/tests/support/component_dependencies.rs"]
mod dependency_direction;
mod golden;
mod suite;
