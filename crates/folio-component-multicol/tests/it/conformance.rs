//! Conformance of the multicol component with the component interface
//! (SPEC §3.5, §14.2): it registers cleanly, alone and among the
//! first-party components; its declarations are deterministic; its default
//! stylesheet loads without errors; and a build on a target it does not
//! lay out falls back rather than failing.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use folio::{Name, Registry, Target, World};
use folio_component::Component;
use folio_component_multicol::Multicol;

fn hash(value: &impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

#[test]
fn it_registers_alone_and_as_a_first_party_component() {
    let mut registry = Registry::new();
    registry.register(Multicol::new()).unwrap();
    let first_party = folio::WorldBuilder::first_party();
    let multicol = first_party
        .get("multicol")
        .expect("multicol is first-party");
    assert_eq!(multicol.manifest, Multicol::new().manifest());
    // Versioned with the compiler (SPEC §2.2).
    assert_eq!(
        multicol.manifest.version.to_string(),
        env!("CARGO_PKG_VERSION")
    );
}

#[test]
fn its_declarations_are_deterministic() {
    let (a, b) = (Multicol::new(), Multicol::new());
    assert_eq!(a.declarations(), b.declarations());
    assert_eq!(hash(&a.declarations()), hash(&b.declarations()));
    assert!(a.layout_container("column-set").is_some());
    assert!(a.layout_container("other").is_none());
}

const MANIFEST: &str = "[components]\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en\"\nstyles = [\"main.fsty\"]\n\n\
                        [variants.all]\ntargets = [\"pdf\", \"docx\", \"pptx\"]\n";

const MAIN: &str = "#element worksheet() {\n  kind: block\n  body: blocks\n}\n\n\
                    Before.\n\n#worksheet(class: \"two\")[\nFirst.\n\nSecond.\n]\n\nAfter.\n";

const SHEET: &str = ".two { columns: 2; column-gap: 6mm; column-rule: 0.4pt solid; \
                     column-fill: auto; footnote-columns: per-column; column-span: none; \
                     balance-weight: 2; \
                     column-min-lines: 6; }\n";

#[test]
fn its_stylesheet_and_properties_load_and_every_target_builds() {
    let mut world = World::builder().build(MANIFEST, None).unwrap();
    world.set_source("main.fol", MAIN).unwrap();
    world.set_source("main.fsty", SHEET).unwrap();
    for target in [Target::Pdf, Target::Docx, Target::Pptx] {
        let all = Name::new("all").unwrap();
        let compiled = folio::compile(&world, target, Some(&all)).unwrap();
        // The properties resolve unqualified, and nothing is reported of
        // them: a deck of one slide is all PowerPoint warns of, and that
        // its slide's body, which the set holds only part of, is in one
        // column (#120).
        let reported: Vec<_> = compiled
            .diagnostics
            .iter()
            .map(|d| d.message.to_string())
            .filter(|m| {
                !m.contains("the presentation has one slide")
                    && !(target == Target::Pptx
                        && m.contains("PowerPoint sets this slide's body in one column"))
            })
            .collect();
        assert!(reported.is_empty(), "{target:?}: {reported:?}");
        assert!(compiled.output.is_some(), "{target:?} has an output");
    }
}
