//! What Folio does not lay out or implement yet (SPEC §7.9): each is a
//! warning with its span, so that an author, or an agent working from the
//! diagnostics, can tell that the output leaves something out. Each
//! warning goes with the work that implements its feature.

use folio::{Compiled, Severity, Target, World, diag};

const MANIFEST: &str = r#"
[project]
entry = "main.fol"
edition = "2027"
compiler = "0.0.0"
styles = ["styles/main.fsty"]

[components]
plot = {}
"#;

fn world(style: &str, text: &str) -> World {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("styles/main.fsty", style).unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

fn compile(world: &World, target: Target) -> Compiled {
    folio::compile(world, target, None).unwrap()
}

/// Each diagnostic's severity, message and the source text it points at.
fn located(world: &World, compiled: &Compiled) -> Vec<(Severity, String, String)> {
    compiled
        .diagnostics
        .iter()
        .map(|d| {
            let at = diag::locate(world, d.span).map_or(String::new(), |l| {
                let source = world.source(&l.path).unwrap();
                source.text()[l.bytes].to_string()
            });
            (d.severity, d.message.to_string(), at)
        })
        .collect()
}

fn warning(message: &str, at: &str) -> (Severity, String, String) {
    (Severity::Warning, message.into(), at.into())
}

#[test]
fn a_reference_is_reported_and_maths_is_laid_out() {
    let world = world("", "See @nowhere and $x^2$ here.\n");
    let compiled = compile(&world, Target::Pdf);
    assert_eq!(
        located(&world, &compiled),
        [warning(
            "no element has the label `<nowhere>`, so the reference has nothing to refer to",
            "@nowhere"
        )]
    );
    assert!(compiled.output.is_some());
}

#[test]
fn lists_the_warnings_for_what_is_not_supported() {
    let style = "page:nth(2) { margin-top: 1cm; }\n\
                 page[size] { margin-top: 1cm; }\n\
                 page:has(heading) { margin-top: 1cm; }\n\
                 figure { wrap-sides: both; }\n\
                 enum-item { marker-position: hanging 8mm; }\n\
                 strong { width: 50%; }\n\
                 strong { template: \"bold\"; }\n";
    let text = "= Forces <forces>\n\n\
                See @forces, $x$ and #image(\"ball.png\"), then $y$ and @forces.\n\n\
                + Item\n";
    let mut world = world(style, text);
    world
        .set_file(
            "ball.png",
            include_bytes!("../../../../tests/corpus/figures/assets/wave.png").to_vec(),
        )
        .unwrap();
    let compiled = compile(&world, Target::Pdf);
    let not_implemented =
        |prop: &str| format!("`{prop}` is not implemented yet, so this declaration has no effect");
    let expected = [
        warning(
            "`page:nth(2)` cannot match: pages are told apart only as the first and by their \
             side, `page:first`, `page:left` and `page:right`, so the rule is ignored",
            ":nth(2)",
        ),
        warning(
            "this page selector cannot match yet: a page has no label or fields, so the rule is ignored",
            "page[size]",
        ),
        warning(
            "`page:has(..)` cannot match yet: a page has no children or steps, so the rule is ignored",
            ":has(heading)",
        ),
        warning(&not_implemented("wrap-sides"), "wrap-sides: both;"),
        // Hanging markers are laid out (SPEC §4.5, #1332): no warning.
        // `width` sizes no inline element but images and drawings: at a
        // rule that names the element, at the declaration (#580).
        warning(
            "`width` does not apply to `strong`, which is inline, so this declaration has no \
             effect",
            "width: 50%;",
        ),
    ];
    let mut got = located(&world, &compiled);
    got.sort();
    let mut expected = expected.to_vec();
    expected.sort();
    assert_eq!(got, expected);
}

#[test]
fn a_build_that_is_not_laid_out_does_not_warn_about_layout() {
    let world = world("", "See $x$ here.\n");
    let messages: Vec<String> = compile(&world, Target::Docx)
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        .collect();
    // Word gets the formula as an equation (SPEC §8.3): nothing to say.
    assert!(messages.is_empty(), "{messages:?}");
}

#[test]
fn a_reference_to_a_missing_label_suggests_a_close_one() {
    let world = world("", "= Forces <forces>\n\nSee @force.\n");
    let compiled = compile(&world, Target::Pdf);
    let missing = compiled
        .diagnostics
        .iter()
        .find(|d| d.message.starts_with("no element has the label"))
        .unwrap();
    assert_eq!(missing.hints[0], "did you mean `<forces>`?");
}

#[test]
fn rules_of_other_targets_and_other_pseudo_classes() {
    // A rule for another target has no effect in this build either way, and
    // a page selector's other errors stay errors.
    let world = world(
        "@target docx { heading { marker-position: hanging; } }\n\
         page:foo { margin-top: 1cm; }\n\
         page:nth(0) { margin-top: 1cm; }\n\
         figure { wrap-shape: contour; }\n",
        "Text.\n",
    );
    let messages: Vec<String> = compile(&world, Target::Pdf)
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        .collect();
    assert_eq!(
        messages,
        [
            // The parser's.
            "positions are counted from 1",
            "unknown pseudo-class `:foo`; the rule is ignored",
            // 6pt at a 10pt font size, as the initial value, but not at
            // every size.
            "`wrap-shape` is not implemented yet, so this declaration has no effect",
        ]
    );
}

#[test]
fn display_maths_and_page_rules_of_other_targets() {
    // Display and inline maths are laid out, and a rule for another target
    // does not warn.
    let world = world(
        "@target docx { page:first { margin-top: 1cm; } }\n",
        "Text.\n\n$ x^2 $\n\nMore $y$.\n",
    );
    let messages: Vec<String> = compile(&world, Target::Pdf)
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        .collect();
    assert!(messages.is_empty(), "{messages:?}");
}

#[test]
fn hints_and_overrides_in_content_warn_as_declarations_do() {
    // The same warnings as a stylesheet's declarations, at the
    // `override` entry (#372), and none for an initial value or another target's field.
    let world = world(
        "",
        "#figure(override: (wrap-shape: \"contour\"))[]\n\n\
         #figure(placement: here, width@docx: 50%)[]\n\n\
         #heading(override: (wrap-sides: \"both\", space-before: 2pt))[Forces]\n",
    );
    let compiled = compile(&world, Target::Pdf);
    let not_implemented =
        |prop: &str| format!("`{prop}` is not implemented yet, so this declaration has no effect");
    assert_eq!(
        located(&world, &compiled),
        [
            warning(&not_implemented("wrap-shape"), "wrap-shape: \"contour\""),
            warning(&not_implemented("wrap-sides"), "wrap-sides: \"both\""),
        ]
    );
}

#[test]
fn scoped_rules_warn_only_when_they_apply() {
    let world = world(
        "",
        "#rule @target docx heading { wrap-shape: contour; }\n\
         #rule @variant markscheme emph { wrap-sides: both; }\n\
         #rule strong { wrap-sides: both; }\n\
         Text.\n",
    );
    let compiled = compile(&world, Target::Pdf);
    assert_eq!(
        located(&world, &compiled),
        [warning(
            "`wrap-sides` is not implemented yet, so this declaration has no effect",
            "wrap-sides: both;"
        )]
    );
    // The same rules in a DOCX build: the first applies there.
    let docx: Vec<String> = compile(&world, Target::Docx)
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        .filter(|m| m.contains("is not implemented yet, so this declaration"))
        .collect();
    assert_eq!(
        docx,
        [
            "`wrap-shape` is not implemented yet, so this declaration has no effect",
            "`wrap-sides` is not implemented yet, so this declaration has no effect",
        ]
    );
}

/// The slide properties no stage reads yet (`bullet-levels`) are reported once
/// per build, at their first declaration, however many rules set them, and
/// not where they keep their initial value. Effects (`entrance`) are stored
/// with the steps they play on (SPEC §10.2), and `reveal` is read by the
/// Sequence stage (§10.1), so neither is reported. Drawing properties are
/// read by drawings (SPEC §9.2), and inherit into them from any element, so
/// they are reported nowhere. A column break in a body of one column falls
/// where it would, without a warning: it breaks the columns of a layout
/// container's child flow (#1180).
#[test]
fn properties_no_target_reads_warn_once_per_build() {
    let style = "paragraph { stroke: #ff0000; fill: #ff0000; bullet-levels: 3; \
                 reveal: true; entrance: fade; }\n\
                 heading { stroke: #0000ff; bullet-levels: auto; }\n\
                 figure { break-before: column; }\n\
                 list { break-before: page; }\n";
    // Nor is a drawing property in content.
    let world = world(style, "= Title\n\nText.\n\n#styled(stroke: 1pt)[More.]\n");
    let not_implemented =
        |prop: &str| format!("`{prop}` is not implemented yet, so this declaration has no effect");
    for target in [Target::Pdf, Target::Docx] {
        let compiled = compile(&world, target);
        let mut got: Vec<_> = located(&world, &compiled);
        got.sort();
        let mut expected = vec![warning(
            &not_implemented("bullet-levels"),
            "bullet-levels: 3;",
        )];
        expected.sort();
        assert_eq!(got, expected, "{target:?}");
    }
}

/// `export-as: native` (SPEC §9.4) is read by the Office writers: it is
/// accepted without a warning, as `image`, the initial value, is; another
/// value is an error.
#[test]
fn export_as_native_is_accepted() {
    let style = "draw { export-as: native; }\n\
                 draw.plot { export-as: image; }\n";
    let good = world(style, "#draw(alt: \"A line.\")[#path((0, 0), (1, 1))]\n");
    let compiled = compile(&good, Target::Pdf);
    assert_eq!(located(&good, &compiled), []);

    let bad = world("draw { export-as: shapes; }\n", "Text.\n");
    let compiled = compile(&bad, Target::Pdf);
    assert!(
        compiled
            .diagnostics
            .iter()
            .any(|d| d.severity == Severity::Error),
        "{:?}",
        compiled.diagnostics
    );
}

/// `width` sizes a component's generated drawing, as it does `#draw`, so a
/// rule that sizes a plot is no warning (#936); `width` on an element that
/// nothing sizes by it still is.
#[test]
fn a_plot_is_sized_by_width_without_a_warning() {
    let world = world(
        "plot { width: 4cm; height: 2cm; }\nstrong { width: 50%; }\n",
        "Text.\n\n#plot(x: (0, 4), y: (0, 20))[\n  #series(fn: t => 4.9 * t)\n]\n",
    );
    let compiled = compile(&world, Target::Pdf);
    let found = located(&world, &compiled);
    let width: Vec<_> = found
        .iter()
        .filter(|(_, m, _)| m.contains("`width`"))
        .collect();
    assert_eq!(
        width,
        [&warning(
            "`width` does not apply to `strong`, which is inline, so this declaration has no \
             effect",
            "width: 50%;",
        )],
        "{found:?}"
    );
}

/// Inline drawings, `#draw` and a component's generated drawing alike, are
/// sized by `width` without a warning, as blocks are: the text stage asks
/// the same question of both (#959).
#[test]
fn inline_drawings_are_sized_by_width_without_a_warning() {
    let world = world(
        "draw { width: 2cm; }\nplot { width: 3cm; }\n",
        "Text #draw(alt: \"A line.\")[#path((0, 0), (1, 1))] and \
         #plot(x: (0, 4), y: (0, 20))[#series(fn: t => 4.9 * t)] inline.\n",
    );
    let compiled = compile(&world, Target::Pdf);
    let found = located(&world, &compiled);
    assert!(
        !found.iter().any(|(_, m, _)| m.contains("`width`")),
        "{found:?}"
    );
}

/// What `:not(..)` cannot hold, and what it cannot test of a page
/// (D-1342-1); `page:not(:first)` is a page that is not the first.
#[test]
fn what_a_negation_cannot_test() {
    let world = world(
        "page:not(:last) { margin-top: 1cm; }\n\
         page:not(:has(heading)) { margin-top: 1cm; }\n\
         page:not([level=1]) { margin-top: 1cm; }\n\
         page:not(:first) { margin-top: 2cm; }\n\
         page:not(:left):not(page:right) { margin-top: 2cm; }\n\
         heading:not(:step(2)) { color: #ff0000; }\n\
         list:has(list-item:not(:first)) { color: #ff0000; }\n\
         heading:not(:left) { color: #ff0000; }\n\
         heading:not([levle=2]) { color: #ff0000; }\n\
         paragraph:not(figrue) { color: #ff0000; }\n",
        "Text.\n",
    );
    let messages: Vec<String> = compile(&world, Target::Pdf)
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        .collect();
    assert_eq!(
        messages,
        [
            "`page:last` cannot match: pages are told apart only as the first and by their \
             side, `page:first`, `page:left` and `page:right`, so the rule is ignored",
            "`page:has(..)` cannot match yet: a page has no children or steps, so the rule is \
             ignored",
            "`page:not(..)` tests a page as the first, by its side or by its master's name, \
             so this rule is ignored",
            "`:step(..)` belongs on the last compound of a selector, outside `:has(..)` and \
             `:not(..)`",
            "the child in `:has(..)` cannot have pseudo-classes, but for `:not(..)` without any",
            "`:left` tells pages apart by their side, so it matches only `page`; the rule is \
             ignored",
            "`heading` has no field `levle`, so `:not(..)` would leave nothing out; the rule is \
             ignored",
            "unknown element `figrue`; the rule matches nothing",
        ]
    );
}
