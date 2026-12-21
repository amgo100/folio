//! `slide-area` (SPEC §11.3, D-1640-1, D-1640-2): the blocks of a slide in
//! the named areas of its layout.

use folio::{Abs, Fragment, FragmentItem, Pages, Point, Target, World};

/// Slides of 400pt by 300pt, whose layout has a `kicker` above its title and
/// a `timer` beside its body.
const DECK: &str = "doc { font: \"Source Serif 4\"; font-size: 10pt; }\n\
     slide-master \"M\" { slide-size: 400pt 300pt; }\n\
     slide-layout \"L\" {\n\
       kicker: area(5%, 2%, 40%, 9%);\n\
       title: area(5%, 12%, 90%, 10%);\n\
       body: area(5%, 25%, 60%, 65%);\n\
       timer: area(70%, 30%, 25%, 40%);\n\
     }\n\
     heading { slide-role: title; space-before: 0pt; space-after: 6pt; font-size: 10pt; }\n\
     paragraph { space-before: 0pt; space-after: 0pt; }\n\
     note { space-before: 0pt; space-after: 0pt; padding: 0pt; font-style: normal; }\n\
     .kicker { slide-area: kicker; }\n\
     .timer { slide-area: timer; }\n";

const SLIDE: &str = "#slide[\n  = Title\n\n  #note(class: \"timer\")[Minutes]\n\n  First\n\n  \
                     #note(class: \"kicker\")[Unit]\n\n  Second\n]\n";

/// The element the areas hold.
const NOTE: &str = "#element note() {\n  kind: block\n  body: blocks\n}\n\n";

fn world(style: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n";
    let mut world = World::new(manifest).unwrap();
    world.set_source("styles/main.fsty", style).unwrap();
    world
        .set_source("main.fol", &format!("{NOTE}{text}"))
        .unwrap();
    world
}

fn pages(world: &World) -> Pages {
    let found = folio::compile(world, Target::Pdf, None).unwrap();
    assert!(found.output.is_some(), "{:#?}", found.diagnostics);
    folio::deck_pages(world, Target::Pdf, None)
        .unwrap()
        .unwrap()
}

/// The messages of a build of `text` in `style`.
fn messages(style: &str, text: &str) -> Vec<String> {
    folio::check(&world(style, text), Target::Pdf, None)
        .unwrap()
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        .collect()
}

/// Where the first run that shows `word` on a page starts, by its baseline,
/// if one does.
fn found(pages: &Pages, page: usize, word: &str) -> Option<(f64, f64)> {
    fn walk(fragment: &Fragment, at: Point, word: &str) -> Option<Point> {
        fragment.items.iter().find_map(|(pos, item)| {
            let at = Point::new(at.x + pos.x, at.y + pos.y);
            match item {
                FragmentItem::Group(group) => walk(group, at, word),
                FragmentItem::Text(run) if run.text.contains(word) => Some(at),
                _ => None,
            }
        })
    }
    let page = &pages.pages[page].fragment;
    walk(page, Point::new(Abs::zero(), Abs::zero()), word).map(|p| (p.x.to_pt(), p.y.to_pt()))
}

#[track_caller]
fn at(pages: &Pages, page: usize, word: &str) -> (f64, f64) {
    found(pages, page, word).unwrap_or_else(|| panic!("page {page} does not show {word:?}"))
}

/// Whether the baseline of a first line of 10pt text stands at the top of
/// an area that starts at (`x`, `y`).
#[track_caller]
fn assert_starts((found_x, found_y): (f64, f64), (x, y): (f64, f64)) {
    assert!((found_x - x).abs() < 1e-6, "{found_x} is not {x}");
    let below = found_y - y;
    assert!(below > 5.0 && below < 15.0, "{found_y} is not below {y}");
}

#[test]
fn blocks_stand_in_the_areas_they_name() {
    let pages = pages(&world(DECK, SLIDE));
    assert_eq!(pages.pages.len(), 1);
    assert_starts(at(&pages, 0, "Unit"), (20.0, 6.0));
    assert_starts(at(&pages, 0, "Title"), (20.0, 36.0));
    assert_starts(at(&pages, 0, "First"), (20.0, 75.0));
    assert_starts(at(&pages, 0, "Minutes"), (280.0, 90.0));
    // The rest of the content follows itself in the body.
    let (first, second) = (at(&pages, 0, "First"), at(&pages, 0, "Second"));
    assert!(second.1 > first.1 + 8.0 && second.1 < first.1 + 24.0);
}

#[test]
fn text_is_as_wide_as_its_area() {
    let long = "word ".repeat(60);
    let text = format!("#slide[\n  = Title\n\n  #note(class: \"timer\")[{long}]\n]\n");
    let pages = pages(&world(DECK, &text));
    fn right(fragment: &Fragment, x: f64, most: &mut f64) {
        for (pos, item) in &fragment.items {
            let x = x + pos.x.to_pt();
            match item {
                FragmentItem::Group(group) => right(group, x, most),
                FragmentItem::Text(run) if run.text.contains("word") => {
                    let advances = run.glyphs.iter().map(|g| g.x_advance.at(run.size).to_pt());
                    *most = most.max(x + advances.sum::<f64>());
                }
                _ => {}
            }
        }
    }
    let mut most = 0.0;
    right(&pages.pages[0].fragment, 0.0, &mut most);
    assert!(most > 350.0 && most <= 385.0, "{most}");
}

#[test]
fn a_slide_that_names_no_area_keeps_its_places_on_the_same_layout() {
    let plain = "#slide[\n  = Title\n\n  First\n]\n";
    let (with, without) = (pages(&world(DECK, SLIDE)), pages(&world(DECK, plain)));
    assert_eq!(at(&with, 0, "Title"), at(&without, 0, "Title"));
    assert_eq!(at(&with, 0, "First"), at(&without, 0, "First"));
}

#[test]
fn a_layout_of_the_standard_areas_flows_until_a_block_names_one() {
    let deck = "doc { font: \"Source Serif 4\"; font-size: 10pt; }\n\
                slide-master \"M\" { slide-size: 400pt 300pt; }\n\
                slide-layout \"L\" { title: area(5%, 10%, 90%, 10%); \
                body: area(5%, 40%, 40%, 50%); picture: area(50%, 40%, 45%, 50%); }\n\
                heading { slide-role: title; space-before: 0pt; font-size: 10pt; }\n\
                note { space-before: 0pt; padding: 0pt; }\n";
    let text = "#slide[\n  = Title\n\n  First\n\n  #note(class: \"q\")[Seen]\n]\n";
    let flows = pages(&world(deck, text));
    let (title, first) = (at(&flows, 0, "Title"), at(&flows, 0, "First"));
    assert!(first.1 < title.1 + 40.0, "{first:?} follows {title:?}");
    let named = format!("{deck}.q {{ slide-area: picture; }}\n");
    let placed = pages(&world(&named, text));
    assert_starts(at(&placed, 0, "First"), (20.0, 120.0));
    assert_starts(at(&placed, 0, "Seen"), (200.0, 120.0));
    // A picture by its role stands with it.
    let role = format!("{deck}.q {{ slide-role: picture; }}\nparagraph {{ slide-area: body; }}\n");
    let placed = pages(&world(&role, text));
    assert_starts(at(&placed, 0, "Seen"), (200.0, 120.0));
}

#[test]
fn a_layout_without_a_body_flows_the_rest() {
    let deck = DECK.replace("body: area(5%, 25%, 60%, 65%);\n", "");
    let pages = pages(&world(&deck, SLIDE));
    assert_starts(at(&pages, 0, "Minutes"), (280.0, 90.0));
    let (title, first) = (at(&pages, 0, "Title"), at(&pages, 0, "First"));
    assert!(first.1 > title.1 && first.1 < title.1 + 40.0);
}

#[test]
fn each_area_aligns_its_own_content() {
    let plain = pages(&world(DECK, SLIDE));
    let moved = |style: &str| {
        let pages = pages(&world(&format!("{DECK}{style}"), SLIDE));
        ["Unit", "Title", "First", "Minutes"]
            .map(|word| (at(&pages, 0, word).1 - at(&plain, 0, word).1).round())
    };
    // The slide's value applies in every area but the title's.
    let [unit, title, first, minutes] = moved("slide { align-content: center; }\n");
    assert_eq!(title, 0.0);
    assert!(
        unit > 0.0 && first > 60.0 && minutes > 40.0,
        "{unit} {first} {minutes}"
    );
    // The rule of an area sets its own.
    let own = DECK.replace(
        "timer: area(70%, 30%, 25%, 40%);\n",
        "timer: area(70%, 30%, 25%, 40%);\n timer { align-content: center; }\n",
    );
    let pages = pages(&world(&own, SLIDE));
    assert_eq!(at(&pages, 0, "First"), at(&plain, 0, "First"));
    let by_rule = (at(&pages, 0, "Minutes").1 - at(&plain, 0, "Minutes").1).round();
    assert_eq!(by_rule, minutes);
}

#[test]
fn a_rule_of_the_body_wins_over_the_slides_value() {
    // A layout of the standard areas, whose slides flow.
    let deck = "doc { font: \"Source Serif 4\"; font-size: 10pt; }\n\
                slide-master \"M\" { slide-size: 400pt 300pt; }\n\
                heading { slide-role: title; }\nslide { align-content: end; }\n";
    let layout = |rule: &str| {
        format!(
            "{deck}slide-layout \"L\" {{ title: area(5%, 10%, 90%, 10%); \
             body: area(5%, 25%, 90%, 65%); {rule} }}\n"
        )
    };
    let text = "#slide[\n  = Title\n\n  First\n]\n";
    let place = |rule: &str| at(&pages(&world(&layout(rule), text)), 0, "First").1;
    let (end, center) = (place(""), place("body { align-content: center; }"));
    let start = place("body { align-content: start; }");
    assert!(start < center && center < end, "{start} {center} {end}");
}

#[test]
fn every_step_of_an_area_stands_where_the_last_does() {
    let text = "#slide[\n  = Title\n\n  #note(class: \"timer\")[\n    Minutes\n\n    \
                #only(\"2-\")[Seconds]\n  ]\n\n  First\n\n  #only(\"2\")[Second]\n\n  \
                #only(\"2\")[#note(class: \"kicker\")[Unit]]\n]\n";
    let style = format!("{DECK}slide {{ align-content: center; }}\n");
    let pages = pages(&world(&style, text));
    assert_eq!(pages.pages.len(), 2);
    for word in ["Title", "Minutes", "First"] {
        assert_eq!(at(&pages, 0, word), at(&pages, 1, word), "{word}");
    }
    // A step control's block goes to its area, on its steps.
    assert_eq!(found(&pages, 0, "Unit"), None);
    assert_eq!(at(&pages, 1, "Unit").0, 20.0);
    assert!(at(&pages, 1, "Unit").1 < 33.0);
}

#[test]
fn an_edit_in_one_area_keeps_the_others() {
    let mut world = world(DECK, SLIDE);
    let before = pages(&world);
    world
        .set_source(
            "main.fol",
            &format!("{NOTE}{}", SLIDE.replace("Minutes", "Hours")),
        )
        .unwrap();
    let after = pages(&world);
    assert_eq!(at(&after, 0, "Hours"), at(&before, 0, "Minutes"));
    let fresh = pages(&self::world(DECK, &SLIDE.replace("Minutes", "Hours")));
    for word in ["Unit", "Title", "First", "Second", "Hours"] {
        assert_eq!(at(&after, 0, word), at(&fresh, 0, word), "{word}");
    }
}

#[test]
fn an_area_too_small_is_warned_of() {
    let long = "Word ".repeat(80);
    let text = format!("#slide[\n  = Title\n\n  #note(class: \"kicker\")[{long}]\n]\n");
    let found = messages(DECK, &text);
    assert!(
        found
            .iter()
            .any(|m| m.contains("area `kicker` is") && m.contains("taller")),
        "{found:?}"
    );
    assert!(
        messages(DECK, SLIDE).is_empty(),
        "{:?}",
        messages(DECK, SLIDE)
    );
}

#[test]
fn a_name_the_layout_lacks_is_warned_of() {
    let style = format!("{DECK}.timer {{ slide-area: clock; }}\n");
    let found = folio::check(&world(&style, SLIDE), Target::Pdf, None).unwrap();
    let [only] = found.diagnostics.as_slice() else {
        panic!(
            "{:#?}",
            found
                .diagnostics
                .iter()
                .map(|d| &d.message)
                .collect::<Vec<_>>()
        );
    };
    assert_eq!(only.message, "the slide layout `L` has no area `clock`");
    assert!(
        only.hints[0].contains("`kicker`, `title`, `body`, `timer`"),
        "{:?}",
        only.hints
    );
    // It stands in the body, as without `slide-area`.
    let pages = pages(&world(&style, SLIDE));
    assert_eq!(at(&pages, 0, "Minutes").0, 20.0);
}

#[test]
fn misplaced_and_wrong_values_are_reported() {
    let inside = "#slide[\n  #note[\n    #note(class: \"timer\")[Minutes]\n  ]\n]\n";
    assert_eq!(
        messages(DECK, inside),
        ["`slide-area` has no effect inside another element of the slide"]
    );
    let wrong = messages(&format!("{DECK}note {{ slide-area: 3; }}\n"), "Text.\n");
    assert!(
        wrong[0].contains("`slide-area` takes `auto` or the name"),
        "{wrong:?}"
    );
    let rule = |rule: &str| messages(&format!("{DECK}slide-layout \"N\" {{ {rule} }}\n"), SLIDE);
    assert_eq!(
        rule("body: area(5%, 5%, 90%, 90%); body { color: #ff0000; }"),
        ["the rule of a slide layout's area sets `align-content` only"]
    );
    assert_eq!(
        rule("body: area(5%, 5%, 90%, 90%); clock { align-content: end; }"),
        ["the slide layout has no area `clock`, so this rule does nothing"]
    );
}
