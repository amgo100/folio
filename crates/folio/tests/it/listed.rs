//! Lists of instances with a body (SPEC §4.5, D-1328-1):
//! `#list-of(question)[..]` sets its body once for each instance the
//! variant shows; in a grid's body, the pipe rows in it are the grid's.

use folio::{Name, Severity, Target, World};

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
    let mut world = World::new(manifest).unwrap();
    world.set_source("main.fsty", STYLE).unwrap();
    world.set_source("main.fol", text).unwrap();
    world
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
