//! Editing styles from the style panel and the master editor (SPEC §5.4,
//! §5.5, §12.4, #152): rule edits that keep the stylesheet as written,
//! formatting one element by the project's mode, promotion from the UI,
//! and page and slide masters.

use folio::explain::{self, PropertySource};
use folio::promote::PromoteTo;
use folio::style::{Computed, NodeName, StyledNode};
use folio::style_edit::{
    self, ElementFormatting, MasterTarget, PageMasterName, RuleKind, RuleRef, StyleChange,
    StyleEditError,
};
use folio::{Name, Target, World};

const MANIFEST: &str = "[components]\nexam = {}\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n\n\
                        [formatting]\noverrides-sheet = \"styles/overrides.fsty\"\n\n\
                        [variants.exam]\ntargets = [\"pdf\"]\n";

const SHEET: &str = "// The house style.\n\
                     heading {\n  font-size: 14pt; // large\n  color: rgb(\"1f5fa8\");\n}\n\n\
                     figure { space-before: 6pt; }\n\n\
                     .wide {}\n\n\
                     @variant exam {\n  figure {\n    space-after: 3pt;\n  }\n}\n\n\
                     page {\n  page-size: A4;\n}\n\n\
                     page footer {\n  content: page-number();\n}\n";

const OVERRIDES: &str = "#{fig:a} {\n  space-before: 14pt;\n}\n";

const MAIN: &str = "= Forces\n\n\
                    #figure(class: \"wide\", override: (space-after: 20pt, padding: 2pt))[A] <fig:a>\n\n\
                    #figure[B]\n\n\
                    Some *strong* text.\n";

fn world_with(manifest: &str) -> World {
    let mut world = World::new(manifest).unwrap();
    world.set_source("styles/main.fsty", SHEET).unwrap();
    world
        .set_source("styles/overrides.fsty", OVERRIDES)
        .unwrap();
    world.set_source("main.fol", MAIN).unwrap();
    world
}

fn world() -> World {
    world_with(MANIFEST)
}

fn strict(overrides: bool) -> World {
    let manifest = if overrides {
        MANIFEST.replace("[formatting]\n", "[formatting]\nmode = \"strict\"\n")
    } else {
        MANIFEST.replace(
            "[formatting]\noverrides-sheet = \"styles/overrides.fsty\"\n",
            "[formatting]\nmode = \"strict\"\n",
        )
    };
    world_with(&manifest)
}

fn exam() -> Name {
    Name::new("exam").unwrap()
}

/// The texts of the files after a change, as an editor makes it.
fn apply(world: &mut World, change: &StyleChange) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for file in &change.files {
        let mut text = world.source(&file.path).unwrap().text().to_owned();
        text.replace_range(file.range.clone(), &file.text);
        world.set_source(&file.path, &text).unwrap();
        out.push((file.path.to_string(), text));
    }
    out
}

fn sheet(world: &World) -> String {
    world.source("styles/main.fsty").unwrap().text().to_owned()
}

/// The rules of a stylesheet, those in overlays and the page's parts
/// included, with their declarations and the bytes of their values.
#[test]
fn rules_are_listed_with_their_declarations() {
    let world = world();
    assert_eq!(
        style_edit::stylesheets(&world),
        ["styles/main.fsty", "styles/overrides.fsty"]
    );
    let rules = style_edit::rules(&world, "styles/main.fsty").unwrap();
    let selectors: Vec<&str> = rules.iter().map(|r| r.selector.as_str()).collect();
    assert_eq!(
        selectors,
        [
            "heading",
            "figure",
            ".wide",
            "figure",
            "page",
            "page footer"
        ]
    );
    assert_eq!(rules[3].scopes, ["variant exam"]);
    let heading = &rules[0];
    assert_eq!(heading.declarations.len(), 2);
    assert_eq!(heading.declarations[0].property, "font-size");
    assert_eq!(heading.declarations[0].value, "14pt");
    assert_eq!(
        &SHEET[heading.declarations[1].value_range.clone()],
        "rgb(\"1f5fa8\")"
    );
    assert!(matches!(
        style_edit::rules(&world, "main.fol"),
        Err(StyleEditError::NoSheet(_))
    ));
}

/// A value is replaced where it is written, keeping the comment after
/// it; a new declaration goes after the last at its indentation, or
/// inside the braces of a one-line rule; a removal takes its line.
#[test]
fn declarations_are_edited_in_place() {
    let mut world = world();
    let rules = style_edit::rules(&world, "styles/main.fsty").unwrap();
    let at = |i: usize| RuleRef::At {
        path: "styles/main.fsty".into(),
        start: rules[i].range.start,
    };

    let change = style_edit::set_declaration(&world, &at(0), "font-size", Some("16pt")).unwrap();
    assert_eq!(change.files.len(), 1);
    assert_eq!(change.files[0].text, "6");
    apply(&mut world, &change);
    assert!(sheet(&world).contains("  font-size: 16pt; // large\n"));

    let change = style_edit::set_declaration(&world, &at(0), "font-weight", Some("bold")).unwrap();
    apply(&mut world, &change);
    assert!(
        sheet(&world).contains("  color: rgb(\"1f5fa8\");\n  font-weight: bold;\n}"),
        "{}",
        sheet(&world)
    );

    let rules = style_edit::rules(&world, "styles/main.fsty").unwrap();
    let figure = RuleRef::At {
        path: "styles/main.fsty".into(),
        start: rules[1].range.start,
    };
    let change = style_edit::set_declaration(&world, &figure, "space-after", Some("4pt")).unwrap();
    apply(&mut world, &change);
    assert!(sheet(&world).contains("figure { space-before: 6pt; space-after: 4pt; }"));

    let rules = style_edit::rules(&world, "styles/main.fsty").unwrap();
    let wide = RuleRef::At {
        path: "styles/main.fsty".into(),
        start: rules[2].range.start,
    };
    let change = style_edit::set_declaration(&world, &wide, "width", Some("100%")).unwrap();
    apply(&mut world, &change);
    assert!(
        sheet(&world).contains(".wide { width: 100%; }"),
        "{}",
        sheet(&world)
    );

    let rules = style_edit::rules(&world, "styles/main.fsty").unwrap();
    let heading = RuleRef::At {
        path: "styles/main.fsty".into(),
        start: rules[0].range.start,
    };
    let change = style_edit::set_declaration(&world, &heading, "color", None).unwrap();
    apply(&mut world, &change);
    assert!(
        sheet(&world).contains("heading {\n  font-size: 16pt; // large\n  font-weight: bold;\n}"),
        "{}",
        sheet(&world)
    );
    // Removing what the rule does not declare changes nothing.
    let change = style_edit::set_declaration(&world, &heading, "color", None).unwrap();
    assert!(change.is_empty());
}

/// A rule for a new selector goes at the end of the sheet in the
/// canonical layout, inside its overlays; one that exists is edited.
/// A formatted sheet stays formatted.
#[test]
fn new_rules_are_appended_formatted() {
    let mut world = world();
    let formatted = folio_syntax::fmt::format_stylesheet(SHEET).unwrap();
    world.set_source("styles/main.fsty", &formatted).unwrap();
    let new = |selector: &str, scopes: &[&str]| RuleRef::New {
        path: "styles/main.fsty".into(),
        selector: selector.into(),
        scopes: scopes.iter().map(|&s| s.into()).collect(),
    };
    let change =
        style_edit::set_declaration(&world, &new("figure.wide", &[]), "width", Some("100%"))
            .unwrap();
    apply(&mut world, &change);
    assert!(sheet(&world).ends_with("\n\nfigure.wide {\n  width: 100%;\n}\n"));
    let change = style_edit::set_declaration(
        &world,
        &new("answer", &["variant exam"]),
        "display",
        Some("none"),
    )
    .unwrap();
    apply(&mut world, &change);
    assert!(
        sheet(&world).ends_with("@variant exam {\n  answer {\n    display: none;\n  }\n}\n"),
        "{}",
        sheet(&world)
    );
    // The same selector again edits the rule.
    let change =
        style_edit::set_declaration(&world, &new("figure.wide", &[]), "width", Some("90%"))
            .unwrap();
    assert_eq!(change.files[0].text, "9");
    apply(&mut world, &change);
    let text = sheet(&world);
    assert_eq!(folio_syntax::fmt::format_stylesheet(&text).unwrap(), text);
}

/// Unknown properties, values that would end the declaration or not read
/// as one, and selectors that do not read are refused.
#[test]
fn bad_edits_are_refused() {
    let world = world();
    let heading = RuleRef::New {
        path: "styles/main.fsty".into(),
        selector: "heading".into(),
        scopes: Vec::new(),
    };
    assert!(matches!(
        style_edit::set_declaration(&world, &heading, "font-sise", Some("12pt")),
        Err(StyleEditError::UnknownProperty(_))
    ));
    for value in ["12pt; color: red", "}", "(", ""] {
        assert!(
            matches!(
                style_edit::set_declaration(&world, &heading, "font-size", Some(value)),
                Err(StyleEditError::BadValue(_))
            ),
            "{value}"
        );
    }
    let bad = RuleRef::New {
        path: "styles/main.fsty".into(),
        selector: "heading {".into(),
        scopes: Vec::new(),
    };
    assert!(matches!(
        style_edit::set_declaration(&world, &bad, "font-size", Some("12pt")),
        Err(StyleEditError::BadSelector(_))
    ));
    let missing = RuleRef::At {
        path: "styles/main.fsty".into(),
        start: 3,
    };
    assert!(matches!(
        style_edit::set_declaration(&world, &missing, "font-size", Some("12pt")),
        Err(StyleEditError::NoRule(3))
    ));
}

/// Done when (#152): changing a heading's look from the style panel edits
/// the stylesheet, and the heading's computed style follows from that
/// rule.
#[test]
fn a_heading_is_restyled_through_its_rule() {
    let mut world = world();
    let at = MAIN.find("Forces").unwrap();
    let style = style_edit::element_style(&world, Target::Pdf, Some(&exam()), "main.fol", at..at)
        .unwrap()
        .expect("the heading");
    assert_eq!(style.name.to_string(), "heading");
    assert!(!style.call);
    assert_eq!(style.formatting, ElementFormatting::Overrides);
    let rule = style
        .rules
        .iter()
        .find(|r| r.selector == "heading")
        .expect("the heading rule");
    assert_eq!(
        style.suggestions[0],
        RuleRef::New {
            path: "styles/main.fsty".into(),
            selector: "heading".into(),
            scopes: Vec::new(),
        }
    );
    let at_rule = RuleRef::At {
        path: rule.path.clone(),
        start: rule.range.start,
    };
    let change = style_edit::set_declaration(&world, &at_rule, "font-size", Some("20pt")).unwrap();
    let written = apply(&mut world, &change);
    assert_eq!(written.len(), 1);
    assert_eq!(written[0].0, "styles/main.fsty");
    assert_eq!(world.source("main.fol").unwrap().text(), MAIN);

    // The heading's computed size is the rule's.
    let styled = folio::styles(&world, Target::Pdf, Some(&exam()))
        .unwrap()
        .unwrap();
    fn heading(node: &StyledNode) -> Option<&StyledNode> {
        if matches!(&node.name, NodeName::Element(n) if n.to_string() == "heading") {
            return Some(node);
        }
        node.children.iter().find_map(heading)
    }
    let node = heading(&styled.root).expect("the heading");
    let explanation = explain::explain(&world, Target::Pdf, Some(&exam()), node.location)
        .unwrap()
        .unwrap();
    let props = &explanation.properties;
    let size = explanation
        .entries
        .iter()
        .find(|e| props.get(e.property).name.to_string() == "font-size")
        .unwrap();
    assert_eq!(size.source, PropertySource::Declared);
    let Computed::Value(value) = &size.value else {
        unreachable!("a value")
    };
    assert_eq!(explain::value_text(value), "20pt");
}

/// An element's rules come from the project's sheets, weakest first, the
/// overrides sheet's id rule last; its suggestions name its element, its
/// classes and its label.
#[test]
fn a_figures_rules_are_found() {
    let world = world();
    let at = MAIN.find("#figure(class").unwrap() + 2;
    let style = style_edit::element_style(&world, Target::Pdf, Some(&exam()), "main.fol", at..at)
        .unwrap()
        .expect("the figure");
    assert_eq!(style.label.as_deref(), Some("fig:a"));
    assert_eq!(style.classes, ["wide"]);
    assert!(style.call);
    let selectors: Vec<&str> = style.rules.iter().map(|r| r.selector.as_str()).collect();
    assert_eq!(selectors, ["figure", "figure", "#{fig:a}"]);
    assert_eq!(style.rules[1].scopes, ["variant exam"]);
    let suggested: Vec<String> = style
        .suggestions
        .iter()
        .map(|s| match s {
            RuleRef::New { selector, .. } => selector.to_string(),
            RuleRef::At { .. } => unreachable!(),
        })
        .collect();
    assert_eq!(suggested, ["figure", "figure.wide", "#{fig:a}"]);
}

/// In local mode, formatting one element writes a tracked override on
/// its call, as content writes values; a markup element has no call.
#[test]
fn local_mode_writes_overrides() {
    let mut world = world();
    let at = MAIN.find("#figure(class").unwrap() + 2;
    let format = |world: &World, prop: &str, value: Option<&str>| {
        style_edit::format_element(world, Target::Pdf, None, "main.fol", at..at, prop, value)
    };
    let change = format(&world, "space-after", Some("24pt")).unwrap();
    apply(&mut world, &change);
    let change = format(&world, "color", Some("$accent")).unwrap();
    apply(&mut world, &change);
    let change = format(&world, "font-weight", Some("bold")).unwrap();
    apply(&mut world, &change);
    let change = format(&world, "padding", None).unwrap();
    apply(&mut world, &change);
    let text = world.source("main.fol").unwrap().text().to_owned();
    assert!(
        text.contains(
            "#figure(class: \"wide\", override: (space-after: 24pt, color: tok.accent, \
             font-weight: \"bold\"))[A] <fig:a>"
        ),
        "{text}"
    );
    // The second figure gets an `override` field.
    let at = text.find("#figure[B]").unwrap() + 2;
    let change = style_edit::format_element(
        &world,
        Target::Pdf,
        None,
        "main.fol",
        at..at,
        "color",
        Some("#d62728"),
    )
    .unwrap();
    apply(&mut world, &change);
    assert!(
        world
            .source("main.fol")
            .unwrap()
            .text()
            .contains("#figure(override: (color: rgb(\"d62728\")))[B]")
    );
    // A markup element has no call to carry it.
    let at = MAIN.find("Forces").unwrap();
    assert!(matches!(
        style_edit::format_element(
            &world,
            Target::Pdf,
            None,
            "main.fol",
            at..at,
            "color",
            Some("red")
        ),
        Err(StyleEditError::Markup(_))
    ));
    // A value of several words belongs in a stylesheet.
    let at = MAIN.find("#figure(class").unwrap() + 2;
    assert!(matches!(
        style_edit::format_element(
            &world,
            Target::Pdf,
            None,
            "main.fol",
            at..at,
            "border",
            Some("1pt solid $accent")
        ),
        Err(StyleEditError::ContentValue(_))
    ));
}

/// Strict mode never writes formatting into content: one element's look
/// goes to its id rule in the overrides sheet, with a generated label
/// where it has none; without an overrides sheet only classes can.
#[test]
fn strict_mode_writes_id_rules() {
    let mut world = strict(true);
    let at = MAIN.find("#figure[B]").unwrap() + 2;
    assert_eq!(
        style_edit::element_formatting(&world, "main.fol"),
        ElementFormatting::IdRule {
            sheet: "styles/overrides.fsty".into()
        }
    );
    let change = style_edit::format_element(
        &world,
        Target::Pdf,
        None,
        "main.fol",
        at..at,
        "space-before",
        Some("12pt"),
    )
    .unwrap();
    assert_eq!(change.label.as_deref(), Some("figure:1"));
    let written = apply(&mut world, &change);
    assert_eq!(written[0].0, "main.fol");
    assert_eq!(
        written[0].1,
        MAIN.replace("#figure[B]", "#figure[B] <figure:1>")
    );
    assert_eq!(written[1].0, "styles/overrides.fsty");
    assert!(
        written[1]
            .1
            .ends_with("\n\n#{figure:1} {\n  space-before: 12pt;\n}\n")
    );
    // The labelled figure's id rule is edited in place.
    let at = MAIN.find("#figure(class").unwrap() + 2;
    let change = style_edit::format_element(
        &world,
        Target::Pdf,
        None,
        "main.fol",
        at..at,
        "space-before",
        Some("8pt"),
    )
    .unwrap();
    assert_eq!(change.files.len(), 1);
    apply(&mut world, &change);
    assert!(
        world
            .source("styles/overrides.fsty")
            .unwrap()
            .text()
            .starts_with("#{fig:a} {\n  space-before: 8pt;\n}\n")
    );

    let world = strict(false);
    assert_eq!(
        style_edit::element_formatting(&world, "main.fol"),
        ElementFormatting::ClassesOnly
    );
    assert!(matches!(
        style_edit::format_element(
            &world,
            Target::Pdf,
            None,
            "main.fol",
            at..at,
            "space-before",
            Some("8pt")
        ),
        Err(StyleEditError::ClassesOnly)
    ));
}

/// Promotion from the UI: checked, then answered as changes.
#[test]
fn overrides_are_promoted() {
    let mut world = world();
    let at = MAIN.find("#figure(class").unwrap() + 2;
    let change = style_edit::promote(&mut world, "main.fol", at, &PromoteTo::Id).unwrap();
    assert_eq!(
        world.source("main.fol").unwrap().text(),
        MAIN,
        "the check takes its edits back"
    );
    let written = apply(&mut world, &change);
    assert!(
        written[0].1.contains("#figure(class: \"wide\")[A] <fig:a>"),
        "{}",
        written[0].1
    );
    assert!(written[1].1.contains("space-after: 20pt;"));
}

/// The master editor lists page masters with their parts, and writes a
/// property of a new named master, a footer and a slide master's
/// placeholder to the stylesheet.
#[test]
fn masters_are_listed_and_edited() {
    let mut world = world();
    let masters = style_edit::masters(&world);
    assert_eq!(masters.pages.len(), 1);
    assert_eq!(masters.pages[0].name, PageMasterName::Default);
    assert_eq!(masters.pages[0].rules.len(), 1);
    assert_eq!(masters.pages[0].footer.len(), 1);
    assert!(masters.page_properties.iter().any(|p| p == "page-size"));

    let landscape = MasterTarget::Page {
        master: PageMasterName::Named("landscape".into()),
        part: None,
    };
    let change = style_edit::set_master_property(
        &world,
        None,
        &landscape,
        "page-size",
        Some("A4 landscape"),
    )
    .unwrap();
    apply(&mut world, &change);
    assert!(sheet(&world).ends_with("\n\npage.landscape {\n  page-size: A4 landscape;\n}\n"));
    let footer = MasterTarget::Page {
        master: PageMasterName::Default,
        part: Some("footer".into()),
    };
    let change =
        style_edit::set_master_property(&world, None, &footer, "font-size", Some("8pt")).unwrap();
    apply(&mut world, &change);
    assert!(
        sheet(&world).contains("page footer {\n  content: page-number();\n  font-size: 8pt;\n}")
    );
    let masters = style_edit::masters(&world);
    assert_eq!(masters.pages.len(), 2);
    assert_eq!(
        masters.pages[1].name,
        PageMasterName::Named("landscape".into())
    );

    let title = MasterTarget::Slide {
        name: "Lesson".into(),
        placeholder: Some("title".into()),
    };
    let change =
        style_edit::set_master_property(&world, None, &title, "font-size", Some("32pt")).unwrap();
    apply(&mut world, &change);
    assert!(
        sheet(&world)
            .ends_with("slide-master \"Lesson\" {\n  title {\n    font-size: 32pt;\n  }\n}\n"),
        "{}",
        sheet(&world)
    );
    let body = MasterTarget::Slide {
        name: "Lesson".into(),
        placeholder: Some("body".into()),
    };
    let change =
        style_edit::set_master_property(&world, None, &body, "font-size", Some("20pt")).unwrap();
    apply(&mut world, &change);
    let text = sheet(&world);
    assert!(
        text.ends_with(
            "slide-master \"Lesson\" {\n  title {\n    font-size: 32pt;\n  }\n\n  body {\n    font-size: 20pt;\n  }\n}\n"
        ),
        "{text}"
    );
    let tail = &text[text.find("page.landscape").unwrap()..];
    assert_eq!(folio_syntax::fmt::format_stylesheet(tail).unwrap(), tail);
    let masters = style_edit::masters(&world);
    assert_eq!(masters.slides.len(), 1);
    assert_eq!(masters.slides[0].placeholders.len(), 2);
    assert_eq!(
        masters.slides[0].placeholders[1].kind,
        RuleKind::Placeholder {
            master: "Lesson".into()
        }
    );
}

/// What a string holds is written as given, `;` and runs of spaces
/// included; a comment or a second declaration in a value is refused.
#[test]
fn strings_in_values_are_kept() {
    let mut world = world();
    let footer = MasterTarget::Page {
        master: PageMasterName::Default,
        part: Some("footer".into()),
    };
    let change = style_edit::set_master_property(
        &world,
        None,
        &footer,
        "content",
        Some("\"Unit 3;  Forces // p. \" page-number()"),
    )
    .unwrap();
    apply(&mut world, &change);
    assert!(
        sheet(&world).contains("content: \"Unit 3;  Forces // p. \" page-number();"),
        "{}",
        sheet(&world)
    );
    for value in ["12pt /* big */", "12pt; color: red", "12pt // big"] {
        assert!(
            matches!(
                style_edit::set_master_property(&world, None, &footer, "font-size", Some(value)),
                Err(StyleEditError::BadValue(_))
            ),
            "{value}"
        );
    }
}

/// A component's qualified property cannot be written in content.
#[test]
fn qualified_properties_stay_in_stylesheets() {
    let world = world();
    let at = MAIN.find("#figure(class").unwrap() + 2;
    assert!(matches!(
        style_edit::format_element(
            &world,
            Target::Pdf,
            None,
            "main.fol",
            at..at,
            "multicol.columns",
            Some("2")
        ),
        Err(StyleEditError::ContentProperty(_))
    ));
}

/// Rules of the same origin and specificity are listed by the sheets'
/// order, then their place in the sheet.
#[test]
fn rules_follow_the_sheets_order() {
    let manifest = MANIFEST.replace(
        "styles = [\"styles/main.fsty\"]",
        "styles = [\"styles/main.fsty\", \"styles/late.fsty\"]",
    );
    let mut world = world_with(&manifest);
    world
        .set_source("styles/late.fsty", "heading { font-size: 9pt; }\n")
        .unwrap();
    let at = MAIN.find("Forces").unwrap();
    let style = style_edit::element_style(&world, Target::Pdf, Some(&exam()), "main.fol", at..at)
        .unwrap()
        .unwrap();
    let paths: Vec<&str> = style
        .rules
        .iter()
        .filter(|r| r.selector == "heading")
        .map(|r| r.path.as_str())
        .collect();
    assert_eq!(paths, ["styles/main.fsty", "styles/late.fsty"]);
}

/// A master is edited in the project's own stylesheets: not in a
/// variant's overlay sheet, which only that variant reads, even where
/// the overlay styles the same master later.
#[test]
fn masters_stay_in_the_projects_own_sheets() {
    let manifest = MANIFEST.replace(
        "[variants.exam]\ntargets = [\"pdf\"]\n",
        "[variants.exam]\ntargets = [\"pdf\"]\nstyles = [\"styles/exam.fsty\"]\n",
    );
    let mut world = world_with(&manifest);
    world
        .set_source(
            "styles/exam.fsty",
            "page {\n  margin-top: 30mm;\n}\n\nslide-master \"plain\" {\n  background: white;\n}\n",
        )
        .unwrap();
    let page = MasterTarget::Page {
        master: PageMasterName::Default,
        part: None,
    };
    let change =
        style_edit::set_master_property(&world, None, &page, "margin-top", Some("25mm")).unwrap();
    assert_eq!(change.files.len(), 1);
    assert_eq!(change.files[0].path, "styles/main.fsty");
    apply(&mut world, &change);
    assert!(sheet(&world).contains("page {\n  page-size: A4;\n  margin-top: 25mm;\n}"));
    assert!(
        world
            .source("styles/exam.fsty")
            .unwrap()
            .text()
            .contains("margin-top: 30mm;")
    );

    // A slide master only an overlay defines is made in the project's sheet.
    let slide = MasterTarget::Slide {
        name: "plain".into(),
        placeholder: None,
    };
    let change =
        style_edit::set_master_property(&world, None, &slide, "background", Some("black")).unwrap();
    assert_eq!(change.files[0].path, "styles/main.fsty");
}

/// A declaration of a property no build knows, such as a misspelt one,
/// can still be taken away: from a rule, from a master and from an
/// element's overrides.
#[test]
fn unknown_properties_can_be_removed() {
    let mut world = world();
    let text = sheet(&world).replace("figure { space-before: 6pt; }", "figure { colr: red; }");
    world.set_source("styles/main.fsty", &text).unwrap();
    let figure = style_edit::rules(&world, "styles/main.fsty")
        .unwrap()
        .into_iter()
        .find(|r| r.selector == "figure" && r.scopes.is_empty())
        .unwrap();
    let at = RuleRef::At {
        path: "styles/main.fsty".into(),
        start: figure.range.start,
    };
    // Setting it is still refused.
    assert!(matches!(
        style_edit::set_declaration(&world, &at, "colr", Some("blue")),
        Err(StyleEditError::UnknownProperty(_))
    ));
    let change = style_edit::set_declaration(&world, &at, "colr", None).unwrap();
    apply(&mut world, &change);
    assert!(
        sheet(&world).contains("figure {}") || sheet(&world).contains("figure { }"),
        "{}",
        sheet(&world)
    );

    let footer = MasterTarget::Page {
        master: PageMasterName::Default,
        part: Some("footer".into()),
    };
    let text = sheet(&world).replace(
        "content: page-number();",
        "content: page-number();\n  colr: red;",
    );
    world.set_source("styles/main.fsty", &text).unwrap();
    let change = style_edit::set_master_property(&world, None, &footer, "colr", None).unwrap();
    apply(&mut world, &change);
    assert!(!sheet(&world).contains("colr"));
    let slide = MasterTarget::Slide {
        name: "plain".into(),
        placeholder: None,
    };
    assert!(style_edit::set_master_property(&world, None, &slide, "colr", None).is_ok());

    // An element's override of an unknown property.
    let main = MAIN.replace("#figure[B]", "#figure(override: (colr: red))[B]");
    world.set_source("main.fol", &main).unwrap();
    let at = main.find("#figure(override: (colr").unwrap() + 1;
    let change = style_edit::format_element(
        &world,
        Target::Pdf,
        Some(&exam()),
        "main.fol",
        at..at,
        "colr",
        None,
    )
    .unwrap();
    let after = apply(&mut world, &change);
    assert!(!after[0].1.contains("colr"), "{}", after[0].1);
}

/// The first declaration of an empty rule that spans lines goes on a line
/// of its own, whole, in a stylesheet with Windows line endings too.
#[test]
fn a_first_declaration_keeps_crlf_line_breaks() {
    let mut world = world();
    let text = "heading {\r\n}\r\n";
    world.set_source("styles/main.fsty", text).unwrap();
    let rule = RuleRef::At {
        path: "styles/main.fsty".into(),
        start: 0,
    };
    let change = style_edit::set_declaration(&world, &rule, "font-size", Some("14pt")).unwrap();
    apply(&mut world, &change);
    assert_eq!(sheet(&world), "heading {\r\n  font-size: 14pt;\r\n}\r\n");

    // With LF line endings as before.
    world
        .set_source("styles/main.fsty", "heading {\n}\n")
        .unwrap();
    let change = style_edit::set_declaration(&world, &rule, "font-size", Some("14pt")).unwrap();
    apply(&mut world, &change);
    assert_eq!(sheet(&world), "heading {\n  font-size: 14pt;\n}\n");
}

/// A property written by the name it had before it was renamed is the
/// property the panel shows: set, it is written by its new name, and
/// removed, it goes (#1559).
#[test]
fn a_renamed_property_is_edited_by_its_new_name() {
    let mut world = world();
    let text = sheet(&world).replace(
        "figure { space-before: 6pt; }",
        "figure { space-before: 6pt; answer-height: 20mm; }",
    );
    world.set_source("styles/main.fsty", &text).unwrap();
    let figure = |world: &World| {
        let rules = style_edit::rules(world, "styles/main.fsty").unwrap();
        RuleRef::At {
            path: "styles/main.fsty".into(),
            start: rules[1].range.start,
        }
    };
    let change =
        style_edit::set_declaration(&world, &figure(&world), "space-height", Some("30mm")).unwrap();
    apply(&mut world, &change);
    assert!(
        sheet(&world).contains("figure { space-before: 6pt; space-height: 30mm; }"),
        "{}",
        sheet(&world)
    );
    let text = sheet(&world).replace("space-height: 30mm", "answer-height: 30mm");
    world.set_source("styles/main.fsty", &text).unwrap();
    let change =
        style_edit::set_declaration(&world, &figure(&world), "space-height", None).unwrap();
    apply(&mut world, &change);
    assert!(
        !sheet(&world).contains("answer-height"),
        "{}",
        sheet(&world)
    );
    // Set by its old name, as the panel lists it, too.
    let text = sheet(&world).replace("space-before: 6pt;", "space-before: 6pt; answer-scale: 2;");
    world.set_source("styles/main.fsty", &text).unwrap();
    let change =
        style_edit::set_declaration(&world, &figure(&world), "answer-scale", Some("3")).unwrap();
    apply(&mut world, &change);
    assert!(
        sheet(&world).contains("space-scale: 3;"),
        "{}",
        sheet(&world)
    );

    // An override of one element, under its old name.
    let text = MAIN.replace(
        "override: (space-after: 20pt, padding: 2pt)",
        "override: (answer-height: 20mm)",
    );
    world.set_source("main.fol", &text).unwrap();
    let at = text.find("#figure(class").unwrap() + 2;
    let change = style_edit::format_element(
        &world,
        Target::Pdf,
        None,
        "main.fol",
        at..at,
        "space-height",
        Some("30mm"),
    )
    .unwrap();
    apply(&mut world, &change);
    let text = world.source("main.fol").unwrap().text().to_owned();
    assert!(text.contains("override: (space-height: 30mm)"), "{text}");
    let text = text.replace(
        "(space-height: 30mm)",
        "(answer-height: 30mm, padding: 2pt)",
    );
    world.set_source("main.fol", &text).unwrap();
    let change = style_edit::format_element(
        &world,
        Target::Pdf,
        None,
        "main.fol",
        at..at,
        "space-height",
        None,
    )
    .unwrap();
    apply(&mut world, &change);
    let text = world.source("main.fol").unwrap().text().to_owned();
    assert!(text.contains("override: (padding: 2pt)"), "{text}");
}
