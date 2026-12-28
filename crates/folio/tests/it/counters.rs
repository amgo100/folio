//! Counters of components' elements (SPEC §4.5, §13.1): a counter scoped to
//! elements opens a level inside each of their instances and gets its value
//! back on leaving it, so exam parts nest as 1, (a), (i), (ii), (b); and
//! `counter-reset` names a component's counter unqualified.

use ecow::EcoVec;
use folio::{Registry, Target, World};
use folio_component::{
    Body, Component, ComponentManifest, ComponentName, ContentKind, CounterDecl, Declarations,
    ElementKind, ElementSchema, LocaleString, QualifiedName, Within,
};

use super::support::{self, messages, name, references};

/// A stand-in for the exam component: questions count through the paper,
/// and parts are scoped to questions and to parts, so they nest.
struct Exam;

impl Component for Exam {
    fn manifest(&self) -> ComponentManifest {
        ComponentManifest::new(
            ComponentName::new("exam").unwrap(),
            semver::Version::new(0, 0, 0),
            [Target::Pdf],
        )
    }

    fn declarations(&self) -> Declarations {
        let mut question = ElementSchema::new(name("question"), ElementKind::Block);
        question.body = Body::Content(ContentKind::Blocks);
        question.counter = Some(CounterDecl::default());
        question.ref_key = Some(name("question"));

        let mut part = ElementSchema::new(name("part"), ElementKind::Block);
        part.body = Body::Content(ContentKind::Blocks);
        let mut counter = CounterDecl::new();
        // The component's own elements, unqualified.
        counter.scope = EcoVec::from([
            QualifiedName::new("question").unwrap(),
            QualifiedName::new("part").unwrap(),
        ]);
        part.counter = Some(counter);
        part.ref_key = Some(name("part"));

        // Restarted at each top-level heading, and scoped to questions.
        let mut note = ElementSchema::new(name("note"), ElementKind::Block);
        note.body = Body::Content(ContentKind::Blocks);
        let mut counter = CounterDecl::new();
        counter.within = Some(Within::new(
            QualifiedName::new("heading").unwrap(),
            [(name("level"), folio_component::Value::Int(1))],
        ));
        counter.scope = EcoVec::from([QualifiedName::new("question").unwrap()]);
        note.counter = Some(counter);

        let mut declarations = Declarations::new();
        declarations.elements = EcoVec::from([question, part, note]);
        declarations.locale_strings = EcoVec::from([
            LocaleString::new("en", name("question"), "Question"),
            LocaleString::new("en", name("part"), "part"),
        ]);
        declarations
    }
}

const MANIFEST: &str = "[components]\nexam = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en\"\nstyles = [\"styles/main.fsty\"]\n";

/// Questions, parts and sub-parts numbered as an exam paper numbers them.
const STYLE: &str = "question { numbering: \"1\"; }\n\
                     part { numbering: \"(a)\"; }\n\
                     part part { numbering: \"(i)\"; }\n";

fn world(style: &str, text: &str) -> World {
    let mut registry = Registry::new();
    registry.register(Exam).unwrap();
    let mut world = World::builder()
        .components(registry)
        .build(MANIFEST, None)
        .unwrap();
    world.set_source("styles/main.fsty", style).unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

/// Each numbered instance's counter and number, in document order.
fn numbers(world: &World) -> Vec<(String, String)> {
    folio::resolve(world, Target::Pdf, None)
        .unwrap()
        .unwrap()
        .numbers
        .iter()
        .filter(|n| n.counter.starts_with("exam."))
        .map(|n| {
            let number = n.number.as_deref().unwrap_or("-");
            (n.counter.to_string(), number.to_string())
        })
        .collect()
}

const PAPER: &str = "\
#question[
  A ball is thrown.

  #part[
    Find its speed.

    #part[At the top.] <top>
    #part[At the ground.] <ground>
  ]
  #part[Find its range.] <range>
]

#question[
  #part[Explain.] <explain>
]

See @ground[], @range and @explain[].
";

fn pairs(expected: &[(&str, &str)]) -> Vec<(String, String)> {
    expected
        .iter()
        .map(|(c, n)| (c.to_string(), n.to_string()))
        .collect()
}

#[test]
fn parts_nest_and_get_their_value_back_on_leaving_a_part() {
    let world = world(STYLE, PAPER);
    assert!(messages(&world).is_empty(), "{:?}", messages(&world));
    assert_eq!(
        numbers(&world),
        pairs(&[
            ("exam.question", "1"),
            ("exam.part", "(a)"),
            ("exam.part", "(i)"),
            ("exam.part", "(ii)"),
            // The sub-parts' level closed with part (a): the next part is
            // (b), not (iii).
            ("exam.part", "(b)"),
            ("exam.question", "2"),
            // A new question opens a new level.
            ("exam.part", "(a)"),
        ])
    );
    // A reference shows the part's own level.
    assert_eq!(references(&world), ["ii", "part~b", "a"]);
    assert!(messages(&world).is_empty(), "{:?}", messages(&world));
}

#[test]
fn counter_reset_names_a_components_counter_unqualified() {
    // `question` resolves to `exam.question`, the only element of that
    // name, as element names do (SPEC §3.6).
    let unqualified = world(
        &format!("{STYLE}heading {{ counter-reset: question; }}\n"),
        "#question[One.]\n\n#question[Two.]\n\n= Section B\n\n#question[Three.]\n",
    );
    assert_eq!(
        numbers(&unqualified),
        pairs(&[
            ("exam.question", "1"),
            ("exam.question", "2"),
            ("exam.question", "1"),
        ])
    );
    let messages = messages(&unqualified);
    assert!(messages.is_empty(), "{messages:?}");

    // Qualified, the same.
    let qualified = world(
        &format!("{STYLE}heading {{ counter-reset: \"exam.question\"; }}\n"),
        "#question[One.]\n\n= Section B\n\n#question[Two.]\n",
    );
    assert_eq!(
        numbers(&qualified),
        pairs(&[("exam.question", "1"), ("exam.question", "1")])
    );
}

#[test]
fn counter_reset_of_no_counter_warns() {
    let world = world(
        &format!("{STYLE}heading {{ counter-reset: answer; }}\n"),
        "= Section A\n\n#question[One.]\n",
    );
    assert_eq!(
        messages(&world),
        ["there is no counter `answer`, so `counter-reset` does not restart it"]
    );
}

#[test]
fn a_restart_within_an_element_inside_a_scope_outlasts_the_scope() {
    // Restarts go in document order: the heading inside the question
    // restarts `note`, and the note after the question counts under it.
    let world = world(
        &format!("{STYLE}heading {{ numbering: \"1\"; }}\nnote {{ numbering: \"1.1\"; }}\n"),
        "= A\n\n#note[One.]\n\n#question[\n  #note[Two.]\n\n  = B\n\n  #note[Three.]\n]\n\n#note[Four.]\n",
    );
    let notes: Vec<String> = numbers(&world)
        .into_iter()
        .filter(|(counter, _)| counter == "exam.note")
        .map(|(_, number)| number)
        .collect();
    assert_eq!(notes, ["1.1", "1.1", "2.1", "2.1"]);
}

/// #606: a numbering group that shares `footnote` while `page` restarts
/// it: per-page numbering wins, with a warning at the reset that names
/// the shared counter.
#[test]
fn a_shared_footnote_counter_restarted_per_page_is_warned_about() {
    let manifest = "[components]\nexam = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"main.fsty\"]\n\n\
                    [variants.exam]\ntargets = [\"pdf\"]\n\n\
                    [variants.markscheme]\ntargets = [\"pdf\"]\n\n\
                    [numbering-groups.paper]\nvariants = [\"exam\", \"markscheme\"]\n\
                    shared-counters = [\"footnote\"]\n";
    let with = |style: &str| {
        support::world(
            manifest,
            &[
                ("main.fsty", style),
                (
                    "main.fol",
                    "One#footnote[A note.] and two#footnote[Another.].\n",
                ),
            ],
        )
    };
    let warnings = |world: &World| -> Vec<folio::Diagnostic> {
        folio::compile(world, Target::Pdf, Some(&name("exam")))
            .unwrap()
            .diagnostics
            .iter()
            .filter(|d| d.message.contains("numbered per page"))
            .cloned()
            .collect()
    };
    let world = with("page { counter-reset: footnote; }\n");
    let found = warnings(&world);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(
        found[0].message,
        "footnotes are numbered per page, so numbering group `paper` does not share them: \
         each variant numbers them by its own pages"
    );
    assert_eq!(found[0].related.len(), 1, "{found:?}");
    assert_eq!(warnings(&with("")), []);
}

/// Every number of a build as its element shows it, in document order.
fn shown(world: &World) -> Vec<String> {
    folio::resolve(world, Target::Pdf, None)
        .unwrap()
        .unwrap()
        .numbers
        .iter()
        .map(|n| n.number.as_deref().unwrap_or("-").to_string())
        .collect()
}

/// A figure with a caption and a label.
fn figure(label: &str) -> String {
    format!("#figure(caption: [Shown.])[A drawing.] <{label}>\n\n")
}

const CHAPTERS: &str = "heading { numbering: \"1.\"; }\nfigure { numbering: \"1\"; }\n\
                        math { numbering: \"(1)\"; }\n";

/// #1007: `counters-within` restarts the counters it names at each element it
/// applies to and sets the element's number before theirs, in the number,
/// the caption and the references.
#[test]
fn figures_and_equations_count_within_chapters() {
    let style = format!("{CHAPTERS}heading[level=1] {{ counters-within: figure, equation; }}\n");
    let text = format!(
        "{}= One\n\n{}$ a = b $ <eq>\n\n= Two\n\n== Part\n\n{}{}$ c = d $ <last>\n\nSee @p, @a, @c, @c[Fig.], @eq and @last.\n",
        figure("p"),
        figure("a"),
        figure("b"),
        figure("c"),
    );
    let world = world(&style, &text);
    assert!(messages(&world).is_empty(), "{:?}", messages(&world));
    assert_eq!(
        shown(&world),
        [
            "1", "1.", "1.1", "(1.1)", "2.", "2.1.", "2.1", "2.2", "(2.1)"
        ]
    );
    assert_eq!(
        references(&world),
        [
            "Figure~1",
            "Figure~1.1",
            "Figure~2.2",
            "Fig.~2.2",
            "Equation~1.1",
            "Equation~2.1"
        ]
    );
    let resolution = folio::resolve(&world, Target::Pdf, None).unwrap().unwrap();
    let markers: Vec<&str> = resolution
        .markers
        .iter()
        .map(|m| m.text.as_str())
        .filter(|m| m.starts_with("Figure"))
        .collect();
    assert_eq!(markers[3], "Figure\u{a0}2.2: ");
}

/// The number of the chapter shows as the chapter shows it, whatever the
/// symbols of the pattern of what is counted within it.
#[test]
fn a_chapters_number_shows_as_its_heading_does() {
    let style = format!(
        "{CHAPTERS}heading.appendix {{ numbering: \"Appendix A.\"; }}\n\
         heading[level=1] {{ counters-within: figure, equation; }}\n\
         math {{ numbering: \"(1-a)\"; }}\n"
    );
    let text = format!(
        "= One\n\n#heading(level: 1, class: \"appendix\")[More]\n\n{}$ a = b $ <eq>\n\nSee @a and @eq.\n",
        figure("a")
    );
    let world = world(&style, &text);
    assert!(messages(&world).is_empty(), "{:?}", messages(&world));
    assert_eq!(shown(&world), ["1.", "Appendix B.", "B.1", "(B-a)"]);
    assert_eq!(references(&world), ["Figure~B.1", "Equation~B-a"]);
}

/// Without a `numbering` of its own, a number shows in references, with its
/// chapter's.
#[test]
fn an_unnumbered_figure_is_referred_to_within_its_chapter() {
    let world = world(
        "heading { numbering: \"A\"; counters-within: figure; }\n",
        &format!("= One\n\n{}See @a.\n", figure("a")),
    );
    assert_eq!(shown(&world), ["A", "-"]);
    assert_eq!(references(&world), ["Figure~A.1"]);
}

/// Counted within sections, a figure before the first section of a chapter
/// is in its section 0, not in the last section of the chapter before.
#[test]
fn a_chapter_without_a_section_yet_is_section_0() {
    let style = format!(
        "{CHAPTERS}heading.appendix {{ numbering: \"A.\"; }}\n\
         heading[level=2] {{ counters-within: figure; }}\n"
    );
    let figures = |text: String| -> Vec<String> {
        shown(&world(&style, &text))
            .into_iter()
            .filter(|n| !n.ends_with('.'))
            .collect()
    };
    assert_eq!(
        figures(format!(
            "= One\n\n== Part\n\n=== Deeper\n\n{}= Two\n\n{}== Part\n\n{}",
            figure("a"),
            figure("b"),
            figure("c")
        )),
        ["1.1.1", "2.0.1", "2.1.1"]
    );
    // The first chapter counts as those after it do, and an appendix shows
    // its own number before its first section too.
    assert_eq!(
        figures(format!(
            "{}= One\n\n{}== Part\n\n{}#heading(level: 1, class: \"appendix\")[Two]\n\n{}",
            figure("a"),
            figure("b"),
            figure("c"),
            figure("d")
        )),
        ["1", "1.0.1", "1.1.1", "B.0.1"]
    );
}

/// Any counted element can hold others' counters, one inside another, and
/// `counter-reset` restarts one without leaving its chapter.
#[test]
fn figures_count_within_questions_within_sections() {
    let style = format!(
        "{STYLE}{CHAPTERS}heading {{ counters-within: question; }}\n\
         question {{ counters-within: figure; }}\npart {{ counter-reset: figure; }}\n"
    );
    let text = format!(
        "= Section\n\n#question[One.]\n\n#question[\n{}#part[\n{}]\n]\n\n= Section\n\n{}#question[\n{}]\n",
        figure("a"),
        figure("b"),
        figure("c"),
        figure("d")
    );
    let world = world(&style, &text);
    assert!(messages(&world).is_empty(), "{:?}", messages(&world));
    assert_eq!(
        shown(&world),
        [
            // A section starts what its questions hold too.
            "1.", "1.1", "1.2", "1.2.1", "(a)", "1.2.1", "2.", "2.0.1", "2.1", "2.1.1"
        ]
    );
}

/// The chapters in what a variant hides, whose space is measured, do not
/// count what the variant shows (SPEC §6.3).
#[test]
fn hidden_chapters_leave_shown_figures_alone() {
    let style = format!(
        "{CHAPTERS}heading[level=2] {{ counters-within: figure; }}\nquote {{ display: space; }}\n"
    );
    let text = format!(
        "= One\n\n#quote[\n== Part\n\n{}]\n\n= Two\n\n{}",
        figure("a"),
        figure("b")
    );
    let numbers = shown(&world(&style, &text));
    assert_eq!(numbers.last().map(String::as_str), Some("1"), "{numbers:?}");
}

#[test]
fn counters_within_warns_about_what_it_cannot_count() {
    let of = |style: &str| {
        messages(&world(
            &format!("{STYLE}{CHAPTERS}{style}\n"),
            "= One\n\nText.\n\n#question[\n  #part[One.]\n]\n\n#question[\n  #part[Two.]\n]\n",
        ))
    };
    assert_eq!(
        of("heading { counters-within: answer; }"),
        ["there is no counter `answer`, so `counters-within` does not count it"]
    );
    assert_eq!(
        of("paragraph { counters-within: figure; }"),
        ["`paragraph` has no counter, so `counters-within` counts nothing within it"]
    );
    assert_eq!(
        of("heading { counters-within: footnote; }"),
        ["`counters-within` does not count `footnote` within an element"]
    );
    assert_eq!(
        of("question { counters-within: question; }"),
        ["`exam.question` cannot be counted within itself"]
    );
    assert_eq!(
        of("question { counters-within: part; }\npart { counters-within: question; }"),
        [
            "`exam.part` is counted within `exam.question`, so `exam.question` cannot be counted within it"
        ]
    );
}

/// A counter that a component declares `within` an element shows the
/// element's number whole where `counters-within` counts the element.
#[test]
fn a_declared_counter_keeps_the_number_of_a_chapter_within_a_chapter() {
    let mut registry = Registry::new();
    registry.register(Sheet).unwrap();
    let mut world = World::builder()
        .components(registry)
        .build(MANIFEST, None)
        .unwrap();
    world
        .set_source(
            "styles/main.fsty",
            "heading { numbering: \"A\"; counters-within: task; }\n\
             task { numbering: \"1\"; }\nhint { numbering: \"1.a\"; }\n",
        )
        .unwrap();
    world
        .set_source(
            "main.fol",
            "#task[One.]\n\n#hint[Try.]\n\n= One\n\n#hint[Try.]\n\n= Two\n\n#task[One.]\n\n#task[Two.]\n\n#hint[Try.]\n",
        )
        .unwrap();
    assert!(messages(&world).is_empty(), "{:?}", messages(&world));
    assert_eq!(
        shown(&world),
        ["1", "1.a", "A", "A.0.a", "B", "B.1", "B.2", "B.2.a"]
    );
}

/// Another stand-in of that name, a bundled component's, with tasks and
/// hints counted `within` them.
struct Sheet;

impl Component for Sheet {
    fn manifest(&self) -> ComponentManifest {
        ComponentManifest::new(
            ComponentName::new("exam").unwrap(),
            semver::Version::new(0, 0, 0),
            [Target::Pdf],
        )
    }

    fn declarations(&self) -> Declarations {
        let mut task = ElementSchema::new(name("task"), ElementKind::Block);
        task.body = Body::Content(ContentKind::Blocks);
        task.counter = Some(CounterDecl::default());
        let mut hint = task.clone();
        hint.name = name("hint");
        let mut counter = CounterDecl::new();
        counter.within = Some(Within::new(QualifiedName::new("task").unwrap(), []));
        hint.counter = Some(counter);
        let mut declarations = Declarations::new();
        declarations.elements = EcoVec::from([task, hint]);
        declarations
    }
}
