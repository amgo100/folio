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
//!
//! Where a stylesheet asks for sampled frames (`animation-frames`, SPEC
//! §10.3), the Style stage calls the function again at each time it
//! samples ([`sampled`]), a query keyed on the instance and the time, as
//! graphic generators are drawn (D-1139-2).

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{BODY, ElementKind};
use folio_syntax::ast::{self, AstNode};
use folio_syntax::{Span, SyntaxKind, SyntaxNode};

use super::content::{Content, Element, Node};
use super::error::{EvalError, EvalResult, Stop};
use super::value::{Arg, Args, Duration, Func, Value};
use super::vm::Vm;
use super::{Mode, Scope};
use crate::db::{Db, Project};
use crate::diag;
use crate::project::ProjectPath;
use folio_component::{Location, Name};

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
        if element.field(INDEPENDENT).is_some() {
            return Err(EvalError::new(
                span,
                "an animation's `independent` is what Folio finds of its function, not a field to set",
            )
            .into());
        }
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
            return Err(EvalError::new(
                span,
                "an animation needs `to`, the time it ends at, which static targets show it at",
            )
            .with_hint("give it as `to: 2.4s`")
            .into());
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
        // The final state, at `t = to`; a function without a parameter is
        // called with none.
        let time = Arg {
            span,
            name: None,
            scope: None,
            value: Value::Duration(Duration(to.into())),
            spelling: None,
        };
        let args = Args::new(
            span,
            match param {
                Param::None => EcoVec::new(),
                Param::Unnamed | Param::Named(_) => EcoVec::from([time]),
            },
        );
        let value = self.call(func.clone(), args, span)?;
        let content = match value {
            Value::Content(content) => content,
            other => self.display(other, span)?,
        };
        // A block where its content holds blocks, as `#only`'s is; an
        // inline one drops the breaks its body starts and ends with.
        let content = if super::element::body_holds_blocks(&content) {
            element.kind = ElementKind::Block;
            content
        } else {
            super::element::trim_breaks(&content)
        };
        element.fields.insert(BODY.into(), Value::Content(content));
        let analysed = match &param {
            Param::Named(name) => Some(independent(&func, name)),
            // Nothing depends on a time the function does not name.
            Param::None | Param::Unnamed => Some(every_item(&func)),
        };
        if let Some(analysed) = analysed {
            let items: Vec<Value> = analysed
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

impl Vm<'_> {
    /// The state of the animation `element` at `seconds`: what its function
    /// returns for that time, as content, unlocated (SPEC §10.3). Static
    /// targets show the state at `to`, which evaluation made the body; the
    /// motion paths of PPTX and sampled frames read the others. `None` for
    /// an instance without a function. A closure is called without its memo,
    /// as a plot samples its functions (#901): its times are many, and each
    /// call would add an entry that a long-lived world keeps; the caller
    /// forgets them once it has sampled ([`Vm::forget_made`]).
    pub(crate) fn animation_state(
        &mut self,
        element: &Element,
        seconds: f64,
    ) -> EvalResult<Option<Content>> {
        let Some(Value::Func(func)) = element.field("func").cloned() else {
            return Ok(None);
        };
        let span = element.span;
        let param = time_param(&func, span)?;
        let time = Arg {
            span,
            name: None,
            scope: None,
            value: Value::Duration(Duration(seconds.into())),
            spelling: None,
        };
        let args = Args::new(
            span,
            match param {
                Param::None => EcoVec::new(),
                Param::Unnamed | Param::Named(_) => EcoVec::from([time]),
            },
        );
        let mut inner = &func;
        while let Func::With(applied) = inner {
            inner = applied.func();
        }
        let direct = matches!(inner, Func::Closure(_));
        let unmemoised = std::mem::replace(&mut self.unmemoised, direct);
        let called = self.call(func.clone(), args, span);
        self.unmemoised = unmemoised;
        Ok(Some(match called? {
            Value::Content(content) => content,
            other => self.display(other, span)?,
        }))
    }
}

/// What the function of an animation, an `#animate` instance as
/// evaluation made it, makes at the time `seconds` (SPEC §10.3): the state
/// the live renderer draws at that time, which evaluation, giving the final
/// state, makes at `to`. The call is evaluated in `file`, the file whose
/// code the animation is in, for `mode`, and not memoised itself, since its
/// time changes with every frame; the calls it makes are memoised as
/// everywhere, so what does not depend on the time is evaluated once.
/// `None` where the instance is no animation with a function, or the call
/// fails, which the final state's evaluation has reported where it fails
/// there.
pub(crate) fn state_at(
    db: &dyn Db,
    project: Project,
    file: ProjectPath,
    mode: Mode,
    element: &Element,
    seconds: f64,
) -> Option<Content> {
    if !is_animate(element) {
        return None;
    }
    let mut vm = Vm::new(db, project, file, mode, 0, Scope::default());
    let state = vm.animation_state(element, seconds);
    vm.forget_made();
    let content = state.ok()??;
    // As the final state's body: inline content without the breaks it
    // starts and ends with.
    Some(if super::element::body_holds_blocks(&content) {
        content
    } else {
        super::element::trim_breaks(&content)
    })
}

/// Whether no item of an animation's function depends on its time, by
/// the `independent` items evaluation records: every state is its final
/// state, which the live renderer draws without calling the function.
pub(crate) fn is_still(element: &Element) -> bool {
    let Some(Value::Func(func)) = element.field("func") else {
        return true;
    };
    let Some(Value::Array(independent)) = element.field(INDEPENDENT) else {
        return false;
    };
    independent.len() >= every_item(func).len()
}

/// The times of an animation, in seconds: `from` and `to`, where `to` is
/// given and not before `from`.
pub(crate) fn times(element: &Element) -> Option<(f64, f64)> {
    let seconds = |name: &str| match element.field(name) {
        Some(Value::Duration(d)) => Some(d.seconds()),
        _ => None,
    };
    let from = seconds("from").unwrap_or(0.0);
    let to = seconds("to")?;
    (to >= from).then_some((from, to))
}

/// The step an animation's `start` names, for `on-step(n)`; `None` for
/// any other start (a click, a press of another element, the presenter's
/// key), which a fixed page counts from the first step that shows it
/// (SPEC §10.3).
pub(crate) fn start_step(element: &Element) -> Option<u32> {
    let Some(Value::Dict(start)) = element.field("start") else {
        return None;
    };
    match (start.get(super::TRIGGER), start.get("step")) {
        (Some(Value::Str(kind)), Some(Value::Int(n))) if kind.as_str() == "on-step" => {
            u32::try_from(*n).ok()
        }
        _ => None,
    }
}

/// Whether an element is an animation.
pub(crate) fn is_animation(element: &Element) -> bool {
    is_animate(element)
}

/// An animation's time parameter.
enum Param {
    /// None: the function takes no argument.
    None,
    /// `_`: the function takes the time and does not name it.
    Unnamed,
    /// A plain parameter, `t`.
    Named(EcoString),
}

/// The time parameter of an animation's function.
fn time_param(func: &Func, span: Span) -> EvalResult<Param> {
    let Func::Closure(closure) = func else {
        return Err(EvalError::new(
            span,
            "an animation takes a function of the time, such as `t => [..]`",
        )
        .into());
    };
    let Some(node) = closure.node().cast::<ast::Closure<'_>>() else {
        return Ok(Param::None);
    };
    let params: Vec<ast::Param<'_>> = node.params().children().collect();
    match params.as_slice() {
        [] => Ok(Param::None),
        [ast::Param::Pos(ast::Pattern::Normal(ast::Expr::Ident(ident)))] => {
            Ok(Param::Named(ident.get().clone()))
        }
        [ast::Param::Pos(ast::Pattern::Placeholder(_))] => Ok(Param::Unnamed),
        _ => Err(EvalError::new(
            node.params().to_untyped().span(),
            "an animation's function takes one parameter, the time, by a plain name: \
             `t => [..]`",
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
        // A scoped rule styles what follows it, and its values are not
        // among an item's free variables: it and every item after it
        // count as depending.
        let rule = item.kind() == SyntaxKind::ScopedRule;
        let depends = tainted || rule || syntax.free.contains(param);
        if depends && (syntax.binds || rule || assigns(item)) {
            tainted = true;
        }
        if !depends {
            out.push(i);
        }
    }
    out
}

/// Every item of the body of an animation's function, which nothing in it
/// makes depend on the time.
fn every_item(func: &Func) -> Vec<usize> {
    let Func::Closure(closure) = func else {
        return Vec::new();
    };
    let Some(node) = closure.node().cast::<ast::Closure<'_>>() else {
        return Vec::new();
    };
    let body = node.body().to_untyped();
    match body
        .children()
        .find(|child| child.kind() == SyntaxKind::Markup)
        .filter(|_| body.kind() == SyntaxKind::ContentBlock)
    {
        Some(markup) => (0..items(markup).count()).collect(),
        None => vec![0],
    }
}

/// Whether an item assigns a variable, which an item after it may read.
fn assigns(node: &SyntaxNode) -> bool {
    matches!(
        node.kind(),
        SyntaxKind::Eq
            | SyntaxKind::PlusEq
            | SyntaxKind::HyphEq
            | SyntaxKind::StarEq
            | SyntaxKind::SlashEq
    ) || node.children().any(assigns)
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

/// A time in seconds as a script writes it: `2.4s`.
fn plain(seconds: f64) -> String {
    format!("{}s", libm::round(seconds * 1000.0) / 1000.0)
}

/// What [`sampled`] keys on: an animation's instance, as evaluation made
/// it, and a time to call its function at.
#[salsa::interned(debug)]
pub(crate) struct FrameKey<'db> {
    #[returns(copy)]
    project: Project,
    /// The file whose code the instance is in, which its function is
    /// called from.
    #[returns(ref)]
    file: ProjectPath,
    /// The instance, with its fields.
    #[returns(ref)]
    instance: Element,
    /// The time the function is called at.
    #[returns(copy)]
    time: Duration,
    /// The salt that tells this state's elements from those of the
    /// animation's other states ([`locate`]).
    #[returns(copy)]
    salt: u64,
    /// The variant and version the function is called for, where it reads
    /// `variant` or `version`; `None` while it is called for every variant
    /// at once.
    #[returns(ref)]
    mode: Option<(Option<Name>, Option<Name>)>,
}

/// A state of an animation at a sampled time (SPEC §10.3).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(crate) enum SampledState {
    /// What its function makes of the time, its elements located from the
    /// instance's location.
    State(Content),
    /// The function failed at the time, which is reported.
    Failed,
    /// The function reads `variant` or `version`: it is called again for
    /// the build's variant and version.
    NeedsVariant,
}

/// The state of an animation at a time the Style stage samples (SPEC
/// §10.3, `animation-frames`): what its function makes of the time, as
/// evaluation makes the final state, with its elements located from the
/// instance's location by the key's salt, so that no two states share a
/// location.
#[salsa::tracked(returns(ref))]
pub(crate) fn sampled<'db>(db: &'db dyn Db, key: FrameKey<'db>) -> SampledState {
    let element = key.instance(db);
    let mode = match key.mode(db) {
        Some((variant, version)) => Mode::Variant(variant.clone(), version.clone()),
        None => Mode::Shared,
    };
    let mut vm = Vm::new(
        db,
        key.project(db),
        key.file(db).clone(),
        mode,
        0,
        Scope::default(),
    );
    let outcome = vm.animation_state(element, key.time(db).seconds());
    vm.forget_made();
    for error in std::mem::take(&mut vm.recovered) {
        diag::report(db, error.into());
    }
    match outcome {
        // As evaluation makes the final state: a block's content as it is,
        // and inline content without the breaks it starts and ends with.
        Ok(Some(content)) => {
            let content = if super::element::body_holds_blocks(&content) {
                content
            } else {
                super::element::trim_breaks(&content)
            };
            SampledState::State(locate(
                content,
                element.location,
                element.origin,
                key.salt(db),
            ))
        }
        Ok(None) => SampledState::Failed,
        Err(Stop::NeedsVariant) => SampledState::NeedsVariant,
        Err(Stop::Error(error)) => {
            diag::report(db, (*error).into());
            SampledState::Failed
        }
        Err(Stop::Reported) => SampledState::Failed,
    }
}

/// `content` with a location for each of its elements, at any depth,
/// derived from the animation's instance and `salt`, and the instance's
/// origin.
fn locate(
    mut content: Content,
    instance: Location,
    origin: crate::locate::Origin,
    salt: u64,
) -> Content {
    fn walk(
        content: &mut Content,
        instance: Location,
        origin: crate::locate::Origin,
        salt: u64,
        next: &mut u64,
    ) {
        if !content
            .nodes()
            .iter()
            .any(|n| matches!(n, Node::Element(_)))
        {
            return;
        }
        for element in content.elements_mut() {
            *next += 1;
            element.location = crate::locate::derived(instance, salt ^ *next);
            element.origin = origin;
            let keys: Vec<EcoString> = element
                .fields
                .iter()
                .filter(|(_, v)| matches!(v, Value::Content(_)))
                .map(|(k, _)| k.clone())
                .collect();
            for key in keys {
                element.fields.update(&key, false, |value| {
                    if let Value::Content(inner) = value {
                        walk(inner, instance, origin, salt, next);
                    }
                });
            }
        }
    }
    let mut next = 0;
    walk(&mut content, instance, origin, salt, &mut next);
    content
}
