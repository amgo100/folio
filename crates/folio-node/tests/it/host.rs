//! The host API on the acceptance lesson, opened from memory.

use folio_node::host::Host;

use crate::{lesson_dir, open_in_memory};

#[test]
fn compiles_every_build_from_memory() {
    let host = open_in_memory(&lesson_dir());
    let builds = host.builds();
    assert!(!builds.is_empty());
    let all = host.compile_all().expect("not cancelled");
    assert_eq!(all.len(), builds.len());
    for (built, info) in all.iter().zip(&builds) {
        assert_eq!(&built.build, info);
        assert!(!built.has_errors, "{info:?}: {}", built.diagnostics);
        let json: serde_json::Value =
            serde_json::from_str(&built.diagnostics).expect("diagnostics as JSON");
        assert!(json.is_array(), "{json}");
        let output = built.output.as_deref().expect("an output");
        let magic: &[u8] = match info.target {
            "pdf" => b"%PDF",
            _ => b"PK",
        };
        assert!(output.starts_with(magic), "{info:?}");
    }
}

#[test]
fn compiles_one_build_and_reports_bad_names() {
    let host = open_in_memory(&lesson_dir());
    let built = host
        .compile(Some("handout"), "pdf", None)
        .expect("compiles");
    assert!(built.output.expect("a PDF").starts_with(b"%PDF"));
    assert!(host.compile(Some("handout"), "epub", None).is_err());
    assert!(host.compile(Some("no such variant!"), "pdf", None).is_err());
}

#[test]
fn an_edit_in_memory_reaches_the_next_build() {
    let mut host = Host::new(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.1.0-alpha.10\"\n",
        None,
    )
    .expect("a manifest");
    host.set_source("main.fol", "= Title\n\nOne paragraph.\n")
        .expect("a source");
    let first = host.compile(None, "pdf", None).expect("compiles");
    assert!(!first.has_errors, "{}", first.diagnostics);
    host.set_source("main.fol", "= Title\n\n#nosuchelement[x]\n")
        .expect("a source");
    let second = host.compile(None, "pdf", None).expect("compiles");
    assert!(second.has_errors);
    assert!(
        second.diagnostics.contains("main.fol"),
        "{}",
        second.diagnostics
    );
    assert!(host.remove_source("main.fol"));
    assert!(!host.remove_source("main.fol"));
}

#[test]
fn a_bad_manifest_is_an_error() {
    assert!(Host::new("[project]\nentry = 3\n", None).is_err());
}

#[test]
fn steps_through_the_deck() {
    let mut host = open_in_memory(&lesson_dir());
    let mut deck = host
        .deck(Some("slides"))
        .expect("lays out")
        .expect("a deck");
    let outline = deck.outline().expect("an outline");
    assert_eq!(outline.slides.len(), deck.slide_count());
    assert!(deck.slide_count() >= 20, "{}", deck.slide_count());
    assert!(!outline.sections.is_empty());
    let mut steps = 0;
    for (i, slide) in outline.slides.iter().enumerate() {
        for step in 1..=slide.steps {
            let lists = deck.step(i, step).expect("a step");
            assert!(!lists.lists.is_empty());
            assert!(lists.width > 0.0 && lists.height > 0.0);
            steps += 1;
        }
        assert!(deck.step(i, slide.steps + 1).is_err());
        assert!(deck.step(i, 0).is_err());
    }
    // The session walks the same steps, forward to the end, and the second
    // page of slide 16, whose text is longer than a page (#2044).
    let mut walked = 1;
    while deck.forward() {
        walked += 1;
    }
    assert_eq!(walked, steps + 1);
    assert!(deck.step(deck.slide_count(), 1).is_err());

    let png = deck.thumbnail(0, 1, 0, 320).expect("a thumbnail");
    assert!(png.starts_with(b"\x89PNG"));
    assert!(deck.thumbnail(0, 1, 0, 0).is_err());
    assert!(deck.font(0).expect("fonts").is_some());
}

#[test]
fn the_session_takes_events() {
    let mut host = open_in_memory(&lesson_dir());
    let mut deck = host
        .deck(Some("slides"))
        .expect("lays out")
        .expect("a deck");
    let views = deck.views().expect("started");
    assert_eq!((views.slide, views.step), (0, 1));
    // The first slide with a dynamic element: the countdown.
    let slide = (0..deck.slide_count())
        .find(|&i| {
            deck.go_to(i, 1, 0);
            deck.views().is_some_and(|v| !v.elements.is_empty())
        })
        .expect("a slide with a dynamic element");
    let before = deck.views().expect("views");
    assert_eq!(before.slide, slide);
    deck.advance_to(5_000_000);
    let after = deck.views().expect("views");
    assert_eq!(after.now, 5_000_000);
    // Click every element's middle: the session hit-tests them, and the
    // views still come.
    for element in &before.elements {
        let [x, y, w, h] = element.rect;
        deck.pointer("click", x + w / 2.0, y + h / 2.0)
            .expect("a pointer kind");
    }
    deck.tab(false);
    deck.key("ArrowRight").expect("a key");
    deck.blur();
    assert!(deck.pointer("wave", 0.0, 0.0).is_err());
    assert!(deck.key("NoSuchKey").is_err());
    assert!(deck.views().is_some());
    // A painted page decodes as a display list where the views change it.
    if let Some(list) = deck.painted().expect("paints") {
        assert!(!list.is_empty());
    }
}

#[test]
fn an_edit_does_not_wait_for_an_open_deck() {
    let mut host = open_in_memory(&lesson_dir());
    let mut old = host
        .deck(Some("slides"))
        .expect("lays out")
        .expect("a deck");
    assert!(!old.is_stale());
    let main = host
        .world()
        .source("main.fol")
        .expect("the entry file")
        .text()
        .to_owned();
    // Would wait for ever if the open deck kept its handle.
    host.set_source("main.fol", &format!("{main}\n// An edit.\n"))
        .expect("a source");
    assert!(old.is_stale());
    assert!(old.outline().is_err());
    // It still draws what it holds, from the fonts it read when it opened.
    assert!(old.thumbnail(0, 1, 0, 100).is_ok());
    assert!(old.glyphs(0, 24.0, &[(3, 0)]).expect("glyphs").is_some());
    // What the deck holds still answers, and its session still moves.
    assert!(old.step(0, 1).is_ok());
    assert!(old.forward());
    let mut new = host
        .deck(Some("slides"))
        .expect("lays out")
        .expect("a deck");
    assert!(!new.is_stale());
    assert_eq!(
        new.outline().expect("an outline").slides.len(),
        old.slide_count()
    );
    assert!(
        new.thumbnail(0, 1, 0, folio_node::host::MAX_THUMBNAIL + 1)
            .is_err()
    );
}
