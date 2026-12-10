//! The integration tests of `folio-cli`, one module per former test file,
//! in one executable that links once and runs them side by side
//! (#1029). Run one module with
//! `cargo test -p folio-cli --test it <module>::`.
//!
//! These stay executables of their own:
//! - `toolchain`: it writes a fake compiler into the toolchain cache and
//!   runs it at once, which fails with "text file busy" when another
//!   thread of the same process forks while the file is still open for
//!   writing; the other tests here start many processes.

mod cli;
mod components;
mod fonts;
mod guide;
mod guide_reference;
mod leaks;
mod new_query;
mod outputs;
mod watch;
