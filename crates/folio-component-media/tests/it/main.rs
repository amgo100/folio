//! The integration tests of `folio-component-media`, one module per file,
//! in one executable that links once and runs them side by side (#1029).
//! Run one module with `cargo test -p folio-component-media --test it <module>::`.

mod cameras;
#[path = "../../../folio-component/tests/support/component_dependencies.rs"]
mod dependency_direction;
mod live;
mod suite;
mod videos;
