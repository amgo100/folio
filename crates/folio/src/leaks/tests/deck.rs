//! The check of PPTX builds.

use ecow::EcoString;
use folio_component::{Location, Name, Target};
use folio_core::db::Build;
use folio_core::model::document;
use folio_core::span_map::span;

use crate::leaks::deck::check_deck;
use crate::leaks::found::Found;
use crate::leaks::hidden::Hidden;
use crate::leaks::{LEAK, LEAK_TEXT};

use super::{ANSWER, MANIFEST, codes, figure, world};

/// Runs `test` on the exam build of [`world`] as a PowerPoint file: its
/// hidden content, the location of the hidden answer, its deck, and a
/// shown text node's provenance as an id of the deck.
fn deck_exam(
    test: impl FnOnce(&Hidden, Location, crate::pptx::Made, folio_ooxml::provenance::ProvenanceId),
) {
    let mut world = world();
    world
        .set_manifest(&MANIFEST.replace("[\"pdf\"]", "[\"pptx\"]"))
        .unwrap();
    world
        .set_source(
            "main.fol",
            &format!(
                "#doc(title: [Forces])\n\n#slide[\n= Question one\n\n\
                 A ball is dropped from rest. #pause Find its speed after two seconds.\n\n\
                 #figure(class: \"answer\")[{ANSWER}.]\n\n#sidenote[Ask about air.]\n]\n"
            ),
        )
        .unwrap();
    world
        .set_source(
            "paper.fsty",
            "figure.answer { display: none; }\n\
             @variant markscheme { figure.answer { display: block; } }\n\
             sidenote { slide-role: notes; }\n",
        )
        .unwrap();
    let db = world.db();
    let variant = Name::new("exam").unwrap();
    let build = Build::new(db, world.project(), Target::Pptx, Some(variant));
    let hidden = Hidden::of(db, build).unwrap();
    let doc = document(db, build.project(db), build.variant(db).clone(), None)
        .as_ref()
        .unwrap();
    let answer = figure(&doc.root).unwrap();
    assert!(hidden.locations.contains(&answer));
    let made = crate::pipeline::pptx_made(db, build).clone().unwrap();
    // The first run's provenance, which the exam shows.
    let shown = made.deck.slides[0].body.as_ref().unwrap().paragraphs[0].runs[0].provenance;
    test(&hidden, answer, made, shown);
}

/// The leaks the PPTX check finds in a deck, written as it stands.
fn deck_leaks(hidden: &Hidden, made: &crate::pptx::Made) -> Vec<(EcoString, Option<EcoString>)> {
    let written = made
        .deck
        .write(&folio_ooxml::ZipOptions::default())
        .unwrap();
    let mut found = Found::of(Some("exam"), "PowerPoint file");
    assert_eq!(
        check_deck(hidden, made, Some(&written.bytes), &[], &mut found),
        Some(0)
    );
    found
        .diagnostics
        .iter()
        .map(|d| (d.message.clone(), d.code.clone()))
        .collect()
}

/// A run of `text` with the provenance `id`.
fn run(text: &str, id: folio_ooxml::provenance::ProvenanceId) -> folio_ooxml::deck::Paragraph {
    folio_ooxml::deck::Paragraph::new(vec![folio_ooxml::deck::DeckRun {
        text: text.into(),
        style: Default::default(),
        provenance: id,
    }])
}

#[test]
fn a_deck_that_hides_its_answer_does_not_leak() {
    deck_exam(|hidden, _, made, _| {
        // Two steps, so two slides, and speaker notes.
        assert_eq!(made.deck.slides.len(), 2);
        assert!(made.deck.slides[0].notes.is_some());
        assert_eq!(deck_leaks(hidden, &made), vec![]);
    });
}

#[test]
fn a_hidden_answer_in_speaker_notes_is_caught() {
    deck_exam(|hidden, answer, mut made, shown| {
        // Text that names a node the exam shows: the text search.
        let notes = made.deck.slides[0].notes.as_mut().unwrap();
        notes.paragraphs.push(run(ANSWER, shown));
        let found = deck_leaks(hidden, &made);
        assert_eq!(codes(&found), [LEAK_TEXT], "{found:?}");
        assert!(found[0].0.contains("in its PowerPoint file"), "{found:?}");
        // Text that names the hidden answer: provenance too.
        made.provenance.push((span(answer.source), answer));
        let id = folio_ooxml::provenance::ProvenanceId(made.provenance.len() as u32 - 1);
        let notes = made.deck.slides[0].notes.as_mut().unwrap();
        notes.paragraphs.pop();
        notes.paragraphs.push(run("Nothing like it", id));
        let found = deck_leaks(hidden, &made);
        assert_eq!(codes(&found), [LEAK], "{found:?}");
    });
}

#[test]
fn a_hidden_answer_on_a_step_of_a_split_slide_is_caught() {
    deck_exam(|hidden, _, mut made, shown| {
        // The second step's slide only, its text hidden from view as
        // a step hides text: still in the file.
        let body = made.deck.slides[1].body.as_mut().unwrap();
        let mut paragraph = run(ANSWER, shown);
        paragraph.hidden = true;
        body.paragraphs.push(paragraph);
        let found = deck_leaks(hidden, &made);
        assert_eq!(codes(&found), [LEAK_TEXT], "{found:?}");
    });
}

#[test]
fn a_hidden_answer_in_an_svg_picture_is_caught() {
    deck_exam(|hidden, answer, mut made, shown| {
        let svg = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\">\
             <text y=\"5\">{ANSWER}</text></svg>"
        );
        let picture = folio_ooxml::deck::DeckPicture {
            image: folio_ooxml::media::Image::Svg {
                svg: svg.into_bytes(),
                fallback: Vec::new().into(),
            },
            width: 12_700,
            height: 12_700,
            alt: "A diagram".into(),
            provenance: shown,
            clip: None,
            camera: false,
        };
        let frame = folio_ooxml::deck::Frame {
            x: 0,
            y: 0,
            width: 12_700,
            height: 12_700,
        };
        made.deck.slides[0]
            .shapes
            .push(folio_ooxml::deck::Shape::Picture { frame, picture });
        let found = deck_leaks(hidden, &made);
        assert_eq!(codes(&found), [LEAK_TEXT], "{found:?}");
        // A box of the hidden answer drawn as a picture: provenance.
        made.deck.slides[0].shapes.pop();
        made.exported.push(
            folio_component::Fragment::new(folio_component::Size::zero()).with_location(answer),
        );
        let found = deck_leaks(hidden, &made);
        assert_eq!(codes(&found), [LEAK], "{found:?}");
    });
}
