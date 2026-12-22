//! Values whose type fits but that would draw garbage are errors at the
//! declaration (SPEC §5.1, #346): a font size that is not positive,
//! negative leading or line counts, a font weight outside 1 to 1000,
//! padding of more than four lengths or of a negative one, sized blocks
//! with a negative height or line count or ruled lines no distance apart,
//! language tags and feature settings that are not ones, and borders that are not a width, a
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
        // SPEC §7.2, #1630: rounded corners.
        (
            "paragraph { border-radius: 1pt 2pt 3pt 4pt 5pt; }",
            "`border-radius` takes one to four radii, not 5",
        ),
        (
            "paragraph { border-radius: -2pt; }",
            "a corner's radius must not be negative",
        ),
        (
            "paragraph { border-radius: 2pt -10%; }",
            "a corner's radius must not be negative",
        ),
        (
            "paragraph { border-radius: 1em - 30pt; }",
            "a corner's radius must not be negative",
        ),
        // SPEC §6.3, #591: sized blocks.
        (
            "paragraph { padding: -3pt; }",
            "padding must not be negative",
        ),
        (
            "paragraph { padding: 2pt -1em; }",
            "padding must not be negative",
        ),
        (
            "paragraph { min-height: -5pt; }",
            "`min-height` must not be negative",
        ),
        (
            "paragraph { min-height: 1em - 30pt; }",
            "`min-height` must not be negative",
        ),
        (
            "paragraph { rule-lines: -2; }",
            "`rule-lines` counts lines and must not be negative",
        ),
        (
            "paragraph { rule-spacing: -3pt; }",
            "`rule-spacing` must be positive",
        ),
        (
            "paragraph { rule-spacing: 0pt; }",
            "`rule-spacing` must be positive",
        ),
        (
            "paragraph { lang: \"not a tag\"; }",
            "`not a tag` is not a language tag",
        ),
        (
            "paragraph { features: \"smcpx\"; }",
            "`smcpx` is not an OpenType feature setting",
        ),
        (
            "paragraph { features: \"smcp\", \"ss01=x\"; }",
            "`ss01=x` is not an OpenType feature setting",
        ),
        // SPEC §6.3, D-640-1.
        (
            "paragraph { space-scale: -2; }",
            "`space-scale` is above 0 and at most 100, not -2",
        ),
        (
            "paragraph { space-scale: 0; }",
            "`space-scale` is above 0 and at most 100, not 0",
        ),
        (
            "paragraph { space-scale: 500; }",
            "`space-scale` is above 0 and at most 100, not 500",
        ),
        // D-1336-1.
        (
            "paragraph { space-scale: 0%; }",
            "`space-scale` is above 0% and at most 10000%, not 0%",
        ),
        (
            "paragraph { space-scale: -29%; }",
            "`space-scale` is above 0% and at most 10000%, not -29%",
        ),
        (
            "paragraph { space-scale: 101; }",
            "`space-scale` is above 0 and at most 100, not 101",
        ),
        (
            "paragraph { space-allowance: 0; }",
            "`space-allowance` is above 0 and at most 100, not 0",
        ),
        (
            "image { width: 0; }",
            "a `width` given as a number of line widths must be above 0, not 0",
        ),
        (
            "image { width: -1.5; }",
            "a `width` given as a number of line widths must be above 0, not -1.5",
        ),
        (
            "image { width: 0%; }",
            "a `width` given as a ratio must be above 0%",
        ),
        (
            "image { width: -2cm; }",
            "a `width` given as a length must be positive",
        ),
        (
            "image { width: 0pt; }",
            "a `width` given as a length must be positive",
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
        "paragraph { border-radius: 6pt; } .tag { border-radius: 50%; }",
        "paragraph { border-radius: 6pt 0pt 1em 10%; }",
        "paragraph { padding: 0pt; min-height: 0pt; rule-lines: 0; rule-spacing: 1pt; }",
        "paragraph { min-height: 2em; rule-lines: 3; rule-spacing: 1.5em; }",
        "paragraph { lang: \"en-GB\"; features: \"smcp\", \"-liga\", \"ss01=2\"; }",
        "paragraph { features: none; lang: auto; }",
        "paragraph { space-scale: 0.5; } figure { space-scale: 100; }",
        "paragraph { space-scale: 50%; } figure { space-scale: 0.5; } .a { space-allowance: 150%; }",
        "image { width: 0.5; } figure image { width: 50%; } .wide { width: 2; }",
        "image { width: auto; } .small { width: 3cm; }",
    ] {
        assert_eq!(errors(style), Vec::<String>::new(), "{style}");
    }
}

/// Content writes a border's style as a string (SPEC §4.2): it is checked
/// as the keyword it names.
/// Values from content are checked as a stylesheet's are (SPEC §5.4).
#[test]
fn values_from_content_are_checked_too() {
    for (text, expected) in [
        (
            "#figure(override: (padding: (1pt, -2pt)))[A]\n",
            "padding must not be negative",
        ),
        (
            "#figure(override: (min-height: -1cm))[A]\n",
            "`min-height` must not be negative",
        ),
        (
            "#styled(lang: \"en_GB\")[A]\n",
            "`en_GB` is not a language tag",
        ),
    ] {
        let errors = errors_of("", text);
        assert!(
            errors.iter().any(|e| e.contains(expected)),
            "{text}: {errors:?}"
        );
    }
}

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
