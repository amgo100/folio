//! Pages with what a variant hides faded in (`folio_node::ghosts`,
//! D-153-1): the exam's pages with the mark scheme's answer kept, faded,
//! and laid out off the thread as `pages` is.

use folio_node::host::Host;
use folio_render::wire::{Message, decode};
use folio_render::{Command, DisplayList};

fn host() -> Host {
    let mut host = Host::new(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
         styles = [\"main.fsty\"]\n\n\
         [variants.exam]\ntargets = [\"pdf\"]\n\n\
         [variants.markscheme]\ntargets = [\"pdf\"]\n",
        None,
    )
    .expect("a manifest");
    host.set_source(
        "main.fsty",
        "@variant exam { figure.answer { display: none; } }\n",
    )
    .expect("a stylesheet");
    host.set_source(
        "main.fol",
        "Find the speed.\n\n#figure(class: \"answer\")[About 19.6 m/s.]\n",
    )
    .expect("a source");
    host
}

/// Each glyph run's text with its fill's opacity.
fn runs(lists: &[Vec<u8>]) -> Vec<(String, u8)> {
    lists
        .iter()
        .flat_map(|bytes| {
            let Ok(Message::List(list)) = decode(bytes) else {
                panic!("a display list");
            };
            let list: DisplayList = list;
            list.items
                .into_iter()
                .filter_map(|item| match item.command {
                    Command::Glyphs(run) => Some((run.text.to_string(), run.fill.a)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

#[test]
fn the_exam_with_its_answer_faded_in() {
    let mut host = host();
    let plain = runs(
        &host
            .pages("pdf", Some("exam"), None)
            .expect("laid out")
            .lists,
    );
    assert!(
        plain.iter().all(|(text, _)| !text.contains("19.6")),
        "{plain:?}"
    );

    let ghosts = host
        .ghost_pages("pdf", Some("exam"), None)
        .expect("laid out");
    assert_eq!(ghosts.revision, host.revision());
    let faded = runs(&ghosts.lists);
    let answer: Vec<u8> = faded
        .iter()
        .filter(|(text, _)| text.contains("19.6"))
        .map(|(_, a)| *a)
        .collect();
    assert_eq!(answer, [89], "{faded:?}");
    assert!(
        faded
            .iter()
            .filter(|(text, _)| text.contains("speed"))
            .all(|(_, a)| *a == 255),
        "{faded:?}"
    );

    // Off the thread, as `pages` is; an edit before it starts cancels it.
    let job = host
        .ghost_pages_job("pdf", Some("exam"), None)
        .expect("a job");
    let pages = std::thread::spawn(move || job.run())
        .join()
        .expect("no panic")
        .expect("laid out");
    assert_eq!(runs(&pages.lists), faded);
    let job = host
        .ghost_pages_job("pdf", Some("exam"), None)
        .expect("a job");
    host.set_source("main.fol", "Other.\n").expect("a source");
    assert!(folio_node::jobs::is_cancelled(
        &job.run().expect_err("cancelled")
    ));

    // Word and PowerPoint builds are not laid out in pages.
    let error = host
        .ghost_pages("docx", Some("exam"), None)
        .expect_err("no pages");
    assert!(error.0.contains("not laid out in pages"), "{}", error.0);
}
