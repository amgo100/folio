//! The column a list, enum or term marker measures its item's continuation
//! lines against (SPEC §4.2): the characters before it on its line, or after
//! the `[` of a content block on its line, the indentation of that line plus
//! the characters from the `[` (#506, #597).

use folio_syntax::{Source, Span, SyntaxKind, SyntaxNode, parse};

/// The texts of the items of `kind` in `text`, outermost first.
fn items(text: &str, kind: SyntaxKind) -> Vec<String> {
    fn walk(node: &SyntaxNode, kind: SyntaxKind, out: &mut Vec<String>) {
        if node.kind() == kind {
            out.push(node.full_text().to_string());
        }
        for child in node.children() {
            walk(child, kind, out);
        }
    }
    let root = parse(text);
    assert!(!root.diagnosis().errors, "{text:?}");
    let mut out = Vec::new();
    walk(&root, kind, &mut out);
    out
}

#[test]
fn after_a_bracket_the_line_indentation_counts() {
    // The sub-item and its label are the first item's, as at a line start.
    assert_eq!(
        items("#[+ A\n  + B\n  <c>\n]", SyntaxKind::EnumItem),
        ["+ A\n  + B\n  <c>", "+ B"],
    );
    assert_eq!(
        items("#[+ A\n  + B\n  <c>\n]", SyntaxKind::EnumItem),
        items("+ A\n  + B\n  <c>\n", SyntaxKind::EnumItem),
    );
    assert_eq!(
        items(
            "#let q() = [+ Question\n  + Part <p>\n]",
            SyntaxKind::EnumItem
        ),
        ["+ Question\n  + Part <p>", "+ Part <p>"],
    );
    // The indentation of the bracket's line, not what stands before it.
    assert_eq!(
        items("  #f[- a\n   b]", SyntaxKind::ListItem),
        ["- a\n   b"]
    );
    assert_eq!(items("  #f[- a\n  b]", SyntaxKind::ListItem), ["- a"]);
    assert_eq!(
        items("a *b* c #f[- a\n b]", SyntaxKind::ListItem),
        ["- a\n b"]
    );
    // Characters between the bracket and the marker count.
    assert_eq!(items("#f[ - a\n b]", SyntaxKind::ListItem), ["- a"]);
    assert_eq!(items("#f[ - a\n  b]", SyntaxKind::ListItem), ["- a\n  b"]);
    // Nested markers on one line.
    assert_eq!(
        items("#f[- - a\n   b]", SyntaxKind::ListItem),
        ["- - a\n   b", "- a\n   b"],
    );
    // On a later line, the plain column.
    assert_eq!(
        items("#f[\n  - a\n   b]", SyntaxKind::ListItem),
        ["- a\n   b"]
    );
    assert_eq!(items("#f[\n  - a\n  b]", SyntaxKind::ListItem), ["- a"]);
}

#[test]
fn text_before_a_marker_counts_on_its_own_line() {
    assert_eq!(
        items("/* c */ - one\n     two", SyntaxKind::ListItem),
        ["- one"]
    );
    assert_eq!(
        items("/* c */ - one\n         two", SyntaxKind::ListItem),
        ["- one\n         two"],
    );
}

/// The two cases of #597: an edit before a marker on its line, outside the
/// range a reparse would otherwise take, gives the tree a full parse gives.
#[test]
fn edits_before_a_marker_reparse_as_a_full_parse() {
    for (text, at, with) in [
        ("a *b* c #f[- a\n              b]", 0, "xxxxx"),
        ("/* c */ - one\n     two", 4, "\n"),
        ("x\n  #f[- a\n  b]\n\ny", 2, ""),
        ("x\n /* */ - a\n  b\n\ny", 3, "\n"),
        // The indentation of a line inside a block, past whose end a `[`
        // opens a list on the same line.
        ("#g[\n  x] #f[- a\n  b]", 4, ""),
        ("#{\n  1} #f[- a\n  b]", 4, ""),
        ("#g[\n x] #f[- a\n  b]", 4, " "),
        ("x\n\n#g[x\n  y] #f[- a\n  b]\n\nz", 7, ""),
        ("#g[abc] #f[- a\n b]", 5, "z"),
    ] {
        let mut source = Source::detached(text);
        source.edit(at..at + usize::from(with.is_empty()), with);
        let mut incremental = source.root().clone();
        let mut fresh = parse(source.text());
        incremental.synthesize(Span::detached());
        fresh.synthesize(Span::detached());
        assert_eq!(incremental, fresh, "{:?}", source.text());
    }
}
