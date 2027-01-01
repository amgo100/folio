//! Spell checking for an editor (`folio_node::spelling`, #148): a build's
//! misspellings off the thread, squiggles in the pages' overlay, and a
//! suggestion as a transaction's operations.

use folio_node::host::Host;
use folio_node::pages::OverlayRequest;
use folio_render::Mark;

/// A host with the repository's English and Polish dictionaries loaded,
/// as an application loads them (D-1587-1).
fn host(text: &str) -> Host {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dictionaries");
    for (name, dic) in [("en-GB", "en-GB.dic.zz"), ("pl", "pl.dic.zz")] {
        let aff = std::fs::read(dir.join(format!("{name}.aff"))).expect("an affix file");
        let dic = std::fs::read(dir.join(dic)).expect("a word list");
        folio_node::spelling::load_dictionary(name, &aff, &dic).expect("a dictionary");
    }
    let mut host = Host::new(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.1.0-alpha.10\"\n\
         lang = \"en-GB\"\nstyles = [\"main.fsty\"]\n",
        None,
    )
    .expect("a manifest");
    host.set_source("main.fsty", ".pl { lang: \"pl\"; }\n")
        .expect("a stylesheet");
    host.set_source("main.fol", text).expect("a source");
    host
}

#[test]
fn misspellings_squiggles_and_corrections() {
    let text = "A wave of recieved energy. #emph(class: \"pl\")[Fala niesie enrgię.]\n";
    let mut host = host(text);
    let found = host.spelling("pdf", None, None).expect("checked");
    let words: Vec<(&str, &str)> = found
        .iter()
        .map(|m| (m.word.as_str(), m.lang.as_str()))
        .collect();
    assert_eq!(words, [("recieved", "en-GB"), ("enrgię", "pl")]);

    // Off the thread, the same.
    let job = host.spelling_job("pdf", None, None).expect("a job");
    let off = std::thread::spawn(move || job.run())
        .join()
        .expect("no panic")
        .expect("checked");
    assert_eq!(off, found);
    // An edit before the job starts cancels it.
    let job = host.spelling_job("pdf", None, None).expect("a job");
    host.set_source("main.fol", text).expect("a source");
    assert!(folio_node::jobs::is_cancelled(
        &job.run().expect_err("cancelled")
    ));

    // Squiggles in the overlay of the pages.
    let pages = host.pages("pdf", None, None).expect("laid out");
    let request = OverlayRequest {
        misspellings: found
            .iter()
            .map(|m| (m.path.to_string(), m.bytes.clone()))
            .collect(),
        ..Default::default()
    };
    let overlay = pages.overlay(0, &request).expect("an overlay");
    let squiggles = overlay
        .marks
        .iter()
        .filter(|m| matches!(m, Mark::Misspelling { .. }))
        .count();
    assert_eq!(squiggles, 2);

    // A suggestion as operations.
    let suggestions = folio_node::spelling::suggest("en-GB", "recieved");
    assert_eq!(suggestions[0], "received");
    let ops =
        folio_node::spelling::correction(found[0].bytes.start, found[0].bytes.end, "received")
            .expect("operations");
    assert_eq!(ops.as_array().map(Vec::len), Some(1));
    assert_eq!(ops[0]["op"], "replaceText");
    assert_eq!(ops[0]["range"]["start"], found[0].bytes.start);
    assert_eq!(ops[0]["range"]["end"], found[0].bytes.end);
    assert_eq!(ops[0]["text"], "received");
    assert!(folio_node::spelling::correction(5, 2, "x").is_err());
    // Through the host, only while the file still has the word there.
    let m = &found[0];
    assert!(
        host.correction(&m.path, m.bytes.start, m.bytes.end, &m.word, "received")
            .is_ok()
    );
    host.set_source("main.fol", &format!("Now. {text}"))
        .expect("a source");
    let stale = host
        .correction(&m.path, m.bytes.start, m.bytes.end, &m.word, "received")
        .expect_err("out of date");
    assert!(stale.0.contains("check the spelling again"), "{}", stale.0);
    assert!(host.correction("other.fol", 0, 1, "x", "y").is_err());

    // A word in a string is written over, escaped for the string.
    let text = "#strong(\"recieved\")\n";
    host.set_source("main.fol", text).expect("a source");
    let found = host.spelling("pdf", None, None).expect("checked");
    assert_eq!(found.len(), 1);
    let m = &found[0];
    let ops = host
        .correction(&m.path, m.bytes.start, m.bytes.end, &m.word, "a \"b\"")
        .expect("operations");
    assert_eq!(ops.as_array().map(Vec::len), Some(1));
    assert_eq!(ops[0]["op"], "editSource");
    assert_eq!(ops[0]["text"], "a \\\"b\\\"");
}
