//! Caret maps page by page (`folio::caret::CaretPages`, #1906): together
//! they are the caret map of all the pages, and the pages an editor's
//! request asks for are those the whole map would lead it to.

use std::collections::BTreeSet;
use std::sync::Arc;

use folio::caret::{Bodies, CaretMap, CaretPages, CaretPlace, CaretRange, CaretRequest};
use folio::loader::Loader;
use folio::{Fragment, Target, World, span_map};

use super::support;

/// The whole caret map and the pages' maps of every variant of a corpus project.
fn maps(project: &str) -> Vec<(CaretMap, CaretPages, usize)> {
    let dir = support::corpus_dir().join(project);
    let mut loader = Loader::new(&dir).unwrap();
    let mut world = loader.world(World::builder()).unwrap();
    loader.load(&mut world, &mut Vec::new()).unwrap();
    world.load_fonts(&dir, None).unwrap();
    let variants: Vec<_> = world
        .manifest()
        .variants
        .iter()
        .map(|v| v.name.v.clone())
        .collect();
    let mut all = Vec::new();
    for variant in variants {
        let pages = folio::pages(&world, Target::Pdf, Some(&variant))
            .expect("not cancelled")
            .expect("laid out");
        let fonts = folio::fonts(&world).expect("not cancelled");
        let fragments: Vec<&Fragment> = pages.pages.iter().map(|p| &p.fragment).collect();
        let bodies =
            Bodies::new(&world, Target::Pdf, Some(&variant), None, false).expect("not cancelled");
        let whole = CaretMap::with_bodies(&world, &fragments, &fonts, &bodies);
        let index = Arc::new(span_map::Index::new(&world, &fragments));
        let kept: Arc<Vec<Fragment>> =
            Arc::new(pages.pages.iter().map(|p| p.fragment.clone()).collect());
        all.push((
            whole,
            CaretPages::new(kept, index, fonts, bodies),
            fragments.len(),
        ));
    }
    assert!(!all.is_empty());
    all
}

/// An exam with answer space, tables, margin notes, columns and floats
/// beside the text.
const PROJECTS: [&str; 5] = ["acceptance", "tables", "margins", "multicol", "wrap"];

#[test]
fn the_maps_of_all_pages_are_the_whole_map() {
    for project in PROJECTS {
        for (whole, pages, count) in maps(project) {
            let expected = whole.to_json();
            assert!(pages.to_json() == expected, "{project}");
            let answer = pages.answer(&CaretRequest {
                pages: (0..count).collect(),
                ..CaretRequest::default()
            });
            let mut answer: serde_json::Value = serde_json::from_str(&answer).unwrap();
            let of = answer.as_object_mut().unwrap().remove("pages");
            assert_eq!(of, Some(serde_json::json!((0..count).collect::<Vec<_>>())));
            // Read back as the answer was: reading a number may round it.
            let expected: serde_json::Value = serde_json::from_str(&expected.to_string()).unwrap();
            assert!(answer == expected, "{project}, as one answer");
        }
    }
}

/// The page of the stop at `offset` or nearest it, as an editor finds it on
/// the whole map: the first at the offset, else the nearest after it, else
/// the last before it.
fn near(whole: &CaretMap, path: &str, offset: usize) -> Option<usize> {
    let own = || whole.stops().iter().filter(|s| whole.path(s) == Some(path));
    let after = own().filter(|s| s.offset >= offset);
    let before = own().filter(|s| s.offset < offset);
    after
        .min_by_key(|s| s.offset)
        .or_else(|| before.max_by_key(|s| s.offset))
        .map(|s| s.page)
}

#[test]
fn a_request_finds_the_pages_the_whole_map_leads_to() {
    for project in PROJECTS {
        for (whole, pages, count) in maps(project) {
            let stops = whole.stops();
            let paths: BTreeSet<&str> = stops.iter().filter_map(|s| whole.path(s)).collect();
            let wanted = |request| pages.wanted(&request);
            let with_stop: BTreeSet<usize> = stops.iter().map(|s| s.page).collect();
            for &path in &paths {
                let last = stops
                    .iter()
                    .filter(|s| whole.path(s) == Some(path))
                    .map(|s| s.offset)
                    .max()
                    .unwrap();
                // Offsets of stops, and those in markup between them.
                for offset in (0..last + 40).step_by(7) {
                    let at = CaretPlace {
                        path: path.into(),
                        offset,
                    };
                    assert_eq!(
                        wanted(CaretRequest {
                            at: Some(at),
                            ..CaretRequest::default()
                        }),
                        Vec::from_iter(near(&whole, path, offset)),
                        "{project}: {path} at {offset}"
                    );
                }
                for start in (0..last).step_by(211) {
                    let end = start + 400;
                    let range = CaretRange {
                        path: path.into(),
                        start,
                        end,
                    };
                    let found = wanted(CaretRequest {
                        range: Some(range),
                        ..CaretRequest::default()
                    });
                    let areas = whole.selection(path, start..end);
                    assert!(
                        areas.iter().all(|a| found.contains(&a.page)),
                        "{project}: the selection {start}..{end} of {path} on {found:?}"
                    );
                }
                let first = stops.iter().find(|s| whole.path(s) == Some(path));
                assert_eq!(
                    wanted(CaretRequest {
                        file: Some(path.into()),
                        ..CaretRequest::default()
                    }),
                    Vec::from_iter(first.map(|s| s.page))
                );
            }
            for page in 0..count {
                let mut around = BTreeSet::from([page]);
                around.extend(with_stop.range(..page).next_back());
                around.extend(with_stop.range(page + 1..).next());
                let request = CaretRequest {
                    around: Some(page),
                    ..CaretRequest::default()
                };
                assert_eq!(wanted(request), Vec::from_iter(around));
            }
            let ends = CaretRequest {
                first: true,
                last: true,
                ..CaretRequest::default()
            };
            let mut expected = vec![stops[0].page, stops[stops.len() - 1].page];
            expected.dedup();
            assert_eq!(wanted(ends.clone()), expected);
            // Pages the editor has, and those past the last, are left out.
            let none = CaretRequest {
                have: expected,
                pages: vec![count, count + 3],
                ..ends
            };
            assert_eq!(wanted(none), Vec::<usize>::new());
        }
    }
}

/// The page that a request for the caret at the last of `mark` in `text`
/// finds, of two.
fn page_of(text: &str, mark: &str, past: usize) -> usize {
    let mut world = World::new(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
         styles = [\"main.fsty\"]\n",
    )
    .unwrap();
    world
        .set_source("main.fsty", "section.next { break-before: page; }\n")
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    assert_eq!(pages.pages.len(), 2);
    let fragments: Vec<&Fragment> = pages.pages.iter().map(|p| &p.fragment).collect();
    let index = Arc::new(span_map::Index::new(&world, &fragments));
    let kept = Arc::new(pages.pages.iter().map(|p| p.fragment.clone()).collect());
    let fonts = folio::fonts(&world).unwrap();
    let carets = CaretPages::new(kept, index, fonts, Bodies::default());
    let offset = text.find(mark).unwrap() + past;
    assert!(carets.page(0).unwrap().at("main.fol", offset).is_some());
    let wanted = carets.wanted(&CaretRequest {
        at: Some(CaretPlace {
            path: "main.fol".into(),
            offset,
        }),
        ..CaretRequest::default()
    });
    assert_eq!(wanted.len(), 1);
    wanted[0]
}

/// The caret after a formula that ends its page stands past the formula's
/// symbols, and is of that page.
#[test]
fn a_request_finds_the_page_that_a_formula_ends() {
    let text = "It is $x + y$\n\n#section(class: \"next\")[After.]\n";
    assert_eq!(page_of(text, "y$", 2), 0);
}

/// The caret of a pipe row's empty cell stands after the first of its
/// spaces, past the cell's node: a request for it finds the cell's page,
/// not that of the text after it.
#[test]
fn a_request_finds_the_page_of_an_empty_cell() {
    let text =
        "#grid(column-tracks: (1fr, 1fr))[\n  | a |  |\n]\n\n#section(class: \"next\")[After.]\n";
    assert_eq!(page_of(text, "|  |", 2), 0);
}
