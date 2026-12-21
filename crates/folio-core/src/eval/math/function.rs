//! Calls of components' maths functions in an equation (SPEC §3.2, §8.4).
//!
//! A name of math that no script binding and no name of math takes may be
//! a maths function a component in use declares: `units.qty(9.81, "m")`
//! qualified, or `ce(H_2 O)` where exactly one component in use declares
//! `ce` (D-1583-1). Its arguments are read by the kinds of its parameters,
//! the component answers nodes as plain data, and they become a
//! [`math::Node::Call`] with each maths argument's own row in a
//! [`math::Node::CallArg`] where the answer places it. Layout, the reading,
//! speech and the OMML writer treat the call as its body.

use std::collections::HashMap;
use std::sync::Arc;

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{
    MathAlphabet, MathArg, MathArgs, MathFunctionDecl, MathNode, MathOutput, MathParamKind,
    MathSpace, Name, QualifiedName, SpeechPiece, SymbolClass, TextPiece, check_math_output,
};
use folio_math::{self as math, Atom, MathClass, Row};
use folio_syntax::ast::{self, AstNode};
use folio_syntax::{Span, SubRange};

use super::super::content::Content;
use super::super::error::bail;
use super::super::error::{EvalError, EvalResult, Stop};
use super::super::generate::plain;
use super::super::library::spelled_number;
use super::super::ops::a_type;
use super::super::value::{Arg, Args, Value};
use super::super::vm::Vm;
use super::{Level, arguments};
use crate::component::{Reason, Resolved};
use crate::db::component_host;

/// The code of an error a maths function answers about its arguments, or
/// of an answer the core cannot hold.
const CODE: &str = "math-function";

/// A maths argument as read: its row and where it was written.
pub(super) type MathRows = HashMap<Name, (Row, Span)>;

/// A call's arguments as read: by the kinds of their parameters, the rows
/// of its maths arguments, where each was written, and which text
/// arguments are literals an error can point into.
#[derive(Default)]
struct ReadArgs {
    args: MathArgs,
    rows: MathRows,
    spans: HashMap<Name, Span>,
    literal: std::collections::HashSet<Name>,
}

/// The error of an argument that is not text where its parameter takes
/// text.
fn takes_text(span: Span, param: &Name, written: &str) -> EvalError {
    arguments(span, eco_format!("`{param}` of `{written}` takes text"))
        .with_hint("write it in quotes, as `\"m s^-2\"`")
}

impl Vm<'_> {
    /// The call of a component's maths function named `name`, as written,
    /// placed in `out`; `Ok(false)` where no component in use declares it,
    /// so the caller reports the name as unknown.
    pub(super) fn component_math_call(
        &mut self,
        name: &str,
        call: ast::MathCall<'_>,
        out: &mut Vec<math::Node>,
    ) -> EvalResult<bool> {
        let Some(qualified) = QualifiedName::new(name) else {
            return Ok(false);
        };
        let Some(host) = component_host(self.db, self.project) else {
            return Ok(false);
        };
        let resolved = match host.math_function(&qualified) {
            Ok(resolved) => resolved,
            Err(error) => match error.reason {
                Reason::Unknown | Reason::UnknownNamespace | Reason::NotInNamespace => {
                    return Ok(false);
                }
                _ => {
                    return Err(EvalError::new(call.callee().span(), error.to_string())
                        .with_code(CODE)
                        .into());
                }
            },
        };
        let node = self.call_component_math(&resolved, name, call)?;
        out.push(node);
        Ok(true)
    }

    fn call_component_math(
        &mut self,
        resolved: &Resolved<'_, MathFunctionDecl>,
        written: &str,
        call: ast::MathCall<'_>,
    ) -> EvalResult<math::Node> {
        let decl = resolved.item;
        let span = call.span();
        let given = self.bind_math_args(decl, written, call.args(), span)?;
        let mut read = ReadArgs::default();
        // In the declaration's order, as `MathArgs` promises.
        for param in &decl.params {
            let Some(&expr) = given.get(&param.name) else {
                continue;
            };
            read.spans.insert(param.name.clone(), expr.span());
            let arg = match param.kind {
                MathParamKind::Math => {
                    let row = self.math_row(expr, Level::Nested)?;
                    read.rows.insert(param.name.clone(), (row, expr.span()));
                    MathArg::Math
                }
                MathParamKind::Number => {
                    MathArg::Number(self.math_number(expr)?.to_string().into())
                }
                MathParamKind::Text => match self.value_in_math(expr)? {
                    Some(Value::Str(text)) => {
                        // A literal without escapes, whose bytes an error
                        // can point into.
                        if matches!(expr, ast::Expr::Str(_))
                            && expr.to_untyped().leaf_text().len() == text.len() + 2
                        {
                            read.literal.insert(param.name.clone());
                        }
                        MathArg::Text(text)
                    }
                    _ => return Err(takes_text(expr.span(), &param.name, written).into()),
                },
                MathParamKind::Value => {
                    let value = self.value_in_math(expr)?;
                    match value.as_ref().and_then(plain) {
                        Some(value) => MathArg::Value(value),
                        None => {
                            return Err(arguments(
                                expr.span(),
                                eco_format!(
                                    "`{}` of `{written}` takes a value, such as a number, a \
                                     string or `#true`",
                                    param.name
                                ),
                            )
                            .with_hint("in an equation, a boolean is code: `#true`")
                            .into());
                        }
                    }
                }
                // A kind a later interface version adds.
                _ => {
                    return Err(arguments(
                        expr.span(),
                        eco_format!(
                            "`{}` of `{written}` takes what this compiler cannot read",
                            param.name
                        ),
                    )
                    .into());
                }
            };
            read.args = read.args.with(param.name.clone(), arg);
        }
        self.answer_call(resolved, read, span)
    }

    /// The call of a component's maths function in code (`#qty(9.81,
    /// "m")` in text): its arguments read by the kinds of its parameters,
    /// positional ones in order, and its answer as an inline formula of the
    /// call (SPEC §8.4).
    pub(in crate::eval) fn text_math_call(
        &mut self,
        name: &QualifiedName,
        mut args: Args,
        span: Span,
    ) -> EvalResult<Value> {
        let Some(host) = component_host(self.db, self.project) else {
            bail!(span, "no component declares `{name}`");
        };
        let resolved = host
            .math_function(name)
            .map_err(|error| EvalError::new(span, error.to_string()).with_code(CODE))?;
        let decl = resolved.item;
        let written = eco_format!("{name}");
        let mut read = ReadArgs::default();
        let mut positional = decl.positional();
        let mut given: HashMap<Name, Arg> = HashMap::new();
        // Only element fields are limited to a variant or target; the first
        // such argument is an error once the call is read, as `finish`
        // makes it for a native function.
        let mut scoped = Args::new(span, EcoVec::new());
        for arg in std::mem::take(&mut args.items) {
            if arg.scope.is_some() {
                if scoped.items.is_empty() {
                    scoped.items.push(arg);
                }
                continue;
            }
            let param = match &arg.name {
                None => match positional.next() {
                    Some(param) => param,
                    None => {
                        let count = decl.positional().count();
                        return Err(arguments(
                            arg.span,
                            eco_format!(
                                "`{written}` takes {count} positional argument{}",
                                if count == 1 { "" } else { "s" }
                            ),
                        )
                        .into());
                    }
                },
                Some(key) => match decl.param(key).filter(|p| !p.positional) {
                    Some(param) => param,
                    None => {
                        return Err(arguments(
                            arg.span,
                            eco_format!("`{written}` has no argument `{key}`"),
                        )
                        .into());
                    }
                },
            };
            // The last of a name wins, as in any call.
            given.insert(param.name.clone(), arg);
        }
        if let Some(missing) = decl
            .params
            .iter()
            .find(|p| p.required && !given.contains_key(&p.name))
        {
            return Err(
                EvalError::new(span, eco_format!("missing argument: {}", missing.name)).into(),
            );
        }
        for param in &decl.params {
            let Some(arg) = given.remove(&param.name) else {
                continue;
            };
            read.spans.insert(param.name.clone(), arg.span);
            let value = match param.kind {
                MathParamKind::Number => MathArg::Number(spelled_number(&arg)?.to_string().into()),
                MathParamKind::Text => match arg.value {
                    Value::Str(text) => MathArg::Text(text),
                    other => {
                        return Err(EvalError::new(
                            arg.span,
                            eco_format!(
                                "`{}` of `{written}` takes text, found {}",
                                param.name,
                                a_type(other.type_name())
                            ),
                        )
                        .with_hint("write it in quotes, as `\"m s^-2\"`")
                        .into());
                    }
                },
                MathParamKind::Value => match plain(&arg.value) {
                    Some(value) => MathArg::Value(value),
                    None => {
                        return Err(arguments(
                            arg.span,
                            eco_format!(
                                "`{}` of `{written}` takes a value, such as a number or a string",
                                param.name
                            ),
                        )
                        .into());
                    }
                },
                _ => {
                    return Err(arguments(
                        arg.span,
                        eco_format!(
                            "`{}` of `{written}` takes maths, which only an equation can give: \
                             `${written}(..)$`",
                            param.name
                        ),
                    )
                    .into());
                }
            };
            read.args = read.args.with(param.name.clone(), value);
        }
        let node = self.answer_call(&resolved, read, span)?;
        scoped.finish()?;
        let formula = math::Formula::row(Row::new([node]), span);
        Ok(Value::Content(self.math_content(formula, false, span)?))
    }

    /// A call by the core of the maths function that a component in use
    /// declares as `name`, unqualified (`qty`, `unit`; D-1584-1), with
    /// positional arguments, as an inline formula; `None` where no
    /// component in use declares it.
    pub(in crate::eval) fn core_math_call(
        &mut self,
        name: &str,
        args: Vec<Value>,
        span: Span,
    ) -> EvalResult<Option<Content>> {
        let Some(qualified) = Name::new(name).map(QualifiedName::unqualified) else {
            return Ok(None);
        };
        let declared = component_host(self.db, self.project)
            .as_ref()
            .is_some_and(|host| host.math_function(&qualified).is_ok());
        if !declared {
            return Ok(None);
        }
        let items = args
            .into_iter()
            .map(|value| Arg {
                span,
                name: None,
                scope: None,
                value,
                spelling: None,
            })
            .collect();
        match self.text_math_call(&qualified, Args::new(span, items), span)? {
            Value::Content(content) => Ok(Some(content)),
            _ => Ok(None),
        }
    }

    /// The answer of a component's maths function to arguments read, as
    /// the call's node.
    fn answer_call(
        &mut self,
        resolved: &Resolved<'_, MathFunctionDecl>,
        read: ReadArgs,
        span: Span,
    ) -> EvalResult<math::Node> {
        let decl = resolved.item;
        let function = eco_format!("{}.{}", resolved.component.name().namespace(), decl.name);
        let cx = crate::components_cx::components_cx(self.db, self.project);
        let output = match resolved.component.math(decl.name.as_str(), &read.args, cx) {
            Some(Ok(output)) => output,
            Some(Err(error)) => {
                let at = error
                    .param
                    .as_ref()
                    .and_then(|p| read.spans.get(p))
                    .copied()
                    .unwrap_or(span);
                let mut e = EvalError::new(at, error.message).with_code(CODE);
                if let (Some(range), Some(param)) = (&error.range, &error.param)
                    && read.literal.contains(param)
                {
                    e = e.with_sub_range(SubRange::new(range.start + 1, range.end + 1));
                }
                if let Some(hint) = error.hint {
                    e = e.with_hint(hint);
                }
                return Err(e.into());
            }
            None => {
                return Err(EvalError::new(
                    span,
                    eco_format!(
                        "the `{}` component declares `{function}` but did not answer its call",
                        resolved.component.name()
                    ),
                )
                .with_code(CODE)
                .into());
            }
        };
        let problems = check_math_output(decl, &output);
        if let Some(problem) = problems.first() {
            return Err(EvalError::new(
                span,
                eco_format!(
                    "the `{}` component answered `{function}` with what a formula cannot hold: \
                     {problem}",
                    resolved.component.name()
                ),
            )
            .with_code(CODE)
            .into());
        }
        self.lower_call(function, output, &read.rows, span)
    }

    /// The arguments of a call by their parameters' names: positional
    /// arguments to the positional parameters in order, named ones to the
    /// parameters of their names.
    fn bind_math_args<'a>(
        &mut self,
        decl: &MathFunctionDecl,
        written: &str,
        args: ast::MathArgs<'a>,
        span: Span,
    ) -> EvalResult<HashMap<Name, ast::Expr<'a>>> {
        let positional: Vec<&Name> = decl.positional().map(|p| &p.name).collect();
        let mut given: HashMap<Name, ast::Expr<'a>> = HashMap::new();
        let mut next = 0;
        for item in args.arg_items() {
            if item.ends_in_semicolon {
                return Err(arguments(
                    item.arg.span(),
                    eco_format!(
                        "a semicolon separates the rows of `mat(..)`, not the arguments of \
                         `{written}`"
                    ),
                )
                .into());
            }
            match item.arg {
                ast::Arg::Pos(expr) => {
                    let Some(&name) = positional.get(next) else {
                        return Err(arguments(
                            expr.span(),
                            eco_format!(
                                "`{written}` takes {} positional argument{}",
                                positional.len(),
                                if positional.len() == 1 { "" } else { "s" }
                            ),
                        )
                        .into());
                    };
                    next += 1;
                    given.insert(name.clone(), expr);
                }
                // A duplicate argument, which the parser has reported.
                ast::Arg::Named(named) if named.name().get().is_empty() => {
                    return Err(Stop::Reported);
                }
                ast::Arg::Named(named) => {
                    let key = named.name().get();
                    let param = decl.param(key).filter(|p| !p.positional);
                    let Some(param) = param else {
                        return Err(arguments(
                            named.span(),
                            eco_format!("`{written}` has no argument `{key}`"),
                        )
                        .into());
                    };
                    if given.contains_key(&param.name) {
                        return Err(
                            arguments(named.span(), eco_format!("`{key}` is given twice")).into(),
                        );
                    }
                    given.insert(param.name.clone(), named.expr());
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
        if let Some(missing) = decl
            .params
            .iter()
            .find(|p| p.required && !given.contains_key(&p.name))
        {
            return Err(arguments(
                span,
                eco_format!("`{written}` needs its argument `{}`", missing.name),
            )
            .into());
        }
        Ok(given)
    }

    /// The call's node: the answer's nodes with the maths arguments in
    /// place, and its speech.
    pub(super) fn lower_call(
        &mut self,
        function: EcoString,
        output: MathOutput,
        rows: &MathRows,
        span: Span,
    ) -> EvalResult<math::Node> {
        let body = self.lower_row(&output.nodes, rows, span)?;
        let mut forms = EcoVec::new();
        if !output.forms.is_empty() {
            let namespace = function.split_once('.').map(|(ns, _)| ns);
            for form in &output.forms {
                let property = eco_format!("{}.{}", namespace.unwrap_or_default(), form.property);
                if !self.declares_keyword(&property, &form.value) {
                    return Err(EvalError::new(
                        span,
                        eco_format!(
                            "`{function}` answered a form for `{property}: {}`, which its \
                             component does not declare as a keyword property",
                            form.value
                        ),
                    )
                    .with_code(CODE)
                    .into());
                }
                forms.push(math::CallForm {
                    property,
                    value: form.value.as_str().into(),
                    body: self.lower_row(&form.output.nodes, rows, span)?,
                    speech: lower_speech(form.output.speech.as_ref()),
                    plain: lower_plain(form.output.plain.as_ref()),
                });
            }
        }
        Ok(math::Node::Call(Arc::new(math::MathCall {
            function,
            body,
            speech: lower_speech(output.speech.as_ref()),
            plain: lower_plain(output.plain.as_ref()),
            forms,
            span,
        })))
    }

    /// Whether a component in use declares `property` (qualified) as a
    /// keyword property that takes `value`.
    fn declares_keyword(&self, property: &str, value: &Name) -> bool {
        let Some((namespace, name)) = property.split_once('.') else {
            return false;
        };
        let Some(host) = component_host(self.db, self.project).as_ref() else {
            return false;
        };
        host.components()
            .filter(|c| c.manifest.namespace().as_str() == namespace)
            .filter_map(|c| c.property(name))
            .any(|decl| matches!(&decl.ty, folio_component::PropertyType::Keyword(values) if values.contains(value)))
    }

    fn lower_row(&mut self, nodes: &[MathNode], rows: &MathRows, span: Span) -> EvalResult<Row> {
        let mut out = Vec::with_capacity(nodes.len());
        for node in nodes {
            out.push(self.lower_node(node, rows, span)?);
        }
        self.row_of(out, span)
    }

    fn lower_opt(
        &mut self,
        nodes: Option<&EcoVec<MathNode>>,
        rows: &MathRows,
        span: Span,
    ) -> EvalResult<Option<Row>> {
        nodes.map(|n| self.lower_row(n, rows, span)).transpose()
    }

    fn lower_node(
        &mut self,
        node: &MathNode,
        rows: &MathRows,
        span: Span,
    ) -> EvalResult<math::Node> {
        self.step(span)?;
        let atom = |text: &EcoString, class| Atom {
            text: text.clone(),
            class,
            span,
        };
        Ok(match node {
            MathNode::Ident(text) => math::Node::Ident(atom(text, MathClass::Alphabetic)),
            MathNode::Number(digits) => math::Node::number(digits.clone(), span),
            MathNode::Symbol { text, class: None } => {
                let mut chars = text.chars();
                match (chars.next(), chars.next()) {
                    (Some(c), None) => math::Node::symbol(c, span),
                    _ => math::Node::symbol_text(text.clone(), span),
                }
            }
            MathNode::Symbol {
                text,
                class: Some(class),
            } => math::Node::Symbol(atom(text, math_class(*class))),
            MathNode::Text(text) => math::Node::text(text.clone(), span),
            MathNode::Operator(name) => math::Node::Operator(math::Operator {
                name: name.clone(),
                limits: false,
                span,
            }),
            MathNode::Space(space) => math::Node::Symbol(Atom {
                text: space_char(*space).into(),
                class: MathClass::Space,
                span,
            }),
            MathNode::Arg(name) => {
                let (body, at) = rows
                    .get(name)
                    .cloned()
                    .unwrap_or_else(|| (Row::default(), span));
                math::Node::CallArg(Arc::new(math::CallArg {
                    name: name.as_str().into(),
                    body,
                    span: at,
                }))
            }
            MathNode::Frac { num, den } => math::Node::Frac(Arc::new(math::Frac {
                num: self.lower_row(num, rows, span)?,
                den: self.lower_row(den, rows, span)?,
                linear: false,
                span,
            })),
            MathNode::Slash { num, den } => math::Node::Frac(Arc::new(math::Frac {
                num: self.lower_row(num, rows, span)?,
                den: self.lower_row(den, rows, span)?,
                linear: true,
                span,
            })),
            MathNode::Attach {
                base,
                sub,
                sup,
                pre_sub,
                pre_sup,
            } => math::Node::Attach(Arc::new(math::Attach {
                base: self.lower_row(base, rows, span)?,
                sub: self.lower_opt(sub.as_ref(), rows, span)?,
                sup: self.lower_opt(sup.as_ref(), rows, span)?,
                primes: 0,
                pre_sub: self.lower_opt(pre_sub.as_ref(), rows, span)?,
                pre_sup: self.lower_opt(pre_sup.as_ref(), rows, span)?,
                span,
            })),
            MathNode::Limits { body, below, above } => {
                let body = self.lower_row(body, rows, span)?;
                let limits = math::Node::Limits(Arc::new(math::Limits { body, span }));
                let below = self.lower_opt(below.as_ref(), rows, span)?;
                let above = self.lower_opt(above.as_ref(), rows, span)?;
                if below.is_none() && above.is_none() {
                    limits
                } else {
                    math::Node::Attach(Arc::new(math::Attach {
                        base: self.row_of(vec![limits], span)?,
                        sub: below,
                        sup: above,
                        primes: 0,
                        pre_sub: None,
                        pre_sup: None,
                        span,
                    }))
                }
            }
            MathNode::Root { index, radicand } => math::Node::Root(Arc::new(math::Root {
                index: self.lower_opt(index.as_ref(), rows, span)?,
                radicand: self.lower_row(radicand, rows, span)?,
                span,
            })),
            MathNode::Delimited { open, body, close } => {
                math::Node::Delimited(Arc::new(math::Delimited {
                    open: *open,
                    body: self.lower_row(body, rows, span)?,
                    close: *close,
                    span,
                }))
            }
            MathNode::Styled { alphabet, body } => math::Node::Styled(Arc::new(math::Styled {
                variant: math_variant(*alphabet),
                body: self.lower_row(body, rows, span)?,
                span,
            })),
            // A node a later interface version adds, which this core
            // cannot set; `check_math_output` refuses none yet.
            _ => {
                return Err(
                    EvalError::new(span, "a maths node this compiler cannot set")
                        .with_code(CODE)
                        .into(),
                );
            }
        })
    }
}

/// The class of a symbol a component answers.
fn math_class(class: SymbolClass) -> MathClass {
    match class {
        SymbolClass::Normal => MathClass::Normal,
        SymbolClass::Binary => MathClass::Binary,
        SymbolClass::Relation => MathClass::Relation,
        SymbolClass::Opening => MathClass::Opening,
        SymbolClass::Closing => MathClass::Closing,
        SymbolClass::Punctuation => MathClass::Punctuation,
        SymbolClass::Large => MathClass::Large,
        _ => MathClass::Normal,
    }
}

/// The character of a space a component answers, as native math writes
/// it: `thin`, `med`, `thick` and `quad`.
fn space_char(space: MathSpace) -> char {
    match space {
        MathSpace::Thin => math::number::THIN_SPACE,
        MathSpace::Medium => '\u{205F}',
        MathSpace::Thick => '\u{2004}',
        MathSpace::Quad => '\u{2003}',
        _ => math::number::THIN_SPACE,
    }
}

/// The alphabet of a body a component answers.
fn math_variant(alphabet: MathAlphabet) -> math::MathVariant {
    match alphabet {
        MathAlphabet::Upright => math::MathVariant::Upright,
        MathAlphabet::Italic => math::MathVariant::Italic,
        MathAlphabet::Bold => math::MathVariant::Bold,
        MathAlphabet::Calligraphic => math::MathVariant::Calligraphic,
        MathAlphabet::Fraktur => math::MathVariant::Fraktur,
        MathAlphabet::DoubleStruck => math::MathVariant::DoubleStruck,
        MathAlphabet::SansSerif => math::MathVariant::SansSerif,
        MathAlphabet::Monospace => math::MathVariant::Monospace,
        _ => math::MathVariant::Upright,
    }
}

/// What speech says for a call, as the maths tree keeps it.
fn lower_speech(pieces: Option<&EcoVec<SpeechPiece>>) -> Option<EcoVec<math::CallSpeech>> {
    pieces.map(|pieces| {
        pieces
            .iter()
            .map(|piece| match piece {
                SpeechPiece::Words { english, polish } => math::CallSpeech::Words {
                    english: english.clone(),
                    polish: polish.clone(),
                },
                SpeechPiece::Number(literal) => math::CallSpeech::Number(literal.clone()),
                SpeechPiece::Arg(name) => math::CallSpeech::Arg(name.as_str().into()),
                _ => math::CallSpeech::Words {
                    english: EcoString::new(),
                    polish: None,
                },
            })
            .collect()
    })
}

/// A call as plain text, as the maths tree keeps it.
fn lower_plain(pieces: Option<&EcoVec<TextPiece>>) -> Option<EcoVec<math::CallPlain>> {
    pieces.map(|pieces| {
        pieces
            .iter()
            .filter_map(|piece| match piece {
                TextPiece::Text(text) => Some(math::CallPlain::Text(text.clone())),
                TextPiece::Number(digits) => Some(math::CallPlain::Number(digits.clone())),
                TextPiece::Raised(text) => Some(math::CallPlain::Raised(text.clone())),
                _ => None,
            })
            .collect()
    })
}
