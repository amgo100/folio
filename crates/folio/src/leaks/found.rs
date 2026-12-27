//! The leaks found, as diagnostics at the hidden nodes.

use std::collections::HashSet;
use std::ops::Range;

use ecow::{EcoString, EcoVec, eco_format};
use folio_core::db::{Db, Project};
use folio_core::diag::Diagnostic;
use folio_core::span_map::text_range;
use folio_syntax::{DiagSpan, Source, Span, SubRange, SyntaxKind};

use super::hidden::{Mark, Passage};
use super::live::LIVE;
use super::{LEAK, LEAK_TEXT};

/// The leaks found, as diagnostics, one for each hidden node.
pub(super) struct Found<'a> {
    pub(super) variant: EcoString,
    /// What the output is called in a message: `PDF`, `PowerPoint file`.
    file: &'static str,
    reported: HashSet<(Span, &'static str, EcoString)>,
    pub(super) diagnostics: EcoVec<Diagnostic>,
    /// The text of the pages that provenance traces to what the variant
    /// shows ([`shows`](super::provenance::shows)), which the text search counts as shown.
    pub(super) drawn: String,
    /// The project whose sources a `leak-text` error is narrowed in to
    /// the words it quotes; with none, it is not (#678). Its sources are
    /// read only when an error is reported.
    pub(super) files: Option<(&'a dyn Db, Project)>,
    /// What a live presentation sends that the boxes checked are of (`a
    /// slide`, `a frame of an animation`), which messages name in place of
    /// a page.
    pub(super) sending: &'static str,
}

impl<'a> Found<'a> {
    pub(super) fn new(variant: Option<&str>) -> Self {
        Self::of(variant, "PDF")
    }

    /// What is found in an output called `file` in messages.
    pub(super) fn of(variant: Option<&str>, file: &'static str) -> Self {
        Self {
            file,
            variant: match variant {
                Some(name) => eco_format!("variant `{name}`"),
                None => "the document".into(),
            },
            reported: HashSet::new(),
            diagnostics: EcoVec::new(),
            drawn: String::new(),
            files: None,
            sending: "a page",
        }
    }

    /// Reports that an item of `what` came from the hidden node `at`.
    pub(super) fn provenance(&mut self, at: Span, what: &'static str) {
        // In a live presentation, once for each kind of box sent.
        if !self.reported.insert((at, LEAK, self.sending.into())) {
            return;
        }
        // A PowerPoint file's boxes and text of a page are pictures on
        // its slides, a Word document's pictures in it.
        let what: EcoString = match self.file {
            "PDF" => what.into(),
            "Word document" => what
                .replace("on a page", "in a picture in the document")
                .replace("of a page", "of a picture in the document")
                .into(),
            LIVE => what
                .replace("a page", self.sending)
                .replace("an image", &format!("an image on {}", self.sending))
                .into(),
            _ => what
                .replace("on a page", "in a picture on a slide")
                .replace("of a page", "of a picture on a slide")
                .into(),
        };
        let message = eco_format!(
            "content that {} does not show reaches its {}, in {what}",
            self.variant,
            self.file
        );
        self.diagnostics.push(
            Diagnostic::error(at, message)
                .with_code(LEAK)
                .with_hint("this is a bug in Folio or in a component; please report it"),
        );
    }

    /// Reports that the bytes `quote` of a hidden passage, the words
    /// `words`, are in the PDF; `cut` says whether the quote leaves words
    /// out ([`quoted`](super::search::quoted)). The error is at the node of the first letter or
    /// digit quoted (#548), narrowed to the quoted words in it where the
    /// node's source is its text (#678), with the hidden instance that
    /// hides it as a related span where that is elsewhere.
    pub(super) fn text(&mut self, passage: &Passage, quote: Range<usize>, words: &str, cut: bool) {
        let mark = passage.mark_at(quote.start);
        if !self.reported.insert((mark.node, LEAK_TEXT, words.into())) {
            return;
        }
        let at = self.narrow(passage, mark, quote);
        let message = eco_format!(
            "text that {} does not show is in its {}: \u{201c}{words}\u{201d}",
            self.variant,
            self.file
        );
        let mut diagnostic = Diagnostic::error(at, message)
            .with_code(LEAK_TEXT)
            .with_hint(if cut {
                "if this text may appear, add the whole passage it quotes the start of to \
                 `[leaks] allow` in folio.toml"
            } else {
                "if this text may appear, add it to `[leaks] allow` in folio.toml"
            });
        if self.elsewhere(mark.instance, mark.node) {
            diagnostic = diagnostic.with_related(
                mark.instance,
                eco_format!("{} does not show this, which holds the text", self.variant),
            );
        }
        self.diagnostics.push(diagnostic);
    }

    /// The bytes `quote` of a passage as a span: those of the text node of
    /// `mark` that the quote starts in, up to the node's end, where the
    /// node's source is its text ([`folio_core::span_map::text_range`]);
    /// else the node of `mark` whole.
    fn narrow(&self, passage: &Passage, mark: Mark, quote: Range<usize>) -> DiagSpan {
        let whole = DiagSpan::from(mark.node);
        let Some(end) = mark.end else {
            return whole;
        };
        let Some(source) = self.source(mark.node) else {
            return whole;
        };
        let to = quote.end.min(end);
        let Some(mut part) = passage.text.get(quote.start..to) else {
            return whole;
        };
        // A quote that runs on past the node ends at its last letter or
        // digit in it.
        if to < quote.end {
            part = part.trim_end_matches(|c: char| !c.is_alphanumeric());
        }
        let part = quote.start - mark.start..quote.start - mark.start + part.len();
        let narrowed = (|| {
            let node = source.find(mark.node)?.range();
            let bytes = text_range(&source, mark.node, part)?;
            if bytes == node {
                return None;
            }
            let sub = SubRange::new(bytes.start - node.start, bytes.end - node.start)?;
            Some(DiagSpan::from_span(mark.node, Some(sub)))
        })();
        narrowed.unwrap_or(whole)
    }

    /// Whether the hidden instance `instance` is elsewhere than `node`,
    /// as where the node is in a `#let` that the instance uses: its source
    /// does not hold the node's. An instance made in a closure, as by a
    /// helper that wraps its argument in an answer, is not named: its span
    /// is the helper's, the same for every answer it makes, and the text
    /// is where the helper is called.
    fn elsewhere(&self, instance: Span, node: Span) -> bool {
        if instance.is_detached() || instance == node {
            return false;
        }
        let Some(outer) = self.source(instance) else {
            return false;
        };
        let Some(made) = outer.find(instance) else {
            return false;
        };
        let mut up = made.parent();
        while let Some(parent) = up {
            if parent.kind() == SyntaxKind::Closure {
                return false;
            }
            up = parent.parent();
        }
        if instance.id() != node.id() {
            return true;
        }
        let Some(inner) = outer.find(node) else {
            return false;
        };
        let (outer, inner) = (made.range(), inner.range());
        !(outer.start <= inner.start && inner.end <= outer.end)
    }

    /// The source of the file that `span` points into, when the project is
    /// known and has it.
    fn source(&self, span: Span) -> Option<Source> {
        let (db, project) = self.files?;
        let id = span.id()?;
        project
            .sources(db)
            .values()
            .map(|file| file.source(db))
            .find(|source| source.id() == id)
            .cloned()
    }
}
