//! The dynamic elements of packages as a document is built (SPEC §10.5,
//! D-1641-1): their first state, the states they can reach, and the
//! drawings of them.
//!
//! An instance's first state is what the package's `init` gives, called
//! when the instance is evaluated ([`Vm::dynamic`]). The states it can
//! reach are found by trying it out ([`explored`]): its timed events run as
//! they fall due, then clicks and the values it binds at the ends of their
//! ranges, until it has been in every state the package declares and a few
//! clicks more. Each is drawn, so that the element's box has room for all
//! of them, the leak check sees all of them, and a mistake in any of them
//! is an error of the build ([`laid`]). The drawing holds the primitives of
//! every state, each marked with its states: those of the state shown are
//! drawn and the others held back, with their room kept. A live
//! presentation draws the state it is in again and moves the primitives of
//! that state to where they then stand; it lays nothing out.
//!
//! Every call runs in the evaluator's sandbox with the limits of a live
//! frame ([`LIVE`]), in the build too, so that what runs in one runs in the
//! other.

use std::collections::{HashMap, VecDeque};
use std::time::Duration;

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{BODY, Event, Name, StateBlob, View};
use folio_syntax::Span;

use super::content::{Content, Element, Node};
use super::error::{EvalResult, Stop};
use super::generate::{HELD_BACK, SHOWN_IN};
use super::graphic::is_primitive;
use super::value::{Arg, Args, Dict, Func, Value};
use super::vm::Vm;
use super::{Limits, Mode, Scope};
use crate::db::{Db, Project};
use crate::diag::{self, Diagnostic};
use crate::package::dynamic::{
    Happened, Kept, LANG, PAUSED, Starts, Subject, checked, drawing_name, drawn_element, encode,
    is_timed, next_of, part_name, state_of,
};
use crate::package::{Package, packages};
use crate::project::{PackageDynamic, Spanned};

pub(crate) use crate::package::dynamic::{BIND, SUBJECT};

/// The limits of one call of a package's function for a dynamic element:
/// a small part of a document's, so that a call that runs away costs a live
/// presentation a frame or two and not its slide.
pub(crate) const LIVE: Limits = Limits {
    steps: 200_000,
    memory: 16 * 1024 * 1024,
    depth: 64,
};

/// The most events a build tries on one element.
const MAX_EVENTS: usize = 64;

/// How many more clicks a build tries once every state has been met.
const MORE_CLICKS: usize = 3;

/// A dynamic element's declaration, with the package's functions to call.
struct Functions<'a> {
    db: &'a dyn Db,
    project: Project,
    package: &'a Package,
    decl: &'a PackageDynamic,
    states: Vec<Name>,
}

impl<'a> Functions<'a> {
    fn of(db: &'a dyn Db, project: Project, namespace: &Name, element: &str) -> Option<Self> {
        let package = packages(db, project)
            .iter()
            .find(|p| &p.namespace() == namespace)?;
        let decl = package
            .manifest
            .dynamic
            .iter()
            .find(|d| d.element.v.as_str() == element)?;
        Some(Self {
            db,
            project,
            package,
            decl,
            states: decl.states.iter().map(|s| s.v.clone()).collect(),
        })
    }

    /// An error of one of the functions, named after it.
    fn failed(&self, function: &Spanned<Name>, mut error: Diagnostic) -> Diagnostic {
        error.message = eco_format!(
            "package `{}`: `{}` of `{}`: {}",
            self.package.manifest.name.v,
            function.v,
            self.decl.element.v,
            error.message
        );
        if error.span.is_detached() {
            error.span = function.span;
        }
        error
    }

    /// What the element's drawing shows as `kept`, in words; `None` where
    /// the package does not say.
    fn described(&self, subject: &Subject, kept: &Kept) -> Result<Option<EcoString>, Diagnostic> {
        let Some(alt) = &self.decl.alt else {
            return Ok(None);
        };
        let now = Value::Dict(kept.drawn());
        match self.call(alt, [Value::Dict(subject.it.clone()), now])? {
            Value::Str(text) => Ok(Some(text)),
            Value::None => Ok(None),
            other => {
                let message = eco_format!(
                    "{} is no description: it is a string",
                    super::ops::a_type(other.type_name())
                );
                Err(self.failed(alt, Diagnostic::error(Span::detached(), message)))
            }
        }
    }

    /// Calls one of the functions with `values`, within [`LIVE`].
    fn call(
        &self,
        function: &Spanned<Name>,
        values: impl IntoIterator<Item = Value>,
    ) -> Result<Value, Diagnostic> {
        let entry = &self.package.entry;
        let closure =
            super::decl::package_closure(self.db, self.project, entry, function.v.as_str())
                .map_err(|error| self.failed(function, error))?;
        let span = Span::detached();
        let args = Args::new(
            span,
            values
                .into_iter()
                .map(|value| Arg {
                    span,
                    name: None,
                    scope: None,
                    value,
                    spelling: None,
                })
                .collect(),
        );
        let mut vm = Vm::new(
            self.db,
            self.project,
            entry.clone(),
            Mode::Shared,
            0,
            Scope::default(),
        );
        vm.bound_by(LIVE, Default::default());
        let result = vm.call(Func::Closure(closure), args, span);
        if let Some(error) = std::mem::take(&mut vm.recovered).into_iter().next() {
            return Err(self.failed(function, error.into()));
        }
        result.map_err(|stop| {
            let what = eco_format!("`{}`", function.v);
            self.failed(function, super::decl::stopped(&stop, &what))
        })
    }

    /// A state one of the functions gives.
    fn state(
        &self,
        function: &Spanned<Name>,
        values: impl IntoIterator<Item = Value>,
    ) -> Result<Dict, Diagnostic> {
        let value = self.call(function, values)?;
        checked(value, &self.states)
            .map_err(|message| self.failed(function, Diagnostic::error(Span::detached(), message)))
    }

    fn on(&self, subject: &Subject, now: &Dict, event: Dict) -> Result<Dict, Diagnostic> {
        self.state(
            &self.decl.on,
            [
                Value::Dict(subject.it.clone()),
                Value::Dict(now.clone()),
                Value::Dict(event),
            ],
        )
    }

    /// The drawing of an element where it stands, its primitives without
    /// spans of their own; nothing for one without a `draw`.
    fn draw(&self, subject: &Subject, kept: &Kept) -> Result<Content, Diagnostic> {
        let Some(draw) = &self.decl.draw else {
            return Ok(Content::new());
        };
        let hint = "`draw` returns drawing primitives, as the body of `#draw` holds them, such as \
                    `[#path(..) #label(..)]`";
        let wrong = |message: EcoString| {
            self.failed(
                draw,
                Diagnostic::error(Span::detached(), message).with_hint(hint),
            )
        };
        let value = self.call(
            draw,
            [Value::Dict(subject.it.clone()), Value::Dict(kept.drawn())],
        )?;
        match value {
            Value::Content(content) => primitives(content).map_err(wrong),
            Value::None => Ok(Content::new()),
            other => Err(wrong(eco_format!(
                "{} is not a drawing",
                super::ops::a_type(other.type_name())
            ))),
        }
    }
}

impl Functions<'_> {
    /// The text an inline element shows where it stands; `None` for an
    /// element that draws, or shows only its content fields.
    fn words(&self, subject: &Subject, kept: &Kept) -> Option<Result<EcoString, Diagnostic>> {
        let function = self.decl.text.as_ref()?;
        let now = Value::Dict(kept.drawn());
        let answer = self.call(function, [Value::Dict(subject.it.clone()), now]);
        Some(answer.and_then(|value| {
            match value {
                Value::Str(text) => Ok(text),
                other => Err(self.failed(
                    function,
                    Diagnostic::error(
                        Span::detached(),
                        eco_format!("{} is no text", super::ops::a_type(other.type_name())),
                    )
                    .with_hint("`text` returns a string, such as `str(now.points)`"),
                )),
            }
        }))
    }
}

/// The texts an inline dynamic element shows in the states a build tries,
/// each once, reporting what giving one fails on. `None` for an element
/// that has no `text`.
#[salsa::tracked(returns(ref))]
fn texts<'db>(db: &'db dyn Db, key: DynamicKey<'db>) -> Option<Vec<EcoString>> {
    let element = key.element(db);
    let functions = Functions::of(db, key.project(db), key.namespace(db), element.as_str())?;
    functions.decl.text.as_ref()?;
    let subject = Subject::decode(key.subject(db))?;
    let found = explored(db, key).as_ref()?;
    if subject.words.as_ref().is_some_and(|w| w.trim().is_empty()) {
        let function = functions.decl.text.as_ref()?;
        let message = eco_format!("`{element}` shows no text in the state it starts in");
        let error = Diagnostic::error(Span::detached(), message).with_hint(
            "a later text takes the place of the first: start with one, such as `\"–\"`",
        );
        diag::report(db, functions.failed(function, error));
        return None;
    }
    let mut out: Vec<EcoString> = Vec::new();
    let all = found.moments.iter().flat_map(|m| looks(&m.kept));
    for kept in std::iter::once(Kept::first(&subject)).chain(all) {
        match functions.words(&subject, &kept)? {
            Ok(text) if !out.contains(&text) => out.push(text),
            Ok(_) => {}
            Err(error) => {
                diag::report(db, error);
                break;
            }
        }
    }
    Some(out)
}

/// The texts of an inline dynamic element of a package, an instance in the
/// document tree, that its box is measured from; `None` for any other
/// element.
pub(crate) fn tried_texts(
    db: &dyn Db,
    project: Project,
    element: &Element,
) -> Option<Vec<EcoString>> {
    texts(db, key(db, project, &element.name.name, element)?).clone()
}

/// The text an inline dynamic element of a package shows as laid out, and
/// that in a view; `None` for any other element, or where its package
/// fails.
pub(crate) fn text_in(
    db: &dyn Db,
    project: Project,
    element: &Element,
    view: &View,
) -> Option<(EcoString, EcoString)> {
    let subject = subject_of(element)?;
    let namespace = element.name.namespace.as_ref()?;
    let functions = Functions::of(db, project, namespace, element.name.name.as_str())?;
    let kept = view.kept.as_ref().and_then(Kept::decode)?;
    let old = functions.words(&subject, &Kept::first(&subject))?.ok()?;
    let new = functions.words(&subject, &kept.pictured())?.ok()?;
    Some((old, new))
}

/// What the states of an instance are found from.
#[salsa::interned(debug)]
pub(crate) struct DynamicKey<'db> {
    #[returns(copy)]
    project: Project,
    /// The package's namespace.
    #[returns(ref)]
    namespace: Name,
    #[returns(ref)]
    element: Name,
    /// Its [`Subject`], as text.
    #[returns(ref)]
    subject: EcoString,
}

/// A state an element reaches in a build ([`explored`]).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Moment {
    /// How long after the element starts it is in the state, where time
    /// alone brings it there; `None` where a click or a bound value does.
    pub at: Option<Duration>,
    /// Where it then stands.
    pub(crate) kept: Kept,
}

/// The states an instance can reach, as far as a build tries.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Explored {
    /// Each state it was in, the first it starts in, in the order met.
    pub moments: Vec<Moment>,
    /// The declared states it had not been in when the most events a build
    /// tries were spent; empty where every state it can reach was tried,
    /// since an instance need not reach them all: a timer that gives no
    /// warning is never in its warning state.
    pub missing: Vec<Name>,
    /// Why trying stopped, where a function failed.
    pub problem: Option<Diagnostic>,
}

/// Tries an instance out: see the module docs.
#[salsa::tracked(returns(ref))]
pub(crate) fn explored<'db>(db: &'db dyn Db, key: DynamicKey<'db>) -> Option<Explored> {
    let element = key.element(db);
    let functions = Functions::of(db, key.project(db), key.namespace(db), element.as_str())?;
    let subject = Subject::decode(key.subject(db))?;
    let mut out = Explored {
        moments: vec![Moment {
            at: Some(Duration::ZERO),
            kept: Kept::first(&subject),
        }],
        missing: Vec::new(),
        problem: None,
    };
    let mut left = MAX_EVENTS;
    let mut problem = None;
    let mut send = |kept: &Kept, happened: Happened| -> Option<Kept> {
        left = left.checked_sub(1)?;
        let mut next = kept.clone();
        let mut on = |now: &Dict, event: Dict| {
            functions.on(&subject, now, event).map_err(|error| {
                let message = error.message.clone();
                problem.get_or_insert(error);
                message
            })
        };
        next.happen(happened, &mut on).then_some(next)
    };
    // As time goes, once it has started.
    let first = Kept::first(&subject);
    let mut at = Duration::ZERO;
    let mut now = match subject.starts {
        Starts::Shown => Some(Kept::at(subject.first.clone(), true)),
        _ => send(&first, Happened::Start),
    };
    // Its clock runs in the state it starts in.
    if subject.starts == Starts::Shown {
        out.moments.clear();
    }
    while let Some(kept) = now.take() {
        if out.moments.iter().any(|m| m.kept.alike(&kept, &subject)) {
            break;
        }
        out.moments.push(Moment {
            at: Some(at),
            kept: kept.clone(),
        });
        if let Some(next) = next_of(&kept.now).filter(|_| !kept.paused()) {
            at += next;
            now = send(&kept, Happened::Time);
        }
    }
    // Then what only a click or a bound value brings about.
    let mut events = vec![Happened::Click];
    for (name, values) in &subject.bound {
        events.extend(
            values
                .iter()
                .map(|value| Happened::Input(name.clone(), value.clone())),
        );
    }
    let missing = |moments: &[Moment]| -> Vec<Name> {
        let met = |state: &&Name| {
            moments
                .iter()
                .any(|m| state_of(&m.kept.now).as_ref() == Some(*state))
        };
        functions
            .states
            .iter()
            .filter(|s| !met(s))
            .cloned()
            .collect()
    };
    let mut waiting: VecDeque<Kept> = out.moments.iter().map(|m| m.kept.clone()).collect();
    let mut last = out.moments.last().map(|m| m.kept.clone());
    let meet = |kept: Kept, moments: &mut Vec<Moment>| -> bool {
        let new = !moments.iter().any(|m| m.kept.alike(&kept, &subject));
        if new {
            moments.push(Moment { at: None, kept });
        }
        new
    };
    'tried: while !missing(&out.moments).is_empty() {
        let Some(kept) = waiting.pop_front() else {
            break;
        };
        let mut happenings = events.clone();
        if !kept.started && subject.starts == Starts::Click {
            // A click that starts it is the start, tried above.
            happenings.remove(0);
        } else {
            happenings[0] = kept.clicked(&subject);
        }
        if kept.started && next_of(&kept.now).is_some() {
            happenings.push(Happened::Time);
        }
        for happened in happenings {
            let Some(next) = send(&kept, happened) else {
                break 'tried;
            };
            last = Some(next.clone());
            if meet(next.clone(), &mut out.moments) {
                waiting.push_back(next);
            }
        }
    }
    for _ in 0..MORE_CLICKS {
        let Some(next) = last.take().and_then(|kept| {
            let click = kept.clicked(&subject);
            send(&kept, click)
        }) else {
            break;
        };
        meet(next.clone(), &mut out.moments);
        last = Some(next);
    }
    // Each value it binds once too, from where it starts.
    if let Some(kept) = out.moments.first().map(|m| m.kept.clone()) {
        for happened in events.into_iter().skip(1) {
            let Some(next) = send(&kept, happened) else {
                break;
            };
            meet(next, &mut out.moments);
        }
    }
    if left == 0 {
        out.missing = missing(&out.moments);
    }
    out.problem = problem;
    Some(out)
}

/// The key of an instance's states, from the element or its drawing.
fn key<'db>(
    db: &'db dyn Db,
    project: Project,
    owner: &Name,
    element: &Element,
) -> Option<DynamicKey<'db>> {
    let Some(Value::Str(subject)) = element.field(SUBJECT) else {
        return None;
    };
    Some(DynamicKey::new(
        db,
        project,
        element.name.namespace.clone()?,
        owner.clone(),
        subject.clone(),
    ))
}

/// What a build found of a dynamic element of a package, an instance in the
/// document tree; `None` for any other element.
pub(crate) fn found<'db>(
    db: &'db dyn Db,
    project: Project,
    element: &Element,
) -> Option<&'db Explored> {
    let key = key(db, project, &element.name.name, element)?;
    explored(db, key).as_ref()
}

/// The views a dynamic element of a package shows as a build tries it, at
/// the start, the middle and the end of each state its clock runs in:
/// what the leak check looks at. Empty for any other element.
pub(crate) fn views(db: &dyn Db, project: Project, element: &Element) -> Vec<View> {
    let Some(subject) = subject_of(element) else {
        return Vec::new();
    };
    let Some(found) = found(db, project, element) else {
        return Vec::new();
    };
    let functions =
        element.name.namespace.as_ref().and_then(|namespace| {
            Functions::of(db, project, namespace, element.name.name.as_str())
        });
    let mut out = Vec::new();
    for moment in &found.moments {
        for mut kept in looks(&moment.kept) {
            if let Some(functions) = &functions {
                kept.words = functions.words(&subject, &kept).and_then(Result::ok);
            }
            let view = kept.view(&subject);
            if !out.contains(&view) {
                out.push(view);
            }
        }
    }
    out
}

/// Where a build first found the dynamic element of a package whose drawing
/// `element` is, or `element` itself, in a state (SPEC §10.5).
fn kept_in(db: &dyn Db, project: Project, element: &Element, state: &Name) -> Option<Kept> {
    let name = &element.name.name;
    let owner = drawn_element(name.as_str());
    let key = owner
        .and_then(|owner| {
            let namespace = element.name.namespace.as_ref()?;
            Functions::of(db, project, namespace, owner.as_str())?;
            key(db, project, &owner, element)
        })
        .or_else(|| key(db, project, name, element))?;
    let found = explored(db, key).as_ref()?;
    let met = |moment: &&Moment| state_of(&moment.kept.now).as_ref() == Some(state);
    found.moments.iter().find(met).map(|m| m.kept.clone())
}

/// The view a static target shows of a dynamic element of a package in the
/// state its `static-state` names: the first in it a build tries. `element`
/// is the element or its drawing. `None` where no event a build tries
/// brings it there.
pub(crate) fn view_in(
    db: &dyn Db,
    project: Project,
    element: &Element,
    state: &Name,
) -> Option<View> {
    let kept = kept_in(db, project, element, state)?;
    Some(kept.view(&subject_of(element)?))
}

/// The body a static target shows of an inline dynamic element of a package
/// that gives its text, in the state its `static-state` names, as [`view_in`] finds it. `None`
/// for any other element, or where no event a build tries brings it there.
pub(crate) fn static_text(
    db: &dyn Db,
    project: Project,
    element: &Element,
    state: &Name,
) -> Option<Content> {
    let subject = subject_of(element)?;
    let namespace = element.name.namespace.as_ref()?;
    let functions = Functions::of(db, project, namespace, element.name.name.as_str())?;
    functions.decl.text.as_ref()?;
    let kept = kept_in(db, project, element, state)?;
    let words = functions.words(&subject, &kept.pictured())?.ok()?;
    Some(text_body(&words, element.span))
}

/// The body of an inline element that shows `text`: on one line, where its
/// other texts take its place.
fn text_body(text: &str, span: Span) -> Content {
    let text = text
        .chars()
        .map(|c| if c.is_whitespace() { '\u{a0}' } else { c })
        .collect();
    Content::node(Node::Text { text, span })
}

/// The view of a dynamic element of a package as it starts.
pub(crate) fn first_view(element: &Element) -> Option<View> {
    let subject = subject_of(element)?;
    Some(Kept::first(&subject).view(&subject))
}

/// What the drawing of a dynamic element of a package shows in a state, in
/// words, as [`view_in`] finds it, or why its package cannot say; `None`
/// where no event a build tries brings it there.
pub(crate) fn alt_in(
    db: &dyn Db,
    project: Project,
    drawing: &Element,
    state: &Name,
) -> Option<Result<Option<EcoString>, Diagnostic>> {
    let owner = drawn_element(drawing.name.name.as_str())?;
    let namespace = drawing.name.namespace.as_ref()?;
    let functions = Functions::of(db, project, namespace, owner.as_str())?;
    let subject = subject_of(drawing)?;
    let kept = kept_in(db, project, drawing, state)?;
    Some(functions.described(&subject, &kept))
}

/// Whether a package of the project draws a dynamic element.
pub(crate) fn any_drawn(db: &dyn Db, project: Project) -> bool {
    packages(db, project)
        .iter()
        .any(|p| p.manifest.dynamic.iter().any(|d| d.draw.is_some()))
}

/// Whether an element is a dynamic element that its package draws.
pub(crate) fn is_drawn(db: &dyn Db, project: Project, element: &Element) -> bool {
    element.field(SUBJECT).is_some()
        && element.name.namespace.as_ref().is_some_and(|namespace| {
            Functions::of(db, project, namespace, element.name.name.as_str())
                .is_some_and(|functions| functions.decl.draw.is_some())
        })
}

/// The states the clock of a dynamic element of a package brings it to from
/// its start, each with how long after it, its view and that half way
/// through the state, and its view half way to the last. `None` where no clock brings it to an end.
#[allow(clippy::type_complexity)]
pub(crate) fn schedule(
    db: &dyn Db,
    project: Project,
    element: &Element,
) -> Option<(Vec<(Duration, View, Option<View>)>, View)> {
    let subject = subject_of(element)?;
    let found = found(db, project, element)?;
    let timed: Vec<(Duration, &Kept)> = found
        .moments
        .iter()
        .filter(|m| m.kept.started)
        .filter_map(|m| Some((m.at?, &m.kept)))
        .collect();
    let (end, last) = timed.last()?;
    if end.is_zero() || is_timed(&last.now) {
        return None;
    }
    let (from, kept) = timed.iter().rfind(|(at, _)| *at <= *end / 2)?;
    let mut half = (*kept).clone();
    half.spent = *end / 2 - *from;
    let half = half.view(&subject);
    let moments = timed
        .iter()
        .map(|(at, kept)| {
            let later = next_of(&kept.now).map(|next| {
                let mut later = (*kept).clone();
                later.spent = next / 2;
                later.view(&subject)
            });
            (*at, kept.view(&subject), later)
        })
        .collect();
    Some((moments, half))
}

/// The views a dynamic element of a package shows as it is clicked again
/// and again, from the one it starts in to its last, where every further
/// click changes nothing. `None` where clicks bring it to no end, or where
/// something else changes it too: a clock, another start or a value it
/// binds.
pub(crate) fn clicks(db: &dyn Db, project: Project, element: &Element) -> Option<Vec<View>> {
    let subject = subject_of(element)?;
    let key = key(db, project, &element.name.name, element)?;
    let views = clicked(db, key).as_ref()?.iter().map(|k| k.view(&subject));
    Some(views.collect())
}

/// Where the clicks of [`clicks`] bring an instance, from its start.
#[salsa::tracked(returns(ref))]
fn clicked<'db>(db: &'db dyn Db, key: DynamicKey<'db>) -> Option<Vec<Kept>> {
    let element = key.element(db);
    let functions = Functions::of(db, key.project(db), key.namespace(db), element.as_str())?;
    let subject = Subject::decode(key.subject(db))?;
    if subject.starts == Starts::Other || !subject.bound.is_empty() {
        return None;
    }
    let mut now = Kept::at(subject.first.clone(), subject.starts == Starts::Shown);
    let mut met = Vec::new();
    let mut failed = false;
    for _ in 0..=MAX_EVENTS {
        if is_timed(&now.now) || met.iter().any(|m: &Kept| m.alike(&now, &subject)) {
            return None;
        }
        let mut next = now.clone();
        let click = now.clicked(&subject);
        next.happen(click, &mut |state: &Dict, event: Dict| {
            functions.on(&subject, state, event).map_err(|error| {
                failed = true;
                error.message
            })
        });
        // The build says why, where it tries the element out.
        if failed {
            return None;
        }
        let ends = next.alike(&now, &subject);
        met.push(now);
        if ends {
            return (met.len() > 1).then_some(met);
        }
        now = next;
    }
    None
}

fn subject_of(element: &Element) -> Option<Subject> {
    match element.field(SUBJECT) {
        Some(Value::Str(text)) => Subject::decode(text),
        _ => None,
    }
}

/// Where an element stands as the clock runs in a state: at its start, on
/// the way and at its end, and paused.
fn looks(kept: &Kept) -> Vec<Kept> {
    let mut out = vec![kept.clone()];
    if !kept.started || !is_timed(&kept.now) || kept.paused() {
        return out;
    }
    let spent = match next_of(&kept.now) {
        Some(next) => vec![next / 2, next.saturating_sub(Duration::from_millis(1))],
        // It runs on: a second, a minute and an hour in.
        None => [1, 61, 3661].map(Duration::from_secs).to_vec(),
    };
    for spent in spent {
        let mut later = kept.clone();
        later.spent = spent;
        out.push(later);
    }
    let mut paused = kept.clone();
    paused.now.insert(PAUSED.into(), Value::Bool(true));
    out.push(paused);
    out
}

/// The drawings of every state a build tries, each once however many
/// states draw the same primitives in other places.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(crate) struct Laid {
    /// The names of the states, with their drawing; first that of the state
    /// the element starts in.
    looks: Vec<(EcoVec<Name>, Content)>,
}

/// Draws the states of an instance, reporting what a drawing fails on.
#[salsa::tracked(returns(ref))]
pub(crate) fn laid<'db>(db: &'db dyn Db, key: DynamicKey<'db>) -> Option<Laid> {
    let element = key.element(db);
    let functions = Functions::of(db, key.project(db), key.namespace(db), element.as_str())?;
    let subject = Subject::decode(key.subject(db))?;
    let found = explored(db, key).as_ref()?;
    let first = Kept::first(&subject);
    let mut out: Vec<(EcoVec<Name>, Content)> = Vec::new();
    let all = found.moments.iter().flat_map(|m| looks(&m.kept));
    for kept in std::iter::once(first).chain(all) {
        match functions.draw(&subject, &kept) {
            Ok(content) => {
                let states = kept.states();
                let known = out
                    .iter()
                    .any(|(names, drawn)| *names == states && same_shape(drawn, &content));
                if !known {
                    out.push((states, content));
                }
            }
            Err(error) => {
                diag::report(db, error);
                return (!out.is_empty()).then_some(Laid { looks: out });
            }
        }
    }
    Some(Laid { looks: out })
}

/// Answers an event of the live runtime for a dynamic element of a package
/// (SPEC §10.5): its state after it, or the state it had, with why, where
/// the package fails or draws something the slide has no room for.
pub(crate) fn respond(
    db: &dyn Db,
    project: Project,
    namespace: &Name,
    element: &Name,
    fields: &folio_component::Instance,
    state: &StateBlob,
    event: &Event,
) -> StateBlob {
    let Some(functions) = Functions::of(db, project, namespace, element.as_str()) else {
        return state.clone();
    };
    let Some(subject) = Subject::of(fields) else {
        return state.clone();
    };
    let mut kept = Kept::decode(state).unwrap_or_else(|| Kept::first(&subject));
    let looks = match fields.field(SUBJECT) {
        Some(folio_component::Value::Str(text)) => laid(
            db,
            DynamicKey::new(
                db,
                project,
                namespace.clone(),
                element.clone(),
                text.clone(),
            ),
        )
        .as_ref(),
        _ => None,
    };
    let mut on = |now: &Dict, event: Dict| {
        let next = functions
            .on(&subject, now, event)
            .map_err(|error| error.message)?;
        if next != *now && functions.decl.draw.is_some() {
            // Its drawing is tried before it is shown, against those the
            // slide was laid out with.
            let kept = Kept::at(next.clone(), true);
            let drawn = functions
                .draw(&subject, &kept)
                .map_err(|error| error.message)?;
            let states = kept.states();
            let fits = looks.is_some_and(|laid| {
                laid.looks
                    .iter()
                    .any(|(names, drawing)| *names == states && same_shape(drawing, &drawn))
            });
            if !fits {
                return Err(eco_format!(
                    "`{element}` draws primitives in its state `{}` that it drew in none of the \
                     states tried while the slide was laid out, so the slide has no room for them",
                    states.first().map_or("", |s| s.as_str())
                ));
            }
        }
        if next != *now
            && let Some(Err(error)) = functions.words(&subject, &Kept::at(next.clone(), true))
        {
            return Err(error.message);
        }
        Ok(next)
    };
    kept.deliver(&subject, event, &mut on);
    // As the clock runs, its drawing may fail where no build drew it: the
    // last one that did not stays, and the presenter is told.
    let shown = match functions.words(&subject, &kept) {
        Some(Ok(words)) => {
            kept.words = Some(words);
            None
        }
        Some(Err(error)) => Some(error),
        None => functions.draw(&subject, &kept).err(),
    };
    kept.drew(shown.map(|e| e.message));
    kept.encode()
}

/// The state of a dynamic element kept across an edit, with the words its
/// package, as edited, gives it (SPEC §10.5): no event may follow that
/// would work them out.
pub(crate) fn reworded(
    db: &dyn Db,
    project: Project,
    namespace: &Name,
    element: &Name,
    fields: &folio_component::Instance,
    state: &StateBlob,
) -> StateBlob {
    let words = || {
        let functions = Functions::of(db, project, namespace, element.as_str())?;
        let subject = Subject::of(fields)?;
        let mut kept = Kept::decode(state)?;
        kept.words = Some(functions.words(&subject, &kept.pictured())?.ok()?);
        Some(kept.encode())
    };
    words().unwrap_or_else(|| state.clone())
}

/// Tries a dynamic element of a package out and draws its states, which
/// the first event of a live presentation would else wait for ([`laid`]).
pub(crate) fn ready(
    db: &dyn Db,
    project: Project,
    namespace: &Name,
    element: &Name,
    fields: &folio_component::Instance,
) {
    if let Some(folio_component::Value::Str(text)) = fields.field(SUBJECT) {
        let (namespace, element) = (namespace.clone(), element.clone());
        let key = DynamicKey::new(db, project, namespace, element, text.clone());
        laid(db, key);
        texts(db, key);
    }
}

/// The values a dynamic element of a package publishes under `name` as a
/// build tries it, nine at most from the least to the greatest: what a live
/// region that binds one is checked at (SPEC §10.6). Empty for any other
/// element.
pub(super) fn met(db: &dyn Db, project: Project, element: &Element, name: &str) -> Vec<Value> {
    let mut values: Vec<Value> = Vec::new();
    for view in views(db, project, element) {
        if let Some(value) = view.get(name).map(crate::package::from_plain)
            && !values.contains(&value)
        {
            values.push(value);
        }
    }
    let number = |value: &Value| match value {
        Value::Int(n) => *n as f64,
        Value::Float(n) => n.get(),
        Value::Duration(d) => d.seconds(),
        _ => 0.0,
    };
    values.sort_by(|a, b| number(a).total_cmp(&number(b)));
    let last = values.len().saturating_sub(1);
    if last < 9 {
        return values;
    }
    (0..9).map(|k| values[last * k / 8].clone()).collect()
}

/// The values it publishes under `names` in the views of a build's tries,
/// those of one view together, each once: a live region that binds several
/// values of one element is checked at those it can show at one time. Past
/// 64, a view for each value [`met`] gives. `defaults` stand for what a view
/// does not publish.
pub(super) fn met_together(
    db: &dyn Db,
    project: Project,
    element: &Element,
    names: &[EcoString],
    defaults: &[Value],
) -> Vec<Vec<Value>> {
    let mut all = vec![defaults.to_vec()];
    for view in views(db, project, element) {
        let values = names
            .iter()
            .zip(defaults)
            .map(|(name, default)| {
                let value = view.get(name).map(crate::package::from_plain);
                value.unwrap_or_else(|| default.clone())
            })
            .collect();
        if !all.contains(&values) {
            all.push(values);
        }
    }
    if all.len() <= 64 {
        return all;
    }
    let mut out = vec![defaults.to_vec()];
    for (i, name) in names.iter().enumerate() {
        for value in met(db, project, element, name) {
            if let Some(values) = all.iter().find(|values| values[i] == value)
                && !out.contains(values)
            {
                out.push(values.clone());
            }
        }
    }
    out
}

impl Vm<'_> {
    /// The body of a dynamic element of a package (SPEC §10.5): its drawing
    /// in the state it starts in, and a block for each of its content
    /// fields, in the order they are declared. `None` for an element that is
    /// not one.
    pub(super) fn dynamic(&mut self, element: &mut Element) -> EvalResult<Option<Content>> {
        let Some(namespace) = element.name.namespace.clone() else {
            return Ok(None);
        };
        let owner = element.name.name.clone();
        let (db, project) = (self.db, self.project);
        let Some(functions) = Functions::of(db, project, &namespace, owner.as_str()) else {
            return Ok(None);
        };
        let reported = |error: Diagnostic| {
            diag::report(db, error);
            Stop::Reported
        };
        let mut it = Dict::new();
        for (name, value) in element.fields.iter() {
            if !Subject::is_own(name) && encode(value).is_some() {
                it.insert(name.clone(), value.clone());
            }
        }
        let lang = project.manifest(db).project.lang.v.as_str();
        it.insert(LANG.into(), Value::Str(lang.into()));
        let first = functions
            .state(&functions.decl.init, [Value::Dict(it.clone())])
            .map_err(reported)?;
        let host = crate::db::component_host(db, project).as_ref();
        let schema = host.and_then(|host| {
            host.components()
                .find(|c| c.manifest.namespace() == namespace)?
                .element(owner.as_str())
        });
        let starts = match element.field("start") {
            Some(Value::Dict(start)) => match start.get(super::runtime::TRIGGER) {
                Some(Value::Str(trigger)) if trigger == "on-click" => Starts::Click,
                _ => Starts::Other,
            },
            // Left out, it starts on a click, as an animation does.
            _ if schema.is_some_and(|s| s.fields.iter().any(|f| f.name.as_str() == "start")) => {
                Starts::Click
            }
            _ => Starts::Shown,
        };
        let mut subject = Subject {
            it,
            first,
            starts,
            words: None,
            bound: Vec::new(),
        };
        if let Some(words) = functions.words(&subject, &Kept::first(&subject)) {
            subject.words = Some(words.map_err(reported)?);
        }
        let Some(text) = subject.encode() else {
            return Ok(None);
        };
        let span = element.span;
        if let Some(shown) = subject.words {
            element.fields.insert(SUBJECT.into(), Value::Str(text));
            return Ok(Some(text_body(&shown, span)));
        }
        let mut body = Content::new();
        if functions.decl.draw.is_some()
            && let Some(name) = drawing_name(&owner)
        {
            let kept = Kept::first(&subject);
            let alt = functions.described(&subject, &kept).map_err(reported)?;
            let mut drawing = self.part(
                &namespace,
                name,
                alt.map(|alt| ("alt", Value::Str(alt))),
                span,
            )?;
            if let Some(drawing) = drawing.last_element_mut() {
                drawing
                    .fields
                    .insert(SUBJECT.into(), Value::Str(text.clone()));
            }
            body.extend(drawing);
        }
        for field in schema.into_iter().flat_map(|s| s.fields.iter()) {
            let Some(Value::Content(content)) = element.field(field.name.as_str()) else {
                continue;
            };
            let content = content.clone();
            if content.is_empty() {
                continue;
            }
            if let Some(name) = part_name(&owner, &field.name) {
                body.extend(self.part(
                    &namespace,
                    name,
                    Some((BODY, Value::Content(content))),
                    span,
                )?);
                // Its content is in its part now: the field says only that
                // it was given.
                element.fields.insert(
                    field.name.as_str().into(),
                    Value::Array(std::iter::empty().collect()),
                );
            }
        }
        element.fields.insert(SUBJECT.into(), Value::Str(text));
        Ok(Some(body))
    }

    /// An element the core makes in a dynamic element.
    fn part(
        &mut self,
        namespace: &Name,
        name: Name,
        field: Option<(&str, Value)>,
        span: Span,
    ) -> EvalResult<Content> {
        let name = folio_component::QualifiedName::qualified(namespace.clone(), name);
        let args = field.into_iter().map(|(field, value)| Arg {
            span,
            name: Some(field.into()),
            scope: None,
            value,
            spelling: None,
        });
        self.instantiate(&name, Args::new(span, args.collect()), span)
    }

    /// What a dynamic element of a package draws in `element`, its drawing
    /// (see the module docs), for the view `shown`, or as laid out, in the
    /// state it starts in. `None` where nothing it draws was laid out for
    /// the state of the view.
    pub(super) fn dynamic_drawing(
        &mut self,
        element: &Element,
        shown: Option<&View>,
    ) -> EvalResult<Option<Content>> {
        let Some(owner) = drawn_element(element.name.name.as_str()) else {
            return Ok(None);
        };
        let Some(key) = key(self.db, self.project, &owner, element) else {
            return Ok(None);
        };
        let Some(laid) = laid(self.db, key) else {
            return Ok(None);
        };
        let mut current = 0;
        let mut now = None;
        if let Some(view) = shown {
            let functions = Functions::of(
                self.db,
                self.project,
                key.namespace(self.db),
                owner.as_str(),
            );
            let subject = subject_of(element);
            let kept = view.kept.as_ref().and_then(Kept::decode);
            let drawn = match (&functions, &subject, &kept) {
                (Some(functions), Some(subject), Some(kept)) => {
                    functions.draw(subject, &kept.pictured()).ok()
                }
                _ => None,
            };
            let same = |(states, drawing): &(EcoVec<Name>, Content)| {
                *states == view.states && drawn.as_ref().is_some_and(|d| same_shape(drawing, d))
            };
            match laid.looks.iter().position(same) {
                Some(found) => {
                    current = found;
                    now = drawn;
                }
                // One the build did not try: the nearest it did.
                None => {
                    let near = laid.looks.iter().position(|(s, _)| *s == view.states);
                    let Some(near) = near else {
                        return Ok(None);
                    };
                    current = near;
                }
            }
        }
        let mut out = Content::new();
        for (i, (states, drawing)) in laid.looks.iter().enumerate() {
            let mut drawing = match &mut now {
                Some(now) if i == current => std::mem::take(now),
                _ => drawing.clone(),
            };
            let states: Vec<&str> = states.iter().map(|s| s.as_str()).collect();
            // Two pictures of one state are never shown together, so each
            // has a name of its own.
            let look = eco_format!("{} {i}", states.join(" "));
            mark(&mut drawing, &look, i != current, element.span);
            out.extend(drawing);
        }
        Ok(Some(out))
    }

    /// `slide` with the values its dynamic elements of packages bind filled
    /// in ([`Subject::bound`]), at the ends of their ranges, from the
    /// elements `labelled` on it.
    pub(super) fn bind_dynamic(&self, slide: &mut Element, labelled: &HashMap<EcoString, Element>) {
        self.bind_fields(slide, labelled, &mut HashMap::new());
    }

    fn bind_fields(
        &self,
        element: &mut Element,
        labelled: &HashMap<EcoString, Element>,
        lists: &mut HashMap<(usize, usize), (Value, Value)>,
    ) {
        let keys: Vec<EcoString> = element.fields.iter().map(|(key, _)| key.clone()).collect();
        for key in keys {
            element
                .fields
                .update(&key, false, |value| self.bind_value(value, labelled, lists));
        }
    }

    /// In a field's content, or that of an array's items. A list shared in a
    /// value is filled in once, as a live region's are (#491): `lists` keeps
    /// it, so that no other takes its place in memory.
    fn bind_value(
        &self,
        value: &mut Value,
        labelled: &HashMap<EcoString, Element>,
        lists: &mut HashMap<(usize, usize), (Value, Value)>,
    ) {
        if !binds_value(value) {
            return;
        }
        match value {
            Value::Content(content) => {
                for element in content.elements_mut() {
                    self.bind_in(element, labelled, lists);
                }
            }
            Value::Array(items) => {
                let key = (items.storage(), items.len());
                let done = match lists.get(&key) {
                    Some((_, done)) => done.clone(),
                    None => {
                        let bound = items.iter().cloned().map(|mut item| {
                            self.bind_value(&mut item, labelled, lists);
                            item
                        });
                        let done = Value::Array(bound.collect());
                        lists.insert(key, (Value::Array(items.clone()), done.clone()));
                        done
                    }
                };
                *value = done;
            }
            _ => {}
        }
    }

    fn bind_in(
        &self,
        element: &mut Element,
        labelled: &HashMap<EcoString, Element>,
        lists: &mut HashMap<(usize, usize), (Value, Value)>,
    ) {
        if let (Some(mut subject), Some(Value::Dict(bind))) =
            (subject_of(element), element.field(BIND).cloned())
        {
            subject.bound = bind
                .iter()
                .filter_map(|(name, value)| {
                    let Value::Dict(reference) = value else {
                        return None;
                    };
                    Some((name.clone(), self.ends(reference, labelled)))
                })
                .collect();
            if let Some(text) = subject.encode() {
                element
                    .fields
                    .insert(SUBJECT.into(), Value::Str(text.clone()));
                element.fields.update(BODY, false, |body| {
                    if let Value::Content(body) = body {
                        for part in body.elements_mut() {
                            if part.field(SUBJECT).is_some() {
                                part.fields.insert(SUBJECT.into(), Value::Str(text.clone()));
                            }
                        }
                    }
                });
            }
        }
        self.bind_fields(element, labelled, lists);
    }
}

/// The content of a field of a dynamic element of a package, which its part
/// holds ([`Vm::dynamic`]).
pub(crate) fn moved<'e>(element: &'e Element, field: &str) -> Option<&'e Content> {
    let part = part_name(&element.name.name, &Name::new(field)?)?;
    let Some(Value::Content(body)) = element.field(BODY) else {
        return None;
    };
    body.nodes().iter().find_map(|node| match node {
        Node::Element(held) if held.name.name == part => match held.field(BODY) {
            Some(Value::Content(content)) => Some(content),
            _ => None,
        },
        _ => None,
    })
}

/// Whether a node is or holds a dynamic element that binds a value.
pub(super) fn binds_node(node: &Node) -> bool {
    match node {
        Node::Element(element) => binds(element),
        _ => false,
    }
}

/// Whether an element is or holds a dynamic element of a package that binds
/// a value.
pub(super) fn binds(element: &Element) -> bool {
    (element.field(SUBJECT).is_some() && matches!(element.field(BIND), Some(Value::Dict(_))))
        || element.fields.iter().any(|(_, value)| binds_value(value))
}

fn binds_value(value: &Value) -> bool {
    super::live::contents(value)
        .into_iter()
        .any(|content| content.nodes().iter().any(binds_node))
}

/// The primitives of what a package's `draw` returns, with what lies
/// between them left out. An error message for anything else.
fn primitives(content: Content) -> Result<Content, EcoString> {
    let mut out = Content::new();
    for node in content.nodes() {
        match node {
            Node::Space(_) | Node::Parbreak(_) => {}
            Node::Text { text, .. } if text.trim().is_empty() => {}
            Node::Element(element) if is_primitive(&element.name) => {
                let mut element = element.clone();
                if element.name.name.as_str() == "group"
                    && let Some(Value::Content(body)) = element.fields.get(BODY)
                {
                    let body = primitives(body.clone())?;
                    element.fields.insert(BODY.into(), Value::Content(body));
                }
                out.extend(Content::node(Node::Element(element)));
            }
            Node::Element(element) => {
                return Err(eco_format!("`{}` is not a drawing primitive", element.name));
            }
            _ => return Err("text is not a drawing primitive".into()),
        }
    }
    Ok(out)
}

/// Marks each primitive with the look it belongs to, one of the pictures
/// drawn of the states, and whether another is shown; and gives it the place
/// of the
/// dynamic element: a step that hides the element hides its drawing, and a
/// click on it finds it.
fn mark(content: &mut Content, look: &EcoString, held_back: bool, span: Span) {
    for element in content.elements_mut() {
        element.span = span;
        if element.name.name.as_str() == "group" {
            element.fields.update(BODY, false, |body| {
                if let Value::Content(body) = body {
                    mark(body, look, held_back, span);
                }
            });
            continue;
        }
        element.fields.insert(
            SHOWN_IN.into(),
            Value::Array(std::iter::once(Value::Str(look.clone())).collect()),
        );
        element
            .fields
            .insert(HELD_BACK.into(), Value::Bool(held_back));
    }
}

/// Whether two drawings hold the same primitives, which may stand in other
/// places and, for a label, show other text: a live view of one is painted
/// from the layout of the other.
fn same_shape(a: &Content, b: &Content) -> bool {
    let elements = |content: &Content| -> Vec<Element> {
        content
            .nodes()
            .iter()
            .filter_map(|node| match node {
                Node::Element(element) => Some(element.clone()),
                _ => None,
            })
            .collect()
    };
    let (a, b) = (elements(a), elements(b));
    a.len() == b.len()
        && a.iter().zip(&b).all(|(a, b)| {
            let group = a.name.name.as_str() == "group";
            a.name == b.name
                && a.kind == b.kind
                && a.label == b.label
                && a.fields.len() == b.fields.len()
                && a.fields
                    .iter()
                    .zip(b.fields.iter())
                    .all(|((name, x), (other, y))| {
                        name == other
                            && match (x, y) {
                                (Value::Content(x), Value::Content(y)) if group => same_shape(x, y),
                                // A label's words, but not whether it has
                                // any: text takes the place of text.
                                (Value::Content(x), Value::Content(y)) => {
                                    x.plain_text().trim().is_empty()
                                        == y.plain_text().trim().is_empty()
                                }
                                // Where a primitive stands.
                                (Value::Array(_), Value::Array(_)) => true,
                                (Value::Float(_), Value::Float(_)) => true,
                                (Value::Int(_), Value::Int(_)) => true,
                                (Value::Float(_), Value::Int(_)) => true,
                                (Value::Int(_), Value::Float(_)) => true,
                                (x, y) => x == y,
                            }
                    })
        })
}
