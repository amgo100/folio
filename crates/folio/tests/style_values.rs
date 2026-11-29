//! Values whose type fits but that would draw garbage are errors at the
//! declaration (SPEC §5.1, #346): a font size that is not positive,
//! negative leading or line counts, a font weight outside 1 to 1000,
//! padding of more than four lengths, and borders that are not a width, a
//! style and a colour. A length is judged wherever it applies: its em part
//! and its absolute part apart.

use folio::{Severity, Target, World};

const MANIFEST: &str = r#"
[project]
entry = "main.fol"
edition = "2027"
compiler = "0.0.0"
styles = ["styles/main.fsty"]
"#;

/// The errors a build of a document with this stylesheet reports.
fn errors(style: &str) -> Vec<String> {
    errors_of(style, "= Title\n\nText.\n")
}

/// The errors a build of this content with this stylesheet reports.
fn errors_of(style: &str, text: &str) -> Vec<String> {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("styles/main.fsty", style).unwrap();
    world.set_source("main.fol", text).unwrap();
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    compiled
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .map(|d| d.message.to_string())
        .collect()
}

#[test]
fn values_that_would_draw_garbage_are_errors() {
    let positive = "a font size must be positive";
    let border = "a border is a width, a style and a colour";
    for (style, expected) in [
        ("paragraph { font-size: -5pt; }", positive),
        ("paragraph { font-size: 0pt; }", positive),
        ("paragraph { font-size: 0; }", positive),
        ("paragraph { font-size: -1em; }", positive),
        // Negative under a small enough font, wherever it applies.
        ("paragraph { font-size: 1em - 8pt; }", positive),
        (
            "paragraph { leading: -100pt; }",
            "the leading must not be negative",
        ),
        (
            "paragraph { leading: 0.5em - 2pt; }",
            "the leading must not be negative",
        ),
        ("paragraph { widows: -1; }", "`widows` counts lines"),
        ("paragraph { orphans: -2; }", "`orphans` counts lines"),
        (
            "paragraph { font-weight: 99999; }",
            "a font weight is from 1 to 1000",
        ),
        (
            "paragraph { font-weight: 0; }",
            "a font weight is from 1 to 1000",
        ),
        (
            "paragraph { padding: 1pt 2pt 3pt 4pt 5pt 6pt; }",
            "`padding` takes one to four lengths, not 6",
        ),
        (
            "paragraph { border: banana; }",
            "`banana` is not a border style",
        ),
        ("paragraph { border-top: 3; }", border),
        (
            "paragraph { border: 1pt 2pt solid; }",
            "one width, one style and one colour",
        ),
        (
            "paragraph { border-left: -1pt solid; }",
            "must not be negative",
        ),
        ("paragraph { border: auto; }", border),
        (
            "grid { header-rule: banana; }",
            "`banana` is not a border style",
        ),
    ] {
        let errors = errors(style);
        assert!(
            errors.iter().any(|e| e.contains(expected)),
            "{style}: {errors:?}"
        );
    }
}

#[test]
fn values_readers_can_use_are_accepted() {
    for style in [
        "paragraph { font-size: 12pt; leading: 0pt; widows: 0; orphans: 3; }",
        "paragraph { font-size: 1.2em; font-weight: 700; }",
        "paragraph { font-size: 1em + 2pt; leading: 0.5em + 1pt; }",
        "paragraph { font-weight: bold; }",
        "paragraph { padding: 4pt; }",
        "paragraph { padding: 3mm 4mm; }",
        "paragraph { padding: 0pt 0pt 0pt 1.5em; }",
        "paragraph { border: 0.5pt solid #808080; }",
        "paragraph { border: none; border-top: auto; border-bottom: none; }",
        "paragraph { border: #808080 dashed 1pt; }",
        "paragraph { border-left: dotted; }",
        "$accent: #336699;\nparagraph { border-left: 1.5pt solid $accent; }",
        "paragraph { border-top: 0.5pt none; border-bottom: hidden; }",
        "grid { header-rule: 0.4pt solid; }",
    ] {
        assert_eq!(errors(style), Vec::<String>::new(), "{style}");
    }
}

/// Content writes a border's style as a string (SPEC §4.2): it is checked
/// as the keyword it names.
#[test]
fn borders_in_content_take_strings() {
    for text in [
        "#figure(override: (border: \"none\"))[A]\n",
        "#figure(override: (border: (0.5pt, \"dashed\")))[A]\n",
    ] {
        assert_eq!(errors_of("", text), Vec::<String>::new(), "{text}");
    }
    let errors = errors_of("", "#figure(override: (border: (0.5pt, \"banana\")))[A]\n");
    assert!(
        errors
            .iter()
            .any(|e| e.contains("`banana` is not a border style")),
        "{errors:?}"
    );
}
