//! The leak check (SPEC §6.4): what a variant does not show reaches none
//! of its outputs, checked by provenance and by the text of the written
//! file. The unit tests of `folio::leaks` inject leaks into the writer's
//! input (alt text, bookmarks, metadata, boxes); these check the API on
//! whole builds, where text that a variant hides is written somewhere it
//! cannot be traced to its node.

use folio::leaks::{LEAK, LEAK_TEXT};
use folio::{Diagnostic, Name, Target, World};

const MANIFEST: &str = "[components]\nexam = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en\"\n\
                        styles = [\"paper.fsty\"]\n\n\
                        [variants.exam]\ntargets = [\"pdf\"]\n\n\
                        [variants.markscheme]\ntargets = [\"pdf\"]\n";

const STYLE: &str = "figure { placement: here; }\n\
                     figure.answer { display: none; }\n\
                     @variant markscheme { figure.answer { display: block; } }\n";

/// An answer of more than six words.
const ANSWER: &str = "The speed is nineteen point six metres per second";

fn world(main: &str) -> World {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world.set_source("paper.fsty", STYLE).unwrap();
    world.set_source("main.fol", main).unwrap();
    world
}

fn leaks(world: &World, variant: &str) -> Vec<Diagnostic> {
    let variant = Name::new(variant).unwrap();
    folio::check_leaks(world, Target::Pdf, Some(&variant), None)
        .unwrap()
        .to_vec()
}

fn codes(found: &[Diagnostic]) -> Vec<&str> {
    found.iter().filter_map(|d| d.code.as_deref()).collect()
}

#[test]
fn a_paper_that_hides_its_answers_does_not_leak() {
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
fn hidden_text_in_the_metadata_is_caught() {
    // The subject repeats the answer that the exam hides.
    let world = world(&format!(
        "#doc(title: [Forces], subject: \"{ANSWER}\")\n\n\
         A ball is dropped from rest.\n\n#figure(class: \"answer\")[{ANSWER}.]\n"
    ));
    let found = leaks(&world, "exam");
    assert_eq!(codes(&found), [LEAK_TEXT], "{found:?}");
    assert!(found[0].is_error());
    assert!(found[0].message.contains("nineteen point six"), "{found:?}");
    // At the hidden answer's words (#548).
    let main = world.source("main.fol").unwrap();
    let location = folio::diag::resolve(&world, &found[0]).location.unwrap();
    assert!(
        main.text()[location.bytes.clone()].starts_with(ANSWER),
        "{location:?}"
    );
    // The mark scheme shows it.
    assert_eq!(leaks(&world, "markscheme"), []);
}

#[test]
fn what_another_variant_shows_is_searched_for() {
    // The answer exists only in the mark scheme's tree, as evaluation
    // leaves it out of the exam's.
    let world = world(&format!(
        "#doc(title: [Forces], subject: \"{ANSWER}\")\n\nA ball is dropped from rest.\n\n\
         #if variant == \"markscheme\" [{ANSWER}.]\n"
    ));
    let found = leaks(&world, "exam");
    assert_eq!(codes(&found), [LEAK_TEXT], "{found:?}");
    assert_eq!(leaks(&world, "markscheme"), []);
}

#[test]
fn short_hidden_text_is_not_searched_for() {
    // Five words of fewer than 30 letters: too common to be a leak.
    let world = world(
        "#doc(title: [Forces], subject: \"It is 19.6 m/s\")\n\nA ball.\n\n\
         #figure(class: \"answer\")[It is 19.6 m/s.]\n",
    );
    assert_eq!(leaks(&world, "exam"), []);
}

#[test]
fn text_the_variant_also_shows_is_not_a_leak() {
    // The answer repeats six words of the question, which the exam shows.
    let world = world(
        "#doc(title: [Forces], subject: \"the speed of the ball after two seconds\")\n\n\
         Find the speed of the ball after two seconds.\n\n\
         #figure(class: \"answer\")[The speed of the ball after two seconds is 19.6 m/s.]\n",
    );
    assert_eq!(leaks(&world, "exam"), []);
}

#[test]
fn notes_that_repeat_hidden_words_are_shown_text() {
    // The exam's speaker notes say six words of the answer it hides: they
    // are shown, so no leak.
    let mut world = world(&format!(
        "#doc(title: [Forces])\n\n#slide[\n= Question one\n\nA ball is dropped from rest.\n\n\
         #figure(class: \"answer\")[{ANSWER}.]\n\n\
         #sidenote[Expect: the speed is nineteen point six, roughly.]\n]\n"
    ));
    world
        .set_source(
            "paper.fsty",
            &format!("{STYLE}sidenote {{ slide-role: notes; }}\n"),
        )
        .unwrap();
    let name = Name::new("exam").unwrap();
    let found = folio::check_leaks(&world, Target::Pptx, Some(&name), None).unwrap();
    assert!(found.is_empty(), "{found:?}");
}

/// A label the stylesheet draws in a slide's header is its own text, though
/// it says six words of what the variant hides (D-2058-2).
#[test]
fn a_header_drawing_s_label_is_the_stylesheet_s() {
    let mut world = world(&format!(
        "#doc(title: [Forces])\n\n#slide[\n= Question one\n\nA ball falls.\n\n\
         #figure(class: \"answer\")[{ANSWER}.]\n]\n"
    ));
    let label = format!(
        "{STYLE}page header {{ content: shape(circle((0, 0), 0.5), label: \"{ANSWER}\"); }}\n"
    );
    world.set_source("paper.fsty", &label).unwrap();
    let name = Name::new("exam").unwrap();
    let found = folio::check_leaks(&world, Target::Pptx, Some(&name), None).unwrap();
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn pdf_pptx_and_docx_are_checked() {
    let world = world(&format!(
        "#doc(title: [Forces], subject: \"{ANSWER}\")\n\n#figure(class: \"answer\")[{ANSWER}.]\n"
    ));
    let variant = Name::new("exam").unwrap();
    let found = folio::check_leaks(&world, Target::Live, Some(&variant), None).unwrap();
    assert!(found.is_empty(), "{found:?}");
    // The subject is in the presentation's document properties (#102),
    // and in the Word document's (#114).
    for (target, file) in [
        (Target::Pptx, "PowerPoint file"),
        (Target::Docx, "Word document"),
    ] {
        let found = folio::check_leaks(&world, target, Some(&variant), None).unwrap();
        assert_eq!(codes(&found), [LEAK_TEXT], "{target:?}: {found:?}");
        assert!(found[0].message.contains(file), "{found:?}");
    }
    let _ = LEAK;
}

#[test]
fn a_deck_that_hides_its_answers_does_not_leak() {
    // Slides with steps and speaker notes, of a paper and its mark scheme.
    let mut world = world(&format!(
        "#doc(title: [Forces])\n\n#slide[\n= Question one\n\n\
         A ball is dropped from rest. #pause Find its speed after two seconds.\n\n\
         #figure(class: \"answer\")[{ANSWER}.]\n\n#sidenote[Remind them of air resistance.]\n]\n"
    ));
    world
        .set_source(
            "paper.fsty",
            &format!("{STYLE}sidenote {{ slide-role: notes; }}\n"),
        )
        .unwrap();
    for variant in ["exam", "markscheme"] {
        let name = Name::new(variant).unwrap();
        let found = folio::check_leaks(&world, Target::Pptx, Some(&name), None).unwrap();
        assert!(found.is_empty(), "{variant}: {found:?}");
    }
}

#[test]
fn a_formula_shown_in_a_table_cell_is_no_leak() {
    // #1068: a table cell's formulas are Office Math in the PowerPoint
    // file; the check counts their text as shown, so a formula the slide
    // shows in a table is no leak where a hidden answer repeats it.
    // Its Office Math text (`ȧḃ…`) is not its reading (`dot(a) dot(b)…`).
    const FORMULA: &str = "dot(a) dot(b) dot(c) dot(d) dot(e) dot(f) dot(g) dot(h) dot(i) \
                           dot(j) dot(k) dot(l) dot(m) dot(n) dot(o) dot(p) dot(q) dot(r) \
                           dot(s) dot(t) dot(u) dot(v) dot(w) dot(x) dot(y) dot(z) dot(a) \
                           dot(b) dot(c) dot(d) dot(e)";
    let world = world(&format!(
        "#doc(title: [Forces])\n\n#slide[\n= Question one\n\n\
         #grid(column-tracks: (auto, 1fr))[\n  | Law | ${FORMULA}$ |\n]\n\n\
         #figure(class: \"answer\")[${FORMULA}$]\n]\n"
    ));
    let name = Name::new("exam").unwrap();
    let found = folio::check_leaks(&world, Target::Pptx, Some(&name), None).unwrap();
    assert!(found.is_empty(), "{found:?}");
}

/// A world of a paper whose subject repeats the hidden answer, in strict
/// mode, in a build mode.
fn strict(mode: folio::BuildMode) -> World {
    let manifest = format!("{MANIFEST}\n[formatting]\nmode = \"strict\"\n");
    let mut world = World::builder().mode(mode).build(&manifest, None).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world.set_source("paper.fsty", STYLE).unwrap();
    world
        .set_source(
            "main.fol",
            &format!(
                "#doc(title: [Forces], subject: \"{ANSWER}\")\n\n#figure(class: \"answer\")[{ANSWER}.]\n"
            ),
        )
        .unwrap();
    world
}

fn leak_codes(diagnostics: &[Diagnostic]) -> Vec<&str> {
    codes(diagnostics)
        .into_iter()
        .filter(|c| [LEAK, LEAK_TEXT].contains(c))
        .collect()
}

#[test]
fn strict_and_ci_builds_are_checked_without_asking() {
    let exam = Name::new("exam").unwrap();
    for mode in [folio::BuildMode::Build, folio::BuildMode::Ci] {
        let world = strict(mode);
        assert!(folio::checks_leaks_by_default(&world));
        let compiled = folio::compile(&world, Target::Pdf, Some(&exam)).unwrap();
        assert_eq!(leak_codes(&compiled.diagnostics), [LEAK_TEXT], "{mode:?}");
        assert!(compiled.has_errors());
        let checked = folio::check(&world, Target::Pdf, Some(&exam)).unwrap();
        assert_eq!(leak_codes(&checked.diagnostics), [LEAK_TEXT], "{mode:?}");
    }
    // A build in local mode is checked only when asked.
    let world = world(&format!(
        "#doc(title: [Forces], subject: \"{ANSWER}\")\n\n#figure(class: \"answer\")[{ANSWER}.]\n"
    ));
    assert!(!folio::checks_leaks_by_default(&world));
    let compiled = folio::compile(&world, Target::Pdf, Some(&exam)).unwrap();
    assert_eq!(leak_codes(&compiled.diagnostics), Vec::<&str>::new());
}

#[test]
fn watch_mode_checks_what_it_writes_but_not_every_edit() {
    let world = strict(folio::BuildMode::Watch);
    let exam = Name::new("exam").unwrap();
    // The outputs `folio watch` writes are compiled, and checked.
    let compiled = folio::compile(&world, Target::Pdf, Some(&exam)).unwrap();
    assert_eq!(leak_codes(&compiled.diagnostics), [LEAK_TEXT]);
    // The check after each edit does not write the PDF to search it.
    let checked = folio::check(&world, Target::Pdf, Some(&exam)).unwrap();
    assert_eq!(leak_codes(&checked.diagnostics), Vec::<&str>::new());
}

#[test]
fn allowed_phrases_are_not_reported() {
    let main = format!(
        "#doc(title: [Forces], subject: \"{ANSWER}\")\n\n#figure(class: \"answer\")[{ANSWER}.]\n"
    );
    let with = |allow: &str| {
        let manifest = format!("{MANIFEST}\n[leaks]\nallow = [{allow}]\n");
        let mut world = World::new(&manifest).unwrap();
        world.set_office_mode(folio::OfficeMode::MatchPdf);
        world.set_source("paper.fsty", STYLE).unwrap();
        world.set_source("main.fol", &main).unwrap();
        world
    };
    // The phrase as written, or in other case and punctuation.
    for allow in [
        format!("\"{ANSWER}\""),
        "\"THE SPEED IS NINETEEN-POINT-SIX, METRES PER SECOND!\"".to_string(),
    ] {
        assert_eq!(leaks(&with(&allow), "exam"), [], "{allow}");
    }
    // A phrase that does not hold the match allows nothing.
    let found = leaks(&with("\"nineteen point six\""), "exam");
    assert_eq!(codes(&found), [LEAK_TEXT], "{found:?}");
}

#[test]
fn a_long_lived_world_checks_what_it_compiles_but_not_every_edit() {
    let manifest = format!("{MANIFEST}\n[formatting]\nmode = \"strict\"\n");
    let mut world = World::builder()
        .long_lived(true)
        .build(&manifest, None)
        .unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world.set_source("paper.fsty", STYLE).unwrap();
    world
        .set_source(
            "main.fol",
            &format!(
                "#doc(title: [Forces], subject: \"{ANSWER}\")\n\n#figure(class: \"answer\")[{ANSWER}.]\n"
            ),
        )
        .unwrap();
    let exam = Name::new("exam").unwrap();
    let checked = folio::check(&world, Target::Pdf, Some(&exam)).unwrap();
    assert_eq!(leak_codes(&checked.diagnostics), Vec::<&str>::new());
    let compiled = folio::compile(&world, Target::Pdf, Some(&exam)).unwrap();
    assert_eq!(leak_codes(&compiled.diagnostics), [LEAK_TEXT]);
}

/// A two-variant world whose exam leaves formulas out by `style`; the mark
/// scheme shows them.
fn formulas(style: &str, main: &str) -> World {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world
        .set_source(
            "paper.fsty",
            &format!("{style}\n@variant markscheme {{ math {{ display: auto; }} }}\n"),
        )
        .unwrap();
    world.set_source("main.fol", main).unwrap();
    world
}

/// Everything the pages of a variant's build draw as text.
fn drawn(world: &World, variant: &str) -> String {
    fn walk(fragment: &folio::Fragment, out: &mut String) {
        for (_, item) in &fragment.items {
            match item {
                folio::FragmentItem::Group(group) => walk(group, out),
                folio::FragmentItem::Text(run) => {
                    for g in run.glyphs.iter() {
                        out.push_str(&run.text[g.range.start as usize..g.range.end as usize]);
                    }
                    out.push(' ');
                }
                _ => {}
            }
        }
    }
    let variant = Name::new(variant).unwrap();
    let pages = folio::pages(world, Target::Pdf, Some(&variant))
        .unwrap()
        .unwrap();
    let mut out = String::new();
    for page in &pages.pages {
        walk(&page.fragment, &mut out);
    }
    out
}

/// The places a display stands in (#564): on its own, and in a list item,
/// a grid cell, a question, a part, a figure and a footnote.
const PLACES: &[&str] = &[
    "Before.\n\n$ a = \"ZTOP\" + 42 $\n\nAfter.\n",
    "Before.\n\n- An item.\n\n  $ a = \"ZTOP\" + 42 $\n\nAfter.\n",
    "Before.\n\n#grid(column-tracks: (auto, auto))[\n  | One | $ a = \"ZTOP\" + 42 $ |\n]\n\nAfter.\n",
    "Before.\n\n#question[\n  Stem.\n\n  $ a = \"ZTOP\" + 42 $\n]\n\nAfter.\n",
    "Before.\n\n#question[\n  Stem.\n\n  #part(marks: 1)[\n    Find it.\n\n    $ a = \"ZTOP\" + 42 $\n  ]\n]\n\nAfter.\n",
    "Before.\n\n#figure[\n  $ a = \"ZTOP\" + 42 $\n][A caption]\n\nAfter.\n",
    "Before.#footnote[A note.\n\n$ a = \"ZTOP\" + 42 $\n\nEnd.]\n\nAfter.\n",
];

#[test]
fn a_formula_left_out_is_not_drawn() {
    // SPEC §6.3, §6.4: `hidden` and `space` on the formula itself
    // leave it out of the paper, its glyphs and its alternate description,
    // wherever it stands; an inline formula is left out with a warning.
    for display in ["space", "hidden"] {
        for main in PLACES.iter().copied().chain([
            // Inline.
            "Before $a = \"ZTOP\" + 42$ after.\n",
        ]) {
            let world = formulas(&format!("math {{ display: {display}; }}"), main);
            assert!(
                drawn(&world, "markscheme").contains("ZTOP"),
                "{display}: {main:?}: {}",
                drawn(&world, "markscheme")
            );
            let exam = drawn(&world, "exam");
            assert!(!exam.contains("ZTOP"), "{display}: {main:?}: {exam}");
            assert!(
                exam.to_lowercase().contains("after"),
                "{display}: {main:?}: {exam}"
            );
            let found = leaks(&world, "exam");
            assert_eq!(
                codes(&found),
                Vec::<&str>::new(),
                "{display}: {main:?}: {found:?}"
            );
            assert_eq!(leaks(&world, "markscheme"), []);
        }
    }
}

#[test]
fn a_placeholder_formula_with_a_marker_is_no_leak() {
    // The marker of the item or question the formula starts is drawn in
    // the formula's box, from the item's node, which the exam shows.
    for main in ["+ $ x = 2 $\n+ Two.\n", "#question[\n  $ x = 2 $\n]\n"] {
        let world = formulas("math { display: placeholder(\"[formula]\"); }", main);
        let exam = drawn(&world, "exam");
        assert!(exam.contains("[formula]"), "{main:?}: {exam}");
        assert_eq!(leaks(&world, "exam"), [], "{main:?}: {exam}");
    }
}

#[test]
fn a_field_only_another_variant_gives_empties_nothing() {
    // The mark scheme describes the image; the exam shows it undescribed.
    let mut world = world(
        "Before.\n\n#image(\"wave.svg\", ..if variant == \"markscheme\" \
         { (alt: \"A wave\") } else { (:) })\n\nAfter.\n",
    );
    world
        .set_file(
            "wave.svg",
            b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"20\" height=\"10\">\
              <rect width=\"20\" height=\"10\"/></svg>"
                .to_vec(),
        )
        .unwrap();
    assert_eq!(codes(&leaks(&world, "exam")), Vec::<&str>::new());
}

/// A paper written with the exam component, whose answers repeat what
/// the exam shows with generated text (#570).
fn generated(main: &str) -> World {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world.set_source("paper.fsty", "").unwrap();
    world.set_source("main.fol", main).unwrap();
    world
}

#[test]
fn an_answer_restating_a_stem_with_a_reference_is_no_leak() {
    // The stems' references are set as "Equation 1" and "Question 1",
    // which the answers write out.
    let world = generated(
        "$ s = 1/2 g t^2 $ <eq:fall>\n\n\
         #question(marks: 2)[Use @eq:fall to find the time taken for the ball to land.\n  \
         #answer(lines: 3)[Use Equation 1 to find the time taken, 2.0 s.]] <q:one>\n\n\
         #question(marks: 2)[Explain your answer to @q:one in terms of energy.\n  \
         #answer(lines: 3)[The answer to Question 1 in terms of energy is that it is conserved.]]\n",
    );
    assert_eq!(leaks(&world, "exam"), []);
    assert_eq!(leaks(&world, "markscheme"), []);
}

#[test]
fn a_note_repeating_a_template_is_no_leak() {
    // The mark scheme's box closes with "(Total for Question 1: 3 marks)".
    let world = generated(
        "#question(marks: 3)[State Newton's first law.\n  \
         #answer(lines: 3)[A body stays at rest or moves uniformly unless a force acts.\n    \
         #markscheme-note[Total for Question 1: 3 marks only if all correct.]]]\n",
    );
    let exam = leaks(&world, "exam");
    assert_eq!(exam, [], "{exam:?}");
}

#[test]
fn an_answer_restating_a_reference_to_a_part_is_no_leak() {
    // A part's reference is set as "Part a"; the answer writes it out,
    // and the stem's own words around it.
    let world = generated(
        "#question[\n  #part(marks: 1)[State the law.\n    \
         #answer(lines: 2)[Energy is conserved in every process.]] <p:law>\n]\n\n\
         #question(marks: 2)[Explain your answer to @p:law in terms of energy.\n  \
         #answer(lines: 3)[The answer to Part a in terms of energy is that it is conserved.]]\n",
    );
    let exam = drawn(&world, "exam");
    assert!(exam.contains("Part\u{a0}a"), "{exam}");
    assert_eq!(leaks(&world, "exam"), []);
}

/// A number a script shows that a placeholder replaces (#655, SPEC §6.3)
/// shows the placeholder's text on the page and in every reading of it:
/// the document's title, a reference's supplement and an outline entry.
/// `hidden`, which leaves an inline element out whole (with a warning,
/// SPEC §6.3), shows nothing. The written file holds none of the number's digits, and
/// the leak check reports nothing.
#[test]
fn a_script_number_a_placeholder_replaces_shows_none_of_its_digits() {
    for display in ["placeholder(\"[n]\")", "hidden"] {
        let mut world = World::new(MANIFEST).unwrap();
        world.set_office_mode(folio::OfficeMode::MatchPdf);
        world
            .set_source(
                "paper.fsty",
                &format!(
                    "heading {{ numbering: \"1\"; }}\n\
                     script-number {{ display: {display}; }}\n\
                     @variant markscheme {{ script-number {{ display: auto; }} }}\n"
                ),
            )
            .unwrap();
        world
            .set_source(
                "main.fol",
                "#doc(title: [Paper #(7319)])\n\n#outline(heading)\n\n\
                 = Part #(8462) <part>\n\n\
                 The answer is #(5937) units, as @part[Part #(2648)] says.\n",
            )
            .unwrap();
        let written = |variant: &str| {
            let variant = Name::new(variant).unwrap();
            let compiled = folio::compile(&world, Target::Pdf, Some(&variant)).unwrap();
            let bytes = compiled.output.clone().expect("the build writes a file");
            let text = folio_pdf::extract_text(&bytes).expect("the file is read back");
            let mut all = text.pages.join("\n");
            for string in &text.strings {
                all.push('\n');
                all.push_str(string);
            }
            all
        };
        let numbers = ["7319", "8462", "5937", "2648"];
        let exam = written("exam");
        for number in numbers {
            assert!(
                !exam.contains(number),
                "{display}: {number} in the exam: {exam}"
            );
        }
        assert_eq!(
            exam.contains("[n]"),
            display != "hidden",
            "{display}: {exam}"
        );
        let markscheme = written("markscheme");
        for number in numbers {
            assert!(
                markscheme.contains(number),
                "{display}: {number} not in the mark scheme: {markscheme}"
            );
        }
        assert_eq!(leaks(&world, "exam"), [], "{display}");
        assert_eq!(leaks(&world, "markscheme"), [], "{display}");
    }
}

#[test]
fn hidden_text_with_no_node_is_searched_beside_a_placeholder() {
    // #631: the exam shows a placeholder, whose text has no node, and its
    // stem's text is joined with `+`, which records none either; the mark
    // scheme's stem holds the answer the same way.
    let mut world = World::new(MANIFEST).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world
        .set_source(
            "paper.fsty",
            "figure.answer { display: placeholder(\"[answer]\"); }\n\
             @variant markscheme { figure.answer { display: block; } }\n",
        )
        .unwrap();
    world
        .set_source(
            "main.fol",
            &format!(
                "#doc(title: [Forces], subject: \"{ANSWER}\")\n\n\
                 #figure(if variant == \"markscheme\" {{ \"{ANSWER}\" + [.] }} else {{ \"A ball is dropped from rest.\" + [] }})\n\n\
                 #figure(class: \"answer\")[Nine.]\n"
            ),
        )
        .unwrap();
    let found = leaks(&world, "exam");
    assert_eq!(codes(&found), [LEAK_TEXT], "{found:?}");
    // At the element whose content holds it, as the text has no node.
    let main = world.source("main.fol").unwrap();
    let location = folio::diag::resolve(&world, &found[0]).location;
    let location = location.unwrap_or_else(|| panic!("{:?}", found[0]));
    assert!(
        main.text()[location.bytes.clone()].starts_with("figure(if"),
        "{location:?}"
    );
    assert_eq!(leaks(&world, "markscheme"), []);
}

#[test]
fn hidden_text_with_no_node_is_searched_when_the_variant_shows_none() {
    // #631: the exam shows no text without a node; the mark scheme's
    // emphasis, its text joined with `+`, holds the answer inside a
    // paragraph and an element that both variants show.
    let world = world(&format!(
        "#doc(title: [Forces], subject: \"{ANSWER}\")\n\n\
         A ball is dropped from rest. #strong(if variant == \"markscheme\" {{ \"{ANSWER}\" + [.] }} else {{ [Find its speed.] }})\n"
    ));
    let found = leaks(&world, "exam");
    assert_eq!(codes(&found), [LEAK_TEXT], "{found:?}");
    assert_eq!(leaks(&world, "markscheme"), []);
}

#[test]
fn leaked_text_is_reported_at_the_words_it_quotes() {
    // #548: the subject shares six words with a note inside an answer that
    // starts with a formula; the error points at the note's text, not at
    // the start of the answer.
    let world = generated(
        "#doc(title: [Free fall], subject: \"Topic 3: the equations of uniformly accelerated motion\")\n\n\
         #question(marks: 2)[\n\
         \x20 A ball falls from rest through 20 m. Find its speed when it lands.\n\
         \x20 #answer(lines: 3)[\n\
         \x20   $v = sqrt(2 g s) = 20$ m/s #mark(\"M1\") #mark(\"A1\")\n\
         \x20   #markscheme-note[Award the marks only for working that uses the equations of uniformly accelerated motion.]\n\
         \x20 ]\n\
         ]\n",
    );
    let found = leaks(&world, "exam");
    assert_eq!(codes(&found), [LEAK_TEXT], "{found:?}");
    assert!(
        found[0]
            .message
            .contains("the equations of uniformly accelerated"),
        "{found:?}"
    );
    let main = world.source("main.fol").unwrap();
    let location = folio::diag::resolve(&world, &found[0]).location.unwrap();
    let at = &main.text()[location.bytes.clone()];
    // #678: narrowed to the words it quotes.
    assert_eq!(
        at, "the equations of uniformly accelerated motion",
        "{location:?}"
    );
    assert_eq!(location.start.line, 7, "{location:?}");
    // The note is inside the answer that hides it: nothing else to name.
    assert!(found[0].related.is_empty(), "{found:?}");
    assert_eq!(leaks(&world, "markscheme"), []);
}

/// The text an error quotes in `main.fol`, and the text of its related
/// spans.
fn quoted_at(world: &World, found: &Diagnostic) -> (String, Vec<String>) {
    let main = world.source("main.fol").unwrap();
    let resolved = folio::diag::resolve(world, found);
    let text = |l: &folio::diag::Location| main.text()[l.bytes.clone()].to_string();
    let at = text(resolved.location.as_ref().unwrap());
    let related = resolved.related.iter().map(|r| text(&r.location)).collect();
    (at, related)
}

#[test]
fn leaked_text_shared_by_instances_names_the_instance_that_hides_it() {
    // #678: the working is written once, in a `#let`, and the answer that
    // the exam hides uses it; the error is at the words in the `#let`, and
    // names the answer.
    let world = world(&format!(
        "#doc(title: [Forces], subject: \"{ANSWER}\")\n\n\
         #let working = [{ANSWER}.]\n\n\
         A ball is dropped from rest.\n\n\
         #figure(class: \"answer\")[#working]\n"
    ));
    let found = leaks(&world, "exam");
    assert_eq!(codes(&found), [LEAK_TEXT], "{found:?}");
    let (at, related) = quoted_at(&world, &found[0]);
    assert_eq!(at, ANSWER);
    assert_eq!(related.len(), 1, "{found:?}");
    assert!(
        related[0].starts_with("figure(class: \"answer\")"),
        "{related:?}"
    );
}

#[test]
fn leaked_text_is_placed_at_its_first_letter() {
    // #678: the quote's first word is `(the`, whose bracket is text of its
    // own; the error is at the emphasis's text, where the letters start.
    let world = world(
        "#doc(title: [Forces], subject: \"the speed is nineteen point six metres\")\n\n\
         A ball is dropped from rest.\n\n\
         #figure(class: \"answer\")[Hence (_the speed is nineteen point six metres_) per second.]\n",
    );
    let found = leaks(&world, "exam");
    assert_eq!(codes(&found), [LEAK_TEXT], "{found:?}");
    let (at, related) = quoted_at(&world, &found[0]);
    assert_eq!(at, "the speed is nineteen point six metres", "{found:?}");
    assert!(related.is_empty(), "{related:?}");
}

#[test]
fn an_allowed_phrase_covers_a_match_that_starts_one_letter_early() {
    // #549, D-549-1: the subject's `physics` and the note's `uses` end in
    // the same letter before the allowed phrase.
    let main = "#doc(title: [Free fall], subject: \"Year 12 physics: the equations of uniformly accelerated motion\")\n\n\
                #question(marks: 2)[\n\
                \x20 A ball falls from rest through 20 m. Find its speed when it lands.\n\
                \x20 #answer(lines: 3)[\n\
                \x20   $v = sqrt(2 g s) = 20$ m/s #mark(\"M1\") #mark(\"A1\")\n\
                \x20   #markscheme-note[Award the marks only for working that uses the equations of uniformly accelerated motion.]\n\
                \x20 ]\n\
                ]\n";
    let with = |allow: &str| {
        let manifest = format!("{MANIFEST}\n[leaks]\nallow = [{allow}]\n");
        let mut world = World::new(&manifest).unwrap();
        world.set_office_mode(folio::OfficeMode::MatchPdf);
        world.set_source("paper.fsty", "").unwrap();
        world.set_source("main.fol", main).unwrap();
        world
    };
    let allowed = with("\"the equations of uniformly accelerated motion\"");
    assert_eq!(leaks(&allowed, "exam"), []);
    // Without it, the error quotes the words the phrase covers.
    let found = leaks(&with(""), "exam");
    assert_eq!(codes(&found), [LEAK_TEXT], "{found:?}");
    assert!(
        found[0]
            .message
            .contains("\u{201c}the equations of uniformly accelerated"),
        "{found:?}"
    );
}

#[test]
fn leaked_text_whose_source_is_not_its_text_is_at_its_node_whole() {
    // #678: a string literal with an escape is not its text as written,
    // so the error underlines the literal whole.
    let world = world(
        "#doc(title: [Forces], subject: \"the speed is nineteen point six metres\")\n\n\
         A ball is dropped from rest.\n\n\
         #figure(class: \"answer\")[#\"So the speed is nineteen point six \\u{6d}etres\"]\n",
    );
    let found = leaks(&world, "exam");
    assert_eq!(codes(&found), [LEAK_TEXT], "{found:?}");
    let (at, _) = quoted_at(&world, &found[0]);
    assert_eq!(
        at, "\"So the speed is nineteen point six \\u{6d}etres\"",
        "{found:?}"
    );
}

#[test]
fn an_answer_a_helper_makes_is_not_named() {
    // #678: the figure is made in a closure, the same for every answer it
    // makes; the text is where the helper is called, and nothing else is
    // named.
    let world = world(&format!(
        "#doc(title: [Forces], subject: \"{ANSWER}\")\n\n\
         #let ans(body) = figure(class: \"answer\", body)\n\n\
         A ball is dropped from rest.\n\n\
         #ans[{ANSWER}.]\n"
    ));
    let found = leaks(&world, "exam");
    assert_eq!(codes(&found), [LEAK_TEXT], "{found:?}");
    let (at, related) = quoted_at(&world, &found[0]);
    assert_eq!(at, ANSWER);
    assert!(related.is_empty(), "{related:?}");
}

/// Whether `haystack` holds `needle`.
fn holds(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|w| w == needle.as_bytes())
}

#[test]
fn the_label_of_an_answer_shown_as_answer_space_is_not_written() {
    // #606, D-606-1: the exam shows the answer as answer space; its
    // label's name reaches no output, and a reference to it keeps its text
    // but links nowhere. The mark scheme shows it, with its destination.
    let mut world = World::new(MANIFEST).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world
        .set_source(
            "paper.fsty",
            "figure { numbering: \"1\"; }\n\
             figure.answer { display: space; }\n\
             @variant markscheme { figure.answer { display: block; } }\n",
        )
        .unwrap();
    world
        .set_source(
            "main.fol",
            "Write your answer in the space of @ans:zlabelsecret.\n\n\
             #figure(class: \"answer\", caption: [Answer])[Forty-two.] <ans:zlabelsecret>\n",
        )
        .unwrap();
    let compile = |variant: &str| {
        folio::compile(&world, Target::Pdf, Some(&Name::new(variant).unwrap())).unwrap()
    };
    let exam = compile("exam");
    assert!(!exam.has_errors(), "{:?}", exam.diagnostics);
    assert!(!holds(exam.output.as_ref().unwrap(), "zlabelsecret"));
    assert_eq!(leaks(&world, "exam"), []);
    let reference = folio::resolve(&world, Target::Pdf, Some(&Name::new("exam").unwrap()))
        .unwrap()
        .unwrap()
        .references[0]
        .text
        .clone();
    assert_eq!(reference, "Figure\u{a0}1");
    let scheme = compile("markscheme");
    assert!(holds(scheme.output.as_ref().unwrap(), "zlabelsecret"));

    // A part shown as answer space hides its element's label too.
    world
        .set_source(
            "paper.fsty",
            "figure { numbering: \"1\"; }\n\
             figure.answer > caption { display: space; }\n\
             @variant markscheme { figure.answer > caption { display: block; } }\n",
        )
        .unwrap();
    let exam = folio::compile(&world, Target::Pdf, Some(&Name::new("exam").unwrap())).unwrap();
    assert!(!exam.has_errors(), "{:?}", exam.diagnostics);
    assert!(!holds(exam.output.as_ref().unwrap(), "zlabelsecret"));
    assert_eq!(leaks(&world, "exam"), []);
}

#[test]
fn both_copies_of_a_swapped_drawing_are_checked() {
    // #1293: a drawing restyled on a step is two pictures on one slide,
    // each checked; neither shows the answer the exam hides.
    let mut world = world(&format!(
        "#doc(title: [Forces])\n\n#slide[\n= Question one\n\n\
         #draw(unit: 1cm, alt: \"A force.\")[#arrow((0, 0), (3, 0), class: \"force\")]\n\n\
         #uncover(\"2-\")[The force turns red.]\n\n#figure(class: \"answer\")[{ANSWER}.]\n]\n"
    ));
    world
        .set_source(
            "paper.fsty",
            &format!("{STYLE}arrow.force:step(2-) {{ stroke-color: #c0392b; }}\n"),
        )
        .unwrap();
    for variant in ["exam", "markscheme"] {
        let name = Name::new(variant).unwrap();
        let found = folio::check_leaks(&world, Target::Pptx, Some(&name), None).unwrap();
        assert!(found.is_empty(), "{variant}: {found:?}");
        // The steps are one slide with both pictures.
        let compiled = folio::compile(&world, Target::Pptx, Some(&name)).unwrap();
        let bytes = compiled.output.expect("a PPTX build writes a file");
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes.to_vec())).unwrap();
        assert!(
            archive.by_name("ppt/slides/slide2.xml").is_err(),
            "{variant}"
        );
        let mut slide = String::new();
        std::io::Read::read_to_string(
            &mut archive.by_name("ppt/slides/slide1.xml").unwrap(),
            &mut slide,
        )
        .unwrap();
        assert_eq!(slide.matches("<p:pic>").count(), 2, "{variant}");
    }
}
