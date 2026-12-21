//! The integration tests of `folio-component-timer`, one module per former test file,
//! in one executable that links once and runs them side by side
//! (#1029). Run one module with
//! `cargo test -p folio-component-timer --test it <module>::`.

mod countdown;
mod dependency_direction;
mod golden;
mod live;
mod ring;
mod suite;
