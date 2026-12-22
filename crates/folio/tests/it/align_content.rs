//! `align-content` (SPEC §7.2, §7.4, §11.3, D-1634-1): where the content of
//! a `min-height` block, of a grid's cell and of a slide stands in a box
//! taller than it.

use folio::{Abs, Fragment, FragmentItem, Pages, Target, World};

fn world(style: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n";
    let mut world = World::new(manifest).unwrap();
    set_style(&mut world, style);
    world.set_source("main.fol", text).unwrap();
    world
}

fn set_style(world: &mut World, style: &str) {
    let base = "doc { font: \"Source Serif 4\"; font-size: 10pt; }\n";
    world
        .set_source("styles/main.fsty", &format!("{base}{style}"))
        .unwrap();
}

fn pages(world: &World) -> Pages {
    let pages = folio::pages(world, Target::Pdf, None).unwrap().unwrap();
    let found = folio::compile(world, Target::Pdf, None).unwrap();
    assert!(found.output.is_some(), "{:#?}", found.diagnostics);
    pages
}

/// Where the first run that shows `word` on a page has its baseline, from
/// the top of the page.
fn at(pages: &Pages, page: usize, word: &str) -> f64 {
    fn walk(fragment: &Fragment, y: Abs, word: &str) -> Option<Abs> {
        fragment.items.iter().find_map(|(pos, item)| match item {
            FragmentItem::Group(group) => walk(group, y + pos.y, word),
            FragmentItem::Text(run) if run.text.contains(word) => Some(y + pos.y),
            _ => None,
        })
    }
    walk(&pages.pages[page].fragment, Abs::zero(), word)
        .unwrap_or_else(|| panic!("page {page} does not show {word:?}"))
        .to_pt()
}

#[track_caller]
fn assert_close(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-6, "{a} is not {b}");
}

#[track_caller]
fn assert_still((center, end): (f64, f64)) {
    assert_close(center, 0.0);
    assert_close(end, 0.0);
}

/// How far down `word` stands on the first page with each value of
/// `align-content` for the elements `rule` names, from where it stands with
/// `start`: with `center` and with `end`.
fn moves(style: &str, rule: &str, text: &str, word: &str) -> (f64, f64) {
    let mut world = world(style, text);
    let plain = at(&pages(&world), 0, word);
    let mut with = |value: &str| {
        set_style(
            &mut world,
            &format!("{style}{rule} {{ align-content: {value}; }}\n"),
        );
        at(&pages(&world), 0, word) - plain
    };
    assert_close(with("start"), 0.0);
    assert_close(with("auto"), 0.0);
    (with("center"), with("end"))
}

#[test]
fn a_min_height_block_places_its_content() {
    let style = "figure { placement: here; padding: 7pt 0pt; space-before: 0pt; \
                 space-after: 0pt; }\nparagraph { space-before: 0pt; }\nfigure.tall { min-height: 200pt; }\n";
    let text = "#figure(class: \"tall\")[Inside]\n\nAfter\n";
    let (center, end) = moves(style, "figure", text, "Inside");
    assert!(center > 80.0 && center < 100.0, "{center}");
    assert_close(end, 2.0 * center);
    // The box keeps its height, so what follows stays.
    assert_still(moves(style, "figure", text, "After"));
}

#[test]
fn a_block_keeps_its_height_whatever_its_content_has_around_it() {
    // The spaces at the content's edges go, so its middle is the box's.
    let style = "figure { placement: here; min-height: 200pt; }\n\
                 paragraph { space-before: 9pt; space-after: 13pt; }\n";
    let text = "#figure[Inside]\n\nAfter\n";
    assert_still(moves(style, "figure", text, "After"));
    let (center, end) = moves(style, "figure", text, "Inside");
    assert!(center > 80.0, "{center}");
    assert_close(end, 2.0 * center);
    // Cells as well, with no padding to stop the spaces.
    let style = "grid { column-tracks: 100pt 100pt; }\ncell { padding: 0pt; }\n\
                 paragraph { space-before: 9pt; space-after: 13pt; }\n";
    let text = "#grid[\n#cell[One\n\ntwo\n\nthree]\n#cell[Beside]\n]\n\nAfter\n";
    assert_still(moves(style, "cell", text, "After"));
    let (center, end) = moves(style, "cell", text, "Beside");
    assert!(center > 10.0, "{center}");
    assert_close(end, 2.0 * center);
}

#[test]
fn a_block_stays_below_the_space_that_collapses_through_its_top() {
    let style = "figure { placement: here; min-height: 200pt; space-before: 0pt; \
                 border-bottom: 1pt solid black; }\n\
                 figure heading { space-before: 60pt; }\nparagraph { space-before: 0pt; }\n";
    let text = "Before\n\n#figure[\n  = Inside\n]\n\nAfter\n";
    let near = style.replace("60pt", "0pt");
    let far = at(&pages(&world(style, text)), 0, "After");
    assert!(far > at(&pages(&world(&near, text)), 0, "After") + 40.0);
    assert_still(moves(style, "figure", text, "After"));
}

#[test]
fn a_templates_header_stays_at_the_top() {
    let style = "example { min-height: 200pt; padding: 5pt; }\n\
                 render example { header: \"Header\"; body: slot(); }\n";
    let text = "#element example() { kind: block\n body: blocks }\n\n\
                #example[Inside]\n\nAfter\n";
    assert_still(moves(style, "example", text, "Header"));
    assert_still(moves(style, "example", text, "After"));
    let (center, end) = moves(style, "example", text, "Inside");
    assert!(center > 60.0 && end > center, "{center} {end}");
}

#[test]
fn a_block_taller_than_its_min_height_stays() {
    let style = "figure { placement: here; min-height: 5pt; }\n";
    let text = "#figure[Inside]\n";
    assert_still(moves(style, "figure", text, "Inside"));
}

#[test]
fn the_innermost_of_nested_blocks_is_the_one_aligned() {
    let style = "figure { placement: here; min-height: 200pt; space-before: 0pt; \
                 space-after: 0pt; }\nfigure.inner { min-height: 100pt; }\nparagraph { space-before: 0pt; }\n";
    let text = "#figure(class: \"outer\")[#figure(class: \"inner\")[Inside]]\n";
    let (inner, _) = moves(style, "figure.inner", text, "Inside");
    let (outer, _) = moves(style, "figure.outer", text, "Inside");
    assert!(inner > 0.0 && inner < 50.0, "{inner}");
    assert_close(outer, 50.0);
}

#[test]
fn cells_place_their_content_in_their_rows() {
    let style = "grid { column-tracks: 100pt 100pt 100pt; }\n";
    let text = "#grid[\n#cell(rowspan: 2)[Side]\n#cell[One\n\ntwo\n\nthree]\n#cell[Beside]\n\
                #cell[Four]\n#cell[Five]\n]\n";
    let (beside, low) = moves(style, "cell", text, "Beside");
    assert!(beside > 5.0, "{beside}");
    assert_close(low, 2.0 * beside);
    // A spanning cell stands in the height of both its rows.
    let (side, foot) = moves(style, "cell", text, "Side");
    assert!(side > beside, "{side} {beside}");
    assert_close(foot, 2.0 * side);
    // The tallest cell of a row stays.
    let (tall, _) = moves(style, "cell", text, "One");
    assert_close(tall, 0.0);
}

/// Slides of 400pt by 300pt, whose layout's body is from 60pt to 270pt.
const DECK: &str = "slide-master \"M\" { slide-size: 400pt 300pt; }\n\
                    slide-layout \"L\" { title: area(5%, 5%, 90%, 10%); \
                    body: area(5%, 20%, 90%, 70%); }\n\
                    slide { slide-layout: \"L\"; }\n\
                    heading { slide-role: title; space-before: 0pt; space-after: 6pt; \
                    font-size: 10pt; }\nparagraph { space-before: 0pt; space-after: 0pt; }\n";

fn slide_tops(pages: &Pages) -> Vec<(f64, f64)> {
    let body = &pages.aligned;
    body.iter()
        .map(|a| (a.top.to_pt(), a.moved.to_pt()))
        .collect()
}

#[test]
fn a_slide_places_what_follows_its_title() {
    let text = "#slide[\n  = Title\n\n  Content\n]\n";
    assert_eq!(moves(DECK, "slide", text, "Title"), (0.0, 0.0));
    let (center, end) = moves(DECK, "slide", text, "Content");
    assert!(center > 90.0 && end > center, "{center} {end}");
    // One line of text, its middle on the middle of the area.
    let deck = world(&format!("{DECK}slide {{ align-content: center; }}\n"), text);
    let baseline = at(&pages(&deck), 0, "Content");
    assert!((baseline - 165.0).abs() < 6.0, "{baseline}");
    let deck = world(&format!("{DECK}slide {{ align-content: end; }}\n"), text);
    let baseline = at(&pages(&deck), 0, "Content");
    assert!(baseline < 270.0 && baseline > 262.0, "{baseline}");
}

#[test]
fn a_slide_without_a_title_places_all_of_it() {
    let text = "#slide[\n  First\n\n  Second\n]\n";
    let (first, _) = moves(DECK, "slide", text, "First");
    let (second, _) = moves(DECK, "slide", text, "Second");
    assert!(first > 80.0, "{first}");
    assert_close(first, second);
}

#[test]
fn a_slide_of_a_least_height_places_its_content_in_its_area() {
    let text = "#slide[\n  Content\n]\n";
    let tall = format!("{DECK}slide {{ min-height: 200pt; }}\n");
    assert_eq!(
        moves(&tall, "slide", text, "Content"),
        moves(DECK, "slide", text, "Content")
    );
}

#[test]
fn a_wrapped_titles_space_counts_once() {
    let text = "#slide[\n  #figure[= Title]\n\n  Content\n]\n";
    let style = format!(
        "{DECK}figure {{ placement: here; space-before: 0pt; space-after: 0pt; }}\n\
         heading {{ space-after: 30pt; }}\nparagraph {{ space-before: 30pt; }}\n"
    );
    let (center, end) = moves(&style, "slide", text, "Content");
    assert!(center > 50.0, "{center}");
    assert_close(end, 2.0 * center);
}

#[test]
fn a_deck_aligns_its_slides_by_the_document_or_the_masters_body() {
    let text = "#slide[\n  = Title\n\n  Content\n]\n\n#slide(class: \"top\")[\n  Other\n]\n";
    let by_slide = moves(DECK, "slide", text, "Content");
    assert_eq!(moves(DECK, "doc", text, "Content"), by_slide);
    let master = DECK.replace(
        "slide-size: 400pt 300pt;",
        "slide-size: 400pt 300pt; body { align-content: center; }",
    );
    let plain = at(&pages(&world(DECK, text)), 0, "Content");
    let centred = pages(&world(&master, text));
    assert_close(at(&centred, 0, "Content") - plain, by_slide.0);
    // A slide of its own value keeps it.
    let kept = format!("{master}slide.top {{ align-content: start; }}\n");
    assert_eq!(slide_tops(&pages(&world(&kept, text))).len(), 1);
}

#[test]
fn a_slide_too_full_or_with_notes_keeps_its_content_on_it() {
    let long = "Word ".repeat(1500);
    let style = format!("{DECK}slide {{ align-content: end; }}\n");
    let deck = world(&style, &format!("#slide[\n  = Title\n\n  {long}\n]\n"));
    let found = folio::pages(&deck, Target::Pdf, None).unwrap().unwrap();
    assert!(found.aligned.iter().all(|a| a.moved == Abs::zero()));

    // The notes at the foot take their room before the content.
    let note = "Note ".repeat(80);
    let deck = world(
        &style,
        &format!("#slide[\n  = Title\n\n  Content#footnote[{note}]\n]\n"),
    );
    let found = pages(&deck);
    assert_eq!(found.pages.len(), 1);
    assert!(
        at(&found, 0, "Content") < at(&found, 0, "Note"),
        "the content stands above the notes"
    );
    assert!(at(&found, 0, "Content") > 100.0);
}

#[test]
fn every_step_stands_where_the_last_does() {
    let text = "#slide[\n  = Title\n\n  First\n\n  #only(\"2-\")[Second]\n\n  \
                #only(\"3\")[Third]\n]\n\n#slide[\n  Alone\n]\n";
    let style = format!("{DECK}slide {{ align-content: center; }}\n");
    let found = folio::deck_pages(&world(&style, text), Target::Pdf, None)
        .unwrap()
        .unwrap();
    assert_eq!(found.pages.len(), 4, "three steps and a slide of one");
    let first = at(&found, 0, "First");
    assert_close(at(&found, 1, "First"), first);
    assert_close(at(&found, 2, "First"), first);
    // The last step's content is what is centred.
    let last = (first + at(&found, 2, "Third")) / 2.0;
    assert!((last - 168.0).abs() < 6.0, "{last}");
}

#[test]
fn a_slide_whose_last_step_runs_on_stays_at_the_top() {
    let long = "Word ".repeat(1500);
    let text = format!("#slide[\n  First\n\n  #only(\"2\")[{long}]\n]\n");
    let tops = |style: &str| {
        let deck = world(style, &text);
        let found = folio::deck_pages(&deck, Target::Pdf, None)
            .unwrap()
            .unwrap();
        (at(&found, 0, "First"), at(&found, 1, "First"))
    };
    let centred = format!("{DECK}slide {{ align-content: center; }}\n");
    assert_eq!(tops(&centred), tops(DECK));
}

#[test]
fn a_title_laid_out_with_its_content_stays_at_the_top() {
    let text = "#slide[\n  #grid[\n#cell[= Title]\n#cell[Content]\n]\n]\n";
    assert_still(moves(DECK, "slide", text, "Title"));
}

#[test]
fn a_section_header_slide_keeps_its_title_area() {
    let text = "= Part\n\n#slide[\n  Content\n]\n";
    let style = format!(
        "slide-layout \"S\" {{ title: area(5%, 40%, 90%, 20%); }}\n{DECK}\
         heading {{ slide-layout: \"S\"; }}\n"
    );
    let plain = at(&pages(&world(&style, text)), 0, "Part");
    let style = format!("{style}doc {{ align-content: end; }}\n");
    assert_close(at(&pages(&world(&style, text)), 0, "Part"), plain);
}

#[test]
fn an_edit_moves_the_content_of_its_slide() {
    let style = format!("{DECK}slide {{ align-content: center; }}\n");
    let text = |body: &str| {
        format!("#slide[\n  = One\n\n  {body}\n]\n\n#slide[\n  = Two\n\n  Content\n]\n")
    };
    let mut deck = world(&style, &text("First"));
    let before = pages(&deck);
    for body in ["First\n\n  Added", "First\n\n  Added\n\n  Again", "First"] {
        deck.set_source("main.fol", &text(body)).unwrap();
        let (edited, fresh) = (pages(&deck), pages(&world(&style, &text(body))));
        assert_eq!(edited.hashes, fresh.hashes);
        assert_eq!(slide_tops(&edited), slide_tops(&fresh));
    }
    assert_eq!(pages(&deck).hashes, before.hashes);
    // A change of the value alone lays the page out again.
    set_style(&mut deck, DECK);
    assert_eq!(
        pages(&deck).hashes,
        pages(&world(DECK, &text("First"))).hashes
    );
}
