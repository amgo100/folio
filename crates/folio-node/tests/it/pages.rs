//! A build's pages for editing (`folio_node::pages`, #143): display lists
//! with span maps, the caret map as data and the project's revision.

use folio_node::host::Host;

fn host(text: &str) -> Host {
    let mut host = Host::new(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n",
        None,
    )
    .expect("a manifest");
    host.set_source("main.fol", text).expect("a source");
    host
}

#[test]
fn pages_with_their_caret_map() {
    let mut host = host("= Title\n\nA field of force.\n");
    let pages = host.pages("pdf", None, None).expect("laid out");
    assert_eq!(pages.lists.len(), 1);
    assert_eq!(pages.sizes.len(), 1);
    let message = folio_render::wire::decode(&pages.lists[0]).expect("a message");
    let folio_render::wire::Message::List(list) = message else {
        panic!("a whole list");
    };
    assert_eq!((list.width, list.height), pages.sizes[0]);
    // The span map came with the list.
    assert!(
        list.spans()
            .items
            .iter()
            .any(|(_, glyphs)| !glyphs.is_empty())
    );

    let caret = &pages.caret;
    assert_eq!(caret["paths"], serde_json::json!(["main.fol"]));
    let offsets: Vec<u64> = caret["stops"]
        .as_array()
        .expect("stops")
        .iter()
        .map(|s| s["offset"].as_u64().expect("an offset"))
        .collect();
    // `Title`'s first letter, and the end of `force`.
    assert!(offsets.contains(&2));
    assert!(offsets.contains(&(9 + "A field of force".len() as u64)));

    // The glyphs the lists name are rasterised.
    let font = list
        .items
        .iter()
        .find_map(|item| match &item.command {
            folio_render::Command::Glyphs(run) => Some(run.font.0),
            _ => None,
        })
        .expect("text");
    let glyphs = pages.glyphs(font, 16.0, &[(1, 0)]).expect("rasterised");
    assert!(glyphs.is_some());
    assert!(pages.font(font).is_some());

    // An edit raises the revision; pages made before keep theirs, and
    // their fonts.
    let before = pages.revision;
    host.set_source("main.fol", "= Title\n\nA field.\n")
        .expect("a source");
    let after = host.pages("pdf", None, None).expect("laid out");
    assert!(after.revision > before);
    assert!(
        pages
            .glyphs(font, 16.0, &[(1, 0)])
            .expect("rasterised")
            .is_some()
    );
}

#[test]
fn pages_off_the_thread_and_targets_without_pages() {
    let mut host = host("Text.\n");
    let job = host.pages_job("pdf", None, None).expect("a job");
    let pages = std::thread::spawn(move || job.run())
        .join()
        .expect("no panic")
        .expect("laid out");
    assert_eq!(pages.revision, host.revision());
    assert_eq!(pages.lists.len(), 1);

    // An edit before the job starts cancels it.
    let job = host.pages_job("pdf", None, None).expect("a job");
    host.set_source("main.fol", "Other.\n").expect("a source");
    let error = job.run().expect_err("cancelled");
    assert!(folio_node::jobs::is_cancelled(&error));

    for target in ["docx", "pptx"] {
        let error = host.pages(target, None, None).expect_err("no pages");
        assert!(error.0.contains("not laid out in pages"), "{}", error.0);
    }
    assert!(host.pages("epub", None, None).is_err());
}
