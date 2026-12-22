//! The element inspector and insert menu of an editor's panels
//! (`folio::inspect`): the element at a place with its schema's fields and
//! what its call writes, the elements around it, and the elements a
//! project can insert.

use folio::inspect::{self, BodyShape};
use folio::{Name, Target, World};

const MANIFEST: &str = "[components]\nexam = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en-GB\"\n\n\
                        [variants.paper]\ntargets = [\"pdf\"]\n";

const MAIN: &str = "= Forces\n\n*a*_b_\n\n\
                    #exam.question(marks: 3, class: \"wide tight\")[\n\
                    #exam.part[Find *the* force.]\n\
                    ]\n\n\
                    #figure(placement: top)[A] <fig:a>\n\n\
                    #callout(title: \"Mind\")[Body]\n\n\
                    #figure([Drawn], [The caption])\n\n\
                    #figure([Pictured])[Trailing caption]\n";

// The project's own element.
const DECL: &str = "#element callout(title: str, tone: str = \"calm\") {\n  kind: block\n  \
                    body: blocks\n}\n\n";

fn world() -> World {
    let mut world = World::new(MANIFEST).unwrap();
    world
        .set_source("main.fol", &format!("{DECL}{MAIN}"))
        .unwrap();
    world
}

/// A byte of `MAIN` as a byte of the source.
fn at(byte: usize) -> usize {
    DECL.len() + byte
}

fn source() -> String {
    format!("{DECL}{MAIN}")
}

fn paper() -> Name {
    Name::new("paper").unwrap()
}

#[test]
fn a_part_inside_a_question() {
    let world = world();
    let byte = at(MAIN.find("Find").unwrap());
    let found = inspect::inspect(&world, Target::Pdf, Some(&paper()), "main.fol", byte..byte)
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
    assert_eq!(&source()[part.range.clone()][..10], "exam.part[");
    assert!(part.node.is_some());
    let question = &found.ancestors[found.ancestors.len() - 2];
    assert_eq!(&source()[question.range.clone()][..14], "exam.question(");
    assert!(question.node.is_some());
}

#[test]
fn a_question_writes_its_marks_and_classes() {
    let world = world();
    let byte = at(MAIN.find("marks").unwrap());
    let found = inspect::inspect(&world, Target::Pdf, Some(&paper()), "main.fol", byte..byte)
        .unwrap()
        .unwrap();
    assert_eq!(found.element.name.to_string(), "exam.question");
    let marks = found.fields.iter().find(|f| f.name == "marks").unwrap();
    let written = marks.written.as_ref().unwrap();
    assert_eq!(written.text, "3");
    assert_eq!(&source()[written.range.clone()], "3");
    assert_eq!(found.classes, ["wide", "tight"]);
    let class = found.fields.iter().find(|f| f.name == "class").unwrap();
    assert_eq!(class.ty, "universal");
    assert_eq!(found.body, BodyShape::Blocks);
}

#[test]
fn a_heading_is_markup() {
    let world = world();
    let found = inspect::inspect(
        &world,
        Target::Pdf,
        Some(&paper()),
        "main.fol",
        at(3)..at(3),
    )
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
    // A component's aggregate is called as a bodiless inline element.
    let total = items.iter().find(|i| i.name == "exam.total-marks").unwrap();
    assert_eq!(total.body, BodyShape::None);
}

#[test]
fn positional_arguments_by_the_order_they_bind_in() {
    let world = world();
    // A figure binds its body, then its caption, by position.
    let byte = at(MAIN.find("#figure([Drawn]").unwrap() + 2);
    let found = inspect::inspect(&world, Target::Pdf, Some(&paper()), "main.fol", byte..byte)
        .unwrap()
        .unwrap();
    assert_eq!(found.element.name.to_string(), "figure");
    let written = |name: &str| {
        found
            .fields
            .iter()
            .find(|f| f.name == name)
            .and_then(|f| f.written.as_ref())
            .map(|w| w.text.clone())
    };
    assert_eq!(written("caption").as_deref(), Some("[The caption]"));
    let caption = found.fields.iter().find(|f| f.name == "caption").unwrap();
    assert!(caption.written.as_ref().unwrap().positional);

    // A content block after the parentheses binds as the next positional
    // argument too: here the caption, after the body.
    let byte = at(MAIN.find("#figure([Pictured").unwrap() + 2);
    let found = inspect::inspect(&world, Target::Pdf, Some(&paper()), "main.fol", byte..byte)
        .unwrap()
        .unwrap();
    let caption = found.fields.iter().find(|f| f.name == "caption").unwrap();
    assert_eq!(caption.written.as_ref().unwrap().text, "[Trailing caption]");
}

#[test]
fn a_sibling_that_ends_at_the_caret_is_no_ancestor() {
    let world = world();
    let byte = at(MAIN.find("_b_").unwrap());
    let found = inspect::inspect(&world, Target::Pdf, Some(&paper()), "main.fol", byte..byte)
        .unwrap()
        .unwrap();
    let names: Vec<String> = found.ancestors.iter().map(|a| a.name.to_string()).collect();
    assert!(!names.contains(&"strong".to_owned()), "{names:?}");
}

#[test]
fn an_elements_own_range_inspects_it_whatever_starts_with_it() {
    let world = world();
    let byte = at(3);
    let first = inspect::inspect(&world, Target::Pdf, Some(&paper()), "main.fol", byte..byte)
        .unwrap()
        .unwrap();
    // Every element around the heading, chosen by its range, is itself.
    for outer in &first.ancestors {
        let again = inspect::inspect(
            &world,
            Target::Pdf,
            Some(&paper()),
            "main.fol",
            outer.range.clone(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(again.element.range, outer.range);
    }
    let section = first
        .ancestors
        .iter()
        .chain([&first.element])
        .find(|e| e.name.to_string() == "section")
        .expect("a section around the heading");
    let found = inspect::inspect(
        &world,
        Target::Pdf,
        Some(&paper()),
        "main.fol",
        section.range.clone(),
    )
    .unwrap()
    .unwrap();
    assert_eq!(found.element.name.to_string(), "section");
}

#[test]
fn the_insert_menu_offers_the_projects_own_elements() {
    let world = world();
    let items = inspect::insertable(&world);
    let callout = items
        .iter()
        .find(|i| i.name == "callout")
        .expect("the project's callout");
    assert_eq!(callout.detail, "this project");
    assert_eq!(callout.body, BodyShape::Blocks);
    let required: Vec<&str> = callout.required.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(required, ["title"]);
}

#[test]
fn a_call_that_is_its_paragraph_inspects_the_call() {
    // The paragraph that holds only the mark is written at the call's
    // bytes; the call's own range inspects the mark.
    let mut world = World::new(MANIFEST).unwrap();
    world
        .set_source("main.fol", "Text.\n\n#exam.mark(\"M1\")\n")
        .unwrap();
    let start = "Text.\n\n#".len();
    let end = start + "exam.mark(\"M1\")".len();
    for range in [start..end, start + 2..start + 2] {
        let found = inspect::inspect(&world, Target::Pdf, Some(&paper()), "main.fol", range)
            .unwrap()
            .unwrap();
        assert_eq!(found.element.name.to_string(), "exam.mark");
        assert!(found.call);
    }
}

/// The inspector shows the switches a condition is written with, which an
/// edit checks, and does not offer a variant beside them (SPEC §6.2).
#[test]
fn a_condition_shows_its_switches() {
    let manifest = format!("[switches]\naudience = [\"student\", \"teacher\"]\n\n{MANIFEST}");
    let fields = |text: &str| {
        let mut world = World::new(&manifest).unwrap();
        world.set_source("main.fol", text).unwrap();
        let at = text.find("[a").unwrap() + 1;
        let found = inspect::inspect(&world, Target::Pdf, Some(&paper()), "main.fol", at..at)
            .unwrap()
            .unwrap();
        let mut around = vec![found.element];
        around.extend(found.ancestors);
        let at = around
            .into_iter()
            .find(|e| e.name.to_string() == "except-variant")
            .unwrap();
        let start = at.range.start;
        inspect::inspect(
            &world,
            Target::Pdf,
            Some(&paper()),
            "main.fol",
            start..at.range.end,
        )
        .unwrap()
        .unwrap()
        .fields
        .iter()
        .map(|f| {
            let written = f.written.as_ref().map(|w| w.text.clone());
            (f.name.to_string(), f.required, written)
        })
        .collect::<Vec<_>>()
    };
    let field = |name: &str, required, written: Option<&str>| {
        (name.to_owned(), required, written.map(str::to_owned))
    };
    assert_eq!(
        fields("#except-variant(audience: \"teacher\")[a]\n"),
        [field("audience", true, Some("\"teacher\""))]
    );
    assert_eq!(
        fields("#except-variant(switches: (audience: \"teacher\"))[a]\n"),
        [
            field("switches", true, Some("(audience: \"teacher\")")),
            field("audience", false, None)
        ]
    );
    assert_eq!(
        fields("#except-variant(variants: (\"b\", \"c\"))[a]\n"),
        [
            field("variant", true, None),
            field("variants", false, Some("(\"b\", \"c\")"))
        ]
    );
    assert_eq!(
        fields("#except-variant(\"other\")[a]\n"),
        [
            field("variant", true, Some("\"other\"")),
            field("variants", false, None)
        ]
    );
    // A transaction knows a switch as a field, with its values.
    let mut world = World::new(&manifest).unwrap();
    world.set_source("main.fol", "a\n").unwrap();
    use folio::edit::Schemas;
    let schemas = folio::edit::WorldSchemas::new(&world);
    let schema = schemas.element("in-variant").unwrap();
    assert!(schema.field("audience").is_some());
}
