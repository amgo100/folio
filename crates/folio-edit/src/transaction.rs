//! Transactions: typed operations on a buffer, checked against element
//! schemas and made as minimal text patches (SPEC §12.4).

use std::ops::Range;

use ecow::{EcoString, eco_format};
use folio_component::{
    BODY, Body, ElementSchema, FieldType, LAYOUT_HINTS, UNIVERSAL_FIELDS, is_ident,
};
use folio_syntax::fmt::Edits;
use folio_syntax::{
    LinkedNode, NodeId, Side, Source, SyntaxKind, SyntaxNode, ast, is_in_word, parse_code,
};

use crate::EditError;
use crate::buffer::Buffer;
use crate::mend::{emphasis, emphasis_call, mend};
use crate::patch::{Patch, check_range};
use crate::schema::Schemas;
use crate::selection::{Shown, body, keep_text};

/// The operations of one step of a buffer's history ([`Buffer::transact`]).
///
/// Each operation is made on the text at once, so the next sees its
/// result, and is kept as a [`Patch`] for undo. Operations that change
/// structure check that the file has no syntax errors it did not have
/// before, and leave the text as it was when it would.
pub struct Transaction<'a> {
    buffer: &'a mut Buffer,
    schemas: &'a dyn Schemas,
    patches: Vec<Patch>,
}

impl<'a> Transaction<'a> {
    /// The schemas the transaction is checked against.
    pub(crate) fn schemas(&self) -> &'a dyn Schemas {
        self.schemas
    }

    pub(crate) fn new(buffer: &'a mut Buffer, schemas: &'a dyn Schemas) -> Self {
        Self {
            buffer,
            schemas,
            patches: Vec::new(),
        }
    }

    pub(crate) fn finish(self) -> Vec<Patch> {
        self.patches
    }

    /// The text as the operations so far left it.
    pub fn text(&self) -> &str {
        self.buffer.text()
    }

    /// The text with its syntax tree, as the operations so far left it.
    pub fn source(&self) -> &Source {
        self.buffer.source()
    }

    /// Replaces a range of the source with text, unchecked: the source
    /// pane's edits, which may leave the file with syntax errors while the
    /// user types.
    pub fn edit_source(&mut self, range: Range<usize>, text: &str) -> Result<(), EditError> {
        let mut edits = Edits::new();
        edits.replace(range, text);
        self.edit(edits)
    }

    /// Inserts plain text at a byte offset in markup, as typed on the page:
    /// characters that markup would read as syntax are escaped with a
    /// backslash, only where they would be (`a*b` stays as it is, a lone
    /// `#` becomes `\#`). The text may not hold a line break; split the
    /// block with [`split_block`](Self::split_block) instead.
    ///
    /// Right beside strong or emphasised text a letter would stop the
    /// delimiter being one (`*strong*x`): such text goes inside it, at the
    /// side of the offset (`*strongx*`), so that it is not lost. Right after a
    /// reference, a bare link or a variable, which would go on into it, that
    /// is put in brackets (`#[@fig]s`), and a character that the text would
    /// make syntax is escaped (D-2229-1).
    ///
    /// On an empty line between two paragraphs, where Enter at a paragraph's
    /// end leaves the caret, it is a paragraph of its own.
    ///
    /// Between the delimiters of raw text it goes in as it is.
    ///
    /// Fails with [`EditError::NotInMarkup`] where the offset is not in the
    /// text of markup (inside code, a string or math), and where a backtick
    /// would end raw text.
    pub fn insert_text(&mut self, at: usize, text: &str) -> Result<(), EditError> {
        check_range(self.text(), &(at..at))?;
        if text.contains(['\n', '\r']) {
            return Err(EditError::LineBreakInText);
        }
        if text.is_empty() {
            return Ok(());
        }
        if raw_around(self.buffer.source.root(), at).is_some() {
            return self.insert_raw(at, text);
        }
        let before = signature(self.text(), self.buffer.source.root(), 0..0);
        let inside = inside_emphasis(self.buffer.source.root(), at);
        for place in std::iter::once(at).chain(inside) {
            for level in [Escape::Backslash, Escape::Syntax, Escape::Punctuation] {
                let escaped = level.escape(text);
                let mut edits = Edits::new();
                edits.insert(place, escaped.as_str());
                self.edit(edits)?;
                let gap = place..place + escaped.len();
                let root = self.buffer.source.root();
                if signature(self.text(), root, gap.clone()) == before && typed_text(root, gap) {
                    return Ok(());
                }
                self.revert();
            }
        }
        for level in [Escape::Backslash, Escape::Syntax, Escape::Punctuation] {
            if self.insert_paragraph(at, &level.escape(text))? {
                return Ok(());
            }
        }
        // The text would change what stands beside it: go on a reference's
        // name, make a `*` or an `@` that is a character syntax, or a hyphen
        // at the line's start an item's marker. What keeps that as it was is
        // written in the same patch.
        for level in [Escape::Backslash, Escape::Syntax, Escape::Punctuation] {
            let escaped = level.escape(text);
            if self.insert_beside(at, &escaped)? {
                return Ok(());
            }
        }
        Err(EditError::NotInMarkup(at))
    }

    /// Inserts text, escaped already, as a paragraph of its own on an empty
    /// line with an empty line before it and after it, or the end of the
    /// markup: where [`split_block`](Self::split_block) at a paragraph's end
    /// leaves the caret. Whether it is one there, with all else as it was.
    fn insert_paragraph(&mut self, at: usize, escaped: &str) -> Result<bool, EditError> {
        // Blanks at the start of a line show nothing, and would join the break.
        let escaped = escaped.trim_start_matches([' ', '\t']);
        if escaped.trim().is_empty() {
            return Ok(false);
        }
        // The break the text goes in becomes two, or ends at it.
        let others = |text: &str, root: &SyntaxNode, gap: Range<usize>| {
            let mut found = signature(text, root, gap);
            found.retain(|(kind, ..)| *kind != SyntaxKind::Parbreak);
            found
        };
        let root = self.buffer.source.root();
        let in_break = LinkedNode::new(root)
            .leaf_at(at, Side::Before)
            .is_some_and(|leaf| leaf.kind() == SyntaxKind::Parbreak);
        if !in_break {
            return Ok(false);
        }
        let before = others(self.text(), root, 0..0);
        let mut edits = Edits::new();
        edits.insert(at, escaped);
        self.edit(edits)?;
        let gap = at..at + escaped.len();
        let root = self.buffer.source.root();
        let linked = LinkedNode::new(root);
        let apart = |leaf: Option<LinkedNode<'_>>| {
            leaf.is_none_or(|leaf| match leaf.kind() {
                SyntaxKind::Parbreak => true,
                // The blanks at the end of a body or a file.
                SyntaxKind::Space => leaf.next_sibling_with_trivia().is_none(),
                SyntaxKind::RightBracket => true,
                _ => false,
            })
        };
        let alone = linked
            .leaf_at(gap.start, Side::Before)
            .is_some_and(|leaf| leaf.kind() == SyntaxKind::Parbreak)
            && apart(linked.leaf_at(gap.end, Side::After));
        if alone && typed_text(root, gap.clone()) && others(self.text(), root, gap) == before {
            return Ok(true);
        }
        self.revert();
        Ok(false)
    }

    /// Inserts text as it is into raw text, which has no escapes: a backtick
    /// that would end it is refused.
    fn insert_raw(&mut self, at: usize, text: &str) -> Result<(), EditError> {
        let root = self.buffer.source.root();
        let before = signature(self.text(), root, 0..0);
        // An empty line of a block may lack the indentation that is not shown
        // of the others, which would all move without it.
        let line = self.text()[..at].rfind('\n').map_or(0, |i| i + 1);
        let end = self.text()[at..]
            .find('\n')
            .map_or(self.text().len(), |i| at + i);
        let pad = match raw_around(root, at) {
            Some(raw) if raw.offset() < line && self.text()[line..end].trim().is_empty() => {
                let indent = dedent(&raw);
                EcoString::from(indent.get(at - line..).unwrap_or_default())
            }
            _ => EcoString::new(),
        };
        let mut edits = Edits::new();
        edits.insert(at, eco_format!("{pad}{text}"));
        self.edit(edits)?;
        let gap = at + pad.len()..at + pad.len() + text.len();
        let root = self.buffer.source.root();
        if signature(self.text(), root, gap.clone()) == before && typed_raw(root, gap) {
            return Ok(());
        }
        self.revert();
        Err(EditError::NotInMarkup(at))
    }

    /// Splits raw text at a byte offset between its delimiters: a block goes
    /// on in a new line, indented as the block is; text in a line becomes
    /// two pieces, each in a block of its own, or stays whole where the
    /// offset is at its end or start.
    fn split_raw(
        &mut self,
        at: usize,
        block: bool,
        range: &Range<usize>,
        body: Option<Range<usize>>,
    ) -> Result<(), EditError> {
        if block {
            let indent = raw_around(self.buffer.source.root(), at)
                .map_or_else(EcoString::new, |raw| dedent(&raw));
            let mut edits = Edits::new();
            edits.insert(at, eco_format!("\n{indent}"));
            return self.edit_checked(edits).map(|_| ());
        }
        let Some(body) = body else {
            return Err(EditError::NotInMarkup(at));
        };
        if at >= body.end {
            return self.split_block(range.end);
        }
        if at <= body.start {
            return self.split_block(range.start);
        }
        // Three backticks and more may be followed by a language's tag.
        if body.start - range.start > 1 {
            return Err(EditError::NotInMarkup(at));
        }
        let mut edits = Edits::new();
        edits.insert(at, "` `");
        self.edit(edits)?;
        self.split_block(at + 1).inspect_err(|_| self.revert())
    }

    /// Inserts text, escaped already, with what keeps the markup beside it as
    /// it was ([`mend`], [`keep_text`]), then with the character before or
    /// after it escaped as well, which may make a sign with it (`-1`, `--`).
    /// Whether it went in with the structure kept.
    fn insert_beside(&mut self, at: usize, escaped: &EcoString) -> Result<bool, EditError> {
        let root = self.buffer.source.root();
        let mut edits = Edits::new();
        edits.insert(at, escaped.clone());
        keep_text(self.text(), root, &mut edits, &markup_around(root, at), at);
        let mended = mend(self.text(), root, &edits);
        let mut candidates = vec![mended.clone()];
        let linked = LinkedNode::new(root);
        for place in [at.checked_sub(1), Some(at)].into_iter().flatten() {
            let plain = linked.leaf_at(place, Side::After).is_some_and(|leaf| {
                leaf.kind() == SyntaxKind::Text && leaf.parent_kind() == Some(SyntaxKind::Markup)
            });
            let sign = self.text().as_bytes().get(place);
            if plain
                && sign.is_some_and(u8::is_ascii_punctuation)
                && !mended
                    .iter()
                    .any(|e| e.range == (place..place) && e.text == "\\")
            {
                let mut edits = mended.clone();
                edits.insert(place, "\\");
                candidates.push(edits);
            }
        }
        for edits in candidates {
            // The insertion alone was tried already.
            if edits.len() > 1 && self.insert_among(at, escaped, &edits)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Makes `edits`, which insert `escaped` at `at` among others, and takes
    /// them back where the text changes the structure that the others leave;
    /// whether they stay.
    fn insert_among(
        &mut self,
        at: usize,
        escaped: &EcoString,
        edits: &Edits,
    ) -> Result<bool, EditError> {
        let mut others = Edits::new();
        let mut typed = false;
        for edit in edits {
            if !typed && edit.range == (at..at) && edit.text == *escaped {
                typed = true;
            } else {
                others.replace(edit.range.clone(), edit.text.clone());
            }
        }
        self.edit(others)?;
        let before = signature(self.text(), self.buffer.source.root(), 0..0);
        self.revert();
        let place = written(edits, at, escaped);
        self.edit(edits.clone())?;
        let gap = place..place + escaped.len();
        let root = self.buffer.source.root();
        if signature(self.text(), root, gap.clone()) == before && typed_text(root, gap) {
            return Ok(true);
        }
        self.revert();
        Ok(false)
    }

    /// Replaces a range of text with plain text, as typing over it, deleting
    /// it (with no text) or correcting its spelling does on the page. Text
    /// goes in as [`insert_text`](Self::insert_text) writes it, and the
    /// markup beside the range stays what it is: with the space deleted,
    /// `*bold* word` becomes `#strong[bold]word`, since a `*` inside a word
    /// is a character (SPEC §12.4, D-2083-1).
    ///
    /// Strong, emphasised, linked or locally formatted text whose whole text
    /// is deleted goes with its markup (D-2098-1).
    ///
    /// Text is deleted from code and strings too, where they are shown as
    /// written, but goes only into markup. Fails with
    /// [`EditError::Unbalanced`] where the file would have more syntax
    /// errors than before.
    pub fn replace_text(&mut self, range: Range<usize>, text: &str) -> Result<(), EditError> {
        check_range(self.text(), &range)?;
        if text.contains(['\n', '\r']) {
            return Err(EditError::LineBreakInText);
        }
        // Bold, italic or linked text whose last letter goes leaves no empty
        // markup behind, and what is left stays the text it was: the hyphen
        // of `b - c` is no item's marker without the `b`.
        if text.is_empty() && !self.text()[range.clone()].trim().is_empty() {
            let shown = Shown {
                ranges: None,
                objects: false,
            };
            if self.replace_selection(range.clone(), text, shown).is_ok() {
                return Ok(());
            }
        }
        self.replace_plain(range, text)
    }

    /// [`replace_text`](Self::replace_text) with all markup kept.
    pub(crate) fn replace_plain(
        &mut self,
        range: Range<usize>,
        text: &str,
    ) -> Result<(), EditError> {
        if range.is_empty() {
            return self.insert_text(range.start, text);
        }
        if !text.is_empty() {
            // In one patch where only text changes.
            let before = signature(self.text(), self.buffer.source.root(), range.clone());
            if raw_around(self.buffer.source.root(), range.start).is_some() {
                let mut edits = Edits::new();
                edits.replace(range.clone(), text);
                self.edit(edits)?;
                let gap = range.start..range.start + text.len();
                let root = self.buffer.source.root();
                if signature(self.text(), root, gap.clone()) == before && typed_raw(root, gap) {
                    return Ok(());
                }
                self.revert();
                return Err(EditError::NotInMarkup(range.start));
            }
            for level in [Escape::Backslash, Escape::Syntax, Escape::Punctuation] {
                let escaped = level.escape(text);
                let mut edits = Edits::new();
                edits.replace(range.clone(), escaped.as_str());
                self.edit(edits)?;
                let gap = range.start..range.start + escaped.len();
                let root = self.buffer.source.root();
                if signature(self.text(), root, gap.clone()) == before && typed_text(root, gap) {
                    return Ok(());
                }
                self.revert();
            }
        }
        let start = range.start;
        let root = self.buffer.source.root();
        let mut edits = Edits::new();
        edits.delete(range);
        if text.is_empty() {
            let block = markup_around(root, start);
            keep_text(self.text(), root, &mut edits, &block, start);
        }
        let made = self.edit_checked(edits)?;
        if text.is_empty() {
            return Ok(());
        }
        self.insert_text(moved(&made, start), text)
            .inspect_err(|_| self.revert())
    }

    /// Splits the block at a byte offset in markup: a list or enum item
    /// gets a new item with the same marker after it, anything else a new
    /// paragraph at the same indentation. Spaces around the offset go.
    ///
    /// Fails with [`EditError::InPipeRow`] in a cell of a table's pipe
    /// row, which is one line of the source, unless the offset is in
    /// brackets inside it (`| #cell[..] |`). A block of raw text gets a new
    /// line, and raw text in a line is split in two.
    pub fn split_block(&mut self, at: usize) -> Result<(), EditError> {
        check_range(self.text(), &(at..at))?;
        if in_pipe_row(&self.buffer.source, at) {
            return Err(EditError::InPipeRow(at));
        }
        if let Some(raw) = raw_around(self.buffer.source.root(), at) {
            let block = raw
                .get()
                .cast::<ast::Raw<'_>>()
                .is_some_and(ast::Raw::block);
            let (range, body) = (raw.range(), body(&raw));
            return self.split_raw(at, block, &range, body);
        }
        let text = self.text();
        let line_start = text[..at].rfind('\n').map_or(0, |i| i + 1);
        let line = &text[line_start..];
        let indent = &line[..line.len() - line.trim_start_matches([' ', '\t']).len()];
        let rest = &line[indent.len()..];
        let marker = list_marker(rest);
        let start =
            at - text[line_start..at].len() + text[line_start..at].trim_end_matches(' ').len();
        let start = start.max(line_start + indent.len() + marker.map_or(0, |m| m.len() + 1));
        let start = start.min(at);
        let end = at + (text[at..].len() - text[at..].trim_start_matches(' ').len());
        let end = end.min(text[at..].find('\n').map_or(text.len(), |i| at + i));
        let insert = match marker {
            Some(marker) => eco_format!("\n{indent}{} ", next_marker(marker)),
            None => eco_format!("\n\n{indent}"),
        };
        let mut edits = Edits::new();
        edits.replace(start..end, insert);
        self.edit_checked(edits).map(|_| ())
    }

    /// Inserts a call of an element at a byte offset in markup, as the
    /// insert menu does: `#question(marks: 2)[]`. `fields` are names and
    /// values written as script source, checked as
    /// [`set_field`](Self::set_field) checks them, and must give every
    /// field the element requires. `body` is markup source for the body,
    /// an empty one where the element has a body and none is given; an
    /// element without a body takes none.
    pub fn insert_element(
        &mut self,
        at: usize,
        callee: &str,
        fields: &[(&str, &str)],
        body: Option<&str>,
    ) -> Result<(), EditError> {
        check_range(self.text(), &(at..at))?;
        if !callee.split('.').all(is_ident) {
            return Err(EditError::UnknownElement(callee.into()));
        }
        let schema = self.schema(callee)?;
        let mut call = eco_format!("#{callee}");
        for (i, (field, value)) in fields.iter().enumerate() {
            let ty = field_type(schema, field)?;
            check_value(field, ty, value)?;
            if fields[..i].iter().any(|(f, _)| f == field) {
                return Err(EditError::InvalidValue {
                    field: (*field).into(),
                    message: "given twice".into(),
                });
            }
            call.push_str(if i == 0 { "(" } else { ", " });
            call.push_str(&eco_format!("{field}: {value}"));
        }
        if let Some(missing) = schema
            .fields
            .iter()
            .find(|f| f.default.is_none() && !fields.iter().any(|(n, _)| *n == f.name.as_str()))
        {
            return Err(EditError::RequiredField(missing.name.as_str().into()));
        }
        let has_body = !matches!(schema.body, Body::None);
        match (has_body, body) {
            (false, Some(_)) => return Err(EditError::NoBody(callee.into())),
            (false, None) if fields.is_empty() => call.push_str("()"),
            (false, None) => call.push(')'),
            (true, body) => {
                if !fields.is_empty() {
                    call.push(')');
                }
                call.push_str(&eco_format!("[{}]", body.unwrap_or_default()));
            }
        }
        let mut edits = Edits::new();
        edits.insert(at, call.as_str());
        let made = self.edit_checked(edits)?;
        let start = written(&made, at, &call);
        let end = start + call.len();
        let placed = LinkedNode::new(self.buffer.source.root())
            .leaf_at(start, Side::After)
            .is_some_and(|leaf| {
                leaf.kind() == SyntaxKind::Hash
                    && leaf.parent_kind() == Some(SyntaxKind::Markup)
                    && leaf.next_sibling().is_some_and(|call| {
                        call.kind() == SyntaxKind::FuncCall && call.range().end == end
                    })
            });
        if !placed {
            self.revert();
            return Err(EditError::NotInMarkup(at));
        }
        Ok(())
    }

    /// Replaces a range of markup text (a selected number, or nothing at a
    /// caret) with a call written as source, `#qty(9.81, "m/s^2")`: what an
    /// insert menu writes for a function that makes no element of its own.
    ///
    /// Fails with [`EditError::NotInMarkup`] where the range is not text of
    /// markup (inside a string, code or maths) or the source does not read
    /// there as one call, and with [`EditError::InvalidValue`] for source
    /// that does not start with `#` or holds a line break.
    pub fn insert_call(&mut self, range: Range<usize>, source: &str) -> Result<(), EditError> {
        check_range(self.text(), &range)?;
        if !source.starts_with('#') || source.contains(['\n', '\r']) {
            return Err(EditError::InvalidValue {
                field: "source".into(),
                message: "a call is written on one line, starting with `#`".into(),
            });
        }
        if !range.is_empty() && !plain_text(self.buffer.source.root(), range.clone()) {
            return Err(EditError::NotInMarkup(range.start));
        }
        // A caret between markup's nodes or in its text, never inside a
        // call, a reference or other syntax that it would split.
        if range.is_empty() && !markup_place(self.buffer.source.root(), range.start) {
            return Err(EditError::NotInMarkup(range.start));
        }
        // Nor before a heading's or an item's marker, which would read as
        // text after it.
        let marker = LinkedNode::new(self.buffer.source.root())
            .leaf_at(range.end, Side::After)
            .is_some_and(|leaf| {
                leaf.range().start == range.end
                    && matches!(
                        leaf.kind(),
                        SyntaxKind::HeadingMarker
                            | SyntaxKind::ListMarker
                            | SyntaxKind::EnumMarker
                            | SyntaxKind::TermMarker
                    )
            });
        if marker {
            return Err(EditError::NotInMarkup(range.end));
        }
        let at = range.start;
        let mut edits = Edits::new();
        edits.replace(range, source);
        let made = self.edit_checked(edits)?;
        let start = written(&made, at, source);
        let end = start + source.len();
        let placed = LinkedNode::new(self.buffer.source.root())
            .leaf_at(start, Side::After)
            .is_some_and(|leaf| {
                leaf.kind() == SyntaxKind::Hash
                    && leaf.parent_kind() == Some(SyntaxKind::Markup)
                    && leaf.next_sibling().is_some_and(|call| {
                        call.kind() == SyntaxKind::FuncCall && call.range().end == end
                    })
            });
        if !placed {
            self.revert();
            return Err(EditError::NotInMarkup(at));
        }
        Ok(())
    }

    /// Sets a field of the element a call makes (`#question(marks: 3)[..]`)
    /// to a value written as script source (`"3"`, `"\"hard\""`, `"(1, 2)"`):
    /// its value is replaced where the call gives the field, or the field
    /// added after the call's last argument where it does not.
    ///
    /// A field the call gives by position (`#image("a.png")`, the caption
    /// of `#figure[..][Caption]`) has its value replaced where it stands;
    /// one given as a content block after the parentheses takes only a
    /// content block (`[New caption]`).
    ///
    /// The field must be one of the element's own (not its body) or a
    /// field every element accepts, and a literal value must fit its type.
    pub fn set_field(&mut self, call: NodeId, field: &str, value: &str) -> Result<(), EditError> {
        let info = self.call(call)?;
        let schema = self.schema(&info.callee)?;
        let ty = field_type(schema, field)?;
        check_value(field, ty, value)?;
        let mut edits = Edits::new();
        if let Some(arg) = info.named(field) {
            edits.replace(arg.value.clone(), value);
        } else if let Some((range, block)) = info.positional(schema, field) {
            if block && !is_content_block(value) {
                return Err(EditError::InvalidValue {
                    field: field.into(),
                    message: "given as a content block after the call, so a content block".into(),
                });
            }
            edits.replace(range, value);
        } else if let Some(paren) = info.lparen {
            match info.items.last() {
                None => edits.insert(paren + 1, eco_format!("{field}: {value}")),
                Some(last) => match &last.comma {
                    Some(comma) if info.multiline => {
                        let indent = indentation(self.text(), last.range.start);
                        edits.insert(comma.end, eco_format!("\n{indent}{field}: {value},"));
                    }
                    _ => edits.insert(last.range.end, eco_format!(", {field}: {value}")),
                },
            }
        } else {
            edits.insert(info.args_start, eco_format!("({field}: {value})"));
        }
        self.edit_checked(edits).map(|_| ())
    }

    /// Removes a field from a call, with its comma; a call left with no
    /// arguments in parentheses before its body loses the parentheses.
    /// Removing a field the call does not give does nothing; a required
    /// field cannot be removed.
    pub fn remove_field(&mut self, call: NodeId, field: &str) -> Result<(), EditError> {
        let info = self.call(call)?;
        let schema = self.schema(&info.callee)?;
        field_type(schema, field)?;
        if schema.field(field).is_some_and(|f| f.default.is_none()) {
            return Err(EditError::RequiredField(field.into()));
        }
        let Some(index) = info.items.iter().position(|a| a.is_named(field)) else {
            return Ok(());
        };
        let item = &info.items[index];
        let end = item.comma.as_ref().map_or(item.range.end, |c| c.end);
        let range = if let Some(next) = info.items.get(index + 1) {
            item.range.start..next.range.start
        } else if let Some(prev) = index.checked_sub(1).map(|i| &info.items[i]) {
            match &prev.comma {
                Some(comma) if info.multiline => comma.end..end,
                _ => prev.range.end..end,
            }
        } else {
            let (Some(l), Some(r)) = (info.lparen, info.rparen) else {
                unreachable!("an argument stands in parentheses");
            };
            if info.body { l..r + 1 } else { l + 1..r }
        };
        let mut edits = Edits::new();
        edits.delete(range);
        self.edit_checked(edits).map(|_| ())
    }

    /// Sets the classes of an element's call (`class: "force weight"`);
    /// no classes removes the field.
    pub fn set_class(&mut self, call: NodeId, classes: &[&str]) -> Result<(), EditError> {
        if let Some(bad) = classes.iter().find(|c| !is_ident(c)) {
            return Err(EditError::InvalidValue {
                field: "class".into(),
                message: eco_format!("`{bad}` is not a class name"),
            });
        }
        if classes.is_empty() {
            return self.remove_field(call, "class");
        }
        self.set_field(call, "class", &eco_format!("\"{}\"", classes.join(" ")))
    }

    /// Sets a layout hint of an element's call (SPEC §5.4), such as
    /// `placement: "top"`, or removes it with `None`.
    pub fn set_hint(
        &mut self,
        call: NodeId,
        hint: &str,
        value: Option<&str>,
    ) -> Result<(), EditError> {
        if !LAYOUT_HINTS.contains(&hint) {
            return Err(EditError::NotAHint(hint.into()));
        }
        match value {
            Some(value) => self.set_field(call, hint, value),
            None => self.remove_field(call, hint),
        }
    }

    /// Wraps a range of markup in an element with a body: `Newton's law`
    /// becomes `#emph-term[Newton's law]`. The range must hold whole
    /// pieces of markup, so that it is the body unchanged.
    pub fn wrap_in(&mut self, range: Range<usize>, callee: &str) -> Result<(), EditError> {
        check_range(self.text(), &range)?;
        if !callee.split('.').all(is_ident) {
            return Err(EditError::UnknownElement(callee.into()));
        }
        let schema = self.schema(callee)?;
        if !matches!(schema.body, Body::Content(_)) {
            return Err(EditError::NoBody(callee.into()));
        }
        let open = eco_format!("#{callee}[");
        let mut edits = Edits::new();
        edits.insert(range.start, open.as_str());
        edits.insert(range.end, "]");
        let made = self.edit_checked(edits)?;
        let start = written(&made, range.start, &open);
        // The range, with what keeps its markup what it is.
        let body = start + open.len()..written(&made, range.end, "]");
        let body: EcoString = self.text()[body].into();
        let wrapped = LinkedNode::new(self.buffer.source.root())
            .leaf_at(start + 1, Side::After)
            .and_then(|leaf| ancestor(leaf, SyntaxKind::FuncCall))
            .and_then(|call| {
                let block = call.get().children().last()?.children().last()?.clone();
                (block.kind() == SyntaxKind::ContentBlock).then_some(block)
            })
            .is_some_and(|block| {
                let markup = block.children().find(|c| c.kind() == SyntaxKind::Markup);
                markup.map(|m| m.full_text()).unwrap_or_default() == body
            });
        if !wrapped {
            self.revert();
            return Err(EditError::Unbalanced);
        }
        Ok(())
    }

    /// Deletes a node, with the `#` before an embedded call.
    pub fn delete_node(&mut self, node: NodeId) -> Result<(), EditError> {
        let range = self.node_range(node)?;
        let mut edits = Edits::new();
        edits.delete(range);
        self.edit_checked(edits).map(|_| ())
    }

    /// Moves a node, with the `#` before an embedded call, to a byte
    /// offset outside it, in one patch. The caller chooses an offset where
    /// the node stands as it should, such as the start of a line for a
    /// block.
    pub fn move_node(&mut self, node: NodeId, to: usize) -> Result<(), EditError> {
        let range = self.node_range(node)?;
        check_range(self.text(), &(to..to))?;
        if range.start < to && to < range.end {
            return Err(EditError::MoveInsideItself);
        }
        let mut moved: EcoString = self.text()[range.clone()].into();
        let mut edits = Edits::new();
        // Emphasis moved into a word is written as a call.
        let text = self.text();
        let found = self.node(node)?;
        if let Some((_, body)) = emphasis(&found)
            && let mut inside = text[body.clone()].chars()
            && (is_in_word(text[..to].chars().next_back(), inside.next())
                || is_in_word(text[body].chars().next_back(), text[to..].chars().next()))
            && let root = LinkedNode::new(self.buffer.source.root())
            && let Some((call, others)) = emphasis_call(text, &root, &found, to)
        {
            moved = call;
            for at in others.into_iter().filter(|at| !range.contains(at)) {
                edits.insert(at, "\\");
            }
        }
        edits.delete(range);
        edits.insert(to, moved);
        self.edit_checked(edits).map(|_| ())
    }

    /// Deletes a range of markup as a selection is deleted on the page,
    /// across the elements it reaches into: the text, spaces and whole
    /// nodes inside the range go, and of the nodes it cuts, their opening
    /// and closing syntax stays (`#question[`, `]`, `*`), so the file stays
    /// balanced, but the markers of a heading or item it starts before go
    /// with the rest, so that block joins the one the range starts in, as
    /// a word processor joins them. A range that cuts into code, a string,
    /// raw text or math is refused with [`EditError::NotInMarkup`].
    pub fn delete_range(&mut self, range: Range<usize>) -> Result<(), EditError> {
        self.delete_range_at(range).map(|_| ())
    }

    /// [`delete_range`](Self::delete_range), answering where the start of
    /// the range is after it: earlier where an escape or shorthand the
    /// range starts inside went whole.
    pub(crate) fn delete_range_at(&mut self, range: Range<usize>) -> Result<usize, EditError> {
        check_range(self.text(), &range)?;
        if range.is_empty() {
            return Ok(range.start);
        }
        let mut cuts = Vec::new();
        cut(
            self.buffer.text(),
            &LinkedNode::new(self.buffer.source.root()),
            &range,
            &mut cuts,
        )?;
        let mut start = cuts
            .first()
            .map_or(range.start, |c| c.start.min(range.start));
        let mut edits = Edits::new();
        let mut merged: Option<Range<usize>> = None;
        for cut in cuts {
            match &mut merged {
                Some(last) if last.end == cut.start => last.end = cut.end,
                _ => {
                    if let Some(last) = merged.replace(cut) {
                        edits.delete(last);
                    }
                }
            }
        }
        if let Some(last) = merged {
            edits.delete(last);
        }
        if !edits.is_empty() {
            start = moved(&self.edit_checked(edits)?, start);
        }
        Ok(start)
    }

    /// Joins the block whose text starts at a byte offset to the block
    /// before it, as Backspace does at the start of a paragraph: the break
    /// between them goes, with the marker of a heading or item at `at`, so
    /// its text continues the block before in that block's kind. The
    /// inverse of [`split_block`](Self::split_block) where that left no
    /// spaces. For Delete at the end of a block, join the block after it.
    ///
    /// `at` must be at the start of a block's text, after its indentation
    /// and marker ([`EditError::NotAtBlockStart`]), and the block before
    /// must end in text of the same body, not in an embedded element's
    /// closing bracket or at the start of a body
    /// ([`EditError::NothingToJoin`]).
    pub fn join_blocks(&mut self, at: usize) -> Result<(), EditError> {
        check_range(self.text(), &(at..at))?;
        let text = self.text();
        let line_start = text[..at].rfind('\n').map_or(0, |i| i + 1);
        let line = text[line_start..].trim_start_matches([' ', '\t']);
        let first = text.len() - line.len();
        let marker = heading_marker(line).or_else(|| list_marker(line));
        let content = marker.map_or(first, |m| {
            first
                + m.len()
                + (line[m.len()..].len() - line[m.len()..].trim_start_matches([' ', '\t']).len())
        });
        if at != content
            && !(marker.is_some() && first + marker.map_or(0, str::len) < at && at <= content)
        {
            return Err(EditError::NotAtBlockStart(at));
        }
        let gap = text[..line_start].trim_end_matches([' ', '\t', '\n', '\r']);
        let end = gap.len();
        if line_start == 0 || !text[end..line_start].contains('\n') {
            return Err(EditError::NothingToJoin(at));
        }
        // The block before must end in markup of the same body: both
        // reach their nearest common markup through text structure alone,
        // not through an element's body or a closing bracket.
        let root = LinkedNode::new(self.buffer.source.root());
        let joinable = match (
            root.leaf_at(end, Side::Before),
            root.leaf_at(first, Side::After),
        ) {
            (Some(before), Some(after)) => {
                let common = ancestors(after.clone())
                    .find(|n| n.kind() == SyntaxKind::Markup && n.range().start <= end)
                    .map(|n| n.range());
                common.is_some_and(|common| {
                    textual_path(before, &common, false) && textual_path(after, &common, true)
                })
            }
            _ => false,
        };
        if !joinable {
            return Err(EditError::NothingToJoin(at));
        }
        // A line break inside a paragraph is no block break: the line
        // must start a block, or follow one.
        let before = root.leaf_at(end, Side::Before).expect("a leaf before");
        let after = root.leaf_at(first, Side::After).expect("a leaf after");
        let block_apart = |leaf: &LinkedNode<'_>, other: usize| {
            ancestors(leaf.clone()).any(|n| is_block_item(n.kind()) && !n.range().contains(&other))
        };
        if !has_kind(&root, end..line_start, SyntaxKind::Parbreak)
            && !block_apart(&before, first)
            && !block_apart(&after, end.saturating_sub(1))
        {
            return Err(EditError::NotAtBlockStart(at));
        }
        // An empty heading or item before keeps the space after its
        // marker, so it stays what it is and takes the text.
        let end = if is_marker(before.kind()) {
            end + (text[end..].len() - text[end..].trim_start_matches([' ', '\t']).len())
        } else {
            end
        };
        let start = if marker.is_some() { content } else { first };
        self.delete_range(end..start)
    }

    /// Makes edits and keeps their patch.
    pub(crate) fn edit(&mut self, edits: Edits) -> Result<(), EditError> {
        let patch = Patch::new(self.text(), edits)?;
        self.buffer.apply(patch.forward());
        self.patches.push(patch);
        Ok(())
    }

    /// Makes edits with what keeps the markup beside them as it was
    /// ([`mend`]), and takes them back if the file has more syntax errors
    /// after them than before. Returns the edits made.
    pub(crate) fn edit_checked(&mut self, edits: Edits) -> Result<Edits, EditError> {
        let root = self.buffer.source.root();
        let before = errors(root);
        for edit in &edits {
            check_range(self.text(), &edit.range)?;
        }
        let mended = mend(self.text(), root, &edits);
        // What the markup of a file with errors was is a guess: it is mended
        // only where the edit alone would add one.
        let plain = (before > 0 && mended != edits).then_some(edits);
        for edits in plain.into_iter().chain([mended]) {
            self.edit(edits.clone())?;
            if errors(self.buffer.source.root()) <= before {
                return Ok(edits);
            }
            self.revert();
        }
        Err(EditError::Unbalanced)
    }

    /// Makes edits as [`edit_checked`](Self::edit_checked) does, mended in a
    /// file with errors too.
    pub(crate) fn edit_mended(&mut self, edits: &Edits) -> Result<Edits, EditError> {
        let root = self.buffer.source.root();
        let before = errors(root);
        let mended = mend(self.text(), root, edits);
        self.edit(mended.clone())?;
        if errors(self.buffer.source.root()) <= before {
            return Ok(mended);
        }
        self.revert();
        Err(EditError::Unbalanced)
    }

    /// Whether the file has syntax errors.
    pub(crate) fn has_errors(&self) -> bool {
        errors(self.buffer.source.root()) > 0
    }

    /// How many patches were made.
    pub(crate) fn made(&self) -> usize {
        self.patches.len()
    }

    /// Takes back the last patch.
    pub(crate) fn revert(&mut self) {
        let patch = self.patches.pop().expect("a patch to revert");
        self.buffer.apply(patch.inverse());
    }

    /// The schema of the element a callee names.
    fn schema(&self, callee: &str) -> Result<&'a ElementSchema, EditError> {
        self.schemas
            .element(callee)
            .ok_or_else(|| EditError::UnknownElement(callee.into()))
    }

    /// The id of the live node with a span.
    pub(crate) fn id_of(&self, span: folio_syntax::Span) -> Option<NodeId> {
        self.buffer.ids.id(span)
    }

    /// The live node with an id.
    fn node(&self, id: NodeId) -> Result<LinkedNode<'_>, EditError> {
        self.buffer
            .ids
            .span(id)
            .and_then(|span| self.buffer.source.find(span))
            .ok_or(EditError::NoNode(id))
    }

    /// The range of a node, with the `#` before an embedded call.
    fn node_range(&self, id: NodeId) -> Result<Range<usize>, EditError> {
        let node = self.node(id)?;
        let mut range = node.range();
        if node.prev_sibling_kind() == Some(SyntaxKind::Hash)
            && self.text()[..range.start].ends_with('#')
        {
            range.start -= 1;
        }
        Ok(range)
    }

    /// The arguments of the call with an id.
    fn call(&self, id: NodeId) -> Result<Call, EditError> {
        let node = self.node(id)?;
        if node.kind() != SyntaxKind::FuncCall {
            return Err(EditError::NotACall(id));
        }
        let mut children = node.children();
        let callee = children.next().ok_or(EditError::NotACall(id))?;
        if !matches!(callee.kind(), SyntaxKind::Ident | SyntaxKind::FieldAccess) {
            return Err(EditError::NotACall(id));
        }
        let args = children.next_back().ok_or(EditError::NotACall(id))?;
        let mut call = Call {
            callee: callee.get().full_text(),
            args_start: args.offset(),
            lparen: None,
            rparen: None,
            items: Vec::new(),
            body: false,
            blocks: Vec::new(),
            spread: false,
            multiline: false,
        };
        for child in args.children() {
            match child.kind() {
                SyntaxKind::LeftParen => call.lparen = Some(child.offset()),
                SyntaxKind::RightParen => call.rparen = Some(child.offset()),
                SyntaxKind::Comma => {
                    if let Some(last) = call.items.last_mut() {
                        last.comma = Some(child.range());
                    }
                }
                SyntaxKind::ContentBlock if call.rparen.is_some() || call.lparen.is_none() => {
                    call.body = true;
                    call.blocks.push(child.range());
                }
                SyntaxKind::Spread => {
                    call.spread = true;
                    call.items.push(Arg::of(&child));
                }
                kind if kind.is_trivia() => {
                    if call.lparen.is_some() && call.rparen.is_none() {
                        call.multiline |= child.get().full_text().contains('\n');
                    }
                }
                _ => call.items.push(Arg::of(&child)),
            }
        }
        Ok(call)
    }
}

/// What a transaction needs to know of a call's arguments.
struct Call {
    callee: EcoString,
    /// Where the arguments start: the `(` or the first body.
    args_start: usize,
    lparen: Option<usize>,
    rparen: Option<usize>,
    /// The arguments in parentheses, in order.
    items: Vec<Arg>,
    /// Whether a content block follows the parentheses.
    body: bool,
    /// The content blocks after the parentheses, in order.
    blocks: Vec<Range<usize>>,
    /// Whether the parentheses hold a spread (`..args`), whose items take
    /// positions that the text does not show.
    spread: bool,
    /// Whether the parentheses hold a line break.
    multiline: bool,
}

impl Call {
    fn named(&self, field: &str) -> Option<&Arg> {
        self.items.iter().find(|a| a.is_named(field))
    }

    /// The range of the value the call gives `field` by position, as
    /// evaluation binds positional arguments (`bind_positional`): those
    /// in parentheses first, then the content blocks after them; and
    /// whether it is one of those content blocks. None where a spread
    /// argument takes positions the text does not show.
    fn positional(&self, schema: &ElementSchema, field: &str) -> Option<(Range<usize>, bool)> {
        if self.spread {
            return None;
        }
        let args: Vec<(Range<usize>, bool, bool)> = self
            .items
            .iter()
            .filter(|a| a.positional)
            .map(|a| (a.range.clone(), false, a.content))
            .chain(self.blocks.iter().map(|b| (b.clone(), true, true)))
            .collect();
        let named: Vec<&str> = self
            .items
            .iter()
            .filter_map(|a| a.name.as_deref())
            .collect();
        let named = given_by_name(schema, named);
        let content: Vec<bool> = args.iter().map(|a| a.2).collect();
        let index = schema
            .bind_positional(&named, &content)
            .iter()
            .position(|bound| *bound == Some(field))?;
        args.get(index)
            .map(|(range, block, _)| (range.clone(), *block))
    }
}

struct Arg {
    range: Range<usize>,
    /// The name of a named argument without a scope (`marks`, but not
    /// `override@markscheme`).
    name: Option<EcoString>,
    /// The range of a named argument's value.
    value: Range<usize>,
    /// Whether it is given by position: neither named nor spread.
    positional: bool,
    /// Whether it is a content block (`[..]`).
    content: bool,
    /// The comma after it.
    comma: Option<Range<usize>>,
}

impl Arg {
    fn of(node: &LinkedNode<'_>) -> Self {
        let mut name = None;
        let mut value = node.range();
        if node.kind() == SyntaxKind::Named {
            let children: Vec<_> = node.children().collect();
            let scoped = children.iter().any(|c| c.kind() == SyntaxKind::At);
            if !scoped {
                name = children.first().map(|c| c.get().full_text());
            }
            if let Some(last) = children.iter().rev().find(|c| !c.kind().is_trivia()) {
                value = last.range();
            }
        }
        Self {
            range: node.range(),
            name,
            value,
            positional: !matches!(node.kind(), SyntaxKind::Named | SyntaxKind::Spread),
            content: may_be_content(node.get()),
            comma: None,
        }
    }

    fn is_named(&self, field: &str) -> bool {
        self.name.as_deref() == Some(field)
    }
}

/// The fields a call gives by name, for `ElementSchema::bind_positional`:
/// `named`, and `variant` where an `#in-variant` or `#except-variant` names
/// switches or `variants` in its place, so that `#in-variant(audience: "teacher")[..]`
/// gives its block to the body (SPEC §6.2). The schema is one that has the
/// project's switches as fields.
pub fn given_by_name<'a>(schema: &ElementSchema, mut named: Vec<&'a str>) -> Vec<&'a str> {
    let condition = matches!(schema.name.as_str(), "in-variant" | "except-variant");
    if condition && named.iter().any(|name| schema.field(name).is_some()) {
        named.push("variant");
    }
    named
}

/// Whether a positional argument may be content, as evaluation binds a
/// content argument past fields given by name
/// (`ElementSchema::bind_positional`): anything but a literal of another
/// type, a formula (`$v$`, which evaluates to maths) or a label, so that a
/// variable or a call is taken as the content it most often is; a sum is content where one of its terms may be
/// (`[a] + [b]`), and a parenthesised expression where what it holds is.
pub fn may_be_content(node: &SyntaxNode) -> bool {
    let operands = || {
        node.children().filter(|c| {
            !c.kind().is_trivia()
                && !matches!(c.kind(), SyntaxKind::LeftParen | SyntaxKind::RightParen)
        })
    };
    match node.kind() {
        SyntaxKind::Str
        | SyntaxKind::Int
        | SyntaxKind::Float
        | SyntaxKind::Numeric
        | SyntaxKind::Bool
        | SyntaxKind::None
        | SyntaxKind::Auto
        | SyntaxKind::Array
        | SyntaxKind::Dict
        | SyntaxKind::Closure
        | SyntaxKind::Unary
        | SyntaxKind::Equation
        | SyntaxKind::Label => false,
        SyntaxKind::Binary => {
            operands().any(|c| c.kind() == SyntaxKind::Plus)
                && operands()
                    .filter(|c| c.kind() != SyntaxKind::Plus)
                    .any(may_be_content)
        }
        SyntaxKind::Parenthesized => operands().next().is_some_and(may_be_content),
        _ => true,
    }
}

/// Whether a value's source is one content block (`[New caption]`).
fn is_content_block(value: &str) -> bool {
    let root = parse_code(value);
    let mut exprs = root.children().filter(|c| !c.kind().is_trivia());
    exprs
        .next()
        .is_some_and(|e| e.kind() == SyntaxKind::ContentBlock)
        && exprs.next().is_none()
}

/// The type of a field that a call may set, `None` for a universal field.
fn field_type<'s>(
    schema: &'s ElementSchema,
    field: &str,
) -> Result<Option<&'s FieldType>, EditError> {
    if field == BODY {
        return Err(EditError::UnknownField {
            element: schema.name.as_str().into(),
            field: field.into(),
        });
    }
    if let Some(decl) = schema.field(field) {
        return Ok(Some(&decl.ty));
    }
    if UNIVERSAL_FIELDS.contains(&field) {
        return Ok(None);
    }
    Err(EditError::UnknownField {
        element: schema.name.as_str().into(),
        field: field.into(),
    })
}

/// Checks that a value is one expression and, where it is a literal, that
/// it fits the field's type. Other expressions are checked by evaluation.
fn check_value(field: &str, ty: Option<&FieldType>, value: &str) -> Result<(), EditError> {
    let root = parse_code(value);
    let exprs: Vec<_> = root.children().filter(|c| !c.kind().is_trivia()).collect();
    let invalid = |message: &str| EditError::InvalidValue {
        field: field.into(),
        message: message.into(),
    };
    if errors(&root) > 0 || exprs.len() != 1 {
        return Err(invalid("not one expression"));
    }
    if let Some(ty) = ty
        && literal_fits(ty, exprs[0]) == Some(false)
    {
        return Err(invalid("a literal of another type"));
    }
    Ok(())
}

/// Whether a literal fits a field's type; `None` for an expression that is
/// not a literal.
fn literal_fits(ty: &FieldType, expr: &SyntaxNode) -> Option<bool> {
    use SyntaxKind as K;
    let kind = expr.kind();
    if kind == K::None {
        return Some(true);
    }
    if matches!(ty, FieldType::Any | FieldType::Function) {
        return None;
    }
    Some(match kind {
        K::Int => matches!(ty, FieldType::Int | FieldType::Number),
        K::Float => matches!(ty, FieldType::Number),
        K::Bool => matches!(ty, FieldType::Bool),
        K::Str => match ty {
            // A field of data files takes one path as a string.
            FieldType::Str | FieldType::Content | FieldType::Files => true,
            FieldType::Choice(options) => {
                let text = expr.leaf_text();
                let inner = text
                    .get(1..text.len().saturating_sub(1))
                    .unwrap_or_default();
                options.iter().any(|o| o == inner)
            }
            _ => false,
        },
        K::ContentBlock => matches!(ty, FieldType::Content),
        K::Numeric => matches!(ty, FieldType::Length | FieldType::Duration),
        _ => return None,
    })
}

/// How much of typed text [`Transaction::insert_text`] escapes.
#[derive(Copy, Clone)]
pub(crate) enum Escape {
    /// Only backslashes, which always escape what follows.
    Backslash,
    /// The characters that start syntax wherever they stand.
    Syntax,
    /// Every ASCII punctuation character but quotes, which markup turns
    /// into the typographic quotes a typist means.
    Punctuation,
}

impl Escape {
    pub(crate) fn escape(self, text: &str) -> EcoString {
        let mut out = EcoString::new();
        for c in text.chars() {
            let escape = match self {
                Self::Backslash => c == '\\',
                Self::Syntax => "\\#[]$*_<@~|`".contains(c),
                Self::Punctuation => c.is_ascii_punctuation() && c != '\'' && c != '"',
            };
            if escape {
                out.push('\\');
            }
            out.push(c);
        }
        out
    }
}

/// The kinds of leaves that typed text may become.
fn is_text(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::Text | SyntaxKind::Space | SyntaxKind::Escape | SyntaxKind::SmartQuote
    )
}

/// The structure of a tree: every inner node and every leaf that is not
/// text, with its range, read as if the bytes of `gap` were not there.
/// Inserted text that leaves the structure as it was is text alone.
///
/// Ranges are counted in characters other than spaces and tabs: a node ends
/// at its last word, and the spaces after it (before a cell's pipe, at the
/// end of an item or before a blank line) become its own once another word
/// is typed after them.
fn signature(text: &str, root: &SyntaxNode, gap: Range<usize>) -> Vec<(SyntaxKind, usize, usize)> {
    fn walk(
        node: &LinkedNode<'_>,
        at: &impl Fn(usize) -> usize,
        out: &mut Vec<(SyntaxKind, usize, usize)>,
    ) {
        let leaf = node.get().children().len() == 0;
        if !(leaf && is_text(node.kind())) {
            let range = node.range();
            let (start, end) = (at(range.start), at(range.end));
            // A cell's markup that holds nothing but the gap is left out:
            // an empty cell has none.
            let empty_cell = node.kind() == SyntaxKind::Markup
                && start == end
                && node.parent_kind() == Some(SyntaxKind::TableRow);
            if !empty_cell {
                out.push((node.kind(), start, end));
            }
            // A row's cells counted, empty ones too: text typed after a
            // row's last pipe makes a cell of its own.
            if node.kind() == SyntaxKind::TableRow {
                let cells = node
                    .children()
                    .filter(|c| c.kind() == SyntaxKind::Markup)
                    .count();
                out.push((SyntaxKind::Markup, cells, usize::MAX));
            }
        }
        for child in node.children() {
            walk(&child, at, out);
        }
    }
    // The bytes that count, in order: a place is how many stand before it.
    let counted: Vec<usize> = text
        .bytes()
        .enumerate()
        .filter(|(i, b)| !matches!(b, b' ' | b'\t') && !gap.contains(i))
        .map(|(i, _)| i)
        .collect();
    let at = |p: usize| counted.partition_point(|&i| i < p);
    let mut out = Vec::new();
    walk(&LinkedNode::new(root), &at, &mut out);
    out
}

/// Whether the bytes of `range`, typed into markup, are text there: every
/// leaf that overlaps them is text in markup, or the spaces after a node
/// that ends at its last word, not those of an empty line, which take no
/// word after them.
pub(crate) fn typed_text(root: &SyntaxNode, range: Range<usize>) -> bool {
    fn walk(node: &LinkedNode<'_>, range: &Range<usize>) -> bool {
        let r = node.range();
        if r.end <= range.start || r.start >= range.end {
            return true;
        }
        if node.get().children().len() > 0 {
            return node.children().all(|c| walk(&c, range));
        }
        let parent = node.parent_kind();
        match node.kind() {
            SyntaxKind::Space | SyntaxKind::Parbreak => {
                let before = range.start.saturating_sub(r.start);
                let after_word = node.kind() == SyntaxKind::Space
                    || !node.get().leaf_text()[..before].contains('\n');
                after_word
                    && matches!(
                        parent,
                        Some(
                            SyntaxKind::Markup
                                | SyntaxKind::TableRow
                                | SyntaxKind::Heading
                                | SyntaxKind::ListItem
                                | SyntaxKind::EnumItem
                                | SyntaxKind::TermItem
                        )
                    )
            }
            kind => is_text(kind) && parent == Some(SyntaxKind::Markup),
        }
    }
    walk(&LinkedNode::new(root), &range)
}

/// Where text typed right beside strong or emphasised text at `at` goes in
/// it: past the closing delimiter that ends there, then past the opening
/// one that starts there.
fn inside_emphasis(root: &SyntaxNode, at: usize) -> Vec<usize> {
    let root = LinkedNode::new(root);
    let delimiter = |side| {
        root.leaf_at(at, side).filter(|leaf| {
            matches!(leaf.kind(), SyntaxKind::Star | SyntaxKind::Underscore)
                && matches!(
                    leaf.parent_kind(),
                    Some(SyntaxKind::Strong | SyntaxKind::Emph)
                )
        })
    };
    let ends = delimiter(Side::Before).filter(|leaf| leaf.next_sibling_kind().is_none());
    let starts = delimiter(Side::After).filter(|leaf| leaf.prev_sibling_kind().is_none());
    let places = [ends.map(|l| l.range().start), starts.map(|l| l.range().end)];
    places.into_iter().flatten().collect()
}

/// The raw text of markup that a caret at `at` stands in, between its
/// delimiters.
fn raw_around(root: &SyntaxNode, at: usize) -> Option<LinkedNode<'_>> {
    let root = LinkedNode::new(root);
    [Side::Before, Side::After].into_iter().find_map(|side| {
        let leaf = root.leaf_at(at, side)?;
        let raw = leaf.parent()?;
        let inside = leaf.kind() != SyntaxKind::RawDelim
            && raw.kind() == SyntaxKind::Raw
            && raw.parent_kind() == Some(SyntaxKind::Markup);
        inside.then(|| raw.clone())
    })
}

/// The indentation that a block of raw text leaves out of each of its lines.
fn dedent(raw: &LinkedNode<'_>) -> EcoString {
    raw.children()
        .filter(|n| {
            n.kind() == SyntaxKind::RawTrimmed && n.next_sibling_kind() == Some(SyntaxKind::Text)
        })
        .filter_map(|n| {
            let text = n.get().leaf_text();
            text.rfind('\n').map(|i| EcoString::from(&text[i + 1..]))
        })
        .max_by_key(EcoString::len)
        .unwrap_or_default()
}

/// Whether the bytes of `range` are text inside raw text.
pub(crate) fn typed_raw(root: &SyntaxNode, range: Range<usize>) -> bool {
    LinkedNode::new(root)
        .leaf_at(range.start, Side::After)
        .is_some_and(|leaf| {
            leaf.kind() == SyntaxKind::Text
                && leaf.parent_kind() == Some(SyntaxKind::Raw)
                && range.end <= leaf.range().end
        })
}

/// The range of the innermost markup that a caret at `at` stands in.
pub(crate) fn markup_around(root: &SyntaxNode, at: usize) -> Range<usize> {
    let mut found = 0..root.len();
    let mut node = LinkedNode::new(root);
    while let Some(child) = node.children().find(|c| {
        let r = c.range();
        (r.start < at && at < r.end)
            || (c.kind() == SyntaxKind::Markup && r.start <= at && at <= r.end)
    }) {
        if child.kind() == SyntaxKind::Markup {
            found = child.range();
        }
        node = child;
    }
    found
}

/// Where a place stands after edits that leave the byte before it or delete
/// what follows it: behind what was written up to it.
pub(crate) fn moved(edits: &Edits, at: usize) -> usize {
    edits
        .iter()
        .take_while(|e| e.range.end <= at)
        .fold(at, |now, e| now + e.text.len() - e.range.len())
}

/// Where the text an edit wrote at a place starts once all of them are made.
pub(crate) fn written(edits: &Edits, at: usize, text: &str) -> usize {
    edits
        .iter()
        .take_while(|e| e.range.start != at || e.text != text)
        .fold(at, |now, e| now + e.text.len() - e.range.len())
}

/// Whether `at` stands in a cell of a table's pipe row, not in brackets
/// inside it: also at the end of a row written without a closing pipe, whose
/// last cell the blanks after it belong to.
pub(crate) fn in_pipe_row(source: &Source, at: usize) -> bool {
    let before = source.text()[..at].trim_end_matches([' ', '\t']).len();
    let root = LinkedNode::new(source.root());
    let Some(leaf) = root.leaf_at(before, Side::Before) else {
        return false;
    };
    for node in ancestors(leaf) {
        let end = node.range().end;
        match node.kind() {
            // Between its brackets, content is on its own.
            SyntaxKind::ContentBlock if at < end => return false,
            SyntaxKind::TableRow => {
                let last = node.children().rfind(|c| c.kind() != SyntaxKind::Space);
                return at < end || last.is_some_and(|c| c.kind() == SyntaxKind::Markup);
            }
            _ => {}
        }
    }
    false
}

/// Whether every leaf that overlaps `range` is text in markup.
fn plain_text(root: &SyntaxNode, range: Range<usize>) -> bool {
    fn walk(node: &LinkedNode<'_>, range: &Range<usize>) -> bool {
        let r = node.range();
        if r.end <= range.start || r.start >= range.end {
            return true;
        }
        if node.get().children().len() == 0 {
            return is_text(node.kind()) && node.parent_kind() == Some(SyntaxKind::Markup);
        }
        node.children().all(|c| walk(&c, range))
    }
    walk(&LinkedNode::new(root), &range)
}

/// Whether a caret at `at` stands in markup: between the children of a
/// markup node, or inside a text or space of one.
fn markup_place(root: &SyntaxNode, at: usize) -> bool {
    let mut node = LinkedNode::new(root);
    loop {
        // A child that holds the caret, or markup it stands at the edge
        // of (the end of `#mark[3 marks]`, after `= ` or `*`).
        let inside = node
            .children()
            .find(|c| {
                let r = c.range();
                r.start < at && at < r.end
            })
            .or_else(|| {
                node.children().find(|c| {
                    let r = c.range();
                    c.kind() == SyntaxKind::Markup && r.start <= at && at <= r.end
                })
            });
        match inside {
            Some(child) => node = child,
            None => break,
        }
    }
    match node.kind() {
        SyntaxKind::Markup => true,
        SyntaxKind::Text | SyntaxKind::Space => node.parent_kind() == Some(SyntaxKind::Markup),
        _ => false,
    }
}

/// The number of syntax errors in a tree.
pub(crate) fn errors(node: &SyntaxNode) -> usize {
    usize::from(node.kind() == SyntaxKind::Error) + node.children().map(errors).sum::<usize>()
}

/// The nearest node of a kind at or above a node.
fn ancestor<'n>(node: LinkedNode<'n>, kind: SyntaxKind) -> Option<LinkedNode<'n>> {
    let mut node = node;
    loop {
        if node.kind() == kind {
            return Some(node);
        }
        node = node.parent()?.clone();
    }
}

/// The spaces and tabs a line starts with, for the line holding `at`.
fn indentation(text: &str, at: usize) -> &str {
    let start = text[..at].rfind('\n').map_or(0, |i| i + 1);
    let line = &text[start..];
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

/// The marker a list, enum or term item's line starts with: `-`, `+`,
/// `/` or a number with a full stop (`3.`).
pub(crate) fn list_marker(line: &str) -> Option<&str> {
    let word = line.split([' ', '\t', '\n']).next()?;
    let followed = line.len() > word.len();
    let numbered = word
        .strip_suffix('.')
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    (followed && (matches!(word, "-" | "+" | "/") || numbered)).then_some(word)
}

/// Whether a node is a heading or an item, a block with a marker.
pub(crate) fn is_block_item(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::Heading | SyntaxKind::ListItem | SyntaxKind::EnumItem | SyntaxKind::TermItem
    )
}

/// Whether a leaf is the marker of a heading or an item.
pub(crate) fn is_marker(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::HeadingMarker
            | SyntaxKind::ListMarker
            | SyntaxKind::EnumMarker
            | SyntaxKind::TermMarker
    )
}

/// Whether a leaf of a kind lies in a range.
fn has_kind(node: &LinkedNode<'_>, range: Range<usize>, kind: SyntaxKind) -> bool {
    let r = node.range();
    if r.end <= range.start || r.start >= range.end {
        return false;
    }
    node.kind() == kind || node.children().any(|c| has_kind(&c, range.clone(), kind))
}

/// A node and its ancestors, nearest first.
pub(crate) fn ancestors<'n>(node: LinkedNode<'n>) -> impl Iterator<Item = LinkedNode<'n>> {
    std::iter::successors(Some(node), |n| n.parent().cloned())
}

/// Whether a leaf of text reaches the markup with range `to` through text
/// structure alone: emphasis, references, headings and items, not an
/// element's body, code, raw text or math, and not from a closing
/// delimiter. Labels, links and references count as text, and the `#` of
/// an embedded call too where the leaf `starts` its block.
fn textual_path(leaf: LinkedNode<'_>, to: &Range<usize>, starts: bool) -> bool {
    if !is_text(leaf.kind())
        && !matches!(
            leaf.kind(),
            SyntaxKind::Star
                | SyntaxKind::Underscore
                | SyntaxKind::Shorthand
                | SyntaxKind::HeadingMarker
                | SyntaxKind::ListMarker
                | SyntaxKind::EnumMarker
                | SyntaxKind::TermMarker
                | SyntaxKind::Label
                | SyntaxKind::Link
                | SyntaxKind::RefMarker
        )
        // An embedded call may start the block after.
        && !(starts && leaf.kind() == SyntaxKind::Hash)
    {
        return false;
    }
    for node in ancestors(leaf).skip(1) {
        if node.kind() == SyntaxKind::Markup && node.range() == *to {
            return true;
        }
        if !matches!(
            node.kind(),
            SyntaxKind::Markup
                | SyntaxKind::Strong
                | SyntaxKind::Emph
                | SyntaxKind::Ref
                | SyntaxKind::Heading
                | SyntaxKind::ListItem
                | SyntaxKind::EnumItem
                | SyntaxKind::TermItem
        ) {
            return false;
        }
    }
    false
}

/// The marker a heading's line starts with (`==`), where it is one.
pub(crate) fn heading_marker(line: &str) -> Option<&str> {
    let marker = &line[..line.len() - line.trim_start_matches('=').len()];
    (!marker.is_empty() && line[marker.len()..].starts_with([' ', '\t', '\n'])).then_some(marker)
}

/// The ranges [`Transaction::delete_range`] deletes under a node.
fn cut(
    text: &str,
    node: &LinkedNode<'_>,
    range: &Range<usize>,
    out: &mut Vec<Range<usize>>,
) -> Result<(), EditError> {
    let r = node.range();
    if r.end <= range.start || r.start >= range.end || r.is_empty() {
        return Ok(());
    }
    if range.start <= r.start && r.end <= range.end {
        out.push(r);
        return Ok(());
    }
    let kind = node.kind();
    if node.get().children().len() == 0 {
        // A leaf the range cuts: text loses the part inside it; syntax
        // stays.
        match kind {
            SyntaxKind::Text | SyntaxKind::Space | SyntaxKind::Parbreak => {
                out.push(r.start.max(range.start)..r.end.min(range.end));
            }
            // One character written as several: it goes whole.
            SyntaxKind::Escape | SyntaxKind::Shorthand | SyntaxKind::SmartQuote => out.push(r),
            _ => {}
        }
        return Ok(());
    }
    let block = matches!(
        kind,
        SyntaxKind::Heading | SyntaxKind::ListItem | SyntaxKind::EnumItem | SyntaxKind::TermItem
    );
    match kind {
        SyntaxKind::Markup => {
            let children: Vec<_> = node.children().collect();
            for (i, child) in children.iter().enumerate() {
                let c = child.range();
                let inside = range.start <= c.start && c.end <= range.end;
                // A heading or item the range deletes the line break before,
                // without reaching into it, joins the block before too.
                if is_block_item(child.kind())
                    && range.end <= c.start
                    && text[range.end..c.start]
                        .trim_matches([' ', '\t'])
                        .is_empty()
                    && text[range.clone()].contains('\n')
                    && !text[..range.start]
                        .trim_end_matches([' ', '\t'])
                        .ends_with(['\n', '\r'])
                    && range.start > 0
                {
                    out.push(range.end..c.start);
                    for part in child.children() {
                        if part.kind() == SyntaxKind::Markup {
                            break;
                        }
                        out.push(part.range());
                    }
                    continue;
                }
                // The `#` of an embedded call stays while the call does.
                if inside
                    && child.kind() == SyntaxKind::Hash
                    && children.get(i + 1).is_some_and(|next| {
                        let n = next.range();
                        !(range.start <= n.start && n.end <= range.end)
                    })
                {
                    continue;
                }
                // A call the range holds whole goes with the `#` before it.
                if inside
                    && child.kind() != SyntaxKind::Hash
                    && i > 0
                    && children[i - 1].kind() == SyntaxKind::Hash
                    && children[i - 1].range().end == c.start
                    && children[i - 1].range().start < range.start
                {
                    out.push(children[i - 1].range());
                }
                cut(text, child, range, out)?;
            }
        }
        _ if block => {
            // The range starts before the block: its marker goes, joining
            // it to the block the range starts in. Its markup is cut.
            let joins = range.start < r.start;
            let mut marker = true;
            for child in node.children() {
                let c = child.range();
                let inside = range.start <= c.start && c.end <= range.end;
                match child.kind() {
                    SyntaxKind::Markup => {
                        marker = false;
                        cut(text, &child, range, out)?;
                    }
                    // A marker the range reaches into at all goes whole, with
                    // the space after it.
                    SyntaxKind::HeadingMarker
                    | SyntaxKind::ListMarker
                    | SyntaxKind::EnumMarker
                    | SyntaxKind::TermMarker
                    | SyntaxKind::Space
                        if joins && marker =>
                    {
                        out.push(c);
                    }
                    SyntaxKind::Colon if joins && inside => out.push(c),
                    SyntaxKind::Space if inside && !marker => out.push(c),
                    _ => {}
                }
            }
        }
        SyntaxKind::Strong
        | SyntaxKind::Emph
        | SyntaxKind::FuncCall
        | SyntaxKind::Args
        | SyntaxKind::ContentBlock
        | SyntaxKind::Ref
        | SyntaxKind::TableRow => cut_parts(text, node, range, out)?,
        _ => return Err(EditError::NotInMarkup(range.start.max(r.start))),
    }
    Ok(())
}

/// The ranges [`Transaction::delete_range`] deletes under emphasis, a
/// call, a reference or a table row the range reaches into: their
/// delimiters, callee, arguments, label and pipes stay, even inside the
/// range, and their markup is cut.
fn cut_parts(
    text: &str,
    node: &LinkedNode<'_>,
    range: &Range<usize>,
    out: &mut Vec<Range<usize>>,
) -> Result<(), EditError> {
    for child in node.children() {
        let c = child.range();
        if c.end <= range.start || c.start >= range.end {
            continue;
        }
        let inside = range.start <= c.start && c.end <= range.end;
        match child.kind() {
            // Markup inside the range goes whole.
            SyntaxKind::Markup => cut(text, &child, range, out)?,
            SyntaxKind::Args | SyntaxKind::ContentBlock => cut_parts(text, &child, range, out)?,
            // An argument, a callee or a string cut in part.
            _ if !inside => {
                return Err(EditError::NotInMarkup(range.start.max(c.start)));
            }
            _ => {}
        }
    }
    Ok(())
}

/// The marker of the item after one with `marker`.
fn next_marker(marker: &str) -> EcoString {
    match marker.strip_suffix('.').and_then(|n| n.parse::<u64>().ok()) {
        Some(n) => eco_format!("{}.", n + 1),
        None => marker.into(),
    }
}

impl std::fmt::Debug for Transaction<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Transaction")
            .field("buffer", &self.buffer)
            .field("patches", &self.patches)
            .finish_non_exhaustive()
    }
}
