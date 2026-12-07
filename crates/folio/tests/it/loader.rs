//! Loading a project from disk with `folio::loader`, and keeping a world in
//! step with the disk as file-system events name paths (SPEC §12.2).

use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};

use folio::loader::{LoadError, Loader};
use folio::{Event, FileKind, Target, World};

const MANIFEST: &str =
    "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n";

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// A project directory with a manifest and the given files, and a world
/// loaded from it whose executed queries are logged.
fn project(files: &[(&str, &str)]) -> (tempfile::TempDir, Loader, World, Arc<Mutex<Vec<String>>>) {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "folio.toml", MANIFEST);
    for (path, text) in files {
        write(dir.path(), path, text);
    }
    let log = Arc::new(Mutex::new(Vec::new()));
    let sink = log.clone();
    let builder = World::builder().on_event(move |event| {
        if let Event::Execute { query } = event {
            sink.lock().unwrap().push(query.to_string());
        }
    });
    let mut loader = Loader::new(dir.path()).unwrap();
    let mut world = loader.world(builder).unwrap();
    let mut warnings = Vec::new();
    loader.load(&mut world, &mut warnings).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    (dir, loader, world, log)
}

fn changed(update: &folio::loader::Update) -> Vec<&str> {
    update.changed.iter().map(String::as_str).collect()
}

/// A file read with `json(..)` is listed with the build's files, and an
/// edit to it on disk rebuilds the document.
#[test]
fn a_data_file_is_listed_and_an_edit_rebuilds() {
    let (dir, mut loader, mut world, log) = project(&[
        (
            "main.fol",
            "#let bank = json(\"data/bank.json\")\n= Forces\n\n#bank.title\n",
        ),
        ("data/bank.json", "{\"title\": \"A ball is thrown.\"}"),
        ("data/unused.csv", "x,y\n"),
    ]);
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    assert!(!compiled.has_errors(), "{:?}", compiled.diagnostics);
    let files: Vec<_> = compiled
        .files
        .iter()
        .map(|f| (f.path.as_str(), f.kind))
        .collect();
    assert_eq!(
        files,
        [
            ("main.fol", FileKind::Content),
            ("data/bank.json", FileKind::Data)
        ]
    );

    // A check, which a watcher runs, lists the same files.
    let checked = folio::check(&world, Target::Pdf, None).unwrap();
    assert_eq!(checked.files, compiled.files);

    // An event for a file the world already has as it is changes nothing.
    let update = loader
        .update(
            &mut world,
            [dir.path().join("data/bank.json")],
            &mut Vec::new(),
        )
        .unwrap();
    assert!(update.changed.is_empty());

    write(
        dir.path(),
        "data/bank.json",
        "{\"title\": \"A ball falls.\"}",
    );
    let update = loader
        .update(
            &mut world,
            [dir.path().join("data/bank.json")],
            &mut Vec::new(),
        )
        .unwrap();
    assert_eq!(changed(&update), ["data/bank.json"]);
    // Every changed path is one the build read, so it rebuilds.
    assert!(
        compiled
            .files
            .iter()
            .any(|f| f.path.as_str() == "data/bank.json")
    );

    log.lock().unwrap().clear();
    let again = folio::compile(&world, Target::Pdf, None).unwrap();
    assert_ne!(again.output, compiled.output);
    let ran = log.lock().unwrap().clone();
    assert!(ran.iter().any(|q| q == "eval_file"), "{ran:?}");
    let text = folio::text(&world, Target::Pdf, None).unwrap().unwrap();
    let words: String = text
        .paragraphs
        .iter()
        .map(|p| p.shaped.text().to_owned())
        .collect();
    assert!(words.contains("A ball falls."), "{words}");
}

/// A file named but missing is listed too, so that creating it rebuilds.
#[test]
fn a_missing_file_is_listed() {
    let (dir, mut loader, mut world, _) = project(&[(
        "main.fol",
        "#include \"q1.fol\"\n#image(\"figure.png\")\n#read(\"notes.txt\")\n",
    )]);
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    assert!(compiled.has_errors());
    let files: Vec<_> = compiled
        .files
        .iter()
        .map(|f| (f.path.as_str(), f.kind))
        .collect();
    assert_eq!(
        files,
        [
            ("main.fol", FileKind::Content),
            ("q1.fol", FileKind::Content),
            ("figure.png", FileKind::Image),
            ("notes.txt", FileKind::Data)
        ]
    );

    write(dir.path(), "notes.txt", "Notes.");
    let update = loader
        .update(&mut world, [dir.path().join("notes.txt")], &mut Vec::new())
        .unwrap();
    assert_eq!(changed(&update), ["notes.txt"]);
    assert_eq!(&*world.file("notes.txt").unwrap(), b"Notes.");
}

/// Events for files and directories that are added, removed and renamed.
#[test]
fn updates_follow_the_disk() {
    let (dir, mut loader, mut world, _) = project(&[
        ("main.fol", "= Forces\n"),
        ("questions/q1.fol", "A question.\n"),
        ("questions/q2.fol", "Another.\n"),
        ("data/points.csv", "x,y\n"),
    ]);
    let root = dir.path();
    let sources = |world: &World| -> Vec<String> {
        world
            .source_paths()
            .chain(world.file_paths())
            .map(|p| p.as_str().to_owned())
            .collect()
    };

    // A directory removed takes its files with it.
    fs::remove_dir_all(root.join("questions")).unwrap();
    let update = loader
        .update(&mut world, [root.join("questions")], &mut Vec::new())
        .unwrap();
    assert_eq!(changed(&update), ["questions/q1.fol", "questions/q2.fol"]);
    assert_eq!(sources(&world), ["main.fol", "data/points.csv"]);

    // A directory renamed: the event names both paths.
    fs::rename(root.join("data"), root.join("tables")).unwrap();
    let update = loader
        .update(
            &mut world,
            [root.join("data"), root.join("tables")],
            &mut Vec::new(),
        )
        .unwrap();
    assert_eq!(changed(&update), ["data/points.csv", "tables/points.csv"]);
    assert_eq!(sources(&world), ["main.fol", "tables/points.csv"]);

    // A directory created with files in it, named by a relative path.
    write(root, "new/a.fol", "A.\n");
    write(root, "new/.hidden.fol", "Hidden.\n");
    let update = loader.update(&mut world, ["new"], &mut Vec::new()).unwrap();
    assert_eq!(changed(&update), ["new/a.fol"]);

    // Hidden files, paths outside the project and the font directory's
    // files that are not fonts change nothing.
    let outside = tempfile::tempdir().unwrap();
    write(outside.path(), "x.fol", "");
    write(root, ".git/config", "");
    let update = loader
        .update(
            &mut world,
            [
                root.join(".git/config"),
                outside.path().join("x.fol"),
                root.join("../elsewhere.fol"),
            ],
            &mut Vec::new(),
        )
        .unwrap();
    assert!(update.changed.is_empty());

    // An event for the project directory reads it all again.
    fs::remove_file(root.join("new/a.fol")).unwrap();
    write(root, "main.fol", "= Energy\n");
    let update = loader.update(&mut world, [root], &mut Vec::new()).unwrap();
    assert_eq!(changed(&update), ["main.fol", "new/a.fol"]);
    assert_eq!(world.source("main.fol").unwrap().text(), "= Energy\n");

    // A file replaced by something that is neither a file nor a directory
    // leaves the world.
    #[cfg(unix)]
    {
        fs::remove_file(root.join("tables/points.csv")).unwrap();
        let made = std::process::Command::new("mkfifo")
            .arg(root.join("tables/points.csv"))
            .status();
        if made.is_ok_and(|s| s.success()) {
            let update = loader
                .update(
                    &mut world,
                    [root.join("tables/points.csv")],
                    &mut Vec::new(),
                )
                .unwrap();
            assert_eq!(changed(&update), ["tables/points.csv"]);
            assert!(world.file("tables/points.csv").is_none());
        }
    }

    // A source that is no longer UTF-8 is removed and recorded as
    // unreadable, which a build that names it reports (#343).
    fs::write(root.join("main.fol"), [0xff, 0xfe]).unwrap();
    let mut warnings = Vec::new();
    let update = loader
        .update(&mut world, [root.join("main.fol")], &mut warnings)
        .unwrap();
    assert_eq!(changed(&update), ["main.fol"]);
    assert!(world.source("main.fol").is_none());
    let unreadable: Vec<_> = world
        .unreadable_sources()
        .map(|(path, why)| (path.as_str(), why.clone()))
        .collect();
    // The output a project without variants writes is marked too.
    assert_eq!(
        unreadable,
        [
            ("main.fol", folio::Unreadable::NotUtf8),
            ("out/main.pdf", folio::Unreadable::Output("pdf".into()))
        ]
    );
    assert!(warnings.is_empty());
}

/// A new manifest replaces the world's, and its outputs are no longer
/// read; one with errors is reported with its text, and the world keeps
/// the old one.
#[test]
fn updates_the_manifest() {
    let (dir, mut loader, mut world, _) =
        project(&[("main.fol", "= Forces\n"), ("out/main-exam.pdf", "%PDF-")]);
    let root = dir.path();
    assert!(world.file("out/main-exam.pdf").is_some());

    write(
        root,
        "folio.toml",
        &format!("{MANIFEST}[variants.exam]\ntargets = [\"pdf\"]\n"),
    );
    let update = loader
        .update(&mut world, [root.join("folio.toml")], &mut Vec::new())
        .unwrap();
    assert_eq!(world.manifest().variants.len(), 1);
    // The variant's output is marked and no longer read; the document's
    // output is no longer one.
    assert_eq!(
        changed(&update),
        ["folio.toml", "out/main-exam.pdf", "out/main.pdf"]
    );
    assert!(world.file("out/main-exam.pdf").is_none());

    // An event for the project directory reads the fonts again too.
    let font = folio::bundled_fonts()[0].clone();
    fs::create_dir(root.join("fonts")).unwrap();
    fs::write(root.join("fonts/serif.ttf"), font.data().as_ref()).unwrap();
    let update = loader
        .update(
            &mut world,
            [root.to_path_buf(), root.join("fonts/serif.ttf")],
            &mut Vec::new(),
        )
        .unwrap();
    // The root stands for the font directory.
    assert_eq!(changed(&update), ["fonts"]);
    assert_eq!(world.font_files().len(), 1);

    // A hidden file named with a font in the same batch does not hide it.
    let other = folio::bundled_fonts()[1].clone();
    fs::write(root.join("fonts/sans.ttf"), other.data().as_ref()).unwrap();
    fs::write(root.join("fonts/.DS_Store"), b"").unwrap();
    let update = loader
        .update(
            &mut world,
            [root.join("fonts/.DS_Store"), root.join("fonts/sans.ttf")],
            &mut Vec::new(),
        )
        .unwrap();
    assert_eq!(changed(&update), ["fonts"]);
    assert_eq!(world.font_files().len(), 2);

    // An event for the project directory reads the manifest again too.
    write(root, "folio.toml", MANIFEST);
    let update = loader.update(&mut world, [root], &mut Vec::new()).unwrap();
    assert_eq!(
        changed(&update),
        ["folio.toml", "out/main-exam.pdf", "out/main.pdf"]
    );
    assert!(world.manifest().variants.is_empty());
    assert!(world.file("out/main-exam.pdf").is_some());

    write(root, "folio.toml", "[project]\n");
    let update = loader
        .update(&mut world, [root.join("folio.toml")], &mut Vec::new())
        .unwrap();
    assert!(update.changed.is_empty());
    let errors = update.errors.unwrap();
    assert!(!errors.diagnostics.is_empty());
    let shown = folio::diag::render(&errors.files, &errors.diagnostics, false);
    assert!(shown.contains("folio.toml"), "{shown}");
    assert!(world.manifest().variants.is_empty());
}

/// A change to a file that a link inside the project leads to updates the
/// link's path too.
#[cfg(unix)]
#[test]
fn updates_paths_through_links() {
    use std::os::unix::fs::symlink;

    let (dir, mut loader, mut world, _) = project(&[
        ("main.fol", "= Forces\n"),
        ("shared/questions/q1.fol", "A question.\n"),
    ]);
    let root = dir.path();
    symlink(root.join("shared/questions"), root.join("questions")).unwrap();
    let update = loader
        .update(&mut world, [root.join("questions")], &mut Vec::new())
        .unwrap();
    assert_eq!(changed(&update), ["questions/q1.fol"]);

    write(root, "shared/questions/q1.fol", "Changed.\n");
    let update = loader
        .update(
            &mut world,
            [root.join("shared/questions/q1.fol")],
            &mut Vec::new(),
        )
        .unwrap();
    assert_eq!(
        changed(&update),
        ["questions/q1.fol", "shared/questions/q1.fol"]
    );
    assert_eq!(
        world.source("questions/q1.fol").unwrap().text(),
        "Changed.\n"
    );

    // A directory replaced by a link to a directory it is in is no longer
    // read, and its files leave the world.
    fs::remove_dir_all(root.join("shared/questions")).unwrap();
    symlink(root.join("shared"), root.join("shared/questions")).unwrap();
    let update = loader
        .update(&mut world, [root.join("shared/questions")], &mut Vec::new())
        .unwrap();
    assert_eq!(
        changed(&update),
        ["questions/q1.fol", "shared/questions/q1.fol"]
    );
    assert!(world.source("shared/questions/q1.fol").is_none());

    // A link to a directory the link is in is not followed.
    symlink(root, root.join("shared/up")).unwrap();
    let update = loader
        .update(
            &mut world,
            [root.join("shared/up"), root.join("shared/up/main.fol")],
            &mut Vec::new(),
        )
        .unwrap();
    assert!(update.changed.is_empty(), "{:?}", update.changed);
}

#[test]
fn reports_a_missing_project() {
    let dir = tempfile::tempdir().unwrap();
    let error = folio::loader::find_root(Some(dir.path())).unwrap_err();
    assert!(matches!(error, LoadError::NoManifest { above: false, .. }));
    assert!(error.to_string().ends_with("holds no folio.toml"));
}

/// Only sources are read with the project: any other file is read the
/// first time a build names it (SPEC §12.1, #342).
#[test]
fn reads_a_data_file_when_a_build_names_it() {
    let (dir, _, world, _) = project(&[
        ("main.fol", "#read(\"notes.txt\")\n"),
        ("notes.txt", "Written before loading."),
    ]);
    // Changed on disk after loading, with no event: the build sees the new
    // text, so loading did not read the file.
    write(dir.path(), "notes.txt", "Written after loading.");
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    assert!(!compiled.has_errors(), "{:?}", compiled.diagnostics);
    assert_eq!(
        &*world.file("notes.txt").unwrap(),
        b"Written after loading."
    );

    // Once read, the world keeps what it read until an event names the
    // file again.
    write(dir.path(), "notes.txt", "Written later still.");
    assert_eq!(
        &*world.file("notes.txt").unwrap(),
        b"Written after loading."
    );
}

/// A data file that cannot be read when a build names it is an error of
/// that build; loading does not warn of it, nor does an event for it while
/// no build has read it.
#[test]
fn reports_an_unreadable_data_file_when_a_build_names_it() {
    let (dir, mut loader, mut world, _) = project(&[
        ("main.fol", "#read(\"notes.txt\")\n"),
        ("notes.txt", "Notes."),
    ]);
    // Gone from disk with no event yet.
    fs::remove_file(dir.path().join("notes.txt")).unwrap();
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    let messages: Vec<_> = compiled
        .diagnostics
        .iter()
        .map(|d| d.message.as_str())
        .collect();
    assert!(
        messages
            .iter()
            .any(|m| m.starts_with("cannot read `notes.txt`")),
        "{messages:?}"
    );
    assert!(
        messages.contains(&"file `notes.txt` not found"),
        "{messages:?}"
    );

    // Back on disk: the event reads it again, since a build read it.
    write(dir.path(), "notes.txt", "Notes again.");
    let update = loader
        .update(&mut world, [dir.path().join("notes.txt")], &mut Vec::new())
        .unwrap();
    assert_eq!(changed(&update), ["notes.txt"]);
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    assert!(!compiled.has_errors(), "{:?}", compiled.diagnostics);
}

/// An event for a data file that no build has read changes nothing to
/// rebuild for, and does not read it.
#[test]
fn an_event_for_an_unread_data_file_changes_nothing() {
    let (dir, mut loader, mut world, _) =
        project(&[("main.fol", "= Forces\n"), ("lesson.mp4", "frames")]);
    write(dir.path(), "lesson.mp4", "other frames");
    let update = loader
        .update(&mut world, [dir.path().join("lesson.mp4")], &mut Vec::new())
        .unwrap();
    assert!(update.changed.is_empty());
    // A new file is a change: a build may have named it while it was
    // missing.
    write(dir.path(), "lesson2.mp4", "frames");
    let update = loader
        .update(
            &mut world,
            [dir.path().join("lesson2.mp4")],
            &mut Vec::new(),
        )
        .unwrap();
    assert_eq!(changed(&update), ["lesson2.mp4"]);
}

/// Loading a project with many files takes time linear in their number
/// (#342): 20,000 files took 79 s in a debug build when each one copied
/// the world's map of files. `world.rs` adds 20,000 files in memory.
#[test]
fn loads_many_files() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "folio.toml", MANIFEST);
    write(dir.path(), "main.fol", "= Forces\n");
    for i in 0..20 {
        let sub = dir.path().join(format!("node_modules/p{i}"));
        fs::create_dir_all(&sub).unwrap();
        for j in 0..250 {
            fs::write(sub.join(format!("f{j}.js")), "x").unwrap();
        }
    }
    let mut loader = Loader::new(dir.path()).unwrap();
    let mut world = loader.world(World::builder()).unwrap();
    let changed = loader.load(&mut world, &mut Vec::new()).unwrap();
    // The files and the mark of the output (`out/main.pdf`).
    assert_eq!(changed.len(), 5_002);
    let checked = folio::check(&world, Target::Pdf, None).unwrap();
    assert!(!checked.has_errors(), "{:?}", checked.diagnostics);
}

/// A data file replaced by a link that leads outside the project after
/// loading is not read (SPEC §12.1, §14.3).
#[cfg(unix)]
#[test]
fn does_not_read_a_file_that_now_leads_outside_the_project() {
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("secret.txt"), "Secret.").unwrap();
    let (dir, _, world, _) = project(&[
        ("main.fol", "#read(\"notes.txt\")\n"),
        ("notes.txt", "Notes."),
    ]);
    fs::remove_file(dir.path().join("notes.txt")).unwrap();
    std::os::unix::fs::symlink(
        outside.path().join("secret.txt"),
        dir.path().join("notes.txt"),
    )
    .unwrap();
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    assert!(
        compiled
            .diagnostics
            .iter()
            .any(|d| d.message == "cannot read `notes.txt`: it leads outside the project"),
        "{:?}",
        compiled.diagnostics
    );
    assert!(world.file("notes.txt").is_none());
}

/// The files each version of a shuffled paper writes are outputs, and are
/// not read as the project's files (SPEC §6.4).
#[test]
fn the_outputs_of_versions_are_not_read() {
    let (dir, mut loader, mut world, _) = project(&[
        ("main.fol", "= Forces\n"),
        ("out/main-exam-A.pdf", "%PDF-"),
        ("out/main-exam-B.pdf", "%PDF-"),
        ("out/main-exam.pdf", "%PDF-"),
    ]);
    let root = dir.path();
    write(
        root,
        "folio.toml",
        &format!("{MANIFEST}versions = [\"A\", \"B\"]\n[variants.exam]\ntargets = [\"pdf\"]\n"),
    );
    let update = loader
        .update(&mut world, [root.join("folio.toml")], &mut Vec::new())
        .unwrap();
    assert!(update.errors.is_none(), "{:?}", update.errors);
    assert!(world.file("out/main-exam-A.pdf").is_none());
    assert!(world.file("out/main-exam-B.pdf").is_none());
    // The paper in source order is not written, so a file at its path is
    // the project's.
    assert!(world.file("out/main-exam.pdf").is_some());
}

/// Every output path is marked as one no build can read (SPEC §12.1): a
/// build that names it says so, a write of an output changes nothing, and
/// a path that is no longer an output is read again.
#[test]
fn marks_outputs_as_unreadable() {
    let manifest = format!("{MANIFEST}[variants.exam]\ntargets = [\"pdf\"]\n");
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, "folio.toml", &manifest);
    write(
        root,
        "main.fol",
        "= Forces\n\n#let data = read(\"out/main-exam.pdf\")\n",
    );
    write(root, "out/main-exam.pdf", "%PDF- by hand");
    let mut loader = Loader::new(root).unwrap();
    let mut world = loader.world(World::builder()).unwrap();
    loader.load(&mut world, &mut Vec::new()).unwrap();
    let exam = folio::Name::new("exam").unwrap();
    let checked = folio::check(&world, Target::Pdf, Some(&exam)).unwrap();
    let messages: Vec<_> = checked
        .diagnostics
        .iter()
        .map(|d| d.message.as_str())
        .collect();
    assert_eq!(
        messages,
        ["`out/main-exam.pdf` is an output of this project (exam, pdf), so no build can read it"]
    );

    // Writing the output, as a build or `folio watch` does, changes nothing.
    write(root, "out/main-exam.pdf", "%PDF- by Folio");
    let update = loader
        .update(
            &mut world,
            [root.join("out/main-exam.pdf"), root.join("out")],
            &mut Vec::new(),
        )
        .unwrap();
    assert_eq!(changed(&update), Vec::<&str>::new());

    // Once the manifest writes elsewhere, the file is the project's again.
    write(
        root,
        "folio.toml",
        &format!("{manifest}\n[output]\npath = \"build/{{stem}}-{{variant}}.{{ext}}\"\n"),
    );
    let update = loader
        .update(&mut world, [root.join("folio.toml")], &mut Vec::new())
        .unwrap();
    assert!(update.errors.is_none(), "{:?}", update.errors);
    assert!(world.file("out/main-exam.pdf").is_some());
    let checked = folio::check(&world, Target::Pdf, Some(&exam)).unwrap();
    assert!(!checked.has_errors(), "{:?}", checked.diagnostics);
}

/// The diagnostics of a check of the exam build.
fn exam_messages(world: &World) -> Vec<String> {
    let exam = folio::Name::new("exam").unwrap();
    folio::check(world, Target::Pdf, Some(&exam))
        .unwrap()
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        .collect()
}

/// A path under a link to the output directory names the output too,
/// whether or not the build has written it yet (#524).
#[cfg(unix)]
#[test]
fn marks_outputs_reached_through_a_link() {
    use std::os::unix::fs::symlink;

    let manifest = format!("{MANIFEST}[variants.exam]\ntargets = [\"pdf\"]\n");
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, "folio.toml", &manifest);
    write(
        root,
        "main.fol",
        "= Forces\n\n#let data = read(\"link/main-exam.pdf\")\n",
    );
    fs::create_dir(root.join("out")).unwrap();
    symlink(root.join("out"), root.join("link")).unwrap();
    let mut loader = Loader::new(root).unwrap();
    let mut world = loader.world(World::builder()).unwrap();
    loader.load(&mut world, &mut Vec::new()).unwrap();
    let message =
        "`link/main-exam.pdf` is an output of this project (exam, pdf), so no build can read it";
    assert_eq!(exam_messages(&world), [message]);

    // Once the build has written it, the link still does not read it.
    write(root, "out/main-exam.pdf", "%PDF- by Folio");
    loader
        .update(
            &mut world,
            [root.join("out/main-exam.pdf")],
            &mut Vec::new(),
        )
        .unwrap();
    assert!(world.file("link/main-exam.pdf").is_none());
    assert_eq!(exam_messages(&world), [message]);
    // Nor does a read of the whole project.
    loader.load(&mut world, &mut Vec::new()).unwrap();
    assert_eq!(exam_messages(&world), [message]);

    // A link to the file itself, made after the project was read.
    symlink(root.join("out/main-exam.pdf"), root.join("copy.pdf")).unwrap();
    write(
        root,
        "main.fol",
        "= Forces\n\n#let data = read(\"copy.pdf\")\n",
    );
    loader
        .update(
            &mut world,
            [root.join("copy.pdf"), root.join("main.fol")],
            &mut Vec::new(),
        )
        .unwrap();
    assert_eq!(
        exam_messages(&world),
        ["`copy.pdf` is an output of this project (exam, pdf), so no build can read it"]
    );

    // Without the link, the paths under it are no longer marked.
    fs::remove_file(root.join("link")).unwrap();
    write(
        root,
        "main.fol",
        "= Forces\n\n#let data = read(\"link/main-exam.pdf\")\n",
    );
    loader
        .update(
            &mut world,
            [root.join("link"), root.join("main.fol")],
            &mut Vec::new(),
        )
        .unwrap();
    assert_eq!(
        exam_messages(&world),
        ["file `link/main-exam.pdf` not found"]
    );
}

/// Whether the file system that holds `dir` takes paths that differ only
/// in letter case for one file.
fn ignores_case(dir: &Path) -> bool {
    write(dir, "probe", "");
    let ignores = dir.join("PROBE").exists();
    fs::remove_file(dir.join("probe")).unwrap();
    ignores
}

/// An output whose file has another letter case on disk than the manifest
/// gives it is an output under that name too where the file system ignores
/// case; where it does not, a file of that name is another file (#524).
#[test]
fn marks_outputs_in_another_letter_case() {
    let manifest = format!("{MANIFEST}[variants.exam]\ntargets = [\"pdf\"]\n");
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, "folio.toml", &manifest);
    write(
        root,
        "main.fol",
        "= Forces\n\n#let data = read(\"out/Main-Exam.pdf\")\n",
    );
    write(root, "out/Main-Exam.pdf", "%PDF- by Folio");
    let mut loader = Loader::new(root).unwrap();
    let mut world = loader.world(World::builder()).unwrap();
    loader.load(&mut world, &mut Vec::new()).unwrap();
    if ignores_case(root) {
        assert!(world.file("out/Main-Exam.pdf").is_none());
        assert_eq!(
            exam_messages(&world),
            [
                "`out/Main-Exam.pdf` is an output of this project (exam, pdf), so no build can \
              read it"
            ]
        );
    } else {
        // Two files, of which only the one the build writes is an output.
        write(root, "out/main-exam.pdf", "%PDF- by Folio");
        loader.load(&mut world, &mut Vec::new()).unwrap();
        assert!(world.file("out/Main-Exam.pdf").is_some());
        assert!(world.file("out/main-exam.pdf").is_none());
        assert_eq!(exam_messages(&world), Vec::<String>::new());
    }
}

/// An image a render template names is not read from an output (#524).
#[test]
fn a_render_template_does_not_read_an_output() {
    let manifest =
        format!("{MANIFEST}styles = [\"main.fsty\"]\n\n[variants.exam]\ntargets = [\"pdf\"]\n");
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, "folio.toml", &manifest);
    write(
        root,
        "main.fol",
        "#element card() {\n  kind: block\n  body: slots(statement: blocks)\n}\n\n\
         #card[#statement[A ball is dropped.]]\n",
    );
    write(
        root,
        "main.fsty",
        "render card { body: image(\"out/main-exam.pdf\") slot(statement); }\n",
    );
    write(root, "out/main-exam.pdf", "%PDF- by Folio");
    let mut loader = Loader::new(root).unwrap();
    let mut world = loader.world(World::builder()).unwrap();
    loader.load(&mut world, &mut Vec::new()).unwrap();
    let exam = folio::Name::new("exam").unwrap();
    let checked = folio::check(&world, Target::Pdf, Some(&exam)).unwrap();
    // Recorded as read, as an `image` element's file is.
    assert!(
        checked
            .files
            .iter()
            .any(|f| f.path.as_str() == "out/main-exam.pdf" && f.kind == FileKind::Image),
        "{:?}",
        checked.files
    );
    let found: Vec<_> = checked
        .diagnostics
        .iter()
        .map(|d| (d.message.as_str(), d.hints.first().map(|h| h.as_str())))
        .collect();
    assert_eq!(
        found,
        [(
            "`out/main-exam.pdf` is an output of this project (exam, pdf), so no build can read it",
            Some(
                "the project's builds write that file, replacing it each time: keep the file \
                 a build reads elsewhere, or change `[output] path` in folio.toml"
            )
        )]
    );
}

/// A link to the output file, made before the build writes it, names the
/// output too, when the project is read and after an event for it (#524).
#[cfg(unix)]
#[test]
fn marks_a_link_to_an_output_not_yet_written() {
    use std::os::unix::fs::symlink;

    let manifest = format!("{MANIFEST}[variants.exam]\ntargets = [\"pdf\"]\n");
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, "folio.toml", &manifest);
    write(
        root,
        "main.fol",
        "= Forces\n\n#let data = read(\"early.pdf\")\n",
    );
    fs::create_dir(root.join("out")).unwrap();
    symlink(root.join("out/main-exam.pdf"), root.join("early.pdf")).unwrap();
    let mut loader = Loader::new(root).unwrap();
    let mut world = loader.world(World::builder()).unwrap();
    loader.load(&mut world, &mut Vec::new()).unwrap();
    let message = "`early.pdf` is an output of this project (exam, pdf), so no build can read it";
    assert_eq!(exam_messages(&world), [message]);

    // Written by the build, it is still not read.
    write(root, "out/main-exam.pdf", "%PDF- by Folio");
    loader
        .update(
            &mut world,
            [root.join("out/main-exam.pdf")],
            &mut Vec::new(),
        )
        .unwrap();
    assert!(world.file("early.pdf").is_none());
    assert_eq!(exam_messages(&world), [message]);

    // A link made after the project was read, before the file is there.
    fs::remove_file(root.join("out/main-exam.pdf")).unwrap();
    symlink(root.join("out/main-exam.pdf"), root.join("late.pdf")).unwrap();
    write(
        root,
        "main.fol",
        "= Forces\n\n#let data = read(\"late.pdf\")\n",
    );
    loader
        .update(
            &mut world,
            [
                root.join("out/main-exam.pdf"),
                root.join("late.pdf"),
                root.join("main.fol"),
            ],
            &mut Vec::new(),
        )
        .unwrap();
    assert_eq!(
        exam_messages(&world),
        ["`late.pdf` is an output of this project (exam, pdf), so no build can read it"]
    );
}
