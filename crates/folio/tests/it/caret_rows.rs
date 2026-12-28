//! Up and Down through tables, and the stops at the ends of inline
//! formulas (SPEC §12.4, #2027).

use folio::caret::CaretMap;
use folio::{Target, World};

use super::support;

const MANIFEST: &str = "[components]\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en\"\nstyles = [\"main.fsty\"]\n";

const SHEET: &str = "page { page-size: (100mm, 80mm); margin-inner: 10mm; margin-outer: 10mm; }\n\
                     doc { font: \"New Computer Modern\"; font-size: 10pt; }\n\
                     .two { columns: 2; column-gap: 12pt; }\n";

fn map(text: &str) -> CaretMap {
    let world: World = support::world(MANIFEST, &[("main.fsty", SHEET), ("main.fol", text)]);
    let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    let fragments: Vec<_> = pages.pages.iter().map(|p| &p.fragment).collect();
    CaretMap::new(&world, &fragments)
}

/// The words of `text` a caret comes past from before the word `from`,
/// going down or up with the place across it had there.
fn way(text: &str, from: &str, down: bool) -> Vec<String> {
    let map = map(text);
    let mut at = map.at("main.fol", text.find(from).unwrap()).unwrap();
    let x = map.stop(at).unwrap().x;
    let mut out = Vec::new();
    while let Some(to) = if down { map.down(at, x) } else { map.up(at, x) } {
        assert!(out.len() < 60, "{from} goes round: {out:?}");
        at = to;
        let offset = map.stop(at).unwrap().offset;
        let edge = |c: char| !c.is_alphanumeric();
        let start = text[..offset].rfind(edge).map_or(0, |i| i + 1);
        let end = text[offset..].find(edge).map_or(text.len(), |i| offset + i);
        out.push(text[start..end].to_owned());
    }
    out
}

const TABLE: &str = "Before the table is a line of words here.\n\n\
    #grid(column-tracks: (1fr, 1fr))[\n\
    \x20 | A1 | B1 |\n\
    \x20 | A2 | B2 is a cell of several words that goes on over lines |\n\
    \x20 | A3 | B3 |\n\
    ]\n\n\
    After the table is a line of words here.\n";

#[test]
fn down_and_up_stay_in_a_tables_column() {
    let down = way(TABLE, "A1", true);
    assert_eq!(down, ["A2", "A3", "After"]);
    let up = way(TABLE, "A3", false);
    assert_eq!(up, ["A2", "A1", "Before"]);
    // Through the lines of a cell, one by one.
    let down = way(TABLE, "B1", true);
    assert_eq!(down[0], "B2");
    assert_eq!(down[down.len() - 2], "B3");
    assert!(down.len() > 4, "{down:?}");
    let up = way(TABLE, "B3", false);
    assert_eq!(up.len(), down.len());
    assert_eq!(up[up.len() - 3..up.len() - 1], ["B2", "B1"]);
}

#[test]
fn a_table_is_entered_in_the_cell_under_the_caret() {
    assert_eq!(way(TABLE, "words here", true)[0], "B1");
    assert_eq!(way(TABLE, "Before", true)[0], "A1");
    let last = TABLE.rfind("words here").unwrap();
    let text = format!("{}wordz{}", &TABLE[..last], &TABLE[last + 5..]);
    assert_eq!(way(&text, "wordz", false)[0], "B3");
}

#[test]
fn down_goes_past_empty_cells_spans_and_nested_tables() {
    let text = "#grid(column-tracks: (1fr, 1fr))[\n\
        \x20 | A1 | B1 |\n\
        \x20 | #cell(colspan: 2)[Wide] |\n\
        \x20 | A3 | #cell[Top\n\n#grid(column-tracks: (1fr, 1fr))[\n| in1 | in2 |\n| in3 | in4 |\n]\n] |\n\
        \x20 |  | B4 |\n]\n\nEnd\n";
    assert_eq!(way(text, "A1", true), ["Wide", "A3", "", "End"]);
    assert_eq!(
        way(text, "B1", true),
        ["Wide", "Top", "in1", "in3", "B4", "End"]
    );
    assert_eq!(way(text, "B4", false)[..4], ["in3", "in1", "Top", "Wide"]);
}

#[test]
fn down_goes_on_with_the_table_on_the_next_page() {
    let mut text = String::from("#grid(column-tracks: (1fr, 1fr))[\n");
    for i in 0..25 {
        text.push_str(&format!("  | A{i:02} | B{i:02} |\n"));
    }
    text.push_str("]\n\nEnd\n");
    let map = map(&text);
    assert!(map.stops().last().unwrap().page > 0, "over pages");
    let rows = |c: char| (1..25).map(move |i| format!("{c}{i:02}"));
    let wanted: Vec<_> = rows('B').chain(["End".to_owned()]).collect();
    assert_eq!(way(&text, "B00", true), wanted);
    let wanted: Vec<_> = (0..24).rev().map(|i| format!("A{i:02}")).collect();
    assert_eq!(way(&text, "A24", false), wanted);
}

#[test]
fn a_table_shown_twice_is_left_for_the_text_between() {
    let text = "#let t = [#grid(column-tracks: (1fr, 1fr))[\n| A1 | B1 |\n| A2 | B2 |\n]]\n\
        #t\n\nBetween\n\n#t\n\nEnd\n";
    assert_eq!(way(text, "A1", true)[..2], ["A2", "Between"]);
}

/// The offsets of the stops of `text`'s lines, with the places across that
/// they stand at.
fn stops(text: &str) -> Vec<(usize, usize, f64)> {
    map(text)
        .stops()
        .iter()
        .map(|s| (s.offset, s.line, s.x.to_pt()))
        .collect()
}

#[test]
fn a_formula_that_starts_or_ends_its_line_has_a_stop_there() {
    for formula in [
        "$a + b$",
        "$a/b$",
        "$(a/b)/(c/d)$",
        "$x^2$",
        "$sqrt(x)$",
        "$:tex \\frac{a}{b}$",
    ] {
        let text = format!("{formula} starts this and ends it {formula}\n\nNext\n");
        let found = stops(&text);
        let one = |offset: usize| {
            let at: Vec<_> = found.iter().filter(|s| s.0 == offset).collect();
            assert_eq!(at.len(), 1, "{formula} at {offset}: {found:?}");
            *at[0]
        };
        let (first, starts) = (one(0), one(formula.len()));
        let second = text.rfind(formula).unwrap();
        let (before, last) = (one(second), one(second + formula.len()));
        assert_eq!(
            (first.1, starts.1),
            (before.1, last.1),
            "{formula} on one line"
        );
        assert!(
            first.2 < starts.2 && before.2 < last.2,
            "{formula}: {found:?}"
        );
        // None inside it.
        assert!(
            !found.iter().any(|s| 0 < s.0 && s.0 < formula.len()),
            "{formula}"
        );
    }
}

#[test]
fn a_formula_alone_in_a_cell_has_stops_and_one_in_code_none() {
    let text = "#grid(column-tracks: 2)[\n| $x$ | b |\n| $y$ | d |\n]\n";
    assert_eq!(way(text, "$x$", true).len(), 1);
    let text = "#let v = $v$\nThe speed is #v\n";
    let at = text.find("$v$").unwrap();
    assert!(stops(text).iter().all(|s| s.0 < at || at + 3 < s.0));
}

#[test]
fn bold_text_beside_a_formula_adds_no_second_stop_in_one_place() {
    let text = "*bold*$x$ here\n";
    let found = stops(text);
    let mut xs: Vec<f64> = found.iter().map(|s| s.2).collect();
    xs.dedup_by(|a, b| (*a - *b).abs() < 0.01);
    assert_eq!(xs.len(), found.len(), "{found:?}");
}

#[test]
fn a_loops_rows_and_tables_are_gone_through_as_the_page_shows_them() {
    let text = "#grid(column-tracks: 2)[\n#for i in range(3) [\n| A | B |\n]\n]\n\nEnd\n";
    assert_eq!(way(text, "A", true), ["A", "A", "End"]);
    let map = map(text);
    let b = map.at("main.fol", text.find("B").unwrap()).unwrap();
    assert_eq!(map.up(b, map.stop(b).unwrap().x), None);
    // Of a table in a loop, the text before the next copy on a later page.
    let round = |filler: &str| {
        format!(
            "#for i in (1, 2) [\nIntro\n\n{filler}#grid(column-tracks: 2)[\n| A | B |\n| C | D |\n]\n]\n\nEnd\n"
        )
    };
    let long = "A paragraph that fills the page with its many words. ".repeat(6) + "\n\n";
    let way = |text: &str| way(text, "B |", true);
    assert_eq!(way(&round(&long))[..2], ["D", "Intro"]);
    // On one page the copies follow each other, and the text after them.
    let short = round("");
    let after = way(&short);
    assert_eq!(after[0], "D");
    assert_eq!(after.last().unwrap(), "End");
}

#[test]
fn down_keeps_its_column_over_columns_of_text() {
    let mut text = String::from(
        "#element set() {\n  kind: block\n  body: blocks\n}\n\n#set(class: \"two\")[\n#grid(column-tracks: (1fr, 1fr))[\n",
    );
    for i in 0..30 {
        text.push_str(&format!("| A{i:02} | B{i:02} |\n"));
    }
    text.push_str("]\n]\n\nEnd\n");
    let last = map(&text);
    let stops = last.stops();
    assert!(stops[stops.len() - 1].page > 0, "over pages");
    for c in ['A', 'B'] {
        let mut wanted: Vec<_> = (1..30).map(|i| format!("{c}{i:02}")).collect();
        wanted.push("End".to_owned());
        assert_eq!(way(&text, &format!("{c}00"), true), wanted);
        let wanted: Vec<_> = (0..29).rev().map(|i| format!("{c}{i:02}")).collect();
        assert_eq!(way(&text, &format!("{c}29"), false), wanted);
    }
}

#[test]
fn a_repeated_header_row_is_passed() {
    let mut text = String::from("#grid(column-tracks: 2)[\n| H | K |\n|---|\n");
    for i in 0..12 {
        text.push_str(&format!("| A{i:02} | B{i:02} |\n"));
    }
    text.push_str("]\n");
    let wanted: Vec<_> = (1..12).map(|i| format!("B{i:02}")).collect();
    assert_eq!(way(&text, "B00", true), wanted);
}

#[test]
fn copies_of_a_formula_in_a_row_have_stops_of_their_own() {
    let text = "#let u = [$x$]\n#grid(column-tracks: 3)[\n| #u | text | #u |\n]\n";
    let found = stops(text);
    let end = text.find("$x$").unwrap() + 3;
    let ends: Vec<_> = found.iter().filter(|s| s.0 == end).collect();
    assert_eq!(ends.len(), 2, "{found:?}");
    assert_ne!(ends[0].1, ends[1].1);
}

#[test]
fn a_formula_alone_in_a_right_to_left_cell_reads_from_the_right() {
    let text = "שלום מים\n\n$a + b$\n";
    let found = stops(text);
    let at = text.find('$').unwrap();
    let x = |offset| found.iter().find(|s| s.0 == offset).unwrap().2;
    assert!(x(at) > x(at + "$a + b$".len()), "{found:?}");
}

#[test]
fn a_very_narrow_cell_is_left_too() {
    let text = "#grid(column-tracks: (0.3pt, 1fr))[\n| a | b |\n| c | d |\n]\n\nEnd\n";
    for from in ["a |", "b |", "c |", "d |"] {
        way(text, from, true);
        way(text, from, false);
    }
}

#[test]
fn a_cell_of_text_written_elsewhere_is_left_as_any_other() {
    let text =
        "#let v = [Yes]\n\nIntro\n\n#grid(column-tracks: 2)[\n| #v | b |\n| a | #v |\n]\n\nEnd\n";
    let map = map(text);
    let yes = text.find("Yes").unwrap();
    let first = map.at("main.fol", yes).unwrap();
    let last = (first..map.len())
        .rev()
        .find(|&i| map.stop(i).unwrap().offset == yes)
        .unwrap();
    assert_ne!(first, last, "shown twice");
    let word = |at: Option<usize>| {
        let line = map.stop(at.unwrap()).unwrap().line;
        let start = map.stops().iter().find(|s| s.line == line).unwrap();
        &text[start.offset..][..2]
    };
    let x = |i| map.stop(i).unwrap().x;
    assert_eq!(word(map.down(last, x(last))), "En");
    assert_eq!(word(map.up(first, x(first))), "In");
}

#[test]
fn copies_of_a_formula_on_one_line_each_have_stops() {
    for v in ["$u$", "$i$", "$a/b$"] {
        let text = format!("#let v = [{v}]\n\nSpeeds #v and #v\n");
        let found = stops(&text);
        let at = text.find('$').unwrap();
        for offset in [at, at + v.len()] {
            let xs: Vec<_> = found.iter().filter(|s| s.0 == offset).collect();
            assert_eq!(xs.len(), 2, "{v}: {found:?}");
        }
        let last = found.iter().map(|s| s.2).fold(0.0, f64::max);
        let end = found.iter().rfind(|s| s.0 == at + v.len()).unwrap();
        assert_eq!(end.2, last, "{v}: the caret goes past the last");
    }
}

#[test]
fn text_beside_a_tall_formula_is_one_line_with_its_glyphs() {
    let text = "Where $(a/b)/(c/d)$ holds *bold*\n";
    let map = map(text);
    let line = map.stop(0).unwrap().line;
    assert!(map.stops().iter().all(|s| s.line == line));
    let data = map.to_json();
    let (path, bold) = (0, text.find("bold").unwrap());
    let segments = data["segments"].as_array().unwrap();
    let of_bold: Vec<_> = segments
        .iter()
        .filter(|s| s["file"] == path && s["start"].as_u64() >= Some(bold as u64))
        .collect();
    assert_eq!(of_bold.len(), 4);
    assert!(of_bold.iter().all(|s| s["line"] == line));
}

#[test]
fn a_formula_over_two_pages_has_one_stop_at_each_end() {
    let formula = "$a + b + c + d + e + f + g + h + i + j + k + l + m + n + o + p + q + a + b + c + d + e + f + g + h + i + j + k + l + m + n + o + p + q$";
    let mut over = 0;
    for words in (40..90).step_by(3) {
        let text = format!("{}{formula}\n\nEnd\n", "words ".repeat(words));
        let map = map(&text);
        let at = text.find('$').unwrap();
        let pages: Vec<_> = [at, at + formula.len()]
            .map(|offset| {
                let of: Vec<_> = map.stops().iter().filter(|s| s.offset == offset).collect();
                assert_eq!(of.len(), 1, "{words} words, {of:?}");
                of[0].page
            })
            .to_vec();
        over += usize::from(pages[0] != pages[1]);
    }
    assert!(over > 0, "some formula goes on over the page");
}

#[test]
fn quoted_words_of_a_fraction_keep_their_lines() {
    let text = "$\"distance\"/\"time\"$\n";
    let map = map(text);
    let mut at = 0;
    let mut offsets = vec![map.stop(0).unwrap().offset];
    while let Some(to) = map.right(at) {
        at = to;
        offsets.push(map.stop(at).unwrap().offset);
        assert!(offsets.len() < 40, "goes round: {offsets:?}");
    }
    assert!(offsets.is_sorted(), "{offsets:?}");
    assert_eq!(offsets.last(), Some(&(text.len() - 1)));
}
