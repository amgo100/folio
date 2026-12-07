//! The notes of a table row (SPEC §7.4, §7.8): set at the page's foot in
//! the order of the cells, row by row, which is the order of their
//! numbers, whatever line of its cell each anchor is on, in rows that a
//! page break divides too (#571).

use folio::{Fragment, FragmentItem, Pages, Point, Target, World};

/// A6-sized pages: a body of about 81mm by 124mm.
const PAGE: &str = "page { page-size: 105mm 148mm; margin-top: 12mm; margin-bottom: 12mm; \
                    margin-inner: 12mm; margin-outer: 12mm; }\n\
                    doc { font: \"Source Serif 4\"; font-size: 10pt; }\n";

fn world(style: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source("styles/main.fsty", &format!("{PAGE}{style}"))
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

fn pages(world: &World) -> Pages {
    folio::pages(world, Target::Pdf, None).unwrap().unwrap()
}

/// A paragraph of `n` words.
fn prose(n: usize) -> String {
    let words = ["force", "energy", "momentum", "field", "charge", "wave"];
    let mut out = String::from("Text");
    for i in 0..n {
        out.push(' ');
        out.push_str(words[i % words.len()]);
    }
    out
}

/// The glyph runs of a page, where their baselines start.
fn runs(fragment: &Fragment, at: Point, out: &mut Vec<(Point, String)>) {
    for (pos, item) in &fragment.items {
        let here = Point::new(at.x + pos.x, at.y + pos.y);
        match item {
            FragmentItem::Group(group) => runs(group, here, out),
            FragmentItem::Text(run) => {
                let text: String = run
                    .glyphs
                    .iter()
                    .map(|g| &run.text[g.range.start as usize..g.range.end as usize])
                    .collect();
                out.push((here, text));
            }
            _ => {}
        }
    }
}

/// The notes each page sets at its foot, by the number in their text
/// (`Nk`), from the top down.
fn notes(pages: &Pages) -> Vec<Vec<usize>> {
    pages
        .pages
        .iter()
        .map(|page| {
            let mut found = Vec::new();
            runs(&page.fragment, Point::zero(), &mut found);
            let mut notes: Vec<(f64, f64, usize)> = found
                .iter()
                .filter_map(|(at, text)| {
                    let i = text.find("Nnote")?;
                    let digits: String = text[i + 5..]
                        .chars()
                        .take_while(char::is_ascii_digit)
                        .collect();
                    Some((at.y.to_pt(), at.x.to_pt(), digits.parse().ok()?))
                })
                .collect();
            notes.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
            notes.into_iter().map(|(.., n)| n).collect()
        })
        .collect()
}

/// Checks that the notes `1..=count` are each set once, on the page of
/// their anchors, which the body marks with the word `Anchork` before
/// them.
fn each_once_with_its_anchor(pages: &Pages, count: usize) {
    let notes = notes(pages);
    let mut all = notes.concat();
    all.sort_unstable();
    assert_eq!(all, (1..=count).collect::<Vec<_>>(), "{notes:?}");
    for (p, page) in pages.pages.iter().enumerate() {
        let mut found = Vec::new();
        runs(&page.fragment, Point::zero(), &mut found);
        let text: String = found
            .iter()
            .map(|(_, t)| t.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        for &n in &notes[p] {
            assert!(
                text.contains(&format!("Anchor{n}.")),
                "note {n} is on page {p} without its anchor: {notes:?}"
            );
        }
    }
}

#[test]
fn the_notes_of_a_row_are_in_number_order() {
    // The issue's example: the first cell's note is on its third line, the
    // second cell's on its first.
    let text = "Intro.#footnote[Nnote1 zero]\n\n\
                #grid(column-tracks: (1fr, 1fr))[\n\
                | Method | Result |\n\
                | Timing ten oscillations with a stopwatch and dividing the total by ten \
                gives the period.#footnote[Nnote2 first cell note] \
                | About two seconds.#footnote[Nnote3 second cell note] |\n]\n";
    let pages = pages(&world("", text));
    let notes = notes(&pages);
    assert_eq!(notes.concat(), vec![1, 2, 3], "{notes:?}");
}

#[test]
fn the_notes_of_rows_with_many_lines_are_in_number_order() {
    // Rows whose cells hold notes at different lines, several to a cell.
    let mut text =
        String::from("Anchor1.#footnote[Nnote1 zero]\n\n#grid(column-tracks: (1fr, 1fr, 1fr))[\n");
    let mut n = 2;
    for row in 0..3 {
        let mut cells = Vec::new();
        for cell in 0..3 {
            let mut content = String::new();
            for k in 0..(1 + (row + cell) % 3) {
                content.push_str(&prose(4 + 3 * ((row + cell + k) % 4)));
                content.push_str(&format!(" Anchor{n}.#footnote[Nnote{n} x] "));
                n += 1;
            }
            cells.push(format!("#cell[{content}]"));
        }
        text.push_str(&cells.join(" "));
        text.push('\n');
    }
    text.push_str("]\n");
    let pages = pages(&world("", &text));
    let notes = notes(&pages);
    assert!(pages.pages.len() > 2, "{notes:?}");
    each_once_with_its_anchor(&pages, n - 1);
    // The rows break between pages wherever they must, so each page sets
    // the notes of the lines it holds, in number order.
    for page in &notes {
        assert!(page.windows(2).all(|w| w[0] < w[1]), "{notes:?}");
    }
}

#[test]
fn the_notes_of_a_breakable_row_are_in_number_order() {
    // One row taller than a page, which a page break divides: each page
    // sets the notes of the lines it holds, in number order.
    let mut cells = Vec::new();
    let mut n = 1;
    for cell in 0..2 {
        let mut content = String::new();
        for k in 0..12 {
            content.push_str(&prose(6 + 5 * ((cell + k) % 3)));
            content.push_str(&format!(" Anchor{n}.#footnote[Nnote{n} x] "));
            n += 1;
        }
        cells.push(format!("#cell[{content}]"));
    }
    let text = format!(
        "#grid(column-tracks: (1fr, 1fr))[\n{}\n]\n",
        cells.join(" ")
    );
    let pages = pages(&world("grid { row-breakable: true; }\n", &text));
    let notes = notes(&pages);
    assert!(pages.pages.len() > 1, "{notes:?}");
    each_once_with_its_anchor(&pages, n - 1);
    // On each page, the notes it sets are in number order.
    for page in &notes {
        assert!(page.windows(2).all(|w| w[0] < w[1]), "{notes:?}");
    }
}

#[test]
fn a_page_that_ends_before_a_later_part_of_the_row_keeps_its_notes() {
    // The second cell's note is on its first line, the first cell's on a
    // line in a later part of the band, past the page's end: the page sets
    // the second cell's note, the next the first cell's.
    let first = format!("{} Anchor2.#footnote[Nnote2 x]", prose(260));
    let second = "Short Anchor3.#footnote[Nnote3 x]".to_string();
    let text = format!(
        "Anchor1.#footnote[Nnote1 x]\n\n#grid(column-tracks: (1fr, 1fr))[\n\
         #cell[{first}] #cell[{second}]\n]\n"
    );
    let pages = pages(&world("grid { row-breakable: true; }\n", &text));
    assert!(pages.pages.len() > 1);
    each_once_with_its_anchor(&pages, 3);
    let notes = notes(&pages);
    assert_eq!(notes[0], vec![1, 3], "{notes:?}");
    assert!(notes[1..].iter().any(|page| page.contains(&2)), "{notes:?}");
}
