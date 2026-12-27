//! The integration tests of `folio-component-citations`, one module per
//! subject, in one executable (#1029). Run one module with
//! `cargo test -p folio-component-citations --test it <module>::`.

#[path = "../../../folio-component/tests/support/component_dependencies.rs"]
mod dependency_direction;
mod suite;
