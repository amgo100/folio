//! The empty bodies of elements in caret maps (SPEC §12.4, D-2041-1,
//! #2041): a mark scheme's empty answer has a stop in its box, where typing
//! writes the answer, and the answer space of the paper has none.

use std::sync::Arc;

use folio::caret::{Bodies, CaretMap, CaretPages, CaretPlace, CaretRequest};
use folio::{Abs, Fragment, Name, Point, Target, World, span_map};

const MANIFEST: &str = "[components]\nexam = {}\n\n[project]\nentry = \"main.fol\"\n\
    edition = \"2027\"\ncompiler = \"0.0.0\"\nlang = \"en\"\nstyles = [\"main.fsty\"]\n\n\
    [variants.exam]\ntargets = [\"pdf\"]\n\n[variants.markscheme]\ntargets = [\"pdf\"]\n";

fn world(sheet: &str, text: &str) -> World {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("main.fsty", sheet).unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

/// The caret map of a variant, checked against its pages' maps one by one.
fn map(world: &World, variant: &str) -> CaretMap {
    let variant = Name::new(variant).unwrap();
    let variant = Some(&variant);
    let mut checked = folio::check(world, Target::Pdf, variant).unwrap();
    // A narrow column may set its words badly.
    let fits = ["underfull-line", "overfull-line"];
    checked
        .diagnostics
        .retain(|d| d.code.as_ref().is_none_or(|c| !fits.contains(&c.as_ref())));
    assert_eq!(checked.diagnostics, []);
    let pages = folio::pages(world, Target::Pdf, variant).unwrap().unwrap();
    let fragments: Vec<&Fragment> = pages.pages.iter().map(|p| &p.fragment).collect();
    let fonts = folio::fonts(world).unwrap();
    let bodies = Bodies::new(world, Target::Pdf, variant, None, false).unwrap();
    let map = CaretMap::with_bodies(world, &fragments, &fonts, &bodies);
    let index = Arc::new(span_map::Index::new(world, &fragments));
    let kept = Arc::new(pages.pages.iter().map(|p| p.fragment.clone()).collect());
    let one_by_one = CaretPages::new(kept, index, fonts, bodies);
    assert_eq!(one_by_one.to_json(), map.to_json());
    // An editor finds the page of each stop by its offset.
    for stop in map.stops() {
        let at = Some(CaretPlace {
            path: "main.fol".into(),
            offset: stop.offset,
        });
        let first = map.stop(map.at("main.fol", stop.offset).unwrap()).unwrap();
        let request = CaretRequest {
            at,
            ..CaretRequest::default()
        };
        assert_eq!(one_by_one.wanted(&request), [first.page]);
    }
    map
}

/// The offset inside the first `call` of `text`, which ends in `[]`.
fn inside(text: &str, call: &str) -> usize {
    text.find(call).unwrap() + call.len() - 1
}

/// The offsets that the clicks down the page at `x` give, each once.
fn clicks(map: &CaretMap, x: f64, from: f64, to: f64) -> Vec<Option<usize>> {
    let mut found = Vec::new();
    let mut y = from;
    while y <= to {
        let hit = map
            .hit(0, Point::new(Abs::pt(x), Abs::pt(y)))
            .map(|i| map.stop(i).unwrap().offset);
        if found.last() != Some(&hit) {
            found.push(hit);
        }
        y += 0.5;
    }
    found
}

/// A question as the insert menu writes it.
const QUESTION: &str =
    "#question(marks: 1)[Question text. #answer(lines: 2)[]]\n\nAfter the question.\n";

#[test]
fn an_empty_answer_takes_clicks_and_arrow_keys() {
    let world = world("", QUESTION);
    let map = map(&world, "markscheme");
    let answer = inside(QUESTION, "#answer(lines: 2)[]");
    let stop = map.at("main.fol", answer).expect("the answer has a stop");
    let caret = map.caret(stop).unwrap();
    let text_end = QUESTION.find(" #answer").unwrap();
    let end = map.at("main.fol", text_end).unwrap();
    let question = map.caret(end).unwrap();
    // Below the question's text, clear of it.
    assert!(caret.pos.y >= question.pos.y + question.height);
    // Clicks from the question's line down: its text, then the answer, over
    // at least the box's height.
    let x = 300.0;
    let top = question.pos.y.to_pt();
    let hits = clicks(&map, x, top, caret.pos.y.to_pt() + caret.height.to_pt());
    assert_eq!(hits, [Some(text_end), Some(answer)]);
    // The keys: down and right from the end of the question, up again.
    let x = map.stop(end).unwrap().x;
    assert_eq!(map.down(end, x), Some(stop));
    assert_eq!(map.right(end), Some(stop));
    assert_eq!(map.up(stop, x), Some(end));
    assert_eq!(map.left(stop), Some(end));
    assert_eq!(
        map.next(stop),
        map.at("main.fol", QUESTION.find("After").unwrap())
    );
}

#[test]
fn an_answer_with_text_has_the_stops_of_its_text_alone() {
    let text = QUESTION.replace("(lines: 2)[]", "(lines: 2)[Two.]");
    let world = world("", &text);
    let map = map(&world, "markscheme");
    let at = text.find("Two.").unwrap();
    let stops = map.stops();
    assert_eq!(stops.iter().filter(|s| s.offset == at).count(), 1);
    assert_eq!(map.to_json()["spaces"], serde_json::json!([]));
}

#[test]
fn the_answer_space_of_the_paper_has_no_stop_and_takes_no_click() {
    for text in [
        QUESTION.to_owned(),
        QUESTION.replace("(lines: 2)[]", "(lines: 2)[Two.]"),
    ] {
        let world = world("", &text);
        let map = map(&world, "exam");
        let answer = text.find("(lines: 2)[").unwrap() + "(lines: 2)[".len();
        assert_eq!(map.at("main.fol", answer), None);
        let spaces = map.to_json()["spaces"].clone();
        let space: Vec<f64> = serde_json::from_value(spaces[0]["box"].clone()).unwrap();
        assert_eq!(spaces.as_array().unwrap().len(), 1);
        let hits = clicks(&map, 300.0, space[1], space[3]);
        assert_eq!(hits, [None], "nothing in the space is the question's");
        // Beside its text the question still takes clicks.
        let end = text.find(" #answer").unwrap();
        let line = map.caret(map.at("main.fol", end).unwrap()).unwrap();
        let middle = line.pos.y + line.height / 2.0;
        assert_eq!(
            clicks(&map, 300.0, middle.to_pt(), middle.to_pt()),
            [Some(end)]
        );
    }
}

#[test]
fn any_element_with_a_box_has_a_stop_in_its_empty_body() {
    let text = "#element card(title: content) {\n  kind: block\n  body: blocks\n}\n\
                #element bare() {\n  kind: block\n  body: blocks\n}\n\n\
                Before.\n\n#card(title: [Title])[]\n\n#card(title: [Next])[\n]\n\n#bare[]\n\n\
                #question[Two #part(marks: 1)[]]\n\n#question(marks: 1)[]\n";
    let sheet = "card { padding: 8pt; border: 1pt solid #000; template: headed; }\n\
                 render card as headed { header: field(title); body: slot(); }\n";
    let world = world(sheet, text);
    let map = map(&world, "markscheme");
    let stop = |call: &str| map.at("main.fol", inside(text, call));
    // The body of a card with a title starts below the title, which keeps
    // the clicks on its line.
    let card = map.caret(stop("#card(title: [Title])[]").unwrap()).unwrap();
    let title = map
        .at("main.fol", text.find("Title]").unwrap() + 5)
        .unwrap();
    let title_line = map.caret(title).unwrap();
    assert!(card.pos.y > title_line.pos.y);
    assert!(card.height >= Abs::pt(10.0));
    let on_title = Point::new(Abs::pt(400.0), title_line.pos.y + title_line.height / 2.0);
    assert_eq!(map.hit(0, on_title), Some(title));
    assert!(map.at("main.fol", text.find("[\n]").unwrap() + 2).is_some());
    // An element that draws nothing and takes no room has none.
    assert_eq!(stop("#bare[]"), None);
    // A part's and a question's start past their number, level with it.
    let part = map.caret(stop("#part(marks: 1)[]").unwrap()).unwrap();
    let two = map.at("main.fol", text.find("Two").unwrap()).unwrap();
    assert!(part.pos.x > map.caret(two).unwrap().pos.x);
    assert!(stop("#question(marks: 1)[]").is_some());
}

#[test]
fn a_reparse_and_an_edit_elsewhere_keep_the_stop() {
    let mut world = world("", QUESTION);
    map(&world, "markscheme");
    let text = QUESTION.replace("Question text.", "Why?");
    world.set_source("main.fol", &text).unwrap();
    let map = map(&world, "markscheme");
    assert!(
        map.at("main.fol", inside(&text, "#answer(lines: 2)[]"))
            .is_some()
    );
}

#[test]
fn a_block_of_a_template_that_keeps_its_space_takes_no_click() {
    let sheet = "answer { template: boxed; }\nrender answer as boxed { body: box(slot()); }\n\
                 answer > box { display: space; space-height: 3cm; }\n";
    for text in [
        QUESTION.to_owned(),
        QUESTION.replace("(lines: 2)[]", "(lines: 2)[Two.]"),
    ] {
        let world = world(sheet, &text);
        let map = map(&world, "markscheme");
        let spaces = map.to_json()["spaces"].clone();
        let space: Vec<f64> = serde_json::from_value(spaces[0]["box"].clone()).unwrap();
        assert!(space[3] - space[1] > 80.0);
        assert_eq!(clicks(&map, 300.0, space[1] + 1.0, space[3] - 1.0), [None]);
        let answer = text.find("(lines: 2)[").unwrap() + "(lines: 2)[".len();
        assert_eq!(map.at("main.fol", answer), None);
    }
}

#[test]
fn a_part_left_out_beside_the_body_leaves_its_stop() {
    let text = "Before.\n\n#figure(caption: [Title])[]\n";
    let at = inside(text, "#figure(caption: [Title])[]");
    for sheet in ["", "figure > caption { display: hidden; }\n"] {
        let sheet = format!("figure {{ padding: 8pt; }}\n{sheet}");
        let world = world(&sheet, text);
        assert!(map(&world, "markscheme").at("main.fol", at).is_some());
    }
}

#[test]
fn a_body_that_shows_no_text_has_no_stop() {
    let text = "#element tag(title: content) {\n  kind: block\n  body: blocks\n}\n\n\
                Before.\n\n#tag(title: [Title])[]\n\n#draw(alt: \"Nothing\")[]\n";
    let sheet = "tag { padding: 8pt; template: titled; }\n\
                 draw { width: 3cm; }\n\
                 render tag as titled { body: box(field(title)); }\n";
    let world = world(sheet, text);
    let map = map(&world, "markscheme");
    assert_eq!(
        map.at("main.fol", inside(text, "#tag(title: [Title])[]")),
        None
    );
    assert_eq!(
        map.at("main.fol", inside(text, "#draw(alt: \"Nothing\")[]")),
        None
    );
}

#[test]
fn a_space_or_a_line_typed_first_keeps_the_caret_in_the_body() {
    for blank in [" ", "\n\n", "\n  "] {
        let text = QUESTION.replace("(lines: 2)[]", &format!("(lines: 2)[{blank}]"));
        let world = world("", &text);
        let map = map(&world, "markscheme");
        let end = text.find("(lines: 2)[").unwrap() + "(lines: 2)[".len() + blank.len();
        assert!(map.at("main.fol", end).is_some(), "{blank:?}");
    }
}

#[test]
fn a_click_low_in_a_cell_is_its_empty_answers() {
    let text = "#grid[\n  #cell[One. \\ Two. \\ Three. \\ Four. \\ Five.]\n  \
                #cell[#answer(lines: 2)[]]\n]\n";
    let world = world("grid { column-tracks: 1fr 1fr; }\n", text);
    let map = map(&world, "markscheme");
    let answer = inside(text, "#answer(lines: 2)[]");
    let five = map.at("main.fol", text.find("Five").unwrap()).unwrap();
    let five = map.caret(five).unwrap();
    let y = five.pos.y + five.height / 2.0;
    let own = map.caret(map.at("main.fol", answer).unwrap()).unwrap();
    assert!(own.pos.y + own.height < y);
    let hit = |x: Abs| {
        map.stop(map.hit(0, Point::new(x, y)).unwrap())
            .unwrap()
            .offset
    };
    assert_eq!(hit(own.pos.x + Abs::pt(60.0)), answer);
    // The cell with text beside it keeps its clicks.
    let last = text.find("Five.").unwrap() + "Five.".len();
    assert_eq!(hit(own.pos.x - Abs::pt(60.0)), last);
}

#[test]
fn the_brackets_that_are_the_body_take_the_text() {
    for (call, body) in [
        ("#figure[][]", "#figure[]"),
        ("#figure[][Caption.]", "#figure[]"),
        (
            "#figure(caption: [Caption.])[]",
            "#figure(caption: [Caption.])[]",
        ),
    ] {
        let text = format!("Before.\n\n{call}\n");
        let world = world("figure { padding: 8pt; }\n", &text);
        let map = map(&world, "markscheme");
        let stops: Vec<usize> = map.stops().iter().map(|s| s.offset).collect();
        assert!(stops.contains(&inside(&text, body)), "{call}: {stops:?}");
        if call == "#figure[][]" {
            assert!(
                !stops.contains(&(text.len() - 2)),
                "the caption is not the body"
            );
        }
    }
}

#[test]
fn a_word_wider_than_its_cell_keeps_its_clicks_above_an_empty_answer() {
    let text = "#grid[\n  #cell[One.] #cell[Electromagnetically #answer(lines: 2)[]]\n]\n";
    let world = world(
        "grid { column-tracks: 1fr 1.5cm; }\ncell { hyphenate: false; }\n",
        text,
    );
    let map = map(&world, "markscheme");
    let start = text.find("Electro").unwrap();
    let word = map.caret(map.at("main.fol", start).unwrap()).unwrap();
    let on = Point::new(word.pos.x + Abs::pt(3.0), word.pos.y + word.height / 2.0);
    let hit = map.stop(map.hit(0, on).unwrap()).unwrap().offset;
    assert!((start..start + 3).contains(&hit), "{hit}");
}
