//! An incremental reparse equals a full parse whatever syntax errors the
//! text has (SPEC §14.2, #390): random edits to texts made of paragraphs of
//! broken pieces. The `reparse` fuzz target checks the same with inputs of
//! its own.

use folio_syntax::{Source, parse};

/// Pieces that open, close, continue or break something.
const PIECES: &[&str] = &[
    "\n",
    "\n",
    " ",
    " ",
    "  ",
    "a",
    "word b",
    "else",
    "else {x}",
    ".x",
    ".",
    "\"",
    "\"",
    "'",
    "#let f(x)",
    "#let a = ",
    "#let a = b\n",
    "#if x {y}",
    "#if x",
    "#f(",
    "#f[",
    "#f",
    "#",
    "(",
    ")",
    "[",
    "]",
    "{",
    "}",
    "$",
    "$ a_",
    "*",
    "**",
    "_",
    "`",
    "```",
    "/*",
    "*/",
    "/*{",
    "//",
    "- ",
    "+ ",
    "= ",
    "1. ",
    "/ t: ",
    "| a | b |\n",
    "<l",
    "<l>",
    "@r",
    ":",
    "\\",
    "\\\"",
    ";",
    "#rule q {",
    "#rule ",
    "#element e(",
    "x: 1",
    "=>",
    "=",
    "$:tex a$",
    "$:tex ",
    "https://a",
    "#(a, b) = c",
    "#((a) => b",
    "#{",
    "#return ",
    "#import \"a\": ",
    "-",
    "--",
    "é",
    "#for x in y ",
    "#while a ",
    "#include ",
    "#break",
    "#q.w(",
    " + ",
    "not ",
    "in ",
    "#!",
    "#let (a, b)",
    "\n]\n",
    "\n  #q[\n",
    "- a #let f(x)\"",
    "= a #let x \"",
    "_#if x \"_",
    "#q[#let x \"]",
    "/*\\n*/",
    "#let x /*\\n*/\"",
    "e\" f",
];

/// A xorshift generator: the edits are the same in every run.
struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 33) as usize % n
    }

    fn piece(&mut self) -> &'static str {
        PIECES[self.below(PIECES.len())]
    }
}

#[test]
fn random_edits_to_broken_text_reparse_as_a_full_parse() {
    let mut random = Random(390);
    let mut partial = 0;
    for _ in 0..4_000 {
        let mut text = String::new();
        for _ in 0..1 + random.below(40) {
            text.push_str(random.piece());
            if random.below(3) == 0 {
                text.push_str("\n\n");
            }
        }
        let mut source = Source::detached(text.clone());
        for _ in 0..6 {
            let mut bounds: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
            bounds.push(text.len());
            let start = random.below(bounds.len());
            let len = random.below(2) * random.below(6);
            let range = bounds[start]..bounds[(start + len).min(bounds.len() - 1)];
            let with = match random.below(5) {
                0 => String::new(),
                1 => "\n\n".to_owned(),
                2 => [random.piece(), random.piece()].concat(),
                _ => random.piece().to_owned(),
            };
            let before = text.clone();
            text.replace_range(range.clone(), &with);
            let reparsed = source.edit(range.clone(), &with);
            assert!(
                source.root().spanless_eq(&parse(&text)),
                "replacing {range:?} of {before:?} with {with:?} reparsed {reparsed:?} otherwise \
                 than a full parse"
            );
            partial += usize::from(reparsed != (0..text.len()));
        }
    }
    // Many of the edits are far enough from the ends to parse in part.
    assert!(partial > 3_000, "{partial} edits parsed in part");
}
