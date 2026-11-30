//! Mistakes in a stylesheet that would otherwise go unnoticed are reported
//! where they are written (SPEC §5.1, §6.2, #591): a `show-only` name that
//! is neither an element nor a part of one, an attribute test on a field
//! the element does not have, and tokens defined in terms of each other,
//! even when no rule uses them.

use folio::{Severity, Target, World};

const MANIFEST: &str = r#"
[project]
entry = "main.fol"
edition = "2027"
compiler = "0.0.0"
styles = ["styles/main.fsty"]
"#;

/// The diagnostics a build of this content with this stylesheet reports,
/// with their severity and the text they point at.
fn diagnostics(style: &str, text: &str) -> Vec<(Severity, String, String)> {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("styles/main.fsty", style).unwrap();
    world.set_source("main.fol", text).unwrap();
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    compiled
        .diagnostics
        .iter()
        .map(|d| {
            let at = folio::diag::locate(&world, d.span).map_or(String::new(), |l| {
                let source = world.source(&l.path).unwrap();
                source.text()[l.bytes].to_string()
            });
            (d.severity, d.message.to_string(), at)
        })
        .collect()
}

const PAPER: &str = "#exam.question[What is $g$? #exam.answer[$9.8$ m/s²]]\n";

#[test]
fn an_unknown_show_only_name_is_an_error() {
    let found = diagnostics("exam.question { show-only: anwser; }\n", PAPER);
    let error = found
        .iter()
        .find(|(severity, ..)| *severity == Severity::Error)
        .unwrap_or_else(|| panic!("{found:?}"));
    assert!(
        error
            .1
            .starts_with("wrong value for `show-only`: `anwser` is neither an element"),
        "{found:?}"
    );
    assert_eq!(error.2, "show-only: anwser;");

    let found = diagnostics("paragraph { show-only: nosuch; }\n", "Text.\n");
    assert!(
        found
            .iter()
            .any(|(s, m, _)| *s == Severity::Error && m.contains("`nosuch` is neither")),
        "{found:?}"
    );
    // From content too.
    let found = diagnostics(
        "",
        "#exam.question(override: (show-only: (\"answer\", \"nosuch\")))[Q #exam.answer[A]]\n",
    );
    assert!(
        found.iter().any(|(s, m, _)| *s == Severity::Error
            && m.starts_with("wrong value for `show-only` in `override`: `nosuch`")),
        "{found:?}"
    );
}

#[test]
fn show_only_names_of_elements_and_parts_are_accepted() {
    for style in [
        "exam.question { show-only: answer mark; }\n",
        "exam.question { show-only: \"exam.answer\"; }\n",
        "figure { show-only: caption; }\n",
        "paragraph { show-only: none; }\n",
    ] {
        let errors: Vec<_> = diagnostics(style, PAPER)
            .into_iter()
            .filter(|(s, ..)| *s == Severity::Error)
            .collect();
        assert_eq!(errors, [], "{style}");
    }
}

#[test]
fn an_attribute_test_on_a_field_the_element_lacks_warns() {
    let found = diagnostics("heading[levle=2] { color: red; }\n", "= Title\n");
    assert!(
        found.iter().any(|(s, m, at)| *s == Severity::Warning
            && m == "`heading` has no field `levle`, so this test matches nothing"
            && at == "levle"),
        "{found:?}"
    );
    let found = diagnostics("heading[label] { color: red; }\n", "= Title\n");
    assert!(
        found
            .iter()
            .any(|(s, m, _)| *s == Severity::Warning && m.contains("no field `label`")),
        "{found:?}"
    );
    for style in [
        "heading[level=2] { color: red; }\n",
        "figure[class] { color: red; }\n",
        "exam.question[marks] { color: red; }\n",
        "[anything=1] { color: red; }\n",
    ] {
        let found: Vec<_> = diagnostics(style, "= Title\n")
            .into_iter()
            .filter(|(_, m, _)| m.contains("so this test matches nothing"))
            .collect();
        assert_eq!(found, [], "{style}");
    }
}

#[test]
fn a_token_cycle_is_reported_where_it_is_defined() {
    let found = diagnostics("$d: $e;\n$e: $d;\n$f: 1pt;\n", "Text.\n");
    let errors: Vec<_> = found
        .iter()
        .filter(|(s, ..)| *s == Severity::Error)
        .map(|(_, m, at)| (m.as_str(), at.as_str()))
        .collect();
    assert_eq!(
        errors,
        [
            ("token `$d` is defined in terms of itself", "$d: $e;"),
            ("token `$e` is defined in terms of itself", "$e: $d;"),
        ]
    );
    // Used by a rule, it is not reported again.
    let found = diagnostics(
        "$d: $e * 2;\n$e: $d;\nparagraph { indent: $d; }\n",
        "Text.\n",
    );
    let errors = found.iter().filter(|(s, ..)| *s == Severity::Error).count();
    assert_eq!(errors, 2, "{found:?}");
}

/// A language tag whose language is not an ISO 639 code is a warning where
/// it is written, in a stylesheet, in content and in the manifest
/// (D-591-1); the tag is still used.
#[test]
fn an_unknown_language_code_warns() {
    let warned = |found: &[(Severity, String, String)], code: &str| {
        found.iter().any(|(s, m, _)| {
            *s == Severity::Warning
                && m.starts_with(&format!("`{code}`"))
                && m.contains("is not a language code of ISO 639")
        })
    };
    let found = diagnostics("paragraph { lang: \"xx-nonsense\"; }\n", "Text.\n");
    assert!(warned(&found, "xx"), "{found:?}");
    let found = diagnostics("", "#styled(lang: \"pk\")[Text.]\n");
    assert!(warned(&found, "pk"), "{found:?}");
    for style in [
        "paragraph { lang: \"en-GB\"; }\n",
        "paragraph { lang: \"fil\"; }\n",
        "paragraph { lang: \"PL\"; }\n",
    ] {
        let found = diagnostics(style, "Text.\n");
        assert!(
            !found.iter().any(|(_, m, _)| m.contains("ISO 639")),
            "{style}: {found:?}"
        );
    }

    let manifest = MANIFEST.replace(
        "compiler = \"0.0.0\"",
        "compiler = \"0.0.0\"\nlang = \"xx-ZZ\"",
    );
    let mut world = World::new(&manifest).unwrap();
    world.set_source("styles/main.fsty", "").unwrap();
    world.set_source("main.fol", "Text.\n").unwrap();
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    assert!(
        compiled
            .diagnostics
            .iter()
            .any(|d| d.severity == Severity::Warning
                && d.message
                    .starts_with("`xx` in `xx-ZZ` is not a language code of ISO 639")),
        "{:?}",
        compiled.diagnostics
    );
}

/// A `show-only` name qualified with its component's namespace keeps what
/// the plain name keeps, in Select and in the parts a template reads alike.
#[test]
fn a_qualified_show_only_name_keeps_the_element() {
    let shown = |style: &str| {
        let mut world = World::new(MANIFEST).unwrap();
        world.set_source("styles/main.fsty", style).unwrap();
        world.set_source("main.fol", PAPER).unwrap();
        let selected = folio::select(&world, Target::Pdf, None).unwrap().unwrap();
        format!("{:?}", selected.root)
    };
    let show = "exam.answer { display: block; }\n";
    let plain = shown(&format!("{show}exam.question {{ show-only: answer; }}\n"));
    let qualified = shown(&format!(
        "{show}exam.question {{ show-only: \"exam.answer\"; }}\n"
    ));
    assert!(plain.contains("9.8"), "{plain}");
    assert!(qualified.contains("9.8"), "{qualified}");
    assert!(!qualified.contains("What is"), "{qualified}");
}

/// Fields evaluation gives built-in elements are fields to attribute tests.
#[test]
fn fields_evaluation_adds_are_known() {
    let found = diagnostics("math[tree] { color: red; }\n", "Text $x$.\n");
    assert!(
        !found.iter().any(|(_, m, _)| m.contains("matches nothing")),
        "{found:?}"
    );
}

/// `extend` (SPEC §7.1) is a property of the Extent group: `none`, `outer`,
/// `inner` or `both`, on blocks. Margin columns are not laid out yet, so a
/// declaration that widens a block warns that it has no effect.
#[test]
fn extend_is_checked_and_warns_until_margin_columns_are_laid_out() {
    let found = diagnostics("figure { extend: outer; }\n", "Text.\n");
    assert!(
        found.iter().any(|(s, m, at)| *s == Severity::Warning
            && m == "`extend` is not implemented yet, so this declaration has no effect"
            && at == "extend: outer;"),
        "{found:?}"
    );
    let found = diagnostics("figure { extend: wide; }\n", "Text.\n");
    assert!(
        found.iter().any(|(s, m, _)| *s == Severity::Error
            && m.starts_with("wrong value for `extend`: expected none | outer | inner | both")),
        "{found:?}"
    );
    // The initial value changes nothing, so it is not reported.
    let found = diagnostics("figure { extend: none; }\n", "Text.\n");
    assert!(
        !found.iter().any(|(_, m, _)| m.contains("`extend`")),
        "{found:?}"
    );
    // On an element that is always inline it cannot apply.
    let found = diagnostics("strong { extend: both; }\n", "Text.\n");
    assert!(
        found.iter().any(|(s, m, _)| *s == Severity::Warning
            && m.starts_with("`extend` does not apply to `strong`, which is inline")),
        "{found:?}"
    );
    assert!(
        !found.iter().any(|(_, m, _)| m.contains("not implemented")),
        "{found:?}"
    );
}
