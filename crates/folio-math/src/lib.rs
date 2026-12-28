//! The semantic math tree of Folio (SPEC §8).
//!
//! Evaluation turns an equation's native syntax (SPEC §8.1) into a
//! [`Formula`], and [`tex::parse`] reads LaTeX input into the same tree: lines of [`Row`]s of [`Node`]s. The tree
//! says what a formula is, not how it looks: a fraction, a base with
//! attachments, an n-ary operator with its limits, a vector, a matrix. Math
//! layout (SPEC §8.2) sets it with the font's OpenType MATH table, and the
//! Office writers map it to OMML element by element (SPEC §8.3):
//!
//! | Node | OMML |
//! | --- | --- |
//! | [`Node::Frac`] | `m:f` |
//! | [`Node::Binom`] | `m:f` with `m:type` `noBar`, in an `m:d` with parentheses |
//! | [`Node::Attach`] | `m:sSub`, `m:sSup`, `m:sSubSup`; `m:limLow`, `m:limUpp` under an [`Operator`] with limits, a relation or a [`Node::Limits`]; `m:sPre` for pre-scripts, around an `m:sSub`, `m:sSup` or `m:sSubSup` when it has scripts after the base too |
//! | [`Node::Limits`] | its body; it makes the attachments of an [`Attach`] it is the base of `m:limLow` and `m:limUpp` |
//! | [`Node::Nary`] | `m:nary`, whose `m:e` is the operand that follows it |
//! | [`Node::Root`] | `m:rad` |
//! | [`Node::Delimited`] | `m:d` |
//! | [`Node::Middle`] | the `m:sepChr` of the `m:d` it stands in, between the `m:e` it separates |
//! | [`Node::Matrix`] | `m:m`, in an `m:d` for its delimiters, with `m:mcJc` for the alignment of each column; `m:eqArr` for one of one column whose cells hold alignment points (an `aligned` inside a line) |
//! | [`Node::Cases`] | `m:eqArr` in an `m:d` with an opening brace |
//! | [`Node::Accent`], [`Node::Vector`] | `m:acc` (or bold `m:r`, as the stylesheet chooses for vectors) |
//! | [`Node::Decoration`] | `m:bar` (lines), `m:groupChr` with an `m:limLow` or `m:limUpp` (braces) |
//! | [`Node::Styled`] | `m:sty` and `m:scr` on the runs inside |
//! | [`Node::Boxed`] | `m:borderBox` |
//! | [`Node::Cancel`] | `m:borderBox` with every side hidden and `m:strikeBLTR`, `m:strikeTLBR` or both |
//! | [`Node::Phantom`] | `m:phant` with `m:show` off, and `m:zeroWid` or `m:zeroAsc` and `m:zeroDesc` for a phantom of one dimension |
//! | [`Node::Operator`] | `m:func` with an upright `m:fName` |
//! | [`Node::Script`] | the nodes of its body, as if they stood in its place |
//! | [`Node::Call`], [`Node::CallArg`] | the nodes of their bodies, as if they stood in their place |
//! | atoms and text | `m:r` runs; `m:nor` for text; numbers in the [`NumberFormat`] of their text ([`number::format_numbers`]) |
//! | several lines | the rows of an `m:eqArr`, with `&` in their runs at alignment points |
//!
//! A PDF `Formula` is described by [`Formula::reading`], a linear reading
//! of the tree in the style of native math (see [`reading`]), and holds,
//! under PDF/UA-2, the tree as presentation MathML (see [`mathml`]).
//!
//! Every node keeps the span of the source it came from, so errors,
//! span maps and the editor can point at it. Rows cache their hash and
//! their depth, and share their parts, so that a script can build large
//! formulas from smaller ones without copying or rehashing them.

#![forbid(unsafe_code)]

pub mod layout;
pub mod mathml;
pub mod number;
pub mod reading;
pub mod speech;
mod symbols;
pub mod tex;

use std::cell::RefCell;
use std::collections::HashSet;
use std::fmt::{self, Debug, Formatter, Write};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use ecow::{EcoString, EcoVec};
use folio_syntax::Span;

pub use self::number::{FormatNumber, Number, NumberFormat, PlainPiece};
pub use self::symbols::{is_symbol_base, operator, symbol};
pub use unicode_math_class::MathClass;

/// Whether a large operator is an integral, whose limits go beside it in
/// a display too.
pub fn is_integral(c: char) -> bool {
    matches!(c, '\u{222B}'..='\u{2233}' | '\u{2A0B}'..='\u{2A1C}')
}

/// A formula: what one equation holds.
///
/// An inline formula has one line. A display formula has a line for each
/// part between `\` line breaks, and each line may hold alignment points
/// and end with a label (`<eq:suvat>`) that names that line, so that it
/// can be numbered and referred to on its own (SPEC §8.1).
#[derive(Clone, Default, Eq, PartialEq, Hash)]
pub struct Formula {
    lines: EcoVec<Line>,
    depth: u32,
    size: u64,
    text_len: u64,
    display_style: bool,
}

impl Formula {
    /// A formula of these lines.
    pub fn new(lines: impl IntoIterator<Item = Line>) -> Self {
        let lines: EcoVec<Line> = lines.into_iter().collect();
        let depth = lines.iter().map(|line| line.row.depth()).max().unwrap_or(0);
        let (size, text_len) = lines.iter().fold((0u64, 0u64), |(size, text_len), line| {
            (
                size.saturating_add(line.row.size()),
                text_len.saturating_add(line.row.text_len()),
            )
        });
        Self {
            lines,
            depth,
            size,
            text_len,
            display_style: false,
        }
    }

    /// The number of nodes in its lines ([`Row::size`]), in constant time.
    pub fn size(&self) -> u64 {
        self.size
    }

    /// The bytes of text in its lines ([`Row::text_len`]), in constant time.
    pub fn text_len(&self) -> u64 {
        self.text_len
    }

    /// The formula, asking for display style where it is inline, or not.
    pub fn with_display_style(mut self, display_style: bool) -> Self {
        self.display_style = display_style;
        self
    }

    /// Whether the formula asks to be set in display style where it is
    /// inline, as LaTeX's `\displaystyle` does (D-1333-2). A display is
    /// set in it anyway.
    pub fn display_style(&self) -> bool {
        self.display_style
    }

    /// Whether display style sets limits of the formula below and above a
    /// large operator other than an integral, where text style sets them
    /// beside it. In the parts of a fraction, in scripts and in the cells
    /// of a matrix, display style is text style.
    pub fn stacks_limits(&self) -> bool {
        fn row(row: &Row) -> bool {
            row.nodes().iter().any(node)
        }
        fn node(node: &Node) -> bool {
            match node {
                Node::Nary(nary) => {
                    !is_integral(nary.op) && (nary.sub.is_some() || nary.sup.is_some())
                }
                Node::Frac(frac) if !frac.linear => false,
                Node::Binom(_) | Node::Matrix(_) | Node::Cases(_) => false,
                Node::Attach(attach) => row(&attach.base),
                Node::Root(root) => row(&root.radicand),
                Node::Decoration(decoration) => row(&decoration.body),
                node => node.rows().into_iter().any(row),
            }
        }
        self.lines.iter().any(|line| row(&line.row))
    }

    /// The numbers scripts placed in the formula ([`Node::Script`]), in
    /// order: line by line, and in each row node by node, the rows inside a
    /// node in the order [`Node::rows`] gives them.
    pub fn scripts(&self) -> Vec<&ScriptNumber> {
        let mut out = Vec::new();
        for line in self.lines.iter() {
            line.row.scripts(&mut out);
        }
        out
    }

    /// Whether a call in the formula has other forms ([`MathCall::forms`]).
    pub fn has_forms(&self) -> bool {
        self.lines.iter().any(|line| line.row.has_forms())
    }

    /// The formula with each call that has other forms set in the one
    /// `choose` picks, an index into the call's [`MathCall::forms`], or in
    /// its own form where `choose` gives `None`; no call of the result has
    /// other forms (D-1647-1).
    pub fn with_forms(&self, mut choose: impl FnMut(&MathCall) -> Option<usize>) -> Self {
        Self::new(self.lines.iter().map(|line| Line {
            row: line.row.with_forms(&mut choose),
            ..line.clone()
        }))
        .with_display_style(self.display_style)
    }

    /// The formula with the numbers scripts placed in it replaced: `f` is
    /// given each, with its index in [`scripts`](Self::scripts), and
    /// returns the nodes to set in its place, or `None` to keep it.
    pub fn replace_scripts(
        &self,
        mut f: impl FnMut(usize, &ScriptNumber) -> Option<Vec<Node>>,
    ) -> Self {
        let mut index = 0;
        Self::new(self.lines.iter().map(|line| Line {
            row: line.row.replace_scripts(&mut index, &mut f),
            ..line.clone()
        }))
        .with_display_style(self.display_style)
    }

    /// A formula of one line, without a label.
    pub fn row(row: Row, span: Span) -> Self {
        Self::new([Line {
            row,
            label: None,
            span,
        }])
    }

    /// The lines, in order. An empty formula has none.
    pub fn lines(&self) -> &[Line] {
        &self.lines
    }

    /// The row of a formula that is one line without a label, as it is
    /// placed in another formula, or `None` for an empty formula.
    pub fn as_row(&self) -> Option<&Row> {
        match self.lines.as_slice() {
            [line] if line.label.is_none() => Some(&line.row),
            _ => None,
        }
    }

    /// The labels of the lines, in order, with the spans they were written
    /// at.
    pub fn labels(&self) -> impl Iterator<Item = &Label> {
        self.lines.iter().filter_map(|line| line.label.as_ref())
    }

    /// How deeply the formula nests: as deeply as its deepest row
    /// ([`Row::depth`]). Cached, so this takes constant time.
    pub fn depth(&self) -> u32 {
        self.depth
    }

    /// Whether any line holds a [`Node::Vector`], at any depth. Cached in
    /// the rows, so this takes time in the number of lines only.
    pub fn has_vector(&self) -> bool {
        self.lines.iter().any(|line| line.row.has_vector())
    }

    /// A compact description of the tree, for snapshot tests and debugging.
    /// Lines are separated by ` \ `, as in the source:
    /// `[v, ^[2], rel(=), u] <eq:suvat> \ [..]`.
    pub fn repr(&self) -> String {
        let mut out = String::new();
        for (i, line) in self.lines.iter().enumerate() {
            if i > 0 {
                out.push_str(" \\ ");
            }
            line.row.write_repr(&mut out);
            if let Some(label) = &line.label {
                write!(out, " <{}>", label.name).unwrap();
            }
        }
        out
    }
}

impl Debug for Formula {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "Formula({})", self.repr())
    }
}

/// One line of a formula.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Line {
    /// What the line holds. Its top level may hold [`Node::AlignPoint`]s,
    /// which split it into cells aligned with the cells of the other lines.
    pub row: Row,
    /// The label that ends the line, if any.
    pub label: Option<Label>,
    /// Where the line starts: its first node, or the line break that ends
    /// an empty line.
    pub span: Span,
}

/// A label that names a line of a formula: `<eq:suvat>`.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Label {
    /// The name, without the angle brackets.
    pub name: EcoString,
    /// Where it was written.
    pub span: Span,
}

/// A sequence of nodes, set one after another: the body of a formula, a
/// fraction's numerator, an attachment, an argument.
///
/// A row caches its hash, its depth, and the number of nodes and the length
/// of the text it holds, counting those of the rows inside, so that hashing a row takes time in
/// its own length only. It shares its nodes, and nodes share their parts,
/// so cloning is cheap.
#[derive(Clone)]
pub struct Row {
    nodes: EcoVec<Node>,
    depth: u32,
    size: u64,
    text_len: u64,
    hash: u64,
    has_vector: bool,
    has_script: bool,
    has_forms: bool,
}

impl Row {
    /// A row of these nodes. Dots chosen by context ([`Node::dots`]) take
    /// their form here, from their neighbours in the row.
    pub fn new(nodes: impl IntoIterator<Item = Node>) -> Self {
        let mut nodes: EcoVec<Node> = nodes.into_iter().collect();
        if nodes.iter().any(Node::is_auto_dots) {
            resolve_dots(nodes.make_mut());
        }
        let depth = nodes
            .iter()
            .map(Node::depth)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        let size = nodes.iter().fold(nodes.len() as u64, |size, node| {
            size.saturating_add(node.size())
        });
        let mut text_len = 0u64;
        let (mut has_vector, mut has_script, mut has_forms) = (false, false, false);
        for node in nodes.iter() {
            text_len = text_len.saturating_add(node.own_text().len() as u64);
            has_vector |= matches!(node, Node::Vector(_));
            has_script |= matches!(node, Node::Script(_));
            has_forms |= matches!(node, Node::Call(call) if !call.forms.is_empty());
            for row in node.rows() {
                text_len = text_len.saturating_add(row.text_len);
                has_vector |= row.has_vector;
                has_script |= row.has_script;
                has_forms |= row.has_forms;
            }
        }
        let mut hasher = DefaultHasher::new();
        nodes.hash(&mut hasher);
        Self {
            nodes,
            depth,
            size,
            text_len,
            hash: hasher.finish(),
            has_vector,
            has_script,
            has_forms,
        }
    }

    /// The nodes, in order.
    pub fn nodes(&self) -> &[Node] {
        &self.nodes
    }

    /// Whether the row has no nodes.
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// How deeply the row nests: `1` for a row of atoms, and one more than
    /// the deepest row inside its nodes otherwise.
    pub fn depth(&self) -> u32 {
        self.depth
    }

    /// The number of nodes in the row and in the rows inside it, counting
    /// shared rows as often as they occur (saturating). It measures what
    /// walking the whole tree costs.
    pub fn size(&self) -> u64 {
        self.size
    }

    /// The bytes of text in the row's nodes ([`Node::own_text`]) and in the
    /// rows inside it, counting shared rows as often as they occur
    /// (saturating). Nodes share their text, so a row can hold far more than
    /// the memory it takes; this measures what setting it costs. Cached, so
    /// this takes constant time.
    pub fn text_len(&self) -> u64 {
        self.text_len
    }

    /// Whether the row or a row inside it holds a [`Node::Vector`]. Cached,
    /// so this takes constant time.
    pub fn has_vector(&self) -> bool {
        self.has_vector
    }

    /// Whether the row or a row inside it holds a [`Node::Script`]. Cached,
    /// so this takes constant time.
    pub fn has_script(&self) -> bool {
        self.has_script
    }

    /// Whether the row or a row inside it holds a [`Node::Call`] with
    /// other forms ([`MathCall::forms`]). Cached, so this takes constant
    /// time.
    pub fn has_forms(&self) -> bool {
        self.has_forms
    }

    /// The row with each call that has other forms set in the form `choose`
    /// picks for it, by the call's function and each form's property and
    /// value, its forms then left out ([`Formula::with_forms`]).
    fn with_forms(&self, choose: &mut dyn FnMut(&MathCall) -> Option<usize>) -> Row {
        if !self.has_forms {
            return self.clone();
        }
        let out: Vec<Node> = self
            .nodes
            .iter()
            .map(|node| match node {
                Node::Call(call) if !call.forms.is_empty() => {
                    let chosen = choose(call).and_then(|i| call.forms.get(i));
                    let (body, speech, plain) = match chosen {
                        Some(form) => (form.body.clone(), form.speech.clone(), form.plain.clone()),
                        None => (call.body.clone(), call.speech.clone(), call.plain.clone()),
                    };
                    Node::Call(Arc::new(MathCall {
                        body: body.with_forms(choose),
                        speech,
                        plain,
                        forms: EcoVec::new(),
                        ..MathCall::clone(call)
                    }))
                }
                node if node.rows().iter().any(|row| row.has_forms()) => {
                    let rows: Vec<Row> = node
                        .rows()
                        .into_iter()
                        .map(|row| row.with_forms(choose))
                        .collect();
                    node.with_rows(rows)
                }
                node => node.clone(),
            })
            .collect();
        Row::new(out)
    }

    /// The nodes, with each [`Node::Script`], [`Node::Call`] and
    /// [`Node::CallArg`] among them replaced by the nodes of its body, as
    /// the reading and Office Math read them: a number a script placed, or what a
    /// maths function answered, is set as if written in its place.
    pub fn flat_nodes(&self) -> std::borrow::Cow<'_, [Node]> {
        flat_nodes(&self.nodes)
    }

    /// The nodes, with each [`Node::Call`] and [`Node::CallArg`] among
    /// them replaced by the nodes of its body, as layout sets them; a
    /// [`Node::Script`] stays, as layout sets it apart.
    pub fn call_nodes(&self) -> std::borrow::Cow<'_, [Node]> {
        call_nodes(&self.nodes)
    }

    /// The one node the row is, looking through each [`Node::Call`] and
    /// [`Node::CallArg`] that is all of a row to the one node of its body,
    /// as they are set: `None` for a row of no node or of several.
    pub fn single(&self) -> Option<&Node> {
        match self.nodes.as_slice() {
            [Node::Call(call)] => call.body.single(),
            [Node::CallArg(arg)] => arg.body.single(),
            [node] => Some(node),
            _ => None,
        }
    }

    /// The numbers scripts placed in the row, in order ([`Formula::scripts`]).
    fn scripts<'a>(&'a self, out: &mut Vec<&'a ScriptNumber>) {
        if !self.has_script {
            return;
        }
        for node in self.nodes.iter() {
            match node {
                Node::Script(script) => out.push(script),
                node => {
                    for row in node.rows() {
                        row.scripts(out);
                    }
                }
            }
        }
    }

    /// The row with the numbers scripts placed in it replaced, counting
    /// them from `*index` on ([`Formula::replace_scripts`]).
    fn replace_scripts(
        &self,
        index: &mut usize,
        f: &mut dyn FnMut(usize, &ScriptNumber) -> Option<Vec<Node>>,
    ) -> Row {
        if !self.has_script {
            return self.clone();
        }
        let mut out = Vec::with_capacity(self.nodes.len());
        for node in self.nodes.iter() {
            match node {
                Node::Script(script) => {
                    let i = *index;
                    *index += 1;
                    match f(i, script) {
                        Some(nodes) => out.extend(nodes),
                        None => out.push(node.clone()),
                    }
                }
                node if node.rows().iter().any(|row| row.has_script()) => {
                    let rows: Vec<Row> = node
                        .rows()
                        .into_iter()
                        .map(|row| row.replace_scripts(index, f))
                        .collect();
                    out.push(node.with_rows(rows));
                }
                node => out.push(node.clone()),
            }
        }
        Row::new(out)
    }

    /// The cell boundaries of a line: the row split at its top-level
    /// alignment points, as rows of the nodes between them.
    pub fn cells(&self) -> Vec<Row> {
        self.nodes
            .split(|node| matches!(node, Node::AlignPoint(_)))
            .map(|cell| Row::new(cell.iter().cloned()))
            .collect()
    }

    /// A compact description of the row, as [`Formula::repr`] gives it.
    pub fn repr(&self) -> String {
        let mut out = String::new();
        self.write_repr(&mut out);
        out
    }

    fn write_repr(&self, out: &mut String) {
        out.push('[');
        for (i, node) in self.nodes.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            node.write_repr(out);
        }
        out.push(']');
    }
}

impl Default for Row {
    fn default() -> Self {
        Self::new([])
    }
}

impl Hash for Row {
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_u64(self.hash);
    }
}

impl PartialEq for Row {
    fn eq(&self, other: &Self) -> bool {
        if self.nodes.as_ptr() == other.nodes.as_ptr() && self.nodes.len() == other.nodes.len() {
            return true;
        }
        if self.hash != other.hash || self.size != other.size {
            return false;
        }
        if self.depth < 2 {
            return self.nodes == other.nodes;
        }
        compare_once(
            self.nodes.as_ptr() as usize,
            other.nodes.as_ptr() as usize,
            || self.nodes == other.nodes,
        )
    }
}

impl Eq for Row {}

impl Debug for Row {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "Row({})", self.repr())
    }
}

/// The pairs of rows found equal while a comparison runs on this thread,
/// by the address of their nodes, and how many comparisons are running.
type Comparisons = (u32, HashSet<(usize, usize)>);

thread_local! {
    static EQUAL: RefCell<Comparisons> = RefCell::new((0, HashSet::new()));
}

/// Compares two rows whose nodes are at `a` and `b` with `compare`,
/// remembering the pairs found equal until the outermost comparison ends.
/// Two rows built alike, each holding one row many times, are
/// exponentially large trees; comparing each pair of rows once makes
/// comparing them linear. While a comparison runs, both rows are borrowed,
/// so their nodes cannot move.
fn compare_once(a: usize, b: usize, compare: impl FnOnce() -> bool) -> bool {
    struct Leave;

    impl Drop for Leave {
        fn drop(&mut self) {
            EQUAL.with_borrow_mut(|(running, equal)| {
                *running -= 1;
                if *running == 0 {
                    equal.clear();
                }
            });
        }
    }

    let known = EQUAL.with_borrow_mut(|(running, equal)| {
        *running += 1;
        equal.contains(&(a, b))
    });
    let _leave = Leave;
    if known {
        return true;
    }
    let result = compare();
    if result {
        EQUAL.with_borrow_mut(|(_, equal)| equal.insert((a, b)));
    }
    result
}

/// A node of the math tree.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub enum Node {
    /// A variable: a letter, set in italic unless styled otherwise. `x`,
    /// `α` (written `alpha`).
    Ident(Atom),
    /// A number: `25`, `3.14`. Its digits stay together, and layout
    /// writes them in the number format of the formula's text, with its
    /// decimal marker and digit groups (SPEC §8.1). A number whose text is
    /// `,` is a comma written between two numbers without spaces
    /// ([`Node::decimal_comma`]).
    Number(Atom),
    /// A symbol that is neither a letter nor a number: an operator, a
    /// relation, a delimiter, punctuation. Its class decides its spacing.
    Symbol(Atom),
    /// Text in quotes, set upright as words: `"if"`, `"kg"`.
    Text(Atom),
    /// A named operator set upright: `sin`, `log`, `lim`.
    Operator(Operator),
    /// The differential `d` of `dif t`, upright, with the space before it
    /// that separates it from the integrand.
    Differential(Span),
    /// A fraction: `(m v - m u) / t`, `frac(a, b)`.
    Frac(Arc<Frac>),
    /// A binomial coefficient: `binom(n, k)`, `\binom{n}{k}`. Its two
    /// rows stand one over the other without a rule, in parentheses.
    Binom(Arc<Binom>),
    /// A base with subscripts, superscripts or primes: `v^2`, `x_i`, `f'`.
    Attach(Arc<Attach>),
    /// An n-ary operator with its limits: `sum_(i=1)^n`, `integral_0^T`.
    Nary(Arc<Nary>),
    /// A root: `sqrt(x)`, `root(3, x)`, `√x`.
    Root(Arc<Root>),
    /// A body between delimiters that grow with it: `(a + b)`, `abs(x)`.
    Delimited(Arc<Delimited>),
    /// A matrix: `mat(1, 2; 3, 4)`.
    Matrix(Arc<Matrix>),
    /// Cases, one per row, behind an opening brace: `cases(x &"if" x > 0, ..)`.
    Cases(Arc<Cases>),
    /// An accent over a base: `tilde(x)`, `dot(x)`.
    Accent(Arc<Accent>),
    /// A vector or a unit vector: `vec(F)`, `hat(i)`. How vectors look,
    /// bold or with an arrow, is a stylesheet choice (SPEC §8.1).
    Vector(Arc<Vector>),
    /// A line or brace over or under a body, with an optional annotation:
    /// `overline(x)`, `underbrace(a + b, n)`.
    Decoration(Arc<Decoration>),
    /// A body in another math alphabet: `bold(x)`, `upright(d)`, `cal(L)`.
    Styled(Arc<Styled>),
    /// A body in a box: `\boxed{E = m c^2}`.
    Boxed(Arc<Boxed>),
    /// A body struck through, as a cancelled term: `cancel(x)`.
    Cancel(Arc<Cancel>),
    /// A body that takes its space, or part of it, and is not drawn:
    /// `\phantom{x}`.
    Phantom(Arc<Phantom>),
    /// A body whose attachments are limits, set below and above it in
    /// every style: `limits(arrow.r)^"heat"`, `\overset{a}{x}`.
    Limits(Arc<Limits>),
    /// A delimiter at the top level of the body of a [`Node::Delimited`],
    /// which grows with its delimiters: the bar of `{x mid(|) x > 0}`,
    /// `\middle|`. Elsewhere it is its symbol at its size.
    Middle(Atom),
    /// An alignment point: `&`. Only the top level of a line, a case, or a
    /// cell of a matrix that LaTeX's `aligned` makes inside a line holds
    /// them.
    AlignPoint(Span),
    /// A call of a component's maths function: `units.qty(9.81, "m s^-2")`
    /// (SPEC §8.4). Its body is the nodes the function answered, with each
    /// maths argument it placed as a [`Node::CallArg`]; layout, the Office
    /// writers and the reading set them as if they stood in its place
    /// ([`Row::flat_nodes`]), and speech says what the function gave it to
    /// say.
    Call(Arc<MathCall>),
    /// A maths argument of a [`Node::Call`], where its function placed it.
    /// Set as its body, as if it stood in its place.
    CallArg(Arc<CallArg>),
    /// A number a script placed in the formula: `$s = #v t$` (SPEC §4.4,
    /// D-660-1). Its body is the number as it is set, which layout and the
    /// reading set as if it stood in the row itself
    /// ([`Row::flat_nodes`]); the `math` element that holds the formula
    /// has a `script-number` element for it, so that the variant's styles
    /// reach it, and Select replaces it where they hide it.
    Script(Arc<ScriptNumber>),
}

impl Node {
    /// Where the node was written.
    pub fn span(&self) -> Span {
        match self {
            Self::Ident(atom)
            | Self::Number(atom)
            | Self::Symbol(atom)
            | Self::Text(atom)
            | Self::Middle(atom) => atom.span,
            Self::Operator(op) => op.span,
            Self::Differential(span) | Self::AlignPoint(span) => *span,
            Self::Frac(frac) => frac.span,
            Self::Binom(binom) => binom.span,
            Self::Attach(attach) => attach.span,
            Self::Nary(nary) => nary.span,
            Self::Root(root) => root.span,
            Self::Delimited(delimited) => delimited.span,
            Self::Matrix(matrix) => matrix.span,
            Self::Cases(cases) => cases.span,
            Self::Accent(accent) => accent.span,
            Self::Vector(vector) => vector.span,
            Self::Decoration(decoration) => decoration.span,
            Self::Styled(styled) => styled.span,
            Self::Boxed(boxed) => boxed.span,
            Self::Cancel(cancel) => cancel.span,
            Self::Phantom(phantom) => phantom.span,
            Self::Limits(limits) => limits.span,
            Self::Script(script) => script.span,
            Self::Call(call) => call.span,
            Self::CallArg(arg) => arg.span,
        }
    }

    /// The text the node itself holds, without that of its rows: an atom's
    /// text or a named operator's name, and nothing for any other node.
    pub fn own_text(&self) -> &str {
        match self {
            Self::Ident(atom)
            | Self::Number(atom)
            | Self::Symbol(atom)
            | Self::Text(atom)
            | Self::Middle(atom) => &atom.text,
            Self::Operator(op) => &op.name,
            _ => "",
        }
    }

    /// The rows the node holds, in source order.
    pub fn rows(&self) -> Vec<&Row> {
        fn opt(row: &Option<Row>) -> Option<&Row> {
            row.as_ref()
        }
        match self {
            Self::Ident(_)
            | Self::Number(_)
            | Self::Symbol(_)
            | Self::Text(_)
            | Self::Middle(_)
            | Self::Operator(_)
            | Self::Differential(_)
            | Self::AlignPoint(_) => vec![],
            Self::Frac(frac) => vec![&frac.num, &frac.den],
            Self::Binom(binom) => vec![&binom.upper, &binom.lower],
            Self::Attach(attach) => opt(&attach.pre_sub)
                .into_iter()
                .chain(opt(&attach.pre_sup))
                .chain([&attach.base])
                .chain(opt(&attach.sub))
                .chain(opt(&attach.sup))
                .collect(),
            Self::Nary(nary) => opt(&nary.sub).into_iter().chain(opt(&nary.sup)).collect(),
            Self::Root(root) => opt(&root.index)
                .into_iter()
                .chain([&root.radicand])
                .collect(),
            Self::Delimited(delimited) => vec![&delimited.body],
            Self::Matrix(matrix) => matrix.rows.iter().flatten().collect(),
            Self::Cases(cases) => cases.cases.iter().collect(),
            Self::Accent(accent) => vec![&accent.base],
            Self::Vector(vector) => vec![&vector.base],
            Self::Decoration(decoration) => std::iter::once(&decoration.body)
                .chain(opt(&decoration.annotation))
                .collect(),
            Self::Styled(styled) => vec![&styled.body],
            Self::Boxed(boxed) => vec![&boxed.body],
            Self::Cancel(cancel) => vec![&cancel.body],
            Self::Phantom(phantom) => vec![&phantom.body],
            Self::Limits(limits) => vec![&limits.body],
            Self::Script(script) => vec![&script.body],
            Self::Call(call) => vec![&call.body],
            Self::CallArg(arg) => vec![&arg.body],
        }
    }

    /// The node with its rows replaced, in the order [`rows`](Self::rows)
    /// gives them. A node without rows is as it was.
    pub fn with_rows(&self, rows: Vec<Row>) -> Self {
        let mut rows = rows.into_iter();
        let mut next = || rows.next().unwrap_or_default();
        let opt = |row: &Option<Row>, next: &mut dyn FnMut() -> Row| row.as_ref().map(|_| next());
        match self {
            Self::Ident(_)
            | Self::Number(_)
            | Self::Symbol(_)
            | Self::Text(_)
            | Self::Middle(_)
            | Self::Operator(_)
            | Self::Differential(_)
            | Self::AlignPoint(_) => self.clone(),
            Self::Frac(frac) => Self::Frac(Arc::new(Frac {
                num: next(),
                den: next(),
                linear: frac.linear,
                span: frac.span,
            })),
            Self::Binom(binom) => Self::Binom(Arc::new(Binom {
                upper: next(),
                lower: next(),
                span: binom.span,
            })),
            Self::Attach(attach) => {
                let pre_sub = opt(&attach.pre_sub, &mut next);
                let pre_sup = opt(&attach.pre_sup, &mut next);
                let base = next();
                let sub = opt(&attach.sub, &mut next);
                let sup = opt(&attach.sup, &mut next);
                Self::Attach(Arc::new(Attach {
                    base,
                    sub,
                    sup,
                    pre_sub,
                    pre_sup,
                    ..Attach::clone(attach)
                }))
            }
            Self::Nary(nary) => {
                let sub = opt(&nary.sub, &mut next);
                let sup = opt(&nary.sup, &mut next);
                Self::Nary(Arc::new(Nary {
                    sub,
                    sup,
                    ..Nary::clone(nary)
                }))
            }
            Self::Root(root) => {
                let index = opt(&root.index, &mut next);
                let radicand = next();
                Self::Root(Arc::new(Root {
                    index,
                    radicand,
                    span: root.span,
                }))
            }
            Self::Delimited(delimited) => Self::Delimited(Arc::new(Delimited {
                body: next(),
                ..Delimited::clone(delimited)
            })),
            Self::Matrix(matrix) => Self::Matrix(Arc::new(Matrix {
                rows: matrix
                    .rows
                    .iter()
                    .map(|row| row.iter().map(|_| next()).collect())
                    .collect(),
                ..Matrix::clone(matrix)
            })),
            Self::Cases(cases) => Self::Cases(Arc::new(Cases {
                cases: cases.cases.iter().map(|_| next()).collect(),
                span: cases.span,
            })),
            Self::Accent(accent) => Self::Accent(Arc::new(Accent {
                base: next(),
                ..Accent::clone(accent)
            })),
            Self::Vector(vector) => Self::Vector(Arc::new(Vector {
                base: next(),
                ..Vector::clone(vector)
            })),
            Self::Decoration(decoration) => {
                let body = next();
                let annotation = opt(&decoration.annotation, &mut next);
                Self::Decoration(Arc::new(Decoration {
                    body,
                    annotation,
                    ..Decoration::clone(decoration)
                }))
            }
            Self::Styled(styled) => Self::Styled(Arc::new(Styled {
                body: next(),
                ..Styled::clone(styled)
            })),
            Self::Boxed(boxed) => Self::Boxed(Arc::new(Boxed {
                body: next(),
                span: boxed.span,
            })),
            Self::Cancel(cancel) => Self::Cancel(Arc::new(Cancel {
                body: next(),
                ..Cancel::clone(cancel)
            })),
            Self::Phantom(phantom) => Self::Phantom(Arc::new(Phantom {
                body: next(),
                ..Phantom::clone(phantom)
            })),
            Self::Limits(limits) => Self::Limits(Arc::new(Limits {
                body: next(),
                span: limits.span,
            })),
            Self::Script(script) => Self::Script(Arc::new(ScriptNumber {
                body: next(),
                ..ScriptNumber::clone(script)
            })),
            Self::Call(call) => Self::Call(Arc::new(MathCall {
                body: next(),
                ..MathCall::clone(call)
            })),
            Self::CallArg(arg) => Self::CallArg(Arc::new(CallArg {
                body: next(),
                ..CallArg::clone(arg)
            })),
        }
    }

    /// The node of a character, as native math and LaTeX input both make
    /// it: a letter is a variable, a large operator an n-ary operator
    /// without limits, anything else a symbol of its class.
    pub fn symbol(c: char, span: Span) -> Self {
        let class = class(c);
        if c.is_alphabetic() || class == MathClass::Alphabetic {
            return Self::Ident(Atom {
                text: c.into(),
                class: MathClass::Alphabetic,
                span,
            });
        }
        if class == MathClass::Large {
            return Self::Nary(Arc::new(Nary {
                op: c,
                sub: None,
                sup: None,
                span,
            }));
        }
        Self::symbol_text(c.into(), span)
    }

    /// The node of a grapheme cluster: one character as
    /// [`symbol`](Self::symbol) makes it, a letter with combining marks as a
    /// variable, and anything else as a symbol of the class of its first
    /// character.
    pub fn grapheme(text: EcoString, span: Span) -> Self {
        let mut chars = text.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) => Self::symbol(c, span),
            (Some(c), Some(_)) if c.is_alphabetic() => Self::Ident(Atom {
                text,
                class: MathClass::Alphabetic,
                span,
            }),
            _ => Self::symbol_text(text, span),
        }
    }

    /// A symbol of the class of its first character.
    pub fn symbol_text(text: EcoString, span: Span) -> Self {
        let class = text.chars().next().map_or(MathClass::Normal, class);
        Self::Symbol(Atom { text, class, span })
    }

    /// Dots whose form their row chooses (SPEC §8.1, D-456-2): centred,
    /// `⋯`, when a binary operator or a relation stands on either side, as
    /// in `a_1 + dots + a_n`, and low, `…`, otherwise, as in
    /// `x_1, x_2, dots, x_n`. Native `dots` and LaTeX `\dots` make them;
    /// [`Row::new`] settles the form, so no row holds them undecided.
    pub fn dots(span: Span) -> Self {
        Self::Symbol(Atom {
            text: "…".into(),
            class: MathClass::Special,
            span,
        })
    }

    /// Whether it is dots whose form is not chosen yet.
    fn is_auto_dots(&self) -> bool {
        matches!(self, Self::Symbol(atom) if atom.class == MathClass::Special && atom.text == "…")
    }

    /// A number: its digits.
    pub fn number(digits: EcoString, span: Span) -> Self {
        Self::Number(Atom {
            text: digits,
            class: MathClass::Normal,
            span,
        })
    }

    /// A comma written between two numbers without spaces, `9,81`: the
    /// decimal marker where the formula's text writes numbers with a
    /// decimal comma, so that the three are one number there, and
    /// punctuation elsewhere (SPEC §8.1). Which it is depends on the
    /// language of the text, so the tree keeps it and layout decides.
    pub fn decimal_comma(span: Span) -> Self {
        Self::Number(Atom {
            text: ",".into(),
            class: MathClass::Punctuation,
            span,
        })
    }

    /// Upright text.
    pub fn text(text: EcoString, span: Span) -> Self {
        Self::Text(Atom {
            text,
            class: MathClass::Normal,
            span,
        })
    }

    /// A base with attachments, or an n-ary operator with its limits when
    /// the base is one without limits.
    pub fn attach(
        base: Row,
        sub: Option<Row>,
        sup: Option<Row>,
        primes: usize,
        span: Span,
    ) -> Self {
        if primes == 0
            && let [Self::Nary(nary)] = base.nodes()
            && nary.sub.is_none()
            && nary.sup.is_none()
        {
            return Self::Nary(Arc::new(Nary {
                op: nary.op,
                sub,
                sup,
                span,
            }));
        }
        Self::Attach(Arc::new(Attach {
            base,
            sub,
            sup,
            primes: u8::try_from(primes).unwrap_or(u8::MAX),
            pre_sub: None,
            pre_sup: None,
            span,
        }))
    }

    /// Whether it can carry pre-scripts: a letter, a number, text, an
    /// accent, a vector or a body in an alphabet.
    pub fn is_nucleus(&self) -> bool {
        matches!(
            self,
            Self::Ident(_)
                | Self::Number(_)
                | Self::Text(_)
                | Self::Styled(_)
                | Self::Accent(_)
                | Self::Vector(_)
        )
    }

    /// The body of a node that is set as if its body's nodes stood in its
    /// place: a number a script placed, a call of a maths function and an
    /// argument it placed.
    pub fn flat_body(&self) -> Option<&Row> {
        match self {
            Self::Script(script) => Some(&script.body),
            Self::Call(call) => Some(&call.body),
            Self::CallArg(arg) => Some(&arg.body),
            _ => None,
        }
    }

    /// How deeply the node nests: as deeply as its deepest row, or `0` for
    /// a node without rows.
    pub fn depth(&self) -> u32 {
        // A number a script placed is set as if its nodes stood in its
        // place, so it nests no deeper than they do. A call of a maths
        // function and its arguments count as the rows they are, since
        // readers of the tree walk them as rows.
        if let Self::Script(script) = self {
            return script.body.depth().saturating_sub(1);
        }
        self.rows().into_iter().map(Row::depth).max().unwrap_or(0)
    }

    /// The number of nodes in the node's rows (saturating). A number a
    /// script placed counts its nodes, as if they stood in its place.
    fn size(&self) -> u64 {
        if let Self::Script(script) = self {
            return script.body.size().saturating_sub(1);
        }
        self.rows()
            .into_iter()
            .fold(0u64, |size, row| size.saturating_add(row.size()))
    }

    fn write_repr(&self, out: &mut String) {
        let row = |out: &mut String, row: &Row| row.write_repr(out);
        let opt = |out: &mut String, key: &str, row: &Option<Row>| {
            if let Some(row) = row {
                write!(out, ", {key}: ").unwrap();
                row.write_repr(out);
            }
        };
        match self {
            Self::Ident(atom) => out.push_str(&atom.text),
            Self::Number(atom) => write!(out, "num({})", atom.text).unwrap(),
            Self::Symbol(atom) => write!(out, "{}({})", class_name(atom.class), atom.text).unwrap(),
            Self::Text(atom) => write!(out, "text({:?})", atom.text).unwrap(),
            Self::Operator(op) => {
                write!(out, "op({}", op.name).unwrap();
                if op.limits {
                    out.push_str(", limits");
                }
                out.push(')');
            }
            Self::Differential(_) => out.push_str("dif"),
            Self::Frac(frac) => {
                out.push_str("frac(");
                row(out, &frac.num);
                out.push_str(", ");
                row(out, &frac.den);
                out.push(')');
            }
            Self::Binom(binom) => {
                out.push_str("binom(");
                row(out, &binom.upper);
                out.push_str(", ");
                row(out, &binom.lower);
                out.push(')');
            }
            Self::Attach(attach) => {
                out.push_str("attach(");
                row(out, &attach.base);
                opt(out, "sub", &attach.sub);
                opt(out, "sup", &attach.sup);
                if attach.primes > 0 {
                    write!(out, ", primes: {}", attach.primes).unwrap();
                }
                opt(out, "pre-sub", &attach.pre_sub);
                opt(out, "pre-sup", &attach.pre_sup);
                out.push(')');
            }
            Self::Nary(nary) => {
                write!(out, "nary({}", nary.op).unwrap();
                opt(out, "sub", &nary.sub);
                opt(out, "sup", &nary.sup);
                out.push(')');
            }
            Self::Root(root) => {
                out.push_str("root(");
                if let Some(index) = &root.index {
                    out.push_str("index: ");
                    row(out, index);
                    out.push_str(", ");
                }
                row(out, &root.radicand);
                out.push(')');
            }
            Self::Delimited(delimited) => {
                out.push_str("delim(");
                write_delim(out, delimited.open);
                out.push_str(", ");
                row(out, &delimited.body);
                out.push_str(", ");
                write_delim(out, delimited.close);
                out.push(')');
            }
            Self::Matrix(matrix) => {
                out.push_str("mat(");
                write_delim(out, matrix.open);
                for cells in &matrix.rows {
                    out.push_str(", ");
                    out.push('[');
                    for (i, cell) in cells.iter().enumerate() {
                        if i > 0 {
                            out.push_str(", ");
                        }
                        row(out, cell);
                    }
                    out.push(']');
                }
                out.push_str(", ");
                write_delim(out, matrix.close);
                if !matrix.align.is_empty() {
                    out.push_str(", align: ");
                    for align in &matrix.align {
                        out.push(match align {
                            ColumnAlign::Left => 'l',
                            ColumnAlign::Center => 'c',
                            ColumnAlign::Right => 'r',
                        });
                    }
                }
                out.push(')');
            }
            Self::Cases(cases) => {
                out.push_str("cases(");
                for (i, case) in cases.cases.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    row(out, case);
                }
                out.push(')');
            }
            Self::Accent(accent) => {
                write!(out, "accent({}, ", accent.accent).unwrap();
                row(out, &accent.base);
                out.push(')');
            }
            Self::Vector(vector) => {
                out.push_str(if vector.unit { "unit-vec(" } else { "vec(" });
                row(out, &vector.base);
                out.push(')');
            }
            Self::Decoration(decoration) => {
                write!(out, "{}(", decoration.kind.name()).unwrap();
                row(out, &decoration.body);
                opt(out, "annotation", &decoration.annotation);
                out.push(')');
            }
            Self::Styled(styled) => {
                write!(out, "{}(", styled.variant.name()).unwrap();
                row(out, &styled.body);
                out.push(')');
            }
            Self::Boxed(boxed) => {
                out.push_str("boxed(");
                row(out, &boxed.body);
                out.push(')');
            }
            Self::Cancel(cancel) => {
                out.push_str("cancel(");
                row(out, &cancel.body);
                match cancel.stroke {
                    CancelStroke::Up => {}
                    CancelStroke::Down => out.push_str(", inverted"),
                    CancelStroke::Cross => out.push_str(", cross"),
                }
                out.push(')');
            }
            Self::Phantom(phantom) => {
                out.push_str(match (phantom.width, phantom.height) {
                    (true, false) => "hphantom(",
                    (false, true) => "vphantom(",
                    _ => "phantom(",
                });
                row(out, &phantom.body);
                out.push(')');
            }
            Self::Limits(limits) => {
                out.push_str("limits(");
                row(out, &limits.body);
                out.push(')');
            }
            Self::AlignPoint(_) => out.push('&'),
            Self::Middle(atom) => write!(out, "mid({})", atom.text).unwrap(),
            Self::Script(script) => {
                out.push_str("script(");
                row(out, &script.body);
                out.push(')');
            }
            Self::Call(call) => {
                write!(out, "{}(", call.function).unwrap();
                row(out, &call.body);
                out.push(')');
            }
            Self::CallArg(arg) => {
                write!(out, "arg {}(", arg.name).unwrap();
                row(out, &arg.body);
                out.push(')');
            }
        }
    }
}

fn write_delim(out: &mut String, delim: Option<char>) {
    match delim {
        Some(c) => write!(out, "{c:?}").unwrap(),
        None => out.push_str("none"),
    }
}

/// Gives each of the dots chosen by context its form, by its neighbours:
/// the nodes beside it, past spaces and alignment points, and through the
/// base of scripts or limits. A sign counts as an operator where an
/// operand stands before it, so that `-dots` stays low.
fn resolve_dots(nodes: &mut [Node]) {
    fn core(node: &Node) -> Option<&Atom> {
        match node {
            Node::Symbol(atom) => Some(atom),
            Node::Attach(attach) => attach.base.nodes().first().and_then(core),
            Node::Limits(limits) => limits.body.nodes().first().and_then(core),
            _ => None,
        }
    }
    fn skipped(node: &Node) -> bool {
        match node {
            Node::AlignPoint(_) => true,
            Node::Symbol(atom) => {
                atom.class == MathClass::Space || atom.text.chars().all(char::is_whitespace)
            }
            _ => false,
        }
    }
    let before = |nodes: &[Node], i: usize| (0..i).rev().find(|&j| !skipped(&nodes[j]));
    let after = |nodes: &[Node], i: usize| (i + 1..nodes.len()).find(|&j| !skipped(&nodes[j]));
    let operand = |node: &Node| {
        !matches!(core(node), Some(atom) if matches!(
            atom.class,
            MathClass::Binary
                | MathClass::Relation
                | MathClass::Vary
                | MathClass::Opening
                | MathClass::Punctuation
                | MathClass::Large
        ))
    };
    for i in 0..nodes.len() {
        if !nodes[i].is_auto_dots() {
            continue;
        }
        let left = before(nodes, i).is_some_and(|j| match core(&nodes[j]) {
            Some(atom) if matches!(atom.class, MathClass::Binary | MathClass::Relation) => true,
            // A sign is binary after an operand, unary elsewhere.
            Some(atom) if atom.class == MathClass::Vary => {
                before(nodes, j).is_some_and(|k| operand(&nodes[k]))
            }
            _ => false,
        });
        let right = after(nodes, i).is_some_and(|j| {
            matches!(core(&nodes[j]), Some(atom) if matches!(
                atom.class,
                MathClass::Binary | MathClass::Relation | MathClass::Vary
            ))
        });
        let span = nodes[i].span();
        nodes[i] = Node::symbol(if left || right { '⋯' } else { '…' }, span);
    }
}

/// The short name of a class, as [`Formula::repr`] writes it.
fn class_name(class: MathClass) -> &'static str {
    match class {
        MathClass::Normal => "sym",
        MathClass::Alphabetic => "alpha",
        MathClass::Binary => "bin",
        MathClass::Closing => "close",
        MathClass::Diacritic => "diacritic",
        MathClass::Fence => "fence",
        MathClass::GlyphPart => "part",
        MathClass::Large => "large",
        MathClass::Opening => "open",
        MathClass::Punctuation => "punct",
        MathClass::Relation => "rel",
        MathClass::Space => "space",
        MathClass::Unary => "unary",
        MathClass::Vary => "vary",
        MathClass::Special => "special",
    }
}

/// Whether a character can delimit, as `\left`, `\middle` and `mid` take
/// it: a bracket, a fence such as `|`, a slash or a vertical arrow.
pub fn is_delimiter(c: char) -> bool {
    matches!(
        c,
        '(' | ')'
            | '['
            | ']'
            | '{'
            | '}'
            | '⟨'
            | '⟩'
            | '⌊'
            | '⌋'
            | '⌈'
            | '⌉'
            | '⟦'
            | '⟧'
            | '/'
            | '\\'
            | '↑'
            | '↓'
            | '↕'
    ) || matches!(
        class(c),
        MathClass::Opening | MathClass::Closing | MathClass::Fence
    )
}

/// The Unicode math class of a character (SPEC §8.2), `Normal` for a
/// character without one. The triangle `△` is a shape, ordinary as TeX's
/// `\triangle`, not the binary operator Unicode classes it as; and the
/// dots `⋯`, `⋮`, `⋱` and `⋰` are ordinary, as TeX sets `\cdots`, not
/// relations.
pub fn class(c: char) -> MathClass {
    match c {
        '△' | '⋯' | '⋮' | '⋱' | '⋰' => MathClass::Normal,
        c => unicode_math_class::class(c).unwrap_or(MathClass::Normal),
    }
}

/// A leaf of the tree: a letter, a number, a symbol or quoted text.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Atom {
    /// The text: one character or grapheme cluster, the digits of a
    /// number, or the words of quoted text.
    pub text: EcoString,
    /// The math class that spaces it from its neighbours (SPEC §8.2): that
    /// of its character, `Alphabetic` for letters, `Normal` for numbers and
    /// text.
    pub class: MathClass,
    /// Where it was written.
    pub span: Span,
}

/// A named operator: `sin`, `lim`.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Operator {
    /// Its name, as set: `sin`, `lim`, `max`.
    pub name: EcoString,
    /// Whether attachments go below and above it in display style, like
    /// the limits of `lim_(x -> 0)`, rather than beside it.
    pub limits: bool,
    /// Where it was written.
    pub span: Span,
}

/// A fraction.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Frac {
    /// The numerator, without the parentheses that grouped it in `(a) / b`.
    pub num: Row,
    /// The denominator, likewise.
    pub den: Row,
    /// Whether it is set on the line with a solidus between its parts,
    /// `m/s²`, rather than stacked over a rule: a linear fraction, `m:f`
    /// of type `lin` in Office Math (§8.3, D-1647-1).
    pub linear: bool,
    /// Where it was written.
    pub span: Span,
}

/// A binomial coefficient: two rows, one over the other, without a rule
/// between them and in parentheses. TeX sets it with the gaps of a stack,
/// not those of a fraction.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Binom {
    /// The upper row: `n` of `binom(n, k)`.
    pub upper: Row,
    /// The lower row: `k`.
    pub lower: Row,
    /// Where it was written.
    pub span: Span,
}

/// A base with attachments.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Attach {
    /// The base.
    pub base: Row,
    /// The subscript, or the lower limit of an operator with limits.
    pub sub: Option<Row>,
    /// The superscript, or the upper limit.
    pub sup: Option<Row>,
    /// The number of primes after the base: `f''` has 2. They come before
    /// the superscript.
    pub primes: u8,
    /// The subscript before the base: the atomic number `92` of
    /// ²³⁵₉₂U. Set right-aligned against the base.
    pub pre_sub: Option<Row>,
    /// The superscript before the base: the mass number `235` of ²³⁵₉₂U.
    pub pre_sup: Option<Row>,
    /// Where it was written.
    pub span: Span,
}

impl Attach {
    /// Whether its scripts are the pre-scripts of a nucleus that follows
    /// it, as in ²³⁵₉₂U (SPEC §8.1): it has an empty base, no primes and no
    /// pre-scripts, and each script holds a letter or a number, so that
    /// `{}^\circ\mathrm{C}` stays a degree sign.
    pub fn is_pre_script(&self) -> bool {
        let holds_atom = |row: &Option<Row>| {
            row.as_ref().is_none_or(|row| {
                row.nodes()
                    .iter()
                    .any(|node| matches!(node, Node::Number(_) | Node::Ident(_) | Node::Text(_)))
            })
        };
        self.base.nodes().is_empty()
            && self.primes == 0
            && self.pre_sub.is_none()
            && self.pre_sup.is_none()
            && (self.sub.is_some() || self.sup.is_some())
            && holds_atom(&self.sub)
            && holds_atom(&self.sup)
    }
}

/// An n-ary operator such as a sum, a product or an integral, with its
/// limits. Its operand is not part of the node: it is what follows the
/// operator in its row, up to the next relation or binary operator, which
/// is what the OMML writer puts in `m:e`.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Nary {
    /// The operator: `∑`, `∫`.
    pub op: char,
    /// The lower limit: `i = 1` of `sum_(i=1)^n`.
    pub sub: Option<Row>,
    /// The upper limit.
    pub sup: Option<Row>,
    /// Where it was written.
    pub span: Span,
}

/// A root.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Root {
    /// The index: `3` of a cube root, none for a square root.
    pub index: Option<Row>,
    /// The radicand.
    pub radicand: Row,
    /// Where it was written.
    pub span: Span,
}

/// A body between delimiters that grow with it.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Delimited {
    /// The opening delimiter, or none for a body closed on one side only.
    pub open: Option<char>,
    /// The body.
    pub body: Row,
    /// The closing delimiter.
    pub close: Option<char>,
    /// Where it was written.
    pub span: Span,
}

/// A matrix of cells, row by row, with its delimiters.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Matrix {
    /// The rows, each of the same number of cells.
    pub rows: Vec<Vec<Row>>,
    /// The opening delimiter: `(` by default.
    pub open: Option<char>,
    /// The closing delimiter: `)` by default.
    pub close: Option<char>,
    /// How each column aligns its cells, from the first; a column past
    /// the end centres them, so an empty list centres every column.
    pub align: Vec<ColumnAlign>,
    /// Where it was written.
    pub span: Span,
}

/// How the cells of a matrix's column align: the `l`, `c` and `r` of
/// LaTeX's `array`.
#[derive(Debug, Default, Copy, Clone, Eq, PartialEq, Hash)]
pub enum ColumnAlign {
    /// At the start.
    Left,
    /// Centred.
    #[default]
    Center,
    /// At the end.
    Right,
}

/// Cases behind an opening brace, one row each. A case's top level may hold
/// [`Node::AlignPoint`]s, which align its parts with those of the other
/// cases.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Cases {
    /// The cases, in order.
    pub cases: Vec<Row>,
    /// Where it was written.
    pub span: Span,
}

/// An accent over a base.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Accent {
    /// The base.
    pub base: Row,
    /// The accent, as its combining character: U+0303 for a tilde.
    pub accent: char,
    /// Where it was written.
    pub span: Span,
}

/// A vector or a unit vector. Semantic: the stylesheet decides whether it
/// is set bold or with an arrow, or with a hat for a unit vector (SPEC
/// §8.1).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Vector {
    /// The vector's symbol: `F` of `vec(F)`.
    pub base: Row,
    /// Whether it is a unit vector: `hat(i)`.
    pub unit: bool,
    /// Where it was written.
    pub span: Span,
}

/// A line or brace over or under a body.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Decoration {
    /// What is drawn, and where.
    pub kind: DecorationKind,
    /// The body.
    pub body: Row,
    /// An annotation beyond a brace or bracket: `n` of `underbrace(x, n)`.
    pub annotation: Option<Row>,
    /// Where it was written.
    pub span: Span,
}

/// What a [`Decoration`] draws.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum DecorationKind {
    /// A line over the body.
    Overline,
    /// A line under the body.
    Underline,
    /// A brace over the body.
    Overbrace,
    /// A brace under the body.
    Underbrace,
    /// A bracket over the body.
    Overbracket,
    /// A bracket under the body.
    Underbracket,
}

impl DecorationKind {
    /// Its name in native math: `overline`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Overline => "overline",
            Self::Underline => "underline",
            Self::Overbrace => "overbrace",
            Self::Underbrace => "underbrace",
            Self::Overbracket => "overbracket",
            Self::Underbracket => "underbracket",
        }
    }

    /// Whether it is drawn over the body.
    pub fn is_over(self) -> bool {
        matches!(self, Self::Overline | Self::Overbrace | Self::Overbracket)
    }
}

/// A body in another math alphabet.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Styled {
    /// The alphabet.
    pub variant: MathVariant,
    /// The body.
    pub body: Row,
    /// Where it was written.
    pub span: Span,
}

/// A body in a box, as a final answer is framed: `\boxed{..}`.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Boxed {
    /// The body.
    pub body: Row,
    /// Where it was written.
    pub span: Span,
}

/// A body struck through, as a term that cancels: `cancel(x)`.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Cancel {
    /// The body.
    pub body: Row,
    /// Which strokes cross it.
    pub stroke: CancelStroke,
    /// Where it was written.
    pub span: Span,
}

/// The strokes of a [`Cancel`].
#[derive(Debug, Default, Copy, Clone, Eq, PartialEq, Hash)]
pub enum CancelStroke {
    /// One stroke from the bottom left to the top right, `/`: `cancel(x)`,
    /// `\cancel{x}`.
    #[default]
    Up,
    /// One stroke from the top left to the bottom right, `\`:
    /// `cancel(x, inverted: #true)`, `\bcancel{x}`.
    Down,
    /// Both strokes, a cross: `cancel(x, cross: #true)`, `\xcancel{x}`.
    Cross,
}

/// A body that takes its space and is not drawn: `\phantom{x}` takes its
/// width and height, `\hphantom{x}` its width alone and `\vphantom{x}` its
/// height alone, so that what stands beside it is set as if it were there.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Phantom {
    /// The body, which is measured and not drawn.
    pub body: Row,
    /// Whether it takes the body's width.
    pub width: bool,
    /// Whether it takes the body's height and depth.
    pub height: bool,
    /// Where it was written.
    pub span: Span,
}

/// Nodes with each [`Node::Script`], [`Node::Call`] and [`Node::CallArg`]
/// among them replaced by the nodes of its body, as [`Row::flat_nodes`]
/// gives a row's.
pub fn flat_nodes(nodes: &[Node]) -> std::borrow::Cow<'_, [Node]> {
    if !nodes.iter().any(|node| node.flat_body().is_some()) {
        return std::borrow::Cow::Borrowed(nodes);
    }
    let mut out = Vec::with_capacity(nodes.len());
    for node in nodes {
        match node.flat_body() {
            Some(body) => out.extend(body.flat_nodes().iter().cloned()),
            None => out.push(node.clone()),
        }
    }
    std::borrow::Cow::Owned(out)
}

/// Nodes with each [`Node::Call`] and [`Node::CallArg`] among them
/// replaced by the nodes of its body, as [`Row::call_nodes`] gives a row's.
pub fn call_nodes(nodes: &[Node]) -> std::borrow::Cow<'_, [Node]> {
    let is_call = |node: &Node| matches!(node, Node::Call(_) | Node::CallArg(_));
    if !nodes.iter().any(is_call) {
        return std::borrow::Cow::Borrowed(nodes);
    }
    let mut out = Vec::with_capacity(nodes.len());
    for node in nodes {
        match node {
            Node::Call(call) => out.extend(call.body.call_nodes().iter().cloned()),
            Node::CallArg(arg) => out.extend(arg.body.call_nodes().iter().cloned()),
            _ => out.push(node.clone()),
        }
    }
    std::borrow::Cow::Owned(out)
}

/// A call of a component's maths function ([`Node::Call`], SPEC §8.4).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct MathCall {
    /// The function, qualified by its component's namespace:
    /// `units.qty`.
    pub function: EcoString,
    /// The nodes the function answered, with each maths argument it
    /// placed as a [`Node::CallArg`].
    pub body: Row,
    /// What speech says for the call; its body is said where `None`.
    pub speech: Option<EcoVec<CallSpeech>>,
    /// The call as plain text, for an output that sets a formula of the
    /// call alone as text ([`MathCall::plain_pieces`]); it stays a formula
    /// where `None`.
    pub plain: Option<EcoVec<CallPlain>>,
    /// Other forms of the call, each shown where a keyword property of its
    /// component has another value at the formula, which Select sets in
    /// its place ([`Formula::with_forms`], D-1647-1). Their bodies are not
    /// rows of the call: only the form shown is the formula.
    pub forms: EcoVec<CallForm>,
    /// Where it was written.
    pub span: Span,
}

/// Another form of a [`MathCall`]: what it shows where `property` is
/// `value` at its formula.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct CallForm {
    /// The property, qualified by its component's namespace:
    /// `units.unit-form`.
    pub property: EcoString,
    /// The keyword that shows this form: `solidus`.
    pub value: EcoString,
    /// Its nodes.
    pub body: Row,
    /// What speech says for it; its body is said where `None`.
    pub speech: Option<EcoVec<CallSpeech>>,
    /// It as plain text; it stays a formula where `None`.
    pub plain: Option<EcoVec<CallPlain>>,
}

/// A piece of what speech says for a [`MathCall`].
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub enum CallSpeech {
    /// Words in English, and in Polish where they differ.
    Words {
        /// The English words.
        english: EcoString,
        /// The Polish words.
        polish: Option<EcoString>,
    },
    /// A number literal, said in the formula's number format.
    Number(EcoString),
    /// A maths argument, by its parameter's name: the first
    /// [`Node::CallArg`] of that name in the body, said as its row.
    Arg(EcoString),
}

/// A piece of a [`MathCall`]'s plain text.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub enum CallPlain {
    /// Text as it is.
    Text(EcoString),
    /// A number literal's digits, written in the text's number format.
    Number(EcoString),
    /// A power, raised: digits and minus signs.
    Raised(EcoString),
}

/// A maths argument of a call, where its function placed it
/// ([`Node::CallArg`]).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct CallArg {
    /// The parameter's name: `species`.
    pub name: EcoString,
    /// The argument's row, as written.
    pub body: Row,
    /// Where the argument was written.
    pub span: Span,
}

impl MathCall {
    /// The first argument named `name` that the body places, looking in
    /// the body's rows in order.
    pub fn arg(&self, name: &str) -> Option<&CallArg> {
        fn find<'a>(row: &'a Row, name: &str) -> Option<&'a CallArg> {
            for node in row.nodes() {
                if let Node::CallArg(arg) = node
                    && arg.name == name
                {
                    return Some(arg);
                }
                // An argument of a call inside this one is not this call's.
                if matches!(node, Node::Call(_)) {
                    continue;
                }
                for row in node.rows() {
                    if let Some(arg) = find(row, name) {
                        return Some(arg);
                    }
                }
            }
            None
        }
        find(&self.body, name)
    }
}

/// A number a script placed in a formula ([`Node::Script`]).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct ScriptNumber {
    /// The number as a literal, as a `script-number` element's `value`
    /// holds it: `12.5`, `-3`, `6.02e23`.
    pub value: EcoString,
    /// The nodes that set it.
    pub body: Row,
    /// Where the script placed it.
    pub span: Span,
}

/// A body whose attachments are limits: as the base of an [`Attach`], its
/// subscript goes below it and its superscript above it in every style,
/// as an operator's limits do in display style. A single arrow under or
/// over limits grows to their width, as `\xrightarrow{..}` does.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Limits {
    /// The body.
    pub body: Row,
    /// Where it was written.
    pub span: Span,
}

/// A math alphabet: the style letters and digits are set in.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum MathVariant {
    /// Upright serif: `upright(d)`.
    Upright,
    /// Italic serif, which single letters have by default: `italic(2)`.
    Italic,
    /// Bold upright serif: `bold(x)`.
    Bold,
    /// Calligraphic or script: `cal(L)`.
    Calligraphic,
    /// Fraktur: `frak(g)`.
    Fraktur,
    /// Double-struck, for number sets: `bb(R)`.
    DoubleStruck,
    /// Sans-serif: `sans(x)`.
    SansSerif,
    /// Monospace: `mono(x)`.
    Monospace,
}

impl MathVariant {
    /// Its name in native math: `upright`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Upright => "upright",
            Self::Italic => "italic",
            Self::Bold => "bold",
            Self::Calligraphic => "cal",
            Self::Fraktur => "frak",
            Self::DoubleStruck => "bb",
            Self::SansSerif => "sans",
            Self::Monospace => "mono",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ident(text: &str) -> Node {
        Node::Ident(Atom {
            text: text.into(),
            class: MathClass::Alphabetic,
            span: Span::detached(),
        })
    }

    fn frac(num: Row, den: Row) -> Node {
        Node::Frac(Arc::new(Frac {
            num,
            den,
            linear: false,
            span: Span::detached(),
        }))
    }

    #[test]
    fn rows_built_alike_compare_and_hash_in_linear_time() {
        // Two rows, each a tree of 2^60 nodes built from shared parts.
        let (mut a, mut b, mut c) = (
            Row::new([ident("x")]),
            Row::new([ident("x")]),
            Row::new([ident("y")]),
        );
        for _ in 0..60 {
            a = Row::new([frac(a.clone(), a)]);
            b = Row::new([frac(b.clone(), b)]);
            c = Row::new([frac(c.clone(), c)]);
        }
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_eq!(a.depth(), 61);
        assert_eq!(a.size(), (1 << 61) - 1);
        let hash = |row: &Row| {
            let mut state = DefaultHasher::new();
            row.hash(&mut state);
            state.finish()
        };
        assert_eq!(hash(&a), hash(&b));
    }

    #[test]
    fn rows_count_shared_text_as_often_as_it_occurs() {
        let operator = Node::Operator(Operator {
            name: "lim".into(),
            limits: true,
            span: Span::detached(),
        });
        let text = Node::text("ab".repeat(50).into(), Span::detached());
        let row = Row::new([ident("α"), operator, text]);
        assert_eq!(row.text_len(), 2 + 3 + 100);
        // Side by side, and in the rows of a node.
        let flat = Row::new(row.nodes().iter().chain(row.nodes()).cloned());
        assert_eq!(flat.text_len(), 210);
        let mut nested = Row::new([ident("x"), frac(row.clone(), flat)]);
        assert_eq!(nested.text_len(), 1 + 105 + 210);
        for _ in 0..64 {
            nested = Row::new([frac(nested.clone(), nested)]);
        }
        assert_eq!(nested.text_len(), u64::MAX);
    }

    #[test]
    fn cells_split_at_alignment_points() {
        let row = Row::new([ident("a"), Node::AlignPoint(Span::detached()), ident("b")]);
        assert_eq!(row.cells().len(), 2);
        assert_eq!(row.repr(), "[a, &, b]");
    }

    #[test]
    fn rows_know_whether_they_hold_a_vector() {
        let vector = Node::Vector(Arc::new(Vector {
            base: Row::new([ident("F")]),
            unit: false,
            span: Span::detached(),
        }));
        let plain = Row::new([ident("x")]);
        assert!(!plain.has_vector());
        let nested = Row::new([frac(Row::new([vector]), plain.clone())]);
        assert!(nested.has_vector());
        assert!(Formula::row(nested, Span::detached()).has_vector());
        assert!(!Formula::row(plain, Span::detached()).has_vector());
    }
}
