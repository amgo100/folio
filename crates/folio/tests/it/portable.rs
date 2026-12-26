//! A project in portable form (SPEC §12.1, #1388): a host exports a copy
//! for an agent, the agent builds and edits it with the command line's
//! loader, and the host imports it back after every build and the leak
//! check pass.

use folio::leaks::LEAK_TEXT;
use folio::portable::{self, MARKER, PackageSource, Portable, PortableError};
use folio::store::{self, MemoryStore};
use folio::{Name, Target, World, served};

const MANIFEST: &str = "# The physics notes.\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
     compiler = \"0.0.0\"\nlang = \"en\"\nstyles = [\"main.fsty\"]\n\n\
     [variants.exam]\ntargets = [\"pdf\", \"docx\"]\n\n\
     [variants.markscheme]\ntargets = [\"pdf\"]\n\n\
     [components]\n\"@school/house\" = { version = \"1.2\" }\n\n\
     [components.\"@school/extra\"]\npath = \"../extra\" # beside the project\n";

const SHEET: &str = "page { page-size: A5; }\ndoc { font: \"Source Serif 4\"; }\n\
     figure { placement: here; }\nfigure.answer { display: none; }\n\
     @variant markscheme { figure.answer { display: block; } }\n";

/// An answer of more than six words, which the exam hides.
const ANSWER: &str = "The speed is nineteen point six metres per second";

fn package(name: &str, element: &str, style: &str) -> Vec<(String, Vec<u8>)> {
    vec![
        (
            "folio-package.toml".into(),
            format!(
                "[package]\nname = \"{name}\"\nversion = \"1.2.0\"\n\
                 folio-component = \"1\"\nedition = \"2027\"\nstyle = \"style.fsty\"\n"
            )
            .into_bytes(),
        ),
        (
            "lib.fol".into(),
            format!("#element {element}(title: content = none) {{\n  kind: block\n}}\n")
                .into_bytes(),
        ),
        ("style.fsty".into(), style.as_bytes().to_vec()),
    ]
}

fn main_text(subject: &str, extra: &str) -> String {
    format!(
        "#doc(title: [Forces], subject: \"{subject}\")\n\n= Question one\n\n\
         A ball is dropped from rest. Find its speed after two seconds.\n\n\
         #figure(class: \"answer\")[{ANSWER}.]\n\n\
         #callout(title: [Units])[Force is measured in newtons.]\n\n\
         #aside[{extra}]\n"
    )
}

/// The host: a project in a store of its own, the package `@school/extra`
/// declared by a path outside the project with its files in the store
/// under its root, and `@school/house` served, both locked.
fn host() -> (MemoryStore, World) {
    let mut memory = MemoryStore::new();
    memory.insert("folio.toml", MANIFEST);
    memory.insert(
        "main.fol",
        main_text("Kinematics", "Air resistance is ignored."),
    );
    memory.insert("main.fsty", SHEET);
    memory.insert("data/g.csv", "g\n9.8\n");
    for (path, bytes) in package("@school/extra", "aside", "aside { color: #008000; }") {
        memory.insert(format!("@school/extra/{path}"), bytes);
    }
    let mut world = store::world(&mut memory, World::builder()).unwrap();
    served::serve(
        &mut world,
        "@school/house",
        package("@school/house", "callout", "callout { color: #c00000; }"),
    )
    .unwrap();
    let locked = folio::loader::lock_components(&world, &[]).unwrap();
    let lock = locked.lockfile.to_text();
    store::save(&mut memory, &mut world, "folio.lock", lock.as_bytes()).unwrap();
    (memory, world)
}

/// Every build's output, in the order of `World::versioned_builds`.
fn outputs(world: &World) -> Vec<(String, Option<Vec<u8>>)> {
    folio::compile_all(world)
        .into_iter()
        .map(|o| {
            let compiled = o.result.unwrap();
            let errors: Vec<_> = compiled
                .diagnostics
                .iter()
                .filter(|d| d.is_error())
                .map(|d| d.message.to_string())
                .collect();
            assert_eq!(errors, Vec::<String>::new(), "{:?} {}", o.variant, o.target);
            (
                format!("{:?} {}", o.variant.map(|v| v.to_string()), o.target),
                compiled.output.map(|b| b.to_vec()),
            )
        })
        .collect()
}

/// The world `folio build` makes of a project folder.
fn cli_world(dir: &std::path::Path) -> World {
    let mut loader = folio::loader::Loader::new(dir).unwrap();
    let mut world = loader.world(World::builder()).unwrap();
    let mut warnings = Vec::new();
    loader.load(&mut world, &mut warnings).unwrap();
    assert_eq!(warnings, []);
    world
}

#[test]
fn an_exported_project_edited_by_the_cli_imports_with_the_hosts_outputs() {
    let (mut memory, mut host) = host();
    let before = outputs(&host);

    let export = portable::export(&host);
    assert_eq!(export.notes, Vec::<String>::new());
    let copy = &export.portable;
    let manifest = std::str::from_utf8(&copy.files()["folio.toml"]).unwrap();
    assert!(
        manifest.contains("\"@school/house\" = { path = \"@school/house\" }"),
        "{manifest}"
    );
    assert!(
        manifest.contains("path = \"@school/extra\" # beside the project"),
        "{manifest}"
    );
    assert!(manifest.starts_with("# The physics notes."), "{manifest}");
    assert!(copy.files().contains_key("@school/house/lib.fol"));
    assert!(copy.files().contains_key("@school/extra/lib.fol"));
    assert!(copy.files().contains_key("data/g.csv"));
    assert!(copy.files().contains_key("folio.lock"));
    let exported = copy.exported().unwrap().unwrap();
    assert_eq!(exported.compiler, folio::VERSION);
    assert_eq!(exported.packages.len(), 2);
    // The zip gives the same bytes each time and reads back as it was.
    let zip = copy.to_zip();
    assert_eq!(zip, portable::export(&host).portable.to_zip());
    assert_eq!(&Portable::from_zip(&zip).unwrap(), copy);

    // The agent's folder builds as the host's project does.
    let dir = tempfile::tempdir().unwrap();
    copy.write_dir(dir.path()).unwrap();
    assert!(dir.path().join(MARKER).is_file());
    let agent = cli_world(dir.path());
    assert_eq!(outputs(&agent), before);

    // The agent edits a source; the host makes the same edit itself.
    let edited = main_text("Kinematics", "Air resistance is small.");
    std::fs::write(dir.path().join("main.fol"), &edited).unwrap();
    let agent = cli_world(dir.path());
    store::save(&mut memory, &mut host, "main.fol", edited.as_bytes()).unwrap();
    let after = outputs(&host);
    assert_ne!(after, before);
    assert_eq!(outputs(&agent), after);

    // The agent pushes its folder back as a zip.
    let back = Portable::from_zip(&Portable::read_dir(dir.path()).unwrap().to_zip()).unwrap();
    let import = portable::import(&back, Some(&export.exported), World::builder()).unwrap();
    assert!(import.ok(), "{}", import.to_json());
    assert_eq!(import.notes, Vec::<String>::new());
    // The declarations are the host's again, the served package's files
    // apart from the project's.
    assert_eq!(
        std::str::from_utf8(&import.files.files()["folio.toml"]).unwrap(),
        MANIFEST
    );
    assert!(!import.files.files().contains_key(MARKER));
    assert!(!import.files.files().contains_key("@school/house/lib.fol"));
    assert!(import.files.files().contains_key("@school/extra/lib.fol"));
    let mut snapshot = memory.clone();
    assert_eq!(
        import.files.files(),
        MemoryStore::snapshot(&mut snapshot).unwrap().files()
    );
    assert_eq!(import.packages.len(), 2);
    let house = &import.packages[0];
    assert_eq!(house.name, "@school/house");
    assert_eq!(house.source, PackageSource::Served);
    assert!(!house.changed);
    let mut served = served::served(&host, "@school/house");
    served.sort();
    assert_eq!(house.files, served);
    assert_eq!(import.packages[1].source, PackageSource::Path);
    assert!(import.packages[1].files.is_empty());

    // Every build, with the outputs the host's own edit gives.
    let built: Vec<_> = import
        .builds
        .iter()
        .map(|b| {
            (
                format!(
                    "{:?} {}",
                    b.variant.as_ref().map(|v| v.to_string()),
                    b.target
                ),
                b.output.as_ref().map(|o| o.to_vec()),
            )
        })
        .collect();
    assert_eq!(built, after);
    let json: serde_json::Value = serde_json::from_str(&import.to_json()).unwrap();
    assert_eq!(json["ok"], true);
    assert_eq!(json["builds"].as_array().unwrap().len(), after.len());
}

#[test]
fn an_import_runs_the_leak_check_and_reports_it() {
    let (_, host) = host();
    // No numbering group: the leak check is not on by default.
    assert!(!folio::checks_leaks_by_default(&host));
    let export = portable::export(&host);
    let mut files = export.portable.files().clone();
    // The agent repeats the answer the exam hides in its metadata.
    files.insert(
        "main.fol".into(),
        main_text(ANSWER, "Air resistance is ignored.").into_bytes(),
    );
    let import = portable::import(
        &Portable::from_files(files).unwrap(),
        Some(&export.exported),
        World::builder(),
    )
    .unwrap();
    assert!(!import.ok());
    let exam = import
        .builds
        .iter()
        .find(|b| b.variant == Name::new("exam") && b.target == Target::Pdf)
        .unwrap();
    assert!(
        exam.diagnostics
            .iter()
            .any(|d| d.code.as_deref() == Some(LEAK_TEXT)),
        "{:?}",
        exam.diagnostics
    );
    let json: serde_json::Value = serde_json::from_str(&import.to_json()).unwrap();
    assert_eq!(json["ok"], false);
    let text = json.to_string();
    assert!(text.contains(LEAK_TEXT), "{text}");
}

#[test]
fn an_import_reports_what_the_agent_changed_in_a_package_and_its_declarations() {
    let (_, host) = host();
    let export = portable::export(&host);
    let mut files = export.portable.files().clone();
    files.insert(
        "@school/house/style.fsty".into(),
        b"callout { color: #0000c0; }".to_vec(),
    );
    let manifest = String::from_utf8(files["folio.toml"].clone()).unwrap();
    files.insert(
        "folio.toml".into(),
        manifest
            .replace("path = \"@school/extra\"", "path = \"vendor/extra\"")
            .into_bytes(),
    );
    // The agent also records the new files' hash in the copy's marker,
    // which the import does not trust.
    let mut marker: serde_json::Value = serde_json::from_slice(&files[MARKER]).unwrap();
    marker["packages"][0]["hash"] = "0".repeat(64).into();
    files.insert(MARKER.into(), serde_json::to_vec(&marker).unwrap());
    let import = portable::import(
        &Portable::from_files(files).unwrap(),
        Some(&export.exported),
        World::builder(),
    )
    .unwrap();
    assert!(
        import
            .notes
            .iter()
            .any(|n| n.contains("differs from the export's record")),
        "{:?}",
        import.notes
    );
    let house = import
        .packages
        .iter()
        .find(|p| p.name == "@school/house")
        .unwrap();
    assert!(house.changed);
    assert!(
        house
            .files
            .iter()
            .any(|(p, b)| p == "style.fsty" && b == b"callout { color: #0000c0; }")
    );
    assert!(
        import.notes.iter().any(
            |n| n.contains("otherwise than the export wrote it") && n.contains("@school/extra")
        ),
        "{:?}",
        import.notes
    );
    let manifest = std::str::from_utf8(&import.files.files()["folio.toml"]).unwrap();
    assert!(
        manifest.contains("\"@school/house\" = { version = \"1.2\" }"),
        "{manifest}"
    );
    assert!(manifest.contains("path = \"vendor/extra\""), "{manifest}");
    // The served package's new files no longer match `folio.lock`, which
    // the builds say: the host decides whether to lock them.
    assert!(!import.ok());
}

#[test]
fn a_project_that_cannot_be_read_is_reported_not_built() {
    let import = portable::import(
        &Portable::from_files([("folio.toml".to_owned(), b"[project\n".to_vec())]).unwrap(),
        None,
        World::builder(),
    )
    .unwrap();
    assert!(!import.ok());
    assert!(import.builds.is_empty());
    let json: serde_json::Value = serde_json::from_str(&import.to_json()).unwrap();
    assert!(!json["project"].as_array().unwrap().is_empty(), "{json}");
}

#[test]
fn a_copy_holds_only_paths_a_project_can_hold() {
    for path in ["../evil.fol", "/etc/passwd", "a\\b.fol", "a//b.fol"] {
        let result = Portable::from_files([
            ("folio.toml".to_owned(), MANIFEST.as_bytes().to_vec()),
            (path.to_owned(), Vec::new()),
        ]);
        assert!(matches!(result, Err(PortableError::Path(_))), "{path}");
    }
    assert!(matches!(
        Portable::from_files([("main.fol".to_owned(), Vec::new())]),
        Err(PortableError::NoManifest)
    ));
    assert!(matches!(
        Portable::from_zip(b"not a zip"),
        Err(PortableError::Zip(_))
    ));
    // Hidden directories of the agent's folder, such as `.git`, are left
    // out; the marker is not.
    let (_, host) = host();
    let dir = tempfile::tempdir().unwrap();
    portable::export(&host)
        .portable
        .write_dir(dir.path())
        .unwrap();
    std::fs::create_dir(dir.path().join(".git")).unwrap();
    std::fs::write(dir.path().join(".git/HEAD"), "ref").unwrap();
    let read = Portable::read_dir(dir.path()).unwrap();
    assert!(read.files().contains_key(MARKER));
    assert!(!read.files().keys().any(|p| p.starts_with(".git")));
}

#[test]
fn a_record_names_only_a_package_s_own_root() {
    let (_, host) = host();
    let export = portable::export(&host);
    let mut files = export.portable.files().clone();
    // A record that would take the project's `chapters` for a package's.
    let mut record = export.exported.clone();
    record.packages[0].root = "chapters".into();
    files.insert("chapters/one.fol".into(), b"Text.".to_vec());
    let import = portable::import(
        &Portable::from_files(files.clone()).unwrap(),
        Some(&record),
        World::builder(),
    )
    .unwrap();
    assert!(import.files.files().contains_key("chapters/one.fol"));
    assert!(
        import.notes.iter().any(|n| n.contains("not its root")),
        "{:?}",
        import.notes
    );
    // Without a record, nothing is put back.
    let import = portable::import(
        &Portable::from_files(files).unwrap(),
        None,
        World::builder(),
    )
    .unwrap();
    assert!(import.packages.is_empty());
    let manifest = std::str::from_utf8(&import.files.files()["folio.toml"]).unwrap();
    assert!(manifest.contains("path = \"@school/house\""), "{manifest}");
}

#[test]
fn a_served_package_leaves_the_project_s_files_whatever_its_declaration() {
    let (_, host) = host();
    let export = portable::export(&host);
    let mut files = export.portable.files().clone();
    let manifest = String::from_utf8(files["folio.toml"].clone()).unwrap();
    files.insert(
        "folio.toml".into(),
        manifest
            .replace(
                "\"@school/house\" = { path = \"@school/house\" }",
                "\"@school/house\" = { version = \"1.3\" }",
            )
            .into_bytes(),
    );
    let import = portable::import(
        &Portable::from_files(files).unwrap(),
        Some(&export.exported),
        World::builder(),
    )
    .unwrap();
    assert!(
        !import
            .files
            .files()
            .keys()
            .any(|p| p.starts_with("@school/house/")),
        "{:?}",
        import.files.files().keys()
    );
    let house = &import.packages[0];
    assert_eq!(house.files.len(), 3);
    assert!(
        import
            .notes
            .iter()
            .any(|n| n.contains("otherwise than the export wrote it")),
        "{:?}",
        import.notes
    );
}

#[test]
fn a_dotted_declaration_is_rewritten_and_a_broken_manifest_still_hands_packages_back() {
    let (mut memory, mut host) = host();
    let dotted = MANIFEST.replace(
        "\"@school/house\" = { version = \"1.2\" }",
        "\"@school/house\".version = \"1.2\"",
    );
    store::save(&mut memory, &mut host, "folio.toml", dotted.as_bytes()).unwrap();
    let export = portable::export(&host);
    assert_eq!(export.notes, Vec::<String>::new());
    let manifest = std::str::from_utf8(&export.portable.files()["folio.toml"]).unwrap();
    assert!(
        manifest.contains("\"@school/house\".path = \"@school/house\""),
        "{manifest}"
    );
    let import =
        portable::import(&export.portable, Some(&export.exported), World::builder()).unwrap();
    assert!(import.ok(), "{}", import.to_json());
    assert_eq!(
        std::str::from_utf8(&import.files.files()["folio.toml"]).unwrap(),
        dotted
    );

    // A manifest that does not read: the served package's files still
    // leave the project's.
    let mut files = export.portable.files().clone();
    files.insert("folio.toml".into(), b"[project\n".to_vec());
    let import = portable::import(
        &Portable::from_files(files).unwrap(),
        Some(&export.exported),
        World::builder(),
    )
    .unwrap();
    assert!(!import.ok());
    assert!(
        !import
            .files
            .files()
            .keys()
            .any(|p| p.starts_with("@school/house/"))
    );
    assert_eq!(import.packages[0].files.len(), 3);
}

#[test]
fn a_served_package_left_declared_by_its_root_fails_as_in_the_host() {
    let (_, host) = host();
    let export = portable::export(&host);
    // The agent's declaration cannot be put back: the record says the copy
    // kept the project's, which it no longer does.
    let mut record = export.exported.clone();
    record.packages[0].rewritten = false;
    let import = portable::import(&export.portable, Some(&record), World::builder()).unwrap();
    let manifest = std::str::from_utf8(&import.files.files()["folio.toml"]).unwrap();
    assert!(manifest.contains("path = \"@school/house\""), "{manifest}");
    assert!(!import.ok(), "the package has no files at its path");

    // A non-empty folder is not written into.
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("x"), "").unwrap();
    assert!(export.portable.write_dir(dir.path()).is_err());
}

#[test]
fn files_of_a_served_package_the_export_did_not_copy_are_handed_back() {
    let (_, host) = host();
    let export = portable::export(&host);
    let mut files = export.portable.files().clone();
    let manifest = String::from_utf8(files["folio.toml"].clone()).unwrap();
    files.insert(
        "folio.toml".into(),
        manifest
            .replace(
                "[components]\n",
                "[components]\n\"@school/other\" = { version = \"1\" }\n",
            )
            .into_bytes(),
    );
    for (path, bytes) in package("@school/other", "other", "") {
        files.insert(format!("@school/other/{path}"), bytes);
    }
    let import = portable::import(
        &Portable::from_files(files).unwrap(),
        Some(&export.exported),
        World::builder(),
    )
    .unwrap();
    assert!(
        !import
            .files
            .files()
            .keys()
            .any(|p| p.starts_with("@school/other/"))
    );
    let other = import
        .packages
        .iter()
        .find(|p| p.name == "@school/other")
        .unwrap();
    assert!(other.changed && !other.exported);
    assert_eq!(other.files.len(), 3);
    // Not served: the host serves what it chooses.
    assert!(!import.ok());
}

#[test]
fn a_round_trip_keeps_every_byte_the_agent_left_alone() {
    let mut memory = MemoryStore::new();
    let manifest = MANIFEST
        .replace("{ version = \"1.2\" }", "{ version = '1.2' }")
        .replace("\"../extra\"", "\"./../extra/\"");
    memory.insert("folio.toml", manifest.clone());
    let mut main = "\u{FEFF}".as_bytes().to_vec();
    main.extend_from_slice(main_text("Kinematics", "Air.").as_bytes());
    memory.insert("main.fol", main.clone());
    memory.insert("main.fsty", SHEET);
    for (path, bytes) in package("@school/extra", "aside", "") {
        memory.insert(format!("@school/extra/{path}"), bytes);
    }
    let mut world = store::world(&mut memory, World::builder()).unwrap();
    served::serve(
        &mut world,
        "@school/house",
        package("@school/house", "callout", ""),
    )
    .unwrap();
    let export = portable::export(&world);
    assert_eq!(export.portable.files()["main.fol"], main);
    let import =
        portable::import(&export.portable, Some(&export.exported), World::builder()).unwrap();
    assert_eq!(
        std::str::from_utf8(&import.files.files()["folio.toml"]).unwrap(),
        manifest
    );
    assert_eq!(import.files.files()["main.fol"], main);

    // A zip of the agent's folder with its `.git` imports as the folder.
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    for (path, bytes) in export.portable.files() {
        zip.start_file(path.as_str(), options).unwrap();
        std::io::Write::write_all(&mut zip, bytes).unwrap();
    }
    zip.start_file(".git/HEAD", options).unwrap();
    let zip = zip.finish().unwrap().into_inner();
    assert_eq!(&Portable::from_zip(&zip).unwrap(), &export.portable);
}

#[test]
fn names_windows_reads_otherwise_are_refused() {
    for path in [
        "C:evil.fol",
        "sub/x:stream",
        "con",
        "nul.txt",
        "COM1.fol",
        "dir./a.fol",
        "a.fol ",
    ] {
        let result = Portable::from_files([
            ("folio.toml".to_owned(), MANIFEST.as_bytes().to_vec()),
            (path.to_owned(), Vec::new()),
        ]);
        assert!(matches!(result, Err(PortableError::Path(_))), "{path}");
    }
    assert!(
        Portable::from_files([
            ("folio.toml".to_owned(), MANIFEST.as_bytes().to_vec()),
            ("console.fol".to_owned(), Vec::new()),
            ("com10.fol".to_owned(), Vec::new()),
        ])
        .is_ok()
    );
}

#[test]
fn a_path_given_twice_is_refused() {
    assert!(matches!(
        Portable::from_files([
            ("folio.toml".to_owned(), MANIFEST.as_bytes().to_vec()),
            ("main.fol".to_owned(), Vec::new()),
            ("main.fol".to_owned(), b"x".to_vec()),
        ]),
        Err(PortableError::Path(_))
    ));
}

/// A copy of one document of a project that holds several: its entry, the
/// files its builds read and the packages, and nothing of the others
/// (D-2097-1).
#[test]
fn a_copy_of_one_document_holds_what_it_reads() {
    let (mut memory, _) = host();
    let other = "lessons/forces/slides.fol";
    memory.insert(other, "= Forces\n\n#include \"/shared.fol\"\n");
    memory.insert(
        "shared.fol",
        "#aside[Push.]\n\n#image(\"ramp.svg\", alt: \"A ramp\")\n",
    );
    memory.insert(
        "ramp.svg",
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"40\" height=\"20\">\
         <path d=\"M0 20L40 20L40 0Z\"/></svg>",
    );
    let mut host = store::world(&mut memory, World::builder()).unwrap();
    served::serve(
        &mut host,
        "@school/house",
        package("@school/house", "callout", "callout { color: #c00000; }"),
    )
    .unwrap();
    let entry = folio::ProjectPath::content_file(other).unwrap();
    host.set_entry(Some(entry)).unwrap();
    let before = outputs(&host);

    let export = portable::export(&host);
    assert!(
        export.notes.iter().any(|n| n.contains(other)),
        "{:?}",
        export.notes
    );
    let files = export.portable.files();
    for held in [
        other,
        "shared.fol",
        "ramp.svg",
        "main.fsty",
        "folio.lock",
        "@school/house/lib.fol",
        "@school/extra/lib.fol",
    ] {
        assert!(files.contains_key(held), "{held}");
    }
    assert!(!files.contains_key("main.fol") && !files.contains_key("data/g.csv"));

    // The agent's folder builds the document as it is.
    let dir = tempfile::tempdir().unwrap();
    export.portable.write_dir(dir.path()).unwrap();
    assert_eq!(outputs(&cli_world(dir.path())), before);

    // The host gets its own `folio.toml` back, and the document's builds.
    let back = Portable::read_dir(dir.path()).unwrap();
    let import = portable::import(&back, Some(&export.exported), World::builder()).unwrap();
    assert!(import.ok(), "{}", import.to_json());
    assert_eq!(import.notes, Vec::<String>::new());
    assert_eq!(
        std::str::from_utf8(&import.files.files()["folio.toml"]).unwrap(),
        MANIFEST
    );
    let built: Vec<_> = import
        .builds
        .iter()
        .map(|b| b.output.as_ref().map(|o| o.to_vec()))
        .collect();
    let expected: Vec<_> = before.into_iter().map(|(_, output)| output).collect();
    assert_eq!(built, expected);

    // A file the agent adds may not replace one it was not shown.
    let left_out = ["data/g.csv", "main.fol"].map(String::from);
    assert_eq!(export.exported.left_out, left_out);
    std::fs::write(dir.path().join("main.fol"), "= Mine\n").unwrap();
    let back = Portable::read_dir(dir.path()).unwrap();
    let import = portable::import(&back, Some(&export.exported), World::builder()).unwrap();
    assert!(!import.ok());
    let [error] = &import.project_errors[..] else {
        panic!("{:?}", import.project_errors)
    };
    assert!(error.message.contains("`main.fol`"), "{}", error.message);

    // The declared entry, chosen by name, is one document too.
    let main = folio::ProjectPath::content_file("main.fol").unwrap();
    host.set_entry(Some(main)).unwrap();
    let export = portable::export(&host);
    assert_eq!(export.exported.entry, None);
    assert!(export.exported.left_out.iter().any(|path| path == other));
    host.set_entry(Some(folio::ProjectPath::content_file(other).unwrap()))
        .unwrap();

    // A build with errors hides what it would read, so all is copied.
    host.set_source("shared.fol", "#nothing-of-the-sort()\n")
        .unwrap();
    let export = portable::export(&host);
    assert!(export.portable.files().contains_key("main.fol"));
    assert_eq!(export.exported.left_out, Vec::<String>::new());
    assert!(export.notes.iter().any(|n| n.contains("has errors")));
}
