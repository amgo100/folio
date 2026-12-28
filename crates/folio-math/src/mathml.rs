//! A formula as presentation MathML (SPEC §8.3, §11.1): the structure
//! elements and the associated file of a PDF/UA-2 `Formula`.
//!
//! Like the [reading](crate::reading), it is written from the math tree and
//! never from the source, so only what evaluation made of a formula reaches
//! it (SPEC §6.4). What a phantom holds is not seen, and is not in it.
//!
//! - Letters are `mi`, numbers `mn` in the formula's number format, text
//!   `mtext`, operators, delimiters and punctuation `mo`. A letter that is
//!   not in the alphabet MathML gives it by default is written in the
//!   characters Unicode has for that alphabet, or with `mathvariant`
//!   `normal` for an upright one.
//! - A fraction is `mfrac`, a binomial one without a line in parentheses,
//!   scripts `msub`, `msup` and `msubsup`, limits `munder`, `mover` and
//!   `munderover`, pre-scripts `mmultiscripts`, roots `msqrt` and `mroot`,
//!   matrices and cases `mtable` between their delimiters, accents and
//!   decorations `mover` and `munder`, boxes and cancel strokes `menclose`.
//! - Several lines, or a line with alignment points, are an `mtable` with a
//!   row for each line, its columns the parts between the points.
//!
//! A [`Token`] says what math layout draws of it, so that the PDF writer
//! can find the glyphs of each `mi`, `mn` and `mo` ([`Drawn`]).

use std::fmt::Write;

use ecow::EcoString;
use folio_syntax::Span;

use crate::layout::VectorStyle;
use crate::layout::alphabet::{self, Alphabet};
use crate::{
    Atom, Attach, CancelStroke, ColumnAlign, Decoration, DecorationKind, Formula, MathClass, Node,
    NumberFormat, Row,
};

/// The namespace of MathML.
pub const NAMESPACE: &str = "http://www.w3.org/1998/Math/MathML";

/// The most elements the MathML of a formula has. A formula built from
/// shared parts may be exponentially large; one with more has no MathML.
pub const MAX_ELEMENTS: usize = 8 * 1024;

/// An element of MathML.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Element {
    /// Its name: `mfrac`.
    pub name: &'static str,
    /// Its attributes, in order.
    pub attributes: Vec<(&'static str, EcoString)>,
    /// What it holds.
    pub body: Body,
    /// For an `mtable`, whether math layout draws it column by column, as
    /// it does a matrix, not row by row.
    by_column: bool,
    /// What math layout draws of the element itself, which no token says:
    /// the bar of a fraction, the sign and the rule of a root, the edges of
    /// a box and the strokes of a cancel.
    lines: Vec<Drawn>,
}

/// What an element of MathML holds.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub enum Body {
    /// Other elements.
    Elements(Vec<Element>),
    /// Characters: a token element.
    Token(Token),
}

/// The characters of a token element (`mi`, `mn`, `mo`, `mtext`).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Token {
    /// The characters.
    pub text: EcoString,
    /// What math layout draws of it, in order.
    pub drawn: Vec<Drawn>,
    /// Whether it is an accent, a brace or a line over or under a body. Any
    /// other may be drawn as parts one above the other, as a tall delimiter
    /// is; one of these grows only across.
    pub mark: bool,
}

/// A piece that math layout draws of a token.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Drawn {
    /// The node its glyphs or its line name.
    pub span: Span,
    /// The text its glyph run shows, or `None` for a line, such as an
    /// overline's.
    pub text: Option<EcoString>,
}

/// A piece that math layout draws of a formula
/// ([`Element::drawing_order`]).
#[derive(Debug, Copy, Clone)]
pub struct Piece<'a> {
    /// The token it is of, with its number in document order, or `None` for
    /// what shows the structure, such as a fraction's bar.
    pub token: Option<(usize, &'a Token)>,
    /// What is drawn.
    pub drawn: &'a Drawn,
}

impl Element {
    fn new(name: &'static str, children: Vec<Element>) -> Self {
        Self {
            name,
            attributes: Vec::new(),
            body: Body::Elements(children),
            by_column: false,
            lines: Vec::new(),
        }
    }

    fn token(name: &'static str, text: impl Into<EcoString>, drawn: Vec<Drawn>) -> Self {
        Self {
            name,
            attributes: Vec::new(),
            body: Body::Token(Token {
                text: text.into(),
                drawn,
                mark: false,
            }),
            by_column: false,
            lines: Vec::new(),
        }
    }

    /// A token over or under a body ([`Token::mark`]).
    fn mark(text: impl Into<EcoString>, drawn: Drawn) -> Self {
        let mut mark = Self::token("mo", text, vec![drawn]);
        if let Body::Token(token) = &mut mark.body {
            token.mark = true;
        }
        mark
    }

    /// The lines that show the element's structure, drawn by the node at
    /// `span`.
    fn lined(mut self, span: Span, count: usize) -> Self {
        self.lines = vec![Drawn { span, text: None }; count];
        self
    }

    /// The sign and the rule of a root, drawn by the node at `span`.
    fn rooted(mut self, span: Span) -> Self {
        self.lines = vec![glyphs("√", span), Drawn { span, text: None }];
        self
    }

    /// How many tokens it holds.
    pub fn tokens(&self) -> usize {
        match &self.body {
            Body::Elements(children) => children.iter().map(Self::tokens).sum(),
            Body::Token(_) => 1,
        }
    }

    /// What math layout draws of it, in order, each with its token: a
    /// superscript before a subscript, the index of a root before what is
    /// under it, and a matrix column by column.
    pub fn drawing_order(&self) -> Vec<Piece<'_>> {
        self.order(&mut 0)
    }

    fn order(&self, next: &mut usize) -> Vec<Piece<'_>> {
        let children = match &self.body {
            Body::Elements(children) => children,
            Body::Token(token) => {
                *next += 1;
                let token_of = Some((*next - 1, token));
                let piece = |drawn| Piece {
                    token: token_of,
                    drawn,
                };
                return token.drawn.iter().map(piece).collect();
            }
        };
        if self.by_column {
            let mut rows: Vec<_> = children
                .iter()
                .map(|row| match &row.body {
                    Body::Elements(cells) => cells.iter().map(|cell| cell.order(next)).collect(),
                    Body::Token(_) => Vec::new(),
                })
                .map(Vec::into_iter)
                .collect();
            let mut out = Vec::new();
            loop {
                let column: Vec<_> = rows.iter_mut().filter_map(Iterator::next).collect();
                if column.is_empty() {
                    return out;
                }
                out.extend(column.into_iter().flatten());
            }
        }
        let mut parts: Vec<_> = children.iter().map(|child| child.order(next)).collect();
        let lines = self.lines.iter().map(|drawn| Piece { token: None, drawn });
        let lines = lines.collect();
        match self.name {
            "msubsup" | "munderover" => parts.swap(1, 2),
            // The sign and the rule of a root are drawn before what is under it, and the
            // lines of a fraction, a box or a cancel after what they hold.
            "mroot" => {
                parts.swap(0, 1);
                parts.insert(1, lines);
            }
            "msqrt" => parts.insert(0, lines),
            // Pairs of a subscript and a superscript, after the base and
            // after `mprescripts`.
            "mmultiscripts" => {
                let pre = children.iter().position(|c| c.name == "mprescripts");
                let pre = pre.unwrap_or(children.len());
                for start in [1, pre + 1] {
                    if start + 1 < parts.len() && start != pre {
                        parts.swap(start, start + 1);
                    }
                }
            }
            _ => parts.push(lines),
        }
        parts.into_iter().flatten().collect()
    }

    fn with(mut self, name: &'static str, value: impl Into<EcoString>) -> Self {
        self.attributes.push((name, value.into()));
        self
    }

    /// The `math` of an inline formula set in display style (D-1333-1).
    pub fn in_display_style(self) -> Self {
        self.with("displaystyle", "true")
    }

    /// The element as XML, in the namespace of MathML, without a
    /// declaration.
    pub fn to_xml(&self) -> String {
        let mut out = String::new();
        self.write(true, &mut out);
        out
    }

    fn write(&self, root: bool, out: &mut String) {
        write!(out, "<{}", self.name).expect("a string takes text");
        if root {
            write!(out, " xmlns=\"{NAMESPACE}\"").expect("a string takes text");
        }
        for (name, value) in &self.attributes {
            write!(out, " {name}=\"").expect("a string takes text");
            escape(value, out);
            out.push('"');
        }
        match &self.body {
            Body::Elements(children) if children.is_empty() => {
                out.push_str("/>");
                return;
            }
            Body::Elements(children) => {
                out.push('>');
                for child in children {
                    child.write(false, out);
                }
            }
            Body::Token(token) => {
                out.push('>');
                escape(&token.text, out);
            }
        }
        write!(out, "</{}>", self.name).expect("a string takes text");
    }
}

/// Writes text as XML, without the control characters XML does not have.
fn escape(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\t' | '\n' | '\r' => out.push(' '),
            '\0'..='\u{1F}' | '\u{FFFE}' | '\u{FFFF}' => {}
            c => out.push(c),
        }
    }
}

impl Formula {
    /// The formula as a `math` element, with its numbers in `format` and
    /// its vectors in the style `vector`, as math layout sets them;
    /// `display` for one on lines of its own. `None` for an empty formula
    /// and for one of more than [`MAX_ELEMENTS`].
    pub fn mathml(
        &self,
        format: &NumberFormat,
        vector: VectorStyle,
        display: bool,
    ) -> Option<Element> {
        let mut writer = Writer {
            format,
            vector,
            left: MAX_ELEMENTS,
        };
        let has_points = |row: &Row| {
            crate::call_nodes(row.nodes())
                .iter()
                .any(|node| matches!(node, Node::AlignPoint(_)))
        };
        let children = match self.lines() {
            [] => return None,
            [line] if !has_points(&line.row) => writer.nodes(line.row.nodes(), None),
            lines => {
                let rows = lines.iter().map(|line| &line.row);
                vec![writer.aligned(rows)]
            }
        };
        if writer.left == 0 || children.is_empty() {
            return None;
        }
        let math = Element::new("math", children);
        Some(if display {
            math.with("display", "block")
        } else {
            math
        })
    }
}

/// Writes the MathML of a formula.
struct Writer<'a> {
    format: &'a NumberFormat,
    vector: VectorStyle,
    /// How many more elements it may write; at 0 it stops, and the formula
    /// has no MathML.
    left: usize,
}

impl Writer<'_> {
    /// The elements of a row's nodes, as math layout reads them: calls as
    /// their bodies, and numbers in the number format.
    fn nodes(&mut self, nodes: &[Node], alphabet: Option<Alphabet>) -> Vec<Element> {
        let nodes = crate::flat_nodes(nodes);
        let nodes = crate::number::format_numbers(&nodes, self.format);
        let mut out: Vec<Element> = Vec::with_capacity(nodes.len());
        // Whether the number written last goes on: after a decimal comma.
        let mut goes_on = false;
        for (i, node) in nodes.iter().enumerate() {
            if self.left == 0 {
                break;
            }
            self.left -= 1;
            // The parts of a number with a decimal comma, `9`, `,` and
            // `81`, are one `mn`.
            if let Node::Number(atom) = node {
                let comma = atom.text == ",";
                if (goes_on || comma)
                    && let Some(Element {
                        name: "mn",
                        body: Body::Token(token),
                        ..
                    }) = out.last_mut()
                    && (goes_on || matches!(nodes[i - 1], Node::Number(_)))
                {
                    let text = styled(&atom.text, alphabet);
                    token.text.push_str(&text);
                    token.drawn.push(glyphs(&atom.text, atom.span));
                    goes_on = comma;
                    continue;
                }
            }
            // Those after the comma may be the base of scripts: `9,81^2`.
            if goes_on && matches!(node, Node::Attach(_)) {
                let before = out.pop();
                let at = out.len();
                self.node(node, alphabet, &mut out);
                if let Some(before) = before.and_then(|b| join(b, out.get_mut(at))) {
                    out.insert(at, before);
                }
            } else {
                self.node(node, alphabet, &mut out);
            }
            goes_on = false;
        }
        out
    }

    /// A row as one element: its only one, or an `mrow`.
    fn row(&mut self, row: &Row, alphabet: Option<Alphabet>) -> Element {
        one(self.nodes(row.nodes(), alphabet))
    }

    fn node(&mut self, node: &Node, alphabet: Option<Alphabet>, out: &mut Vec<Element>) {
        let element = match node {
            Node::Ident(atom) => letters(atom, alphabet),
            Node::Number(atom) => Element::token(
                "mn",
                styled(&atom.text, alphabet),
                vec![glyphs(&atom.text, atom.span)],
            ),
            Node::Text(atom) if !atom.text.is_empty() && atom.text.trim().is_empty() => {
                space(crate::layout::typed_width(&atom.text))
            }
            Node::Text(atom) => Element::token(
                "mtext",
                spaced(&styled(&atom.text, alphabet)),
                // Layout sets the spaces at its ends as gaps (D-2023-1).
                vec![glyphs(atom.text.trim(), atom.span)],
            ),
            Node::Symbol(atom) if atom.text.chars().all(char::is_whitespace) => {
                space(atom.text.chars().map(crate::layout::space_width).sum())
            }
            Node::Symbol(atom) => symbol(atom, alphabet),
            Node::Operator(op) => {
                let name = Element::token("mi", op.name.clone(), vec![glyphs(&op.name, op.span)]);
                // One letter would be italic.
                if op.name.chars().count() == 1 {
                    name.with("mathvariant", "normal")
                } else {
                    name
                }
            }
            Node::Differential(span) => {
                Element::token("mi", "d", vec![glyphs("d", *span)]).with("mathvariant", "normal")
            }
            Node::Frac(frac) if frac.linear => {
                let num = self.row(&frac.num, alphabet);
                let den = self.row(&frac.den, alphabet);
                Element::new("mrow", vec![num, operator('/', frac.span), den])
            }
            Node::Frac(frac) => {
                let num = self.row(&frac.num, alphabet);
                let den = self.row(&frac.den, alphabet);
                Element::new("mfrac", vec![num, den]).lined(frac.span, 1)
            }
            Node::Binom(binom) => {
                let upper = self.row(&binom.upper, alphabet);
                let lower = self.row(&binom.lower, alphabet);
                let stack = Element::new("mfrac", vec![upper, lower]).with("linethickness", "0");
                fenced(Some('('), vec![stack], Some(')'), binom.span)
            }
            Node::Attach(attach) => self.attach(attach, alphabet),
            Node::Nary(nary) => {
                let base = operator(nary.op, nary.span);
                let sub = nary.sub.as_ref().map(|row| self.row(row, alphabet));
                let sup = nary.sup.as_ref().map(|row| self.row(row, alphabet));
                scripts(base, sub, sup, !crate::is_integral(nary.op))
            }
            Node::Root(root) => match &root.index {
                None => Element::new("msqrt", vec![self.row(&root.radicand, alphabet)])
                    .rooted(root.span),
                Some(index) => {
                    let radicand = self.row(&root.radicand, alphabet);
                    Element::new("mroot", vec![radicand, self.row(index, alphabet)])
                        .rooted(root.span)
                }
            },
            Node::Delimited(delimited) => {
                let body = self.nodes(delimited.body.nodes(), alphabet);
                fenced(delimited.open, body, delimited.close, delimited.span)
            }
            Node::Matrix(matrix) => {
                let table = self.table(&matrix.rows, &matrix.align, alphabet, true);
                fenced(matrix.open, vec![table], matrix.close, matrix.span)
            }
            Node::Cases(cases) => {
                let rows = cases.cases.iter().map(|case| case.cells());
                let rows: Vec<Vec<Row>> = rows.collect();
                let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
                let align = vec![ColumnAlign::Left; columns];
                let table = self.table(&rows, &align, alphabet, false);
                fenced(Some('{'), vec![table], None, cases.span)
            }
            Node::Accent(accent) => {
                let base = self.row(&accent.base, alphabet);
                accented(base, accent.accent, accent.span)
            }
            Node::Vector(vector) => {
                let inner = match self.vector {
                    VectorStyle::BoldUpright => Some(Alphabet::Bold),
                    VectorStyle::BoldItalic => Some(Alphabet::BoldItalic),
                    VectorStyle::Arrow => alphabet,
                };
                let base = self.row(&vector.base, inner);
                match (vector.unit, self.vector) {
                    (true, _) => accented(base, '\u{302}', vector.span),
                    (false, VectorStyle::Arrow) => accented(base, '\u{20D7}', vector.span),
                    (false, _) => base,
                }
            }
            Node::Decoration(decoration) => self.decoration(decoration, alphabet),
            Node::Styled(styled) => self.row(&styled.body, Some(Alphabet::of(styled.variant))),
            Node::Boxed(boxed) => Element::new("menclose", vec![self.row(&boxed.body, alphabet)])
                .with("notation", "box")
                .lined(boxed.span, 4),
            Node::Cancel(cancel) => {
                // Nothing is struck through where there is nothing.
                let strokes = match cancel.stroke {
                    _ if cancel.body.is_empty() => 0,
                    CancelStroke::Up | CancelStroke::Down => 1,
                    CancelStroke::Cross => 2,
                };
                let notation = match cancel.stroke {
                    CancelStroke::Up => "updiagonalstrike",
                    CancelStroke::Down => "downdiagonalstrike",
                    CancelStroke::Cross => "updiagonalstrike downdiagonalstrike",
                };
                Element::new("menclose", vec![self.row(&cancel.body, alphabet)])
                    .with("notation", notation)
                    .lined(cancel.span, strokes)
            }
            Node::Limits(limits) => self.row(&limits.body, alphabet),
            Node::Middle(atom) => {
                Element::token("mo", atom.text.clone(), vec![glyphs(&atom.text, atom.span)])
            }
            // What a phantom holds is not seen.
            Node::Phantom(_) | Node::AlignPoint(_) => return,
            // These stand for their bodies' nodes, which `nodes` reads.
            Node::Script(_) | Node::Call(_) | Node::CallArg(_) => {
                for row in node.rows() {
                    out.extend(self.nodes(row.nodes(), alphabet));
                }
                return;
            }
        };
        out.push(element);
    }

    /// A base with its scripts, or its limits where math layout may set
    /// them so.
    fn attach(&mut self, attach: &Attach, alphabet: Option<Alphabet>) -> Element {
        let limits = match attach.base.single() {
            Some(Node::Operator(op)) => op.limits,
            Some(Node::Symbol(atom)) => atom.class == MathClass::Relation,
            Some(Node::Limits(_)) => true,
            _ => false,
        };
        let base = self.row(&attach.base, alphabet);
        let mut part = |row: &Option<Row>| row.as_ref().map(|row| self.row(row, alphabet));
        let sub = part(&attach.sub);
        let sup = part(&attach.sup);
        let pre_sub = part(&attach.pre_sub);
        let pre_sup = part(&attach.pre_sup);
        let primes = primes(attach);
        let (base, sup) = match (primes, sup) {
            // The primes of a base with limits stand beside it.
            (Some(primes), sup) if limits => (scripts(base, None, Some(primes), false), sup),
            (Some(primes), Some(sup)) => (base, Some(Element::new("mrow", vec![primes, sup]))),
            (primes, sup) => (base, primes.or(sup)),
        };
        if pre_sub.is_none() && pre_sup.is_none() {
            return scripts(base, sub, sup, limits);
        }
        let none = || Element::new("none", Vec::new());
        let mut children = vec![base];
        // Limits stand over and under the base with its scripts.
        let (limits, (sub, sup)) = match limits {
            true => ((sub, sup), (None, None)),
            false => ((None, None), (sub, sup)),
        };
        if sub.is_some() || sup.is_some() {
            children.push(sub.unwrap_or_else(none));
            children.push(sup.unwrap_or_else(none));
        }
        children.push(Element::new("mprescripts", Vec::new()));
        children.push(pre_sub.unwrap_or_else(none));
        children.push(pre_sup.unwrap_or_else(none));
        scripts(
            Element::new("mmultiscripts", children),
            limits.0,
            limits.1,
            true,
        )
    }

    /// A line, brace or bracket over or under a body, with its annotation
    /// beyond it.
    fn decoration(&mut self, decoration: &Decoration, alphabet: Option<Alphabet>) -> Element {
        let body = self.row(&decoration.body, alphabet);
        let mark = match decoration.kind {
            DecorationKind::Overline => '\u{AF}',
            DecorationKind::Underline => '_',
            DecorationKind::Overbrace => '⏞',
            DecorationKind::Underbrace => '⏟',
            DecorationKind::Overbracket => '⎴',
            DecorationKind::Underbracket => '⎵',
        };
        let line = matches!(
            decoration.kind,
            DecorationKind::Overline | DecorationKind::Underline
        );
        let text: EcoString = mark.into();
        let drawn = Drawn {
            span: decoration.span,
            text: (!line).then(|| text.clone()),
        };
        let mark = Element::mark(text, drawn).with("stretchy", "true");
        let over = decoration.kind.is_over();
        let name = if over { "mover" } else { "munder" };
        let accent = if over { "accent" } else { "accentunder" };
        let decorated = Element::new(name, vec![body, mark]).with(accent, "true");
        match &decoration.annotation {
            None => decorated,
            Some(annotation) => {
                let annotation = self.row(annotation, alphabet);
                Element::new(name, vec![decorated, annotation])
            }
        }
    }

    /// Lines aligned at their alignment points: a table whose columns are
    /// aligned at their ends and starts in turn.
    fn aligned<'r>(&mut self, lines: impl Iterator<Item = &'r Row>) -> Element {
        let rows: Vec<Vec<Row>> = lines
            .map(|line| Row::new(line.call_nodes().iter().cloned()).cells())
            .collect();
        let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
        let align: Vec<ColumnAlign> = (0..columns)
            .map(|i| match i % 2 {
                _ if columns == 1 => ColumnAlign::Center,
                0 => ColumnAlign::Right,
                _ => ColumnAlign::Left,
            })
            .collect();
        self.table(&rows, &align, None, false)
            .with("displaystyle", "true")
    }

    /// Rows of cells as a table, its columns aligned as `align` says, and
    /// those past its end centred; `by_column` as [`Element::by_column`].
    fn table(
        &mut self,
        rows: &[Vec<Row>],
        align: &[ColumnAlign],
        alphabet: Option<Alphabet>,
        by_column: bool,
    ) -> Element {
        let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
        let mut trs = Vec::with_capacity(rows.len());
        for cells in rows {
            let mut tds = Vec::with_capacity(columns);
            for cell in cells {
                if self.left == 0 {
                    break;
                }
                self.left -= 1;
                tds.push(Element::new("mtd", self.nodes(cell.nodes(), alphabet)));
            }
            // Every row has every column. The cells it lacks count too: a
            // short row after a long one has many.
            let empty = columns - tds.len();
            if empty >= self.left {
                self.left = 0;
                break;
            }
            self.left -= empty;
            tds.resize_with(columns, || Element::new("mtd", Vec::new()));
            trs.push(Element::new("mtr", tds));
        }
        let mut table = Element::new("mtable", trs);
        table.by_column = by_column;
        if align.iter().all(|a| *a == ColumnAlign::Center) {
            return table;
        }
        let names: Vec<&str> = (0..columns)
            // A column past the end is centred, as layout centres it.
            .map(|i| align.get(i).copied().unwrap_or(ColumnAlign::Center))
            .map(|align| match align {
                ColumnAlign::Left => "left",
                ColumnAlign::Center => "center",
                ColumnAlign::Right => "right",
            })
            .collect();
        table.with("columnalign", names.join(" "))
    }
}

/// Elements as one: the only one, or an `mrow`.
fn one(mut elements: Vec<Element>) -> Element {
    match elements.len() {
        1 => elements.remove(0),
        _ => Element::new("mrow", elements),
    }
}

/// Puts the start of a number, `9,`, before the number that scripts are
/// attached to, or gives it back where they are attached to something else.
fn join(before: Element, scripts: Option<&mut Element>) -> Option<Element> {
    if let Body::Token(start) = &before.body
        && let Some(Element {
            body: Body::Elements(children),
            ..
        }) = scripts
        && let Some(Element {
            name: "mn",
            body: Body::Token(number),
            ..
        }) = children.first_mut()
    {
        number.text = ecow::eco_format!("{}{}", start.text, number.text);
        number.drawn.splice(0..0, start.drawn.iter().cloned());
        return None;
    }
    Some(before)
}

/// The glyphs of a run that shows `text`.
fn glyphs(text: &str, span: Span) -> Drawn {
    Drawn {
        span,
        text: Some(text.into()),
    }
}

/// Text in the alphabet a style asks for, if any.
fn styled(text: &str, alphabet: Option<Alphabet>) -> String {
    alphabet::style(text, |_| alphabet.unwrap_or(Alphabet::Upright))
}

/// A letter, or letters set as one.
fn letters(atom: &Atom, alphabet: Option<Alphabet>) -> Element {
    let drawn = vec![glyphs(&atom.text, atom.span)];
    let of = |c: char| alphabet.unwrap_or_else(|| alphabet::auto(c));
    let mut chars = atom.text.chars();
    // MathML sets one letter in italics unless it says otherwise, and
    // several upright.
    if let (Some(c), None) = (chars.next(), chars.next()) {
        match of(c) {
            Alphabet::Italic => return Element::token("mi", atom.text.clone(), drawn),
            Alphabet::Upright => {
                return Element::token("mi", atom.text.clone(), drawn)
                    .with("mathvariant", "normal");
            }
            _ => {}
        }
    }
    Element::token("mi", alphabet::style(&atom.text, of), drawn)
}

/// A symbol: an operator, or an ordinary symbol, as `∞` is.
fn symbol(atom: &Atom, alphabet: Option<Alphabet>) -> Element {
    let text = styled(&atom.text, alphabet);
    let drawn = vec![glyphs(&atom.text, atom.span)];
    let ordinary = atom.class == MathClass::Normal
        && !matches!(
            atom.text.as_str(),
            "…" | "⋯" | "⋮" | "⋱" | "⋰" | "%" | "°" | "′" | "″" | "‴" | "!"
        );
    if ordinary {
        return Element::token("mi", text, drawn).with("mathvariant", "normal");
    }
    let element = Element::token("mo", text, drawn);
    // One set at its natural size, where MathML would grow it.
    match atom.class {
        MathClass::Opening | MathClass::Closing | MathClass::Fence => {
            element.with("stretchy", "false")
        }
        _ => element,
    }
}

fn operator(c: char, span: Span) -> Element {
    let text: EcoString = c.into();
    let drawn = vec![glyphs(&text, span)];
    Element::token("mo", text, drawn)
}

/// A body between its delimiters, which grow to its height.
fn fenced(open: Option<char>, body: Vec<Element>, close: Option<char>, span: Span) -> Element {
    let fence = |c: char, form: &'static str| {
        operator(c, span)
            .with("fence", "true")
            .with("form", form)
            .with("stretchy", "true")
    };
    let mut children: Vec<Element> = open.map(|c| fence(c, "prefix")).into_iter().collect();
    children.extend(body);
    children.extend(close.map(|c| fence(c, "postfix")));
    Element::new("mrow", children)
}

/// A base with a subscript and a superscript, or with limits.
fn scripts(base: Element, sub: Option<Element>, sup: Option<Element>, limits: bool) -> Element {
    let (name, children) = match (sub, sup) {
        (None, None) => return base,
        (Some(sub), None) => (["msub", "munder"], vec![base, sub]),
        (None, Some(sup)) => (["msup", "mover"], vec![base, sup]),
        (Some(sub), Some(sup)) => (["msubsup", "munderover"], vec![base, sub, sup]),
    };
    Element::new(name[usize::from(limits)], children)
}

/// The primes after a base, as math layout draws them: one character for
/// up to four, and a glyph for each of more.
fn primes(attach: &Attach) -> Option<Element> {
    let count = usize::from(attach.primes);
    let (text, times) = match count {
        0 => return None,
        1 => ("′", 1),
        2 => ("″", 1),
        3 => ("‴", 1),
        4 => ("⁗", 1),
        _ => ("′", count),
    };
    let drawn = vec![glyphs(text, attach.span); times];
    Some(Element::token("mo", text.repeat(times), drawn))
}

/// A base with an accent over or under it.
fn accented(base: Element, accent: char, span: Span) -> Element {
    // MathML asks for the character that stands alone.
    let mark = match accent {
        '\u{300}' => '`',
        '\u{301}' => '´',
        '\u{302}' => '^',
        '\u{303}' => '~',
        '\u{304}' | '\u{305}' => '¯',
        '\u{306}' => '˘',
        '\u{307}' => '˙',
        '\u{308}' => '¨',
        '\u{30A}' => '˚',
        '\u{30B}' => '˝',
        '\u{30C}' => 'ˇ',
        '\u{20D6}' => '←',
        '\u{20D7}' => '→',
        '\u{20DB}' => '⃛',
        '\u{20E1}' => '↔',
        '\u{20D0}' => '↼',
        '\u{20D1}' => '⇀',
        c => c,
    };
    let text: EcoString = accent.into();
    let mark = Element::mark(mark, glyphs(&text, span));
    if crate::layout::accent::is_bottom(accent) {
        Element::new("munder", vec![base, mark]).with("accentunder", "true")
    } else {
        Element::new("mover", vec![base, mark]).with("accent", "true")
    }
}

/// A space of a width in ems.
fn space(em: f64) -> Element {
    let em = (em * 1000.0).round() / 1000.0;
    Element::new("mspace", Vec::new()).with("width", ecow::eco_format!("{em}em"))
}

/// Text whose spaces MathML keeps: it leaves out those at the ends of a
/// token and takes several for one, unless they do not break. Those at an
/// end are one, as layout sets them (D-2023-1).
fn spaced(text: &str) -> EcoString {
    let inner = text.trim();
    let start = text.len() - text.trim_start().len();
    let mut out = EcoString::new();
    if start > 0 {
        out.push('\u{A0}');
    }
    let mut last = None;
    for c in inner.chars() {
        out.push(if c == ' ' && last == Some(' ') {
            '\u{A0}'
        } else {
            c
        });
        last = Some(c);
    }
    if start + inner.len() < text.len() {
        out.push('\u{A0}');
    }
    out
}

/// Text as it is before math layout maps it to an alphabet, by which the
/// text a glyph run shows is compared with a [`Drawn::text`]: `x` for `𝑥`.
pub fn plain(text: &str) -> EcoString {
    text.chars().map(alphabet::unmap).collect()
}

#[cfg(test)]
mod tests {
    use folio_syntax::Span;

    use super::*;
    use crate::tex;

    fn formula(latex: &str) -> Formula {
        tex::parse(latex, Span::detached(), 256).unwrap()
    }

    /// The MathML of an inline formula, without the `math` around it.
    fn mathml(latex: &str) -> String {
        inner(formula(latex).mathml(&NumberFormat::POINT, VectorStyle::BoldUpright, false))
    }

    fn inner(math: Option<Element>) -> String {
        let xml = math.expect("it has MathML").to_xml();
        let start = format!("<math xmlns=\"{NAMESPACE}\">");
        xml.strip_prefix(&start)
            .and_then(|xml| xml.strip_suffix("</math>"))
            .unwrap_or(&xml)
            .to_string()
    }

    #[test]
    fn atoms_are_tokens() {
        assert_eq!(
            mathml("v = 2.5 t"),
            "<mi>v</mi><mo>=</mo><mn>2.5</mn><mi>t</mi>"
        );
        assert_eq!(
            mathml("\\Delta x < \\infty"),
            "<mi mathvariant=\"normal\">Δ</mi><mi>x</mi><mo>&lt;</mo>\
             <mi mathvariant=\"normal\">∞</mi>"
        );
        assert_eq!(mathml("\\sin \\theta"), "<mi>sin</mi><mi>θ</mi>");
        assert_eq!(
            mathml("\\mathbf{F} \\text{ or } \\mathrm{x}"),
            "<mi>𝐅</mi><mtext>\u{A0}or\u{A0}</mtext><mi mathvariant=\"normal\">x</mi>"
        );
    }

    #[test]
    fn structures_are_elements() {
        assert_eq!(
            mathml("\\frac{m v}{t}"),
            "<mfrac><mrow><mi>m</mi><mi>v</mi></mrow><mi>t</mi></mfrac>"
        );
        assert_eq!(
            mathml("x_i^2 + \\sqrt[3]{y}"),
            "<msubsup><mi>x</mi><mi>i</mi><mn>2</mn></msubsup><mo>+</mo>\
             <mroot><mi>y</mi><mn>3</mn></mroot>"
        );
        assert_eq!(
            mathml("f'^2"),
            "<msup><mi>f</mi><mrow><mo>′</mo><mn>2</mn></mrow></msup>"
        );
        assert_eq!(
            mathml("\\sum_{i}^n i \\int_0^1"),
            "<munderover><mo>∑</mo><mi>i</mi><mi>n</mi></munderover><mi>i</mi>\
             <msubsup><mo>∫</mo><mn>0</mn><mn>1</mn></msubsup>"
        );
        assert_eq!(
            mathml("\\lim_{x} \\hat{y}"),
            "<munder><mi>lim</mi><mi>x</mi></munder>\
             <mover accent=\"true\"><mi>y</mi><mo>^</mo></mover>"
        );
        assert_eq!(
            mathml("\\overline{x}"),
            "<mover accent=\"true\"><mi>x</mi><mo stretchy=\"true\">¯</mo></mover>"
        );
    }

    #[test]
    fn delimiters_and_tables() {
        let fence = |c: &str, form: &str| {
            format!("<mo fence=\"true\" form=\"{form}\" stretchy=\"true\">{c}</mo>")
        };
        let (open, close) = (fence("(", "prefix"), fence(")", "postfix"));
        assert_eq!(
            mathml("\\begin{pmatrix} 1 & 2 \\\\ 3 & 4 \\end{pmatrix}"),
            format!(
                "<mrow>{open}<mtable><mtr><mtd><mn>1</mn></mtd><mtd><mn>2</mn></mtd></mtr>\
                 <mtr><mtd><mn>3</mn></mtd><mtd><mn>4</mn></mtd></mtr></mtable>{close}</mrow>"
            )
        );
        assert_eq!(
            mathml("\\binom{n}{k}"),
            format!(
                "<mrow>{open}<mfrac linethickness=\"0\"><mi>n</mi><mi>k</mi></mfrac>{close}</mrow>"
            )
        );
        assert_eq!(
            mathml("\\begin{aligned} a &= b \\\\ c &= d \\end{aligned}"),
            "<mtable columnalign=\"right left\" displaystyle=\"true\">\
             <mtr><mtd><mi>a</mi></mtd><mtd><mo>=</mo><mi>b</mi></mtd></mtr>\
             <mtr><mtd><mi>c</mi></mtd><mtd><mo>=</mo><mi>d</mi></mtd></mtr></mtable>"
        );
    }

    /// A number in the format of its text is one `mn`, with the scripts
    /// after it on the whole number.
    #[test]
    fn numbers_are_whole() {
        let span = Span::detached();
        let written = |nodes: Vec<Node>| {
            let formula = Formula::row(Row::new(nodes), span);
            inner(formula.mathml(&NumberFormat::COMMA, VectorStyle::BoldUpright, false))
        };
        let number = |digits: &str| Node::number(digits.into(), span);
        let comma = Node::decimal_comma(span);
        assert_eq!(written(vec![number("9.81")]), "<mn>9,81</mn>");
        assert_eq!(
            written(vec![number("9"), comma.clone(), number("81")]),
            "<mn>9,81</mn>"
        );
        let squared = Node::Attach(std::sync::Arc::new(Attach {
            base: Row::new([number("81")]),
            sub: None,
            sup: Some(Row::new([number("2")])),
            primes: 0,
            pre_sub: None,
            pre_sup: None,
            span,
        }));
        assert_eq!(
            written(vec![number("9"), comma, squared]),
            "<msup><mn>9,81</mn><mn>2</mn></msup>"
        );
        assert_eq!(mathml("(9, 81)").matches("<mn>").count(), 2);
    }

    #[test]
    fn an_inline_formula_may_be_in_display_style() {
        let math = formula("x").mathml(&NumberFormat::POINT, VectorStyle::BoldUpright, false);
        assert_eq!(
            math.unwrap().in_display_style().to_xml(),
            format!("<math xmlns=\"{NAMESPACE}\" displaystyle=\"true\"><mi>x</mi></math>")
        );
    }

    /// The spaces at the ends of text are part of what the page shows.
    #[test]
    fn text_keeps_its_spaces() {
        assert_eq!(
            mathml(r"x\text{ if so }y"),
            "<mi>x</mi><mtext>\u{A0}if so\u{A0}</mtext><mi>y</mi>"
        );
        assert_eq!(spaced("  a  b c "), "\u{A0}a \u{A0}b c\u{A0}");
        // Text of nothing but spaces is a space.
        assert_eq!(
            mathml(r"x\text{  }y"),
            "<mi>x</mi><mspace width=\"0.333em\"/><mi>y</mi>"
        );
    }

    /// The LaTeX reader leaves out the centred columns at the end, and layout
    /// centres a column that has no alignment.
    #[test]
    fn columns_past_the_alignments_are_centred() {
        for (columns, align) in [("lc", "left center"), ("rcc", "right center center")] {
            let row = vec!["1"; columns.len()].join(" & ");
            let xml = mathml(&format!(
                "\\begin{{array}}{{{columns}}} {row} \\end{{array}}"
            ));
            assert!(xml.contains(&format!("columnalign=\"{align}\"")), "{xml}");
        }
    }

    /// What a phantom holds is not seen, and reaches no output.
    #[test]
    fn phantoms_hold_nothing() {
        let xml = mathml("a \\phantom{secret} + \\frac{\\phantom{b}}{c}");
        assert_eq!(xml, "<mi>a</mi><mo>+</mo><mfrac><mrow/><mi>c</mi></mfrac>");
    }

    /// A formula of more elements than a reader can use has none.
    #[test]
    fn a_huge_formula_has_no_mathml() {
        let mut row = Row::new([Node::number("1".into(), Span::detached())]);
        for _ in 0..40 {
            let frac = crate::Frac {
                num: row.clone(),
                den: row,
                linear: false,
                span: Span::detached(),
            };
            row = Row::new([Node::Frac(std::sync::Arc::new(frac))]);
        }
        let formula = Formula::row(row, Span::detached());
        assert_eq!(
            formula.mathml(&NumberFormat::POINT, VectorStyle::BoldUpright, true),
            None
        );
        // One long row makes every short row after it as long.
        let long = Row::new((0..1200).map(|_| Node::AlignPoint(Span::detached())));
        let short = Row::new([Node::number("1".into(), Span::detached())]);
        let lines = std::iter::once(long).chain((0..1200).map(|_| short.clone()));
        let span = Span::detached();
        let formula = Formula::new(lines.map(|row| crate::Line {
            row,
            label: None,
            span,
        }));
        assert_eq!(
            formula.mathml(&NumberFormat::POINT, VectorStyle::BoldUpright, true),
            None
        );
        assert_eq!(
            Formula::default().mathml(&NumberFormat::POINT, VectorStyle::BoldUpright, true),
            None
        );
    }

    #[test]
    fn alphabets_compare_plain() {
        assert_eq!(plain("𝑥ℎ𝐅ℝ𝛼2"), "xhFRα2");
        assert_eq!(plain("∑+(→"), "∑+(→");
    }
}
