//! Display modes on the nodes of a render template (SPEC §5.3, §6.3,
//! D-880-1): a cell, a row, a header or another block of a template that a
//! variant shows as `hidden`, as `space` or as a placeholder keeps its
//! place, and what it held reaches no output (SPEC §6.4).

use std::io::{Cursor, Read};

use folio::leaks::LEAK_TEXT;
use folio::span_map::glyphs;
use folio::{Abs, Name, Pages, Severity, Target, World};

/// The element of every test: a stem, an answer and a field of each kind.
/// Its law and verdict are answers too.
const CONTENT: &str = "#element task(verdict: str = \"\", law: content = none) {\n  \
                       kind: block\n  \
                       body: slots(stem: blocks, answer: blocks)\n}\n\n\
                       Before.\n\n\
                       #task(verdict: \"SECRETVERDICT\", law: [SECRETLAW $x$])[\n  \
                       #stem[Stem.]\n  \
                       #answer[SECRETANSWER one two three four five six seven eight nine ten \
                       eleven twelve thirteen fourteen fifteen sixteen seventeen eighteen.]\n]\n\n\
                       After.\n";

const PAGE: &str = "page { page-size: A5; margin-top: 15mm; margin-bottom: 15mm; \
                    margin-inner: 15mm; margin-outer: 15mm; }\n\
                    doc { font: \"Source Serif 4\"; font-size: 11pt; }\n";

/// A paper whose stylesheet adds `rules` to `template`, and the key, which
/// does not.
fn world_of(template: &str, rules: &str, content: &str) -> World {
    world_using("", template, rules, content)
}

/// [`world_of`], with the tables `more` at the end of its manifest.
fn world_using(more: &str, template: &str, rules: &str, content: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"main.fsty\"]\n\n\
                    [variants.paper]\ntargets = [\"pdf\", \"docx\", \"pptx\", \"live\"]\n\
                    styles = [\"paper.fsty\"]\n\n\
                    [variants.key]\ntargets = [\"pdf\"]\n\n\
                    [numbering-groups.sheet]\nvariants = [\"paper\", \"key\"]\n\
                    shared-counters = [\"figure\"]\n";
    let manifest = format!("{manifest}{more}");
    let mut world = World::new(&manifest).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world
        .set_source("main.fsty", &format!("{PAGE}{template}"))
        .unwrap();
    world.set_source("paper.fsty", rules).unwrap();
    world.set_source("main.fol", content).unwrap();
    world
}

fn world(template: &str, rules: &str) -> World {
    world_of(template, rules, CONTENT)
}

fn name(variant: &str) -> Name {
    Name::new(variant).unwrap()
}

fn pages(world: &World, variant: &str) -> Pages {
    folio::pages(world, Target::Pdf, Some(&name(variant)))
        .unwrap()
        .unwrap()
}

/// The text the pages show, without spaces.
fn shown(pages: &Pages) -> String {
    pages
        .pages
        .iter()
        .flat_map(|page| glyphs(&page.fragment))
        .flat_map(|glyph| glyph.text().chars().collect::<Vec<_>>())
        .filter(|c| !c.is_whitespace())
        .collect()
}

/// Where the first glyph of `word` stands, on the first page.
#[track_caller]
fn place(pages: &Pages, word: &str) -> (Abs, Abs) {
    let glyphs = glyphs(&pages.pages[0].fragment);
    let text: Vec<&str> = glyphs.iter().map(|g| g.text()).collect();
    let at = (0..text.len())
        .find(|&i| text[i..].concat().starts_with(word))
        .unwrap_or_else(|| panic!("no {word:?} in {:?}", text.concat()));
    (glyphs[at].pos.x, glyphs[at].pos.y)
}

#[track_caller]
fn assert_same_place(world: &World, word: &str) {
    let (a, b) = (
        place(&pages(world, "paper"), word),
        place(&pages(world, "key"), word),
    );
    let close = |a: Abs, b: Abs| (a.to_pt() - b.to_pt()).abs() < 0.01;
    assert!(
        close(a.0, b.0) && close(a.1, b.1),
        "{word}: {a:?} and {b:?}"
    );
}

/// The warnings and errors of the paper's PDF.
fn diagnostics(world: &World) -> Vec<String> {
    folio::compile(world, Target::Pdf, Some(&name("paper")))
        .unwrap()
        .diagnostics
        .iter()
        .filter(|d| matches!(d.severity, Severity::Error | Severity::Warning))
        .map(|d| d.message.to_string())
        .collect()
}

/// Asserts that nothing marked SECRET is in any output of the paper, and
/// that the leak check finds nothing.
#[track_caller]
fn assert_nothing_leaks(world: &World, what: &str) {
    let paper = name("paper");
    assert!(!shown(&pages(world, "paper")).contains("SECRET"), "{what}");
    assert_no_leak_found(world);
    for target in [Target::Docx, Target::Pptx] {
        let compiled = folio::compile(world, target, Some(&paper)).unwrap();
        let text = folio_ooxml::extract::extract_text(compiled.output.as_deref().unwrap()).unwrap();
        assert!(
            !format!("{text:?}").contains("SECRET"),
            "{what}, {target:?}"
        );
    }
}

/// A template for each kind of block, with the selector of the node that
/// holds an answer.
const NODES: [(&str, &str); 8] = [
    (
        "body: grid(slot(stem), slot(answer), columns: 1fr 1fr);",
        "task cell:nth-col(2)",
    ),
    (
        "body: grid(slot(stem), field(verdict), columns: auto auto);",
        "task cell:nth-col(2)",
    ),
    (
        "body: slot(stem) grid(slot(answer), field(law), columns: 1fr 1fr);",
        "task grid",
    ),
    (
        "body: slot(stem) row(slot(answer), field(verdict));",
        "task row",
    ),
    (
        "body: slot(stem) stack(slot(answer), field(law));",
        "task stack",
    ),
    (
        "body: slot(stem) box(slot(answer) field(verdict));",
        "task box",
    ),
    (
        "header: field(law) field(verdict); body: slot(stem);",
        "task header",
    ),
    (
        "header: field(law); body: slot(stem) box(box(slot(answer)));",
        "task header, task box box",
    ),
];

fn render(template: &str) -> String {
    format!("render task {{ {template} }}\n")
}

#[test]
fn a_hidden_node_keeps_its_room_and_shows_nothing() {
    for (template, node) in NODES {
        let world = world(
            &render(template),
            &format!("{node} {{ display: hidden; }}\n"),
        );
        assert!(
            shown(&pages(&world, "key")).contains("SECRET"),
            "{template}"
        );
        assert_nothing_leaks(&world, template);
        assert_eq!(diagnostics(&world), [] as [String; 0], "{template}");
        for word in ["Before", "Stem", "After"] {
            assert_same_place(&world, word);
        }
        assert!(!pages(&world, "paper").spaces.is_empty(), "{template}");
    }
}

/// Templates whose own parts stand around what an element holds, with the
/// rules that style them.
const AROUND: [(&str, &str); 11] = [
    ("body: slot(stem) slot(answer);", ""),
    (
        "body: stack(grid(\"SECRET1\", slot(stem) slot(answer), columns: 8mm 1fr)) \
         box(\"SECRETTOTAL\");",
        "",
    ),
    (
        "body: box(\"SECRETTOP\") grid(slot(stem), slot(answer), columns: 1fr 1fr);",
        "",
    ),
    ("header: \"SECRETHEAD\"; body: slot(stem) slot(answer);", ""),
    (
        "body: slot(stem) row(slot(answer), field(verdict)) rule();",
        "",
    ),
    ("body: slot(stem) field(law) field(verdict);", ""),
    (
        "body: box(slot(stem) slot(answer));",
        "task > box { border: 1pt solid; padding: 6pt; }",
    ),
    (
        "body: slot(stem) slot(answer) box(\"SECRETTOTAL\");",
        "task > box { space-before: 20pt; padding: 3pt; }",
    ),
    (
        "body: slot(stem) slot(answer);",
        "task { rule-lines: 2; padding: 4pt; }",
    ),
    (
        "body: slot(stem);",
        "task { trailer: align-end(\"[SECRET marks]\"); }",
    ),
    (
        "body: slot(answer);",
        "task { trailer: align-end(\"[SECRET a trailer too long for what is left of its line]\"); }",
    ),
];

#[test]
fn a_hidden_element_is_as_tall_as_its_template_makes_it() {
    // What the template sets around the content is measured with it
    // (D-1953-1, #1953), and nothing of it is shown.
    for (template, style) in AROUND {
        for hides in ["display: hidden", "visibility: hidden"] {
            let world = world(
                &format!("{}{style}\n", render(template)),
                &format!("task {{ {hides}; }}\n"),
            );
            assert_nothing_leaks(&world, template);
            assert_eq!(diagnostics(&world), [] as [String; 0], "{template}");
            for word in ["Before", "After"] {
                assert_same_place(&world, word);
            }
        }
    }
}

#[test]
fn answer_space_for_an_element_counts_what_its_template_sets() {
    let template = "body: slot(stem) slot(answer) box(\"SECRETTOTAL\") box(\"SECRETLAST\");";
    let space = |template: &str, rules: &str| {
        let world = world(
            &render(template),
            &format!("task {{ display: space; {rules} }}\n"),
        );
        assert_nothing_leaks(&world, rules);
        let pages = pages(&world, "paper");
        assert_eq!(pages.spaces.len(), 1, "{rules}");
        pages.spaces[0].height.to_pt()
    };
    let own = space(template, "");
    let bare = space("body: slot(stem) slot(answer);", "");
    assert!(own > bare + 22.0, "{own} and {bare}");
    // Both scales take the whole of it, and a height of its own none.
    for (rules, height) in [
        ("space-scale: 2;", 2.0 * own),
        ("space-allowance: 1.5;", 1.5 * own),
        ("space-scale: 2; space-allowance: 1.5;", 3.0 * own),
        ("space-height: 50pt;", 50.0),
        ("space-height: 50pt; space-scale: 2;", 100.0),
        ("rule-lines: 3; rule-spacing: 20pt;", 60.0),
    ] {
        let found = space(template, rules);
        assert!((found - height).abs() < 0.01, "{rules}: {found}");
    }
}

#[test]
fn a_hidden_question_keeps_the_room_of_its_total() {
    let content = "Before.\n\n#question(marks: 3)[A ball is kicked.]\n\n\
                   #question[Describe it. #part(marks: 2)[Its speed.] #part(marks: 1)[Its height.]]\n\n\
                   After.\n";
    let world = world_using(
        "\n[components]\nexam = {}\n",
        "",
        "question { display: hidden; }\n",
        content,
    );
    assert!(shown(&pages(&world, "key")).contains("TotalforQuestion2:3marks"));
    assert!(!shown(&pages(&world, "paper")).contains("Total"));
    for word in ["Before", "After"] {
        assert_same_place(&world, word);
    }
}

#[test]
fn a_node_shown_as_a_space_is_answer_space() {
    for (template, node) in NODES {
        // At least as tall as what it holds: like an element's space, it
        // keeps the spaces at its own edges, where the content's collapse.
        let world = world(
            &render(template),
            &format!("{node} {{ display: space; }}\n"),
        );
        assert_nothing_leaks(&world, template);
        let after = |variant| place(&pages(&world, variant), "After").1.to_pt();
        let more = after("paper") - after("key");
        assert!((-0.01..12.0).contains(&more), "{template}: {more}");
    }
    for (template, node) in NODES {
        // Ruled lines of its own height.
        let world = world(
            &render(template),
            &format!("{node} {{ display: space; rule-lines: 6; rule-spacing: 10mm; }}\n"),
        );
        assert_nothing_leaks(&world, template);
        let (paper, key) = (pages(&world, "paper"), pages(&world, "key"));
        assert!(
            place(&paper, "After").1.to_pt() > place(&key, "After").1.to_pt() + 20.0,
            "{template}"
        );
    }
}

#[test]
fn a_placeholder_stands_in_the_place_of_a_node() {
    for (template, node) in NODES {
        let world = world(
            &render(template),
            &format!("{node} {{ display: placeholder(\"[blank]\"); }}\n"),
        );
        assert_nothing_leaks(&world, template);
        assert_eq!(diagnostics(&world), [] as [String; 0], "{template}");
        let text = shown(&pages(&world, "paper"));
        assert_eq!(
            text.matches("[blank]").count(),
            node.split(',').count(),
            "{template}: {text}"
        );
        assert!(text.contains("Stem."), "{template}: {text}");
    }
}

#[test]
fn a_rule_keeps_its_room() {
    for mode in ["hidden", "space"] {
        let world = world(
            &render("body: slot(stem) rule(4pt);"),
            &format!("task rule {{ display: {mode}; }}\n"),
        );
        assert_same_place(&world, "After");
        assert_eq!(diagnostics(&world), [] as [String; 0]);
    }
}

/// The answer line of #880: a hidden cell keeps its column, so the unit
/// after it does not move.
#[test]
fn a_hidden_cell_of_an_answer_line_keeps_its_column() {
    let content = "#element line(label: content, unit: str) { kind: block; body: inline }\n\n\
                   #line(label: [$v$], unit: \"UNIT\")[SECRET80]\n\nAfter.\n";
    for columns in [
        "1fr auto 20mm auto",
        "1fr auto auto auto",
        "auto auto minmax(5mm, auto) auto",
    ] {
        let world = world_of(
            &format!(
                "render line {{ body: grid(\"\", field(label) \" =\", slot(), field(unit), \
                 columns: {columns}); }}\n"
            ),
            "line cell:nth-col(3) { display: hidden; }\n",
            content,
        );
        assert_nothing_leaks(&world, columns);
        for word in ["=", "UNIT", "After"] {
            assert_same_place(&world, word);
        }
        assert!(shown(&pages(&world, "key")).contains("SECRET80"));
    }
}

#[test]
fn visibility_hidden_hides_a_node() {
    let (template, node) = NODES[0];
    let world = world(
        &render(template),
        &format!("{node} {{ visibility: hidden; }}\n"),
    );
    assert_nothing_leaks(&world, "visibility");
    assert_same_place(&world, "After");
}

#[test]
fn a_node_in_a_line_is_left_out_with_a_warning() {
    let template = render("body: slot(stem) box(\"Rule: \" strong(field(verdict)) \" end\");");
    for (mode, says) in [("hidden", "keeps the space"), ("space", "makes space")] {
        let world = world(&template, &format!("task strong {{ display: {mode}; }}\n"));
        assert_nothing_leaks(&world, mode);
        let found = diagnostics(&world);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].contains(says), "{found:?}");
        assert!(shown(&pages(&world, "paper")).contains("Rule:end"));
    }
    let world = world(
        &template,
        "task strong { display: placeholder(\"[blank]\"); }\n",
    );
    assert_nothing_leaks(&world, "placeholder");
    assert!(shown(&pages(&world, "paper")).contains("Rule:[blank]end"));
}

/// What a hidden node shows first is hidden wherever the template shows it
/// again: the second place would print what the first hides.
#[test]
fn content_a_hidden_node_places_is_not_shown_by_a_later_one() {
    let template = render("body: slot(stem) box(slot(answer)) stack(slot(answer));");
    let world = world(&template, "task box { display: hidden; }\n");
    assert_nothing_leaks(&world, "placed twice");
}

/// A part shown as a space that only a hidden node places keeps its space
/// at that node, once (SPEC §6.3).
#[test]
fn a_space_part_of_a_hidden_node_keeps_its_space_there() {
    let template = render("body: box(slot(answer)) slot(stem);");
    let part = "task > answer { display: space; rule-lines: 3; rule-spacing: 10mm; }\n";
    let alone = world(&template, part);
    let hidden = world(
        &template,
        &format!("{part}task box {{ display: hidden; }}\n"),
    );
    let (alone, hidden) = (pages(&alone, "paper"), pages(&hidden, "paper"));
    for word in ["Stem", "After"] {
        let (a, b) = (place(&alone, word).1, place(&hidden, word).1);
        assert!((a.to_pt() - b.to_pt()).abs() < 0.01, "{word}: {a:?}, {b:?}");
    }
}

/// Labels and counters inside a hidden node: the variants number alike.
#[test]
fn numbers_after_a_hidden_node_do_not_change() {
    let content = CONTENT
        .replace(
            "#answer[SECRET",
            "#answer[#figure(caption: [SECRETCAPTION])[In] <fig:in>\n\nSECRET",
        )
        .replace(
            "After.",
            "#figure(caption: [Next])[Out] <fig:out>\n\nAfter @fig:out.",
        );
    let world = world_of(
        &format!(
            "figure {{ placement: here; }}\n{}",
            render("body: slot(stem) box(slot(answer));")
        ),
        "task box { display: hidden; }\n",
        &content,
    );
    assert_nothing_leaks(&world, "numbers");
    assert!(shown(&pages(&world, "paper")).contains("AfterFigure2."));
    assert_same_place(&world, "After");
}

/// The words of a field that only a hidden node shows are searched for in
/// the written file, as the words of hidden content are.
#[test]
fn the_text_of_a_hidden_nodes_field_is_a_leak_elsewhere() {
    let answer = "the resultant force on the trolley is zero throughout";
    let content = CONTENT.replace("SECRETVERDICT", answer).replace(
        "#element",
        &format!("#doc(subject: \"{answer}\")\n\n#element"),
    );
    let template = render("body: slot(stem) box(field(verdict));");
    for (rules, leaks) in [("task box { display: hidden; }\n", 1), ("", 0)] {
        let world = world_of(&template, rules, &content);
        for target in [Target::Pdf, Target::Docx, Target::Pptx] {
            let found = folio::check_leaks(&world, target, Some(&name("paper")), None).unwrap();
            let codes: Vec<_> = found.iter().filter_map(|d| d.code.as_deref()).collect();
            assert_eq!(codes, vec![LEAK_TEXT; leaks], "{target:?}: {found:?}");
        }
    }
}

const SENTENCE: &str = "the resultant force on the trolley is zero throughout";

/// The leaks found when the verdict is a sentence that the document's
/// subject repeats, by the paper's rules.
fn subject_leaks(template: &str, rules: &str) -> usize {
    let content = CONTENT.replace("SECRETVERDICT", SENTENCE).replace(
        "#element",
        &format!("#doc(subject: \"{SENTENCE}\")\n\n#element"),
    );
    let world = world_of(template, rules, &content);
    folio::check_leaks(&world, Target::Pdf, Some(&name("paper")), None)
        .unwrap()
        .len()
}

/// So are those of a field in a line, a label or a trailer.
#[test]
fn text_hidden_in_a_line_is_a_leak_elsewhere() {
    let line = render("body: slot(stem) box(\"Rule: \" strong(field(verdict)));");
    for mode in ["hidden", "none", "placeholder(\"[blank]\")"] {
        assert_eq!(
            subject_leaks(&line, &format!("task strong {{ display: {mode}; }}\n")),
            1,
            "{mode}"
        );
    }
    assert_eq!(subject_leaks(&line, ""), 0);

    let label =
        render("body: slot(stem) box(shape(circle((0, 0), 1), label: field(verdict)) field(law));");
    assert_eq!(
        subject_leaks(&label, "task shape label { display: none; }\n"),
        1
    );
    assert_eq!(subject_leaks(&label, ""), 0);

    // A trailer that hides something else does not hide that the template
    // hides the verdict, and one that shows the verdict shows it.
    let both = |trailer: &str| {
        format!(
            "{}task {{ trailer: {trailer}; }}\n",
            render("body: slot(stem) box(field(verdict));")
        )
    };
    let rules = "task box { display: hidden; }\ntask strong { display: hidden; }\n";
    assert_eq!(subject_leaks(&both("strong(\"mark\")"), rules), 1);
    assert_eq!(subject_leaks(&both("field(verdict)"), rules), 0);
}

/// Words of the template that one element hides and another shows are no
/// leak.
#[test]
fn words_of_a_template_that_another_element_shows_are_no_leak() {
    let words = "Show every step of your working in the space provided below";
    let content = format!("{CONTENT}\n#task(class: \"open\")[#stem[Two.] #answer[Three.]]\n");
    let world = world_of(
        &render(&format!("body: slot(stem) box(\"{words}\");")),
        "task.open box { display: hidden; }\n",
        &content,
    );
    let found = folio::check_leaks(&world, Target::Pdf, Some(&name("paper")), None).unwrap();
    assert!(found.is_empty(), "{found:?}");
}

/// Its space is not taken a second time after the body.
#[test]
fn a_space_part_shown_in_a_line_too_keeps_one_space() {
    let part = "task > answer { display: space; rule-lines: 3; rule-spacing: 10mm; }\n";
    let hidden = format!("{part}task box {{ display: hidden; }}\n");
    let once = world(&render("body: slot(stem) box(slot(answer));"), &hidden);
    let twice = world(
        &render("body: slot(stem) field(answer) box(slot(answer));"),
        &hidden,
    );
    let after = |world: &World| place(&pages(world, "paper"), "After").1.to_pt();
    assert!((after(&once) - after(&twice)).abs() < 0.01);
}

/// `visibility: hidden` draws nothing of the block either.
#[test]
fn an_invisible_node_draws_no_grid() {
    let shapes = |mode: &str| {
        let world = world(
            &render("body: slot(stem) box(slot(answer));"),
            &format!("task box {{ background-grid: 5mm; {mode} }}\n"),
        );
        folio::pages(&world, Target::Pdf, Some(&name("paper")))
            .unwrap()
            .unwrap()
            .pages
            .iter()
            .map(|page| format!("{:?}", page.fragment).matches("Shape").count())
            .sum::<usize>()
    };
    assert!(shapes("") > 0);
    assert_eq!(shapes("visibility: hidden;"), 0);
    assert_eq!(shapes("display: hidden;"), 0);
}

/// A placeholder in the line of a run-in element runs in.
#[test]
fn a_placeholder_in_a_run_in_element_stays_in_the_line() {
    let content = "#element lead() { kind: block; body: inline }\n\n\
                   #lead[SECRETLEAD]\n\nText after it.\n";
    let world = world_of(
        "lead { display: run-in; }\nrender lead { body: strong(slot()); }\n",
        "lead strong { display: placeholder(\"[blank]\"); }\n",
        content,
    );
    assert_nothing_leaks(&world, "run-in");
    assert_eq!(diagnostics(&world), [] as [String; 0]);
    let paper = pages(&world, "paper");
    assert_eq!(place(&paper, "[blank]").1, place(&paper, "Text").1);
}

/// A hidden header stays inside its element's frame in Word: the header
/// and the body are rows of one table, as where it is shown.
#[test]
fn a_hidden_header_stays_in_its_frame_in_word() {
    let template = format!(
        "task {{ border: 1pt solid; padding: 2mm; }}\n{}",
        render("header: field(law); body: slot(stem);")
    );
    for rules in [
        "",
        "task header { display: hidden; }\n",
        "task header { display: space; }\n",
        "task header { display: placeholder(\"[blank]\"); }\n",
    ] {
        let world = world(&template, rules);
        let compiled = folio::compile(&world, Target::Docx, Some(&name("paper"))).unwrap();
        let bytes = compiled.output.unwrap().to_vec();
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
        let mut document = String::new();
        (archive.by_name("word/document.xml").unwrap())
            .read_to_string(&mut document)
            .unwrap();
        assert_eq!(
            document.matches("</w:tr>").count(),
            2,
            "{rules}: {document}"
        );
    }
}

/// A rule that hides a header hides a part named `header` too: the header
/// keeps the space of both once, wherever the template shows the part.
#[test]
fn a_part_named_header_is_hidden_once() {
    for template in [
        "header: field(header); body: slot(stem);",
        "header: \"Law: \" field(header); body: slot(stem) slot(header);",
        "body: slot(stem) box(slot(header));",
    ] {
        for mode in ["hidden", "space", "placeholder(\"[blank]\")"] {
            let world = world_of(
                &render(template),
                &format!("task header {{ display: {mode}; }}\n"),
                &CONTENT.replace("law:", "header:"),
            );
            assert_nothing_leaks(&world, &format!("{template} {mode}"));
            if mode == "hidden" && !template.contains("slot(stem) slot") {
                let after = |variant: &str| place(&pages(&world, variant), "After.");
                assert_eq!(after("paper"), after("key"), "{template}");
            }
        }
    }
}

/// Neither does one that a node in a line held first.
#[test]
fn content_a_node_in_a_line_holds_is_not_shown_by_a_later_one() {
    let template = render("body: slot(stem) box(strong(field(law))) box(slot(law) \"end\");");
    for mode in ["hidden", "space", "placeholder(\"[blank]\")"] {
        let world = world(&template, &format!("task strong {{ display: {mode}; }}\n"));
        assert_nothing_leaks(&world, mode);
        assert!(shown(&pages(&world, "paper")).contains("end"));
    }
    // What a node before it shows stays shown.
    let template = render("body: slot(stem) box(slot(law)) box(strong(field(law)) \"end\");");
    let world = world(&template, "task strong { display: hidden; }\n");
    assert!(shown(&pages(&world, "paper")).contains("SECRETLAW"));
}

/// A label shows none of the content that a node holds, wherever it stands.
#[test]
fn a_label_shows_nothing_of_held_content() {
    let disc = "stack(shape(circle((0, 0), 1), label: field(law)))";
    for body in [
        format!("body: slot(stem) box(slot(law)) {disc};"),
        format!("body: slot(stem) {disc} box(slot(law));"),
        format!("body: slot(stem) {disc} box(strong(field(law)));"),
    ] {
        for rules in [
            "task box, task strong { display: hidden; }\n",
            "task box, task strong { display: placeholder(\"[blank]\"); }\n",
        ] {
            let world = world(&render(&body), rules);
            assert!(shown(&pages(&world, "key")).contains("SECRETLAW"));
            assert_nothing_leaks(&world, &body);
        }
    }
}

/// The template of a note is set in blocks, which keep their room in the
/// margin.
#[test]
fn a_hidden_node_of_a_margin_note_keeps_its_room() {
    let content = "#element rem(more: str) { kind: note; body: blocks }\n\n\
                   Text#rem(more: \"MORE\")[SECRETNOTE] here.\n\nAfter.\n";
    let world = world_of(
        "page { margin-outer: 60mm; margin-column: outer width 45mm; }\n\
         render rem { body: \"Note\" box(slot()) field(more); }\n",
        "rem box { display: hidden; }\n",
        content,
    );
    assert_nothing_leaks(&world, "note");
    assert_eq!(diagnostics(&world), [] as [String; 0]);
    for word in ["Note", "MORE"] {
        assert_same_place(&world, word);
    }
}

/// Lists show of a title what the page shows: nothing of a hidden one, and
/// the text that stands for one replaced.
#[test]
fn lists_follow_the_nodes_that_hold_a_title() {
    let figures = |rules: &str| {
        let world = world_of(
            "figure { placement: here; }\n\
             render figure { body: slot() box(field(caption)); }\n",
            rules,
            "#list-of(target: figure)\n\n#figure(caption: [SECRETCAPTION])[Inside]\n",
        );
        assert!(shown(&pages(&world, "key")).starts_with("SECRETCAPTION"));
        shown(&pages(&world, "paper"))
    };
    assert_eq!(figures("figure box { display: hidden; }\n"), "Inside");
    let replaced = figures("figure box { display: placeholder(\"[gap]\"); }\n");
    assert!(replaced.starts_with("[gap]"), "{replaced}");

    let headings = |rules: &str| {
        let world = world_of(
            "render heading { body: counter() \" \" box(slot()); }\n",
            rules,
            "#outline(target: heading)\n\n= SECRETTITLE\n",
        );
        shown(&pages(&world, "paper"))
    };
    let replaced = headings("heading box { display: placeholder(\"[gap]\"); }\n");
    assert_eq!(replaced.matches("[gap]").count(), 2, "{replaced}");
    let hidden = headings("heading box { display: hidden; }\n");
    assert!(!hidden.contains("SECRET"), "{hidden}");
}

/// A list with a body shows a field as the element's template does: nothing
/// of one that a hidden node alone shows.
#[test]
fn a_list_with_a_body_leaves_out_a_hidden_field() {
    let content = format!("{CONTENT}\n#list-of(task)[Listed #field(\"verdict\")]\n");
    let template = render("body: slot(stem) box(field(verdict));");
    for (rules, count) in [("", 2), ("task box { display: hidden; }\n", 0)] {
        let shown = shown(&pages(&world_of(&template, rules, &content), "paper"));
        assert!(shown.contains("Listed"), "{rules}: {shown}");
        assert_eq!(
            shown.matches("SECRETVERDICT").count(),
            count,
            "{rules}: {shown}"
        );
    }
}

/// A package's element that shows only a placeholder's text exports it, in
/// a block or in a line.
#[test]
fn a_placeholder_is_content_to_a_mapping() {
    for node in ["strong", "box"] {
        let mut world = world_of(
            &format!("render house.lead {{ body: {node}(slot()); }}\n"),
            &format!("house.lead {node} {{ display: placeholder(\"[blank]\"); }}\n"),
            "#house.lead[SECRETLEAD]\n",
        );
        let manifest = world.manifest_text().to_string();
        world
            .set_manifest(&format!(
                "{manifest}\n[components]\n\"@school/house\" = {{ path = \"house\" }}\n"
            ))
            .unwrap();
        world
            .set_file(
                "house/folio-package.toml",
                b"[package]\nname = \"@school/house\"\nversion = \"1.0.0\"\n\
                  folio-component = \"1\"\nedition = \"2027\"\n\n\
                  [mappings.lead]\nfallback = \"text\"\n"
                    .to_vec(),
            )
            .unwrap();
        world
            .set_source(
                "house/lib.fol",
                "#element lead() { kind: block; body: inline }\n",
            )
            .unwrap();
        for target in [Target::Docx, Target::Pptx] {
            let compiled = folio::compile(&world, target, Some(&name("paper"))).unwrap();
            let text =
                folio_ooxml::extract::extract_text(compiled.output.as_deref().unwrap()).unwrap();
            let text = format!("{text:?}");
            assert!(
                text.contains("[blank]") && !text.contains("SECRET"),
                "{text}"
            );
        }
    }
}

/// Content a node in a line holds is not shown after a header without a
/// body, nor by a later node of an inline element's template.
#[test]
fn content_held_without_a_block_stays_held() {
    let header = render("header: \"H \" strong(field(law));");
    let world = world_of(
        &header,
        "task strong { display: hidden; }\n",
        "#element task(law: content) { kind: block; body: blocks }\n\n\
         #task(law: [SECRETLAW])[Shown.]\n",
    );
    assert_nothing_leaks(&world, "header");
    assert!(shown(&pages(&world, "paper")).contains("Shown."));

    let content = "#element w(law: content) { kind: inline; body: inline }\n\n\
                   A #w(law: [SECRETLAW])[word] here.\n";
    for node in ["box", "row", "stack", "grid", "strong"] {
        let world = world_of(
            &format!("render w {{ body: {node}(field(law)) \" mid \" field(law) slot(); }}\n"),
            &format!("w {node} {{ display: hidden; }}\n"),
            content,
        );
        assert_nothing_leaks(&world, node);
        assert!(shown(&pages(&world, "paper")).contains("midword"));
    }
}

/// A list shows nothing for a title that no text on the page stands for.
#[test]
fn a_list_leaves_out_a_title_no_text_stands_for() {
    for rules in [
        "figure box { display: hidden; }\n\
         figure box box { display: placeholder(\"[gap]\"); }\n",
        "figure box box { display: placeholder(\"\"); }\n",
    ] {
        let world = world_of(
            "figure { placement: here; }\n\
             render figure { body: slot() box(\"x\" box(field(caption))); }\n",
            rules,
            "#list-of(target: figure)\n\n#figure(caption: [SECRETCAPTION])[Inside]\n",
        );
        let text = shown(&pages(&world, "paper"));
        assert!(text.starts_with("Inside"), "{rules}: {text}");
    }
}

/// The words of a template are not the element's to hide: a page header
/// may say them too.
#[test]
fn words_of_a_template_elsewhere_in_the_file_are_no_leak() {
    let words = "Show every step of your working in the space provided below";
    for mode in ["none", "hidden"] {
        let world = world(
            &format!(
                "page header {{ content: \"{words}\"; }}\n{}",
                render(&format!("body: slot(stem) box(\"{words}\");"))
            ),
            &format!("task box {{ display: {mode}; }}\n"),
        );
        assert_no_leak_found(&world);
    }
}

#[track_caller]
fn assert_no_leak_found(world: &World) {
    for target in [Target::Pdf, Target::Docx, Target::Pptx, Target::Live] {
        let found = folio::check_leaks(world, target, Some(&name("paper")), None).unwrap();
        assert!(found.is_empty(), "{target:?}: {found:?}");
    }
}

/// A part of the paper written for an Office target, as text.
fn office_part(world: &World, target: Target, part: &str) -> String {
    let compiled = folio::compile(world, target, Some(&name("paper"))).unwrap();
    let bytes = compiled.output.unwrap().to_vec();
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut text = String::new();
    (archive.by_name(part).unwrap())
        .read_to_string(&mut text)
        .unwrap();
    text
}

/// A cell shown as a space, or empty with a least height, has its border in
/// Word once, on the cell: the empty paragraph in it draws none (#1813).
#[test]
fn a_space_cell_draws_its_border_once_in_word() {
    let template = format!(
        "task cell:nth-col(2) {{ border: 1pt solid #aa0000; background: #ffeeee; \
         padding: 2mm; }}\n{}",
        render("body: grid(slot(stem), slot(answer), columns: 1fr 1fr);")
    );
    let answer = CONTENT.find("SECRETANSWER").unwrap();
    let empty = format!("{}]\n]\n\nAfter.\n", &CONTENT[..answer]);
    for (rules, content) in [
        ("task cell:nth-col(2) { display: space; }\n", CONTENT),
        (
            "task cell:nth-col(2) { display: space; space-height: 20mm; }\n",
            CONTENT,
        ),
        ("task cell:nth-col(2) { min-height: 20mm; }\n", &empty),
    ] {
        let world = world_of(&template, rules, content);
        let document = office_part(&world, Target::Docx, "word/document.xml");
        let styles = office_part(&world, Target::Docx, "word/styles.xml");
        assert!(!document.contains("SECRETANSWER"), "{rules}");
        assert!(
            document.contains("w:lineRule=\"exact\""),
            "{rules}: {document}"
        );
        assert!(!document.contains("<w:pBdr>"), "{rules}: {document}");
        assert!(!styles.contains("<w:pBdr>"), "{rules}: {styles}");
        // The cell's own, there or in the table's style.
        assert!(
            document.contains("AA0000") || styles.contains("AA0000"),
            "{rules}: {document}"
        );
    }
    // One that stands in no table has no other border, also in an element
    // that Word gets as a table.
    for (template, content) in [
        ("", "Before.\n\n#cell[SECRETANSWER]\n\nAfter.\n"),
        (
            "task { background: #eeeeee; }\n\
             render task { header: field(verdict); body: slot(answer); }\n",
            "#element task(verdict: str = \"\") {\n  kind: block\n  body: slots(answer: blocks)\n}\n\n\
             #task(verdict: \"Head\")[\n  #answer[#cell[SECRETANSWER]]\n]\n",
        ),
    ] {
        let world = world_of(
            &format!("cell {{ border: 1pt solid #aa0000; }}\n{template}"),
            "cell { display: space; space-height: 20mm; }\n",
            content,
        );
        let document = office_part(&world, Target::Docx, "word/document.xml");
        let styles = office_part(&world, Target::Docx, "word/styles.xml");
        assert!(
            document.contains("AA0000") || styles.contains("AA0000"),
            "{document}"
        );
    }
}

/// A header, or a box in one, shown as a space has its fill and borders in
/// PowerPoint, as a shown one does, and its ruled lines are drawn (#1813,
/// #1875).
#[test]
fn a_space_header_keeps_its_box_in_powerpoint() {
    let content = on_a_slide();
    let boxed = "background: #ffcccc; border: 1pt solid #aa0000; padding: 2mm;";
    let header = format!(
        "task header {{ {boxed} }}\n{}",
        render("header: field(law); body: slot(stem);")
    );
    let inside = format!(
        "task header {{ background: #ccddff; }}\ntask header box {{ {boxed} }}\n{}",
        render("header: box(field(law)); body: slot(stem);")
    );
    // How many shapes have the box's fill, and the header's.
    let fills = |template: &str, rules: &str| {
        let world = world_of(template, rules, &content);
        let slide = office_part(&world, Target::Pptx, "ppt/slides/slide1.xml");
        assert_eq!(
            slide.contains("SECRETLAW"),
            rules.is_empty(),
            "{rules}: {slide}"
        );
        let key = folio::BuildKey {
            variant: Some(name("paper")),
            version: None,
            target: Target::Pptx,
        };
        let lines = slide.matches("ruled lines\"").count();
        assert_eq!(lines > 0, rules.contains("space; rule-lines"), "{slide}");
        let left_out = folio::export_report(&world, [key])
            .unwrap()
            .iter()
            .flat_map(|report| report.items.iter())
            .filter(|item| {
                matches!(&item.item, folio::ReportItem::Unsupported { property, .. }
                    if property == "rule-lines")
            })
            .count();
        (
            slide.matches("FFCCCC").count(),
            slide.matches("AA0000").count(),
            slide.matches("CCDDFF").count(),
            left_out,
        )
    };
    let shown = fills(&header, "");
    assert!(shown.0 > 0 && shown.1 > 0, "{shown:?}");
    assert_eq!(fills(&header, "task header { display: space; }\n"), shown);
    assert_eq!(
        fills(&header, "task header { display: space; rule-lines: 3; }\n"),
        shown
    );
    // `hidden` draws nothing of it.
    assert_eq!(
        fills(&header, "task header { display: hidden; rule-lines: 3; }\n"),
        (0, 0, 0, 0)
    );
    let shown = fills(&inside, "");
    assert!(shown.0 > 0 && shown.2 > 0, "{shown:?}");
    assert_eq!(
        fills(&inside, "task header box { display: space; }\n"),
        shown
    );
    // The header around a hidden box keeps its own.
    assert_eq!(
        fills(&inside, "task header box { display: hidden; }\n"),
        (0, 0, shown.2, 0)
    );
}

/// [`CONTENT`] on a slide, without its formula, whose fallback would draw
/// the boxes around it twice.
fn on_a_slide() -> String {
    let (element, blocks) = CONTENT.split_at(CONTENT.find("Before.").unwrap());
    format!("{element}#slide[\n{blocks}]\n").replace(" $x$", "")
}

/// Text beside a space in a header stands in PowerPoint where layout sets
/// it, not in the space, and a space that is all of its element keeps its
/// height (#1813).
#[test]
fn text_beside_a_space_in_a_header_keeps_its_place_in_powerpoint() {
    // The shape that holds `what`, and the number after `name` in it.
    let shape = |slide: &str, what: &str| {
        (slide.split("<p:sp>").skip(1))
            .find(|shape| shape.contains(what))
            .unwrap_or_else(|| panic!("no {what}: {slide}"))
            .to_owned()
    };
    let number = |shape: &str, name: &str| -> i64 {
        let rest = shape.split(&format!(" {name}=\"")).nth(1).unwrap();
        rest.split('"').next().unwrap().parse().unwrap()
    };
    let slide = |template: &str, rules: &str, content: &str| {
        let world = world_of(template, rules, content);
        office_part(&world, Target::Pptx, "ppt/slides/slide1.xml")
    };
    let content = on_a_slide();
    let boxed = "task box { background: #ffcccc; padding: 4mm; }\n";
    let blank = "task box { display: space; space-height: 20mm; }\n";

    // Below a blank box.
    let template = format!(
        "{boxed}{}",
        render("header: box(field(law)) field(verdict); body: slot(stem);")
    );
    let below = slide(&template, blank, &content);
    let height = number(&shape(&below, "FFCCCC"), "cy");
    let inset = number(&shape(&below, "SECRETVERDICT"), "tIns");
    assert!(inset >= height, "{inset} in {height}: {below}");

    // Above one, in a cell of a row: in the cell, not in the box.
    let template = format!(
        "{boxed}{}",
        render("header: row(field(verdict) box(field(law)), \"x\"); body: slot(stem);")
    );
    let above = slide(&template, blank, &content);
    let text = shape(&above, "SECRETVERDICT");
    assert!(
        number(&text, "y") < number(&shape(&above, "FFCCCC"), "y"),
        "{above}"
    );

    // Below one, in a cell, and beside a box that shows its text.
    for header in [
        "row(box(field(law)) field(verdict), \"x\")",
        "box(field(law)) badge(field(verdict))",
        "\"First\" box(field(law)) field(verdict)",
    ] {
        let template = format!(
            "{boxed}task badge {{ background: #ccffcc; }}\n{}",
            render(&format!("header: {header}; body: slot(stem);"))
        );
        let below = slide(&template, blank, &content);
        let text = shape(&below, "SECRETVERDICT");
        let blank = shape(&below, "FFCCCC");
        assert!(
            number(&text, "y") + number(&text, "tIns")
                >= number(&blank, "y") + number(&blank, "cy"),
            "{header}: {below}"
        );
    }

    // Below one that draws nothing, above one that draws its box.
    let template = render("header: box(field(law)) \"First\" stack(\"x\"); body: slot(stem);");
    let rules = "task box { display: space; space-height: 20mm; }\n\
                 task stack { background: #ffcccc; display: space; space-height: 10mm; }\n";
    let between = slide(&template, rules, &content);
    let first = shape(&between, "First");
    let start = number(&first, "y") + number(&first, "tIns");
    assert!(
        start >= number(&first, "y") + 18 * 36_000
            && start < number(&shape(&between, "FFCCCC"), "y"),
        "{between}"
    );

    // Below one that draws nothing, in a box around both.
    let template = render("header: badge(box(field(law)) \"First\"); body: slot(stem);");
    let rules = "task box { display: space; space-height: 20mm; }\n\
                 task badge { background: #ffcccc; }\n";
    let within = slide(&template, rules, &content);
    let first = shape(&within, "First");
    assert!(number(&first, "tIns") >= 18 * 36_000, "{within}");

    // Below one in a cell that shows another box above it: not in that box.
    let template = format!(
        "{boxed}task stack {{ background: #ccffcc; padding: 2mm; }}\n{}",
        render(
            "header: row(stack(field(verdict)) box(field(law)) \"Last\", \"x\"); \
             body: slot(stem);"
        )
    );
    let below = slide(&template, blank, &content);
    let (other, last) = (shape(&below, "CCFFCC"), shape(&below, "Last"));
    let blank_box = shape(&below, "FFCCCC");
    assert_eq!(
        number(&shape(&below, "SECRETVERDICT"), "y"),
        number(&other, "y"),
        "{below}"
    );
    assert!(
        number(&last, "y") + number(&last, "tIns")
            >= number(&blank_box, "y") + number(&blank_box, "cy"),
        "{below}"
    );

    // Below each of two slots that are blank.
    let template = render("header: slot(answer) \"First\" slot(note) \"Last\"; body: slot(stem);");
    let rules = "task answer { background: #ffcccc; display: space; space-height: 20mm; }\n\
                 task note { background: #ccffcc; display: space; space-height: 20mm; }\n";
    let three = (content.replace("answer: blocks)", "answer: blocks, note: blocks)"))
        .replace("#answer[", "#note[Note.]\n  #answer[");
    let both = slide(&template, rules, &three);
    let [one, first, two, last] =
        ["FFCCCC", "First", "CCFFCC", "Last"].map(|what| shape(&both, what));
    let start = |shape: &str| number(shape, "y") + number(shape, "tIns");
    let foot = |shape: &str| number(shape, "y") + number(shape, "cy");
    assert!(start(&first) >= foot(&one), "{both}");
    assert!(number(&two, "y") > start(&first), "{both}");
    assert!(start(&last) >= foot(&two), "{both}");

    // Above a table with a blank box in a cell.
    let template = render("header: \"First\" slot(answer) \"Last\"; body: slot(stem);");
    let rules = ".blank { background: #ffcccc; display: space; space-height: 20mm; }\n";
    let answer = content.find("#answer[").unwrap() + "#answer[".len();
    let table = format!(
        "{}#grid(column-tracks: (1fr, 1fr))[#cell[One] #cell[#section(class: \"blank\")[Two]]]{}",
        &content[..answer],
        &content[answer + content[answer..].find(']').unwrap()..],
    );
    let above = slide(&template, rules, &table);
    let first = shape(&above, "First");
    assert!(
        number(&first, "y") + number(&first, "tIns") < number(&shape(&above, "FFCCCC"), "y"),
        "{above}"
    );

    let world = world_of(&template, rules, &table);
    let key = folio::BuildKey {
        variant: Some(name("paper")),
        version: None,
        target: Target::Pptx,
    };
    let report = format!("{:?}", folio::export_report(&world, [key]).unwrap());
    assert!(!report.contains("\"background\""), "{report}");

    // A header that is all of its element.
    let template = format!(
        "task header {{ background: #ffcccc; }}\n{}",
        render("header: field(law); body: slot(stem);")
    );
    let content = content.replace("#stem[Stem.]", "#stem[]");
    let whole = slide(
        &template,
        "task header { display: space; space-height: 40mm; }\n",
        &content,
    );
    // In EMU, 36,000 to the millimetre, on a slide that may be scaled.
    let height = number(&shape(&whole, "FFCCCC"), "cy");
    assert!(height >= 40 * 36_000, "{height}: {whole}");
}

/// Text in a header that shows a box stands in PowerPoint in the box or
/// beside it, as layout sets it, not over it (#1839).
#[test]
fn text_beside_a_box_in_a_header_stands_outside_it_in_powerpoint() {
    let content = on_a_slide();
    for header in [
        "\"First\" box(field(law)) field(verdict)",
        "\"First\" box(field(law)) badge(field(verdict))",
        "row(\"First\" box(field(law)) field(verdict), \"x\")",
        "badge(\"First\" box(field(law)) field(verdict))",
    ] {
        let template = format!(
            "task box {{ background: #ffcccc; padding: 4mm; }}\n\
             task badge {{ background: #ccffcc; padding: 2mm; }}\n{}",
            render(&format!("header: {header}; body: slot(stem);"))
        );
        let world = world_of(&template, "", &content);
        let slide = office_part(&world, Target::Pptx, "ppt/slides/slide1.xml");
        let shape = |what: &str| {
            (slide.split("<p:sp>").skip(1))
                .find(|shape| shape.contains(what))
                .unwrap_or_else(|| panic!("{header}: no {what}: {slide}"))
        };
        let number = |what: &str, name: &str| -> i64 {
            let rest = shape(what).split(&format!(" {name}=\"")).nth(1).unwrap();
            rest.split('"').next().unwrap().parse().unwrap()
        };
        let start = |what: &str| number(what, "y") + number(what, "tIns");
        let top = number("FFCCCC", "y");
        let foot = top + number("FFCCCC", "cy");
        assert!(start("First") < top, "{header}: {slide}");
        // Inside the box's padding of 4 mm, on a slide that may be scaled.
        assert!(start("SECRETLAW") >= top + 4 * 36_000, "{header}: {slide}");
        assert!(start("SECRETLAW") < foot, "{header}: {slide}");
        assert!(start("SECRETVERDICT") >= foot, "{header}: {slide}");
        for (one, other) in [("First", "SECRETLAW"), ("SECRETLAW", "SECRETVERDICT")] {
            assert!(!shape(one).contains(other), "{header}: {slide}");
        }
    }
}

/// Text below a box that a later step uncovers stands in its place on
/// both steps (#1839).
#[test]
fn text_below_a_hidden_box_in_a_header_stays_in_place_in_powerpoint() {
    let content = "#element task() {\n  kind: block\n  body: slots(stem: blocks, head: blocks)\n}\n\n\
                   #slide[\n#task[\n  #head[\n    First\n\n    \
                   #uncover(\"2-\")[#section(class: \"b\")[Later]]\n\n    Last\n  ]\n  \
                   #stem[Stem.]\n]\n]\n";
    let world = world_of(
        &format!(
            ".b {{ background: #ffcccc; padding: 4mm; }}\n{}",
            render("header: slot(head); body: slot(stem);")
        ),
        "",
        content,
    );
    let slide = office_part(&world, Target::Pptx, "ppt/slides/slide1.xml");
    // The step before and the step after are copies on one slide.
    let insets: Vec<_> = (slide.split("<p:sp>"))
        .filter(|shape| shape.contains("<a:t>Last</a:t>"))
        .filter_map(|shape| shape.split(" tIns=\"").nth(1)?.split('"').next())
        .collect();
    let [before, after] = insets[..] else {
        panic!("{insets:?}: {slide}");
    };
    assert_eq!(before, after, "{slide}");
    assert_ne!(before, "0", "{slide}");
    assert_eq!(slide.matches("FFCCCC").count(), 1, "{slide}");
}

/// A content field that a node hides counts where it is written for the
/// numbering group, whichever variant hides it.
#[test]
fn a_hidden_field_counts_before_those_after_it() {
    let content = "#element task() {\n  kind: block\n  \
                   body: slots(law: blocks, note: blocks, stem: blocks)\n}\n\n\
                   #task[\n  #law[#figure(caption: [One])[A.] <one>]\n  \
                   #note[#figure(caption: [Two])[B.] <two>]\n  #stem[Stem.]\n]\n\n\
                   See @two.\n";
    let world = world_of(
        &render("body: slot(stem) box(slot(law)) slot(note);"),
        "task box { display: hidden; }\n",
        content,
    );
    assert_eq!(diagnostics(&world), [] as [String; 0]);
    for variant in ["paper", "key"] {
        let text = folio::text(&world, Target::Pdf, Some(&name(variant)))
            .unwrap()
            .unwrap();
        let last = text.paragraphs.last().map(|p| p.shaped.text());
        assert_eq!(last, Some("See Figure\u{a0}2."), "{variant}");
    }
}

/// A list shows no number that a node of the instance's template hides.
#[test]
fn a_list_leaves_out_a_hidden_number() {
    let content = "#element task(marks: int = 0) {\n  kind: block\n  body: blocks\n}\n\n\
                   #task(marks: 737)[Stem.]\n\n#list-of(task)[Worth #field(\"marks\").]\n";
    let world = world_of(
        &render("body: slot(body) box(field(marks));"),
        "task box { display: hidden; }\n",
        content,
    );
    let last = |variant: &str| {
        let text = folio::text(&world, Target::Pdf, Some(&name(variant)))
            .unwrap()
            .unwrap();
        let last = text.paragraphs.last().unwrap();
        last.shaped.text().to_string()
    };
    assert!(last("key").contains("737"), "{}", last("key"));
    assert!(!last("paper").contains("737"), "{}", last("paper"));
}
