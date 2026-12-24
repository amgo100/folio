//! Cancellation inside long queries (SPEC §2.3): an edit made while
//! another handle compiles a long document stops the compilation between
//! paragraphs and pages, not only between queries.

use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use folio::{Cancelled, Event, Target, World};

const MANIFEST: &str = "\
[project]
entry = \"main.fol\"
edition = \"2027\"
compiler = \"0.0.0\"
lang = \"en-GB\"
";

/// A document of about the reference document's length (SPEC §14.1): a
/// hundred A4 pages of headings and paragraphs, generated
/// deterministically.
fn document() -> String {
    const WORDS: &str = "force mass the of acceleration a velocity is energy and momentum to \
        displacement in conserved field charge potential which gives resultant friction surface \
        particle system";
    let words: Vec<&str> = WORDS.split_whitespace().collect();
    let mut out = String::new();
    let mut state: u32 = 0x2545_f491;
    let mut next = || {
        // A xorshift, so that the document is the same on every run.
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state as usize
    };
    for section in 0..100 {
        writeln!(out, "= Section {section}\n").unwrap();
        for _ in 0..5 {
            let count = 90 + next() % 40;
            for w in 0..count {
                if w > 0 {
                    out.push(' ');
                }
                out.push_str(words[next() % words.len()]);
            }
            out.push_str(".\n\n");
        }
    }
    out
}

/// How many times an edit is tried in each stage. One attempt that stops
/// in time shows that the stage checks for cancellation often enough; a
/// stage that does not check would miss the bound in every one. The others
/// stand for a loaded machine, whose scheduler may not run the cancelled
/// thread for a while.
const ATTEMPTS: usize = 5;

/// How many times an edit may come after its stage is over, each time
/// sooner, before the stage fails: a short stage may end before the
/// editing thread runs on a loaded machine.
const MISSES: usize = 20;

/// What became of an edit made during a stage.
#[derive(Debug)]
enum Outcome {
    /// The stage was over before the edit came.
    Missed,
    /// The edit came while the stage ran, and waited this long for it to
    /// stop; `false` if it ran to its end instead of being cancelled.
    Waited(Duration, bool),
}

/// A long query, timed as the work it does itself: the world is first
/// brought through the stages it calls (`warm`), so that its edit lands in
/// its own work, whatever those stages take, and an attempt measures from
/// the moment `query` starts.
struct Stage {
    /// The name the stage is reported by.
    name: &'static str,
    /// The document it runs on.
    source: fn() -> String,
    /// The query whose start the edit's delay counts from.
    query: &'static str,
    /// Runs the stages before it in the world.
    warm: fn(&World),
    /// Runs it, in the world `warm` has brought up to it, and nothing
    /// after it: an edit that comes once it is done finds the run over,
    /// rather than cancelling a later stage in its stead.
    run: fn(&World) -> Result<(), Cancelled>,
    /// What part of the time `run` takes has passed when the edit comes: a
    /// half, or a smaller part where `run` ends with work that is not the
    /// stage's, so that the edit lands in the stage.
    part: u32,
    /// Whether an optimised build stops it within a few milliseconds.
    millis: bool,
}

fn compile(world: &World) -> Result<(), Cancelled> {
    folio::compile(world, Target::Pdf, None).map(drop)
}

/// A script whose evaluation is long: a loop of many steps.
fn script_loop() -> String {
    "#let x = 0\n#while x < 400000 { x += 1 }\n".into()
}

/// A script whose evaluation makes a long string, a copy at a time, each
/// counting a step but taking time as long as what it copies.
fn script_string() -> String {
    "#let t = \"ab\" * 16384\n#let s = \"\"\n#for i in range(32) { s = s + t }\n#s.len()\n".into()
}

/// A script whose evaluation writes the representation of an array that
/// holds one array many times, longer than the memory it takes.
fn script_repr() -> String {
    "#let a = (1, 2)\n#for i in range(20) { a = (a, a) }\n#repr(a).len()\n".into()
}

/// A script whose evaluation joins a long array, a loop of the library
/// that counts no steps.
fn script_join() -> String {
    "#range(250000).map(str).join(\",\").len()\n".into()
}

fn nothing(_: &World) {}

fn run_evaluate(world: &World) -> Result<(), Cancelled> {
    stopped(folio::evaluate(world, None))
}

/// A stage function's result, as cancelled or not.
fn stopped<T>(result: Result<T, folio::Failed>) -> Result<(), Cancelled> {
    match result {
        Ok(_) => Ok(()),
        Err(folio::Failed::Cancelled) => Err(Cancelled),
        Err(e) => panic!("{e}"),
    }
}

fn run_text(world: &World) -> Result<(), Cancelled> {
    stopped(folio::text(world, Target::Pdf, None))
}

/// A DOCX build's checks: its paragraphs collected, and not shaped, so
/// that the stage's time is the walk's.
fn run_collect(world: &World) -> Result<(), Cancelled> {
    folio::check(world, Target::Docx, None).map(drop)
}

fn run_lines(world: &World) -> Result<(), Cancelled> {
    stopped(folio::lines(world, Target::Pdf, None))
}

fn run_pages(world: &World) -> Result<(), Cancelled> {
    stopped(folio::pages(world, Target::Pdf, None))
}

fn run_check(world: &World) -> Result<(), Cancelled> {
    folio::check(world, Target::Pdf, None).map(drop)
}

/// The first pages, all of them asked for, as the preview lays them out.
fn first_pages(world: &World) -> Result<(), Cancelled> {
    stopped(folio::pages_through(world, Target::Pdf, None, usize::MAX))
}

/// The paragraphs of the DOCX build, collected.
fn docx_text(world: &World) {
    drop(folio::text(world, Target::Docx, None).unwrap().unwrap());
}

fn styles(world: &World) {
    drop(folio::styles(world, Target::Pdf, None).unwrap().unwrap());
}

fn text(world: &World) {
    drop(folio::text(world, Target::Pdf, None).unwrap().unwrap());
}

fn lines(world: &World) {
    drop(folio::lines(world, Target::Pdf, None).unwrap().unwrap());
}

fn pages(world: &World) {
    drop(folio::pages(world, Target::Pdf, None).unwrap().unwrap());
}

// The PDF writer's check walks every page, before `emit` runs.
fn check(world: &World) {
    drop(folio::check(world, Target::Pdf, None).unwrap());
}

/// The long queries of a compilation, and the preview's first pages.
/// Queries start before those they call, so each is warmed through the
/// ones it calls: `pages` starts before `lines`, and `lines` before `text`.
const STAGES: [Stage; 12] = [
    // Evaluation, in loops of the script and of the library (SPEC §4.4).
    Stage {
        source: script_loop,
        name: "a loop",
        query: "evaluate",
        warm: nothing,
        run: run_evaluate,
        part: 2,
        millis: true,
    },
    Stage {
        source: script_string,
        name: "a long string",
        query: "evaluate",
        warm: nothing,
        run: run_evaluate,
        part: 2,
        millis: false,
    },
    Stage {
        source: script_repr,
        name: "a long representation",
        query: "evaluate",
        warm: nothing,
        run: run_evaluate,
        part: 2,
        millis: true,
    },
    Stage {
        source: script_join,
        name: "a long join",
        query: "evaluate",
        warm: nothing,
        run: run_evaluate,
        part: 2,
        millis: true,
    },
    // Evaluation and styling run inside `text`, before its own work.
    Stage {
        source: document,
        name: "text",
        query: "text",
        warm: styles,
        run: run_text,
        part: 2,
        millis: true,
    },
    // Collecting the paragraphs, the walk that `text` starts with, timed
    // in a DOCX build, which collects them without shaping: an edit stops
    // it between paragraphs (#261).
    Stage {
        source: document,
        name: "collect_text",
        query: "collect_text",
        warm: styles,
        run: run_collect,
        part: 2,
        millis: true,
    },
    // Making the Word document of the collected paragraphs, and the
    // characters of its fonts: an edit stops it between them. The check
    // then writes the file in one piece, which no edit stops and which
    // takes a test build about half of its time; the edit comes well
    // before that.
    Stage {
        source: document,
        name: "docx_made",
        query: "docx_made",
        warm: docx_text,
        run: run_collect,
        part: 5,
        millis: true,
    },
    Stage {
        source: document,
        name: "lines",
        query: "lines",
        warm: text,
        run: run_lines,
        part: 2,
        millis: true,
    },
    Stage {
        source: document,
        name: "pages",
        query: "pages",
        warm: lines,
        run: run_pages,
        part: 2,
        millis: true,
    },
    Stage {
        source: document,
        name: "pdf_check",
        query: "pdf_check",
        warm: pages,
        run: run_check,
        part: 2,
        millis: true,
    },
    Stage {
        source: document,
        name: "emit",
        query: "emit",
        warm: check,
        run: compile,
        part: 2,
        millis: true,
    },
    // The preview lays out the first pages as `pages` does, and an edit
    // stops it between pages alike. `lines` is the first query it runs and
    // the only one it calls by name, so it is warmed through `text` and
    // its delay counts from the start of `lines`.
    Stage {
        source: document,
        name: "the first pages",
        query: "lines",
        warm: text,
        run: first_pages,
        part: 2,
        millis: false,
    },
];

/// How long a stage's own work takes in a fresh world brought through the
/// stages before it.
fn took(stage: &Stage) -> Duration {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("main.fol", &(stage.source)()).unwrap();
    (stage.warm)(&world);
    let start = Instant::now();
    (stage.run)(&world).unwrap();
    let took = start.elapsed();
    // A document that fails would end its stage early, every edit then
    // coming too late.
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    assert!(
        !compiled.has_errors(),
        "{}: {:?}",
        stage.name,
        compiled.diagnostics
    );
    took
}

/// Starts `stage` on a fresh world of `source` brought through the stages
/// before it, on another thread; once its query has run for `delay`,
/// edits the world and returns what became of the edit.
fn wait(stage: &Stage, delay: Duration) -> Outcome {
    let (started_tx, started_rx) = mpsc::channel();
    let started_tx = Mutex::new(started_tx);
    // Armed once the world has been brought up to the stage.
    let armed = Arc::new(AtomicBool::new(false));
    let hook_armed = armed.clone();
    let name = stage.query;
    let mut world = World::builder()
        .on_event(move |event| {
            if let Event::Execute { query: q } = event
                && *q == name
                && hook_armed.swap(false, Ordering::SeqCst)
            {
                started_tx.lock().unwrap().send(Instant::now()).unwrap();
            }
        })
        .build(MANIFEST, None)
        .unwrap();
    world.set_source("main.fol", &(stage.source)()).unwrap();
    (stage.warm)(&world);
    armed.store(true, Ordering::SeqCst);

    let handle = world.clone();
    let run = stage.run;
    let worker = thread::spawn(move || run(&handle));
    let started = loop {
        match started_rx.recv_timeout(Duration::from_millis(100)) {
            Ok(started) => break started,
            Err(mpsc::RecvTimeoutError::Timeout) if !worker.is_finished() => {}
            Err(_) => match started_rx.try_recv() {
                // Sent between the timeout and the check of the worker.
                Ok(started) => break started,
                // Its panic, or a run that never started `query`.
                Err(_) => match worker.join() {
                    Err(panic) => std::panic::resume_unwind(panic),
                    Ok(_) => panic!("`{}` ran without starting `{name}`", stage.name),
                },
            },
        }
    };
    thread::sleep(delay.saturating_sub(started.elapsed()));
    if worker.is_finished() {
        worker.join().unwrap().unwrap();
        return Outcome::Missed;
    }

    let edit = Instant::now();
    // Blocks until the worker has unwound and dropped its handle.
    world.set_source("main.fol", "= Energy\n").unwrap();
    let waited = edit.elapsed();
    Outcome::Waited(waited, worker.join().unwrap().is_err())
}

/// An edit made in the middle of each long query of a compilation of a
/// hundred-page document stops it within a few paragraphs or a page: within a
/// few milliseconds in an optimised build, and within a small part of the
/// query's time in any build. So does one made while the preview lays out
/// the first pages. Each stage has [`ATTEMPTS`] tries to show it, so that
/// a loaded machine does not fail it, and an edit that comes once the
/// stage is over is made again sooner ([`MISSES`]).
#[test]
fn an_edit_stops_a_long_query_within_milliseconds() {
    for stage in &STAGES {
        let took = took(stage);
        // A floor, so that a short query is not held to a bound shorter
        // than a scheduler's time slice.
        let mut bound = (took / 4).max(Duration::from_millis(50));
        if !cfg!(debug_assertions) && stage.millis {
            bound = Duration::from_millis(10);
        }
        let mut waits = Vec::new();
        let mut delay = took / stage.part;
        let mut misses = 0;
        while waits.len() < ATTEMPTS {
            let outcome = wait(stage, delay);
            eprintln!(
                "{}: took {took:?}, an edit after {delay:?}: {outcome:?}",
                stage.name
            );
            // The stage ran faster than when it was timed, and was over
            // before the edit or as it came: the next edit comes sooner.
            // Each run stops after its stage, so an edit never lands in a
            // later one. A stage that runs on regardless of an edit that
            // comes in time makes it wait past the bound.
            let missed = match outcome {
                Outcome::Missed => true,
                Outcome::Waited(waited, cancelled) => !cancelled && waited < bound,
            };
            if missed {
                misses += 1;
                assert!(
                    misses <= MISSES,
                    "`{}` was never cancelled: it was over before each edit, or ran to its \
                     end after it, the last edit {delay:?} after its start",
                    stage.name
                );
                delay /= 2;
                continue;
            }
            match outcome {
                Outcome::Waited(waited, true) if waited < bound => break,
                Outcome::Waited(waited, cancelled) => waits.push((waited, cancelled)),
                Outcome::Missed => unreachable!(),
            }
        }
        assert!(
            waits.len() < ATTEMPTS,
            "an edit in the middle of `{}`, which takes {took:?}, waited \
             {waits:?} (`false`: not cancelled), never less than {bound:?}",
            stage.name
        );
    }
}
