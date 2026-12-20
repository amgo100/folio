//! The Studio contributions of components (`folio::contributions`, SPEC
//! §3.2, §12.4, #1563): on the acceptance exam, the exam's total marks in
//! the status bar, its outline of questions and parts, its commands and
//! the roles of the paper and the mark scheme, in English and Polish; and
//! a project that uses no component that contributes gets none.

use std::path::{Path, PathBuf};

use folio::contributions::{self, Action};
use folio::loader::Loader;
use folio::{BuildKey, Name, Target, World};

fn corpus(name: &str) -> World {
    let dir: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/corpus")
        .join(name);
    let mut loader = Loader::new(&dir).unwrap();
    let mut world = loader.world(World::builder()).unwrap();
    let mut warnings = Vec::new();
    loader.load(&mut world, &mut warnings).unwrap();
    world.load_fonts(&dir, None).unwrap();
    world
}

fn build(variant: &str) -> BuildKey {
    BuildKey {
        variant: Some(Name::new(variant).unwrap()),
        version: None,
        target: Target::Pdf,
    }
}

#[test]
fn the_exam_contributes_its_marks_outline_commands_and_roles() {
    let world = corpus("acceptance");
    let found = contributions::contributions(&world, &build("exam"), "en").unwrap();
    let total = folio::aggregate(
        &world,
        Target::Pdf,
        Some(&Name::new("exam").unwrap()),
        "exam.total-marks",
    )
    .unwrap()
    .unwrap();

    // The status bar: the paper's total.
    assert_eq!(found.status.len(), 1);
    let status = &found.status[0];
    assert_eq!(
        (status.component.as_str(), status.label.as_str()),
        ("exam", "Marks")
    );
    let shown = match total {
        folio_component::Value::Int(n) => n.to_string(),
        folio_component::Value::Number(n) => (n.get() as i64).to_string(),
        other => panic!("{other:?}"),
    };
    assert_eq!(status.value.as_deref(), Some(shown.as_str()));

    // The outline: questions at depth 0, their parts below.
    let panel = &found.panels[0];
    assert_eq!(panel.title, "Questions");
    assert_eq!(panel.columns, ["No.", "Text", "Marks"]);
    let rows = panel.rows.as_ref().unwrap();
    let first = &rows[0];
    assert_eq!(first.element, "exam.question");
    assert_eq!(first.depth, 0);
    assert_eq!(first.cells[0], "1");
    assert_eq!(first.cells[2], "6");
    assert!(
        first
            .location
            .as_ref()
            .is_some_and(|l| l.path == "main.fol")
    );
    let part = &rows[1];
    assert_eq!((part.element.as_str(), part.depth), ("exam.part", 1));
    assert_eq!(part.cells[0], "(a)");
    assert_eq!(part.cells[2], "2");
    // A part of a part is a level deeper still.
    assert!(rows.iter().any(|r| r.depth == 2), "{rows:#?}");
    let questions = rows.iter().filter(|r| r.depth == 0).count();
    assert!(questions >= 2);
    // A question's text is its start, cut with an ellipsis.
    assert!(
        rows.iter()
            .all(|r| r.cells[1].chars().count() <= contributions::TEXT_CHARS + 1)
    );
    // The marks column sums to the paper's total over the questions.
    let sum: i64 = rows
        .iter()
        .filter(|r| r.depth == 0)
        .map(|r| r.cells[2].parse::<i64>().unwrap())
        .sum();
    assert_eq!(sum.to_string(), shown);

    // The commands insert the exam's entries.
    let names: Vec<_> = found.commands.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["insert-question", "insert-question-with-parts"]);
    assert_eq!(
        found.commands[1].action,
        Action::Insert {
            entry: "question-with-parts".into()
        }
    );

    // The roles of the variants.
    let roles: Vec<_> = found
        .roles
        .iter()
        .map(|r| (r.variant.as_str(), r.label.as_str(), r.colour.as_str()))
        .collect();
    assert_eq!(
        roles,
        [
            ("exam", "Paper", "#2f5bd3"),
            ("markscheme", "Mark scheme", "#b4540a")
        ]
    );
}

#[test]
fn contributions_are_in_the_editors_language_and_follow_the_variant() {
    let world = corpus("acceptance");
    let found = contributions::contributions(&world, &build("markscheme"), "pl-PL").unwrap();
    assert_eq!(found.status[0].label, "Punkty");
    assert_eq!(found.panels[0].title, "Zadania");
    assert_eq!(found.roles[1].label, "Klucz odpowiedzi");
    // The mark scheme shares the paper's numbering group, so its total
    // and outline are the same.
    let paper = contributions::contributions(&world, &build("exam"), "en").unwrap();
    assert_eq!(found.status[0].value, paper.status[0].value);
    let numbers = |c: &contributions::Contributions| -> Vec<String> {
        c.panels[0]
            .rows
            .as_ref()
            .unwrap()
            .iter()
            .map(|r| r.cells[0].to_string())
            .collect()
    };
    assert_eq!(numbers(&found), numbers(&paper));
}

#[test]
fn a_project_without_contributing_components_gets_none() {
    let world = corpus("physics");
    let found = contributions::contributions(
        &world,
        &BuildKey {
            variant: Some(Name::new("notes").unwrap()),
            version: None,
            target: Target::Pdf,
        },
        "en",
    )
    .unwrap();
    assert_eq!(found, contributions::Contributions::default());
}

/// A small exam project in a temporary folder, its entry file `main`
/// written as given.
fn exam_project(main: &str) -> (tempfile::TempDir, World) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("folio.toml"),
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\n\
         [components]\nexam = {}\n\n[variants.exam]\ntargets = [\"pdf\"]\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("main.fol"), main).unwrap();
    let mut loader = Loader::new(dir.path()).unwrap();
    let mut world = loader.world(World::builder()).unwrap();
    let mut warnings = Vec::new();
    loader.load(&mut world, &mut warnings).unwrap();
    (dir, world)
}

#[test]
fn questions_a_loop_makes_stand_level() {
    let (_dir, world) = exam_project("#for m in (2, 3, 4) [\n  #question(marks: m)[Q]\n]\n");
    let found = contributions::contributions(&world, &build("exam"), "en").unwrap();
    let rows = found.panels[0].rows.as_ref().unwrap();
    let depths: Vec<usize> = rows.iter().map(|r| r.depth).collect();
    assert_eq!(depths, [0, 0, 0]);
    let marks: Vec<&str> = rows.iter().map(|r| r.cells[2].as_str()).collect();
    assert_eq!(marks, ["2", "3", "4"]);
}

#[test]
fn rows_count_bytes_in_the_text_past_a_byte_order_mark() {
    let text = "#question(marks: 1)[\n  #part(marks: 1)[Why?]\n]\n";
    let (_dir, world) = exam_project(&format!("\u{FEFF}{text}"));
    let found = contributions::contributions(&world, &build("exam"), "en").unwrap();
    let rows = found.panels[0].rows.as_ref().unwrap();
    let part = &rows[1];
    let at = part.location.as_ref().unwrap().bytes.start;
    assert!(text[at..].starts_with("part(marks: 1)"), "{}", &text[at..]);
}

#[test]
fn rows_nest_by_the_document_not_by_their_bytes() {
    // The question is written in a function, its parts at the call.
    let (_dir, world) = exam_project(
        "#let q(body) = question[#body]\n\n#q[\n  Why?\n  #part(marks: 2)[A.]\n  #part(marks: 3)[B.]\n]\n",
    );
    let found = contributions::contributions(&world, &build("exam"), "en").unwrap();
    let rows = found.panels[0].rows.as_ref().unwrap();
    let depths: Vec<usize> = rows.iter().map(|r| r.depth).collect();
    assert_eq!(depths, [0, 1, 1]);
}

const PACKAGE: &str = "\
[package]
name = \"@school/lab\"
version = \"1.0.0\"
folio-component = \"1\"
edition = \"2027\"

[words.outline]
en = \"Tasks\"
pl = \"Zadania\"

[words.minutes]
en = \"Minutes\"

[words.text]
en = \"Text\"

[words.quick]
en = \"Make it quick\"

[words.teacher]
en = \"Teacher's copy\"
pl = \"Wersja nauczyciela\"

[aggregates.total-minutes]
reads = [\"minutes\"]
function = \"total\"

[studio.status.time]
label = \"minutes\"
aggregate = \"total-minutes\"

[studio.panels.tasks]
title = \"outline\"
elements = [\"task\"]
columns = [
    { label = \"text\", show = \"text\" },
    { label = \"minutes\", fields = [\"minutes\"] },
]

[studio.commands.quick]
label = \"quick\"
set-field = { element = \"task\", field = \"minutes\", value = \"5\" }

[insert.task]
label = \"quick\"
call = \"#task(minutes: 5)[Task.]\"

[studio.commands.add-task]
label = \"quick\"
insert = \"task\"

[studio.roles.teacher]
label = \"teacher\"
colour = \"#2a7f3c\"
";

fn package_world(package: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
         lang = \"pl\"\nstyles = []\n\n\
         [components]\n\"@school/lab\" = { path = \"lab\" }\n";
    let mut world = World::builder().build(manifest, None).unwrap();
    world
        .set_file("lab/folio-package.toml", package.as_bytes().to_vec())
        .unwrap();
    world
        .set_source(
            "lab/lib.fol",
            "#element task(minutes: int = none) {\n  kind: block\n}\n\n\
             #let total(all) = all.map(it => {\n  \
             let m = it.at(\"minutes\", default: none)\n  \
             if m == none { 0 } else { m }\n}).sum(default: 0)\n",
        )
        .unwrap();
    world
        .set_source(
            "main.fol",
            "#task(minutes: 10)[Measure the period.]\n\n#task[Plot the graph.]\n",
        )
        .unwrap();
    world
}

#[test]
fn a_package_declares_its_contributions_in_its_manifest() {
    let world = package_world(PACKAGE);
    let pdf = BuildKey {
        variant: None,
        version: None,
        target: Target::Pdf,
    };
    let found = contributions::contributions(&world, &pdf, "pl").unwrap();
    assert_eq!(found.status.len(), 1);
    assert_eq!(
        (
            found.status[0].label.as_str(),
            found.status[0].value.as_deref()
        ),
        ("Minutes", Some("10"))
    );
    assert_eq!(found.panels.len(), 1);
    let panel = &found.panels[0];
    assert_eq!(panel.title, "Zadania");
    assert_eq!(panel.columns, ["Text", "Minutes"]);
    let rows = panel.rows.as_ref().unwrap();
    let cells: Vec<Vec<&str>> = rows
        .iter()
        .map(|r| r.cells.iter().map(|c| c.as_str()).collect())
        .collect();
    assert_eq!(
        cells,
        [
            vec!["Measure the period.", "10"],
            vec!["Plot the graph.", ""]
        ]
    );
    assert_eq!(found.commands.len(), 2);
    assert_eq!(
        found.commands[1].action,
        Action::Insert {
            entry: "task".into()
        }
    );
    assert_eq!(found.commands[0].label, "Make it quick");
    match &found.commands[0].action {
        Action::SetField { field, value, .. } => {
            assert_eq!((field.as_str(), value.as_str()), ("minutes", "5"));
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(found.roles.len(), 1);
    let role = &found.roles[0];
    assert_eq!(
        (
            role.variant.as_str(),
            role.label.as_str(),
            role.colour.as_str()
        ),
        ("teacher", "Wersja nauczyciela", "#2a7f3c")
    );
}

#[test]
fn a_package_s_contributions_are_checked() {
    // A colour that is not one, a column that shows two things: errors of
    // the manifest.
    let bad = PACKAGE.replace("#2a7f3c", "green").replace(
        "show = \"text\" }",
        "show = \"text\", fields = [\"minutes\"] }",
    );
    let world = package_world(&bad);
    let messages: Vec<String> = folio::compile(&world, Target::Pdf, None)
        .unwrap()
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        .collect();
    assert!(
        messages
            .iter()
            .any(|m| m.contains("`green` is not a colour")),
        "{messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.contains("a column gives either `show` or `fields`")),
        "{messages:?}"
    );

    // An insert entry the package does not declare: an error of the
    // registry.
    let inserting = PACKAGE.replace(
        "set-field = { element = \"task\", field = \"minutes\", value = \"5\" }",
        "insert = \"nothing\"",
    );
    let world = package_world(&inserting);
    let messages: Vec<String> = folio::compile(&world, Target::Pdf, None)
        .unwrap()
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        .collect();
    assert!(
        messages.iter().any(|m| m
            .contains("inserts `nothing`, which is not one of this component's insert entries")),
        "{messages:?}"
    );

    // A word the package does not declare: an error of the registry.
    let unworded = PACKAGE.replace("label = \"quick\"", "label = \"hurry\"");
    let world = package_world(&unworded);
    let messages: Vec<String> = folio::compile(&world, Target::Pdf, None)
        .unwrap()
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        .collect();
    assert!(
        messages
            .iter()
            .any(|m| m.contains("the locale string `hurry`")),
        "{messages:?}"
    );
}
