//! Continuous animation in evaluation (SPEC §10.3): `#animate(from: 0s,
//! to: 2.4s, duration: 4s, start: on-step(2), t => [..])`.
//!
//! Static targets show an animation's final state: evaluation calls its
//! function at `t = to` and makes what it returns the element's body, which
//! PDF lays out and the Office writers export as built-in content. It also
//! checks the fields: the times are durations, `to` is not before `from`
//! and `duration` is positive; `start` is a start condition; and none of
//! them is a value another element publishes at runtime, which only a live
//! region reads, by `bind:` (§10.6).
//!
//! For the live renderer to come, evaluation records which parts of the
//! function's body do not depend on `t` (`independent`): a pure analysis of
//! its syntax, which never evaluates it.

use ecow::{EcoString, eco_format};
use folio_component::{BODY, ElementKind};
use folio_syntax::ast::{self, AstNode};
use folio_syntax::{Span, SyntaxKind, SyntaxNode};

use super::content::{Content, Element, Node};
use super::error::{EvalError, EvalResult};
use super::value::{Arg, Args, Func, Value};
use super::vm::Vm;

/// The built-in element of an animation.
pub(crate) const ANIMATE: &str = "animate";
/// The field that records the items of the function's body that do not
/// depend on `t`, by their place among the body's items.
pub(crate) const INDEPENDENT: &str = "independent";

fn is_animate(element: &Element) -> bool {
    element.name.namespace.is_none() && element.name.name.as_str() == ANIMATE
}

impl Vm<'_> {
    /// The instance `element` with its final state as its content, when it
    /// is an animation; else the instance as it is.
    pub(super) fn animated(&mut self, mut element: Element) -> EvalResult<Element> {
        if !is_animate(&element) {
            return Ok(element);
        }
        let span = element.span;
        if let Some(Value::Content(body)) = element.field(BODY)
            && !body.is_empty()
        {
            return Err(EvalError::new(
                span,
                "an animation takes no content: its function makes it from the time `t`",
            )
            .with_hint("write it as `#animate(to: 2s, t => [..])`")
            .into());
        }
        let seconds = |name: &str| match element.field(name) {
            Some(Value::Duration(d)) => Some(d.seconds()),
            _ => None,
        };
        // A value published at runtime is read by a live region alone.
        for field in ["from", "to", "duration", "start"] {
            if let Some(Value::Dict(dict)) = element.field(field)
                && let Some((label, value)) = super::runtime::published_parts(dict)
            {
                return Err(EvalError::new(
                    span,
                    eco_format!(
                        "this animation's `{field}` is `<{label}>.{value}`, a value published \
                         as the presentation runs, which only a live region reads"
                    ),
                )
                .with_hint(eco_format!(
                    "put the animation in `#live(bind: ({value}: <{label}>.{value}), \
                     ({value}) => [..])` and give it the parameter"
                ))
                .into());
            }
        }
        for field in ["from", "to", "duration"] {
            match element.field(field) {
                None | Some(Value::None | Value::Duration(_)) => {}
                Some(other) => {
                    return Err(EvalError::new(
                        span,
                        eco_format!(
                            "this animation's `{field}` is a time: expected a duration, such as \
                             `2.4s`, found {}",
                            super::ops::short_repr(other)
                        ),
                    )
                    .into());
                }
            }
        }
        let from = seconds("from").unwrap_or(0.0);
        let Some(to) = seconds("to") else {
            return Ok(element);
        };
        if to < from {
            return Err(EvalError::new(
                span,
                eco_format!(
                    "this animation ends at {} before it starts at {}",
                    plain(to),
                    plain(from)
                ),
            )
            .with_hint("`to` is the time it ends at, not before `from`")
            .into());
        }
        if let Some(duration) = seconds("duration")
            && duration <= 0.0
        {
            return Err(EvalError::new(
                span,
                "an animation's `duration`, how long it plays, must be more than 0s",
            )
            .into());
        }
        match element.field("start") {
            None | Some(Value::None) => {}
            Some(Value::Dict(dict)) if dict.get(super::runtime::TRIGGER).is_some() => {}
            Some(other) => {
                return Err(EvalError::new(
                    span,
                    eco_format!(
                        "an animation starts on a start condition: `on-step(n)`, `on-click`, \
                         `on(<label>)` or `manual`, not {}",
                        super::ops::short_repr(other)
                    ),
                )
                .into());
            }
        }
        let Some(Value::Func(func)) = element.field("func").cloned() else {
            return Ok(element);
        };
        let param = time_param(&func, span)?;
        // The final state, at `t = to`.
        let args = Args::new(
            span,
            [Arg {
                span,
                name: None,
                scope: None,
                value: Value::Duration(super::value::Duration(to.into())),
                spelling: None,
            }]
            .into_iter()
            .collect(),
        );
        let value = self.call(func.clone(), args, span)?;
        let content = match value {
            Value::Content(content) => content,
            other => self.display(other, span)?,
        };
        if holds_blocks(&content) {
            element.kind = ElementKind::Block;
        }
        element.fields.insert(BODY.into(), Value::Content(content));
        if let Some(param) = param {
            let items: Vec<Value> = independent(&func, &param)
                .into_iter()
                .map(|i| Value::Int(i64::try_from(i).unwrap_or(i64::MAX)))
                .collect();
            element.fields.insert(
                INDEPENDENT.into(),
                Value::Array(items.into_iter().collect()),
            );
        }
        Ok(element)
    }
}

/// The name of an animation's time parameter: its function's one plain
/// parameter, `t`; `None` for a function without parameters, which does
/// not depend on the time.
fn time_param(func: &Func, span: Span) -> EvalResult<Option<EcoString>> {
    let Func::Closure(closure) = func else {
        return Err(EvalError::new(
            span,
            "an animation takes a function of the time, such as `t => [..]`",
        )
        .into());
    };
    let Some(node) = closure.node().cast::<ast::Closure<'_>>() else {
        return Ok(None);
    };
    let params: Vec<ast::Param<'_>> = node.params().children().collect();
    match params.as_slice() {
        [] => Ok(None),
        [ast::Param::Pos(ast::Pattern::Normal(ast::Expr::Ident(ident)))] => {
            Ok(Some(ident.get().clone()))
        }
        _ => Err(EvalError::new(
            node.params().to_untyped().span(),
            "an animation's function takes one parameter, the time: `t => [..]`",
        )
        .into()),
    }
}

/// The items of the body of an animation's function that do not depend on
/// its time parameter `param`, by their place among the body's items (SPEC
/// §10.3): the live renderer memoises them. An item depends on `param` when
/// it uses it, or a variable an item before it bound while depending on it;
/// as the analysis does not know what an item binds, every item after one
/// that binds and depends counts as depending. A body that is not markup is
/// one item.
pub(crate) fn independent(func: &Func, param: &str) -> Vec<usize> {
    let Func::Closure(closure) = func else {
        return Vec::new();
    };
    let Some(node) = closure.node().cast::<ast::Closure<'_>>() else {
        return Vec::new();
    };
    let body = node.body().to_untyped();
    let markup = match body.kind() {
        SyntaxKind::ContentBlock => body
            .children()
            .find(|child| child.kind() == SyntaxKind::Markup),
        _ => None,
    };
    let Some(markup) = markup else {
        // One item: the whole body.
        let free = super::captures::item_syntax(body).free;
        return if free.contains(param) {
            Vec::new()
        } else {
            vec![0]
        };
    };
    let mut out = Vec::new();
    let mut tainted = false;
    for (i, item) in items(markup).enumerate() {
        let syntax = super::captures::item_syntax(item);
        let depends = tainted || syntax.free.contains(param);
        if depends && syntax.binds {
            tainted = true;
        }
        if !depends {
            out.push(i);
        }
    }
    out
}

/// The items of markup: its children but spaces, paragraph breaks and the
/// `#` before an embedded expression.
fn items(markup: &SyntaxNode) -> impl Iterator<Item = &SyntaxNode> {
    markup.children().filter(|child| {
        !matches!(
            child.kind(),
            SyntaxKind::Space | SyntaxKind::Parbreak | SyntaxKind::Hash
        )
    })
}

fn holds_blocks(content: &Content) -> bool {
    content.nodes().iter().any(|node| match node {
        Node::Parbreak(_) => true,
        Node::Element(element) => crate::model::is_block(element.kind),
        _ => false,
    })
}

/// A time in seconds as a script writes it: `2.4s`.
fn plain(seconds: f64) -> String {
    format!("{}s", libm::round(seconds * 1000.0) / 1000.0)
}
