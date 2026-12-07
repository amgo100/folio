//! Right-to-left text through the whole pipeline (SPEC §7.2, §8.2): an
//! inline formula is left to right as a whole, so its chunks keep their
//! order between right-to-left words, on one line and across lines; and
//! the footnote separator starts at the right of right-to-left notes
//! (#287).

use folio::{FragmentItem, Point, Target, World};

/// The page is 100mm wide with 10mm margins: lines are 80mm wide.
const PAGE: &str = "page { page-size: (100mm, 150mm); margin-inner: 10mm; margin-outer: 10mm; }\n";

fn world(text: &str) -> World {
    world_in("he", text)
}

fn world_in(lang: &str, text: &str) -> World {
    let manifest = format!(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
         lang = \"{lang}\"\nstyles = [\"styles/main.fsty\"]\n"
    );
    let mut world = World::new(&manifest).unwrap();
    world
        .set_source(
            "styles/main.fsty",
            &format!(
                "{PAGE}doc {{ font: \"New Computer Modern\"; font-size: 10pt; }}\n\
                 paragraph {{ justify: false; }}\n"
            ),
        )
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

/// Every glyph run on the first page, with its position.
fn runs(world: &World) -> Vec<(String, Point)> {
    let pages = folio::pages(world, Target::Pdf, None).unwrap().unwrap();
    let mut out = Vec::new();
    collect(&pages.pages[0].fragment, Point::zero(), &mut out);
    out
}

fn collect(fragment: &folio::Fragment, at: Point, out: &mut Vec<(String, Point)>) {
    for (pos, item) in fragment.items.iter() {
        let p = Point::new(at.x + pos.x, at.y + pos.y);
        match item {
            FragmentItem::Group(group) => collect(group, p, out),
            FragmentItem::Text(run) => out.push((run.text.to_string(), p)),
            _ => {}
        }
    }
}

/// Where the run that shows `c` is.
fn at(runs: &[(String, Point)], c: char) -> Point {
    runs.iter()
        .find(|(text, _)| text.contains(c))
        .unwrap_or_else(|| panic!("a run with {c:?} in {runs:?}"))
        .1
}

#[test]
fn an_inline_formula_runs_left_to_right_between_hebrew_words() {
    let world = world("לפי הנוסחה $v = u + a t$ נקבל תוצאה.\n");
    let runs = runs(&world);
    // The formula breaks into chunks after `=` and `+`; they stand left
    // to right in their logical order.
    let xs: Vec<_> = ['𝑣', '=', '𝑢', '+', '𝑎', '𝑡']
        .iter()
        .map(|&c| at(&runs, c).x)
        .collect();
    assert!(xs.windows(2).all(|w| w[0] < w[1]), "{xs:?}");
    // The words around it still run right to left: the one before it is
    // to its right, the one after it to its left.
    assert!(at(&runs, 'ס').x > xs[5]);
    assert!(at(&runs, 'ק').x < xs[0]);
}

#[test]
fn a_formula_broken_across_lines_keeps_its_order_on_each() {
    let letters = "abcdefghijklmnopqrstuvwxyz";
    let formula: Vec<String> = letters.chars().map(String::from).collect();
    let world = world(&format!(
        "לפי הנוסחה הארוכה ${}$ נקבל תוצאה.\n",
        formula.join(" + ")
    ));
    let runs = runs(&world);
    // The mathematical italic letters, by line.
    let mut by_line: Vec<(f64, Vec<(f64, usize)>)> = Vec::new();
    for (i, c) in letters.chars().enumerate() {
        let italic = char::from_u32(0x1D44E + (c as u32 - 'a' as u32)).unwrap();
        // ℎ stands for the italic h, which has no letter of its own.
        let italic = if c == 'h' { 'ℎ' } else { italic };
        let p = at(&runs, italic);
        let y = p.y.to_pt();
        match by_line.iter_mut().find(|(ly, _)| (ly - y).abs() < 1e-6) {
            Some((_, line)) => line.push((p.x.to_pt(), i)),
            None => by_line.push((y, vec![(p.x.to_pt(), i)])),
        }
    }
    assert!(by_line.len() > 1, "the formula is longer than a line");
    for (_, line) in &mut by_line {
        line.sort_by(|a, b| a.0.total_cmp(&b.0));
        let order: Vec<usize> = line.iter().map(|&(_, i)| i).collect();
        assert!(order.windows(2).all(|w| w[0] < w[1]), "{order:?}");
    }
}

/// The x of every shape on the first page.
fn shapes(fragment: &folio::Fragment, at: Point, out: &mut Vec<f64>) {
    for (pos, item) in fragment.items.iter() {
        let p = Point::new(at.x + pos.x, at.y + pos.y);
        match item {
            FragmentItem::Group(group) => shapes(group, p, out),
            FragmentItem::Shape { .. } => out.push(p.x.to_pt()),
            _ => {}
        }
    }
}

#[test]
fn the_footnote_separator_starts_at_the_right() {
    let separator = |lang: &str, text: &str| {
        let world = world_in(lang, text);
        let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
        let mut xs = Vec::new();
        shapes(&pages.pages[0].fragment, Point::zero(), &mut xs);
        assert_eq!(xs.len(), 1, "one separator: {xs:?}");
        xs[0]
    };
    let ltr = separator("en", "A sentence.#footnote[A note.] More.\n");
    let rtl = separator("he", "משפט אחד.#footnote[הערה קצרה.] ועוד.\n");
    // The note's language decides, not its first letter.
    let latin = separator("he", "משפט אחד.#footnote[NASA מדווחת.] ועוד.\n");
    assert_eq!(latin, rtl);
    // The body is 80mm wide and the rule a third of it: the left-to-right
    // rule starts at the body's left edge, the right-to-left one ends at
    // its right edge.
    let body = 80.0 * 72.0 / 25.4;
    assert!((ltr - 10.0 * 72.0 / 25.4).abs() < 1e-6, "{ltr}");
    assert!((rtl - ltr - body * 2.0 / 3.0).abs() < 1e-6, "{rtl}");
}

#[test]
fn lists_are_inset_at_the_start_of_their_language() {
    // The base sheet insets lists by `padding-start: 1.5em`, 15pt at
    // 10pt: on the right in Hebrew, on the left in English (#733). The
    // marker moves by the inset against a list without one.
    for (lang, item, shift) in [("he", "תודה", -15.0), ("en", "Thanks", 15.0)] {
        let marker = |extra: &str| {
            let world = world_in(lang, &format!("- {item}\n"));
            let mut world = world;
            if !extra.is_empty() {
                let style = format!(
                    "{PAGE}doc {{ font: \"New Computer Modern\"; font-size: 10pt; }}\n\
                     paragraph {{ justify: false; }}\n{extra}"
                );
                world.set_source("styles/main.fsty", &style).unwrap();
            }
            at(&runs(&world), '•').x
        };
        let moved = marker("") - marker("list { padding-start: 0pt; }\n");
        assert!((moved.to_pt() - shift).abs() < 0.01, "{lang}: {moved:?}");
        // `lang: auto` is the project's language too.
        let moved = marker("doc { lang: auto; }\n")
            - marker("doc { lang: auto; }\nlist { padding-start: 0pt; }\n");
        assert!((moved.to_pt() - shift).abs() < 0.01, "{lang}: {moved:?}");
    }
}

#[test]
fn physical_padding_that_comes_later_sets_the_start_side_too() {
    // An author's `padding` outranks the base sheet's `padding-start`, so
    // a list keeps the physical sides it is given (D-733-1); a later
    // `padding-start` wins its side again.
    let marker = |extra: &str| {
        let mut world = world_in("en", "- Thanks\n");
        let style = format!(
            "{PAGE}doc {{ font: \"New Computer Modern\"; font-size: 10pt; }}\n\
             paragraph {{ justify: false; }}\n{extra}"
        );
        world.set_source("styles/main.fsty", &style).unwrap();
        at(&runs(&world), '•').x.to_pt()
    };
    let none = marker("list { padding: 0pt; }\n");
    assert!((marker("list { padding: 0pt 0pt 0pt 30pt; }\n") - none - 30.0).abs() < 0.01);
    assert!((marker("list { padding: 0pt; padding-start: 5pt; }\n") - none - 5.0).abs() < 0.01);
    assert!((marker("list { padding-start: 5pt; padding: 0pt; }\n") - none).abs() < 0.01);
}
