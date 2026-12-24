//! Builds and decks made off the host's thread (`folio_node::jobs`), and
//! the export report of the builds.

use std::thread;

use folio_node::jobs::is_cancelled;

use crate::{lesson_dir, open_in_memory};

#[test]
fn a_job_compiles_as_the_host_does_on_another_thread() {
    let mut host = open_in_memory(&lesson_dir());
    let job = host
        .compile_job(Some("handout"), "pdf", None)
        .expect("a job");
    let built = thread::spawn(move || job.run())
        .join()
        .expect("no panic")
        .expect("compiles");
    let direct = host
        .compile(Some("handout"), "pdf", None)
        .expect("compiles");
    assert_eq!(built.output, direct.output);
    assert_eq!(built.diagnostics, direct.diagnostics);
    assert!(host.compile_job(Some("handout"), "epub", None).is_err());

    let all = host.compile_all_job();
    let all = thread::spawn(move || all.run())
        .join()
        .expect("no panic")
        .expect("compiles");
    assert_eq!(all.len(), host.builds().len());
    assert!(all.iter().all(|b| !b.has_errors && b.output.is_some()));
}

#[test]
fn office_builds_carry_their_export_report() {
    let host = open_in_memory(&lesson_dir());
    let all = host.compile_all().expect("compiles");
    let mut office = 0;
    for built in &all {
        match built.build.target {
            "docx" | "pptx" => {
                office += 1;
                let report = built.report.as_deref().expect("a report");
                let json: serde_json::Value = serde_json::from_str(report).expect("JSON");
                assert!(json["items"].is_array(), "{json}");
                if built.build.target == "pptx" {
                    // The lesson's deck has steps: its coverage is reported.
                    assert!(json["coverage"]["slides"].as_u64() > Some(0), "{json}");
                }
            }
            _ => assert!(built.report.is_none(), "{:?}", built.build),
        }
    }
    assert!(office > 0, "the lesson has Office builds");
}

#[test]
fn a_cancelled_job_fails_as_cancelled() {
    let mut host = open_in_memory(&lesson_dir());
    // Before it starts.
    let job = host
        .compile_job(Some("slides"), "pptx", None)
        .expect("a job");
    job.cancel().cancel();
    let error = job.run().expect_err("cancelled");
    assert!(is_cancelled(&error), "{error}");
    // While it runs: whether the request came before its first query or
    // in the middle, it answers as cancelled.
    let job = host.compile_all_job();
    let cancel = job.cancel();
    let running = thread::spawn(move || job.run());
    cancel.cancel();
    let error = running.join().expect("no panic").expect_err("cancelled");
    assert!(is_cancelled(&error), "{error}");
    // The project compiles after.
    assert!(
        !host
            .compile(Some("slides"), "pdf", None)
            .expect("compiles")
            .has_errors
    );
}

#[test]
fn an_edit_cancels_jobs_and_does_not_wait_for_them() {
    let mut host = open_in_memory(&lesson_dir());
    let main = host
        .world()
        .source("main.fol")
        .expect("the entry file")
        .text()
        .to_owned();
    // A job that waits to start holds a handle the edit takes back: the
    // edit does not wait for it, and it fails when it starts.
    let waiting = host
        .compile_job(Some("slides"), "pdf", None)
        .expect("a job");
    let deck = host.deck_job(Some("slides")).expect("a job");
    host.set_source("main.fol", &format!("{main}\n// One.\n"))
        .expect("a source");
    assert!(is_cancelled(&waiting.run().expect_err("cancelled")));
    assert!(is_cancelled(&deck.run().expect_err("cancelled")));
    // A running job is cancelled by the edit, or has finished: either
    // way the edit goes through.
    let running = host.compile_all_job();
    let running = thread::spawn(move || running.run());
    host.set_source("main.fol", &format!("{main}\n// Two.\n"))
        .expect("a source");
    match running.join().expect("no panic") {
        Ok(all) => assert!(!all.is_empty()),
        Err(error) => assert!(is_cancelled(&error), "{error}"),
    }
}

#[test]
fn a_deck_job_makes_a_deck_that_edits_release() {
    let mut host = open_in_memory(&lesson_dir());
    let job = host.deck_job(Some("slides")).expect("a job");
    let mut deck = thread::spawn(move || job.run())
        .join()
        .expect("no panic")
        .expect("lays out")
        .expect("a deck");
    assert!(!deck.is_stale());
    assert!(deck.step(0, 1).is_ok());
    assert!(deck.thumbnail(0, 1, 0, 64).is_ok());
    let main = host
        .world()
        .source("main.fol")
        .expect("the entry file")
        .text()
        .to_owned();
    // Would wait for ever if the deck kept its handle.
    host.set_source("main.fol", &format!("{main}\n// An edit.\n"))
        .expect("a source");
    assert!(deck.is_stale());
    assert!(deck.outline().is_err());
}

#[test]
fn the_deck_manifest_lines_up_with_the_deck() {
    let mut host = open_in_memory(&lesson_dir());
    let manifest = host
        .deck_manifest("pdf", Some("slides"))
        .expect("a manifest")
        .expect("a deck");
    let json: serde_json::Value = serde_json::from_str(&manifest).expect("JSON");
    let deck = host
        .deck(Some("slides"))
        .expect("lays out")
        .expect("a deck");
    let slides = json["slides"].as_array().expect("slides");
    assert_eq!(slides.len(), deck.slide_count());
    let pages = json["pages"].as_array().expect("pages");
    assert!(pages.len() >= slides.len());
    assert_eq!(pages[0]["kind"], "step");
    assert!(slides.iter().all(|s| s["node"].is_string()), "{json}");
    assert!(host.deck_manifest("epub", None).is_err());
}

#[test]
fn an_abort_after_a_deck_is_made_changes_nothing() {
    let mut host = open_in_memory(&lesson_dir());
    let job = host.deck_job(Some("slides")).expect("a job");
    let cancel = job.cancel();
    let mut deck = job.run().expect("lays out").expect("a deck");
    cancel.cancel();
    // Laying out a slide the deck does not hold yet runs queries on its
    // handle, which the late request must not stop.
    let last = deck.slide_count() - 1;
    assert!(!deck.is_laid_out(last));
    assert!(deck.step(last, 1).is_ok());
    assert!(deck.thumbnail(0, 1, 0, 64).is_ok());
}

#[test]
fn an_edit_while_a_deck_is_made_cancels_it() {
    let mut host = open_in_memory(&lesson_dir());
    let main = host
        .world()
        .source("main.fol")
        .expect("the entry file")
        .text()
        .to_owned();
    let job = host.deck_job(Some("slides")).expect("a job");
    let making = thread::spawn(move || job.run());
    host.set_source("main.fol", &format!("{main}\n// An edit.\n"))
        .expect("a source");
    // Whether the edit came before the job started, while it ran or after
    // it was made, the deck is not one of the project as it is now.
    match making.join().expect("no panic") {
        Ok(Some(deck)) => assert!(deck.is_stale()),
        Ok(None) => panic!("the lesson has slides"),
        Err(error) => assert!(is_cancelled(&error), "{error}"),
    }
}
