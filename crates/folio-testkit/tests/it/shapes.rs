//! Drawings as editable Office shapes (SPEC §9.4, #1143): what the leak
//! check reads of the sample packages, which the golden files and
//! `tests/office/check.py` check as packages.

use folio_ooxml::provenance::{Emitted, ProvenanceId};
use folio_testkit::ooxml::samples;

/// The sample packages that hold the sample drawing.
fn shapes() -> Vec<(String, Vec<u8>)> {
    samples()
        .into_iter()
        .filter(|p| p.name.starts_with("folio-ooxml-shapes"))
        .map(|p| (p.name, p.bytes))
        .collect()
}

#[test]
fn the_text_of_shapes_is_read_for_the_leak_check() {
    let packages = shapes();
    assert_eq!(packages.len(), 2);
    for (name, bytes) in packages {
        let extracted = folio_ooxml::extract::extract_text(&bytes).expect("readable");
        let text = extracted.pages.join("\n");
        assert!(text.contains("Box & ball <1>"), "{name}: {text}");
        assert!(text.contains("m/s"), "{name}: {text}");
        // The formula's runs, or in a slide's fallback its reading.
        assert!(
            text.contains("v=12") || text.contains("v equals 12"),
            "{name}: {text}"
        );
        let strings = extracted.strings.join("\n");
        assert!(
            strings.contains("A box, a ball and the velocity of the ball"),
            "{name}: {strings}"
        );
    }
}

#[test]
fn every_shape_and_label_is_logged_with_its_provenance() {
    use folio_ooxml::ZipOptions;
    let drawing = folio_testkit::ooxml::sample_drawing();
    let mut deck = folio_ooxml::deck::Deck {
        layouts: vec![folio_ooxml::deck::Layout {
            name: "Blank".into(),
            placeholders: Vec::new(),
        }],
        ..folio_ooxml::deck::Deck::default()
    };
    let mut slide = folio_ooxml::deck::DeckSlide::new(0);
    slide.shapes.push(folio_ooxml::deck::Shape::Drawing {
        frame: folio_ooxml::pptx::Frame {
            x: 0,
            y: 0,
            width: drawing.width,
            height: drawing.height,
        },
        drawing: Box::new(drawing),
    });
    deck.slides.push(slide);
    let written = deck.write(&ZipOptions::default()).unwrap();
    let shapes: Vec<(String, ProvenanceId)> = written
        .provenance
        .entries()
        .iter()
        .filter_map(|e| match &e.emitted {
            Emitted::Shape { name } => Some((name.clone(), e.provenance)),
            _ => None,
        })
        .collect();
    // The drawing, its group, the group's two shapes, the arrow, its head
    // and tail drawn, the ground, its hatching, the path, its symbol and
    // the two labels, and the disc with its number as its own text; a
    // slide with a formula writes them twice, once for
    // each choice.
    let once: Vec<&(String, ProvenanceId)> = shapes.iter().take(shapes.len() / 2).collect();
    let names: Vec<&str> = once.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(
        names,
        [
            "draw",
            "group.body",
            "shape.box",
            "shape.ball",
            "arrow.velocity",
            "arrow.velocity head",
            "arrow.velocity bar",
            "shape.ground",
            "shape.ground hatching",
            "path.trajectory",
            "path.trajectory symbol",
            "label.title",
            "shape.disc",
            "arrow.velocity label",
        ]
    );
    assert!(once.contains(&&("arrow.velocity head".to_owned(), ProvenanceId(23))));
    // The labels' runs, by their own provenance.
    let runs: Vec<ProvenanceId> = written
        .provenance
        .entries()
        .iter()
        .filter(|e| matches!(e.emitted, Emitted::Run(_)))
        .map(|e| e.provenance)
        .collect();
    // The disc's number is logged too.
    for id in [30, 31, 32, 33] {
        assert!(runs.contains(&ProvenanceId(id)), "{runs:?}");
    }
}
