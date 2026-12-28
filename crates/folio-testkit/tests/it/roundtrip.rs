//! The round trip of visual edits (SPEC §12.4, §15; #149), the exit check
//! of the editor core: 1,000 random edits made through the editor's
//! transactions on the acceptance exam and the acceptance lesson, in
//! sequences after each of which the edited source compiles, in the world
//! the editor changed, to every build's output of a world built afresh
//! from it, and undo gives back the original bytes
//! ([`folio_testkit::roundtrip::check`]).
//!
//! `FOLIO_ROUNDTRIP_EDITS` sets how many edits run in all (1,000 by
//! default), `FOLIO_ROUNDTRIP_SEQUENCE` how many each sequence makes (100)
//! and `FOLIO_ROUNDTRIP_SEED` the first sequence's seed, so that a failing
//! sequence can be rerun alone: its seed, which also picks its project,
//! and its length are in the failure's message. The sequences run side by side, one per
//! core.

use std::env;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;

use folio_testkit::{corpus, roundtrip};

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

#[test]
fn a_thousand_visual_edits_round_trip() {
    let total = var("FOLIO_ROUNDTRIP_EDITS", 1000);
    let per = var("FOLIO_ROUNDTRIP_SEQUENCE", 100).max(1);
    let first = var("FOLIO_ROUNDTRIP_SEED", 1);
    let projects: Vec<corpus::Project> = corpus::projects()
        .into_iter()
        .filter(|p| roundtrip::PROJECTS.contains(&p.name.as_str()))
        .collect();
    assert_eq!(
        projects.len(),
        roundtrip::PROJECTS.len(),
        "the acceptance projects"
    );
    let sequences = total.div_ceil(per);
    let next = AtomicU64::new(0);
    let made = Mutex::new(Vec::new());
    let threads = thread::available_parallelism().map_or(1, |n| n.get());
    thread::scope(|scope| {
        for _ in 0..threads.min(sequences as usize) {
            scope.spawn(|| {
                loop {
                    let n = next.fetch_add(1, Ordering::Relaxed);
                    if n >= sequences {
                        break;
                    }
                    let edits = per.min(total - n * per) as usize;
                    // The projects take turns by seed, so that a seed
                    // rerun alone edits the same project.
                    let seed = first + n;
                    let project = &projects[(seed % projects.len() as u64) as usize];
                    let outcome = roundtrip::check(project, seed, edits);
                    made.lock().unwrap().push((project.name.clone(), outcome));
                }
            });
        }
    });
    let made = made.into_inner().unwrap();
    let edits: usize = made.iter().map(|(_, o)| o.edits).sum();
    assert_eq!(edits as u64, total, "every edit was made");
    // Every kind of operation is among them.
    let mut kinds = std::collections::BTreeMap::new();
    for (_, outcome) in &made {
        for (kind, n) in &outcome.kinds {
            *kinds.entry(*kind).or_insert(0) += n;
        }
    }
    let builds: usize = made.iter().map(|(_, o)| o.builds).sum();
    let outputs: usize = made.iter().map(|(_, o)| o.outputs).sum();
    eprintln!(
        "round trip: {edits} edits by kind {kinds:?}; {outputs} of {builds} builds gave an output"
    );
    // Edits that leave the documents broken would compare only
    // diagnostics: most builds must still give an output.
    assert!(
        outputs * 2 >= builds,
        "{outputs} of {builds} builds gave an output"
    );
    if total >= 1000 {
        for kind in [
            "insert_text",
            "split_block",
            "join_blocks",
            "delete_range",
            "replace_selection",
            "set_field",
            "remove_field",
            "set_class",
            "set_hint",
            "wrap_in",
            "insert_element",
            "delete_node",
            "move_node",
            "compose",
        ] {
            assert!(
                kinds.contains_key(kind),
                "no {kind} edit was made: {kinds:?}"
            );
        }
    }
}
