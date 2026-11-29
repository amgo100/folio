//! Cascade origins of tokens and of stylesheets reached more than once
//! (SPEC §5.1, #329).

use folio::style::{NodeName, Styled};
use folio::{Name, Target, World};
use folio_component::{Abs, Value};

/// A world whose project lists `styles`, with the stylesheets `sheets`.
fn project(styles: &[&str], overlay: Option<&str>, sheets: &[(&str, &str)]) -> World {
    let list = |paths: &[&str]| {
        paths
            .iter()
            .map(|p| format!("\"{p}\""))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let overlay = overlay.map_or(String::new(), |o| format!("styles = [{}]\n", list(&[o])));
    let manifest = format!(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
         styles = [{}]\n\n[variants.exam]\ntargets = [\"pdf\"]\n{overlay}",
        list(styles)
    );
    let mut world = World::builder().build(&manifest, None).unwrap();
    world.set_source("main.fol", "= Forces\n\nText.\n").unwrap();
    for (path, text) in sheets {
        world.set_source(path, text).unwrap();
    }
    world
}

/// The font size of the first heading of the exam build, which must have
/// no errors.
#[track_caller]
fn heading_size(world: &World) -> Value {
    let variant = Name::new("exam").unwrap();
    let compiled = folio::compile(world, Target::Pdf, Some(&variant)).unwrap();
    assert!(!compiled.has_errors(), "{:?}", compiled.diagnostics);
    let styled: Styled = folio::styles(world, Target::Pdf, Some(&variant))
        .unwrap()
        .unwrap();
    let heading = styled
        .nodes()
        .into_iter()
        .find(|n| matches!(&n.name, NodeName::Element(q) if q.to_string() == "heading"))
        .expect("a heading");
    styled.value(heading, "font-size").cloned().unwrap()
}

fn pt(value: f64) -> Value {
    Value::Length(Abs::pt(value))
}

const A: (&str, &str) = (
    "styles/a.fsty",
    "$size: 30pt;\nheading { font-size: $size; }\n",
);
const THEME: (&str, &str) = ("styles/theme.fsty", "$size: 8pt;\n");

#[test]
fn a_theme_token_loses_to_a_project_token_read_before_it() {
    // The theme is read after `a.fsty`, through `b.fsty`, but its origin
    // is lower.
    let world = project(
        &["styles/a.fsty", "styles/b.fsty"],
        None,
        &[A, ("styles/b.fsty", "@import \"theme.fsty\";\n"), THEME],
    );
    assert_eq!(heading_size(&world), pt(30.0));

    // Where the import is written makes no difference.
    let world = project(
        &["styles/a.fsty"],
        None,
        &[
            (
                "styles/a.fsty",
                "$size: 30pt;\nheading { font-size: $size; }\n@import \"theme.fsty\";\n",
            ),
            THEME,
        ],
    );
    assert_eq!(heading_size(&world), pt(30.0));
}

#[test]
fn a_token_in_an_overlay_wins_over_the_project() {
    let world = project(
        &["styles/a.fsty"],
        Some("styles/exam.fsty"),
        &[A, ("styles/exam.fsty", "$size: 12pt;\n")],
    );
    assert_eq!(heading_size(&world), pt(12.0));

    // So does one in an `@variant` block written before the project's.
    let world = project(
        &["styles/v.fsty", "styles/a.fsty"],
        None,
        &[A, ("styles/v.fsty", "@variant exam { $size: 14pt; }\n")],
    );
    assert_eq!(heading_size(&world), pt(14.0));

    // An `@variant` block ranks as a variant overlay in a theme too, as its
    // rules do.
    let world = project(
        &["styles/a.fsty"],
        None,
        &[
            (
                "styles/a.fsty",
                "@import \"theme.fsty\";\n$size: 30pt;\nheading { font-size: $size; }\n",
            ),
            ("styles/theme.fsty", "@variant exam { $size: 16pt; }\n"),
        ],
    );
    assert_eq!(heading_size(&world), pt(16.0));
}

#[test]
fn a_file_reached_twice_has_the_highest_origin() {
    // `theme.fsty` is imported by `a.fsty` and listed in the project's
    // stylesheets: it is a project stylesheet, read where the list puts it,
    // so source order decides between it and `a.fsty`.
    let importing = (
        "styles/a.fsty",
        "@import \"theme.fsty\";\n$size: 30pt;\nheading { font-size: $size; }\n",
    );
    let world = project(
        &["styles/a.fsty", "styles/theme.fsty"],
        None,
        &[importing, THEME],
    );
    assert_eq!(heading_size(&world), pt(8.0));
    let world = project(
        &["styles/theme.fsty", "styles/a.fsty"],
        None,
        &[importing, THEME],
    );
    assert_eq!(heading_size(&world), pt(30.0));

    // Rules follow the same origin as tokens: the theme's rule, at the
    // project origin and later, wins over `a.fsty`'s.
    let world = project(
        &["styles/a.fsty", "styles/theme.fsty"],
        None,
        &[
            importing,
            ("styles/theme.fsty", "heading { font-size: 9pt; }\n"),
        ],
    );
    assert_eq!(heading_size(&world), pt(9.0));

    // A variant overlay that the project also imports is read once, as the
    // overlay, above the project.
    let world = project(
        &["styles/a.fsty"],
        Some("styles/exam.fsty"),
        &[
            (
                "styles/a.fsty",
                "@import \"exam.fsty\";\n$size: 30pt;\nheading { font-size: $size; }\n",
            ),
            ("styles/exam.fsty", "$size: 12pt;\n"),
        ],
    );
    assert_eq!(heading_size(&world), pt(12.0));
}

/// The font size of the first heading of a build of a project with the
/// variants `exam` and `markscheme`, whose stylesheet is `styles/a.fsty`,
/// and the messages of the build's errors.
fn variant_heading_size(
    sheets: &[(&str, &str)],
    variant: &str,
    target: Target,
) -> (Value, Vec<String>) {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    styles = [\"styles/a.fsty\"]\n\n\
                    [variants.exam]\ntargets = [\"pdf\", \"docx\"]\n\n\
                    [variants.markscheme]\ntargets = [\"pdf\"]\n";
    let mut world = World::builder().build(manifest, None).unwrap();
    world.set_source("main.fol", "= Forces\n\nText.\n").unwrap();
    for (path, text) in sheets {
        world.set_source(path, text).unwrap();
    }
    let variant = Name::new(variant).unwrap();
    let compiled = folio::compile(&world, target, Some(&variant)).unwrap();
    let errors = compiled
        .diagnostics
        .iter()
        .filter(|d| d.severity == folio::Severity::Error)
        .map(|d| d.message.to_string())
        .collect();
    let styled: Styled = folio::styles(&world, target, Some(&variant))
        .unwrap()
        .unwrap();
    let heading = styled
        .nodes()
        .into_iter()
        .find(|n| matches!(&n.name, NodeName::Element(q) if q.to_string() == "heading"))
        .expect("a heading");
    (styled.value(heading, "font-size").cloned().unwrap(), errors)
}

/// An import stands at the top level of a stylesheet: one in an overlay
/// block is a syntax error (the parser's) and brings nothing into any
/// build, so a mark scheme's styling cannot reach the exam through it
/// (SPEC §5.1, #363).
#[test]
fn an_import_in_an_overlay_is_an_error_and_brings_nothing() {
    let sheets = [
        (
            "styles/a.fsty",
            "heading { font-size: 20pt; }\n@variant markscheme { @import \"ms.fsty\"; }\n\
             @target docx { @import \"docx.fsty\"; }\n",
        ),
        ("styles/ms.fsty", "heading { font-size: 7pt; }\n"),
        ("styles/docx.fsty", "heading { font-size: 9pt; }\n"),
    ];
    for (variant, target) in [
        ("exam", Target::Pdf),
        ("markscheme", Target::Pdf),
        ("exam", Target::Docx),
    ] {
        let (size, errors) = variant_heading_size(&sheets, variant, target);
        assert_eq!(size, pt(20.0), "{variant} {target:?}");
        assert_eq!(
            errors,
            [
                "`@import` is allowed only at the top level",
                "`@import` is allowed only at the top level"
            ],
            "{variant}"
        );
    }
}

/// A project with the variants `exam` and `markscheme`, the mark scheme
/// adding `styles/markscheme.fsty`, with the content `main` and the
/// stylesheet `styles/main.fsty`.
fn variant_world(main: &str, sheet: &str, markscheme: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    styles = [\"styles/main.fsty\"]\n\n\
                    [variants.exam]\ntargets = [\"pdf\"]\n\n\
                    [variants.markscheme]\ntargets = [\"pdf\"]\n\
                    styles = [\"styles/markscheme.fsty\"]\n";
    let mut world = World::builder().build(manifest, None).unwrap();
    world.set_source("main.fol", main).unwrap();
    world.set_source("styles/main.fsty", sheet).unwrap();
    world
        .set_source("styles/markscheme.fsty", markscheme)
        .unwrap();
    world
}

/// The messages of a variant's diagnostics, and the font size of its first
/// heading.
fn build(world: &World, variant: &str) -> (Vec<String>, Value) {
    let variant = Name::new(variant).unwrap();
    let compiled = folio::compile(world, Target::Pdf, Some(&variant)).unwrap();
    let messages = compiled
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        .collect();
    let styled: Styled = folio::styles(world, Target::Pdf, Some(&variant))
        .unwrap()
        .unwrap();
    let heading = styled
        .nodes()
        .into_iter()
        .find(|n| matches!(&n.name, NodeName::Element(q) if q.to_string() == "heading"))
        .expect("a heading");
    (
        messages,
        styled.value(heading, "font-size").cloned().unwrap(),
    )
}

/// A rule limited to a variant may use a token only that variant's
/// stylesheets define: other builds leave it out without a word (#389).
#[test]
fn a_variant_rule_may_use_a_token_of_its_variant_only() {
    let markscheme = "$ms-size: 7pt;\n";
    for (main, sheet) in [
        // An overlay in a stylesheet.
        (
            "= Forces\n\nText.\n",
            "heading { font-size: 20pt; }\n@variant markscheme { heading { font-size: $ms-size; } }\n",
        ),
        // A scoped rule in content.
        (
            "#rule @variant markscheme heading { font-size: $ms-size; }\n\n= Forces\n\nText.\n",
            "heading { font-size: 20pt; }\n",
        ),
    ] {
        let world = variant_world(main, sheet, markscheme);
        let (messages, size) = build(&world, "exam");
        assert_eq!(messages, Vec::<String>::new(), "{main}{sheet}");
        assert_eq!(size, pt(20.0));
        let (messages, size) = build(&world, "markscheme");
        assert_eq!(messages, Vec::<String>::new(), "{main}{sheet}");
        assert_eq!(size, pt(7.0));
    }
}

/// A token that no build defines is still reported where the rule applies,
/// and a token's own definition is checked in every build.
#[test]
fn unknown_tokens_are_reported_where_the_rule_applies() {
    let world = variant_world(
        "= Forces\n\nText.\n",
        "$base: $missing;\n@variant markscheme { heading { font-size: $typo; } }\n\
         heading { font-size: $base; }\n",
        "",
    );
    let (exam, _) = build(&world, "exam");
    assert!(exam.iter().any(|m| m.contains("`$missing`")), "{exam:?}");
    assert!(!exam.iter().any(|m| m.contains("`$typo`")), "{exam:?}");
    let (markscheme, _) = build(&world, "markscheme");
    assert!(
        markscheme.iter().any(|m| m.contains("`$typo`")),
        "{markscheme:?}"
    );
    // The token's definition, first evaluated for the rule that does not
    // apply, is still reported.
    let world = variant_world(
        "= Forces\n\nText.\n",
        "$base: $missing;\n@variant markscheme { heading { font-size: $base; } }\n\
         heading { font-size: $base; }\n",
        "",
    );
    let (exam, _) = build(&world, "exam");
    assert!(exam.iter().any(|m| m.contains("`$missing`")), "{exam:?}");
}

/// The messages of a variant's diagnostics.
fn messages(world: &World, variant: &str) -> Vec<String> {
    build(world, variant).0
}

/// A content `override` may use a token only one variant defines when the
/// other builds drop the element: by `display: none`, on it or an
/// ancestor, or by a variant condition (#513).
#[test]
fn hidden_content_may_override_with_a_token_of_another_variant() {
    let markscheme = "$ms-gap: 7pt;\n$ms-ink: #d62728;\n";
    let figure = "#figure(override: (space-before: tok.ms-gap))[A ball.]";
    for (main, sheet) in [
        // Hidden by the exam's rules.
        (
            format!("= Forces\n\n{figure}\n"),
            "figure { display: none; }\n@variant markscheme { figure { display: block; } }\n",
        ),
        // Inside a block the exam hides.
        (
            "= Forces\n\n#figure(class: \"ms\")[A #strong(override: (color: tok.ms-ink))[ball].]\n"
                .to_string(),
            ".ms { display: none; }\n@variant markscheme { .ms { display: block; } }\n",
        ),
        // Inside an `#in-variant` of the mark scheme.
        (
            format!("= Forces\n\n#in-variant(\"markscheme\")[{figure}]\n"),
            "",
        ),
        // Inside an `#except-variant` of the exam.
        (
            format!("= Forces\n\n#except-variant(\"exam\")[{figure}]\n"),
            "",
        ),
    ] {
        let world = variant_world(&main, sheet, markscheme);
        assert_eq!(
            messages(&world, "exam"),
            Vec::<String>::new(),
            "{main}{sheet}"
        );
        assert_eq!(
            messages(&world, "markscheme"),
            Vec::<String>::new(),
            "{main}{sheet}"
        );
    }
}

/// An unknown token in content the build shows is still reported, and so
/// is one in content a build keeps only for its space (#513).
#[test]
fn unknown_tokens_in_shown_content_are_reported() {
    let figure = "#figure(override: (space-before: tok.ms-gap))[A ball.]";
    for sheet in ["", "figure { display: answer-space; }\n"] {
        let world = variant_world(&format!("= Forces\n\n{figure}\n"), sheet, "$ms-gap: 7pt;\n");
        let exam = messages(&world, "exam");
        assert!(
            exam.iter().any(|m| m.contains("`tok.ms-gap`")),
            "{sheet}: {exam:?}"
        );
        assert_eq!(
            messages(&world, "markscheme"),
            Vec::<String>::new(),
            "{sheet}"
        );
    }
}

/// An element the rules hide but its own `display` shows again is kept,
/// so its unknown token is reported; and a hidden cell of a grid whose
/// rules test columns is quiet like any hidden element (#513).
#[test]
fn hidden_content_is_judged_by_what_the_build_keeps() {
    let world = variant_world(
        "= Forces\n\n#figure(override: (display: \"block\", space-before: tok.ms-gap))[A ball.]\n",
        "figure { display: none; }\n",
        "$ms-gap: 7pt;\n",
    );
    let exam = messages(&world, "exam");
    assert!(exam.iter().any(|m| m.contains("`tok.ms-gap`")), "{exam:?}");
    let world = variant_world(
        "= Forces\n\n#grid(column-tracks: (auto, 1fr))[\n#cell[A] \
         #cell(class: \"ms\", override: (color: tok.ms-ink))[B]\n]\n",
        ".ms { display: none; }\n@variant markscheme { .ms { display: block; } }\n\
         cell:nth-col(2) { font-weight: 700; }\n",
        "$ms-ink: #d62728;\n",
    );
    assert_eq!(messages(&world, "exam"), Vec::<String>::new());
    assert_eq!(messages(&world, "markscheme"), Vec::<String>::new());
}
