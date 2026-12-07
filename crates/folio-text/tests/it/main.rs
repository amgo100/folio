//! The integration tests of `folio-text`, one module per former test file,
//! in one executable that links once and runs them side by side
//! (#1029). Run one module with
//! `cargo test -p folio-text --test it <module>::`.
//!
//! These stay executables of their own:
//! - `shaping_thread`: it runs its own executable again with `RAYON_NUM_THREADS` set, since the shaping pool is built once per process.

mod concurrent_shaping;
mod golden;
