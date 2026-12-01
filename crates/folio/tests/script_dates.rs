//! Dates a script shows in markup (SPEC §4.4, #716): a date shown as
//! content is written in the long form of the language of its text, as a
//! number a script shows is in its format (D-575-2), while `display()`
//! stays in the document's language.

use folio::{Fragment, FragmentItem, Severity, Target, World};

fn world(lang: &str, text: &str) -> World {
    let manifest = format!(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
         lang = \"{lang}\"\ntoday = 2026-11-24\n"
    );
    let mut world = World::new(&manifest).unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

/// The text of the glyph runs of a fragment and its descendants.
fn runs(fragment: &Fragment, out: &mut String) {
    for (_, item) in &fragment.items {
        match item {
            FragmentItem::Group(group) => runs(group, out),
            FragmentItem::Text(run) => out.push_str(&run.text),
            _ => {}
        }
    }
}

/// The text of a build's pages; fails on errors and warnings.
fn shown(lang: &str, text: &str) -> String {
    let world = world(lang, text);
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    let diagnostics: Vec<_> = compiled
        .diagnostics
        .iter()
        .filter(|d| d.severity >= Severity::Warning)
        .map(|d| d.message.to_string())
        .collect();
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    let mut out = String::new();
    for page in pages.pages.iter() {
        runs(&page.fragment, &mut out);
    }
    out
}

#[test]
fn a_date_in_markup_follows_the_language_of_its_text() {
    // The issue's case: an English document with a Polish passage.
    assert_eq!(
        shown(
            "en",
            "Today is #today. #styled(lang: \"pl\")[Dziś jest #today.]"
        ),
        "Today is 24\u{a0}November 2026. Dziś jest 24\u{a0}listopada 2026."
    );
    // And the other way round.
    assert_eq!(
        shown(
            "pl",
            "Dziś jest #today. #styled(lang: \"en\")[Today is #today.]"
        ),
        "Dziś jest 24\u{a0}listopada 2026. Today is 24\u{a0}November 2026."
    );
    // `display()` is a string in the document's language wherever it
    // stands.
    assert_eq!(
        shown("en", "#styled(lang: \"pl\")[#today.display()]"),
        "24\u{a0}November 2026"
    );
}

#[test]
fn a_date_in_a_cell_follows_the_language_of_its_text() {
    assert_eq!(
        shown("en", "#styled(lang: \"pl\")[#grid(rows: ((today,),))]"),
        "24\u{a0}listopada 2026"
    );
}
