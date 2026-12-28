//! The integration tests of `folio-testkit`, one module per former test file,
//! in one executable that links once and runs them side by side
//! (#1029). Run one module with
//! `cargo test -p folio-testkit --test it <module>::`.

mod composed;
mod containers;
mod deck_manifest;
mod differential;
mod fuzz;
mod golden;
mod host_fonts;
mod leaks;
mod live_animate;
mod live_budget;
mod live_dynamic;
mod live_packages;
mod live_regions;
mod live_target;
mod office_editable;
mod pptx_text;
mod refdoc;
mod roundtrip;
mod shapes;
mod svg_text;
mod targets;
