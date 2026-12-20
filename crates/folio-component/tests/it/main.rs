//! The integration tests of `folio-component`, one module per former test file,
//! in one executable that links once and runs them side by side
//! (#1029). Run one module with
//! `cargo test -p folio-component --test it <module>::`.

mod affordances;
mod conformance;
mod decimal;
mod dependency_direction;
mod maths;
mod project_templates;
mod replay;
mod runtime;
mod slides;
mod states;
mod studio;
mod suite;
mod units;
