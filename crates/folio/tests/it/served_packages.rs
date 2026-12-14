//! Packages a host serves (SPEC §3.2, #1387): a package declared by
//! version whose files the host puts in the world, and the report of which
//! pages a new version of it changes.

use folio::served::{self, PageChanges};
use folio::{Severity, Target, World};

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
     compiler = \"0.0.0\"\nlang = \"en\"\nstyles = [\"main.fsty\"]\n\n\
     [variants.notes]\ntargets = [\"pdf\"]\n\n\
     [components]\n\"@school/house\" = { version = \"1.2\" }\n";

const SHEET: &str = "page { page-size: A5; }\ndoc { font: \"Source Serif 4\"; }\n";

fn package(version: &str, style: &str) -> Vec<(String, Vec<u8>)> {
    vec![
        (
            "folio-package.toml".into(),
            format!(
                "[package]\nname = \"@school/house\"\nversion = \"{version}\"\n\
                 folio-component = \"1\"\nedition = \"2027\"\nstyle = \"house.fsty\"\n"
            )
            .into_bytes(),
        ),
        (
            "lib.fol".into(),
            b"#element callout(title: content = none) {\n  kind: block\n}\n".to_vec(),
        ),
        ("house.fsty".into(), style.as_bytes().to_vec()),
    ]
}

/// Three pages of plain text, then a callout on the last.
fn main_text() -> String {
    let mut out = String::new();
    for p in 0..40 {
        out.push_str(&format!(
            "Paragraph {p} says a good deal about very little, at some length, \
             so that the pages fill.\n\n"
        ));
    }
    out.push_str("#callout(title: [Units])[Force is measured in newtons.]\n");
    out
}

fn world() -> World {
    let mut world = World::builder().build(MANIFEST, None).unwrap();
    world.set_source("main.fol", &main_text()).unwrap();
    world.set_source("main.fsty", SHEET).unwrap();
    world
}

fn errors(world: &World) -> Vec<String> {
    folio::compile(
        world,
        Target::Pdf,
        Some(&folio::Name::new("notes").unwrap()),
    )
    .unwrap()
    .diagnostics
    .iter()
    .filter(|d| d.severity == Severity::Error)
    .map(|d| d.message.to_string())
    .collect()
}

#[test]
fn a_project_builds_against_a_package_the_host_serves() {
    let mut world = world();
    // Not served: the component cannot be loaded.
    assert!(!errors(&world).is_empty());

    let changed = served::serve(
        &mut world,
        "@school/house",
        package("1.2.0", "callout { color: #c00000; }"),
    )
    .unwrap();
    assert!(changed.contains("@school/house/lib.fol"), "{changed:?}");
    assert_eq!(errors(&world), Vec::<String>::new());
    let compiled = folio::compile(
        &world,
        Target::Pdf,
        Some(&folio::Name::new("notes").unwrap()),
    )
    .unwrap();
    assert!(compiled.output.is_some());

    // Serving the same files again changes nothing.
    let again = served::serve(
        &mut world,
        "@school/house",
        package("1.2.0", "callout { color: #c00000; }"),
    )
    .unwrap();
    assert!(again.is_empty(), "{again:?}");
    assert_eq!(served::served(&world, "@school/house").len(), 3);

    // A version that does not match what the project asks for.
    served::serve(&mut world, "@school/house", package("2.0.0", "")).unwrap();
    let errors = errors(&world);
    assert!(
        errors.iter().any(|e| e.contains("does not match")),
        "{errors:?}"
    );
}

#[test]
fn the_update_report_lists_exactly_the_pages_a_style_edit_changes() {
    let mut world = world();
    served::serve(
        &mut world,
        "@school/house",
        package("1.2.0", "callout { color: #c00000; }"),
    )
    .unwrap();
    let pages = folio::pages(
        &world,
        Target::Pdf,
        Some(&folio::Name::new("notes").unwrap()),
    )
    .unwrap()
    .unwrap();
    let count = pages.pages.len();
    assert!(count >= 2, "the document has {count} pages");

    let report = served::update_report(
        &mut world,
        "@school/house",
        package("1.2.1", "callout { color: #0000c0; }"),
    )
    .unwrap();
    assert_eq!(report.len(), 1, "{report:?}");
    let PageChanges {
        changed,
        before,
        after,
        ..
    } = &report[0];
    assert_eq!((*before, *after), (count, count));
    assert_eq!(changed, &vec![count], "only the callout's page changes");

    // The world serves what it served before.
    let files = served::served(&world, "@school/house");
    assert!(
        files
            .iter()
            .any(|(p, b)| p == "house.fsty" && b == b"callout { color: #c00000; }")
    );

    // An edit that changes nothing on the pages reports nothing.
    let none = served::update_report(
        &mut world,
        "@school/house",
        package("1.2.1", "callout { color: #c00000; }"),
    )
    .unwrap();
    assert!(none.is_empty(), "{none:?}");
}
