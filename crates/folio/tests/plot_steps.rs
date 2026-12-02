//! A plot's series inside a step control or a styled span (SPEC §10.1,
//! §13.3): the generator draws it as any series, and the steps show it
//! where they show the content around it (#919).

use folio::{Diagnostic, Target, World};
use folio_component::{Fragment, FragmentItem};

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en\"\n";

fn world(text: &str) -> World {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

fn diagnostics(world: &World) -> Vec<Diagnostic> {
    folio::compile(world, Target::Pdf, None)
        .unwrap()
        .diagnostics
        .to_vec()
}

/// How many shapes a fragment draws.
fn shapes(fragment: &Fragment) -> usize {
    fragment
        .items
        .iter()
        .map(|(_, item)| match item {
            FragmentItem::Group(group) => shapes(group),
            FragmentItem::Shape { .. } => 1,
            _ => 0,
        })
        .sum()
}

/// The shapes each page of the deck draws.
fn shapes_per_page(world: &World) -> Vec<usize> {
    folio::deck_pages(world, Target::Pdf, None)
        .unwrap()
        .unwrap()
        .pages
        .iter()
        .map(|page| shapes(&page.fragment))
        .collect()
}

#[test]
fn a_series_in_a_step_control_is_drawn_on_its_steps() {
    for wrapper in ["uncover(\"2-\")", "only(\"2-\")"] {
        let w = world(&format!(
            "#slide[\n  #plot(x: (0, 4), y: (0, 16))[\n    #series(fn: x => x)\n    \
             #{wrapper}[#series(fn: x => x * x)]\n  ]\n\n  #pause\n\n  Next.\n]\n"
        ));
        assert!(
            diagnostics(&w).is_empty(),
            "{wrapper}: {:?}",
            diagnostics(&w)
        );
        let per_page = shapes_per_page(&w);
        assert_eq!(per_page.len(), 2, "{wrapper}: {per_page:?}");
        // The second step draws the series the first leaves out.
        assert!(per_page[1] > per_page[0], "{wrapper}: {per_page:?}");
    }
    // Without the wrapper, both steps draw both series.
    let w = world(
        "#slide[\n  #plot(x: (0, 4), y: (0, 16))[\n    #series(fn: x => x)\n    \
         #series(fn: x => x * x)\n  ]\n\n  #pause\n\n  Next.\n]\n",
    );
    let all = shapes_per_page(&w);
    let wrapped = world(
        "#slide[\n  #plot(x: (0, 4), y: (0, 16))[\n    #series(fn: x => x)\n    \
         #uncover(\"2-\")[#series(fn: x => x * x)]\n  ]\n\n  #pause\n\n  Next.\n]\n",
    );
    assert_eq!(shapes_per_page(&wrapped)[1], all[1]);
}

#[test]
fn a_series_in_a_styled_span_or_an_alert_is_drawn() {
    for wrapper in ["styled(stroke: 2pt)", "alert(\"1\")"] {
        let plain = world("#plot(x: (0, 4), y: (0, 16))[\n  #series(fn: x => x)\n]\n");
        let w = world(&format!(
            "#plot(x: (0, 4), y: (0, 16))[\n  #series(fn: x => x)\n  \
             #{wrapper}[#series(fn: x => x * x)]\n]\n"
        ));
        assert!(
            diagnostics(&w).is_empty(),
            "{wrapper}: {:?}",
            diagnostics(&w)
        );
        assert!(
            shapes_per_page(&w)[0] > shapes_per_page(&plain)[0],
            "{wrapper}: {:?} vs {:?}",
            shapes_per_page(&w),
            shapes_per_page(&plain)
        );
    }
}
