//! A build's pages for editing (`folio_node::pages`, #143): display lists
//! with span maps, the caret map as data and the project's revision, and
//! the handles and marks drawn over them (#144).

use folio_node::host::Host;
use folio_render::{HandleKind, Mark};

fn host(text: &str) -> Host {
    let mut host = Host::new(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.1.0-alpha.10\"\n",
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

    let caret = &pages.caret();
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

    // The same map asked for by page, with the pages it is of.
    let answer = pages.caret_pages(&folio::caret::CaretRequest {
        file: Some("main.fol".into()),
        ..Default::default()
    });
    let mut answer: serde_json::Value = serde_json::from_str(&answer).expect("JSON");
    let of = answer.as_object_mut().expect("an object").remove("pages");
    assert_eq!(of, Some(serde_json::json!([0])));
    // Read back as the answer was: reading a number may round it.
    let whole: serde_json::Value = serde_json::from_str(&caret.to_string()).expect("JSON");
    assert!(answer == whole);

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

#[test]
fn handles_and_marks_over_the_pages() {
    let host = host("= Title\n\nA field of force.\n\nA second paragraph.\n");
    let pages = host.pages("pdf", None, None).expect("laid out");
    let (width, height) = pages.sizes[0];

    // A click in the first paragraph's line makes it the active block.
    let caret = &pages.caret();
    let stop = caret["stops"]
        .as_array()
        .expect("stops")
        .iter()
        .find(|s| s["offset"] == 9 + 2)
        .expect("a stop in `field`");
    let line = &caret["lines"][stop["line"].as_u64().expect("a line") as usize];
    let y = (line["top"].as_f64().expect("top") + line["bottom"].as_f64().expect("bottom")) / 2.0;
    let block = pages
        .block_at(0, stop["x"].as_f64().expect("x"), y)
        .expect("a block there");
    let element = pages.element(block).expect("the element");
    assert_eq!(element.name, "paragraph");
    assert!(element.parent.is_some());
    assert!(pages.block_at(0, f64::from(width) + 10.0, 0.0).is_none());
    assert!(pages.element(usize::MAX).is_none());

    // Its handles, the snap targets of dragging it, and a diagnostic's
    // mark under `force`.
    let request = folio_node::pages::OverlayRequest {
        block: Some(block),
        dragged: Some(block),
        overrides: true,
        diagnostics: vec![("main.fol".into(), 20..25, true)],
        misspellings: Vec::new(),
    };
    let overlay = pages.overlay(0, &request).expect("an overlay");
    let has = |f: &dyn Fn(&Mark) -> bool| overlay.marks.iter().any(f);
    assert!(has(
        &|m| matches!(m, Mark::Handle(h) if h.kind == HandleKind::Block && h.element == "paragraph")
    ));
    assert!(has(
        &|m| matches!(m, Mark::Handle(h) if h.kind == HandleKind::Drag)
    ));
    assert!(has(
        &|m| matches!(m, Mark::Handle(h) if h.kind == HandleKind::Snap)
    ));
    assert!(has(&|m| matches!(
        m,
        Mark::Diagnostic {
            severity: folio_render::Severity::Error,
            ..
        }
    )));
    // It travels in the wire format, and as SVG.
    let bytes = folio_render::wire::encode_overlay(&overlay);
    assert!(matches!(
        folio_render::wire::decode(&bytes),
        Ok(folio_render::wire::Message::Overlay(o)) if o == overlay
    ));
    let svg = folio_render::overlay_svg(&overlay, width, height);
    assert!(svg.contains("data-element=\"paragraph\""));

    // Nothing asked, nothing marked; unknown pages and elements refused.
    let none = pages
        .overlay(0, &folio_node::pages::OverlayRequest::default())
        .expect("an overlay");
    assert!(none.marks.is_empty());
    assert!(pages.overlay(5, &request).is_err());
    let unknown = folio_node::pages::OverlayRequest {
        block: Some(usize::MAX),
        ..Default::default()
    };
    assert!(pages.overlay(0, &unknown).is_err());
}
