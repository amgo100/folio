//! Incremental reparses of a stylesheet after edits that break it give the
//! tree a fresh parse gives (#379): the guard of #334 parses an edit to a
//! tree with a syntax error in full.

use folio_syntax::{Source, Span, parse_stylesheet};

/// The start of `tests/corpus/maths/styles/maths.fsty` when #379 was found,
/// and the edits the differential harness made to it.
#[test]
fn edits_that_break_a_stylesheet_reparse_as_a_full_parse() {
    let text = "page { page-size: A5; margin-top: 18mm; margin-bottom: 18mm; margin-inner: 16mm; margin-outer: 16mm; }\n\
doc { font: \"Source Serif 4\"; font-size: 10.5pt; justify: true; hyphenate: true; }\n\
heading { font: \"Source Sans 3\"; space-before: 10pt; space-after: 4pt; keep-with-next: true; }\n\
heading[level=1] { font-size: 15pt; }\n\
math { numbering: \"(1)\"; space-before: 6pt; space-after: 6pt; }\n\
";
    let mut source = Source::detached_stylesheet(text);
    for (range, with) in [(272..280, ""), (3..16, ""), (269..271, ";")] {
        source.edit(range, with);
        let mut incremental = source.root().clone();
        let mut fresh = parse_stylesheet(source.text());
        incremental.synthesize(Span::detached());
        fresh.synthesize(Span::detached());
        assert_eq!(incremental, fresh, "{:?}", source.text());
    }
}
