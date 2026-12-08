//! A page that makes no progress (#836): the page builder notices that a
//! page left where it started as it was, leaves out what it is stuck on and
//! goes on, rather than making the same page without end. The test hook
//! `Regions::stall` makes chosen pages make no progress, as a mistake of
//! the page builder would; `Regions::stuck` collects what was left out,
//! which the queries report as `layout-stuck`.

use std::cell::RefCell;

use folio::layout::{PageCache, Regions};
use folio::{Diagnostic, Fragment, FragmentItem, Pages, Span, Target, World, diag};

/// A small page, so that a long footnote splits across pages.
const STYLE: &str = "page { page-size: 90mm 70mm; margin-top: 8mm; margin-bottom: 8mm; \
                     margin-inner: 8mm; margin-outer: 8mm; }\n\
                     doc { font: \"Source Serif 4\"; font-size: 9pt; }\n";

fn world(style: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source("styles/main.fsty", &format!("{STYLE}{style}"))
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

/// The pages laid out with the pages `stall` names making no progress,
/// and the source text of what the check left out.
fn stalled(world: &World, text: &str, stall: &dyn Fn(usize) -> bool) -> (Pages, Vec<String>) {
    let styled = folio::styles(world, Target::Pdf, None).unwrap().unwrap();
    let lines = folio::lines(world, Target::Pdf, None).unwrap().unwrap();
    let laid = folio::text(world, Target::Pdf, None).unwrap().unwrap();
    let fonts = folio::fonts(world).unwrap();
    let stuck = RefCell::new(Vec::new());
    let pages = folio::layout::paginate(
        &laid,
        &lines,
        &styled,
        &fonts,
        &folio::layout::Cache::new(),
        &PageCache::new(),
        Regions {
            stall: Some(stall),
            stuck: Some(&stuck),
            ..Regions::default()
        },
    );
    let at = stuck
        .into_inner()
        .into_iter()
        .map(|span: Span| {
            let resolved = diag::resolve_in_file(world, &Diagnostic::error(span, "stuck"));
            let location = resolved.location.expect("a place in the source");
            text[location.bytes].to_string()
        })
        .collect();
    (pages, at)
}

/// The text each page shows.
fn texts(pages: &Pages) -> Vec<String> {
    fn walk(fragment: &Fragment, out: &mut String) {
        for (_, item) in &fragment.items {
            match item {
                FragmentItem::Group(group) => walk(group, out),
                FragmentItem::Text(run) => {
                    out.push_str(&run.text);
                    out.push(' ');
                }
                _ => {}
            }
        }
    }
    pages
        .pages
        .iter()
        .map(|page| {
            let mut out = String::new();
            walk(&page.fragment, &mut out);
            out
        })
        .collect()
}

/// More pages than any document here needs.
const BOUND: usize = 12;

#[test]
fn a_stuck_leaf_is_left_out() {
    // The first page makes no progress: layout leaves out the leaf it
    // stands at, the paragraph "Alpha.", reported at its block, and the
    // next page goes on from the leaf after it.
    let text = "#figure(class: \"b\")[Alpha.]\n\n#figure(class: \"b\")[Beta.]\n\nGamma.\n";
    let world = world("figure.b { placement: here; }\n", text);
    let (pages, stuck) = stalled(&world, text, &|page| page == 0);
    assert_eq!(stuck, ["Alpha."]);
    assert!(pages.pages.len() < BOUND, "{:?}", texts(&pages));
    let after = texts(&pages)[1..].concat();
    assert!(!after.contains("Alpha"), "{after}");
    assert!(after.contains("Beta") && after.contains("Gamma"), "{after}");
}

#[test]
fn a_stuck_carried_note_is_left_out() {
    // The note splits, and the page after the text, which only places its
    // rest, makes no progress: at the end of the flow layout leaves out the
    // note carried.
    let note = "A long note that cannot finish on the page of its anchor. ".repeat(30);
    let text = format!("Anchor.#footnote[{note}]\n");
    let world = world("", &text);
    let plain = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    assert!(
        plain.pages.len() > 1,
        "the note splits: {:?}",
        texts(&plain)
    );
    let (pages, stuck) = stalled(&world, &text, &|page| page == 1);
    assert_eq!(stuck.len(), 1, "{stuck:?}");
    // At the note's element (its span leaves out the `#`).
    assert!(stuck[0].starts_with("footnote[A long note"), "{stuck:?}");
    assert_eq!(pages.pages.len(), 2, "{:?}", texts(&pages));
}

#[test]
fn a_stuck_waiting_float_is_left_out() {
    // A page float waits for a page of floats after the text; that page
    // makes no progress, so at the end of the flow layout leaves out the
    // float waiting.
    let text = "Text before.\n\n#figure(class: \"p\")[Omega.]\n";
    let world = world("figure.p { placement: page; }\n", text);
    let plain = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    assert_eq!(
        plain.pages.len(),
        2,
        "a page of floats: {:?}",
        texts(&plain)
    );
    let (pages, stuck) = stalled(&world, text, &|page| page == 1);
    assert_eq!(stuck, ["figure(class: \"p\")[Omega.]"]);
    assert_eq!(pages.pages.len(), 2, "{:?}", texts(&pages));
}

#[test]
fn layout_without_stalls_reports_nothing() {
    let text = "Anchor.#footnote[Note.]\n\n#figure(class: \"p\")[Omega.]\n";
    let world = world("figure.p { placement: page; }\n", text);
    let (_, stuck) = stalled(&world, text, &|_| false);
    assert!(stuck.is_empty(), "{stuck:?}");
}
