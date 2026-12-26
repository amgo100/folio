//! Page ends chosen by looking a few pages ahead (`page-breaks`, SPEC §7.1,
//! D-2103-1): what is gained, what a window ends at, that no constraint is
//! given up for it, and that the pages depend on the document alone.

use folio::{Diagnostic, Pages, Severity, Target, World};

/// A5 with 15mm margins, its paragraphs without spaces between them, so
/// that every page holds as many one-line paragraphs.
const PAGE: &str = "page { page-size: A5; margin-top: 15mm; margin-bottom: 15mm; \
                    margin-inner: 15mm; margin-outer: 15mm; }\n\
                    doc { font: \"Source Serif 4\"; font-size: 10pt; }\n\
                    paragraph { leading: 8pt; space-before: 0pt; space-after: 0pt; \
                    widows: 1; orphans: 1; }\n\
                    whole { breakable: false; }\nnewpage { break-before: page; }\n\
                    figure { min-height: 45mm; placement: auto; }\n";

/// Each page alone, as `page-breaks: forward` breaks it.
const FORWARD: &str = "page { page-breaks: forward; }\n";

const ELEMENTS: &str = "#element whole()\n#element loose()\n#element newpage()\n\n";

fn world(style: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"main.fsty\"]\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source("main.fsty", &format!("{PAGE}{style}"))
        .unwrap();
    edit(&mut world, text);
    world
}

fn edit(world: &mut World, text: &str) {
    world
        .set_source("main.fol", &format!("{ELEMENTS}{text}"))
        .unwrap();
}

fn pages(world: &World) -> Pages {
    folio::pages(world, Target::Pdf, None).unwrap().unwrap()
}

fn diagnostics(world: &World) -> Vec<Diagnostic> {
    let compiled = folio::compile(world, Target::Pdf, None).unwrap();
    compiled.diagnostics.to_vec()
}

fn count(pages: &Pages) -> Vec<usize> {
    pages.pages.iter().map(|p| p.lines.len()).collect()
}

/// How many lines each page has.
fn lines_of(style: &str, text: &str) -> Vec<usize> {
    let world = world(style, text);
    let found = diagnostics(&world);
    assert!(
        !found.iter().any(|d| d.severity == Severity::Error),
        "{found:?}"
    );
    count(&pages(&world))
}

fn lines(name: &str, n: usize) -> String {
    (0..n).map(|i| format!("{name} {i}.\n\n")).collect()
}

/// How many one-line paragraphs a page holds.
fn capacity() -> usize {
    lines_of(FORWARD, &lines("Line", 90))[0]
}

/// A block of `n` lines that stays whole.
fn whole(n: usize) -> String {
    format!("#whole[\n{}]\n\n", lines("Whole", n))
}

/// Two pages of lines, `short` lines less, then a block that does not fit
/// below them and a page of lines after it.
fn missing(short: usize) -> String {
    let page = capacity();
    lines("Before", 2 * page - short) + &whole(short + 2) + &lines("After", page)
}

#[test]
fn a_gap_is_shared_with_the_page_before() {
    let page = capacity();
    let text = missing(8);
    assert_eq!(lines_of(FORWARD, &text)[..3], [page, page - 8, page]);
    assert_eq!(lines_of("", &text)[..3], [page - 4, page - 4, page]);
}

#[test]
fn of_paths_that_cost_the_same_the_later_end_is_taken() {
    let page = capacity();
    // The first line of the flow stands a little higher than those of the
    // pages after it, so the first page is no like of the other two.
    let text = lines("First", page) + &missing(11);
    let found = lines_of("", &text);
    assert_eq!(found[..3], [page - 4, page - 3, page - 4]);
}

#[test]
fn a_page_stays_where_too_little_is_gained() {
    let page = capacity();
    assert_eq!(lines_of("", &missing(2))[..2], [page, page - 2]);
}

#[test]
fn a_page_does_not_look_past_a_forced_break() {
    let page = capacity();
    // The gap is after the forced break: the page before the break has no
    // share of it.
    let text = lines("First", page - 1) + "#newpage[New.]\n\n" + &whole(page - 8) + &whole(9);
    assert_eq!(lines_of("", &text), lines_of(FORWARD, &text));
    // What it leaves empty costs nothing: nothing moves to fill it, and
    // no page after it changes the pages before.
    let short = lines("First", page + 1) + "#newpage[New.]\n\n";
    for after in [String::new(), missing(8), whole(page - 2)] {
        assert_eq!(lines_of("", &format!("{short}{after}"))[..2], [page, 1]);
    }
    // Pages before a forced break share a gap as others do.
    let text = missing(8) + "#newpage[New.]\n";
    assert_eq!(lines_of("", &text)[..2], [page - 4, page - 4]);
}

#[test]
fn the_last_page_may_be_empty() {
    let page = capacity();
    let text = lines("Line", 2 * page + 1);
    assert_eq!(lines_of("", &text), [page, page, 1]);
}

#[test]
fn a_gap_is_not_shared_against_a_constraint() {
    let page = capacity();
    // The first page ends with a block that stays whole: every nearer end
    // of the page would break it.
    let text = lines("Before", page - 14)
        + &whole(14)
        + &lines("Between", page - 8)
        + &whole(10)
        + &lines("After", page);
    assert_eq!(lines_of("", &text)[..2], [page, page - 8]);
    assert!(diagnostics(&world("", &text)).is_empty());
    // Nor does a constraint go that a page alone would keep: the same
    // document with the block breakable shares the gap.
    let free = text.replacen("#whole[", "#loose[", 1);
    assert_eq!(lines_of("", &free)[..2], [page - 4, page - 4]);
}

#[test]
fn a_page_master_chooses() {
    let page = capacity();
    let named = "page.wide { page-breaks: forward; }\nsection { break-before: page(wide); }\n";
    let text = format!("= Heading\n\n{}", missing(8));
    let forward = lines_of(&format!("{named}{FORWARD}"), &text);
    assert_eq!(lines_of(named, &text), forward);
    assert_eq!(lines_of(named, &missing(8))[..2], [page - 4, page - 4]);
}

/// Prose of `n` words, the same for the same seed.
fn prose(seed: usize, n: usize) -> String {
    let words = [
        "force", "energy", "momentum", "field", "charge", "wave", "of", "the", "speed",
    ];
    (0..n)
        .map(|i| words[(i * 5 + seed * 3 + i / 7) % words.len()])
        .collect::<Vec<_>>()
        .join(" ")
}

/// Sections with floats, footnotes and blocks that stay whole.
fn mixed(n: usize) -> String {
    let mut out = String::new();
    for i in 0..n {
        out += &format!("= Heading {i}\n\n{}", prose(i, 60 + i * 37 % 90));
        if i % 2 == 0 {
            out += &format!("#footnote[Note {i}: {}]", prose(i, 10 + i * 13 % 40));
        }
        out += &format!(".\n\n{}.\n\n", prose(i + 1, 50));
        if i % 3 == 1 {
            out += &format!("#figure[Drawing {i}.][Caption {i}]\n\n");
        }
        if i % 3 == 2 {
            out += &format!(
                "#whole[{}.\n\n{}.]\n\n",
                prose(i, 80),
                prose(i, 40 + i * 11 % 60)
            );
        }
    }
    out
}

/// How much of the body of each page but the last its lines and floats
/// leave empty at its foot: how many lines fewer it has than the fullest.
fn emptiest(pages: &Pages) -> usize {
    let lines = count(pages);
    let most = lines.iter().max().unwrap();
    most - lines[..lines.len() - 1].iter().min().unwrap()
}

#[test]
fn floats_and_footnotes_all_come_once_and_leave_less_empty() {
    let text = mixed(18);
    let ahead = world("", &text);
    let forward = world(FORWARD, &text);
    let (a, f) = (pages(&ahead), pages(&forward));
    assert_ne!(count(&a), count(&f), "the document must look ahead");
    assert!(a.pages.len() <= f.pages.len());
    // Every line of the text is set once, and nothing is reported that the
    // forward pages do not report.
    let set = |pages: &Pages| {
        let mut lines: Vec<_> = pages
            .pages
            .iter()
            .flat_map(|p| p.lines.iter().map(|l| (l.paragraph, l.line)))
            .collect();
        lines.sort_unstable();
        lines
    };
    assert_eq!(set(&a), set(&f));
    assert!(diagnostics(&ahead).len() <= diagnostics(&forward).len());
    assert!(emptiest(&a) <= emptiest(&f));
}

#[test]
fn an_edit_gives_the_pages_of_a_fresh_world() {
    // Each step from the text before it, so that windows and pages kept from
    // it are found again; back to the first text at the end.
    let first = mixed(18);
    let more = |section: usize, words: usize| {
        let heading = format!("= Heading {section}\n\n");
        first.replace(&heading, &format!("{heading}{} ", prose(3, words)))
    };
    for style in [
        "",
        "page { sides: two; margin-inner: 25mm; }\nnote { font-size: 7pt; }\n",
        "page:first { margin-top: 60mm; }\npage { baseline-grid: 8pt; }\n",
        "page:right { margin-outer: 30mm; }\npage { sides: two; }\n",
    ] {
        let mut world = world(style, &first);
        let start = pages(&world);
        let mut moved = false;
        for text in [
            more(9, 12),
            more(9, 30),
            more(12, 40),
            more(5, 25),
            first.clone(),
        ] {
            edit(&mut world, &text);
            let found = pages(&world);
            assert_eq!(
                found.hashes,
                pages(&self::world(style, &text)).hashes,
                "{style:?}"
            );
            moved |= found.pages.len() != start.pages.len() || count(&found) != count(&start);
        }
        assert!(moved);
        assert_eq!(pages(&world).hashes, start.hashes);
    }
}

/// The mixed sections with figures beside their text, one among them level
/// with a line further down its paragraph.
fn wrapped(n: usize) -> String {
    let figure = |i: usize| match i % 3 {
        0 => format!(" Here#figure(class: \"beside\")[Beside {i}.][Caption {i}] and on"),
        1 => format!(" Here#figure(class: \"line\")[Level {i}.][Caption {i}] and on"),
        _ => String::new(),
    };
    let mut out = mixed(n);
    for i in 0..n {
        out = out.replace(
            &format!("= Heading {i}\n\n"),
            &format!(
                "= Heading {i}\n\n{}{} {}\n\n",
                prose(i, 70),
                figure(i),
                prose(i + 2, 60)
            ),
        );
    }
    out
}

const WRAPPED: &str = "figure.beside { placement: wrap; side: outer; }\n\
                       figure.line { placement: wrap; side: outer; \
                       wrap-align: anchor-line; }\nsection { break-cost: 40; }\n";

#[test]
fn figures_beside_text_come_where_the_search_put_them() {
    // The search breaks a page once for all its ends, but for such floats,
    // which move with the end: what it found of the end it takes is checked
    // against the page as laid out (a debug assertion).
    for style in [
        String::from(WRAPPED),
        format!("{WRAPPED}page {{ sides: two; margin-inner: 25mm; }}\n"),
    ] {
        let first = wrapped(16);
        let mut world = world(&style, &first);
        assert_ne!(
            count(&pages(&world)),
            lines_of(&format!("{style}{FORWARD}"), &first)
        );
        for words in [10, 25, 40] {
            let text = first.replace(
                "= Heading 7\n\n",
                &format!("= Heading 7\n\n{} ", prose(2, words)),
            );
            edit(&mut world, &text);
            let fresh = pages(&self::world(&style, &text));
            assert_eq!(pages(&world).hashes, fresh.hashes);
        }
    }
}

#[test]
fn a_figure_beside_text_past_the_cheapest_end_counts() {
    // The first page alone ends before the block, whose figure is level with
    // a line of its paragraph; the search has it end inside the block, where
    // the figure moves up as the page ends before that line.
    let page = capacity();
    let style =
        format!("{WRAPPED}loose {{ break-cost: 60; }}\nfigure.line {{ min-height: 20mm; }}\n");
    let text = format!(
        "{}#loose[{} Here#figure(class: \"line\")[Level.][Caption] and {}.]\n\n{}{}{}",
        lines("Before", page - 5),
        prose(1, 20),
        prose(2, 80),
        lines("Between", page - 10),
        whole(14),
        lines("After", page)
    );
    let found = pages(&world(&style, &text));
    assert_eq!(found.hashes, pages(&world(&style, &text)).hashes);
}

#[test]
fn a_blank_page_does_not_turn_the_pages_after_it() {
    // A page of floats waits where a heading starts a right-hand page, with
    // a blank page before it: the figure beside the heading's text stands on
    // the outer side of the page it is on, as each page alone has it.
    let style = "page { sides: two; }\nheading.right { break-before: odd-page; }\n\
                 figure.alone { placement: page; }\n\
                 figure.beside { placement: wrap; side: outer; }\n";
    let page = capacity();
    for n in [page / 2, page + page / 2] {
        let text = format!(
            "{}#figure(class: \"alone\")[Alone.][Caption]\n\n\
             #heading(class: \"right\")[Right]\n\n\
             #figure(class: \"beside\")[Beside.][Caption] {}.\n\n{}",
            lines("Before", n),
            prose(1, 150),
            lines("After", 2 * page)
        );
        let ahead = pages(&world(style, &text));
        let forward = pages(&world(&format!("{style}{FORWARD}"), &text));
        assert_eq!(ahead.hashes, forward.hashes, "{n} lines before");
    }
}

#[test]
fn ends_are_kept_where_left_and_right_pages_differ_in_size() {
    let style = "page { sides: two; }\npage:right { margin-outer: 30mm; margin-top: 25mm; }\n";
    let text = mixed(40);
    let mut world = world(style, &text);
    let start = pages(&world);
    let first = world.page_stats().searches;
    assert!(first > 4, "{first} searches");
    // An edit at the end searches again for the pages that see it alone.
    let text = text + &prose(5, 40) + ".\n";
    edit(&mut world, &text);
    let after = pages(&world);
    assert_eq!(after.hashes[..4], start.hashes[..4]);
    let again = world.page_stats().searches - first;
    assert!(again <= 4, "{again} searches after an edit, {first} before");
}

#[test]
fn an_edit_moves_only_the_pages_whose_window_it_is_in() {
    let page = capacity();
    let text = |tail: &str| lines("Before", 6 * page - 8) + tail + &lines("After", page);
    let mut world = world("", &text(&lines("Short", 2)));
    let before = pages(&world);
    assert_eq!(count(&before)[..6], [page; 6]);
    // The edit is on the sixth page. The gap it makes there is shared with
    // the pages before it, by those that see it: not the first two.
    edit(&mut world, &text(&whole(10)));
    let after = pages(&world);
    assert_eq!(count(&after)[..2], [page; 2]);
    assert!(count(&after)[2..5].iter().any(|&n| n < page));
    assert_eq!(after.hashes[..2], before.hashes[..2]);
    let fresh = self::world("", &text(&whole(10)));
    assert_eq!(after.hashes, pages(&fresh).hashes);
}

#[test]
fn the_first_pages_are_those_of_the_whole_layout() {
    let text = mixed(18);
    let all = pages(&world("", &text));
    for last in 0..all.pages.len() {
        let world = world("", &text);
        let first = folio::pages_through(&world, Target::Pdf, None, last)
            .unwrap()
            .unwrap();
        let n = first.pages.pages.len();
        assert!(n > last);
        assert_eq!(first.pages.pages[..], all.pages[..n], "through {last}");
        assert_eq!(pages(&world), all);
    }
}

#[test]
fn page_references_settle_on_the_pages_they_name() {
    // Each section refers to the pages of sections after and before it,
    // first with no number known, so that the passes break lines anew.
    let mut text = mixed(24);
    for i in 0..24 {
        let to = (i * 7 + 5) % 24;
        text = text.replace(
            &format!("= Heading {i}\n\n"),
            &format!("= Heading {i} <h{i}>\n\nSee #ref(<h{to}>, form: \"page\"). "),
        );
    }
    let world = world("", &text);
    let found = pages(&world);
    assert!(!found.page_refs.frozen, "{:?}", found.page_refs);
    assert!(found.page_refs.pass > 0);
    assert!(diagnostics(&world).is_empty(), "{:?}", diagnostics(&world));
    assert_eq!(found, pages(&self::world("", &text)));
}

#[test]
fn office_files_keep_their_breaks() {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"main.fsty\"]\n\n\
                    [variants.main]\ntargets = [\"pdf\", \"docx\"]\n";
    let write = |style: &str| {
        let mut world = world(style, &mixed(12));
        world.set_manifest(manifest).unwrap();
        let main = folio::Name::new("main").unwrap();
        let written = folio::compile(&world, Target::Docx, Some(&main)).unwrap();
        written.output.unwrap()
    };
    assert_eq!(write(""), write(FORWARD));
}

/// Where a question's text, its part and its total do not fit on a page
/// together, the text is cut off and not the total, however short the text
/// is (D-1939-1, D-2103-2).
#[test]
fn a_total_does_not_stand_alone_for_the_text_above_the_part() {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"main.fsty\"]\n[components]\nexam = {}\n";
    let mut world = World::new(manifest).unwrap();
    // The text ends on the page of the part where all of it fits.
    world
        .set_source(
            "main.fsty",
            &format!(
                "{PAGE}answer {{ rule-spacing: 5mm; }}\n\
                 part > stack > grid {{ row-breakable: false; }}\n"
            ),
        )
        .unwrap();
    let mut cut = 0;
    for n in 20..=40 {
        world
            .set_source(
                "main.fol",
                &format!(
                    "#question[A ball is kicked.\n\nIt lands.\n\n\
                     #part(marks: 2)[Say why. #answer(lines: {n})[Its weight.]]]\n"
                ),
            )
            .unwrap();
        // The numbers count too: the text has three lines, the part two and
        // the total one.
        let lines = count(&pages(&world));
        match lines.as_slice() {
            [6] => assert_eq!(cut, 0, "{n} lines"),
            [3, 3] => cut += 1,
            // The part is as tall as a page by itself.
            _ => {
                assert!(cut > 0, "{n} lines: {lines:?}");
                return;
            }
        }
    }
    panic!("no part as tall as a page");
}
