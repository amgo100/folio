//! Packages a host serves (SPEC §3.2, #1387): a package declared by
//! version whose files the host puts in the world, and the report of which
//! pages a new version of it changes.

use folio::served::{self, PageChanges, Unit};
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
        &world,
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
        &world,
        "@school/house",
        package("1.2.1", "callout { color: #c00000; }"),
    )
    .unwrap();
    assert!(none.is_empty(), "{none:?}");
}

/// A project whose notes are built for PDF, Word and PowerPoint, in two
/// versions, against the served package; its callout on the last slide.
fn office_world() -> World {
    let manifest = MANIFEST
        .replace(
            "compiler = \"0.0.0\"\n",
            "compiler = \"0.0.0\"\nversions = [\"A\", \"B\"]\n",
        )
        .replace(
            "targets = [\"pdf\"]",
            "targets = [\"pdf\", \"docx\", \"pptx\"]",
        );
    let mut world = World::builder().build(&manifest, None).unwrap();
    world
        .set_source(
            "main.fol",
            "#slide[= One\n\nThe first slide.]\n\n#slide[= Two\n\nThe second slide.]\n\n\
             #slide[= Three\n\n#callout(title: [Units])[Force is measured in newtons.]]\n",
        )
        .unwrap();
    world.set_source("main.fsty", SHEET).unwrap();
    served::serve(
        &mut world,
        "@school/house",
        package("1.2.0", "callout { color: #c00000; }"),
    )
    .unwrap();
    world
}

/// The update report covers every build in every version (#1387): PDF
/// pages, the PowerPoint slides whose parts change, and a Word document as
/// a whole, with the package parts that differ.
#[test]
fn the_update_report_covers_office_builds_and_versions() {
    let world = office_world();
    let report = served::update_report(
        &world,
        "@school/house",
        package("1.2.1", "callout { color: #0000c0; }"),
    )
    .unwrap();
    let mut seen: Vec<(String, Target)> = report
        .iter()
        .map(|c| (c.version.as_ref().unwrap().to_string(), c.target))
        .collect();
    seen.sort();
    assert_eq!(
        seen,
        [
            ("A".into(), Target::Pdf),
            ("A".into(), Target::Docx),
            ("A".into(), Target::Pptx),
            ("B".into(), Target::Pdf),
            ("B".into(), Target::Docx),
            ("B".into(), Target::Pptx),
        ]
    );
    for changes in &report {
        match changes.target {
            Target::Pptx => {
                assert_eq!(changes.unit, Unit::Slide);
                assert_eq!((changes.before, changes.after), (3, 3));
                assert_eq!(
                    changes.changed,
                    [3],
                    "only the callout's slide: {changes:?}"
                );
                assert!(
                    changes.parts.iter().any(|p| p == "ppt/slides/slide3.xml"),
                    "{changes:?}"
                );
            }
            Target::Docx => {
                assert_eq!(changes.unit, Unit::Document);
                assert_eq!(changes.changed, [1]);
                assert!(!changes.parts.is_empty());
            }
            _ => {
                assert_eq!(changes.unit, Unit::Page);
                assert!(changes.parts.is_empty());
            }
        }
    }
}

/// A served package is locked in `folio.lock` as a package by path is, and
/// a build checks the pin: a new version served without locking it again
/// is reported (#1387).
#[test]
fn a_served_package_is_locked() {
    let mut world = world();
    served::serve(
        &mut world,
        "@school/house",
        package("1.2.0", "callout { color: #c00000; }"),
    )
    .unwrap();
    let locked = folio::loader::lock_components(&world, &[]).unwrap();
    assert!(locked.declares_packages);
    assert!(
        locked
            .notes
            .iter()
            .any(|n| n == "locked `@school/house` at version 1.2.0"),
        "{:?}",
        locked.notes
    );
    let text = locked.lockfile.to_text();
    world.set_lockfile(Some(&text)).unwrap();
    assert_eq!(errors(&world), Vec::<String>::new());
    let again = folio::loader::lock_components(&world, &[]).unwrap();
    assert!(again.notes.is_empty(), "{:?}", again.notes);

    // Another version served: the pin no longer holds until it is locked.
    served::serve(
        &mut world,
        "@school/house",
        package("1.2.1", "callout { color: #0000c0; }"),
    )
    .unwrap();
    let all: Vec<String> = folio::compile(
        &world,
        Target::Pdf,
        Some(&folio::Name::new("notes").unwrap()),
    )
    .unwrap()
    .diagnostics
    .iter()
    .filter(|d| d.code.as_deref() == Some(folio_core::package::PIN_CODE))
    .map(|d| d.message.to_string())
    .collect();
    assert!(!all.is_empty(), "the pin is checked");
    let relocked = folio::loader::lock_components(&world, &[]).unwrap();
    assert!(
        relocked
            .notes
            .iter()
            .any(|n| n.contains("locked `@school/house` again, at version 1.2.1")),
        "{:?}",
        relocked.notes
    );
}

/// A full read of a store keeps the files of a package the host serves,
/// which the store does not hold (#1387).
#[test]
fn a_full_load_keeps_what_the_host_serves() {
    use folio::store::{self, MemoryStore};
    let mut memory = MemoryStore::new();
    memory.insert("folio.toml", MANIFEST);
    memory.insert("main.fol", main_text());
    memory.insert("main.fsty", SHEET);
    let mut world = store::world(&mut memory, World::builder()).unwrap();
    served::serve(
        &mut world,
        "@school/house",
        package("1.2.0", "callout { color: #c00000; }"),
    )
    .unwrap();
    assert_eq!(errors(&world), Vec::<String>::new());
    let changed = store::load(&mut memory, &mut world).unwrap();
    assert!(changed.is_empty(), "{changed:?}");
    // So does an update of every file, which reads the manifest again.
    memory.insert(
        "folio.toml",
        MANIFEST.replace("lang = \"en\"", "lang = \"pl\""),
    );
    let update = store::update(&mut memory, &mut world, &[""]).unwrap();
    assert_eq!(
        update.changed.iter().collect::<Vec<_>>(),
        ["folio.toml"],
        "{update:?}"
    );
    assert_eq!(served::served(&world, "@school/house").len(), 3);
    assert_eq!(errors(&world), Vec::<String>::new());
}

/// A package whose declaration changes from a path to a version: the files
/// the store held under its root go with the store's, and the project
/// builds against what the host serves, or reports that it serves nothing
/// (#1466).
#[test]
fn a_package_declared_by_version_after_a_path_drops_the_store_s_files() {
    use folio::store::{self, MemoryStore, SourceStore};
    let by_path = MANIFEST.replace("{ version = \"1.2\" }", "{ path = \"../house\" }");
    let mut memory = MemoryStore::new();
    memory.insert("folio.toml", by_path.clone());
    memory.insert("main.fol", main_text());
    memory.insert("main.fsty", SHEET);
    let files = package("1.2.0", "callout { color: #c00000; }");
    for (path, bytes) in &files {
        memory.insert(format!("@school/house/{path}"), bytes.clone());
    }
    let mut world = store::world(&mut memory, World::builder()).unwrap();
    assert_eq!(errors(&world), Vec::<String>::new());

    // The host moves the project to a served version and drops the store's
    // copy of the package.
    memory.insert("folio.toml", MANIFEST);
    let mut paths = vec!["folio.toml".to_owned()];
    for (path, _) in &files {
        let path = format!("@school/house/{path}");
        memory.remove(&path).unwrap();
        paths.push(path);
    }
    let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
    store::update(&mut memory, &mut world, &paths).unwrap();
    assert!(
        served::served(&world, "@school/house").is_empty(),
        "the store's old files are gone"
    );
    assert!(!errors(&world).is_empty(), "nothing is served yet");

    // A full read keeps nothing of them either.
    store::load(&mut memory, &mut world).unwrap();
    assert!(served::served(&world, "@school/house").is_empty());

    // Once the host serves it, the project builds, and a full read keeps
    // what it serves.
    served::serve(&mut world, "@school/house", files.clone()).unwrap();
    assert_eq!(errors(&world), Vec::<String>::new());
    store::load(&mut memory, &mut world).unwrap();
    assert_eq!(served::served(&world, "@school/house").len(), 3);

    // And back to a path: the store's files are read again, the served
    // ones dropped.
    memory.insert("folio.toml", by_path);
    let changed = package("1.2.0", "callout { color: #0000c0; }");
    for (path, bytes) in &changed {
        memory.insert(format!("@school/house/{path}"), bytes.clone());
    }
    store::update(&mut memory, &mut world, &[""]).unwrap();
    assert_eq!(errors(&world), Vec::<String>::new());
    assert!(
        world
            .source("@school/house/house.fsty")
            .is_some_and(|s| s.text().contains("#0000c0"))
    );

    // And to a version once more, the store's files removed: nothing of
    // theirs is taken for what the host serves.
    memory.insert("folio.toml", MANIFEST);
    let mut paths = vec!["folio.toml".to_owned()];
    for (path, _) in &changed {
        let path = format!("@school/house/{path}");
        memory.remove(&path).unwrap();
        paths.push(path);
    }
    let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
    store::update(&mut memory, &mut world, &paths).unwrap();
    assert!(served::served(&world, "@school/house").is_empty());
    assert!(!errors(&world).is_empty(), "nothing is served");
}

/// A package the host serves before the project declares it stays served
/// across reads of the store until it is declared (#1466).
#[test]
fn a_package_served_before_its_declaration_stays_served() {
    use folio::store::{self, MemoryStore};
    let undeclared = MANIFEST.replace("\"@school/house\" = { version = \"1.2\" }\n", "");
    let mut memory = MemoryStore::new();
    memory.insert("folio.toml", undeclared);
    memory.insert("main.fol", "Text.\n");
    memory.insert("main.fsty", SHEET);
    let mut world = store::world(&mut memory, World::builder()).unwrap();
    served::serve(
        &mut world,
        "@school/house",
        package("1.2.0", "callout { color: #c00000; }"),
    )
    .unwrap();
    memory.insert("main.fol", main_text());
    store::update(&mut memory, &mut world, &["main.fol"]).unwrap();
    memory.insert("folio.toml", MANIFEST);
    store::update(&mut memory, &mut world, &["folio.toml"]).unwrap();
    store::load(&mut memory, &mut world).unwrap();
    assert_eq!(served::served(&world, "@school/house").len(), 3);
    assert_eq!(errors(&world), Vec::<String>::new());
}

/// What the host serves under a package declared by a path, where the
/// store holds none of its files, stays across reads of the store and
/// serves the package once it is declared by version; files the store put
/// there in their place, once the store drops them, are not kept (#1466).
#[test]
fn what_the_host_serves_stays_until_a_store_s_files_replace_it() {
    use folio::store::{self, MemoryStore, SourceStore};
    let by_path = MANIFEST.replace("{ version = \"1.2\" }", "{ path = \"../house\" }");
    let mut memory = MemoryStore::new();
    memory.insert("folio.toml", by_path);
    memory.insert("main.fol", main_text());
    memory.insert("main.fsty", SHEET);
    let mut world = store::world(&mut memory, World::builder()).unwrap();
    let files = package("1.2.0", "callout { color: #c00000; }");
    served::serve(&mut world, "@school/house", files.clone()).unwrap();
    store::update(&mut memory, &mut world, &["main.fol"]).unwrap();
    store::load(&mut memory, &mut world).unwrap();
    memory.insert("folio.toml", MANIFEST);
    store::update(&mut memory, &mut world, &["folio.toml"]).unwrap();
    assert_eq!(served::served(&world, "@school/house").len(), 3);
    assert_eq!(errors(&world), Vec::<String>::new());

    // The store puts its own copy of one file there, then drops it: the
    // others are still what the host served, but the set is not, so none
    // is kept.
    let path = "@school/house/house.fsty";
    memory.insert(path, "callout { color: #00c000; }");
    store::update(&mut memory, &mut world, &[path]).unwrap();
    memory.remove(path).unwrap();
    store::update(&mut memory, &mut world, &[path]).unwrap();
    store::load(&mut memory, &mut world).unwrap();
    assert!(served::served(&world, "@school/house").is_empty());
    assert!(!errors(&world).is_empty(), "nothing is served");
}

/// Setting a served file to the text it has changes nothing, and the
/// package stays served (#1466).
#[test]
fn setting_a_served_file_to_its_own_text_keeps_it_served() {
    use folio::store::{self, MemoryStore};
    let mut memory = MemoryStore::new();
    memory.insert("folio.toml", MANIFEST);
    memory.insert("main.fol", main_text());
    memory.insert("main.fsty", SHEET);
    let mut world = store::world(&mut memory, World::builder()).unwrap();
    served::serve(
        &mut world,
        "@school/house",
        package("1.2.0", "callout { color: #c00000; }"),
    )
    .unwrap();
    let path = "@school/house/house.fsty";
    let text = world.source(path).unwrap().text().to_owned();
    world.set_source(path, &text).unwrap();
    store::load(&mut memory, &mut world).unwrap();
    assert_eq!(served::served(&world, "@school/house").len(), 3);
    assert_eq!(errors(&world), Vec::<String>::new());
}

/// A served package carries its fonts too, and so does a portable copy of
/// the project (#2045).
#[test]
fn a_served_package_carries_its_fonts() {
    let font = folio::bundled_fonts()
        .into_iter()
        .find(|f| f.origin() == &folio::FontOrigin::Bundled("SourceSerif4-Regular.otf".into()))
        .unwrap()
        .data()
        .to_vec();
    let mut world = World::builder()
        .bundled_fonts([])
        .font_settings(folio::FontSettings::isolated())
        .build(MANIFEST, None)
        .unwrap();
    world.set_source("main.fol", "Plain text.\n").unwrap();
    world.set_source("main.fsty", SHEET).unwrap();
    let mut files = package("1.2.0", "");
    files.push(("fonts/Serif.otf".into(), font.clone()));
    served::serve(&mut world, "@school/house", files).unwrap();
    assert_eq!(errors(&world), Vec::<String>::new());
    assert!(
        folio::fonts(&world)
            .unwrap()
            .contains_family("Source Serif 4")
    );
    let copy = folio::portable::export(&world).portable;
    assert_eq!(
        copy.files().get("@school/house/fonts/Serif.otf"),
        Some(&font)
    );
}
