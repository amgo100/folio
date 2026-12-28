//! Render templates (SPEC §5.3): default and named templates, the closed
//! primitive set, conditions on fields, expansion in the Style stage and
//! the Office export classification.

use std::sync::Arc;

use ecow::EcoVec;
use folio::style::{NodeName, OfficeClass, Styled, StyledNode};
use folio::{Name, Registry, Severity, Target, Text, TextBlock, TextFlow, World, diag};
use folio_component::{
    Body, Component, ComponentManifest, ComponentName, ContentKind, Declarations, ElementKind,
    ElementSchema, TemplateDecl,
};

const MANIFEST: &str = r#"
[components]
inputs = {}
multicol = {}

[project]
entry = "main.fol"
edition = "2027"
compiler = "0.0.0"
lang = "en"
styles = ["styles/main.fsty"]

[variants.exam]
targets = ["pdf"]

[variants.markscheme]
targets = ["pdf"]
"#;

/// The element of SPEC §4.3, with two instances: one with a title and an
/// extension difficulty, one of the class `short`.
const CONTENT: &str = r#"#element example(
  title: content = none,
  numbered: bool = true,
  difficulty: choice("core", "extension") = "core",
) {
  kind: block
  body: slots(statement: blocks, solution: blocks)
  counter: auto
  ref-key: "example"
  words: (en: "Example", pl: "przykł.")
}

#example(title: [Projectile on a slope], difficulty: "extension")[
  #statement[A particle is projected up a slope.]
  #solution[Resolve along the slope.]
]

#example(class: "short")[
  #statement[A ball is dropped.]
  #solution[Use the equations of motion.]
]
"#;

/// The templates of SPEC §5.3.
const TEMPLATES: &str = r#"
$accent: #1f5fa8;
$accent-tint: #e8eef7;

example {
  padding: 3mm 4mm; border-left: 1.5pt solid $accent; background: $accent-tint;
  space-before: 8pt; space-after: 8pt; breakable: true;
}

render example {
  header: row(
    strong(term() " " counter() if field(title) { ": " field(title) }),
    align-end(badge(field(difficulty))) if field(difficulty) == "extension",
  );
  body: slot(statement) rule(0.4pt) slot(solution);
}

render example as compact { body: slot(statement); }
example.short { template: compact; }
"#;

fn world(style: &str, content: &str) -> World {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("styles/main.fsty", style).unwrap();
    world.set_source("main.fol", content).unwrap();
    world
}

fn exam() -> Option<Name> {
    Name::new("exam")
}

/// Each diagnostic's severity, message and the source text it points at.
fn located(world: &World) -> Vec<(Severity, String, String)> {
    folio::compile(world, Target::Pdf, exam().as_ref())
        .unwrap()
        .diagnostics
        .iter()
        .map(|d| {
            let at = diag::locate(world, d.span).map_or(String::new(), |l| {
                let source = world.source(&l.path).unwrap();
                source.text()[l.bytes].to_string()
            });
            (d.severity, d.message.to_string(), at)
        })
        .collect()
}

fn text(world: &World) -> Text {
    folio::text(world, Target::Pdf, exam().as_ref())
        .unwrap()
        .unwrap()
}

fn styles(world: &World) -> Styled {
    folio::styles(world, Target::Pdf, exam().as_ref())
        .unwrap()
        .unwrap()
}

/// The blocks of an element, by its name, in document order.
fn blocks<'a>(block: &'a TextBlock, element: &str, out: &mut Vec<&'a TextBlock>) {
    if block.element.to_string() == element && block.part.is_none() {
        out.push(block);
    }
    for child in &block.children {
        if let TextFlow::Block(child) = child {
            blocks(child, element, out);
        }
    }
}

/// A block's structure as text: each block as `part[..]` (or `-[..]` for
/// an element's own block) and each paragraph as its text in quotes.
fn outline(block: &TextBlock, text: &Text) -> String {
    let inner: Vec<String> = block
        .children
        .iter()
        .map(|child| match child {
            TextFlow::Paragraph(i) => {
                let shown = text.paragraphs[*i].shaped.text().replace('\u{a0}', " ");
                format!("{shown:?}")
            }
            TextFlow::Block(child) => outline(child, text),
        })
        .collect();
    let name = block.part.as_ref().map_or("-", |p| p.as_str());
    format!("{name}[{}]", inner.join(" "))
}

fn example_outlines(world: &World) -> Vec<String> {
    let text = text(world);
    let mut found = Vec::new();
    blocks(&text.root, "project.example", &mut found);
    found.iter().map(|b| outline(b, &text)).collect()
}

#[track_caller]
fn first<'a>(styled: &'a Styled, element: &str) -> &'a StyledNode {
    styled
        .nodes()
        .into_iter()
        .find(|n| matches!(&n.name, NodeName::Element(e) if e.to_string() == element))
        .unwrap()
}

#[test]
fn the_example_templates_render_as_specified() {
    let world = world(TEMPLATES, CONTENT);
    assert_eq!(located(&world), []);
    assert_eq!(
        example_outlines(&world),
        [
            // The header: a row of the bold term, number and title, and
            // the badge set at its end; the body: the statement, a rule
            // and the solution.
            "-[header[row[cell[\"Example 1: Projectile on a slope\"] cell[\"extension\"]]] \
             statement[-[\"A particle is projected up a slope.\"]] rule[] \
             solution[-[\"Resolve along the slope.\"]]]",
            // `compact`: the statement alone.
            "-[statement[-[\"A ball is dropped.\"]]]",
        ]
    );
    let compiled = folio::compile(&world, Target::Pdf, exam().as_ref()).unwrap();
    assert!(compiled.output.is_some());
}

#[test]
fn conditions_read_the_fields_of_each_element() {
    // Without a title, the header has no colon; with a core difficulty,
    // no badge, and the row has one cell.
    let content = CONTENT.replace(r#"#example(class: "short")"#, "#example");
    let untitled = world(TEMPLATES, &content);
    let outlines = example_outlines(&untitled);
    assert_eq!(
        outlines[1],
        "-[header[row[cell[\"Example 2\"]]] statement[-[\"A ball is dropped.\"]] rule[] \
         solution[-[\"Use the equations of motion.\"]]]"
    );
    // `else`, `not` and comparisons.
    let style = TEMPLATES.replace(
        "render example as compact { body: slot(statement); }",
        "render example as compact {\n  \
           body: if not field(title) { \"Untitled\" } else { field(title) } \
           \" (\" text(\"core\") \")\" if field(difficulty) != \"extension\";\n}",
    );
    let world = world(&style, CONTENT);
    assert_eq!(example_outlines(&world)[1], "-[\"Untitled (core)\"]");
}

#[test]
fn the_number_follows_numbering_and_the_word_the_language() {
    let style = format!(
        "{TEMPLATES}\nexample {{ numbering: \"(a)\"; }}\n\
         example.short {{ template: auto; lang: \"pl\"; }}\n"
    );
    let world = world(&style, CONTENT);
    let outlines = example_outlines(&world);
    assert!(
        outlines[0].contains("\"Example (a): Projectile on a slope\""),
        "{outlines:?}"
    );
    assert!(outlines[1].contains("\"przykł. (b)\""), "{outlines:?}");
    // The element's marker is not set: the template places its number.
    assert!(!outlines[0].contains("(a) Example"), "{outlines:?}");
}

#[test]
fn templates_record_their_office_class() {
    let style = format!(
        "{TEMPLATES}\n\
         render example as table {{ body: grid(slot(statement), slot(solution), columns: 2); }}\n\
         render example as drawn {{ body: slot(statement) shape(rect((0, 0), (1, 1))); }}\n"
    );
    let content = format!(
        "{CONTENT}\n#example(class: \"table\")[#statement[A]]\n\n\
         #example(class: \"drawn\")[#statement[B]]\n"
    );
    let style = format!(
        "{style}\nexample.table {{ template: table; }}\nexample.drawn {{ template: drawn; }}\n"
    );
    let world = world(&style, &content);
    let styled = styles(&world);
    let classes: Vec<OfficeClass> = styled
        .nodes()
        .into_iter()
        .filter(|n| matches!(&n.name, NodeName::Element(e) if e.to_string() == "project.example"))
        .map(|n| n.template.as_ref().unwrap().office)
        .collect();
    assert_eq!(
        classes,
        [
            OfficeClass::HeaderBody,
            OfficeClass::Block,
            OfficeClass::Grid,
            OfficeClass::Graphic
        ]
    );
    // Graphic primitives are drawn, without a word (#887).
    assert!(
        located(&world)
            .iter()
            .all(|(_, _, at)| !at.starts_with("render example as drawn")),
        "{:?}",
        located(&world)
    );
    // A template's grid is a grid of cells.
    let outlines = example_outlines(&world);
    // The cell of the missing solution is empty.
    assert_eq!(outlines[2], "-[grid[cell[statement[-[\"A\"]]] cell[]]]");
}

#[test]
fn errors_in_templates_point_at_the_primitive() {
    let style = "render example {\n  \
                   footer: \"x\";\n  \
                   body: slot(answer) field(colour) frobnicate() counter;\n}\n";
    let world = world(style, CONTENT);
    let errors: Vec<(String, String)> = located(&world)
        .into_iter()
        .filter(|(severity, ..)| *severity == Severity::Error)
        .map(|(_, message, at)| (message, at))
        .collect();
    assert_eq!(
        errors,
        [
            ("a template has no part `footer`".into(), "footer".into()),
            (
                "`example` has no slot or content field `answer`".into(),
                "slot(answer)".into()
            ),
            ("`example` has no field `colour`".into(), "colour".into()),
            (
                "`frobnicate` is not a template primitive".into(),
                "frobnicate".into()
            ),
            ("`counter` is not a template item".into(), "counter".into()),
        ]
    );
    // A template with an error is left out: the elements show their
    // content.
    assert_eq!(
        example_outlines(&world)[1],
        "-[statement[-[\"A ball is dropped.\"]] solution[-[\"Use the equations of motion.\"]]]"
    );
}

/// A length of `space(..)` or `rule(..)` that layout cannot use is an
/// error where the template gives it, as in a declaration (SPEC §5.1,
/// #591), not dropped.
#[test]
fn lengths_out_of_range_in_templates_are_errors() {
    for (body, expected, at) in [
        (
            "space(1e9pt)",
            "wrong value for `space`: this length is beyond",
            "1e9pt",
        ),
        (
            "space(-1cm)",
            "wrong value for `space`: a space must not be negative",
            "-1cm",
        ),
        (
            "space(1em - 20pt)",
            "wrong value for `space`: a space must not be negative",
            "1em - 20pt",
        ),
        (
            "rule(1e9pt)",
            "wrong value for `rule`: this length is beyond",
            "1e9pt",
        ),
        (
            "rule(-1pt solid)",
            "wrong value for `rule`: a border's width must not be negative",
            "-1pt solid",
        ),
        (
            "image(\"a.png\", width: 0)",
            "wrong value for `width`: a `width` given as a number of line widths must be above 0",
            "0",
        ),
        (
            "rule(1pt wavy)",
            "wrong value for `rule`: `wavy` is not a border style",
            "1pt wavy",
        ),
    ] {
        let style = format!("render example {{ body: slot(statement) {body}; }}\n");
        let errors: Vec<(String, String)> = located(&world(&style, CONTENT))
            .into_iter()
            .filter(|(severity, ..)| *severity == Severity::Error)
            .map(|(_, message, at)| (message, at))
            .collect();
        assert!(
            errors
                .iter()
                .any(|(message, here)| message.starts_with(expected) && here == at),
            "{body}: {errors:?}"
        );
    }
    let style =
        "render example { body: slot(statement) space(3mm) rule(0.4pt dashed) space(0pt); }\n";
    let errors: Vec<_> = located(&world(style, CONTENT))
        .into_iter()
        .filter(|(severity, ..)| *severity == Severity::Error)
        .collect();
    assert_eq!(errors, [], "{style}");
}

#[test]
fn a_template_name_without_a_template_is_reported() {
    let world = world("example { template: wide; }\n", CONTENT);
    let warnings: Vec<String> = located(&world).into_iter().map(|(_, m, _)| m).collect();
    assert_eq!(
        warnings,
        ["no template `wide` renders `project.example`, so it is shown without a template"]
    );
}

/// A section of the document is styled by its own query (#647), but what is
/// reported once per build is still reported once, at its first instance.
#[test]
fn a_template_name_without_a_template_is_reported_once_across_sections() {
    let content = "#element example() { body: blocks }\n\n\
                   = One\n\n#example[First]\n\n= Two\n\n#example[Second]\n";
    let world = world("example { template: wide; }\n", content);
    let warnings = located(&world);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    let (_, message, at) = &warnings[0];
    assert!(message.starts_with("no template `wide`"), "{message}");
    assert!(at.contains("First"), "{at}");
}

#[test]
fn later_origins_and_later_templates_win() {
    // The markscheme overlay's template wins over the project's in its
    // variant; of two templates in one sheet, the later one.
    let mut world = world(
        "render example { body: \"first\"; }\nrender example { body: \"second\"; }\n\
         @variant markscheme { render example { body: \"marked\"; } }\n",
        "#element example() { body: blocks }\n\n#example[]\n",
    );
    let shown = |world: &World, variant: &str| {
        let variant = Name::new(variant);
        let text = folio::text(world, Target::Pdf, variant.as_ref())
            .unwrap()
            .unwrap();
        text.paragraphs
            .iter()
            .map(|p| p.shaped.text().to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(shown(&world, "exam"), ["second"]);
    assert_eq!(shown(&world, "markscheme"), ["marked"]);
    // `none` shows the element without its template.
    world
        .set_source(
            "styles/main.fsty",
            "render example { body: \"first\"; }\nexample { template: none; }\n",
        )
        .unwrap();
    assert_eq!(shown(&world, "exam"), Vec::<String>::new());
}

#[test]
fn template_parts_are_styled_by_selectors() {
    let style = format!(
        "{TEMPLATES}\nexample > header {{ font-size: 14pt; }}\nexample badge {{ color: #d62728; }}\n"
    );
    let world = world(&style, CONTENT);
    let styled = styles(&world);
    let example = first(&styled, "project.example");
    let expansion = example.template.as_ref().unwrap();
    let header = expansion.header.as_ref().unwrap();
    let size = styled
        .properties
        .find(&folio_component::QualifiedName::new("font-size").unwrap())
        .unwrap();
    assert_eq!(
        header.style.value(&styled.properties, size),
        Some(&folio_component::Value::Length(folio_component::Abs::pt(
            14.0
        )))
    );
}

#[test]
fn an_inline_element_sets_its_template_in_its_line() {
    let world = world(
        "render strong { body: \"[\" slot() \"]\"; }\n",
        "Some *bold* text.\n",
    );
    let text = text(&world);
    let shown: Vec<String> = text
        .paragraphs
        .iter()
        .map(|p| p.shaped.text().to_string())
        .collect();
    assert_eq!(shown, ["Some [bold] text."]);
}

#[test]
fn equal_elements_share_one_expansion() {
    let world = world(
        "render example { body: \"x\" slot(); }\n",
        "#element example() { body: blocks }\n\n\
         #example[#example[A]\n\n#example[A]]\n\n= Section\n\n#example[A]\n",
    );
    let styled = styles(&world);
    let expansions: Vec<_> = styled
        .nodes()
        .into_iter()
        .filter_map(|n| n.template.clone())
        .collect();
    assert_eq!(expansions.len(), 4);
    // The two inside one block share one expansion. A section of the
    // document is styled by its own query (#647): the last one's, in a
    // section, is equal to theirs, made by that query.
    assert!(Arc::ptr_eq(&expansions[1], &expansions[2]));
    assert_eq!(expansions[1], expansions[3]);
}

/// A component with a block element `aside` and templates for it, under
/// the namespace of a first-party component, which is enabled by default.
struct Notes;

impl Component for Notes {
    fn manifest(&self) -> ComponentManifest {
        ComponentManifest::new(
            ComponentName::new("inputs").unwrap(),
            semver::Version::new(0, 0, 0),
            [Target::Pdf],
        )
    }

    fn declarations(&self) -> Declarations {
        let name = |t: &str| Name::new(t).unwrap();
        let mut note = ElementSchema::new(name("aside"), ElementKind::Block);
        note.body = Body::Content(ContentKind::Blocks);
        let mut declarations = Declarations::new();
        declarations.elements = EcoVec::from([note]);
        declarations.templates = EcoVec::from([
            TemplateDecl::new(name("aside"), "header: strong(\"Note\"); body: slot();"),
            TemplateDecl::named(name("aside"), name("plain"), "body: slot();"),
        ]);
        declarations
    }
}

#[test]
fn components_provide_default_templates() {
    let mut registry = Registry::new();
    registry.register(Notes).unwrap();
    let make = |style: &str| {
        let mut world = World::builder()
            .components(registry.clone())
            .build(MANIFEST, None)
            .unwrap();
        world
            .set_source("main.fol", "#inputs.aside[Read this.]\n")
            .unwrap();
        world.set_source("styles/main.fsty", style).unwrap();
        world
    };
    let shown = |world: &World| {
        let text = text(world);
        let mut found = Vec::new();
        blocks(&text.root, "inputs.aside", &mut found);
        outline(found[0], &text)
    };
    let world = make("");
    assert_eq!(located(&world), []);
    assert_eq!(shown(&world), "-[header[\"Note\"] -[\"Read this.\"]]");
    // The component's named template, and the project's own default,
    // which wins over the component's.
    assert_eq!(
        shown(&make("aside { template: plain; }\n")),
        "-[-[\"Read this.\"]]"
    );
    assert_eq!(
        shown(&make("render aside { header: \"Aside\"; }\n")),
        "-[header[\"Aside\"] -[\"Read this.\"]]"
    );
}

#[test]
fn a_placeholder_replaces_the_template_too() {
    // In the mark scheme the examples are shown; in the exam, a
    // placeholder takes the place of their content and their template.
    let style = format!(
        "{TEMPLATES}\n@variant exam {{ example {{ display: placeholder(\"See the mark scheme\"); }} }}\n"
    );
    let world = world(&style, CONTENT);
    assert_eq!(
        example_outlines(&world),
        ["-[\"See the mark scheme\"]", "-[\"See the mark scheme\"]"]
    );
    let variant = Name::new("markscheme");
    let text = folio::text(&world, Target::Pdf, variant.as_ref())
        .unwrap()
        .unwrap();
    let mut found = Vec::new();
    blocks(&text.root, "project.example", &mut found);
    assert!(outline(found[0], &text).starts_with("-[header["));
}

#[test]
fn a_part_the_variant_hides_is_unset_for_the_template() {
    // In the exam the solution is hidden, so the header that tells there
    // is one is not shown either (SPEC §6.4).
    let style = "render example { header: \"Has a solution\" if field(solution); body: slot(statement); }\n\
                 @variant exam { example > solution { display: none; } }\n";
    let world = world(style, CONTENT);
    assert_eq!(
        example_outlines(&world)[0],
        "-[statement[-[\"A particle is projected up a slope.\"]]]"
    );
    let variant = Name::new("markscheme");
    let text = folio::text(&world, Target::Pdf, variant.as_ref())
        .unwrap()
        .unwrap();
    let mut found = Vec::new();
    blocks(&text.root, "project.example", &mut found);
    assert!(outline(found[0], &text).starts_with("-[header[\"Has a solution\"]"));
}

#[test]
fn a_space_in_a_row_is_a_width() {
    let style = "render example { header: row(\"A\", space(3cm), align-end(\"B\")); body: slot(statement); }\n";
    let world = world(style, CONTENT);
    let styled = styles(&world);
    let example = first(&styled, "project.example");
    let header = example.template.as_ref().unwrap().header.as_ref().unwrap();
    let folio::style::Piece::Block(row) = &header.items[0] else {
        panic!("a row");
    };
    let folio::style::Piece::Block(space) = &row.children[1] else {
        panic!("a cell");
    };
    assert!(space.children.is_empty());
    let min_height = styled
        .properties
        .find(&folio_component::QualifiedName::new("min-height").unwrap())
        .unwrap();
    assert_eq!(
        space.style.value(&styled.properties, min_height),
        Some(&folio_component::Value::Length(folio_component::Abs::zero()))
    );
}

#[test]
fn content_placed_twice_is_shown_once_and_empty_rows_vanish() {
    // The title in the header and again in the body: shown in the header
    // only. A row whose cells' conditions all fail is no block, so the
    // second example has no header.
    let style = "render example {\n  \
                   header: row(strong(field(title)) if field(title));\n  \
                   body: field(title) slot(statement);\n}\n";
    let world = world(style, CONTENT);
    let outlines = example_outlines(&world);
    assert_eq!(
        outlines,
        [
            "-[header[row[cell[\"Projectile on a slope\"]]] \
             statement[-[\"A particle is projected up a slope.\"]]]",
            "-[statement[-[\"A ball is dropped.\"]]]",
        ]
    );
}

#[test]
fn a_slot_shown_as_answer_space_keeps_its_space_where_the_template_places_it() {
    let style =
        format!("{TEMPLATES}\n@variant exam {{ example > solution {{ display: space; }} }}\n");
    let world = world(&style, CONTENT);
    let text = text(&world);
    assert!(
        text.spaces
            .iter()
            .any(|s| s.part.as_ref().is_some_and(|p| p.as_str() == "solution")),
        "{:?}",
        text.spaces.iter().map(|s| &s.part).collect::<Vec<_>>()
    );
}

#[test]
fn content_a_template_leaves_out_is_not_counted() {
    // `compact` shows the statement only: the equation in the solution it
    // leaves out is neither numbered nor referable, so the next one is
    // number 1 (#446).
    let content = r#"#element example() {
  kind: block
  body: slots(statement: blocks, solution: blocks)
}

#example(class: "short")[
  #statement[A ball is dropped.]
  #solution[$ s = 1/2 g t^2 $ <eq:dropped>]
]

$ v = u + a t $ <eq:speed>

See @eq:speed.
"#;
    let style = "math { numbering: \"(1)\"; }\n\
                 render example as compact { body: slot(statement); }\n\
                 example.short { template: compact; }\n";
    let compact = world(style, content);
    let resolution = folio::resolve(&compact, Target::Pdf, exam().as_ref())
        .unwrap()
        .unwrap();
    let numbers: Vec<String> = resolution
        .numbers
        .iter()
        .filter(|n| n.counter == "equation")
        .filter_map(|n| n.number.as_ref().map(|s| s.to_string()))
        .collect();
    assert_eq!(numbers, ["(1)"]);
    assert!(resolution.label("eq:dropped").is_none());
    assert!(resolution.label("eq:speed").is_some());
    // Without the template the solution is shown, and counted.
    let world = world("math { numbering: \"(1)\"; }\n", content);
    let resolution = folio::resolve(&world, Target::Pdf, exam().as_ref())
        .unwrap()
        .unwrap();
    assert_eq!(
        resolution
            .numbers
            .iter()
            .filter(|n| n.counter == "equation")
            .count(),
        2
    );
}

#[test]
fn a_body_the_template_leaves_out_and_a_slot_its_header_places() {
    // The body (with a numbered equation) is not placed: it is not
    // counted. The note is placed by the header: it is kept.
    let content = r#"#element card(note: content = none) {
  kind: block
  body: blocks
}

#card(note: [Read first.])[
  $ x = 1 $ <eq:hidden>
]

$ y = 2 $
"#;
    let style = "math { numbering: \"(1)\"; }\n\
                 render card { header: field(note); body: \"Card\"; }\n";
    let world = world(style, content);
    let resolution = folio::resolve(&world, Target::Pdf, exam().as_ref())
        .unwrap()
        .unwrap();
    let equations = resolution
        .numbers
        .iter()
        .filter(|n| n.counter == "equation")
        .count();
    assert_eq!(equations, 1);
    assert!(resolution.label("eq:hidden").is_none());
    let text = text(&world);
    let mut found = Vec::new();
    blocks(&text.root, "project.card", &mut found);
    assert_eq!(
        outline(found[0], &text),
        "-[header[\"Read first.\"] \"Card\"]"
    );
}

#[test]
fn a_part_shown_as_a_space_is_kept_but_conditions_read_it_unset() {
    // `if field(solution) { "Worked solution" slot(solution) }`: in the
    // exam the solution is a space, so the condition fails and the heading
    // does not tell that a solution exists (SPEC §6.4). Select still keeps
    // the part's block, so the variant counts what it counts without a
    // template, and its space stands after the body.
    let content = r#"#element example() {
  kind: block
  body: slots(statement: blocks, solution: blocks)
}

#example[
  #statement[A ball is dropped.]
  #solution[$ s = 1/2 g t^2 $]
]
"#;
    let count = |world: &World, variant: &str| {
        let variant = Name::new(variant);
        folio::resolve(world, Target::Pdf, variant.as_ref())
            .unwrap()
            .unwrap()
            .numbers
            .iter()
            .filter(|n| n.counter == "equation")
            .count()
    };
    for display in ["hidden", "space"] {
        let overlay = format!("@variant exam {{ example > solution {{ display: {display}; }} }}\n");
        let templated = world(
            &format!(
                "math {{ numbering: \"(1)\"; }}\n\
                 render example {{ body: slot(statement) \
                 if field(solution) {{ \"Worked solution\" slot(solution) }}; }}\n{overlay}"
            ),
            content,
        );
        let plain = world(
            &format!("math {{ numbering: \"(1)\"; }}\n{overlay}"),
            content,
        );
        for variant in ["exam", "markscheme"] {
            assert_eq!(
                count(&templated, variant),
                count(&plain, variant),
                "{display} {variant}"
            );
        }
        let outline = &example_outlines(&templated)[0];
        assert!(!outline.contains("Worked solution"), "{display}: {outline}");
        let spaced = text(&templated)
            .spaces
            .iter()
            .any(|s| s.part.as_ref().is_some_and(|p| p.as_str() == "solution"));
        assert!(spaced, "{display}: {outline}");
    }
}

#[test]
fn blocks_an_inline_template_cannot_set_are_not_counted() {
    let content = r#"#element hint() {
  kind: inline
  body: slots(note: blocks)
}

Text #hint[#note[$ x = 1 $]] more.

$ y = 2 $
"#;
    let style = "math { numbering: \"(1)\"; }\nrender hint { body: \"(hint)\" slot(note); }\n";
    let world = world(style, content);
    let resolution = folio::resolve(&world, Target::Pdf, exam().as_ref())
        .unwrap()
        .unwrap();
    assert_eq!(
        resolution
            .numbers
            .iter()
            .filter(|n| n.counter == "equation")
            .count(),
        1
    );
}

#[test]
fn a_field_in_a_line_shows_nothing_of_a_space() {
    // In the exam the solution is answer space: the header's line shows
    // its text and nothing of the space, which stands where `slot` places
    // it.
    let style = "render example {\n  \
                   header: strong(\"Answer: \" field(solution));\n  \
                   body: slot(statement) slot(solution);\n}\n\
                 @variant exam { example > solution { display: space; } }\n";
    let world = world(style, CONTENT);
    assert_eq!(
        example_outlines(&world)[0],
        "-[header[\"Answer: \"] statement[-[\"A particle is projected up a slope.\"]] \
         solution[]]"
    );
}

#[test]
fn a_space_a_template_shows_only_in_a_line_keeps_its_space() {
    // The solution is placed by `field` alone: in the exam its answer
    // space follows the body, so the answer lines are not lost.
    let style = "render example {\n  \
                   header: strong(\"Answer: \" field(solution));\n  \
                   body: slot(statement);\n}\n\
                 @variant exam { example > solution { display: space; } }\n";
    let world = world(style, CONTENT);
    assert_eq!(
        example_outlines(&world)[0],
        "-[header[\"Answer: \"] statement[-[\"A particle is projected up a slope.\"]] \
         solution[]]"
    );
    assert!(
        text(&world)
            .spaces
            .iter()
            .any(|s| s.part.as_ref().is_some_and(|p| p.as_str() == "solution"))
    );
}

#[test]
fn what_select_keeps_of_content_a_template_leaves_out() {
    // A list whose template does not place its body keeps the template's
    // text; what an inline template places in its line is kept as it is
    // without a template.
    let lists = world(
        "render list { body: \"(list omitted)\"; }\n",
        "Before.\n\n- one\n- two\n\nAfter.\n",
    );
    let shown: Vec<String> = text(&lists)
        .paragraphs
        .iter()
        .map(|p| p.shaped.text().to_string())
        .collect();
    assert_eq!(shown, ["Before.", "(list omitted)", "After."]);

    let content = r#"#element hint() {
  kind: inline
  body: slots(note: inline)
}

Text #hint[#note[see $ x = 1 $ <eq:a>]] more.

$ y = 2 $
"#;
    let count = |style: &str| {
        let world = world(style, content);
        let resolution = folio::resolve(&world, Target::Pdf, exam().as_ref())
            .unwrap()
            .unwrap();
        (
            resolution.label("eq:a").is_some(),
            resolution
                .numbers
                .iter()
                .filter(|n| n.counter == "equation")
                .count(),
        )
    };
    // The template keeps what the line holds: the same as without it.
    assert_eq!(
        count("math { numbering: \"(1)\"; }\nrender hint { body: \"(\" slot(note) \")\"; }\n"),
        count("math { numbering: \"(1)\"; }\n")
    );
}

/// The cells of a template's grid have columns, as a grid's do: they flow
/// row by row across its `columns` (SPEC §5.3, §7.4).
#[test]
fn template_grid_cells_have_columns() {
    let style = format!(
        "{TEMPLATES}\n\
         render example as table {{ body: grid(slot(statement), slot(solution), \"x\", columns: 2); }}\n\
         example {{ template: table; }}\n\
         cell:nth-col(2) {{ indent: 5pt; }}\n"
    );
    let content = format!("{CONTENT}\n#example[#statement[A] #solution[B]]\n");
    let world = world(&style, &content);
    let styled = styles(&world);
    let example = styled
        .nodes()
        .into_iter()
        .find(|n| matches!(&n.name, NodeName::Element(e) if e.to_string() == "project.example"))
        .unwrap();
    let body = example.template.as_ref().unwrap().body.as_ref().unwrap();
    let folio::style::Piece::Block(grid) = &body[0] else {
        panic!("{body:?}")
    };
    let indents: Vec<_> = grid
        .children
        .iter()
        .map(|cell| match cell {
            folio::style::Piece::Block(cell) => {
                let props = &styled.properties;
                cell.style.value(props, props.builtin("indent")).cloned()
            }
            other => panic!("{other:?}"),
        })
        .collect();
    let pt = |n| Some(folio_component::Value::Length(folio_component::Abs::pt(n)));
    assert_eq!(indents, [pt(0.0), pt(5.0), pt(0.0)]);
}

/// They have rows too, and none is a header row (D-2049-1).
#[test]
fn template_grid_cells_have_rows() {
    let grid = "grid(\"x\", \"y\", \"z\", columns: 2)";
    let pt = |n| Some(folio_component::Value::Length(folio_component::Abs::pt(n)));
    for (selector, expected) in [
        ("cell:nth-row(1)", [pt(5.0), pt(5.0), pt(0.0)]),
        ("cell:nth-row(2)", [pt(0.0), pt(0.0), pt(5.0)]),
        ("cell:header", [pt(0.0), pt(0.0), pt(0.0)]),
        ("cell:not(:header)", [pt(5.0), pt(5.0), pt(5.0)]),
    ] {
        let rule = format!("{selector} {{ indent: 5pt; }}\n");
        assert_eq!(template_cell_texts(grid, &rule), expected, "{selector}");
    }
}

/// The indent of the first text in each cell of the grid that starts a
/// template's body, for a grid given as `grid` and the rules in `rules`.
fn template_cell_texts(grid: &str, rules: &str) -> Vec<Option<folio_component::Value>> {
    fn first_text(pieces: &[folio::style::Piece]) -> Option<&folio::style::ComputedStyle> {
        pieces.iter().find_map(|piece| match piece {
            folio::style::Piece::Text { style, .. } => Some(style),
            folio::style::Piece::Block(block) => first_text(&block.children),
            _ => None,
        })
    }
    let style = format!(
        "{TEMPLATES}\n\
         render example as table {{ body: {grid}; }}\n\
         example {{ template: table; }}\n{rules}"
    );
    let content = format!("{CONTENT}\n#example[#statement[A] #solution[B]]\n");
    let world = world(&style, &content);
    let styled = styles(&world);
    let example = styled
        .nodes()
        .into_iter()
        .find(|n| matches!(&n.name, NodeName::Element(e) if e.to_string() == "project.example"))
        .unwrap();
    let body = example.template.as_ref().unwrap().body.as_ref().unwrap();
    let folio::style::Piece::Block(grid) = &body[0] else {
        panic!("{body:?}")
    };
    let props = &styled.properties;
    grid.children
        .iter()
        .map(|cell| {
            let folio::style::Piece::Block(cell) = cell else {
                panic!("{cell:?}")
            };
            first_text(&cell.children)
                .and_then(|style| style.value(props, props.builtin("indent")).cloned())
        })
        .collect()
}

/// A rule whose context is a cell of a template's grid by its column
/// matches what the cell holds, and `repeat(..)` counts as the tracks it
/// gives (SPEC §5.3, §7.4).
#[test]
fn template_grid_columns_reach_contexts_and_count_repeats() {
    let pt = |n| Some(folio_component::Value::Length(folio_component::Abs::pt(n)));
    // `cell:nth-col(2) > strong`: the cell is the rule's context.
    assert_eq!(
        template_cell_texts(
            "grid(strong(\"a\"), strong(\"b\"), strong(\"c\"), columns: 2)",
            "cell:nth-col(2) > strong { indent: 5pt; }\n"
        ),
        [pt(0.0), pt(5.0), pt(0.0)]
    );
    // `repeat(3, 1fr)` is three columns, so the fourth cell starts a row.
    assert_eq!(
        template_cell_texts(
            "grid(\"a\", \"b\", \"c\", \"d\", columns: repeat(3, 1fr))",
            "cell:nth-col(3) { indent: 5pt; }\n"
        ),
        [pt(0.0), pt(0.0), pt(5.0), pt(0.0)]
    );
}

/// A cell of a template's grid that `display: none` hides is left out.
/// One hidden by its column keeps the column it was matched in, as in a
/// grid of the document, where only a `display` that does not test the
/// column frees one (SPEC §5.3, §7.4, #538).
#[test]
fn template_grid_hidden_cells_are_left_out() {
    let pt = |n| Some(folio_component::Value::Length(folio_component::Abs::pt(n)));
    // `a` and `c` start column 1 and are hidden; `b` keeps column 2.
    assert_eq!(
        template_cell_texts(
            "grid(\"a\", \"b\", \"c\", columns: 2)",
            "cell:nth-col(1) { display: none; }\ncell:nth-col(2) { indent: 5pt; }\n"
        ),
        [pt(5.0)]
    );
    // A grid whose cells are all hidden is no block: the body keeps
    // nothing of it.
    let style = format!(
        "{TEMPLATES}\n\
         render example as table {{ body: grid(\"a\", \"b\", columns: 2); }}\n\
         example {{ template: table; }}\n\
         cell {{ display: none; }}\n"
    );
    let content = format!("{CONTENT}\n#example[#statement[A] #solution[B]]\n");
    let world = world(&style, &content);
    let styled = styles(&world);
    let example = styled
        .nodes()
        .into_iter()
        .find(|n| matches!(&n.name, NodeName::Element(e) if e.to_string() == "project.example"))
        .unwrap();
    let body = example.template.as_ref().unwrap().body.as_ref().unwrap();
    assert!(
        !body
            .iter()
            .any(|piece| matches!(piece, folio::style::Piece::Block(_))),
        "{body:?}"
    );
}

/// The cells of a template's grid are each other's siblings: `+` sees the
/// cells before a cell, with their columns, as in a grid of the document
/// (SPEC §5.1, §5.3, #539).
#[test]
fn template_grid_cells_are_siblings() {
    let pt = |n| Some(folio_component::Value::Length(folio_component::Abs::pt(n)));
    let grid = "grid(strong(\"a\"), strong(\"b\"), strong(\"c\"), columns: 2)";
    // Every cell after the first.
    assert_eq!(
        template_cell_texts(grid, "cell + cell { indent: 5pt; }\n"),
        [pt(0.0), pt(5.0), pt(5.0)]
    );
    // The cell after one in column 2: `c`, which starts the second row.
    assert_eq!(
        template_cell_texts(grid, "cell:nth-col(2) + cell { indent: 5pt; }\n"),
        [pt(0.0), pt(0.0), pt(5.0)]
    );
    // Two cells back, and as the context of what a cell holds.
    assert_eq!(
        template_cell_texts(
            grid,
            "cell:nth-col(1) + cell + cell > strong { indent: 5pt; }\n"
        ),
        [pt(0.0), pt(0.0), pt(5.0)]
    );
    // A cell hidden by the cells before it takes no column, so `c` moves
    // up into column 2; one shown again by a later rule is kept.
    assert_eq!(
        template_cell_texts(
            grid,
            "cell + cell { display: none; }\n\
             cell + cell + cell { display: block; }\n\
             cell:nth-col(2) { indent: 5pt; }\n"
        ),
        [pt(0.0), pt(5.0)]
    );
    // A cell hidden without columns stays hidden, though a rule that sees
    // the column of the cell before it shows it.
    assert_eq!(
        template_cell_texts(
            grid,
            "cell + cell { display: none; }\n\
             cell:nth-col(1) + cell { display: block; }\n"
        ),
        [pt(0.0)]
    );
}

/// The expansion of the example's template under `rules`, written out:
/// blocks as their kind around what they hold, text as itself, slots and
/// fields by name; the header, if any, first after `H:`.
fn expansion_shape(template: &str, rules: &str) -> String {
    fn write(pieces: &[folio::style::Piece], out: &mut String) {
        for piece in pieces {
            match piece {
                folio::style::Piece::Text { text, .. } => out.push_str(text),
                folio::style::Piece::Slot { name, .. } => out.push_str(&format!("slot({name})")),
                folio::style::Piece::Field { name, .. } => out.push_str(&format!("field({name})")),
                folio::style::Piece::Block(block) => {
                    out.push_str(&format!("{:?}[", block.kind));
                    write(&block.children, out);
                    out.push(']');
                }
                _ => out.push('?'),
            }
        }
    }
    let style = format!("{TEMPLATES}\n{template}\nexample {{ template: shape; }}\n{rules}");
    let content = format!("{CONTENT}\n#example[#statement[A] #solution[B]]\n");
    let world = world(&style, &content);
    let styled = styles(&world);
    let example = styled
        .nodes()
        .into_iter()
        .rev()
        .find(|n| matches!(&n.name, NodeName::Element(e) if e.to_string() == "project.example"))
        .unwrap();
    let expansion = example.template.as_ref().unwrap();
    let mut out = String::new();
    if let Some(header) = &expansion.header {
        out.push_str("H:");
        write(&header.items, &mut out);
        out.push(' ');
    }
    write(expansion.body.as_ref().unwrap(), &mut out);
    out
}

/// What a template makes is left out, with what it holds, where it
/// computes `display: none`: a header, a box, a rule, a row, a stack or a
/// grid, `strong`, `emph` and a badge; a badge alone in a row's cell
/// leaves the cell empty, and a layout left with nothing is no block
/// (SPEC §5.3, #741).
#[test]
fn template_nodes_hidden_by_display_none_are_left_out() {
    let template = "render example as shape {\n  \
                    header: \"Head\";\n  \
                    body: box(\"a\") rule() stack(\"b\") grid(\"c\", columns: 1) \
                    strong(\"d\") emph(\"e\") row(badge(\"f\"), \"g\");\n}";
    let shape = |rules: &str| expansion_shape(template, rules);
    assert_eq!(
        shape(""),
        "H:Head Box[a]Rule[]Box[Box[b]]Grid[Cell[c]]deRow[Cell[f]Cell[g]]"
    );
    assert_eq!(
        shape("example > header { display: none; }\n"),
        "Box[a]Rule[]Box[Box[b]]Grid[Cell[c]]deRow[Cell[f]Cell[g]]"
    );
    assert_eq!(
        shape(
            "example > box, example > rule, example > stack, example grid, \
             example strong, example emph { display: none; }\n"
        ),
        "H:Head Row[Cell[f]Cell[g]]"
    );
    assert_eq!(
        shape("example > row { display: none; }\n"),
        "H:Head Box[a]Rule[]Box[Box[b]]Grid[Cell[c]]de"
    );
    // A cell or item left empty: a stack leaves the item out, a grid keeps
    // the cell in its column, and a layout left with nothing is no block.
    assert_eq!(
        expansion_shape(
            "render example as shape { body: stack(box(\"x\"), \"b\") \
             grid(box(\"y\"), \"c\", columns: 2) grid(box(\"z\"), columns: 1); }",
            "example box { display: none; }\n"
        ),
        "Box[Box[b]]Grid[Cell[]Cell[c]]"
    );
    // Through an alignment too, and a row's `space(..)` cells do not keep
    // a row whose other cells hiding empties.
    assert_eq!(
        expansion_shape(
            "render example as shape { body: stack(align-center(box(\"x\")), \"b\") \
             row(strong(\"x\"), space(4mm), strong(\"y\")) \"end\"; }",
            "example box, example strong { display: none; }\n"
        ),
        "Box[Box[b]]end"
    );
    // A layout empty for another reason than hiding, such as an unset
    // field, is kept as it was.
    assert_eq!(
        expansion_shape(
            "render example as shape { body: \
             stack(grid(field(title), field(title), columns: 2)) box(\"x\"); }",
            "example > box { display: none; }\n"
        ),
        "Box[Box[Grid[Cell[]Cell[]]]]"
    );
    // A box or an alignment hiding empties is left out as well.
    assert_eq!(
        expansion_shape(
            "render example as shape { body: box(strong(\"x\")) align-end(emph(\"y\")) \"end\"; }",
            "example strong, example emph { display: none; }\n"
        ),
        "end"
    );
    assert_eq!(
        shape("example badge { display: none; }\n"),
        "H:Head Box[a]Rule[]Box[Box[b]]Grid[Cell[c]]deRow[Cell[]Cell[g]]"
    );
}

/// A slot that a hidden node of a template holds is not placed, so the
/// variant leaves the part out (SPEC §5.3, #741).
#[test]
fn slots_in_hidden_template_nodes_are_not_placed() {
    let template = "render example as shape { body: box(slot(statement)) slot(solution); }";
    let style = format!(
        "{TEMPLATES}\n{template}\nexample {{ template: shape; }}\n\
         example > box {{ display: none; }}\n"
    );
    let content = format!("{CONTENT}\n#example[#statement[Hidden words] #solution[Shown words]]\n");
    let world = world(&style, &content);
    let shown: Vec<String> = text(&world)
        .paragraphs
        .iter()
        .map(|p| p.shaped.text().to_string())
        .collect();
    assert!(shown.iter().any(|t| t == "Shown words"), "{shown:?}");
    assert!(!shown.iter().any(|t| t == "Hidden words"), "{shown:?}");
}

/// `word(key)` shows a word in the language of the element's text: the
/// core's for a built-in or project element; a key no one gives is an
/// error (SPEC §5.3, D-479-1).
#[test]
fn word_shows_a_word_in_the_language_of_the_text() {
    let shown = |lang: &str| {
        let style = format!(
            "{TEMPLATES}\n\
             render example as words {{ body: word(continued) slot(statement); }}\n\
             example {{ template: words; lang: \"{lang}\"; }}\n"
        );
        let content = format!("{CONTENT}\n#example[#statement[A] #solution[B]]\n");
        let world = world(&style, &content);
        text(&world)
            .paragraphs
            .iter()
            .map(|p| p.shaped.text().to_string())
            .collect::<Vec<_>>()
    };
    assert!(
        shown("en").iter().any(|p| p == "(cont.)"),
        "{:?}",
        shown("en")
    );
    assert!(
        shown("pl").iter().any(|p| p == "(cd.)"),
        "{:?}",
        shown("pl")
    );

    let style = format!(
        "{TEMPLATES}\nrender example as words {{ body: word(nonsense); }}\n\
         example {{ template: words; }}\n"
    );
    let content = format!("{CONTENT}\n#example[#statement[A] #solution[B]]\n");
    let world = world(&style, &content);
    let diagnostics = folio::compile(&world, Target::Pdf, exam().as_ref())
        .unwrap()
        .diagnostics;
    assert!(
        diagnostics
            .iter()
            .any(|d| d.message.contains("no word `nonsense`")),
        "{diagnostics:?}"
    );
    // A word another component gives is not the element's.
    let style = format!(
        "{TEMPLATES}\nrender example as words {{ body: word(total-for); }}\n\
         example {{ template: words; }}\n"
    );
    let other = self::world(&style, &content);
    let diagnostics = folio::compile(&other, Target::Pdf, exam().as_ref())
        .unwrap()
        .diagnostics;
    assert!(
        diagnostics
            .iter()
            .any(|d| d.message.contains("no word `total-for`")),
        "{diagnostics:?}"
    );
}

/// `slot(s, element)` places only the instances of `element` in
/// slot `s`, and the template's `slot(s)` the rest; an inline element's
/// template cannot use it, and an unknown element is an error (D-478-1).
#[test]
fn slot_with_an_element_places_only_its_instances() {
    let content = "#element boxed(flag: bool = false) {\n  kind: block\n  body: blocks\n}\n\n#boxed[\n  \
                   First words.\n\n  - Middle item\n\n  Last words.\n]\n";
    let style = "render boxed { body: grid(slot(), slot(body, list), columns: 2); }\n";
    let world = world(style, content);
    let shown: Vec<String> = text(&world)
        .paragraphs
        .iter()
        .map(|p| p.shaped.text().to_string())
        .collect();
    // Each paragraph once: the list in its own cell, after the text
    // it stood between.
    assert_eq!(
        shown
            .iter()
            .filter(|p| p.as_str() == "First words.")
            .count(),
        1,
        "{shown:?}"
    );
    assert_eq!(
        shown.iter().filter(|p| p.as_str() == "Last words.").count(),
        1,
        "{shown:?}"
    );
    let at = |text: &str| shown.iter().position(|p| p.ends_with(text)).unwrap();
    assert!(at("Last words.") < at("Middle item"), "{shown:?}");

    let errors = |style: &str| {
        let world = self::world(style, content);
        folio::compile(&world, Target::Pdf, exam().as_ref())
            .unwrap()
            .diagnostics
            .into_iter()
            .map(|d| d.message.to_string())
            .collect::<Vec<_>>()
    };
    let unknown = errors("render boxed { body: slot(body, nosuch); }\n");
    assert!(
        unknown
            .iter()
            .any(|m| m.contains("unknown element `nosuch`")),
        "{unknown:?}"
    );
    let inline = errors("render strong { body: slot(body, emph); }\n");
    // It needs a plain `slot(s)` in the body, cannot stand in a trailer,
    // and cannot take an inline element.
    let alone = errors("render boxed { body: slot(body, list); }\n");
    assert!(
        alone.iter().any(|m| m.contains("but not the rest")),
        "{alone:?}"
    );
    let trailer = errors("boxed { trailer: slot(body, list); }\n");
    assert!(
        trailer.iter().any(|m| m.contains("a trailer cannot")),
        "{trailer:?}"
    );
    let inline_element = errors("render boxed { body: slot() slot(body, strong); }\n");
    assert!(
        inline_element
            .iter()
            .any(|m| m.contains("is an inline element")),
        "{inline_element:?}"
    );
    // A `slot(s, element)` in a condition that fails takes nothing: the
    // plain `slot()` keeps the list.
    let style = "render boxed { body: slot() slot(body, list) if field(flag); }\n";
    assert!(errors(style).is_empty(), "{:?}", errors(style));
    let world = self::world(style, content);
    let shown: Vec<String> = text(&world)
        .paragraphs
        .iter()
        .map(|p| p.shaped.text().to_string())
        .collect();
    assert!(
        shown.iter().any(|p| p.ends_with("Middle item")),
        "{shown:?}"
    );
    // Where the plain `slot()` is left out, `slot(body, list)` places
    // nothing either: no content is set twice, or kept but not shown.
    let style = "render boxed { body: slot() if field(flag) slot(body, list); }\n";
    let world = self::world(style, content);
    let shown: Vec<String> = text(&world)
        .paragraphs
        .iter()
        .map(|p| p.shaped.text().to_string())
        .collect();
    assert!(
        !shown
            .iter()
            .any(|p| p.ends_with("Middle item") || p == "First words."),
        "{shown:?}"
    );
    assert!(
        inline
            .iter()
            .any(|m| m.contains("inline element's template")),
        "{inline:?}"
    );
}
