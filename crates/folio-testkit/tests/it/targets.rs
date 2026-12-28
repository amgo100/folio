//! The workloads `folio-wall` times for SPEC §14.1 (#165) do what their
//! rows say: each runs, and the reflowing edit moves every page after it.

use std::cell::RefCell;

use folio::Target;
use folio_testkit::refdoc::{self, Spec};
use folio_testkit::targets::{self, Reflow};

#[test]
fn a_reflow_changes_every_page_after_it() {
    let mut reflow = Reflow::new(&Spec::M0_EXIT);
    let pages = |reflow: &Reflow| {
        folio::pages(reflow.world(), Target::Pdf, None)
            .unwrap()
            .unwrap()
    };
    let before = pages(&reflow);
    assert!(!reflow.first_page().is_empty());
    let after = pages(&reflow);
    let changed = after.changed(&before);
    let expected: Vec<usize> = (reflow.page()..after.pages.len()).collect();
    assert_eq!(changed, expected);
    assert!(expected.len() >= 8, "most of the document follows the edit");
}

#[test]
fn the_reference_deck_has_its_steps() {
    // SPEC §14.1: 40 slides with about 150 steps.
    let world = targets::reference_deck().world(folio::BuildMode::Build);
    let slides = folio::Name::new("slides").unwrap();
    let presentation = folio::live::Presentation::new(&world, Some(&slides))
        .unwrap()
        .unwrap();
    let slides = &presentation.slides().slides;
    assert_eq!(slides.len(), targets::DECK_SLIDES);
    let steps: u32 = slides.iter().map(|slide| slide.steps).sum();
    assert!((145..=155).contains(&steps), "{steps} steps");
}

#[test]
fn small_workloads_run() {
    targets::insert_question()();
    targets::rebalance()();
    targets::column_edit()();
}

#[test]
fn a_project_builds_from_disk() {
    let dir = tempfile::tempdir().unwrap();
    targets::write_project(&refdoc::generate(&Spec::pages(2)), dir.path());
    targets::build_from_disk(dir.path());
    let pdf = std::fs::read(dir.path().join("out.pdf")).unwrap();
    assert!(pdf.starts_with(b"%PDF"));
}

#[test]
fn an_editing_session_reports_each_part() {
    let parts = RefCell::new(Vec::new());
    targets::editing_session(&Spec::M0_EXIT, |part| parts.borrow_mut().push(part));
    assert_eq!(*parts.borrow(), targets::SESSION);
}
