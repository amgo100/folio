//! The integration tests of `folio-component-inputs`, one module per former test file,
//! in one executable that links once and runs them side by side
//! (#1029). Run one module with
//! `cargo test -p folio-component-inputs --test it <module>::`.

// The example package with a countdown, shared with `folio`'s tests.
#[path = "../../../folio/tests/it/clock.rs"]
mod clock;
mod controls;
#[path = "../../../folio-component/tests/support/component_dependencies.rs"]
mod dependency_direction;
mod golden;
mod live;
mod suite;
