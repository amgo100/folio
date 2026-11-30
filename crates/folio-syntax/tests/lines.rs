//! `Lines::edit` gives the same line table as a fresh `Lines` of the edited
//! text, for random edits of text full of `\r`, `\n` and `\r\n` (#598).

use folio_syntax::Lines;
use proptest::prelude::*;

/// Text made of the pieces that matter to line starts: both halves of a CRLF,
/// the pair itself, other line ends (of one, two and three bytes), and
/// ordinary characters of one and two UTF-16 code units.
fn text() -> impl Strategy<Value = String> {
    prop::collection::vec(
        prop::sample::select(vec![
            "\r", "\n", "\r\n", "\x0C", "\u{85}", "\u{2028}", "a", "ä", "💛",
        ]),
        0..12,
    )
    .prop_map(|pieces| pieces.concat())
}

/// A range of `text` on character boundaries, from two numbers in `0..=1000`.
fn range(text: &str, a: usize, b: usize) -> std::ops::Range<usize> {
    let bounds: Vec<usize> = text
        .char_indices()
        .map(|(i, _)| i)
        .chain([text.len()])
        .collect();
    let a = bounds[a % bounds.len()];
    let b = bounds[b % bounds.len()];
    a.min(b)..a.max(b)
}

/// Everything the public interface tells about the line table.
fn table(lines: &Lines<String>) -> Vec<(usize, Option<usize>)> {
    let mut table: Vec<_> = (0..lines.len_lines())
        .map(|line| {
            let byte = lines.line_to_byte(line).unwrap();
            (byte, lines.byte_to_utf16(byte))
        })
        .collect();
    table.extend((0..=lines.len_bytes()).map(|byte| (byte, lines.byte_to_line(byte))));
    table.push((lines.len_utf16(), None));
    table
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2048))]

    #[test]
    fn edit_matches_a_fresh_table(
        start in text(),
        edits in prop::collection::vec((0usize..=1000, 0usize..=1000, text()), 1..4),
    ) {
        let mut lines = Lines::new(start);
        for (a, b, with) in edits {
            let replace = range(lines.text(), a, b);
            let mut expected = lines.text().to_string();
            expected.replace_range(replace.clone(), &with);

            lines.edit(replace, &with);
            let fresh = Lines::new(expected);
            prop_assert_eq!(lines.text(), fresh.text());
            prop_assert_eq!(table(&lines), table(&fresh));
        }
    }

    #[test]
    fn replace_matches_a_fresh_table(old in text(), new in text()) {
        let mut lines = Lines::new(old);
        lines.replace(&new);
        let fresh = Lines::new(new);
        prop_assert_eq!(lines.text(), fresh.text());
        prop_assert_eq!(table(&lines), table(&fresh));
    }
}

#[test]
fn insert_between_cr_and_lf() {
    // The case of #598: line 0 used to be dropped, and the next edit panicked.
    let mut lines = Lines::new("a\r\nb".to_string());
    lines.edit(2..2, "\n");
    assert_eq!(lines.byte_to_line(0), Some(0));
    lines.edit(0..0, "x");
    assert_eq!(table(&lines), table(&Lines::new("xa\r\n\nb".to_string())));
}
