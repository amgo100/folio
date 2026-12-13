//! The live target (SPEC §11.4, #1300): the acceptance lesson's step
//! layouts as display lists are its PDF step pages, and a presentation
//! lays out the current and the next slide.

use folio::live::{self, Position, Presentation};
use folio::{BuildMode, Name, Target};
use folio_render::DisplayList;
use folio_testkit::corpus;

/// The acceptance lesson (SPEC §15) and its `slides` variant.
fn lesson() -> (folio::World, Name) {
    let project = corpus::projects()
        .into_iter()
        .find(|project| project.name == "lesson")
        .expect("the acceptance lesson");
    (project.world(BuildMode::Ci), Name::new("slides").unwrap())
}

#[test]
fn lesson_steps_are_its_pdf_step_pages() {
    let (world, slides) = lesson();
    let deck = folio::deck_pages(&world, Target::Pdf, Some(&slides))
        .unwrap()
        .expect("the lesson lays out");
    let outline = folio::slides(&world, Target::Live, Some(&slides))
        .unwrap()
        .expect("the lesson has slides");
    let mut page = 0;
    let mut stepped = 0;
    for (s, of) in outline.slides.iter().enumerate() {
        let laid = live::slide(&world, Some(&slides), s)
            .unwrap()
            .unwrap_or_else(|| panic!("slide {} lays out", s + 1));
        assert_eq!(laid.step_count(), of.steps.max(1));
        if of.steps > 1 {
            stepped += 1;
        }
        for step in 1..=laid.step_count() {
            let layout = laid.at(step);
            for list in &layout.lists {
                // PDF's sample pages of live regions come after a slide's
                // last step; the live target has none.
                while deck.labels[page].sample.is_some() {
                    page += 1;
                }
                let label = deck.labels[page];
                assert_eq!(label.slide as usize, s + 1, "page {} of the PDF", page + 1);
                if of.steps > 1 {
                    assert_eq!(label.step, Some(step), "page {} of the PDF", page + 1);
                }
                let pdf = DisplayList::from_fragment(&deck.pages[page].fragment);
                assert!(
                    **list == pdf,
                    "slide {} step {step} differs from page {} of the PDF",
                    s + 1,
                    page + 1
                );
                page += 1;
            }
        }
        // Steps share a layout exactly when they look alike.
        for a in 1..=laid.step_count() {
            for b in 1..=laid.step_count() {
                assert_eq!(
                    laid.at(a).lists == laid.at(b).lists,
                    laid.steps[a as usize - 1] == laid.steps[b as usize - 1],
                    "steps {a} and {b} of slide {}",
                    s + 1
                );
            }
        }
        assert!(laid.layouts.len() <= laid.steps.len());
    }
    while page < deck.pages.len() && deck.labels[page].sample.is_some() {
        page += 1;
    }
    assert_eq!(page, deck.pages.len(), "every PDF page is a step");
    assert!(stepped > 0, "the lesson has slides with steps");
}

#[test]
fn a_presentation_prepares_the_current_next_and_previous_slide() {
    let (world, slides) = lesson();
    let mut presentation = Presentation::new(&world, Some(&slides))
        .unwrap()
        .expect("the lesson has slides");
    let count = presentation.slides().slides.len();
    assert!(count > 3);
    presentation.prepare(&world, 1).unwrap();
    assert!(presentation.slide(0).is_some());
    assert!(presentation.slide(1).is_some());
    assert!(presentation.slide(2).is_some());
    assert!(presentation.slide(3).is_none());
    // Moving on keeps the slide before and lets go of the rest.
    presentation.prepare(&world, 3).unwrap();
    assert!(presentation.slide(1).is_none());
    assert!(presentation.slide(2).is_some());
    assert!(presentation.slide(3).is_some());
    assert!(presentation.slide(4).is_some());
    assert!(presentation.layout(Position::at_slide(3)).is_some());
    // The last slide has no next one.
    presentation.prepare(&world, count - 1).unwrap();
    assert!(presentation.slide(count - 1).is_some());
}

#[test]
fn positions_move_through_steps_and_slides() {
    let (world, slides) = lesson();
    let outline = folio::slides(&world, Target::Live, Some(&slides))
        .unwrap()
        .expect("the lesson has slides");
    // Forward through every step reaches the end, and back returns.
    let mut at = Position::START;
    let mut path = vec![at];
    loop {
        let next = at.forward(&outline);
        if next == at {
            break;
        }
        at = next;
        path.push(at);
    }
    let total: u32 = outline.slides.iter().map(|slide| slide.steps.max(1)).sum();
    assert_eq!(path.len(), total as usize);
    assert_eq!(at, Position::START.last(&outline));
    for expected in path.iter().rev().skip(1) {
        at = at.back(&outline);
        assert_eq!(at, *expected);
    }
    assert_eq!(at.back(&outline), Position::START);
    // Slide jumps land on first steps.
    let stepped = outline
        .slides
        .iter()
        .position(|slide| slide.steps > 1)
        .expect("a slide with steps");
    let mid = Position {
        slide: stepped,
        step: 2,
    };
    assert_eq!(mid.previous_slide(), Position::at_slide(stepped));
    assert_eq!(
        Position::at_slide(stepped).previous_slide(),
        Position::at_slide(stepped.saturating_sub(1))
    );
    assert_eq!(mid.next_slide(&outline), Position::at_slide(stepped + 1));
    assert_eq!(
        Position {
            slide: 999,
            step: 999
        }
        .clamped(&outline),
        Position::START.last(&outline)
    );
}
