//! A project in portable form for agents (#1388) through the host API: the
//! acceptance lesson exported as a zip, read back as an agent's copy and
//! checked, with every build's output the host's own.

use folio_node::portable;

#[test]
fn the_lesson_round_trips_through_a_portable_zip() {
    let host = crate::open_in_memory(&crate::lesson_dir());
    let builds = host.compile_all().expect("the lesson builds");
    let export = portable::export(&host);
    assert_eq!(export.notes, Vec::<String>::new());
    assert!(export.files.iter().any(|(p, _)| p == ".folio-export.json"));

    let import = portable::import_zip(&export.zip, Some(&export.record)).expect("the zip reads");
    assert!(import.ok, "{}", import.report);
    let report: serde_json::Value = serde_json::from_str(&import.report).unwrap();
    assert_eq!(report["builds"].as_array().unwrap().len(), builds.len());
    assert!(!import.files.iter().any(|(p, _)| p == ".folio-export.json"));

    // An agent's copy with an error is reported, not refused.
    let mut files = export.files.clone();
    for (path, bytes) in &mut files {
        if path == "main.fol" {
            bytes.extend_from_slice(b"\n#nosuchelement[]\n");
        }
    }
    let import = portable::import_files(files, Some(&export.record)).expect("the files read");
    assert!(!import.ok);
    assert!(import.report.contains("\"ok\": false"), "{}", import.report);
    assert!(portable::import_zip(b"no zip", None).is_err());
}
