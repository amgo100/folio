//! The integration tests of `folio-component-units`, one module per
//! subject, in one executable (#1029). Run one module with
//! `cargo test -p folio-component-units --test it <module>::`.

#[path = "../../../folio-component/tests/support/component_dependencies.rs"]
mod dependency_direction;
mod functions;
mod suite;
