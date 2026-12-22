//! The regions a marking system reads (SPEC §11.1, #1645): each chosen
//! element's box on each page it is on, nested by the boxes that hold
//! them, with an element broken across pages as slices of one.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use folio::loader::Loader;
use folio::regions::element_regions;
use folio::style::{NodeName, StyledNode};
use folio::{Name, Target, World};
use folio_component::Location;

/// The acceptance exam, read as `folio build` reads it.
fn acceptance() -> World {
    let dir: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/acceptance");
    let mut loader = Loader::new(&dir).unwrap();
    let mut world = loader.world(World::builder()).unwrap();
    let mut warnings = Vec::new();
    loader.load(&mut world, &mut warnings).unwrap();
    world.load_fonts(&dir, None).unwrap();
    world
}

/// The locations of the instances of the elements `names` in the
/// styled tree, with their names.
fn matching(world: &World, variant: &Name, names: &[&str]) -> HashMap<Location, String> {
    fn walk(node: &StyledNode, names: &[&str], out: &mut HashMap<Location, String>) {
        if let NodeName::Element(name) = &node.name {
            let name = name.to_string();
            if names.contains(&name.as_str()) {
                out.insert(node.location, name);
            }
        }
        for child in &node.children {
            walk(child, names, out);
        }
    }
    let styled = folio::styles(world, Target::Pdf, Some(variant))
        .unwrap()
        .unwrap();
    let mut out = HashMap::new();
    walk(&styled.root, names, &mut out);
    out
}

#[test]
fn questions_and_parts_have_nested_regions() {
    let world = acceptance();
    let variant = Name::new("exam").unwrap();
    let names = matching(&world, &variant, &["exam.question", "exam.part"]);
    assert!(names.values().any(|n| n == "exam.question"), "{names:?}");
    let chosen: HashSet<Location> = names.keys().copied().collect();
    let pages = folio::pages(&world, Target::Pdf, Some(&variant))
        .unwrap()
        .unwrap();
    let regions = element_regions(&pages, &chosen);
    assert_eq!(regions.len(), pages.pages.len());
    let all: Vec<_> = regions.iter().flat_map(|p| &p.regions).collect();
    // Every chosen element is on some page.
    let placed: HashSet<Location> = all.iter().map(|r| r.location).collect();
    assert_eq!(placed, chosen);
    for page in &regions {
        for region in &page.regions {
            // Inside the page.
            let r = region.rect;
            assert!(r.origin.x.to_pt() >= 0.0 && r.origin.y.to_pt() >= 0.0);
            assert!((r.origin.x + r.size.width).to_pt() <= page.size.width.to_pt() + 0.01);
            assert!((r.origin.y + r.size.height).to_pt() <= page.size.height.to_pt() + 0.01);
            // A part is inside its question or the part it belongs to, on
            // the same page.
            if names[&region.location] == "exam.part" {
                let parent = region.parent.expect("a part's question");
                let outer = page.regions.iter().find(|o| o.id == parent).unwrap();
                assert!(names.contains_key(&outer.location));
                let o = outer.rect;
                assert!(
                    o.origin.y <= r.origin.y
                        && r.origin.y + r.size.height
                            <= o.origin.y + o.size.height + folio::Abs::pt(0.01)
                );
            } else {
                assert_eq!(region.parent, None);
            }
            assert!(region.slice.0 >= 1 && region.slice.0 <= region.slice.1);
        }
    }
    // Ids follow the order of first drawing, the same on every page.
    let mut ids: Vec<usize> = Vec::new();
    for region in &all {
        if !ids.contains(&region.id) {
            ids.push(region.id);
        }
    }
    assert_eq!(ids, (0..chosen.len()).collect::<Vec<_>>());
}
