//! A plot's legend (SPEC §13.3, #1138): an entry for each series and fit
//! that has a `name`, in a `legend` element that rules hide and place.

use folio::{Target, World};
use folio_component::{Fragment, FragmentItem, Point};

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en\"\n";

/// A plot of a rising and a falling line, named, after `rules`.
fn world(rules: &str) -> World {
    let text = format!(
        "{rules}\n\n#plot(x: (0, 4), y: (0, 10))[\n  \
         #series(fn: t => 2 * t, domain: (0, 4), name: \"Rising\")\n  \
         #series(fn: t => 10 - 2 * t, domain: (0, 4))\n  \
         #series(fn: t => 5, domain: (0, 4), name: \"Level\")\n]\n"
    );
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("main.fol", &text).unwrap();
    world
}

/// The texts on the first page with where each starts.
fn texts(world: &World) -> Vec<(String, Point)> {
    fn walk(fragment: &Fragment, at: Point, out: &mut Vec<(String, Point)>) {
        for (pos, item) in fragment.items.iter() {
            let here = at + *pos;
            match item {
                FragmentItem::Group(group) => walk(group, here, out),
                FragmentItem::Text(run) => out.push((run.text.to_string(), here)),
                _ => {}
            }
        }
    }
    let built = folio::compile(world, Target::Pdf, None).unwrap();
    assert!(built.diagnostics.is_empty(), "{:?}", built.diagnostics);
    let pages = folio::pages(world, Target::Pdf, None).unwrap().unwrap();
    let mut out = Vec::new();
    walk(&pages.pages[0].fragment, Point::zero(), &mut out);
    out
}

fn find(texts: &[(String, Point)], text: &str) -> Option<Point> {
    texts.iter().find(|(t, _)| t == text).map(|(_, p)| *p)
}

#[test]
fn a_legend_lists_the_named_series() {
    let shown = texts(&world(""));
    let rising = find(&shown, "Rising").expect("an entry for the named series");
    let level = find(&shown, "Level").expect("an entry for the named series");
    // One entry a row, in the order the series are written.
    assert!(level.y > rising.y, "{shown:?}");

    // `legend { display: none; }` hides it.
    let hidden = texts(&world("#rule legend { display: none; }"));
    assert!(find(&hidden, "Rising").is_none(), "{hidden:?}");
    assert!(find(&hidden, "Level").is_none(), "{hidden:?}");

    // `legend-position` on the legend places it, in the corner it names.
    let left = texts(&world("#rule legend { legend-position: bottom-left; }"));
    let right = texts(&world("#rule legend { legend-position: top-right; }"));
    let (l, r) = (
        find(&left, "Rising").unwrap(),
        find(&right, "Rising").unwrap(),
    );
    assert!(l.x < r.x && l.y > r.y, "{l:?} {r:?}");
}
