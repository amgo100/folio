//! The element inspector and insert menu of an editor's panels
//! (`folio::inspect`): the element at a place with its schema's fields and
//! what its call writes, the elements around it, and the elements a
//! project can insert.

use folio::inspect::{self, BodyShape};
use folio::{Name, Target, World};

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en-GB\"\n\n\
                        [variants.paper]\ntargets = [\"pdf\"]\n";

const MAIN: &str = "= Forces\n\n\
                    #exam.question(marks: 3, class: \"wide tight\")[\n\
                    #exam.part[Find *the* force.]\n\
                    ]\n\n\
                    #figure(placement: top)[A] <fig:a>\n";

fn world() -> World {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("main.fol", MAIN).unwrap();
    world
}

fn paper() -> Name {
    Name::new("paper").unwrap()
}

#[test]
fn a_part_inside_a_question() {
    let world = world();
    let byte = MAIN.find("Find").unwrap();
    let found = inspect::inspect(&world, Target::Pdf, Some(&paper()), "main.fol", byte)
        .unwrap()
        .unwrap();
    // The paragraph the text makes, inside the part's call.
    assert_eq!(found.element.name.to_string(), "paragraph");
    assert!(!found.call);
    let names: Vec<String> = found.ancestors.iter().map(|a| a.name.to_string()).collect();
    assert!(
        names.ends_with(&["exam.question".to_owned(), "exam.part".to_owned()]),
        "{names:?}"
    );
    let part = found.ancestors.last().unwrap();
    assert_eq!(&MAIN[part.range.clone()][..10], "exam.part[");
    assert!(part.node.is_some());
    let question = &found.ancestors[found.ancestors.len() - 2];
    assert_eq!(&MAIN[question.range.clone()][..14], "exam.question(");
    assert!(question.node.is_some());
}

#[test]
fn a_question_writes_its_marks_and_classes() {
    let world = world();
    let byte = MAIN.find("marks").unwrap();
    let found = inspect::inspect(&world, Target::Pdf, Some(&paper()), "main.fol", byte)
        .unwrap()
        .unwrap();
    assert_eq!(found.element.name.to_string(), "exam.question");
    let marks = found.fields.iter().find(|f| f.name == "marks").unwrap();
    let written = marks.written.as_ref().unwrap();
    assert_eq!(written.text, "3");
    assert_eq!(&MAIN[written.range.clone()], "3");
    assert_eq!(found.classes, ["wide", "tight"]);
    let class = found.fields.iter().find(|f| f.name == "class").unwrap();
    assert_eq!(class.ty, "universal");
    assert_eq!(found.body, BodyShape::Blocks);
}

#[test]
fn a_heading_is_markup() {
    let world = world();
    let found = inspect::inspect(&world, Target::Pdf, Some(&paper()), "main.fol", 3)
        .unwrap()
        .unwrap();
    // A heading starts a section written in the same place.
    let name = found.element.name.to_string();
    assert!(name == "heading" || name == "section", "{name}");
    assert!(!found.call);
    assert!(found.element.node.is_none());
}

#[test]
fn the_insert_menu_lists_elements_with_their_schemas() {
    let world = world();
    let items = inspect::insertable(&world);
    let figure = items.iter().find(|i| i.name == "figure").unwrap();
    assert_eq!(figure.detail, "built in");
    let question = items.iter().find(|i| i.name == "exam.question").unwrap();
    assert!(question.detail.contains("exam"));
    assert_eq!(question.body, BodyShape::Blocks);
}
