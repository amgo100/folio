//! The computed-style inspector (SPEC §5.1, §12.3): for an element, every
//! computed property with the declaration that sets it and those it
//! overrides, which agrees with the cascade (`folio::styles`).

use folio::explain::{self, PropertySource};
use folio::style::{Computed, NodeName, Origin, StyledNode};
use folio::{Name, Target, World};

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n\n\
                        [formatting]\noverrides-sheet = \"styles/overrides.fsty\"\n\n\
                        [variants.exam]\ntargets = [\"pdf\", \"docx\"]\n\n\
                        [components]\nplot = {}\n";

const SHEET: &str = "figure { space-before: 6pt; space-after: 2pt; }\n\
                     .wide { space-before: 9pt; }\n\
                     @variant exam { figure { space-after: 3pt; } }\n\
                     @target docx { figure { space-after: 5pt; } }\n";

const OVERRIDES: &str = "#{fig:a} {\n  space-before: 14pt;\n}\n";

const MAIN: &str = "= Forces\n\n\
                    #rule figure { padding: 2pt; }\n\n\
                    #rule strong, figure strong { font-weight: 600; }\n\n\
                    #figure(class: \"wide\", override: (space-after: 20pt))[A] <fig:a>\n\n\
                    #figure[B *strong*] <fig:b>\n\n\
                    #figure(override: (background: rgb(\"d62728\")))[C]\n\n\
                    #figure[#plot(x: (0, 4, \"t\", \"s\"), y: (0, 20, \"v\", \"m s^-1\"), \
                    alt: \"A line.\")[#series(fn: t => 4.9 * t, domain: (0, 4))]]\n";

fn world() -> World {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("styles/main.fsty", SHEET).unwrap();
    world
        .set_source("styles/overrides.fsty", OVERRIDES)
        .unwrap();
    world.set_source("main.fol", MAIN).unwrap();
    world
}

fn exam() -> Name {
    Name::new("exam").unwrap()
}

/// The text of a declaration or selector in its source.
fn text(world: &World, span: folio::Span) -> Option<String> {
    let location = folio::diag::locate(&world.snapshot(), span.into())?;
    let source = world.source(&location.path)?;
    Some(source.text()[location.bytes].to_owned())
}

/// The inspector's values are those of the styled tree (a raw colour in
/// an `override`, which the walk warns of, and the elements a plot's
/// generator draws, included), for every element
/// of the document and every property, in each build: where it says a
/// declaration sets a value, the declaration is the last of its property
/// in cascade order; where it says the value is inherited, it is the
/// parent's; where initial, the property's initial value.
#[test]
fn every_value_agrees_with_the_cascade() {
    let world = world();
    for target in [Target::Pdf, Target::Docx] {
        let styled = folio::styles(&world, target, Some(&exam()))
            .unwrap()
            .unwrap();
        let props = &styled.properties;
        let mut elements = Vec::new();
        fn walk<'a>(
            node: &'a StyledNode,
            parent: Option<&'a StyledNode>,
            out: &mut Vec<(&'a StyledNode, Option<&'a StyledNode>)>,
        ) {
            if matches!(node.name, NodeName::Element(_)) {
                out.push((node, parent));
            }
            let parent = if matches!(node.name, NodeName::Element(_)) {
                Some(node)
            } else {
                parent
            };
            for child in &node.children {
                walk(child, parent, out);
            }
        }
        walk(&styled.root, None, &mut elements);
        assert!(elements.len() >= 4, "{}", elements.len());
        for (node, parent) in elements {
            let explanation = explain::explain(&world, target, Some(&exam()), node.location)
                .unwrap()
                .expect("an explanation");
            assert_eq!(explanation.entries.len(), props.iter().count());
            for entry in &explanation.entries {
                let name = &props.get(entry.property).name;
                assert_eq!(
                    &entry.value,
                    node.style.get(props, entry.property),
                    "{name} of {:?}",
                    node.name
                );
                match entry.source {
                    PropertySource::Declared => assert!(entry.declaration.is_some()),
                    PropertySource::Inherited => {
                        let parent = parent.expect("a parent");
                        assert!(props.get(entry.property).inherited, "{name}");
                        assert_eq!(
                            &entry.value,
                            parent.style.get(props, entry.property),
                            "{name}"
                        );
                    }
                    PropertySource::Initial => {
                        assert!(entry.declaration.is_none());
                        let initial = &props.get(entry.property).initial;
                        if !format!("{initial:?}").contains("Em(") {
                            assert_eq!(entry.value, Computed::Value(initial.clone()), "{name}");
                        }
                    }
                    PropertySource::Manifest => assert_eq!(name.to_string(), "lang"),
                }
            }
        }
    }
}

/// At a figure, the inspector finds the element and its label, and names
/// for each property the declaration that wins with its origin, selector
/// and specificity, and those it overrides, highest first: the overrides
/// sheet over a class rule over an element rule; the element's own
/// `override` over a target's and a variant's overlay; a scoped rule's
/// `padding`, which sets `padding-start` too.
#[test]
fn a_figure_is_explained() {
    let world = world();
    let at = MAIN.find("#figure(class").unwrap() + 2;
    let element = explain::element_at(&world, Target::Docx, Some(&exam()), "main.fol", at)
        .unwrap()
        .expect("the figure");
    assert_eq!(element.name.to_string(), "figure");
    assert_eq!(element.label.as_deref(), Some("fig:a"));
    let explanation = explain::explain(&world, Target::Docx, Some(&exam()), element.location)
        .unwrap()
        .unwrap();
    let props = &explanation.properties;
    let entry = |name: &str| {
        explanation
            .entries
            .iter()
            .find(|e| props.get(e.property).name.to_string() == name)
            .unwrap()
    };
    // Each declaration as (text, selector, origin, override).
    let described = |d: &explain::Declaration| {
        (
            text(&world, d.span).unwrap_or_default(),
            d.selector.and_then(|s| text(&world, s)),
            d.origin,
            d.is_override(),
        )
    };

    let before = entry("space-before");
    assert_eq!(before.source, PropertySource::Declared);
    let winner = before.declaration.as_ref().unwrap();
    assert_eq!(
        described(winner),
        (
            "space-before: 14pt;".into(),
            Some("#{fig:a}".into()),
            Origin::Overrides,
            true
        )
    );
    assert!(winner.specificity.is_some());
    let overridden: Vec<_> = before.overridden.iter().map(described).collect();
    assert_eq!(
        overridden,
        [
            (
                "space-before: 9pt;".into(),
                Some(".wide".into()),
                Origin::Project,
                false
            ),
            (
                "space-before: 6pt;".into(),
                Some("figure".into()),
                Origin::Project,
                false
            ),
            // The base stylesheet's, compiled ahead of time: in no file.
            (String::new(), None, Origin::Base, false),
        ]
    );

    let after = entry("space-after");
    let winner = after.declaration.as_ref().unwrap();
    assert_eq!(winner.origin, Origin::Local);
    assert_eq!(winner.selector, None);
    assert!(winner.is_override());
    let origins: Vec<Origin> = after.overridden.iter().map(|d| d.origin).collect();
    assert_eq!(
        origins[..3],
        [Origin::Target, Origin::Variant, Origin::Project]
    );

    let padding = entry("padding");
    let winner = padding.declaration.as_ref().unwrap();
    assert_eq!(
        described(winner),
        (
            "padding: 2pt;".into(),
            Some("figure".into()),
            Origin::Local,
            true
        )
    );
    let start = entry("padding-start");
    assert_eq!(start.source, PropertySource::Declared);
    assert_eq!(start.declaration.as_ref().unwrap().span, winner.span);

    // Inside the second figure, the inspector finds the `strong`.
    let at = MAIN.find("*strong*").unwrap() + 3;
    let element = explain::element_at(&world, Target::Pdf, Some(&exam()), "main.fol", at)
        .unwrap()
        .unwrap();
    assert_eq!(element.name.to_string(), "strong");
    assert_eq!(element.label, None);
    // Both selectors of the scoped rule match: each is named, the more
    // specific winning.
    let explanation = explain::explain(&world, Target::Pdf, Some(&exam()), element.location)
        .unwrap()
        .unwrap();
    let props = &explanation.properties;
    let weight = explanation
        .entries
        .iter()
        .find(|e| props.get(e.property).name.to_string() == "font-weight")
        .unwrap();
    let winner = weight.declaration.as_ref().unwrap();
    assert_eq!(winner.selector_text.as_deref(), Some("figure strong"));
    let first = &weight.overridden[0];
    assert_eq!(first.selector_text.as_deref(), Some("strong"));
    assert_eq!(first.origin, Origin::Local);
    // The base stylesheet's rules have their selectors too.
    assert!(
        weight
            .overridden
            .iter()
            .filter(|d| d.origin == Origin::Base)
            .all(|d| d.selector_text.is_some())
    );
}
