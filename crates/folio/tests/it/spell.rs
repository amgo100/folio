//! Spell checking of a build's text (`folio::spell`, SPEC §12.4, #148):
//! misspellings in mixed English and Polish documents, what is left out,
//! squiggles under them and corrections as transactions.

use folio::edit::Editor;
use folio::spell::{self, Misspelling};
use folio::{Target, World};
use folio_spell::Checker;

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en-GB\"\nstyles = [\"main.fsty\"]\n";

fn world(text: &str) -> World {
    let mut world = World::new(MANIFEST).unwrap();
    world
        .set_source(
            "main.fsty",
            ".pl { lang: \"pl\"; }\n.us { lang: \"en-US\"; }\n",
        )
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

/// A checker with the repository's dictionaries loaded, as a host loads
/// them (D-1587-1).
fn checker() -> Checker {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dictionaries");
    let checker = Checker::new();
    for name in ["en-GB", "en-US", "pl"] {
        checker.load_files(&dir, name).unwrap();
    }
    checker
}

fn found(world: &World) -> Vec<Misspelling> {
    spell::misspellings(world, &checker(), Target::Pdf, None, None).unwrap()
}

fn words(found: &[Misspelling]) -> Vec<(&str, &str)> {
    found
        .iter()
        .map(|m| (m.word.as_str(), m.lang.as_str()))
        .collect()
}

#[test]
fn misspellings_in_mixed_english_and_polish() {
    let text = "= The colour of recieved light\n\n\
                Light of a wavelenght. #emph(class: \"pl\")[Prędkość śwatła jest stała.]\n\n\
                #emph(class: \"us\")[The color and the colour.]\n";
    let world = world(text);
    let found = found(&world);
    assert_eq!(
        words(&found),
        [
            ("recieved", "en-GB"),
            ("wavelenght", "en-GB"),
            ("śwatła", "pl"),
            ("colour", "en-US"),
        ]
    );
    // Each at the bytes it is written at.
    for m in &found {
        assert_eq!(m.path, "main.fol");
        assert_eq!(&text[m.bytes.clone()], m.word.as_str());
    }
    let last = found.last().unwrap();
    assert_eq!(last.bytes.start, text.rfind("colour").unwrap());
}

#[test]
fn only_the_languages_loaded_are_checked() {
    let world = world("Light of a wavelenght. #emph(class: \"pl\")[Prędkość śwatła jest stała.]\n");
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dictionaries");
    let checker = Checker::new();
    assert!(
        spell::misspellings(&world, &checker, Target::Pdf, None, None)
            .unwrap()
            .is_empty()
    );
    checker.load_files(&dir, "pl").unwrap();
    let found = spell::misspellings(&world, &checker, Target::Pdf, None, None).unwrap();
    assert_eq!(words(&found), [("śwatła", "pl")]);
}

#[test]
fn raw_maths_labels_and_generated_text_are_left_out() {
    let text = "#let word = \"qwzxy\"\n\
                = Heading <sec:qwzx>\n\n\
                See @sec:qwzx and `qwzxz` and $qwzx + y$ and #word and #\"misspeled\".\n\n\
                - Iteem\n";
    let world = world(text);
    let found = found(&world);
    // A string's text is checked where it is shown as it is written; the
    // raw text, the formula, the label, the reference and a string a name
    // stands for are not.
    assert_eq!(words(&found), [("misspeled", "en-GB"), ("Iteem", "en-GB")]);
    assert_eq!(&text[found[0].bytes.clone()], "misspeled");
}

#[test]
fn a_word_markup_cuts_in_two_is_not_checked() {
    let world = world("A #strong[re]cieved word.\n");
    let found = found(&world);
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn squiggles_under_what_a_page_shows() {
    let world = world("A wave of recieved energy.\n");
    let found = found(&world);
    let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    let fragments: Vec<_> = pages.pages.iter().map(|p| &p.fragment).collect();
    let index = folio::span_map::Index::new(&world, &fragments);
    let marks = spell::marks(&index, &found, 0);
    assert_eq!(marks.len(), 1, "{marks:?}");
    let folio_render::Mark::Misspelling { rect } = marks[0] else {
        panic!("{marks:?}");
    };
    assert!(rect.width > 10.0 && rect.height > 5.0, "{rect:?}");
    assert!(spell::marks(&index, &found, 1).is_empty());
}

#[test]
fn a_suggestion_is_a_transaction() {
    let mut world = world("A wave of recieved energy.\n");
    let checker = checker();
    let found = spell::misspellings(&world, &checker, Target::Pdf, None, None).unwrap();
    let suggestion = checker
        .suggest(&found[0].lang, &found[0].word)
        .into_iter()
        .next()
        .unwrap();
    assert_eq!(suggestion, "received");
    let mut editor = Editor::new();
    editor.open(&world, "main.fol").unwrap();
    editor
        .transact(&mut world, "main.fol", "Correct spelling", None, |tx| {
            spell::correct(tx, &found[0], &suggestion)
        })
        .unwrap();
    assert_eq!(
        editor.buffer("main.fol").unwrap().text(),
        "A wave of received energy.\n"
    );
    assert!(
        spell::misspellings(&world, &checker, Target::Pdf, None, None)
            .unwrap()
            .is_empty()
    );
    // One step to undo.
    editor.undo(&mut world, "main.fol").unwrap();
    assert_eq!(
        editor.buffer("main.fol").unwrap().text(),
        "A wave of recieved energy.\n"
    );
}

#[test]
fn a_word_in_a_string_is_corrected_in_the_string() {
    let mut world = world("#strong(\"recieved\") and recieved.\n");
    let checker = checker();
    let found = spell::misspellings(&world, &checker, Target::Pdf, None, None).unwrap();
    assert_eq!(found.len(), 2, "{found:?}");
    let mut editor = Editor::new();
    editor.open(&world, "main.fol").unwrap();
    for m in found.iter().rev() {
        editor
            .transact(&mut world, "main.fol", "Correct spelling", None, |tx| {
                spell::correct(tx, m, "re\"ceived")
            })
            .unwrap();
    }
    assert_eq!(
        editor.buffer("main.fol").unwrap().text(),
        "#strong(\"re\\\"ceived\") and re\"ceived.\n"
    );
}
