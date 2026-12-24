//! Caret stops, hit-testing, selection and reading order on laid-out pages
//! (SPEC §12.4, #143): every caret position maps to a source offset and
//! back, ligatures and right-to-left words have stops inside them, and the
//! caret moves through a two-column page with a float in reading order.

use folio::caret::CaretMap;
use folio::{Abs, Point, Target, World};
use proptest::prelude::*;

const MANIFEST: &str = "[components]\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en\"\nstyles = [\"main.fsty\"]\n";

/// Narrow pages, so that a paragraph takes several lines, in a font with
/// ligatures and Hebrew letters.
const SHEET: &str = "page { page-size: (100mm, 150mm); margin-inner: 10mm; margin-outer: 10mm; }\n\
                     doc { font: \"New Computer Modern\"; font-size: 10pt; }\n";

fn world(sheet: &str, text: &str) -> World {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("main.fsty", sheet).unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

fn map(world: &World) -> (CaretMap, usize) {
    let pages = folio::pages(world, Target::Pdf, None).unwrap().unwrap();
    let fragments: Vec<_> = pages.pages.iter().map(|p| &p.fragment).collect();
    (CaretMap::new(world, &fragments), fragments.len())
}

/// Words of three kinds: plain, with ligatures, and Hebrew.
const WORDS: &[&str] = &[
    "force",
    "office",
    "field",
    "affluent",
    "efficient",
    "wave",
    "the",
    "of",
    "שלום",
    "מים",
    "fjord",
    "mass",
];

/// A document of paragraphs of the words at `picks`, some bold, and where
/// each plain word is written.
fn document(picks: &[(usize, bool)], per_paragraph: usize) -> (String, Vec<(usize, &'static str)>) {
    let mut text = String::new();
    let mut written = Vec::new();
    for (i, &(word, bold)) in picks.iter().enumerate() {
        if i > 0 {
            text.push_str(if i % per_paragraph == 0 { "\n\n" } else { " " });
        }
        let word = WORDS[word % WORDS.len()];
        if bold {
            text.push('*');
        }
        written.push((text.len(), word));
        text.push_str(word);
        if bold {
            text.push('*');
        }
    }
    text.push('\n');
    (text, written)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// Every stop maps to its offset and back, from its offset and from
    /// where it is drawn; every grapheme boundary of every word is a stop,
    /// in reading order, rightwards in English and leftwards in Hebrew.
    #[test]
    fn every_caret_position_maps_to_a_source_offset_and_back(
        picks in prop::collection::vec((0..WORDS.len(), prop::bool::weighted(0.2)), 1..60),
        per_paragraph in 3usize..30,
    ) {
        let (text, written) = document(&picks, per_paragraph);
        let world = world(SHEET, &text);
        let (map, _) = map(&world);
        prop_assert!(!map.is_empty());
        let stops = map.stops();
        for (i, stop) in stops.iter().enumerate() {
            prop_assert_eq!(map.path(stop), Some("main.fol"));
            // From the offset back to a stop at that offset: this one,
            // unless the offset has another place too.
            let at = map.at("main.fol", stop.offset).unwrap();
            prop_assert_eq!(stops[at].offset, stop.offset);
            let shared = stops.iter().filter(|s| s.offset == stop.offset).count();
            if shared == 1 {
                prop_assert_eq!(at, i);
            }
            // From where it is drawn back to it, or to a stop drawn there.
            let caret = map.caret(i).unwrap();
            let middle = Point::new(caret.pos.x, caret.pos.y + caret.height / 2.0);
            let hit = map.hit(caret.page, middle).unwrap();
            prop_assert!(
                stops[hit].offset == stop.offset
                    || (stops[hit].page == stop.page && (stops[hit].x - stop.x).to_pt().abs() < 0.01),
                "{:?} hit {:?}", stop, stops[hit]
            );
        }
        // Reading order is source order in a document of one flow.
        prop_assert!(stops.windows(2).all(|w| w[0].offset <= w[1].offset));
        for (start, word) in written {
            let places: Vec<_> = (0..=word.len())
                .filter(|&b| word.is_char_boundary(b))
                .map(|b| map.at("main.fol", start + b))
                .collect();
            prop_assert!(places.iter().all(Option::is_some), "{word} at {start}: {places:?}");
            // Inside the word, on one line, the caret moves one way.
            let inner: Vec<_> = places[..places.len() - 1].iter().map(|p| stops[p.unwrap()]).collect();
            if inner.iter().all(|s| s.line == inner[0].line) {
                let hebrew = word.chars().any(|c| ('\u{5d0}'..='\u{5ea}').contains(&c));
                prop_assert!(inner.windows(2).all(|w| (w[1].x > w[0].x) != hebrew), "{word}: {inner:?}");
                prop_assert!(inner.iter().all(|s| s.rtl == hebrew));
            }
        }
    }
}

#[test]
fn a_ligature_has_a_stop_between_each_of_its_letters() {
    let world = world(SHEET, "An office.\n");
    let (map, _) = map(&world);
    // `ffi` is one glyph: its stops split its advance evenly.
    let xs: Vec<Abs> = (4..=7)
        .map(|o| map.stop(map.at("main.fol", o).unwrap()).unwrap().x)
        .collect();
    assert!(xs.windows(2).all(|w| w[0] < w[1]), "{xs:?}");
    let first = (xs[1] - xs[0]).to_pt();
    let second = (xs[2] - xs[1]).to_pt();
    assert!((first - second).abs() < 0.01, "{xs:?}");
}

#[test]
fn markup_and_markers_are_no_caret_stops() {
    let world = world(SHEET, "- An *item*.\n");
    let (map, _) = map(&world);
    // The list's marker and the stars write no text.
    assert!(map.at("main.fol", 0).is_none());
    assert!(map.at("main.fol", 5).is_none());
    assert!(map.at("main.fol", 2).is_some());
    assert!(map.at("main.fol", 6).is_some());
}

#[test]
fn a_selection_is_a_rectangle_per_line() {
    let mut text = String::new();
    for _ in 0..30 {
        text.push_str("word ");
    }
    text.push('\n');
    let world = world(SHEET, &text);
    let (map, _) = map(&world);
    let one = map.selection("main.fol", 5..9);
    assert_eq!(one.len(), 1, "{one:?}");
    let caret = map.caret(map.at("main.fol", 5).unwrap()).unwrap();
    assert_eq!(one[0].rect.origin.x, caret.pos.x);
    let all = map.selection("main.fol", 0..text.len());
    let lines: Vec<_> = all.iter().map(|a| a.rect.origin.y).collect();
    assert!(lines.len() >= 2, "{all:?}");
    assert!(
        lines.windows(2).all(|w| w[0] < w[1]),
        "one rectangle per line: {all:?}"
    );
}

#[test]
fn a_hebrew_word_is_selected_from_its_right() {
    let world = world(SHEET, "Peace is שלום in Hebrew.\n");
    let (map, _) = map(&world);
    let start = "Peace is ".len();
    let end = start + "שלום".len();
    let first = map.stop(map.at("main.fol", start).unwrap()).unwrap();
    let last = map
        .stop(map.at("main.fol", end - "ם".len()).unwrap())
        .unwrap();
    assert!(first.rtl && first.x > last.x, "{first:?} {last:?}");
    let area = map.selection("main.fol", start..end);
    assert_eq!(area.len(), 1, "{area:?}");
    assert!(
        (area[0].rect.origin.x + area[0].rect.size.width - first.x)
            .to_pt()
            .abs()
            < 0.01
    );
}

#[test]
fn a_click_between_columns_finds_the_nearer_one() {
    let (world, _) = columns();
    let (map, _) = map(&world);
    let stops = map.stops();
    let middle = middle();
    let left: Vec<usize> = (0..stops.len())
        .filter(|&i| stops[i].page == 0 && stops[i].x < middle)
        .collect();
    let left = left[left.len() / 2];
    let caret = map.caret(left).unwrap();
    let y = caret.pos.y + caret.height / 2.0;
    let near_left = map.hit(0, Point::new(middle - Abs::pt(8.0), y)).unwrap();
    let near_right = map.hit(0, Point::new(middle + Abs::pt(8.0), y)).unwrap();
    assert!(stops[near_left].x < middle);
    assert!(stops[near_right].x > middle);
}

/// A5 with 15mm margins and two columns 12pt apart: the middle of the body.
fn middle() -> Abs {
    Abs::mm(15.0) + Abs::mm(118.0) / 2.0
}

const COLUMNS: &str = "page { page-size: A5; margin-top: 15mm; margin-bottom: 15mm; \
                       margin-inner: 15mm; margin-outer: 15mm; }\n\
                       doc { font: \"Source Serif 4\"; font-size: 11pt; }\n\
                       .two { columns: 2; column-gap: 12pt; }\n\
                       figure { min-height: 20mm; border: 0.5pt; placement: top; }\n";

/// Notes in two columns over more than a page, with a figure anchored in
/// the middle of the first page, and where its caption is written.
fn columns() -> (World, usize) {
    let mut text = String::from(
        "#element set() {\n  kind: block\n  body: blocks\n}\n\n#set(class: \"two\")[\n",
    );
    let mut caption = 0;
    for p in 0..14 {
        if p == 3 {
            text.push_str("#figure[][");
            caption = text.len();
            text.push_str("Caption of the figure]\n\n");
        }
        text.push_str(&format!("Paragraph {p} of force and energy, "));
        for i in 0..30 {
            text.push_str(["mass ", "wave ", "field ", "charge "][(p + i) % 4]);
        }
        text.push_str("end.\n\n");
    }
    text.push_str("]\n");
    (world(COLUMNS, &text), caption)
}

#[test]
fn the_caret_moves_in_reading_order_through_columns_floats_and_pages() {
    let (world, caption) = columns();
    let (map, pages) = map(&world);
    assert!(pages >= 2, "the notes run onto a second page");
    let stops = map.stops();
    let middle = middle();

    // Every line stays in one column.
    let mut lines: std::collections::HashMap<usize, (bool, bool)> = Default::default();
    for s in stops {
        let sides = lines.entry(s.line).or_default();
        if s.x < middle - Abs::pt(1.0) {
            sides.0 = true;
        }
        if s.x > middle + Abs::pt(1.0) {
            sides.1 = true;
        }
    }
    let figure_lines: Vec<usize> = stops
        .iter()
        .filter(|s| (caption..=caption + 21).contains(&s.offset))
        .map(|s| s.line)
        .collect();
    assert!(
        lines
            .iter()
            .filter(|(l, _)| !figure_lines.contains(l))
            .all(|(_, &(left, right))| !(left && right)),
        "a line spans both columns"
    );

    // Walk from the first stop to the last.
    let mut walk = vec![0];
    while let Some(next) = map.next(*walk.last().unwrap()) {
        walk.push(next);
    }
    assert_eq!(walk.len(), stops.len());
    let mut crossings = 0;
    let mut turned = 0;
    for pair in walk.windows(2) {
        let (a, b) = (stops[pair[0]], stops[pair[1]]);
        // Pages in order, and on each the source in order.
        assert!(a.page <= b.page);
        if a.page == b.page {
            assert!(a.offset <= b.offset, "{a:?} then {b:?}");
        } else {
            turned += 1;
        }
        let (ca, cb) = (map.caret(pair[0]).unwrap(), map.caret(pair[1]).unwrap());
        // From the foot of the first column to the top of the second.
        if a.page == b.page
            && a.x < middle
            && b.x > middle
            && cb.pos.y < ca.pos.y - Abs::pt(100.0)
            && !figure_lines.contains(&a.line)
            && !figure_lines.contains(&b.line)
        {
            crossings += 1;
        }
    }
    assert!(turned >= 1, "the walk reaches the next page");
    assert!(crossings >= 2, "the walk crosses columns: {crossings}");
    // The caption is read where the figure is anchored, between the
    // paragraphs around it, though it is drawn at the top of its column.
    let first = walk
        .iter()
        .position(|&i| stops[i].offset >= caption)
        .unwrap();
    let caret = map.caret(walk[first]).unwrap();
    let before = map.caret(walk[first - 1]).unwrap();
    assert!(
        caret.pos.y < before.pos.y,
        "the figure floats above its anchor"
    );
    let last = walk
        .iter()
        .rposition(|&i| (caption..=caption + 21).contains(&stops[i].offset))
        .unwrap();
    let after = map.caret(walk[last + 1]).unwrap();
    assert!(
        after.pos.y > map.caret(walk[last]).unwrap().pos.y,
        "back down to the text after the anchor"
    );
}

#[test]
fn the_caret_goes_down_and_up_a_line_keeping_its_place_across() {
    let mut text = String::new();
    for _ in 0..30 {
        text.push_str("word ");
    }
    text.push('\n');
    let world = world(SHEET, &text);
    let (map, _) = map(&world);
    let start = map.at("main.fol", 7).unwrap();
    let here = map.caret(start).unwrap();
    let down = map.down(start, here.pos.x).unwrap();
    let below = map.caret(down).unwrap();
    assert!(below.pos.y > here.pos.y);
    // The nearest stop across: no other stop of its line is nearer.
    let line = map.stop(down).unwrap().line;
    let gap = |i: usize| (map.stop(i).unwrap().x - here.pos.x).to_pt().abs();
    assert!(
        (0..map.len())
            .filter(|&i| map.stop(i).unwrap().line == line)
            .all(|i| gap(i) >= gap(down))
    );
    let back = map.up(down, here.pos.x).unwrap();
    assert_eq!(map.stop(back).unwrap().line, map.stop(start).unwrap().line);
    assert!(
        map.up(start, here.pos.x).is_none(),
        "the first line has none above"
    );
}

#[test]
fn down_from_the_foot_of_a_column_goes_to_the_top_of_the_next() {
    let (world, _) = columns();
    let (map, _) = map(&world);
    let middle = middle();
    let stops = map.stops();
    // The lowest line of the first column on the first page.
    let foot = (0..stops.len())
        .filter(|&i| stops[i].page == 0 && stops[i].x < middle)
        .max_by_key(|&i| map.caret(i).unwrap().pos.y)
        .unwrap();
    let x = stops[foot].x;
    let next = map.down(foot, x).unwrap();
    let (a, b) = (map.caret(foot).unwrap(), map.caret(next).unwrap());
    assert_eq!(b.page, 0);
    assert!(stops[next].x > middle, "into the second column");
    assert!(b.pos.y < a.pos.y, "at its top");
    assert_eq!(
        map.stop(map.up(next, x).unwrap()).unwrap().line,
        stops[foot].line
    );
}

/// The overlay of a page (#144) holds the selection's rectangles on that
/// page and then the caret, as tall as its line, and nothing for a page
/// that holds neither.
#[test]
fn overlay_of_a_page() {
    let text = "A field of force.\n";
    let world = world(SHEET, text);
    let (map, pages) = map(&world);
    let stop = map.at("main.fol", 4).unwrap();
    let caret = map.caret(stop).unwrap();
    let overlay = map.overlay(caret.page, Some(stop), Some(("main.fol", 2..7)));
    let areas = map.selection("main.fol", 2..7);
    assert!(!areas.is_empty());
    assert_eq!(overlay.marks.len(), areas.len() + 1);
    let folio_render::Mark::Caret { x, y, height } = overlay.marks[areas.len()] else {
        panic!("the caret last");
    };
    assert_eq!(x, caret.pos.x.to_pt() as f32);
    assert_eq!(y, caret.pos.y.to_pt() as f32);
    assert_eq!(height, caret.height.to_pt() as f32);
    for (mark, area) in overlay.marks.iter().zip(&areas) {
        let folio_render::Mark::Selection(rect) = mark else {
            panic!("a selection's rectangle");
        };
        assert_eq!(rect.x, area.rect.origin.x.to_pt() as f32);
        assert_eq!(rect.width, area.rect.size.width.to_pt() as f32);
    }
    assert!(
        map.overlay(pages, Some(stop), Some(("main.fol", 2..7)))
            .marks
            .is_empty()
    );
    assert!(map.overlay(caret.page, None, None).marks.is_empty());
}

/// The map as data holds every stop, line and segment, with each stop's
/// file by its path and its place in points, so that an editor across a
/// process boundary moves the caret as the map does.
#[test]
fn the_map_as_data() {
    let world = world(SHEET, "A *field* of force.\n\nAn office.\n");
    let (map, _) = map(&world);
    let json = map.to_json();
    let paths = json["paths"].as_array().unwrap();
    assert_eq!(paths, &[serde_json::json!("main.fol")]);
    let stops = json["stops"].as_array().unwrap();
    assert_eq!(stops.len(), map.len());
    let lines = json["lines"].as_array().unwrap();
    for (i, data) in stops.iter().enumerate() {
        let stop = map.stop(i).unwrap();
        assert_eq!(data["page"], stop.page);
        assert_eq!(data["line"], stop.line);
        assert_eq!(data["offset"], stop.offset);
        assert_eq!(data["rtl"], stop.rtl);
        assert_eq!(data["x"].as_f64().unwrap(), stop.x.to_pt());
        let file = data["file"].as_u64().unwrap() as usize;
        assert_eq!(paths[file], map.path(stop).unwrap());
        // The caret is as tall as its line.
        let caret = map.caret(i).unwrap();
        let line = &lines[stop.line];
        assert_eq!(line["top"].as_f64().unwrap(), caret.pos.y.to_pt());
        let height = line["bottom"].as_f64().unwrap() - line["top"].as_f64().unwrap();
        assert!((height - caret.height.to_pt()).abs() < 1e-9);
    }
    // A selection's rectangles are the segments of its bytes on a line.
    let segments = json["segments"].as_array().unwrap();
    let area = map.selection("main.fol", 3..8);
    assert_eq!(area.len(), 1);
    let inside: Vec<_> = segments
        .iter()
        .filter(|s| s["start"].as_u64().unwrap() >= 3 && s["end"].as_u64().unwrap() <= 8)
        .collect();
    assert_eq!(inside.len(), 5);
    let left = inside.iter().map(|s| s["left"].as_f64().unwrap());
    let left = left.fold(f64::INFINITY, f64::min);
    assert!((left - area[0].rect.origin.x.to_pt()).abs() < 1e-9);
}

/// A world whose text is set in `FolioCarets.ttf` (`tests/fonts`), whose
/// ligatures carry caret positions in their GDEF table.
fn caret_font_world(text: &str) -> World {
    let bytes = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fonts/FolioCarets.ttf"
    ))
    .unwrap();
    let mut world = world(
        "page { page-size: (150mm, 100mm); margin-inner: 10mm; margin-outer: 10mm; }\n\
         doc { font: \"Folio Carets\"; font-size: 10pt; }\n",
        text,
    );
    world.set_fonts([folio::FontFile::new(
        folio::FontOrigin::Project("fonts/FolioCarets.ttf".into()),
        bytes,
    )]);
    world
}

/// The stops' places across the page at `offsets`, in points from the
/// first's, of a map made with fonts or without.
fn places(world: &World, fonts: bool, offsets: impl IntoIterator<Item = usize>) -> Vec<f64> {
    let pages = folio::pages(world, Target::Pdf, None).unwrap().unwrap();
    let fragments: Vec<_> = pages.pages.iter().map(|p| &p.fragment).collect();
    let map = if fonts {
        CaretMap::with_fonts(world, &fragments, &folio::fonts(world).unwrap())
    } else {
        CaretMap::new(world, &fragments)
    };
    let xs: Vec<Abs> = offsets
        .into_iter()
        .map(|o| map.stop(map.at("main.fol", o).expect("a stop")).unwrap().x)
        .collect();
    xs.iter().map(|x| (*x - xs[0]).to_pt()).collect()
}

fn assert_places(found: &[f64], wanted: &[f64]) {
    assert_eq!(found.len(), wanted.len(), "{found:?}");
    for (f, w) in found.iter().zip(wanted) {
        assert!((f - w).abs() < 0.01, "{found:?}, not {wanted:?}");
    }
}

#[test]
fn ligature_carets_come_from_the_font() {
    // fi, ffi and fl are ligatures; at 10pt a font unit is 0.01pt.
    let text = "fi ffi fl\n";
    let world = caret_font_world(text);
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    assert!(
        compiled
            .diagnostics
            .iter()
            .all(|d| d.severity != folio::Severity::Error),
        "{:?}",
        compiled.diagnostics
    );
    // `fi`, 700 units wide, its caret at 500.
    assert_places(&places(&world, true, 0..=2), &[0.0, 5.0, 7.0]);
    assert_places(&places(&world, false, 0..=2), &[0.0, 3.5, 7.0]);
    // `ffi`, 1,100 wide, carets at 400 and 850.
    assert_places(&places(&world, true, 3..=6), &[0.0, 4.0, 8.5, 11.0]);
    // `fl` gives its caret by contour point: split evenly.
    assert_places(&places(&world, true, 7..=9), &[0.0, 3.5, 7.0]);
}

#[test]
fn right_to_left_ligature_carets_come_from_the_font() {
    // Alef, lamed and mem make one ligature, 1,200 units wide, with
    // carets at 300 and 850 from its left: after alef, read first, the
    // caret is at 850, and after lamed at 300.
    let text = "x אלמ x\n";
    let world = caret_font_world(text);
    let start = "x ".len();
    let letter = "א".len();
    // The ligature's right edge, and its two inner carets; at its end the
    // caret stands beside the space after, which starts there.
    let found = places(&world, true, (0..3).map(|k| start + k * letter));
    assert_places(&found, &[0.0, -3.5, -9.0]);
    let even = places(&world, false, (0..3).map(|k| start + k * letter));
    assert_places(&even, &[0.0, -4.0, -8.0]);
}

/// The stops reached from `from` by pressing an arrow key until the caret
/// leaves its line or stops.
fn walk(map: &CaretMap, from: usize, rightwards: bool) -> (Vec<usize>, Option<usize>) {
    let line = map.stop(from).unwrap().line;
    let mut seen = vec![from];
    let mut at = from;
    loop {
        let next = if rightwards {
            map.right(at)
        } else {
            map.left(at)
        };
        match next {
            Some(n) if map.stop(n).unwrap().line == line => {
                seen.push(n);
                at = n;
            }
            other => return (seen, other),
        }
    }
}

/// The places across a line where its stops stand, those a hair apart
/// counted once.
fn places_on(map: &CaretMap, line: usize) -> usize {
    let mut xs: Vec<f64> = map
        .stops()
        .iter()
        .filter(|s| s.line == line)
        .map(|s| s.x.to_pt())
        .collect();
    xs.sort_by(f64::total_cmp);
    xs.dedup_by(|a, b| (*a - *b).abs() <= 0.01);
    xs.len()
}

#[test]
fn arrow_keys_move_the_caret_across_mixed_direction_text_as_the_eye_sees_it() {
    let world = world(SHEET, "Peace is שלום, water מים in Hebrew.\n");
    let (map, _) = map(&world);
    let line = map.stop(0).unwrap().line;
    let leftmost = (0..map.len())
        .filter(|&i| map.stop(i).unwrap().line == line)
        .min_by(|&a, &b| map.stop(a).unwrap().x.cmp(&map.stop(b).unwrap().x))
        .unwrap();

    // Rightwards, every place across the line once, steadily rightwards,
    // through the Hebrew words whose offsets run the other way.
    let (right, beyond) = walk(&map, leftmost, true);
    assert_eq!(beyond, None, "the document has one line");
    let xs: Vec<f64> = right
        .iter()
        .map(|&i| map.stop(i).unwrap().x.to_pt())
        .collect();
    assert!(xs.windows(2).all(|w| w[1] > w[0]), "{xs:?}");
    assert_eq!(right.len(), places_on(&map, line));
    let offsets: Vec<usize> = right.iter().map(|&i| map.stop(i).unwrap().offset).collect();
    assert!(
        offsets.windows(2).any(|w| w[1] < w[0]),
        "the offsets go back inside the Hebrew words: {offsets:?}"
    );

    // And back leftwards to where it started, through the same places.
    let (left, _) = walk(&map, *right.last().unwrap(), false);
    let back: Vec<f64> = left
        .iter()
        .rev()
        .map(|&i| map.stop(i).unwrap().x.to_pt())
        .collect();
    assert_eq!(back, xs);
}

#[test]
fn arrow_keys_go_on_to_the_next_line_the_way_it_reads() {
    let mut text = String::new();
    for _ in 0..12 {
        text.push_str("force and energy ");
    }
    text.push_str("\n\n");
    for _ in 0..12 {
        text.push_str("שלום מים ");
    }
    text.push('\n');
    let world = world(SHEET, &text);
    let (map, _) = map(&world);
    let line_of = |i: usize| map.stop(i).unwrap().line;
    let ends = |line: usize| {
        let on: Vec<usize> = (0..map.len()).filter(|&i| line_of(i) == line).collect();
        let x = |i: &&usize| map.stop(**i).unwrap().x;
        (
            *on.iter().min_by_key(x).unwrap(),
            *on.iter().max_by_key(x).unwrap(),
            on,
        )
    };

    // Left to right: off the right end onto the left end of the next line,
    // and back off its left end onto the right end of the first.
    let first = line_of(0);
    let (_, right_end, on) = ends(first);
    let second = line_of(on.last().unwrap() + 1);
    let (left_end, _, _) = ends(second);
    assert_eq!(map.right(right_end), Some(left_end));
    assert_eq!(line_of(map.left(left_end).unwrap()), first);

    // Right to left: off the left end onto the right end of the next line,
    // and back off its right end onto the left end of the one before.
    let hebrew = map.at("main.fol", text.find('ש').unwrap()).unwrap();
    let rtl = line_of(hebrew);
    let (left_end, _, on) = ends(rtl);
    assert!(map.stop(on[0]).unwrap().rtl);
    let next = line_of(on.last().unwrap() + 1);
    let (_, right_end, _) = ends(next);
    assert_eq!(map.left(left_end), Some(right_end));
    assert_eq!(line_of(map.right(right_end).unwrap()), rtl);
}

#[test]
fn an_inline_formula_is_one_step_on_its_line() {
    let text = "Energy $E = m c^2 + sqrt(x)$ is kept.\n";
    let world = world(SHEET, text);
    let (map, _) = map(&world);
    let (open, close) = (text.find('$').unwrap(), text.rfind('$').unwrap() + 1);

    // A stop each side of the formula, none inside it, all on one line
    // although the radical stands raised.
    let before = map.at("main.fol", open).unwrap();
    let after = map.at("main.fol", close).unwrap();
    assert!(
        map.stops()
            .iter()
            .all(|s| s.offset <= open || s.offset >= close)
    );
    assert!(
        map.stops()
            .iter()
            .all(|s| s.line == map.stop(0).unwrap().line)
    );
    assert!(map.stop(after).unwrap().x > map.stop(before).unwrap().x + Abs::pt(30.0));

    // One key press passes over it, either way.
    assert_eq!(map.next(before), Some(after));
    assert_eq!(map.right(before), Some(after));
    assert_eq!(map.left(after), Some(before));

    // A selection over it is one rectangle, from before the formula to
    // after it; one over a symbol inside it covers that symbol alone.
    let area = map.selection("main.fol", open..close);
    assert_eq!(area.len(), 1, "{area:?}");
    let rect = area[0].rect;
    assert!((rect.origin.x - map.stop(before).unwrap().x).to_pt().abs() < 0.01);
    let whole = map.selection("main.fol", 0..text.len());
    assert_eq!(whole.len(), 1, "{whole:?}");
    let symbol = map.selection("main.fol", open + 1..open + 2);
    assert_eq!(symbol.len(), 1, "{symbol:?}");
    assert!(symbol[0].rect.size.width < rect.size.width / 4.0);
}

#[test]
fn an_escape_is_selected_with_the_text_around_it() {
    let text = "One \\* two.\n";
    let world = world(SHEET, text);
    let (map, _) = map(&world);
    let area = map.selection("main.fol", 0..text.len() - 1);
    assert_eq!(area.len(), 1, "{area:?}");
}

#[test]
fn empty_table_cells_take_a_caret_stop() {
    let text = "#grid(column-tracks: 2)[\n  | a |  |\n  | b | c |\n]\n";
    let world = world(SHEET, text);
    let (map, _) = map(&world);
    // The empty cell's Markup sits after the second pipe; its stop is one
    // space in, where typed text goes.
    let second_pipe = text.find("a |").unwrap() + 2;
    let stop = map.at("main.fol", second_pipe + 2);
    let stop = map
        .caret(stop.expect("an empty cell has a caret stop"))
        .unwrap();
    let a = map
        .caret(map.at("main.fol", text.find("| a").unwrap() + 2).unwrap())
        .unwrap();
    assert_eq!(stop.page, a.page);
    assert!(
        stop.pos.x > a.pos.x,
        "the empty cell's caret stands right of the first cell"
    );
    assert!(
        (stop.pos.y - a.pos.y).to_pt().abs() < 2.0,
        "on the first row's line"
    );
}

#[test]
fn table_cells_say_where_they_are_written() {
    let text = "#grid(column-tracks: 2)[\n  | a |  |\n  | #cell(colspan: 2)[b] |\n  #cell[] #cell[c]\n  #for i in range(2) [\n    | d ||\n  ]\n]\n";
    let world = world(SHEET, text);
    let (map, _) = map(&world);
    let json = map.to_json();
    let mut places: Vec<_> = json["places"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            let at = |key: &str| usize::try_from(p[key].as_u64().unwrap()).unwrap();
            assert_eq!(json["paths"][at("file")], "main.fol");
            assert_eq!((at("page"), at("grid")), (0, text.find("grid").unwrap()));
            (at("start"), &text[at("start")..at("end")])
        })
        .collect();
    places.sort_unstable();
    let texts: Vec<_> = places.into_iter().map(|(_, text)| text).collect();
    // A row in a loop once, and a cell of one call as the call's.
    let whole = " #cell(colspan: 2)[b] ";
    let texts: Vec<_> = texts.into_iter().filter(|&t| t != whole).collect();
    assert_eq!(texts, [" a ", "  ", "b", "", "c", " d ", ""]);
}

#[test]
fn an_empty_cell_call_takes_a_caret_stop_inside_its_brackets() {
    let text = "#grid(column-tracks: 2)[\n  | a | #cell[] |\n]\n";
    let world = world(SHEET, text);
    let (map, _) = map(&world);
    let inside = text.find("[]").unwrap() + 1;
    let stop = map
        .at("main.fol", inside)
        .expect("an empty #cell[] has a caret stop");
    let stop = map.caret(stop).unwrap();
    let a = map
        .caret(map.at("main.fol", text.find("| a").unwrap() + 2).unwrap())
        .unwrap();
    assert!(stop.pos.x > a.pos.x);
}

#[test]
fn an_empty_cell_takes_clicks_across_its_box_and_one_stop() {
    let text = "#grid(column-tracks: (1fr, 1fr, 1fr))[\n  | a |  | b |\n]\n";
    let world = world(SHEET, text);
    let (map, _) = map(&world);
    let empty = text.find("a |").unwrap() + 4;
    let stops: Vec<_> = map
        .stops()
        .iter()
        .filter(|s| map.path(s) == Some("main.fol") && s.offset == empty)
        .collect();
    assert_eq!(stops.len(), 1, "one stop for the empty cell");
    let at = map.at("main.fol", empty).unwrap();
    let a = map
        .caret(map.at("main.fol", text.find("| a").unwrap() + 2).unwrap())
        .unwrap();
    let b = map
        .caret(map.at("main.fol", text.find("| b").unwrap() + 2).unwrap())
        .unwrap();
    // A click just left of `b`'s cell, well inside the empty one.
    let x = b.pos.x - Abs::pt(8.0);
    let hit = map.hit(a.page, Point::new(x, a.pos.y + a.height / 2.0));
    assert_eq!(hit, Some(at));
    // A click in `a`'s cell, right of its text, stays in that cell.
    let empty_x = map.caret(at).unwrap().pos.x;
    let x = empty_x - Abs::pt(12.0);
    let hit = map
        .hit(a.page, Point::new(x, a.pos.y + a.height / 2.0))
        .unwrap();
    assert_eq!(map.stop(hit).unwrap().offset, text.find("| a").unwrap() + 3);
}

#[test]
fn a_function_named_cell_outside_a_grid_takes_no_stop() {
    let text = "#let cell(x) = box(width: 2em, x)\nSome #cell[] text.\n";
    let world = world(SHEET, text);
    let (map, _) = map(&world);
    assert!(map.at("main.fol", text.find("[]").unwrap() + 1).is_none());
}

#[test]
fn empty_cells_in_loops_and_variant_blocks_take_stops() {
    let manifest = format!("{MANIFEST}\n[variants.exam]\ntargets = [\"pdf\"]\n");
    let text = "#grid(column-tracks: (1fr, 1fr))[\n  #for i in range(3) [\n    | #i |  |\n  ]\n  #in-variant(\"exam\")[\n    | x | #cell[] |\n  ]\n]\n";
    let mut world = World::new(&manifest).unwrap();
    world.set_source("main.fsty", SHEET).unwrap();
    world.set_source("main.fol", text).unwrap();
    let pages = folio::pages(
        &world,
        Target::Pdf,
        Some(&folio::Name::new("exam").unwrap()),
    )
    .unwrap()
    .unwrap();
    let fragments: Vec<_> = pages.pages.iter().map(|p| &p.fragment).collect();
    let map = CaretMap::new(&world, &fragments);
    let empty = text.find("#i |").unwrap() + 5;
    let rows = map
        .stops()
        .iter()
        .filter(|s| map.path(s) == Some("main.fol") && s.offset == empty)
        .count();
    assert_eq!(rows, 3, "a stop in each row the loop makes");
    assert!(map.at("main.fol", text.find("[]").unwrap() + 1).is_some());
}

#[test]
fn a_click_low_in_an_empty_cell_beside_a_tall_one_finds_it() {
    let text = "#grid(column-tracks: (1fr, 1fr))[\n  | force mass wave field office force mass wave field office force mass wave |  |\n]\n";
    let world = world(SHEET, text);
    let (map, _) = map(&world);
    let empty = text.find("wave |").unwrap() + 7;
    let at = map.at("main.fol", empty).unwrap();
    let caret = map.caret(at).unwrap();
    let last = map
        .caret(map.at("main.fol", text.find("wave |").unwrap()).unwrap())
        .unwrap();
    assert!(
        last.pos.y > caret.pos.y + Abs::pt(10.0),
        "the left cell wraps"
    );
    let hit = map.hit(
        caret.page,
        Point::new(caret.pos.x + Abs::pt(20.0), last.pos.y + last.height / 2.0),
    );
    assert_eq!(hit, Some(at));
}

#[test]
fn a_click_beside_empty_cells_finds_the_nearest() {
    let text = "= Table\n\n#grid(column-tracks: (1fr, 1fr))[\n  |  |  |\n]\n";
    let world = world(SHEET, text);
    let (map, _) = map(&world);
    let row = text.find("|  |  |").unwrap();
    let first = map.caret(map.at("main.fol", row + 2).unwrap()).unwrap();
    let second = map.at("main.fol", row + 5).unwrap();
    let caret = map.caret(second).unwrap();
    // Below the table, under the second cell.
    let below = Point::new(caret.pos.x + Abs::pt(10.0), caret.pos.y + Abs::pt(40.0));
    assert_eq!(map.hit(caret.page, below), Some(second));
    assert!(caret.pos.x > first.pos.x);
}
