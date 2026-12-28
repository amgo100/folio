//! Package components (SPEC §3.4, §3.6, decision D-1148-1): a directory
//! with `folio-package.toml`, declared in `[components]` by its path, whose
//! elements, properties, default stylesheet, words, lints and aggregates a
//! project uses by unqualified and qualified names.

use std::fs;

use folio::style::{NodeName, Styled, StyledNode};
use folio::{Diagnostic, Severity, Target, World};
use folio_component::Value;

use super::support::{self, manifest, styled, write};

fn manifest(extra: &str) -> String {
    format!(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
         lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n\n\
         [components]\n\"@school/house\" = {{ path = \"house\" }}\n{extra}"
    )
}

const PACKAGE: &str = "\
[package]
name = \"@school/house\"
version = \"1.2.0\"
folio-component = \"1\"
edition = \"2027\"
style = \"house.fsty\"

[properties.accent-bar]
type = \"color\"
initial = \"#1f5fa8\"
affects = \"paint\"

[words.callout-note]
en = \"Note\"
pl = \"Uwaga\"

[lints.callout-title]
element = \"callout\"
reads = [\"title\"]
function = \"check-callout\"
";

const LIB: &str = "\
#import \"blocks/inline.fol\": keyword

#element callout(
  title: content = none,
  tone: choice(\"info\", \"warning\") = \"info\",
) {
  kind: block
  counter: auto
  ref-key: \"callout\"
  words: (en: \"Callout\", pl: \"Ramka\")
}

#let check-callout(it) = if it.title == none {
  (message: \"a callout has no title\", field: \"title\")
}
";

const INLINE: &str = "\
#element keyword() {
  kind: inline
  body: inline
}
";

const SHEET: &str = "\
callout { space-before: 6pt; }
render keyword { body: strong(slot()); }
";

const MAIN: &str = "\
#callout(title: [Units])[Force is measured in #keyword[newtons].] <c:units>

#house.callout(tone: \"warning\", title: [Signs])[Take upwards as positive.]

See @c:units.
";

const STYLE: &str = "\
callout { numbering: \"1\"; }
house.callout[tone=warning] { space-before: 9pt; house.accent-bar: #b03a2e; }
";

/// A world with the package `@school/house` in the directory `house` of
/// the project, with `files` replacing or adding to its files and the
/// project's.
fn world_with(extra: &str, files: &[(&str, &str)]) -> World {
    world_in("en", extra, files)
}

/// [`world_with`] in a language.
fn world_in(lang: &str, extra: &str, files: &[(&str, &str)]) -> World {
    let mut all: Vec<(&str, &str)> = vec![
        ("house/folio-package.toml", PACKAGE),
        ("house/lib.fol", LIB),
        ("house/blocks/inline.fol", INLINE),
        ("house/house.fsty", SHEET),
        ("main.fol", MAIN),
        ("styles/main.fsty", STYLE),
    ];
    for (path, text) in files {
        all.retain(|(p, _)| p != path);
        all.push((path, text));
    }
    let manifest = manifest(extra).replace("lang = \"en\"", &format!("lang = \"{lang}\""));
    let mut world = World::builder().build(&manifest, None).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    for (path, text) in all {
        if path.ends_with(".toml") {
            world.set_file(path, text.as_bytes().to_vec()).unwrap();
        } else {
            world.set_source(path, text).unwrap();
        }
    }
    world
}

fn world() -> World {
    world_with("", &[])
}

fn compile(world: &World, target: Target) -> Vec<Diagnostic> {
    folio::compile(world, target, None)
        .unwrap()
        .diagnostics
        .iter()
        .filter(|d| !d.message.contains("not laid out") && !d.message.contains("not implemented"))
        // These worlds have no lockfile; `package_pins` checks the pins.
        .filter(|d| d.code.as_deref() != Some("package-pin"))
        .cloned()
        .collect()
}

/// Every diagnostic's message and hints, joined.
fn diagnostics(world: &World) -> Vec<String> {
    compile(world, Target::Pdf)
        .iter()
        .map(|d| {
            let mut text = d.message.to_string();
            for hint in &d.hints {
                text.push_str(" | ");
                text.push_str(hint);
            }
            text
        })
        .collect()
}

/// The file each diagnostic is in, with its message.
fn located(world: &World) -> Vec<(String, String)> {
    let snapshot = world.snapshot();
    compile(world, Target::Pdf)
        .iter()
        .map(|d| {
            let file = folio::diag::resolve(&snapshot, d)
                .location
                .map(|l| l.path.to_string())
                .unwrap_or_default();
            (file, d.message.to_string())
        })
        .collect()
}

/// The nodes of an element of a namespace, in document order.
fn all<'a>(styled: &'a Styled, namespace: &str, element: &str) -> Vec<&'a StyledNode> {
    styled
        .nodes()
        .into_iter()
        .filter(|n| match &n.name {
            NodeName::Element(qualified) => {
                qualified.name.as_str() == element
                    && qualified.namespace.as_ref().map(|n| n.as_str()) == Some(namespace)
            }
            _ => false,
        })
        .collect()
}

fn property(styled: &Styled, node: &StyledNode, name: &str) -> Value {
    styled
        .value(node, name)
        .cloned()
        .unwrap_or_else(|| panic!("no `{name}`"))
}

#[test]
fn a_package_is_used_by_qualified_and_unqualified_names() {
    let world = world();
    assert_eq!(diagnostics(&world), Vec::<String>::new());
    let styled = styled(&world);
    let callouts = all(&styled, "house", "callout");
    assert_eq!(callouts.len(), 2);
    assert_eq!(all(&styled, "house", "keyword").len(), 1);
    // The package's default stylesheet, then the project's rules, by
    // unqualified and qualified names.
    assert_eq!(
        property(&styled, callouts[0], "space-before"),
        Value::Length(folio_component::Abs::pt(6.0))
    );
    assert_eq!(
        property(&styled, callouts[1], "space-before"),
        Value::Length(folio_component::Abs::pt(9.0))
    );
    // Its property, at its initial value and as the project sets it.
    assert_eq!(
        property(&styled, callouts[0], "house.accent-bar"),
        Value::Color(folio_component::Color::rgb(0x1f, 0x5f, 0xa8))
    );
    assert_eq!(
        property(&styled, callouts[1], "house.accent-bar"),
        Value::Color(folio_component::Color::rgb(0xb0, 0x3a, 0x2e))
    );
    // Numbered by its counter and referenced by its key's word.
    let resolved = folio::resolve(&world, Target::Pdf, None).unwrap().unwrap();
    let references: Vec<String> = resolved
        .references
        .iter()
        .map(|r| r.text.as_str().replace('\u{a0}', "~"))
        .collect();
    assert_eq!(references, ["Callout~1"]);
}

/// The words of the elements and of the manifest follow the language.
#[test]
fn words_follow_the_language() {
    let world = world_in("pl", "", &[]);
    let resolved = folio::resolve(&world, Target::Pdf, None).unwrap().unwrap();
    let references: Vec<String> = resolved
        .references
        .iter()
        .map(|r| r.text.as_str().replace('\u{a0}', "~"))
        .collect();
    assert_eq!(references, ["Ramka~1"]);
    // A template reads the manifest's words with `word(..)`.
    let sheet = format!("{SHEET}render callout {{ header: strong(word(callout-note)); }}\n");
    let world = world_in("pl", "", &[("house/house.fsty", &sheet)]);
    assert_eq!(diagnostics(&world), Vec::<String>::new());
    let text = folio::text(&world, Target::Pdf, None).unwrap().unwrap();
    let all: String = text
        .paragraphs
        .iter()
        .map(|p| p.shaped.text().to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(all.contains("Uwaga"), "{all}");
}

#[test]
fn lints_are_functions_of_the_package() {
    let main = "#callout[No title.]\n\n#callout(title: [T])[Titled.]\n";
    let world = world_with("", &[("main.fol", main)]);
    let found = compile(&world, Target::Pdf);
    let lints: Vec<_> = found
        .iter()
        .filter(|d| d.code.as_deref() == Some("house.callout-title"))
        .collect();
    assert_eq!(lints.len(), 1, "{found:?}");
    assert_eq!(lints[0].severity, Severity::Warning);
    assert_eq!(lints[0].message, "a callout has no title (field `title`)");

    // An error, from a dictionary, and a message for each part's instances.
    let lib = LIB.replace(
        "(message: \\\"a callout has no title\\\", field: \\\"title\\\")",
        "",
    );
    let lib = lib.replace(
        "#let check-callout(it) = if it.title == none {\n  (message: \"a callout has no title\", field: \"title\")\n}",
        "#let check-callout(it) = (\n  (message: \"tone \" + it.tone, severity: \"error\"),\n  \"body holds \" + str(it.body.len()),\n)",
    );
    let main = "#callout(title: [T])[#keyword[a] and #keyword[b]]\n";
    // A lint sees only the fields it reads.
    let package = PACKAGE.replace("reads = [\"title\"]", "reads = [\"title\", \"tone\"]");
    let world = world_with(
        "",
        &[
            ("house/lib.fol", &lib),
            ("house/folio-package.toml", &package),
            ("main.fol", main),
        ],
    );
    let found = compile(&world, Target::Pdf);
    let lints: Vec<(Severity, String)> = found
        .iter()
        .filter(|d| d.code.as_deref() == Some("house.callout-title"))
        .map(|d| (d.severity, d.message.to_string()))
        .collect();
    assert_eq!(
        lints,
        [
            (Severity::Error, "tone info".to_string()),
            (Severity::Warning, "body holds 2".to_string()),
        ]
    );
}

/// The package `@school/house` with the aggregates `callout-count`,
/// which reads every field, and `warnings`, which reads `tone`.
fn aggregates_world(lib_extra: &str, main: &str) -> World {
    let package = format!(
        "{PACKAGE}\n[aggregates.callout-count]\nfunction = \"count\"\n\n\
         [aggregates.warnings]\nreads = [\"tone\"]\nfunction = \"warnings\"\n"
    );
    let lib = format!(
        "{LIB}\n// Every callout, nested ones too.\n\
         #let count(all) = all.map(it => {{\n\
         let inner = it.at(\"body\", default: none)\n\
         int(it.element == \"callout\") + if inner == none {{ 0 }} else {{ count(inner) }}\n\
         }}).sum(default: 0)\n\
         #let warnings(all) = all.filter(it => it.element == \"callout\" and it.tone == \"warning\").len()\n{lib_extra}"
    );
    world_with(
        "",
        &[
            ("house/folio-package.toml", &package),
            ("house/lib.fol", &lib),
            ("main.fol", main),
        ],
    )
}

/// A package's aggregates are functions of the package, called with its
/// instances, and content shows their values (SPEC §3.4, #1562).
#[test]
fn aggregates_are_functions_of_the_package() {
    let main = "\
#callout(title: [A])[One.]

#callout(title: [B], tone: \"warning\")[Two, holding #callout(title: [C])[three.]]

There are #house.callout-count() callouts, #house.warnings() a warning, #keyword[one] keyword.
";
    let world = aggregates_world("", main);
    assert_eq!(diagnostics(&world), Vec::<String>::new());
    let value = |name: &str| folio::aggregate(&world, Target::Pdf, None, name).unwrap();
    assert_eq!(value("house.callout-count"), Some(Value::Int(3)));
    assert_eq!(value("house.warnings"), Some(Value::Int(1)));
    let text = folio::text(&world, Target::Pdf, None).unwrap().unwrap();
    let all: String = text
        .paragraphs
        .iter()
        .map(|p| p.shaped.text().to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        all.contains("There are 3 callouts, 1 a warning, one keyword."),
        "{all}"
    );

    // An aggregate sees only the fields it reads (and every part).
    let lib = "#let titled(all) = all.filter(it => \"tone\" in it).len()\n";
    let package_extra = "\n[aggregates.titled]\nreads = [\"title\"]\nfunction = \"titled\"\n";
    let mut world = aggregates_world(lib, "#callout(title: [A])[One.]\n\n#house.titled()\n");
    let package = format!(
        "{PACKAGE}\n[aggregates.callout-count]\nfunction = \"count\"\n\n\
         [aggregates.warnings]\nreads = [\"tone\"]\nfunction = \"warnings\"\n{package_extra}"
    );
    world
        .set_file("house/folio-package.toml", package.into_bytes())
        .unwrap();
    assert_eq!(diagnostics(&world), Vec::<String>::new());
    assert_eq!(
        folio::aggregate(&world, Target::Pdf, None, "house.titled").unwrap(),
        Some(Value::Int(0))
    );
}

/// An aggregate function that fails, or gives what text cannot show, is an
/// error in the package; one that reads a field no element has is an
/// error in its manifest.
#[test]
fn an_aggregate_that_fails_is_an_error_in_the_package() {
    let world = aggregates_world(
        "#let warnings(all) = [content]\n",
        "#callout(title: [A])[One.]\n\n#house.warnings()\n",
    );
    let found = located(&world);
    assert!(
        found
            .iter()
            .any(|(file, message)| file == "house/folio-package.toml"
                && message
                    == "package `@school/house`: aggregate `house.warnings`: \
                    a content is not plain data"),
        "{found:?}"
    );

    let lib = LIB.replace("#let check-callout", "#let other");
    let package = format!("{PACKAGE}\n[aggregates.missing]\nfunction = \"nothing\"\n");
    let world = world_with(
        "",
        &[
            ("house/lib.fol", &lib),
            ("house/folio-package.toml", &package),
            (
                "main.fol",
                "#callout(title: [A])[One.]\n\n#house.missing()\n",
            ),
        ],
    );
    assert!(
        diagnostics(&world).iter().any(|d| d.starts_with(
            "package `@school/house`: aggregate `house.missing`: \
             `house/lib.fol` defines no function `nothing`"
        )),
        "{:?}",
        diagnostics(&world)
    );

    // No element of a package may have a field named `element` or `index`.
    for key in ["element", "index"] {
        let lib = LIB.replace(
            "tone: choice",
            &format!("{key}: str = \"x\",\n  tone: choice"),
        );
        let world = world_with("", &[("house/lib.fol", &lib)]);
        let prefix = format!("package `@school/house`: `callout` has a field named `{key}`");
        assert!(
            diagnostics(&world).iter().any(|d| d.starts_with(&prefix)),
            "{:?}",
            diagnostics(&world)
        );
    }

    let package = format!(
        "{PACKAGE}\n[aggregates.wrong]\nreads = [\"colour\"]\nfunction = \"check-callout\"\n"
    );
    let world = world_with("", &[("house/folio-package.toml", &package)]);
    assert!(
        diagnostics(&world).iter().any(|d| d.starts_with(
            "package `@school/house`: aggregate `wrong` reads `colour`, \
             which no element of the package has"
        )),
        "{:?}",
        diagnostics(&world)
    );
}

#[test]
fn a_lint_function_that_fails_is_an_error_in_the_package() {
    let missing = LIB.replace("#let check-callout", "#let other");
    let world = world_with("", &[("house/lib.fol", &missing)]);
    let found = located(&world);
    assert!(
        found
            .iter()
            .any(|(file, message)| file == "house/folio-package.toml"
                && message
                    == "package `@school/house`: lint `house.callout-title`: \
                           `house/lib.fol` defines no function `check-callout`"),
        "{found:?}"
    );

    let wrong = LIB.replace(
        "(message: \"a callout has no title\", field: \"title\")",
        "42",
    );
    let main = "#callout[No title.]\n";
    let world = world_with("", &[("house/lib.fol", &wrong), ("main.fol", main)]);
    assert!(
        diagnostics(&world).iter().any(|d| d.starts_with(
            "package `@school/house`: lint `house.callout-title`: \
                                    a message is a string or a dictionary, not 42"
        )),
        "{:?}",
        diagnostics(&world)
    );

    // A message about a field the element does not have.
    let unknown = LIB.replace(
        "(message: \"a callout has no title\", field: \"title\")",
        "(message: \"m\", field: \"titel\")",
    );
    let world = world_with("", &[("house/lib.fol", &unknown), ("main.fol", main)]);
    assert!(
        diagnostics(&world).iter().any(|d| d.starts_with(
            "package `@school/house`: lint `house.callout-title`: `callout` has no field `titel`"
        )),
        "{:?}",
        diagnostics(&world)
    );

    // An evaluation error points into the package's file.
    let failing = LIB.replace(
        "(message: \"a callout has no title\", field: \"title\")",
        "1 + \"a\"",
    );
    let world = world_with("", &[("house/lib.fol", &failing), ("main.fol", main)]);
    assert!(
        located(&world)
            .iter()
            .any(|(file, _)| file == "house/lib.fol"),
        "{:?}",
        located(&world)
    );
}

#[test]
fn errors_in_a_package_name_the_package_and_the_file() {
    // The manifest.
    let bad = PACKAGE.replace("version = \"1.2.0\"", "version = \"one\"");
    let world = world_with("", &[("house/folio-package.toml", &bad)]);
    let found = located(&world);
    assert!(
        found.contains(&(
            "house/folio-package.toml".into(),
            "package `@school/house`: `one` is not a version".into()
        )),
        "{found:?}"
    );
    // Its name must be the one the project declares it by.
    let renamed = PACKAGE.replace("@school/house", "@school/other");
    let world = world_with("", &[("house/folio-package.toml", &renamed)]);
    assert!(
        diagnostics(&world).iter().any(|d| d.starts_with(
            "the package is named `@school/other`, but the project declares it as \
             `@school/house`"
        )),
        "{:?}",
        diagnostics(&world)
    );
    // A declaration.
    let lib = format!("{LIB}\n#element broken(x: wrongtype) {{}}\n");
    let world = world_with("", &[("house/lib.fol", &lib)]);
    let found = located(&world);
    assert!(
        found
            .iter()
            .any(|(file, m)| file == "house/lib.fol" && m == "unknown type `wrongtype`"),
        "{found:?}"
    );
    // A directory without a manifest.
    let world = support::match_pdf_world(
        &manifest(""),
        &[("main.fol", "Text.\n"), ("styles/main.fsty", "")],
    );
    assert_eq!(
        diagnostics(&world),
        [
            "package `@school/house` has no `folio-package.toml` in `house` | a package's \
             directory holds its manifest, `folio-package.toml`, with its name and version \
             under `[package]`"
        ]
    );
}

#[test]
fn a_package_reads_only_its_own_files() {
    let lib = format!("{LIB}\n#import \"../main.fol\"\n");
    let world = world_with("", &[("house/lib.fol", &lib)]);
    assert!(
        diagnostics(&world).iter().any(|d| d.starts_with(
            "a file of package `@school/house` cannot read files outside the package"
        )),
        "{:?}",
        diagnostics(&world)
    );
    // Nor does the project read a package's files.
    let main = format!("#import \"house/blocks/inline.fol\": keyword\n{MAIN}");
    let world = world_with("", &[("main.fol", &main)]);
    assert!(
        diagnostics(&world).iter().any(|d| d.starts_with(
            "`house/blocks/inline.fol` is a file of package `@school/house`, which the project \
             cannot import"
        )),
        "{:?}",
        diagnostics(&world)
    );
}

#[test]
fn a_package_with_a_component_s_namespace_is_not_hosted() {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\n\
                    [components]\nexam = {}\n\"@school/exam\" = { path = \"house\" }\n";
    let mut world = World::builder().build(manifest, None).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    let package = PACKAGE
        .replace("@school/house", "@school/exam")
        .replace("style = \"house.fsty\"\n", "");
    world
        .set_file("house/folio-package.toml", package.into_bytes())
        .unwrap();
    world.set_source("house/lib.fol", LIB).unwrap();
    world.set_source("house/blocks/inline.fol", INLINE).unwrap();
    world.set_source("main.fol", "Text.\n").unwrap();
    assert!(
        diagnostics(&world).iter().any(|d| d.starts_with(
            "package `@school/exam` has the namespace `exam`, which component `exam` has too"
        )),
        "{:?}",
        diagnostics(&world)
    );
}

/// A package declares every target, so its elements reach Word through
/// the generic mapping without a fallback warning, as the project's do.
#[test]
fn a_package_s_elements_reach_word_without_warnings() {
    let world = world_with("[variants.notes]\ntargets = [\"pdf\", \"docx\"]\n", &[]);
    let notes = folio::Name::new("notes").unwrap();
    let compiled = folio::compile(&world, Target::Docx, Some(&notes)).unwrap();
    let found: Vec<&str> = compiled
        .diagnostics
        .iter()
        .map(|d| d.message.as_str())
        .collect();
    assert!(
        !compiled
            .diagnostics
            .iter()
            .any(|d| d.code.as_deref() == Some("mapping-fallback")),
        "{found:?}"
    );
    assert!(!compiled.has_errors(), "{found:?}");
}

/// A package outside the project is read under a root that starts with
/// its name, where no file of the project can be, and diagnostics in it
/// name that path.
#[test]
fn a_package_outside_the_project_is_read_by_the_loader() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("notes");
    let house = dir.path().join("house-style");
    write(
        &root,
        "folio.toml",
        &manifest("").replace("path = \"house\"", "path = \"../house-style\""),
    );
    write(&root, "main.fol", MAIN);
    write(&root, "styles/main.fsty", STYLE);
    write(&house, "folio-package.toml", PACKAGE);
    write(&house, "lib.fol", LIB);
    write(&house, "blocks/inline.fol", INLINE);
    write(&house, "house.fsty", SHEET);
    write(&house, ".hidden.fol", "#element hidden() {}\n");

    let mut loader = folio::loader::Loader::new(&root).unwrap();
    let mut world = loader.world(World::builder()).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    let mut warnings = Vec::new();
    loader.load(&mut world, &mut warnings).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let sources: Vec<&str> = world.source_paths().map(|p| p.as_str()).collect();
    assert_eq!(
        sources,
        [
            "@school/house/blocks/inline.fol",
            "@school/house/house.fsty",
            "@school/house/lib.fol",
            "main.fol",
            "styles/main.fsty"
        ]
    );
    assert_eq!(diagnostics(&world), Vec::<String>::new());

    // An error in it names the package's file.
    write(
        &house,
        "lib.fol",
        &format!("{LIB}\n#element broken(x: wrongtype) {{}}\n"),
    );
    loader.load(&mut world, &mut warnings).unwrap();
    let found = located(&world);
    assert!(
        found
            .iter()
            .any(|(file, m)| file == "@school/house/lib.fol" && m == "unknown type `wrongtype`"),
        "{found:?}"
    );

    // A manifest that no longer declares it drops its files.
    write(&root, "folio.toml", manifest!(""));
    let update = loader
        .update(&mut world, [root.join("folio.toml")], &mut warnings)
        .unwrap();
    assert!(
        update.changed.contains("@school/house/lib.fol"),
        "{update:?}"
    );
    assert!(world.source_paths().all(|p| !p.as_str().starts_with('@')));
}

/// An edit in the directory of a package outside the project reaches the
/// world through `Loader::update`, as an edit in the project does, and the
/// loader maps the package's paths on disk to its root in the world and
/// back (#1178).
#[test]
fn an_edit_in_a_package_outside_the_project_is_read() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("notes");
    let house = dir.path().join("house-style");
    write(
        &root,
        "folio.toml",
        &manifest("").replace("path = \"house\"", "path = \"../house-style\""),
    );
    write(&root, "main.fol", MAIN);
    write(&root, "styles/main.fsty", STYLE);
    write(&house, "folio-package.toml", PACKAGE);
    write(&house, "lib.fol", LIB);
    write(&house, "blocks/inline.fol", INLINE);
    write(&house, "house.fsty", SHEET);
    let mut loader = folio::loader::Loader::new(&root).unwrap();
    let mut world = loader.world(World::builder()).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    let mut warnings = Vec::new();
    loader.load(&mut world, &mut warnings).unwrap();

    let dirs: Vec<(String, std::path::PathBuf)> = loader
        .package_dirs()
        .map(|(r, d)| (r.to_owned(), d.to_path_buf()))
        .collect();
    assert_eq!(
        dirs,
        [("@school/house".to_owned(), house.canonicalize().unwrap())]
    );
    let lib = house.join("lib.fol");
    assert_eq!(
        loader.package_path(&lib).as_deref(),
        Some("@school/house/lib.fol")
    );
    assert_eq!(loader.package_path(&root.join("main.fol")), None);
    assert_eq!(
        loader.disk_path("@school/house/blocks/inline.fol"),
        house
            .canonicalize()
            .unwrap()
            .join("blocks")
            .join("inline.fol")
    );
    assert_eq!(loader.disk_path("main.fol"), root.join("main.fol"));

    let edited = format!("{LIB}\n#element broken(x: wrongtype) {{}}\n");
    write(&house, "lib.fol", &edited);
    let update = loader.update(&mut world, [&lib], &mut warnings).unwrap();
    assert!(
        update.changed.contains("@school/house/lib.fol"),
        "{update:?}"
    );
    assert_eq!(
        world.source("@school/house/lib.fol").unwrap().text(),
        edited
    );
    // An edit there in one batch with an edit of the manifest that
    // declares the same packages is read too.
    write(&house, "lib.fol", LIB);
    let manifest_text = fs::read_to_string(root.join("folio.toml")).unwrap();
    write(
        &root,
        "folio.toml",
        &format!("{manifest_text}\n# A comment.\n"),
    );
    let update = loader
        .update(
            &mut world,
            [root.join("folio.toml"), lib.clone()],
            &mut warnings,
        )
        .unwrap();
    assert!(
        update.changed.contains("@school/house/lib.fol"),
        "{update:?}"
    );
    assert_eq!(world.source("@school/house/lib.fol").unwrap().text(), LIB);
    // A new file there is read too.
    write(&house, "more.fol", "// More.\n");
    let update = loader
        .update(&mut world, [house.join("more.fol")], &mut warnings)
        .unwrap();
    assert!(
        update.changed.contains("@school/house/more.fol"),
        "{update:?}"
    );
}

#[test]
fn a_package_may_not_take_the_project_s_namespace() {
    let world = world_with(
        "",
        &[(
            "house/folio-package.toml",
            &PACKAGE.replace("@school/house", "@school/project"),
        )],
    );
    let mut world = world;
    world
        .set_manifest(&manifest("").replace("@school/house", "@school/project"))
        .unwrap();
    assert!(
        diagnostics(&world).iter().any(|d| d.starts_with(
            "package `@school/project` has the namespace `project`, which holds the elements \
             the project declares"
        )),
        "{:?}",
        diagnostics(&world)
    );
}

/// The loader leaves out a package whose directory holds the project, and
/// the project's own files under an outside package's root, with warnings.
#[test]
fn the_loader_warns_of_paths_it_cannot_read() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("notes");
    write(
        &root,
        "folio.toml",
        &manifest("").replace("path = \"house\"", "path = \"..\""),
    );
    write(&root, "main.fol", "Text.\n");
    write(&root, "styles/main.fsty", "");
    let mut loader = folio::loader::Loader::new(&root).unwrap();
    let mut world = loader.world(World::builder()).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    let mut warnings = Vec::new();
    loader.load(&mut world, &mut warnings).unwrap();
    let messages: Vec<&str> = warnings.iter().map(|w| w.message.as_str()).collect();
    assert_eq!(
        messages,
        ["package `@school/house` is not read: its directory `..` holds the project"]
    );

    let house = dir.path().join("house-style");
    write(&house, "folio-package.toml", PACKAGE);
    write(&house, "lib.fol", LIB);
    write(&house, "blocks/inline.fol", INLINE);
    write(&house, "house.fsty", SHEET);
    write(
        &root,
        "folio.toml",
        &manifest("").replace("path = \"house\"", "path = \"../house-style\""),
    );
    write(&root, "@school/house/notes.fol", "Shadowed.\n");
    let mut loader = folio::loader::Loader::new(&root).unwrap();
    let mut world = loader.world(World::builder()).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    let mut warnings = Vec::new();
    loader.load(&mut world, &mut warnings).unwrap();
    let messages: Vec<&str> = warnings.iter().map(|w| w.message.as_str()).collect();
    assert_eq!(
        messages,
        [
            "the project's files under `@school/house` are left out: that path holds the files \
             of the package of the same name"
        ]
    );
    assert!(world.source("@school/house/notes.fol").is_none());
}

/// A package outside the project is in the project's store under its root
/// in the world (#1386): the folder as a store lists and writes its files
/// in the package's directory, and a snapshot of it opens as the same
/// project with nothing on disk.
#[test]
fn a_package_outside_the_project_is_in_the_store() {
    use folio::store::{self, MemoryStore, SourceStore};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("notes");
    let house = dir.path().join("house-style");
    write(
        &root,
        "folio.toml",
        &manifest("").replace("path = \"house\"", "path = \"../house-style\""),
    );
    write(&root, "main.fol", MAIN);
    write(&root, "styles/main.fsty", STYLE);
    write(&house, "folio-package.toml", PACKAGE);
    write(&house, "lib.fol", LIB);
    write(&house, "blocks/inline.fol", INLINE);
    write(&house, "house.fsty", SHEET);
    let mut loader = folio::loader::Loader::new(&root).unwrap();
    let mut world = loader.world(World::builder()).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    loader.load(&mut world, &mut Vec::new()).unwrap();

    let mut snapshot = MemoryStore::snapshot(&mut loader).unwrap();
    for path in [
        "@school/house/folio-package.toml",
        "@school/house/lib.fol",
        "@school/house/blocks/inline.fol",
        "main.fol",
    ] {
        assert!(snapshot.files().contains_key(path), "{path}");
    }
    let pdf = |world: &World| folio::compile(world, Target::Pdf, None).unwrap().output;
    let stored = store::world(&mut snapshot, World::builder()).unwrap();
    assert_eq!(diagnostics(&stored), Vec::<String>::new());
    assert_eq!(pdf(&stored), pdf(&world));

    // A write through the folder lands in the package's directory.
    loader
        .write(
            "@school/house/house.fsty",
            b"callout { space-before: 9pt; }\n",
        )
        .unwrap();
    assert_eq!(
        fs::read_to_string(house.join("house.fsty")).unwrap(),
        "callout { space-before: 9pt; }\n"
    );
    assert!(!root.join("@school").exists());
}

/// The package's manifest with editor affordances and insert entries
/// (#1562), and a `level` field on its callout.
fn with_affordances(extra: &str) -> World {
    let package = format!(
        "{PACKAGE}\n[words.form-level]\nen = \"Level\"\npl = \"Poziom\"\n\n\
         [words.insert-callout]\nen = \"Callout with a keyword\"\n\n\
         [affordances.callout]\ngrid = \"5mm\"\n\n\
         [affordances.callout.fields.level]\nwidget = \"spinner\"\nmin = 1\nmax = 3\n\
         label = \"form-level\"\n\n\
         [affordances.callout.fields.title]\nwidget = \"multiline\"\n\n\
         [[affordances.callout.handles]]\nfield = \"level\"\nedge = \"bottom\"\nmin = 1\n\n\
         [insert.callout-keyword]\nlabel = \"insert-callout\"\n\
         call = \"#callout(level: 2, title: [Note])[Some text. #keyword[word]]\"\n{extra}"
    );
    let lib = LIB.replace("  tone:", "  level: int = 1,\n  tone:");
    world_with(
        "",
        &[
            ("house/folio-package.toml", &package),
            ("house/lib.fol", &lib),
        ],
    )
}

#[test]
fn a_package_declares_forms_and_insert_entries() {
    use folio::affordance::{self, FormWidget};
    let world = with_affordances("");
    assert_eq!(diagnostics(&world), Vec::<String>::new());

    // The callout's form: its declared fields first, as declared.
    let text = world.source("main.fol").unwrap().text().to_owned();
    let at = text.find("Force").unwrap();
    let found = folio::inspect::inspect(&world, Target::Pdf, None, "main.fol", at..at)
        .unwrap()
        .expect("the callout");
    let found = if found.element.name.name.as_str() == "callout" {
        found
    } else {
        let callout = found
            .ancestors
            .iter()
            .rev()
            .find(|a| a.name.name.as_str() == "callout")
            .expect("a callout around")
            .range
            .clone();
        folio::inspect::inspect(&world, Target::Pdf, None, "main.fol", callout)
            .unwrap()
            .unwrap()
    };
    let form = affordance::form(&world, &found, "pl");
    let fields: Vec<_> = form
        .fields
        .iter()
        .map(|f| (f.name.as_str(), f.label.as_str(), f.widget.kind()))
        .collect();
    assert_eq!(
        &fields[..3],
        [
            ("level", "Poziom", "number"),
            ("title", "title", "content"),
            ("tone", "tone", "choice")
        ],
        "{fields:?}"
    );
    assert!(
        matches!(
            form.fields[0].widget,
            FormWidget::Number {
                spinner: true,
                min: Some(1.0),
                max: Some(3.0),
                step: Some(1.0),
            }
        ),
        "{:?}",
        form.fields[0].widget
    );
    assert_eq!(form.handles.len(), 1);
    assert_eq!(form.handles[0].field, "level");
    let grid = form.grid.expect("a grid");
    assert!((grid.0 - 5.0 * 72.0 / 25.4).abs() < 1e-6, "{grid:?}");

    // Its entry in the insert menu, before its elements.
    let menu = affordance::insert_menu(&world, "en");
    let entry = menu
        .iter()
        .find(|e| e.entry.as_deref() == Some("callout-keyword"))
        .expect("the package's entry");
    assert_eq!(entry.label, "Callout with a keyword");
    assert_eq!(entry.element, "callout");
    assert_eq!(
        entry.fields,
        [
            ("level".into(), "2".into()),
            ("title".into(), "[Note]".into())
        ]
    );
    assert_eq!(
        entry.body.as_deref(),
        Some("\n  Some text.\n  #keyword[word]\n")
    );
}

#[test]
fn a_package_s_affordances_are_checked() {
    // An entry whose call is not one of the package's elements, pointed
    // at in the manifest.
    let world =
        with_affordances("\n[insert.other]\nlabel = \"insert-callout\"\ncall = \"#figure[x]\"\n");
    let found = located(&world);
    assert!(
        found.contains(&(
            "house/folio-package.toml".into(),
            "package `@school/house`: the insert entry `other` calls `figure`, which is not an \
             element of the package"
                .into()
        )),
        "{found:?}"
    );
    // What the registry checks: a field the element does not have, and a
    // word the package does not declare.
    let world = with_affordances(
        "\n[affordances.keyword.fields.size]\nwidget = \"text\"\nlabel = \"form-size\"\n",
    );
    let found = located(&world);
    assert!(
        found.contains(&(
            "house/folio-package.toml".into(),
            "package `@school/house`: the affordances of `keyword` show `size`, which is not a \
             field of it"
                .into()
        )),
        "{found:?}"
    );
}

/// The package with a computed field of its callout, `tag`, that its
/// template shows (#1562), and `function` as the field's function.
fn with_computed(function: &str, ty: &str) -> World {
    let package = format!(
        "{PACKAGE}\n[computed.callout.tag]\ntype = \"{ty}\"\nreads = [\"tone\"]\n\
         function = \"tag\"\n"
    );
    let lib = format!("{LIB}\n#let tag(it) = {function}\n");
    let sheet = format!("{SHEET}render callout {{ header: strong(field(tag)); body: slot(); }}\n");
    world_with(
        "",
        &[
            ("house/folio-package.toml", &package),
            ("house/lib.fol", &lib),
            ("house/house.fsty", &sheet),
        ],
    )
}

fn all_text(world: &World) -> String {
    let text = folio::text(world, Target::Pdf, None).unwrap().unwrap();
    text.paragraphs
        .iter()
        .map(|p| p.shaped.text().to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn a_package_computes_fields_that_templates_show() {
    let world = with_computed("\"Tone: \" + it.tone", "str");
    // The template leaves the title out, so the package's lint finds none.
    assert!(
        diagnostics(&world)
            .iter()
            .all(|d| d.starts_with("a callout has no title")),
        "{:?}",
        diagnostics(&world)
    );
    let all = all_text(&world);
    assert!(
        all.contains("Tone: info") && all.contains("Tone: warning"),
        "{all}"
    );
    // A value of another type leaves the field unset.
    let world = with_computed("\"Tone: \" + it.tone", "int");
    assert!(!all_text(&world).contains("Tone:"));
}

#[test]
fn a_computed_field_that_fails_is_an_error_in_the_package() {
    let world = with_computed("it.missing", "str");
    let found = located(&world);
    assert!(
        found.iter().any(|(file, m)| file == "house/lib.fol"
            && m.starts_with("package `@school/house`: computed field `tag` of `house.callout`:")),
        "{found:?}"
    );
    // Content is not plain data.
    let world = with_computed("[x]", "str");
    let found = located(&world);
    assert!(
        found.contains(&(
            "house/folio-package.toml".into(),
            "package `@school/house`: computed field `tag` of `house.callout`: a content is \
             not plain data"
                .into()
        )),
        "{found:?}"
    );
}

/// The text of the furniture of a page: its artifact groups' runs.
fn furniture_of(page: &folio::Page) -> String {
    use folio::{Fragment, FragmentItem};
    fn walk(fragment: &Fragment, inside: bool, out: &mut Vec<String>) {
        for (_, item) in &fragment.items {
            match item {
                FragmentItem::Group(group) => walk(group, inside || group.artifact, out),
                FragmentItem::Text(run) if inside => out.push(run.text.to_string()),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(&page.fragment, false, &mut out);
    out.join(" ")
}

/// The words a page-class function prints through a Word field are shown
/// text, so hidden content that says the same is no leak (D-1027-1).
#[test]
fn a_word_field_s_own_words_are_no_leak() {
    let words = "please turn over and answer the remaining questions";
    let found = |page_class: bool, printed: &str| {
        let package = format!(
            "{PACKAGE}\n[furniture.page-label]\nfunction = \"page-label\"\npage-class = {page_class}\n"
        );
        let lib = format!(
            "{LIB}\n#let page-label(page) = if page.last {{ none }} else {{ \"{printed}\" }}\n"
        );
        let style = format!(
            "{STYLE}figure.answer {{ display: none; }}\n\
             page footer {{ content: page-label(); }}\n"
        );
        let mut world = world_with(
            "",
            &[
                ("house/folio-package.toml", &package),
                ("house/lib.fol", &lib),
                ("styles/main.fsty", &style),
                (
                    "main.fol",
                    &format!("Text.\n\n#figure(class: \"answer\")[{words}.]\n"),
                ),
            ],
        );
        world.set_office_mode(folio::OfficeMode::Editable);
        let output = folio::compile(&world, Target::Docx, None).unwrap().output;
        let mut archive =
            zip::ZipArchive::new(std::io::Cursor::new(output.unwrap().to_vec())).unwrap();
        let mut footer = String::new();
        if let Ok(mut file) = archive.by_name("word/footer1.xml") {
            std::io::Read::read_to_string(&mut file, &mut footer).unwrap();
        }
        let leaks = folio::check_leaks(&world, Target::Docx, None, None).unwrap();
        (footer.contains(printed), leaks.len())
    };
    assert_eq!(found(true, words), (true, 0));
    assert_eq!(found(false, words), (false, 0));
}

/// The package with a furniture function, `page-label`, whose function
/// is `function`, called in the project's footer (#1562).
fn with_furniture(function: &str) -> World {
    let package = format!("{PACKAGE}\n[furniture.page-label]\nfunction = \"page-label\"\n");
    let lib = format!("{LIB}\n#let page-label(page) = {function}\n");
    let style = format!("{STYLE}page footer {{ content: page-label(); }}\n");
    world_with(
        "",
        &[
            ("house/folio-package.toml", &package),
            ("house/lib.fol", &lib),
            ("styles/main.fsty", &style),
        ],
    )
}

#[test]
fn a_package_s_furniture_prints_in_footers() {
    let world = with_furniture(
        "if page.last { \"Last page \" + str(page.number) } else { \"Page\" } + \
         \" of \" + page.lang + \", \" + str(page.marks.len()) + \" marks\"",
    );
    assert_eq!(diagnostics(&world), Vec::<String>::new());
    let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    assert_eq!(furniture_of(&pages.pages[0]), "Last page 1 of en, 0 marks");
    // Its number as `page-number()` prints it (D-881-1).
    let world = with_furniture("page.label");
    let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    assert_eq!(furniture_of(&pages.pages[0]), "1");
    // `none` prints nothing.
    let world = with_furniture("none");
    let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    assert_eq!(furniture_of(&pages.pages[0]), "");
}

/// A piece a package's function prints takes the style of its classes in
/// any order, and of each rule its classes meet, though no rule names them
/// together (#1638).
#[test]
fn a_package_s_piece_of_several_classes_takes_their_rules() {
    let package = format!("{PACKAGE}\n[furniture.page-label]\nfunction = \"page-label\"\n");
    let lib =
        format!("{LIB}\n#let page-label(page) = ((text: str(page.number), class: \"num big\"),)\n");
    let fills = |style: &str| -> usize {
        let style = format!("{STYLE}page footer {{ content: page-label(); }}\n{style}");
        let world = world_with(
            "",
            &[
                ("house/folio-package.toml", &package),
                ("house/lib.fol", &lib),
                ("styles/main.fsty", &style),
            ],
        );
        assert_eq!(diagnostics(&world), Vec::<String>::new());
        let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
        fn count(fragment: &folio::Fragment) -> usize {
            fragment
                .items
                .iter()
                .map(|(_, item)| match item {
                    folio::FragmentItem::Group(group) => count(group),
                    folio::FragmentItem::Shape { .. } => 1,
                    _ => 0,
                })
                .sum()
        }
        count(&pages.pages[0].fragment)
    };
    // Named the other way round by the rule.
    assert_eq!(
        fills("page footer piece.big.num { background: #eeeeee; }\n"),
        1
    );
    // Each class by a rule of its own: the background and the border meet.
    let both = fills(
        "page footer piece.num { background: #eeeeee; }\n\
         page footer piece.big { border: 0.5pt solid #000000; }\n",
    );
    let one = fills("page footer piece.num { background: #eeeeee; }\n");
    assert!(both > one, "{both} {one}");
    // A rule of no class styles it too, where none names its classes.
    assert_eq!(fills("page footer piece { background: #eeeeee; }\n"), 1);
    // A class that only a `:not(..)` names leaves the piece out (#1342).
    assert_eq!(
        fills("page footer piece:not(.num) { background: #eeeeee; }\n"),
        0
    );
    assert_eq!(
        fills("page footer piece:not(.stamp) { background: #eeeeee; }\n"),
        1
    );
    // Beside more classes than have each combination of them styled.
    let many: String = ["a", "b", "c", "d", "e", "f"]
        .map(|c| format!("page footer piece.{c} {{ color: #333333; }}\n"))
        .concat();
    let rule = "page footer piece.num:not(.big) { background: #eeeeee; }\n";
    assert_eq!(fills(&format!("{many}{rule}")), 0);
    let rules = "page footer piece:not(.big) { background: #eeeeee; }\n\
                 page footer piece.num { color: #333333; }\n";
    assert_eq!(fills(&format!("{many}{rules}")), 0);
}

#[test]
fn a_package_s_furniture_prints_runs_and_pieces() {
    // An array of strings and pieces (D-1638-1): each piece styled by the
    // rules on `page footer piece.<class>`, though `content` names none.
    let package = format!("{PACKAGE}\n[furniture.page-label]\nfunction = \"page-label\"\n");
    let lib = format!(
        "{LIB}\n#let page-label(page) = (\"Page\", (text: str(page.number), class: \"num\"), none)\n"
    );
    let style = format!(
        "{STYLE}page footer {{ content: page-label(); }}\n\
         page footer piece.num {{ background: #eeeeee; }}\n"
    );
    let world = world_with(
        "",
        &[
            ("house/folio-package.toml", &package),
            ("house/lib.fol", &lib),
            ("styles/main.fsty", &style),
        ],
    );
    assert_eq!(diagnostics(&world), Vec::<String>::new());
    let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    // The text before a piece keeps its space as a no-break one.
    assert_eq!(furniture_of(&pages.pages[0]), "Page\u{a0} 1");
    // The piece is a box of its own with its background.
    fn has_fill(fragment: &folio::Fragment) -> bool {
        fragment.items.iter().any(|(_, item)| match item {
            folio::FragmentItem::Group(group) => has_fill(group),
            folio::FragmentItem::Shape { .. } => true,
            _ => false,
        })
    }
    assert!(has_fill(&pages.pages[0].fragment));
    // Strings are parted by spaces, as text.
    let world = with_furniture("(\"a\", \"b\")");
    let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    assert_eq!(furniture_of(&pages.pages[0]), "a b");
    // Anything else in the array is an error.
    let world = with_furniture("(\"a\", 1)");
    assert!(
        diagnostics(&world)
            .iter()
            .any(|d| d.contains("furniture function `house.page-label`: a ")),
        "{:?}",
        diagnostics(&world)
    );
}

#[test]
fn a_furniture_function_that_fails_is_an_error_in_the_package() {
    let world = with_furniture("page.missing");
    let found = located(&world);
    assert!(
        found.iter().any(|(file, m)| file == "house/lib.fol"
            && m.starts_with("package `@school/house`: furniture function `house.page-label`:")),
        "{found:?}"
    );
    let world = with_furniture("1");
    assert!(
        diagnostics(&world).iter().any(|d| d
            .starts_with("package `@school/house`: furniture function `house.page-label`: a ")
            && d.contains("is not text")),
        "{:?}",
        diagnostics(&world)
    );
}

/// The package with Office mappings (#1562): its callout mapped to Word by
/// `function`, which gives its output there, and its keyword mapped to
/// nothing, falling back to its text.
fn with_mappings(function: &str) -> World {
    let package = format!(
        "{PACKAGE}\n[mappings.callout]\ntargets = [\"docx\"]\nfunction = \"callout-word\"\n\n\
         [mappings.keyword]\nfallback = \"text\"\n"
    );
    let lib = format!("{LIB}\n#let callout-word(it, target) = {function}\n");
    world_with(
        "[variants.notes]\ntargets = [\"pdf\", \"docx\"]\n",
        &[
            ("house/folio-package.toml", &package),
            ("house/lib.fol", &lib),
        ],
    )
}

/// A Word build of the variant `notes`: its diagnostics and its text.
fn word(world: &World) -> (Vec<Diagnostic>, String) {
    let notes = folio::Name::new("notes").unwrap();
    let compiled = folio::compile(world, Target::Docx, Some(&notes)).unwrap();
    let text = compiled
        .output
        .as_ref()
        .and_then(|bytes| folio_ooxml::extract::extract_text(bytes))
        .map(|e| e.pages.join("\n"))
        .unwrap_or_default();
    let diagnostics = compiled
        .diagnostics
        .iter()
        .filter(|d| d.code.as_deref() != Some("package-pin"))
        .cloned()
        .collect();
    (diagnostics, text)
}

#[test]
fn a_package_maps_its_elements_to_office() {
    let world = with_mappings(
        "(\"Box for \" + target + \": \" + it.tone, (paragraph: ((strong: \"Read:\"), \" \", \
         \"more\")), (list: ((\"one\",), (\"two\",)), numbered: true), (part: \"body\"))",
    );
    let (diagnostics, text) = word(&world);
    let messages: Vec<&str> = diagnostics.iter().map(|d| d.message.as_str()).collect();
    assert!(
        text.contains("Box for docx: info")
            && text.contains("Box for docx: warning")
            && text.contains("Read: more")
            && text.contains("one")
            && text.contains("Force is measured in"),
        "{text}"
    );
    // The keyword maps to nothing of its own: its text, with a warning.
    assert!(
        diagnostics
            .iter()
            .any(|d| d.code.as_deref() == Some("mapping-fallback")
                && d.message
                    .contains("`house.keyword` has no DOCX mapping of its own")),
        "{messages:?}"
    );
    assert!(
        !diagnostics.iter().any(|d| d.severity == Severity::Error),
        "{messages:?}"
    );
    // `none` writes the callout as its generic mapping would.
    let (_, text) = word(&with_mappings("none"));
    assert!(
        text.contains("Force is measured in") && !text.contains("Box for"),
        "{text}"
    );
}

#[test]
fn a_mapping_function_that_fails_is_an_error_in_the_package() {
    let (failed, _) = word(&with_mappings("((table: 1),)"));
    assert!(
        failed.iter().any(|d| d.message.starts_with(
            "package `@school/house`: the docx mapping of `house.callout`: a `table` is an \
             array of rows"
        )),
        "{:?}",
        failed.iter().map(|d| &d.message).collect::<Vec<_>>()
    );
    // A part the element does not have.
    let (failed, _) = word(&with_mappings("((part: \"bdy\"),)"));
    assert!(
        failed.iter().any(|d| d.message.starts_with(
            "package `@school/house`: the docx mapping of `house.callout`: `bdy` is no part of \
             the element, whose parts are `title`, `body`"
        )),
        "{:?}",
        failed.iter().map(|d| &d.message).collect::<Vec<_>>()
    );
    // A mapping of a name the package does not declare.
    let package = format!("{PACKAGE}\n[mappings.sidebar]\ntargets = [\"pptx\"]\n");
    let world = world_with("", &[("house/folio-package.toml", &package)]);
    assert!(
        diagnostics(&world).iter().any(|d| d.starts_with(
            "package `@school/house`: mapping of `sidebar`, which is no element or \
                aggregate of the package"
        )),
        "{:?}",
        diagnostics(&world)
    );
}

/// A mapping to PowerPoint: the function's output is the callout's text
/// on its slide.
#[test]
fn a_package_maps_its_elements_to_powerpoint() {
    let package = format!(
        "{PACKAGE}\n[mappings.callout]\ntargets = [\"docx\", \"pptx\"]\n\
         function = \"callout-office\"\n"
    );
    let lib = format!(
        "{LIB}\n#let callout-office(it, target) = if target == \"pptx\" {{ \
         (\"On a slide: \" + it.tone, (part: \"body\")) }}\n"
    );
    let world = world_with(
        "[variants.deck]\ntargets = [\"pptx\"]\n",
        &[
            ("house/folio-package.toml", &package),
            ("house/lib.fol", &lib),
            (
                "main.fol",
                "#slide[\n= Forces\n\n#callout(title: [Units])[Force is measured in newtons.]\n]\n",
            ),
        ],
    );
    let deck = folio::Name::new("deck").unwrap();
    let compiled = folio::compile(&world, Target::Pptx, Some(&deck)).unwrap();
    let messages: Vec<&str> = compiled
        .diagnostics
        .iter()
        .map(|d| d.message.as_str())
        .collect();
    assert!(!compiled.has_errors(), "{messages:?}");
    let text = compiled
        .output
        .as_ref()
        .and_then(|bytes| folio_ooxml::extract::extract_text(bytes))
        .map(|e| e.pages.join("\n"))
        .unwrap_or_default();
    assert!(
        text.contains("On a slide: info") && text.contains("Force is measured in newtons."),
        "{text}"
    );
}

/// A package's table in a header that shows a box is no text of the
/// header, whose own text stays whole (#1839).
#[test]
fn a_package_maps_to_a_table_in_a_header_with_a_box() {
    let package = format!(
        "{PACKAGE}\n[mappings.callout]\ntargets = [\"docx\", \"pptx\"]\n\
         function = \"callout-office\"\n"
    );
    let lib = format!(
        "{LIB}\n#let callout-office(it, target) = \
         ((table: ((\"Tone\", (part: \"body\")),)),)\n"
    );
    let sheet = format!(
        "{STYLE}\n.boxed {{ background: #ffcccc; padding: 2mm; }}\n\
         render card {{ header: slot(head); body: slot(stem); }}\n"
    );
    let main = "#element card() {\n  kind: block\n  body: slots(head: blocks, stem: blocks)\n}\n\n\
                #slide[\n#card[\n  #head[\n    First\n\n    Second\n\n    \
                #section(class: \"boxed\")[In a box.]\n\n    \
                #callout[#section(class: \"boxed\")[In the table.]]\n\n    Last\n  ]\n  #stem[Stem.]\n]\n]\n";
    let world = world_with(
        "[variants.deck]\ntargets = [\"pptx\"]\n",
        &[
            ("house/folio-package.toml", &package),
            ("house/lib.fol", &lib),
            ("styles/main.fsty", &sheet),
            ("main.fol", main),
        ],
    );
    let deck = folio::Name::new("deck").unwrap();
    let compiled = folio::compile(&world, Target::Pptx, Some(&deck)).unwrap();
    assert!(!compiled.has_errors(), "{:?}", compiled.diagnostics);
    let text = compiled
        .output
        .as_ref()
        .and_then(|bytes| folio_ooxml::extract::extract_text(bytes))
        .map(|e| e.pages.join("\n"))
        .unwrap_or_default();
    let places = ["First", "Second", "In a box.", "Last"].map(|what| {
        text.find(what)
            .unwrap_or_else(|| panic!("no {what}: {text}"))
    });
    assert!(places.is_sorted(), "{text}");
    assert!(text.contains("In the table."), "{text}");
}

/// A lint over several elements, with a hint and related places (#1588,
/// D-1588-2).
#[test]
fn a_lint_checks_several_elements_with_hints_and_related_places() {
    let package = PACKAGE.replace(
        "element = \"callout\"\nreads = [\"title\"]",
        "element = [\"callout\", \"keyword\"]",
    );
    let lib = LIB.replace(
        "#let check-callout(it) = if it.title == none {\n  (message: \"a callout has no title\", field: \"title\")\n}",
        "#let check-callout(it) = if it.element == \"callout\" {\n  (\n    message: \"a callout\",\n    hint: \"a hint\",\n    related: it.body.map(k => (at: k, message: \"a keyword in it\")),\n  )\n} else { \"a keyword\" }",
    );
    let main = "#callout(title: [T])[#keyword[a] and #keyword[b]]\n";
    let world = world_with(
        "",
        &[
            ("house/lib.fol", &lib),
            ("house/folio-package.toml", &package),
            ("main.fol", main),
        ],
    );
    let found = compile(&world, Target::Pdf);
    let lints: Vec<&Diagnostic> = found
        .iter()
        .filter(|d| d.code.as_deref() == Some("house.callout-title"))
        .collect();
    assert_eq!(lints.len(), 3, "{found:?}");
    let callout = lints.iter().find(|d| d.message == "a callout").unwrap();
    assert_eq!(callout.hints.len(), 1);
    assert_eq!(callout.hints[0], "a hint");
    assert_eq!(callout.related.len(), 2);
    assert!(
        callout
            .related
            .iter()
            .all(|r| r.message == "a keyword in it")
    );
    assert_eq!(lints.iter().filter(|d| d.message == "a keyword").count(), 2);

    // A related place that is no instance inside the one checked.
    let lib = lib.replace("(at: k,", "(at: (element: \"keyword\"),");
    let world = world_with(
        "",
        &[
            ("house/lib.fol", &lib),
            ("house/folio-package.toml", &package),
            ("main.fol", main),
        ],
    );
    assert!(
        diagnostics(&world)
            .iter()
            .any(|d| d.contains("is not an instance inside the one checked")),
        "{:?}",
        diagnostics(&world)
    );

    // An element the package does not declare.
    let unknown = package.replace("\"keyword\"]", "\"nothing\"]");
    let world = world_with("", &[("house/folio-package.toml", &unknown)]);
    assert!(
        diagnostics(&world)
            .iter()
            .any(|d| d.contains("declares no element `nothing`")),
        "{:?}",
        diagnostics(&world)
    );
}

/// `positional:` in an element declaration (#1588, D-1588-2).
#[test]
fn an_element_takes_fields_by_position() {
    let lib = format!(
        "{LIB}\n#element tag(code: str, level: int = 1) {{\n  kind: inline\n  body: none\n  positional: (code, level)\n}}\n"
    );
    let main = "#tag(\"A1\", 2) #house.tag(\"B2\")\n";
    let world = world_with("", &[("house/lib.fol", &lib), ("main.fol", main)]);
    assert_eq!(diagnostics(&world), Vec::<String>::new());
    let styled = styled(&world);
    let tags = all(&styled, "house", "tag");
    assert_eq!(tags.len(), 2);

    let wrong = lib.replace("positional: (code, level)", "positional: (code, missing)");
    let world = world_with("", &[("house/lib.fol", &wrong), ("main.fol", "")]);
    assert!(
        diagnostics(&world)
            .iter()
            .any(|d| d.contains("`missing` is not a field of the element")),
        "{:?}",
        diagnostics(&world)
    );
}

/// A world whose package uses the exam component (D-1338-1): its lint
/// checks exam parts against the points in them, counted within the part.
fn with_uses(uses: &str, lint: &str, components: &str) -> World {
    let package = PACKAGE
        .replace(
            "style = \"house.fsty\"",
            &format!("style = \"house.fsty\"\n{uses}"),
        )
        .replace(
            "[lints.callout-title]\nelement = \"callout\"\nreads = [\"title\"]\n\
             function = \"check-callout\"",
            &format!("[lints.points]\n{lint}\nfunction = \"check-points\""),
        );
    let lib = format!(
        "{LIB}\n#element point(marks: int = 1) {{\n  kind: block\n  body: blocks\n  \
         counter: scoped(exam.part)\n  ref-key: \"point\"\n  words: (en: \"MP\")\n}}\n\
         #let check-points(it) = {{\n  \
         let points = it.body.filter(p => p.element == \"point\")\n  \
         let sum = points.fold(0, (sum, p) => sum + p.at(\"marks\", default: 1))\n  \
         if it.element == \"exam.part\" and it.marks != sum {{\n    \
         (message: \"points give \" + str(sum) + \" of \" + str(it.marks), field: \"marks\",\n     \
         related: points.map(p => (at: p, message: \"a point\")))\n  }}\n}}\n"
    );
    world_with(
        components,
        &[
            ("house/folio-package.toml", &package),
            ("house/lib.fol", &lib),
            (
                "main.fol",
                "#exam.question[\n  A.\n  #exam.part(marks: 3)[\n    B.\n    \
                 #house.point(marks: 2)[C.]\n    #house.point[D.] <two>\n  ]\n  \
                 #exam.part(marks: 3)[\n    B.\n    #house.point[E.] <one>\n  ]\n]\n\n\
                 See @two and @one.\n",
            ),
        ],
    )
}

const POINTS: &str = "element = \"exam.part\"";

#[test]
fn a_package_that_uses_a_component_names_its_elements() {
    let world = with_uses("uses = [\"exam\"]", POINTS, "exam = {}\n");
    let found = compile(&world, Target::Pdf);
    let lints: Vec<&Diagnostic> = found
        .iter()
        .filter(|d| d.code.as_deref() == Some("house.points"))
        .collect();
    assert_eq!(lints.len(), 1, "{found:?}");
    assert_eq!(lints[0].message, "points give 1 of 3 (field `marks`)");
    assert_eq!(lints[0].related.len(), 1);
    assert!(
        !found.iter().any(|d| d.severity == Severity::Error),
        "{found:?}"
    );
    // The points count again in the next part.
    let text = all_text(&world);
    assert!(text.contains("See MP\u{a0}2 and MP\u{a0}1."), "{text}");
}

#[test]
fn what_a_package_uses_is_checked() {
    let error = |uses: &str, lint: &str, components: &str, message: &str, hint: &str| {
        let found = compile(&with_uses(uses, lint, components), Target::Pdf);
        assert!(
            found.iter().any(|d| d.severity == Severity::Error
                && d.message.contains(message)
                && (hint.is_empty() || d.hints.iter().any(|h| h.contains(hint)))),
            "{message}: {found:?}"
        );
    };
    let exam = "exam = {}\n";
    let uses = "uses = [\"exam\"]";
    error(
        uses,
        POINTS,
        "",
        "it uses `exam`, which the project does not declare",
        "`exam = {}`",
    );
    let not_used = "`exam.part` is not an element of this package";
    error("", POINTS, exam, not_used, "uses = [\"exam\"]");
    // The counter's scope too, where the lint names only its own elements.
    error("", "element = \"point\"", exam, not_used, "");
    error(
        uses,
        "element = \"exam.nothing\"",
        exam,
        "component `exam` has no element `nothing`",
        "",
    );
    error(
        uses,
        &format!("{POINTS}\nreads = [\"tone\"]"),
        exam,
        "`exam.part` has no field `tone`",
        "",
    );
    error(
        "uses = [\"@school/house\"]",
        "element = \"point\"",
        exam,
        "a package cannot use itself",
        "",
    );
}

#[test]
fn a_wrong_name_in_a_counter_is_reported_where_it_is() {
    let world = with_uses("uses = [\"exam\"]", POINTS, "exam = {}\n");
    let lib = world.source("house/lib.fol").unwrap().text().to_owned();
    let mut world = world;
    world
        .set_source(
            "house/lib.fol",
            &lib.replace("scoped(exam.part)", "scoped(exam.prat)"),
        )
        .unwrap();
    let found = located(&world);
    assert!(
        found.iter().any(|(place, message)| place == "house/lib.fol"
            && message.contains("component `exam` has no element `prat`")),
        "{found:?}"
    );
}

/// A package may hold nothing but checks of a component's elements.
#[test]
fn a_package_without_elements_lints_those_it_uses() {
    let package = "[package]\nname = \"@school/house\"\nversion = \"1.0.0\"\n\
                   folio-component = \"1\"\nedition = \"2027\"\nuses = [\"exam\"]\n\n\
                   [lints.odd-marks]\nelement = \"exam.part\"\nfunction = \"check\"\n";
    let world = world_with(
        "exam = {}\n",
        &[
            ("house/folio-package.toml", package),
            (
                "house/lib.fol",
                "#let check(it) = if calc.odd(it.marks) { \"odd marks\" }\n",
            ),
            ("styles/main.fsty", ""),
            (
                "main.fol",
                "#exam.question[\n  #exam.part(marks: 3)[A.]\n  #exam.part(marks: 2)[B.]\n]\n",
            ),
        ],
    );
    let found = compile(&world, Target::Pdf);
    let lints: Vec<&str> = found
        .iter()
        .filter(|d| d.code.as_deref() == Some("house.odd-marks"))
        .map(|d| d.message.as_str())
        .collect();
    assert_eq!(lints, ["odd marks"], "{found:?}");
}

/// A project in `lang` with the package's word *Listen*, its furniture
/// function `mode` and the project's stylesheet `style`, after `house`, the
/// end of the package's own.
fn with_words(lang: &str, house: &str, style: &str) -> World {
    let package = format!(
        "{PACKAGE}\n[words.listen]\nen = \"Listen\"\npl = \"Słuchaj\"\n\n\
         [words.page]\nen = \"Sheet\"\npl = \"Arkusz\"\n\n\
         [furniture.mode]\nfunction = \"mode\"\n"
    );
    let lib = format!("{LIB}\n#let mode(page) = (\"Solo\", (text: page.lang, class: \"num\"))\n");
    let own = format!("{SHEET}\n{house}");
    let style = format!("{STYLE}{style}");
    world_in(
        lang,
        "",
        &[
            ("house/folio-package.toml", &package),
            ("house/lib.fol", &lib),
            ("house/house.fsty", &own),
            ("styles/main.fsty", &style),
        ],
    )
}

/// The furniture of the first page of `world`, which has no faults.
fn first_furniture(world: &World) -> String {
    assert_eq!(diagnostics(world), Vec::<String>::new());
    let pages = folio::pages(world, Target::Pdf, None).unwrap().unwrap();
    furniture_of(&pages.pages[0]).replace('\u{a0}', " ")
}

/// `word(..)` prints a word in the language of the text, alone, in an item
/// and in a piece beside a drawing (D-2127-1).
#[test]
fn furniture_prints_words_in_the_language_of_its_text() {
    let style = "page header start { content: word(listen) \"!\"; }\n\
                 page header end { content: piece(shape(circle((0.3, 0.3), 0.3)) \" \" word(listen), \
                 class: \"chip\"); }\n\
                 page footer { content: word(page) \" \" page-number(); }\n";
    let shown = first_furniture(&with_words("en", "", style));
    assert_eq!(shown.matches("Listen").count(), 2, "{shown}");
    assert!(
        shown.contains("Listen!") && shown.contains("page 1"),
        "{shown}"
    );
    let shown = first_furniture(&with_words("pl", "", style));
    assert_eq!(shown.matches("Słuchaj").count(), 2, "{shown}");
    assert!(
        shown.contains("Słuchaj!") && shown.contains("s. 1"),
        "{shown}"
    );
    // The language of the text, not only the project's: the document's, a
    // footer's own and a piece's own.
    let doc = format!("{style}doc {{ lang: \"pl\"; }}\n");
    let shown = first_furniture(&with_words("en", "", &doc));
    assert_eq!(shown.matches("Słuchaj").count(), 2, "{shown}");
    let own = format!(
        "{style}page footer {{ lang: \"pl\"; }}\npage header piece.chip {{ lang: \"pl\"; }}\n"
    );
    let shown = first_furniture(&with_words("en", "", &own));
    for text in ["Listen!", "Słuchaj", "s. 1"] {
        assert!(shown.contains(text), "{text}: {shown}");
    }
}

/// A component's stylesheet takes its own words first, a project's the
/// core's; `word(house.page)` names the component, and a token may hold a
/// word (D-2127-1).
#[test]
fn a_word_is_looked_up_by_the_stylesheet_that_writes_it() {
    let shown = first_furniture(&with_words(
        "en",
        "page footer { content: word(page); }\n",
        "",
    ));
    assert_eq!(shown, "Sheet");
    let shown = first_furniture(&with_words(
        "pl",
        "",
        "page footer { content: word(house.page); }\n",
    ));
    assert_eq!(shown, "Arkusz");
    let token = "$cue: word(listen);\npage footer { content: piece($cue, class: \"chip\"); }\n";
    assert_eq!(first_furniture(&with_words("pl", "", token)), "Słuchaj");
}

/// A blank page's words are in the document's language (D-2127-1).
#[test]
fn a_blank_page_prints_words() {
    let style = "doc { lang: \"pl\"; }\npage { page-count-multiple: 2; }\n\
                 page.blank { content: word(listen); }\n";
    let world = with_words("en", "", style);
    assert_eq!(diagnostics(&world), Vec::<String>::new());
    let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    assert_eq!(pages.pages.len(), 2);
    assert_eq!(furniture_of(&pages.pages[1]), "Słuchaj");
    // Unless the page has a language of its own.
    let own = format!("{style}page.blank {{ lang: \"en\"; }}\n");
    let pages = folio::pages(&with_words("en", "", &own), Target::Pdf, None);
    assert_eq!(furniture_of(&pages.unwrap().unwrap().pages[1]), "Listen");
}

/// A word given in the English of one region stands for English
/// (D-2127-1).
#[test]
fn a_word_of_regional_english_prints() {
    let package = format!("{PACKAGE}\n[words.listen]\nen-GB = \"Listen\"\n");
    let style = format!("{STYLE}page footer {{ content: word(listen); }}\n");
    for lang in ["en", "fr"] {
        let files = [
            ("house/folio-package.toml", package.as_str()),
            ("styles/main.fsty", style.as_str()),
        ];
        let world = world_in(lang, "", &files);
        let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
        assert_eq!(furniture_of(&pages.pages[0]), "Listen", "{lang}");
    }
}

/// A component's furniture function in a piece prints its text in the
/// piece's look, called by its name alone or its component's (D-2127-1).
#[test]
fn a_piece_holds_a_furniture_function() {
    for call in ["mode()", "house.mode()"] {
        let style = format!(
            "page footer {{ content: piece(shape(circle((0.3, 0.3), 0.3)) \" \" {call}, class: \"chip\"); }}\n"
        );
        let shown = first_furniture(&with_words("en", "", &style));
        assert_eq!(shown.trim(), "Solo en", "{call}");
    }
}

/// What is no word, and what a piece cannot hold, are errors that say so
/// (D-2127-1).
#[test]
fn wrong_words_and_pieces_are_errors() {
    for (content, message) in [
        ("word(lisen)", "no word `lisen`"),
        ("word(house.lisen)", "no word `lisen`"),
        (
            "word(hose.listen)",
            "no component in use has the namespace `hose`",
        ),
        ("word(exam.question)", "exam"),
        ("word()", "`word` takes one key"),
        ("word(\"listen\")", "`word` takes the key of a word"),
        ("piece(word(lisen))", "no word `lisen`"),
        ("piece(mode(1))", "`mode()` takes no arguments"),
        ("piece(page-number())", "`piece(..)` takes text"),
        ("piece(DRAFT)", "`piece(..)` takes text"),
    ] {
        let style = format!("page footer {{ content: {content}; }}\n");
        let found = diagnostics(&with_words("en", "", &style));
        assert!(
            found.len() == 1 && found[0].contains(message),
            "{content}: {found:?}"
        );
    }
}

/// Word writes a header's words as text, in a piece too, and leaves out a
/// function in a piece as it does one beside it (D-2127-1).
#[test]
fn word_files_hold_the_words() {
    let world = |style: &str| with_words("pl", "", style);
    let compiled = |world: &World| folio::compile(world, Target::Docx, None).unwrap();
    let words = compiled(&world(
        "page header { content: word(listen) \" \" piece(word(house.page), class: \"chip\"); }\n",
    ));
    let bytes = words.output.expect("a file").to_vec();
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut header = String::new();
    for i in 0..archive.len() {
        let mut file = archive.by_index(i).unwrap();
        if file.name().unwrap().contains("header") {
            std::io::Read::read_to_string(&mut file, &mut header).unwrap();
        }
    }
    assert!(
        header.contains("Słuchaj") && header.contains(">Arkusz<"),
        "{header}"
    );
    let left = compiled(&world("page header { content: piece(\"A \" mode()); }\n"));
    let said = |d: &Diagnostic| d.message.contains("Word leaves out the page furniture");
    assert!(left.diagnostics.iter().any(said), "{:?}", left.diagnostics);
}
