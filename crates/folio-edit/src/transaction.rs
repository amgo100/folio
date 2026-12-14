//! Transactions: typed operations on a buffer, checked against element
//! schemas and made as minimal text patches (SPEC §12.4).

use std::ops::Range;

use ecow::{EcoString, eco_format};
use folio_component::{
    BODY, Body, ElementSchema, FieldType, LAYOUT_HINTS, UNIVERSAL_FIELDS, is_ident,
};
use folio_syntax::fmt::Edits;
use folio_syntax::{LinkedNode, NodeId, Side, Source, SyntaxKind, SyntaxNode, parse_code};

use crate::EditError;
use crate::buffer::Buffer;
use crate::patch::{Patch, check_range};
use crate::schema::Schemas;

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
    /// Fails with [`EditError::NotInMarkup`] where the offset is not in the
    /// text of markup (inside code, a string, raw text or math).
    pub fn insert_text(&mut self, at: usize, text: &str) -> Result<(), EditError> {
        check_range(self.text(), &(at..at))?;
        if text.contains(['\n', '\r']) {
            return Err(EditError::LineBreakInText);
        }
        if text.is_empty() {
            return Ok(());
        }
        let before = signature(self.buffer.source.root(), 0..0);
        for level in [Escape::Backslash, Escape::Syntax, Escape::Punctuation] {
            let escaped = level.escape(text);
            let mut edits = Edits::new();
            edits.insert(at, escaped.as_str());
            self.edit(edits)?;
            let gap = at..at + escaped.len();
            let root = self.buffer.source.root();
            if signature(root, gap.clone()) == before && plain_text(root, gap) {
                return Ok(());
            }
            self.revert();
        }
        Err(EditError::NotInMarkup(at))
    }

    /// Splits the block at a byte offset in markup: a list or enum item
    /// gets a new item with the same marker after it, anything else a new
    /// paragraph at the same indentation. Spaces around the offset go.
    pub fn split_block(&mut self, at: usize) -> Result<(), EditError> {
        check_range(self.text(), &(at..at))?;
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
        self.edit_checked(edits)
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
        let end = at + call.len();
        let mut edits = Edits::new();
        edits.insert(at, call.as_str());
        self.edit_checked(edits)?;
        let placed = LinkedNode::new(self.buffer.source.root())
            .leaf_at(at, Side::After)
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
        self.edit_checked(edits)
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
        self.edit_checked(edits)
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
        let body: EcoString = self.text()[range.clone()].into();
        let mut edits = Edits::new();
        edits.insert(range.start, eco_format!("#{callee}["));
        edits.insert(range.end, "]");
        self.edit_checked(edits)?;
        let wrapped = LinkedNode::new(self.buffer.source.root())
            .leaf_at(range.start + 1, Side::After)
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
        self.edit_checked(edits)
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
        let moved: EcoString = self.text()[range.clone()].into();
        let mut edits = Edits::new();
        edits.delete(range);
        edits.insert(to, moved);
        self.edit_checked(edits)
    }

    /// Makes edits and keeps their patch.
    fn edit(&mut self, edits: Edits) -> Result<(), EditError> {
        let patch = Patch::new(self.text(), edits)?;
        self.buffer.apply(patch.forward());
        self.patches.push(patch);
        Ok(())
    }

    /// Makes edits, and takes them back if the file has more syntax errors
    /// after them than before.
    fn edit_checked(&mut self, edits: Edits) -> Result<(), EditError> {
        let before = errors(self.buffer.source.root());
        self.edit(edits)?;
        if errors(self.buffer.source.root()) > before {
            self.revert();
            return Err(EditError::Unbalanced);
        }
        Ok(())
    }

    /// Takes back the last patch.
    fn revert(&mut self) {
        let patch = self.patches.pop().expect("a patch to revert");
        self.buffer.apply(patch.inverse());
    }

    /// The schema of the element a callee names.
    fn schema(&self, callee: &str) -> Result<&'a ElementSchema, EditError> {
        self.schemas
            .element(callee)
            .ok_or_else(|| EditError::UnknownElement(callee.into()))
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
    /// Whether the parentheses hold a line break.
    multiline: bool,
}

impl Call {
    fn named(&self, field: &str) -> Option<&Arg> {
        self.items.iter().find(|a| a.is_named(field))
    }
}

struct Arg {
    range: Range<usize>,
    /// The name of a named argument without a scope (`marks`, but not
    /// `override@markscheme`).
    name: Option<EcoString>,
    /// The range of a named argument's value.
    value: Range<usize>,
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
            comma: None,
        }
    }

    fn is_named(&self, field: &str) -> bool {
        self.name.as_deref() == Some(field)
    }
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
            FieldType::Str | FieldType::Content => true,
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
enum Escape {
    /// Only backslashes, which always escape what follows.
    Backslash,
    /// The characters that start syntax wherever they stand.
    Syntax,
    /// Every ASCII punctuation character but quotes, which markup turns
    /// into the typographic quotes a typist means.
    Punctuation,
}

impl Escape {
    fn escape(self, text: &str) -> EcoString {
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
fn signature(root: &SyntaxNode, gap: Range<usize>) -> Vec<(SyntaxKind, usize, usize)> {
    fn walk(node: &LinkedNode<'_>, gap: &Range<usize>, out: &mut Vec<(SyntaxKind, usize, usize)>) {
        let leaf = node.get().children().len() == 0;
        if !(leaf && is_text(node.kind())) {
            let at = |p: usize| {
                if p <= gap.start {
                    p
                } else if p >= gap.end {
                    p - gap.len()
                } else {
                    gap.start
                }
            };
            let range = node.range();
            out.push((node.kind(), at(range.start), at(range.end)));
        }
        for child in node.children() {
            walk(&child, gap, out);
        }
    }
    let mut out = Vec::new();
    walk(&LinkedNode::new(root), &gap, &mut out);
    out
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

/// The number of syntax errors in a tree.
fn errors(node: &SyntaxNode) -> usize {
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
fn list_marker(line: &str) -> Option<&str> {
    let word = line.split([' ', '\t', '\n']).next()?;
    let followed = line.len() > word.len();
    let numbered = word
        .strip_suffix('.')
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    (followed && (matches!(word, "-" | "+" | "/") || numbered)).then_some(word)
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
