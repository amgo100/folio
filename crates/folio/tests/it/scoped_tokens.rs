//! Tokens set for a subtree (SPEC §5.1, D-1636-1): a rule sets a token for
//! the elements it matches and everything inside them, as CSS custom
//! properties inherit, so one rule per slide mode recolours every
//! component inside the slide. A token defined in terms of a set token
//! follows it there. The Office theme keeps the global value.

use std::io::{Cursor, Read};

use folio::style::{NodeName, Styled, StyledNode};
use folio::{Name, Target, World};
use folio_component::{Color, Value};

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                        lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n\n\
                        [variants.notes]\ntargets = [\"pdf\", \"pptx\"]\n";

fn project(sheet: &str, text: &str) -> World {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("styles/main.fsty", sheet).unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

fn variant() -> Option<Name> {
    Name::new("notes")
}

fn messages(world: &World) -> Vec<String> {
    folio::compile(world, Target::Pdf, variant().as_ref())
        .unwrap()
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        .collect()
}

fn styled(world: &World) -> Styled {
    let found = messages(world);
    assert!(found.is_empty(), "{found:?}");
    folio::styles(world, Target::Pdf, variant().as_ref())
        .unwrap()
        .unwrap()
}

fn is(node: &StyledNode, element: &str) -> bool {
    matches!(&node.name, NodeName::Element(name) if name.to_string() == element)
}

/// A property of each node of an element, in document order.
fn each(styled: &Styled, element: &str, property: &str) -> Vec<Option<Value>> {
    styled
        .nodes()
        .into_iter()
        .filter(|n| is(n, element))
        .map(|n| styled.value(n, property).cloned())
        .collect()
}

fn rgb(hex: u32) -> Option<Value> {
    Some(Value::Color(Color::rgba(
        (hex >> 16) as u8,
        (hex >> 8) as u8,
        hex as u8,
        255,
    )))
}

const MODES: &str = "$mode-listen: #2060c0;\n\
                     $mode-solo: #c03020;\n\
                     $mode: $mode-listen;\n\
                     $mode-ink: $mode;\n\
                     section.solo { $mode: $mode-solo; }\n\
                     heading { color: $mode; }\n\
                     strong { color: $mode-ink; }\n";

const TEXT: &str = "= Listen\n\nA *word*.\n\n\
                    #section(class: \"solo\")[= Solo\n\nA *word*.\n\n== Inside\n\nMore.]\n\n\
                    = After\n\nA *word*.\n";

#[test]
fn a_rule_sets_a_token_for_its_subtree() {
    let world = project(MODES, TEXT);
    let styled = styled(&world);
    // The solo section's headings, the nested one too, take its mode; the
    // headings before and after it take the global one.
    assert_eq!(
        each(&styled, "heading", "color"),
        [rgb(0x2060c0), rgb(0xc03020), rgb(0xc03020), rgb(0x2060c0)]
    );
    // A token defined in terms of the set one follows it (D-1636-1).
    assert_eq!(
        each(&styled, "strong", "color"),
        [rgb(0x2060c0), rgb(0xc03020), rgb(0x2060c0)]
    );
}

#[test]
fn a_higher_rule_wins_and_an_inner_one_overrides() {
    let sheet = format!(
        "{MODES}$mode-talk: #20a040;\n\
         section {{ $mode: $mode-talk; }}\n\
         section.inner {{ $mode: $mode-listen; }}\n"
    );
    let text = "#section(class: \"solo\")[= Solo\n\n\
                #section(class: \"inner\")[== Inner\n\nText.]]\n";
    let world = project(&sheet, text);
    let styled = styled(&world);
    // `section.solo` outranks `section`; the inner section sets its own.
    assert_eq!(
        each(&styled, "heading", "color"),
        [rgb(0xc03020), rgb(0x2060c0)]
    );
}

#[test]
fn a_set_token_takes_the_value_around_it() {
    // `$gap: $gap * 2` doubles the gap around the element: no cycle.
    let sheet = "$gap: 4pt;\nsection { $gap: $gap * 2; }\nparagraph { space-before: $gap; }\n";
    let text = "Out.\n\n#section[= A\n\nOne.\n\n#section[== B\n\nTwo.]]\n";
    let world = project(sheet, text);
    let styled = styled(&world);
    let pt = |v: f64| Some(Value::Length(folio::Abs::pt(v)));
    assert_eq!(
        each(&styled, "paragraph", "space-before"),
        [pt(4.0), pt(8.0), pt(16.0)]
    );
}

#[test]
fn unknown_tokens_and_cycles_are_reported_as_before() {
    let world = project("section { $nowhere: #ff0000; }\n", "#section[= A]\n");
    let found = messages(&world);
    assert!(
        found.iter().any(|m| m == "unknown token `$nowhere`"),
        "{found:?}"
    );
    let world = project(
        "$mode: #ff0000;\nsection { $mode: $missing; }\n",
        "#section[= A]\n",
    );
    let found = messages(&world);
    assert!(
        found.iter().any(|m| m == "unknown token `$missing`"),
        "{found:?}"
    );
    let world = project(
        "$a: $b;\n$b: $a;\nsection { $a: #ff0000; }\n",
        "#section[= A]\n",
    );
    let found = messages(&world);
    assert!(
        found
            .iter()
            .any(|m| m == "token `$a` is defined in terms of itself"),
        "{found:?}"
    );
    // A slide master and a rule in content set none.
    let world = project(
        "$mode: #ff0000;\n",
        "#rule section { $mode: #00ff00; }\n\n#section[= A]\n",
    );
    let found = messages(&world);
    assert!(
        found
            .iter()
            .any(|m| m == "a scoped rule in content cannot set a token"),
        "{found:?}"
    );
}

#[test]
fn the_office_theme_keeps_the_global_value() {
    let sheet = format!("{MODES}@export theme {{ accent1: $mode; }}\n");
    let world = project(&sheet, TEXT);
    let styled = styled(&world);
    assert_eq!(each(&styled, "heading", "color")[1], rgb(0xc03020));
    let compiled = folio::compile(&world, Target::Pptx, variant().as_ref()).unwrap();
    let bytes = compiled.output.expect("a PPTX build writes a file");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    let mut theme = String::new();
    archive
        .by_name("ppt/theme/theme1.xml")
        .unwrap()
        .read_to_string(&mut theme)
        .unwrap();
    let accent = &theme[theme.find("<a:accent1>").expect("an accent1 slot")..];
    assert!(
        accent[..accent.find("</a:accent1>").unwrap()].contains("2060C0"),
        "{accent}"
    );
}

/// The style panel lists a token a rule sets beside its properties, by its
/// name as written, and sets it in place.
#[test]
fn the_style_panel_sees_a_scoped_token() {
    use folio::style_edit::{self, RuleRef};
    let sheet = "$ink: #000000;\n\nstrong {\n  $ink: #c02020;\n  color: $ink;\n}\n";
    let mut world = project(sheet, "Some *strong* text.\n");
    let rules = style_edit::rules(&world, "styles/main.fsty").unwrap();
    let strong = rules.iter().find(|r| r.selector == "strong").unwrap();
    let names: Vec<&str> = strong
        .declarations
        .iter()
        .map(|d| d.property.as_str())
        .collect();
    assert_eq!(names, ["$ink", "color"]);
    assert_eq!(strong.declarations[0].value, "#c02020");
    let at = RuleRef::At {
        path: "styles/main.fsty".into(),
        start: strong.range.start,
    };
    let change = style_edit::set_declaration(&world, &at, "$ink", Some("#2060c0")).unwrap();
    let file = &change.files[0];
    let mut text = world.source(&file.path).unwrap().text().to_owned();
    text.replace_range(file.range.clone(), &file.text);
    assert!(text.contains("$ink: #2060c0;"), "{text}");
    world.set_source("styles/main.fsty", &text).unwrap();
    assert_eq!(each(&styled(&world), "strong", "color"), [rgb(0x2060c0)]);
}

/// The paragraphs' texts of the build.
fn texts(world: &World) -> Vec<String> {
    folio::text(world, Target::Pdf, variant().as_ref())
        .unwrap()
        .unwrap()
        .paragraphs
        .iter()
        .map(|p| p.shaped.text().to_string())
        .collect()
}

/// A render template and a block trailer that use a token draw, in a
/// subtree that sets it, with its value there.
#[test]
fn templates_and_trailers_follow_the_scope() {
    let sheet = "$mark: \"OUT\";\n\
                 section.solo { $mark: \"IN\"; }\n\
                 heading { trailer: text($mark); }\n\
                 render figure { header: text($mark); body: slot(); }\n";
    let text = "= Before\n\n#figure[Ball]\n\n\
                #section(class: \"solo\")[= Solo\n\n#figure[Bat]]\n\n= After\n";
    let world = project(sheet, text);
    let found = messages(&world);
    assert!(found.is_empty(), "{found:?}");
    let texts = texts(&world);
    let with = |mark: &str| texts.iter().filter(|t| t.contains(mark)).count();
    // Two headings and a figure outside, a heading and a figure inside.
    assert_eq!((with("OUT"), with("IN")), (3, 2), "{texts:?}");
    assert!(
        texts.iter().any(|t| t.contains("Solo") && t.contains("IN")),
        "{texts:?}"
    );
}

/// Only a style rule sets a token, and not one on pages, steps or states.
#[test]
fn tokens_set_where_no_subtree_takes_them_are_errors() {
    for (sheet, message) in [
        (
            "$mark: \"A\";\nrender figure { $mark: \"B\"; body: slot(); }\n",
            "only a style rule can set a token",
        ),
        (
            "$mark: \"A\";\npage { $mark: \"B\"; }\n",
            "a page rule cannot set a token",
        ),
        (
            "$ink: #000000;\nslide:step(2) { $ink: #ff0000; }\n",
            "a `:step` rule cannot set a token",
        ),
    ] {
        let world = project(sheet, "#figure[A]\n");
        let found = messages(&world);
        assert!(found.iter().any(|m| m == message), "{sheet}: {found:?}");
    }
}

/// A component with an element `item` and a render template for it whose
/// header shows a token, the same length in every component.
struct Marked {
    namespace: &'static str,
    parts: &'static str,
}

impl folio_component::Component for Marked {
    fn manifest(&self) -> folio_component::ComponentManifest {
        folio_component::ComponentManifest::new(
            folio_component::ComponentName::new(self.namespace).unwrap(),
            semver::Version::new(0, 0, 0),
            [Target::Pdf],
        )
    }

    fn declarations(&self) -> folio_component::Declarations {
        let name = |n: &str| Name::new(n).unwrap();
        let mut item =
            folio_component::ElementSchema::new(name("item"), folio_component::ElementKind::Block);
        item.body = folio_component::Body::Content(folio_component::ContentKind::Blocks);
        let mut declarations = folio_component::Declarations::new();
        declarations.elements = ecow::EcoVec::from([item]);
        declarations.templates =
            ecow::EcoVec::from([folio_component::TemplateDecl::new(name("item"), self.parts)]);
        declarations
    }
}

/// Two components' templates at the same place of their own text, both
/// using tokens, each draw their own in a subtree that sets them (#1662).
#[test]
fn components_templates_at_the_same_place_stay_apart() {
    let mut registry = folio::Registry::new();
    registry
        .register(Marked {
            namespace: "alpha",
            parts: "header: text($ma); body: slot();",
        })
        .unwrap();
    registry
        .register(Marked {
            namespace: "beta",
            parts: "header: text($mb); body: slot();",
        })
        .unwrap();
    let manifest = format!(
        "{MANIFEST}\n[components]\nalpha = {{ version = \"0.0.0\" }}\nbeta = {{ version = \"0.0.0\" }}\n"
    );
    let mut world = World::builder()
        .components(registry)
        .build(&manifest, None)
        .unwrap();
    world
        .set_source(
            "styles/main.fsty",
            "$ma: \"A-OUT\";\n$mb: \"B-OUT\";\nsection.solo { $ma: \"A-IN\"; $mb: \"B-IN\"; }\n",
        )
        .unwrap();
    world
        .set_source(
            "main.fol",
            "= Before\n\n#alpha.item[x]\n\n#beta.item[y]\n\n\
             #section(class: \"solo\")[= Solo\n\n#alpha.item[x]\n\n#beta.item[y]]\n",
        )
        .unwrap();
    let found = messages(&world);
    assert!(found.is_empty(), "{found:?}");
    let texts = texts(&world);
    for mark in ["A-OUT", "B-OUT", "A-IN", "B-IN"] {
        assert_eq!(
            texts.iter().filter(|t| t.contains(mark)).count(),
            1,
            "{mark}: {texts:?}"
        );
    }
}

/// The `strong` colours each step of a deck's first slides restyles, in
/// document order.
fn step_colors(world: &World, step: usize) -> Vec<Vec<Option<Value>>> {
    let steps = folio::steps(world, Target::Pdf, variant().as_ref())
        .unwrap()
        .unwrap();
    let styled = folio::styles(world, Target::Pdf, variant().as_ref())
        .unwrap()
        .unwrap();
    let props = &styled.properties;
    steps
        .slides
        .iter()
        .map(|slide| {
            slide.steps[step]
                .restyled
                .iter()
                .map(|(_, style)| style.value(props, props.builtin("color")).cloned())
                .collect()
        })
        .collect()
}

#[test]
fn a_step_rule_takes_the_token_its_slide_sets() {
    // `:step` rules are applied by the walk that sets tokens for a
    // subtree, so on a `.solo` slide the step's colour is the solo mode's
    // (#1661).
    let world = project(
        "$mode: #2060c0;\nslide.solo { $mode: #c03020; }\nstrong:step(2) { color: $mode; }\n",
        "#slide[A *word*. #pause\n\nMore.]\n\n#slide(class: \"solo\")[A *word*. #pause\n\nMore.]\n",
    );
    let found = messages(&world);
    assert!(found.is_empty(), "{found:?}");
    assert_eq!(
        step_colors(&world, 1),
        [vec![rgb(0x2060c0)], vec![rgb(0xc03020)]]
    );
}
