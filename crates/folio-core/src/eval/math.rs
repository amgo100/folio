//! Native math (SPEC §8.1): evaluating an equation's syntax into a formula
//! of the math tree ([`folio_math`]).
//!
//! An equation's body is split into lines at its top-level `\` line breaks,
//! and a label that ends a line names it (`<eq:suvat>`). Alignment points
//! `&` stay in their line, or in their case of `cases(..)`, and are errors
//! anywhere else. Single letters are variables. A longer name is looked up
//! first in the script's own scopes, so `#let` bindings and the parameters
//! of a closure can be used in equations, and then among the names of math
//! ([`library::math_item`](super::library::math_item)): symbols, operators,
//! `dif`, and functions such as `frac` and `vec`. A name neither knows is an
//! error: a product of variables is written with spaces, `a s`, and text
//! in quotes, `"as"`.
//!
//! Values embedded with `#` become part of the formula: a formula is
//! placed as its row, a number as a number, a string as text. Calling a
//! script's function in an equation passes it each argument as an inline
//! formula, and places what it returns.

use std::sync::Arc;

use ecow::{EcoString, eco_format};
use folio_component::{Name, QualifiedName};
use folio_math::{self as math, Atom, Formula, Line, MathClass, Number, Row, Unit};
use folio_syntax::ast::{self, AstNode, MathTextKind};
use folio_syntax::{Span, SubRange, SyntaxKind};

use super::MAX_NESTING;
use super::content::{Content, Node};
use super::error::{EvalError, EvalResult, Stop, bail};
use super::library::{MathFunc, MathItem, math_item};
use super::ops::{a_type, short_repr};
use super::value::{Arg, Args, Value};
use super::vm::{Vm, nesting_exceeded};

mod function;

/// The bytes a node of the math tree counts against the memory limit: at
/// least what a node and its share of the row that holds it take.
const NODE: u64 = 64;

/// The most nodes a formula may hold, counting a part as often as it
/// occurs (SPEC §4.4), as [`Row::size`] counts them.
///
/// A formula placed in another is shared, not copied, so a script that
/// places a formula twice in each of its steps doubles the formula's tree
/// at little cost. Text collection and layout walk the whole tree, at
/// about a microsecond a node, so the limit keeps one formula's layout
/// within a tenth of a second. A page of display maths holds a few hundred
/// nodes.
pub(crate) const MAX_FORMULA_NODES: u64 = 100_000;

/// Where a math expression stands, which decides whether it may hold an
/// alignment point.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
enum Level {
    /// The top level of a line of the formula.
    Line,
    /// The top level of a case of `cases(..)`.
    Case,
    /// Anywhere else.
    Nested,
}

impl Vm<'_> {
    /// Evaluates an equation's body into a formula of one line per part
    /// between top-level line breaks.
    pub(super) fn formula(&mut self, body: ast::Math<'_>, span: Span) -> EvalResult<Formula> {
        // An equation in code in another equation is a formula of its own:
        // it nests only as deeply as it is placed, which `row_of` checks.
        let outer = std::mem::replace(&mut self.math_depth, 0);
        let formula = self.formula_rows(body, span);
        self.math_depth = outer;
        formula
    }

    fn formula_rows(&mut self, body: ast::Math<'_>, span: Span) -> EvalResult<Formula> {
        let mut lines = Vec::new();
        let mut nodes = Vec::new();
        let mut label: Option<math::Label> = None;
        let mut start: Option<Span> = None;
        let exprs: Vec<ast::Expr<'_>> = body.exprs().collect();
        let pieces = Piece::pieces(&exprs);
        for (k, &expr) in exprs.iter().enumerate() {
            match expr {
                ast::Expr::Space(_) => continue,
                ast::Expr::Linebreak(linebreak) => {
                    if nodes.is_empty()
                        && let Some(label) = &label
                    {
                        return Err(label_alone(label.span).into());
                    }
                    let row = self.row_of(std::mem::take(&mut nodes), linebreak.span())?;
                    lines.push(Line {
                        row,
                        label: label.take(),
                        span: start.take().unwrap_or(linebreak.span()),
                    });
                    continue;
                }
                ast::Expr::Label(new) => {
                    // The lexer makes a label only where it ends a line, so
                    // a second one cannot follow the first.
                    label = Some(math::Label {
                        name: new.get().into(),
                        span: new.span(),
                    });
                    start.get_or_insert(new.span());
                    continue;
                }
                _ => {}
            }
            if let Some(label) = &label {
                return Err(label_not_at_end(label.span).into());
            }
            start.get_or_insert(expr.span());
            if decimal_comma_at(&pieces, k) {
                self.step(expr.span())?;
                nodes.push(math::Node::decimal_comma(expr.span()));
                continue;
            }
            let before = nodes.len();
            self.math_expr(expr, Level::Line, &mut nodes)?;
            fold_pre_scripts(&mut nodes, before);
        }
        if nodes.is_empty()
            && let Some(label) = &label
        {
            return Err(label_alone(label.span).into());
        }
        if !nodes.is_empty() || label.is_some() {
            let row = self.row_of(nodes, span)?;
            lines.push(Line {
                row,
                label,
                span: start.unwrap_or(span),
            });
        }
        let formula = Formula::new(lines);
        if formula_size(&formula) > MAX_FORMULA_NODES {
            return Err(too_large(span).into());
        }
        Ok(formula)
    }

    /// Reads a LaTeX equation's body into a formula (SPEC §8.1). Its nodes
    /// have the span of the body, and its errors point at the part of the
    /// body they are about.
    pub(super) fn tex_formula(
        &mut self,
        eq: ast::TexEquation<'_>,
        span: Span,
    ) -> EvalResult<Formula> {
        if eq.mode() != "tex" {
            // The lexer reports an unknown mode.
            return Err(Stop::Reported);
        }
        let Some(body) = eq
            .to_untyped()
            .children()
            .find(|node| node.kind() == SyntaxKind::TexText)
        else {
            return Ok(Formula::default());
        };
        let text = body.leaf_text();
        let formula = math::tex::parse(text, body.span(), MAX_NESTING).map_err(|error| {
            let message = if error.too_deep {
                eco_format!("math is nested more than {MAX_NESTING} deep")
            } else {
                error.message
            };
            let mut eval_error = EvalError::new(body.span(), message)
                .with_sub_range(tex_sub_range(text, error.range));
            if !error.too_deep {
                eval_error = eval_error.with_code(error.code);
            }
            for hint in error.hints {
                eval_error = eval_error.with_hint(hint);
            }
            Stop::from(eval_error)
        })?;
        if formula.depth() > MAX_NESTING {
            return Err(nesting_exceeded(body.span(), "math is").into());
        }
        let size = formula_size(&formula);
        if size > MAX_FORMULA_NODES {
            return Err(too_large(body.span()).into());
        }
        self.alloc(size.saturating_mul(NODE), span)?;
        Ok(formula)
    }

    /// An inline or display `math` element holding a formula.
    pub(super) fn math_content(
        &mut self,
        formula: Formula,
        block: bool,
        span: Span,
    ) -> EvalResult<Content> {
        // Only the lines of a display are numbered and referred to
        // (D-700-1).
        if !block && let Some(label) = formula.labels().next() {
            return Err(inline_formula_label(label.span).into());
        }
        // A `script-number` element for each number a script placed, in
        // order, which the variant's styles reach and Select applies to
        // the formula (D-660-1).
        let mut numbers = Content::new();
        for script in formula.scripts() {
            // Select pairs the numbers with their elements by index, so
            // each has one; a literal is always a number's.
            let text = match Number::parse(&script.value) {
                Ok(number) => crate::locale::number_text(&number, &folio_math::NumberFormat::POINT),
                Err(_) => script.value.clone(),
            };
            self.alloc((script.value.len() + text.len()) as u64, script.span)?;
            let body = Content::node(Node::Text {
                text,
                span: script.span,
            });
            let element = self.builtin(
                super::content::SCRIPT_NUMBER,
                [
                    ("value", Value::Str(script.value.clone())),
                    ("body", Value::Content(body)),
                ],
                script.span,
            )?;
            numbers.extend(element);
        }
        let content = if numbers.is_empty() {
            self.builtin("math", [("block", Value::Bool(block))], span)?
        } else {
            self.builtin(
                "math",
                [
                    ("block", Value::Bool(block)),
                    ("numbers", Value::Content(numbers)),
                ],
                span,
            )?
        };
        let Some(element) = content.as_element() else {
            return Ok(content);
        };
        let mut element = element.clone();
        element.fields.insert("tree".into(), Value::Math(formula));
        Ok(Content::node(Node::Element(element)))
    }

    /// A row of nodes, which may nest at most [`MAX_NESTING`] deep and hold
    /// at most [`MAX_FORMULA_NODES`] nodes.
    fn row_of(&mut self, nodes: Vec<math::Node>, span: Span) -> EvalResult<Row> {
        self.alloc(nodes.len() as u64 * NODE, span)?;
        let row = Row::new(nodes);
        if row.depth() > MAX_NESTING {
            return Err(nesting_exceeded(span, "math is").into());
        }
        if row.size() > MAX_FORMULA_NODES {
            return Err(too_large(span).into());
        }
        Ok(row)
    }

    /// Evaluates one math expression into a row.
    ///
    /// The row is checked against [`MAX_NESTING`] before its expression is
    /// evaluated: a chain such as `1/1/…/x` nests as deeply as it is long,
    /// and a check on the way back up would come after the stack ran out.
    /// The line that holds the rows is one level more, so this fails just
    /// where [`Vm::row_of`]'s check of the line would.
    fn math_row(&mut self, expr: ast::Expr<'_>, level: Level) -> EvalResult<Row> {
        if self.math_depth + 1 >= MAX_NESTING {
            return Err(nesting_exceeded(expr.span(), "math is").into());
        }
        self.math_depth += 1;
        let row = self.nest(|vm| {
            let mut nodes = Vec::new();
            vm.math_expr(expr, level, &mut nodes)?;
            vm.row_of(nodes, expr.span())
        });
        self.math_depth -= 1;
        row
    }

    /// Evaluates one math expression, appending its nodes to `out`.
    fn math_expr(
        &mut self,
        expr: ast::Expr<'_>,
        level: Level,
        out: &mut Vec<math::Node>,
    ) -> EvalResult<()> {
        let span = expr.span();
        self.step(span)?;
        match expr {
            ast::Expr::Space(_) => {}
            // A group: what parentheses held, or a base and its arguments.
            ast::Expr::Math(group) => {
                let children: Vec<ast::Expr<'_>> = group.exprs().collect();
                let pieces = Piece::pieces(&children);
                for (k, &child) in children.iter().enumerate() {
                    if decimal_comma_at(&pieces, k) {
                        self.step(child.span())?;
                        out.push(math::Node::decimal_comma(child.span()));
                        continue;
                    }
                    let before = out.len();
                    self.nest(|vm| vm.math_expr(child, level, out))?;
                    fold_pre_scripts(out, before);
                }
            }
            ast::Expr::MathText(text) => out.push(match text.get() {
                MathTextKind::Number(number) => math::Node::Number(Atom {
                    text: number.clone(),
                    class: MathClass::Normal,
                    span,
                }),
                MathTextKind::Grapheme(grapheme) => math::Node::grapheme(grapheme.clone(), span),
            }),
            ast::Expr::MathIdent(ident) => self.math_name(ident.get(), level, span, out)?,
            ast::Expr::MathFieldAccess(access) => {
                let name = access.to_untyped().full_text();
                match folio_math::symbol(&name) {
                    Some(c) => out.push(math::Node::symbol(c, span)),
                    None if matches!(math_item(&name, true), Some(MathItem::Func(_))) => {
                        return Err(not_called(&name, span).into());
                    }
                    None => return Err(unknown_symbol(&name, span).into()),
                }
            }
            ast::Expr::MathShorthand(shorthand) => {
                out.push(math::Node::symbol(shorthand.get(), span))
            }
            ast::Expr::Escape(escape) => out.push(math::Node::grapheme(escape.get().into(), span)),
            ast::Expr::Str(text) => out.push(math::Node::Text(Atom {
                text: text.get(),
                class: MathClass::Normal,
                span,
            })),
            ast::Expr::MathPrimes(primes) => {
                out.push(math::Node::symbol_text(primes_text(primes.count()), span));
            }
            ast::Expr::MathAlignPoint(_) => {
                if level == Level::Nested {
                    return Err(misplaced_align_point(span)
                        .with_hint("`&` aligns the lines of an equation, or the parts of a case")
                        .into());
                }
                out.push(math::Node::AlignPoint(span));
            }
            ast::Expr::Linebreak(_) => {
                return Err(misplaced(
                    span,
                    "a line break can only be at the top level of an equation",
                )
                .with_hint("cases are separated by commas: `cases(a, b)`")
                .into());
            }
            ast::Expr::Label(label) => return Err(label_not_at_end(label.span()).into()),
            ast::Expr::MathDelimited(delimited) => {
                let body = self.math_row(ast::Expr::Math(delimited.body()), Level::Nested)?;
                out.push(math::Node::Delimited(Arc::new(math::Delimited {
                    open: delimiter(delimited.open()),
                    body,
                    close: delimiter(delimited.close()),
                    span,
                })));
            }
            ast::Expr::MathAttach(attach) => {
                // An empty text is an empty base, whose scripts are the
                // pre-scripts of what follows: `""_92^235 "U"` (D-352-1).
                let base = match attach.base() {
                    ast::Expr::Str(text) if text.get().is_empty() => Row::default(),
                    base => self.math_row(base, Level::Nested)?,
                };
                let sub = match attach.bottom() {
                    Some(sub) => Some(self.math_row(sub, Level::Nested)?),
                    None => None,
                };
                let sup = match attach.top() {
                    Some(sup) => Some(self.math_row(sup, Level::Nested)?),
                    None => None,
                };
                let primes = attach.primes().map_or(0, |p| p.count());
                out.push(math::Node::attach(base, sub, sup, primes, span));
            }
            ast::Expr::MathFrac(frac) => {
                let num = self.math_row(frac.num(), Level::Nested)?;
                let den = self.math_row(frac.denom(), Level::Nested)?;
                out.push(math::Node::Frac(Arc::new(math::Frac { num, den, span })));
            }
            ast::Expr::MathRoot(root) => {
                let index = match root.index() {
                    Some(index) => Some(self.row_of(
                        vec![math::Node::Number(Atom {
                            text: eco_format!("{index}"),
                            class: MathClass::Normal,
                            span,
                        })],
                        span,
                    )?),
                    None => None,
                };
                let radicand = self.math_row(root.radicand(), Level::Nested)?;
                out.push(math::Node::Root(Arc::new(math::Root {
                    index,
                    radicand,
                    span,
                })));
            }
            ast::Expr::MathCall(call) => self.math_call(call, level, out)?,
            // Code embedded with `#`.
            _ => {
                let value = self.expr(expr)?;
                // A float literal keeps its spelling, as the argument of
                // `num` does: `#3.00e8`. One that is out of range says so.
                if let Value::Float(_) = value
                    && let Some(spelling) = float_spelling(expr)
                {
                    let number = Number::parse(&spelling)
                        .map_err(|message| EvalError::new(span, message))?;
                    script_number(&number, span, out);
                    return Ok(());
                }
                self.place_in_math(value, level, span, out)?;
            }
        }
        Ok(())
    }

    /// A name in an equation: a binding of the script, or a name of math.
    fn math_name(
        &mut self,
        name: &EcoString,
        level: Level,
        span: Span,
        out: &mut Vec<math::Node>,
    ) -> EvalResult<()> {
        if let Some(value) = self.math_binding(name)? {
            return self.place_in_math(value, level, span, out);
        }
        match math_item(name, false) {
            Some(MathItem::Symbol(c)) => out.push(math::Node::symbol(c, span)),
            Some(MathItem::Operator { limits }) => out.push(math::Node::Operator(math::Operator {
                name: name.clone(),
                limits,
                span,
            })),
            Some(MathItem::Differential) => out.push(math::Node::Differential(span)),
            Some(MathItem::Dots) => out.push(math::Node::dots(span)),
            Some(MathItem::Func(_)) => return Err(not_called(name, span).into()),
            None => return Err(unknown_name(name, span).into()),
        }
        Ok(())
    }

    /// A call in an equation: of a script's function, of a function of
    /// math, or of something that is not a function, which is set before
    /// its arguments in parentheses, as `f(x)` is.
    fn math_call(
        &mut self,
        call: ast::MathCall<'_>,
        level: Level,
        out: &mut Vec<math::Node>,
    ) -> EvalResult<()> {
        let span = call.span();
        let callee = call.callee();
        let name: EcoString = match callee {
            ast::MathAccess::MathIdent(ident) => ident.get().clone(),
            ast::MathAccess::MathFieldAccess(access) => access.to_untyped().full_text(),
        };
        if let ast::MathAccess::MathIdent(_) = callee
            && let Some(value) = self.math_binding(&name)?
        {
            if let Value::Func(func) = value {
                let args = self.math_func_args(call.args(), false)?;
                let result = self.call(func, args, span)?;
                return self.place_in_math(result, level, span, out);
            }
            self.place_in_math(value, level, callee.span(), out)?;
            return self.call_as_group(call.args(), out);
        }
        match math_item(&name, true) {
            Some(MathItem::Func(func)) => {
                let node = self.math_func(func, &name, call.args(), span)?;
                out.push(node);
                Ok(())
            }
            Some(_) => {
                match callee {
                    ast::MathAccess::MathIdent(ident) => {
                        self.math_name(ident.get(), Level::Nested, ident.span(), out)?
                    }
                    ast::MathAccess::MathFieldAccess(access) => {
                        self.math_expr(ast::Expr::MathFieldAccess(access), Level::Nested, out)?
                    }
                }
                self.call_as_group(call.args(), out)
            }
            None if self.component_math_call(&name, call, out)? => Ok(()),
            None => match callee {
                ast::MathAccess::MathIdent(_) => Err(unknown_name(&name, callee.span()).into()),
                ast::MathAccess::MathFieldAccess(_) => {
                    Err(unknown_symbol(&name, callee.span()).into())
                }
            },
        }
    }

    /// The arguments of a call that is not a function's, set as they were
    /// written: in parentheses, separated by commas and semicolons. Named
    /// arguments are errors.
    fn call_as_group(
        &mut self,
        args: ast::MathArgs<'_>,
        out: &mut Vec<math::Node>,
    ) -> EvalResult<()> {
        let mut body = Vec::new();
        let items: Vec<ast::MathArgItem<'_>> = args.content_items().collect();
        // `sin(0,5)` is `sin` of the number 0,5 where that is one.
        let pieces: Vec<Piece> = items
            .iter()
            .map(|item| match item {
                ast::MathArgItem::Arg(ast::Arg::Pos(expr)) => Piece::of(*expr),
                ast::MathArgItem::Comma(..) => Piece::Comma,
                _ => Piece::Other,
            })
            .collect();
        for (k, item) in items.into_iter().enumerate() {
            match item {
                ast::MathArgItem::Comma(_, node) if decimal_comma_at(&pieces, k) => {
                    self.step(node.span())?;
                    body.push(math::Node::decimal_comma(node.span()));
                }
                ast::MathArgItem::Arg(ast::Arg::Pos(expr)) => {
                    self.math_expr(expr, Level::Nested, &mut body)?
                }
                ast::MathArgItem::Arg(arg) => {
                    return Err(arguments(
                        arg.span(),
                        "only a function can take named or spread arguments",
                    )
                    .into());
                }
                ast::MathArgItem::Comma(c, node) | ast::MathArgItem::Semicolon(c, node) => {
                    body.push(math::Node::symbol(c, node.span()))
                }
                ast::MathArgItem::Space(_)
                | ast::MathArgItem::LeftParen(..)
                | ast::MathArgItem::RightParen(..) => {}
            }
        }
        let span = args.span();
        let body = self.row_of(body, span)?;
        out.push(math::Node::Delimited(Arc::new(math::Delimited {
            open: Some('('),
            body,
            close: Some(')'),
            span,
        })));
        Ok(())
    }

    /// The arguments of a script's function called in an equation: each
    /// positional or named argument an inline formula, unless it is a
    /// string or code embedded with `#`, which keep their values. With
    /// `values`, in an argument of a quantity, numbers and bound names are
    /// values too ([`value_in_math`](Self::value_in_math)).
    fn math_func_args(&mut self, args: ast::MathArgs<'_>, values: bool) -> EvalResult<Args> {
        let mut items = Vec::new();
        for item in args.arg_items() {
            if item.ends_in_semicolon {
                bail!(
                    item.arg.span(),
                    "a semicolon separates the rows of `mat(..)`, not the arguments of a function"
                );
            }
            let (name, expr) = match item.arg {
                ast::Arg::Pos(expr) => (None, expr),
                ast::Arg::Named(named) => (Some(named.name().get().clone()), named.expr()),
                ast::Arg::Spread(spread) => {
                    bail!(spread.span(), "arguments cannot be spread in an equation")
                }
            };
            let span = expr.span();
            let value = match values {
                true => match self.value_in_math(expr)? {
                    Some(value) => value,
                    None => self.math_arg_value(expr)?,
                },
                false => self.math_arg_value(expr)?,
            };
            let spelling = match value {
                Value::Float(_) => math_spelling(expr),
                _ => None,
            };
            items.push(Arg {
                span,
                name,
                scope: None,
                value,
                spelling,
            });
        }
        Ok(Args::new(args.span(), items.into_iter().collect()))
    }

    /// The value of an argument in an equation.
    fn math_arg_value(&mut self, expr: ast::Expr<'_>) -> EvalResult<Value> {
        if let ast::Expr::Str(text) = expr {
            return Ok(Value::Str(text.get()));
        }
        if !is_math(expr) {
            return self.expr(expr);
        }
        let span = expr.span();
        let row = self.math_row(expr, Level::Nested)?;
        let content = self.math_content(Formula::row(row, span), false, span)?;
        Ok(Value::Content(content))
    }

    /// Builds the node a function of math makes.
    fn math_func(
        &mut self,
        func: MathFunc,
        name: &str,
        args: ast::MathArgs<'_>,
        span: Span,
    ) -> EvalResult<math::Node> {
        let mut pos: Vec<(ast::Expr<'_>, bool)> = Vec::new();
        let mut delim: Option<(ast::Expr<'_>, Span)> = None;
        let mut pm: Option<ast::Expr<'_>> = None;
        let mut digits: Option<ast::Expr<'_>> = None;
        let mut flags: Vec<(&'static str, ast::Expr<'_>)> = Vec::new();
        let flag_names: &[&'static str] = match func {
            MathFunc::Cancel => &["inverted", "cross"],
            MathFunc::Op => &["limits"],
            _ => &[],
        };
        let mut mass: Option<(ast::Expr<'_>, Span)> = None;
        let mut atomic: Option<(ast::Expr<'_>, Span)> = None;
        let numeric = matches!(func, MathFunc::Quantity | MathFunc::Num);
        let mut show: Option<ast::Expr<'_>> = None;
        for item in args.arg_items() {
            match item.arg {
                ast::Arg::Pos(expr) => pos.push((expr, item.ends_in_semicolon)),
                ast::Arg::Named(named)
                    if func == MathFunc::Matrix && named.name().get() == "delim" =>
                {
                    delim = Some((named.expr(), named.span()));
                }
                ast::Arg::Named(named) if numeric && named.name().get() == "pm" => {
                    pm = Some(named.expr());
                }
                ast::Arg::Named(named)
                    if (numeric || func == MathFunc::Constant)
                        && named.name().get() == "digits" =>
                {
                    digits = Some(named.expr());
                }
                ast::Arg::Named(named)
                    if func == MathFunc::Constant && named.name().get() == "show" =>
                {
                    show = Some(named.expr());
                }
                ast::Arg::Named(named)
                    if let Some(&flag) = flag_names.iter().find(|&&n| n == named.name().get()) =>
                {
                    flags.push((flag, named.expr()));
                }
                ast::Arg::Named(named)
                    if func == MathFunc::Nuclide && named.name().get() == "a" =>
                {
                    mass = Some((named.expr(), named.span()));
                }
                ast::Arg::Named(named)
                    if func == MathFunc::Nuclide && named.name().get() == "z" =>
                {
                    atomic = Some((named.expr(), named.span()));
                }
                // A duplicate argument, which the parser has reported.
                ast::Arg::Named(named) if named.name().get().is_empty() => {
                    return Err(Stop::Reported);
                }
                ast::Arg::Named(named) => {
                    return Err(arguments(
                        named.span(),
                        eco_format!("`{name}` has no argument `{}`", named.name().get()),
                    )
                    .into());
                }
                ast::Arg::Spread(spread) => {
                    return Err(arguments(
                        spread.span(),
                        "arguments cannot be spread in an equation",
                    )
                    .into());
                }
            }
        }
        if func != MathFunc::Matrix
            && let Some(&(expr, _)) = pos.iter().find(|(_, semicolon)| *semicolon)
        {
            return Err(arguments(
                expr.span(),
                eco_format!(
                    "a semicolon separates the rows of `mat(..)`, not the arguments of `{name}`"
                ),
            )
            .into());
        }
        let exprs: Vec<ast::Expr<'_>> = pos.iter().map(|&(expr, _)| expr).collect();
        Ok(match func {
            MathFunc::Quantity | MathFunc::Unit | MathFunc::Num => {
                let (value, unit) = match (func, exprs.as_slice()) {
                    (MathFunc::Quantity, &[value, unit]) => (Some(value), Some(unit)),
                    (MathFunc::Unit, &[unit]) => (None, Some(unit)),
                    (MathFunc::Num, &[value]) => (Some(value), None),
                    (MathFunc::Quantity, _) => {
                        return Err(arity(name, span, "a value and a unit").into());
                    }
                    (MathFunc::Unit, _) => return Err(arity(name, span, "a unit").into()),
                    _ => return Err(arity(name, span, "a value").into()),
                };
                let value = match value {
                    Some(expr) => Some((self.math_number(expr)?, expr.span())),
                    None => None,
                };
                let pm = match pm {
                    Some(expr) => Some((self.math_number(expr)?, expr.span())),
                    None => None,
                };
                let unit = match unit {
                    Some(expr) => match self.value_in_math(expr)? {
                        Some(value) => Some(Spanned::of(value, expr)),
                        None => {
                            return Err(EvalError::new(expr.span(), "expected a unit")
                                .with_hint("a unit is written in quotes: `\"m s^-2\"`")
                                .into());
                        }
                    },
                    None => None,
                };
                let digits = match digits {
                    Some(expr) => match self.value_in_math(expr)? {
                        Some(value) => Some((value, expr.span())),
                        None => bail!(expr.span(), "expected an integer"),
                    },
                    None => None,
                };
                let registry = crate::units::registry(self.db, self.project);
                math::Node::Quantity(Arc::new(quantity(value, pm, unit, digits, registry, span)?))
            }
            MathFunc::Constant => {
                let &[name_expr] = exprs.as_slice() else {
                    return Err(arity(name, span, "the constant's name").into());
                };
                let Some(value) = self.value_in_math(name_expr)? else {
                    bail!(name_expr.span(), "expected a constant's name");
                };
                let show = match show {
                    Some(expr) => match self.value_in_math(expr)? {
                        Some(value) => ConstantShow::read(&value, expr.span())?,
                        None => bail!(expr.span(), "expected \"value\", \"symbol\" or \"both\""),
                    },
                    None => ConstantShow::Value,
                };
                let digits = match digits {
                    Some(expr) => match self.value_in_math(expr)? {
                        Some(value) => Some((value, expr.span())),
                        None => bail!(expr.span(), "expected an integer"),
                    },
                    None => None,
                };
                let registry = crate::units::registry(self.db, self.project);
                math::Node::Quantity(Arc::new(constant(
                    Spanned::of(value, name_expr),
                    show,
                    digits,
                    registry,
                    span,
                )?))
            }
            MathFunc::Nuclide => {
                let (symbol, mass_pos, atomic_pos) = match exprs.as_slice() {
                    [symbol] => (*symbol, None, None),
                    [symbol, a] => (*symbol, Some(*a), None),
                    [symbol, a, z] => (*symbol, Some(*a), Some(*z)),
                    _ => {
                        return Err(arity(
                            name,
                            span,
                            "a symbol, and a mass number and an atomic number",
                        )
                        .into());
                    }
                };
                for (pos, named, what) in [
                    (mass_pos, mass, "mass number `a`"),
                    (atomic_pos, atomic, "atomic number `z`"),
                ] {
                    if let (Some(_), Some((_, at))) = (pos, named) {
                        bail!(at, "the {what} is given twice");
                    }
                }
                let mass = mass_pos.or(mass.map(|(expr, _)| expr));
                let atomic = atomic_pos.or(atomic.map(|(expr, _)| expr));
                self.nuclide(symbol, mass, atomic, span)?
            }
            MathFunc::Frac => {
                let [num, den] =
                    self.math_args::<2>(name, &exprs, span, "a numerator and a denominator")?;
                math::Node::Frac(Arc::new(math::Frac { num, den, span }))
            }
            MathFunc::Binom => {
                let [upper, lower] =
                    self.math_args::<2>(name, &exprs, span, "an upper and a lower row")?;
                math::Node::Binom(Arc::new(math::Binom { upper, lower, span }))
            }
            MathFunc::Cancel => {
                let [body] = self.math_args::<1>(name, &exprs, span, "a body")?;
                let (mut inverted, mut cross) = (false, false);
                for (flag, expr) in flags {
                    let value = self.math_flag(expr)?;
                    match flag {
                        "inverted" => inverted = value,
                        _ => cross = value,
                    }
                }
                let stroke = match (cross, inverted) {
                    (true, _) => math::CancelStroke::Cross,
                    (false, true) => math::CancelStroke::Down,
                    (false, false) => math::CancelStroke::Up,
                };
                math::Node::Cancel(Arc::new(math::Cancel { body, stroke, span }))
            }
            MathFunc::Mid => {
                let [body] = self.math_args::<1>(name, &exprs, span, "a delimiter")?;
                match body.nodes() {
                    [math::Node::Symbol(atom)]
                        if atom.text.chars().count() == 1
                            && atom.text.chars().all(math::is_delimiter) =>
                    {
                        math::Node::Middle(Atom {
                            text: atom.text.clone(),
                            class: MathClass::Fence,
                            span,
                        })
                    }
                    _ => {
                        return Err(arguments(span, "`mid` takes one delimiter")
                            .with_hint("as in `{x mid(|) x > 0}`")
                            .into());
                    }
                }
            }
            MathFunc::Limits => {
                let [body] = self.math_args::<1>(name, &exprs, span, "a body")?;
                math::Node::Limits(Arc::new(math::Limits { body, span }))
            }
            MathFunc::Lr => {
                let [body] =
                    self.math_args::<1>(name, &exprs, span, "a body between delimiters")?;
                lr(body, span)?
            }
            MathFunc::Op => {
                let &[expr] = exprs.as_slice() else {
                    return Err(arity(name, span, "the operator's name").into());
                };
                let value = self.math_arg_value(expr)?;
                let Value::Str(text) = value else {
                    return Err(
                        arguments(expr.span(), "expected the operator's name in quotes")
                            .with_hint("as in `op(\"argmax\")`")
                            .into(),
                    );
                };
                if text.is_empty() || !text.chars().all(char::is_alphabetic) {
                    return Err(
                        arguments(expr.span(), "an operator's name is made of letters").into(),
                    );
                }
                let mut limits = false;
                for (_, expr) in flags {
                    limits = self.math_flag(expr)?;
                }
                math::Node::Operator(math::Operator {
                    name: text,
                    limits,
                    span,
                })
            }
            MathFunc::Sqrt => {
                let [radicand] = self.math_args::<1>(name, &exprs, span, "a radicand")?;
                math::Node::Root(Arc::new(math::Root {
                    index: None,
                    radicand,
                    span,
                }))
            }
            MathFunc::Root => {
                let [index, radicand] =
                    self.math_args::<2>(name, &exprs, span, "an index and a radicand")?;
                math::Node::Root(Arc::new(math::Root {
                    index: Some(index),
                    radicand,
                    span,
                }))
            }
            MathFunc::Vector | MathFunc::UnitVector => {
                if exprs.len() != 1 {
                    return Err(arity(name, span, "the vector's symbol")
                        .with_hint("a column vector is a matrix: `mat(1; 2; 3)`")
                        .into());
                }
                let [base] = self.math_args::<1>(name, &exprs, span, "the vector's symbol")?;
                math::Node::Vector(Arc::new(math::Vector {
                    base,
                    unit: func == MathFunc::UnitVector,
                    span,
                }))
            }
            MathFunc::Fence(open, close) => {
                let [body] = self.math_args::<1>(name, &exprs, span, "a body")?;
                math::Node::Delimited(Arc::new(math::Delimited {
                    open: Some(open),
                    body,
                    close: Some(close),
                    span,
                }))
            }
            MathFunc::NamedAccent(accent) => {
                let [base] = self.math_args::<1>(name, &exprs, span, "a base")?;
                math::Node::Accent(Arc::new(math::Accent { base, accent, span }))
            }
            MathFunc::Accent => {
                let [base, accent] =
                    self.math_args::<2>(name, &exprs, span, "a base and an accent")?;
                let accent = combining(&accent).ok_or_else(|| {
                    arguments(exprs[1].span(), "this is not an accent")
                        .with_hint("an accent is one character, as in `accent(x, \"~\")` or `accent(x, arrow.r)`")
                })?;
                math::Node::Accent(Arc::new(math::Accent { base, accent, span }))
            }
            MathFunc::Decoration(kind) => {
                let braces = !matches!(
                    kind,
                    math::DecorationKind::Overline | math::DecorationKind::Underline
                );
                let (body, annotation) = match exprs.as_slice() {
                    [body] => (self.math_row(*body, Level::Nested)?, None),
                    [body, annotation] if braces => (
                        self.math_row(*body, Level::Nested)?,
                        Some(self.math_row(*annotation, Level::Nested)?),
                    ),
                    _ if braces => {
                        return Err(arity(name, span, "a body and an optional annotation").into());
                    }
                    _ => return Err(arity(name, span, "a body").into()),
                };
                math::Node::Decoration(Arc::new(math::Decoration {
                    kind,
                    body,
                    annotation,
                    span,
                }))
            }
            MathFunc::Styled(variant) => {
                let [body] = self.math_args::<1>(name, &exprs, span, "a body")?;
                math::Node::Styled(Arc::new(math::Styled {
                    variant,
                    body,
                    span,
                }))
            }
            MathFunc::Cases => {
                if exprs.is_empty() {
                    return Err(arity(name, span, "at least one case").into());
                }
                let mut cases = Vec::with_capacity(exprs.len());
                for &expr in &exprs {
                    cases.push(self.math_row(expr, Level::Case)?);
                }
                math::Node::Cases(Arc::new(math::Cases { cases, span }))
            }
            MathFunc::Matrix => {
                let (open, close) = match delim {
                    None => (Some('('), Some(')')),
                    Some((expr, span)) => self.matrix_delims(expr, span)?,
                };
                let mut rows: Vec<Vec<Row>> = vec![Vec::new()];
                let mut row_spans = vec![span];
                for (i, &(expr, semicolon)) in pos.iter().enumerate() {
                    let cell = self.math_row(expr, Level::Nested)?;
                    let last = rows.last_mut().expect("there is always a row");
                    if last.is_empty() {
                        *row_spans.last_mut().expect("there is always a row") = expr.span();
                    }
                    last.push(cell);
                    if semicolon && i + 1 < pos.len() {
                        rows.push(Vec::new());
                        row_spans.push(span);
                    }
                }
                if rows.iter().all(Vec::is_empty) {
                    return Err(arity(name, span, "at least one cell").into());
                }
                let width = rows[0].len();
                if let Some(i) = rows.iter().position(|row| row.len() != width) {
                    return Err(arguments(
                        row_spans[i],
                        eco_format!(
                            "this row has {}, but the first has {}",
                            cells(rows[i].len()),
                            cells(width)
                        ),
                    )
                    .with_hint("every row of a matrix has the same number of cells")
                    .into());
                }
                math::Node::Matrix(Arc::new(math::Matrix {
                    rows,
                    open,
                    close,
                    align: Vec::new(),
                    span,
                }))
            }
        })
    }

    /// The value of a named argument that is `#true` or `#false`.
    fn math_flag(&mut self, expr: ast::Expr<'_>) -> EvalResult<bool> {
        match self.math_arg_value(expr)? {
            Value::Bool(value) => Ok(value),
            _ => Err(arguments(expr.span(), "expected `#true` or `#false`")
                .with_hint("in an equation, a boolean is code: `cancel(x, cross: #true)`")
                .into()),
        }
    }

    /// The node of `nuclide(..)` (SPEC §8.1, D-475-1): its symbol, upright,
    /// with the mass number and the atomic number as pre-scripts, as
    /// `""_92^235 "U"` makes it. A particle (`alpha`, `beta`, `n`, `p`,
    /// `e`) has its usual symbol and numbers, which arguments override.
    fn nuclide(
        &mut self,
        symbol: ast::Expr<'_>,
        mass: Option<ast::Expr<'_>>,
        atomic: Option<ast::Expr<'_>>,
        span: Span,
    ) -> EvalResult<math::Node> {
        let value = match self.value_in_math(symbol)? {
            Some(value) => value,
            None => self.math_arg_value(symbol)?,
        };
        let Value::Str(text) = value else {
            return Err(
                EvalError::new(symbol.span(), "expected the symbol in quotes")
                    .with_hint("as in `nuclide(\"U\", 235, 92)` or `nuclide(\"alpha\")`")
                    .into(),
            );
        };
        let (shown, numbers): (EcoString, Option<(i64, i64)>) = match text.as_str() {
            "alpha" => ("α".into(), Some((4, 2))),
            "beta" => ("β".into(), Some((0, -1))),
            "n" => ("n".into(), Some((1, 0))),
            "p" => ("p".into(), Some((1, 1))),
            "e" => ("e".into(), Some((0, -1))),
            _ if !text.is_empty() && text.chars().all(char::is_alphabetic) => (text.clone(), None),
            _ => bail!(symbol.span(), "a nuclide's symbol is made of letters"),
        };
        // A number given as an argument keeps the argument's span; a
        // particle's own number has the call's.
        let mut number =
            |expr: Option<ast::Expr<'_>>, default: Option<i64>, what: &str, min: i64| {
                let Some(expr) = expr else {
                    return Ok(default.map(|n| (n, span)));
                };
                match self.value_in_math(expr)? {
                    Some(Value::Int(n)) if n >= min => Ok(Some((n, expr.span()))),
                    _ => Err(Stop::from(EvalError::new(
                        expr.span(),
                        eco_format!("expected {what}"),
                    ))),
                }
            };
        let mass = number(
            mass,
            numbers.map(|(a, _)| a),
            "a mass number: an integer of 0 or more",
            0,
        )?;
        let atomic = number(
            atomic,
            numbers.map(|(_, z)| z),
            "an atomic number: an integer",
            i64::MIN,
        )?;
        if mass.is_none() {
            return Err(EvalError::new(span, "`nuclide` takes a mass number")
                .with_hint("as in `nuclide(\"C\", 14)`; a particle's numbers are known: `nuclide(\"alpha\")`")
                .into());
        }
        let script = |(n, at): (i64, Span)| {
            let mut nodes = Vec::with_capacity(2);
            if n < 0 {
                nodes.push(math::Node::symbol('−', at));
            }
            nodes.push(math::Node::number(n.unsigned_abs().to_string().into(), at));
            Row::new(nodes)
        };
        // A symbol shown as written keeps the span of its argument.
        let at = if shown == text { symbol.span() } else { span };
        Ok(math::Node::Attach(Arc::new(math::Attach {
            base: Row::new([math::Node::text(shown, at)]),
            sub: None,
            sup: None,
            primes: 0,
            pre_sub: atomic.map(script),
            pre_sup: mass.map(script),
            span,
        })))
    }

    /// The number an argument of `qty` or `num` gives: a decimal literal as
    /// written in the equation (`9.81`, `-0.5`, `6.02e23`), which keeps its
    /// digits, or a value as [`value_in_math`](Self::value_in_math) gives
    /// it.
    fn math_number(&mut self, expr: ast::Expr<'_>) -> EvalResult<Number> {
        let span = expr.span();
        if let Some(text) = literal_text(expr) {
            match Number::parse(&text) {
                Ok(number) => return Ok(number),
                // A literal that is out of range says so: one with too
                // many digits or too large a power of ten.
                Err(message) if looks_like_literal(&text) => {
                    return Err(EvalError::new(span, message).into());
                }
                Err(_) => {}
            }
        }
        // A float literal in code keeps its spelling too: `#3.00e8`.
        if let Some(spelling) = float_spelling(expr) {
            return Number::parse(&spelling)
                .map_err(|message| EvalError::new(span, message).into());
        }
        match self.value_in_math(expr)? {
            Some(value) => number_of(&value, span),
            None => {
                let mut error = EvalError::new(span, "expected a number")
                    .with_hint("write a number such as `9.81` or `6.02e23`, or a value with `#`");
                if let Some(hint) = self.hyphenated_hint(expr) {
                    error = error.with_hint(hint);
                }
                Err(error.into())
            }
        }
    }

    /// A hint for a name with a hyphen that the script binds, written in an
    /// equation, where a hyphen is a minus: `range-of(speed, angle)` is
    /// `range` minus `of(speed, angle)` (#600).
    fn hyphenated_hint(&self, expr: ast::Expr<'_>) -> Option<EcoString> {
        let text = expr.to_untyped().full_text();
        let name = text.split('(').next()?.trim();
        if !name.contains('-') || name.contains(char::is_whitespace) {
            return None;
        }
        let bound =
            matches!(self.math_binding(name), Ok(Some(_))) || self.globals.get(name).is_some();
        bound.then(|| {
            let (first, rest) = name.split_once('-').unwrap_or((name, ""));
            eco_format!(
                "in an equation, `{name}` is `{first}` minus `{rest}`: write `#{text}` to use the \
                 script's `{name}`"
            )
        })
    }

    /// The value of an argument of `qty`, `unit` or `num` in an equation,
    /// as a script sees it: a number as an integer or a float, a name the
    /// script binds as its value, a call of a script's function, whose
    /// arguments are such values too (`range-of(speed, angle)`), a string,
    /// or code embedded with `#`. `None` for other math, which is no value.
    fn value_in_math(&mut self, expr: ast::Expr<'_>) -> EvalResult<Option<Value>> {
        if !is_math(expr) {
            return self.math_arg_value(expr).map(Some);
        }
        if let Some(text) = literal_text(expr)
            && let Ok(number) = Number::parse(&text)
        {
            return Ok(Some(number_value(&number)));
        }
        match expr {
            ast::Expr::MathIdent(ident) => self.math_binding(ident.get()),
            ast::Expr::MathCall(call) => {
                let ast::MathAccess::MathIdent(ident) = call.callee() else {
                    return Ok(None);
                };
                let Some(Value::Func(func)) = self.math_binding(ident.get())? else {
                    return Ok(None);
                };
                let args = self.math_func_args(call.args(), true)?;
                self.call(func, args, call.span()).map(Some)
            }
            _ => Ok(None),
        }
    }

    /// Exactly `N` positional arguments, each as a row.
    fn math_args<const N: usize>(
        &mut self,
        name: &str,
        exprs: &[ast::Expr<'_>],
        span: Span,
        what: &str,
    ) -> EvalResult<[Row; N]> {
        if exprs.len() != N {
            return Err(arity(name, span, what).into());
        }
        let mut rows = Vec::with_capacity(N);
        for &expr in exprs {
            rows.push(self.math_row(expr, Level::Nested)?);
        }
        Ok(rows.try_into().expect("exactly N rows"))
    }

    /// The delimiters `mat(.., delim: "[")` asks for: a string of one
    /// opening delimiter, whose closing one follows, or `none`.
    fn matrix_delims(
        &mut self,
        expr: ast::Expr<'_>,
        span: Span,
    ) -> EvalResult<(Option<char>, Option<char>)> {
        let value = self.math_arg_value(expr)?;
        let pair = match &value {
            Value::None => Some((None, None)),
            Value::Str(text) => {
                let mut chars = text.chars();
                match (chars.next(), chars.next()) {
                    (Some(open), None) => closing(open).map(|close| (Some(open), Some(close))),
                    _ => None,
                }
            }
            _ => None,
        };
        pair.ok_or_else(|| {
            arguments(
                span,
                eco_format!(
                    "expected an opening delimiter or `none`, found {}",
                    match &value {
                        Value::Str(_) => short_repr(&value),
                        other => a_type(other.type_name()).into(),
                    }
                ),
            )
            .with_hint("one of \"(\", \"[\", \"{\", \"|\", \"‖\" or \"⟨\", or `#none`")
            .into()
        })
    }

    /// Places a value in a formula: a formula as its row, content that is
    /// a formula or text, a number, or a string as text. What it places at
    /// `level` may hold alignment points only where `level` allows them.
    fn place_in_math(
        &mut self,
        value: Value,
        level: Level,
        span: Span,
        out: &mut Vec<math::Node>,
    ) -> EvalResult<()> {
        match value {
            Value::None => {}
            Value::Int(n) => script_number(&Number::from_int(n), span, out),
            Value::Float(f) => match Number::from_float(f.get()) {
                Some(number) => script_number(&number, span, out),
                None => float(f.get(), span, out)?,
            },
            Value::Str(text) => out.push(math::Node::text(text, span)),
            Value::Math(formula) => self.splice(&formula, level, span, out)?,
            Value::Content(content) => {
                // Runs of text and spaces become one text each.
                let mut run: Option<(EcoString, Span)> = None;
                for node in content.nodes() {
                    match node {
                        Node::Text { text, span: own } => {
                            // Content shares its texts; the run copies them.
                            self.alloc(text.len() as u64, span)?;
                            let own = if own.is_detached() { span } else { *own };
                            run.get_or_insert_with(|| (EcoString::new(), own))
                                .0
                                .push_str(text);
                            continue;
                        }
                        Node::Space(_) => {
                            if let Some((text, _)) = &mut run {
                                text.push(' ');
                            }
                            continue;
                        }
                        // A date a script showed is the text of its body,
                        // in the document's language, as dates were before
                        // they followed their text's (#716).
                        Node::Element(element)
                            if super::content::script_date(element).is_some() =>
                        {
                            let Some(Value::Content(body)) = element.field("body") else {
                                continue;
                            };
                            let text = body.plain_text();
                            self.alloc(text.len() as u64, span)?;
                            let own = if element.span.is_detached() {
                                span
                            } else {
                                element.span
                            };
                            run.get_or_insert_with(|| (EcoString::new(), own))
                                .0
                                .push_str(&text);
                            continue;
                        }
                        _ => {}
                    }
                    if let Some((text, at)) = run.take() {
                        out.push(math::Node::text(text.trim_end().into(), at));
                    }
                    match node {
                        Node::Element(element)
                            if element.name
                                == QualifiedName::unqualified(
                                    Name::new("math").expect("a valid name"),
                                ) =>
                        {
                            // Markup makes every `math` element with a
                            // tree; scripts cannot call it.
                            if let Some(Value::Math(formula)) = element.field("tree") {
                                self.splice(formula, level, span, out)?
                            }
                        }
                        // A number a script showed is that number here.
                        Node::Element(element)
                            if let Some(number) = super::content::script_number(element) =>
                        {
                            script_number(&number, element.span, out);
                        }
                        _ => {
                            return Err(misplaced(
                                span,
                                "this content cannot be placed in an equation",
                            )
                            .with_hint("an equation can hold formulas, numbers and text in quotes")
                            .into());
                        }
                    }
                }
                if let Some((text, at)) = run {
                    let text = text.trim_end();
                    if !text.is_empty() {
                        out.push(math::Node::text(text.into(), at));
                    }
                }
            }
            other => {
                return Err(misplaced(
                    span,
                    eco_format!(
                        "{} cannot be placed in an equation",
                        a_type(other.type_name())
                    ),
                )
                .into());
            }
        }
        Ok(())
    }

    /// Places a formula's row in another formula, at `level`.
    fn splice(
        &mut self,
        formula: &Formula,
        level: Level,
        span: Span,
        out: &mut Vec<math::Node>,
    ) -> EvalResult<()> {
        if formula.lines().is_empty() {
            return Ok(());
        }
        let Some(row) = formula.as_row() else {
            return Err(misplaced(
                span,
                "a formula of several lines or with a label cannot be placed in another",
            )
            .into());
        };
        if level == Level::Nested
            && row
                .nodes()
                .iter()
                .any(|node| matches!(node, math::Node::AlignPoint(_)))
        {
            return Err(misplaced_align_point(span)
                .with_hint("this formula holds an alignment point `&`")
                .into());
        }
        // The row is shared, not copied, but the stages after evaluation
        // walk every node of it, each time it is placed.
        if row.size() > MAX_FORMULA_NODES {
            return Err(too_large(span).into());
        }
        self.alloc(row.size().saturating_mul(NODE), span)?;
        out.extend(row.nodes().iter().cloned());
        Ok(())
    }
}

/// The number of nodes in a formula's lines ([`Row::size`]).
fn formula_size(formula: &Formula) -> u64 {
    formula
        .lines()
        .iter()
        .fold(0u64, |size, line| size.saturating_add(line.row.size()))
}

/// A formula of more than [`MAX_FORMULA_NODES`] nodes.
fn too_large(span: Span) -> EvalError {
    EvalError::new(
        span,
        eco_format!("a formula holds more than {MAX_FORMULA_NODES} nodes"),
    )
    .with_code("math-too-large")
    .with_hint("a formula placed in another counts as often as it is placed")
}

/// The part of a LaTeX formula an error is about: its range, or, for an
/// empty range at the end of the formula, the character before it.
fn tex_sub_range(text: &str, range: std::ops::Range<usize>) -> Option<SubRange> {
    if range.start < range.end {
        return SubRange::new(range.start, range.end);
    }
    let before = text[..range.start].chars().next_back()?;
    SubRange::new(range.start - before.len_utf8(), range.start)
}

/// A value with the span of the expression it came from, and the text of
/// that expression when it is a string literal written without escapes,
/// so that an error can point into it.
pub(super) struct Spanned {
    value: Value,
    span: Span,
    literal: bool,
}

impl Spanned {
    /// The value of an expression.
    fn of(value: Value, expr: ast::Expr<'_>) -> Self {
        let literal = match (&value, expr) {
            (Value::Str(text), ast::Expr::Str(_)) => {
                expr.to_untyped().leaf_text().len() == text.len() + 2
            }
            _ => false,
        };
        Self {
            value,
            span: expr.span(),
            literal,
        }
    }

    /// A value whose errors point at all of `span`.
    pub(super) fn new(value: Value, span: Span) -> Self {
        Self {
            value,
            span,
            literal: false,
        }
    }
}

/// The text of a math expression that may be a decimal literal, without
/// its spaces: `-9.81`, `6.02e23` (which math reads as a number and a
/// name). `None` for an expression that is not math.
fn literal_text(expr: ast::Expr<'_>) -> Option<String> {
    if !is_math(expr) {
        return None;
    }
    Some(
        expr.to_untyped()
            .full_text()
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect(),
    )
}

/// The spelling of a float literal as an argument in an equation, which a
/// script's function hands on to `qty` or `num` (D-324-1): a decimal
/// literal of math as written (`3.00e8`), or a float literal of code after
/// `#`.
/// A literal that is out of range keeps its spelling, so that `qty` says
/// why it cannot read it.
fn math_spelling(expr: ast::Expr<'_>) -> Option<EcoString> {
    match literal_text(expr) {
        Some(text) => looks_like_literal(&text).then(|| text.into()),
        None => float_spelling(expr),
    }
}

/// The spelling of a float literal of code, with its sign, in as many
/// parentheses as an equation needs to embed a negative one: `#3.00e8`,
/// `#(-1.60e-19)`, `#(-(2.50))`.
fn float_spelling(expr: ast::Expr<'_>) -> Option<EcoString> {
    fn unwrap(mut expr: ast::Expr<'_>) -> ast::Expr<'_> {
        while let ast::Expr::Parenthesized(inner) = expr {
            expr = inner.expr();
        }
        expr
    }
    let expr = unwrap(expr);
    if let ast::Expr::Unary(unary) = expr
        && let ast::Expr::Parenthesized(_) = unary.expr()
    {
        let sign = match unary.op() {
            ast::UnOp::Neg => "-",
            ast::UnOp::Pos => "",
            ast::UnOp::Not => return None,
        };
        let ast::Expr::Float(float) = unwrap(unary.expr()) else {
            return None;
        };
        return Some(eco_format!("{sign}{}", float.to_untyped().leaf_text()));
    }
    super::float_spelling(expr)
}

/// Whether the text of a math expression is shaped like a decimal literal,
/// read or not: `9.81`, `-6.02e23`, `1e99999`.
fn looks_like_literal(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_digit() || "-−+.".contains(c))
        && text
            .chars()
            .all(|c| c.is_ascii_digit() || "-−+.eE".contains(c))
        && text.contains(|c: char| c.is_ascii_digit())
}

/// A number as a script's value: an integer when it is one that fits, a
/// float otherwise.
fn number_value(number: &Number) -> Value {
    let text = number.to_string();
    if number.frac.is_empty()
        && number.exponent.is_none()
        && let Ok(n) = text.parse::<i64>()
    {
        return Value::Int(n);
    }
    Value::Float(folio_component::Scalar::new(
        text.parse::<f64>().unwrap_or(f64::NAN),
    ))
}

/// The number a value gives for `qty` or `num`: an integer, a float, or a
/// string holding a decimal literal, which keeps its digits as written
/// (`"9.80"`).
pub(super) fn number_of(value: &Value, span: Span) -> EvalResult<Number> {
    match value {
        Value::Int(n) => Ok(Number::from_int(*n)),
        Value::Float(f) => Number::from_float(f.get())
            .ok_or_else(|| EvalError::new(span, "a quantity cannot be NaN or infinite").into()),
        Value::Str(text) => Number::parse(text).map_err(|message| {
            EvalError::new(span, message)
                .with_hint("a number in a string is written as in code: `\"9.80\"`, `\"6.02e23\"`")
                .into()
        }),
        other => bail!(
            span,
            "expected a number, found {}",
            a_type(other.type_name())
        ),
    }
}

/// The most significant figures `digits:` can ask for.
const MAX_FIGURES: i64 = 100;

/// Builds what `qty`, `unit` and `num` make, in math and in code: checks
/// the uncertainty, reads the unit, and rounds the value to `digits`
/// significant figures, or, with an uncertainty, the uncertainty to
/// `digits` significant figures and the value to the place of its last.
pub(super) fn quantity(
    value: Option<(Number, Span)>,
    pm: Option<(Number, Span)>,
    unit: Option<Spanned>,
    digits: Option<(Value, Span)>,
    registry: &folio_math::UnitRegistry,
    span: Span,
) -> EvalResult<math::Quantity> {
    if let Some((pm, at)) = &pm
        && pm.negative
    {
        bail!(*at, "an uncertainty cannot be negative");
    }
    let unit = match unit {
        None => None,
        Some(Spanned {
            value: Value::Str(text),
            span: at,
            literal,
        }) => Some(Unit::parse_in(&text, registry).map_err(|error| {
            let mut eval_error = EvalError::new(at, error.message);
            if literal {
                eval_error = eval_error
                    .with_sub_range(SubRange::new(error.range.start + 1, error.range.end + 1));
            }
            if let Some(hint) = error.hint {
                eval_error = eval_error.with_hint(hint);
            }
            Stop::from(eval_error)
        })?),
        Some(Spanned {
            value, span: at, ..
        }) => {
            return Err(EvalError::new(
                at,
                eco_format!("expected a unit, found {}", a_type(value.type_name())),
            )
            .with_hint("a unit is written in quotes: `\"m s^-2\"`")
            .into());
        }
    };
    let figures = match digits {
        None | Some((Value::None, _)) => None,
        Some((Value::Int(n), _)) if (1..=MAX_FIGURES).contains(&n) => Some(n as u32),
        Some((value, at)) => {
            return Err(EvalError::new(
                at,
                match value {
                    Value::Int(n) => eco_format!("{n} is not a number of significant figures"),
                    other => {
                        eco_format!("expected an integer, found {}", a_type(other.type_name()))
                    }
                },
            )
            .with_hint(eco_format!(
                "`digits` is the number of significant figures, from 1 to {MAX_FIGURES}"
            ))
            .into());
        }
    };
    // With an uncertainty, `digits` is its significant figures, and the
    // value is rounded to the place of its last one (D-349-2):
    // `(1.5 ± 0.3) m`, never `(2 ± 0.3) m`.
    let pm = pm.map(|(number, _)| match figures {
        Some(figures) => number.round(figures),
        None => number,
    });
    let value = value.map(|(number, _)| match (figures, &pm) {
        (Some(figures), Some(pm)) => {
            let rounded = number.round_to_place(pm.figure_place(figures));
            // A power of ten the two shared stays shared, though a carry
            // raised the value's: `(10.0 ± 0.5) × 10³`.
            match (number.exponent, pm.exponent) {
                (Some(a), Some(b)) if a == b && rounded.exponent != Some(b) => {
                    rounded.with_exponent(b)
                }
                _ => rounded,
            }
        }
        (Some(figures), None) => number.round(figures),
        (None, _) => number,
    });
    Ok(math::Quantity {
        value,
        pm,
        unit,
        constant: None,
        span,
    })
}

/// What `constant(..)` shows of a named constant.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub(super) enum ConstantShow {
    /// Its value and unit: `9.81 m s⁻²`.
    Value,
    /// Its symbol: `g`.
    Symbol,
    /// Its symbol, then its value and unit: `g = 9.81 m s⁻²`.
    Both,
}

impl ConstantShow {
    /// Reads `show:`, an error at `at` for any other value.
    pub(super) fn read(value: &Value, at: Span) -> EvalResult<Self> {
        match value {
            Value::Str(text) if text == "value" => Ok(Self::Value),
            Value::Str(text) if text == "symbol" => Ok(Self::Symbol),
            Value::Str(text) if text == "both" => Ok(Self::Both),
            _ => Err(EvalError::new(at, "`show` is \"value\", \"symbol\" or \"both\"").into()),
        }
    }
}

/// A named constant of the unit registry as a quantity (D-1560-2):
/// `constant("g")`, its value and unit, its symbol, or both, the value
/// rounded to `digits` significant figures.
pub(super) fn constant(
    name: Spanned,
    show: ConstantShow,
    digits: Option<(Value, Span)>,
    registry: &folio_math::UnitRegistry,
    span: Span,
) -> EvalResult<math::Quantity> {
    let Value::Str(text) = &name.value else {
        return Err(EvalError::new(
            name.span,
            eco_format!(
                "expected a constant's name, found {}",
                a_type(name.value.type_name())
            ),
        )
        .with_hint("a constant's name is written in quotes: `constant(\"g\")`")
        .into());
    };
    let Some(def) = registry.constant(text) else {
        let names: Vec<&str> = registry.constants.iter().map(|c| c.name.as_str()).collect();
        let error = EvalError::new(name.span, eco_format!("there is no constant `{text}`"));
        let error = match crate::project::suggest(text, &names) {
            Some(close) => error.with_hint(eco_format!("did you mean `{close}`?")),
            None if names.is_empty() => error.with_hint(
                "constants come from components: add one that declares them, such as \
                 `physics`, to `[components]` in `folio.toml`",
            ),
            None => error.with_hint(eco_format!(
                "the constants of this project are {}",
                names
                    .iter()
                    .map(|n| eco_format!("`{n}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        };
        return Err(error.into());
    };
    let mut quantity = if show == ConstantShow::Symbol {
        if let Some((_, at)) = digits {
            bail!(
                at,
                "`digits` rounds a value, which `show: \"symbol\"` does not show"
            );
        }
        math::Quantity {
            value: None,
            pm: None,
            unit: None,
            constant: None,
            span,
        }
    } else {
        quantity(
            Some((def.value.clone(), name.span)),
            None,
            None,
            digits,
            registry,
            span,
        )?
    };
    if show != ConstantShow::Symbol {
        quantity.unit = def.unit.clone();
    }
    quantity.constant = Some(Arc::new(math::Constant {
        symbol: def.symbol.clone(),
        subscript: def.subscript.clone(),
        words: def.words.clone(),
        shown: show != ConstantShow::Value,
    }));
    Ok(quantity)
}

/// Whether an expression in an equation is math, rather than a string or
/// code embedded with `#`.
fn is_math(expr: ast::Expr<'_>) -> bool {
    matches!(
        expr,
        ast::Expr::Math(_)
            | ast::Expr::MathText(_)
            | ast::Expr::MathIdent(_)
            | ast::Expr::MathFieldAccess(_)
            | ast::Expr::MathShorthand(_)
            | ast::Expr::MathAlignPoint(_)
            | ast::Expr::MathCall(_)
            | ast::Expr::MathDelimited(_)
            | ast::Expr::MathAttach(_)
            | ast::Expr::MathPrimes(_)
            | ast::Expr::MathFrac(_)
            | ast::Expr::MathRoot(_)
            | ast::Expr::Escape(_)
            | ast::Expr::Linebreak(_)
            | ast::Expr::Space(_)
            | ast::Expr::Label(_)
    )
}

/// What the decimal-comma rule sees of a row's expressions.
#[derive(Copy, Clone, Eq, PartialEq)]
enum Piece {
    /// An integer: `81`.
    Int,
    /// An integer with scripts: `81^2`.
    ScriptedInt,
    /// A comma.
    Comma,
    /// Anything else, a space included.
    Other,
}

impl Piece {
    fn of(expr: ast::Expr<'_>) -> Self {
        let integer = |expr: ast::Expr<'_>| {
            matches!(
                expr,
                ast::Expr::MathText(text) if matches!(
                    text.get(),
                    MathTextKind::Number(n) if n.bytes().all(|b| b.is_ascii_digit())
                )
            )
        };
        match expr {
            ast::Expr::MathText(text) if matches!(text.get(), MathTextKind::Grapheme(g) if g == ",") => {
                Self::Comma
            }
            ast::Expr::MathAttach(attach) if integer(attach.base()) => Self::ScriptedInt,
            other if integer(other) => Self::Int,
            _ => Self::Other,
        }
    }

    fn pieces(exprs: &[ast::Expr<'_>]) -> Vec<Self> {
        exprs.iter().map(|&expr| Self::of(expr)).collect()
    }
}

/// Whether the `k`th of a row's pieces is a comma written between two
/// integers without spaces, `9,81`, which is the decimal marker where the
/// formula's text writes a decimal comma (SPEC §8.1). The integer after it
/// may carry scripts (`9,81^2`). Three or more integers joined so, with
/// scripts or without, are a list: none of the commas of `1,2,3` or
/// `1,2^2,3` is a marker, while `1,5, 2,5` is two numbers.
fn decimal_comma_at(pieces: &[Piece], k: usize) -> bool {
    // Whether the comma at `k` joins two integers; the first may carry
    // scripts where `scripted`.
    let joins = |k: usize, scripted: bool| {
        k >= 1
            && pieces.get(k) == Some(&Piece::Comma)
            && match pieces[k - 1] {
                Piece::Int => true,
                Piece::ScriptedInt => scripted,
                _ => false,
            }
            && matches!(pieces.get(k + 1), Some(Piece::Int | Piece::ScriptedInt))
    };
    joins(k, false) && !(k >= 2 && joins(k - 2, true)) && !joins(k + 2, true)
}

/// A number, with a minus sign before it when it is negative.
fn number(text: &str, span: Span, out: &mut Vec<math::Node>) {
    let digits = match text.strip_prefix('-') {
        Some(digits) => {
            out.push(math::Node::symbol('−', span));
            digits
        }
        None => text,
    };
    out.push(math::Node::Number(Atom {
        text: digits.into(),
        class: MathClass::Normal,
        span,
    }));
}

/// The primes of `f'''`, as the characters that hold them.
fn primes_text(count: usize) -> EcoString {
    match count {
        1 => "′".into(),
        2 => "″".into(),
        3 => "‴".into(),
        4 => "⁗".into(),
        n => "′".repeat(n).into(),
    }
}

/// The character of a delimiter of `(x)`, `[|x|]`.
fn delimiter(expr: ast::Expr<'_>) -> Option<char> {
    match expr {
        ast::Expr::MathShorthand(shorthand) => Some(shorthand.get()),
        other => other.to_untyped().leaf_text().chars().next(),
    }
}

/// The closing delimiter that goes with an opening one.
fn closing(open: char) -> Option<char> {
    Some(match open {
        '(' => ')',
        '[' => ']',
        '{' => '}',
        '|' => '|',
        '‖' => '‖',
        '⟨' => '⟩',
        '⌊' => '⌋',
        '⌈' => '⌉',
        '⟦' => '⟧',
        _ => return None,
    })
}

/// The combining character of an accent given as one character: `~` or
/// `∼` is a combining tilde. A combining mark stays as it is; any other
/// character is no accent.
fn combining(row: &Row) -> Option<char> {
    let [node] = row.nodes() else {
        return None;
    };
    let text = match node {
        math::Node::Symbol(atom) | math::Node::Text(atom) | math::Node::Ident(atom) => &atom.text,
        _ => return None,
    };
    let mut chars = text.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else {
        return None;
    };
    Some(match c {
        '`' => '\u{300}',
        '´' => '\u{301}',
        '^' | 'ˆ' => '\u{302}',
        '~' | '∼' | '˜' => '\u{303}',
        '¯' | '‾' => '\u{304}',
        '˘' => '\u{306}',
        '.' | '⋅' | '˙' => '\u{307}',
        '¨' => '\u{308}',
        '˚' | '∘' => '\u{30A}',
        'ˇ' => '\u{30C}',
        '→' => '\u{20D7}',
        '←' => '\u{20D6}',
        '↔' => '\u{20E1}',
        c if is_combining(c) => c,
        _ => return None,
    })
}

/// A number of cells: `1 cell`, `2 cells`.
fn cells(n: usize) -> EcoString {
    if n == 1 {
        "1 cell".into()
    } else {
        eco_format!("{n} cells")
    }
}

/// The node of `lr(..)`: its body between the delimiters it starts and
/// ends with, which grow with it, or the body itself where it is one body
/// between delimiters already.
fn lr(body: Row, span: Span) -> EvalResult<math::Node> {
    let delimiter = |node: &math::Node| match node {
        math::Node::Symbol(atom)
            if matches!(
                atom.class,
                MathClass::Opening | MathClass::Closing | MathClass::Fence
            ) =>
        {
            let mut chars = atom.text.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) => Some(c),
                _ => None,
            }
        }
        _ => None,
    };
    if let [node @ math::Node::Delimited(_)] = body.nodes() {
        return Ok(node.clone());
    }
    // A pair of brackets at either end, which the body has already paired,
    // gives its outer delimiter: `lr((a)(b))` grows the first `(` and the
    // last `)`.
    let mut nodes: Vec<math::Node> = Vec::with_capacity(body.nodes().len() + 4);
    let count = body.nodes().len();
    for (i, node) in body.nodes().iter().enumerate() {
        match node {
            math::Node::Delimited(delimited) if i == 0 || i + 1 == count => {
                let symbol = |c: Option<char>| c.map(|c| math::Node::symbol(c, delimited.span));
                nodes.extend(symbol(delimited.open));
                nodes.extend(delimited.body.nodes().iter().cloned());
                nodes.extend(symbol(delimited.close));
            }
            node => nodes.push(node.clone()),
        }
    }
    let nodes = nodes.as_slice();
    let open = nodes.first().and_then(delimiter);
    let close = match nodes {
        [_, .., last] => delimiter(last),
        _ => None,
    };
    if open.is_none() && close.is_none() {
        return Err(arguments(span, "`lr` takes a body between delimiters")
            .with_hint("as in `lr([0, 1))` or `lr(\\{ x)`")
            .into());
    }
    let start = usize::from(open.is_some());
    let end = nodes.len() - usize::from(close.is_some());
    Ok(math::Node::Delimited(Arc::new(math::Delimited {
        open,
        body: Row::new(nodes[start..end].iter().cloned()),
        close,
        span,
    })))
}

/// The error of an alignment point where none can stand.
fn misplaced_align_point(span: Span) -> EvalError {
    misplaced(
        span,
        "an alignment point can only be at the top level of a line or a case",
    )
}

/// Makes the scripts of an empty base the pre-scripts of the one node
/// that `out` gained from `before` on, when that node can carry them: a
/// letter, a number, text, an accent, a vector, a body in an alphabet, or
/// one of these with scripts of its own (`""_92^238 "U"^(2+)`; D-352-1).
fn fold_pre_scripts(out: &mut Vec<math::Node>, before: usize) {
    if before == 0 || out.len() != before + 1 {
        return;
    }
    let math::Node::Attach(pre) = &out[before - 1] else {
        return;
    };
    if !pre.is_pre_script() {
        return;
    }
    let base = match &out[before] {
        node if node.is_nucleus() => math::Attach {
            base: Row::new([node.clone()]),
            sub: None,
            sup: None,
            primes: 0,
            pre_sub: None,
            pre_sup: None,
            span: pre.span,
        },
        math::Node::Attach(post)
            if post.pre_sub.is_none()
                && post.pre_sup.is_none()
                && matches!(post.base.nodes(), [node] if node.is_nucleus()) =>
        {
            math::Attach {
                span: pre.span,
                ..math::Attach::clone(post)
            }
        }
        _ => return,
    };
    let attach = math::Attach {
        pre_sub: pre.sub.clone(),
        pre_sup: pre.sup.clone(),
        ..base
    };
    out.truncate(before - 1);
    out.push(math::Node::Attach(Arc::new(attach)));
}

/// A float as it is set: in the shorter of its decimal and scientific
/// forms, plain on a tie (D-324-2), as text sets a computed float, or
/// infinity.
fn float(value: f64, span: Span, out: &mut Vec<math::Node>) -> EvalResult<()> {
    if value.is_nan() {
        return Err(misplaced(span, "NaN cannot be placed in an equation").into());
    }
    match Number::from_float(value) {
        Some(number) => number_nodes(&number, span, out),
        None => {
            if value < 0.0 {
                out.push(math::Node::symbol('−', span));
            }
            out.push(math::Node::symbol('∞', span));
        }
    }
    Ok(())
}

/// A number a script placed in a formula: its nodes ([`number_nodes`]) in
/// a [`math::Node::Script`] with its literal, for which the formula's
/// `math` element holds a `script-number` element (SPEC §4.4, D-660-1).
fn script_number(number: &Number, span: Span, out: &mut Vec<math::Node>) {
    let mut body = Vec::new();
    number_nodes(number, span, &mut body);
    out.push(math::Node::Script(Arc::new(math::ScriptNumber {
        value: eco_format!("{number}"),
        body: Row::new(body),
        span,
    })));
}

/// The nodes of a number in a formula: a minus sign, its mantissa as a
/// literal that layout writes in the text's number format (D-349-1), and
/// `× 10ⁿ` when it has a power of ten.
fn number_nodes(value: &Number, span: Span, out: &mut Vec<math::Node>) {
    if value.negative {
        out.push(math::Node::symbol('−', span));
    }
    let mantissa = match value.frac.is_empty() {
        true => value.int.clone(),
        false => eco_format!("{}.{}", value.int, value.frac),
    };
    number(&mantissa, span, out);
    let Some(exponent) = value.exponent else {
        return;
    };
    out.push(math::Node::symbol('×', span));
    let mut power = Vec::new();
    number(&exponent.to_string(), span, &mut power);
    out.push(math::Node::Attach(Arc::new(math::Attach {
        base: Row::new([math::Node::Number(Atom {
            text: "10".into(),
            class: MathClass::Normal,
            span,
        })]),
        sub: None,
        sup: Some(Row::new(power)),
        primes: 0,
        pre_sub: None,
        pre_sup: None,
        span,
    })));
}

/// Whether a character is a combining mark of the blocks that hold accents.
fn is_combining(c: char) -> bool {
    matches!(c, '\u{300}'..='\u{36F}' | '\u{1AB0}'..='\u{1AFF}' | '\u{1DC0}'..='\u{1DFF}' | '\u{20D0}'..='\u{20FF}' | '\u{FE20}'..='\u{FE2F}')
}

/// The error of a function of math called with the wrong arguments.
fn arity(name: &str, span: Span, what: &str) -> EvalError {
    arguments(span, eco_format!("`{name}` takes {what}"))
}

/// An error in the arguments of a function of math: their number, a named
/// argument it does not have, or a value it cannot take.
fn arguments(span: Span, message: impl Into<EcoString>) -> EvalError {
    EvalError::new(span, message).with_code("math-arguments")
}

/// The error of a label on an inline formula, inside it or after it in
/// markup: only the lines of a display are numbered and referred to
/// (SPEC §8.1, D-700-1).
pub(super) fn inline_formula_label(span: Span) -> EvalError {
    misplaced(span, "a label on an inline formula labels nothing")
        .with_hint(
            "to number the formula and refer to it, make it a display: `$ a <x> $`, or `$:tex a \\label{x} $` with a space before the closing `$`",
        )
        .with_hint("or label an element around it, such as a figure or a paragraph")
}

/// An error of something placed where an equation cannot hold it: an
/// alignment point, a line break or a label off the top level of a line,
/// a label on an inline formula or on a line of nothing else, or a value
/// that is not math.
fn misplaced(span: Span, message: impl Into<EcoString>) -> EvalError {
    EvalError::new(span, message).with_code("math-misplaced")
}

/// The error of a name that is neither bound nor a name of math.
fn unknown_name(name: &str, span: Span) -> EvalError {
    let mut error = EvalError::new(span, eco_format!("unknown name `{name}` in an equation"))
        .with_code("math-unknown-name");
    let letters: Vec<String> = name.chars().map(String::from).collect();
    if name.chars().all(char::is_alphabetic) && letters.len() <= 4 {
        error = error.with_hint(eco_format!(
            "a product of variables is written with spaces: `{}`",
            letters.join(" ")
        ));
    }
    error.with_hint(eco_format!(
        "text in an equation is written in quotes: `\"{name}\"`"
    ))
}

/// The error of a function of math named without its arguments.
fn not_called(name: &str, span: Span) -> EvalError {
    EvalError::new(span, eco_format!("`{name}` is a function"))
        .with_code("math-not-called")
        .with_hint(eco_format!(
            "call it with its arguments in parentheses: `{name}(..)`"
        ))
}

/// The error of a dotted name that is not a symbol.
fn unknown_symbol(name: &str, span: Span) -> EvalError {
    let base = name.split('.').next().unwrap_or(name);
    let error =
        EvalError::new(span, eco_format!("unknown symbol `{name}`")).with_code("math-unknown-name");
    if folio_math::is_symbol_base(base) {
        error.with_hint(eco_format!("`{base}` has no variant with these modifiers"))
    } else {
        error
    }
}

/// The error of a label on a line that holds nothing else, which names
/// nothing: `$<x>$` was more likely meant as comparisons or brackets.
fn label_alone(span: Span) -> EvalError {
    misplaced(
        span,
        "a label names the line it ends, and this line holds nothing else",
    )
    .with_hint("for less-than and greater-than, write spaces: `< x >`")
    .with_hint("for angle brackets, write `angle.l x angle.r`")
}

/// The error of a label that does not end a line.
fn label_not_at_end(span: Span) -> EvalError {
    misplaced(span, "a label in an equation ends a line")
        .with_hint("write it before the line break `\\` or the closing `$`")
}
