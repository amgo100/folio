//! The leak check of Word documents (SPEC §6.4, #114): what a variant does
//! not show reaches none of its DOCX outputs, checked by provenance and by
//! the text of the written file wherever the package holds it. The unit
//! tests of `folio::leaks` inject leaks into a written document (a run
//! Word hides, a comment, alternate text, a bookmark); these check whole
//! builds, and every DOCX build of the corpus.

use std::fs;
use std::path::{Path, PathBuf};

use folio::leaks::{LEAK, LEAK_TEXT, LEAK_UNSEARCHED};
use folio::loader::Loader;
use folio::{Diagnostic, Name, Target, World};

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en\"\n\
                        styles = [\"paper.fsty\"]\n\n\
                        [variants.exam]\ntargets = [\"docx\"]\n\n\
                        [variants.markscheme]\ntargets = [\"docx\"]\n";

const STYLE: &str = "figure { placement: here; }\n\
                     figure.answer { display: none; }\n\
                     @variant markscheme { figure.answer { display: block; } }\n";

/// An answer of more than six words.
const ANSWER: &str = "The speed is nineteen point six metres per second";

fn world(main: &str) -> World {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("paper.fsty", STYLE).unwrap();
    world.set_source("main.fol", main).unwrap();
    world
}

fn leaks(world: &World, variant: &str) -> Vec<Diagnostic> {
    let variant = Name::new(variant).unwrap();
    folio::check_leaks(world, Target::Docx, Some(&variant), None)
        .unwrap()
        .to_vec()
}

fn codes(found: &[Diagnostic]) -> Vec<&str> {
    found.iter().filter_map(|d| d.code.as_deref()).collect()
}

#[test]
fn a_document_that_hides_its_answers_does_not_leak() {
    let world = world(&format!(
        "#doc(title: [Forces], subject: \"Kinematics\")\n\n= Question one\n\n\
         A ball is dropped from rest. Find its speed after two seconds.\n\n\
         #figure(class: \"answer\")[{ANSWER}.]\n\n\
         #if variant == \"markscheme\" [Award one mark for the equation and one for the value.]\n"
    ));
    assert_eq!(leaks(&world, "exam"), []);
    assert_eq!(leaks(&world, "markscheme"), []);
}

#[test]
fn hidden_text_in_the_document_properties_is_caught() {
    // The subject repeats the answer that the exam hides: it is in the
    // document's core properties.
    let world = world(&format!(
        "#doc(title: [Forces], subject: \"{ANSWER}\")\n\n\
         A ball is dropped from rest.\n\n#figure(class: \"answer\")[{ANSWER}.]\n"
    ));
    let found = leaks(&world, "exam");
    assert_eq!(codes(&found), [LEAK_TEXT], "{found:?}");
    assert!(found[0].is_error());
    assert!(found[0].message.contains("Word document"), "{found:?}");
    assert!(found[0].message.contains("nineteen point six"), "{found:?}");
    assert_eq!(leaks(&world, "markscheme"), []);
}

#[test]
fn what_another_variant_shows_is_searched_for() {
    let world = world(&format!(
        "#doc(title: [Forces], subject: \"{ANSWER}\")\n\nA ball is dropped from rest.\n\n\
         #if variant == \"markscheme\" [{ANSWER}.]\n"
    ));
    assert_eq!(codes(&leaks(&world, "exam")), [LEAK_TEXT]);
    assert_eq!(leaks(&world, "markscheme"), []);
}

#[test]
fn text_the_variant_also_shows_is_not_a_leak() {
    let world = world(
        "#doc(title: [Forces], subject: \"the speed of the ball after two seconds\")\n\n\
         Find the speed of the ball after two seconds.\n\n\
         #figure(class: \"answer\")[The speed of the ball after two seconds is 19.6 m/s.]\n",
    );
    assert_eq!(leaks(&world, "exam"), []);
}

#[test]
fn compiling_a_numbering_groups_document_runs_the_check() {
    let manifest = format!(
        "{MANIFEST}\n[numbering-groups.paper]\nvariants = [\"exam\", \"markscheme\"]\n\
         shared-counters = [\"figure\"]\n"
    );
    let mut world = World::new(&manifest).unwrap();
    world.set_source("paper.fsty", STYLE).unwrap();
    world
        .set_source(
            "main.fol",
            &format!(
                "#doc(title: [Forces], subject: \"{ANSWER}\")\n\n\
                 #figure(class: \"answer\")[{ANSWER}.]\n"
            ),
        )
        .unwrap();
    assert!(folio::checks_leaks_by_default(&world));
    let exam = Name::new("exam").unwrap();
    let compiled = folio::compile(&world, Target::Docx, Some(&exam)).unwrap();
    let found: Vec<&str> = codes(&compiled.diagnostics)
        .into_iter()
        .filter(|c| [LEAK, LEAK_TEXT].contains(c))
        .collect();
    assert_eq!(found, [LEAK_TEXT], "{:?}", compiled.diagnostics);
    assert!(compiled.has_errors());
}

/// The corpus directory.
fn corpus() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus")
}

/// A world with a corpus project, read as `folio build` reads it.
fn project(dir: &Path) -> World {
    let mut loader = Loader::new(dir).unwrap();
    let mut world = loader.world(World::builder()).unwrap();
    let mut warnings = Vec::new();
    loader.load(&mut world, &mut warnings).unwrap();
    world.load_fonts(dir, None).unwrap();
    world
}

/// Every DOCX build of the corpus, the acceptance exam and its mark
/// scheme among them, is checked and found clean: nothing it hides is in
/// its Word document, and every part of the document is read.
#[test]
fn the_corpus_documents_do_not_leak() {
    let mut dirs: Vec<PathBuf> = fs::read_dir(corpus())
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.join("folio.toml").is_file())
        .collect();
    dirs.sort();
    let mut checked = Vec::new();
    for dir in dirs {
        let world = project(&dir);
        for key in world.versioned_builds() {
            if key.target != Target::Docx {
                continue;
            }
            let variant = key.variant;
            let found =
                folio::check_leaks(&world, key.target, variant.as_ref(), key.version.as_ref())
                    .unwrap();
            let bad: Vec<_> = found
                .iter()
                .filter(|d| {
                    [LEAK, LEAK_TEXT, LEAK_UNSEARCHED].contains(&d.code.as_deref().unwrap_or(""))
                })
                .collect();
            assert!(bad.is_empty(), "{} {variant:?}: {bad:#?}", dir.display());
            checked.push(format!(
                "{}:{}",
                dir.file_name().unwrap().to_string_lossy(),
                variant.as_ref().map_or("", |v| v.as_str())
            ));
        }
    }
    for build in [
        "acceptance:exam",
        "acceptance:markscheme",
        "answers:worksheet",
    ] {
        assert!(checked.iter().any(|c| c == build), "{checked:?}");
    }
}

/// A world whose exam keeps the space of its answers (`answer-space`)
/// and of its hints (`hidden`), SPEC §6.3.
fn spaced(main: &str) -> World {
    let mut world = world(main);
    world
        .set_source(
            "paper.fsty",
            "figure { placement: here; }\n\
             figure.answer { display: answer-space; }\n\
             figure.hint { display: hidden; }\n\
             @variant markscheme { figure.answer, figure.hint { display: block; } }\n",
        )
        .unwrap();
    world
}

#[test]
fn answer_space_with_formulas_and_quantities_does_not_leak() {
    // The text stage collects the content of a space to measure it (#1012):
    // its paragraphs, inline formulas and quantities, its displays and its
    // footnotes, none of which the Word document holds.
    let world = spaced(
        "#doc(title: [Forces])\n\n\
         Show that a stone thrown upwards at #qty(12, \"m s^-1\") rises about #qty(7.3, \"m\").\n\n\
         #figure(class: \"answer\")[At the top $v = 0$, so $v^2 = u^2 - 2 g s$ gives\n\
         $ s = u^2 / (2 g) = 7.3 \"m\" $\n\
         The stone rises #qty(7.3, \"m\") before it falls back to the ground.]\n\n\
         #figure(class: \"hint\")[Hint: start from $v^2 = u^2 + 2 a s$, with $a = -g$.]\n\n\
         #figure(class: \"answer\")[It falls as long as it rises#footnote[The motion is \
         symmetric, with the same acceleration on the way up and down.].]\n",
    );
    assert_eq!(leaks(&world, "exam"), []);
    assert_eq!(leaks(&world, "markscheme"), []);
}

#[test]
fn an_answer_space_answer_written_elsewhere_is_caught() {
    // The subject repeats the answer whose space the exam keeps: the space
    // is no leak, the answer's words in the core properties are.
    let world = spaced(&format!(
        "#doc(title: [Forces], subject: \"{ANSWER}\")\n\n\
         A ball is dropped from rest.\n\n#figure(class: \"answer\")[{ANSWER} with $v = g t$.]\n"
    ));
    let found = leaks(&world, "exam");
    assert_eq!(codes(&found), [LEAK_TEXT], "{found:?}");
    assert!(found[0].message.contains("nineteen point six"), "{found:?}");
    assert_eq!(leaks(&world, "markscheme"), []);
}

#[test]
fn an_answer_repeating_a_question_with_a_quantity_is_no_leak() {
    // The question's formula is a quantity alone, which Word gets as its
    // text in its place; the hidden answer repeats the question's words
    // around it.
    let world = world(
        "#doc(title: [Forces])\n\n\
         A ball falls with $qty(9.8, \"m s^-2\")$ for two whole seconds from rest.\n\n\
         #figure(class: \"answer\")[A ball falls with $qty(9.8, \"m s^-2\")$ for two whole \
         seconds from rest, so it reaches nineteen point six metres per second.]\n",
    );
    assert_eq!(leaks(&world, "exam"), []);
}

#[test]
fn an_answer_repeating_a_footer_is_no_leak() {
    // The footer's words, which the stylesheet gives, are in the
    // document's footer part; the hidden answer quotes them.
    let mut world = world(&format!(
        "#doc(title: [Forces])\n\nA ball is dropped from rest.\n\n\
         #figure(class: \"answer\")[As the footer says, forces on a ball dropped from rest \
         decide it: {ANSWER}.]\n"
    ));
    world
        .set_source(
            "paper.fsty",
            &format!(
                "{STYLE}page footer {{ content: \"Forces on a ball dropped from rest decide it\"; }}\n"
            ),
        )
        .unwrap();
    assert_eq!(leaks(&world, "exam"), []);
}

#[test]
fn a_label_the_variant_shows_is_not_a_hidden_label() {
    // Each variant has its own `<q1>`: the exam's own is no hidden label,
    // though the mark scheme's, which the exam hides, has its name.
    let world = world(
        "#doc(title: [Forces])\n\n\
         #if variant == \"exam\" [= Short question <q1>] else [= Full worked answer <q1>]\n\n\
         See @q1.\n",
    );
    assert_eq!(leaks(&world, "exam"), []);
    assert_eq!(leaks(&world, "markscheme"), []);
}

#[test]
fn a_formula_in_hidden_content_is_caught() {
    // The answer's formula holds six words, which the subject repeats.
    let formula = "$ v = \"the speed is nineteen point six\" $";
    let world = world(&format!(
        "#doc(title: [Forces], subject: \"the speed is nineteen point six\")\n\n\
         A ball is dropped from rest.\n\n#figure(class: \"answer\")[\n{formula}\n]\n"
    ));
    let found = leaks(&world, "exam");
    assert_eq!(codes(&found), [LEAK_TEXT], "{found:?}");
    assert!(found[0].message.contains("nineteen point six"), "{found:?}");
    // The mark scheme shows the formula, as Office Math: no leak.
    assert_eq!(leaks(&world, "markscheme"), []);
}

#[test]
fn formulas_the_variant_shows_are_no_leak() {
    // The mark scheme's answer repeats a formula the question shows, in
    // the line and as a display.
    let world = world(
        "A ball is dropped from rest, so $v = u + a t = 0 + 9.81 times 2.0$ and\n\n\
         $ s = u t + 1/2 a t^2 = 0 + 1/2 times 9.81 times 2.0^2 $\n\n\
         #figure(class: \"answer\")[$v = u + a t = 0 + 9.81 times 2.0$, then\n\n\
         $ s = u t + 1/2 a t^2 = 0 + 1/2 times 9.81 times 2.0^2 $\n]\n",
    );
    assert_eq!(leaks(&world, "exam"), []);
    assert_eq!(leaks(&world, "markscheme"), []);
}
