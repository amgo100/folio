//! The live target (SPEC §11.4, #1300): the acceptance lesson's step
//! layouts as display lists are its PDF step pages, and a presentation
//! lays out the current and the next slide.

use folio::live::{self, Position, Presentation};
use folio::{BuildMode, Name, Target};
use folio_component::FragmentItem;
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

/// A live page without the tracks of its sliders, which PDF has not and the
/// live target draws last, each a rail in two parts and a thumb (D-2027-1).
pub fn without_tracks(page: &folio::Page) -> DisplayList {
    let mut fragment = page.fragment.clone();
    let is_track = |item: &FragmentItem| match item {
        FragmentItem::Group(group) => {
            let mut items = group.items.iter();
            group.items.len() == 3 && items.all(|(_, i)| matches!(i, FragmentItem::Shape { .. }))
        }
        _ => false,
    };
    while fragment
        .items
        .last()
        .is_some_and(|(_, item)| is_track(item))
    {
        fragment.items.pop();
    }
    DisplayList::from_fragment(&fragment)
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
            for shown in &layout.pages {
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
                    without_tracks(shown) == pdf,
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
fn positions_move_through_steps_pages_and_slides() {
    let (world, slides) = lesson();
    let mut presentation = Presentation::new(&world, Some(&slides))
        .unwrap()
        .expect("the lesson has slides");
    presentation.prepare_all(&world).unwrap();
    // Forward through every place reaches the end, and back returns.
    let mut at = presentation.at_slide(0);
    assert_eq!(at, Position::START);
    let mut path = vec![at];
    loop {
        let next = presentation.forward(at);
        if next == at {
            break;
        }
        at = next;
        path.push(at);
    }
    assert_eq!(at, presentation.last());
    for expected in path.iter().rev().skip(1) {
        at = presentation.back(at);
        assert_eq!(at, *expected);
    }
    assert_eq!(presentation.back(at), Position::START);
    // Every step is on the way once, and slide 16, which is longer than its
    // page, at each of its two pages (#2044).
    let outline = presentation.slides();
    let steps: u32 = outline.slides.iter().map(|slide| slide.steps.max(1)).sum();
    assert_eq!(path.len(), steps as usize + 1);
    let long: Vec<_> = path.iter().filter(|at| at.slide == 15).collect();
    assert_eq!(
        long,
        [
            &Position::new(15, 1),
            &Position {
                slide: 15,
                step: 1,
                part: 1
            }
        ]
    );
    // A jump lands on a slide's first place, and a step or page past the
    // last on the last.
    assert_eq!(presentation.at_slide(15), Position::new(15, 1));
    let past = Position {
        slide: 999,
        step: 999,
        part: 999,
    };
    assert_eq!(
        presentation.settled(past.clamped(outline)),
        presentation.last()
    );
}

/// A corpus project's world.
fn project(name: &str) -> folio::World {
    corpus::projects()
        .into_iter()
        .find(|project| project.name == name)
        .unwrap_or_else(|| panic!("the corpus project `{name}`"))
        .world(BuildMode::Ci)
}

#[test]
fn the_outline_has_each_slides_speaker_notes() {
    // `tests/corpus/speaker`: a `#speaker` on each slide, its blocks a
    // paragraph each (D-1014-4).
    let world = project("speaker");
    let slides = Name::new("slides").unwrap();
    let outline = live::outline(&world, Some(&slides))
        .unwrap()
        .expect("the deck has slides");
    assert_eq!(outline.slides.len(), 3);
    let first = &outline.slides[0];
    assert_eq!(first.title.as_deref(), Some("Moving in a circle"));
    assert_eq!(first.notes.len(), 2, "{:?}", first.notes);
    assert!(first.notes[0].starts_with("Swing the bung on its string first"));
    assert!(first.notes[1].starts_with("Expect some to say outwards"));
    assert_eq!(
        outline.slides[1].notes,
        ["Remind them that centripetal force is not a new kind of force."]
    );
    assert!(outline.slides[2].notes[0].starts_with("Answers: 4.5 metres"));
    assert!(outline.sections.is_empty());
    // A presentation gives the same outline.
    let presentation = Presentation::new(&world, Some(&slides)).unwrap().unwrap();
    assert_eq!(presentation.outline(&world).unwrap(), outline);
}

#[test]
fn the_outline_has_the_deck_sections() {
    // The lesson's headings outside its slides are its deck sections
    // (D-1014-3), and its `#speaker` elements its slides' speaker notes,
    // a paragraph for each of their blocks (D-1014-4).
    let (world, slides) = lesson();
    let outline = live::outline(&world, Some(&slides)).unwrap().unwrap();
    assert_eq!(outline.slides.len(), 20);
    let titles: Vec<&str> = outline.sections.iter().map(|s| s.title.as_str()).collect();
    assert_eq!(
        titles,
        ["Getting started", "The theory", "In the lab", "Review"]
    );
    let firsts: Vec<usize> = outline.sections.iter().map(|s| s.first).collect();
    assert!(firsts.windows(2).all(|w| w[0] < w[1]), "{firsts:?}");
    // The starter (slide 2) has two paragraphs of notes; four slides have
    // notes in all.
    assert_eq!(
        outline.slides[1].notes,
        [
            "Take answers from three pairs before you reveal the question.",
            "Most will say the speed is constant."
        ]
    );
    let noted = outline
        .slides
        .iter()
        .filter(|s| !s.notes.is_empty())
        .count();
    assert_eq!(noted, 4);
    assert!(outline.slides.iter().any(|slide| slide.title.is_some()));
}
#[test]
fn a_slide_longer_than_its_page_is_shown_page_by_page() {
    // `tests/corpus/longslides` (#2044, D-2044-1).
    let world = project("longslides");
    let slides = Name::new("slides").unwrap();
    let laid = |i| {
        live::slide(&world, Some(&slides), i)
            .unwrap()
            .expect("the slide lays out")
    };
    assert_eq!(laid(0).places, [(1, 0)]);
    // The alert on the first page comes before the second page.
    assert_eq!(laid(1).places, [(1, 0), (2, 0), (2, 1)]);
    // The second page is shown before the step that adds text to it.
    assert_eq!(laid(2).places, [(1, 0), (1, 1), (2, 1)]);
    // The animation's page is shown on the step that starts it.
    assert_eq!(laid(3).places, [(1, 0), (1, 1)]);
}
