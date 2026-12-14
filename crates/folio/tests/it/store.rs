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
