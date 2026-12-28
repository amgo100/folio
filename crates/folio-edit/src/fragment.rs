//! Copying a selection made on the page as markup, and pasting it (SPEC
//! §12.4, D-2221-1).
//!
//! What is copied is what the pages show of the selection: its text with the
//! bold, italic, linked and locally formatted text it stands in, and the
//! formulas, references, notes and calls it holds whole. Comments, labels
//! and content the pages leave out are not copied. Blocks become lines, as
//! they do in the plain text of the clipboard, so that a heading or an item
//! is pasted as text of the block at the caret.
//!
//! Both ends read what they wrote again: a line of markup whose text and
//! formatting are not what was meant is written in a more careful form, with
//! calls for delimiters and then with escapes, and refused where that does
//! not help, so that the host can paste plain text.

use std::ops::Range;

use ecow::{EcoString, eco_format};
use folio_component::ElementKind;
use folio_syntax::ast::AstNode;
use folio_syntax::fmt::Edits;
use folio_syntax::{LinkedNode, Side, Source, SyntaxKind, SyntaxNode, ast, is_ident, parse};

use crate::EditError;
use crate::mend::{block_marker, emphasis};
use crate::patch::check_range;
use crate::schema::Schemas;
use crate::selection::{
    Letter, Shown, body, ends_block, has_content, inline_call, is_block, letters, region,
    stands_alone,
};
use crate::transaction::{
    Escape, Transaction, ancestors, errors, in_pipe_row, is_block_item, written,
};

/// A copied selection as markup.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct Fragment {
    /// The markup of each block, or part of one, that the selection holds.
    pub lines: Vec<EcoString>,
    /// The names the markup uses that the file it was copied from defines or
    /// imports, and the sources of its wildcard imports, as written with
    /// their quotes, where they may give one: a file without them cannot
    /// take it.
    pub names: Vec<EcoString>,
}

/// The markup of the bytes `range` of a source, of which the pages show the
/// ranges `shown`; `None` where it is plain text alone, or cannot be written
/// as markup of its own.
pub fn copy_markup(
    source: &Source,
    schemas: &dyn Schemas,
    range: Range<usize>,
    shown: &[Range<usize>],
) -> Option<Fragment> {
    check_range(source.text(), &range).ok()?;
    let root = LinkedNode::new(source.root());
    for form in Form::ALL {
        let mut writer = Writer::new(source.text(), schemas, range.clone(), Some(shown), form);
        writer.markup(&root);
        let copied = writer.finish()?;
        if !copied.formatted {
            return None;
        }
        let mut again = Vec::new();
        let whole = copied.lines.iter().all(|line| {
            read(line, schemas, form, &[]).is_some_and(|read| {
                again.extend(read.trace);
                read.lines.len() == 1
            })
        });
        if whole && again == copied.trace {
            let bound = file_names(source.root(), usize::MAX);
            return Some(Fragment {
                lines: copied.lines,
                names: needed(copied.used, &bound, schemas),
            });
        }
    }
    None
}

impl Transaction<'_> {
    /// Puts copied markup in place of a selection, or at the caret where
    /// `range` is empty, each line after the first in a block of its own; in
    /// a cell of a pipe row, all on its line.
    ///
    /// The selection goes as [`replace_selection`](Self::replace_selection)
    /// deletes it. The markup keeps the formatting it was copied with, inside
    /// that of the text it is put in.
    ///
    /// Fails, with the text left as it was, where the selection cannot go,
    /// where the file does not define one of `names`, and where the markup
    /// would not be there what it was where it was copied.
    pub fn insert_markup(
        &mut self,
        range: Range<usize>,
        lines: &[impl AsRef<str>],
        names: &[impl AsRef<str>],
        shown: Shown<'_>,
    ) -> Result<(), EditError> {
        let made = self.made();
        self.place_markup(range, lines, names, shown)
            .inspect_err(|_| {
                while self.made() > made {
                    self.revert();
                }
            })
    }

    fn place_markup(
        &mut self,
        range: Range<usize>,
        lines: &[impl AsRef<str>],
        names: &[impl AsRef<str>],
        shown: Shown<'_>,
    ) -> Result<(), EditError> {
        check_range(self.text(), &range)?;
        let start = range.start;
        let refused = EditError::NotInMarkup(start);
        // The other names are Folio's, which the file must not give a meaning
        // of its own.
        let used: Vec<EcoString> = lines
            .iter()
            .filter_map(|line| read(line.as_ref(), self.schemas(), Form::Short, &[]))
            .flat_map(|read| read.used.into_iter().map(|u| u.name))
            .filter(|name| !names.iter().any(|n| n.as_ref() == name))
            .collect();
        if !names.is_empty() || !used.is_empty() {
            let root = LinkedNode::new(self.source().root());
            let bound = file_names(self.source().root(), start);
            // A name of a block around the place would stand for another value.
            let local = root
                .leaf_at(start, Side::Before)
                .map_or_else(Vec::new, |leaf| local_names(&leaf));
            let has = |all: &[EcoString], name: &str| all.iter().any(|n| n == name);
            if !names
                .iter()
                .all(|n| has(&bound, n.as_ref()) && !has(&local, n.as_ref()))
                || used.iter().any(|n| has(&bound, n) || has(&local, n))
            {
                return Err(refused);
            }
        }
        let mut lines: Vec<EcoString> = lines.iter().map(|l| l.as_ref().into()).collect();
        // A character that no text holds keeps the place of what comes next.
        let mark = ('\u{e000}'..='\u{f8ff}')
            .find(|&c| !self.text().contains(c) && !lines.iter().any(|l| l.contains(c)))
            .ok_or_else(|| refused.clone())?;
        self.replace_selection(range, mark.encode_utf8(&mut [0; 4]), shown)?;
        let place = |tx: &Self| tx.text().find(mark).ok_or_else(|| refused.clone());
        let at = place(self)?;
        if in_pipe_row(self.source(), at) {
            lines = vec![lines.join(" ").into()];
            if lines[0].contains('\n') {
                return Err(EditError::InPipeRow(at));
            }
        }
        let Some((last, before)) = lines.split_last() else {
            return Err(refused);
        };
        for line in before {
            let at = place(self)?;
            self.put(at, mark, line, true)?;
            let at = place(self)?;
            self.split_block(at)?;
        }
        let at = place(self)?;
        self.put(at, mark, last, false)
    }

    /// Writes a line of markup in place of the `mark` at `at`, or before it
    /// where it is kept.
    fn put(&mut self, at: usize, mark: char, line: &str, keep: bool) -> Result<(), EditError> {
        let refused = EditError::NotInMarkup(at);
        let marked = at..at + mark.len_utf8();
        let root = LinkedNode::new(self.source().root());
        let outer = block(&root, at).ok_or_else(|| refused.clone())?;
        let region = region(&outer, &marked);
        let rest = self.text().len() - region.end;
        let outside = |all: Vec<Letter>, gap: &Range<usize>| {
            all.into_iter()
                .filter(|l| !gap.contains(&l.at))
                .map(|l| (l.letter, l.look))
                .collect::<Vec<_>>()
        };
        let before = outside(letters(self.text(), &root, &region), &marked);
        // The elements around the place.
        let here = self.trace(&outer, marked.clone());
        let around = here
            .first()
            .and_then(|m| m.strip_suffix(mark))
            .ok_or_else(|| refused.clone())?;
        let within: Vec<&str> = around.split('\0').collect();

        for form in Form::ALL {
            let Some(copied) = read(line, self.schemas(), form, &within) else {
                return Err(refused);
            };
            let [markup] = copied.lines.as_slice() else {
                return Err(refused);
            };
            let mut meant: Vec<EcoString> = copied
                .trace
                .iter()
                .map(|t| eco_format!("{around}{t}"))
                .collect();
            if keep {
                meant.extend(here.iter().cloned());
            }
            let mut text = markup.clone();
            if keep {
                text.push(mark);
            }
            for escape in [false, true] {
                // The bracket or semicolon after a call would be taken in.
                let after = self.text()[marked.end..].chars().next();
                if escape && !after.is_some_and(|c| c.is_ascii_punctuation()) {
                    continue;
                }
                let mut edits = Edits::new();
                edits.replace(marked.clone(), text.clone());
                if escape {
                    edits.insert(marked.end, "\\");
                }
                let Ok(made) = self.edit_checked(edits) else {
                    continue;
                };
                let start = written(&made, at, &text);
                let gap = start..start + text.len();
                let now = region.start..self.text().len() - rest;
                let root = LinkedNode::new(self.source().root());
                let same = outside(letters(self.text(), &root, &now), &gap) == before
                    && block(&root, gap.start)
                        .is_some_and(|outer| self.trace(&outer, gap.clone()) == meant);
                if same {
                    return Ok(());
                }
                self.revert();
            }
        }
        Err(refused)
    }

    /// What a range of a block's markup holds.
    fn trace(&self, outer: &LinkedNode<'_>, range: Range<usize>) -> Vec<EcoString> {
        let mut writer = Writer::new(self.text(), self.schemas(), range, None, Form::Short);
        writer.markup(outer);
        writer.trace
    }
}

/// The markup of the block around a place, outside the elements of the line
/// it stands in.
fn block<'a>(root: &LinkedNode<'a>, at: usize) -> Option<LinkedNode<'a>> {
    ancestors(root.leaf_at(at, Side::After)?).find(|node| {
        node.kind() == SyntaxKind::Markup
            && !ancestors(node.clone())
                .skip(1)
                .find(|n| !matches!(n.kind(), SyntaxKind::Args | SyntaxKind::ContentBlock))
                .is_some_and(|n| body(&n).is_some())
    })
}

/// Reads one line of markup and writes it in a form, without the emphasis
/// that the elements `within` give it already.
fn read(line: &str, schemas: &dyn Schemas, form: Form, within: &[&str]) -> Option<Written> {
    let root = parse(line);
    if errors(&root) > 0 {
        return None;
    }
    let mut writer = Writer::new(line, schemas, 0..line.len(), None, form);
    writer.within = within;
    writer.markup(&LinkedNode::new(&root));
    writer.finish()
}

/// A name that markup uses.
#[derive(Debug, Clone, Eq, PartialEq, Ord, PartialOrd)]
struct Used {
    name: EcoString,
    /// Whether it is written in a formula, which knows more names.
    math: bool,
}

/// Adds the names that a declaration binds; `import "file.fol": *`, whose
/// names the text does not tell, adds its source as it is written, which is
/// no name.
fn binds(node: &SyntaxNode, out: &mut Vec<EcoString>) {
    let mut parts = node.children().filter(|c| !c.kind().is_trivia());
    match node.kind() {
        SyntaxKind::ModuleImport => {
            let Some(import) = node.cast::<ast::ModuleImport<'_>>() else {
                return;
            };
            match (import.new_name(), import.imports()) {
                (Some(name), _) => out.push(name.get().clone()),
                (None, None) => out.extend(import.bare_name().ok()),
                _ => {}
            }
            match import.imports() {
                Some(ast::Imports::Wildcard) => {
                    out.push(import.source().to_untyped().full_text());
                }
                Some(ast::Imports::Items(items)) => {
                    out.extend(items.iter().map(|item| item.bound_name().get().clone()));
                }
                None => {}
            }
        }
        SyntaxKind::ElementDecl => out.extend(
            parts
                .find(|c| c.kind() == SyntaxKind::Ident)
                .map(SyntaxNode::full_text),
        ),
        SyntaxKind::LetBinding => match parts.nth(1) {
            Some(f) if f.kind() == SyntaxKind::Closure => {
                out.extend(f.children().next().map(SyntaxNode::full_text));
            }
            Some(pattern) => idents(pattern, out),
            None => {}
        },
        _ => {}
    }
}

fn idents(node: &SyntaxNode, out: &mut Vec<EcoString>) {
    if node.kind() == SyntaxKind::Ident {
        out.push(node.leaf_text().clone());
    }
    node.children().for_each(|c| idents(c, out));
}

/// Whether a name of [`binds`] is the source of a wildcard import.
fn is_wildcard(name: &str) -> bool {
    !is_ident(name)
}

/// The names that a file's own declarations bind, up to a place.
fn file_names(root: &SyntaxNode, before: usize) -> Vec<EcoString> {
    let mut out = Vec::new();
    let mut at = 0;
    for child in root.children() {
        at += child.len();
        if at > before {
            break;
        }
        binds(child, &mut out);
    }
    out
}

/// The names bound around a node inside the file's blocks, loops and
/// functions, which mean nothing outside them.
fn local_names(node: &LinkedNode<'_>) -> Vec<EcoString> {
    let mut out = Vec::new();
    for outer in ancestors(node.clone()).skip(1) {
        out.extend(given(&outer));
        if outer.parent().is_none() {
            break;
        }
        for child in outer.children().take_while(|c| c.offset() < node.offset()) {
            binds(child.get(), &mut out);
        }
    }
    out
}

/// The names that the markup `used` and that a file without its
/// declarations `bound` cannot take.
fn needed(mut used: Vec<Used>, bound: &[EcoString], schemas: &dyn Schemas) -> Vec<EcoString> {
    used.sort();
    used.dedup();
    let (names, others): (Vec<_>, Vec<_>) = used.into_iter().partition(|u| bound.contains(&u.name));
    let mut names: Vec<_> = names.into_iter().map(|u| u.name).collect();
    names.dedup();
    // What is neither the file's nor Folio's comes from a wildcard import.
    if others.iter().any(|u| !schemas.is_builtin(&u.name, u.math)) {
        names.extend(bound.iter().filter(|n| is_wildcard(n)).cloned());
    }
    names
}

/// How markup is written.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
enum Form {
    /// Emphasis with its delimiters.
    Short,
    /// The same, with references in brackets, which letters may follow.
    Apart,
    /// Emphasis as a call too, `#strong[..]`, which can stand inside a word.
    Calls,
    /// The same, with every character escaped that could be syntax.
    Escaped,
}

impl Form {
    const ALL: [Self; 4] = [Self::Short, Self::Apart, Self::Calls, Self::Escaped];
}

/// What parts the pieces of content in a node.
#[derive(Debug, Copy, Clone)]
enum Between {
    Lines,
    Spaces,
    Nothing,
}

/// What a [`Writer`] wrote.
struct Written {
    lines: Vec<EcoString>,
    trace: Vec<EcoString>,
    used: Vec<Used>,
    formatted: bool,
}

/// Writes what a range of markup shows as markup of its own.
struct Writer<'a> {
    text: &'a str,
    schemas: &'a dyn Schemas,
    range: Range<usize>,
    /// The ranges that the pages show; everything with none given.
    shown: Option<&'a [Range<usize>]>,
    form: Form,
    /// The elements around the place it is written to.
    within: &'a [&'a str],
    lines: Vec<EcoString>,
    /// The line being written.
    line: EcoString,
    /// The elements around what is written, each ended with a NUL.
    look: EcoString,
    /// Each letter and object written, with its look.
    trace: Vec<EcoString>,
    /// The names used.
    used: Vec<Used>,
    /// Whether anything but text was written.
    formatted: bool,
    broken: bool,
}

impl<'a> Writer<'a> {
    fn new(
        text: &'a str,
        schemas: &'a dyn Schemas,
        range: Range<usize>,
        shown: Option<&'a [Range<usize>]>,
        form: Form,
    ) -> Self {
        Self {
            text,
            schemas,
            range,
            shown,
            form,
            within: &[],
            lines: Vec::new(),
            line: EcoString::new(),
            look: EcoString::new(),
            trace: Vec::new(),
            used: Vec::new(),
            formatted: false,
            broken: false,
        }
    }

    /// What was written; none where the markup has errors.
    fn finish(mut self) -> Option<Written> {
        // The blanks at the end of the last line stay, as those before the
        // first do: they part it from the text it is put beside.
        let blank = self.line.len() > trimmed(&self.line).len();
        let count = self.lines.len();
        self.flush();
        if blank && self.lines.len() > count {
            self.lines.last_mut()?.push(' ');
        }
        (!self.broken && !self.lines.is_empty()).then_some(Written {
            lines: self.lines,
            trace: self.trace,
            used: self.used,
            formatted: self.formatted,
        })
    }

    /// Ends the line.
    fn flush(&mut self) {
        let line = std::mem::take(&mut self.line);
        let mut line = trimmed(&line);
        if !self.lines.is_empty() {
            line = line.trim_start_matches(' ');
        }
        if !line.trim().is_empty() {
            self.lines.push(unmarked(line));
        }
    }

    fn space(&mut self) {
        if !self.line.ends_with(' ') {
            self.line.push(' ');
        }
    }

    fn part(&self, r: &Range<usize>) -> Range<usize> {
        let start = r.start.max(self.range.start);
        start..r.end.min(self.range.end).max(start)
    }

    fn shows(&self, r: &Range<usize>) -> bool {
        self.shown
            .is_none_or(|all| all.iter().any(|s| s.start < r.end && r.start < s.end))
    }

    /// Whether the selection holds a node whole.
    fn whole(&self, r: &Range<usize>) -> bool {
        self.range.start <= r.start && r.end <= self.range.end
    }

    fn mark(&mut self, what: &str) {
        self.trace.push(eco_format!("{}{what}", self.look));
    }

    fn letters(&mut self, text: &str) {
        for c in text.chars().filter(|c| !c.is_whitespace()) {
            self.mark(c.encode_utf8(&mut [0; 4]));
        }
    }

    /// Writes the text shown of a range that is not written as it is: a
    /// string, code, or part of a formula.
    fn plain(&mut self, r: &Range<usize>) {
        let part = self.part(r);
        let whole = [part.clone()];
        let mut at = None;
        for shown in self.shown.unwrap_or(&whole) {
            let s = shown.start.max(part.start)..shown.end.min(part.end);
            if s.start >= s.end {
                continue;
            }
            if let Some(at) = at.filter(|&at| at < s.start) {
                self.gap(&self.text[at..s.start]);
            }
            self.words(&self.text[s.clone()]);
            at = Some(s.end);
        }
    }

    /// Writes text that is not markup.
    fn words(&mut self, text: &str) {
        const JOINED: [&str; 5] = ["--", "-?", "...", "//", "/*"];
        for (i, line) in text.split('\n').enumerate() {
            if i > 0 {
                self.flush();
            }
            let joined = JOINED.iter().any(|j| line.contains(j));
            let escape = if joined || self.form == Form::Escaped {
                Escape::Punctuation
            } else {
                Escape::Syntax
            };
            self.line.push_str(&escape.escape(line));
            self.letters(line);
        }
    }

    /// Writes the text shown of a string.
    fn string(&mut self, node: &LinkedNode<'_>) {
        let r = node.range();
        if !self.shows(&self.part(&r)) {
            return;
        }
        let whole = self
            .whole(&r)
            .then(|| node.get().cast::<ast::Str<'_>>())
            .flatten();
        match whole {
            Some(string) => self.words(&string.get()),
            None => self.plain(&r),
        }
    }

    fn gap(&mut self, gap: &str) {
        if gap.contains('\n') {
            self.flush();
        } else if gap.contains(char::is_whitespace) {
            self.space();
        }
    }

    /// Writes markup.
    fn markup(&mut self, markup: &LinkedNode<'_>) {
        // Whether a call was written last, which a semicolon may end.
        let mut call = false;
        for node in markup.children() {
            let r = node.range();
            if r.end <= self.range.start || r.start >= self.range.end {
                continue;
            }
            let part = self.part(&r);
            let after_call = std::mem::take(&mut call);
            match node.kind() {
                SyntaxKind::Space => {
                    if self.text[part].contains('\n') && ends_block(self.text, self.schemas, &node)
                    {
                        self.flush();
                    } else {
                        self.space();
                    }
                }
                SyntaxKind::Parbreak => self.flush(),
                SyntaxKind::Text | SyntaxKind::Link if self.shows(&part) => {
                    let text = &self.text[part];
                    if self.form == Form::Escaped {
                        self.line.push_str(&Escape::Syntax.escape(text));
                    } else {
                        self.line.push_str(text);
                    }
                    self.letters(text);
                }
                SyntaxKind::Escape if self.shows(&r) => {
                    let text = &self.text[r];
                    self.line.push_str(text);
                    // `\*` is the letter; `\u{..}` stays as it is written.
                    if text.chars().count() == 2 {
                        self.letters(&text[1..]);
                    } else {
                        self.mark(text);
                    }
                }
                SyntaxKind::Shorthand | SyntaxKind::SmartQuote if self.shows(&r) => {
                    self.line.push_str(&self.text[r.clone()]);
                    self.mark(&self.text[r]);
                }
                SyntaxKind::Linebreak => {
                    // One at the edge of emphasis is moved out of it.
                    if !self.line.trim().is_empty() || !self.look.is_empty() {
                        self.line.push_str("\\ ");
                        self.formatted = true;
                    }
                }
                SyntaxKind::Strong | SyntaxKind::Emph => {
                    let inner = node.children().find(|c| c.kind() == SyntaxKind::Markup);
                    match emphasis(&node) {
                        Some((name, _)) => {
                            if let Some(inner) = inner {
                                self.wrap(&inner, name, "");
                            }
                        }
                        None => self.broken = true,
                    }
                }
                SyntaxKind::Raw => self.raw(&node),
                SyntaxKind::Equation | SyntaxKind::TexEquation | SyntaxKind::Ref => {
                    self.object(&node, false);
                }
                SyntaxKind::Hash
                | SyntaxKind::Label
                | SyntaxKind::LineComment
                | SyntaxKind::BlockComment => {}
                SyntaxKind::Semicolon => {
                    if after_call {
                        self.line.push(';');
                    }
                }
                SyntaxKind::Error => self.broken = true,
                kind if is_block_item(kind) || kind == SyntaxKind::TableRow => {
                    self.flush();
                    self.inside(&node, Between::Spaces);
                    self.flush();
                }
                _ if node.prev_sibling_kind() == Some(SyntaxKind::Hash) => {
                    call = self.embedded(&node);
                }
                _ => {}
            }
        }
    }

    /// Writes what a `#` embeds; whether as a call or a name.
    fn embedded(&mut self, node: &LinkedNode<'_>) -> bool {
        let r = node.range();
        // A value written as it is shown.
        if node.get().children().len() == 0 && node.kind() != SyntaxKind::Ident {
            if node.kind() == SyntaxKind::Str {
                self.string(node);
            } else if self.shown.is_some() && self.shows(&self.part(&r)) {
                self.plain(&r);
            }
            return false;
        }
        let kind = (node.kind() == SyntaxKind::FuncCall)
            .then(|| node.children().next())
            .flatten()
            .and_then(|callee| self.schemas.element(&self.text[callee.range()]))
            .map(|schema| schema.kind);
        // Copied text is read again as the line it was, also where a call is
        // all of it.
        let alone = self.shown.is_some() && self.look.is_empty() && stands_alone(self.text, node);
        // A call that sets its one body in the line: an element's, or that of
        // a function of the project.
        let block = inline_call(node).or_else(|| {
            match kind {
                Some(ElementKind::Inline) => true,
                Some(_) => false,
                None => !alone && calls_name(node),
            }
            .then(|| only_block(node))
            .flatten()
        });
        if let Some(block) = block {
            let b = block.range();
            let mut open = self.code(node, r.start..b.start);
            let mut close = self.code(node, b.end..r.end);
            // `#strong([b])` is `#strong[b]`.
            for name in ["strong", "emph"] {
                if open.strip_prefix(name).is_some_and(|o| o.trim() == "(") && close.trim() == ")" {
                    open = name.into();
                    close = EcoString::new();
                }
            }
            let used = self.names(node, true);
            let Some(inner) = block.children().find(|c| c.kind() == SyntaxKind::Markup) else {
                return false;
            };
            if self.local(node, &used) {
                self.markup(&inner);
                return false;
            }
            self.used.extend(used);
            let from = self.trace.len();
            self.wrap(&inner, &open, &close);
            return self.trace.len() > from;
        }
        let note = matches!(kind, Some(ElementKind::Note));
        let whole = matches!(
            node.kind(),
            SyntaxKind::FuncCall | SyntaxKind::Ident | SyntaxKind::FieldAccess
        ) && (note || !has_content(node));
        if whole {
            return self.object(node, true);
        }
        if is_block(self.text, self.schemas, node, alone) {
            self.flush();
            self.inside(node, Between::Lines);
            self.flush();
        } else {
            self.inside(node, Between::Nothing);
        }
        false
    }

    /// Whether a node uses a name that means nothing outside the blocks
    /// around it. Copied text was asked where it was copied.
    fn local(&self, node: &LinkedNode<'_>, used: &[Used]) -> bool {
        if self.shown.is_none() || used.is_empty() {
            return false;
        }
        let local = local_names(node);
        used.iter().any(|u| local.contains(&u.name))
    }

    /// The code of a node in a range, without its comments.
    fn code(&self, node: &LinkedNode<'_>, range: Range<usize>) -> EcoString {
        fn walk(node: &LinkedNode<'_>, text: &str, range: &Range<usize>, out: &mut EcoString) {
            let r = node.range();
            if r.end <= range.start || r.start >= range.end {
                return;
            }
            if matches!(
                node.kind(),
                SyntaxKind::LineComment | SyntaxKind::BlockComment
            ) {
                // It parted what stands beside it.
                if !out.ends_with(char::is_whitespace) {
                    out.push(' ');
                }
            } else if node.get().children().len() > 0 {
                node.children().for_each(|c| walk(&c, text, range, out));
            } else {
                out.push_str(&text[r]);
            }
        }
        let mut out = EcoString::new();
        walk(node, self.text, &range, &mut out);
        out
    }

    /// Whether a node's content is all shown, and holds no comment and no
    /// label.
    fn open(&self, node: &LinkedNode<'_>) -> bool {
        match node.kind() {
            SyntaxKind::LineComment | SyntaxKind::BlockComment | SyntaxKind::Label => false,
            SyntaxKind::Text
            | SyntaxKind::Link
            | SyntaxKind::Equation
            | SyntaxKind::TexEquation
            | SyntaxKind::Raw
            | SyntaxKind::Ref => {
                self.text[node.range()].trim().is_empty() || self.shows(&node.range())
            }
            _ => node.children().all(|c| self.open(&c)),
        }
    }

    /// Writes the text shown inside a node that is not written itself, with
    /// `between` after each part of it.
    fn inside(&mut self, node: &LinkedNode<'_>, between: Between) {
        for child in node.children() {
            let r = child.range();
            if r.end <= self.range.start || r.start >= self.range.end {
                continue;
            }
            match child.kind() {
                SyntaxKind::Markup => {
                    self.markup(&child);
                    match between {
                        Between::Lines => self.flush(),
                        Between::Spaces => self.space(),
                        Between::Nothing => {}
                    }
                }
                // Only as part of a value: in markup it was seen to.
                SyntaxKind::Equation | SyntaxKind::TexEquation | SyntaxKind::Raw => {
                    if self.shown.is_some() {
                        self.plain(&r);
                    }
                }
                _ if child.get().children().len() > 0 => self.inside(&child, between),
                SyntaxKind::Str if self.shown.is_some() => {
                    self.string(&child);
                    if matches!(between, Between::Lines) {
                        self.flush();
                    }
                }
                _ => {}
            }
        }
    }

    /// Writes a formula, a reference, a note or a call as it is, or the text
    /// shown of it where the selection holds only part.
    fn object(&mut self, node: &LinkedNode<'_>, call: bool) -> bool {
        let r = node.range();
        if !self.shows(&self.part(&r)) {
            return false;
        }
        let used = self.names(node, false);
        if !self.whole(&r) || self.local(node, &used) {
            self.plain(&r);
            return false;
        }
        // A note that holds what the pages leave out is no more itself
        // without it, and must not carry it along.
        if has_content(node) && !self.open(node) {
            self.broken = true;
            return false;
        }
        self.used.extend(used);
        self.formatted = true;
        let text = self.code(node, r);
        self.mark(&text);
        let hash = if call { "#" } else { "" };
        if node.kind() == SyntaxKind::Ref && self.form != Form::Short {
            self.line.push_str(&eco_format!("#[{text}]"));
        } else {
            self.line.push_str(hash);
            self.line.push_str(&text);
        }
        call
    }

    /// Writes raw text, or the part of it selected.
    fn raw(&mut self, node: &LinkedNode<'_>) {
        let r = node.range();
        if !self.shows(&self.part(&r)) {
            return;
        }
        let Some(body) = body(node) else {
            // A block of its own.
            self.flush();
            if self.whole(&r) {
                self.formatted = true;
                self.line.push_str(&self.text[r.clone()]);
                self.mark(&self.text[r]);
            } else {
                self.plain(&r);
            }
            self.flush();
            return;
        };
        let part = self.part(&body);
        if self.text[part.clone()].trim().is_empty() {
            return;
        }
        self.formatted = true;
        let raw = eco_format!(
            "{}{}{}",
            &self.text[r.start..body.start],
            &self.text[part],
            &self.text[body.end..r.end]
        );
        self.line.push_str(&raw);
        self.mark(&raw);
    }

    /// Writes the markup inside an element of the line with the element
    /// around it, on each line it has: emphasis by its `name`, or a call by
    /// its code before and after the brackets.
    fn wrap(&mut self, inner: &LinkedNode<'_>, name: &str, close: &str) {
        if matches!(name, "strong" | "emph") && self.within.contains(&name) {
            self.markup(inner);
            return;
        }
        let look = self.look.clone();
        self.look.push_str(name);
        self.look.push_str(close);
        self.look.push('\0');
        let before = std::mem::take(&mut self.lines);
        let line = std::mem::take(&mut self.line);
        self.markup(inner);
        let mut lines = std::mem::replace(&mut self.lines, before);
        lines.push(std::mem::replace(&mut self.line, line));
        self.look = look;
        for (i, text) in lines.iter().enumerate() {
            if i > 0 {
                self.flush();
            }
            let mut inner = text.as_str();
            loop {
                if inner.starts_with(' ') {
                    self.space();
                }
                inner = inner.trim_start_matches(' ');
                let Some(rest) = inner.strip_prefix("\\ ") else {
                    break;
                };
                inner = rest;
                if !self.line.trim().is_empty() || !self.look.is_empty() {
                    self.line.push_str("\\ ");
                }
            }
            let body = trimmed(inner);
            let end = &inner[body.len()..];
            if body.is_empty() {
                continue;
            }
            self.formatted = true;
            match (name, self.form) {
                ("strong", Form::Short | Form::Apart) => {
                    self.line.push_str(&eco_format!("*{body}*"))
                }
                ("emph", Form::Short | Form::Apart) => self.line.push_str(&eco_format!("_{body}_")),
                _ => self
                    .line
                    .push_str(&eco_format!("#{name}[{}]{close}", unmarked(body))),
            }
            if end.starts_with(' ') {
                self.space();
            }
            for _ in end.matches('\\') {
                self.line.push_str("\\ ");
            }
        }
    }

    /// The names a node uses, without those of its content blocks if
    /// `outside`.
    fn names(&self, node: &LinkedNode<'_>, outside: bool) -> Vec<Used> {
        fn walk(node: &SyntaxNode, outside: bool, out: &mut Vec<Used>) {
            match node.kind() {
                SyntaxKind::Ident | SyntaxKind::MathIdent => out.push(Used {
                    name: node.leaf_text().clone(),
                    math: node.kind() == SyntaxKind::MathIdent,
                }),
                SyntaxKind::ContentBlock if outside => {}
                // A field and an argument's name are none of the file's.
                SyntaxKind::FieldAccess => {
                    node.children().take(1).for_each(|c| walk(c, outside, out));
                }
                SyntaxKind::Named => {
                    node.children().skip(1).for_each(|c| walk(c, outside, out));
                }
                _ => node.children().for_each(|c| walk(c, outside, out)),
            }
        }
        let mut out = Vec::new();
        walk(node.get(), outside, &mut out);
        out
    }
}

/// The one content block among a call's arguments.
fn only_block<'a>(call: &LinkedNode<'a>) -> Option<LinkedNode<'a>> {
    let args = call.children().find(|c| c.kind() == SyntaxKind::Args)?;
    let mut blocks = args
        .children()
        .filter(|c| c.kind() == SyntaxKind::ContentBlock);
    let block = blocks.next()?;
    blocks.next().is_none().then_some(block)
}

/// Whether a node calls a function by its name.
fn calls_name(node: &LinkedNode<'_>) -> bool {
    node.kind() == SyntaxKind::FuncCall
        && node
            .children()
            .next()
            .is_some_and(|c| matches!(c.kind(), SyntaxKind::Ident | SyntaxKind::FieldAccess))
}

/// The names a loop or a function gives to what is written inside it.
fn given(node: &LinkedNode<'_>) -> Vec<EcoString> {
    let mut out = Vec::new();
    match node.kind() {
        SyntaxKind::ForLoop => node
            .get()
            .children()
            .take_while(|c| c.kind() != SyntaxKind::In)
            .for_each(|c| idents(c, &mut out)),
        SyntaxKind::Closure => node
            .get()
            .children()
            .filter(|c| c.kind() == SyntaxKind::Params)
            .for_each(|c| idents(c, &mut out)),
        _ => {}
    }
    out
}

/// A line without the blanks and the line break at its end.
fn trimmed(line: &str) -> &str {
    let mut line = line.trim_end_matches(' ');
    // An odd backslash is a line break, and escapes nothing.
    while (line.len() - line.trim_end_matches('\\').len()) % 2 == 1 {
        line = line[..line.len() - 1].trim_end_matches(' ');
    }
    line
}

/// A line that does not start with the marker of a block.
fn unmarked(line: &str) -> EcoString {
    match block_marker(line) {
        Some(at) => eco_format!("{}\\{}", &line[..at], &line[at..]),
        None => line.into(),
    }
}
