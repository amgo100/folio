//! Lines divided inside a ligature (SPEC §7.2, D-2114-1, #2114): each is
//! drawn as wide as the paragraph builder measured it, so that a justified
//! line ends at its margin.

use std::collections::BTreeMap;

use folio::{Fragment, FragmentItem, Line, Target, World};

const WORDS: &str = "The coefficient of friction is different for different surfaces, and an \
    efficient office staff finds sufficient affluent offers difficult. Baffling effects \
    suffice to shuffle the afflicted officers; effluent affects the scaffolding, and the \
    ruffled buffalo sniffled. An infinite reflection defines the magnified conflict.";

/// Soft hyphens in ligatures where no pattern divides them.
const SOFT: &str = "of\u{ad}fi\u{ad}ce wa\u{ad}f\u{ad}fle ef\u{ad}f\u{ad}icient f\u{ad}ine \
    f\u{ad}lat e\u{ad}f\u{ad}f\u{ad}ort raf\u{ad}f\u{ad}le of\u{ad}f\u{ad}ice \
    dif\u{ad}f\u{ad}icult waf\u{ad}f\u{ad}le of\u{ad}fer f\u{ad}lee";

fn world(width: f64, style: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"main.fsty\"]\n";
    let mut world = World::new(manifest).unwrap();
    let sheet = format!(
        "page {{ page-size: ({}pt, 700pt); margin-inner: 20pt; margin-outer: 20pt; }}\n\
         doc {{ font: \"Source Serif 4\"; font-size: 9pt; }}\n{style}",
        width + 40.0
    );
    world.set_source("main.fsty", &sheet).unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

/// The widths of the lines on the pages as drawn, in reading order.
fn drawn(world: &World) -> Vec<f64> {
    fn collect(fragment: &Fragment, y: f64, out: &mut BTreeMap<i64, f64>) {
        for (pos, item) in fragment.items.iter() {
            let y = y + pos.y.to_pt();
            match item {
                FragmentItem::Group(group) => collect(group, y, out),
                FragmentItem::Text(run) => {
                    *out.entry((y * 100.0).round() as i64).or_default() += run.width().to_pt();
                }
                _ => {}
            }
        }
    }
    let pages = folio::pages(world, Target::Pdf, None).unwrap().unwrap();
    let mut out = Vec::new();
    for page in &pages.pages {
        let mut lines = BTreeMap::new();
        collect(&page.fragment, 0.0, &mut lines);
        out.extend(lines.into_values());
    }
    out
}

/// Checks that every line of the first paragraph is drawn as wide as it was
/// measured, and returns the lines with how many of their edges divide a
/// ligature.
fn check(world: &World) -> (Vec<Line>, usize) {
    let text = folio::text(world, Target::Pdf, None).unwrap().unwrap();
    let shaped = &text.paragraphs[0].shaped;
    let lines = folio::lines(world, Target::Pdf, None).unwrap().unwrap();
    let lines = &lines.paragraphs[0].lines;
    let drawn = drawn(world);
    assert_eq!(drawn.len(), lines.len());
    let divided = |at: usize| {
        at < shaped.text().len()
            && !shaped.items.iter().any(|item| match &item.kind {
                folio_text::ItemKind::Glyphs { glyphs, .. } => {
                    glyphs.iter().any(|g| g.cluster as usize == at)
                }
                _ => item.range.contains(&at),
            })
    };
    let mut cuts = 0;
    for (line, drawn) in lines.iter().zip(drawn) {
        let shown = &shaped.text()[line.range.start..line.content_end];
        assert!(
            (line.width.to_pt() - drawn).abs() < 1e-6,
            "{shown:?} is measured {} and drawn {drawn}",
            line.width.to_pt()
        );
        cuts += usize::from(divided(line.range.start)) + usize::from(divided(line.content_end));
    }
    (lines.to_vec(), cuts)
}

#[test]
fn lines_divided_in_ligatures_are_drawn_as_wide_as_measured() {
    for style in [
        "paragraph { justify: true; hyphenate: true; }",
        "paragraph { justify: false; hyphenate: true; }",
        "paragraph { justify: true; hyphenate: true; protrusion: true; }",
        "paragraph { justify: true; hyphenate: true; letter-spacing: 0.3pt; }",
        "paragraph { justify: true; hyphenate: true; font: \"New Computer Modern\"; }",
        "paragraph { justify: false; hyphenate: true; text-transform: lowercase; }",
    ] {
        for text in [WORDS, SOFT] {
            let mut cuts = 0;
            for width in (30..230).step_by(4) {
                cuts += check(&world(f64::from(width), style, text)).1;
            }
            assert!(cuts > 10, "{style}: {cuts}");
        }
    }
}

/// The text of each line, with `-` where a hyphen is drawn.
fn texts(world: &World, lines: &[Line]) -> Vec<String> {
    let text = folio::text(world, Target::Pdf, None).unwrap().unwrap();
    let text = text.paragraphs[0].shaped.text();
    lines
        .iter()
        .map(|l| {
            let hyphen = if l.hyphen { "-" } else { "" };
            text[l.range.start..l.content_end].replace('\u{ad}', "") + hyphen
        })
        .collect()
}

#[test]
fn a_justified_line_that_divides_a_ligature_ends_at_its_margin() {
    for (word, end, start) in [
        ("cof\u{ad}fee", "cof-", "fee"),
        ("of\u{ad}fice", "of-", "fice"),
        ("af\u{ad}fluent", "af-", "fluent"),
        ("f\u{ad}ine", "f-", "ine"),
        ("f\u{ad}lat", "f-", "lat"),
        ("ef\u{ad}ficient", "ef-", "ficient"),
        ("eff\u{ad}icient", "eff-", "icient"),
        ("waff\u{ad}le", "waff-", "le"),
    ] {
        let text = format!("Some words before the {word} and quite a few more words after it.\n");
        let mut found = 0;
        for width in 80..130 {
            let world = world(
                f64::from(width),
                "paragraph { justify: true; hyphenate: false; }",
                &text,
            );
            let (lines, _) = check(&world);
            let texts = texts(&world, &lines);
            let Some(i) = texts.iter().position(|t| t.ends_with(end)) else {
                continue;
            };
            found += 1;
            assert!(texts[i + 1].starts_with(start), "{texts:?}");
            for line in &lines[i..(i + 2).min(lines.len() - 1)] {
                let off = line.width.to_pt() - f64::from(width);
                assert!(off.abs() < 1e-6, "{texts:?} at {width}: {off}");
            }
        }
        assert!(found > 0, "{word} is divided at no width");
    }
}

/// The overfull report reads the width that is drawn: "fi" in the line
/// after the break counts, which the ligature before it once held.
#[test]
fn overfull_lines_count_the_glyphs_after_the_break() {
    let style = "paragraph { justify: true; hyphenate: false; }";
    let mut seen = 0;
    for tenths in 250..450 {
        let width = f64::from(tenths) / 10.0;
        let world = world(width, style, "coef\u{ad}ficient\n");
        let (lines, _) = check(&world);
        for line in &lines {
            let over = line.width.to_pt() - width;
            assert_eq!(over > 0.1, !line.overflow.is_zero(), "{width}: {line:?}");
            seen += usize::from(over > 0.1);
        }
        let reported = folio::check(&world, Target::Pdf, None).unwrap();
        assert_eq!(
            reported
                .diagnostics
                .iter()
                .any(|d| d.code.as_deref() == Some("overfull-line")),
            lines.iter().any(|l| !l.overflow.is_zero()),
        );
    }
    assert!(seen > 0);
}

/// The letters beside a divided ligature are set alike wherever the word
/// stands in its paragraph.
#[test]
fn a_divided_word_is_set_alike_anywhere() {
    let style = "paragraph { justify: false; hyphenate: false; }";
    let mut widths = Vec::new();
    for n in 1..40 {
        let text = format!("{} Tof\u{ad}fice\n", "i ".repeat(n));
        let world = world(20.0, style, &text);
        let (lines, _) = check(&world);
        let texts = texts(&world, &lines);
        let i = texts.iter().position(|t| t == "Tof-");
        widths.push(lines[i.unwrap_or_else(|| panic!("{texts:?}"))].width);
    }
    let alike = |w: &folio::Abs| (*w - widths[0]).to_pt().abs() < 1e-9;
    assert!(widths.iter().all(alike), "{widths:?}");
}

/// A ligature around very many breaks is kept whole, so that breaking it
/// takes no longer than breaking other text.
#[test]
fn a_ligature_around_many_breaks_is_kept_whole() {
    for (n, divided) in [(2, true), (2000, false)] {
        let text = format!("f{}i and more\n", "\u{200b}\u{ad}".repeat(n));
        let world = world(5.0, "paragraph { justify: false; }", &text);
        let (lines, cuts) = check(&world);
        assert_eq!(cuts > 0, divided, "{n}: {} lines", lines.len());
    }
}
