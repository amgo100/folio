//! Local overrides (SPEC §5.4): the styled span or block, the lint
//! `override-literal`, and the list of overrides that
//! `folio check --report overrides` and the language server show.

use folio::diag::locate;
use folio::style::{NodeName, Styled, StyledNode};
use folio::{BuildKey, Name, OverrideForm, Target, World};
use folio_component::{Abs, Color, Value};

const MANIFEST: &str = r#"
[project]
entry = "main.fol"
edition = "2027"
compiler = "0.0.0"
styles = ["styles/main.fsty"]

[variants.exam]
targets = ["pdf"]

[variants.markscheme]
targets = ["pdf"]

[formatting]
overrides-sheet = "styles/overrides.fsty"
"#;

fn name(text: &str) -> Name {
    Name::new(text).unwrap()
}

fn world(main: &str, sheets: &[(&str, &str)]) -> World {
    let mut world = World::builder().build(MANIFEST, None).unwrap();
    world.set_source("main.fol", main).unwrap();
    world.set_source("styles/main.fsty", "").unwrap();
    world.set_source("styles/overrides.fsty", "").unwrap();
    for (path, text) in sheets {
        world.set_source(path, text).unwrap();
    }
    world
}

fn builds() -> Vec<BuildKey> {
    ["exam", "markscheme"]
        .into_iter()
        .map(|variant| BuildKey {
            variant: Some(name(variant)),
            version: None,
            target: Target::Pdf,
        })
        .collect()
}

/// The diagnostics of the exam build: severity, code and message.
fn diagnostics(world: &World) -> Vec<(String, Option<String>, String)> {
    folio::compile(world, Target::Pdf, Some(&name("exam")))
        .unwrap()
        .diagnostics
        .iter()
        .map(|d| {
            (
                d.severity.name().to_string(),
                d.code.as_ref().map(ToString::to_string),
                d.message.to_string(),
            )
        })
        .collect()
}

#[track_caller]
fn styled(world: &World, variant: &str) -> Styled {
    let variant = name(variant);
    let compiled = folio::compile(world, Target::Pdf, Some(&variant)).unwrap();
    assert!(!compiled.has_errors(), "{:?}", compiled.diagnostics);
    folio::styles(world, Target::Pdf, Some(&variant))
        .unwrap()
        .unwrap()
}

fn all<'a>(styled: &'a Styled, element: &str) -> Vec<&'a StyledNode> {
    styled
        .nodes()
        .into_iter()
        .filter(|n| matches!(&n.name, NodeName::Element(q) if q.to_string() == element))
        .collect()
}

fn get(styled: &Styled, node: &StyledNode, property: &str) -> Value {
    styled.value(node, property).cloned().unwrap_or(Value::None)
}

const RED: Color = Color::rgb(0xd6, 0x27, 0x28);

#[test]
fn styled_span_styles_its_content() {
    let world = world(
        "Please #styled(color: tok.warn, font-weight: 700)[read carefully] now.\n",
        &[("styles/main.fsty", "$warn: #d62728;\n")],
    );
    let exam = styled(&world, "exam");
    let span = all(&exam, "styled");
    assert_eq!(span.len(), 1);
    assert_eq!(get(&exam, span[0], "color"), Value::Color(RED));
    assert_eq!(get(&exam, span[0], "font-weight"), Value::Int(700));
    // The paragraph around it keeps its own style.
    let paragraph = all(&exam, "paragraph")[0];
    assert_eq!(get(&exam, paragraph, "color"), Value::Color(Color::BLACK));
    // The span is in the paragraph's line, not a block of its own.
    let document = folio::document(&world, Some(&name("exam")))
        .unwrap()
        .unwrap();
    let repr = document.repr();
    assert!(
        repr.contains("paragraph") && !repr.contains("\n  styled"),
        "{repr}"
    );
}

#[test]
fn styled_block_holds_paragraphs() {
    let world = world(
        "#styled(font-size: 14pt)[First paragraph.\n\nSecond paragraph.]\n",
        &[],
    );
    let exam = styled(&world, "exam");
    let block = all(&exam, "styled")[0];
    assert_eq!(get(&exam, block, "font-size"), Value::Length(Abs::pt(14.0)));
    let paragraphs = all(&exam, "paragraph");
    assert_eq!(paragraphs.len(), 2);
    for paragraph in paragraphs {
        assert_eq!(
            get(&exam, paragraph, "font-size"),
            Value::Length(Abs::pt(14.0))
        );
    }
    // It lays out: the text reaches the pages.
    let compiled = folio::compile(&world, Target::Pdf, Some(&name("exam"))).unwrap();
    assert!(
        compiled.diagnostics.is_empty(),
        "{:?}",
        compiled.diagnostics
    );
}

#[test]
fn styled_wins_over_scoped_rules() {
    // A styled span is the strongest form (SPEC §5.4): it wins over a
    // scoped rule around it and over the overrides sheet.
    let world = world(
        "#rule styled { color: $green; }\n#styled(color: tok.red)[Text] <s:one>\n",
        &[
            ("styles/main.fsty", "$red: #d62728;\n$green: #00ff00;\n"),
            ("styles/overrides.fsty", "#{s:one} { color: #0000ff; }\n"),
        ],
    );
    let exam = styled(&world, "exam");
    assert_eq!(
        get(&exam, all(&exam, "styled")[0], "color"),
        Value::Color(RED)
    );
}

#[test]
fn styled_fields_are_checked_as_properties() {
    let unknown = world("#styled(colr: \"red\")[Text]\n", &[]);
    let found = diagnostics(&unknown);
    assert!(
        found
            .iter()
            .any(|(s, _, m)| s == "error" && m.starts_with("unknown property `colr`")),
        "{found:?}"
    );
    let wrong = world("#styled(font-size: \"big\")[Text]\n", &[]);
    let found = diagnostics(&wrong);
    assert!(
        found
            .iter()
            .any(|(s, _, m)| s == "error" && m.starts_with("wrong value for `font-size`")),
        "{found:?}"
    );
    // Its properties cannot be limited to a variant: a scoped rule can.
    let scoped = world("#styled(color@markscheme: tok.red)[Text]\n", &[]);
    let found = diagnostics(&scoped);
    assert!(
        found.iter().any(|(s, _, m)| s == "error"
            && m == "a property of `styled` cannot be limited to a variant or target"),
        "{found:?}"
    );
}

#[test]
fn raw_colours_are_linted() {
    // A literal colour in content or in a scoped rule: a token keeps it in
    // step with the stylesheets.
    for main in [
        "#figure(override: (color: rgb(\"d62728\")))[]\n",
        "#styled(color: rgb(\"d62728\"))[Text]\n",
        "#rule paragraph { color: #d62728; }\nText.\n",
        "#rule paragraph { color: rgb(\"d62728\"); }\nText.\n",
    ] {
        let world = world(main, &[]);
        let found = diagnostics(&world);
        assert!(
            found
                .iter()
                .any(|(s, c, _)| s == "warning" && c.as_deref() == Some("override-literal")),
            "{main}: {found:?}"
        );
    }
    // A token is not a literal; neither is a colour in a stylesheet.
    for main in [
        "#figure(override: (color: tok.red))[]\n",
        "#styled(color: tok.red)[Text]\n",
        "#rule paragraph { color: $red; }\nText.\n",
    ] {
        let world = world(
            main,
            &[(
                "styles/main.fsty",
                "$red: #d62728;\nparagraph { color: #00ff00; }\n",
            )],
        );
        let found = diagnostics(&world);
        assert!(
            found
                .iter()
                .all(|(_, c, _)| c.as_deref() != Some("override-literal")),
            "{main}: {found:?}"
        );
    }
}

/// Each form is listed, with its span, its subject, its properties and
/// its scope (SPEC §5.4).
#[test]
fn every_form_is_listed_with_its_span() {
    let main = "#rule @variant markscheme question { numbering: \"(a)\"; }\n\
                #figure(placement: wrap, width: 1/3, override: (space-before: 24pt))[] <fig:ball>\n\
                #figure(override@markscheme: (space-before: 2pt), width@markscheme: 50%)[]\n\
                Read #styled(font-weight: 700)[carefully].\n";
    let world = world(
        main,
        &[(
            "styles/overrides.fsty",
            "#{fig:ball} { space-after: 4pt; }\nfigure { space-after: 1pt; }\n",
        )],
    );
    let list = folio::overrides(&world, builds()).unwrap();
    let text = |span| {
        let location = locate(&world, folio_syntax::DiagSpan::from(span)).unwrap();
        let source = if location.path == "main.fol" {
            main.to_string()
        } else {
            "#{fig:ball} { space-after: 4pt; }\nfigure { space-after: 1pt; }\n".to_string()
        };
        (
            location.path.to_string(),
            source[location.bytes].to_string(),
        )
    };
    let rows: Vec<_> = list
        .iter()
        .map(|o| {
            (
                o.form,
                o.subject.to_string(),
                o.properties
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>(),
                o.scope.as_ref().map(ToString::to_string),
            )
        })
        .collect();
    let strs = |items: &[&str]| items.iter().map(ToString::to_string).collect::<Vec<_>>();
    assert_eq!(
        rows,
        [
            (
                OverrideForm::IdRule,
                "#{fig:ball}".into(),
                strs(&["space-after"]),
                None
            ),
            (
                OverrideForm::ScopedRule,
                "question".into(),
                strs(&["numbering"]),
                Some("variant markscheme".into())
            ),
            (
                OverrideForm::Attribute,
                "figure".into(),
                strs(&["space-before"]),
                None
            ),
            (
                OverrideForm::Hint,
                "figure".into(),
                strs(&["placement", "width"]),
                None
            ),
            (
                OverrideForm::Attribute,
                "figure".into(),
                strs(&["space-before"]),
                Some("markscheme".into())
            ),
            (
                OverrideForm::Hint,
                "figure".into(),
                strs(&["width"]),
                Some("markscheme".into())
            ),
            (
                OverrideForm::Styled,
                "styled".into(),
                strs(&["font-weight"]),
                None
            ),
        ]
    );
    assert_eq!(list[0].label.as_deref(), Some("fig:ball"));
    assert_eq!(list[2].label.as_deref(), Some("fig:ball"));
    let spans: Vec<_> = list.iter().map(|o| text(o.span)).collect();
    assert_eq!(
        spans[0],
        (
            "styles/overrides.fsty".into(),
            "#{fig:ball} { space-after: 4pt; }".into()
        )
    );
    assert!(
        spans[1].1.starts_with("rule @variant markscheme question"),
        "{spans:?}"
    );
    assert!(
        spans[2].1.starts_with("figure(placement: wrap"),
        "{spans:?}"
    );
    assert!(
        spans[4].1.starts_with("figure(override@markscheme"),
        "{spans:?}"
    );
    assert!(
        spans[6].1.starts_with("styled(font-weight: 700)"),
        "{spans:?}"
    );
}

#[test]
fn overrides_made_in_a_loop_are_listed_once() {
    let world = world(
        "#for i in range(3) [#figure(override: (space-before: 2pt))[]]\n",
        &[],
    );
    let list = folio::overrides(&world, builds()).unwrap();
    assert_eq!(list.len(), 1, "{list:?}");
    assert_eq!(list[0].form, OverrideForm::Attribute);
}

/// An id rule is a rule that names a labelled element anywhere in its
/// selector, and each selector of a list is listed.
#[test]
fn id_rules_are_listed_per_selector() {
    let sheet = "#{fig:a}, #{fig:b} { space-after: 4pt; }\n#{fig:a} > caption { indent: 0pt; }\nfigure { indent: 1pt; }\n";
    let world = world(
        "#figure[][A] <fig:a>\n#figure[][B] <fig:b>\n",
        &[("styles/overrides.fsty", sheet)],
    );
    let list = folio::overrides(&world, builds()).unwrap();
    let rows: Vec<_> = list
        .iter()
        .filter(|o| o.form == OverrideForm::IdRule)
        .map(|o| (o.subject.to_string(), o.label.as_ref().unwrap().to_string()))
        .collect();
    assert_eq!(
        rows,
        [
            ("#{fig:a}".to_string(), "fig:a".to_string()),
            ("#{fig:b}".to_string(), "fig:b".to_string()),
            ("#{fig:a} > caption".to_string(), "fig:a".to_string()),
        ]
    );
}

/// Every field of `styled` is its own declaration, a hint's included: it
/// wins over the `override` attribute, and none can be scoped.
#[test]
fn styled_hints_are_styled_declarations() {
    let world = world(
        "#styled(keep-with-next: true, override: (keep-with-next: false))[Text]\n",
        &[],
    );
    let exam = styled(&world, "exam");
    assert_eq!(
        get(&exam, all(&exam, "styled")[0], "keep-with-next"),
        Value::Bool(true)
    );
    let list = folio::overrides(&world, builds()).unwrap();
    let styled: Vec<_> = list
        .iter()
        .filter(|o| o.form == OverrideForm::Styled)
        .collect();
    assert_eq!(styled.len(), 1);
    assert_eq!(styled[0].properties.as_slice(), ["keep-with-next"]);
    assert!(list.iter().all(|o| o.form != OverrideForm::Hint));
    for main in [
        "#styled(width@markscheme: 50%)[Text]\n",
        "#styled(override@markscheme: (color: tok.red))[Text]\n",
    ] {
        let found = diagnostics(&self::world(main, &[]));
        assert!(
            found.iter().any(|(s, _, m)| s == "error"
                && m == "a property of `styled` cannot be limited to a variant or target"),
            "{main}: {found:?}"
        );
    }
}

#[test]
fn a_label_in_two_selectors_of_a_list_is_listed_twice() {
    let sheet = "#{fig:a} > caption, #{fig:a} { indent: 0pt; }\n";
    let world = world(
        "#figure[][A] <fig:a>\n",
        &[("styles/overrides.fsty", sheet)],
    );
    let mut subjects: Vec<String> = folio::overrides(&world, builds())
        .unwrap()
        .iter()
        .filter(|o| o.form == OverrideForm::IdRule)
        .map(|o| o.subject.to_string())
        .collect();
    subjects.sort();
    assert_eq!(subjects, ["#{fig:a}", "#{fig:a} > caption"]);
}

/// An id rule in an `@variant` or `@target` block of the overrides sheet
/// is listed with that block's scope.
#[test]
fn id_rules_keep_their_block_scope() {
    let sheet =
        "@variant markscheme {\n  #{fig:a} { indent: 0pt; }\n}\n#{fig:a} { space-after: 2pt; }\n";
    let world = world(
        "#figure[][A] <fig:a>\n",
        &[("styles/overrides.fsty", sheet)],
    );
    let mut rows: Vec<_> = folio::overrides(&world, builds())
        .unwrap()
        .iter()
        .filter(|o| o.form == OverrideForm::IdRule)
        .map(|o| {
            (
                o.properties[0].to_string(),
                o.scope.as_ref().map(ToString::to_string),
            )
        })
        .collect();
    rows.sort();
    assert_eq!(
        rows,
        [
            ("indent".to_string(), Some("variant markscheme".to_string())),
            ("space-after".to_string(), None),
        ]
    );
}

/// A selector with a syntax error is left out of the rule, so it does not
/// shift the text listed for the selectors after it.
#[test]
fn a_broken_selector_does_not_shift_the_text() {
    let sheet = "#{fig:a} >, #{fig:a} > caption { indent: 0pt; }\n";
    let world = world(
        "#figure[][A] <fig:a>\n",
        &[("styles/overrides.fsty", sheet)],
    );
    let subjects: Vec<String> = folio::overrides(&world, builds())
        .unwrap()
        .iter()
        .filter(|o| o.form == OverrideForm::IdRule)
        .map(|o| o.subject.to_string())
        .collect();
    assert_eq!(subjects, ["#{fig:a} > caption"]);
}

/// A universal field of `styled` that is not a property, such as `class`,
/// is refused with the message any element gives.
#[test]
fn scoped_universal_fields_of_styled() {
    let found = diagnostics(&world("#styled(class@markscheme: \"x\")[Text]\n", &[]));
    assert!(
        found.iter().any(|(s, _, m)| s == "error"
            && m == "field `class` of `styled` cannot be limited to a variant or target"),
        "{found:?}"
    );
}

/// Each selector of an id rule is listed with its own text: one with an
/// unknown name (a warning; the rule matches nothing) and the one after it.
#[test]
fn each_selector_has_its_own_text() {
    let sheet = "#{fig:a} > nosuch, #{fig:a} > caption { indent: 0pt; }\n";
    let world = world(
        "#figure[][A] <fig:a>\n",
        &[("styles/overrides.fsty", sheet)],
    );
    let subjects: Vec<String> = folio::overrides(&world, builds())
        .unwrap()
        .iter()
        .filter(|o| o.form == OverrideForm::IdRule)
        .map(|o| o.subject.to_string())
        .collect();
    assert_eq!(subjects, ["#{fig:a} > nosuch", "#{fig:a} > caption"]);
}

/// In a long-lived world, a panic while listing the overrides is
/// `Failed::Internal` with the `internal-error` diagnostic, as for the
/// stage functions (D-492-1); once the bug is gone they are listed.
#[test]
fn a_panic_while_listing_is_an_internal_error() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    let armed = Arc::new(AtomicBool::new(false));
    let hook = armed.clone();
    let mut world = World::builder()
        .long_lived(true)
        .on_event(move |event| {
            if let folio::Event::Execute { query } = event
                && query == "local_overrides"
                && hook.load(Ordering::SeqCst)
            {
                panic!("injected into `local_overrides`");
            }
        })
        .build(MANIFEST, None)
        .unwrap();
    world
        .set_source("main.fol", "#figure(override: (space-before: 2pt))[]\n")
        .unwrap();
    world.set_source("styles/main.fsty", "").unwrap();
    world.set_source("styles/overrides.fsty", "").unwrap();
    armed.store(true, Ordering::SeqCst);
    match folio::overrides(&world, builds()) {
        Err(folio::Failed::Internal(error)) => {
            assert_eq!(error.code.as_deref(), Some("internal-error"));
            assert!(
                error.message.ends_with("injected into `local_overrides`"),
                "{}",
                error.message
            );
        }
        other => panic!("{other:?}"),
    }
    armed.store(false, Ordering::SeqCst);
    assert_eq!(folio::overrides(&world, builds()).unwrap().len(), 1);
}

/// A project whose markscheme variant has an overlay stylesheet.
fn overlay_world(main: &str, sheet: &str, overlay: &str) -> World {
    const MANIFEST: &str = r#"
[project]
entry = "main.fol"
edition = "2027"
compiler = "0.0.0"
styles = ["styles/main.fsty"]

[variants.exam]
targets = ["pdf"]

[variants.markscheme]
targets = ["pdf"]
styles = ["styles/markscheme.fsty"]
"#;
    let mut world = World::builder().build(MANIFEST, None).unwrap();
    world.set_source("main.fol", main).unwrap();
    world.set_source("styles/main.fsty", sheet).unwrap();
    world.set_source("styles/markscheme.fsty", overlay).unwrap();
    world
}

#[test]
fn a_variant_overlay_changes_the_token_a_styled_span_reads() {
    // The §5.4 example: `tok.warn` resolves per build (D-341-2), so a
    // variant overlay that redefines `$warn` recolours the span in that
    // variant only, in both forms of overlay.
    const BLUE: Color = Color::rgb(0x00, 0x00, 0xff);
    let inline = "Please #styled(color: tok.warn, font-weight: 700)[read carefully] now.\n";
    let block = "#styled(color: tok.warn)[First paragraph.\n\nSecond paragraph.]\n";
    for main in [inline, block] {
        let worlds = [
            // An overlay stylesheet named for the variant in `folio.toml`.
            overlay_world(main, "$warn: #d62728;\n", "$warn: #0000ff;\n"),
            // An `@variant` block in the project stylesheet.
            overlay_world(
                main,
                "$warn: #d62728;\n@variant markscheme { $warn: #0000ff; }\n",
                "",
            ),
        ];
        for world in &worlds {
            for (variant, colour) in [("exam", RED), ("markscheme", BLUE)] {
                let tree = styled(world, variant);
                let spans = all(&tree, "styled");
                assert_eq!(spans.len(), 1, "{variant}");
                assert_eq!(
                    get(&tree, spans[0], "color"),
                    Value::Color(colour),
                    "{variant}: {main:?}"
                );
                for paragraph in all(&tree, "paragraph") {
                    let expected = if main == block { colour } else { Color::BLACK };
                    assert_eq!(
                        get(&tree, paragraph, "color"),
                        Value::Color(expected),
                        "{variant}: {main:?}"
                    );
                }
            }
        }
    }
}

/// The source text the first diagnostic of the exam build with
/// `severity` whose message starts with `prefix` points at.
#[track_caller]
fn diagnostic_text(world: &World, main: &str, severity: &str, prefix: &str) -> String {
    let compiled = folio::compile(world, Target::Pdf, Some(&name("exam"))).unwrap();
    let found = compiled
        .diagnostics
        .iter()
        .find(|d| d.severity.name() == severity && d.message.starts_with(prefix))
        .unwrap_or_else(|| panic!("no `{prefix}` {severity}: {:?}", compiled.diagnostics));
    let location = locate(world, found.span).unwrap();
    assert_eq!(location.path, "main.fol");
    main[location.bytes].to_string()
}

#[test]
fn styled_field_errors_point_at_the_field() {
    // An unknown property and a wrong value are errors at the field of
    // `styled` or the entry of `override` (#372), not at the element.
    for (main, prefix, at) in [
        (
            "Read #styled(font-weight: 700, colr: \"red\")[this].\n",
            "unknown property `colr`",
            "colr",
        ),
        (
            "Read #styled(font-weight: 700, font-size: \"big\")[this].\n",
            "wrong value for `font-size`",
            "\"big\"",
        ),
        (
            "Read #styled(font-weight: 700, color: tok.nope)[this].\n",
            "unknown token `tok.nope`",
            "tok.nope",
        ),
        (
            "Read #figure(width: 50%, override: (space-after: 1pt, colr: \"red\"))[].\n",
            "unknown property `colr`",
            "colr",
        ),
        (
            "Read #figure(width: 50%, override: (space-after: 1pt, font-size: \"big\"))[].\n",
            "wrong value for `font-size`",
            "\"big\"",
        ),
    ] {
        let text = diagnostic_text(&world(main, &[]), main, "error", prefix);
        assert!(text.contains(at), "{main:?}: {text:?}");
        for other in ["font-weight", "space-after", "width", "[this]", "[]"] {
            assert!(!text.contains(other), "{main:?}: {text:?}");
        }
    }
    // An entry a spread after it may replace is reported at the field.
    let main = "#let base = (space-after: 1pt)\n\
                Read #figure(width: 50%, override: (font-size: \"big\", ..base))[].\n";
    let text = diagnostic_text(
        &world(main, &[]),
        main,
        "error",
        "wrong value for `font-size`",
    );
    assert!(text.starts_with("override: ("), "{text:?}");
    // So is one a computed key after it may replace.
    let main = "#let k = \"space-after\"\n\
                Read #figure(width: 50%, override: (font-size: \"big\", (k): 1pt))[].\n";
    let text = diagnostic_text(
        &world(main, &[]),
        main,
        "error",
        "wrong value for `font-size`",
    );
    assert!(text.starts_with("override: ("), "{text:?}");
    // So are the warnings for a property that cannot apply to the
    // instance, and for a raw colour.
    for (main, prefix, at) in [
        (
            "Read #styled(font-weight: 700, space-before: 1em)[this].\n",
            "`space-before` does not apply",
            "space-before: 1em",
        ),
        (
            "Read #figure(width: 50%, override: (space-after: 1pt, page-size: \"A5\"))[].\n",
            "`page-size` applies to pages only",
            "page-size: \"A5\"",
        ),
        (
            "Read #figure(width: 50%, override: (space-after: 1pt, fill: rgb(\"ffff00\")))[].\n",
            "a raw colour for `fill`",
            "fill: rgb(\"ffff00\")",
        ),
    ] {
        let text = diagnostic_text(&world(main, &[]), main, "warning", prefix);
        assert_eq!(text, at, "{main:?}");
    }
}

/// A diagnostic of an override names the property and where it was
/// written once each: an entry of `override`, a field of `styled`, or a
/// hint, whose field is the property (#550).
#[test]
fn override_diagnostics_name_the_property_once() {
    for (main, expected) in [
        (
            "Read #styled(color: rgb(\"d62728\"))[this].\n",
            "a raw colour for `color` in `styled`",
        ),
        (
            "Read #figure(override: (fill: rgb(\"d62728\")))[].\n",
            "a raw colour for `fill` in `override`",
        ),
        (
            "Read #styled(font-size: \"big\")[this].\n",
            "wrong value for `font-size` in `styled`: expected length, found string",
        ),
        (
            "Read #figure(override: (font-size: \"big\"))[].\n",
            "wrong value for `font-size` in `override`: expected length, found string",
        ),
        // A scoped key keeps its scope.
        (
            "#figure(override@exam: (font-size: \"big\"))[]\n",
            "wrong value for `font-size` in `override@exam`: expected length, found string",
        ),
        (
            "#figure(placement@exam: \"nowhere\")[]\n",
            "wrong value for `placement` for `@exam`: expected auto | here | float | top | \
             bottom | page | wrap | margin, found \"nowhere\", which is not one of its keywords",
        ),
        (
            "#figure(override: (show-only: \"nosuch\"))[]\n",
            "wrong value for `show-only` in `override`: `nosuch` is neither an element nor a part \
             of one, so the element would show nothing",
        ),
        // A string that could not be a keyword is described as a string.
        (
            "#figure(override: (space-before: \"12 pt\"))[]\n",
            "wrong value for `space-before` in `override`: expected auto | length, found string",
        ),
        // Content writes a keyword as a string: the message says which.
        (
            "#figure(placement: \"nowhere\")[]\n",
            "wrong value for `placement`: expected auto | here | float | top | bottom | page | \
             wrap | margin, found \"nowhere\", which is not one of its keywords",
        ),
    ] {
        let found = diagnostics(&world(main, &[]));
        assert!(
            found.iter().any(|(_, _, message)| message == expected),
            "{main:?}: {found:?}"
        );
    }
}

/// Of two scopes of one form on an element, the target's wins over the
/// variant's, in either written order, as the target overlay ranks above
/// the variant overlay (SPEC §5.1, §5.4, D-592-1). The variant is named
/// after the target, so that the order of the field names does not decide.
#[test]
fn a_target_scope_wins_over_a_variant_scope() {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\n\
                    [variants.teacher]\ntargets = [\"pdf\"]\n";
    let fields = [
        (
            "override@pdf: (space-after: 3pt)",
            "override@teacher: (space-after: 1pt)",
        ),
        ("width@pdf: 30pt", "width@teacher: 20pt"),
    ];
    for (target, variant) in fields {
        for order in [[target, variant], [variant, target]] {
            let mut world = World::builder().build(manifest, None).unwrap();
            let main = format!("#figure({}, {})[A ball.]\n", order[0], order[1]);
            world.set_source("main.fol", &main).unwrap();
            let styled = styled(&world, "teacher");
            let figure = all(&styled, "figure")[0];
            let (property, wins) = if target.starts_with("width") {
                ("width", Abs::pt(30.0))
            } else {
                ("space-after", Abs::pt(3.0))
            };
            assert_eq!(
                get(&styled, figure, property),
                Value::Length(wins),
                "{main}"
            );
        }
    }
}
