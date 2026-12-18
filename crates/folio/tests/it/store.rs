//! Project sources in a host's store (SPEC §12.4, #1386): a project read
//! from a [`MemoryStore`] builds as it does from its folder, and an edit
//! saved through the store reruns the same queries as the same edit on
//! disk.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use folio::loader::Loader;
use folio::store::{self, MemoryStore, SourceStore};
use folio::{Event, World, WorldBuilder};

fn acceptance() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/acceptance")
}

/// Every output of every build, by variant and target, with whether it
/// has errors and how many diagnostics it reports.
fn outputs(world: &World) -> BTreeMap<String, (Option<Vec<u8>>, usize)> {
    folio::compile_all(world)
        .into_iter()
        .map(|output| {
            let compiled = output.result.expect("not cancelled");
            (
                format!("{:?} {:?}", output.variant, output.target),
                (
                    compiled.output.map(|b| b.to_vec()),
                    compiled.diagnostics.len(),
                ),
            )
        })
        .collect()
}

fn from_disk(dir: &Path, builder: WorldBuilder) -> (Loader, World) {
    let mut loader = Loader::new(dir).unwrap();
    let mut world = loader.world(builder).unwrap();
    loader.load(&mut world, &mut Vec::new()).unwrap();
    (loader, world)
}

#[test]
fn the_acceptance_exam_builds_from_memory_as_from_disk() {
    let (mut loader, disk) = from_disk(&acceptance(), World::builder());
    let mut memory = MemoryStore::snapshot(&mut loader).unwrap();
    assert!(memory.files().contains_key("folio.toml"));
    assert!(memory.files().contains_key("main.fol"));
    assert!(memory.files().contains_key("assets/trace.png"));
    let stored = store::world(&mut memory, World::builder()).unwrap();

    let mut disk_sources: Vec<_> = disk.source_paths().map(|p| p.to_string()).collect();
    let mut stored_sources: Vec<_> = stored.source_paths().map(|p| p.to_string()).collect();
    disk_sources.sort();
    stored_sources.sort();
    assert_eq!(disk_sources, stored_sources);

    let (disk, stored) = (outputs(&disk), outputs(&stored));
    assert_eq!(
        disk.keys().collect::<Vec<_>>(),
        stored.keys().collect::<Vec<_>>()
    );
    for (build, output) in &disk {
        assert!(output.0.is_some(), "{build} wrote nothing");
        assert!(stored[build] == *output, "{build} differs from memory");
    }
}

/// How many times each query ran, by name.
type Counts = Arc<Mutex<BTreeMap<String, usize>>>;

fn counted() -> (WorldBuilder, Counts) {
    let counts = Counts::default();
    let sink = counts.clone();
    let builder = World::builder().on_event(move |event| {
        if let Event::Execute { query } = event {
            *sink.lock().unwrap().entry(query.to_string()).or_default() += 1;
        }
    });
    (builder, counts)
}

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en\"\nstyles = [\"main.fsty\"]\n";
const SHEET: &str = "page { page-size: A5; }\ndoc { font: \"Source Serif 4\"; }\n";

fn document(word: &str) -> String {
    let mut out = String::new();
    for s in 0..3 {
        out.push_str(&format!("= Section {s}\n\n"));
        for p in 0..3 {
            out.push_str(&format!(
                "Paragraph {p} of section {s} says {word} little at length.\n\n"
            ));
        }
    }
    out
}

fn files() -> MemoryStore {
    let mut store = MemoryStore::new();
    store.insert("folio.toml", MANIFEST);
    store.insert("main.fol", document("very"));
    store.insert("main.fsty", SHEET);
    store.insert("data/values.csv", "x,y\n1,2\n");
    store.insert(".hidden/notes.fol", "= Hidden");
    store
}

/// The queries that rerun after an edit of one paragraph, through a store
/// and on disk, are the same, and a save with unchanged bytes reruns none.
#[test]
fn a_store_edit_reruns_the_queries_a_disk_edit_does() {
    let dir = tempfile::tempdir().unwrap();
    let mut disk_store = Loader::new(dir.path()).unwrap();
    for (path, bytes) in files().files() {
        disk_store.write(path, bytes).unwrap();
    }

    let (builder, disk_counts) = counted();
    let (mut loader, mut disk) = from_disk(dir.path(), builder);
    let (builder, memory_counts) = counted();
    let mut memory = files();
    let mut stored = store::world(&mut memory, builder).unwrap();
    assert!(stored.source("main.fol").is_some());
    assert!(stored.source(".hidden/notes.fol").is_none());

    folio::compile_all(&disk);
    folio::compile_all(&stored);
    disk_counts.lock().unwrap().clear();
    memory_counts.lock().unwrap().clear();

    // A save of the same bytes changes nothing.
    let update = store::save(
        &mut memory,
        &mut stored,
        "main.fol",
        document("very").as_bytes(),
    )
    .unwrap();
    assert!(update.changed.is_empty(), "{:?}", update.changed);

    let edited = document("rather");
    std::fs::write(dir.path().join("main.fol"), &edited).unwrap();
    let update = loader
        .update(&mut disk, &[dir.path().join("main.fol")], &mut Vec::new())
        .unwrap();
    assert!(update.changed.contains("main.fol"));
    let update = store::save(&mut memory, &mut stored, "main.fol", edited.as_bytes()).unwrap();
    assert!(update.changed.contains("main.fol"));
    assert_eq!(memory.files()["main.fol"], edited.as_bytes());

    let disk_out = outputs(&disk);
    let memory_out = outputs(&stored);
    assert_eq!(disk_out, memory_out);
    let disk_counts = disk_counts.lock().unwrap().clone();
    let memory_counts = memory_counts.lock().unwrap().clone();
    assert!(!disk_counts.is_empty());
    assert_eq!(disk_counts, memory_counts);
}

#[test]
fn a_store_update_removes_files_and_rereads_the_manifest() {
    let mut memory = files();
    let mut world = store::world(&mut memory, World::builder()).unwrap();
    assert!(world.file("data/values.csv").is_some());

    memory.remove("data/values.csv").unwrap();
    let update = store::update(&mut memory, &mut world, &["data"]).unwrap();
    assert!(
        update.changed.contains("data/values.csv"),
        "{:?}",
        update.changed
    );
    assert!(world.file("data/values.csv").is_none());

    // A manifest with errors keeps the world's and reports them.
    memory.insert("folio.toml", "[project]\nentry = 3\n");
    let update = store::update(&mut memory, &mut world, &["folio.toml"]).unwrap();
    assert!(update.errors.is_some());
    assert!(!update.changed.contains("folio.toml"));
}

/// §12.4's saving over a store (#1386): a buffer saves and autosaves
/// through the store, its own write coming back changes nothing, a change
/// made outside reloads an unmodified buffer and is a conflict for a
/// modified one, which keeps its text in the world too.
#[test]
fn an_editor_saves_through_a_store() {
    use folio::edit::{Editor, StoreChange};
    use std::time::Duration;

    let mut memory = MemoryStore::new();
    memory.insert(
        "folio.toml",
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n",
    );
    memory.insert("main.fol", "Hello world.\n");
    let mut world = store::world(&mut memory, World::builder()).unwrap();
    let mut editor = Editor::new();
    editor.open(&world, "main.fol").unwrap();
    let text = |world: &World| world.source("main.fol").unwrap().text().to_owned();
    let stored =
        |memory: &MemoryStore| String::from_utf8(memory.files()["main.fol"].clone()).unwrap();

    editor
        .transact(&mut world, "main.fol", "Typing", None, |tx| {
            tx.insert_text(0, "Big ")
        })
        .unwrap();
    assert!(
        editor
            .autosave(&mut memory, &mut world, Duration::from_millis(300))
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        editor
            .autosave(&mut memory, &mut world, Duration::from_secs(1))
            .unwrap(),
        ["main.fol"]
    );
    assert_eq!(stored(&memory), "Big Hello world.\n");
    assert!(!editor.buffer("main.fol").unwrap().is_modified());

    let own = editor
        .store_changed(&mut memory, &mut world, &["main.fol"])
        .unwrap();
    assert_eq!(own.buffers, [("main.fol".into(), StoreChange::Unchanged)]);
    assert!(own.update.changed.is_empty(), "{:?}", own.update.changed);

    memory.insert("main.fol", "Theirs.\n");
    let reloaded = editor
        .store_changed(&mut memory, &mut world, &[""])
        .unwrap();
    assert!(matches!(
        reloaded.buffers[..],
        [(_, StoreChange::Reloaded(_))]
    ));
    assert_eq!(text(&world), "Theirs.\n");
    assert_eq!(editor.buffer("main.fol").unwrap().text(), "Theirs.\n");

    editor
        .transact(&mut world, "main.fol", "Typing", None, |tx| {
            tx.insert_text(0, "Mine. ")
        })
        .unwrap();
    memory.insert("main.fol", "Someone else's.\n");
    let conflict = editor
        .store_changed(&mut memory, &mut world, &["main.fol"])
        .unwrap();
    assert_eq!(
        conflict.buffers,
        [("main.fol".into(), StoreChange::Conflict)]
    );
    assert_eq!(text(&world), "Mine. Theirs.\n");
    // The transaction checks still pass: the world holds the buffer's text.
    editor
        .transact(&mut world, "main.fol", "Typing", None, |tx| {
            tx.insert_text(0, "A ")
        })
        .unwrap();
    editor.save(&mut memory, &mut world, "main.fol").unwrap();
    assert_eq!(stored(&memory), "A Mine. Theirs.\n");

    // Gone from the store: a modified buffer keeps its text, in the world
    // too, and goes on editing.
    editor
        .transact(&mut world, "main.fol", "Typing", None, |tx| {
            tx.insert_text(0, "B ")
        })
        .unwrap();
    memory.remove("main.fol").unwrap();
    let kept = editor
        .store_changed(&mut memory, &mut world, &[""])
        .unwrap();
    assert_eq!(kept.buffers, [("main.fol".into(), StoreChange::Conflict)]);
    assert_eq!(text(&world), "B A Mine. Theirs.\n");
    editor
        .transact(&mut world, "main.fol", "Typing", None, |tx| {
            tx.insert_text(0, "C ")
        })
        .unwrap();
    editor.save(&mut memory, &mut world, "main.fol").unwrap();
    assert_eq!(stored(&memory), "C B A Mine. Theirs.\n");

    // A file saved elsewhere with a byte order mark reloads without it.
    memory.insert("main.fol", "\u{FEFF}With a mark.\n");
    let marked = editor
        .store_changed(&mut memory, &mut world, &["main.fol"])
        .unwrap();
    assert!(matches!(
        marked.buffers[..],
        [(_, StoreChange::Reloaded(_))]
    ));
    assert_eq!(text(&world), "With a mark.\n");
    editor
        .transact(&mut world, "main.fol", "Typing", None, |tx| {
            tx.insert_text(0, "D ")
        })
        .unwrap();
    editor.save(&mut memory, &mut world, "main.fol").unwrap();

    // Gone from the store: an unmodified buffer closes.
    memory.remove("main.fol").unwrap();
    let removed = editor
        .store_changed(&mut memory, &mut world, &["main.fol"])
        .unwrap();
    assert_eq!(removed.buffers, [("main.fol".into(), StoreChange::Removed)]);
    assert!(editor.buffer("main.fol").is_none());
    assert!(world.source("main.fol").is_none());
}
