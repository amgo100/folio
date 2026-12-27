//! A deck's manifest for embedders (SPEC §11.1, #1382): the acceptance
//! lesson's manifest is its PDF step pages, page for page, and lines up
//! with the steps of its live build.

use folio::deck_manifest::{DeckManifest, PageKind};
use folio::live::{self, Position};
use folio::{BuildMode, Name, Target, World};
use folio_render::DisplayList;
use folio_testkit::corpus;

use crate::live_target::without_tracks;

/// The acceptance lesson (SPEC §15) and its `slides` variant.
fn lesson() -> (World, Name) {
    let project = corpus::projects()
        .into_iter()
        .find(|project| project.name == "lesson")
        .expect("the acceptance lesson");
    (project.world(BuildMode::Ci), Name::new("slides").unwrap())
}

fn manifest(world: &World, target: Target, variant: Option<&Name>) -> DeckManifest {
    folio::deck_manifest(world, target, variant)
        .unwrap()
        .expect("the deck has slides")
}

/// Letters counted as page labels count them: a … z, aa, ab.
fn letters(mut n: u32) -> String {
    let mut out = Vec::new();
    while n > 0 {
        n -= 1;
        out.push(b'a' + (n % 26) as u8);
        n /= 26;
    }
    out.reverse();
    String::from_utf8(out).unwrap()
}

#[test]
fn the_lesson_manifest_is_its_pdf_step_pages() {
    let (world, slides) = lesson();
    let deck = folio::deck_pages(&world, Target::Pdf, Some(&slides))
        .unwrap()
        .expect("the lesson lays out");
    let manifest = manifest(&world, Target::Pdf, Some(&slides));
    assert_eq!(manifest.pages.len(), deck.pages.len());
    assert!(!deck.labels.is_empty(), "the lesson has step pages");
    for (page, label) in manifest.pages.iter().zip(&deck.labels) {
        assert_eq!(page.slide + 1, label.slide as usize, "{page:?}");
        let expected = match (label.step, label.sample, label.frame) {
            (_, Some(sample), _) => format!("{}-s{sample}", label.slide),
            (Some(step), None, Some(frame)) => {
                format!("{}{}-f{frame}", label.slide, letters(step))
            }
            (None, None, Some(frame)) => format!("{}-f{frame}", label.slide),
            (Some(step), None, None) => format!("{}{}", label.slide, letters(step)),
            (None, None, None) => label.slide.to_string(),
        };
        assert_eq!(page.label, expected, "{page:?}");
        if let Some(step) = label.step {
            assert_eq!(page.step, step, "{page:?}");
        }
    }
    // Pages in order, every slide's pages together, from its first.
    for (i, page) in manifest.pages.iter().enumerate() {
        assert_eq!(page.index, i);
        if i > 0 {
            assert!(manifest.pages[i - 1].slide <= page.slide);
        }
    }
    let outline = folio::slides(&world, Target::Pdf, Some(&slides))
        .unwrap()
        .unwrap();
    assert_eq!(manifest.slides.len(), outline.slides.len());
    for slide in &manifest.slides {
        let first = slide.first_page.expect("every slide of the lesson shows");
        assert_eq!(manifest.pages[first].slide, slide.index);
        assert_eq!(slide.steps, outline.slides[slide.index].steps.max(1));
        assert!(slide.node.is_some(), "slide {} has a node", slide.index + 1);
    }
    let mut nodes: Vec<_> = manifest.slides.iter().map(|s| s.node).collect();
    nodes.sort();
    nodes.dedup();
    assert_eq!(nodes.len(), manifest.slides.len(), "slides are told apart");

    // Sections, titles and notes as plain text.
    let titles: Vec<&str> = manifest.sections.iter().map(|s| s.title.as_str()).collect();
    for title in ["Getting started", "In the lab", "Review"] {
        assert!(titles.contains(&title), "{titles:?}");
    }
    assert_eq!(
        manifest.slides[0].title.as_deref(),
        Some("Projectile motion")
    );
    assert_eq!(manifest.slides[0].section, None);
    assert!(
        manifest.slides.iter().skip(1).all(|s| s.section.is_some()),
        "{:?}",
        manifest.slides
    );
    let lab = manifest
        .sections
        .iter()
        .find(|s| s.title == "In the lab")
        .unwrap();
    assert!(
        lab.handout_notes
            .iter()
            .any(|note| note.starts_with("The model leaves out the air.")),
        "{lab:?}"
    );
    assert!(
        manifest
            .handout_notes
            .iter()
            .any(|note| note.starts_with("These notes go with the slides")),
        "{:?}",
        manifest.handout_notes
    );
    let spoken: Vec<&String> = manifest
        .slides
        .iter()
        .flat_map(|s| &s.speaker_notes)
        .collect();
    assert!(
        spoken
            .iter()
            .any(|note| note.starts_with("Ask them to predict the angle")),
        "{spoken:?}"
    );
}

#[test]
fn the_lesson_manifest_lines_up_with_its_live_steps() {
    let (world, slides) = lesson();
    let pdf = manifest(&world, Target::Pdf, Some(&slides));
    let live_manifest = manifest(&world, Target::Live, Some(&slides));
    assert_eq!(
        pdf.pages, live_manifest.pages,
        "PDF and live builds line up"
    );
    let deck = folio::deck_pages(&world, Target::Pdf, Some(&slides))
        .unwrap()
        .unwrap();
    let outline = folio::slides(&world, Target::Live, Some(&slides))
        .unwrap()
        .unwrap();
    // Every step of every slide shows the PDF's step pages of it, in order.
    let mut shown = 0;
    let steps = outline.slides.iter().enumerate();
    for at in steps.flat_map(|(i, s)| (1..=s.steps.max(1)).map(move |k| Position::new(i, k))) {
        let laid = live::slide(&world, Some(&slides), at.slide)
            .unwrap()
            .unwrap();
        let layout = laid.at(at.step);
        let pages: Vec<_> = pdf
            .pages_at(at)
            .filter(|page| page.kind == PageKind::Step)
            .collect();
        assert_eq!(pages.len(), layout.lists.len(), "{at:?}");
        assert_eq!(pdf.page_of(at), pages.first().copied(), "{at:?}");
        for (part, (page, shown)) in pages.iter().zip(&layout.pages).enumerate() {
            assert_eq!(page.part, part);
            assert_eq!(page.position(), Position { part, ..at });
            assert_eq!(pdf.page_of(page.position()), Some(*page));
            assert!(
                without_tracks(shown)
                    == DisplayList::from_fragment(&deck.pages[page.index].fragment),
                "{at:?} differs from page {}",
                page.label
            );
        }
        shown += pages.len();
    }
    // The rest are the PDF's own: frame and sample pages.
    let own = pdf
        .pages
        .iter()
        .filter(|page| page.kind != PageKind::Step)
        .count();
    assert_eq!(shown + own, pdf.pages.len());
}

#[test]
fn a_deck_of_single_steps_is_numbered_and_labels_name_its_slides() {
    let mut world =
        World::new("[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n")
            .unwrap();
    world
        .set_source(
            "main.fol",
            "Before the slides.\n\n\
             #slide[== One] <one>\n\n\
             = Part <part>\n\n\
             Opening.\n\n\
             #slide[== Two\n\n#speaker[Say two.]]\n\n\
             After two.\n",
        )
        .unwrap();
    let manifest = manifest(&world, Target::Pdf, None);
    let labels: Vec<&str> = manifest.pages.iter().map(|p| p.label.as_str()).collect();
    assert_eq!(labels, ["1", "2"]);
    assert_eq!(
        manifest.pages.iter().map(|p| p.slide).collect::<Vec<_>>(),
        [0, 1]
    );
    assert!(manifest.pages.iter().all(|p| p.step == 1 && p.part == 0));
    assert_eq!(manifest.slides[0].label.as_deref(), Some("one"));
    assert_eq!(manifest.slides[1].label, None);
    assert_eq!(manifest.slides[1].speaker_notes, ["Say two."]);
    assert_eq!(manifest.slides[1].handout_notes, ["After two."]);
    assert_eq!(manifest.sections.len(), 1);
    assert_eq!(manifest.sections[0].title, "Part");
    assert_eq!(manifest.sections[0].label.as_deref(), Some("part"));
    assert_eq!(manifest.sections[0].handout_notes, ["Opening."]);
    assert_eq!(manifest.handout_notes, ["Before the slides."]);
    assert_eq!(manifest.slides[1].section, Some(0));
    // A document without slides has no manifest.
    world.set_source("main.fol", "Just text.\n").unwrap();
    assert!(
        folio::deck_manifest(&world, Target::Pdf, None)
            .unwrap()
            .is_none()
    );
}
