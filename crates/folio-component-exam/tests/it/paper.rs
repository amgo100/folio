//! A question paper and its mark scheme from one source (SPEC §13.1, the M2
//! exit criterion): built through `folio` with the first-party components,
//! numbered alike, with the same totals, the answers only in the mark
//! scheme, and the exam's lints.

use folio::{Fragment, FragmentItem, Name, Target, World};
use folio_component::Value;

fn name(text: &str) -> Name {
    Name::new(text).unwrap()
}

const MANIFEST: &str = r#"
[components]
exam = {}

[project]
entry = "main.fol"
edition = "2027"
compiler = "0.0.0"
lang = "en-GB"
styles = ["styles/main.fsty"]

[variants.exam]
targets = ["pdf"]

[variants.markscheme]
targets = ["pdf"]

[numbering-groups.paper]
variants = ["exam", "markscheme"]
shared-counters = ["question", "part"]
"#;

/// The project's stylesheet: the mark scheme leaves out the question with
/// the class `exam-only`, which the shared counters still count.
const STYLES: &str = "@variant markscheme { question.exam-only { display: none; } }\n";

const PAPER: &str = r#"#doc(title: [Test])

Total: #exam.total-marks() marks.

#question[
  A ball is thrown upwards.
  #part(marks: 2)[
    Calculate the greatest height.
    #answer(lines: 3)[The height is 7.3 m. #mark("M1") #mark("A1")]
  ]
  #part(marks: 3)[
    Calculate the time of flight.
    #answer(lines: 4)[
      The time is 2.4 s. #mark("M1")
      #markscheme-note[Accept 2.5 s.]
    ]
  ]
] <q:ball>

#question(marks: 4, class: "exam-only")[
  A trolley is pushed.
  #part(marks: 4)[
    Find the force.
    #part(marks: 2)[Its size. #answer(lines: 2)[Size 0.75 N.]]
    #part(marks: 2)[Its direction. #answer(lines: 2)[Forwards.]]
  ]
]

#exam.question(marks: 1)[
  State Newton's third law.
  #exam.answer[Equal and opposite forces.]
]

See @q:ball.
"#;

fn world(manifest: &str, styles: &str, text: &str) -> World {
    let mut world = World::new(manifest).unwrap();
    world.set_source("styles/main.fsty", styles).unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

/// The text of every paragraph a variant sets.
fn paragraphs(world: &World, variant: &str) -> Vec<String> {
    folio::text(world, Target::Pdf, Some(&name(variant)))
        .unwrap()
        .unwrap()
        .paragraphs
        .iter()
        .map(|p| p.shaped.text().to_string())
        .collect()
}

/// All the text a variant's pages show: what reaches its outputs, unlike
/// the text stage's paragraphs, which also hold answers measured for their
/// space and then dropped (SPEC §6.3).
fn shown(world: &World, variant: &str) -> String {
    fn walk(fragment: &Fragment, out: &mut String) {
        for (_, item) in &fragment.items {
            match item {
                FragmentItem::Group(group) => walk(group, out),
                FragmentItem::Text(run) => {
                    for glyph in &run.glyphs {
                        out.push_str(
                            &run.text[glyph.range.start as usize..glyph.range.end as usize],
                        );
                    }
                    out.push(' ');
                }
                _ => {}
            }
        }
    }
    let pages = folio::pages(world, Target::Pdf, Some(&name(variant)))
        .unwrap()
        .unwrap();
    let mut out = String::new();
    for page in &pages.pages {
        walk(&page.fragment, &mut out);
    }
    out
}

/// The numbers of questions and parts a variant shows, in order.
fn numbers(paragraphs: &[String]) -> Vec<&str> {
    paragraphs
        .iter()
        .map(String::as_str)
        .filter(|p| {
            !p.is_empty()
                && (p.chars().all(|c| c.is_ascii_digit())
                    || (p.starts_with('(')
                        && p.ends_with(')')
                        && p[1..p.len() - 1].chars().all(|c| c.is_ascii_lowercase())))
        })
        .collect()
}

/// The diagnostics of a build.
fn diagnostics(world: &World, variant: &str) -> Vec<folio::Diagnostic> {
    folio::compile(world, Target::Pdf, Some(&name(variant)))
        .unwrap()
        .diagnostics
        .to_vec()
}

#[test]
fn exam_and_mark_scheme_number_alike_and_total_alike() {
    let world = world(MANIFEST, STYLES, PAPER);
    for variant in ["exam", "markscheme"] {
        let diagnostics = diagnostics(&world, variant);
        assert!(diagnostics.is_empty(), "{variant}: {diagnostics:?}");
    }
    let exam = paragraphs(&world, "exam");
    let scheme = paragraphs(&world, "markscheme");

    // Questions count through the paper and parts nest; the mark scheme
    // leaves out question 2 but numbers question 3 as the exam does.
    assert_eq!(
        numbers(&exam),
        ["1", "(a)", "(b)", "2", "(a)", "(i)", "(ii)", "3"]
    );
    assert_eq!(numbers(&scheme), ["1", "(a)", "(b)", "3"]);

    // The total counts each question's marks once: question 1's parts,
    // question 2's own marks and question 3's, from the group's common
    // tree in both.
    for paragraphs in [&exam, &scheme] {
        assert_eq!(paragraphs[1], "Total: 10 marks.");
        assert!(paragraphs.iter().any(|p| p == "See Question\u{a0}1."));
    }
    for variant in ["exam", "markscheme"] {
        let total = folio::aggregate(
            &world,
            Target::Pdf,
            Some(&name(variant)),
            "exam.total-marks",
        )
        .unwrap();
        assert_eq!(total, Some(Value::Int(10)), "{variant}");
    }

    // A part's marks end its text in both, as its trailer (D-609-1); a
    // question's total shows the marks it gives.
    for paragraphs in [&exam, &scheme] {
        assert!(
            paragraphs.iter().any(|p| p.ends_with("\u{2003}[2]")),
            "{paragraphs:?}"
        );
        assert!(
            paragraphs.iter().any(|p| p.ends_with("\u{2003}[3]")),
            "{paragraphs:?}"
        );
        assert!(
            paragraphs
                .iter()
                .any(|p| p == "(Total for Question 3: 1 mark)")
        );
    }

    // Answers, mark codes and notes are in the mark scheme only.
    let (exam, scheme) = (shown(&world, "exam"), shown(&world, "markscheme"));
    assert!(exam.contains("Calculate"), "{exam}");
    for text in ["7.3", "M1", "Accept", "Equal"] {
        assert!(!exam.contains(text), "the exam shows {text:?}: {exam}");
        assert!(
            scheme.contains(text),
            "the mark scheme lacks {text:?}: {scheme}"
        );
    }
}

#[test]
fn marks_that_do_not_add_up_are_a_warning() {
    let text = "#question(marks: 5)[\n  #part(marks: 2)[A.]\n  #part(marks: 2)[B.]\n]\n\n\
                #question(marks: 4)[\n  #part(marks: 2)[A.]\n  #part(marks: 2)[B.]\n]\n\n\
                #question[\n  #part(marks: 3)[\n    #part(marks: 1)[A.]\n    #part[B.]\n  ]\n]\n";
    let world = world(MANIFEST, "", text);
    let found: Vec<_> = diagnostics(&world, "exam")
        .into_iter()
        .filter(|d| d.code.as_deref() == Some("exam.marks-sum"))
        .collect();
    let messages: Vec<&str> = found.iter().map(|d| d.message.as_str()).collect();
    assert_eq!(
        messages,
        [
            "the question has 5 marks, but its parts have 4 marks (field `marks`)",
            "the part has 3 marks, but its parts have 1 mark (field `marks`)",
        ]
    );
    assert!(
        found[0].hints.iter().any(|h| h.contains("`marks: 4`")),
        "{:?}",
        found[0]
    );
    assert_eq!(found[0].related.len(), 2);
    // The total takes a question's own marks over its parts'.
    let total =
        folio::aggregate(&world, Target::Pdf, Some(&name("exam")), "exam.total-marks").unwrap();
    assert_eq!(total, Some(Value::Int(12)));
}

/// #606: the lint reads what the variant shows, so a part the exam hides
/// does not count toward the exam's sum, while the mark scheme's does.
#[test]
fn marks_sum_counts_only_the_parts_a_variant_shows() {
    let text = "#question(marks: 4)[\n  #part(marks: 2)[A.]\n  #part(marks: 2, class: \"scheme-only\")[B.]\n]\n";
    let styles = "part.scheme-only { display: none; }\n\
                  @variant markscheme { part.scheme-only { display: block; } }\n";
    let world = world(MANIFEST, styles, text);
    let sums = |variant: &str| -> Vec<String> {
        diagnostics(&world, variant)
            .into_iter()
            .filter(|d| d.code.as_deref() == Some("exam.marks-sum"))
            .map(|d| d.message.to_string())
            .collect()
    };
    assert_eq!(
        sums("exam"),
        ["the question has 4 marks, but its parts have 2 marks (field `marks`)"]
    );
    assert_eq!(sums("markscheme"), Vec::<String>::new());

    // A mark scheme that condenses its questions to their answers and
    // parts, as the guide's does, keeps the parts, and their marks add up.
    let text =
        "#question(marks: 4)[\n  #part(marks: 2)[A. #answer[Two.]]\n  #part(marks: 2)[B.]\n]\n";
    let styles = "@variant markscheme { question { show-only: answer part; } }\n";
    let condensed = self::world(MANIFEST, styles, text);
    let found: Vec<_> = diagnostics(&condensed, "markscheme")
        .into_iter()
        .filter(|d| d.code.as_deref() == Some("exam.marks-sum"))
        .collect();
    assert!(found.is_empty(), "{found:?}");

    // What the variant leaves out under a condensed question is left out:
    // the exam-only part does not count in the mark scheme.
    let text = "#question(marks: 4)[\n  #part(marks: 2)[A. #answer[Two.]]\n  #part(marks: 2)[B.]\n  \
                #in-variant(\"exam\")[#part(marks: 1)[C.]]\n]\n";
    let condensed = self::world(MANIFEST, styles, text);
    let found: Vec<_> = diagnostics(&condensed, "markscheme")
        .into_iter()
        .filter(|d| d.code.as_deref() == Some("exam.marks-sum"))
        .collect();
    assert!(found.is_empty(), "{found:?}");
    let found: Vec<String> = diagnostics(&condensed, "exam")
        .into_iter()
        .filter(|d| d.code.as_deref() == Some("exam.marks-sum"))
        .map(|d| d.message.to_string())
        .collect();
    assert_eq!(
        found,
        ["the question has 4 marks, but its parts have 5 marks (field `marks`)"]
    );
}

#[test]
fn half_marks_add_up() {
    let text = "Total: #exam.total-marks().\n\n\
                #question(marks: 1.5)[\n  #part(marks: 0.5)[A.]\n  #part(marks: 1)[B.]\n]\n";
    let world = world(MANIFEST, "", text);
    assert!(diagnostics(&world, "exam").is_empty());
    assert_eq!(paragraphs(&world, "exam")[0], "Total: 1.5.");
}

#[test]
fn an_answer_with_too_many_lines_is_a_warning() {
    let text = "#question[#answer(lines: 400)[A.]]\n\n#question[#answer(lines: 4)[B.]]\n";
    let world = world(MANIFEST, "", text);
    let codes: Vec<_> = diagnostics(&world, "exam")
        .into_iter()
        .filter_map(|d| d.code)
        .collect();
    assert_eq!(codes, ["exam.answer-lines"]);
}

/// A project uses the exam only when it declares it (SPEC §3.6,
/// D-1557-1): a question in one that does not is an error that names the
/// line to add.
#[test]
fn a_project_that_does_not_declare_the_exam_cannot_use_it() {
    let manifest = MANIFEST.replace("exam = {}\n", "");
    let world = world(&manifest, "", "#question[A.]\n");
    let diagnostics = diagnostics(&world, "exam");
    let undeclared = diagnostics
        .iter()
        .find(|d| d.code.as_deref() == Some("component-undeclared"))
        .unwrap_or_else(|| panic!("{diagnostics:?}"));
    assert!(undeclared.message.contains("question"), "{undeclared:?}");
    assert!(
        undeclared.hints.iter().any(|h| h.contains("exam = {}")),
        "{undeclared:?}"
    );
}

#[test]
fn fractions_of_marks_show_rounded() {
    let text = "Total: #exam.total-marks().\n\n\
                #question(marks: 1)[\n  #part(marks: 0.1)[A.]\n  #part(marks: 0.2)[B.]\n]\n\n\
                #question[#part(marks: 0.1)[C.] #part(marks: 0.2)[D.]]\n";
    let world = world(MANIFEST, "", text);
    let messages: Vec<String> = diagnostics(&world, "exam")
        .into_iter()
        .map(|d| d.message.to_string())
        .collect();
    assert_eq!(
        messages,
        ["the question has 1 mark, but its parts have 0.3 marks (field `marks`)"]
    );
    assert_eq!(paragraphs(&world, "exam")[0], "Total: 1.3.");
}

/// The default stylesheet styles the grids its templates make, never a
/// table the teacher puts in a question, with or without a template.
#[test]
fn a_table_in_a_question_keeps_its_own_look() {
    use folio::style::NodeName;
    let text = "#grid[#cell[A.] #cell[B.]]\n\n\
                #question(class: \"plain\")[Q.\n  #grid[#cell[C.] #cell[D.]]\n]\n\n\
                #question[Q.\n  #grid[#cell[E.] #cell[F.]]\n]\n";
    let world = world(MANIFEST, ".plain { template: none; }\n", text);
    assert!(diagnostics(&world, "exam").is_empty());
    let styled = folio::styles(&world, Target::Pdf, Some(&name("exam")))
        .unwrap()
        .unwrap();
    let grids: Vec<_> = styled
        .nodes()
        .into_iter()
        .filter(|n| matches!(&n.name, NodeName::Element(e) if e.to_string() == "grid"))
        .collect();
    // The three tables, and the grids of the second question's template.
    assert!(grids.len() >= 3, "{}", grids.len());
    let look = |node| {
        ["border-top", "border-bottom", "space-before"].map(|p| styled.value(node, p).cloned())
    };
    let table = look(grids[0]);
    assert!(table[0].is_some(), "the base sheet rules a table");
    for grid in &grids[1..] {
        let inner = look(grid);
        // A template's grid is unruled; a table is ruled like the first.
        if inner[0] == table[0] {
            assert_eq!(inner, table);
        }
    }
    let tables = grids.iter().filter(|g| look(g) == table).count();
    assert_eq!(tables, 3, "every table keeps the base sheet's look");
}

/// A question's trailer shows its total whether it gives `marks` or only
/// its parts do: the computed field `total` (D-477-1). It counts what the
/// document holds, so the paper and the mark scheme show the same total.
#[test]
fn the_trailer_shows_the_total_of_the_parts() {
    let text = "#question[Answer both.\n\n  #part(marks: 2)[First.]\n\n  \
                #part(marks: 3)[Second.]\n]\n";
    let world = world(MANIFEST, STYLES, text);
    for variant in ["exam", "markscheme"] {
        let paragraphs = paragraphs(&world, variant);
        assert!(
            paragraphs
                .iter()
                .any(|p| p == "(Total for Question 1: 5 marks)"),
            "{variant}: {paragraphs:?}"
        );
    }
}

/// A part only one variant of the group has counts in every variant's
/// total, once, paired by location (D-794-1): the paper and the mark
/// scheme show the same total, and the question totals add up to the
/// paper's total marks.
#[test]
fn a_part_one_variant_has_counts_in_every_total() {
    let text = "#question[Answer.\n\n  #part(marks: 2)[First.]\n\n  \
                #if variant == \"markscheme\" [#part(marks: 3)[Extra.]]\n\n  \
                #part(marks: 1)[Last.]\n]\n\n\
                #question(marks: 4)[Two.]\n\nTotal: #exam.total-marks()\n";
    let first = world(MANIFEST, STYLES, text);
    for variant in ["exam", "markscheme"] {
        let paragraphs = paragraphs(&first, variant);
        assert!(
            paragraphs
                .iter()
                .any(|p| p == "(Total for Question 1: 6 marks)"),
            "{variant}: {paragraphs:?}"
        );
        assert!(
            paragraphs.iter().any(|p| p == "Total: 10"),
            "{variant}: {paragraphs:?}"
        );
    }
    // Content `#except-variant` leaves out of the paper counts once too.
    let text = "#question[Answer.\n\n  #part(marks: 2)[First.]\n\n  \
                #except-variant(\"exam\")[#part(marks: 3)[Extra.]]\n]\n";
    let second = world(MANIFEST, STYLES, text);
    for variant in ["exam", "markscheme"] {
        let paragraphs = paragraphs(&second, variant);
        assert!(
            paragraphs
                .iter()
                .any(|p| p == "(Total for Question 1: 5 marks)"),
            "{variant}: {paragraphs:?}"
        );
    }
}

/// A part one variant places under another part counts once in the merged
/// total (D-794-1): the wrapper is added without it.
#[test]
fn a_part_moved_under_another_counts_once() {
    let text = "#let p = [#part(marks: 2)[Inner.]]\n\
                #question[#if variant == \"markscheme\" [#part[#p]] else [#p]]\n";
    let world = world(MANIFEST, STYLES, text);
    for variant in ["exam", "markscheme"] {
        let paragraphs = paragraphs(&world, variant);
        assert!(
            paragraphs
                .iter()
                .any(|p| p == "(Total for Question 1: 2 marks)"),
            "{variant}: {paragraphs:?}"
        );
    }
}

/// A build reads the other variants' documents for its totals, but what
/// evaluating them reports stays with their own builds.
#[test]
fn another_variants_errors_stay_its_own() {
    let text = "#question[#part(marks: 2)[First.]\n\n\
                #if variant == \"markscheme\" [#part(marks: 1)[#undefined()]]]\n";
    // A group without shared counters, whose builds do not read the
    // common tree.
    let manifest = MANIFEST.replace("shared-counters = [\"question\", \"part\"]\n", "");
    assert_ne!(manifest, MANIFEST);
    let world = world(&manifest, STYLES, text);
    let errors = |variant: &str| {
        let variant = Name::new(variant).unwrap();
        folio::compile(&world, Target::Pdf, Some(&variant))
            .unwrap()
            .diagnostics
            .iter()
            .filter(|d| d.severity == folio::Severity::Error)
            .count()
    };
    assert_eq!(errors("exam"), 0);
    assert!(errors("markscheme") > 0);
}

/// The question's trailer is in the words of the paper's language
/// (`word`, D-479-1): Polish writes *pkt* for any number of marks.
#[test]
fn the_trailer_is_in_the_papers_language() {
    let text = "#question(marks: 1)[One.]\n\n#question(marks: 4)[Two.]\n\n\
                #question(marks: 5)[Three.]\n";
    let en = world(MANIFEST, "", text);
    let paragraphs_en = paragraphs(&en, "exam");
    assert!(
        paragraphs_en
            .iter()
            .any(|p| p == "(Total for Question 1: 1 mark)"),
        "{paragraphs_en:?}"
    );
    assert!(
        paragraphs_en
            .iter()
            .any(|p| p == "(Total for Question 2: 4 marks)"),
        "{paragraphs_en:?}"
    );
    let pl = world(&MANIFEST.replace("en-GB", "pl"), "", text);
    let paragraphs_pl = paragraphs(&pl, "exam");
    for expected in [
        "(Razem za zad. 1: 1 pkt)",
        "(Razem za zad. 2: 4 pkt)",
        "(Razem za zad. 3: 5 pkt)",
    ] {
        assert!(
            paragraphs_pl.iter().any(|p| p == expected),
            "{expected}: {paragraphs_pl:?}"
        );
    }
}

/// The mark scheme's table sets a part's notes for the marker in a column
/// of their own, between its answer and its marks (D-478-1).
#[test]
fn the_table_sets_notes_in_their_own_column() {
    fn walk(fragment: &Fragment, at: folio::Point, out: &mut Vec<(f64, String)>) {
        for (pos, item) in &fragment.items {
            let here = folio::Point::new(at.x + pos.x, at.y + pos.y);
            match item {
                FragmentItem::Group(group) => walk(group, here, out),
                FragmentItem::Text(run) => out.push((here.x.to_pt(), run.text.to_string())),
                _ => {}
            }
        }
    }
    let styles = "@variant markscheme { question, part { template: markscheme-table; \
                  show-only: answer markscheme-note part; } }\n";
    let text = "#question[Find it.\n\n  #part(marks: 2)[Its speed.\n\n    \
                #answer[Speedy answer.]\n\n    #markscheme-note[Notey remark.]\n  ]\n]\n";
    let world = world(MANIFEST, styles, text);
    let pages = folio::pages(&world, Target::Pdf, Some(&name("markscheme")))
        .unwrap()
        .unwrap();
    let mut runs = Vec::new();
    for page in &pages.pages {
        walk(&page.fragment, folio::Point::zero(), &mut runs);
    }
    let x = |text: &str| {
        runs.iter()
            .find(|(_, t)| t.starts_with(text))
            .map(|(x, _)| *x)
            .unwrap_or_else(|| panic!("no `{text}` in {runs:?}"))
    };
    let (answer, note, marks) = (x("Speedy"), x("Notey"), x("2"));
    assert!(answer < note && note < marks, "{runs:?}");
}
