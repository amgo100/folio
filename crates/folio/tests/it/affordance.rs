//! Inspector forms and the insert menu from schemas and the components'
//! editor affordances (`folio::affordance`, SPEC §3.2, §12.4, #151): on
//! the acceptance exam, questions, a project's own example element and
//! figures are inserted from the menu and edited through their forms,
//! only by `insert_element` and `set_field` transactions, and the paper
//! and its mark scheme build without errors.

use std::path::{Path, PathBuf};

use folio::affordance::{self, FormWidget, MenuEntry};
use folio::edit::Editor;
use folio::inspect::{self, Inspection};
use folio::loader::Loader;
use folio::{Name, Target, World};

/// The acceptance exam, read as `folio build` reads it.
fn acceptance() -> World {
    let dir: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/acceptance");
    let mut loader = Loader::new(&dir).unwrap();
    let mut world = loader.world(World::builder()).unwrap();
    let mut warnings = Vec::new();
    loader.load(&mut world, &mut warnings).unwrap();
    world.load_fonts(&dir, None).unwrap();
    world
}

fn exam() -> Name {
    Name::new("exam").unwrap()
}

fn text(world: &World) -> String {
    world.source("main.fol").unwrap().text().to_owned()
}

/// The element innermost around bytes `range` of the paper.
fn inspect_at(world: &World, range: std::ops::Range<usize>) -> Inspection {
    inspect::inspect(world, Target::Pdf, Some(&exam()), "main.fol", range)
        .unwrap()
        .expect("an element there")
}

/// The element of the paper whose call starts at byte `start`.
fn element_at(world: &World, start: usize) -> Inspection {
    let found = inspect_at(world, start + 1..start + 1);
    if found.element.range.start == start && found.element.node.is_some() {
        return found;
    }
    let ancestor = found
        .ancestors
        .iter()
        .rev()
        .find(|a| a.range.start == start && a.node.is_some())
        .unwrap_or_else(|| {
            panic!(
                "no call at {start} ({:?}) among {:?} around {:?}",
                &text(world)[start..start + 20],
                found
                    .ancestors
                    .iter()
                    .map(|a| (a.name.to_string(), a.range.clone()))
                    .collect::<Vec<_>>(),
                (found.element.name.to_string(), found.element.range.clone())
            )
        });
    inspect_at(world, ancestor.range.clone())
}

/// Inserts a menu entry as an insert menu does: on a line of its own
/// after the block that ends at `at`, a blank line before it. Returns the
/// byte its call starts at.
fn insert(editor: &mut Editor, world: &mut World, entry: &MenuEntry, at: usize) -> usize {
    let start = at + 2;
    let fields: Vec<(&str, &str)> = entry
        .fields
        .iter()
        .map(|(f, v)| (f.as_str(), v.as_str()))
        .collect();
    editor
        .transact(
            world,
            "main.fol",
            &format!("Insert {}", entry.label),
            None,
            |tx| {
                tx.edit_source(at..at, "\n\n")?;
                tx.insert_element(start, &entry.element, &fields, entry.body.as_deref())
            },
        )
        .unwrap();
    start
}

/// Sets a field of the element whose call starts at `start` through its
/// form, as an inspector does.
fn set(editor: &mut Editor, world: &mut World, start: usize, field: &str, value: &str) {
    let found = element_at(world, start);
    let form = affordance::form(world, &found, "en");
    assert!(
        form.fields.iter().any(|f| f.name == field),
        "{field} in the form of {}",
        found.element.name
    );
    let node = found.element.node.expect("a call");
    let id = editor.buffer_node(world, "main.fol", node).unwrap();
    editor
        .transact(world, "main.fol", &format!("Set {field}"), None, |tx| {
            tx.set_field(id, field, value)
        })
        .unwrap();
}

fn errors(world: &World) -> Vec<String> {
    let mut out = Vec::new();
    for variant in ["exam", "markscheme"] {
        let variant = Name::new(variant).unwrap();
        for target in [Target::Pdf, Target::Docx] {
            let checked = folio::check(world, target, Some(&variant)).unwrap();
            for d in checked.diagnostics.iter().filter(|d| d.is_error()) {
                out.push(format!("{variant} {target:?}: {}", d.message));
            }
        }
    }
    out
}

fn pdf_text(world: &World, variant: &str) -> String {
    let variant = Name::new(variant).unwrap();
    let compiled = folio::compile(world, Target::Pdf, Some(&variant)).unwrap();
    folio_pdf::extract_text(&compiled.output.expect("a PDF"))
        .unwrap()
        .pages
        .join(" ")
}

#[test]
fn the_exam_offers_its_entries_in_the_menu() {
    let world = acceptance();
    let menu = affordance::insert_menu(&world, "en");
    let entry = |id: &str| menu.iter().find(|e| e.entry.as_deref() == Some(id));
    let parts = entry("question-with-parts").expect("the exam's entry");
    assert_eq!(parts.label, "Question with parts");
    // The paper calls the exam's elements unqualified, as its lockfile
    // binds them, and so does the entry.
    assert_eq!(parts.element, "question");
    let body = parts.body.as_deref().unwrap();
    assert!(
        body.contains("#part(marks: 1)[") && body.contains("#answer(lines: 2)[]"),
        "{body}"
    );
    // Polish words where the editor is in Polish.
    let polish = affordance::insert_menu(&world, "pl-PL");
    assert!(polish.iter().any(|e| e.label == "Zadanie z częściami"));
    // Every element is offered on its own too, after its component's
    // entries, with its required fields as placeholders.
    let mark = menu
        .iter()
        .position(|e| e.entry.is_none() && e.element == "mark")
        .unwrap();
    assert!(
        menu[..mark]
            .iter()
            .any(|e| e.entry.as_deref() == Some("mark"))
    );
    assert_eq!(menu[mark].fields, [("code".into(), "\"\"".into())]);
    let figure = menu.iter().find(|e| e.element == "figure").unwrap();
    assert_eq!(figure.detail, "built in");
    assert_eq!(figure.body.as_deref(), Some(""));
}

#[test]
fn a_questions_form_has_a_marks_spinner() {
    let world = acceptance();
    let start = text(&world).find("#question(marks: 6)").unwrap() + 1;
    let found = element_at(&world, start);
    assert_eq!(found.element.name.to_string(), "exam.question");
    let form = affordance::form(&world, &found, "en");
    let marks = &form.fields[0];
    assert_eq!(marks.name, "marks");
    assert_eq!(marks.label, "Marks");
    assert!(marks.help.is_some());
    assert_eq!(
        marks.widget,
        FormWidget::Number {
            spinner: true,
            min: Some(0.0),
            max: None,
            step: Some(1.0)
        }
    );
    assert_eq!(marks.written.as_ref().unwrap().text, "6");
    // An answer's lines are dragged at its foot.
    let answer = text(&world).find("#answer(lines: 3)").unwrap() + 1;
    let form = affordance::form(&world, &element_at(&world, answer), "pl");
    assert_eq!(form.fields[0].label, "Linie na odpowiedź");
    assert_eq!(form.handles.len(), 1);
    assert_eq!(form.handles[0].edge, "bottom");
    assert_eq!(form.handles[0].min, Some(1.0));
    // The universal fields a call writes are in the form as source, but
    // `class`, which the inspector edits apart.
    let mut world = world;
    let text0 = text(&world);
    let edited = text0.replacen(
        "#question(marks: 6)",
        "#question(marks: 6, id: \"q1\", class: \"wide\")",
        1,
    );
    world.set_source("main.fol", &edited).unwrap();
    let form = affordance::form(&world, &element_at(&world, start), "en");
    let names: Vec<&str> = form.fields.iter().map(|f| f.name.as_str()).collect();
    assert!(
        names.contains(&"id") && !names.contains(&"class"),
        "{names:?}"
    );
    assert_eq!(
        form.fields.iter().find(|f| f.name == "id").unwrap().widget,
        FormWidget::Source
    );
    world.set_source("main.fol", &text0).unwrap();
    // A built-in element's form comes from its schema.
    let figure = text(&world).find("#figure[#image(\"assets/sledge").unwrap() + 1;
    let form = affordance::form(&world, &element_at(&world, figure), "en");
    let caption = form.fields.iter().find(|f| f.name == "caption").unwrap();
    assert_eq!(caption.widget, FormWidget::Content { multiline: false });
    assert!(caption.written.as_ref().unwrap().positional);
}

/// The headless acceptance check of #151: questions, examples and figures
/// inserted and edited through the menu and the inspector, without
/// writing source.
#[test]
fn questions_examples_and_figures_are_inserted_and_edited_without_source() {
    let mut world = acceptance();
    // The teacher's house style declares an example element, as a project
    // may (`#element`), which the menu offers as the project's own.
    let declared = format!(
        "#element example(title: str = \"Worked example\") {{\n  kind: block\n  body: blocks\n}}\n\n{}",
        text(&world)
    );
    world.set_source("main.fol", &declared).unwrap();
    let before = text(&world);
    assert!(errors(&world).is_empty(), "{:?}", errors(&world));

    let mut editor = Editor::new();
    editor.open(&world, "main.fol").unwrap();
    let menu = affordance::insert_menu(&world, "en");
    let entry = |pick: &dyn Fn(&MenuEntry) -> bool| menu.iter().find(|e| pick(e)).unwrap().clone();

    // A question with two parts, after the first question.
    let after_first = text(&world).find("] <q:cyclist>").unwrap() + "] <q:cyclist>".len();
    let question = insert(
        &mut editor,
        &mut world,
        &entry(&|e| e.entry.as_deref() == Some("question-with-parts")),
        after_first,
    );
    assert!(
        text(&world)[question..].starts_with("#question[\n  Question text.\n  #part(marks: 1)[")
    );
    // Its first part's marks set with the spinner, to 3.
    let part = question + text(&world)[question..].find("#part").unwrap();
    set(&mut editor, &mut world, part + 1, "marks", "3");
    assert!(text(&world)[part..].starts_with("#part(marks: 3)["));

    // A plain question from its entry, then its marks.
    let end_of_new = question + text(&world)[question..].find("\n]").unwrap() + 2;
    let plain = insert(
        &mut editor,
        &mut world,
        &entry(&|e| e.entry.as_deref() == Some("question")),
        end_of_new,
    );
    set(&mut editor, &mut world, plain + 1, "marks", "2");
    assert!(text(&world)[plain..].starts_with("#question(marks: 2)["));

    // The project's own example, then its title.
    let end_of_plain = plain + text(&world)[plain..].find("\n]").unwrap() + 2;
    let example = insert(
        &mut editor,
        &mut world,
        &entry(&|e| e.element == "example" && e.detail == "this project"),
        end_of_plain,
    );
    set(
        &mut editor,
        &mut world,
        example + 1,
        "title",
        "\"Stopping distance\"",
    );
    assert!(text(&world)[example..].starts_with("#example(title: \"Stopping distance\")[]"));

    // A figure, an image in its body, then the image's path (given by
    // position), its alt text and the figure's caption, from their forms.
    let end_of_example = example + text(&world)[example..].find(']').unwrap() + 1;
    let figure = insert(
        &mut editor,
        &mut world,
        &entry(&|e| e.element == "figure" && e.entry.is_none()),
        end_of_example,
    );
    // An image's required path is asked for when it is inserted, as a
    // host asks for a file; here the paper's other figure.
    let image = entry(&|e| e.element == "image" && e.entry.is_none());
    assert_eq!(image.fields, [("path".into(), "\"\"".into())]);
    let fields = [("path", "\"assets/sledge.svg\"")];
    editor
        .transact(&mut world, "main.fol", "Insert image", None, |tx| {
            tx.insert_element(figure + "#figure[".len(), &image.element, &fields, None)
        })
        .unwrap();
    let image_at = figure + "#figure[".len();
    set(
        &mut editor,
        &mut world,
        image_at + 1,
        "path",
        "\"assets/trace.png\"",
    );
    set(
        &mut editor,
        &mut world,
        image_at + 1,
        "alt",
        "\"An oscilloscope trace.\"",
    );
    set(
        &mut editor,
        &mut world,
        figure + 1,
        "caption",
        "[A second trace.]",
    );
    assert!(
        text(&world)[figure..].starts_with(
            "#figure(caption: [A second trace.])[#image(path: \"assets/trace.png\", alt: \
             \"An oscilloscope trace.\")]"
        ),
        "{}",
        &text(&world)[figure..figure + 120]
    );

    // The paper's own figure has its caption given by position, after its
    // body; the form edits it in place.
    let sledge = text(&world).find("#figure[#image(\"assets/sledge").unwrap();
    set(
        &mut editor,
        &mut world,
        sledge + 1,
        "caption",
        "[The forces on the sledge.]",
    );
    assert!(text(&world)[sledge..].contains(")][The forces on the sledge.] <fig:sledge>"));

    // Every build of the paper and its mark scheme is clean, and shows
    // what was inserted.
    assert!(errors(&world).is_empty(), "{:?}", errors(&world));
    let paper = pdf_text(&world, "exam");
    for shown in [
        "Question text.",
        "Part text.",
        "A second trace.",
        "The forces on the sledge.",
    ] {
        assert!(paper.contains(shown), "{shown} in the paper");
    }

    // Undo takes every step back, byte for byte.
    while editor.undo(&mut world, "main.fol").unwrap().is_some() {}
    assert_eq!(text(&world), before);
}

/// The menu's step controls give steps that evaluate, from the next step;
/// a deck section is placed as a slide is; a countdown's and the inputs'
/// entries give a name and a range, and never wrap the selection, since
/// their component makes their body (#160). The lesson declares the
/// timer and inputs components; the menu offers only what a project
/// declares (D-1557-1).
#[test]
fn the_menu_offers_steps_sections_and_inputs() {
    let undeclared = affordance::insert_menu(&acceptance(), "en");
    assert!(
        !undeclared
            .iter()
            .any(|e| e.element == "countdown" || e.element == "slider")
    );
    let world = lesson();
    let menu = affordance::insert_menu(&world, "en");
    let element = |name: &str| {
        menu.iter()
            .find(|e| e.entry.is_none() && e.element == name)
            .unwrap_or_else(|| panic!("{name} is offered"))
    };
    // A quantity is source of its own, after the built-in elements.
    let quantity = menu
        .iter()
        .find(|e| e.entry.as_deref() == Some("quantity"))
        .expect("a quantity is offered");
    assert_eq!(quantity.source.as_deref(), Some("#qty({value}, \"m\")"));
    assert_eq!(quantity.detail, "component `units`");
    assert!(!quantity.wraps);
    // Only where a component in use declares `qty` (D-1584-1).
    let bare = folio::World::new(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n",
    )
    .unwrap();
    assert!(
        !affordance::insert_menu(&bare, "en")
            .iter()
            .any(|e| e.entry.as_deref() == Some("quantity"))
    );
    // A drawing starts with a frame to draw in.
    assert_eq!(
        element("draw").body.as_deref(),
        Some("\n  #shape(rect((0, 0), (8, 5)))\n")
    );
    for (name, steps) in [
        ("only", "\"+-\""),
        ("uncover", "\"+-\""),
        ("alert", "\"+\""),
    ] {
        assert_eq!(element(name).fields, [("on".into(), steps.into())]);
        assert!(element(name).wraps);
    }
    assert!(!element("pause").wraps);
    assert!(!element("live").wraps);
    let section = menu
        .iter()
        .find(|e| e.entry.as_deref() == Some("deck-section"))
        .unwrap();
    assert_eq!(
        (section.label.as_str(), section.element.as_str()),
        ("Deck section", "heading")
    );
    assert_eq!(section.kind, folio_component::ElementKind::Slide);
    let entry = |id: &str| {
        menu.iter()
            .find(|e| e.entry.as_deref() == Some(id))
            .unwrap()
    };
    let slider = entry("slider");
    assert_eq!(slider.label, "Slider");
    assert!(slider.fields.iter().any(|(f, v)| f == "max" && v == "10"));
    assert!(!slider.wraps && !entry("countdown").wraps);
    assert!(!element("countdown").wraps);
    let polish = affordance::insert_menu(&world, "pl");
    assert!(polish.iter().any(|e| e.label == "Odliczanie"));
    assert!(polish.iter().any(|e| e.label == "Sekcja prezentacji"));
}

/// The acceptance lesson, read as `folio build` reads it.
fn lesson() -> World {
    let dir: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/lesson");
    let mut loader = Loader::new(&dir).unwrap();
    let mut world = loader.world(World::builder()).unwrap();
    let mut warnings = Vec::new();
    loader.load(&mut world, &mut warnings).unwrap();
    world.load_fonts(&dir, None).unwrap();
    world
}

/// The lesson's functions (#160): a plot's `fn:` is a function's
/// parameters and body, an animation's and a live region's closures are
/// their parameters with content the page edits, and setting a body writes
/// the closure back.
#[test]
fn function_fields_are_parameters_and_a_body() {
    let mut world = lesson();
    let slides = Name::new("slides").unwrap();
    let form_at = |world: &World, needle: &str| {
        let main = text(world);
        let at = main.find(needle).unwrap() + 2;
        let found = inspect::inspect(world, Target::Pdf, Some(&slides), "main.fol", at..at)
            .unwrap()
            .expect("an element there");
        affordance::form(world, &found, "en")
    };
    let widget = |form: &affordance::Form, name: &str| {
        form.fields
            .iter()
            .find(|f| f.name == name)
            .unwrap()
            .widget
            .clone()
    };
    let series = form_at(&world, "#series(fn: x => height(x, u: 12, angle: 30)");
    assert_eq!(
        widget(&series, "fn"),
        FormWidget::Function {
            params: Some("x".into()),
            body: Some("height(x, u: 12, angle: 30)".into()),
            content: false,
        }
    );
    let live = form_at(&world, "#live(reserve");
    let FormWidget::Function {
        params, content, ..
    } = widget(&live, "func")
    else {
        panic!("a live region's closure is a function");
    };
    assert_eq!((params.as_deref(), content), (Some("angle, speed"), true));

    // The body set as the form writes it, through `set_field`.
    let main = text(&world);
    let at = main
        .find("#series(fn: x => height(x, u: 12, angle: 30)")
        .unwrap()
        + 2;
    let found = inspect::inspect(&world, Target::Pdf, Some(&slides), "main.fol", at..at)
        .unwrap()
        .unwrap();
    let mut editor = Editor::new();
    editor.open(&world, "main.fol").unwrap();
    let id = editor
        .buffer_node(&world, "main.fol", found.element.node.unwrap())
        .unwrap();
    editor
        .transact(&mut world, "main.fol", "Set fn", None, |tx| {
            tx.set_field(id, "fn", "x => height(x, u: 15, angle: 30)")
        })
        .unwrap();
    assert!(text(&world).contains("#series(fn: x => height(x, u: 15, angle: 30), domain:"));
}

/// A series' `data:` is a picker of the project's data files, written as
/// the reader's call its extension takes (#160).
#[test]
fn data_fields_pick_a_data_file() {
    let world = lesson();
    let slides = Name::new("slides").unwrap();
    let main = text(&world);
    let at = main.find("#series(data: csv(").unwrap() + 2;
    let found = inspect::inspect(&world, Target::Pdf, Some(&slides), "main.fol", at..at)
        .unwrap()
        .expect("an element there");
    let form = affordance::form(&world, &found, "en");
    let data = form.fields.iter().find(|f| f.name == "data").unwrap();
    assert_eq!(
        data.widget,
        FormWidget::DataFile {
            path: Some("assets/ranges.csv".into()),
            reader: Some("csv".into()),
            rest: "".into(),
            other: false,
            fixed: false,
        }
    );
    assert_eq!(affordance::reader_for("assets/RANGES.CSV"), "csv");
    assert_eq!(affordance::reader_for("a/b.yml"), "yaml");
    assert_eq!(affordance::reader_for("notes.txt"), "read");
}

/// A plot's axis is a formula box per item and an animation's time a
/// formula box of its own (#160).
#[test]
fn tuples_and_times_are_formulas() {
    let world = lesson();
    let slides = Name::new("slides").unwrap();
    let main = text(&world);
    let form_at = |needle: &str| {
        let at = main.find(needle).unwrap() + 1;
        let found = inspect::inspect(&world, Target::Pdf, Some(&slides), "main.fol", at..at)
            .unwrap()
            .expect("an element there");
        affordance::form(&world, &found, "en")
    };
    let plot = form_at("#plot(x: (0, 16, \"x\", \"m\")");
    let x = plot.fields.iter().find(|f| f.name == "x").unwrap();
    let FormWidget::Items { items, dict } = &x.widget else {
        panic!("the axis is items: {:?}", x.widget);
    };
    assert!(!dict);
    let texts: Vec<&str> = items.iter().map(|i| i.text.as_str()).collect();
    assert_eq!(texts, ["0", "16", "\"x\"", "\"m\""]);
    let animate = form_at("#animate(from: 0s, to: 1.87s");
    let to = animate.fields.iter().find(|f| f.name == "to").unwrap();
    assert!(to.expression, "a time is one expression");
}
