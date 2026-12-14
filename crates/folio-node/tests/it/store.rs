//! A project opened from a store of files in memory and saved through it.

use folio_node::store::StoredProject;

use crate::{lesson_dir, open_in_memory, project_files};

#[test]
fn a_stored_project_builds_as_one_set_file_by_file() {
    let mut stored = StoredProject::open(project_files(&lesson_dir())).expect("opens");
    let plain = open_in_memory(&lesson_dir());
    let a = stored.host().compile_all().expect("not cancelled");
    let b = plain.compile_all().expect("not cancelled");
    assert_eq!(a.len(), b.len());
    for (a, b) in a.iter().zip(&b) {
        assert_eq!(a.build, b.build);
        assert!(a.output == b.output, "{:?} differs", a.build);
    }
}

#[test]
fn saves_go_through_the_store_and_a_snapshot_reopens() {
    let files = project_files(&lesson_dir());
    let mut stored = StoredProject::open(files.clone()).expect("opens");
    let (path, bytes) = files
        .iter()
        .find(|(p, _)| p.ends_with(".fol"))
        .expect("a source");
    assert!(stored.save(path, bytes).expect("saves").is_empty());

    let mut edited = bytes.clone();
    edited.extend_from_slice(b"\n");
    assert_eq!(
        stored.save(path, &edited).expect("saves"),
        vec![path.clone()]
    );
    let snapshot = stored.snapshot();
    assert!(snapshot.iter().any(|(p, b)| p == path && *b == edited));

    assert!(
        stored
            .save("folio.toml", b"[project]\nentry = 3\n")
            .is_err()
    );
    let mut again = StoredProject::open(stored.snapshot());
    assert!(again.is_err(), "the saved manifest has errors");
    let mut fixed = stored.snapshot();
    for (p, b) in &mut fixed {
        if p == "folio.toml" {
            b.clone_from(&files.iter().find(|(q, _)| q == "folio.toml").unwrap().1);
        }
    }
    again = StoredProject::open(fixed);
    let mut again = again.expect("reopens");
    assert!(
        !again
            .host()
            .compile_all()
            .expect("not cancelled")
            .is_empty()
    );
}
