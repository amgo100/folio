//! The integration tests of `folio-component-physics`, one module per
//! subject, in one executable (#1029). Run one module with
//! `cargo test -p folio-component-physics --test it <module>::`.

mod constants;
#[path = "../../../folio-component/tests/support/component_dependencies.rs"]
mod dependency_direction;
mod suite;
