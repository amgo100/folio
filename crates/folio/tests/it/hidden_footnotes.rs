//! Footnotes inside hidden content (SPEC §6.3, §7.8): a hidden block
//! reserves at the page foot the space its notes would take, so that a
//! paper and its mark scheme break pages alike, while none of the notes'
//! text, numbers or separator reaches the paper (SPEC §6.4).

use folio::{Fragment, FragmentItem, Name, Pages, Target, World};

/// A5 with 15mm margins.
// Figures stay where they are written, as blocks of the flow (SPEC §7.5).
const PAGE: &str = "page { page-size: A5; margin-top: 15mm; margin-bottom: 15mm; \
                    margin-inner: 15mm; margin-outer: 15mm; }\n\
                    doc { font: \"Source Serif 4\"; font-size: 11pt; }\n\
                    figure { placement: here; }\n";

/// The answers hidden in the paper and shown in the mark scheme, as the
/// issue that found the bug (#565) styles them.
const STYLE: &str =
    "figure.answer { display: hidden; border: 0.5pt solid #808080; padding: 4pt; }\n";
const MARKSCHEME: &str = "figure.answer { display: block; }\n";

fn world(text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [variants.exam]\ntargets = [\"pdf\"]\n\n\
                    [variants.markscheme]\ntargets = [\"pdf\"]\n\
                    styles = [\"styles/markscheme.fsty\"]\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source("styles/main.fsty", &format!("{PAGE}{STYLE}"))
        .unwrap();
    world
        .set_source("styles/markscheme.fsty", MARKSCHEME)
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

fn pages(world: &World, variant: &str) -> Pages {
    let variant = Name::new(variant).unwrap();
    folio::pages(world, Target::Pdf, Some(&variant))
        .unwrap()
        .unwrap()
}

/// A paragraph of `n` words.
fn prose(n: usize) -> String {
    let words = ["force", "energy", "momentum", "field", "charge", "wave"];
    let mut out = String::from("Text");
    for i in 0..n {
        out.push(' ');
        out.push_str(words[i % words.len()]);
    }
    out.push('.');
    out
}

/// The text of each page's glyph runs, in order, and how many shapes each
/// page draws.
fn texts(pages: &Pages) -> Vec<(Vec<String>, usize)> {
    fn walk(fragment: &Fragment, out: &mut (Vec<String>, usize)) {
        for (_, item) in &fragment.items {
            match item {
                FragmentItem::Group(group) => walk(group, out),
                FragmentItem::Text(run) => out.0.push(
                    run.glyphs
                        .iter()
                        .map(|g| &run.text[g.range.start as usize..g.range.end as usize])
                        .collect(),
                ),
                FragmentItem::Shape { .. } => out.1 += 1,
                _ => {}
            }
        }
    }
    pages
        .pages
        .iter()
        .map(|page| {
            let mut out = (Vec::new(), 0);
            walk(&page.fragment, &mut out);
            out
        })
        .collect()
}

/// The questions each page shows, by number.
fn questions(pages: &Pages) -> Vec<Vec<usize>> {
    texts(pages)
        .into_iter()
        .map(|(runs, _)| {
            let text = runs.join(" ");
            let mut found = Vec::new();
            for (i, _) in text.match_indices("Qno") {
                let digits: String = text[i + 3..]
                    .chars()
                    .take_while(char::is_ascii_digit)
                    .collect();
                found.push(digits.parse().unwrap());
            }
            found
        })
        .collect()
}

/// A paper of `count` questions, each with a hidden answer; the answers of
/// the questions `noted` picks hold footnotes.
fn paper(count: usize, noted: impl Fn(usize) -> bool) -> String {
    let mut text = String::new();
    for i in 1..=count {
        let note = if noted(i) {
            format!(" #footnote[NOTESECRET {}]", prose(12 + i % 5 * 8))
        } else {
            String::new()
        };
        text.push_str(&format!(
            "Qno{i} {}\n\n#figure(class: \"answer\")[ANSWERSECRET {}{note}]\n\n",
            prose(10 + i % 4 * 6),
            prose(14 + i % 3 * 10),
        ));
    }
    text.push_str("Qno999 end of paper.\n");
    text
}

#[test]
fn hidden_footnotes_keep_paper_and_mark_scheme_paginated_alike() {
    let world = world(&paper(40, |i| i % 3 == 0));
    let exam = pages(&world, "exam");
    let markscheme = pages(&world, "markscheme");
    assert!(exam.pages.len() > 3, "{} pages", exam.pages.len());
    assert_eq!(questions(&exam), questions(&markscheme));
    // The mark scheme shows its notes; the paper none of them, and no
    // separator stands above the space they keep.
    let shown = |pages: &Pages| {
        texts(pages)
            .into_iter()
            .flat_map(|(runs, _)| runs)
            .collect::<Vec<_>>()
            .join(" ")
    };
    assert!(shown(&markscheme).contains("NOTESECRET"));
    let paper = shown(&exam);
    assert!(!paper.contains("NOTESECRET"), "{paper}");
    assert!(!paper.contains("ANSWERSECRET"), "{paper}");
    assert!(texts(&exam).iter().all(|(_, shapes)| *shapes == 0));
}

#[test]
fn a_long_hidden_footnote_splits_as_the_shown_one_does() {
    // Notes long enough to run onto the next page.
    let mut text = String::new();
    for i in 1..=12 {
        text.push_str(&format!(
            "Qno{i} {}\n\n#figure(class: \"answer\")[ANSWERSECRET {} \
             #footnote[NOTESECRET {}]]\n\n",
            prose(30),
            prose(20),
            prose(if i % 4 == 0 { 400 } else { 20 }),
        ));
    }
    let world = world(&text);
    let exam = pages(&world, "exam");
    let markscheme = pages(&world, "markscheme");
    assert_eq!(questions(&exam), questions(&markscheme));
    let paper: String = texts(&exam)
        .into_iter()
        .flat_map(|(runs, _)| runs)
        .collect();
    assert!(!paper.contains("NOTESECRET"));
    assert!(!paper.contains("cont"));
}

#[test]
fn a_hidden_footnote_continued_on_another_master_splits_as_the_shown_one_does() {
    // The space it keeps is that of its lines at each page's width (#1967).
    let masters = "page.wide { page-size: A5 landscape; }\n\
                   section.wide { break-before: page(wide); }\n\
                   section.plain { break-before: page(default); }\n";
    for words in [350, 420, 500] {
        let text = format!(
            "#section(class: \"wide\")[\nQno1 {}\n\n#figure(class: \"answer\")[ANSWERSECRET \
             #footnote[NOTESECRET {}]]\n]\n\n#section(class: \"plain\")[\n{}]\n",
            prose(20),
            prose(words),
            (2..40)
                .map(|i| format!("Qno{i} {}\n\n", prose(14)))
                .collect::<String>(),
        );
        let mut world = world(&text);
        world
            .set_source("styles/main.fsty", &format!("{PAGE}{masters}{STYLE}"))
            .unwrap();
        let exam = questions(&pages(&world, "exam"));
        assert_eq!(exam, questions(&pages(&world, "markscheme")));
        // The note leaves the second page less room than the third.
        assert!(exam[1].len() < exam[2].len(), "{words}: {exam:?}");
    }
}

#[test]
fn the_leak_check_finds_nothing_in_the_paper() {
    let world = world(&paper(20, |_| true));
    let variant = Name::new("exam").unwrap();
    let found = folio::check_leaks(&world, Target::Pdf, Some(&variant), None).unwrap();
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn notes_of_a_hidden_table_keep_their_space() {
    // The notes anchored in the cells of a table the answer holds.
    let mut text = String::new();
    for i in 1..=24 {
        text.push_str(&format!(
            "Qno{i} {}\n\n#figure(class: \"answer\")[ANSWERSECRET\n\n\
             #grid(column-tracks: (auto, 1fr))[\n#cell[A] #cell[{} \
             #footnote[NOTESECRET {}]]\n]\n]\n\n",
            prose(20 + i % 3 * 8),
            prose(8),
            prose(30),
        ));
    }
    let world = world(&text);
    let exam = pages(&world, "exam");
    let markscheme = pages(&world, "markscheme");
    assert!(exam.pages.len() > 3, "{} pages", exam.pages.len());
    assert_eq!(questions(&exam), questions(&markscheme));
    let paper: String = texts(&exam)
        .into_iter()
        .flat_map(|(runs, _)| runs)
        .collect();
    assert!(!paper.contains("NOTESECRET"));
    let shown: String = texts(&markscheme)
        .into_iter()
        .flat_map(|(runs, _)| runs)
        .collect();
    assert!(shown.contains("NOTESECRET"));
}

/// A paper whose answers are hidden table cells, or hidden figures inside
/// the cells of shown tables, the answers holding long footnotes.
fn cells(hidden_cell: bool) -> World {
    let mut text = String::new();
    for i in 1..=24 {
        let answer = format!(
            "ANSWERSECRET {} #footnote[NOTESECRET {}]",
            prose(6),
            prose(30)
        );
        let cell = if hidden_cell {
            format!("#cell(class: \"answer\")[{answer}]")
        } else {
            format!("#cell[#figure(class: \"answer\")[{answer}]]")
        };
        text.push_str(&format!(
            "Qno{i} {}\n\n#grid(column-tracks: (auto, 1fr))[\n#cell[A] {cell}\n]\n\n",
            prose(20 + i % 3 * 8),
        ));
    }
    let mut world = world(&text);
    if hidden_cell {
        world
            .set_source(
                "styles/main.fsty",
                &format!("{PAGE}cell.answer {{ display: hidden; }}\n"),
            )
            .unwrap();
        world
            .set_source(
                "styles/markscheme.fsty",
                "cell.answer { display: block; }\n",
            )
            .unwrap();
    }
    world
}

#[test]
fn notes_of_hidden_cells_keep_their_space() {
    for hidden_cell in [true, false] {
        let world = cells(hidden_cell);
        let exam = pages(&world, "exam");
        let markscheme = pages(&world, "markscheme");
        assert!(exam.pages.len() > 3, "{} pages", exam.pages.len());
        assert_eq!(questions(&exam), questions(&markscheme), "{hidden_cell}");
        let paper: String = texts(&exam)
            .into_iter()
            .flat_map(|(runs, _)| runs)
            .collect();
        assert!(!paper.contains("NOTESECRET"), "{hidden_cell}");
        assert!(!paper.contains("ANSWERSECRET"), "{hidden_cell}");
        let shown: String = texts(&markscheme)
            .into_iter()
            .flat_map(|(runs, _)| runs)
            .collect();
        assert!(shown.contains("NOTESECRET"), "{hidden_cell}");
    }
}

#[test]
fn a_shown_note_sits_below_the_separator() {
    // A hidden answer's note and a shown note on one page: the paper sets
    // the shown note directly below the separator.
    let text = format!(
        "Qno1 {}\n\n#figure(class: \"answer\")[ANSWERSECRET #footnote[NOTESECRET {}]]\n\n\
         Qno2 {} #footnote[SHOWN note.]\n",
        prose(10),
        prose(60),
        prose(10),
    );
    let world = world(&text);
    let exam = pages(&world, "exam");
    let page = &exam.pages[0].fragment;
    // The separator rule and the first line of the shown note.
    fn walk(fragment: &Fragment, y: f64, out: &mut Vec<(f64, Option<String>)>) {
        for (pos, item) in &fragment.items {
            let here = y + pos.y.to_pt();
            match item {
                FragmentItem::Group(group) => walk(group, here, out),
                FragmentItem::Text(run) => out.push((here, Some(run.text.to_string()))),
                FragmentItem::Shape { .. } => out.push((here, None)),
                _ => {}
            }
        }
    }
    let mut items = Vec::new();
    walk(page, 0.0, &mut items);
    let rule = items
        .iter()
        .find(|(_, t)| t.is_none())
        .map(|(y, _)| *y)
        .expect("a separator");
    let note = items
        .iter()
        .find(|(_, t)| t.as_deref().is_some_and(|t| t.contains("SHOWN")))
        .map(|(y, _)| *y)
        .expect("the shown note");
    assert!(
        note > rule && note - rule < 20.0,
        "rule {rule}, note {note}"
    );
}
