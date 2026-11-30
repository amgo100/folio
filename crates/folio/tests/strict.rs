//! Strict mode (SPEC §5.5): the behaviour table for `local`, `strict`, and
//! `strict` without an overrides sheet; `strict-paths`; the report mode of
//! `folio build --strict=report`; and the lint `presentational-class`.

use folio::{FormattingMode, Severity, Target, World};

/// A project in a formatting mode (`None`: not given), with an overrides
/// sheet whose id rules are allowed or not, and more `[formatting]` keys.
fn world(mode: Option<&str>, allow_sheet: bool, extra: &str, files: &[(&str, &str)]) -> World {
    let mut manifest = String::from(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
         styles = [\"styles/main.fsty\"]\n\n[formatting]\noverrides-sheet = \"styles/overrides.fsty\"\n",
    );
    if let Some(mode) = mode {
        manifest.push_str(&format!("mode = \"{mode}\"\n"));
    }
    if !allow_sheet {
        manifest.push_str("allow-overrides-sheet = false\n");
    }
    manifest.push_str(extra);
    let mut world = World::builder().build(&manifest, None).unwrap();
    world.set_source("styles/main.fsty", "").unwrap();
    world.set_source("styles/overrides.fsty", "").unwrap();
    for (path, text) in files {
        world.set_source(path, text).unwrap();
    }
    world
}

/// The diagnostics with a code: severity, code and message.
fn coded(world: &World) -> Vec<(Severity, String, String)> {
    folio::check(world, Target::Pdf, None)
        .unwrap()
        .diagnostics
        .iter()
        .filter_map(|d| {
            let code = d.code.as_ref()?.to_string();
            (code == "strict-mode" || code == "presentational-class")
                .then(|| (d.severity, code, d.message.to_string()))
        })
        .collect()
}

/// The three columns of the table: local, strict, strict without the
/// overrides sheet's id rules.
const COLUMNS: [(Option<&str>, bool); 3] = [
    (None, true),
    (Some("strict"), true),
    (Some("strict"), false),
];

const CONTENT_OVERRIDES: &str = "#rule paragraph { indent: 0pt; }\n\
     #figure(placement: wrap, override: (space-before: 2pt))[] <fig:ball>\n\n\
     Read #styled(font-weight: 700)[carefully].\n";

/// Row 1: overrides in content are allowed and tracked in local mode, and
/// errors in strict mode, with a hint that names the overrides sheet only
/// where its id rules are allowed.
#[test]
fn overrides_in_content() {
    for (mode, allow) in COLUMNS {
        let world = world(mode, allow, "", &[("main.fol", CONTENT_OVERRIDES)]);
        let found = coded(&world);
        if mode.is_none() {
            assert!(found.is_empty(), "{found:?}");
            // Tracked: listed by the overrides report.
            let builds = world.versioned_builds();
            assert_eq!(folio::overrides(&world, builds).unwrap().len(), 4);
            continue;
        }
        let mut messages: Vec<&str> = found.iter().map(|(_, _, m)| m.as_str()).collect();
        messages.sort_unstable();
        assert_eq!(
            messages,
            [
                "`override` of `figure` is a local override, which strict mode does not allow",
                "`styled` is a local override, which strict mode does not allow",
                "a scoped rule is a local override, which strict mode does not allow",
                "the layout hint `placement` of `figure` is a local override, which strict mode does not allow",
            ]
        );
        assert_eq!(found.len(), 4, "{found:?}");
        assert!(
            found
                .iter()
                .all(|(s, c, _)| *s == Severity::Error && c == "strict-mode")
        );
        let compiled = folio::check(&world, Target::Pdf, None).unwrap();
        let hint = compiled
            .diagnostics
            .iter()
            .find(|d| d.message.starts_with("`override` of"))
            .unwrap()
            .hints[0]
            .to_string();
        assert_eq!(hint.contains("overrides sheet"), allow, "{hint}");
    }
}

/// Row 2: id rules in the overrides sheet are allowed unless strict mode
/// does not allow the sheet's id rules.
#[test]
fn id_rules_in_the_overrides_sheet() {
    for (mode, allow) in COLUMNS {
        let world = world(
            mode,
            allow,
            "",
            &[
                ("main.fol", "#figure[][A] <fig:ball>\n"),
                (
                    "styles/overrides.fsty",
                    "#{fig:ball} { space-after: 4pt; }\n",
                ),
            ],
        );
        let found = coded(&world);
        if mode.is_some() && !allow {
            assert_eq!(found.len(), 1, "{found:?}");
            assert_eq!(found[0].0, Severity::Error);
            assert!(
                found[0]
                    .2
                    .starts_with("the id rule `#{fig:ball}` in the overrides sheet")
            );
        } else {
            assert!(found.is_empty(), "{mode:?} {allow}: {found:?}");
        }
    }
}

/// Row 3: element and class rules are allowed in every mode, in the
/// project's stylesheets and in the overrides sheet.
#[test]
fn element_and_class_rules() {
    for (mode, allow) in COLUMNS {
        let world = world(
            mode,
            allow,
            "",
            &[
                ("main.fol", "#figure(class: \"wide\")[][A]\n\nText.\n"),
                (
                    "styles/main.fsty",
                    "figure { space-after: 4pt; }\n.wide { space-before: 2pt; }\n",
                ),
                ("styles/overrides.fsty", "paragraph { indent: 0pt; }\n"),
            ],
        );
        let compiled = folio::check(&world, Target::Pdf, None).unwrap();
        assert!(!compiled.has_errors(), "{:?}", compiled.diagnostics);
        assert!(coded(&world).is_empty());
    }
}

/// `strict-paths` makes only the files it matches strict.
#[test]
fn strict_paths_limit_the_check() {
    let world = world(
        Some("strict"),
        true,
        "strict-paths = [\"questions/**\"]\n",
        &[
            (
                "main.fol",
                "#figure(placement: wrap)[]\n#include \"questions/q1.fol\"\n",
            ),
            ("questions/q1.fol", "#figure(placement: top)[]\n"),
        ],
    );
    let compiled = folio::check(&world, Target::Pdf, None).unwrap();
    let violations: Vec<_> = compiled
        .diagnostics
        .iter()
        .filter(|d| d.code.as_deref() == Some("strict-mode"))
        .collect();
    assert_eq!(violations.len(), 1, "{violations:?}");
    let location = folio::diag::locate(&world, violations[0].span).unwrap();
    assert_eq!(location.path, "questions/q1.fol");
}

/// `folio build --strict` forces strict mode; `--strict=report` lists the
/// violations as warnings, so the build does not fail.
#[test]
fn a_forced_mode_and_the_report_mode() {
    let mut world = world(None, true, "", &[("main.fol", CONTENT_OVERRIDES)]);
    assert_eq!(folio::strict_mode(&world), FormattingMode::Local);
    assert!(coded(&world).is_empty());

    world.set_formatting_mode(FormattingMode::Strict, false);
    assert_eq!(folio::strict_mode(&world), FormattingMode::Strict);
    let found = coded(&world);
    assert_eq!(found.len(), 4);
    assert!(found.iter().all(|(s, ..)| *s == Severity::Error));
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    assert!(compiled.has_errors());

    // `--strict=report` on a local project: the project's own mode, with
    // the violations listed.
    world.set_formatting_mode(FormattingMode::Local, true);
    assert_eq!(folio::strict_mode(&world), FormattingMode::Local);
    assert!(folio::strict_report(&world));
    let found = coded(&world);
    assert_eq!(found.len(), 4);
    assert!(found.iter().all(|(s, ..)| *s == Severity::Warning));
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    assert!(!compiled.has_errors(), "{:?}", compiled.diagnostics);
}

/// `--strict=report` on a strict project keeps it strict: only the
/// violations of formatting become warnings, and what strict mode makes an
/// error elsewhere stays one.
#[test]
fn report_mode_keeps_a_strict_project_strict() {
    let mut world = world(Some("strict"), true, "", &[("main.fol", CONTENT_OVERRIDES)]);
    world.set_formatting_mode(FormattingMode::Strict, true);
    assert_eq!(folio::strict_mode(&world), FormattingMode::Strict);
    let found = coded(&world);
    assert_eq!(found.len(), 4);
    assert!(found.iter().all(|(s, ..)| *s == Severity::Warning));
}

/// Only calls of elements are checked: a function's named arguments are
/// not formatting, and markup is never formatting.
#[test]
fn only_element_calls_are_checked() {
    let world = world(
        Some("strict"),
        true,
        "",
        &[(
            "main.fol",
            "#let box(width: 1) = [#width]\n#box(width: 3)\n\n= A heading\n\n*Strong* text.\n",
        )],
    );
    assert!(coded(&world).is_empty(), "{:?}", coded(&world));
}

/// The lint `presentational-class` warns, in strict mode, about class
/// names that say how something looks.
#[test]
fn presentational_classes() {
    let files: &[(&str, &str)] = &[
        ("main.fol", "#figure(class: \"red wide\")[][A]\n"),
        (
            "styles/main.fsty",
            ".big-text { font-size: 14pt; }\n.key-term { font-weight: 700; }\n",
        ),
    ];
    let strict = world(Some("strict"), true, "", files);
    let found = coded(&strict);
    assert_eq!(
        found,
        [
            (
                Severity::Warning,
                "presentational-class".to_string(),
                "the class name `red` says how something looks, not what it is".to_string()
            ),
            (
                Severity::Warning,
                "presentational-class".to_string(),
                "the class name `big-text` says how something looks, not what it is".to_string()
            ),
        ]
    );
    let local = world(None, true, "", files);
    assert!(coded(&local).is_empty());
}

/// Strict mode no longer warns that it is not implemented; only
/// `allow-local-packages` still does.
#[test]
fn strict_keys_are_implemented() {
    let world = world(
        Some("strict"),
        false,
        "strict-paths = [\"main.fol\"]\nallow-local-packages = true\n",
        &[("main.fol", "Text.\n")],
    );
    let compiled = folio::check(&world, Target::Pdf, None).unwrap();
    let not_implemented: Vec<String> = compiled
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        .filter(|m| m.contains("not implemented"))
        .collect();
    assert_eq!(
        not_implemented,
        ["`allow-local-packages` is not implemented yet, so it has no effect"]
    );
}

/// The hints that size an instance, `width` and `column-tracks`, are
/// allowed in every mode (D-70-2 = B); limited to a variant or target they
/// are not. The overrides report lists them all.
#[test]
fn sizing_hints_are_allowed() {
    let main = "#figure(width: 60%)[][A]\n\
                #grid(column-tracks: (1fr, 2fr), width@pdf: 50%)[#cell[a] #cell[b]]\n";
    for (mode, allow) in COLUMNS {
        let world = world(mode, allow, "", &[("main.fol", main)]);
        let found = coded(&world);
        let expected: Vec<_> = match mode {
            None => vec![],
            Some(_) => vec![(
                Severity::Error,
                "strict-mode".to_string(),
                "`width` of `grid`, limited to a variant or target, is a local override, which strict mode does not allow".to_string(),
            )],
        };
        assert_eq!(found, expected, "{mode:?} {allow}");
        let builds = world.versioned_builds();
        let hints = folio::overrides(&world, builds)
            .unwrap()
            .into_iter()
            .filter(|o| o.form == folio::OverrideForm::Hint)
            .count();
        assert_eq!(hints, 3);
    }
}

/// A pattern that names a directory makes what is in it strict.
#[test]
fn a_directory_pattern() {
    let world = world(
        Some("strict"),
        true,
        "strict-paths = [\"questions\"]\n",
        &[
            ("main.fol", "#include \"questions/q1.fol\"\n"),
            ("questions/q1.fol", "#figure(placement: top)[]\n"),
        ],
    );
    assert_eq!(coded(&world).len(), 1, "{:?}", coded(&world));
}

/// The overrides sheet's class selectors, arrays of classes in content,
/// and step id rules in the overrides sheet are checked too.
#[test]
fn the_overrides_sheet_and_class_arrays() {
    let world = world(
        Some("strict"),
        false,
        "",
        &[
            (
                "main.fol",
                "#figure(class: (\"blue\", \"wide\"))[][A] <fig:a>\n",
            ),
            (
                "styles/overrides.fsty",
                ".red { space-after: 1pt; }\n#{fig:a}:step(2) { space-after: 2pt; }\n",
            ),
        ],
    );
    let mut found: Vec<String> = coded(&world)
        .into_iter()
        .map(|(_, c, m)| format!("{c}: {m}"))
        .collect();
    found.sort();
    assert_eq!(
        found,
        [
            "presentational-class: the class name `blue` says how something looks, not what it is",
            "presentational-class: the class name `red` says how something looks, not what it is",
            "strict-mode: the id rule `#{fig:a}:step(2)` in the overrides sheet is a local override, which strict mode does not allow here (`allow-overrides-sheet = false`)",
        ]
    );
}

/// A component's element, called by its plain name as content usually
/// calls it, is checked like a built-in one; a dictionary's `class` key is
/// not a class.
#[test]
fn component_elements_by_their_plain_names() {
    use folio::Registry;
    use folio_component::{
        Body, Component, ComponentManifest, ComponentName, ContentKind, Declarations, ElementKind,
        ElementSchema,
    };

    struct Exam;
    impl Component for Exam {
        fn manifest(&self) -> ComponentManifest {
            ComponentManifest::new(
                ComponentName::new("exam").unwrap(),
                semver::Version::new(0, 0, 0),
                [Target::Pdf],
            )
        }
        fn declarations(&self) -> Declarations {
            let mut question =
                ElementSchema::new(folio::Name::new("question").unwrap(), ElementKind::Block);
            question.body = Body::Content(ContentKind::Blocks);
            let mut declarations = Declarations::new();
            declarations.elements = ecow::EcoVec::from([question]);
            declarations
        }
    }

    let mut registry = Registry::new();
    registry.register(Exam).unwrap();
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\n\
                    [formatting]\nmode = \"strict\"\n";
    let mut world = World::builder()
        .components(registry)
        .build(manifest, None)
        .unwrap();
    world
        .set_source(
            "main.fol",
            "#let opts = (class: \"red\")\n#question(override: (space-before: 2pt))[Text]\n",
        )
        .unwrap();
    let found = coded(&world);
    assert_eq!(
        found,
        [(
            Severity::Error,
            "strict-mode".to_string(),
            "`override` of `exam.question` is a local override, which strict mode does not allow"
                .to_string(),
        )]
    );
}

/// A strict mode forced for a build is the one the leak check reads, so
/// `folio build --strict` checks for leaks by default (SPEC §6.4); the
/// report mode leaves the project's mode, and so the default, as it is.
#[test]
fn a_forced_strict_mode_checks_for_leaks() {
    let mut world = world(None, true, "", &[("main.fol", "Text.\n")]);
    assert!(!folio::checks_leaks_by_default(&world));
    world.set_formatting_mode(FormattingMode::Local, true);
    assert!(!folio::checks_leaks_by_default(&world));
    world.set_formatting_mode(FormattingMode::Strict, false);
    assert!(folio::checks_leaks_by_default(&world));
}

/// Strict mode's error at an override in content comes with the quick fix
/// that moves it into the overrides sheet; making its edits leaves the
/// file strict-clean.
#[test]
fn strict_errors_have_a_quick_fix() {
    let mut world = world(
        Some("strict"),
        true,
        "",
        &[("main.fol", "#figure(placement: top)[A] <fig:a>\n")],
    );
    let mut diagnostics: Vec<folio::Diagnostic> = folio::check(&world, Target::Pdf, None)
        .unwrap()
        .diagnostics
        .into_iter()
        .filter(|d| d.code.as_deref() == Some("strict-mode"))
        .collect();
    assert_eq!(diagnostics.len(), 1);
    folio::promote::add_fixes(&mut world, &mut diagnostics);
    let fix = &diagnostics[0].fixes[0];
    assert_eq!(fix.title, "Move to an id rule in the overrides sheet");
    // Make the edits, by file.
    for path in ["main.fol", "styles/overrides.fsty"] {
        let id = world.id(path).unwrap();
        let text = world.source(path).unwrap().text().to_owned();
        let mut edits = folio_syntax::fmt::Edits::new();
        for edit in &fix.edits {
            if let folio_syntax::DiagSpanKind::Range { id: file, range } = edit.span.get()
                && file == id
            {
                edits.replace(range, edit.replacement.clone());
            }
        }
        world.set_source(path, &edits.apply(&text)).unwrap();
    }
    assert!(coded(&world).is_empty(), "{:?}", coded(&world));
    assert_eq!(
        world.source("styles/overrides.fsty").unwrap().text(),
        "#{fig:a} {\n  placement: top;\n}\n"
    );
}

/// When the element has a class, strict mode's error also offers to move
/// the override into a rule for that class.
#[test]
fn a_class_quick_fix_when_the_element_has_a_class() {
    let mut world = world(
        Some("strict"),
        true,
        "",
        &[(
            "main.fol",
            "#figure(class: \"wide\", placement: top)[A] <fig:a>\n",
        )],
    );
    let mut diagnostics: Vec<folio::Diagnostic> = folio::check(&world, Target::Pdf, None)
        .unwrap()
        .diagnostics
        .into_iter()
        .filter(|d| d.code.as_deref() == Some("strict-mode"))
        .collect();
    folio::promote::add_fixes(&mut world, &mut diagnostics);
    let titles: Vec<&str> = diagnostics[0]
        .fixes
        .iter()
        .map(|f| f.title.as_str())
        .collect();
    assert_eq!(
        titles,
        [
            "Move to an id rule in the overrides sheet",
            "Move to a rule for class `wide`"
        ]
    );
}

/// Strict mode's errors in a world, with their quick fixes.
fn fixed(world: &mut World) -> Vec<folio::Diagnostic> {
    let mut diagnostics: Vec<folio::Diagnostic> = folio::check(world, Target::Pdf, None)
        .unwrap()
        .diagnostics
        .into_iter()
        .filter(|d| d.code.as_deref() == Some("strict-mode"))
        .collect();
    let texts = |world: &World| {
        ["main.fol", "styles/main.fsty", "styles/overrides.fsty"]
            .map(|p| world.source(p).unwrap().text().to_owned())
    };
    let before = texts(world);
    folio::promote::add_fixes(world, &mut diagnostics);
    // Checking the fixes leaves the world as it was, and the diagnostics
    // pointing where they did.
    assert_eq!(texts(world), before);
    for diagnostic in &diagnostics {
        let at = folio::diag::locate(world, diagnostic.span).expect("a place");
        assert_eq!(at.path, "main.fol");
    }
    diagnostics
}

/// Makes a quick fix's edits in the world.
fn make(world: &mut World, fix: &folio::Fix) {
    for path in ["main.fol", "styles/main.fsty", "styles/overrides.fsty"] {
        let id = world.id(path).unwrap();
        let text = world.source(path).unwrap().text().to_owned();
        let mut edits = folio_syntax::fmt::Edits::new();
        for edit in &fix.edits {
            if let folio_syntax::DiagSpanKind::Range { id: file, range } = edit.span.get()
                && file == id
            {
                edits.replace(range, edit.replacement.clone());
            }
        }
        world.set_source(path, &edits.apply(&text)).unwrap();
    }
}

/// The pages of the world's PDF build.
fn hashes(world: &World) -> Vec<u64> {
    folio::pages(world, Target::Pdf, None)
        .unwrap()
        .unwrap()
        .hashes
        .iter()
        .copied()
        .collect()
}

/// In a list item's or a heading's first line, where a label at its end
/// labels the item or the heading (D-348-1, D-348-2), the quick fix gives
/// the element its label as its `id`, and the output stays the same.
#[test]
fn the_quick_fix_labels_the_element_in_an_item_or_heading() {
    for (main, call) in [
        (
            "- Item with #strong(override: (font-size: 20pt))[big]\n",
            "#strong(id: <strong:1>)[big]",
        ),
        (
            "= Heading #emph(override: (font-size: 14pt))[e]\n\nText.\n",
            "#emph(id: <emph:1>)[e]",
        ),
        (
            "+ An item #strong(override: (font-size: 20pt))[big] <item>\n",
            "#strong(id: <strong:1>)[big] <item>",
        ),
    ] {
        let mut world = world(Some("strict"), true, "", &[("main.fol", main)]);
        let pages = hashes(&world);
        let diagnostics = fixed(&mut world);
        assert_eq!(diagnostics.len(), 1, "{main}");
        let fix = diagnostics[0].fixes.first().expect("a quick fix");
        make(&mut world, fix);
        let text = world.source("main.fol").unwrap().text().to_owned();
        assert!(text.contains(call), "{text}");
        assert!(coded(&world).is_empty(), "{:?}", coded(&world));
        assert_eq!(hashes(&world), pages, "{main}");
    }
}

/// Keywords content gives as strings, alone or in a border, are written
/// bare in the rule, which compiles and keeps the output.
#[test]
fn the_quick_fix_writes_keywords_bare() {
    let mut world = world(
        Some("strict"),
        true,
        "",
        &[
            ("styles/main.fsty", "$warn: #c00000;\n"),
            (
                "main.fol",
                "#figure(override: (font-weight: \"bold\", font-style: \"italic\", \
                 border: (1pt, \"solid\", tok.warn)))[A ball.] <fig:a>\n",
            ),
        ],
    );
    let pages = hashes(&world);
    let diagnostics = fixed(&mut world);
    let fix = diagnostics[0].fixes.first().expect("a quick fix");
    make(&mut world, fix);
    assert_eq!(
        world.source("styles/overrides.fsty").unwrap().text(),
        "#{fig:a} {\n  font-weight: bold;\n  font-style: italic;\n  border: 1pt, solid, $warn;\n}\n"
    );
    let checked = folio::check(&world, Target::Pdf, None).unwrap();
    assert!(!checked.has_errors(), "{:?}", checked.diagnostics);
    assert_eq!(hashes(&world), pages);
}

/// A quick fix that `folio promote` would refuse, as another rule would
/// win over the moved declaration, is not offered.
#[test]
fn a_quick_fix_that_changes_the_output_is_not_offered() {
    let mut world = world(
        Some("strict"),
        true,
        "",
        &[
            ("styles/main.fsty", "#{fig:a} {\n  space-before: 1pt;\n}\n"),
            (
                "main.fol",
                "#figure(class: \"wide\", override: (space-before: 40pt))[A] <fig:a>\n",
            ),
        ],
    );
    let diagnostics = fixed(&mut world);
    let titles: Vec<&str> = diagnostics[0]
        .fixes
        .iter()
        .map(|f| f.title.as_str())
        .collect();
    assert_eq!(titles, ["Move to an id rule in the overrides sheet"]);
}

/// A block in an item keeps the label after it (D-348-1): the rule is for
/// that label, and the call gets no `id`.
#[test]
fn a_block_in_an_item_keeps_its_label() {
    let mut world = world(
        Some("strict"),
        true,
        "",
        &[(
            "main.fol",
            "- #figure(override: (space-before: 4pt))[A] <fig:a>\n",
        )],
    );
    let diagnostics = fixed(&mut world);
    make(&mut world, &diagnostics[0].fixes[0]);
    assert_eq!(
        world.source("main.fol").unwrap().text(),
        "- #figure[A] <fig:a>\n"
    );
    assert_eq!(
        world.source("styles/overrides.fsty").unwrap().text(),
        "#{fig:a} {\n  space-before: 4pt;\n}\n"
    );
}

/// The fixes of one check generate different labels, so that making them
/// all labels each element once.
#[test]
fn the_fixes_of_a_check_generate_different_labels() {
    let mut world = world(
        Some("strict"),
        true,
        "",
        &[(
            "main.fol",
            "- #strong(override: (font-size: 20pt))[a]\n- #strong(override: (font-size: 9pt))[b]\n",
        )],
    );
    let diagnostics = fixed(&mut world);
    assert_eq!(diagnostics.len(), 2);
    let added: Vec<String> = diagnostics
        .iter()
        .map(|d| {
            d.fixes[0]
                .edits
                .iter()
                .map(|e| e.replacement.to_string())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();
    assert!(added[0].contains("<strong:1>"), "{added:?}");
    assert!(added[1].contains("<strong:2>"), "{added:?}");
}

/// A label on a later line of an item, or in a term, labels the call
/// before it (D-348-1 gives the item only its first line's): the rule is
/// for it, and the call gets no `id`.
#[test]
fn a_label_on_a_later_line_or_in_a_term_is_the_calls() {
    for (main, after) in [
        (
            "- First line\n  #strong(override: (font-size: 20pt))[x] <b>\n",
            "- First line\n  #strong[x] <b>\n",
        ),
        (
            "/ #strong(override: (font-size: 20pt))[t] <b>: description\n",
            "/ #strong[t] <b>: description\n",
        ),
    ] {
        let mut world = world(Some("strict"), true, "", &[("main.fol", main)]);
        let diagnostics = fixed(&mut world);
        make(&mut world, &diagnostics[0].fixes[0]);
        assert_eq!(world.source("main.fol").unwrap().text(), after);
        assert_eq!(
            world.source("styles/overrides.fsty").unwrap().text(),
            "#{b} {\n  font-size: 20pt;\n}\n"
        );
    }
}

/// Two diagnostics at one override share its fixes, with one label.
#[test]
fn diagnostics_at_one_override_share_its_fix() {
    let mut world = world(
        Some("strict"),
        true,
        "",
        &[(
            "main.fol",
            "#figure(placement: top, override: (space-before: 4pt))[A]\n",
        )],
    );
    let diagnostics = fixed(&mut world);
    assert_eq!(diagnostics.len(), 2);
    assert_eq!(diagnostics[0].fixes, diagnostics[1].fixes);
    assert!(!diagnostics[0].fixes.is_empty());
}

/// A dictionary literal spread into a call gives its pairs as the call
/// writes named arguments, so strict mode sees an override in it (#591).
/// A spread of a variable is not seen, as a variable holding an element is
/// not.
#[test]
fn overrides_passed_by_spreading() {
    let main = "#let ov = (space-before: 1pt)\n\
                #figure(..(override: ov))[x][A]\n\
                #figure(..(alt: \"a\", ..(placement: \"top\")))[y][B]\n\
                #let args = (override: ov)\n\
                #figure(..args)[z][C]\n";
    let world = world(Some("strict"), true, "", &[("main.fol", main)]);
    let found: Vec<String> = coded(&world).into_iter().map(|(_, _, m)| m).collect();
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(found[0].starts_with("`override` of `figure`"), "{found:?}");
    assert!(
        found[1].starts_with("the layout hint `placement` of `figure`"),
        "{found:?}"
    );
    let world = self::world(None, true, "", &[("main.fol", main)]);
    assert_eq!(coded(&world), []);
}

/// The quick fixes of many overrides are checked together: 50 that leave
/// the output as it was take one build pass, and one among them that does
/// not costs a few more, found by halving, not one each (D-639-1).
#[test]
fn many_quick_fixes_are_checked_together() {
    let mut main = String::new();
    for n in 0..50 {
        main.push_str(&format!(
            "#figure(override: (space-before: {}pt))[Ball {n}.] <fig:{n}>\n\n",
            n % 7 + 1
        ));
    }
    let promotions = |world: &World| -> Vec<folio::promote::Promotion> {
        let text = world.source("main.fol").unwrap().text().to_owned();
        let mut reserved = Vec::new();
        text.lines()
            .enumerate()
            .filter(|(_, line)| line.starts_with("#figure"))
            .map(|(i, _)| {
                let promotion = folio::promote::promote(
                    world,
                    "main.fol",
                    i + 1,
                    None,
                    &folio::promote::PromoteTo::Id,
                )
                .unwrap();
                reserved.extend(promotion.label.clone());
                promotion
            })
            .collect()
    };

    let mut world = self::world(Some("strict"), true, "", &[("main.fol", main.as_str())]);
    let all = promotions(&world);
    let checked = folio::promote::check_together(&mut world, &all.iter().collect::<Vec<_>>());
    assert!(checked.passed.iter().all(|p| *p));
    assert_eq!(checked.passes, 1);

    // The 20th holds a value that a stylesheet reports differently, which
    // counts as a new error.
    let bad = main.replace(
        "override: (space-before: 6pt))[Ball 19.]",
        "override: (font-size: 120%))[Ball 19.]",
    );
    assert_ne!(bad, main);
    let mut world = self::world(Some("strict"), true, "", &[("main.fol", bad.as_str())]);
    let all = promotions(&world);
    let checked = folio::promote::check_together(&mut world, &all.iter().collect::<Vec<_>>());
    let failed: Vec<usize> = (0..50).filter(|&i| !checked.passed[i]).collect();
    assert_eq!(failed, [19]);
    // Halving 50 down to one: about two passes a level.
    assert!(checked.passes <= 13, "{}", checked.passes);
    // Each fix, as `check` sees it alone.
    for (i, promotion) in all.iter().enumerate() {
        assert_eq!(
            folio::promote::check(&mut world, promotion).is_ok(),
            checked.passed[i],
            "{i}"
        );
    }
}
