//! Lengths relative to the root font size (SPEC §4.4, D-1635-1): `rem` is
//! the `doc` element's font size wherever it is written, its pages' and
//! headers' included, and on a slide on another slide master than the
//! deck's, that slide's, its master's body.

use folio::style::{ComputedStyle, NodeName, StyledNode};
use folio::{Abs, Name, Target, World};
use folio_component::Value;

/// Whether a node is an element of a name.
fn is(node: &StyledNode, element: &str) -> bool {
    matches!(&node.name, NodeName::Element(name) if name.to_string() == element)
}

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                        lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n\n\
                        [variants.notes]\ntargets = [\"pdf\"]\n\n\
                        [variants.large]\ntargets = [\"pdf\"]\n\
                        styles = [\"styles/large.fsty\"]\n";

fn world(sheet: &str, large: &str, text: &str) -> World {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("styles/main.fsty", sheet).unwrap();
    world.set_source("styles/large.fsty", large).unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

fn styled(world: &World, variant: &str) -> folio::style::Styled {
    let variant = Name::new(variant).unwrap();
    let compiled = folio::compile(world, Target::Pdf, Some(&variant)).unwrap();
    assert!(!compiled.has_errors(), "{:?}", compiled.diagnostics);
    folio::styles(world, Target::Pdf, Some(&variant))
        .unwrap()
        .unwrap()
}

fn pt(value: f64) -> Option<Value> {
    Some(Value::Length(Abs::pt(value)))
}

/// The value of a property of the first node of an element.
fn first(styled: &folio::style::Styled, element: &str, property: &str) -> Option<Value> {
    let node = styled
        .nodes()
        .into_iter()
        .find(|n| is(n, element))
        .unwrap_or_else(|| panic!("no `{element}`"));
    styled.value(node, property).cloned()
}

fn of(styled: &folio::style::Styled, style: &ComputedStyle, property: &str) -> Option<Value> {
    let props = &styled.properties;
    style.value(props, props.builtin(property)).cloned()
}

const SHEET: &str = "doc { font-size: 10pt; }\n\
                     heading { font-size: 16pt; padding-start: 2rem; space-after: 1rem + 1em; }\n\
                     paragraph { font-size: 8.5pt; padding-start: 2rem; }\n\
                     page { margin-top: 3rem; }\n\
                     page header { content: \"Notes\"; font-size: 0.8rem; }\n";

#[test]
fn rem_is_the_documents_font_size_wherever_it_is_written() {
    let world = world(SHEET, "", "= Forces\n\nA force is a push or a pull.\n");
    let styled = styled(&world, "notes");
    // The same padding in a 16pt heading and an 8.5pt paragraph.
    assert_eq!(first(&styled, "heading", "padding-start"), pt(20.0));
    assert_eq!(first(&styled, "paragraph", "padding-start"), pt(20.0));
    // `em` and `rem` add up: 10pt + 16pt.
    assert_eq!(first(&styled, "heading", "space-after"), pt(26.0));
    // Pages and their headers take the document's size too.
    let master = styled.master(None, false, false);
    assert_eq!(of(&styled, &master.page, "margin-top"), pt(30.0));
    assert_eq!(of(&styled, &master.header, "font-size"), pt(8.0));
}

#[test]
fn a_large_print_copy_changes_the_root_size_alone() {
    let world = world(
        SHEET,
        "doc { font-size: 1.5rem; }\n",
        "= Forces\n\nA force is a push or a pull.\n",
    );
    // The document's own `rem` is the initial font size, as CSS's root's
    // is: 1.5 × 10pt, the size the main sheet gives it, is not taken, for
    // an overlay replaces the declaration; 1.5 × 11pt, the initial size.
    let styled = styled(&world, "large");
    assert_eq!(first(&styled, "doc", "font-size"), pt(16.5));
    assert_eq!(first(&styled, "paragraph", "padding-start"), pt(33.0));
    let master = styled.master(None, false, false);
    assert_eq!(of(&styled, &master.page, "margin-top"), pt(49.5));
    // The pages are laid out with it.
    let variant = Name::new("large").unwrap();
    let pages = folio::pages(&world, Target::Pdf, Some(&variant))
        .unwrap()
        .unwrap();
    assert_eq!(pages.pages[0].master.body.origin.y, Abs::pt(49.5));
}

#[test]
fn rem_in_scripts_and_content_overrides() {
    let text = "#let gap = 2rem\n\n\
                #styled(padding-start: gap)[A gap of two root sizes.]\n\n\
                #let half = 1rem / 2rem\n\n\
                #half and #repr(1em + 2rem)\n";
    let world = world(
        "doc { font-size: 12pt; }\nparagraph { font-size: 9pt; }\n",
        "",
        text,
    );
    let styled = styled(&world, "notes");
    let padded = styled
        .nodes()
        .into_iter()
        .find(|n| styled.value(n, "padding-start") == pt(24.0).as_ref());
    assert!(padded.is_some(), "no node has a padding of 2rem");
    let pages = folio::pages(&world, Target::Pdf, Name::new("notes").as_ref())
        .unwrap()
        .unwrap();
    let mut text = String::new();
    fn walk(fragment: &folio::Fragment, out: &mut String) {
        for (_, item) in &fragment.items {
            match item {
                folio::FragmentItem::Group(group) => walk(group, out),
                folio::FragmentItem::Text(run) => {
                    out.push_str(&run.text);
                    out.push(' ');
                }
                _ => {}
            }
        }
    }
    walk(&pages.pages[0].fragment, &mut text);
    assert!(text.contains("0.5"), "{text}");
    assert!(text.contains("1.0em + 2.0rem"), "{text}");
}

#[test]
fn a_negative_rem_part_is_refused_where_a_length_must_be_positive() {
    let mut world = world("paragraph { font-size: 1rem - 1em; }\n", "", "Text.\n");
    let compiled = folio::compile(&world, Target::Pdf, Name::new("notes").as_ref()).unwrap();
    assert!(
        compiled
            .diagnostics
            .iter()
            .any(|d| d.message.contains("a font size must be positive")),
        "{:?}",
        compiled.diagnostics
    );
    world
        .set_source("styles/main.fsty", "paragraph { font-size: 1.2rem; }\n")
        .unwrap();
    let styled = styled(&world, "notes");
    assert!(
        (match first(&styled, "paragraph", "font-size") {
            Some(Value::Length(size)) => size.to_pt(),
            _ => 0.0,
        } - 13.2)
            .abs()
            < 1e-9
    );
}

/// Two slide masters: the deck's, `Plain`, with 20pt body text, and
/// `Wide`, with 24pt.
const SLIDES: &str = "slide-master \"Wide\" { slide-size: 16:9; body { font-size: 24pt; } }\n\
                      slide-master \"Plain\" { slide-size: 16:9; body { font-size: 20pt; } }\n\
                      doc { presentation: deck; slide-master: \"Plain\"; }\n\
                      slide.wide { slide-master: \"Wide\"; padding-start: 1rem; }\n\
                      paragraph { font-size: 12pt; padding-start: 1rem; }\n";

#[test]
fn rem_on_slides_is_the_slide_masters_body_size() {
    let text = "#slide[On the deck's master.]\n\n#slide(class: \"wide\")[On another master.]\n";
    let world = world(SLIDES, "", text);
    let styled = styled(&world, "notes");
    let paddings: Vec<_> = styled
        .nodes()
        .into_iter()
        .filter(|n| is(n, "paragraph"))
        .map(|n| styled.value(n, "padding-start").cloned())
        .collect();
    assert_eq!(paddings, [pt(20.0), pt(24.0)]);
    // The slide's own declarations take its own size, as its content does.
    assert_eq!(
        styled
            .nodes()
            .into_iter()
            .filter(|n| is(n, "slide"))
            .map(|n| styled.value(n, "padding-start").cloned())
            .collect::<Vec<_>>(),
        [Some(Value::Auto), pt(24.0)]
    );
}

#[test]
fn the_roots_own_properties_take_its_own_size() {
    // As in CSS: `rem` in the root's font size is the initial size, and in
    // its other properties its own font size.
    let world = world(
        "doc { font-size: 2rem; padding-start: 1rem; }
",
        "",
        "Text.
",
    );
    let styled = styled(&world, "notes");
    assert_eq!(first(&styled, "doc", "font-size"), pt(22.0));
    assert_eq!(first(&styled, "doc", "padding-start"), pt(22.0));
}
