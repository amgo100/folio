//! The integration tests of `folio-cli`, one module per former test file,
//! in one executable that links once and runs them side by side
//! (#1029). Run one module with
//! `cargo test -p folio-cli --test it <module>::`.

mod cli;
mod fonts;
mod guide;
mod guide_reference;
mod leaks;
mod new_query;
mod outputs;
mod toolchain;
mod watch;
