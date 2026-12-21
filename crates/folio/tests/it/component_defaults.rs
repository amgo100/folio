//! Component default stylesheets in the cascade (SPEC §3.2, §5.1, #337).

use ecow::EcoVec;
use folio::style::{NodeName, Styled, StyledNode};
use folio::{Name, Registry, Target, World};
use folio_component::{
    Abs, Body, Component, ComponentManifest, ComponentName, ContentKind, Declarations, ElementKind,
    ElementSchema, PropertyDecl, PropertyType, Value,
};

const MANIFEST: &str = r#"
[components]
exam = {}
plot = {}

[project]
entry = "main.fol"
edition = "2027"
compiler = "0.0.0"
styles = ["styles/main.fsty"]

[variants.exam]
targets = ["pdf"]

[variants.markscheme]
targets = ["pdf"]
"#;

fn name(text: &str) -> Name {
    Name::new(text).unwrap()
}

/// A component with an element `item` and a property `gap`, which another
/// component also has, and a default stylesheet.
struct Sheet {
    namespace: &'static str,
    stylesheet: &'static str,
}

impl Component for Sheet {
    fn manifest(&self) -> ComponentManifest {
        ComponentManifest::new(
            ComponentName::new(self.namespace).unwrap(),
            semver::Version::new(0, 0, 0),
            [Target::Pdf],
        )
    }

    fn declarations(&self) -> Declarations {
        let mut item = ElementSchema::new(name("item"), ElementKind::Block);
        item.body = Body::Content(ContentKind::Blocks);
        let mut declarations = Declarations::new();
        declarations.elements = EcoVec::from([item]);
        declarations.properties = EcoVec::from([PropertyDecl::new(
            name("gap"),
            PropertyType::Length,
            Value::Length(Abs::zero()),
        )]);
        declarations.stylesheet = Some(self.stylesheet.into());
        declarations
    }
}

/// A world with the components `exam` and `plot`, whose default sheets
/// are given, and a project stylesheet.
fn project(exam: &'static str, plot: &'static str, project: &str) -> World {
    let mut registry = Registry::new();
    registry
        .register(Sheet {
            namespace: "exam",
            stylesheet: exam,
        })
        .unwrap();
    registry
        .register(Sheet {
            namespace: "plot",
            stylesheet: plot,
        })
        .unwrap();
    let mut world = World::builder()
        .components(registry)
        .build(MANIFEST, None)
        .unwrap();
    world
        .set_source("main.fol", "#exam.item[A]\n\n#plot.item[B]\n\nText.\n")
        .unwrap();
    world.set_source("styles/main.fsty", project).unwrap();
    world
}

/// The styles of a build, which must have no errors.
#[track_caller]
fn styles(world: &World, variant: &str) -> Styled {
    let variant = name(variant);
    let compiled = folio::compile(world, Target::Pdf, Some(&variant)).unwrap();
    assert!(!compiled.has_errors(), "{:?}", compiled.diagnostics);
    folio::styles(world, Target::Pdf, Some(&variant))
        .unwrap()
        .unwrap()
}

#[track_caller]
fn first<'a>(styled: &'a Styled, element: &str) -> &'a StyledNode {
    styled
        .nodes()
        .into_iter()
        .find(|n| match &n.name {
            NodeName::Element(qualified) => qualified.to_string() == element,
            _ => false,
        })
        .unwrap_or_else(|| panic!("no `{element}`"))
}

fn get(styled: &Styled, element: &str, property: &str) -> Value {
    let node = first(styled, element);
    styled.value(node, property).cloned().unwrap_or(Value::None)
}

fn pt(value: f64) -> Value {
    Value::Length(Abs::pt(value))
}

#[test]
fn a_component_sheet_styles_its_own_elements() {
    // Both components have `item` and `gap`, and no lockfile binds them, so
    // the project could not write them unqualified; each sheet resolves
    // them to its own.
    let world = project(
        "item { gap: 3pt; indent: 3pt; }\n",
        "item { gap: 4pt; }\n",
        "",
    );
    let styled = styles(&world, "exam");
    assert_eq!(get(&styled, "exam.item", "exam.gap"), pt(3.0));
    assert_eq!(get(&styled, "exam.item", "indent"), pt(3.0));
    assert_eq!(get(&styled, "plot.item", "plot.gap"), pt(4.0));
    assert_ne!(get(&styled, "plot.item", "indent"), pt(3.0));
}

#[test]
fn a_component_sheet_ranks_above_the_base_and_below_the_project() {
    // Above the base sheet: the component restyles a built-in element.
    let world = project("paragraph { indent: 4pt; }\n", "", "");
    let styled = styles(&world, "exam");
    assert_eq!(get(&styled, "paragraph", "indent"), pt(4.0));

    // Below the project, whatever the specificity.
    let world = project(
        "item:first { space-after: 8pt; indent: 3pt; }\n",
        "",
        "exam.item { space-after: 2pt; }\n",
    );
    let styled = styles(&world, "exam");
    assert_eq!(get(&styled, "exam.item", "space-after"), pt(2.0));
    assert_eq!(get(&styled, "exam.item", "indent"), pt(3.0));
}

#[test]
fn variant_blocks_in_a_component_sheet_keep_its_origin() {
    const EXAM: &str = "@variant markscheme { item { space-before: 6pt; } }\n";
    let world = project(EXAM, "", "");
    assert_eq!(
        get(&styles(&world, "markscheme"), "exam.item", "space-before"),
        pt(6.0)
    );
    assert_ne!(
        get(&styles(&world, "exam"), "exam.item", "space-before"),
        pt(6.0)
    );

    // The project's plain rule still wins over the component's block.
    let world = project(EXAM, "", "exam.item { space-before: 1pt; }\n");
    assert_eq!(
        get(&styles(&world, "markscheme"), "exam.item", "space-before"),
        pt(1.0)
    );
}

#[test]
fn a_project_token_rethemes_a_component_sheet() {
    const EXAM: &str = "$gap: 5pt;\nitem { exam.gap: $gap; }\n";
    let world = project(EXAM, "", "");
    assert_eq!(
        get(&styles(&world, "exam"), "exam.item", "exam.gap"),
        pt(5.0)
    );
    let world = project(EXAM, "", "$gap: 6pt;\n");
    assert_eq!(
        get(&styles(&world, "exam"), "exam.item", "exam.gap"),
        pt(6.0)
    );
}

/// Two components' sheets that define the same token keep their own
/// values: inside a component's sheet, `$gap` is the project's definition
/// if it has one, else the component's own; another component's never
/// reaches it (SPEC §5.1, D-385-1, #385).
#[test]
fn component_tokens_of_the_same_name_do_not_clash() {
    const EXAM: &str = "$gap: 4pt;\nitem { space-before: $gap; }\n";
    const PLOT: &str = "$gap: 20pt;\nitem { space-before: $gap; }\n";
    // `plot` is registered after `exam`: its `$gap` used to win in both.
    let world = project(EXAM, PLOT, "");
    let styled = styles(&world, "exam");
    assert_eq!(get(&styled, "exam.item", "space-before"), pt(4.0));
    assert_eq!(get(&styled, "plot.item", "space-before"), pt(20.0));
    // The project re-themes both by the plain name.
    let world = project(EXAM, PLOT, "$gap: 7pt;\n");
    let styled = styles(&world, "exam");
    assert_eq!(get(&styled, "exam.item", "space-before"), pt(7.0));
    assert_eq!(get(&styled, "plot.item", "space-before"), pt(7.0));
    // A component that does not define `$gap` does not see another's.
    let world = project(EXAM, "item { space-before: $gap; }\n", "");
    let variant = name("exam");
    let compiled = folio::compile(&world, Target::Pdf, Some(&variant)).unwrap();
    assert!(
        compiled
            .diagnostics
            .iter()
            .any(|d| d.message.contains("unknown token `$gap`")),
        "{:?}",
        compiled.diagnostics
    );
    // Cycles are found as each sheet sees its names: `exam`'s `$a` is
    // `$b`, its own 1pt, though `plot`'s `$b` names `$a`.
    let world = project(
        "$a: $b;\n$b: 1pt;\nitem { space-before: $a; }\n",
        "$b: $a;\n",
        "",
    );
    assert_eq!(
        get(&styles(&world, "exam"), "exam.item", "space-before"),
        pt(1.0)
    );
    // A cycle among a component's own definitions is reported, though
    // another component defines both names.
    let world = project("$a: $b;\n$b: $a;\n", "$a: 1pt;\n$b: 2pt;\n", "");
    let compiled = folio::compile(&world, Target::Pdf, Some(&variant)).unwrap();
    assert!(
        compiled
            .diagnostics
            .iter()
            .any(|d| d.message.contains("defined in terms of itself")),
        "{:?}",
        compiled.diagnostics
    );
    // The project's own stylesheets see a component's definition, as
    // before: the build's definition of the name.
    let world = project(EXAM, "", "paragraph { indent: $gap; }\n");
    assert_eq!(get(&styles(&world, "exam"), "paragraph", "indent"), pt(4.0));
}

#[test]
fn a_component_sheet_cannot_import() {
    let world = project("@import \"x.fsty\";\n", "", "");
    let compiled = folio::compile(&world, Target::Pdf, Some(&name("exam"))).unwrap();
    assert!(
        compiled
            .diagnostics
            .iter()
            .any(|d| d.message.contains("cannot import")),
        "{:?}",
        compiled.diagnostics
    );
}

/// The conformance check of a component's default stylesheet (SPEC §3.2,
/// §3.5, #386): the errors a build reports about it, in a project that
/// uses the component and has no stylesheet of its own. It lives here, not
/// in `folio-component`'s suite, because only the compiler's cascade
/// compiles a sheet's rules, and `folio-component` may not depend on it.
fn sheet_errors(exam: &'static str) -> Vec<folio::Diagnostic> {
    let world = project(exam, "", "");
    let compiled = folio::compile(&world, Target::Pdf, Some(&name("exam"))).unwrap();
    compiled
        .diagnostics
        .into_iter()
        .filter(|d| d.severity == folio::Severity::Error)
        .collect()
}

/// Errors in the rules of a component's default stylesheet name the
/// component and the place in the sheet, as the host's own do, since the
/// sheet is in no file of the project; the conformance check fails a
/// component with such an error (#386).
#[test]
fn errors_in_a_component_sheet_name_the_component() {
    assert!(sheet_errors("item { space-before: 2pt; }\n").is_empty());
    let sheet = "item { colr: red; }\nitem { space-before: red; }\n";
    let errors = sheet_errors(sheet);
    let messages: Vec<&str> = errors.iter().map(|d| d.message.as_str()).collect();
    let at = |text: &str| {
        let start = sheet.find(text).unwrap();
        format!("bytes {start}..{}", start + text.len())
    };
    // An unknown property, at its name.
    assert!(
        messages
            .iter()
            .any(|m| m.starts_with("component `exam`: default stylesheet, ")
                && m.contains(&at("colr"))
                && m.contains("unknown property `colr`")),
        "{messages:?}"
    );
    // A value of the wrong type, at its declaration.
    assert!(
        messages
            .iter()
            .any(|m| m.starts_with("component `exam`: default stylesheet, ")
                && m.contains("wrong value for `space-before`")),
        "{messages:?}"
    );
    assert!(
        errors
            .iter()
            .all(|d| d.hints.iter().any(|h| h.contains("the component `exam`"))),
        "{errors:?}"
    );
}

/// The first-party components pass the conformance check of their
/// default stylesheets: a project that uses them, with no stylesheet of
/// its own, builds without errors (#386).
#[test]
fn first_party_component_sheets_conform() {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("main.fol", "Text.\n").unwrap();
    world.set_source("styles/main.fsty", "").unwrap();
    let compiled = folio::compile(&world, Target::Pdf, Some(&name("exam"))).unwrap();
    let errors: Vec<_> = compiled
        .diagnostics
        .iter()
        .filter(|d| d.severity == folio::Severity::Error)
        .collect();
    assert!(errors.is_empty(), "{errors:?}");
}

/// Errors in a token a component's sheet defines name the component too.
#[test]
fn errors_in_a_component_token_name_the_component() {
    let sheet = "$gap: 2pt + red;\nitem { space-before: $gap; }\n";
    let errors = sheet_errors(sheet);
    assert!(
        errors.iter().any(|d| d
            .message
            .starts_with("component `exam`: default stylesheet, bytes ")),
        "{errors:?}"
    );
}

/// A component with questions and parts, and the lint that a question's
/// marks are the sum of its parts' (SPEC §13.1).
struct Marks;

impl Component for Marks {
    fn manifest(&self) -> ComponentManifest {
        ComponentManifest::new(
            ComponentName::new("exam").unwrap(),
            semver::Version::new(0, 0, 0),
            [Target::Pdf],
        )
    }

    fn declarations(&self) -> Declarations {
        let element = |n: &str| {
            let mut schema = ElementSchema::new(name(n), ElementKind::Block);
            schema.fields = EcoVec::from([folio_component::FieldDecl::required(
                name("marks"),
                folio_component::FieldType::Int,
            )]);
            schema.body = Body::Content(ContentKind::Blocks);
            schema
        };
        let mut declarations = Declarations::new();
        declarations.elements = EcoVec::from([element("question"), element("part")]);
        declarations
    }

    fn lint(
        &self,
        view: &folio_component::InstanceTree,
    ) -> EcoVec<folio_component::LintDiagnostic> {
        let marks = |i: &folio_component::Instance| match i.field("marks") {
            Some(Value::Int(m)) => *m,
            _ => 0,
        };
        let mut out = EcoVec::new();
        for question in view.iter().filter(|i| i.name.name.as_str() == "question") {
            let parts: Vec<_> = question.children().collect();
            let sum: i64 = parts.iter().map(|p| marks(p)).sum();
            if !parts.is_empty() && sum != marks(question) {
                let mut found = folio_component::LintDiagnostic::warning(
                    name("marks-sum"),
                    question.location,
                    format!(
                        "the question has {} marks, but its parts have {sum}",
                        marks(question)
                    ),
                )
                .with_hint(format!("set `marks: {sum}`"));
                for part in parts {
                    found = found.with_related(part.location, "a part");
                }
                out.push(found);
            }
        }
        out
    }
}

#[test]
fn component_lints_report_at_their_instances() {
    const MAIN: &str = "#exam.question(marks: 5)[\n  #exam.part(marks: 2)[A]\n  #exam.part(marks: 2)[B]\n]\n\n\
                        #exam.question(marks: 3)[\n  #exam.part(marks: 3)[C]\n]\n";
    let mut registry = Registry::new();
    registry.register(Marks).unwrap();
    let mut world = World::builder()
        .components(registry)
        .build(MANIFEST, None)
        .unwrap();
    world.set_source("main.fol", MAIN).unwrap();
    world.set_source("styles/main.fsty", "").unwrap();

    let compiled = folio::compile(&world, Target::Pdf, Some(&name("exam"))).unwrap();
    let found: Vec<_> = compiled
        .diagnostics
        .iter()
        .filter(|d| d.code.as_deref() == Some("exam.marks-sum"))
        .collect();
    assert_eq!(found.len(), 1, "{:?}", compiled.diagnostics);
    let found = found[0];
    assert_eq!(found.severity, folio::Severity::Warning);
    assert_eq!(
        found.message,
        "the question has 5 marks, but its parts have 4"
    );
    assert_eq!(found.hints.as_slice(), ["set `marks: 4`"]);
    let text = |span| {
        let location = folio::diag::locate(&world, span).expect("a span in main.fol");
        MAIN[location.bytes].to_string()
    };
    assert!(
        text(found.span).starts_with("exam.question(marks: 5)"),
        "{}",
        text(found.span)
    );
    // The second question's parts add up; the lint found nothing there.
    let related: Vec<_> = found.related.iter().map(|r| text(r.span)).collect();
    assert_eq!(related.len(), 2);
    assert!(
        related[0].starts_with("exam.part(marks: 2)[A]"),
        "{related:?}"
    );
}

#[test]
fn a_component_sheet_may_name_variants_the_project_lacks() {
    // `handout` is not declared: the block does not match, and the
    // project, which cannot change the component's sheet, sees no error.
    let world = project("@variant handout { item { indent: 9pt; } }\n", "", "");
    let styled = styles(&world, "exam");
    assert_ne!(get(&styled, "exam.item", "indent"), pt(9.0));
}

/// A component with a block element `header`, the name of a part the
/// base stylesheet styles.
struct Header(&'static str);

impl Component for Header {
    fn manifest(&self) -> ComponentManifest {
        ComponentManifest::new(
            ComponentName::new(self.0).unwrap(),
            semver::Version::new(0, 0, 0),
            [Target::Pdf],
        )
    }

    fn declarations(&self) -> Declarations {
        let mut header = ElementSchema::new(name("header"), ElementKind::Block);
        header.body = Body::Content(ContentKind::Blocks);
        let mut declarations = Declarations::new();
        declarations.elements = EcoVec::from([header]);
        declarations
    }
}

fn headers(namespaces: &[&'static str]) -> (World, Styled, Vec<String>) {
    let mut registry = Registry::new();
    for namespace in namespaces {
        registry.register(Header(namespace)).unwrap();
    }
    let mut world = World::builder()
        .components(registry)
        .build(MANIFEST, None)
        .unwrap();
    world
        .set_source("main.fol", &format!("#{}.header[A]\n", namespaces[0]))
        .unwrap();
    world.set_source("styles/main.fsty", "").unwrap();
    let variant = name("exam");
    let compiled = folio::compile(&world, Target::Pdf, Some(&variant)).unwrap();
    assert!(!compiled.has_errors(), "{:?}", compiled.diagnostics);
    let warnings = compiled
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        .collect();
    let styled = folio::styles(&world, Target::Pdf, Some(&variant))
        .unwrap()
        .unwrap();
    (world, styled, warnings)
}

/// A name the base stylesheet uses for a part resolves through the
/// components in use first, as in any stylesheet: a component's element
/// `header` takes the base sheet's `header` rule, and when two components
/// declare one the rule is ignored with a warning (#438).
#[test]
fn base_part_names_resolve_through_components() {
    let (_world, styled, _) = headers(&["exam"]);
    let Value::Length(size) = get(&styled, "exam.header", "font-size") else {
        panic!("a font size");
    };
    assert_eq!(
        get(&styled, "exam.header", "space-after"),
        Value::Length(size * 0.4)
    );

    let (_world, styled, warnings) = headers(&["exam", "plot"]);
    assert_eq!(get(&styled, "exam.header", "space-after"), pt(0.0));
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("header") && w.contains("the rule is ignored")),
        "{warnings:?}"
    );
}

/// Every first-party component's default stylesheet is compiled ahead of
/// time (#438) and handed to the core (#1558): `folio-core`'s test
/// `component_rules` compiles the sheets of the same components into
/// `first_party_sheets.rs`, and has to be blessed when one changes or a
/// component is added to the first-party ones.
#[test]
fn first_party_sheets_are_precompiled() {
    let registry = folio::WorldBuilder::first_party();
    for component in registry.components() {
        if let Some(text) = &component.declarations.stylesheet {
            assert!(
                folio::style::is_precompiled(component.name().as_str(), text),
                "the default sheet of `{}` is not compiled ahead of time: add the component \
                 to folio-core's tests/it/component_rules.rs and run it with FOLIO_BLESS=1",
                component.name()
            );
        }
    }
}

/// A component with an element `item` and one render template for it,
/// named if `name` is.
struct Templated {
    name: Option<&'static str>,
    parts: &'static str,
}

impl Component for Templated {
    fn manifest(&self) -> ComponentManifest {
        ComponentManifest::new(
            ComponentName::new("exam").unwrap(),
            semver::Version::new(0, 0, 0),
            [Target::Pdf],
        )
    }

    fn declarations(&self) -> Declarations {
        let mut item = ElementSchema::new(name("item"), ElementKind::Block);
        item.body = Body::Content(ContentKind::Blocks);
        let mut declarations = Declarations::new();
        declarations.elements = EcoVec::from([item]);
        let decl = match self.name {
            Some(n) => folio_component::TemplateDecl::named(name("item"), name(n), self.parts),
            None => folio_component::TemplateDecl::new(name("item"), self.parts),
        };
        declarations.templates = EcoVec::from([decl]);
        declarations
    }
}

/// Errors in a `render` block of a component's default stylesheet, and
/// in a component's own render templates, name the component and the
/// place, as other errors in a component's text do (#777).
#[test]
fn errors_in_component_templates_name_the_component() {
    // A `render` block in the default stylesheet: bytes in the sheet.
    let sheet = "render item { body: slot(nope); }\n";
    let errors = sheet_errors(sheet);
    assert!(
        errors.iter().any(|d| d
            .message
            .starts_with("component `exam`: default stylesheet, bytes ")
            && d.message.contains("nope")),
        "{errors:?}"
    );

    // A template the component declares: bytes in its declared parts.
    // A named template names itself.
    let mut registry = Registry::new();
    registry
        .register(Templated {
            name: Some("short"),
            parts: "body: slot(nope);",
        })
        .unwrap();
    let mut world = World::builder()
        .components(registry)
        .build(MANIFEST, None)
        .unwrap();
    world.set_source("main.fol", "#exam.item[A]\n").unwrap();
    world.set_source("styles/main.fsty", "").unwrap();
    let named = folio::compile(&world, Target::Pdf, Some(&name("exam")))
        .unwrap()
        .diagnostics;
    assert!(
        named.iter().any(|d| d
            .message
            .starts_with("component `exam`: template for `item` as `short`, bytes ")),
        "{named:?}"
    );

    let parts = "body: slot(nope);";
    let mut registry = Registry::new();
    registry.register(Templated { name: None, parts }).unwrap();
    let mut world = World::builder()
        .components(registry)
        .build(MANIFEST, None)
        .unwrap();
    world.set_source("main.fol", "#exam.item[A]\n").unwrap();
    world.set_source("styles/main.fsty", "").unwrap();
    let compiled = folio::compile(&world, Target::Pdf, Some(&name("exam"))).unwrap();
    let error = compiled
        .diagnostics
        .iter()
        .find(|d| {
            d.message
                .starts_with("component `exam`: template for `item`")
        })
        .unwrap_or_else(|| panic!("{:?}", compiled.diagnostics));
    let bytes = error
        .message
        .split_once(", bytes ")
        .and_then(|(_, rest)| rest.split_once(" of its parts"))
        .map(|(range, _)| range.to_string())
        .unwrap_or_else(|| panic!("{}", error.message));
    let (start, end) = bytes.split_once("..").unwrap();
    let text = &parts[start.parse::<usize>().unwrap()..end.parse::<usize>().unwrap()];
    assert!(text.contains("nope"), "{bytes} is `{text}` in `{parts}`");
    assert!(
        error
            .hints
            .iter()
            .any(|h| h.contains("templates of the component `exam`")),
        "{error:?}"
    );
}

/// A `trailer` a component's default sheet declares is that sheet's text:
/// its errors name the component and the place, and its tokens are the
/// component's own (#784, D-385-1).
#[test]
fn a_component_trailer_is_its_sheets() {
    let sheet = "item { trailer: slot(nope); }\n";
    let errors = sheet_errors(sheet);
    assert!(
        errors.iter().any(|d| d
            .message
            .starts_with("component `exam`: default stylesheet, bytes ")
            && d.message.contains("nope")),
        "{errors:?}"
    );

    // `plot`, registered later, defines `$mark` too: `exam`'s trailer
    // reads its own.
    let world = project(
        "$mark: \"EXAM\";\nitem { trailer: text($mark); }\n",
        "$mark: \"PLOT\";\n",
        "",
    );
    let text: Vec<String> = folio::text(&world, Target::Pdf, Some(&name("exam")))
        .unwrap()
        .unwrap()
        .paragraphs
        .iter()
        .map(|p| p.shaped.text().to_string())
        .collect();
    assert!(text.iter().any(|p| p.contains("EXAM")), "{text:?}");
    assert!(!text.iter().any(|p| p.contains("PLOT")), "{text:?}");
}

/// A token a project's rule sets for a subtree changes only the uses that
/// mean the definition it sets: a component's sheet that defines the name
/// for itself, where no stylesheet of the project does, keeps its own
/// (D-385-1, D-1636-1).
#[test]
fn a_set_token_keeps_to_the_definition_it_sets() {
    let world = project(
        "$gap: 2pt;\nitem { space-before: $gap; }\n",
        "$gap: 3pt;\nitem { space-before: $gap; }\n",
        "doc { $gap: 9pt; }\n",
    );
    let styled = styles(&world, "exam");
    let space = |element: &str| {
        styled
            .value(first(&styled, element), "space-before")
            .cloned()
    };
    let pt = |v: f64| Some(Value::Length(Abs::pt(v)));
    // The project defines no `$gap`: its rule sets the definition the name
    // stands for in its stylesheet, `plot`'s, registered later, which wins.
    assert_eq!((space("exam.item"), space("plot.item")), (pt(2.0), pt(9.0)));
}
