//! Lists of instances with a body (SPEC §4.5, D-1328-1):
//! `#list-of(question)[..]` sets its body once for each instance the
//! variant shows; in a grid's body, the pipe rows in it are the grid's.

use folio::{Name, Severity, Target, World};

use super::support;

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
    compiler = \"0.0.0\"\nlang = \"en\"\nstyles = [\"main.fsty\"]\n\n\
    [components]\nexam = {}\n\n\
    [variants.exam]\ntargets = [\"pdf\", \"docx\", \"pptx\"]\n\n\
    [variants.markscheme]\ntargets = [\"pdf\", \"docx\"]\n\n\
    [numbering-groups.paper]\nvariants = [\"exam\", \"markscheme\"]\nshared-counters = [\"question\"]\n";

const STYLE: &str = "exam.question { numbering: \"1\"; }\n\
    .scheme-only { display: none; }\n\
    @variant markscheme { .scheme-only { display: auto; } }\n";

fn world_with(manifest: &str, text: &str) -> World {
    support::world(manifest, &[("main.fsty", STYLE), ("main.fol", text)])
}

fn world(text: &str) -> World {
    world_with(MANIFEST, text)
}

fn paragraphs(world: &World, target: Target, variant: &str) -> Vec<String> {
    folio::text(world, target, Some(&Name::new(variant).unwrap()))
        .unwrap()
        .unwrap()
        .paragraphs
        .iter()
        .map(|p| p.shaped.text().replace('\u{a0}', "~"))
        .collect()
}

fn diagnostics(world: &World, target: Target, variant: &str) -> Vec<(Severity, String)> {
    folio::compile(world, target, Some(&Name::new(variant).unwrap()))
        .unwrap()
        .diagnostics
        .iter()
        .filter(|d| d.code.as_deref() != Some("underfull-line"))
        .map(|d| (d.severity, d.message.to_string()))
        .collect()
}

/// A marks grid, and three questions of which the exam hides the second.
const GRID: &str = "\
#grid(column-tracks: (12mm, 1fr, 1fr))[
  | Q | Marks | Awarded |
  |---|---|---|
  #list-of(question)[
    | #counter() | #field(\"total\") | |
  ]
  | Total | #exam.total-marks() | |
]

#question(marks: 3)[A ball is thrown.]

#question(marks: 4, class: \"scheme-only\")[A bonus question.]

#question[
  #part(marks: 2)[Why?]
  #part(marks: 1)[When?]
]
";

/// The rows are the grid's own, one per question the variant shows, with
/// the numbers and totals of the numbering group.
#[test]
fn a_marks_grid_has_a_row_per_question_shown() {
    let world = world(GRID);
    let exam = paragraphs(&world, Target::Pdf, "exam");
    assert_eq!(
        &exam[..9],
        ["Q", "Marks", "Awarded", "1", "3", "3", "3", "Total", "10"],
        "{exam:?}"
    );
    let scheme = paragraphs(&world, Target::Pdf, "markscheme");
    assert_eq!(
        &scheme[..9],
        ["Q", "Marks", "Awarded", "1", "3", "2", "4", "3", "3"],
        "{scheme:?}"
    );
    for variant in ["exam", "markscheme"] {
        assert_eq!(diagnostics(&world, Target::Pdf, variant), []);
        assert_eq!(diagnostics(&world, Target::Docx, variant), []);
    }
}

/// Outside a grid, each entry is the list's body: a paragraph, or items.
#[test]
fn a_body_of_a_paragraph_is_set_for_each_instance() {
    let world = world(
        "#list-of(question)[#term() #counter(): #field(\"marks\") marks]\n\n\
         #question(marks: 3)[A ball.]\n\n#question(marks: 5)[A car.]\n",
    );
    let found = paragraphs(&world, Target::Pdf, "exam");
    assert_eq!(
        &found[..2],
        ["Question 1: 3 marks", "Question 2: 5 marks"],
        "{found:?}"
    );
    assert_eq!(diagnostics(&world, Target::Pdf, "exam"), []);
}

/// D-2257-1: `field(..)` gives a number the word that agrees with it, and
/// shows nothing for a question without the field.
#[test]
fn a_field_takes_the_word_that_agrees_with_its_number() {
    let world = world(
        "#list-of(question)[#counter(): #field(\"marks\", one: \"point\", many: \"points\").]\n\n\
         #question(marks: 1)[A.]\n\n#question(marks: 3)[B.]\n\n\
         #question(marks: 0.5)[C.]\n\n#question(marks: 1.0)[D.]\n\n#question[E.]\n",
    );
    let found = paragraphs(&world, Target::Pdf, "exam");
    assert_eq!(
        &found[..5],
        [
            "1: 1~point.",
            "2: 3~points.",
            "3: 0.5~points.",
            "4: 1~point.",
            "5: ."
        ],
        "{found:?}"
    );
    assert_eq!(diagnostics(&world, Target::Pdf, "exam"), []);
}

/// In Polish, 2 to 4 take `few`, but 12 to 14 do not; the key of a word of
/// the element's component is that word in the language of the text.
#[test]
fn the_word_of_a_field_follows_the_language() {
    let polish = |body: &str, marks: &[u32]| {
        let questions: String = marks
            .iter()
            .map(|n| format!("#question(marks: {n})[A.]\n\n"))
            .collect();
        let world = world_with(
            &MANIFEST.replace("lang = \"en\"", "lang = \"pl\""),
            &format!("#list-of(question)[{body}]\n\n{questions}"),
        );
        assert_eq!(diagnostics(&world, Target::Pdf, "exam"), []);
        let mut found = paragraphs(&world, Target::Pdf, "exam");
        found.truncate(marks.len());
        found
    };
    let forms = "#field(\"marks\", one: \"punkt\", few: \"punkty\", many: \"punktów\")";
    assert_eq!(
        polish(forms, &[0, 1, 2, 4, 5, 12, 21, 22]),
        [
            "0~punktów",
            "1~punkt",
            "2~punkty",
            "4~punkty",
            "5~punktów",
            "12~punktów",
            "21~punktów",
            "22~punkty"
        ]
    );
    for body in [
        "#field(\"marks\", one: \"mark\", many: \"marks\")",
        "#field(\"marks\", one: \"exam.mark\", many: \"exam.marks\")",
    ] {
        assert_eq!(polish(body, &[1, 3]), ["1~pkt", "3~pkt"]);
    }
    // A word of the core's is no key here.
    let core = "#field(\"marks\", one: \"page\", many: \"pages\")";
    assert_eq!(polish(core, &[1, 3]), ["1~page", "3~pages"]);
}

/// One form alone is an error, and a word for a field that is no number a
/// warning.
#[test]
fn a_word_a_field_cannot_take_is_reported() {
    let found = |body: &str| {
        let text = format!(
            "#element task(level: str) {{\n  kind: block\n  body: blocks\n}}\n\n#list-of(task)[{body}]\n\n\
             #task(level: \"hard\")[A.]\n"
        );
        diagnostics(&world(&text), Target::Pdf, "exam")
    };
    let half = found("#field(\"level\", one: \"mark\")");
    assert_eq!(half.len(), 1, "{half:?}");
    assert_eq!(half[0].0, Severity::Error);
    assert!(half[0].1.contains("both `one` and `many`"), "{half:?}");
    let text = found("#field(\"level\", one: \"mark\", many: \"marks\")");
    assert_eq!(text.len(), 1, "{text:?}");
    assert_eq!(text[0].0, Severity::Warning);
    assert!(text[0].1.contains("is no number"), "{text:?}");
    let content = found("#field(\"body\", one: \"mark\", many: \"marks\")");
    assert_eq!(content.len(), 1, "{content:?}");
    assert!(content[0].1.contains("is no number"), "{content:?}");
}

/// A content field shows its text and formulas, as a title does.
#[test]
fn a_field_of_content_shows_its_text_and_formulas() {
    let world = world(
        "#list-of(figure)[+ #field(\"caption\")]\n\n\
         #figure(caption: [The force $F = m a$ *here*.])[A.]\n\n\
         #figure(caption: [Second.])[B.]\n",
    );
    let found = paragraphs(&world, Target::Pdf, "exam");
    assert!(found[0].contains("The force \u{fffc}"), "{found:?}");
    assert!(found[0].ends_with(" here."), "{found:?}");
    assert!(found[1].contains("Second."), "{found:?}");
    assert_eq!(diagnostics(&world, Target::Pdf, "exam"), []);
}

/// What a variant hides inside a field shows nothing in it, and passes
/// the leak check.
#[test]
fn hidden_content_of_a_field_stays_hidden() {
    let manifest = format!("{MANIFEST}\n[leaks]\ncheck = true\n");
    let world = world_with(
        &manifest,
        "#list-of(figure)[#field(\"caption\")]\n\n\
         #figure(caption: [Shown #in-variant(\"markscheme\")[the secret answer is forty-two \
         metres per second].])[A.]\n",
    );
    let found = paragraphs(&world, Target::Pdf, "exam");
    assert!(!found[0].contains("secret"), "{found:?}");
    assert!(paragraphs(&world, Target::Pdf, "markscheme")[0].contains("secret"));
    assert_eq!(diagnostics(&world, Target::Pdf, "exam"), []);
}

/// Instances whose space is kept, as answer space is, are not shown, so
/// they have no entry.
#[test]
fn an_element_shown_as_space_has_no_entry() {
    let mut world = world(GRID);
    world
        .set_source(
            "main.fsty",
            &STYLE.replace("display: none", "display: hidden"),
        )
        .unwrap();
    let exam = paragraphs(&world, Target::Pdf, "exam");
    assert_eq!(&exam[3..8], ["1", "3", "3", "3", "Total"], "{exam:?}");
}

/// An empty list makes no rows, and leaves the rest of the grid.
#[test]
fn a_list_of_nothing_makes_no_rows() {
    let world = world(
        "#grid(column-tracks: 2)[\n| a | b |\n#list-of(question)[\n| x | y |\n]\n| c | d |\n]\n",
    );
    assert_eq!(
        paragraphs(&world, Target::Pdf, "exam"),
        ["a", "b", "c", "d"]
    );
    assert_eq!(diagnostics(&world, Target::Pdf, "exam"), []);
}

/// An entry's body may hold loops, conditions and functions of the file.
#[test]
fn functions_and_applied_lists_make_entries() {
    let world = world(
        "#let row(n) = [*#n*]\n#let qs = list-of.with(question)\n\
         #grid(column-tracks: 2)[\n  #qs[\n| #row(counter()) | #field(\"marks\") |\n]\n]\n\n\
         #question(marks: 3)[A ball.]\n",
    );
    let found = paragraphs(&world, Target::Pdf, "exam");
    assert_eq!(&found[..2], ["1", "3"], "{found:?}");
    assert_eq!(diagnostics(&world, Target::Pdf, "exam"), []);
}

/// A field the element does not have is a warning; a list in a list is an
/// error, as are the entries' functions outside one.
#[test]
fn slips_are_reported() {
    let found = |text: &str| {
        let text = format!("{text}\n\n#question(marks: 3)[A.]\n\n#question(marks: 3)[B.]\n");
        diagnostics(&world(&text), Target::Pdf, "exam")
    };
    let list = found("#list-of(question)[#field(\"mark\")]");
    assert_eq!(list.len(), 1, "{list:?}");
    assert_eq!(list[0].0, Severity::Warning);
    assert!(list[0].1.contains("has no field `mark`"), "{list:?}");
    let nested = found("#list-of(question)[#list-of(part)[a]]");
    assert_eq!(nested.len(), 1, "{nested:?}");
    assert_eq!(nested[0].0, Severity::Error);
    assert!(nested[0].1.contains("cannot hold another"), "{nested:?}");
    let outside = found("#counter()");
    assert_eq!(outside[0].0, Severity::Error);
}

fn children(element: &folio::eval::Element) -> Vec<&folio::eval::Element> {
    match element.field("body") {
        Some(folio::eval::Value::Content(content)) => content
            .nodes()
            .iter()
            .filter_map(|node| match node {
                folio::eval::Node::Element(element) => Some(element),
                _ => None,
            })
            .collect(),
        other => panic!("{other:?}"),
    }
}

/// Entries keep their identity when an instance is added before theirs.
#[test]
fn an_entry_keeps_its_location() {
    let text = "#list-of(question)[#counter()]\n\n#question(marks: 3)[A.]\n";
    let mut world = world(text);
    let entry = |world: &World| {
        let doc = folio::document(world, Some(&Name::new("exam").unwrap()))
            .unwrap()
            .unwrap();
        let list = children(&doc.root)[0];
        children(list)
            .iter()
            .map(|e| e.location)
            .collect::<Vec<_>>()
    };
    let before = entry(&world);
    assert_eq!(before.len(), 1);
    world
        .set_source(
            "main.fol",
            "#list-of(question)[#counter()]\n\n#question[New.]\n\n#question(marks: 3)[A.]\n",
        )
        .unwrap();
    let after = entry(&world);
    assert_eq!(after.len(), 2);
    assert_eq!(after[1], before[0]);
}

/// The list reads the build it stands in: PowerPoint writes the rows too.
#[test]
fn a_slide_shows_the_list() {
    let world = world(
        "#slide[\n= Marks\n\n#grid(column-tracks: 2)[\n  #list-of(question)[\n| #counter() | \
         #field(\"marks\") |\n]\n]\n]\n\n#slide[\n#question(marks: 7)[A ball.]\n]\n",
    );
    let found = paragraphs(&world, Target::Pptx, "exam");
    assert_eq!(&found[1..3], ["1", "7"], "{found:?}");
    assert!(
        diagnostics(&world, Target::Pptx, "exam")
            .iter()
            .all(|(severity, _)| *severity != Severity::Error)
    );
}

/// Outside a group, a computed field counts what the variant hides, as the
/// question's own total does.
#[test]
fn a_computed_field_is_the_one_the_element_shows() {
    let manifest = MANIFEST.split("[numbering-groups").next().unwrap();
    let world = world_with(
        manifest,
        "#list-of(question)[#field(\"total\")]\n\n\
         #question[\n#part(marks: 2)[A.]\n#part(marks: 1, class: \"scheme-only\")[B.]\n]\n",
    );
    let found = paragraphs(&world, Target::Pdf, "exam");
    assert_eq!(found[0], "3", "{found:?}");
    assert!(
        found.contains(&"(Total for Question 1: 3 marks)".to_owned()),
        "{found:?}"
    );
}

/// The entries' functions are defined in the body only, so a list's
/// target may have one of their names.
#[test]
fn an_element_may_be_named_as_an_entrys_function() {
    let world = world(
        "#element term(word: str) { kind: block }\n\n#list-of(term)[#field(\"word\")]\n\n\
         #term(word: \"ohm\")[Unit.]\n",
    );
    assert_eq!(paragraphs(&world, Target::Pdf, "exam")[0], "ohm");
}

/// A heading an entry makes is listed with what it shows.
#[test]
fn an_outline_lists_the_headings_of_entries() {
    let world = world(
        "#outline(heading)\n\n#list-of(question)[= #term() #counter()]\n\n\
         #question(marks: 3)[A.]\n",
    );
    let found = paragraphs(&world, Target::Pdf, "exam");
    assert_eq!(&found[..2], ["Question 1, 1", "Question 1"], "{found:?}");
}

/// What pages decide is written again as they are known: page-number
/// references in a field, and footnotes numbered per page.
#[test]
fn values_follow_the_pages() {
    let mut world = world(
        "#list-of(figure)[#field(\"caption\")]\n\n#list-of(footnote)[Note #counter()]\n\n\
         A#footnote[One.] b#footnote[Two.].\n\n\
         #figure(caption: [See #ref(<sec>, form: \"page\")])[A.]\n\n\
         #heading(class: \"new\")[Next] <sec>\n\nC#footnote[Three.].\n",
    );
    world
        .set_source(
            "main.fsty",
            &format!(
                "{STYLE}page {{ counter-reset: footnote; }}\n\
                 .new {{ break-before: page; }}\n"
            ),
        )
        .unwrap();
    let text = paragraphs(&world, Target::Pdf, "exam");
    assert_eq!(
        &text[..4],
        ["See page~2", "Note 1", "Note 2", "Note 1"],
        "{text:?}"
    );
}

/// An edit that changes only which content a list's entries show, their
/// text the same until the pages are known, gives the entries the pages of
/// that content, as a fresh world does.
#[test]
fn an_entry_follows_the_references_of_what_it_shows() {
    let text = |field: &str| {
        format!(
            "#let f = \"{field}\"\n\n#list-of(figure)[#field(f)]\n\n\
             #figure(caption: [See #ref(<a>, form: \"page\").])[See #ref(<b>, form: \"page\").]\n\n\
             = One <a>\n\n#section(class: \"next\")[= Two <b>]\n"
        )
    };
    let shown = |world: &World| paragraphs(world, Target::Pdf, "exam")[0].clone();
    let build = |field: &str| {
        let mut world = world(&text(field));
        world
            .set_source(
                "main.fsty",
                &format!("{STYLE}.next {{ break-before: page; }}\n"),
            )
            .unwrap();
        world
    };
    let mut world = build("caption");
    let before = shown(&world);
    world.set_source("main.fol", &text("body")).unwrap();
    let after = shown(&world);
    assert_ne!(before, after);
    assert_eq!(after, shown(&build("body")));
}

/// The entries of outlines and lists count together, by their text, and
/// too much of it is one error, with nothing listed (#1803, D-1803-1).
#[test]
fn the_entries_of_a_document_are_limited_by_their_text() {
    let message = "the entries of the document's outlines, lists and collections hold more than \
                   16 MiB";
    // Without a numbering group, whose leak check would look for the text
    // of the hidden list.
    let (manifest, _) = MANIFEST.split_once("[numbering-groups").unwrap();
    let long = "#let s = \"xy z\" * 4000\n= T #s\n\n";
    let question = "#exam.question[#s]\n\n";
    for (name, text) in [
        (
            "outlines",
            format!("{long}#for i in range(1200) [#outline(heading)\n\n]\n"),
        ),
        (
            "a long body",
            format!(
                "{long}#for i in range(1200) [#exam.question[A.]\n\n]\n\
                 #list-of(exam.question)[Look: #s]\n"
            ),
        ),
        // Neither the list, which the exam leaves out, nor the outlines are
        // too long alone.
        (
            "lists and outlines",
            format!(
                "{long}#for i in range(600) [#exam.question[A.]\n\n]\n\
                 #list-of(exam.question, class: \"scheme-only\")[Look: #s]\n\n\
                 #for i in range(600) [#outline(heading)\n\n]\n"
            ),
        ),
        (
            "fields",
            format!(
                "{long}{question}#for i in range(1200) \
                 [#list-of(exam.question)[#field(\"body\")]\n\n]\n"
            ),
        ),
    ] {
        let world = world_with(manifest, &text);
        let mut found = diagnostics(&world, Target::Pdf, "exam");
        found.retain(|(severity, _)| *severity == Severity::Error);
        assert_eq!(found, [(Severity::Error, message.into())], "{name}");
        let shown = paragraphs(&world, Target::Pdf, "exam");
        let long = shown.iter().filter(|p| p.len() > 1000).count();
        assert!(long <= 2, "{name}: {long}");
    }
    // Many outlines of an ordinary document are not.
    let text = "= Forces\n\n#for i in range(200) [#outline(heading)\n\n]\n";
    assert_eq!(diagnostics(&world(text), Target::Pdf, "exam"), []);
}
