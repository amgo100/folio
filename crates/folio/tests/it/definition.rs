//! Go-to-definition (SPEC §12.3): an element of a component written in Rust
//! is declared in no file, so its definition is its schema page.

use folio::World;
use folio::definition::{self, Target};

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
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
