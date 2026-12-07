//! The Select stage (SPEC §2.1, §6.2, §6.3) through the pipeline: what
//! each variant shows by `display`, `show-only`, `#in-variant` and
//! `#except-variant`, placeholders, the references to what a variant does
//! not show (§4.5), and the lint `variant-condition`.

use folio::{Compiled, Name, Severity, Target, World};

fn manifest(extra: &str) -> String {
    format!(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
         lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n{extra}\n\
         [variants.exam]\ntargets = [\"pdf\"]\n\n\
         [variants.markscheme]\ntargets = [\"pdf\"]\nstyles = [\"styles/markscheme.fsty\"]\n"
    )
}

fn world(style: &str, markscheme: &str, text: &str) -> World {
    world_with("", style, markscheme, text)
}

fn world_with(extra: &str, style: &str, markscheme: &str, text: &str) -> World {
    let mut world = World::new(&manifest(extra)).unwrap();
    world.set_source("styles/main.fsty", style).unwrap();
    world
        .set_source("styles/markscheme.fsty", markscheme)
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

fn name(variant: &str) -> Name {
    Name::new(variant).unwrap()
}

/// The text of every paragraph a variant sets.
fn paragraphs(world: &World, variant: &str) -> Vec<String> {
    folio::text(world, Target::Pdf, Some(&name(variant)))
        .unwrap()
        .unwrap()
        .paragraphs
        .iter()
        .map(|p| p.shaped.text().replace('\u{a0}', "~"))
        .collect()
}

fn compile(world: &World, variant: &str) -> Compiled {
    folio::compile(world, Target::Pdf, Some(&name(variant))).unwrap()
}

/// Each diagnostic of a variant's build: its severity, code and message.
fn diagnostics(world: &World, variant: &str) -> Vec<(Severity, String, String)> {
    compile(world, variant)
        .diagnostics
        .iter()
        .map(|d| {
            (
                d.severity,
                d.code.as_deref().unwrap_or_default().to_string(),
                d.message.to_string(),
            )
        })
        .collect()
}

/// The document tree a variant shows, as text.
fn selected(world: &World, variant: &str) -> String {
    folio::select(world, Target::Pdf, Some(&name(variant)))
        .unwrap()
        .unwrap()
        .repr()
}

/// SPEC §6.2: one source, two variants, visibility decided by element in
/// the stylesheet. The exam leaves out the marks and the solution; the
/// mark scheme overlay shows them.
#[test]
fn the_overlay_decides_what_each_variant_shows() {
    let world = world(
        "figure.solution { display: none; }\nstrong.mark { display: none; }\n",
        "@variant markscheme {\n  figure.solution { display: block; }\n  \
         strong.mark { display: inline; }\n}\n",
        "A ball falls for 2 s. Find its speed. #strong(class: \"mark\")[[2]]\n\n\
         #figure(class: \"solution\")[SOLUTION: 19.6 m/s.]\n\n\
         Next question.\n",
    );
    assert_eq!(
        paragraphs(&world, "exam"),
        ["A ball falls for 2 s. Find its speed.", "Next question."]
    );
    assert_eq!(
        paragraphs(&world, "markscheme"),
        [
            "A ball falls for 2 s. Find its speed. [2]",
            "SOLUTION: 19.6 m/s.",
            "Next question."
        ]
    );
    assert!(!selected(&world, "exam").contains("SOLUTION"));
    assert!(
        diagnostics(&world, "exam").is_empty(),
        "{:?}",
        diagnostics(&world, "exam")
    );
    assert!(diagnostics(&world, "markscheme").is_empty());
}

/// A variant that hides nothing passes the document tree on as it is.
#[test]
fn a_variant_that_hides_nothing_shows_the_document_tree() {
    let world = world("", "", "= Forces\n\nA paragraph.\n");
    let document = folio::document(&world, Some(&name("exam")))
        .unwrap()
        .unwrap();
    assert_eq!(selected(&world, "exam"), document.repr());
}

/// What is left out is not counted: the numbers follow what the variant
/// shows (shared numbering is numbering groups', SPEC §6.1).
#[test]
fn what_is_left_out_is_not_counted() {
    let world = world(
        "heading { numbering: \"1.\"; }\nheading.extra { display: none; }\n\
         @variant markscheme { heading.extra { display: block; } }\n",
        "",
        "= First\n\n#heading(class: \"extra\")[Extra]\n\n= Last\n",
    );
    assert_eq!(paragraphs(&world, "exam"), ["1.~First", "2.~Last"]);
    assert_eq!(
        paragraphs(&world, "markscheme"),
        ["1.~First", "2.~Extra", "3.~Last"]
    );
}

/// `#in-variant` and `#except-variant` (SPEC §6.2, mechanism 2), inline
/// in a sentence and on a line of their own: the paragraph that would hold
/// nothing goes, and the spaces around a left-out element collapse.
#[test]
fn in_variant_and_except_variant() {
    let world = world(
        "",
        "",
        "The range is #in-variant(\"markscheme\")[7.3 m] #except-variant(\"markscheme\")[to be found].\n\n\
         #in-variant(\"markscheme\")[Accept 7.2 to 7.4 m.]\n\n\
         Next.\n",
    );
    assert_eq!(
        paragraphs(&world, "exam"),
        ["The range is to be found.", "Next."]
    );
    assert_eq!(
        paragraphs(&world, "markscheme"),
        ["The range is 7.3 m.", "Accept 7.2 to 7.4 m.", "Next."]
    );
    assert!(diagnostics(&world, "exam").is_empty());
}

/// The text every page of a variant shows, run by run.
fn shown_text(world: &World, variant: &str) -> String {
    fn runs(fragment: &folio::Fragment, out: &mut String) {
        for (_, item) in &fragment.items {
            match item {
                folio::FragmentItem::Group(group) => runs(group, out),
                folio::FragmentItem::Text(run) => {
                    out.push_str(&run.text);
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
        runs(&page.fragment, &mut out);
    }
    out
}

/// They hold blocks too (#424): several paragraphs and a display, shown
/// whole in the variant they are for and left out whole elsewhere, so no
/// glyph of them reaches the other variant's pages (SPEC §6.4), and what
/// they hold is not counted there. Inline use in a sentence is as before.
#[test]
fn in_variant_holds_blocks() {
    let world = world(
        "math { numbering: \"(1)\"; }\n",
        "",
        "The range is #in-variant(\"markscheme\")[7.3 m] here.\n\n\
         #in-variant(\"markscheme\")[\n\
         Award one mark for the method.\n\n\
         Accept a range of answers. $ R = u^2 / g $ <eq:range>\n\n\
         - either form\n\
         ]\n\n\
         #except-variant(\"markscheme\")[\n\
         Show your working.\n\n\
         Use $g = 9.8$.\n\
         ]\n\n\
         $ v = u + a t $\n\n\
         Next.\n",
    );
    assert!(
        diagnostics(&world, "exam").is_empty(),
        "{:?}",
        diagnostics(&world, "exam")
    );
    assert!(diagnostics(&world, "markscheme").is_empty());
    assert_eq!(
        paragraphs(&world, "exam"),
        [
            "The range is here.",
            "Show your working.",
            "Use \u{fffc}\u{fffc}.",
            "Next."
        ]
    );
    assert_eq!(
        paragraphs(&world, "markscheme"),
        [
            "The range is 7.3 m here.",
            "Award one mark for the method.",
            "Accept a range of answers.",
            "•~either form",
            "Next."
        ]
    );
    let exam = shown_text(&world, "exam");
    assert!(!exam.contains("mark"), "{exam}");
    assert!(!exam.contains("Accept"), "{exam}");
    let markscheme = shown_text(&world, "markscheme");
    assert!(!markscheme.contains("working"), "{markscheme}");
    // The display in the mark scheme's note is numbered there only.
    let equations = |variant: &str| {
        folio::resolve(&world, Target::Pdf, Some(&name(variant)))
            .unwrap()
            .unwrap()
            .numbers
            .iter()
            .filter(|n| n.counter == "equation")
            .count()
    };
    assert_eq!(equations("exam"), 1);
    assert_eq!(equations("markscheme"), 2);
}

/// They are elements, so a stylesheet styles them, and a stylesheet may
/// hide them in the variant they are for too.
#[test]
fn variant_conditions_are_stylable() {
    let world = world(
        "in-variant { font-weight: 700; }\n",
        "in-variant { display: none; }\n",
        "Text #in-variant(\"exam\")[for the exam].\n",
    );
    let styles = folio::styles(&world, Target::Pdf, Some(&name("exam")))
        .unwrap()
        .unwrap();
    let node = styles
        .nodes()
        .into_iter()
        .find(|n| format!("{:?}", n.name).contains("in-variant"))
        .expect("the element is styled");
    let weight = styles.value(node, "font-weight").expect("a weight");
    assert_eq!(format!("{weight:?}"), "Int(700)");
    assert_eq!(paragraphs(&world, "exam"), ["Text for the exam."]);
    // The mark scheme's overlay hides nothing that is not for it.
    assert_eq!(paragraphs(&world, "markscheme"), ["Text."]);
}

/// A condition that names no declared variant is a warning.
#[test]
fn a_condition_naming_no_variant_warns() {
    let world = world(
        "",
        "",
        "#in-variant(\"slides\")[Only on slides.]\n\nText.\n",
    );
    let found = diagnostics(&world, "exam");
    assert!(
        found.iter().any(|(s, _, m)| *s == Severity::Warning
            && m.contains("no variant `slides` is declared, so this `in-variant` is never shown")),
        "{found:?}"
    );
    assert_eq!(paragraphs(&world, "exam"), ["Text."]);
}

/// `placeholder("…")` keeps the element, numbered, and replaces all of
/// its content with the text (SPEC §6.3).
#[test]
fn a_placeholder_replaces_the_content() {
    let world = world(
        "figure { numbering: \"1\"; }\n\
         figure.solution { display: placeholder(\"Solution in the mark scheme\"); }\n\
         @variant markscheme { figure.solution { display: block; } }\n",
        "",
        "#figure(class: \"solution\", caption: [CAPTION])[SECRET working.\n\nSECOND paragraph.]\n\n\
         #figure(caption: [Shown])[Plain.]\n",
    );
    let exam = paragraphs(&world, "exam");
    assert!(
        exam.iter().any(|p| p == "Solution in the mark scheme"),
        "{exam:?}"
    );
    assert!(
        exam.iter()
            .all(|p| !p.contains("SECRET") && !p.contains("SECOND") && !p.contains("CAPTION")),
        "{exam:?}"
    );
    // The figure is still counted: the next one is figure 2.
    assert!(exam.iter().any(|p| p.contains("Figure~2")), "{exam:?}");
    let markscheme = paragraphs(&world, "markscheme");
    assert!(markscheme.iter().any(|p| p.contains("SECRET working.")));
}

/// A part takes a placeholder or `none` too: `figure > caption`.
#[test]
fn a_part_is_selected_like_an_element() {
    let world = world(
        "figure > caption { display: none; }\n\
         @variant markscheme { figure > caption { display: placeholder(\"(caption)\"); } }\n",
        "",
        "#figure(caption: [CAPTION text])[Body.]\n",
    );
    assert_eq!(paragraphs(&world, "exam"), ["Body."]);
    assert_eq!(paragraphs(&world, "markscheme"), ["Body.", "(caption)"]);
}

/// `show-only` keeps the named children of an element, whole, and the
/// children that hold one, condensed (SPEC §6.2: "stem condensed, answers
/// prominent").
#[test]
fn show_only_condenses_an_element() {
    let world = world(
        "",
        "@variant markscheme { enum-item { show-only: figure strong; } }\n",
        "+ STEM of the first question. #strong[[3]]\n\n  #figure[Answer one.]\n\
         + STEM of the second question.\n\n  #figure[Answer two.]\n\n  More STEM.\n",
    );
    let exam = paragraphs(&world, "exam");
    assert!(exam.iter().any(|p| p.contains("STEM of the first")));
    let markscheme = paragraphs(&world, "markscheme");
    assert!(
        markscheme.iter().all(|p| !p.contains("STEM")),
        "{markscheme:?}"
    );
    assert!(
        markscheme.iter().any(|p| p.contains("[3]")),
        "{markscheme:?}"
    );
    assert!(markscheme.iter().any(|p| p.contains("Answer one.")));
    assert!(markscheme.iter().any(|p| p.contains("Answer two.")));
}

/// `hidden` and `answer-space` keep the block of an element and leave its
/// content out of the document the variant shows; layout sizes the block
/// (`answer_space.rs`). Neither warns of a block.
#[test]
fn spaces_leave_the_content_out() {
    let world = world(
        "figure.a { display: answer-space; }\nfigure.h { display: hidden; }\n",
        "",
        "#figure(class: \"a\")[ANSWER one.]\n\n#figure(class: \"a\")[ANSWER two.]\n\n\
         #figure(class: \"h\")[HIDDEN.]\n\nText.\n",
    );
    let text = folio::text(&world, Target::Pdf, Some(&name("exam")))
        .unwrap()
        .unwrap();
    // The paragraphs the document's blocks hold: the spaces hold none.
    fn shown(block: &folio::TextBlock, text: &folio::Text, out: &mut Vec<String>) {
        for child in &block.children {
            match child {
                folio::TextFlow::Paragraph(i) => {
                    out.push(text.paragraphs[*i].shaped.text().to_string())
                }
                folio::TextFlow::Block(b) => shown(b, text, out),
            }
        }
    }
    let mut paragraphs = Vec::new();
    shown(&text.root, &text, &mut paragraphs);
    assert_eq!(paragraphs, ["Text."]);
    assert_eq!(text.spaces.len(), 3);
    let found = diagnostics(&world, "exam");
    assert!(found.is_empty(), "{found:?}");
}

/// A placeholder takes one string.
#[test]
fn a_placeholder_takes_one_string() {
    let world = world(
        "figure { display: placeholder(3); }\nemph { display: placeholder(); }\n",
        "",
        "#figure[Kept.]\n",
    );
    let found = diagnostics(&world, "exam");
    assert!(
        found.iter().any(|(s, _, m)| *s == Severity::Error
            && m == "wrong value for `display`: `placeholder` takes a string"),
        "{found:?}"
    );
    assert!(
        found
            .iter()
            .any(|(_, _, m)| m.contains("`placeholder` needs the text to show")),
        "{found:?}"
    );
    assert_eq!(paragraphs(&world, "exam"), ["Kept."]);
}

/// A reference to an element the variant does not show is a warning, and
/// an error in strict mode (SPEC §4.5).
#[test]
fn a_reference_to_hidden_content() {
    let style = "figure { numbering: \"1\"; }\nfigure.solution { display: none; }\n\
                 @variant markscheme { figure.solution { display: block; } }\n";
    let text = "See @fig:sol.\n\n#figure(class: \"solution\", caption: [Working])[W.] <fig:sol>\n";
    let world = world(style, "", text);
    let found = diagnostics(&world, "exam");
    let hidden: Vec<_> = found
        .iter()
        .filter(|(_, code, _)| code == "reference-hidden")
        .collect();
    assert_eq!(hidden.len(), 1, "{found:?}");
    assert_eq!(hidden[0].0, Severity::Warning);
    assert_eq!(
        hidden[0].2,
        "`<fig:sol>` names a `figure` that variant `exam` does not show, so the reference has \
         nothing to refer to"
    );
    assert!(
        found
            .iter()
            .all(|(_, _, m)| !m.contains("no element has the label")),
        "{found:?}"
    );
    assert!(diagnostics(&world, "markscheme").is_empty());

    let strict = world_with("\n[formatting]\nmode = \"strict\"\n", style, "", text);
    let found = diagnostics(&strict, "exam");
    assert!(
        found
            .iter()
            .any(|(s, code, _)| *s == Severity::Error && code == "reference-hidden"),
        "{found:?}"
    );
}

/// `#if variant == ..` choosing markup, inline or blocks, could say the
/// same with `#in-variant`; in a loop, it generates content, which is what
/// scripts are for, and code, headings (whose sections would nest inside
/// the element) and labels (which the document holds once) are left
/// alone.
#[test]
fn the_lint_suggests_mechanisms_one_and_two() {
    let world = world(
        "",
        "",
        "#if variant == \"markscheme\" [Answer.]\n\n\
         #if (variant != \"exam\") [Other.]\n\n\
         #if \"exam\" == variant [Exam.] else [Not.]\n\n\
         #if variant in (\"exam\", \"markscheme\") [Both.]\n\n\
         #for i in (1, 2) { if variant == \"markscheme\" [Generated #i.] }\n\n\
         #let note(body) = if variant == \"markscheme\" { body }\n\n\
         #if variant == \"exam\" and true [Mixed.]\n\n\
         #if variant == \"markscheme\" [= Mark scheme\n\nBlocks.]\n\n\
         #if variant == \"markscheme\" [Notes.\n\nMore notes.]\n\n\
         #if variant == \"exam\" [Answer @x.] else [Label <x>]\n\n\
         Text #if variant == \"markscheme\" [a\n\nb] more.\n\n\
         #if variant == \"markscheme\" [#heading[X]\n\nB.]\n\n\
         #if variant == \"markscheme\" [See #ref(<x>).]\n\n\
         + a\n\n#if variant == \"markscheme\" [+ b]\n\n+ c\n\n\
         #if variant == \"markscheme\" [#figure(id: <fig:ms>)[X]]\n\n\
         Text #{ if variant == \"markscheme\" [p\n\nq] } more.\n\n\
         #if variant == \"markscheme\" [A.\n\nB.] // a note\n\n\
         + a\n\n#if variant == \"markscheme\" [P.\n\nQ.]\n\n+ b\n\n\
         + a\n\n#if variant == \"markscheme\" [inline]\n\n+ b\n\n\
         #if variant == \"markscheme\" [#include \"other.fol\"]\n\n\
         Text #if variant == \"markscheme\" [#figure[X]] more.\n\n\
         #if variant == \"exam\" [$ a = b <eq:x> $] else [$ c = d <eq:x> $]\n\n\
         The answer #if variant == \"markscheme\" [is $ x = 2 $] here.\n\n\
         #let note(b) = b\n\nText #note[#if variant == \"markscheme\" [A\n\nB]] more.\n\n\
         #if variant == \"markscheme\" { [Code.] }\n",
    );
    let found: Vec<_> = diagnostics(&world, "exam")
        .into_iter()
        .filter(|(_, code, _)| code == "variant-condition")
        .map(|(s, _, m)| (s, m))
        .collect();
    assert_eq!(
        found,
        [
            (
                Severity::Warning,
                "this `if` only tests whether the variant is \"markscheme\", which the content \
                 can say without a script"
                    .to_string()
            ),
            (
                Severity::Warning,
                "this `if` only tests whether the variant is \"exam\", which the content can \
                 say without a script"
                    .to_string()
            ),
            (
                Severity::Warning,
                "this `if` only tests whether the variant is \"exam\", which the content can \
                 say without a script"
                    .to_string()
            ),
            (
                Severity::Warning,
                "this `if` only tests whether the variant is \"exam\" or \"markscheme\", which \
                 the content can say without a script"
                    .to_string()
            ),
            // Blocks, which `#in-variant` holds too (#424), but not those
            // with a heading, a list item or a label, nor blocks in running
            // text, nor any code, which may make either.
            (
                Severity::Warning,
                "this `if` only tests whether the variant is \"markscheme\", which the content \
                 can say without a script"
                    .to_string()
            ),
            // Blocks alone on their lines, with a comment after them.
            (
                Severity::Warning,
                "this `if` only tests whether the variant is \"markscheme\", which the content \
                 can say without a script"
                    .to_string()
            ),
        ]
    );
    let hints: Vec<String> = compile(&world, "exam")
        .diagnostics
        .iter()
        .filter(|d| d.code.as_deref() == Some("variant-condition"))
        .flat_map(|d| d.hints.iter().map(ToString::to_string))
        .collect();
    assert!(
        hints[0].contains("`#in-variant(\"markscheme\")[..]`"),
        "{hints:?}"
    );
    assert!(
        hints[1].contains("`#except-variant(\"exam\")[..]`"),
        "{hints:?}"
    );
    assert!(
        hints[3].contains("`@variant exam, markscheme`"),
        "{hints:?}"
    );
}

/// A placeholder on a formula replaces the formula: neither it nor its
/// source is set (SPEC §6.4).
#[test]
fn a_placeholder_replaces_a_formula() {
    let world = world(
        "math { display: placeholder(\"(answer)\"); }\n\
         @variant markscheme { math { display: auto; } }\n",
        "",
        "The speed is $v = 7.2$.\n",
    );
    let text = folio::text(&world, Target::Pdf, Some(&name("exam")))
        .unwrap()
        .unwrap();
    assert_eq!(paragraphs(&world, "exam"), ["The speed is (answer)."]);
    assert!(text.maths.is_empty(), "no formula is laid out");
    assert!(!selected(&world, "exam").contains("7.2"));
}

/// A variant that hides the whole document shows an empty one, not all
/// of it.
#[test]
fn hiding_the_document_leaves_it_empty() {
    let world = world(
        "@variant exam { doc { display: none; } }\n",
        "",
        "= Forces\n\nSECRET.\n",
    );
    assert!(paragraphs(&world, "exam").is_empty());
    assert!(!selected(&world, "exam").contains("SECRET"));
    assert_eq!(paragraphs(&world, "markscheme"), ["Forces", "SECRET."]);
}

/// `in` a string tests for a substring, which the lint does not read as
/// a list of variants.
#[test]
fn the_lint_reads_only_names_and_lists() {
    let world = world(
        "",
        "",
        "#if variant in \"markscheme\" [Sub.]\n\n#if variant == (\"exam\",) [Odd.]\n\n\
         #if variant in () [Never.]\n",
    );
    assert!(
        diagnostics(&world, "exam")
            .iter()
            .all(|(_, code, _)| code != "variant-condition")
    );
}

/// One holding blocks in the middle of a sentence is a block there, which
/// splits the paragraph around it as any block does (SPEC §4.2), in every
/// variant, whether it is shown or not.
#[test]
fn a_block_in_variant_mid_sentence_splits_the_paragraph() {
    let world = world("", "", "Text #in-variant(\"markscheme\")[a\n\nb] more.\n");
    assert_eq!(paragraphs(&world, "exam"), ["Text", "more."]);
    assert_eq!(
        paragraphs(&world, "markscheme"),
        ["Text", "a", "b", "more."]
    );
}

/// A figure makes it a block, as one alone on its line; blank lines at the
/// start and end of its body do not.
#[test]
fn what_makes_in_variant_a_block() {
    let shown = world(
        "",
        "",
        "#in-variant(\"markscheme\")[#figure[Shown.]]\n\n\
         The answer #in-variant(\"markscheme\")[\n\n7.3 m\n\n] is given.\n",
    );
    assert_eq!(paragraphs(&shown, "exam"), ["The answer is given."]);
    assert_eq!(
        paragraphs(&shown, "markscheme"),
        ["Shown.", "The answer 7.3 m is given."]
    );
    // A block in a heading is an error, as any block is.
    let heading = world("", "", "= Title #in-variant(\"markscheme\")[#figure[X]]\n");
    assert!(
        diagnostics(&heading, "exam")
            .iter()
            .any(|(s, _, m)| *s == Severity::Error && m.contains("is a block")),
        "{:?}",
        diagnostics(&heading, "exam")
    );
}

/// The trees of the formulas a variant shows, in document order.
fn formulas(world: &World, variant: &str) -> Vec<String> {
    fn walk(content: &folio::eval::Content, out: &mut Vec<String>) {
        for node in content.nodes() {
            if let folio::eval::Node::Element(element) = node {
                if let Some(folio::eval::Value::Math(formula)) = element.field("tree") {
                    out.push(formula.repr());
                }
                for (_, value) in element.fields.iter() {
                    if let folio::eval::Value::Content(content) = value {
                        walk(content, out);
                    }
                }
            }
        }
    }
    let root = folio::select(world, Target::Pdf, Some(&name(variant)))
        .unwrap()
        .unwrap();
    let mut out = Vec::new();
    walk(
        &folio::eval::Content::node(folio::eval::Node::Element(root.root)),
        &mut out,
    );
    out
}

/// A number a script places in a formula is a `script-number` as one in
/// text is, so a rule on `script-number` reaches it there too, and the
/// value reaches no output where it is hidden (SPEC §4.4, D-660-1).
#[test]
fn a_script_number_in_a_formula_is_selected_as_in_text() {
    let placed = world(
        "script-number { display: placeholder(\"[n]\"); }\n",
        "@variant markscheme { script-number { display: auto; } }\n",
        "#let v = 12.5\nThe speed is #v, so $s = #v t$.\n",
    );
    assert_eq!(formulas(&placed, "exam"), ["[s, rel(=), text(\"[n]\"), t]"]);
    assert!(paragraphs(&placed, "exam")[0].starts_with("The speed is [n], so "));
    assert_eq!(
        formulas(&placed, "markscheme"),
        ["[s, rel(=), num(12.5), t]"]
    );
    let errors = |world: &World, variant: &str| -> Vec<String> {
        diagnostics(world, variant)
            .into_iter()
            .filter(|(severity, ..)| *severity == Severity::Error)
            .map(|(_, _, message)| message)
            .collect()
    };
    assert!(errors(&placed, "exam").is_empty());
    // The leak check finds no hidden content in either build: the shown
    // numbers are shown, and the hidden value reaches no output.
    for variant in ["exam", "markscheme"] {
        let found = folio::check_leaks(&placed, Target::Pdf, Some(&name(variant)), None).unwrap();
        let found: Vec<String> = found.iter().map(|d| d.message.to_string()).collect();
        assert!(found.is_empty(), "{variant}: {found:?}");
    }

    // Left out: the formula keeps the rest. A negative number, a number
    // with a power of ten and one spliced in with a formula are numbers
    // a script placed too.
    let hidden = world(
        "script-number { display: none; }\n",
        "@variant markscheme { script-number { display: auto; } }\n",
        "#let f = $#(-3) x$\n$#f + #(6.02e23) = #f$\n",
    );
    assert_eq!(formulas(&hidden, "exam"), ["[x, vary(+), rel(=), x]"]);
    for variant in ["exam", "markscheme"] {
        let found = folio::check_leaks(&hidden, Target::Pdf, Some(&name(variant)), None).unwrap();
        assert!(found.is_empty(), "{variant}: {found:?}");
    }
    assert_eq!(
        formulas(&hidden, "markscheme"),
        [
            "[vary(−), num(3), x, vary(+), num(6.02), bin(×), attach([num(10)], sup: [num(23)]), \
          rel(=), vary(−), num(3), x]"
        ]
    );

    // The part that holds a formula's numbers, hidden as a whole, hides
    // them all; a placeholder of it stands for each.
    let part = world(
        "math > numbers { display: none; }\n",
        "@variant markscheme { math > numbers { display: placeholder(\"P\"); } }\n",
        "$s = #(12.5) t$\n",
    );
    assert_eq!(formulas(&part, "exam"), ["[s, rel(=), t]"]);
    assert_eq!(
        formulas(&part, "markscheme"),
        ["[s, rel(=), text(\"P\"), t]"]
    );
    let found = folio::check_leaks(&part, Target::Pdf, Some(&name("exam")), None).unwrap();
    assert!(found.is_empty(), "{found:?}");

    // Where nothing hides it, the number is set as it was written in the
    // formula: no stage after Select meets the script's node.
    let plain = world("", "", "#let v = 12.5\n$s = #v t$\n");
    assert_eq!(formulas(&plain, "exam"), ["[s, rel(=), num(12.5), t]"]);
}
