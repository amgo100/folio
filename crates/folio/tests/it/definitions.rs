//! Definitions (SPEC §12.4, #160): a lesson's top-level `#let` constants,
//! formulas and functions listed and edited without opening the source.

use folio::World;
use folio::definitions::{self, Change, DefinitionError};
use folio::style_edit::StyleChange;

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en-GB\"\n";

const MAIN: &str = "#let g = 9.81\n\
#let rad(angle) = angle * calc.pi / 180\n\
#let height(x, u: 1, angle: 45) = x * calc.tan(rad(angle)) - g * x * x / (2 * u * u)\n\
#let (a, b) = (1, 2)\n\
\n\
A ball falls at $g$ #g m/s². #height(2, u: 12)\n\
#let late = g * 2\n\
#let f(..rest) = rest\n\
#for x in (1, 2) [#x]\n";

fn world() -> World {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("main.fol", MAIN).unwrap();
    world
}

fn apply(world: &mut World, change: &StyleChange) -> String {
    let file = &change.files[0];
    let mut text = world.source(&file.path).unwrap().text().to_owned();
    text.replace_range(file.range.clone(), &file.text);
    world.set_source(&file.path, &text).unwrap();
    text
}

#[test]
fn top_level_bindings_are_listed_with_values_and_uses() {
    let world = world();
    let found = definitions::definitions(&world, None, None).unwrap();
    let names: Vec<_> = found.iter().map(|d| d.name.as_str()).collect();
    // The destructuring binding is left out.
    assert_eq!(names, ["g", "rad", "height", "late", "f"]);
    let g = &found[0];
    assert_eq!((g.expr.as_str(), g.params.as_deref()), ("9.81", None));
    assert_eq!(g.value.as_deref(), Some("9.81"));
    assert_eq!(&MAIN[g.range.clone()], "let g = 9.81");
    // In `height`, in math, in markup and in `late`.
    assert_eq!(g.uses, 4);
    let height = &found[2];
    assert!(height.is_function());
    assert_eq!(height.params.as_deref(), Some("x, u: 1, angle: 45"));
    assert!(height.expr.starts_with("x * calc.tan"));
    assert_eq!(height.value, None);
    assert_eq!(height.uses, 1);
    // `rad`'s parameter `angle` is not a use of anything, and `x` of the
    // loop binds.
    assert_eq!(found[1].uses, 1);
    assert_eq!(found[3].value.as_deref(), Some("19.62"));
    assert_eq!(found[4].uses, 0);
}

#[test]
fn a_definition_is_set_in_place() {
    let mut world = world();
    let found = definitions::definitions(&world, None, None).unwrap();
    let start = found[0].range.start;
    let change = definitions::edit(
        &world,
        &Change::Set {
            path: "main.fol".into(),
            start,
            params: None,
            expr: "9.8".into(),
        },
    )
    .unwrap();
    let text = apply(&mut world, &change);
    assert!(text.starts_with("#let g = 9.8\n#let rad"), "{text}");
    let found = definitions::definitions(&world, None, None).unwrap();
    assert_eq!(found[3].value.as_deref(), Some("19.6"));

    // A value made a function, and a function's parameters changed.
    let height = found[2].range.start;
    let change = definitions::edit(
        &world,
        &Change::Set {
            path: "main.fol".into(),
            start: height,
            params: Some("x, u: 1".into()),
            expr: "x / u".into(),
        },
    )
    .unwrap();
    let text = apply(&mut world, &change);
    assert!(text.contains("\n#let height(x, u: 1) = x / u\n"), "{text}");
    let late = definitions::definitions(&world, None, None).unwrap()[3]
        .range
        .start;
    let change = definitions::edit(
        &world,
        &Change::Set {
            path: "main.fol".into(),
            start: late,
            params: Some("k".into()),
            expr: "g * k".into(),
        },
    )
    .unwrap();
    assert!(apply(&mut world, &change).contains("#let late(k) = g * k\n"));
}

#[test]
fn an_expression_that_does_not_read_as_written_is_refused() {
    let world = world();
    let start = definitions::definitions(&world, None, None).unwrap()[0]
        .range
        .start;
    for expr in ["9.81 #let y = 2", "(1, 2", "1\n= Heading", ""] {
        let refused = definitions::edit(
            &world,
            &Change::Set {
                path: "main.fol".into(),
                start,
                params: None,
                expr: expr.into(),
            },
        );
        assert!(
            matches!(refused, Err(DefinitionError::BadExpression(_))),
            "{expr:?}: {refused:?}"
        );
    }
    assert_eq!(
        definitions::edit(
            &world,
            &Change::Set {
                path: "main.fol".into(),
                start: start + 1,
                params: None,
                expr: "1".into(),
            },
        ),
        Err(DefinitionError::NoDefinition(start + 1))
    );
}

#[test]
fn definitions_are_added_and_removed() {
    let mut world = world();
    let add = |name: &str, params: Option<&str>, expr: &str| Change::Add {
        path: "main.fol".into(),
        name: name.into(),
        params: params.map(Into::into),
        expr: expr.into(),
    };
    let change = definitions::edit(&world, &add("speed", None, "12")).unwrap();
    let text = apply(&mut world, &change);
    // After the last top-level `#let`.
    assert!(
        text.contains("#let f(..rest) = rest\n#let speed = 12\n"),
        "{text}"
    );
    let change = definitions::edit(&world, &add("range-of", Some("u, a"), "u * u / g")).unwrap();
    apply(&mut world, &change);
    assert_eq!(
        definitions::edit(&world, &add("g", None, "1")),
        Err(DefinitionError::Taken("g".into()))
    );
    for name in ["1x", "a b", "none", ""] {
        assert!(
            matches!(
                definitions::edit(&world, &add(name, None, "1")),
                Err(DefinitionError::BadName(_))
            ),
            "{name:?}"
        );
    }
    let found = definitions::definitions(&world, None, None).unwrap();
    let speed = found.iter().find(|d| d.name == "speed").unwrap();
    let change = definitions::edit(
        &world,
        &Change::Remove {
            path: "main.fol".into(),
            start: speed.range.start,
        },
    )
    .unwrap();
    let text = apply(&mut world, &change);
    assert!(
        text.contains("#let f(..rest) = rest\n#let range-of(u, a) = u * u / g\n#for"),
        "{text}"
    );

    // A file without definitions takes its first at the start.
    let mut empty = World::new(MANIFEST).unwrap();
    empty.set_source("main.fol", "Text.\n").unwrap();
    let change = definitions::edit(&empty, &add("k", None, "2")).unwrap();
    assert_eq!(apply(&mut empty, &change), "#let k = 2\nText.\n");
}

#[test]
fn reads_in_patterns_count_and_imports_come_first() {
    let main = "// Lesson 3\n#import \"consts.fol\": c\n#import \"consts.fol\" as m\n\n#let (a, b) = (c, 2)\n#let _ = c\n#for (k, v) in (c,) [#k #m.c]\nText.\n";
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("main.fol", main).unwrap();
    world.set_source("consts.fol", "#let c = 3\n").unwrap();
    let found = definitions::definitions(&world, None, None).unwrap();
    // The entry file defines nothing listed; `c` is read by the import, in
    // the three patterns' values and as a field of the module.
    assert_eq!(found.len(), 1);
    assert_eq!((found[0].path.as_str(), found[0].uses), ("consts.fol", 5));
    assert_eq!(found[0].value.as_deref(), Some("3"));
    // A new definition goes after the bindings and imports it may read.
    let change = definitions::edit(
        &world,
        &Change::Add {
            path: "main.fol".into(),
            name: "speed".into(),
            params: None,
            expr: "c * 2".into(),
        },
    )
    .unwrap();
    let text = apply(&mut world, &change);
    assert!(
        text.contains("#let _ = c\n#let speed = c * 2\n#for"),
        "{text}"
    );
}

#[test]
fn a_package_s_files_are_not_listed() {
    let manifest = format!("{MANIFEST}\n[components]\nhouse = {{ path = \"packages/house\" }}\n");
    let mut world = World::new(&manifest).unwrap();
    world.set_source("main.fol", "#let k = 1\n").unwrap();
    world
        .set_source("packages/house/lib.fol", "#let shared = 2\n")
        .unwrap();
    world
        .set_source("@school/house/lib.fol", "#let outside = 3\n")
        .unwrap();
    let names: Vec<_> = definitions::definitions(&world, None, None)
        .unwrap()
        .into_iter()
        .map(|d| d.name)
        .collect();
    assert_eq!(names, ["k"]);
}

#[test]
fn a_name_bound_again_has_only_its_last_value() {
    let mut world = World::new(MANIFEST).unwrap();
    world
        .set_source("main.fol", "#let g = 9.81\nOld #g.\n#let g = 10\nNew #g.\n")
        .unwrap();
    let found = definitions::definitions(&world, None, None).unwrap();
    let values: Vec<_> = found.iter().map(|d| d.value.as_deref()).collect();
    assert_eq!(values, [None, Some("10")]);
}

#[test]
fn a_removal_takes_the_statement_s_semicolon() {
    let mut world = World::new(MANIFEST).unwrap();
    world
        .set_source("main.fol", "#let g = 9.81; It falls.\n#let k = 2;\nText.\n")
        .unwrap();
    for expected in ["It falls.\n#let k = 2;\nText.\n", "It falls.\nText.\n"] {
        let start = definitions::definitions(&world, None, None).unwrap()[0]
            .range
            .start;
        let change = definitions::edit(
            &world,
            &Change::Remove {
                path: "main.fol".into(),
                start,
            },
        )
        .unwrap();
        assert_eq!(apply(&mut world, &change).trim_start(), expected);
    }
}

#[test]
fn a_name_an_import_or_a_destructuring_binds_again_has_no_value() {
    let mut world = World::new(MANIFEST).unwrap();
    world
        .set_source("data.fol", "#let g = 10\n#let h = 3\n")
        .unwrap();
    world
        .set_source(
            "main.fol",
            "#let g = 9.81\n#let h = 1\n#let k = 2\n#let m = 4\n\
             #import \"data.fol\": g\n#let (h, x) = (5, 6)\n#import \"data.fol\" as k\n#g #h #k.h #m #x\n",
        )
        .unwrap();
    let found = definitions::definitions(&world, None, None).unwrap();
    let values: Vec<_> = found
        .iter()
        .filter(|d| d.path == "main.fol")
        .map(|d| (d.name.as_str(), d.value.as_deref()))
        .collect();
    assert_eq!(
        values,
        [("g", None), ("h", None), ("k", None), ("m", Some("4"))]
    );
}

#[test]
fn a_long_value_is_cut() {
    let mut world = World::new(MANIFEST).unwrap();
    world
        .set_source(
            "main.fol",
            "#let a = range(10)\n#let b = (a, a, a, a, a, a, a, a)\n#let c = (b, b, b, b, b, b, b, b)\n\
             #let d = (c, c, c, c, c, c, c, c)\n#let e = (d, d, d, d, d, d, d, d)\n#let f = (e, e, e, e, e, e, e, e)\n",
        )
        .unwrap();
    let found = definitions::definitions(&world, None, None).unwrap();
    let f = found.iter().find(|d| d.name == "f").unwrap();
    let value = f.value.as_deref().unwrap();
    assert!(value.ends_with('…'), "{value}");
    assert!(value.chars().count() <= 120);
}

#[test]
fn a_package_s_file_is_not_edited() {
    let manifest = format!("{MANIFEST}\n[components]\nhouse = {{ path = \"packages/house\" }}\n");
    let mut world = World::new(&manifest).unwrap();
    world.set_source("main.fol", "#let k = 1\n").unwrap();
    world
        .set_source("packages/house/lib.fol", "#let shared = 2\n")
        .unwrap();
    let change = Change::Add {
        path: "packages/house/lib.fol".into(),
        name: "more".into(),
        params: None,
        expr: "3".into(),
    };
    assert!(matches!(
        definitions::edit(&world, &change),
        Err(DefinitionError::NoFile(_))
    ));
}

#[test]
fn a_new_definition_follows_a_later_import_and_takes_no_imported_name() {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("consts.fol", "#let c = 3\n").unwrap();
    world
        .set_source(
            "main.fol",
            "#let a = 1\n#import \"consts.fol\": c\nText #c.\n",
        )
        .unwrap();
    let add = |name: &str| Change::Add {
        path: "main.fol".into(),
        name: name.into(),
        params: None,
        expr: "c * 2".into(),
    };
    assert!(matches!(
        definitions::edit(&world, &add("c")),
        Err(DefinitionError::Taken(_))
    ));
    let change = definitions::edit(&world, &add("b")).unwrap();
    let text = apply(&mut world, &change);
    assert_eq!(
        text,
        "#let a = 1\n#import \"consts.fol\": c\n#let b = c * 2\nText #c.\n"
    );
}

#[test]
fn a_definition_can_be_added_beside_a_wildcard_import() {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("consts.fol", "#let c = 3\n").unwrap();
    world
        .set_source("main.fol", "#import \"consts.fol\": *\nText #c.\n")
        .unwrap();
    world
        .set_source("other.fol", "#image(\"a.png\")\n")
        .unwrap();
    let change = definitions::edit(
        &world,
        &Change::Add {
            path: "main.fol".into(),
            name: "speed".into(),
            params: None,
            expr: "12".into(),
        },
    )
    .unwrap();
    // A name the module it imports binds, or a library function another
    // file calls, is taken.
    for name in ["c", "image"] {
        let taken = Change::Add {
            path: "main.fol".into(),
            name: name.into(),
            params: None,
            expr: "12".into(),
        };
        assert!(matches!(
            definitions::edit(&world, &taken),
            Err(DefinitionError::Taken(_))
        ));
    }
    assert_eq!(
        apply(&mut world, &change),
        "#import \"consts.fol\": *\n#let speed = 12\nText #c.\n"
    );
}
