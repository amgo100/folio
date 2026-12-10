//! Completion (SPEC §12.3): what may be written at a place, read from the
//! text before it, so that what is half typed still completes.

use folio::World;
use folio::complete::{self, ItemKind};

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en-GB\"\n";

fn labels(world: &World, text: &str) -> Vec<String> {
    complete::complete(world, "main.fol", text.len())
        .map(|c| c.items.into_iter().map(|i| i.label.to_string()).collect())
        .unwrap_or_default()
}

#[test]
fn fields_complete_in_open_and_closed_calls() {
    let mut world = World::new(MANIFEST).unwrap();
    for text in [
        "#figure(",
        "#figure(placement: top, ",
        "#figure(cap",
        "= A\n\n#figure(placement: top, ca",
        "#figure(placement: \"top\", ",
    ] {
        world.set_source("main.fol", text).unwrap();
        let found = labels(&world, text);
        assert!(found.contains(&"caption".to_owned()), "{text:?}: {found:?}");
        if text.contains("placement:") {
            assert!(
                !found.contains(&"placement".to_owned()),
                "{text:?}: {found:?}"
            );
        }
    }
    // A closed call, the cursor before its `)`.
    let text = "#figure()[A]";
    world.set_source("main.fol", text).unwrap();
    let found = complete::complete(&world, "main.fol", 8).unwrap();
    assert!(
        found
            .items
            .iter()
            .any(|i| i.label == "caption" && i.kind == ItemKind::Field)
    );
    assert_eq!(found.items[0].insert, format!("{}: ", found.items[0].label));
    // Inside the body, no field.
    let found = complete::complete(&world, "main.fol", 11);
    assert!(
        found.as_ref().is_none_or(|c| c.items.is_empty()),
        "{found:?}"
    );
}

#[test]
fn a_component_element_completes_unqualified_and_qualified() {
    let mut world = World::new(MANIFEST).unwrap();
    let text = "#ques";
    world.set_source("main.fol", text).unwrap();
    let found = labels(&world, text);
    assert!(found.contains(&"question".to_owned()), "{found:?}");
    let text = "#exam.pa";
    world.set_source("main.fol", text).unwrap();
    assert_eq!(labels(&world, text), ["exam.part"]);
    let text = "#question(";
    world.set_source("main.fol", text).unwrap();
    assert!(labels(&world, text).contains(&"marks".to_owned()));
}
