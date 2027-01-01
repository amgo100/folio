//! The integration tests of `folio-component-draw3d`, one module per file,
//! in one executable that links once and runs them side by side (#1029).
//! Run one module with `cargo test -p folio-component-draw3d --test it <module>::`.

mod animation;
#[path = "../../../folio-component/tests/support/component_dependencies.rs"]
mod dependency_direction;
mod drawings;
mod live;
mod suite;
