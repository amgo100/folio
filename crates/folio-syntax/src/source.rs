// Derived from typst-syntax v0.15.1, crates/typst-syntax/src/source.rs.
// Copyright The Typst Project Developers. Licensed under Apache-2.0
// (third_party/typst/LICENSE). Modified for Folio.

//! Source file management.

use std::fmt::{self, Debug, Formatter};
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::sync::{Arc, OnceLock};

use crate::lines::Lines;
use crate::reparser::reparse;
use crate::{FileId, LinkedNode, Span, SpanNumber, SubRange, SyntaxNode, parse, parse_stylesheet};

/// A Folio source file containing the full source text, a mapping from byte
/// indices to lines/columns, and the parsed syntax tree.
///
/// All line and column indices start at zero, just like byte indices. Only for
/// user-facing display, you should add 1 to them.
///
/// Values of this type are cheap to clone. Hashing one walks its whole text
/// and tree.
#[derive(Clone, Hash)]
pub struct Source(Arc<SourceInner>);

/// The internal representation of a [`Source`].
#[derive(Clone)]
struct SourceInner {
    id: FileId,
    /// Whether the text is a stylesheet's, for a tree parsed on first use.
    stylesheet: bool,
    /// The syntax tree: set when the source is made, except for a source
    /// made by [`Source::deferred`], whose tree is parsed the first time
    /// something asks for it.
    root: OnceLock<SyntaxNode>,
    lines: Lines<String>,
}

impl Hash for SourceInner {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.id.hash(state);
        self.root().hash(state);
        self.lines.hash(state);
    }
}

impl SourceInner {
    fn new(id: FileId, stylesheet: bool, text: String, root: Option<SyntaxNode>) -> Self {
        Self {
            id,
            stylesheet,
            root: root.map(OnceLock::from).unwrap_or_default(),
            lines: Lines::new(text),
        }
    }

    /// The tree, parsed and numbered now if it was not yet.
    fn root(&self) -> &SyntaxNode {
        self.root
            .get_or_init(|| parsed(self.id, self.stylesheet, self.lines.text()))
    }
}

/// The numbered tree of a file's text.
fn parsed(id: FileId, stylesheet: bool, text: &str) -> SyntaxNode {
    let mut root = match stylesheet {
        true => parse_stylesheet(text),
        false => parse(text),
    };
    root.numberize(id, Span::FULL).unwrap();
    root
}

impl Source {
    /// Create a new source file.
    pub fn new(id: FileId, text: String) -> Self {
        let root = parsed(id, false, &text);
        Self(Arc::new(SourceInner::new(id, false, text, Some(root))))
    }

    /// Create a source file whose text is parsed, as a stylesheet's when
    /// `stylesheet` is set and as content otherwise, only the first time
    /// something asks for its tree, for a file the world holds that a build
    /// may never read. Its clones share that tree.
    pub fn deferred(id: FileId, stylesheet: bool, text: String) -> Self {
        Self(Arc::new(SourceInner::new(id, stylesheet, text, None)))
    }

    /// Create a source file that belongs to no project, usually for testing.
    /// Its id is [`FileId::DETACHED`].
    pub fn detached(text: impl Into<String>) -> Self {
        Self::new(FileId::DETACHED, text.into())
    }

    /// Create a new stylesheet (`.fsty`) source file. Edits reparse it as a
    /// stylesheet.
    pub fn stylesheet(id: FileId, text: String) -> Self {
        let root = parsed(id, true, &text);
        Self(Arc::new(SourceInner::new(id, true, text, Some(root))))
    }

    /// Create a stylesheet source file that belongs to no project, usually
    /// for testing. Its id is [`FileId::DETACHED`].
    pub fn detached_stylesheet(text: impl Into<String>) -> Self {
        Self::stylesheet(FileId::DETACHED, text.into())
    }

    /// Create a new source file with an already created syntax tree.
    pub fn with_root(id: FileId, text: String, root: SyntaxNode) -> Self {
        let stylesheet = root.kind() == crate::SyntaxKind::Stylesheet;
        Self(Arc::new(SourceInner::new(id, stylesheet, text, Some(root))))
    }

    /// The root node of the file's untyped syntax tree.
    pub fn root(&self) -> &SyntaxNode {
        self.0.root()
    }

    /// Whether the tree has been parsed: always, except for a source made
    /// by [`Self::deferred`] whose tree nothing has asked for yet.
    pub fn is_parsed(&self) -> bool {
        self.0.root.get().is_some()
    }

    /// The id of the source file.
    pub fn id(&self) -> FileId {
        self.0.id
    }

    /// The whole source as a string slice.
    pub fn text(&self) -> &str {
        self.0.lines.text()
    }

    /// An acceleration structure for conversion of UTF-8, UTF-16 and
    /// line/column indices.
    pub fn lines(&self) -> &Lines<String> {
        &self.0.lines
    }

    /// Fully replace the source text.
    ///
    /// This performs a naive (suffix/prefix-based) diff of the old and new text
    /// to produce the smallest single edit that transforms old into new and
    /// then calls [`edit`](Self::edit) with it.
    ///
    /// Returns the range in the new source that was ultimately reparsed.
    pub fn replace(&mut self, new: &str) -> Range<usize> {
        let Some((prefix, suffix)) = self.0.lines.replacement_range(new) else {
            return 0..0;
        };

        let old = self.text();
        let replace = prefix..old.len() - suffix;
        let with = &new[prefix..new.len() - suffix];
        self.edit(replace, with)
    }

    /// Edit the source file by replacing the given range.
    ///
    /// Returns the range in the new source that was ultimately reparsed.
    ///
    /// The method panics if the `replace` range is out of bounds.
    #[track_caller]
    pub fn edit(&mut self, replace: Range<usize>, with: &str) -> Range<usize> {
        let inner = Arc::make_mut(&mut self.0);
        // A deferred tree is parsed before the edit, which reparses it.
        inner.root();

        // Update the text and lines.
        inner.lines.edit(replace.clone(), with);

        // Incrementally reparse the replaced range.
        let root = inner.root.get_mut().expect("the tree was parsed above");
        reparse(root, inner.lines.text(), replace, with.len())
    }

    /// Find the node with the given span.
    ///
    /// Returns `None` if the span does not point into this source file.
    pub fn find(&self, span: Span) -> Option<LinkedNode<'_>> {
        if span.id() != Some(self.id()) {
            return None;
        }
        LinkedNode::new(self.root()).find(span)
    }

    /// Get the byte range for the given span number (and optional sub-range) in
    /// this file.
    ///
    /// The main way to get a [`SpanNumber`] is by unpacking a span with
    /// [`Span::get`], but it's likely easier to use `WorldExt::range` instead.
    pub fn range(&self, num: SpanNumber, sub_range: Option<SubRange>) -> Option<Range<usize>> {
        let overall = LinkedNode::new(self.root()).find_number(num)?.range();
        if let Some(sub_range) = sub_range {
            let range = sub_range.to_absolute(overall.start);
            assert!(range.end <= overall.end);
            Some(range)
        } else {
            Some(overall)
        }
    }
}

impl Debug for Source {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "Source({:?})", self.id())
    }
}

impl AsRef<str> for Source {
    fn as_ref(&self) -> &str {
        self.text()
    }
}

#[cfg(test)]
mod test {
    use super::Source;
    use crate::{LinkedNode, Side, Span, SubRange};

    #[test]
    fn test_source_sub_ranges() {
        let text = "= head <label>";
        let source = Source::detached(text);
        let get = |span: Span, sub_range| {
            let num = crate::SpanNumber(span.number());
            &text[source.range(num, sub_range).unwrap()]
        };
        let head = LinkedNode::new(source.root())
            .leaf_at(2, Side::After)
            .unwrap()
            .span();
        assert_eq!(get(head, None), "head");
        assert_eq!(get(head, SubRange::new(1, 3)), "ea");
        assert_eq!(get(head, SubRange::new(0, 1)), "h");
        assert_eq!(get(head, SubRange::new(0, 4)), "head");
        assert_eq!(get(head, SubRange::new(3, 4)), "d");
        let root = source.root().span();
        assert_eq!(get(root, None), text);
        assert_eq!(get(root, SubRange::new(3, 10)), "ead <la");
        assert_eq!(get(root, SubRange::new(0, 10)), "= head <la");
        assert_eq!(get(root, SubRange::new(3, 14)), "ead <label>");
    }

    #[test]
    fn a_deferred_source_is_parsed_when_its_tree_is_first_asked_for() {
        let id = crate::FileId::DETACHED;
        let text = "= Forces\n\nA *bold* claim.\n";
        let source = Source::deferred(id, false, text.to_owned());
        let clone = source.clone();
        assert_eq!(source.text(), text);
        assert!(!source.is_parsed());
        assert_eq!(source.root(), Source::new(id, text.to_owned()).root());
        // Its clones share the tree.
        assert!(clone.is_parsed());
        assert!(std::ptr::eq(clone.root(), source.root()));

        let sheet = "page { margin: 2cm; }\n";
        let deferred = Source::deferred(id, true, sheet.to_owned());
        assert_eq!(
            deferred.root(),
            Source::stylesheet(id, sheet.to_owned()).root()
        );

        // An edit parses the tree first and then reparses it.
        let mut edited = Source::deferred(id, false, text.to_owned());
        let mut eager = Source::new(id, text.to_owned());
        edited.edit(15..19, "thin");
        eager.edit(15..19, "thin");
        assert!(edited.is_parsed());
        assert_eq!(edited.text(), eager.text());
        assert_eq!(edited.root(), eager.root());
    }
}
