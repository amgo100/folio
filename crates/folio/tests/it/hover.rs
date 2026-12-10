//! Hover (SPEC §12.3): a label shows what it names, with its number and
//! how a reference reads; an element of a component its schema.

use folio::World;
use folio::hover;

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en-GB\"\n";

#[test]
fn a_label_shows_its_number_and_reference() {
    let main = "#figure(caption: [A ramp.])[Ramp] <fig:a>\n\nSee @fig:a.\n\n#question[Find it.]\n";
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("main.fol", main).unwrap();
    let at = main.find("@fig:a").unwrap() + 2;
    let found = hover::hover(&world, "main.fol", at).unwrap();
    assert_eq!(&main[found.range.clone()], "fig:a");
    // The word and the number are joined by a no-break space.
    assert!(
        found
            .text
            .contains("`figure`, number 1, referred to as *Figure\u{a0}1*"),
        "{:?}",
        found.text
    );
    let at = main.find("#question").unwrap() + 3;
    let found = hover::hover(&world, "main.fol", at).unwrap();
    assert!(
        found.text.starts_with("# `exam.question`"),
        "{}",
        found.text
    );
    // A label no element has.
    world.set_source("main.fol", "See @nowhere.\n").unwrap();
    let found = hover::hover(&world, "main.fol", 6).unwrap();
    assert!(found.text.contains("No element"), "{}", found.text);
}
