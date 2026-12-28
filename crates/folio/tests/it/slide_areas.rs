//! `slide-area` (SPEC §11.3, D-1640-1, D-1640-2): the blocks of a slide in
//! the named areas of its layout.

use folio::{Abs, Fragment, FragmentItem, Pages, Point, Target, World};

use folio_component::PathItem;

use super::support::manifest;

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
    let manifest = manifest!("lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n");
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

/// Slides of 400pt by 300pt on a layout with a picture area at 200–380pt
/// across and 120–270pt down, beside the text.
const PICTURE: &str = "doc { font: \"Source Serif 4\"; font-size: 10pt; }\n\
     slide-master \"M\" { slide-size: 400pt 300pt; }\n\
     slide-layout \"L\" { title: area(5%, 10%, 90%, 10%); \
     body: area(5%, 40%, 40%, 50%); picture: area(50%, 40%, 45%, 50%); }\n\
     heading { slide-role: title; space-before: 0pt; font-size: 10pt; }\n\
     note { space-before: 0pt; padding: 0pt; }\n\
     figure { slide-role: picture; }\n";

#[test]
fn a_layout_of_a_title_and_a_body_flows_until_a_block_names_one() {
    let deck = PICTURE.replace(" picture: area(50%, 40%, 45%, 50%);", "");
    let text = "#slide[\n  = Title\n\n  First\n]\n";
    let flows = pages(&world(&deck, text));
    let (title, first) = (at(&flows, 0, "Title"), at(&flows, 0, "First"));
    assert!(first.1 < title.1 + 40.0, "{first:?} follows {title:?}");
    let named = format!("{deck}paragraph {{ slide-area: body; }}\n");
    let placed = pages(&world(&named, text));
    assert_starts(at(&placed, 0, "First"), (20.0, 120.0));
}

/// A picture stands in the area `picture` of its layout beside the text,
/// and a slide without one has its text where the others do (D-2227-1).
#[test]
fn a_picture_stands_beside_the_text() {
    let text = "#slide[\n  = Title\n\n  First\n\n  #note(class: \"q\")[Seen]\n]\n";
    let role = format!("{PICTURE}.q {{ slide-role: picture; }}\n");
    let placed = pages(&world(&role, text));
    assert_eq!(placed.pages.len(), 1);
    assert_starts(at(&placed, 0, "First"), (20.0, 120.0));
    assert_starts(at(&placed, 0, "Seen"), (200.0, 120.0));
    let without = pages(&world(PICTURE, "#slide[\n  = Title\n\n  First\n]\n"));
    assert_eq!(at(&without, 0, "First"), at(&placed, 0, "First"));
    // Live places it alike.
    let live = folio::deck_pages(&world(&role, text), Target::Live, None);
    let live = live.unwrap().unwrap();
    assert_eq!(at(&live, 0, "Seen"), at(&placed, 0, "Seen"));
}

/// The boxes of the images of a page: left, top, width and height.
fn images(pages: &Pages, page: usize) -> Vec<[f64; 4]> {
    fn walk(fragment: &Fragment, (x, y): (f64, f64), out: &mut Vec<[f64; 4]>) {
        for (pos, item) in &fragment.items {
            let at = (x + pos.x.to_pt(), y + pos.y.to_pt());
            match item {
                FragmentItem::Group(group) => walk(group, at, out),
                FragmentItem::Image(image) => {
                    let size = image.size;
                    out.push([at.0, at.1, size.width.to_pt(), size.height.to_pt()]);
                }
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(&pages.pages[page].fragment, (0.0, 0.0), &mut out);
    out
}

/// A world of `text` in [`PICTURE`] and `style`, with an image of 300 × 600pt.
fn pictured(style: &str, text: &str) -> World {
    let mut world = world(&format!("{PICTURE}{style}"), text);
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="800"><rect width="400" height="800"/></svg>"##;
    world.set_file("tall.svg", svg.as_bytes().to_vec()).unwrap();
    world
}

/// The messages of a PDF build of `world` about content that does not fit.
fn overflows(world: &World) -> usize {
    let found = folio::check(world, Target::Pdf, None).unwrap().diagnostics;
    let code = Some("page-overflow");
    found.iter().filter(|d| d.code.as_deref() == code).count()
}

/// A picture taller than its area is made smaller, in proportion, so that it
/// and its caption fit, whatever its `width`; several share the area.
#[test]
fn a_tall_picture_fits_its_area_with_its_caption() {
    let figure = "#figure[#image(\"tall.svg\", alt: \"A\")][Seen]";
    for style in ["", "image { width: 100%; }\n", "image { width: 150pt; }\n"] {
        for count in [1, 2] {
            let figures = [figure].repeat(count).join("\n\n  ");
            let world = pictured(
                style,
                &format!("#slide[\n  = Title\n\n  First\n\n  {figures}\n]\n"),
            );
            let pages = pages(&world);
            assert_eq!((pages.pages.len(), overflows(&world)), (1, 0), "{style}");
            let images = images(&pages, 0);
            assert_eq!(images.len(), count);
            for [x, y, width, height] in &images {
                assert!((height / width - 2.0).abs() < 1e-6, "{images:?}");
                assert!(*x >= 200.0 && x + width <= 380.0, "{images:?}");
                assert!(*y >= 119.9 && y + height <= 270.0, "{images:?}");
            }
            // It takes all the room its caption leaves.
            let (_, seen) = at(&pages, 0, "Seen");
            assert!(seen > images[0][1] + images[0][3] && seen < 270.0);
            if count == 1 {
                assert!(seen > 260.0, "{seen} {images:?}");
            }
        }
    }
    // One that fits keeps its size.
    let world = pictured(
        "image { width: 40pt; }\n",
        &format!("#slide[\n  {figure}\n]\n"),
    );
    assert_eq!(images(&pages(&world), 0)[0][2], 40.0);
}

/// The labels of a drawing keep their size as it gets smaller, so it takes
/// more than one try to find its width.
#[test]
fn a_drawing_with_labels_fits_its_area() {
    let text = "#slide[\n  = Title\n\n  #figure[#draw(width: 100%, alt: \"A\")[\n\
                #path((0, 0), (4, 0), (4, 8), (0, 8), (0, 0))\n\
                #arrow((0, 0), (4, 0), label: $a/b$)\n\
                #arrow((4, 8), (0, 8), label: $c/d$)\n]][Seen]\n]\n";
    let world = pictured(
        "draw { width: 100%; }\n",
        &text.replace("width: 100%, ", ""),
    );
    let (_, seen) = at(&pages(&world), 0, "Seen");
    assert_eq!(overflows(&world), 0);
    assert!(seen > 250.0 && seen < 270.0, "{seen}");
}

/// Where a caption leaves a picture less than a quarter of the area, it keeps
/// its size, and the area is reported.
#[test]
fn a_picture_is_not_made_tiny() {
    let words = "words ".repeat(400);
    let text = format!("#slide[\n  #figure[#image(\"tall.svg\", alt: \"A\")][{words}]\n]\n");
    let world = pictured("", &text);
    assert_eq!(overflows(&world), 1);
    assert_eq!(images(&pages(&world), 0)[0][2], 180.0);
}

/// A picture that a step brings in, one written in the text and an image
/// alone in its paragraph stand in the picture's area too; an image among
/// words stays there.
#[test]
fn pictures_find_their_area_wherever_they_are_written() {
    let image = "#image(\"tall.svg\", alt: \"A\")";
    let figure = format!("#figure[{image}][Seen]");
    let left = |body: &str, page: usize| {
        let text = format!("#slide[\n  = Title\n\n  {body}\n]\n");
        let world = pictured("image { slide-role: picture; }\n", &text);
        let pages = pages(&world);
        assert_starts(at(&pages, page, "First"), (20.0, 120.0));
        let found = images(&pages, page);
        assert_eq!(found.len(), 1, "{body}");
        found[0][0]
    };
    assert!(left(&format!("First\n\n  #uncover(\"2-\")[{figure}]"), 1) >= 200.0);
    assert!(left(&format!("First\n  {figure}\n  and more"), 0) >= 200.0);
    assert!(left(&format!("First\n\n  {image}"), 0) >= 200.0);
    let small = image.replace("alt", "width: 5pt, alt");
    assert!(left(&format!("First {small} word"), 0) < 100.0);
}

/// On a layout of a title and a picture alone, they stand in their areas; a
/// slide with text, which has none, flows, so that nothing lies over it.
#[test]
fn text_without_an_area_flows_with_the_picture() {
    let deck = "slide-layout \"L\" { title: area(5%, 80%, 90%, 10%); \
                picture: area(50%, 10%, 45%, 50%); }\n\
                slide { slide-layout: \"L\"; }\n";
    let slide = |more: &str| {
        let text = format!(
            "#slide[\n  = Title\n\n  #figure[#image(\"tall.svg\", alt: \"A\", \
             width: 20pt)][Seen]\n{more}]\n"
        );
        pages(&pictured(deck, &text))
    };
    let alone = slide("");
    assert_starts(at(&alone, 0, "Title"), (20.0, 240.0));
    assert!(at(&alone, 0, "Seen").1 < 180.0);
    let text = slide("\n  First\n");
    let (title, seen) = (at(&text, 0, "Title"), at(&text, 0, "Seen"));
    let first = at(&text, 0, "First");
    assert!(
        title.1 < seen.1 && seen.1 < first.1,
        "{title:?} {seen:?} {first:?}"
    );
}

/// A picture and its caption stay clear of the slide's footnotes, on a
/// baseline grid, in a frame as wide as they are, and with the same place on
/// a slide set in columns.
#[test]
fn a_tall_picture_leaves_room_for_what_is_around_it() {
    let figure = "#figure[#image(\"tall.svg\", alt: \"A\")][Seen]";
    let slide = |style: &str, body: &str| {
        let world = pictured(style, &format!("#slide[\n  = Title\n\n  {body}\n]\n"));
        let pages = pages(&world);
        assert_eq!((pages.pages.len(), overflows(&world)), (1, 0), "{style}");
        let images = images(&pages, 0);
        assert_eq!(images.len(), 1, "{style} {body}");
        (images[0], pages)
    };
    let (plain, _) = slide("", &format!("First\n\n  {figure}"));
    let noted = format!("First#footnote[Source]\n\n  {figure}");
    let (image, noted) = slide("", &noted);
    assert!(image[3] < plain[3]);
    assert!(at(&noted, 0, "Seen").1 < at(&noted, 0, "Source").1 - 8.0);
    let grid = "slide-master \"M\" { slide-size: 400pt 300pt; baseline-grid: 13pt; }\n";
    let (image, _) = slide(grid, &format!("First\n\n  {figure}"));
    assert!(image[3] > plain[3] - 40.0, "{image:?} {plain:?}");
    // The frame's width is the picture's.
    let frame = "figure { width: fit-content; border: 1pt solid; }\n";
    let (image, framed) = slide(frame, &format!("First\n\n  {figure}"));
    assert!(image[3] > plain[3] - 20.0, "{image:?} {plain:?}");
    let lines = verticals(&framed, 0);
    let [left, right] = lines[..] else {
        panic!("{lines:?}")
    };
    assert!((right - left - image[2]).abs() < 4.0, "{lines:?} {image:?}");
    // In the text of a slide in columns, once.
    let columns = "slide { columns: 2; }\n";
    slide(columns, &format!("First\n  {figure}\n  and more"));
}

/// Where the left and right borders of the boxes of a page stand.
fn verticals(pages: &Pages, page: usize) -> Vec<f64> {
    fn walk(fragment: &Fragment, x: f64, out: &mut Vec<f64>) {
        for (pos, item) in &fragment.items {
            let x = x + pos.x.to_pt();
            match item {
                FragmentItem::Group(group) => walk(group, x, out),
                FragmentItem::Shape { shape, .. } => {
                    let points: Vec<Point> = (shape.path.0.iter())
                        .filter_map(|step| match step {
                            PathItem::MoveTo(p) | PathItem::LineTo(p) => Some(*p),
                            _ => None,
                        })
                        .collect();
                    let span = |of: fn(&Point) -> Abs| {
                        let all = points.iter().map(|p| of(p).to_pt());
                        let least = all.clone().fold(f64::INFINITY, f64::min);
                        (least, all.fold(f64::NEG_INFINITY, f64::max) - least)
                    };
                    let (left, width) = span(|p| p.x);
                    if width < 2.0 && span(|p| p.y).1 > 20.0 {
                        out.push(x + left);
                    }
                }
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(&pages.pages[page].fragment, 0.0, &mut out);
    out.sort_by(f64::total_cmp);
    out
}

/// Without a `body` and a `picture` area a picture follows the title, and
/// text in a step control keeps a slide of a title and a picture flowing,
/// also where it names an area the layout lacks.
#[test]
fn a_title_keeps_clear_of_what_has_no_area() {
    let clock = "slide-layout \"L\" { title: area(5%, 5%, 65%, 15%); \
                 timer: area(75%, 5%, 20%, 80%); }\nslide { slide-layout: \"L\"; }\n";
    let figure = "#figure[#image(\"tall.svg\", alt: \"A\", width: 20pt)][Seen]";
    let world = pictured(clock, &format!("#slide[\n  = Title\n\n  {figure}\n]\n"));
    let placed = pages(&world);
    assert!(images(&placed, 0)[0][1] > at(&placed, 0, "Title").1);
    let two = "slide-layout \"L\" { title: area(5%, 5%, 90%, 15%); \
               picture: area(5%, 25%, 90%, 65%); }\nslide { slide-layout: \"L\"; }\n\
               .q { slide-area: aside; }\n";
    let text = format!(
        "#slide[\n  = Title\n\n  {figure}\n\n  \
         #uncover(\"1-\")[#note(class: \"q\")[Text]]\n]\n"
    );
    let placed = pages(&pictured(two, &text));
    assert!(at(&placed, 0, "Text").1 > at(&placed, 0, "Seen").1);
    // A picture inside two controls still has the area.
    let text = format!("#slide[\n  = Title\n\n  #uncover(\"1-\")[#only(\"1-\")[{figure}]]\n]\n");
    let placed = pages(&pictured(two, &text));
    assert!((images(&placed, 0)[0][1] - 75.0).abs() < 1.0);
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
fn a_step_control_whose_content_is_in_another_area_takes_no_room() {
    let style = format!("{DECK}slide {{ align-content: center; }}\n");
    let text = |more: &str| format!("#slide[\n  = Title\n\n  First\n\n  Second\n{more}]\n");
    let alone = pages(&world(&style, &text("")));
    let control = "\n  #only(\"1-\")[#note(class: \"kicker\")[Unit]]\n";
    let with = pages(&world(&style, &text(control)));
    assert_eq!(with.pages.len(), 1);
    assert!(found(&with, 0, "Unit").is_some());
    for word in ["Title", "First", "Second"] {
        assert_eq!(at(&with, 0, word), at(&alone, 0, word), "{word}");
    }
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

/// A slide with the note in `timer` and `more` after its title.
fn slide(more: &str) -> String {
    format!("#slide[\n  = Title\n\n  #note(class: \"timer\")[Minutes]\n\n{more}\n]\n")
}

#[test]
fn an_area_leaves_the_footnotes_their_room() {
    let style = DECK.replace("60%, 65%)", "60%, 75%)") + "slide { align-content: end; }\n";
    let text = slide("  First#footnote[Below]");
    let pages = pages(&world(&style, &text));
    let (first, below) = (at(&pages, 0, "First"), at(&pages, 0, "Below"));
    assert!(first.1 + 5.0 < below.1, "{first:?} runs into {below:?}");
}

#[test]
fn an_area_empty_at_the_last_step_does_not_place_the_steps_before() {
    let style = DECK.replace(
        "timer: area(70%, 30%, 25%, 40%);",
        "timer: area(70%, 30%, 25%, 40%); timer { align-content: center; }",
    );
    let text = "#slide[\n  = Title\n\n  #only(\"1\")[#note(class: \"timer\")[Minutes]]\n\n  \
                First\n\n  #only(\"2\")[Later]\n]\n";
    let steps = pages(&world(&style, text));
    let whole = pages(&world(&style, SLIDE));
    assert_eq!(at(&steps, 0, "Minutes").1, at(&whole, 0, "Minutes").1);
}

#[test]
fn a_margin_figure_stays_out_of_the_areas() {
    let style = format!("{DECK}.side {{ placement: margin; }}\n");
    let text = slide("  First\n\n  #figure(class: \"side\")[Aside]");
    // A slide has no margin column, which is said rather than passed over.
    let found = messages(&style, &text);
    assert!(
        found.iter().any(|m| m.contains("margin")),
        "nothing about the margin in {found:#?}"
    );
}

#[test]
fn only_the_slides_title_stands_in_the_title_area() {
    let pages = pages(&world(DECK, &slide("  First\n\n  == Example\n\n  Second")));
    assert_starts(at(&pages, 0, "Title"), (20.0, 36.0));
    let ys = ["First", "Example", "Second"].map(|word| at(&pages, 0, word).1);
    assert!(ys.is_sorted(), "{ys:?}");
    assert!(ys[0] > 75.0);
}

#[test]
fn a_section_that_names_an_area_stands_in_it() {
    let style = format!("{DECK}section.aside {{ slide-area: timer; }}\n");
    let text = "#slide[\n  = Title\n\n  First\n\n  #section(class: \"aside\")[Hint\n\n  More]\n]\n";
    let pages = pages(&world(&style, text));
    assert_starts(at(&pages, 0, "Hint"), (280.0, 90.0));
    assert!(at(&pages, 0, "More").1 > at(&pages, 0, "Hint").1);
}

#[test]
fn a_boxed_section_keeps_its_box() {
    let style = format!("{DECK}section.boxed {{ padding: 8pt; background: #eeeeee; }}\n");
    let text = slide("  #section(class: \"boxed\")[First]");
    let pages = pages(&world(&style, &text));
    assert_starts(at(&pages, 0, "First"), (28.0, 83.0));
}

#[test]
fn columns_stand_in_the_body_area() {
    let mut world = world(
        &format!("{DECK}slide {{ columns: 2; }}\n"),
        &slide("  First\n\n  Second"),
    );
    world
        .set_manifest(
            "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
             lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n[components]\nmulticol = {}\n",
        )
        .unwrap();
    let pages = pages(&world);
    let (first, second) = (at(&pages, 0, "First"), at(&pages, 0, "Second"));
    assert_starts(first, (20.0, 75.0));
    assert!(
        second.0 > first.0 + 100.0 && second.1 == first.1,
        "{second:?}"
    );
    assert_starts(at(&pages, 0, "Title"), (20.0, 36.0));
    assert_starts(at(&pages, 0, "Minutes"), (280.0, 90.0));
}

/// A table in the columns of the text's area is reported in its column, one
/// in another area in that (D-1955-1): the area is 240pt wide, the timer's
/// 100pt.
#[test]
fn a_table_in_the_columns_of_the_body_area_is_reported_there() {
    let wide = |body: &str, timer: &str| {
        let grid =
            |width: &str| format!("#grid(column-tracks: ({width}, {width}))[\n  | a | b |\n]\n");
        let text = format!(
            "#slide[\n= Title\n\n{}\n#note(class: \"timer\")[\n{}]\n]\n",
            grid(body),
            grid(timer)
        );
        let mut world = world(&format!("{DECK}slide {{ columns: 2; }}\n"), &text);
        world
            .set_manifest(
                "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                 lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n[components]\nmulticol = {}\n",
            )
            .unwrap();
        let found = folio::check(&world, Target::Pdf, None).unwrap();
        (found.diagnostics.iter())
            .filter(|d| d.message.contains("overfull"))
            .count()
    };
    assert_eq!(wide("40pt", "40pt"), 0);
    assert_eq!(wide("70pt", "40pt"), 1);
    assert_eq!(wide("40pt", "70pt"), 1);
}

#[test]
fn the_box_of_a_slide_spans_its_page() {
    fn tallest(fragment: &Fragment) -> f64 {
        fragment
            .items
            .iter()
            .filter_map(|(_, item)| match item {
                FragmentItem::Group(group) => Some(group.size.height.to_pt().max(tallest(group))),
                _ => None,
            })
            .fold(0.0, f64::max)
    }
    let pages = pages(&world(DECK, SLIDE));
    // From the top of `kicker` to the foot of `body`, on a 300pt slide.
    let page = &pages.pages[0].fragment;
    assert!((tallest(page) - 264.0).abs() < 1e-6, "{}", tallest(page));
}

#[test]
fn the_text_of_an_area_stands_on_the_masters_grid() {
    let style = DECK.replace(
        "slide-size: 400pt 300pt;",
        "slide-size: 400pt 300pt; baseline-grid: 16pt;",
    ) + "slide { align-content: center; }\n";
    let pages = pages(&world(&style, SLIDE));
    // The grid starts at the top of the page's body, that of `kicker`.
    for word in ["First", "Second", "Minutes"] {
        let y = at(&pages, 0, word).1 - 6.0;
        let off = (y / 16.0 - (y / 16.0).round()).abs();
        assert!(off < 1e-6, "{word} stands {y} below the top of the grid");
    }
}

/// The baselines of a page's lines of text, by the first word of each run.
fn lines(pages: &Pages, page: usize) -> Vec<(String, f64)> {
    fn walk(fragment: &Fragment, y: Abs, out: &mut Vec<(String, f64)>) {
        for (pos, item) in &fragment.items {
            match item {
                FragmentItem::Group(group) => walk(group, y + pos.y, out),
                FragmentItem::Text(run) => {
                    let word = run.text.split_whitespace().next().unwrap_or_default();
                    out.push((word.to_owned(), (y + pos.y).to_pt()));
                }
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(&pages.pages[page].fragment, Abs::zero(), &mut out);
    out
}

/// A column set in an area stands on the slide's grid (#1980): balanced, with
/// blocks across its columns, after other text and beside another area whose
/// top is not a whole number of lines away. The sets of a table's cell in an
/// area keep their own spacing, as in a page's body.
#[test]
fn columns_in_an_area_stand_on_the_masters_grid() {
    let style = |grid: &str| {
        DECK.replace("slide-size: 400pt 300pt;", "slide-size: 400pt 300pt; GRID")
            .replace("GRID", grid)
            + ".cols { columns: 2; }\n.wide { column-span: all; }\n"
    };
    let grid = "baseline-grid: 13pt; grid-offset: 4pt;";
    let build = |grid: &str, text: &str| {
        let mut world = world(&style(grid), text);
        world
            .set_manifest(
                "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                 lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n[components]\nmulticol = {}\n",
            )
            .unwrap();
        world
    };
    let long = "Some words that fill a few lines of each column of the set. ".repeat(3);
    let set = format!(
        "#styled(class: \"cols\")[\n{long}\n\n#note(class: \"wide\")[Across them.]\n\n{long}\n\n\
         Last.\n]"
    );
    let slides = [
        // At the start of its area, and after other text there.
        format!("#slide[\n= Title\n\n{set}\n\nAfter.\n\n#note(class: \"timer\")[Minutes]\n]\n"),
        format!(
            "#slide[\n= Title\n\nBefore.\n\n{set}\n\nAfter.\n\n\
             #note(class: \"timer\")[\nBeside.\n\n#styled(class: \"cols\")[\nOne.\n\nTwo.\n]\n]\n]\n"
        ),
    ];
    for align in ["start", "center"] {
        let grid = format!("{grid} body {{ align-content: {align}; }}");
        for slide in &slides {
            let pages = pages(&build(&grid, slide));
            let lines = lines(&pages, 0);
            assert!(lines.len() > 12, "{lines:?}");
            // A title is a block, which stands where its spaces put it.
            for (word, y) in lines.into_iter().filter(|(word, _)| word != "Title") {
                // The page's body starts at the top of `kicker`.
                let on = (y - 6.0 - 4.0) / 13.0;
                assert!((on - on.round()).abs() < 1e-6, "{word} at {y}, {align}");
            }
        }
    }
    let cell = format!(
        "#slide[\n= Title\n\n#grid(column-tracks: (1fr,))[\n#cell[{set}]\n]\n\n\
         #note(class: \"timer\")[Minutes]\n]\n"
    );
    let steps = |grid: &str| {
        let lines = lines(&pages(&build(grid, &cell)), 0);
        let some = lines.iter().position(|(word, _)| word == "Some").unwrap();
        (lines[some..].iter())
            .take_while(|(word, _)| word != "Minutes")
            .map(|(word, y)| (word.clone(), ((y - lines[some].1) * 1e6).round()))
            .collect::<Vec<_>>()
    };
    assert_eq!(steps(grid), steps(""));
}

/// Footnotes in a set in an area stand below its lines, not as far down as
/// the grid could have moved those: in a set filled in order, in a block
/// across the columns, and in a balanced set.
#[test]
fn notes_of_columns_in_an_area_stand_below_their_lines() {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n[components]\nmulticol = {}\n";
    let long = "Some words that fill a few lines of a column of the set. ".repeat(4);
    let long = format!("One.\n\n{long}#footnote[Noted.]\n\n{long}");
    let table = "One.\n\n#note(class: \"wide\")[Across.#footnote[Noted.]]\n\n\
                 #grid(column-tracks: (1fr,))[\n| Cell#footnote[Noted.] |\n]\n\nFour.";
    let sets = [
        ("auto", "One.#footnote[Noted.]\n\nTwo.\n\nThree.\n\nFour."),
        (
            "balance",
            "One.#footnote[Noted.]\n\nTwo.\n\nThree.\n\nFour.",
        ),
        (
            "balance",
            "One.\n\nTwo.\n\n#note(class: \"wide\")[Across.#footnote[Noted.]]\n\nThree.\n\nFour.",
        ),
        ("auto", &long),
        ("balance", table),
    ];
    for (fill, set) in sets {
        let gap = |grid: &str| {
            let style = DECK.replace(
                "slide-size: 400pt 300pt;",
                &format!("slide-size: 400pt 300pt; {grid}"),
            ) + &format!(
                ".cols {{ columns: 2; column-fill: {fill}; }}\n.wide {{ column-span: all; }}\n"
            );
            let text = format!(
                "#slide[\n= Title\n\n#styled(class: \"cols\")[\n{set}\n]\n\nAfter.\n\n\
                 #note(class: \"timer\")[Minutes]\n]\n"
            );
            let mut world = world(&style, &text);
            world.set_manifest(manifest).unwrap();
            let pages = pages(&world);
            if set.contains("Four") {
                at(&pages, 0, "Four");
            }
            at(&pages, 0, "After").1 - at(&pages, 0, "One").1
        };
        let (with, without) = (gap("baseline-grid: 21pt;"), gap(""));
        // The grid is hardly wider than the lines' own spacing of 20.2pt, and
        // the space after the set may move what follows it a line on.
        assert!(with < without + 40.0, "{fill}: {with}, {without} without");
    }
}

/// A set filled in order in an area uses its second column on a grid as it
/// does without one.
#[test]
fn a_set_filled_in_order_in_an_area_fills_its_columns_on_a_grid() {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n[components]\nmulticol = {}\n";
    let long = "Some words that fill a few lines of a column of the set. ".repeat(5);
    let last = |grid: &str| {
        let style = DECK.replace(
            "slide-size: 400pt 300pt;",
            &format!("slide-size: 400pt 300pt; {grid}"),
        ) + ".cols { columns: 2; column-gap: 20pt; column-fill: auto; }\n";
        let text = format!(
            "#slide[\n= Title\n\n#styled(class: \"cols\")[\nOne.\n\n{long}\n\nLast.\n]\n\n\
             #note(class: \"timer\")[Minutes]\n]\n"
        );
        let mut world = world(&style, &text);
        world.set_manifest(manifest).unwrap();
        let pages = pages(&world);
        at(&pages, 0, "Last").0 - at(&pages, 0, "One").0
    };
    // Without one, prose that is taller in columns than across them is set
    // as one column; on the grid it takes the room it needs.
    assert!(last("baseline-grid: 16pt;") > 100.0);
}

/// An edit that moves a set in its area, or the grid, sets it on the grid
/// again.
#[test]
fn an_edit_above_columns_in_an_area_keeps_them_on_the_grid() {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n[components]\nmulticol = {}\n";
    let style = |step: &str| {
        DECK.replace(
            "slide-size: 400pt 300pt;",
            &format!("slide-size: 400pt 300pt; baseline-grid: {step};"),
        ) + ".cols { columns: 2; }\n.big { font-size: 17pt; }\n"
    };
    let text = |above: &str| {
        let set = "#styled(class: \"cols\")[\nOne.\n\nTwo.\n\nThree.\n\nFour.\n]";
        format!("#slide[\n= Title\n\n{above}\n\n{set}\n\n#note(class: \"timer\")[Minutes]\n]\n")
    };
    let fresh = |step: &str, above: &str| {
        let mut world = world(&style(step), &text(above));
        world.set_manifest(manifest).unwrap();
        world
    };
    let plain = "Above.";
    let big = "#styled(class: \"big\")[\nAbove.\n\nMore.\n]";
    let mut edited = fresh("16pt", plain);
    let first = lines(&pages(&edited), 0);
    for (step, above) in [
        ("16pt", big),
        ("13pt", big),
        ("13pt", plain),
        ("16pt", plain),
    ] {
        edited.set_source("styles/main.fsty", &style(step)).unwrap();
        edited
            .set_source("main.fol", &format!("{NOTE}{}", text(above)))
            .unwrap();
        let after = lines(&pages(&edited), 0);
        assert_eq!(after, lines(&pages(&fresh(step, above)), 0), "{step}");
        assert_eq!(after == first, (step, above) == ("16pt", plain));
    }
}

#[test]
fn a_title_in_an_area_leaves_the_flow_its_alignment() {
    let style = DECK.replace("       body: area(5%, 25%, 60%, 65%);\n", "")
        + "heading { slide-area: title; }\n";
    let text = "#slide[\n  = Title\n\n  First\n]\n";
    let top = pages(&world(&style, text));
    let centred = pages(&world(
        &format!("{style}slide {{ align-content: center; }}\n"),
        text,
    ));
    assert!(at(&centred, 0, "First").1 > at(&top, 0, "First").1 + 20.0);
    assert_eq!(at(&centred, 0, "Title"), at(&top, 0, "Title"));
}

/// Two columns under a title and a `kicker` above, 150pt to 270pt down a
/// slide of 300pt, and a rule of the layout.
fn columns(rule: &str) -> String {
    DECK.replace(
        "body: area(5%, 25%, 60%, 65%);",
        "body: area(5%, 50%, 60%, 40%);",
    )
    .replace(
        "timer: area(70%, 30%, 25%, 40%);\n",
        &format!("timer: area(70%, 50%, 25%, 40%);\n{rule}\n"),
    )
}

/// A slide whose `body` holds two lines and whose `timer` one.
const COLUMNS: &str = "#slide[\n  = Title\n\n  #note(class: \"timer\")[Minutes]\n\n  First\n\n  \
                       Second\n\n  #note(class: \"kicker\")[Unit]\n]\n";

#[test]
fn areas_that_share_a_top_stand_as_one_row() {
    let place = |rule: &str, style: &str| {
        let pages = pages(&world(&(columns(rule) + style), COLUMNS));
        ["Unit", "Title", "First", "Minutes"].map(|word| at(&pages, 0, word).1)
    };
    let centred = "slide { align-content: center; }\n";
    let plain = place("", "");
    let alone = place("", centred);
    assert!(alone[3] > alone[2] + 4.0, "{alone:?}");
    for value in ["center", "end"] {
        let row = place(&format!("align-areas: {value};"), "");
        // The tallest stands where its own `align-content` would set it, and
        // the other starts level with it; no other area moves.
        let own = place("", &format!("slide {{ align-content: {value}; }}\n"));
        assert_eq!(row[2], own[2], "{value}");
        assert_eq!(row[3] - plain[3], row[2] - plain[2], "{value}");
        assert_eq!(row[..2], plain[..2], "{value}");
    }
    // `start` wins over the slide's `align-content` in the row alone, and
    // `auto` leaves each area to itself.
    let start = place("align-areas: start;", centred);
    assert_eq!(start[2..], plain[2..]);
    assert_eq!(start[0], alone[0]);
    assert_eq!(place("align-areas: auto;", centred), alone);
    // An area with a rule of its own stands by it, the rest as a row still.
    let ruled = place("align-areas: center; timer { align-content: end; }", "");
    assert_eq!(ruled[2], alone[2]);
    assert!(ruled[3] > alone[3] + 20.0, "{ruled:?}");
}

#[test]
fn a_row_stands_no_lower_than_its_areas_have_room() {
    // The timer's area is 45pt tall, so its two lines have less room below
    // them than the three of the body.
    let deck = columns("align-areas: end;").replace("25%, 40%)", "25%, 15%)");
    let text = "#slide[\n  = Title\n\n  #note(class: \"timer\")[\n    Minutes\n\n    Seconds\n  ]\n\n  \
                First\n\n  Second\n\n  Third\n]\n";
    let found = messages(&deck, text);
    assert!(found.is_empty(), "{found:?}");
    let pages = pages(&world(&deck, text));
    let (first, minutes) = (at(&pages, 0, "First").1, at(&pages, 0, "Minutes").1);
    assert_eq!(first, minutes);
    let last = at(&pages, 0, "Seconds").1;
    assert!(last > 175.0 && last < 195.0, "{last}");
    // One too tall for its area keeps the row at the top.
    let long = text.replace("Third", &"More\n\n  ".repeat(12));
    let pages = self::pages(&world(&deck, &long));
    assert_starts(at(&pages, 0, "First"), (20.0, 150.0));
    assert_starts(at(&pages, 0, "Minutes"), (280.0, 150.0));
}

#[test]
fn every_step_of_a_row_stands_where_the_last_does() {
    let text = "#slide[\n  = Title\n\n  First\n\n  #only(\"1\")[#note(class: \"timer\")[Minutes]]\n\n  \
                #only(\"2-\")[Second]\n]\n";
    let pages = pages(&world(&columns("align-areas: center;"), text));
    assert_eq!(pages.pages.len(), 2);
    assert_eq!(at(&pages, 0, "First"), at(&pages, 1, "First"));
    assert_eq!(at(&pages, 0, "Minutes").1, at(&pages, 0, "First").1);
}

#[test]
fn a_row_moves_by_whole_lines_of_the_baseline_grid() {
    let deck = columns("align-areas: center;").replace(
        "slide-size: 400pt 300pt;",
        "slide-size: 400pt 300pt; baseline-grid: 7pt;",
    );
    let plain = deck.replace("align-areas: center;", "");
    let (row, plain) = (
        pages(&world(&deck, COLUMNS)),
        pages(&world(&plain, COLUMNS)),
    );
    let by = |word| at(&row, 0, word).1 - at(&plain, 0, word).1;
    assert!(by("First") > 7.0);
    assert!(
        (by("First") / 7.0)
            .fract()
            .min(1.0 - (by("First") / 7.0).fract())
            < 1e-6
    );
    assert!((by("First") - by("Minutes")).abs() < 1e-6);
}

#[test]
fn a_row_of_the_usual_areas_sets_its_slides_by_them() {
    let deck = "doc { font: \"Source Serif 4\"; font-size: 10pt; }\n\
                slide-master \"M\" { slide-size: 400pt 300pt; }\n\
                slide-layout \"L\" { title: area(5%, 10%, 90%, 10%); \
                body: area(5%, 40%, 40%, 50%); picture: area(50%, 40%, 45%, 50%); \
                align-areas: center; }\n\
                heading { slide-role: title; space-before: 0pt; font-size: 10pt; }\n\
                note { space-before: 0pt; padding: 0pt; slide-role: picture; }\n";
    let text = "#slide[\n  = Title\n\n  First\n\n  Second\n\n  #note[Seen]\n]\n";
    let pages = pages(&world(deck, text));
    let (first, seen) = (at(&pages, 0, "First"), at(&pages, 0, "Seen"));
    assert_eq!((first.0, seen.0), (20.0, 200.0));
    assert!(first.1 > 180.0 && first.1 == seen.1, "{first:?} {seen:?}");
}

#[test]
fn align_areas_takes_a_place_and_areas_to_put_there() {
    let found = |rule: &str| messages(&columns(rule), COLUMNS);
    assert!(found("align-areas: center;").is_empty());
    assert_eq!(
        found("align-areas: middle;"),
        ["wrong value for `align-areas`: it takes `auto`, `start`, `center` or `end`"]
    );
    let apart = DECK.replace("timer: area", "align-areas: center; timer: area");
    assert_eq!(
        messages(&apart, COLUMNS),
        ["`align-areas` does nothing here: no areas it could place share a top"]
    );
}

/// A box as tall as its area allows leaves room for the spaces that the
/// padding around it holds (D-1166-1).
#[test]
fn a_tall_box_in_a_padded_block_fits_its_area() {
    let style = format!(
        "{DECK}.tall {{ slide-area: body; padding: 10pt; }}\n\
         .inner {{ min-height: 900pt; space-before: 11pt; space-after: 11pt; \
         background: #eeeeee; }}\n"
    )
    .replace(
        "body: area(5%, 25%, 60%, 65%)",
        "body: area(0%, 0%, 100%, 100%)",
    );
    let text = "#slide[\n  #note(class: \"tall\")[\n    #note(class: \"inner\")[Tall.]\n  ]\n]\n";
    let found = messages(&style, text);
    assert!(!found.iter().any(|m| m.contains("taller")), "{found:?}");
}

/// A layout's rule for its `body` is the body's alone: the other areas take
/// the slide's own `align-content` (#2027).
#[test]
fn a_bodys_alignment_is_not_its_neighbours() {
    let layout = |rule: &str| {
        DECK.replace(
            "timer: area(70%, 30%, 25%, 40%);",
            &format!("timer: area(70%, 30%, 25%, 40%);\n       {rule}"),
        )
    };
    let places = |style: &str| {
        let pages = pages(&world(style, SLIDE));
        (at(&pages, 0, "First").1, at(&pages, 0, "Minutes").1)
    };
    let (body, timer) = places(DECK);
    let centred = places(&layout("body { align-content: center; }"));
    assert!(centred.0 > body + 50.0, "{centred:?} {body}");
    assert_eq!(centred.1, timer);
    // The slide's own value still reaches both, and a rule of the body
    // takes the body out.
    let slide = "slide { align-content: center; }\n";
    let all = places(&format!("{DECK}{slide}"));
    assert!(all.0 > body + 50.0 && all.1 > timer + 30.0, "{all:?}");
    let start = places(&format!(
        "{}{slide}",
        layout("body { align-content: start; }")
    ));
    assert_eq!(start, (body, all.1));
}
