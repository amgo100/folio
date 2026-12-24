//! Math layout with the bundled math fonts.

use std::sync::Arc;

use folio_component::{Abs, Color, FontId, FragmentItem, Paint};
use folio_math::layout::{
    MathFont, MathOptions, VectorStyle, inline_chunks, layout_display, layout_inline,
};
use folio_math::tex;
use folio_syntax::Span;

fn font(file: &str) -> MathFont {
    let path = format!(
        "{}/../folio-fonts/bundled/{file}",
        env!("CARGO_MANIFEST_DIR")
    );
    let data: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(std::fs::read(path).unwrap());
    let text = folio_text::TextFont::new(data.clone(), 0).unwrap();
    MathFont::new(data, 0, text, FontId(0)).unwrap()
}

fn options(font: MathFont) -> MathOptions {
    MathOptions {
        font,
        size: Abs::pt(10.0),
        fill: Paint::Solid(Color::BLACK),
        leading: Abs::pt(5.0),
        vector: VectorStyle::default(),
        number: folio_math::NumberFormat::POINT,
        display_style: false,
        limits_beside: false,
        bold: false,
    }
}

fn formula(src: &str) -> folio_math::Formula {
    tex::parse(src, Span::detached(), 64).unwrap()
}

/// An accent the font lacks is recorded as any sign it lacks is, so that a
/// warning names it and a bold face that lacks it is not used (#2056).
#[test]
fn an_accent_the_font_lacks_is_missing() {
    let missing = |file: &str| {
        let formula = formula(r"\vec{F}");
        let options = MathOptions {
            vector: VectorStyle::Arrow,
            ..options(font(file))
        };
        let laid = layout_inline(&formula, &options, &|_| {
            folio_component::SourceRef::DETACHED
        });
        laid.missing.iter().any(|glyph| glyph.text == "\u{20d7}")
    };
    assert!(!missing("NewCMMath-Regular.otf"));
    assert!(missing("SourceSerif4-Regular.otf"));
}

#[test]
fn inline_formulas_break_after_relations_and_operators() {
    let opts = options(font("NewCMMath-Regular.otf"));
    let f = formula(r"v^2 = u^2 + 2 a s");
    assert_eq!(inline_chunks(&f), 3);
    let laid = layout_inline(&f, &opts, &|_| folio_component::SourceRef::DETACHED);
    assert!(laid.missing.is_empty(), "{:?}", laid.missing);
    assert_eq!(laid.chunks.len(), 3);
    for chunk in &laid.chunks {
        eprintln!(
            "{:?} {:?} {:?} {:?}",
            chunk.width, chunk.ascent, chunk.descent, chunk.after
        );
        assert!(chunk.width > Abs::zero());
    }
}

#[test]
fn inline_formulas_in_display_style_are_set_as_displays_and_break_alike() {
    let text = options(font("NewCMMath-Regular.otf"));
    let display = MathOptions {
        display_style: true,
        limits_beside: false,
        ..text.clone()
    };
    let f = formula(r"x = \frac{a}{b} + \sum_{i=1}^n x_i");
    let source = |_| folio_component::SourceRef::DETACHED;
    let small = layout_inline(&f, &text, &source);
    let large = layout_inline(&f, &display, &source);
    assert_eq!(large.chunks.len(), inline_chunks(&f));
    let breaks = |m: &folio_math::layout::InlineMath| -> Vec<_> {
        m.chunks.iter().map(|c| c.after).collect()
    };
    assert_eq!(breaks(&small), breaks(&large));
    // The fraction and the sum with its limits are taller.
    let height =
        |m: &folio_math::layout::InlineMath, i: usize| m.chunks[i].ascent + m.chunks[i].descent;
    assert_eq!(height(&small, 0), height(&large, 0));
    assert!(height(&large, 1) > height(&small, 1));
    assert!(height(&large, 2) > height(&small, 2));
    // As tall as the same formula as a display.
    let whole = layout_display(&f, &text, &source);
    let ascent = large.chunks.iter().map(|c| c.ascent).max().unwrap();
    let descent = large.chunks.iter().map(|c| c.descent).max().unwrap();
    assert!((ascent + descent - whole.height).to_pt().abs() < 1e-6);
}

#[test]
fn display_formulas_lay_out_in_every_bundled_math_font() {
    for file in ["NewCMMath-Regular.otf", "STIXTwoMath-Regular.ttf"] {
        let opts = options(font(file));
        for src in [
            r"\frac{1}{2} m v^2",
            r"\sum_{i=1}^n x_i",
            r"\int_0^T P(t) \, \mathrm{d}t",
            r"\sqrt[3]{\frac{a}{b}}",
            r"\left( \frac{a}{b} \right)",
            r"\begin{pmatrix} 1 & 2 \\ 3 & 4 \end{pmatrix}",
            r"\hat{x} + \vec{F} + \overline{AB}",
            r"f(x) = \begin{cases} 1 & x > 0 \\ 0 & x \le 0 \end{cases}",
        ] {
            let laid = layout_display(&formula(src), &opts, &|_| {
                folio_component::SourceRef::DETACHED
            });
            assert!(laid.missing.is_empty(), "{file} {src}: {:?}", laid.missing);
            let glyphs = laid
                .items
                .iter()
                .filter(|(_, item)| matches!(item, FragmentItem::Text(_)))
                .count();
            eprintln!(
                "{file} {src}: {:?} x {:?}, {glyphs} runs",
                laid.width, laid.height
            );
            assert!(glyphs > 0);
        }
    }
}

#[test]
fn no_break_between_a_binary_operator_and_a_relation() {
    // The relation's space would start the next line.
    assert_eq!(inline_chunks(&formula(r"a + = b")), 2);
    // Nor before a closing delimiter, which the formula's own delimiters
    // keep together anyway.
    assert_eq!(inline_chunks(&formula(r"a \le b \le c")), 3);
}

/// A glyph run of a laid-out formula: its text, where it starts and ends,
/// and its baseline from the top, in points.
type Run = (String, f64, f64, f64);

/// The glyph runs of a laid-out formula, left to right.
fn runs(items: &[(folio_component::Point, FragmentItem)]) -> Vec<Run> {
    fn walk(
        items: &[(folio_component::Point, FragmentItem)],
        (dx, dy): (f64, f64),
        out: &mut Vec<Run>,
    ) {
        for (point, item) in items {
            let (x, y) = (dx + point.x.to_pt(), dy + point.y.to_pt());
            match item {
                FragmentItem::Text(run) => {
                    out.push((run.text.to_string(), x, x + run.width().to_pt(), y))
                }
                FragmentItem::Group(fragment) => walk(&fragment.items, (x, y), out),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(items, (0.0, 0.0), &mut out);
    out.sort_by(|a, b| a.1.total_cmp(&b.1));
    out
}

/// The runs of a quantity set at 10pt, in an alphabet if one is given,
/// written as the units component answers `qty(value, unit)`: the number,
/// a thin space unless the unit is an angle's, and each factor as an
/// upright symbol with its power, a thin space between factors.
fn quantity_runs(value: &str, unit: &str, alphabet: Option<folio_math::MathVariant>) -> Vec<Run> {
    use folio_math::number::{MINUS, THIN_SPACE};
    use folio_math::{Atom, Formula, MathClass, Node, Row, Styled};
    let span = Span::detached();
    let thin = || {
        Node::Symbol(Atom {
            text: THIN_SPACE.into(),
            class: MathClass::Space,
            span,
        })
    };
    let mut nodes = vec![Node::number(value.into(), span)];
    fn symbol(s: &str) -> &str {
        match s {
            "deg" => "°",
            "arcmin" => "′",
            "arcsec" => "″",
            "degC" => "°C",
            s => s,
        }
    }
    let angle = ["deg", "arcmin", "arcsec"].contains(&unit);
    for (i, factor) in unit.split(' ').enumerate() {
        if i > 0 || !angle {
            nodes.push(thin());
        }
        let (sym, power) = factor.split_once('^').unwrap_or((factor, "1"));
        let atom = Node::Symbol(Atom {
            text: symbol(sym).into(),
            class: MathClass::Normal,
            span,
        });
        if power == "1" {
            nodes.push(atom);
        } else {
            let mut sup = Vec::new();
            let digits = match power.strip_prefix('-') {
                Some(d) => {
                    sup.push(Node::symbol(MINUS, span));
                    d
                }
                None => power,
            };
            sup.push(Node::number(digits.into(), span));
            nodes.push(Node::attach(
                Row::new([atom]),
                None,
                Some(Row::new(sup)),
                0,
                span,
            ));
        }
    }
    let mut node = Node::Call(Arc::new(folio_math::MathCall {
        function: "units.qty".into(),
        body: Row::new(nodes),
        speech: None,
        plain: None,
        forms: Default::default(),
        span,
    }));
    if let Some(variant) = alphabet {
        node = Node::Styled(Arc::new(Styled {
            variant,
            body: Row::new([node]),
            span,
        }));
    }
    let formula = Formula::row(Row::new([node]), span);
    let opts = options(font("NewCMMath-Regular.otf"));
    let laid = layout_display(&formula, &opts, &|_| folio_component::SourceRef::DETACHED);
    assert!(laid.missing.is_empty(), "{:?}", laid.missing);
    runs(&laid.items)
}

/// The gaps between consecutive runs of a quantity set at 10pt, in points.
fn quantity_gaps(value: &str, unit: &str) -> Vec<(String, f64)> {
    let runs = quantity_runs(value, unit, None);
    runs.windows(2)
        .map(|pair| {
            let gap = pair[1].1 - pair[0].2;
            (pair[1].0.clone(), (gap * 1000.0).round() / 1000.0)
        })
        .collect()
}

#[test]
fn units_are_spaced_by_thin_spaces_only() {
    // SPEC §8.1: a thin space, ⅙ em (1.667pt at 10pt), between the number
    // and its unit and between the factors of the unit.
    let thin = 1.667;
    let gaps = quantity_gaps("4.0", "m s^-1");
    assert_eq!(gaps[0], ("m".into(), thin), "{gaps:?}");
    assert_eq!(gaps[1], ("s".into(), thin), "{gaps:?}");
    let gaps = quantity_gaps("0.20", "mm^2");
    assert_eq!(gaps[0], ("mm".into(), thin), "{gaps:?}");
    let gaps = quantity_gaps("9.81", "kg m^2 s^-2");
    assert_eq!(gaps[0], ("kg".into(), thin), "{gaps:?}");
    assert_eq!(gaps[1], ("m".into(), thin), "{gaps:?}");
    // The degree, minute and second of plane angle follow the number.
    for unit in ["deg", "arcmin", "arcsec"] {
        let gaps = quantity_gaps("35", unit);
        assert_eq!(gaps.len(), 1, "{gaps:?}");
        assert_eq!(gaps[0].1, 0.0, "{unit}: {gaps:?}");
    }
    // Degrees Celsius take the thin space.
    assert_eq!(quantity_gaps("20", "degC")[0].1, thin);
}

#[test]
fn units_are_upright_with_raised_powers_and_follow_the_alphabet() {
    let runs = quantity_runs("0.20", "mm^2", None);
    let texts: Vec<&str> = runs.iter().map(|r| r.0.as_str()).collect();
    assert_eq!(texts, ["0.20", "mm", "2"]);
    // The power sits above the unit's baseline, right after it.
    let (unit, power) = (&runs[1], &runs[2]);
    assert!(power.3 < unit.3 - 2.0, "{runs:?}");
    assert_eq!(((power.1 - unit.2) * 1000.0).round(), 0.0, "{runs:?}");
    // In a bold formula the unit is bold, like the number.
    let bold = quantity_runs("9.81", "m", Some(folio_math::MathVariant::Bold));
    let texts: Vec<&str> = bold.iter().map(|r| r.0.as_str()).collect();
    assert_eq!(texts, ["𝟗.𝟖𝟏", "𝐦"], "{bold:?}");
}

/// The runs of a LaTeX formula set in display style at 10pt.
fn display_runs(src: &str) -> Vec<Run> {
    let opts = options(font("NewCMMath-Regular.otf"));
    let laid = layout_display(&formula(src), &opts, &|_| {
        folio_component::SourceRef::DETACHED
    });
    assert!(laid.missing.is_empty(), "{src}: {:?}", laid.missing);
    runs(&laid.items)
}

#[test]
fn pre_scripts_are_right_aligned_against_their_base() {
    // ²³⁵₉₂U: the mass and atomic numbers end where the symbol starts,
    // above and below its baseline (#352).
    let runs = display_runs(r"{}^{235}_{92}\mathrm{U}");
    let find = |text: &str| runs.iter().find(|r| r.0 == text).unwrap().clone();
    let (mass, atomic, symbol) = (find("235"), find("92"), find("U"));
    assert!((mass.2 - atomic.2).abs() < 0.01, "{runs:?}");
    assert!(
        mass.2 <= symbol.1 + 0.01 && symbol.1 - mass.2 < 1.0,
        "{runs:?}"
    );
    assert!(mass.3 < symbol.3 && atomic.3 > symbol.3, "{runs:?}");
    assert!(
        atomic.1 > mass.1,
        "the shorter number starts later: {runs:?}"
    );
}

#[test]
fn array_columns_align_as_their_specification_says() {
    // Two rows of a wide and a narrow cell, in a column aligned left,
    // centred and right: the narrow cell starts, centres on or ends with
    // the wide one.
    let narrow = |spec: &str| {
        let runs = display_runs(&format!(
            r"\begin{{array}}{{{spec}}} 1000 \\ 1 \end{{array}}"
        ));
        let wide = runs.iter().find(|r| r.0 == "1000").unwrap().clone();
        let one = runs.iter().find(|r| r.0 == "1").unwrap().clone();
        (one.1 - wide.1, wide.2 - one.2)
    };
    let (left, _) = narrow("l");
    assert!(left.abs() < 0.01, "{left}");
    let (_, right) = narrow("r");
    assert!(right.abs() < 0.01, "{right}");
    let (start, end) = narrow("c");
    assert!((start - end).abs() < 0.01 && start > 1.0, "{start} {end}");
}

#[test]
fn scripts_on_both_sides_share_their_baselines() {
    // ²³⁸₉₂U²⁺: the mass number and the charge stand level (#352).
    let runs = display_runs(r"{}^{238}_{92}\mathrm{U}^{2+}");
    let find = |text: &str| runs.iter().find(|r| r.0 == text).unwrap().clone();
    let (mass, charge) = (find("238"), find("2"));
    assert!((mass.3 - charge.3).abs() < 0.01, "{runs:?}");
}

#[test]
fn a_script_keeps_the_space_before_quoted_text() {
    // `9.81 "m/s"^2` keeps the word space of `12 "m/s"` before its unit
    // (#573), and quoted text with a script is spaced from what follows as
    // quoted text without one is (SPEC §8.2).
    let gap = |src: &str, before: &str| {
        let runs = display_runs(src);
        let at = runs.iter().position(|r| r.0 == before).unwrap();
        ((runs[at].1 - runs[at - 1].2) * 1000.0).round() / 1000.0
    };
    let word = gap(r"12 \text{m/s}", "m/s");
    assert!(word > 3.0, "{word}");
    assert_eq!(gap(r"9.81 \text{m/s}^2", "m/s"), word);
    assert_eq!(gap(r"9.81 \text{m}^2", "m"), word);
    assert_eq!(gap(r"9.81 \text{m}_0", "m"), word);
    // After the script, the word space adds to the space after a script.
    assert_eq!(gap(r"\text{m} x", "𝑥"), word);
    assert!(gap(r"\text{m}^2 x", "𝑥") > word);
    // Text with pre-scripts is not spaced from what comes before it.
    assert!(gap(r"3 {}^{1}_{0}\text{n}", "1") < word);
}

/// A space typed at an end of quoted text is the gap there, in place of the
/// one layout sets, and is kept where layout sets none, as TeX keeps it
/// (D-2023-1, #2023).
#[test]
fn a_space_typed_in_quoted_text_is_the_gap() {
    // Where each run starts and ends, by its letters.
    let places = |src: &str| -> Vec<(String, i64, i64)> {
        display_runs(src)
            .into_iter()
            .map(|r| {
                let at = |x: f64| (x * 100.0).round() as i64;
                (r.0.trim().to_owned(), at(r.1), at(r.2))
            })
            .collect()
    };
    // The same single gap with no space typed, with one and with several.
    let same = |plain: &str, typed: &[&str]| {
        let plain_places = places(plain);
        for typed in typed {
            assert_eq!(places(typed), plain_places, "{typed} beside {plain}");
        }
    };
    same(
        r"a \text{if} b",
        &[
            r"a \text{ if } b",
            r"a \text{  if   } b",
            r"a \text{if } b",
            r"a \text{~if~} b",
        ],
    );
    same(
        r"\text{a}\text{b}",
        &[
            r"\text{a }\text{b}",
            r"\text{a }\text{ b}",
            r"\text{a} \text{ } \text{b}",
        ],
    );
    same(r"9 \text{m}^2 s", &[r"9 \text{ m}^2 s"]);
    same(r"x_{a \text{if} b}", &[r"x_{a \text{ if } b}"]);
    // An alignment point keeps its place.
    same(
        r"a & \text{if} b \\ c & d",
        &[
            r"a & \text{ if } b \\ c & d",
            r"a \text{ } & \text{if} b \\ c & d",
        ],
    );
    same(
        r"\begin{cases} x & \text{if} y \\ 0 & z \end{cases}",
        &[r"\begin{cases} x & \text{ if } y \\ 0 & z \end{cases}"],
    );

    let gap = |src: &str, i: usize| {
        let runs = display_runs(src);
        ((runs[i + 1].1 - runs[i].2) * 100.0).round() / 100.0
    };
    // It stands in place of the space of a relation and of punctuation too.
    let word = gap(r"a \text{b}", 0);
    assert_eq!(gap(r"= \text{ b}", 0), word);
    assert_eq!(gap(r"= \textbf{ b}", 0), word);
    assert_eq!(gap(r", \text{ b}", 0), word);
    // Kept where layout sets none: before punctuation and beside brackets.
    assert_eq!(gap(r"\text{b} ,", 0), 0.0);
    assert_eq!(gap(r"\text{b } ,", 0), word);
    assert_eq!(gap(r"(\text{ b})", 0), word);
    assert_eq!(gap(r"(\text{b })", 1), word);

    // At the start and the end of a line.
    let opts = options(font("NewCMMath-Regular.otf"));
    let width = |src: &str| {
        let laid = layout_inline(&formula(src), &opts, &|_| {
            folio_component::SourceRef::DETACHED
        });
        laid.chunks[0].width.to_pt()
    };
    let bare = width(r"\text{if}");
    assert!((width(r"\text{ if}") - bare - word).abs() < 0.01);
    assert!((width(r"\text{ if }") - bare - 2.0 * word).abs() < 0.01);
    assert!((width(r"\text{ }") - word).abs() < 0.01);
    // A line that breaks after a relation drops it.
    let laid = layout_inline(&formula(r"a = \text{ b}"), &opts, &|_| {
        folio_component::SourceRef::DETACHED
    });
    let space = laid.chunks[0].after.as_ref().unwrap().space.to_pt();
    assert!((space - word).abs() < 0.01, "{space}");
}

/// Texts of nothing but spaces are no items of their own, so a break after
/// them still finds its relation's or operator's space (#2036).
#[test]
fn blank_texts_before_a_relation_keep_the_space_at_its_break() {
    let opts = options(font("NewCMMath-Regular.otf"));
    let spaces = |src: &str| -> Vec<Option<Abs>> {
        let laid = layout_inline(&formula(src), &opts, &|_| {
            folio_component::SourceRef::DETACHED
        });
        assert_eq!(laid.chunks.len(), inline_chunks(&formula(src)), "{src}");
        let after = |c: &folio_math::layout::Chunk| c.after.as_ref().map(|b| b.space);
        laid.chunks.iter().map(after).collect()
    };
    let plain = spaces("x = y + z");
    assert_eq!(plain.len(), 3);
    for src in [
        r"x\text{ } = y + z",
        r"x\text{ }\text{ } = y + z",
        r"\text{ }x\text{ }\text{ }\text{ } = y\text{ } + z\text{ }",
    ] {
        assert_eq!(spaces(src), plain, "{src}");
    }
}

#[test]
fn nested_middle_delimiters_are_laid_out_once() {
    // Each level is laid out once, so deep nesting stays linear (#700).
    let depth = 60;
    let src = format!(
        "{}x{}",
        "\\left( a \\middle| ".repeat(depth),
        " \\right)".repeat(depth)
    );
    let formula = tex::parse(&src, Span::detached(), 256).unwrap();
    let font = font("NewCMMath-Regular.otf");
    let display = layout_display(&formula, &options(font), &|_| {
        folio_component::SourceRef::DETACHED
    });
    assert!(display.height > Abs::zero());
}

/// A call of a maths function (SPEC §8.4) holding `body`, with `x =`
/// before it.
fn with_call(body: &folio_math::Formula) -> folio_math::Formula {
    use folio_math::{Line, MathCall, Node, Row};
    let span = Span::detached();
    let call = Node::Call(Arc::new(MathCall {
        function: "units.qty".into(),
        body: body.lines()[0].row.clone(),
        speech: None,
        plain: None,
        forms: Default::default(),
        span,
    }));
    let mut nodes: Vec<Node> = formula("x =").lines()[0].row.nodes().to_vec();
    nodes.push(call);
    folio_math::Formula::new([Line {
        row: Row::new(nodes),
        label: None,
        span,
    }])
}

#[test]
fn a_call_of_a_maths_function_stays_whole_on_its_line() {
    let opts = options(font("NewCMMath-Regular.otf"));
    // `3 × 10^8` breaks after its `×` alone, but not inside a call.
    assert_eq!(inline_chunks(&formula(r"3 \times 10^8")), 2);
    let f = with_call(&formula(r"3 \times 10^8"));
    assert_eq!(inline_chunks(&f), 2);
    let laid = layout_inline(&f, &opts, &|_| folio_component::SourceRef::DETACHED);
    assert_eq!(laid.chunks.len(), 2);
}
