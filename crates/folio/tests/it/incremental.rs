//! Incremental recompilation (SPEC §2.3), counted: which queries re-run
//! after an edit, and which pages the page cache gives back. The
//! differential test in `folio-testkit` (`tests/it/differential.rs`) checks
//! that what is reused is right; this one checks that it is reused.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use folio::{Event, FragmentItem, Page, Pages, Target, World};

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en\"\nstyles = [\"main.fsty\"]\n\n\
                        [components]\nplot = {}\n";

/// A5 pages in one font.
const SHEET: &str = "page { page-size: A5; margin-top: 15mm; margin-bottom: 15mm; \
                     margin-inner: 15mm; margin-outer: 15mm; }\n\
                     doc { font: \"Source Serif 4\"; font-size: 11pt; }\n\
                     heading { keep-with-next: true; }\n";

/// How many times each query ran, by name.
type Counts = Arc<Mutex<BTreeMap<String, usize>>>;

/// A world whose query executions are counted.
fn counted(main: &str) -> (World, Counts) {
    let counts = Counts::default();
    let sink = counts.clone();
    let mut world = World::builder()
        .on_event(move |event| {
            if let Event::Execute { query } = event {
                *sink.lock().unwrap().entry(query.to_string()).or_default() += 1;
            }
        })
        .build(MANIFEST, None)
        .unwrap();
    world.set_source("main.fol", main).unwrap();
    world.set_source("main.fsty", SHEET).unwrap();
    (world, counts)
}

fn pages(world: &World) -> Pages {
    folio::pages(world, Target::Pdf, None).unwrap().unwrap()
}

/// A document of sections, each a heading and paragraphs of distinct
/// sentences, long enough for several pages.
fn document(sections: usize) -> String {
    let mut out = String::new();
    for s in 0..sections {
        out.push_str(&format!("= Section {s}\n\n"));
        for p in 0..3 {
            for w in 0..12 {
                out.push_str(&format!(
                    "Sentence {w} of paragraph {p} in section {s} says little. "
                ));
            }
            out.push_str("\n\n");
        }
    }
    out
}

/// The byte range of the first occurrence of `needle` in `text`.
fn find(text: &str, needle: &str) -> std::ops::Range<usize> {
    let start = text.find(needle).unwrap_or_else(|| panic!("no {needle:?}"));
    start..start + needle.len()
}

#[test]
fn a_one_character_edit_in_a_paragraph_does_not_rerun_the_cascade() {
    let main = document(3);
    let (mut world, counts) = counted(&main);
    folio::compile(&world, Target::Pdf, None).unwrap();
    assert_eq!(counts.lock().unwrap().get("cascade"), Some(&1));
    counts.lock().unwrap().clear();

    let range = find(&main, "says little");
    world
        .edit_source("main.fol", range.start..range.start + 1, "S")
        .unwrap();
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    assert!(!compiled.has_errors(), "{:?}", compiled.diagnostics);
    let counts = counts.lock().unwrap();
    // The edit reached the output.
    assert!(counts.contains_key("compile_build"), "{counts:?}");
    assert!(counts.contains_key("styles"), "{counts:?}");
    assert!(!counts.contains_key("cascade"), "{counts:?}");
    // Selector matching re-runs only for the nodes the edit touched: the
    // paragraph's text, not the whole document.
    let matched = counts.get("match_node").copied().unwrap_or(0);
    assert!(matched <= 3, "{matched} nodes matched again: {counts:?}");
}

#[test]
fn a_reflow_confined_to_one_page_reuses_the_other_pages() {
    let main = document(12);
    let (mut world, _) = counted(&main);
    let before = pages(&world);
    assert!(before.pages.len() >= 6, "{} pages", before.pages.len());

    // A capital made small in a paragraph in the middle of the document,
    // which lies on one page: its lines change, but it keeps its number of
    // lines, so no page break moves.
    let range = find(&main, "Sentence 5 of paragraph 1 in section 6");
    world
        .edit_source("main.fol", range.start..range.start + 1, "s")
        .unwrap();
    let after = pages(&world);
    // What the test assumes of the layout: every page keeps its number of
    // lines, so no break moved.
    let lines = |p: &Pages| p.pages.iter().map(|p| p.lines.len()).collect::<Vec<_>>();
    assert_eq!(lines(&before), lines(&after), "the edit moved a page break");

    // The page itself is dressed as a box of the document; its body's
    // content is what the cache shares.
    let body = |p: &Page| {
        let body = p
            .fragment
            .items
            .iter()
            .find_map(|(_, item)| match item {
                FragmentItem::Group(body) => Some(body),
                _ => None,
            })
            .expect("a page holds its body");
        // Empty vectors share one pointer.
        assert!(!body.items.is_empty(), "an empty page");
        body.items.as_ptr()
    };
    let changed: Vec<usize> = before
        .pages
        .iter()
        .zip(&after.pages)
        .enumerate()
        .filter(|(_, (a, b))| body(a) != body(b))
        .map(|(i, _)| i)
        .collect();
    assert_eq!(changed.len(), 1, "pages laid out again: {changed:?}");
    let edited = changed[0];
    assert!(
        edited > 0 && edited + 1 < before.pages.len(),
        "the edit is in the middle of the document, on page {edited}"
    );
}

/// The content of a page's body, which the page cache shares between the
/// layouts that find the page there.
fn body_items(page: &Page) -> *const (folio::Point, FragmentItem) {
    page.fragment
        .items
        .iter()
        .find_map(|(_, item)| match item {
            FragmentItem::Group(body) => Some(body.items.as_ptr()),
            _ => None,
        })
        .expect("a page holds its body")
}

#[test]
fn the_pages_laid_out_first_are_not_laid_out_again() {
    let main = document(12);
    let (mut world, counts) = counted(&main);
    let before = pages(&world);
    assert!(before.pages.len() >= 6, "{} pages", before.pages.len());

    // A sentence added at the top reflows every page after the first.
    let at = find(&main, "Sentence 0 of paragraph 0 in section 0").start;
    world
        .edit_source("main.fol", at..at, "One more sentence that says little. ")
        .unwrap();
    counts.lock().unwrap().clear();
    let first = folio::pages_through(&world, Target::Pdf, None, 2)
        .unwrap()
        .unwrap();
    assert!(!first.complete);
    assert_eq!(first.pages.pages.len(), 3);
    // Laying out the first pages is not the `pages` query.
    assert!(!counts.lock().unwrap().contains_key("pages"), "{counts:?}");
    let after = pages(&world);
    assert_eq!(counts.lock().unwrap().get("pages"), Some(&1));
    assert!(
        after.changed(&before).len() > 3,
        "the edit reflowed the pages after"
    );
    // The query found the first pages in the page cache: their content is
    // shared, not laid out again.
    for (i, page) in first.pages.pages.iter().enumerate() {
        assert_eq!(page, &after.pages[i]);
        assert_eq!(body_items(page), body_items(&after.pages[i]), "page {i}");
    }
}

#[test]
fn an_edit_that_forces_a_full_reparse_reuses_calls_of_unchanged_closures() {
    // A file with a remark on a passage is parsed again in full after every
    // edit (#241, SPEC §12.5). The items an edit leaves alone, here one that
    // types an unbalanced `]`,
    // keep their spans, so the calls of `g`, defined in the edited file,
    // and of `f`, from another file, are reused.
    let main = "#import \"lib.fol\": f\n\n\
                #let g(x) = x + 1\n\n\
                #g(2) and #f(3).\n\n\
                Some text here.\n\n\
                More text /*{after}? why */.\n";
    let (mut world, counts) = counted(main);
    world.set_source("lib.fol", "#let f(x) = x * 2\n").unwrap();
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    assert!(!compiled.has_errors(), "{:?}", compiled.diagnostics);
    assert!(counts.lock().unwrap().contains_key("call_closure"));

    for (needle, with) in [("Some", "]"), ("#let", "] "), ("More", "]] ")] {
        counts.lock().unwrap().clear();
        let at = world
            .source("main.fol")
            .unwrap()
            .text()
            .find(needle)
            .unwrap();
        let reparsed = world.edit_source("main.fol", at..at, with).unwrap();
        let len = world.source("main.fol").unwrap().text().len();
        assert_eq!(
            reparsed,
            0..len,
            "{with:?} before {needle:?}: a full reparse"
        );
        folio::compile(&world, Target::Pdf, None).unwrap();
        let counts = counts.lock().unwrap();
        // The edit reached the output.
        assert!(counts.contains_key("compile_build"), "{counts:?}");
        assert!(!counts.contains_key("call_closure"), "{with:?}: {counts:?}");
    }

    // A change to the closure itself still runs its call again.
    counts.lock().unwrap().clear();
    let at = world
        .source("main.fol")
        .unwrap()
        .text()
        .find("x + 1")
        .unwrap();
    world.edit_source("main.fol", at..at + 5, "x + 2]").unwrap();
    folio::compile(&world, Target::Pdf, None).unwrap();
    assert_eq!(counts.lock().unwrap().get("call_closure"), Some(&1));
}

/// Styling finds where a call wrote its fields in the call's syntax (#372),
/// for its diagnostics: here the raw colour's warning. An edit that leaves
/// the document as it was, such as one in a comment, still does not style
/// the build again.
#[test]
fn a_comment_edit_does_not_restyle_fields_written_in_calls() {
    let main = "// A note to self.\n\n\
                Read #styled(font-weight: 700)[this] first.\n\n\
                #figure(width: 50%, override: (space-after: 4pt, fill: rgb(\"ffff00\")))[Body][Caption]\n";
    let (mut world, counts) = counted(main);
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    assert!(
        compiled
            .diagnostics
            .iter()
            .any(|d| d.message.starts_with("a raw colour for `fill`")),
        "{:?}",
        compiled.diagnostics
    );
    assert_eq!(counts.lock().unwrap().get("styles"), Some(&1));
    assert_eq!(counts.lock().unwrap().get("calls_in"), Some(&1));
    counts.lock().unwrap().clear();

    let range = find(main, "note");
    world.edit_source("main.fol", range, "memo").unwrap();
    folio::compile(&world, Target::Pdf, None).unwrap();
    let counts = counts.lock().unwrap();
    assert_eq!(counts.get("styles"), None, "{counts:?}");
}

#[test]
fn a_page_inserted_earlier_only_dresses_the_mirrored_pages_after_it_again() {
    // A two-sided document whose sections each start a page: a section
    // inserted at the start moves every page after it to the other side,
    // where the master is mirrored but its body as wide (SPEC §2.3).
    let main = document(6);
    let (mut world, _) = counted(&main);
    world
        .set_source(
            "main.fsty",
            &format!(
                "{SHEET}page {{ sides: two; margin-inner: 25mm; }}\n\
                 heading {{ break-before: page; }}\n"
            ),
        )
        .unwrap();
    let before = pages(&world);
    assert!(before.pages.len() >= 6, "{} pages", before.pages.len());
    world
        .edit_source("main.fol", 0..0, "= Preface\n\nA short preface.\n\n")
        .unwrap();
    let after = pages(&world);
    assert_eq!(after.pages.len(), before.pages.len() + 1);
    // Every page but the first, whose leading spaces were kept, is the page
    // it was, on the other side: its body is shared, placed elsewhere.
    for (i, old) in before.pages.iter().enumerate().skip(1) {
        let new = &after.pages[i + 1];
        assert_ne!(new.master.inner_right, old.master.inner_right, "page {i}");
        assert_eq!(new.master.body.size, old.master.body.size, "page {i}");
        assert_eq!(
            body_items(new),
            body_items(old),
            "page {i} was broken again"
        );
        // Its lines are those it had, of paragraphs two later: the
        // inserted heading and paragraph come before them.
        let shifted: Vec<(usize, usize)> = old
            .lines
            .iter()
            .map(|l| (l.paragraph + 2, l.line))
            .collect();
        let lines: Vec<(usize, usize)> = new.lines.iter().map(|l| (l.paragraph, l.line)).collect();
        assert_eq!(lines, shifted, "page {i}");
        let origin = |p: &Page| {
            p.fragment
                .items
                .iter()
                .find_map(|(pos, item)| matches!(item, FragmentItem::Group(_)).then_some(*pos))
                .unwrap()
        };
        assert_ne!(origin(new), origin(old), "page {i} kept its place");
        assert_ne!(
            after.hashes[i + 1],
            before.hashes[i],
            "page {i} kept its hash"
        );
    }
}

#[test]
fn an_edit_on_page_3_of_100_breaks_only_its_page_again() {
    // A hundred sections, each a heading and a paragraph on a page of its
    // own.
    let mut main = String::new();
    for s in 0..100 {
        main.push_str(&format!("= Section {s}\n\n"));
        for w in 0..12 {
            main.push_str(&format!("Sentence {w} of section {s} says little. "));
        }
        main.push_str("\n\n");
    }
    let (mut world, _) = counted(&main);
    world
        .set_source(
            "main.fsty",
            &format!("{SHEET}heading {{ break-before: page; }}\n"),
        )
        .unwrap();
    let before = pages(&world);
    assert_eq!(before.pages.len(), 100);
    // Words added to the third section's paragraph: its page gains a line,
    // and no break moves on any other page.
    let at = find(&main, "Sentence 11 of section 2 says little. ").end;
    world
        .edit_source(
            "main.fol",
            at..at,
            "And a few words more on the third page. ",
        )
        .unwrap();
    let after = pages(&world);
    assert_eq!(after.pages.len(), 100);
    let changed: Vec<usize> = (0..100)
        .filter(|&i| body_items(&before.pages[i]) != body_items(&after.pages[i]))
        .collect();
    assert_eq!(changed, vec![2], "pages broken again");
}

/// The pages of a world laid out through `cache`, which keeps what the
/// flow made of each top-level block.
fn paginate(world: &World, cache: &folio::layout::PageCache) -> Pages {
    let text = folio::text(world, Target::Pdf, None).unwrap().unwrap();
    let styled = folio::styles(world, Target::Pdf, None).unwrap().unwrap();
    let lines = folio::lines(world, Target::Pdf, None).unwrap().unwrap();
    let fonts = folio::fonts(world).unwrap();
    folio::layout::paginate(
        &text,
        &lines,
        &styled,
        &fonts,
        &folio::layout::Cache::new(),
        cache,
        folio::layout::Regions::default(),
    )
}

#[test]
fn a_one_word_edit_builds_the_flow_of_its_top_level_block_again() {
    let main = document(6);
    let (mut world, _) = counted(&main);
    let cache = folio::layout::PageCache::new();
    let before = paginate(&world, &cache);
    let first = cache.flow_stats();
    assert_eq!(first.reused, 0);
    assert!(first.built >= 6, "{first:?}");
    // A word of the middle paragraph of the fourth section: the blocks
    // before and after it read the same, and start from the same state.
    let at = find(&main, "Sentence 5 of paragraph 1 in section 3").start;
    world
        .edit_source("main.fol", at..at + "Sentence".len(), "Statement")
        .unwrap();
    let after = paginate(&world, &cache);
    let second = cache.flow_stats();
    assert_eq!(second.built - first.built, 1, "{second:?}");
    assert_eq!(second.reused, first.built - 1);
    assert_ne!(after, before);
    // What it takes from the earlier flow is what a flow built anew makes.
    assert_eq!(after, paginate(&world, &folio::layout::PageCache::new()));
}

#[test]
fn a_style_edit_lays_the_flow_out_as_a_fresh_cache_does() {
    let main = format!(
        "{}#figure(class: \"wrap\")[#rule()]\n\n{}",
        document(2),
        document(2)
    );
    let (mut world, _) = counted(&main);
    let cache = folio::layout::PageCache::new();
    paginate(&world, &cache);
    for rules in [
        "figure.wrap { placement: wrap; }\n",
        "figure.wrap { placement: wrap; }\ndoc { wrap-clear: none; }\n",
        "doc { widows: 3; orphans: 3; }\n",
        "heading { keep-with-next: false; space-before: 20pt; }\n",
    ] {
        world
            .set_source("main.fsty", &format!("{SHEET}{rules}"))
            .unwrap();
        assert_eq!(
            paginate(&world, &cache),
            paginate(&world, &folio::layout::PageCache::new()),
            "{rules}"
        );
    }
}

/// Figures beside their own paragraphs (SPEC §7.7, D-1778-1): the pages
/// before an edit are reused, and every edit and style gives the pages a
/// fresh cache does, a figure level with a line after its page's end
/// included.
#[test]
fn figures_beside_their_paragraphs_are_as_a_fresh_cache_lays_them_out() {
    let figure = "#figure(class: \"wrap\")[#rule()][Caption]";
    let main = document(4)
        .replace(
            "Sentence 0 of paragraph 1 in",
            &format!("{figure}Opening of"),
        )
        .replace("Sentence 7 of", &format!("Sentence{figure} 7 of"));
    let (mut world, _) = counted(&main);
    let cache = folio::layout::PageCache::new();
    for rules in [
        "figure.wrap { placement: wrap; }\n",
        "figure.wrap { placement: wrap; wrap-align: anchor-line; }\n",
        "figure.wrap { placement: wrap; wrap-align: anchor-line; align-point: center; }\n",
        "figure.wrap { placement: wrap; wrap-align: anchor-line; align-point: baseline(caption); }\n",
    ] {
        world
            .set_source("main.fsty", &format!("{SHEET}{rules}"))
            .unwrap();
        for word in [
            "Sentence 3 of paragraph 2 in section 3",
            "Sentence 1 of paragraph 0 in section 0",
            "says little. Sentence 9",
        ] {
            let before = paginate(&world, &cache);
            let at = find(&main, word).start;
            for (from, to) in [
                ("", "Some longer words come first. "),
                ("Some longer words come first. ", ""),
            ] {
                world
                    .edit_source("main.fol", at..at + from.len(), to)
                    .unwrap();
                let pages = paginate(&world, &cache);
                assert_eq!(
                    pages,
                    paginate(&world, &folio::layout::PageCache::new()),
                    "{rules} {word} {to:?}"
                );
                if from.is_empty() && word.ends_with("section 3") {
                    assert_eq!(pages.hashes[0], before.hashes[0], "{rules}");
                }
            }
        }
    }
}

/// Margin notes that move on to a page of another master (SPEC §7.6,
/// D-1963-1): an edit on the page of their anchors that moves one over, or
/// back, gives the pages a fresh cache does, and keeps the pages after.
#[test]
fn notes_moved_to_a_page_of_another_master_are_as_a_fresh_cache_sets_them() {
    let words = |word: &str, n: usize| format!("{word} ").repeat(n);
    let main = format!(
        "#section(class: \"wide\")[\nAnchor#sidenote[Long {}]#sidenote[Next {}] here.\n]\n\n\
         #section(class: \"plain\")[\nLanding#sidenote[Own.] here.\n\n{}\n]\n",
        words("filling", 30),
        words("moving", 30),
        words("Some body text.", 400),
    );
    let sheet = format!(
        "{SHEET}page {{ margin-outer: 45mm; margin-column: outer, width 34mm, gap 5mm; }}\n\
         page.wide {{ page-size: A5 landscape; margin-outer: 60mm; \
         margin-column: outer, width 48mm, gap 6mm; }}\n\
         section.wide {{ break-before: page(wide); }}\n\
         section.plain {{ break-before: page(default); }}\n"
    );
    let (mut world, _) = counted(&main);
    world.set_source("main.fsty", &sheet).unwrap();
    let cache = folio::layout::PageCache::new();
    let start = paginate(&world, &cache);
    assert!(start.pages.len() > 2, "{}", start.pages.len());
    let at = find(&main, "Long ").end;
    let more = words("filling", 60);
    for (from, to) in [("", more.as_str()), (more.as_str(), "")] {
        world
            .edit_source("main.fol", at..at + from.len(), to)
            .unwrap();
        let pages = paginate(&world, &cache);
        assert_eq!(pages, paginate(&world, &folio::layout::PageCache::new()));
        // The second note is on the next page only while the first is long.
        assert_eq!(pages.hashes[1] == start.hashes[1], to.is_empty());
        assert_eq!(pages.hashes[2..], start.hashes[2..]);
    }
}

/// A footnote that continues on pages of other masters (SPEC §7.8,
/// D-1967-1): an edit of its start that moves where it continues gives the
/// pages a fresh cache does, and one that leaves that alone keeps the pages
/// after.
#[test]
fn notes_continued_on_a_page_of_another_master_are_as_a_fresh_cache_sets_them() {
    let words = |word: &str, n: usize| format!("{word} ").repeat(n);
    let main = format!(
        "#section(class: \"wide\")[\nAnchor#footnote[Long {}] here.\n]\n\n\
         #section(class: \"plain\")[\nLanding here.\n\n{}\n]\n",
        words("Some note text.", 230),
        words("Some body text.", 600),
    );
    let sheet = format!(
        "{SHEET}page.wide {{ page-size: A5 landscape; }}\n\
         section.wide {{ break-before: page(wide); }}\n\
         section.plain {{ break-before: page(default); }}\n"
    );
    let (mut world, _) = counted(&main);
    world.set_source("main.fsty", &sheet).unwrap();
    let cache = folio::layout::PageCache::new();
    let start = paginate(&world, &cache);
    assert!(start.pages.len() > 3, "{}", start.pages.len());
    let at = find(&main, "Long ").end;
    let more = words("filling", 40);
    for (from, to, same) in [
        ("", more.as_str(), false),
        (more.as_str(), "", true),
        // A word as wide as the one it takes the place of.
        ("Some", "Same", true),
        ("Same", "Some", true),
    ] {
        world
            .edit_source("main.fol", at..at + from.len(), to)
            .unwrap();
        let pages = paginate(&world, &cache);
        assert_eq!(pages, paginate(&world, &folio::layout::PageCache::new()));
        assert_eq!(pages.hashes[1] == start.hashes[1], same, "{to}");
    }
}

/// A heading or list item at a file's top level that uses none of the
/// file's variables is evaluated by a query of its own (#622): a word
/// edited in another paragraph re-evaluates the file, but not the items
/// whose syntax it left alone.
#[test]
fn a_word_edit_reuses_the_top_level_items_it_left_alone() {
    let mut main = String::new();
    for s in 0..6 {
        main.push_str(&format!("= Section {s} with $x^{s}$\n\n"));
        main.push_str(&format!(
            "- An item of section {s}\n- Another, $a + {s}$\n\n"
        ));
        main.push_str(&format!("A paragraph of section {s} says little.\n\n"));
    }
    let (mut world, counts) = counted(&main);
    let first = folio::document(&world, None).unwrap().unwrap();
    {
        let counts = counts.lock().unwrap();
        // Six headings and twelve items, each evaluated by its query and
        // structured by another (#647).
        assert_eq!(counts.get("eval_item"), Some(&18), "{counts:?}");
        assert_eq!(counts.get("model_element"), Some(&18), "{counts:?}");
        // The six sections, and the heading, list and paragraph of each,
        // each located on its own.
        assert_eq!(counts.get("located"), Some(&24), "{counts:?}");
        // The six paragraphs, each made by its own.
        assert_eq!(counts.get("made_paragraph"), Some(&6), "{counts:?}");
    }
    counts.lock().unwrap().clear();

    let range = find(&main, "says little");
    world
        .edit_source("main.fol", range.start..range.start + 4, "said")
        .unwrap();
    let second = folio::document(&world, None).unwrap().unwrap();
    let counts = counts.lock().unwrap();
    assert_eq!(counts.get("eval_file"), Some(&1), "{counts:?}");
    assert_eq!(counts.get("eval_item"), None, "{counts:?}");
    assert_eq!(counts.get("model_element"), None, "{counts:?}");
    // The edited paragraph is made again, and it and the section that
    // holds it are located again; the other blocks are found as they were.
    assert_eq!(counts.get("made_paragraph"), Some(&1), "{counts:?}");
    assert_eq!(counts.get("located"), Some(&2), "{counts:?}");
    assert_ne!(first, second);
    // As a fresh world makes it, with the same instance numbers; spans of
    // the edited paragraph are numbered otherwise by a reparse.
    let fresh = counted(&main.replacen("says little", "said little", 1)).0;
    let fresh = folio::document(&fresh, None).unwrap().unwrap();
    assert_eq!(fresh.repr(), second.repr());
    assert_eq!(instances(&fresh.root), instances(&second.root));
}

/// Each section of the document is styled by its own query (#647): a word
/// edit restyles the section it is in, and the styled tree is a fresh
/// world's.
#[test]
fn a_word_edit_restyles_only_its_section() {
    let mut main = String::from("A paragraph before the first heading.\n\n");
    for s in 0..6 {
        main.push_str(&format!("= Section {s}\n\n"));
        main.push_str(&format!("- An item of section {s}\n- Another\n\n"));
        main.push_str(&format!("A paragraph of section {s} says little.\n\n"));
        main.push_str(&format!("== Inside {s}\n\nMore of it.\n\n"));
    }
    let (mut world, counts) = counted(&main);
    folio::styles(&world, Target::Pdf, None).unwrap().unwrap();
    // The six top-level sections; those inside them are styled with them.
    assert_eq!(
        counts.lock().unwrap().get("styled_block"),
        Some(&6),
        "{counts:?}"
    );
    counts.lock().unwrap().clear();

    let range = find(&main, "section 3 says");
    world
        .edit_source("main.fol", range.end - 4..range.end, "said")
        .unwrap();
    let second = folio::styles(&world, Target::Pdf, None).unwrap().unwrap();
    assert_eq!(
        counts.lock().unwrap().get("styled_block"),
        Some(&1),
        "{counts:?}"
    );
    let fresh = counted(&main.replacen("section 3 says", "section 3 said", 1)).0;
    let fresh = folio::styles(&fresh, Target::Pdf, None).unwrap().unwrap();
    assert_eq!(styled(&fresh.root), styled(&second.root));
    assert_eq!(fresh.page, second.page);
}

/// Every node under `node`, depth first, by name, instance number and
/// style.
fn styled(node: &folio::style::StyledNode) -> Vec<(String, u64, folio::style::ComputedStyle)> {
    let mut out = vec![(
        format!("{:?}", node.name),
        node.location.instance,
        node.style.clone(),
    )];
    for child in &node.children {
        out.extend(styled(child));
    }
    out
}

/// Every element under `element`, depth first, by name and instance number.
fn instances(element: &folio::eval::Element) -> Vec<(String, u64)> {
    let mut out = vec![(element.name.to_string(), element.location.instance)];
    for (_, value) in element.fields.iter() {
        if let folio::eval::Value::Content(content) = value {
            for node in content.nodes() {
                if let folio::eval::Node::Element(child) = node {
                    out.extend(instances(child));
                }
            }
        }
    }
    out
}

/// A `let` or an import in a heading's or a list item's body binds for the
/// rest of the file, as the body opens no scope: such an item is evaluated
/// in place, and so is one that uses a variable of the file, or one whose
/// binding failed, which then fails without a second error (#622).
#[test]
fn top_level_items_that_bind_or_use_the_files_variables_are_evaluated_in_place() {
    let main = "- First #let x = 5\n\nValue: #x\n\n= Heading #let y = 7\n\nAgain: #y\n\n\
                - Uses #x and #y\n\n- Fails #let z = nope()\n\nUse: #z\n";
    let (world, _counts) = counted(main);
    let checked = folio::check(&world, Target::Pdf, None).unwrap();
    let errors: Vec<String> = checked
        .diagnostics
        .iter()
        .filter(|d| d.severity == folio::Severity::Error)
        .map(|d| d.message.to_string())
        .collect();
    assert_eq!(errors, ["unknown variable: nope"], "{errors:?}");
}

/// A world with `main` and `sheet` as its sources.
fn fresh(main: &str, sheet: &str) -> World {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("main.fol", main).unwrap();
    world.set_source("main.fsty", sheet).unwrap();
    world
}

#[test]
fn edits_to_formulas_lay_the_pages_out_as_a_fresh_world_does() {
    // A formula in running text and in a table's cell, in the third of
    // five sections.
    let mut main = document(2);
    main.push_str("= Formulas\n\nThe sum $x + y$ is small.\n\n");
    main.push_str(
        "#grid(column-tracks: (auto, 1fr))[\n  | $a$ | text |\n  | b | more text |\n]\n\n",
    );
    main.push_str(&document(2));
    let (mut world, _) = counted(&main);
    let mut sheet = SHEET.to_string();
    world.set_source("main.fsty", &sheet).unwrap();
    pages(&world);
    // Each edit keeps every paragraph's text and lines but the formula's.
    // Pages are compared by content, without sources, which another world
    // numbers otherwise.
    let mut source = main.clone();
    for (from, to) in [("$x + y$", "$y + x$"), ("$a$", "$a + b + c + d$")] {
        let at = find(&source, from);
        world.edit_source("main.fol", at.clone(), to).unwrap();
        source.replace_range(at, to);
        assert_eq!(
            pages(&world).hashes,
            pages(&fresh(&source, &sheet)).hashes,
            "{to}"
        );
    }
    for rule in ["math { color: #c00000; }\n", "math { font-size: 20pt; }\n"] {
        sheet.push_str(rule);
        world.set_source("main.fsty", &sheet).unwrap();
        assert_eq!(
            pages(&world).hashes,
            pages(&fresh(&source, &sheet)).hashes,
            "{rule}"
        );
    }
}

#[test]
fn a_document_of_one_section_reuses_the_blocks_inside_it() {
    // One section, which holds the paragraphs.
    let mut main = String::from("= Only section\n\n");
    for p in 0..8 {
        for w in 0..12 {
            main.push_str(&format!("Sentence {w} of paragraph {p} says little. "));
        }
        main.push_str("\n\n");
    }
    let (mut world, _) = counted(&main);
    let cache = folio::layout::PageCache::new();
    paginate(&world, &cache);
    let first = cache.flow_stats();
    let at = find(&main, "Sentence 5 of paragraph 3").start;
    world
        .edit_source("main.fol", at..at + "Sentence".len(), "Statement")
        .unwrap();
    let after = paginate(&world, &cache);
    let second = cache.flow_stats();
    assert!(second.reused > first.reused, "{first:?} {second:?}");
    assert_eq!(after, paginate(&world, &folio::layout::PageCache::new()));
}

#[test]
fn an_edit_outside_a_drawing_lays_no_drawing_out_again() {
    // SPEC §9.4: each drawing is memoised as a unit. An edit to the text
    // around two drawings finds both in the layout cache; an edit to one
    // drawing's label lays only that one out again.
    let main = "= Forces\n\nA block rests on a table.\n\n\
                #draw(unit: 1cm, alt: \"A block and its weight.\")[\n  \
                #shape(rect((0, 0), (3, 1.5)))\n  \
                #arrow((1.5, 0), (1.5, -1.5), label: [W])\n]\n\n\
                Its weight acts down.\n\n\
                #draw(unit: 1cm, alt: \"A slope.\")[\n  \
                #shape(polygon((0, 0), (5, 0), (5, 2)))\n  \
                #label((1, 0.3))[angle]\n]\n\n\
                The slope is rough.\n\n\
                #draw(unit: 10cm, alt: \"Too large.\")[\n  \
                #shape(rect((0, 0), (100, 100)))\n]\n";
    let (mut world, _) = counted(main);
    // The file, and the drawings' warnings, which a drawing from the cache
    // gives again.
    let build = |world: &World| {
        let compiled = folio::compile(world, Target::Pdf, None).unwrap();
        let warnings: Vec<String> = compiled
            .diagnostics
            .iter()
            .filter(|d| d.message.contains("drawing"))
            .map(|d| d.message.to_string())
            .collect();
        (compiled.output.expect("a PDF"), warnings)
    };
    let (_, warnings) = build(&world);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    let first = world.drawing_stats();
    assert_eq!((first.hits, first.misses), (0, 3), "{first:?}");

    let at = find(main, "Its weight").start;
    world
        .edit_source("main.fol", at..at + "Its".len(), "The")
        .unwrap();
    let edited = build(&world);
    let second = world.drawing_stats();
    assert_eq!(second.misses, first.misses, "{first:?} {second:?}");
    assert!(second.hits >= first.hits + 3, "{first:?} {second:?}");

    let main = main.replace("Its weight", "The weight");
    // What the cache gave is what a fresh world lays out.
    let (fresh, _) = counted(&main);
    assert_eq!(edited, build(&fresh));

    let at = find(&main, "angle").start;
    world
        .edit_source("main.fol", at..at + "angle".len(), "theta")
        .unwrap();
    build(&world);
    let third = world.drawing_stats();
    assert_eq!(third.misses, second.misses + 1, "{second:?} {third:?}");
}

#[test]
fn a_plot_samples_its_functions_without_memoising_each_sample() {
    // A plot's sample points move with every edit of the plot, so each
    // memoised sample would be an entry that a long-lived world keeps
    // (#901): the sampled function is called directly. (A closure it calls
    // is memoised as any call is.)
    let main = "#plot(x: (0, 4), y: (-1, 2))[\n  \
                #series(fn: t => calc.sin(t) + calc.exp(-t * t), domain: (0, 4))\n]\n";
    let calls = |main: &str| {
        let (world, counts) = counted(main);
        let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
        assert!(compiled.output.is_some());
        counts
            .lock()
            .unwrap()
            .iter()
            .filter(|(q, _)| q.split('(').next() == Some("call_closure"))
            .map(|(_, n)| *n)
            .sum::<usize>()
    };
    assert_eq!(calls(main), 0);
    // A helper the sampled function calls is memoised: one call per
    // sample, of the helper alone.
    let helper = "#let bump(t) = calc.exp(-t * t)\n\n\
                  #plot(x: (0, 4), y: (-1, 2))[\n  \
                  #series(fn: t => calc.sin(t) + bump(t), domain: (0, 4))\n]\n";
    let sampled = calls(helper);
    assert!(sampled > 0);
    // A plot whose function is the helper itself calls it directly.
    let direct = "#let bump(t) = calc.exp(-t * t)\n\n\
                  #plot(x: (0, 4), y: (-1, 2))[\n  \
                  #series(fn: bump, domain: (0, 4))\n]\n";
    assert_eq!(calls(direct), 0);
    // So is a bound one.
    let bound = "#let wave(t, k: 1) = calc.sin(k * t)\n\n\
                 #plot(x: (0, 4), y: (-1, 2))[\n  \
                 #series(fn: wave.with(k: 2), domain: (0, 4))\n]\n";
    assert_eq!(calls(bound), 0);
}

#[test]
fn locating_a_section_reads_the_sources_so_its_blocks_are_reclaimed() {
    // The blocks a section's `located` locates are interned at the
    // durability of what it read first, the project's sources, so salsa
    // reclaims them once stale in a long-lived world (#956). Adding a file
    // changes the sources and so locates the blocks again: without that
    // read, it would not, and every edit of a block would keep its copy.
    let main = "= Section\n\nOne paragraph.\n\nAnother paragraph.\n";
    let (mut world, counts) = counted(main);
    folio::compile(&world, Target::Pdf, None).unwrap();
    let located = |counts: &Counts| counts.lock().unwrap().get("located").copied().unwrap_or(0);
    let before = located(&counts);
    assert!(before > 0);
    world.set_source("notes.fol", "Notes.\n").unwrap();
    folio::compile(&world, Target::Pdf, None).unwrap();
    assert!(located(&counts) > before, "{:?}", counts.lock().unwrap());
}

/// A component whose element `gauge` draws a line, and a second one where
/// the property it declares, `tone`, is `dark` (SPEC §3.2).
struct Gauges;

impl folio_component::Component for Gauges {
    fn manifest(&self) -> folio_component::ComponentManifest {
        folio_component::ComponentManifest::new(
            folio_component::ComponentName::new("gauges").unwrap(),
            semver::Version::new(0, 0, 0),
            [Target::Pdf],
        )
    }

    fn declarations(&self) -> folio_component::Declarations {
        use folio_component::{
            Body, ContentKind, ElementKind, ElementSchema, GeneratorDecl, Name, PropertyDecl,
            PropertyType, QualifiedName, Value,
        };
        let name = |text: &str| Name::new(text).unwrap();
        let mut gauge = ElementSchema::new(name("gauge"), ElementKind::Block);
        gauge.body = Body::Content(ContentKind::Blocks);
        let mut out = folio_component::Declarations::new();
        out.elements = ecow::EcoVec::from([gauge]);
        out.properties = ecow::EcoVec::from([PropertyDecl::new(
            name("tone"),
            PropertyType::Keyword(ecow::EcoVec::from([name("light"), name("dark")])),
            Value::Keyword(name("light")),
        )]);
        out.generators = ecow::EcoVec::from([
            GeneratorDecl::new(name("gauge")).reading([QualifiedName::new("tone").unwrap()])
        ]);
        out
    }

    fn generate(
        &self,
        _: &str,
        _: &folio_component::Instance,
        cx: &mut dyn folio_component::GraphicCx,
    ) -> Option<folio_component::Graphic> {
        use folio_component::{Graphic, GraphicItem, Primitive, Value};
        let line = |y: f64| {
            GraphicItem::new(Primitive::Path {
                points: ecow::EcoVec::from([(0.0, y), (1.0, y)]),
                closed: false,
                smooth: false,
            })
        };
        let mut out = Graphic::new();
        out.push(line(0.0));
        if matches!(cx.property(None, "tone"), Some(Value::Keyword(k)) if k.as_str() == "dark") {
            out.push(line(1.0));
        }
        Some(out)
    }
}

#[test]
fn a_restyle_draws_again_only_the_generators_that_read_what_it_changed() {
    let counts = Counts::default();
    let sink = counts.clone();
    let mut registry = folio::WorldBuilder::first_party();
    registry.register(Gauges).unwrap();
    // `MANIFEST` ends in `[components]`.
    let manifest = format!("{MANIFEST}gauges = {{ version = \"0.0.0\" }}\n");
    let mut world = World::builder()
        .components(registry)
        .on_event(move |event| {
            if let Event::Execute { query } = event {
                *sink.lock().unwrap().entry(query.to_string()).or_default() += 1;
            }
        })
        .build(&manifest, None)
        .unwrap();
    world
        .set_source(
            "main.fol",
            "= Gauges\n\n#gauge(class: \"one\")[]\n\n#gauge(class: \"two\")[]\n",
        )
        .unwrap();
    world.set_source("main.fsty", SHEET).unwrap();
    let drawn = |counts: &Counts| {
        counts
            .lock()
            .unwrap()
            .iter()
            .filter(|(q, _)| q.split('(').next() == Some("drawing"))
            .map(|(_, n)| *n)
            .sum::<usize>()
    };
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    assert!(compiled.output.is_some(), "{:?}", compiled.diagnostics);
    assert_eq!(drawn(&counts), 2);

    // A property no generator declares: nothing is drawn again.
    counts.lock().unwrap().clear();
    world
        .set_source(
            "main.fsty",
            &format!("{SHEET}heading {{ color: #c0392b; }}\n"),
        )
        .unwrap();
    folio::compile(&world, Target::Pdf, None).unwrap();
    assert_eq!(drawn(&counts), 0, "{:?}", counts.lock().unwrap());

    // The declared property on one gauge: that gauge alone is drawn again.
    counts.lock().unwrap().clear();
    world
        .set_source(
            "main.fsty",
            &format!("{SHEET}heading {{ color: #c0392b; }}\ngauge.two {{ tone: dark; }}\n"),
        )
        .unwrap();
    folio::compile(&world, Target::Pdf, None).unwrap();
    assert_eq!(drawn(&counts), 1, "{:?}", counts.lock().unwrap());
}

/// An edit to a backdrop's look alone (SPEC §5.3) draws the block again,
/// in the flow and in a grid's cell, as a fresh world does: the backdrop
/// is a field of the text block, which the flow's and the grid's caches
/// key on.
#[test]
fn a_backdrop_edit_draws_its_block_again() {
    let main = format!(
        "#element example(title: content = none) {{\n  kind: block\n  body: blocks\n}}\n\n\
         {}#example(class: \"flow\", title: [Ball])[A ball falls.]\n\n\
         #grid(column-tracks: (1fr, 1fr))[\n  \
         #cell[#example(class: \"cell\", title: [Cup])[A cup stands.]]\n  \
         #cell[Beside it.]\n]\n\n{}",
        document(1),
        document(1)
    );
    let base = format!(
        "{SHEET}render example {{ header: field(title); body: slot(); \
         backdrop: shape(rect((0%, 0%), (100%, 100%)), class: \"frame\"); }}\n\
         example {{ padding: 6pt; backdrop-break: clone; }}\n"
    );
    let (mut world, _) = counted(&main);
    let mut before = None;
    for (class, fill) in [
        ("flow", "#ff0000"),
        ("flow", "#00ff00"),
        ("cell", "#0000ff"),
        ("cell", "#ffff00"),
    ] {
        let sheet = format!("{base}example.{class} > backdrop shape.frame {{ fill: {fill}; }}\n");
        world.set_source("main.fsty", &sheet).unwrap();
        let hashes = pages(&world).hashes;
        assert_eq!(
            hashes,
            pages(&fresh(&main, &sheet)).hashes,
            "{class} {fill}"
        );
        assert_ne!(Some(&hashes), before.as_ref(), "{class} {fill}");
        before = Some(hashes);
    }
}

/// The entry file of a deck a host composes from sources (#1383): it
/// includes each source, in `order`.
fn composed_main(order: &[usize]) -> String {
    order
        .iter()
        .map(|i| format!("#include \"part{i}.fol\"\n"))
        .collect()
}

/// Source `i` of a composed deck: a deck section of two slides, the
/// second labelled and built up in two steps.
fn composed_part(i: usize) -> String {
    format!(
        "= Activity {i} <act{i}>\n\n\
         #slide[\n  == The question of activity {i} <q{i}>\n\n  \
         The first slide of activity {i} says little about $v = u + a t$.\n]\n\n\
         #slide[\n  == Working for activity {i}\n\n  \
         A point of activity {i}.\n\n  #pause\n\n  \
         Another point of activity {i}.\n] <work{i}>\n\n"
    )
}

/// A world of a deck composed from `n` sources in memory.
fn composed(n: usize) -> World {
    let mut world = World::builder()
        .build(
            "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
             compiler = \"0.0.0\"\nlang = \"en\"\nstyles = [\"main.fsty\"]\n",
            None,
        )
        .unwrap();
    for i in 0..n {
        world
            .set_source(&format!("part{i}.fol"), &composed_part(i))
            .unwrap();
    }
    let order: Vec<usize> = (0..n).collect();
    world
        .set_source("main.fol", &composed_main(&order))
        .unwrap();
    world
        .set_source(
            "main.fsty",
            "doc { font: \"Source Serif 4\"; font-size: 20pt; }\n",
        )
        .unwrap();
    world
}

/// The display lists of every step of every slide of a world's deck, as
/// a host that opens it lays it out: slide by slide, each step's pages.
fn deck_lists(world: &World) -> Vec<Vec<folio_render::DisplayList>> {
    let mut deck = folio::live::Presentation::new(world, None)
        .unwrap()
        .expect("a deck");
    deck.prepare_all(world).unwrap();
    (0..deck.slides().slides.len())
        .map(|s| {
            let slide = deck.slide(s).unwrap();
            (1..=slide.step_count())
                .flat_map(|t| slide.at(t).lists.iter().map(|list| (**list).clone()))
                .collect()
        })
        .collect()
}

#[test]
fn an_edit_to_one_source_of_a_composed_deck_breaks_only_its_slide_again() {
    let mut world = composed(20);
    let before = deck_lists(&world);
    assert_eq!(before.len(), 40);
    let (pages, flow) = (world.page_stats(), world.flow_stats());
    // Words of the first slide of the eighth source, on one line still.
    let part = composed_part(7);
    let at = find(&part, "says little").start;
    world
        .edit_source("part7.fol", at..at + "says".len(), "tells")
        .unwrap();
    let after = deck_lists(&world);
    let changed: Vec<usize> = (0..40).filter(|&s| before[s] != after[s]).collect();
    assert_eq!(changed, vec![14], "slides that changed");
    // Every slide but the edited one is the page cache's, at each step:
    // one page is broken again, once for the step builds that share it.
    let (pages, flow) = (
        world.page_stats().misses - pages.misses,
        (
            world.flow_stats().built - flow.built,
            world.flow_stats().reused - flow.reused,
        ),
    );
    assert_eq!(pages, 1, "pages broken again");
    // The flows of the two step builds build only the edited source's
    // section again, and take the other nineteen from the flows before.
    assert!(
        flow.0 <= 2 && flow.0 + flow.1 == 40,
        "top-level blocks built and reused: {flow:?}"
    );
    assert_eq!(after, deck_lists(&fresh_composed(&world, 20)));
}

#[test]
fn a_reorder_of_two_sources_of_a_composed_deck_breaks_no_slide_again() {
    let mut world = composed(20);
    let before = deck_lists(&world);
    let (pages, flow) = (world.page_stats(), world.flow_stats());
    // The host swaps the fourth and thirteenth activities.
    let mut order: Vec<usize> = (0..20).collect();
    order.swap(3, 12);
    world
        .set_source("main.fol", &composed_main(&order))
        .unwrap();
    let after = deck_lists(&world);
    // Each slide is the one it was, in its new place: the slides before a
    // moved source's are kept although what follows them changed.
    let moved: Vec<_> = order
        .iter()
        .flat_map(|&i| [&before[2 * i], &before[2 * i + 1]])
        .collect();
    assert_eq!(after.iter().collect::<Vec<_>>(), moved);
    assert_eq!(
        world.page_stats().misses - pages.misses,
        0,
        "pages broken again"
    );
    // Only the two moved sections are built again in the step builds'
    // flows, since their paragraphs moved in the text; the other eighteen
    // are taken from the flows before.
    let built = world.flow_stats().built - flow.built;
    let reused = world.flow_stats().reused - flow.reused;
    assert!(
        built <= 4 && built + reused == 40,
        "top-level blocks built and reused: {built}, {reused}"
    );
    let mut fresh = composed(20);
    fresh
        .set_source("main.fol", &composed_main(&order))
        .unwrap();
    assert_eq!(after, deck_lists(&fresh));
}

/// A fresh world of the sources of `world`, a composed deck of `n`.
fn fresh_composed(world: &World, n: usize) -> World {
    let mut fresh = composed(n);
    for i in 0..n {
        let path = format!("part{i}.fol");
        fresh
            .set_source(&path, world.source(&path).unwrap().text())
            .unwrap();
    }
    fresh
}

#[test]
fn a_label_names_the_slide_a_host_jumps_to_in_a_composed_deck() {
    let mut world = composed(20);
    let at = |world: &World, label: &str| folio::live::labelled_slide(world, None, label).unwrap();
    // A `#slide`'s own label, an element's on a slide, and a deck
    // section's heading, whose first slide it names.
    assert_eq!(at(&world, "work5"), Some(11));
    assert_eq!(at(&world, "q5"), Some(10));
    assert_eq!(at(&world, "<q5>"), Some(10));
    assert_eq!(at(&world, "act5"), Some(10));
    assert_eq!(at(&world, "act99"), None);
    // The labels follow their sources when the host reorders them.
    let mut order: Vec<usize> = (0..20).collect();
    order.swap(5, 0);
    world
        .set_source("main.fol", &composed_main(&order))
        .unwrap();
    assert_eq!(at(&world, "work5"), Some(1));
    assert_eq!(at(&world, "act0"), Some(10));
    // A section that holds no slide names none.
    world
        .set_source(
            "main.fol",
            &format!("= Empty <empty>\n\n{}", composed_main(&order)),
        )
        .unwrap();
    assert_eq!(at(&world, "empty"), None);
    assert_eq!(at(&world, "act5"), Some(0));
}

/// Setting page numbers takes further layout passes (SPEC §2.3), which
/// style and select nothing again.
#[test]
fn a_layout_pass_does_not_style_the_document_again() {
    let plain = document(8);
    let numbered = format!("{plain}\nSee page #ref(<last>, form: \"page\").\n\n= Last <last>\n");
    let unnumbered = format!("{plain}\nSee page #ref(<last>).\n\n= Last <last>\n");
    let counts_of = |main: &str| {
        let (world, counts) = counted(main);
        pages(&world);
        let counts = counts.lock().unwrap();
        ["styled_block", "match_node", "text"].map(|q| counts.get(q).copied().unwrap_or(0))
    };
    let [blocks, nodes, once] = counts_of(&unnumbered);
    let [again, rematched, passes] = counts_of(&numbered);
    assert!(passes > once, "{passes} passes");
    assert_eq!((again, rematched), (blocks, nodes));
}

/// The line that closes a template keeps with the row above it (SPEC §5.3,
/// D-1939-1): lines added and removed above the break, and the total
/// itself, move it as a fresh cache does, and an edit after it leaves its
/// pages alone.
#[test]
fn a_closing_line_is_kept_as_a_fresh_cache_keeps_it() {
    let sheet = format!(
        "{SHEET}render task {{ body: stack(grid(\"1\", slot(), columns: 8mm 1fr)) \
         box(\"(Total)\") if field(total); }}\n\
         task > stack > grid {{ row-breakable: true; }}\n"
    );
    let task = "#task(total: true)[First.\n\nSecond.\n\nThird.\n\nLast.]\n\n";
    let main = format!(
        "#element task(total: bool = false) {{ kind: block\n body: blocks }}\n\n\
         Top.\n\n{}{}",
        task.repeat(12),
        document(1)
    );
    let (mut world, _) = counted(&main);
    world.set_source("main.fsty", &sheet).unwrap();
    let cache = folio::layout::PageCache::new();
    let mut text = main.clone();
    let mut moved = std::collections::HashSet::new();
    let mut check = |world: &World, what: &str| {
        let pages = paginate(world, &cache);
        assert_eq!(
            pages,
            paginate(world, &folio::layout::PageCache::new()),
            "{what}"
        );
        moved.insert(pages.hashes.clone());
        pages
    };
    check(&world, "as written");
    // Lines added above the breaks, one after another.
    for n in 0..8 {
        let at = find(&text, "Top.").end;
        world.edit_source("main.fol", at..at, "\n\nMore.").unwrap();
        text.insert_str(at, "\n\nMore.");
        check(&world, &format!("line {n}"));
        // A total less, and back.
        for (from, to) in [
            ("total: true", "total: false"),
            ("total: false", "total: true"),
        ] {
            let at = text.rfind(from).or(text.find(from)).unwrap();
            world
                .edit_source("main.fol", at..at + from.len(), to)
                .unwrap();
            text.replace_range(at..at + from.len(), to);
            check(&world, to);
        }
    }
    let before = check(&world, "before");
    let at = find(&text, "Sentence 9 of paragraph 2");
    world.edit_source("main.fol", at, "Words").unwrap();
    let after = check(&world, "an edit after the totals");
    assert_eq!(before.hashes[0], after.hashes[0]);
    assert!(moved.len() > 8);
}
