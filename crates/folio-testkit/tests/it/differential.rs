//! The differential test of incremental compilation (SPEC §2.3, §14.2):
//! random sequences of edits to the content, stylesheets, manifests, data
//! files and images of the corpus projects, applied in place to one world,
//! after each of which every build must have the outputs and diagnostics
//! of a world built afresh from the same files ([`folio_testkit::fuzz::Edits::check`]), and the
//! same span maps.
//!
//! It catches results that outlive their inputs: in the memoised queries,
//! and in the shaping, line-break and page caches, which live outside
//! salsa's dependency tracking. The `differential` fuzz target
//! (`scripts/fuzz.sh`) explores further from the same harness, and the
//! fuzz test replays its seed corpus.
//!
//! `FOLIO_DIFFERENTIAL_CASES` sets how many random sequences run (by
//! default 4 per PR and 12 in the full gate, `FOLIO_TEST_FULL=1`) and
//! `FOLIO_DIFFERENTIAL_SEED` the first seed (by default the one after the
//! seeds of the fuzz target's seed corpus), so that a longer run can
//! explore further and a failing sequence can be rerun alone. The
//! sequences run side by side, one per core.

use std::env;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;

use folio_testkit::fuzz;

/// A number from the environment, or a default.
fn var(name: &str, default: u64) -> u64 {
    env::var(name)
        .ok()
        .map(|v| {
            v.parse()
                .unwrap_or_else(|_| panic!("{name} must be a number"))
        })
        .unwrap_or(default)
}

/// Whether the full test runs (`scripts/check.sh --full`).
fn full() -> bool {
    env::var_os("FOLIO_TEST_FULL").is_some_and(|v| !v.is_empty() && v != "0")
}

#[test]
fn random_edits_compile_as_a_fresh_world_does() {
    // The seed corpus of the fuzz target uses the first seeds; start past
    // them, so that this test checks other sequences.
    let first = var("FOLIO_DIFFERENTIAL_SEED", fuzz::DIFFERENTIAL_SEEDS);
    let cases = var("FOLIO_DIFFERENTIAL_CASES", if full() { 12 } else { 4 });
    let next = AtomicU64::new(first);
    // The failing seeds, with their messages.
    let failed = Mutex::new(Vec::new());
    let threads = thread::available_parallelism().map_or(1, |n| n.get());
    thread::scope(|scope| {
        for _ in 0..threads.min(cases as usize) {
            scope.spawn(|| {
                loop {
                    let seed = next.fetch_add(1, Ordering::Relaxed);
                    if seed >= first + cases {
                        break;
                    }
                    let input = fuzz::differential_input(seed);
                    if let Err(panic) = std::panic::catch_unwind(|| fuzz::differential(&input)) {
                        let message = panic
                            .downcast_ref::<String>()
                            .cloned()
                            .or_else(|| panic.downcast_ref::<&str>().map(|s| (*s).to_owned()))
                            .unwrap_or_default();
                        failed.lock().unwrap().push((seed, message));
                    }
                }
            });
        }
    });
    let mut failed = failed.into_inner().unwrap();
    failed.sort();
    if let Some((seed, message)) = failed.first() {
        let seeds: Vec<u64> = failed.iter().map(|(seed, _)| *seed).collect();
        panic!(
            "seeds {seeds:?} fail; seed {seed} (rerun with FOLIO_DIFFERENTIAL_SEED={seed} \
             FOLIO_DIFFERENTIAL_CASES=1): {message}"
        );
    }
}
