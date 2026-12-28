//! Numbering groups (SPEC §6.1, §6.4): the variants of a group count their
//! shared counters on the group's common tree, the union of what each
//! shows, so that each instance has one number in all of them.

use folio::{Severity, Target, World};

use super::support::{
    self, name, variant_diagnostics as diagnostics, variant_paragraphs as paragraphs,
};

const STYLE: &str = "heading { numbering: \"1.\"; }\n\
                     figure { numbering: \"1\"; }\n\
                     math { numbering: \"(1)\"; }\n\
                     .exam-only { display: none; }\n\
                     .scheme-only { display: none; }\n\
                     @variant exam { .exam-only { display: auto; } }\n\
                     @variant markscheme { .scheme-only { display: auto; } }\n";

fn manifest(shared: &str, extra: &str) -> String {
    format!(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
         lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n\n\
         [variants.exam]\ntargets = [\"pdf\"]\n\n\
         [variants.markscheme]\ntargets = [\"pdf\"]\n\n\
         [variants.slides]\ntargets = [\"pdf\"]\n\n\
         [numbering-groups.paper]\nvariants = [\"exam\", \"markscheme\"]\n\
         shared-counters = [{shared}]\n{extra}"
    )
}

fn world(shared: &str, text: &str) -> World {
    support::world(
        &manifest(shared, ""),
        &[("styles/main.fsty", STYLE), ("main.fol", text)],
    )
}

/// Each number a variant's Resolve gives, as `counter: number`.
fn numbers(world: &World, variant: &str) -> Vec<String> {
    folio::resolve(world, Target::Pdf, Some(&name(variant)))
        .unwrap()
        .unwrap()
        .numbers
        .iter()
        .map(|n| {
            let values: Vec<String> = n.values.iter().map(ToString::to_string).collect();
            format!("{}: {}", n.counter, values.join("."))
        })
        .collect()
}

/// A paper in which the exam and the mark scheme each show headings,
/// figures and equations the other hides.
const PAPER: &str = "= Mechanics\n\n\
    #figure(caption: [Both])[A.]\n\n\
    #figure(class: \"scheme-only\", caption: [Scheme])[B.]\n\n\
    #figure(class: \"exam-only\", caption: [Exam])[C.]\n\n\
    #heading(class: \"scheme-only\")[Worked answers]\n\n\
    $ a = b $\n\n\
    #figure(class: \"scheme-only\")[$ c = d $]\n\n\
    = Waves\n\n\
    #figure(caption: [Last])[D.] <fig:last>\n\n\
    $ e = f $ <eq:last>\n\n\
    See @fig:last and @eq:last.\n";

/// SPEC §6.1: the exam and the mark scheme share heading, figure and
/// equation numbers although each hides what the other shows.
#[test]
fn a_group_shares_its_counters() {
    let world = world("\"heading\", \"figure\", \"equation\"", PAPER);
    assert_eq!(
        numbers(&world, "exam"),
        [
            "heading: 1",
            "figure: 1",
            "figure: 3",
            "equation: 1",
            "heading: 3",
            "figure: 5",
            "equation: 3",
        ]
    );
    assert_eq!(
        numbers(&world, "markscheme"),
        [
            "heading: 1",
            "figure: 1",
            "figure: 2",
            "heading: 2",
            "equation: 1",
            "figure: 4",
            "equation: 2",
            "heading: 3",
            "figure: 5",
            "equation: 3",
        ]
    );
    // References show the shared numbers too.
    for variant in ["exam", "markscheme"] {
        let text = paragraphs(&world, variant);
        assert!(
            text.iter().any(|p| p == "See Figure~5 and Equation~3."),
            "{variant}: {text:?}"
        );
        assert!(text.iter().any(|p| p == "3.~Waves"), "{variant}: {text:?}");
    }
    assert!(
        diagnostics(&world, "exam").is_empty(),
        "{:?}",
        diagnostics(&world, "exam")
    );
}

/// Counters a group does not share, and variants outside any group, count
/// only what they show.
#[test]
fn other_counters_and_other_variants_count_their_own() {
    let world = world("\"figure\"", PAPER);
    let exam = numbers(&world, "exam");
    assert!(exam.contains(&"heading: 2".to_string()), "{exam:?}");
    assert!(exam.contains(&"figure: 5".to_string()), "{exam:?}");
    assert!(exam.contains(&"equation: 2".to_string()), "{exam:?}");
    // Slides is in no group: it shows neither variant's own content.
    assert_eq!(
        numbers(&world, "slides"),
        [
            "heading: 1",
            "figure: 1",
            "equation: 1",
            "heading: 2",
            "figure: 2",
            "equation: 2",
        ]
    );
}

/// Instances made by a loop pair by iteration, so an item one variant
/// leaves out inside the loop keeps the others' numbers.
#[test]
fn loop_iterations_pair_across_the_group() {
    let world = world(
        "\"figure\"",
        "#let bank = ((t: \"one\", hidden: false), (t: \"two\", hidden: true), (t: \"three\", hidden: false))\n\
         #for q in bank { if variant == \"markscheme\" or not q.hidden { figure(caption: [#q.t])[Q.] } }\n",
    );
    assert_eq!(numbers(&world, "exam"), ["figure: 1", "figure: 3"]);
    assert_eq!(
        numbers(&world, "markscheme"),
        ["figure: 1", "figure: 2", "figure: 3"]
    );
}

/// A shared counter that names no counter is a warning at its name.
#[test]
fn an_unknown_shared_counter_warns() {
    let world = world("\"figure\", \"problem\"", "#figure[A.]\n");
    let found = diagnostics(&world, "exam");
    assert!(
        found.iter().any(|(s, m)| *s == Severity::Warning
            && m == "there is no counter `problem`, so numbering group `paper` cannot share it"),
        "{found:?}"
    );
    assert!(
        found.iter().all(|(_, m)| !m.contains("not implemented")),
        "{found:?}"
    );
}

/// Each number a variant's Resolve gives for `target`, as `counter:
/// number`.
fn numbers_for(world: &World, target: Target, variant: &str) -> Vec<String> {
    folio::resolve(world, target, Some(&name(variant)))
        .unwrap()
        .unwrap()
        .numbers
        .iter()
        .map(|n| {
            let values: Vec<String> = n.values.iter().map(ToString::to_string).collect();
            format!("{}: {}", n.counter, values.join("."))
        })
        .collect()
}

/// A group's common tree is styled without target overlays (SPEC §6.1):
/// a figure that one target hides keeps its number in every target, and
/// nothing is said.
#[test]
fn target_overlays_do_not_change_shared_numbers() {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [variants.exam]\ntargets = [\"pdf\", \"docx\"]\n\n\
                    [variants.markscheme]\ntargets = [\"pdf\", \"docx\"]\n\n\
                    [numbering-groups.paper]\nvariants = [\"exam\", \"markscheme\"]\n\
                    shared-counters = [\"figure\"]\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source(
            "styles/main.fsty",
            // A token that only target overlays define: the common tree,
            // styled without them, reports nothing of it.
            "figure { numbering: \"1\"; color: $ink; }\n\
             @target pdf { $ink: #202020; }\n\
             @target docx { $ink: #000000; figure.print { display: none; } }\n",
        )
        .unwrap();
    world
        .set_source(
            "main.fol",
            "#figure(class: \"print\")[A.]\n\n#figure[B.]\n\n\
             #figure(override@docx: (font-size: 9pt))[C.]\n",
        )
        .unwrap();
    for variant in ["exam", "markscheme"] {
        assert_eq!(
            numbers_for(&world, Target::Pdf, variant),
            ["figure: 1", "figure: 2", "figure: 3"]
        );
        // The DOCX hides the first figure, and the others keep their
        // numbers.
        assert_eq!(
            numbers_for(&world, Target::Docx, variant),
            ["figure: 2", "figure: 3"]
        );
        for target in [Target::Pdf, Target::Docx] {
            let checked = folio::check(&world, target, Some(&name(variant))).unwrap();
            assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
        }
    }
}

/// What `visibility: hidden` hides is numbered outside a live build as what
/// `display: hidden` does (D-1712-1), whether or not a target's overlay
/// makes the common tree a build of its own.
#[test]
fn hidden_content_is_numbered_alike_beside_a_target_overlay() {
    let shown = |hidden: &str, overlay: &str| {
        let mut world = World::new(&manifest("\"figure\"", "")).unwrap();
        let sheet =
            format!("figure {{ numbering: \"1\"; }}\nfigure.off {{ {hidden}; }}\n{overlay}");
        world.set_source("styles/main.fsty", &sheet).unwrap();
        world
            .set_source(
                "main.fol",
                "#figure[A.]\n\n#figure(class: \"off\")[B.]\n\n#figure[C.]\n",
            )
            .unwrap();
        numbers_for(&world, Target::Pdf, "exam")
    };
    let expected = shown("display: hidden", "");
    let overlay = "@target pdf { heading { color: #202020; } }\n";
    for overlay in ["", overlay] {
        assert_eq!(shown("visibility: hidden", overlay), expected);
    }
}

/// What only another variant of the group reports belongs to that
/// variant's build, though the common tree selects it.
#[test]
fn a_build_reports_only_its_own_problems() {
    let world = world(
        "\"figure\"",
        "#figure[A.]\n\n#if variant == \"markscheme\" { undefined_function() }\n",
    );
    let exam = diagnostics(&world, "exam");
    assert!(
        exam.iter().all(|(_, m)| !m.contains("undefined_function")),
        "{exam:?}"
    );
    let markscheme = diagnostics(&world, "markscheme");
    assert!(
        markscheme
            .iter()
            .any(|(s, m)| *s == Severity::Error && m.contains("undefined_function")),
        "{markscheme:?}"
    );
}

/// An equation one variant replaces by a placeholder is counted as the
/// variant that shows it numbers it: by its labelled lines.
#[test]
fn a_placeholder_does_not_change_what_is_counted() {
    let world = support::world(
        &manifest("\"equation\"", ""),
        &[
            (
                "styles/main.fsty",
                "math { numbering: \"(1)\"; }\n\
             @variant exam { figure math { display: placeholder(\"(working)\"); } }\n",
            ),
            (
                "main.fol",
                "#figure[$ a = b <eq:x> \\ c = d <eq:y> $]\n\n$ e = f $\n",
            ),
        ],
    );
    assert_eq!(
        numbers(&world, "markscheme"),
        ["figure: 1", "equation: 1", "equation: 2", "equation: 3"]
    );
    // The placeholder is not numbered as a formula; the next one is 3.
    let exam = numbers(&world, "exam");
    assert_eq!(
        exam.last().map(String::as_str),
        Some("equation: 3"),
        "{exam:?}"
    );
}

/// Variants that restart a shared counter differently at one instance
/// are warned about.
#[test]
fn variants_restarting_a_shared_counter_differently_warn() {
    let mut world = World::new(&manifest("\"figure\"", "")).unwrap();
    world
        .set_source(
            "styles/main.fsty",
            "figure { numbering: \"1\"; }\n\
             @variant markscheme { heading { counter-reset: figure; } }\n",
        )
        .unwrap();
    world
        .set_source("main.fol", "= One\n\n#figure[A.]\n\n= Two\n\n#figure[B.]\n")
        .unwrap();
    let found = diagnostics(&world, "exam");
    assert!(
        found
            .iter()
            .any(|(_, m)| m.contains("restart counters differently here")),
        "{found:?}"
    );
    world
        .set_source(
            "styles/main.fsty",
            "@variant markscheme { heading { counters-within: figure; } }\n",
        )
        .unwrap();
    let found = diagnostics(&world, "exam");
    assert!(
        found
            .iter()
            .any(|(_, m)| m.contains("follow one variant's `counters-within`")),
        "{found:?}"
    );
}

/// #1007: a shared counter counted within chapters has the group's values
/// in every variant, its chapter's among them, and shows them as the
/// chapter's pattern does.
#[test]
fn a_shared_counter_within_chapters_shows_the_groups_chapter() {
    let mut world = World::new(&manifest("\"figure\", \"heading\"", "")).unwrap();
    world
        .set_source(
            "styles/main.fsty",
            "heading { numbering: \"A\"; counters-within: figure; }\n\
             figure { numbering: \"1\"; }\n\
             @variant exam { .scheme-only { display: none; } }\n",
        )
        .unwrap();
    world
        .set_source(
            "main.fol",
            "#heading(level: 1, class: \"scheme-only\")[One]\n\n\
             #figure[A.]\n\n= Two\n\n\
             #figure(class: \"scheme-only\")[B.]\n\n#figure[C.]\n",
        )
        .unwrap();
    let shown = |variant: &str| -> Vec<String> {
        folio::resolve(&world, Target::Pdf, Some(&name(variant)))
            .unwrap()
            .unwrap()
            .numbers
            .iter()
            .filter_map(|n| n.number.as_deref().map(str::to_owned))
            .collect()
    };
    // The exam shows the first figure, though not the heading of its chapter.
    assert_eq!(shown("exam"), ["A.1", "B", "B.2"]);
    assert_eq!(shown("markscheme"), ["A", "A.1", "B", "B.1", "B.2"]);
}

/// Where the group shares the figures but not the chapters, a variant that
/// hides a chapter says that its figures do not show their headings' numbers.
#[test]
fn a_chapter_that_is_not_shared_warns_where_its_number_differs() {
    let mut world = World::new(&manifest("\"figure\"", "")).unwrap();
    world
        .set_source(
            "styles/main.fsty",
            "heading { numbering: \"1\"; counters-within: figure; }\n\
             figure { numbering: \"1\"; }\n\
             @variant exam { .scheme-only { display: none; } }\n",
        )
        .unwrap();
    world
        .set_source(
            "main.fol",
            "#heading(level: 1, class: \"scheme-only\")[One]\n\n= Two\n\n#figure[A.]\n",
        )
        .unwrap();
    let warned = |variant: &str| {
        diagnostics(&world, variant)
            .iter()
            .filter(|(_, m)| {
                m == "the chapter of this number is 2 in its numbering group, but has another \
                      number in this variant"
            })
            .count()
    };
    assert_eq!(warned("exam"), 1);
    assert_eq!(warned("markscheme"), 0);
}

/// #448: instances that each variant of a group shows alone at the same
/// place are numbered in the order they are written, not by variant.
#[test]
fn instances_shown_by_one_variant_each_keep_source_order() {
    let world = world(
        "\"figure\"",
        "Text.\n\n\
         #figure(class: \"exam-only\", caption: [Space one])[]\n\n\
         #figure(class: \"scheme-only\", caption: [Answer one])[A.]\n\n\
         Between.\n\n\
         #figure(class: \"exam-only\", caption: [Space two])[]\n\n\
         #figure(class: \"scheme-only\", caption: [Answer two])[B.]\n",
    );
    assert_eq!(numbers(&world, "exam"), ["figure: 1", "figure: 3"]);
    assert_eq!(numbers(&world, "markscheme"), ["figure: 2", "figure: 4"]);
}

/// #448 in loops and calls: the instances of each iteration, and an
/// instance a closure makes, are numbered where they are made.
#[test]
fn source_order_holds_in_loops_and_calls() {
    let world = world(
        "\"figure\"",
        "#let answer(x) = figure(class: \"scheme-only\", caption: [Answer])[#x]\n\n\
         #for i in range(3) [\n\
           #figure(class: \"exam-only\", caption: [Space])[]\n\n\
           #figure(class: \"scheme-only\", caption: [Answer])[A.]\n\
         ]\n\n\
         #figure(class: \"exam-only\", caption: [Last space])[]\n\n\
         #answer[Last answer.]\n",
    );
    assert_eq!(
        numbers(&world, "exam"),
        ["figure: 1", "figure: 3", "figure: 5", "figure: 7"]
    );
    assert_eq!(
        numbers(&world, "markscheme"),
        ["figure: 2", "figure: 4", "figure: 6", "figure: 8"]
    );
}

/// #448 across an included file: instances in it are numbered where the
/// file is included.
#[test]
fn source_order_holds_across_included_files() {
    let world = support::world(
        &manifest("\"figure\"", ""),
        &[
            ("styles/main.fsty", STYLE),
            (
                "main.fol",
                "#figure(class: \"exam-only\", caption: [Space])[]\n\n\
             #include \"answers.fol\"\n\n\
             #figure(class: \"exam-only\", caption: [Space two])[]\n",
            ),
            (
                "answers.fol",
                "#figure(class: \"scheme-only\", caption: [Answer])[A.]\n",
            ),
        ],
    );
    assert_eq!(numbers(&world, "exam"), ["figure: 1", "figure: 3"]);
    assert_eq!(numbers(&world, "markscheme"), ["figure: 2"]);
}

/// A target-scoped rule in content is a target overlay too: the common
/// tree, styled without it, counts the figure it hides in DOCX.
#[test]
fn a_target_scoped_rule_does_not_change_shared_numbers() {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [variants.exam]\ntargets = [\"pdf\", \"docx\"]\n\n\
                    [variants.markscheme]\ntargets = [\"pdf\", \"docx\"]\n\n\
                    [numbering-groups.paper]\nvariants = [\"exam\", \"markscheme\"]\n\
                    shared-counters = [\"figure\"]\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source("styles/main.fsty", "figure { numbering: \"1\"; }\n")
        .unwrap();
    world
        .set_source(
            "main.fol",
            "#rule @target docx figure.print { display: none; }\n\n\
             #figure(class: \"print\")[A.]\n\n#figure[B.]\n",
        )
        .unwrap();
    for variant in ["exam", "markscheme"] {
        assert_eq!(
            numbers_for(&world, Target::Pdf, variant),
            ["figure: 1", "figure: 2"]
        );
        assert_eq!(numbers_for(&world, Target::Docx, variant), ["figure: 2"]);
    }
}

/// A build that lists with `#outline` but totals nothing reads its own
/// tree, not the group's common tree, so it does not select the other
/// variants, and what styling them reports stays theirs (#949); a
/// `#total` does read it.
#[test]
fn an_outline_does_not_make_the_common_tree() {
    use std::sync::{Arc, Mutex};
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [variants.exam]\ntargets = [\"pdf\"]\n\n\
                    [variants.markscheme]\ntargets = [\"pdf\"]\n\n\
                    [numbering-groups.paper]\nvariants = [\"exam\", \"markscheme\"]\n\
                    shared-counters = []\n";
    let made = |main: &str| -> usize {
        let count = Arc::new(Mutex::new(0usize));
        let sink = count.clone();
        let mut world = World::builder()
            .on_event(move |event| {
                if let folio::Event::Execute { query } = event
                    && query.as_ref().split('(').next() == Some("common_tree")
                {
                    *sink.lock().unwrap() += 1;
                }
            })
            .build(manifest, None)
            .unwrap();
        world
            .set_source("styles/main.fsty", "heading { numbering: \"1.\"; }\n")
            .unwrap();
        world.set_source("main.fol", main).unwrap();
        folio::compile(&world, Target::Pdf, Some(&name("exam"))).unwrap();
        *count.lock().unwrap()
    };
    assert_eq!(
        made("#outline(heading)\n\n#list-of(figure)\n\n= Forces\n\n#figure[A.]\n"),
        0
    );
    assert!(made("#total(figure, \"marks\")\n\n= Forces\n\n#figure[A.]\n") > 0);
}

/// A render template chosen in a target overlay, or a `render` block in
/// one, leaves out what it does not place, as `display: none` does (SPEC
/// §5.3), but not from the common tree, which is styled without target
/// overlays (SPEC §6.1, #481): the figures keep their numbers.
#[test]
fn a_template_in_a_target_overlay_does_not_change_shared_numbers() {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [variants.exam]\ntargets = [\"pdf\", \"pptx\"]\n\n\
                    [variants.markscheme]\ntargets = [\"pdf\", \"pptx\"]\n\n\
                    [numbering-groups.paper]\nvariants = [\"exam\", \"markscheme\"]\n\
                    shared-counters = [\"figure\"]\n";
    let content = "#element example() {\n  kind: block\n  \
                   body: slots(statement: blocks, solution: blocks)\n}\n\n\
                   #example[\n  #statement[A ball is dropped.]\n  \
                   #solution[#figure[Its path.]]\n]\n\n#figure[After.]\n";
    for overlay in [
        // A named template chosen in the overlay.
        "render example as compact { body: slot(statement); }\n\
         @target pptx { example { template: compact; } }\n",
        // The element's default template given in the overlay.
        "@target pptx { render example { body: slot(statement); } }\n",
    ] {
        let world = support::world(
            manifest,
            &[
                (
                    "styles/main.fsty",
                    &format!("figure {{ numbering: \"1\"; }}\n{overlay}"),
                ),
                ("main.fol", content),
            ],
        );
        for variant in ["exam", "markscheme"] {
            assert_eq!(
                numbers_for(&world, Target::Pdf, variant),
                ["figure: 1", "figure: 2"],
                "{overlay}"
            );
            // The slides leave out the solution, and the figure after it
            // keeps its number.
            assert_eq!(
                numbers_for(&world, Target::Pptx, variant),
                ["figure: 2"],
                "{overlay}"
            );
        }
    }
}

/// What a static state shows is counted alike by every format of a numbering
/// group, beside a target's overlay too (SPEC §6.1, §10.5, D-1712-2).
#[test]
fn a_static_state_counts_alike_in_every_format() {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [components]\ninputs = {}\n\n\
                    [variants.exam]\ntargets = [\"pdf\", \"docx\", \"pptx\"]\n\n\
                    [variants.markscheme]\ntargets = [\"pdf\"]\n\n\
                    [numbering-groups.paper]\nvariants = [\"exam\", \"markscheme\"]\n\
                    shared-counters = [\"figure\"]\n";
    let numbers = |rules: &str, target: Target| {
        let mut world = World::new(manifest).unwrap();
        let sheet = format!(
            "figure {{ numbering: \"1\"; }}\nhint {{ visibility: hidden; }}\n\
             paragraph:has(toggle:disabled) + hint {{ visibility: visible; }}\n{rules}"
        );
        world.set_source("styles/main.fsty", &sheet).unwrap();
        world
            .set_source(
                "main.fol",
                "#element hint() { kind: block }\n\n#slide[\n#figure[A.]\n\n#toggle(\"t\")\n\n#hint[\n#figure[B.]\n]\n\n\
                 #figure[C.]\n]\n",
            )
            .unwrap();
        let checked = folio::check(&world, target, Some(&name("exam"))).unwrap();
        assert!(
            !checked.diagnostics.iter().any(|d| d.is_error()),
            "{:?}",
            checked.diagnostics
        );
        let pages = folio::resolve(&world, target, Some(&name("exam")));
        let numbers = &pages.unwrap().unwrap().numbers;
        let last = numbers.iter().rfind(|n| n.counter == "figure");
        last.unwrap().values[0]
    };
    let on = "toggle { static-state: disabled; }\n";
    let overlay = "@target pdf { heading { color: #202020; } }\n";
    for target in [Target::Pdf, Target::Docx, Target::Pptx] {
        for overlay in ["", overlay] {
            assert_eq!(numbers(overlay, target), 2, "{target:?}");
            assert_eq!(numbers(&format!("{on}{overlay}"), target), 3, "{target:?}");
        }
    }
}
