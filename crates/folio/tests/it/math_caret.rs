//! The structural math editor's caret on the page (SPEC §12.4, "Editing
//! objects", #155): each caret stop of a formula's slots is drawn at the
//! edge of the glyph beside it, and a click there finds a stop drawn at the
//! same place.

use folio::caret::CaretMap;
use folio::edit::math::Formula;
use folio::{Abs, Point, Target, World};

const MANIFEST: &str = "[components]\nunits = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en\"\n";

const TEXT: &str = "Then $x^2 + 1/2 = qty(9.81, \"m s^-2\")$ holds.\n";

fn setup() -> (World, CaretMap) {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("main.fol", TEXT).unwrap();
    let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    let fragments: Vec<_> = pages.pages.iter().map(|p| &p.fragment).collect();
    let map = CaretMap::new(&world, &fragments);
    (world, map)
}

#[test]
fn stops_are_drawn_in_order_and_found_by_clicks() {
    let (world, map) = setup();
    let source = world.source("main.fol").unwrap();
    let formula = Formula::find(source.root(), 6).unwrap();
    let range = formula.range.clone();
    let mut drawn = 0;
    for stop in &formula.stops {
        let caret = map.math_caret("main.fol", range.clone(), stop.at).unwrap();
        assert_eq!(caret.page, 0);
        assert!(caret.height > Abs::zero());
        // A click on the caret finds an offset drawn there.
        let mid = Point::new(caret.pos.x, caret.pos.y + caret.height / 2.0);
        let hit = map.math_hit("main.fol", range.clone(), 0, mid).unwrap();
        let again = map.math_caret("main.fol", range.clone(), hit).unwrap();
        assert!(
            (again.pos.x - caret.pos.x).to_pt().abs() < 0.01,
            "{stop:?} hit {hit}"
        );
        drawn += 1;
    }
    assert!(drawn > 10);
    // The stops before and after `x` stand apart, as do those around the
    // fraction.
    let at = |offset: usize| {
        map.math_caret("main.fol", range.clone(), offset)
            .unwrap()
            .pos
            .x
    };
    let x = TEXT.find('x').unwrap();
    assert!(at(x + 1) > at(x));
    let frac = TEXT.find("1/2").unwrap();
    assert!(at(frac + 3) > at(frac));
    // Nothing of another formula or of the text.
    assert_eq!(map.math_caret("other.fol", range.clone(), x), None);
}

/// A formula made twice, as by a loop, has the caret of an empty slot in
/// its first copy, as it has every other caret.
#[test]
fn an_empty_slot_of_a_repeated_formula_is_drawn_in_its_first_copy() {
    let text = "#for n in (1, 2) [\n  Copy: $a/()$ ends.\n\n]\n";
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("main.fol", text).unwrap();
    let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    let fragments: Vec<_> = pages.pages.iter().map(|p| &p.fragment).collect();
    let map = CaretMap::new(&world, &fragments);
    let slash = text.find('/').unwrap();
    let formula = Formula::find(world.source("main.fol").unwrap().root(), slash).unwrap();
    let caret = |at| map.math_caret("main.fol", formula.range.clone(), at);
    let numerator = caret(slash).unwrap();
    assert_eq!(caret(slash + 2), Some(numerator));
}
