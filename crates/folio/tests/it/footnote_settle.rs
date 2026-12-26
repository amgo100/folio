//! Footnotes numbered per page whose pages do not settle (SPEC §2.3, §7.8):
//! today's behaviour, pinned so that a change to the page-number fixpoint
//! is seen. The fixpoint's shape is to be decided before floats (#80, #588).

use folio::{Diagnostic, Resolution, Target, World};

/// A6-sized pages: a body of about 81mm by 124mm.
const PAGE: &str = "page { page-size: 105mm 148mm; margin-top: 12mm; margin-bottom: 12mm; \
                    margin-inner: 12mm; margin-outer: 12mm; }\n";

fn world(style: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source("styles/main.fsty", &format!("{PAGE}{style}"))
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

fn resolution(world: &World) -> Resolution {
    folio::resolve(world, Target::Pdf, None).unwrap().unwrap()
}

fn diagnostics(world: &World) -> Vec<Diagnostic> {
    folio::compile(world, Target::Pdf, None)
        .unwrap()
        .diagnostics
        .to_vec()
}

fn numbers(world: &World) -> Vec<String> {
    let resolution = resolution(world);
    resolution
        .footnotes
        .iter()
        .map(|f| {
            resolution
                .number(folio::ResolveTarget::element(f.location))
                .and_then(|n| n.number.clone())
                .map(|n| n.to_string())
                .unwrap_or_default()
        })
        .collect()
}

const WORDS: &[&str] = &[
    "force", "energy", "momentum", "the", "of", "a", "field", "charge", "is", "and", "wave",
    "particle", "mass", "velocity", "in", "gravity", "with", "light", "to", "measured",
];

/// A sentence of `words` words, the same for the same seed.
fn prose(seed: usize, words: usize) -> String {
    let mut out = String::new();
    let mut state = seed.wrapping_mul(2_654_435_761).wrapping_add(1);
    for i in 0..words {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let word = WORDS[(state >> 33) % WORDS.len()];
        if i > 0 {
            out.push(' ');
        }
        out.push_str(word);
    }
    out.push('.');
    out
}

/// One paragraph of `notes` sentences of `words` words, each followed by a
/// footnote of `note` words.
fn one_paragraph(notes: usize, words: usize, note: usize) -> String {
    let mut out = String::new();
    for n in 0..notes {
        out.push_str(&prose(n, words));
        out.push_str(&format!("#footnote[{}] ", prose(100 + n, note)));
    }
    out.push('\n');
    out
}

/// Thirty footnotes in one paragraph on A6 pages, numbered per page: the
/// pages of the 18th and 19th notes do not settle within the layout passes
/// allowed, as the numbers they are set with move them between pages. The
/// build warns at each, and they keep the numbers they were counted with
/// on the second page while the last layout sets them on the third.
///
/// This pins today's behaviour, not the behaviour wanted. The shape of the
/// page-number fixpoint is to be decided before floats, which make such
/// chains longer (#80; #588, part 4). A change that settles these notes,
/// or moves them, updates this test.
#[test]
fn per_page_notes_that_do_not_settle_warn_and_keep_their_numbers() {
    let world = world(
        "page { counter-reset: footnote; page-breaks: forward; }\n",
        &one_paragraph(30, 4, 4),
    );
    let diags = diagnostics(&world);
    let unsettled: Vec<_> = diags
        .iter()
        .filter(|d| {
            d.message
                .contains("the page of this footnote did not settle")
        })
        .collect();
    assert_eq!(unsettled.len(), 2, "{diags:?}");
    assert!(
        diags.iter().all(|d| d.severity != folio::Severity::Error),
        "{diags:?}"
    );
    let numbers = numbers(&world);
    let expected: Vec<String> = (1..=9)
        .chain(1..=10)
        .chain(1..=7)
        .chain(1..=4)
        .map(|n| n.to_string())
        .collect();
    assert_eq!(numbers, expected);
    // The pages the notes are on: the 18th and 19th are on the third page,
    // numbered as the 9th and 10th of the second.
    let resolution = resolution(&world);
    let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    let on: Vec<usize> = resolution
        .footnotes
        .iter()
        .map(|f| pages.pages_of(&[f.location])[0].expect("the note is on a page"))
        .collect();
    let mut expected = vec![0; 9];
    expected.extend([1; 8]);
    expected.extend([2; 9]);
    expected.extend([3; 4]);
    assert_eq!(on, expected);
    assert!(
        resolution
            .pages
            .unsettled
            .contains(&resolution.footnotes[17].location)
    );
    assert!(
        resolution
            .pages
            .unsettled
            .contains(&resolution.footnotes[18].location)
    );
}
