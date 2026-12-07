//! The integration tests of `folio-core`, one module per former test file,
//! in one executable that links once and runs them side by side
//! (#1029). Run one module with
//! `cargo test -p folio-core --test it <module>::`.
//!
//! These stay executables of their own:
//! - `memory`: it runs its own executable again to measure the peak memory of a process of its own.

#[path = "../support/mod.rs"]
mod support;

mod base_rules;
mod component_rules;
mod components;
mod fmt;
mod grid_tracks;
mod linebreak;
mod manifest;
mod math_nesting;
