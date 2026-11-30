//! The formatter over the corpus: the parser's own (`tests/corpus`) and the
//! projects of `tests/corpus` at the repository root. Formatting a file
//! without syntax errors succeeds, gives a file that parses to an equivalent
//! tree, and is idempotent; a file with syntax errors is left alone.

use std::fs;
use std::path::{Path, PathBuf};

use folio_syntax::fmt::{self, FormatError};
use folio_syntax::{SyntaxNode, parse, parse_stylesheet};

/// Every `.fol` and `.fsty` file under `dir`, sorted.
fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display()))
        .map(|entry| entry.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            files(&path, out);
        } else if matches!(
            path.extension().and_then(|e| e.to_str()),
            Some("fol" | "fsty")
        ) {
            out.push(path);
        }
    }
}

/// The corpus files.
fn corpus() -> Vec<PathBuf> {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut out = Vec::new();
    files(&manifest.join("tests/corpus"), &mut out);
    files(&manifest.join("../../tests/corpus"), &mut out);
    assert!(out.len() > 10, "the corpus is missing");
    out
}

/// Parses a file by its extension.
fn parse_file(path: &Path, text: &str) -> SyntaxNode {
    match path.extension().and_then(|e| e.to_str()) {
        Some("fsty") => parse_stylesheet(text),
        _ => parse(text),
    }
}

#[test]
fn formatting_is_idempotent_and_keeps_meaning() {
    for path in corpus() {
        let text = fs::read_to_string(&path).unwrap();
        let root = parse_file(&path, &text);
        let broken = path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("broken-"));
        let result = fmt::format(&root);
        if broken {
            assert_eq!(result, Err(FormatError::Syntax), "{}", path.display());
            continue;
        }
        let edits = result.unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let once = edits.apply(&text);
        let reparsed = parse_file(&path, &once);
        assert!(
            !reparsed.diagnosis().errors,
            "{}: formatting gave syntax errors",
            path.display()
        );
        assert!(
            fmt::equivalent(&root, &reparsed),
            "{}: formatting changed the tree",
            path.display()
        );
        // The corpus's copies of SPEC's examples are in the canonical style
        // (SPEC's own text follows in a later edit).
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        assert!(
            !name.starts_with("spec-") || edits.is_empty(),
            "{}: SPEC's example is not formatted:\n{once}",
            path.display()
        );
        let again = fmt::format(&reparsed).unwrap();
        assert!(
            again.is_empty(),
            "{}: formatting is not idempotent:\n{}",
            path.display(),
            again.apply(&once)
        );
    }
}

/// The range of an unsound edit and whether it is the cause.
fn cause(at: fmt::Unsound) -> (std::ops::Range<usize>, bool) {
    (at.range, at.cause)
}

/// The edits of `text` that make each `(at, replaced, with)` change.
fn edits(text: &str, changes: &[(&str, usize, &str)]) -> fmt::Edits {
    let mut edits = fmt::Edits::new();
    for &(after, len, with) in changes {
        let at = text.find(after).unwrap() + after.len();
        edits.replace(at..at + len, with);
    }
    edits
}

#[test]
fn the_unsound_edit_is_named() {
    // Whitespace edits that keep the meaning, and one among them that
    // joins two words of a paragraph (#432).
    let text = "#let  a = 1\n#let b  =  2\nWord one.\n#f( 1 ,2 )\n";
    let root = parse(text);
    let sound = [("#let", 2, " "), ("let b", 2, " "), ("b  =", 2, " ")];
    let joined = ("Word", 1, "");
    let later = [("#f(", 1, ""), ("#f( 1", 1, ""), (",2", 1, "")];
    let mut all: Vec<_> = sound.to_vec();
    all.push(joined);
    all.extend(later);
    let at = text.find("Word").unwrap() + 4;
    assert_eq!(
        fmt::unsound_edit(&root, &edits(text, &all)).map(cause),
        Some((at..at + 1, true))
    );
    // The same edit alone, and first.
    assert_eq!(
        fmt::unsound_edit(&root, &edits(text, &[joined])).map(cause),
        Some((at..at + 1, true))
    );
    // Edits that keep the meaning name nothing.
    let mut kept: Vec<_> = sound.to_vec();
    kept.extend(later);
    assert_eq!(fmt::unsound_edit(&root, &edits(text, &kept)), None);
    assert_eq!(fmt::unsound_edit(&root, &fmt::Edits::new()), None);
}

#[test]
fn an_edit_that_breaks_the_syntax_is_named() {
    // The edit that leaves the stylesheet with a syntax error is named,
    // not the sound ones around it.
    let text = "doc {  font-size:  11pt; }\nheading  {}\n";
    let root = parse_stylesheet(text);
    let changes = [
        ("doc {", 2, " "),
        ("font-size:", 2, " "),
        ("heading", 2, " {} {"),
    ];
    let at = text.find("heading").unwrap() + 7;
    assert_eq!(
        fmt::unsound_edit(&root, &edits(text, &changes)).map(cause),
        Some((at..at + 2, true))
    );
}

#[test]
fn an_edit_unsound_only_after_another_is_named() {
    // Each edit alone keeps the meaning: deleting either space between
    // the words leaves one. Together they join the words, and the second
    // is the one named.
    let text = "Word  one.\n";
    let root = parse(text);
    let changes = [("Word", 1, ""), ("Word ", 1, "")];
    let at = text.find("Word ").unwrap() + 5;
    assert_eq!(
        fmt::unsound_edit(&root, &edits(text, &changes)).map(cause),
        Some((at..at + 1, true))
    );
}

#[test]
fn files_that_format_soundly_name_no_edit() {
    for path in corpus() {
        let text = fs::read_to_string(&path).unwrap();
        let root = parse_file(&path, &text);
        assert_eq!(fmt::unsound_at(&root), None, "{}", path.display());
    }
    // Nor does a file with syntax errors, which is not formatted at all.
    let root = parse("#let = \n");
    assert_eq!(fmt::unsound_at(&root), None);
    let edits = edits("#let = \n", &[("#let", 1, "")]);
    assert_eq!(fmt::unsound_edit(&root, &edits), None);
}

#[test]
fn an_edit_that_is_not_the_only_cause_says_so() {
    // Two edits that each change the meaning: the first is named, but the
    // other alone changes the meaning too, so it is not the cause alone.
    let text = "Word one twothree.\n";
    let root = parse(text);
    let changes = [("Word", 1, ""), ("two", 0, " ")];
    let at = text.find("Word").unwrap() + 4;
    assert_eq!(
        fmt::unsound_edit(&root, &edits(text, &changes)).map(cause),
        Some((at..at + 1, false))
    );
}
