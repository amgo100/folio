//! Go-to-definition (SPEC §12.3): an element of a component written in Rust
//! is declared in no file, so its definition is its schema page.

use folio::World;
use folio::definition::{self, Target};

const MANIFEST: &str = "[components]\nexam = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en-GB\"\n";

#[test]
fn a_component_element_has_a_schema_page() {
    let main = "#question[A ball is thrown. #part[Find its speed.]]\n\n#exam.part[More.]\n";
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("main.fol", main).unwrap();
    let at = main.find("#question").unwrap() + 2;
    assert_eq!(
        definition::definition(&world, "main.fol", at),
        [Target::Schema("exam.question".into())]
    );
    let at = main.find("exam.part").unwrap() + 6;
    assert_eq!(
        definition::definition(&world, "main.fol", at),
        [Target::Schema("exam.part".into())]
    );
    let page = definition::schema_text(&world, "exam.question").unwrap();
    assert!(page.starts_with("# `exam.question`"), "{page}");
    assert!(page.contains("of the component `exam`"), "{page}");
    assert!(definition::schema_text(&world, "exam.nothing").is_none());
    // Text that names nothing defined.
    assert!(definition::definition(&world, "main.fol", 12).is_empty());
}

/// A declaration in a file no build reads declares nothing the builds use,
/// so it is not the definition.
#[test]
fn a_declaration_no_build_reads_is_left_out() {
    let main = "#element aside() {\n  kind: block\n}\n\n#aside[A]\n";
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("main.fol", main).unwrap();
    world
        .set_source(
            "drafts/aside.fol",
            "#element aside() {\n  kind: inline\n}\n",
        )
        .unwrap();
    let at = main.find("#aside[").unwrap() + 2;
    assert_eq!(
        definition::definition(&world, "main.fol", at),
        [Target::Source {
            path: "main.fol".into(),
            range: 9..14,
        }]
    );
}
