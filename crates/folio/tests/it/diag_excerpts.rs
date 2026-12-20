//! How diagnostics show their source in a terminal (#600): a long line is
//! shown as a window around the place a diagnostic points at, with the
//! line and column in the file itself.

use folio::{Target, World, diag};

const MANIFEST: &str = "[components]\nunits = {}\nexam = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n";

fn rendered(main: &str) -> String {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("main.fol", main).unwrap();
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    diag::render(&world, &compiled.diagnostics, false)
}

#[test]
fn a_long_line_is_shown_as_a_window() {
    let words = "word ".repeat(800);
    let text = rendered(&format!("= Title\n\n{words}#oops and more {words}\n"));
    // The file's own line and column.
    let column = words.len() + 2;
    assert!(text.contains(&format!("main.fol:3:{column}")), "{text}");
    // No line of the excerpt is anywhere near the line's length.
    let longest = text.lines().map(|l| l.chars().count()).max().unwrap();
    assert!(longest < 200, "{longest}\n{text}");
    assert!(text.contains("… word"), "{text}");
    assert!(text.contains("#oops and more"), "{text}");
    // A short line is shown whole, as it was.
    let short = rendered("Some #oops here.\n");
    assert!(short.contains("Some #oops here."), "{short}");
    assert!(!short.contains('…'), "{short}");
}

/// Markdown habits get hints for what Folio writes instead (#600).
#[test]
fn markdown_habits() {
    let text = rendered("# Heading\n\nText.\n");
    assert!(text.contains("headings are written with `=`"), "{text}");
    let text = rendered("Some **bold** text.\n");
    assert_eq!(text.matches("warning").count(), 1, "{text}");
    assert!(text.contains("`*bold*`"), "{text}");
    // After punctuation too, once.
    let text = rendered("Some (**bold**) text.\n");
    assert_eq!(text.matches("warning").count(), 1, "{text}");
}

/// A long line with non-breaking spaces near the cut, and a span that
/// takes in the line's break, are shown without panicking.
#[test]
fn windows_cut_at_character_boundaries() {
    let words = "w\u{a0}o ".repeat(300);
    let text = rendered(&format!("{words}#oops {words}\n"));
    assert!(text.contains("#oops"), "{text}");
}

/// The warning for a font family no font has points at the declaration
/// that names it, with the text set in it beside it (#600).
#[test]
fn an_unknown_family_points_at_its_declaration() {
    let manifest = format!("{MANIFEST}styles = [\"main.fsty\"]\n");
    let mut world = World::new(&manifest).unwrap();
    world
        .set_source(
            "main.fsty",
            "doc { font: \"Source Serif 4\", \"Nonexistent Family\"; }\n",
        )
        .unwrap();
    world.set_source("main.fol", "Text.\n").unwrap();
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    let text = diag::render(&world, &compiled.diagnostics, false);
    assert!(
        text.contains("the font family `Nonexistent Family` is not available"),
        "{text}"
    );
    assert!(text.contains("main.fsty:1:"), "{text}");
    assert!(text.contains("text set in it"), "{text}");
}

/// The rendered diagnostics of a build of two stylesheets and some content.
fn rendered_styles(a: &str, b: &str, main: &str) -> String {
    let manifest = format!("{MANIFEST}styles = [\"a.fsty\", \"b.fsty\"]\n");
    let mut world = World::new(&manifest).unwrap();
    world.set_source("a.fsty", a).unwrap();
    world.set_source("b.fsty", b).unwrap();
    world.set_source("main.fol", main).unwrap();
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    diag::render(&world, &compiled.diagnostics, false)
}

/// The warning points at the declaration the cascade chose for the text,
/// not at the first that names the family (#788): a rule for an element
/// the document does not have sets nothing.
#[test]
fn an_unknown_family_points_at_the_declaration_that_set_it() {
    let text = rendered_styles(
        "heading { font: \"Foo\"; }\n",
        "strong { font: \"Foo\"; }\n",
        "Some *bold* text.\n",
    );
    assert!(
        text.contains("the font family `Foo` is not available"),
        "{text}"
    );
    assert!(text.contains("b.fsty:1:16"), "{text}");
    assert!(!text.contains("a.fsty"), "{text}");
    // Of two rules for the same text, the one that wins.
    let text = rendered_styles(
        "strong { font: \"Foo\"; }\n",
        "strong { font: \"Source Serif 4\", \"Foo\"; }\n",
        "Some *bold* text.\n",
    );
    assert!(text.contains("b.fsty:1:34"), "{text}");
    // Inherited from the element around the text.
    let text = rendered_styles(
        "heading { font: \"Foo\"; }\n",
        "doc { font: \"Foo\"; }\n",
        "Some *bold* text.\n",
    );
    assert!(text.contains("b.fsty:1:"), "{text}");
    assert!(!text.contains("a.fsty"), "{text}");
}

/// A declaration whose value the style leaves out did not set the font:
/// the warning goes to one that names the family.
#[test]
fn an_unknown_family_skips_a_declaration_left_out() {
    let text = rendered_styles(
        "doc { font: \"Foo\"; }\n",
        "strong { font: 12pt; }\n",
        "Some *bold* text.\n",
    );
    assert!(
        text.contains("the font family `Foo` is not available"),
        "{text}"
    );
    assert!(text.contains("a.fsty:1:13"), "{text}");
    // Also where another rule names the family first: the font is the
    // parent's, and so is the declaration.
    let text = rendered_styles(
        "heading { font: \"Foo\"; }\n",
        "doc { font: \"Foo\"; }\nstrong { font: 12pt; }\n",
        "Some *bold* text.\n",
    );
    assert!(text.contains("b.fsty:1:13"), "{text}");
    assert!(!text.contains("a.fsty"), "{text}");
}

/// Where the warning falls back to a declaration naming the family, it is
/// one of a rule that applies to the build, not another variant's (#788).
#[test]
fn an_unknown_family_skips_another_variants_rule() {
    let manifest = format!(
        "{MANIFEST}styles = [\"a.fsty\", \"b.fsty\"]\n\n\
         [variants.exam]\ntargets = [\"pdf\"]\n\n\
         [variants.markscheme]\ntargets = [\"pdf\"]\n"
    );
    let mut world = World::new(&manifest).unwrap();
    world
        .set_source(
            "a.fsty",
            "@variant markscheme { strong { font: \"Foo\"; } }\ndoc { font: \"Foo\"; }\n",
        )
        .unwrap();
    world
        .set_source("b.fsty", "strong { font: 12pt; }\n")
        .unwrap();
    world.set_source("main.fol", "Some *bold* text.\n").unwrap();
    let exam = folio::Name::new("exam").unwrap();
    let compiled = folio::compile(&world, Target::Pdf, Some(&exam)).unwrap();
    let text = diag::render(&world, &compiled.diagnostics, false);
    assert!(
        text.contains("the font family `Foo` is not available"),
        "{text}"
    );
    assert!(text.contains("a.fsty:2:13"), "{text}");
    assert!(!text.contains("a.fsty:1:"), "{text}");
}

/// A declaration that names the family through a token is where the
/// warning points when no rule names it as a string (#788).
#[test]
fn an_unknown_family_through_a_token() {
    let text = rendered_styles(
        "$mono: \"Foo\";\ndoc { font: $mono; }\n",
        "\n",
        "Some text.\n",
    );
    assert!(
        text.contains("the font family `Foo` is not available"),
        "{text}"
    );
    assert!(text.contains("a.fsty:2:7"), "{text}");
}

/// A scoped rule in content and a local override name the family where
/// they set it (#788).
#[test]
fn an_unknown_family_points_at_content_that_set_it() {
    let text = rendered_styles(
        "strong { font: \"Foo\"; }\n",
        "\n",
        "#rule strong { font: \"Foo\"; }\nSome *bold* text.\n",
    );
    assert!(text.contains("main.fol:1:22"), "{text}");
    assert!(!text.contains("a.fsty"), "{text}");
    let text = rendered_styles(
        "strong { font: \"Foo\"; }\n",
        "\n",
        "Some #styled(font: \"Foo\")[styled] text.\n",
    );
    assert!(text.contains("main.fol:1:20"), "{text}");
    assert!(!text.contains("a.fsty"), "{text}");
}

/// `--root` given the manifest rather than its directory says so (#600).
#[test]
fn a_root_that_is_the_manifest() {
    let dir = tempfile::tempdir().unwrap();
    let manifest = dir.path().join("folio.toml");
    std::fs::write(&manifest, MANIFEST).unwrap();
    let error = folio::loader::find_root(Some(&manifest)).unwrap_err();
    let message = error.to_string();
    assert!(message.contains("is the folio.toml file"), "{message}");
    assert!(
        message.contains(&dir.path().display().to_string()),
        "{message}"
    );
}

/// A colour by its name and a length without its unit get hints (#600).
#[test]
fn stylesheet_slips() {
    let manifest = format!("{MANIFEST}styles = [\"main.fsty\"]\n");
    let mut world = World::new(&manifest).unwrap();
    world
        .set_source("main.fsty", "doc { color: red; font-size: 12; }\n")
        .unwrap();
    world.set_source("main.fol", "Text.\n").unwrap();
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    let text = diag::render(&world, &compiled.diagnostics, false);
    assert!(text.contains("write a colour as `#hex`"), "{text}");
    assert!(text.contains("add a unit, such as `12pt`"), "{text}");
}

/// Slips in content and scripts, each reported once, with what to write.
#[test]
fn content_slips() {
    // An inner block closed by the `]` meant for the outer one.
    let text = rendered("#strong[\n  Outer.\n  #emph[\n    Inner.\n]\n\nAfter.\n");
    assert!(
        text.contains("the `]` on line 5 closes the `[` of line 3"),
        "{text}"
    );
    // With a comment after the block too.
    let text = rendered("#strong[\n  Outer.\n  #emph[\n    Inner.\n]\n// end");
    assert!(
        text.contains("the `]` on line 5 closes the `[` of line 3"),
        "{text}"
    );
    // A field without its colon is one error.
    let text = rendered("#element thing(name str)\n");
    assert_eq!(text.matches("error").count(), 1, "{text}");
    assert!(text.contains("a field is written `name: type`"), "{text}");
    // A name close to one that is bound.
    let text = rendered("#queston[x]\n#let speed = 1\n#spead\n");
    assert!(text.contains("did you mean `question`?"), "{text}");
    assert!(text.contains("did you mean `speed`?"), "{text}");
    // Not for a short name close to many: `nope` is not `type`.
    assert!(!rendered("#nope\n").contains("did you mean"));
    // A hyphenated name the script binds, in an equation.
    let text = rendered("#let range-of(a, b) = a\n$qty(range-of(1, 2), \"m\")$\n");
    assert!(
        text.contains("in an equation, `range-of` is `range` minus `of`"),
        "{text}"
    );
}
