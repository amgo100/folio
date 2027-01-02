//! The interpreter: evaluates markup, expressions and patterns in a scope.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Deref;
use std::sync::Arc;

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{Abs, BODY, Body, Em, Name, QualifiedName, Ratio, Scalar, UNIVERSAL_FIELDS};
use folio_syntax::ast::{self, AstNode, Unit};
use folio_syntax::{Span, SyntaxKind, SyntaxNode};
use indexmap::IndexSet;

use super::captures::{captures, free_variables, item_syntax};
use super::content::{Content, Node, anchor};
use super::decl;
use super::element;
use super::error::{At, EvalError, EvalResult, Stop, StrResult, bail};
use super::grid;
use super::library;
use super::ops::{self, a_type};
use super::value::{
    Angle, Arg, Args, Array, Closure, Dict, Duration, Fraction, Func, ITEM, KeepTexts, Length,
    Module, NODE, Scope, Value,
};
use super::{
    Calls, Cost, Limits, MAX_NESTING, Memo, Mode, eval_file_for, globals, reachable, today,
};
use crate::component::{Kind, Reason};
use crate::db::{Db, Project, component_host, missing_source, source_file};
use crate::locate::{Frame, ItemKeys, Origin};
use crate::project::{Date, ProjectPath};
use crate::variants::condition;

/// How many steps evaluation takes between checks for cancellation: a
/// check reads an atomic flag, and this many steps take well under a
/// millisecond in an optimised build.
const CANCEL_STEPS: u64 = 1024;

/// How many bytes evaluation counts against the memory limit between
/// checks for cancellation ([`Vm::alloc`]).
const CANCEL_BYTES: u64 = 64 * 1024;

/// How much stack must be left before an expression is evaluated: enough
/// for the frames between two expressions, a call through its query
/// included, in a debug build.
pub(super) const STACK_RED_ZONE: usize = 256 * 1024;

/// How much stack must be left before a LaTeX formula is read: enough for
/// one nested [`MAX_NESTING`] deep, which takes 1 MB in a debug build.
pub(super) const TEX_RED_ZONE: usize = 1536 * 1024;

/// The size of a new stack segment.
pub(super) const STACK_SEGMENT: usize = 4 * 1024 * 1024;

/// A function of the standard library. It takes its arguments from `args`;
/// the caller reports the ones it leaves.
pub(crate) type NativeFn = fn(&mut Vm<'_>, &mut Args) -> EvalResult<Value>;

/// A `break`, `continue` or `return` on its way to the loop or function it
/// leaves.
enum Flow {
    Break(Span),
    Continue(Span),
    Return(Span, Option<Value>),
}

impl Flow {
    /// The error of a `break`, `continue` or `return` that reached a place
    /// it cannot leave: `return` outside of a function, the others outside
    /// of a loop.
    fn stray(self) -> EvalError {
        match self {
            Flow::Break(span) => EvalError::new(span, "cannot break outside of a loop"),
            Flow::Continue(span) => EvalError::new(span, "cannot continue outside of a loop"),
            Flow::Return(span, _) => EvalError::new(span, "cannot return outside of a function"),
        }
    }
}

/// The state of one evaluation: of a file, or of one closure call.
pub(crate) struct Vm<'a> {
    pub(crate) db: &'a dyn Db,
    pub(crate) project: Project,
    /// The file the code being evaluated is in, which paths are relative to.
    pub(crate) file: ProjectPath,
    mode: Mode,
    /// The depth of the call or import being evaluated, as its query is
    /// keyed: see [`Vm::exact`].
    depth: u32,
    /// The deepest call or import made so far, at least `depth`.
    pub(crate) reached: u32,
    /// Whether the closures it calls itself are called without the memo
    /// of [`super::call_closure`] (#901): set while a plot samples its
    /// functions, whose sample points move with every edit of the plot.
    /// The calls those closures make are memoised as usual, so limits,
    /// reruns and reuse are what they are elsewhere.
    pub(crate) unmemoised: bool,
    /// The limits of a call of a package's function in a live presentation
    /// (SPEC §10.5), lower than a document's: the calls it makes itself
    /// take what is left of them, and are made without the memo too.
    pub(crate) bound: Option<Limits>,
    /// The calls made without the memo, by their call, arguments, depth
    /// and mode, kept while this evaluation runs (#901).
    made: Arc<std::sync::Mutex<Made>>,
    /// Whether this evaluates a file's own code rather than a call.
    pub(crate) file_level: bool,
    pub(super) globals: &'a Scope,
    scopes: Scopes,
    limits: Limits,
    /// What this evaluation has cost so far, including the calls and
    /// imports it made.
    pub(crate) cost: Cost,
    /// The distinct calls and imports made so far, directly or through
    /// others, each counted once in `cost` ([`Vm::count_calls`]).
    calls: Calls,
    /// What the calls and imports in `calls` cost themselves, which `cost`
    /// includes.
    calls_cost: Cost,
    /// The iterations of library functions' loops over large values,
    /// which count no steps, made so far ([`Vm::tick`]).
    ticks: u64,
    flow: Option<Flow>,
    /// Whether markup turns a construct that fails into an error marker
    /// instead of failing (SPEC §12.2). It is set for a file's own markup
    /// and cleared inside code, so that an error in a function reaches the
    /// markup that called it, with its trace.
    pub(crate) recover: bool,
    /// Whether the primitives being made are a generator's, in the units
    /// of its data, which bound no coordinate (SPEC §3.2, §9.1).
    pub(super) unbounded_geometry: bool,
    /// The errors that markup turned into markers, here and in the
    /// evaluations of the files and calls this one used, for whoever uses
    /// this evaluation to report ([`Memo::recovered`]).
    /// Each error is kept once, however many imports and calls bring it.
    pub(crate) recovered: IndexSet<EvalError>,
    /// The variables that a `let` or an import that failed would have
    /// bound. Reading one fails without another error, since the failure
    /// was reported where it happened.
    poisoned: BTreeSet<EcoString>,
    /// How many rows of an equation enclose the math expression being
    /// evaluated, which may be at most [`MAX_NESTING`].
    pub(super) math_depth: u32,
    /// The origin of the elements made now: the loop iterations being
    /// evaluated, inside the open origin of a closure call (SPEC §2.3).
    pub(crate) origin: Origin,
    /// Whether the markup evaluated next is a grid's body, where pipe rows
    /// make cells (SPEC §7.4). [`Vm::markup_labelled`] takes it, so the
    /// markup nested in it is not.
    pub(super) rows: bool,
    /// Whether the loop or condition evaluated next stands directly in a
    /// grid's body, so that its bodies are that body's markup, where pipe
    /// rows make cells (SPEC §7.4, D-596-1). The loop or condition takes it
    /// before it evaluates anything else.
    row_bodies: bool,
    /// Whether the markup where pipe rows make cells is the body of such a
    /// loop or condition, where a `|---|` line cannot mark header rows.
    pub(super) nested_rows: bool,
    /// The labels of the body of the list, enum or term item whose markup
    /// is evaluated next ([`ItemBody`]): the one that ends its first line,
    /// which labels the item (SPEC §4.2, D-348-1), and those below it.
    /// [`Vm::markup_labelled`] takes it, so the markup nested in the body
    /// does not see it.
    item_body: Option<ItemBody>,
    /// Whether a block that ends an item's first line took the label there
    /// ([`Vm::item_labelled`]).
    item_label_taken: FirstLabel,
    /// The `|---|` line of the grid body being evaluated, which marks its
    /// header rows; a later row like it is a row of em dashes.
    pub(super) header_line: Option<Span>,
    /// Whether pipe rows made cells in the grid's body evaluated now.
    pub(super) made_rows: bool,
    /// Whether the call whose arguments are evaluated next is one of the
    /// built-in `grid`, whose content block is its body.
    grid_call: bool,
    /// Whether the call evaluated next stands directly in a grid's body, so
    /// that the pipe rows in the body of a `list-of` are the grid's rows,
    /// as a loop's are (SPEC §4.5, D-1328-1). [`Vm::call_args`] takes it.
    row_list: bool,
    /// The call of `list-of` or `collected` whose arguments [`Vm::args`]
    /// evaluates next.
    list_call: Option<ListCall>,
    /// Whether the arguments [`Vm::args`] evaluates next are a library
    /// function's, whose variables it reads without keeping them.
    peek_args: bool,
    /// Whether the markup evaluated next is a file's top level, whose items
    /// that read none of the file's variables are evaluated by a query of
    /// their own ([`super::eval_item`]). [`Vm::markup_labelled`] takes it,
    /// so the markup nested in those items is not.
    top_items: bool,
    /// Long strings are read once while an evaluation runs, however many
    /// calls and closures hold them (D-1838-1).
    _texts: KeepTexts,
}

/// How deeply the syntax of a markup item may nest for its query to be
/// keyed by it ([`Vm::item_on_its_own`]): far deeper than any document's
/// items, and shallow enough for the recursive hash and comparison of a
/// key to stay within the stack.
const MAX_ITEM_DEPTH: usize = 128;

/// What an error marker shows (SPEC §12.2).
const MARKER: &str = "[error]";

/// The bytes a distinct call or import counts against the memory limit,
/// once, for what the memo tables keep for it. Distinct calls may take at
/// most half the memory limit, 262,144 calls by default, so that a script
/// that makes many calls stops at a limit of their own (D-595-1).
const CALL: u64 = 1024;

/// The bytes an entry of a memo's set of calls ([`Calls`]) counts against
/// the memory limit: at least what it takes.
const CALL_ENTRY: u64 = 64;

/// Whether an element is an error marker.
fn is_marker(element: &super::content::Element) -> bool {
    element.name.namespace.is_none() && element.name.name.as_str() == "error"
}

/// The variables of an evaluation: the captured variables of a closure,
/// which cannot be assigned, and the scopes of the code, innermost last.
struct Scopes {
    captured: Scope,
    layers: Vec<BTreeMap<EcoString, Value>>,
    /// The variables, by layer and name, whose value the evaluator knows
    /// that no other value it can reach shares (D-677-1): those that an
    /// in-place sum (`x += y`) last changed and that nothing has read
    /// since. Extending one in place copies nothing, so a sum counts only
    /// what it adds; extending any other variable may copy its value, and
    /// the sum counts the copy too. Reference counts would say more, but
    /// the memo tables hold values too, differently in a fresh and an
    /// incremental compile, so they cannot decide what a script may do.
    /// A cell, so that a read through a shared borrow can record it.
    owned: RefCell<BTreeSet<(usize, EcoString)>>,
    /// The owned variables whose value something read without keeping it
    /// is still holding while other code runs, such as a comparison's left
    /// operand while its right one is evaluated, with how many such reads
    /// there are. Extending one of these copies it, as for a variable that
    /// is not owned (D-677-1).
    held: RefCell<BTreeMap<(usize, EcoString), u32>>,
}

impl Scopes {
    fn get(&self, name: &str) -> Option<&Value> {
        self.layers
            .iter()
            .rev()
            .find_map(|layer| layer.get(name))
            .or_else(|| self.captured.get(name))
    }

    fn get_mut(&mut self, name: &str) -> StrResult<&mut Value> {
        if let Some(value) = self.layers.iter_mut().rev().find_map(|l| l.get_mut(name)) {
            return Ok(value);
        }
        if self.captured.get(name).is_some() {
            return Err(eco_format!(
                "variables from outside the function are read-only and cannot be changed"
            ));
        }
        Err(eco_format!("unknown variable: {name}"))
    }

    fn define(&mut self, name: EcoString, value: Value) {
        let layer = self.layers.len().saturating_sub(1);
        self.owned.get_mut().remove(&(layer, name.clone()));
        self.layers
            .last_mut()
            .expect("there is always a scope")
            .insert(name, value);
    }

    fn push_layer(&mut self) {
        self.layers.push(BTreeMap::new());
    }

    fn pop_layer(&mut self) -> Option<BTreeMap<EcoString, Value>> {
        let layer = self.layers.pop();
        let len = self.layers.len();
        self.owned.get_mut().retain(|(at, _)| *at < len);
        self.held.get_mut().retain(|(at, _), _| *at < len);
        layer
    }

    /// The innermost layer that binds `name`.
    fn layer_of(&self, name: &str) -> Option<usize> {
        self.layers
            .iter()
            .rposition(|layer| layer.contains_key(name))
    }

    /// Whether the variable `name` is known to be the only holder of its
    /// value ([`Scopes::owned`]).
    fn owns(&self, name: &str) -> bool {
        if self.owned.borrow().is_empty() {
            return false;
        }
        self.layer_of(name).is_some_and(|layer| {
            let key = (layer, EcoString::from(name));
            self.owned.borrow().contains(&key) && !self.held.borrow().contains_key(&key)
        })
    }

    /// Records that a value read from the variable `name` without keeping
    /// it stays alive while other code runs, if the variable is owned: as
    /// long as it is held, extending the variable copies it. A variable
    /// that is not owned needs no hold, as extending it counts the copy
    /// anyway, and the extended value is the variable's alone. Give the
    /// answer to [`Scopes::release`].
    fn hold(&self, name: &str) -> Option<(usize, EcoString)> {
        if !self.owns(name) {
            return None;
        }
        let key = (self.layer_of(name)?, EcoString::from(name));
        *self.held.borrow_mut().entry(key.clone()).or_default() += 1;
        Some(key)
    }

    /// Ends a hold that [`Scopes::hold`] began.
    fn release(&self, key: Option<(usize, EcoString)>) {
        let Some(key) = key else { return };
        let mut held = self.held.borrow_mut();
        if let Some(count) = held.get_mut(&key) {
            *count -= 1;
            if *count == 0 {
                held.remove(&key);
            }
        }
    }

    /// Records that the variable `name` is the only holder of its value.
    fn own(&mut self, name: &str) {
        if let Some(layer) = self.layer_of(name) {
            self.owned.get_mut().insert((layer, EcoString::from(name)));
        }
    }

    /// Records that the variable `name` may share its value: something
    /// read it, or it was assigned a value from elsewhere.
    fn disown(&self, name: &str) {
        // Most scripts extend no variable in place: reads stay cheap.
        if self.owned.borrow().is_empty() {
            return;
        }
        if let Some(layer) = self.layer_of(name) {
            self.owned
                .borrow_mut()
                .remove(&(layer, EcoString::from(name)));
        }
    }
}

impl<'a> Vm<'a> {
    pub(crate) fn new(
        db: &'a dyn Db,
        project: Project,
        file: ProjectPath,
        mode: Mode,
        depth: u32,
        captured: Scope,
    ) -> Self {
        Self {
            db,
            project,
            file,
            mode,
            depth,
            reached: depth,
            unmemoised: false,
            bound: None,
            made: Arc::default(),
            file_level: false,
            globals: globals(db, project),
            scopes: Scopes {
                captured,
                layers: vec![BTreeMap::new()],
                owned: RefCell::default(),
                held: RefCell::default(),
            },
            limits: *project.limits(db),
            cost: Cost::default(),
            calls: Calls::new(),
            calls_cost: Cost::default(),
            ticks: 0,
            flow: None,
            recover: false,
            unbounded_geometry: false,
            recovered: IndexSet::new(),
            poisoned: BTreeSet::new(),
            math_depth: 0,
            origin: Origin::ROOT,
            rows: false,
            row_bodies: false,
            nested_rows: false,
            item_body: None,
            item_label_taken: FirstLabel::Unreached,
            header_line: None,
            made_rows: false,
            grid_call: false,
            row_list: false,
            list_call: None,
            peek_args: false,
            top_items: false,
            _texts: KeepTexts::evaluation(project.limits(db).memory),
        }
    }

    /// Counts one step against the limit, and stops evaluation every
    /// [`CANCEL_STEPS`] steps if an edit has cancelled it (SPEC §2.3).
    pub(crate) fn step(&mut self, span: Span) -> EvalResult<()> {
        self.cost.steps += 1;
        if self.cost.steps > self.limits.steps {
            return Err(steps_exceeded(span, self.limits).into());
        }
        if self.cost.steps.is_multiple_of(CANCEL_STEPS) {
            self.db.unwind_if_revision_cancelled();
        }
        Ok(())
    }

    /// Counts one iteration of a library function's loop over a large
    /// value, which counts no step, and stops evaluation every
    /// [`CANCEL_STEPS`] of them if an edit has cancelled it.
    pub(crate) fn tick(&mut self) {
        self.ticks += 1;
        if self.ticks.is_multiple_of(CANCEL_STEPS) {
            self.db.unwind_if_revision_cancelled();
        }
    }

    /// Counts bytes against the memory limit, before they are allocated.
    /// Every [`CANCEL_BYTES`] counted is also a moment to stop evaluation
    /// if an edit has cancelled it, as copying them takes time that counts
    /// no steps.
    pub(crate) fn alloc(&mut self, bytes: u64, span: Span) -> EvalResult<()> {
        let before = self.cost.bytes;
        self.cost.bytes = before.saturating_add(bytes);
        if self.cost.bytes > self.limits.memory {
            return Err(memory_exceeded(span, self.limits).into());
        }
        if before / CANCEL_BYTES != self.cost.bytes / CANCEL_BYTES {
            self.db.unwind_if_revision_cancelled();
        }
        Ok(())
    }

    /// The bytes that may still be allocated before the memory limit.
    fn remaining(&self) -> u64 {
        self.limits.memory.saturating_sub(self.cost.bytes)
    }

    /// A value's representation ([`Value::repr`]), counted against the
    /// memory limit. A value that holds one part many times can have a
    /// representation far longer than the memory it takes, so writing it
    /// stops as soon as it would exceed the limit.
    pub(crate) fn repr(&mut self, value: &Value, span: Span) -> EvalResult<EcoString> {
        // The text is written into a buffer that doubles as it grows, so
        // writing it takes up to three times its length for a moment.
        let memory = usize::try_from(self.remaining() / 3).unwrap_or(usize::MAX);
        let limit = memory.min(MAX_REPR);
        let db = self.db;
        let check = &mut || db.unwind_if_revision_cancelled();
        let Ok(repr) = value.repr_within(limit, check) else {
            if limit < memory {
                return Err(repr_too_long(span).into());
            }
            return Err(memory_exceeded(span, self.limits).into());
        };
        self.alloc(repr.len() as u64, span)?;
        Ok(repr)
    }

    /// A value shown in markup: content as is, strings as text, `none` as
    /// nothing, numbers in the language of their text, dates in their long
    /// form in the language of their text, and anything else
    /// as its code representation, counted against the memory limit. Text
    /// of the content that records no node, such as a string joined to
    /// content with `+`, is the text of the expression that shows it.
    pub(super) fn display(&mut self, value: Value, span: Span) -> EvalResult<Content> {
        Ok(match value {
            Value::None => Content::new(),
            Value::Content(content) => content
                .nodes()
                .iter()
                .map(|node| match node {
                    Node::Text { text, span: own } if own.is_detached() => Node::Text {
                        text: text.clone(),
                        span,
                    },
                    other => other.clone(),
                })
                .collect(),
            Value::Str(text) => Content::node(Node::Text { text, span }),
            // A token reference is a value for styling, not text (SPEC §5.4).
            Value::Token(name) => {
                return Err(EvalError::new(
                    span,
                    eco_format!(
                        "`tok.{name}` names a stylesheet token and cannot be shown as text"
                    ),
                )
                .with_hint("use it as the value of an `override` entry or a layout hint")
                .into());
            }
            // A published value exists only in a live presentation: `bind:`
            // and `start:` read it (SPEC §10.5), and it has no text.
            Value::Dict(dict) if super::runtime::published_parts(&dict).is_some() => {
                let (label, value) = super::runtime::published_parts(&dict).unwrap_or_default();
                return Err(EvalError::new(
                    span,
                    eco_format!(
                        "`<{label}>.{value}` is a value that a dynamic element publishes in a \
                         live presentation, and cannot be shown as text"
                    ),
                )
                .with_hint(
                    "a label has no fields; `bind:` and `start:` read published values, and \
                     static targets show the element's fallback",
                )
                .into());
            }
            other if ops::holds_token(&other) => {
                bail!(
                    span,
                    "{} holds a stylesheet token and cannot be shown as text",
                    ops::short_repr(&other)
                );
            }
            Value::Int(_) | Value::Float(_) => return self.display_number(&value, span),
            // A date in its long form, in the language of its text (#716).
            Value::Date(date) => return self.display_date(date, span),
            other => Content::node(Node::Text {
                text: self.repr(&other, span)?,
                span,
            }),
        })
    }

    /// Warns of markup that Folio reads otherwise than it likely means
    /// (#599), before it is evaluated: a number straight after `#`, which
    /// shows the number without its hash sign.
    fn markup_slips(&mut self, expr: ast::Expr<'_>) {
        match expr {
            ast::Expr::Int(_) | ast::Expr::Float(_) | ast::Expr::Numeric(_) => {
                let written = expr.to_untyped().full_text();
                let mut warning = EvalError::warning(
                    expr.span(),
                    eco_format!("`#{written}` is a number, shown without its `#`"),
                )
                .with_hint(eco_format!("write `\\#{written}` for a hash sign"));
                // `#1.` is the float `1.`: the full stop goes with it.
                if written.ends_with('.') {
                    warning = warning.with_hint("the `.` after the digits is part of the number");
                }
                self.warn(warning);
            }
            _ => {}
        }
    }

    /// Warns of markup that Folio reads otherwise than it likely means
    /// (#599), once `expr`, item `i` of `items`, has made `content`: a
    /// content block on the line after a call that made an element with
    /// an empty body, which is text rather than the body, and a `;` after
    /// code that showed nothing, which Folio shows as text where Typst
    /// ended the code at it (D-599-1).
    fn markup_slips_after(
        &mut self,
        items: &[ast::MarkupItem<'_>],
        i: usize,
        expr: ast::Expr<'_>,
        content: &Content,
    ) {
        let next = |k: usize| match items.get(i + k) {
            Some(ast::MarkupItem::Expr(expr)) => Some(*expr),
            _ => None,
        };
        if let ast::Expr::FuncCall(_) = expr
            && let (Some(ast::Expr::Space(space)), Some(ast::Expr::Text(text))) = (next(1), next(2))
            && space.to_untyped().full_text().contains('\n')
            && text.get().starts_with('[')
            && let Some(element) = content.as_element()
            && element
                .field(BODY)
                .is_none_or(|body| matches!(body, Value::Content(b) if b.is_empty()))
            && crate::model::schema(self.db, self.project, &element.name)
                .is_some_and(|schema| !matches!(schema.body, Body::None))
        {
            self.warn(
                EvalError::warning(
                    text.span(),
                    "this `[` is text, not the body of the call on the line before",
                )
                .with_hint("start the body on the call's line: `#name(..)[`"),
            );
        }
        let statement = matches!(
            expr,
            ast::Expr::LetBinding(_)
                | ast::Expr::DestructAssignment(_)
                | ast::Expr::ModuleImport(_)
                | ast::Expr::ModuleInclude(_)
        );
        if content.is_empty()
            && !statement
            && let Some(ast::Expr::Text(text)) = next(1)
            && text.get().starts_with(';')
        {
            self.warn(
                EvalError::warning(
                    text.span(),
                    "this `;` is text, shown after the code before it",
                )
                .with_hint(
                    "Folio does not end code at a `;` in markup; leave it out, or write the \
                         code in `#{ .. }`",
                ),
            );
        }
    }

    /// Reports a warning, which stops nothing: evaluation goes on as
    /// written (`EvalError::warning`).
    pub(super) fn warn(&mut self, warning: EvalError) {
        self.recovered.insert(warning);
    }

    /// A number shown in markup: a `script-number` element, which the text stage
    /// writes in the language of its text, in the text's own font, with
    /// the language's decimal marker, a true minus and the shorter of its
    /// plain and power-of-ten forms, a float rounded to 15 significant
    /// figures first (D-575-1, D-575-2, D-324-2). A float that is not
    /// finite has no such form and keeps its code representation.
    fn display_number(&mut self, value: &Value, span: Span) -> EvalResult<Content> {
        let number = match value {
            Value::Int(n) => folio_math::Number::from_int(*n),
            Value::Float(f) => {
                // Rounding to as many figures as every float holds hides
                // the error of binary arithmetic: `0.1 + 0.2` is `0.3`.
                // Rust writes the digits itself, the same on every
                // platform. Next to the largest float, rounding up can
                // overflow; the float is then written as it is.
                let rounded = format!("{:.14e}", f.get())
                    .parse::<f64>()
                    .ok()
                    .filter(|r| r.is_finite())
                    .unwrap_or(f.get());
                match folio_math::Number::from_float(rounded) {
                    Some(number) => number,
                    None => {
                        return Ok(Content::node(Node::Text {
                            text: self.repr(value, span)?,
                            span,
                        }));
                    }
                }
            }
            _ => unreachable!("only numbers are displayed as numbers"),
        };
        let literal = eco_format!("{number}");
        let text = crate::locale::number_text(&number, &folio_math::NumberFormat::POINT);
        // The literal and the text are what the number's representation
        // was, which the memory limit counts (SPEC §4.4).
        self.alloc((literal.len() + text.len()) as u64, span)?;
        let body = Content::node(Node::Text { text, span });
        self.builtin(
            super::content::SCRIPT_NUMBER,
            [
                ("value", Value::Str(literal)),
                ("body", Value::Content(body)),
            ],
            span,
        )
    }

    /// A date shown in markup: a `script-date` element, which the text
    /// stage writes in the long form of the language of its text (SPEC
    /// §4.4, #716). Its body is the long form in the document's language,
    /// for the stages that read content as plain text.
    fn display_date(&mut self, date: Date, span: Span) -> EvalResult<Content> {
        let text = self.date_text(date, None, span)?;
        let value = eco_format!("{date}");
        self.alloc(value.len() as u64, span)?;
        let body = Content::node(Node::Text { text, span });
        self.builtin(
            super::content::SCRIPT_DATE,
            [("value", Value::Str(value)), ("body", Value::Content(body))],
            span,
        )
    }

    /// A date as text in the document's language (`project.lang`; SPEC
    /// §4.4, D-594-1): in a named form or by a pattern (`form`, with the
    /// span of the argument that gave it), by default in its long form.
    pub(super) fn date_text(
        &mut self,
        date: Date,
        form: Option<(EcoString, Span)>,
        span: Span,
    ) -> EvalResult<EcoString> {
        use crate::locale::{DATE_FIELDS, DATE_FORMS, PatternError, date_form, date_pattern};
        let lang = document_lang(self.db, self.project);
        let quoted = |names: &[&str], open: &str, close: &str| {
            names
                .iter()
                .map(|n| eco_format!("`{open}{n}{close}`"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let Some((form, at)) = form else {
            let text = date_form(date, lang, "long").expect("the long form exists");
            self.alloc(text.len() as u64, span)?;
            return Ok(text);
        };
        if !form.contains('[') {
            return match date_form(date, lang, &form) {
                Some(text) => {
                    self.alloc(text.len() as u64, span)?;
                    Ok(text)
                }
                None => Err(EvalError::new(
                    at,
                    eco_format!("`{}` is not a form of a date", shortened(&form)),
                )
                .with_hint(eco_format!(
                    "write one of {}, or a pattern such as `\"[day] [month] [year]\"`",
                    quoted(&DATE_FORMS, "\"", "\"")
                ))
                .into()),
            };
        }
        // No field writes more than twice its own length, and other text is
        // written as it is, so this bounds the text before it is made.
        self.alloc(2 * form.len() as u64 + 16, span)?;
        date_pattern(date, lang, &form).map_err(|error| {
            let message = match error {
                PatternError::Unclosed => eco_format!("a `[` in the pattern is not closed"),
                PatternError::Field(field) => {
                    eco_format!("`[{}]` is not a field of a date", shortened(&field))
                }
            };
            EvalError::new(at, message)
                .with_hint(eco_format!(
                    "the fields are {}; write `[[` for a `[`",
                    quoted(&DATE_FIELDS, "[", "]")
                ))
                .into()
        })
    }

    /// What this evaluation cost itself, without the calls and imports it
    /// made, and those calls and imports, for its memo.
    pub(crate) fn costs(&mut self) -> (Cost, Arc<Calls>) {
        let own = self.cost.minus(self.calls_cost);
        (own, Arc::new(std::mem::take(&mut self.calls)))
    }

    /// Counts a call or import whose memo is `memo` and whose key is `key`
    /// against the limits: what it and each of the calls and imports it made
    /// cost themselves, each only the first time this evaluation uses it.
    /// The number of distinct calls and imports has a limit of its own.
    fn count_calls<T>(&mut self, key: u128, memo: &Memo<T>, span: Span) -> EvalResult<()> {
        if self.calls.contains_key(&key) {
            return Ok(());
        }
        // A call counts what the memo tables keep for it too, once: the
        // entries of the calls it made already include it.
        let entry = memo.own.plus(Cost {
            steps: 0,
            bytes: CALL,
        });
        self.calls.insert(key, entry);
        let mut added = entry;
        let mut new = 1u64;
        for (&call, &cost) in memo.calls.iter() {
            if let std::collections::btree_map::Entry::Vacant(entry) = self.calls.entry(call) {
                entry.insert(cost);
                added = added.plus(cost);
                new += 1;
            }
        }
        self.calls_cost = self.calls_cost.plus(added);
        // Looking through the set takes a step per call in it, and this
        // evaluation's memo keeps the calls it adds; both are this
        // evaluation's own cost, not the calls'.
        let merging = Cost {
            steps: memo.calls.len() as u64,
            bytes: new.saturating_mul(CALL_ENTRY),
        };
        let limit = self.call_limit();
        if self.calls.len() as u64 > limit {
            // Counted without a check, so that what this evaluation reports
            // stays whole; the limit on calls is the error to show.
            self.cost = self.cost.plus(added.plus(merging));
            return Err(EvalError::new(
                span,
                eco_format!("evaluation made more than {limit} different calls"),
            )
            .with_hint(
                "a call with the same arguments is reused and counts once; \
                 check for a function that keeps being called with new arguments",
            )
            .into());
        }
        self.charge(added.plus(merging), span)
    }

    /// Whether a markup item at a file's top level is evaluated by a query
    /// of its own ([`super::eval_item`]), so that an edit elsewhere in the
    /// file reuses it (#622): an item of a kind that is worth a query, a
    /// call, an equation, a heading or a list item, that uses no variable
    /// of the file, nor one whose binding failed, and binds none where it
    /// stands. It then reads nothing that the items before it bound and
    /// changes nothing that the items after it read: what it evaluates to
    /// depends on its syntax, the globals and the files and data it reads,
    /// as the query's are.
    fn item_on_its_own(&self, expr: ast::Expr<'_>) -> bool {
        if !matches!(
            expr,
            ast::Expr::FuncCall(_)
                | ast::Expr::Equation(_)
                | ast::Expr::Heading(_)
                | ast::Expr::ListItem(_)
                | ast::Expr::EnumItem(_)
                | ast::Expr::TermItem(_)
        ) {
            return false;
        }
        // Its query is keyed by its syntax, which is hashed and compared
        // recursively: deeply nested syntax is evaluated in place.
        if expr.to_untyped().height() > MAX_ITEM_DEPTH {
            return false;
        }
        let syntax = item_syntax(expr.to_untyped());
        !syntax.binds
            && syntax
                .free
                .iter()
                .all(|name| self.scopes.get(name).is_none() && !self.poisoned.contains(name))
    }

    /// Evaluates a markup item at a file's top level by its query
    /// ([`super::eval_item`]), for all variants first and then for this
    /// evaluation's if it read `variant`, and counts what it cost, as a
    /// call's cost is counted: what it cost itself, and the calls and
    /// imports it made, each once. A limit that it and the rest of the file
    /// reach together is an error at the item.
    fn memo_item(&mut self, expr: ast::Expr<'_>) -> EvalResult<Content> {
        let node = expr.to_untyped().clone();
        let shared = super::eval_item(
            self.db,
            self.project,
            self.file.clone(),
            node.clone(),
            self.origin,
            self.depth,
            Mode::Shared,
        );
        let memo = match (&shared.outcome, &self.mode) {
            (Err(Stop::NeedsVariant), Mode::Variant(..)) => super::eval_item(
                self.db,
                self.project,
                self.file.clone(),
                node,
                self.origin,
                self.depth,
                self.mode.clone(),
            ),
            _ => shared,
        };
        // An item that failed, or whose markup recovered from an error, is
        // evaluated again in place: its errors' hints may name the file's
        // variables, and a limit it reached is reached where the file's
        // counts say, as before. What an item without errors evaluates to
        // depends only on its syntax, the globals and what it reads.
        match &memo.outcome {
            // It read `variant` in an evaluation for every variant: so does
            // the file, which is evaluated again for its variant.
            Err(Stop::NeedsVariant) => return Err(Stop::NeedsVariant),
            Err(_) => return self.markup_expr(expr),
            Ok(_) if !memo.recovered.is_empty() => return self.markup_expr(expr),
            Ok(_) => {}
        }
        self.reached = self.reached.max(memo.reached);
        self.count_item(memo, expr.span())?;
        memo.outcome.clone()
    }

    /// Counts a markup item evaluated by its query against the limits:
    /// what it cost itself, which includes looking through the calls and
    /// imports it made, and each of those the first time this evaluation
    /// uses it. Unlike a call, the item itself is not one of the distinct
    /// calls the limit on them counts.
    fn count_item<T>(&mut self, memo: &Memo<T>, span: Span) -> EvalResult<()> {
        let mut added = Cost::default();
        let mut new = 0u64;
        for (&call, &cost) in memo.calls.iter() {
            if let std::collections::btree_map::Entry::Vacant(entry) = self.calls.entry(call) {
                entry.insert(cost);
                added = added.plus(cost);
                new += 1;
            }
        }
        self.calls_cost = self.calls_cost.plus(added);
        // Looking through the item's calls takes a step per call, and this
        // evaluation's memo keeps the ones it adds, as for a call's.
        let merging = Cost {
            steps: memo.calls.len() as u64,
            bytes: new.saturating_mul(CALL_ENTRY),
        };
        let limit = self.call_limit();
        if self.calls.len() as u64 > limit {
            self.cost = self.cost.plus(memo.own.plus(added).plus(merging));
            return Err(EvalError::new(
                span,
                eco_format!("evaluation made more than {limit} different calls"),
            )
            .with_hint(
                "a call with the same arguments is reused and counts once; \
                 check for a function that keeps being called with new arguments",
            )
            .into());
        }
        self.charge(memo.own.plus(added).plus(merging), span)
    }

    /// Evaluates a markup item at a file's top level for its query
    /// ([`super::eval_item`]), as the file's own markup would: errors in
    /// its markup become markers, and a `break`, `continue` or `return`
    /// that reaches it fails it.
    pub(crate) fn top_item(&mut self, expr: ast::Expr<'_>) -> EvalResult<Content> {
        self.recover = true;
        self.file_level = true;
        let content = self.markup_expr(expr)?;
        if let Some(flow) = self.flow.take() {
            return Err(flow.stray().into());
        }
        Ok(content)
    }

    /// The most distinct calls and imports an evaluation may make.
    fn call_limit(&self) -> u64 {
        (self.limits.memory / (2 * CALL)).max(1)
    }

    /// Counts what a call or import cost against the limits.
    fn charge(&mut self, cost: Cost, span: Span) -> EvalResult<()> {
        self.cost.steps = self.cost.steps.saturating_add(cost.steps);
        if self.cost.steps > self.limits.steps {
            return Err(steps_exceeded(span, self.limits).into());
        }
        self.alloc(cost.bytes, span)
    }

    fn define(&mut self, name: EcoString, value: Value) {
        self.scopes.define(name, value);
    }

    pub(super) fn enter(&mut self) {
        self.scopes.push_layer();
    }

    pub(super) fn exit(&mut self) {
        self.scopes.pop_layer();
    }

    /// Evaluates a file's markup into a module.
    pub(crate) fn module(&mut self, markup: ast::Markup<'_>, name: &str) -> EvalResult<Module> {
        self.top_items = true;
        let content = self.markup(markup)?;
        // A file's markup recovers, so it reported a stray `break`,
        // `continue` or `return` and went on, leaving none here. Should one
        // reach this point anyway, it fails the file rather than vanishing.
        if let Some(flow) = self.flow.take() {
            return Err(flow.stray().into());
        }
        let scope = self.scopes.pop_layer().unwrap_or_default();
        let failed = std::mem::take(&mut self.poisoned);
        Ok(Module::partial(name, scope.into(), content, failed))
    }

    /// Binds a closure's parameters to the arguments and evaluates its body.
    pub(crate) fn closure_body(&mut self, closure: &Closure, mut args: Args) -> EvalResult<Value> {
        let Some(syntax) = closure.node().cast::<ast::Closure<'_>>() else {
            bail!(args.span, "this function cannot be called");
        };
        if let Some(name) = closure.name() {
            self.define(name.clone(), Value::Func(Func::Closure(closure.clone())));
        }
        let params: Vec<ast::Param<'_>> = syntax.params().children().collect();
        let mut defaults = closure.defaults().iter();
        for (i, param) in params.iter().enumerate() {
            match *param {
                ast::Param::Pos(pattern) => {
                    let Some(arg) = args.eat() else {
                        bail!(args.span, "missing argument: {}", pattern_name(pattern));
                    };
                    self.pattern(pattern, arg.value, true)?;
                }
                ast::Param::Named(named) => {
                    let default = defaults.next().cloned().unwrap_or_default();
                    let value = args.named::<Value>(named.name().get())?.unwrap_or(default);
                    self.define(named.name().get().clone(), value);
                }
                ast::Param::Spread(spread) => {
                    // The sink leaves the positional arguments that later
                    // positional parameters take, and the named ones that
                    // later named parameters take.
                    let later = &params[i + 1..];
                    let keep_pos = later
                        .iter()
                        .filter(|p| matches!(p, ast::Param::Pos(_)))
                        .count();
                    let keep_named: Vec<&str> = later
                        .iter()
                        .filter_map(|p| match p {
                            ast::Param::Named(n) => Some(n.name().get().as_str()),
                            _ => None,
                        })
                        .collect();
                    let sink = args.take_sink(keep_pos, &keep_named);
                    if let Some(ident) = spread.sink_ident() {
                        self.define(ident.get().clone(), Value::Args(sink));
                    }
                }
            }
        }
        args.finish()?;
        let value = self.expr(syntax.body())?;
        match self.flow.take() {
            Some(Flow::Return(_, value)) => Ok(value.unwrap_or_default()),
            Some(flow) => Err(flow.stray().into()),
            None => Ok(value),
        }
    }

    // ---- Markup ----

    /// Evaluates markup. A label at its end that has no element to attach
    /// to, or that follows an inline formula, is an error.
    pub(super) fn markup(&mut self, markup: ast::Markup<'_>) -> EvalResult<Content> {
        let (content, label) = self.markup_labelled(markup)?;
        if let Some(label) = label {
            let error = if last_element(&content).is_some_and(is_inline_math) {
                super::math::inline_formula_label(label.span())
            } else {
                label_without_element(label.span())
            };
            self.tolerate(error)?;
        }
        Ok(content)
    }

    /// Evaluates markup, and returns a label at its end that has no element
    /// before it, or that follows an inline formula, which it cannot label
    /// (D-700-1), for the heading, list item or cell around it to take.
    pub(super) fn markup_labelled<'s>(
        &mut self,
        markup: ast::Markup<'s>,
    ) -> EvalResult<(Content, Option<ast::Label<'s>>)> {
        let rows = std::mem::replace(&mut self.rows, false);
        let top = std::mem::replace(&mut self.top_items, false);
        let item_label = self.item_body.take();
        let mut out = Content::new();
        let items: Vec<ast::MarkupItem<'s>> = markup.items().collect();
        // In a grid's body, the pipe rows of consecutive lines are evaluated
        // together, as one run; `skip` passes over the rest of a run.
        let mut skip = 0;
        let mut after_run = false;
        for (i, &item) in items.iter().enumerate() {
            if i < skip {
                continue;
            }
            if !matches!(
                item,
                ast::MarkupItem::Expr(ast::Expr::Space(_) | ast::Expr::Label(_))
            ) {
                after_run = false;
            }
            let expr = match item {
                ast::MarkupItem::Expr(expr) => expr,
                // `check_source` reports the error.
                ast::MarkupItem::Error(node) => {
                    if !self.recover {
                        return Err(Stop::Reported);
                    }
                    out.extend(self.marker("this does not parse".into(), node.span())?);
                    continue;
                }
            };
            if let ast::Expr::Label(label) = expr {
                out.trim_end_spaces();
                // In an item's body, the label that ends its first line is
                // the item's, and one on a line of its own below is an
                // error that says where to write it (D-348-1).
                if let Some(body) = &item_label {
                    let last = last_element(&out);
                    // A block before the label keeps it, as a figure or a
                    // display does in a cell (SPEC §7.4).
                    let block = last.is_some_and(|e| {
                        crate::model::is_block(e.kind) && !is_item(e) && e.label.is_none()
                    });
                    // The construct the label was for failed, and was
                    // reported; neither it nor the item takes the label.
                    let failed = last.is_some_and(is_marker);
                    // A block that has a label already: the normal path says so.
                    let labelled_block = last.is_some_and(|e| {
                        crate::model::is_block(e.kind) && !is_item(e) && e.label.is_some()
                    });
                    if body.first == Some(label.span()) && labelled_block {
                        self.item_label_taken = FirstLabel::Block;
                    } else if body.first == Some(label.span()) {
                        self.item_label_taken = if failed {
                            FirstLabel::Failed
                        } else if block {
                            if let Some(element) = out.last_element_mut() {
                                element.label = Some(label.get().into());
                            }
                            FirstLabel::Block
                        } else {
                            FirstLabel::Item
                        };
                        continue;
                    }
                    // On a line of its own after a sub-item or text, it
                    // labels nothing; after another element, it labels that
                    // element, as anywhere.
                    let after_item = last.is_none_or(is_item);
                    if body.own_line.contains(&label.span()) && after_item {
                        let hint = item_hint(body.first.is_some(), self.item_label_taken);
                        self.tolerate(
                            EvalError::new(
                                label.span(),
                                "a label on a line of its own in an item labels nothing",
                            )
                            .with_hint(hint),
                        )?;
                        continue;
                    }
                }
                // After a run of pipe rows, the last element may be an empty
                // cell that fills a short row; a cell's label goes in it.
                if after_run {
                    self.tolerate(
                        EvalError::new(label.span(), "a label after a pipe row has no cell")
                            .with_hint("write it in the cell it labels: `| a <label> |`"),
                    )?;
                    continue;
                }
                // A heading's line ends at its label: text after the label
                // on the same line is not the heading's (D-521-1).
                if let Some(rest) = after_heading_label(markup.to_untyped(), label.span()) {
                    self.tolerate(
                        EvalError::new(rest, "a heading ends at its label")
                            .with_hint("move the label to the end of the heading's line"),
                    )?;
                }
                let trailing = items[i + 1..]
                    .iter()
                    .all(|item| matches!(item, ast::MarkupItem::Expr(ast::Expr::Space(_))));
                match out.last_element_mut() {
                    // The construct the label was for failed, and was
                    // reported; a reference to the label must not find its
                    // marker.
                    Some(element) if is_marker(element) => {}
                    Some(element) if element.label.is_some() => {
                        self.tolerate(EvalError::new(
                            label.span(),
                            "this element already has a label",
                        ))?;
                    }
                    // A label after an inline formula labels nothing
                    // (D-700-1). One that ends the markup is left for the
                    // cell, item or heading around it, as after any inline
                    // element; `markup` reports it where nothing takes it.
                    Some(element) if is_inline_math(element) => {
                        if trailing {
                            return Ok((out, Some(label)));
                        }
                        self.tolerate(super::math::inline_formula_label(label.span()))?;
                    }
                    Some(element) => element.label = Some(label.get().into()),
                    None => {
                        if trailing {
                            return Ok((out, Some(label)));
                        }
                        // In an item, it ends text below the first line.
                        if let Some(body) = item_label
                            .as_ref()
                            .filter(|b| b.later.contains(&label.span()))
                        {
                            self.tolerate(
                                EvalError::new(
                                    label.span(),
                                    "only a label that ends an item's first line labels it",
                                )
                                .with_hint(item_hint(body.first.is_some(), self.item_label_taken)),
                            )?;
                            continue;
                        }
                        self.tolerate(label_without_element(label.span()))?;
                    }
                }
                continue;
            }
            self.markup_slips(expr);
            let evaluated = match expr {
                ast::Expr::TableRow(_) if rows => {
                    let run = row_run(&items[i..]);
                    skip = i + run.1;
                    after_run = true;
                    self.nest(|vm| vm.row_run(&run.0))
                }
                // A loop or condition directly in a grid's body: its bodies
                // are the grid's body too (D-596-1).
                // Content for some variants there is chosen here, as a
                // condition on `variant` is, so that its rows and cells are
                // the grid's in the variants it names (D-596-2).
                ast::Expr::FuncCall(call)
                    if rows
                        && is_variant_call(call)
                        && self.scopes.get(&callee_name(call)).is_none()
                        && !self.poisoned.contains(&callee_name(call)) =>
                {
                    self.nest(|vm| vm.variant_rows(call))
                }
                ast::Expr::ForLoop(_) | ast::Expr::WhileLoop(_) | ast::Expr::Conditional(_)
                    if rows =>
                {
                    self.row_bodies = true;
                    let result = self.markup_expr(expr);
                    self.row_bodies = false;
                    result
                }
                // A list of instances there, whose body's rows are the
                // grid's, once for each instance.
                ast::Expr::FuncCall(call) if rows && !callee_name(call).is_empty() => {
                    self.row_list = true;
                    let result = self.markup_expr(expr);
                    self.row_list = false;
                    result
                }
                _ if top && self.item_on_its_own(expr) => self.memo_item(expr),
                _ => self.markup_expr(expr),
            };
            let content = match evaluated {
                // A file's own markup is in no loop or function (code turns
                // recovery off), so a `break`, `continue` or `return` that
                // reaches it fails the construct it came from, and the
                // markup goes on (SPEC §12.2).
                Ok(_) if self.recover && self.flow.is_some() => {
                    let flow = self.flow.take().expect("checked above");
                    self.recover_from(flow.stray().into(), expr)?
                }
                Ok(content) => content,
                Err(stop) => self.recover_from(stop, expr)?,
            };
            self.markup_slips_after(&items, i, expr, &content);
            // Content placed here is copied node by node, and the stages
            // after evaluation set what it holds here (D-1782-1).
            self.alloc(content.placed_size(), expr.span())?;
            out.extend(content);
            if self.flow.is_some() {
                break;
            }
        }
        Ok((out, None))
    }

    /// Evaluates the body of a list, enum or term item, and returns the
    /// label that ends its first line, which labels the item, whatever
    /// inline content stands before it on that line (SPEC §4.2, D-348-1):
    /// `+ See *this* <a>` labels the item. A block before it, a figure or a
    /// display, keeps it. A label at the end of a body of one line is the
    /// same label.
    fn item_labelled<'s>(
        &mut self,
        markup: ast::Markup<'s>,
    ) -> EvalResult<(Content, Option<ast::Label<'s>>)> {
        let body = item_body(markup);
        let first = body.first.and_then(|span| {
            markup
                .to_untyped()
                .children()
                .find(|child| child.span() == span)
                .and_then(|child| child.cast::<ast::Label<'s>>())
        });
        self.item_body = Some(body);
        // Nested items keep their own record of it.
        let outer = std::mem::replace(&mut self.item_label_taken, FirstLabel::Unreached);
        let result = self.markup_labelled(markup);
        let taken = std::mem::replace(&mut self.item_label_taken, outer);
        let (content, trailing) = result?;
        // A block that ends the first line took its label, or the construct
        // before it failed.
        let had_first = first.is_some();
        let first = first.filter(|_| taken == FirstLabel::Item);
        let had_first = had_first && taken != FirstLabel::Unreached;
        // A label that ends a later line of the body, after text, labels
        // nothing: only the first line's labels the item.
        if let Some(label) = trailing {
            // After an inline formula, it would label nothing anywhere.
            let error = if last_element(&content).is_some_and(is_inline_math) {
                super::math::inline_formula_label(label.span())
            } else {
                EvalError::new(
                    label.span(),
                    "only a label that ends an item's first line labels it",
                )
                .with_hint(item_hint(had_first, taken))
            };
            self.tolerate(error)?;
        }
        Ok((content, first))
    }

    /// Whether a `break`, `continue` or `return` was reached.
    pub(super) fn flow_is_set(&self) -> bool {
        self.flow.is_some()
    }

    /// Records an error in markup that need not stop it: a file's own
    /// markup reports it and goes on, and markup inside code fails.
    pub(super) fn tolerate(&mut self, error: EvalError) -> EvalResult<()> {
        if !self.recover {
            return Err(error.into());
        }
        self.recovered.insert(error);
        Ok(())
    }

    /// Turns a construct of a file's markup that failed into an error
    /// marker in its place (SPEC §12.2), or passes the failure on: in
    /// markup inside code; when the evaluation must start again for the
    /// build's variant; and when the step or memory limit was exceeded,
    /// since everything after it would fail too. The depth limit is
    /// recovered from: the constructs after the one that went too deep
    /// start again at the file's depth. The variables that a failed `let` or
    /// import would have bound are poisoned, so their uses fail without
    /// errors of their own.
    /// Whether evaluation has run past one of its limits (steps, memory or
    /// call depth), after which nothing recovers from an error.
    pub(super) fn exhausted(&self) -> bool {
        self.cost.steps > self.limits.steps
            || self.cost.bytes > self.limits.memory
            || self.calls.len() as u64 > self.call_limit()
    }

    fn recover_from(&mut self, stop: Stop, expr: ast::Expr<'_>) -> EvalResult<Content> {
        let exhausted = self.exhausted();
        if !self.recover || exhausted {
            return Err(stop);
        }
        let message: EcoString = match stop {
            Stop::NeedsVariant => return Err(stop),
            Stop::Error(error) => {
                let message = error.message.clone();
                self.recovered.insert(*error);
                message
            }
            Stop::Reported if expr.to_untyped().diagnosis().errors => "this does not parse".into(),
            Stop::Reported => "this depends on something that failed".into(),
        };
        match expr {
            ast::Expr::LetBinding(binding) => {
                for ident in binding.kind().bindings() {
                    self.poisoned.insert(ident.get().clone());
                }
            }
            ast::Expr::ModuleImport(import) => {
                if let Some(name) = import.new_name() {
                    self.poisoned.insert(name.get().clone());
                }
                match import.imports() {
                    Some(ast::Imports::Items(items)) => {
                        for item in items.iter() {
                            self.poisoned.insert(item.bound_name().get().clone());
                        }
                    }
                    None if import.new_name().is_none() => {
                        if let Ok(name) = import.bare_name() {
                            self.poisoned.insert(name);
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        // A failed construct leaves no `break`, `continue` or `return`.
        self.flow = None;
        self.marker(message, expr.span())
    }

    /// An error marker for a construct that failed with a message.
    fn marker(&mut self, message: EcoString, span: Span) -> EvalResult<Content> {
        // Text without a node stands for the marker, whose span is the
        // construct's.
        let body = Content::node(Node::Text {
            text: MARKER.into(),
            span: Span::detached(),
        });
        self.builtin(
            "error",
            [("message", Value::Str(message)), ("body", body.into())],
            span,
        )
    }

    fn markup_expr(&mut self, expr: ast::Expr<'_>) -> EvalResult<Content> {
        let content = self.nest(|vm| vm.markup_expr_inner(expr))?;
        if content.depth() > MAX_NESTING {
            return Err(nesting_exceeded(expr.span(), "content is").into());
        }
        Ok(content)
    }

    fn markup_expr_inner(&mut self, expr: ast::Expr<'_>) -> EvalResult<Content> {
        let span = expr.span();
        let text = |text: EcoString| Content::node(Node::Text { text, span });
        Ok(match expr {
            ast::Expr::Text(t) => {
                self.step(span)?;
                text(t.get().clone())
            }
            ast::Expr::Space(_) => Content::node(Node::Space(span)),
            ast::Expr::Linebreak(_) => Content::node(Node::Linebreak(span)),
            ast::Expr::Parbreak(_) => Content::node(Node::Parbreak(span)),
            ast::Expr::Escape(e) => text(e.get().into()),
            ast::Expr::Shorthand(s) => text(s.get().into()),
            ast::Expr::SmartQuote(q) => Content::node(Node::Quote {
                double: q.double(),
                span,
            }),
            ast::Expr::Strong(s) => {
                self.step(span)?;
                let body = self.markup(s.body())?;
                self.builtin("strong", [("body", body.into())], span)?
            }
            ast::Expr::Emph(e) => {
                self.step(span)?;
                let body = self.markup(e.body())?;
                self.builtin("emph", [("body", body.into())], span)?
            }
            ast::Expr::Raw(raw) => {
                self.step(span)?;
                let lines: Vec<&str> = raw.lines().map(|l| l.get().as_str()).collect();
                let mut fields = vec![
                    ("text", Value::Str(lines.join("\n").into())),
                    ("block", Value::Bool(raw.block())),
                ];
                if let Some(lang) = raw.lang() {
                    fields.push(("lang", Value::Str(lang.get().clone())));
                }
                self.builtin("raw", fields, span)?
            }
            ast::Expr::Link(link) => {
                self.step(span)?;
                self.builtin("link", [("dest", Value::Str(link.get().clone()))], span)?
            }
            ast::Expr::Ref(r) => {
                self.step(span)?;
                let mut fields = vec![("target", Value::Label(r.target().into()))];
                if let Some(supplement) = r.supplement() {
                    fields.push(("supplement", self.markup(supplement.body())?.into()));
                }
                self.builtin("ref", fields, span)?
            }
            ast::Expr::Heading(heading) => {
                self.step(span)?;
                let (body, label) = self.markup_labelled(heading.body())?;
                let level = i64::try_from(heading.depth().get()).unwrap_or(i64::MAX);
                labelled(
                    self.builtin(
                        "heading",
                        [("level", Value::Int(level)), ("body", body.into())],
                        span,
                    )?,
                    label,
                )
            }
            ast::Expr::ListItem(item) => {
                self.step(span)?;
                let (body, label) = self.item_labelled(item.body())?;
                labelled(
                    self.builtin("list-item", [("body", body.into())], span)?,
                    label,
                )
            }
            ast::Expr::EnumItem(item) => {
                self.step(span)?;
                let (body, label) = self.item_labelled(item.body())?;
                let mut fields = Vec::new();
                if let Some(number) = item.number() {
                    fields.push((
                        "number",
                        Value::Int(i64::try_from(number).unwrap_or(i64::MAX)),
                    ));
                }
                fields.push(("body", body.into()));
                labelled(self.builtin("enum-item", fields, span)?, label)
            }
            ast::Expr::TermItem(item) => {
                self.step(span)?;
                let term = self.markup(item.term())?;
                let (description, label) = self.item_labelled(item.description())?;
                labelled(
                    self.builtin(
                        "terms-item",
                        [("term", term.into()), ("body", description.into())],
                        span,
                    )?,
                    label,
                )
            }
            // Pipe rows make cells only in a grid's body, where
            // `markup_labelled` evaluates them (SPEC §7.4).
            ast::Expr::TableRow(_) => {
                return Err(
                    EvalError::new(span, "a pipe row makes cells only in a grid's body")
                        .with_hint(
                            "put it in `#grid(..)[..]`, directly or in the `[..]` body of a `#for`, \
                         `#while`, `#if` or `#in-variant` there, or write `\\|` for a pipe at the \
                         start of a line",
                        )
                        .into(),
                );
            }
            // Native math becomes a formula of the math tree (SPEC §8.1).
            ast::Expr::Equation(eq) => {
                self.step(span)?;
                let formula = self.formula(eq.body(), span)?;
                self.math_content(formula, eq.block(), span)?
            }
            // LaTeX input is read into the same tree (SPEC §8.1).
            ast::Expr::TexEquation(eq) => {
                self.step(span)?;
                let formula = self.tex_formula(eq, span)?;
                self.math_content(formula, eq.block(), span)?
            }
            _ => {
                // Code is not evaluated around its syntax errors, which
                // `check_source` reports.
                if expr.to_untyped().diagnosis().errors {
                    return Err(Stop::Reported);
                }
                let recover = std::mem::replace(&mut self.recover, false);
                let value = self.expr(expr);
                self.recover = recover;
                match value? {
                    // A formula shows as an inline equation.
                    Value::Math(formula) => self.math_content(formula, false, span)?,
                    // `#pause` and `#blackout` need no arguments: written
                    // bare, they are calls (SPEC §10.1).
                    Value::Func(Func::Element(name))
                        if name.namespace.is_none()
                            && matches!(name.name.as_str(), "pause" | "blackout") =>
                    {
                        match self.call(
                            Func::Element(name),
                            Args::new(span, EcoVec::new()),
                            span,
                        )? {
                            Value::Content(content) => content,
                            value => self.display(value, span)?,
                        }
                    }
                    // A function or element shown rather than called is
                    // likely a call written apart from its arguments (#599).
                    value @ Value::Func(_) => {
                        let name = expr.to_untyped().full_text();
                        self.warn(
                            EvalError::warning(
                                span,
                                eco_format!("`{name}` is shown as text, not called"),
                            )
                            .with_hint(eco_format!(
                                "call it: `#{name}[..]` or `#{name}(..)[..]`, with `(` or `[` \
                                 straight after the name and on the same line"
                            )),
                        );
                        self.display(value, span)?
                    }
                    value => self.display(value, span)?,
                }
            }
        })
    }

    // ---- Code ----

    /// Evaluates an expression. A value that nests more than
    /// [`MAX_NESTING`] deep is an error at the expression that made it.
    pub(crate) fn expr(&mut self, expr: ast::Expr<'_>) -> EvalResult<Value> {
        let span = expr.span();
        self.step(span)?;
        let value = self.nest(|vm| vm.expr_inner(expr))?;
        if value.depth() > MAX_NESTING {
            let what = match &value {
                Value::Content(_) => "content is".into(),
                Value::Args(_) => "arguments are".into(),
                v => eco_format!("{} is", a_type(v.type_name())),
            };
            return Err(nesting_exceeded(span, &what).into());
        }
        Ok(value)
    }

    /// Runs `f`, which recurses into a nested expression, on a new stack
    /// segment if the stack is running low. Calls nest at most
    /// [`Limits::depth`] deep, but the parser does not bound how deeply
    /// expressions nest: a chain of a left-associative operator, such as
    /// `1+1+…` in code or `1/1/…` in math, wraps without nesting the
    /// parser's own calls, so it nests as deeply as it is long. Every
    /// recursion into an expression therefore goes through here, and math
    /// also stops at [`MAX_NESTING`].
    pub(super) fn nest<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        stacker::maybe_grow(STACK_RED_ZONE, STACK_SEGMENT, || f(self))
    }

    /// The depth of a call or import made here, or an error if it is too
    /// deep.
    fn deeper(&self, span: Span) -> EvalResult<u32> {
        let depth = self.depth + 1;
        if depth > self.limits.depth {
            return Err(depth_exceeded(span, self.limits).into());
        }
        Ok(depth)
    }

    /// Takes on the recovered errors of an evaluation this one uses.
    fn take_on(&mut self, errors: &[EvalError]) {
        for error in errors {
            if !self.recovered.contains(error) {
                self.recovered.insert(error.clone());
            }
        }
    }

    /// The depth key of a call or import made here at depth `depth`. Depth
    /// matters to an evaluation only through the limit, so the evaluation
    /// of a file, and of a call made from a file's own code, is keyed at
    /// depth 1 wherever it happens, and is shared by imports and calls at
    /// every depth (SPEC §2.3). A call made inside a call is keyed at its
    /// depth, which grows along every chain of calls, so that recursion
    /// ends at the limit; imports cannot recurse, since they form no
    /// cycle.
    fn depth_key(&self, depth: u32, import: bool) -> u32 {
        if import || self.file_level { 1 } else { depth }
    }

    /// The evaluation of a call or import made at depth `depth`: the one
    /// `run` gives at depth key `key` if it stays within the depth limit
    /// when moved to `depth`, where it is the same, or else the one at
    /// `depth` itself, which fails where the limit is reached. Counts how
    /// deep it went.
    fn exact<T, R: Deref<Target = Memo<T>>>(
        &mut self,
        key: u32,
        depth: u32,
        run: impl Fn(u32) -> R,
    ) -> R {
        let moved = |memo: &Memo<T>| memo.reached - key + depth;
        let mut memo = run(key);
        if key != depth && moved(&memo) > self.limits.depth {
            memo = run(depth);
            self.reached = self.reached.max(memo.reached);
        } else {
            self.reached = self.reached.max(moved(&memo));
        }
        memo
    }

    fn expr_inner(&mut self, expr: ast::Expr<'_>) -> EvalResult<Value> {
        let span = expr.span();
        match expr {
            ast::Expr::Text(_)
            | ast::Expr::Space(_)
            | ast::Expr::Linebreak(_)
            | ast::Expr::Parbreak(_)
            | ast::Expr::Escape(_)
            | ast::Expr::Shorthand(_)
            | ast::Expr::SmartQuote(_)
            | ast::Expr::Strong(_)
            | ast::Expr::Emph(_)
            | ast::Expr::Raw(_)
            | ast::Expr::Link(_)
            | ast::Expr::Ref(_)
            | ast::Expr::Heading(_)
            | ast::Expr::ListItem(_)
            | ast::Expr::EnumItem(_)
            | ast::Expr::TermItem(_)
            | ast::Expr::TableRow(_)
            | ast::Expr::Equation(_)
            | ast::Expr::TexEquation(_) => self.markup_expr(expr).map(Value::Content),
            ast::Expr::Label(label) => Ok(Value::Label(label.get().into())),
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
            | ast::Expr::MathRoot(_) => bail!(span, "math is evaluated only in equations"),
            ast::Expr::TokenName(_)
            | ast::Expr::Color(_)
            | ast::Expr::Ratio(_)
            | ast::Expr::CompoundSelector(_)
            | ast::Expr::TemplateBlock(_)
            | ast::Expr::Sequence(_)
            | ast::Expr::Guarded(_) => Err(EvalError::new(span, "this is stylesheet syntax")
                .with_hint("it can be used in stylesheets, not in scripts")
                .into()),
            ast::Expr::Ident(ident) => self.lookup(ident),
            ast::Expr::None(_) => Ok(Value::None),
            ast::Expr::Auto(_) => Ok(Value::Auto),
            ast::Expr::Bool(v) => Ok(Value::Bool(v.get())),
            ast::Expr::Int(v) => Ok(Value::Int(v.get())),
            // A literal keeps its value even if it is too large to be
            // finite: `num`, `qty` and formulas write it as it is spelled
            // (#421), and arithmetic on it is an error (D-595-1).
            ast::Expr::Float(v) => Ok(Value::Float(Scalar::new(v.get()))),
            ast::Expr::Numeric(v) => {
                let (value, unit) = v.get();
                if !value.is_finite() {
                    bail!(span, "the number is too large");
                }
                Ok(numeric(value, unit))
            }
            ast::Expr::Str(s) => {
                let s = s.get();
                self.alloc(s.len() as u64, span)?;
                Ok(Value::Str(s))
            }
            ast::Expr::CodeBlock(block) => {
                self.enter();
                let result = self.code(block.body().exprs());
                self.exit();
                result
            }
            ast::Expr::ContentBlock(block) => {
                self.enter();
                let result = self.markup(block.body());
                self.exit();
                result.map(Value::Content)
            }
            ast::Expr::Parenthesized(p) => self.expr(p.expr()),
            ast::Expr::Array(array) => self.array(array),
            ast::Expr::Dict(dict) => self.dict(dict),
            ast::Expr::Unary(unary) => {
                let value = self.expr(unary.expr())?;
                match unary.op() {
                    ast::UnOp::Pos => ops::pos(value),
                    ast::UnOp::Neg => ops::neg(value),
                    ast::UnOp::Not => ops::not(value),
                }
                .at(span)
            }
            ast::Expr::Binary(binary) => self.binary(binary),
            ast::Expr::FieldAccess(access) => {
                // A field is read without keeping the value it is read
                // from, unless it is that value (D-677-1).
                if let Some(switch) = self.switch_of(expr)
                    && let Some((message, hint)) = condition::undeclared(
                        condition::declared(self.db, self.project),
                        switch.get(),
                        None,
                    )
                {
                    return Err(EvalError::new(switch.span(), message)
                        .with_hint(hint)
                        .into());
                }
                let target = self.operand(access.target())?;
                let before = Storage::of(&target);
                let result = self.field(target, access.field().get(), access.field().span());
                if let Some(variable) = variable_of(access.target())
                    && result.as_ref().is_ok_and(|result| before.kept_by(result))
                {
                    self.scopes.disown(variable.get());
                }
                result
            }
            ast::Expr::FuncCall(call) => self.func_call(call),
            ast::Expr::Closure(closure) => self.closure(closure),
            ast::Expr::LetBinding(binding) => self.let_binding(binding),
            ast::Expr::DestructAssignment(assign) => {
                let value = self.expr(assign.value())?;
                self.pattern(assign.pattern(), value, false)?;
                Ok(Value::None)
            }
            ast::Expr::Conditional(cond) => {
                let rows = std::mem::take(&mut self.row_bodies);
                if self.condition(cond.condition())? {
                    self.branch_body(cond.if_body(), rows)
                } else if let Some(body) = cond.else_body() {
                    self.branch_body(body, rows)
                } else {
                    Ok(Value::None)
                }
            }
            ast::Expr::WhileLoop(while_loop) => self.while_loop(while_loop),
            ast::Expr::ForLoop(for_loop) => self.for_loop(for_loop),
            ast::Expr::ModuleImport(import) => self.import(import),
            ast::Expr::ModuleInclude(include) => {
                let module = self.load_expr(include.source())?;
                Ok(Value::Content(module.content().clone()))
            }
            ast::Expr::LoopBreak(_) => {
                self.flow = Some(Flow::Break(span));
                Ok(Value::None)
            }
            ast::Expr::LoopContinue(_) => {
                self.flow = Some(Flow::Continue(span));
                Ok(Value::None)
            }
            ast::Expr::FuncReturn(ret) => {
                let value = ret.body().map(|body| self.expr(body)).transpose()?;
                self.flow = Some(Flow::Return(span, value));
                Ok(Value::None)
            }
            ast::Expr::ScopedRule(rule) => {
                self.check_scopes(rule)?;
                Ok(Value::Content(Content::node(Node::Rule(
                    rule.to_untyped().clone(),
                ))))
            }
            ast::Expr::ElementDecl(decl) => self.element_decl(decl),
        }
    }

    /// Binds the element an element declaration declares (SPEC §4.3): its
    /// schema was collected before evaluation, with the project's other
    /// declarations ([`decl::project_elements`]). A declaration with errors,
    /// which were reported there, poisons its name.
    fn element_decl(&mut self, decl: ast::ElementDecl<'_>) -> EvalResult<Value> {
        let span = decl.span();
        if decl.to_untyped().diagnosis().errors {
            // `check_source` reports the syntax error.
            return Err(Stop::Reported);
        }
        let top_level = source_file(self.db, self.project, self.file.clone()).is_some_and(|file| {
            decl::file_elements(self.db, file)
                .iter()
                .any(|d| d.span == span)
        });
        if !top_level {
            return Err(
                EvalError::new(span, "an element is declared at the top level of a file")
                    .with_hint(
                        "elements are known before any script runs, so a declaration cannot be \
                     inside code, a block or a function",
                    )
                    .into(),
            );
        }
        let name = decl.name().get().clone();
        let accepted = decl::project_elements(self.db, self.project).accepts(&self.file, span);
        match Name::new(&name) {
            Some(element) if accepted => {
                let namespace = Name::new(decl::PROJECT).expect("an identifier");
                let func = Func::Element(QualifiedName::qualified(namespace, element));
                self.define(name, Value::Func(func));
            }
            _ => {
                self.poisoned.insert(name);
            }
        }
        Ok(Value::None)
    }

    /// Evaluates the expressions of a code block and joins their values.
    fn code<'s>(&mut self, exprs: impl Iterator<Item = ast::Expr<'s>>) -> EvalResult<Value> {
        let mut output = Value::None;
        for expr in exprs {
            let value = self.expr(expr)?;
            output = self.join(output, value, expr.span())?;
            if self.flow.is_some() {
                break;
            }
        }
        Ok(output)
    }

    fn join(&mut self, lhs: Value, rhs: Value, span: Span) -> EvalResult<Value> {
        if !matches!(lhs, Value::None) {
            self.alloc(rhs.shallow_size(), span)?;
        }
        ops::join(lhs, rhs).at(span)
    }

    /// The value a name has in the script's own scopes, which an equation
    /// reads before the names of math (SPEC §8.1): `None` when no scope
    /// binds it, and a stop without an error of its own when a failed
    /// binding poisoned it.
    pub(super) fn math_binding(&self, name: &str) -> EvalResult<Option<Value>> {
        if let Some(value) = self.scopes.get(name) {
            // The formula may keep it.
            self.scopes.disown(name);
            return Ok(Some(value.clone()));
        }
        if self.poisoned.contains(name) {
            return Err(Stop::Reported);
        }
        Ok(None)
    }

    fn lookup(&mut self, ident: ast::Ident<'_>) -> EvalResult<Value> {
        let name = ident.get();
        if let Some(value) = self.scopes.get(name).cloned() {
            // What reads it may keep it: the variable shares its value now.
            self.scopes.disown(name);
            return Ok(value);
        }
        self.lookup_other(ident)
    }

    /// The value of a name that the caller reads without keeping it, such
    /// as a comparison's operand: a variable stays the only holder of its
    /// value, once the read value is dropped (D-677-1).
    fn peek(&mut self, ident: ast::Ident<'_>) -> EvalResult<Value> {
        if let Some(value) = self.scopes.get(ident.get()) {
            return Ok(value.clone());
        }
        self.lookup_other(ident)
    }

    /// The value of a name that no variable of the script binds.
    fn lookup_other(&mut self, ident: ast::Ident<'_>) -> EvalResult<Value> {
        let name = ident.get();
        // A failed binding shadows what the name would otherwise mean.
        if self.poisoned.contains(name) {
            return Err(Stop::Reported);
        }
        match name.as_str() {
            "variant" => return self.variant(),
            "version" => return self.version(),
            "switch" => return self.switches(),
            "today" => {
                return match today(self.db, self.project) {
                    Some(date) => Ok(Value::Date(date)),
                    None => Err(EvalError::new(ident.span(), "no date is set for `today`")
                        .with_hint("set `today` in `[project]` of folio.toml, or pass a date when building")
                        .into()),
                };
            }
            _ => {}
        }
        if let Some(value) = self.globals.get(name) {
            return Ok(value.clone());
        }
        // An element the project declares is imported from the file that
        // declares it.
        if let Some(file) = decl::project_elements(self.db, self.project).file_of(name) {
            if *file == self.file {
                return Err(
                    EvalError::new(ident.span(), eco_format!("unknown variable: {name}"))
                        .with_hint(eco_format!(
                            "`{name}` is an element declared later in this file; move its \
                         declaration above its first use"
                        ))
                        .into(),
                );
            }
            return Err(
                EvalError::new(ident.span(), eco_format!("unknown variable: {name}"))
                    .with_hint(eco_format!(
                        "`{name}` is an element declared in `{}`; import it with \
                     `#import \"/{}\": {name}`",
                        file.as_str(),
                        file.as_str()
                    ))
                    .into(),
            );
        }
        // An element name that components provide but that does not resolve,
        // because it is ambiguous or its binding is stale, says why.
        if let Some(host) = component_host(self.db, self.project)
            && let Some(element) = Name::new(name)
            && let Err(error) = host.element(&QualifiedName::unqualified(element))
            && error.reason != Reason::Unknown
        {
            bail!(ident.span(), "{error}");
        }
        // The track functions of content, after every other meaning of
        // their names (SPEC §7.4).
        if let Some(func) = library::track_function(name) {
            return Ok(func);
        }
        // The geometry functions of drawings, likewise (SPEC §9.1).
        if let Some(func) = super::graphic::geometry_function(name) {
            return Ok(func);
        }
        // The start conditions of animations and dynamic elements,
        // likewise (SPEC §10.3).
        if let Some(value) = super::runtime::start_condition(name) {
            return Ok(value);
        }
        // An element or namespace of a first-party component the project
        // does not declare, after every other meaning of its name
        // (D-1557-1).
        if let Some(host) = component_host(self.db, self.project)
            && let Some(plain) = Name::new(name)
        {
            let at = || crate::db::component_insertion(self.db, self.project).as_ref();
            if let Some(undeclared) =
                host.undeclared(Kind::Element, &QualifiedName::unqualified(plain.clone()))
            {
                let undeclared = undeclared.at(at());
                let message = undeclared.message(Some(Kind::Element), name);
                return Err(EvalError::undeclared(ident.span(), &undeclared, message).into());
            }
            // A maths function, which text calls too (`#qty(..)`).
            if let Some(error) = self.undeclared_math_function(name, ident.span()) {
                return Err(error.into());
            }
            if let Some(undeclared) = host.undeclared_namespace(name) {
                let undeclared = undeclared.at(at());
                let message = undeclared.message(None, name);
                return Err(EvalError::undeclared(ident.span(), &undeclared, message).into());
            }
        }
        Err(self.unknown_variable(name, ident.span()).into())
    }

    /// The error of a call of a maths function of a first-party component
    /// that folio.toml does not declare (D-1557-1).
    pub(super) fn undeclared_math_function(&self, name: &str, span: Span) -> Option<EvalError> {
        let host = component_host(self.db, self.project).as_ref()?;
        let plain = Name::new(name)?;
        let undeclared = host.undeclared(Kind::MathFunction, &QualifiedName::unqualified(plain))?;
        let undeclared =
            undeclared.at(crate::db::component_insertion(self.db, self.project).as_ref());
        let message = undeclared.message(Some(Kind::MathFunction), name);
        Some(EvalError::undeclared(span, &undeclared, message))
    }

    /// The error of a name nothing binds, with the bound name closest to
    /// it where one is a likely typo: a variable, a function or an element
    /// (#600).
    fn unknown_variable(&self, name: &str, span: Span) -> EvalError {
        let mut names: Vec<&str> = self
            .scopes
            .layers
            .iter()
            .flat_map(|layer| layer.keys())
            .chain(self.scopes.captured.iter().map(|(name, _)| name))
            .chain(self.globals.iter().map(|(name, _)| name))
            .map(EcoString::as_str)
            .collect();
        names.sort_unstable();
        names.dedup();
        let error = EvalError::new(span, eco_format!("unknown variable: {name}"));
        // A typo keeps a name's first letter: without it, a short name is
        // close to too many others to be worth naming (`nope`, `type`).
        let first = |n: &str| {
            n.chars()
                .next()
                .map(|c| c.to_lowercase().collect::<String>())
        };
        let names: Vec<&str> = names
            .into_iter()
            .filter(|n| first(n) == first(name))
            .collect();
        match folio_component::suggest(name, &names) {
            Some(close) => error.with_hint(eco_format!("did you mean `{close}`?")),
            None => error,
        }
    }

    /// The value of `variant`: the name of the variant being built, or
    /// `none` for a project without variants. Evaluation for all variants
    /// at once stops here.
    fn variant(&self) -> EvalResult<Value> {
        match &self.mode {
            Mode::Shared => Err(Stop::NeedsVariant),
            Mode::Variant(Some(name), _) => Ok(Value::Str(name.as_str().into())),
            Mode::Variant(None, _) => Ok(Value::None),
        }
    }

    /// The value of `switch`: a dictionary of the value each switch of the
    /// project has in the variant being built (SPEC §6.1). Like `variant`,
    /// it stops evaluation for all variants at once.
    fn switches(&self) -> EvalResult<Value> {
        let Mode::Variant(variant, _) = &self.mode else {
            return Err(Stop::NeedsVariant);
        };
        let values = condition::values(self.db, self.project, variant.clone());
        Ok(Value::Dict(
            values
                .iter()
                .map(|(name, value)| (name.as_str().into(), Value::Str(value.as_str().into())))
                .collect(),
        ))
    }

    /// The switch that `switch.audience` reads, where the script binds no
    /// `switch` of its own.
    fn switch_of<'e>(&self, expr: ast::Expr<'e>) -> Option<ast::Ident<'e>> {
        let ast::Expr::FieldAccess(access) = expr else {
            return None;
        };
        match access.target() {
            ast::Expr::Ident(ident)
                if ident.get() == "switch"
                    && self.scopes.get("switch").is_none()
                    && !self.poisoned.contains("switch") =>
            {
                Some(access.field())
            }
            _ => None,
        }
    }

    /// Checks that a value a switch is compared with is one of its values,
    /// so that a misspelt one is an error where it is written.
    fn check_switch(&self, expr: ast::Expr<'_>, value: &Value, at: Span) -> EvalResult<()> {
        let Some(switch) = self.switch_of(expr) else {
            return Ok(());
        };
        let declared = condition::declared(self.db, self.project);
        for value in condition::strings(value).unwrap_or_default() {
            if let Some((message, hint)) =
                condition::undeclared(declared, switch.get(), Some(&value))
            {
                return Err(EvalError::new(at, message).with_hint(hint).into());
            }
        }
        Ok(())
    }

    /// The value of `version`: the shuffled version being built,
    /// or `none` for a project without versions (SPEC §6.4). Like
    /// `variant`, it stops evaluation for all variants and versions at once.
    fn version(&self) -> EvalResult<Value> {
        match &self.mode {
            Mode::Shared => Err(Stop::NeedsVariant),
            Mode::Variant(_, Some(name)) => Ok(Value::Str(name.as_str().into())),
            Mode::Variant(_, None) => Ok(Value::None),
        }
    }

    fn condition(&mut self, expr: ast::Expr<'_>) -> EvalResult<bool> {
        match self.expr(expr)? {
            Value::Bool(b) => Ok(b),
            v => bail!(
                expr.span(),
                "expected a boolean, found {}",
                a_type(v.type_name())
            ),
        }
    }

    fn array(&mut self, array: ast::Array<'_>) -> EvalResult<Value> {
        let mut out = Array::new();
        for item in array.items() {
            match item {
                ast::ArrayItem::Pos(expr) => {
                    let value = self.expr(expr)?;
                    self.alloc(ITEM, expr.span())?;
                    out.push(value);
                }
                ast::ArrayItem::Spread(spread) => match self.expr(spread.expr())? {
                    Value::None => {}
                    Value::Array(items) => {
                        self.alloc(ITEM * items.len() as u64, spread.span())?;
                        out.extend(items);
                    }
                    v => bail!(
                        spread.span(),
                        "cannot spread {} into an array",
                        a_type(v.type_name())
                    ),
                },
            }
        }
        Ok(Value::Array(out))
    }

    fn dict(&mut self, dict: ast::Dict<'_>) -> EvalResult<Value> {
        let mut out = Dict::new();
        for item in dict.items() {
            match item {
                ast::DictItem::Named(named) => {
                    let value = self.expr(named.expr())?;
                    out.insert(named.name().get().clone(), value);
                }
                ast::DictItem::Keyed(keyed) => {
                    let key = match self.expr(keyed.key())? {
                        Value::Str(s) => s,
                        v => bail!(
                            keyed.key().span(),
                            "expected a string as key, found {}",
                            a_type(v.type_name())
                        ),
                    };
                    let value = self.expr(keyed.expr())?;
                    out.insert(key, value);
                }
                ast::DictItem::Spread(spread) => match self.expr(spread.expr())? {
                    Value::None => {}
                    Value::Dict(other) => {
                        for (key, value) in other.iter() {
                            out.insert(key.clone(), value.clone());
                        }
                    }
                    v => bail!(
                        spread.span(),
                        "cannot spread {} into a dictionary",
                        a_type(v.type_name())
                    ),
                },
            }
        }
        self.alloc(NODE * out.len() as u64, dict.span())?;
        Ok(Value::Dict(out))
    }

    fn binary(&mut self, binary: ast::Binary<'_>) -> EvalResult<Value> {
        use ast::BinOp::*;
        let span = binary.span();
        let op = binary.op();
        match op {
            And | Or => {
                let lhs = self.condition(binary.lhs())?;
                if lhs == (op == Or) {
                    return Ok(Value::Bool(lhs));
                }
                Ok(Value::Bool(self.condition(binary.rhs())?))
            }
            Assign => {
                if let Some((ident, sum)) = self_sum(binary) {
                    self.reassign_sum(ident, sum, span)?;
                    return Ok(Value::None);
                }
                let value = self.expr(binary.rhs())?;
                self.assign(binary.lhs(), true, value, span)?;
                Ok(Value::None)
            }
            AddAssign | SubAssign | MulAssign | DivAssign => {
                let rhs = self.expr(binary.rhs())?;
                let op = match op {
                    AddAssign => Add,
                    SubAssign => Sub,
                    MulAssign => Mul,
                    _ => Div,
                };
                self.update_place(binary.lhs(), op, rhs, span)?;
                Ok(Value::None)
            }
            Eq | Neq | Lt | Leq | Gt | Geq | In | NotIn => {
                // A comparison keeps neither operand. The left one is held
                // while the right one is evaluated, which may extend it.
                let lhs = self.operand(binary.lhs())?;
                let hold = self.hold_operand(binary.lhs());
                let rhs = self.operand(binary.rhs());
                self.scopes.release(hold);
                let rhs = rhs?;
                // A token reference has no value yet (SPEC §5.4).
                if let Eq | Neq = op
                    && let Some(message) =
                        ops::token_error(if op == Eq { "==" } else { "!=" }, &lhs, &rhs)
                {
                    bail!(span, "{message}");
                }
                if let Eq | Neq | In | NotIn = op {
                    self.check_switch(binary.lhs(), &rhs, binary.rhs().span())?;
                    if let Eq | Neq = op {
                        self.check_switch(binary.rhs(), &lhs, binary.lhs().span())?;
                    }
                }
                let result = match op {
                    Eq => ops::equal(&lhs, &rhs),
                    Neq => !ops::equal(&lhs, &rhs),
                    Lt => ops::compare(&lhs, &rhs).at(span)?.is_lt(),
                    Leq => ops::compare(&lhs, &rhs).at(span)?.is_le(),
                    Gt => ops::compare(&lhs, &rhs).at(span)?.is_gt(),
                    Geq => ops::compare(&lhs, &rhs).at(span)?.is_ge(),
                    In => ops::contains(&lhs, &rhs).at(span)?,
                    _ => !ops::contains(&lhs, &rhs).at(span)?,
                };
                Ok(Value::Bool(result))
            }
            Add | Sub | Mul | Div => {
                let lhs = self.expr(binary.lhs())?;
                let rhs = self.expr(binary.rhs())?;
                self.apply(op, lhs, rhs, span)
            }
        }
    }

    /// `x = x + y` for a variable `x`, evaluated like `x += y` so that a
    /// string, array, dictionary or content held only by `x` grows in
    /// place rather than being copied, which makes building a value in a
    /// loop linear rather than quadratic (#625). `x` is read before `y`, as
    /// in any sum; if evaluating `y` changed `x`, the sum is of the value
    /// read, as a new value.
    fn reassign_sum(
        &mut self,
        ident: ast::Ident<'_>,
        sum: ast::Binary<'_>,
        span: Span,
    ) -> EvalResult<()> {
        let sum_span = sum.span();
        // The step that evaluating the sum as an expression counts.
        self.step(sum_span)?;
        // Read without keeping it: `held` is dropped before the variable
        // grows, unless the right operand changed the variable.
        let held = self.operand(sum.lhs())?;
        let hold = self.hold_operand(sum.lhs());
        let rhs = self.expr(sum.rhs());
        self.scopes.release(hold);
        let rhs = rhs?;
        let unchanged = self
            .scopes
            .get_mut(ident.get())
            .is_ok_and(|value| value.same_storage(&held));
        if !unchanged {
            let value = self.apply(ast::BinOp::Add, held, rhs, sum_span)?;
            return self.assign(ast::Expr::Ident(ident), true, value, span);
        }
        // The variable is the only holder of its value again, unless
        // something else shares it.
        drop(held);
        self.update_place(ast::Expr::Ident(ident), ast::BinOp::Add, rhs, sum_span)
    }

    /// Applies an arithmetic operator to the value of a place and `rhs`,
    /// and puts the result back: `x += y`. The value is taken out of the
    /// place first, so that a string, array or content it held grows in
    /// place rather than being copied.
    fn update_place(
        &mut self,
        place: ast::Expr<'_>,
        op: ast::BinOp,
        rhs: Value,
        span: Span,
    ) -> EvalResult<()> {
        // The result is at most as deep as the deeper operand, and the
        // place already holds the left one, so checking the right one here
        // means that putting the result back cannot fail and leave the
        // place empty.
        let incoming = rhs.depth();
        let lhs = self.mutate(place, false, incoming, span, |place| {
            Ok(std::mem::take(place))
        })?;
        // A variable's value grows in place, and copies nothing, where the
        // variable is known to be its only holder; otherwise the sum may
        // copy it, and counts the copy (D-677-1). A part of a variable,
        // such as a dictionary's field, is counted as before.
        let variable = variable_of(place);
        let copies_lhs = variable.is_some_and(|name| !self.scopes.owns(name.get()));
        let rhs_storage = rhs.storage();
        // If the operation fails, the place gets its value back: with
        // error recovery, later uses still see it.
        let value = match self.apply_keeping(op, lhs, rhs, copies_lhs, span) {
            Ok(value) => value,
            Err((stop, lhs)) => {
                // The operation's error is the one to report, even if
                // finding the place again fails.
                let _ = self.assign(place, false, lhs, span);
                return Err(stop);
            }
        };
        // The result is the variable's alone unless it is the right
        // operand's storage, as a sum onto empty content is.
        let alone = value.storage().is_none_or(|at| Some(at) != rhs_storage);
        self.assign(place, false, value, span)?;
        if let Some(name) = variable
            && alone
        {
            self.scopes.own(name.get());
        }
        Ok(())
    }

    /// Applies an arithmetic operator, counting what a concatenation or
    /// repetition allocates before it happens. The result is a new value:
    /// a sum copies its left operand, which may be shared, and counts it.
    pub(crate) fn apply(
        &mut self,
        op: ast::BinOp,
        lhs: Value,
        rhs: Value,
        span: Span,
    ) -> EvalResult<Value> {
        self.charge_op(op, &lhs, &rhs, true, span)?;
        match op {
            ast::BinOp::Add => ops::add_new(lhs, rhs).at(span),
            _ => Self::operate(op, lhs, rhs, span),
        }
    }

    /// Applies an arithmetic operator to an accumulator that the caller
    /// owns, such as the running total of `sum`: a sum extends it in place
    /// and counts only what it adds.
    pub(crate) fn accumulate(
        &mut self,
        op: ast::BinOp,
        acc: Value,
        rhs: Value,
        span: Span,
    ) -> EvalResult<Value> {
        self.apply_keeping(op, acc, rhs, false, span)
            .map_err(|(stop, _)| stop)
    }

    /// Applies an arithmetic operator like [`Vm::accumulate`], but gives
    /// the left operand back if it fails. A sum that extends the left
    /// operand in place, which cannot fail once charged, consumes it
    /// without a copy and counts only what it adds; any other operation
    /// works on a clone, which is cheap for the values it applies to or
    /// which it replaces anyway. `copies_lhs`: whether the left operand
    /// may be shared, so that extending it copies it, which is counted.
    fn apply_keeping(
        &mut self,
        op: ast::BinOp,
        lhs: Value,
        rhs: Value,
        copies_lhs: bool,
        span: Span,
    ) -> Result<Value, (Stop, Value)> {
        if let Err(stop) = self.charge_op(op, &lhs, &rhs, copies_lhs, span) {
            return Err((stop, lhs));
        }
        // `s += s`: the right operand shares the string, which extending
        // it would copy byte by byte; it is copied into new storage at once.
        if op == ast::BinOp::Add && matches!(lhs, Value::Str(_)) && lhs.same_storage(&rhs) {
            let result = ops::add_new(lhs, rhs).at(span);
            debug_assert!(result.is_ok(), "a sum of strings cannot fail");
            return result.map_err(|stop| (stop, Value::None));
        }
        let in_place = op == ast::BinOp::Add
            && matches!(
                (&lhs, &rhs),
                (
                    Value::Str(_) | Value::Content(_),
                    Value::Str(_) | Value::Content(_)
                ) | (Value::Array(_), Value::Array(_))
                    | (Value::Dict(_), Value::Dict(_))
            );
        if in_place {
            let result = Self::operate(op, lhs, rhs, span);
            debug_assert!(result.is_ok(), "a sum in place cannot fail");
            return result.map_err(|stop| (stop, Value::None));
        }
        Self::operate(op, lhs.clone(), rhs, span).map_err(|stop| (stop, lhs))
    }

    /// Counts what an arithmetic operator allocates against the memory
    /// limit, before it runs: what a sum adds to its left operand, and the
    /// left operand too if the sum copies it (`copies_lhs`), and all of a
    /// repetition.
    fn charge_op(
        &mut self,
        op: ast::BinOp,
        lhs: &Value,
        rhs: &Value,
        copies_lhs: bool,
        span: Span,
    ) -> EvalResult<()> {
        let grows = |v: &Value| {
            matches!(
                v,
                Value::Str(_) | Value::Array(_) | Value::Content(_) | Value::Dict(_)
            )
        };
        let bytes = match (op, lhs, rhs) {
            (ast::BinOp::Add, a, b) if grows(a) && grows(b) => {
                let copied = if copies_lhs { a.shallow_size() } else { 0 };
                b.shallow_size().saturating_add(copied)
            }
            (ast::BinOp::Mul, a, Value::Int(n)) | (ast::BinOp::Mul, Value::Int(n), a)
                if grows(a) =>
            {
                a.shallow_size()
                    .saturating_mul(u64::try_from(*n).unwrap_or(0))
            }
            _ => 0,
        };
        self.alloc(bytes, span)
    }

    /// Runs an arithmetic operator, which the caller has charged for.
    fn operate(op: ast::BinOp, lhs: Value, rhs: Value, span: Span) -> EvalResult<Value> {
        match op {
            ast::BinOp::Add => ops::add(lhs, rhs),
            ast::BinOp::Sub => ops::sub(lhs, rhs),
            ast::BinOp::Mul => ops::mul(lhs, rhs),
            _ => ops::div(lhs, rhs),
        }
        .at(span)
    }

    /// Assigns a value to a place: a variable, a dictionary field or an
    /// item. A plain assignment (`insert`) adds a missing dictionary field.
    fn assign(
        &mut self,
        expr: ast::Expr<'_>,
        insert: bool,
        value: Value,
        span: Span,
    ) -> EvalResult<()> {
        let depth = value.depth();
        self.mutate(expr, insert, depth, span, |place| {
            *place = value;
            Ok(())
        })?;
        // The value may come from anywhere.
        if let Some(name) = variable_of(expr) {
            self.scopes.disown(name.get());
        }
        Ok(())
    }

    /// Changes the place an assignment or a mutating method changes: a
    /// variable, a dictionary field, or an item (`x.at(i)`). A plain
    /// assignment (`insert`) adds a missing dictionary field; anything else
    /// needs it.
    ///
    /// `f` changes the place so that it is at most `incoming` deep. The
    /// arrays and dictionaries on the way to it then nest one more each, so
    /// a change that would nest the variable more than [`MAX_NESTING`] deep
    /// is an error at `span`, and nothing changes. Each array and dictionary
    /// on the way updates its depth after the change.
    fn mutate<R>(
        &mut self,
        expr: ast::Expr<'_>,
        insert: bool,
        incoming: u32,
        span: Span,
        f: impl FnOnce(&mut Value) -> EvalResult<R>,
    ) -> EvalResult<R> {
        let mut steps = Vec::new();
        let root = self.place(expr, insert, &mut steps)?;
        let levels = u32::try_from(steps.len()).unwrap_or(u32::MAX);
        if incoming.saturating_add(levels) > MAX_NESTING {
            return Err(nesting_exceeded(span, "this would make a value that is").into());
        }
        let value = self.scopes.get_mut(root.get()).at(root.span())?;
        descend(value, &steps, f)
    }

    /// Finds the variable a place is in, evaluating the keys on the way,
    /// and appends the steps from the variable to the place to `steps`.
    fn place<'s>(
        &mut self,
        expr: ast::Expr<'s>,
        insert: bool,
        steps: &mut Vec<Step>,
    ) -> EvalResult<ast::Ident<'s>> {
        match expr {
            ast::Expr::Ident(ident) => {
                if self.scopes.get(ident.get()).is_none() && self.poisoned.contains(ident.get()) {
                    return Err(Stop::Reported);
                }
                self.scopes.get_mut(ident.get()).at(ident.span())?;
                Ok(ident)
            }
            ast::Expr::Parenthesized(p) => self.place(p.expr(), insert, steps),
            ast::Expr::FieldAccess(access) => {
                let root = self.place(access.target(), false, steps)?;
                let field = access.field();
                steps.push(Step::Field(field.get().clone(), field.span(), insert));
                Ok(root)
            }
            ast::Expr::FuncCall(call) => {
                let span = call.span();
                let ast::Expr::FieldAccess(access) = call.callee() else {
                    bail!(span, "cannot change the result of a call");
                };
                if access.field().get() != "at" {
                    bail!(span, "cannot change the result of a call");
                }
                let mut args = self.args(call.args(), span, false)?;
                let key: Value = args.expect("index or key")?;
                args.finish()?;
                let root = self.place(access.target(), false, steps)?;
                steps.push(Step::At(key, span));
                Ok(root)
            }
            _ => bail!(expr.span(), "cannot change a temporary value"),
        }
    }

    fn func_call(&mut self, call: ast::FuncCall<'_>) -> EvalResult<Value> {
        let span = call.span();
        if let ast::Expr::FieldAccess(access) = call.callee() {
            // A method's target is read without keeping it, and held while
            // the arguments are evaluated and the method runs; what the
            // call answers may keep it (D-677-1).
            let target = self.operand(access.target())?;
            let before = Storage::of(&target);
            let hold = self.hold_operand(access.target());
            let result = self.method_call(call, access, target, span);
            self.scopes.release(hold);
            if let Some(receiver) = variable_of(access.target())
                && result.as_ref().is_ok_and(|result| before.kept_by(result))
            {
                self.scopes.disown(receiver.get());
            }
            return result;
        }
        let callee = self.expr(call.callee())?;
        // A function passed to it could keep what the call reads.
        let plain = |arg: ast::Arg<'_>| {
            let expr = match arg {
                ast::Arg::Pos(expr) => expr,
                ast::Arg::Named(named) => named.expr(),
                ast::Arg::Spread(_) => return false,
            };
            plain_arg(arg)
                && !matches!(expr, ast::Expr::Ident(ident)
                    if matches!(self.scopes.get(ident.get()), Some(Value::Func(_))))
        };
        if matches!(callee, Value::Func(Func::Native(_))) && call.args().items().all(plain) {
            return self.native_call(callee, call, span);
        }
        let args = self.call_args(Some(&callee), call.args(), span)?;
        self.call_value(callee, args, span)
    }

    /// Calls a function of the standard library whose arguments are
    /// variables and literals: the variables are read without keeping
    /// them, unless what the call answers may keep them (D-677-1). No
    /// other code runs between the reads and the call, and a library
    /// function changes no variable, so nothing needs holding.
    fn native_call(
        &mut self,
        callee: Value,
        call: ast::FuncCall<'_>,
        span: Span,
    ) -> EvalResult<Value> {
        self.peek_args = true;
        let args = self.call_args(Some(&callee), call.args(), span)?;
        let read: Vec<_> = call
            .args()
            .items()
            .filter_map(|arg| match arg {
                ast::Arg::Pos(ast::Expr::Ident(ident)) => self
                    .scopes
                    .get(ident.get())
                    .map(|value| (ident, Storage::of(value))),
                _ => None,
            })
            .collect();
        let result = self.call_value(callee, args, span);
        if let Ok(result) = &result {
            for (ident, storage) in read {
                if storage.kept_by(result) {
                    self.scopes.disown(ident.get());
                }
            }
        }
        result
    }

    /// Calls a method, a function of a module or a dictionary's function,
    /// `target.name(..)`, the target evaluated.
    fn method_call(
        &mut self,
        call: ast::FuncCall<'_>,
        access: ast::FieldAccess<'_>,
        target: Value,
        span: Span,
    ) -> EvalResult<Value> {
        let name = access.field().get();
        // `push`, `pop`, `insert` and `remove` change an array or
        // dictionary in place, unless the dictionary holds a function of
        // that name. The target is evaluated again, as a place.
        let mutates = match &target {
            Value::Array(_) => true,
            Value::Dict(dict) => !matches!(dict.get(name), Some(Value::Func(_))),
            _ => false,
        };
        if mutates && library::is_mutating_method(name) {
            // The copy of the target would share the array's or the
            // dictionary's storage, and changing it in place would then
            // copy all of it.
            drop(target);
            let args = self.args(call.args(), span, false)?;
            self.alloc(NODE, span)?;
            // What the method adds is at most as deep as its arguments.
            let incoming = args.depth();
            return self.mutate(access.target(), false, incoming, span, |target| {
                library::call_mutating(target, name, args, span)
            });
        }
        let func = match &target {
            Value::Module(module) => match module.scope().get(name) {
                Some(func) => Some(func.clone()),
                None if module.failed(name) => return Err(Stop::Reported),
                None => bail!(
                    access.field().span(),
                    "module `{}` does not contain `{name}`",
                    module.name()
                ),
            },
            Value::Dict(dict) => match dict.get(name) {
                Some(func @ Value::Func(_)) => Some(func.clone()),
                _ => None,
            },
            _ => None,
        };
        // `element.with(..)` takes an element's arguments.
        let callee = match (&func, &target) {
            (None, Value::Func(_)) if name == "with" => Some(&target),
            _ => func.as_ref(),
        };
        let args = self.call_args(callee, call.args(), span)?;
        match func {
            Some(func) => self.call_value(func, args, span),
            None => library::call_method(self, target, name, args, span),
        }
    }

    /// Holds the variable that an operand read through [`Vm::operand`]
    /// names, while the caller keeps the value read and runs other code
    /// ([`Scopes::hold`]).
    fn hold_operand(&self, expr: ast::Expr<'_>) -> Option<(usize, EcoString)> {
        match expr {
            ast::Expr::Ident(ident) => self.scopes.hold(ident.get()),
            _ => None,
        }
    }

    /// Evaluates an operand that the caller reads without keeping it: a
    /// variable stays the only holder of its value (D-677-1).
    fn operand(&mut self, expr: ast::Expr<'_>) -> EvalResult<Value> {
        match expr {
            ast::Expr::Ident(ident) => {
                self.step(ident.span())?;
                self.peek(ident)
            }
            _ => self.expr(expr),
        }
    }

    /// Evaluates the arguments of a call. For a call of an element, or of
    /// an element with arguments applied, a bare identifier that names no
    /// variable is a keyword for the fields that take one (`placement:
    /// wrap`), and the element's slots are defined as functions that make
    /// their sub-blocks (`#statement[..]`).
    fn call_args(
        &mut self,
        callee: Option<&Value>,
        args: ast::Args<'_>,
        span: Span,
    ) -> EvalResult<Args> {
        let rows = std::mem::take(&mut self.row_list);
        let Some(name) = callee.and_then(element_of) else {
            return self.args(args, span, false);
        };
        let collected = is_collected(name);
        if collected || is_list_of(name) {
            self.list_call = Some(ListCall { rows, collected });
            return self.args(args, span, true);
        }
        if grid::is_grid(name) {
            self.grid_call = true;
        }
        let slots = match crate::model::schema(self.db, self.project, name).map(|s| &s.body) {
            Some(Body::Slots(slots)) => slots.clone(),
            _ => return self.args(args, span, true),
        };
        self.enter();
        for slot in &slots {
            let func = Func::Slot(Arc::new((name.clone(), slot.name.clone())));
            self.define(slot.name.as_str().into(), Value::Func(func));
        }
        let result = self.args(args, span, true);
        self.exit();
        result
    }

    /// Evaluates the body of `#list-of(question)[..]`, where `counter()`,
    /// `term()` and `field(..)` show the instance an entry is for (SPEC
    /// §4.5, D-1328-1), or of `#collected("schemes")[..]`, where they show
    /// the numbered element an entry is of, `full-number()` its number in
    /// full and `slot()` what is collected in it (§6.2, D-1335-1). Directly
    /// in a grid's body, pipe rows in it make cells.
    fn list_body(&mut self, body: ast::Expr<'_>, call: ListCall) -> EvalResult<Value> {
        self.step(body.span())?;
        self.enter();
        let more = if call.collected {
            library::COLLECTED_VALUES
        } else {
            &[]
        };
        for (name, func) in library::LIST_VALUES.iter().chain(more) {
            self.define((*name).into(), library::native(name, *func));
        }
        let result = self.nest(|vm| vm.branch_body(body, call.rows));
        self.exit();
        result
    }

    fn args(&mut self, args: ast::Args<'_>, span: Span, element: bool) -> EvalResult<Args> {
        // The content block of a grid call is its body, where pipe rows make
        // cells; the calls nested in its arguments are not grid calls.
        let grid = std::mem::replace(&mut self.grid_call, false);
        // Variables passed by name to a library function ([`Vm::native_call`]).
        let peek = std::mem::replace(&mut self.peek_args, false);
        let list = self.list_call.take();
        let mut rows = None;
        let mut items = EcoVec::new();
        for arg in args.items() {
            match arg {
                ast::Arg::Pos(ast::Expr::ContentBlock(block)) if grid => {
                    self.step(block.span())?;
                    let (body, own) = self.nest(|vm| vm.grid_body(block))?;
                    rows = rows.or(Some(own));
                    items.push(Arg {
                        span: block.span(),
                        name: None,
                        scope: None,
                        value: Value::Content(body),
                        spelling: None,
                    });
                }
                ast::Arg::Pos(expr @ ast::Expr::ContentBlock(_)) if let Some(call) = list => {
                    items.push(Arg {
                        span: expr.span(),
                        name: None,
                        scope: None,
                        value: self.list_body(expr, call)?,
                        spelling: None,
                    });
                }
                ast::Arg::Pos(expr) => items.push(Arg {
                    span: expr.span(),
                    name: None,
                    scope: None,
                    value: if peek {
                        self.operand(expr)?
                    } else {
                        self.expr(expr)?
                    },
                    spelling: float_spelling(expr),
                }),
                ast::Arg::Named(named) => {
                    let name = named.name().get().clone();
                    let value = match named.expr() {
                        ast::Expr::Ident(word)
                            if element
                                && element::KEYWORD_FIELDS.contains(&name.as_str())
                                && self.scopes.get(word.get()).is_none()
                                && self.globals.get(word.get()).is_none() =>
                        {
                            self.step(word.span())?;
                            Value::Str(word.get().clone())
                        }
                        // `body: [..]` is the body as the trailing block is.
                        ast::Expr::ContentBlock(block)
                            if grid && name == "body" && named.scope().is_none() =>
                        {
                            self.step(block.span())?;
                            let (body, own) = self.nest(|vm| vm.grid_body(block))?;
                            rows = rows.or(Some(own));
                            Value::Content(body)
                        }
                        expr @ ast::Expr::ContentBlock(_)
                            if let Some(call) = list
                                && name == "body"
                                && named.scope().is_none() =>
                        {
                            self.list_body(expr, call)?
                        }
                        expr => self.expr(expr)?,
                    };
                    items.push(Arg {
                        span: named.span(),
                        name: Some(name),
                        scope: named.scope().map(|s| s.get().clone()),
                        value,
                        spelling: float_spelling(named.expr()),
                    });
                }
                ast::Arg::Spread(spread) => match self.expr(spread.expr())? {
                    Value::None => {}
                    Value::Array(values) => {
                        self.alloc(NODE * values.len() as u64, spread.span())?;
                        items.extend(values.into_iter().map(|value| Arg {
                            span: spread.span(),
                            name: None,
                            scope: None,
                            value,
                            spelling: None,
                        }));
                    }
                    Value::Dict(dict) => {
                        self.alloc(NODE * dict.len() as u64, spread.span())?;
                        items.extend(dict.iter().map(|(key, value)| Arg {
                            span: spread.span(),
                            name: Some(key.clone()),
                            scope: None,
                            value: value.clone(),
                            spelling: None,
                        }));
                    }
                    Value::Args(args) => {
                        self.alloc(NODE * args.items.len() as u64, spread.span())?;
                        items.extend(args.items);
                    }
                    v => bail!(
                        spread.span(),
                        "cannot spread {} into arguments",
                        a_type(v.type_name())
                    ),
                },
            }
        }
        // What the pipe rows of a grid's body say of the grid.
        if let Some(rows) = rows {
            items.extend(rows.args(span));
        }
        Ok(Args::new(span, items))
    }

    fn call_value(&mut self, callee: Value, args: Args, span: Span) -> EvalResult<Value> {
        match callee {
            Value::Func(func) => self.call(func, args, span),
            // A component's namespace that has an element of its own name,
            // such as `plot`, is called as that element: `#plot(..)` (SPEC
            // §13.3), while `plot.series` still names its other elements.
            Value::Module(ref module)
                if let Some(Value::Func(func @ Func::Element(_))) =
                    module.scope().get(module.name()) =>
            {
                let func = func.clone();
                self.call(func, args, span)
            }
            v => bail!(span, "{} is not a function", a_type(v.type_name())),
        }
    }

    /// Calls a function.
    pub(crate) fn call(&mut self, func: Func, args: Args, span: Span) -> EvalResult<Value> {
        match func {
            Func::Native(native) => {
                let mut args = args;
                let value = (native.func)(self, &mut args)?;
                args.finish()?;
                Ok(value)
            }
            Func::Closure(closure) => self.call_closure(closure, args, span),
            Func::Element(name) => self.instantiate(&name, args, span).map(Value::Content),
            Func::Math(name) => self.text_math_call(&name, args, span),
            Func::Slot(slot) => self.slot(&slot.0, &slot.1, args, span),
            Func::With(with) => {
                let mut items = with.args().items.clone();
                items.extend(args.items);
                self.call(with.func().clone(), Args::new(args.span, items), span)
            }
        }
    }

    /// Calls a closure through its memoised query: for all variants first,
    /// and for this evaluation's variant if the call reads `variant`.
    ///
    /// The call's key leaves out where it was made, so that the same call
    /// at two sites is evaluated once (SPEC §2.3): the depth (see
    /// [`Vm::depth_key`]) and the spans of the arguments, which only errors
    /// and argument sinks can show. A closure with a sink is called with
    /// its arguments' spans; a call without them that fails is evaluated
    /// again with them, so that its errors point at the arguments.
    fn call_closure(&mut self, closure: Closure, mut args: Args, span: Span) -> EvalResult<Value> {
        let depth = self.deeper(span)?;
        // What this call, or one around it, made is not the inner call's to
        // anchor when it returns it (#401).
        if self.origin.is_open()
            && args
                .items
                .iter()
                .any(|arg| super::content::would_mark(&arg.value, self.depth))
        {
            for arg in args.items.make_mut() {
                super::content::pass_in(&mut arg.value, self.depth);
            }
            args.changed();
        }
        let key = self.depth_key(depth, false);
        let name = closure.name().cloned();
        let (db, project, mode) = (self.db, self.project, self.mode.clone());
        let unmemoised = self.unmemoised.then(|| self.made.clone());
        // What is left of the limits of a bounded call.
        let left = self.bound.map(|bound| Limits {
            steps: bound.steps.saturating_sub(self.cost.steps),
            memory: bound.memory.saturating_sub(self.cost.bytes),
            depth: bound.depth,
        });
        // The call's memo, or where it is unmemoised the call made here,
        // once per evaluation and kept only for it (`made`): the same
        // evaluation either way, which a repeat reuses as it reuses a memo.
        let call_in = |args: &Args, depth: u32, mode: Mode| -> MemoRef<'a, Value> {
            match &unmemoised {
                None => MemoRef::Kept(super::call_closure(
                    db,
                    project,
                    closure.clone(),
                    args.clone(),
                    depth,
                    mode,
                )),
                Some(made) => {
                    let key = (closure.clone(), args.clone(), depth, mode.clone());
                    if let Some(found) = lock(made).get(&key) {
                        return MemoRef::Made(found.clone());
                    }
                    let memo = Arc::new(super::run_closure(
                        db,
                        project,
                        closure.clone(),
                        args.clone(),
                        depth,
                        mode,
                        left.map(|left| (left, made.clone())),
                    ));
                    lock(made).insert(key, memo.clone());
                    MemoRef::Made(memo)
                }
            }
        };
        let lookup = |args: &Args, depth: u32| {
            let shared = call_in(args, depth, Mode::Shared);
            match (&shared.outcome, &mode) {
                (Err(Stop::NeedsVariant), Mode::Variant(..)) => call_in(args, depth, mode.clone()),
                _ => shared,
            }
        };
        // A call is counted once whatever its arguments' spans, which
        // only its errors can show.
        let anywhere = args.without_spans();
        let call = call_key(&("call", &closure, &anywhere, &self.mode));
        let memo = if closure.has_sink() {
            self.exact(key, depth, |depth| lookup(&args, depth))
        } else {
            let memo = self.exact(key, depth, |depth| lookup(&anywhere, depth));
            // Only errors can show the spans the key left out: those of the
            // call, and those that files it imported recovered from.
            let detached = matches!(&memo.outcome, Err(Stop::Error(error)) if error.has_detached_span())
                || memo.recovered.iter().any(EvalError::has_detached_span);
            if detached {
                self.exact(key, depth, |depth| lookup(&args, depth))
            } else {
                memo
            }
        };
        self.take_on(&memo.recovered);
        self.count_calls(call, &memo, span)?;
        match &memo.outcome {
            // The memo is shared between call sites: what the call made
            // is anchored at this one (SPEC §2.3).
            Ok(value) => {
                let mut value = value.clone();
                anchor(&mut value, self.origin, span, key);
                Ok(value)
            }
            Err(Stop::Error(error)) => {
                let mut error = (**error).clone();
                error.trace_point(
                    span,
                    match name {
                        Some(name) => eco_format!("in this call of `{name}`"),
                        None => "in this call".into(),
                    },
                );
                Err(error.into())
            }
            Err(stop) => Err(stop.clone()),
        }
    }

    fn closure(&mut self, closure: ast::Closure<'_>) -> EvalResult<Value> {
        let mut defaults = EcoVec::new();
        for param in closure.params().children() {
            if let ast::Param::Named(named) = param {
                defaults.push(self.expr(named.expr())?);
            }
        }
        // A closure that uses a variable whose binding failed fails too, so
        // that its calls add no errors of their own.
        let free = free_variables(closure);
        let own = closure.name().map(|name| name.get().as_str());
        let poisoned = free.iter().any(|name| {
            Some(name.as_str()) != own
                && self.scopes.get(name).is_none()
                && self.poisoned.contains(name)
        });
        if poisoned {
            return Err(Stop::Reported);
        }
        let captured = captures(free, |name| {
            // The closure keeps what it captures.
            let value = self.scopes.get(name).cloned();
            self.scopes.disown(name);
            value
        });
        let closure = Closure::new(
            closure.to_untyped().clone(),
            self.file.clone(),
            closure.name().map(|name| name.get().clone()),
            captured.into(),
            defaults,
        );
        Ok(Value::Func(Func::Closure(closure)))
    }

    fn let_binding(&mut self, binding: ast::LetBinding<'_>) -> EvalResult<Value> {
        match binding.kind() {
            ast::LetBindingKind::Normal(pattern) => {
                let value = match binding.init() {
                    Some(init) => self.expr(init)?,
                    None => Value::None,
                };
                self.pattern(pattern, value, true)?;
            }
            ast::LetBindingKind::Closure(name) => {
                let value = match binding.init() {
                    Some(ast::Expr::Closure(closure)) => self.closure(closure)?,
                    _ => bail!(binding.span(), "expected a function"),
                };
                self.define(name.get().clone(), value);
            }
        }
        Ok(Value::None)
    }

    /// Binds (`let`) or assigns a value to a pattern.
    fn pattern(&mut self, pattern: ast::Pattern<'_>, value: Value, bind: bool) -> EvalResult<()> {
        match pattern {
            ast::Pattern::Normal(ast::Expr::Ident(ident)) if bind => {
                self.define(ident.get().clone(), value);
            }
            ast::Pattern::Normal(expr) => {
                if bind {
                    bail!(expr.span(), "cannot bind to this expression");
                }
                self.assign(expr, true, value, expr.span())?;
            }
            ast::Pattern::Placeholder(_) => {}
            ast::Pattern::Parenthesized(p) => self.pattern(p.pattern(), value, bind)?,
            ast::Pattern::Destructuring(destructuring) => match value {
                Value::Array(items) => self.destructure_array(destructuring, items, bind)?,
                Value::Dict(dict) => self.destructure_dict(destructuring, dict, bind)?,
                v => bail!(
                    pattern.span(),
                    "cannot destructure {}",
                    a_type(v.type_name())
                ),
            },
        }
        Ok(())
    }

    fn sink(&mut self, spread: ast::Spread<'_>, value: Value, bind: bool) -> EvalResult<()> {
        if bind {
            if let Some(ident) = spread.sink_ident() {
                self.define(ident.get().clone(), value);
            }
        } else if let Some(expr) = spread.sink_expr() {
            self.assign(expr, true, value, expr.span())?;
        }
        Ok(())
    }

    fn destructure_array(
        &mut self,
        destructuring: ast::Destructuring<'_>,
        items: Array,
        bind: bool,
    ) -> EvalResult<()> {
        let span = destructuring.span();
        let parts: Vec<_> = destructuring.items().collect();
        let fixed = parts
            .iter()
            .filter(|p| !matches!(p, ast::DestructuringItem::Spread(_)))
            .count();
        let has_sink = parts.len() > fixed;
        if items.len() < fixed {
            bail!(span, "not enough elements to destructure");
        }
        if !has_sink && items.len() > fixed {
            bail!(span, "too many elements to destructure");
        }
        let mut i = 0;
        for part in parts {
            match part {
                ast::DestructuringItem::Pattern(pattern) => {
                    self.pattern(pattern, items[i].clone(), bind)?;
                    i += 1;
                }
                ast::DestructuringItem::Named(named) => {
                    bail!(
                        named.span(),
                        "cannot destructure a named pattern from an array"
                    );
                }
                ast::DestructuringItem::Spread(spread) => {
                    let n = items.len() - fixed;
                    let rest: Array = items[i..i + n].iter().cloned().collect();
                    i += n;
                    self.sink(spread, Value::Array(rest), bind)?;
                }
            }
        }
        Ok(())
    }

    fn destructure_dict(
        &mut self,
        destructuring: ast::Destructuring<'_>,
        dict: Dict,
        bind: bool,
    ) -> EvalResult<()> {
        let mut used = Vec::new();
        let mut sink = None;
        for part in destructuring.items() {
            match part {
                ast::DestructuringItem::Pattern(ast::Pattern::Normal(ast::Expr::Ident(ident))) => {
                    let Some(value) = dict.get(ident.get()) else {
                        bail!(
                            ident.span(),
                            "dictionary does not contain key {:?}",
                            ident.get()
                        );
                    };
                    used.push(ident.get().clone());
                    self.pattern(
                        ast::Pattern::Normal(ast::Expr::Ident(ident)),
                        value.clone(),
                        bind,
                    )?;
                }
                ast::DestructuringItem::Named(named) => {
                    let name = named.name();
                    let Some(value) = dict.get(name.get()) else {
                        bail!(
                            name.span(),
                            "dictionary does not contain key {:?}",
                            name.get()
                        );
                    };
                    used.push(name.get().clone());
                    self.pattern(named.pattern(), value.clone(), bind)?;
                }
                ast::DestructuringItem::Spread(spread) => sink = Some(spread),
                ast::DestructuringItem::Pattern(pattern) => bail!(
                    pattern.span(),
                    "cannot destructure an unnamed pattern from a dictionary"
                ),
            }
        }
        if let Some(spread) = sink {
            let rest: Dict = dict
                .iter()
                .filter(|(key, _)| !used.contains(key))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            self.sink(spread, Value::Dict(rest), bind)?;
        }
        Ok(())
    }

    fn while_loop(&mut self, while_loop: ast::WhileLoop<'_>) -> EvalResult<Value> {
        let rows = std::mem::take(&mut self.row_bodies);
        let mut output = Value::None;
        let body = while_loop.body();
        let span = while_loop.span();
        let outer = self.origin;
        let mut index = 0;
        loop {
            self.step(span)?;
            if !self.condition(while_loop.condition())? {
                break;
            }
            // What the iteration makes takes its frame (SPEC §2.3).
            self.origin = outer.within(Frame::Iteration {
                span,
                index,
                item: index,
            });
            let value = self.branch_body(body, rows);
            self.origin = outer;
            index += 1;
            output = self.join(output, value?, body.span())?;
            if self.leave_loop() {
                break;
            }
        }
        Ok(output)
    }

    /// Evaluates the body of a loop or condition. In a grid's body
    /// (`rows`), a content block is that body's markup, where pipe rows
    /// make cells, and an `else if` is a condition there too (SPEC §7.4,
    /// D-596-1).
    fn branch_body(&mut self, body: ast::Expr<'_>, rows: bool) -> EvalResult<Value> {
        if !rows {
            return self.expr(body);
        }
        match body {
            ast::Expr::ContentBlock(block) => {
                self.enter();
                self.rows = true;
                let nested = std::mem::replace(&mut self.nested_rows, true);
                let result = self.markup(block.body());
                self.nested_rows = nested;
                self.rows = false;
                self.exit();
                result.map(Value::Content)
            }
            ast::Expr::Conditional(_) => {
                self.row_bodies = true;
                let result = self.expr(body);
                self.row_bodies = false;
                result
            }
            _ => self.expr(body),
        }
    }

    /// Checks that the switches a scoped rule tests are declared, with the
    /// values it tests (SPEC §6.1).
    fn check_scopes(&self, rule: ast::ScopedRule<'_>) -> EvalResult<()> {
        for scope in rule.scopes() {
            for test in scope.tests() {
                let ast::ScopeTest::Switches(tests) = test else {
                    continue;
                };
                for test in tests {
                    let word = test.word();
                    if let Some((message, hint)) = condition::undeclared(
                        condition::declared(self.db, self.project),
                        test.field().get(),
                        word.as_deref(),
                    ) {
                        return Err(EvalError::new(test.to_untyped().span(), message)
                            .with_hint(hint)
                            .into());
                    }
                }
            }
        }
        Ok(())
    }

    /// `#in-variant(..)[..]` or `#except-variant(..)[..]` standing directly
    /// in a grid's body (SPEC §7.4, D-596-2): its body, as the grid's body,
    /// in the variants it is shown in, and nothing in the others. It reads
    /// `variant` or the variant's switches, as `#if variant == name` does,
    /// so the file is evaluated per variant. A name must be a declared
    /// variant, and the call takes only the condition and the body, since
    /// there is no element left to give fields to.
    fn variant_rows(&mut self, call: ast::FuncCall<'_>) -> EvalResult<Content> {
        let span = call.span();
        self.step(span)?;
        let ast::Expr::Ident(callee) = call.callee() else {
            unreachable!("checked by `is_variant_call`");
        };
        let element = callee.get().as_str();
        let usage = || {
            EvalError::new(
                span,
                eco_format!(
                    "in a grid's body, `#{element}` takes only variants or switches, and its \
                     rows or cells"
                ),
            )
            .with_hint(eco_format!("write `#{element}(\"markscheme\")[| a | b |]`"))
        };
        let mut items = EcoVec::new();
        let mut body = None;
        for arg in call.args().items() {
            let (name, expr) = match arg {
                ast::Arg::Pos(expr) => (None, expr),
                ast::Arg::Named(named)
                    if named.scope().is_none()
                        && !UNIVERSAL_FIELDS.contains(&named.name().get().as_str()) =>
                {
                    (Some(named.name().get().clone()), named.expr())
                }
                _ => return Err(usage().into()),
            };
            match (name.as_deref(), expr) {
                (None | Some(BODY), ast::Expr::ContentBlock(block)) if body.is_none() => {
                    body = Some(block);
                }
                (Some(BODY), _) | (_, ast::Expr::ContentBlock(_)) => return Err(usage().into()),
                _ => {
                    let value = self.expr(expr)?;
                    items.push(Arg {
                        span: expr.span(),
                        name,
                        scope: None,
                        value,
                        spelling: None,
                    });
                }
            }
        }
        let (Some(body), false) = (body, items.is_empty()) else {
            return Err(usage().into());
        };
        let spans: Vec<Span> = items.iter().map(|arg: &Arg| arg.span).collect();
        let (condition, rest) = self.variant_args(element, Args::new(span, items), span)?;
        if !rest.items.is_empty() {
            return Err(usage().into());
        }
        let manifest = self.project.manifest(self.db);
        for name in &condition.names {
            if manifest.variant(name).is_some() {
                continue;
            }
            let declared: Vec<String> = manifest
                .variants
                .iter()
                .map(|v| format!("`{}`", v.name.v))
                .collect();
            return Err(
                EvalError::new(spans[0], eco_format!("no variant `{name}` is declared"))
                    .with_hint(if declared.is_empty() {
                        eco_format!("declare it as `[variants.{name}]` in folio.toml")
                    } else {
                        eco_format!("the declared variants are {}", declared.join(", "))
                    })
                    .into(),
            );
        }
        let Mode::Variant(variant, _) = &self.mode else {
            return Err(Stop::NeedsVariant);
        };
        let values = condition::values(self.db, self.project, variant.clone());
        let holds = condition.holds(values, variant.as_ref());
        if holds != (element == "in-variant") {
            return Ok(Content::new());
        }
        match self.branch_body(ast::Expr::ContentBlock(body), true)? {
            Value::Content(content) => Ok(content),
            _ => Ok(Content::new()),
        }
    }

    /// Handles a `break`, `continue` or `return` at the end of a loop body:
    /// whether to leave the loop.
    fn leave_loop(&mut self) -> bool {
        match self.flow {
            Some(Flow::Break(_)) => {
                self.flow = None;
                true
            }
            Some(Flow::Continue(_)) => {
                self.flow = None;
                false
            }
            Some(Flow::Return(..)) => true,
            None => false,
        }
    }

    fn for_loop(&mut self, for_loop: ast::ForLoop<'_>) -> EvalResult<Value> {
        let rows = std::mem::take(&mut self.row_bodies);
        // The loop keeps the items, not the value it loops over; an array
        // is held while the loop runs (D-677-1).
        let iterable = self.operand(for_loop.iterable())?;
        let hold = match iterable {
            Value::Array(_) => self.hold_operand(for_loop.iterable()),
            _ => None,
        };
        let result = self.loop_over(for_loop, iterable, rows);
        self.scopes.release(hold);
        result
    }

    /// Runs a `for` loop over the value it loops over.
    fn loop_over(
        &mut self,
        for_loop: ast::ForLoop<'_>,
        iterable: Value,
        rows: bool,
    ) -> EvalResult<Value> {
        let items: Array = match iterable {
            Value::Array(items) => items,
            Value::Dict(dict) => dict
                .iter()
                .map(|(k, v)| Value::Array(Array::from([Value::Str(k.clone()), v.clone()])))
                .collect(),
            Value::Str(s) => s.chars().map(|c| Value::Str(c.into())).collect(),
            Value::Args(args) => args.items.into_iter().map(|arg| arg.value).collect(),
            v => bail!(
                for_loop.iterable().span(),
                "cannot loop over {}",
                a_type(v.type_name())
            ),
        };
        let mut output = Value::None;
        let body = for_loop.body();
        let span = for_loop.span();
        let outer = self.origin;
        let mut keys = ItemKeys::default();
        for (index, item) in items.into_iter().enumerate() {
            self.step(span)?;
            // What the iteration makes takes its frame, so that iteration
            // `index` pairs across variants (SPEC §6.1).
            self.origin = outer.within(Frame::Iteration {
                span,
                index: index as u64,
                item: keys.key(&item),
            });
            self.enter();
            let result = self
                .pattern(for_loop.pattern(), item, true)
                .and_then(|()| self.branch_body(body, rows));
            self.exit();
            self.origin = outer;
            output = self.join(output, result?, body.span())?;
            if self.leave_loop() {
                break;
            }
        }
        Ok(output)
    }

    fn import(&mut self, import: ast::ModuleImport<'_>) -> EvalResult<Value> {
        let module = self.load_expr(import.source())?;
        if let Some(name) = import.new_name() {
            self.define(name.get().clone(), Value::Module(module.clone()));
        }
        match import.imports() {
            None if import.new_name().is_none() => match import.bare_name() {
                Ok(name) => self.define(name, Value::Module(module)),
                Err(_) => bail!(
                    import.source().span(),
                    "cannot name the imported module after this path"
                ),
            },
            None => {}
            Some(ast::Imports::Wildcard) => {
                for (name, value) in module.scope().iter() {
                    self.define(name.clone(), value.clone());
                }
                for name in module.failed_names() {
                    self.poisoned.insert(name.clone());
                }
            }
            Some(ast::Imports::Items(items)) => {
                'items: for item in items.iter() {
                    let mut value = Value::Module(module.clone());
                    for ident in item.path().iter() {
                        value = match value {
                            Value::Module(m) => match m.scope().get(ident.get()) {
                                Some(v) => v.clone(),
                                // A binding that failed in the module fails
                                // where it is used, without another error.
                                None if m.failed(ident.get()) => {
                                    self.poisoned.insert(item.bound_name().get().clone());
                                    continue 'items;
                                }
                                None => bail!(
                                    ident.span(),
                                    "module `{}` does not contain `{}`",
                                    m.name(),
                                    ident.get()
                                ),
                            },
                            v => bail!(ident.span(), "{} is not a module", a_type(v.type_name())),
                        };
                    }
                    self.define(item.bound_name().get().clone(), value);
                }
            }
        }
        Ok(Value::None)
    }

    /// The module an import or include names: a file by a literal path, or
    /// a module value.
    fn load_expr(&mut self, source: ast::Expr<'_>) -> EvalResult<Module> {
        if let ast::Expr::Str(path) = source {
            return self.load(&path.get(), path.span());
        }
        match self.expr(source)? {
            Value::Module(module) => Ok(module),
            Value::Str(_) => Err(EvalError::new(source.span(), "the path must be written as a string")
                .with_hint("Folio finds the files a document reads before it runs any script, so paths cannot be computed")
                .into()),
            v => bail!(source.span(), "cannot import from {}", a_type(v.type_name())),
        }
    }

    /// Evaluates a content file named by a path in this file, through its
    /// memoised query.
    fn load(&mut self, text: &str, span: Span) -> EvalResult<Module> {
        if text.starts_with('@') {
            bail!(span, "packages are not supported yet");
        }
        // These are the errors that `check_source` and `build_files` report
        // for the same path, so a front end shows them once.
        let Some(path) = self.file.join(text) else {
            return Err(
                EvalError::new(span, eco_format!("`{text}` is not a path in the project"))
                    .with_hint("Folio reads files only inside the project directory")
                    .into(),
            );
        };
        if path.extension() != Some("fol") {
            return Err(
                EvalError::new(span, eco_format!("`{text}` is not a content file"))
                    .with_hint("only `.fol` files can be imported or included")
                    .into(),
            );
        }
        let Some(file) = source_file(self.db, self.project, path.clone()) else {
            let (message, hint) = missing_source(self.db, self.project, &path);
            let mut error = EvalError::new(span, message);
            if let Some(hint) = hint {
                error = error.with_hint(hint);
            }
            return Err(error.into());
        };
        if path == self.file || reachable(self.db, self.project, file).contains(&self.file) {
            return Err(EvalError::new(span, "cyclic import")
                .with_hint(eco_format!(
                    "`{}` imports or includes this file, directly or through other files",
                    path.as_str()
                ))
                .into());
        }
        let depth = self.deeper(span)?;
        let key = self.depth_key(depth, true);
        let (db, project, mode) = (self.db, self.project, self.mode.clone());
        let memo = self.exact(key, depth, |depth| {
            eval_file_for(db, project, file, &mode, depth)
        });
        self.take_on(&memo.recovered);
        let import = call_key(&("import", &path, &self.mode));
        self.count_calls(import, memo, span)?;
        match &memo.outcome {
            Ok(module) => Ok(module.clone()),
            Err(Stop::Error(error)) => {
                let mut error = (**error).clone();
                error.trace_point(span, eco_format!("in `{}`, evaluated here", path.as_str()));
                Err(error.into())
            }
            Err(stop) => Err(stop.clone()),
        }
    }
}

/// The key of a call or an import in [`Calls`]: a 128-bit hash of what
/// makes it, so that two calls collide with a vanishing chance.
fn call_key(parts: &impl std::hash::Hash) -> u128 {
    use std::hash::Hasher;
    let half = |salt: u8| {
        let mut hasher = crate::hash::keyed();
        hasher.write_u8(salt);
        parts.hash(&mut hasher);
        hasher.finish()
    };
    (u128::from(half(0)) << 64) | u128::from(half(1))
}

/// The variable and the sum of an assignment `x = x + y`, where both `x`
/// are the same variable, written as a bare name.
fn self_sum<'a>(assign: ast::Binary<'a>) -> Option<(ast::Ident<'a>, ast::Binary<'a>)> {
    let ast::Expr::Ident(place) = assign.lhs() else {
        return None;
    };
    let ast::Expr::Binary(sum) = assign.rhs() else {
        return None;
    };
    let ast::Expr::Ident(operand) = sum.lhs() else {
        return None;
    };
    (sum.op() == ast::BinOp::Add && operand.get() == place.get()).then_some((place, sum))
}

/// A step from a variable to the place an assignment changes.
enum Step {
    /// A dictionary field, added if it is missing and the flag is set.
    Field(EcoString, Span, bool),
    /// An item: `.at(key)`.
    At(Value, Span),
}

/// Follows the steps from a value to a place and changes it with `f`. Each
/// array and dictionary on the way updates its depth after the change.
fn descend<R>(
    value: &mut Value,
    steps: &[Step],
    f: impl FnOnce(&mut Value) -> EvalResult<R>,
) -> EvalResult<R> {
    let Some((step, rest)) = steps.split_first() else {
        return f(value);
    };
    match (step, value) {
        (Step::Field(field, span, insert), Value::Dict(dict)) => {
            match dict.update(field, *insert, |place| descend(place, rest, f)) {
                Some(result) => result,
                None => bail!(*span, "dictionary does not contain key {field:?}"),
            }
        }
        (Step::Field(_, span, _), v) => {
            bail!(
                *span,
                "cannot change the fields of {}",
                a_type(v.type_name())
            )
        }
        (Step::At(key, span), Value::Array(items)) => {
            let Value::Int(i) = key else {
                bail!(*span, "expected an integer index");
            };
            let index = library::index(items.len(), *i).at(*span)?;
            items.update(index, |place| descend(place, rest, f))
        }
        (Step::At(key, span), Value::Dict(dict)) => {
            let Value::Str(key) = key else {
                bail!(*span, "expected a string key");
            };
            match dict.update(key, false, |place| descend(place, rest, f)) {
                Some(result) => result,
                None => bail!(*span, "dictionary does not contain key {key:?}"),
            }
        }
        (Step::At(_, span), v) => {
            bail!(
                *span,
                "cannot change the items of {}",
                a_type(v.type_name())
            )
        }
    }
}

/// The labels of an item's body that its first line and its own lines
/// hold ([`Vm::item_labelled`]).
pub(super) struct ItemBody {
    /// The label that ends the body's first line, which labels the item.
    first: Option<Span>,
    /// The labels that stand on lines of their own below it.
    own_line: Vec<Span>,
    /// The labels below the first line.
    later: Vec<Span>,
}

/// Finds the labels of an item's body, in one pass over its nodes. The
/// first line ends at the first line break between the body's nodes after
/// the first content, read from all of them, so a break after a statement
/// or in a comment counts; one inside an element over lines does not end
/// it, so a label after the element still ends the item's first line.
fn item_body(markup: ast::Markup<'_>) -> ItemBody {
    let mut first = None;
    let mut own_line = Vec::new();
    let mut later = Vec::new();
    // The last node of the first line while it lasts, and whether the
    // first line has ended; then whether a line has only begun.
    let mut last: Option<&SyntaxNode> = None;
    let mut first_done = false;
    let mut line_start = false;
    let mut pending: Option<Span> = None;
    for child in markup.to_untyped().children() {
        let kind = child.kind();
        // A comment that ends no line is as a space; one that does, before
        // the first content, is too.
        let comment = matches!(kind, SyntaxKind::LineComment | SyntaxKind::BlockComment);
        let space = matches!(kind, SyntaxKind::Space | SyntaxKind::Parbreak)
            || (comment && !ends_line(child));
        if !first_done {
            if (space || comment) && last.is_none() {
                continue;
            }
            if ends_line(child) {
                first = last
                    .filter(|n| n.kind() == SyntaxKind::Label)
                    .map(|n| n.span());
                first_done = true;
                line_start = true;
                continue;
            }
            if !space {
                last = Some(child);
            }
            continue;
        }
        if kind == SyntaxKind::Label {
            later.push(child.span());
        }
        if ends_line(child) {
            // A label alone on the line that ends here.
            own_line.extend(pending.take());
            line_start = true;
        } else if kind == SyntaxKind::Label && line_start {
            pending = Some(child.span());
            line_start = false;
        } else if !space {
            pending = None;
            line_start = false;
        }
    }
    own_line.extend(pending);
    if !first_done {
        first = last
            .filter(|n| n.kind() == SyntaxKind::Label)
            .map(|n| n.span());
    }
    ItemBody {
        first,
        own_line,
        later,
    }
}

/// Where the label that ends an item's first line went.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub(super) enum FirstLabel {
    /// Evaluation has not reached it: a `break`, `continue` or `return`
    /// stopped the body before it, or there is none.
    Unreached,
    /// To the item.
    Item,
    /// To the display or figure before it.
    Block,
    /// Nowhere: the construct before it failed.
    Failed,
}

/// The hint for a label below an item's first line: where the item's label
/// goes, given whether its first line ends with a label and where that
/// label went.
fn item_hint(first: bool, went: FirstLabel) -> &'static str {
    match (first, went) {
        (true, FirstLabel::Item | FirstLabel::Unreached) => {
            "the item has its label already, on its first line"
        }
        (true, FirstLabel::Block) => {
            "the label on the item's first line went to the display or figure before it; \
             to label the item, start its first line with text and end it with the label"
        }
        (true, FirstLabel::Failed) => {
            "the item's first line ends with a label, after a construct that failed and \
             took the label with it; fix that construct first"
        }
        _ => "to label the item, write the label at the end of its first line",
    }
}

/// The last element of content, skipping spaces, as
/// `Content::last_element_mut` finds it, to read.
fn last_element(content: &Content) -> Option<&super::content::Element> {
    match content
        .nodes()
        .iter()
        .rev()
        .find(|node| !matches!(node, Node::Space(_)))?
    {
        Node::Element(element) if !super::content::is_script_value(element) => Some(element),
        _ => None,
    }
}

/// Whether an element is an item of a list, enum or term list.
fn is_item(element: &super::content::Element) -> bool {
    element.name.namespace.is_none()
        && matches!(
            element.name.name.as_str(),
            "list-item" | "enum-item" | "terms-item"
        )
}

/// Whether a node of markup ends a line: whitespace with a line break, a
/// paragraph break, a line comment, or a block comment over lines.
fn ends_line(node: &SyntaxNode) -> bool {
    match node.kind() {
        SyntaxKind::Parbreak | SyntaxKind::LineComment => true,
        SyntaxKind::Space | SyntaxKind::BlockComment => {
            node.leaf_text().chars().any(folio_syntax::is_newline)
        }
        _ => false,
    }
}

/// The pipe rows on consecutive lines from the first of `items`, a table
/// row, and how many items they and the line breaks between them take.
fn row_run<'s>(items: &[ast::MarkupItem<'s>]) -> (Vec<ast::TableRow<'s>>, usize) {
    let mut rows = Vec::new();
    let mut taken = 0;
    for (i, item) in items.iter().enumerate() {
        match item {
            ast::MarkupItem::Expr(ast::Expr::TableRow(row)) => {
                rows.push(*row);
                taken = i + 1;
            }
            ast::MarkupItem::Expr(ast::Expr::Space(_)) => {}
            // A blank line ends the run, as it ends a paragraph.
            _ => break,
        }
    }
    (rows, taken)
}

/// The element a function makes, directly or with arguments applied.
fn element_of(value: &Value) -> Option<&QualifiedName> {
    fn func(f: &Func) -> Option<&QualifiedName> {
        match f {
            Func::Element(name) => Some(name),
            Func::With(with) => func(with.func()),
            _ => None,
        }
    }
    match value {
        Value::Func(f) => func(f),
        _ => None,
    }
}

/// A call whose body is set once for each of its entries.
#[derive(Debug, Clone, Copy)]
struct ListCall {
    /// Whether it stands directly in a grid's body.
    rows: bool,
    /// Whether it is of `collected` rather than `list-of`.
    collected: bool,
}

/// Whether an element is the built-in `collected`.
fn is_collected(name: &QualifiedName) -> bool {
    name.namespace.is_none() && name.name.as_str() == crate::model::collected::COLLECTED
}

/// Whether an element is the built-in `list-of`.
fn is_list_of(name: &QualifiedName) -> bool {
    name.namespace.is_none() && name.name.as_str() == "list-of"
}

/// Whether an element is an inline formula, which a label cannot name
/// (D-700-1).
fn is_inline_math(element: &super::content::Element) -> bool {
    element.name.namespace.is_none()
        && element.name.name.as_str() == "math"
        && element.kind == folio_component::ElementKind::Inline
}

/// Attaches the label that a heading's or list item's body ended with.
pub(super) fn labelled(mut content: Content, label: Option<ast::Label<'_>>) -> Content {
    if let (Some(label), Some(element)) = (label, content.last_element_mut()) {
        element.label = Some(label.get().into());
    }
    content
}

impl Vm<'_> {
    /// Builds a built-in element that markup produces, checked against its
    /// schema like a call.
    pub(super) fn builtin<'f>(
        &mut self,
        name: &str,
        fields: impl IntoIterator<Item = (&'f str, Value)>,
        span: Span,
    ) -> EvalResult<Content> {
        let name =
            QualifiedName::unqualified(Name::new(name).expect("built-in names are identifiers"));
        let items = fields
            .into_iter()
            .map(|(field, value)| Arg {
                span,
                name: Some(field.into()),
                scope: None,
                value,
                spelling: None,
            })
            .collect();
        self.instantiate(&name, Args::new(span, items), span)
    }

    /// A field of a value: `dict.key`, `module.name`, `heading.level`. A
    /// field of an element that its schema declares, or a universal one,
    /// is `none` when it was not given.
    fn field(&self, target: Value, name: &str, span: Span) -> EvalResult<Value> {
        if let Value::Content(content) = &target
            && let Some(element) = content.as_element()
            && element.field(name).is_none()
            && name != "label"
            && let Some(schema) = crate::model::schema(self.db, self.project, &element.name)
            && (schema.field(name).is_some()
                || schema.slot(name).is_some()
                || (name == BODY && schema.body != Body::None)
                || UNIVERSAL_FIELDS.contains(&name))
        {
            return Ok(match name {
                "id" => element.label.clone().map_or(Value::None, Value::Label),
                _ => Value::None,
            });
        }
        // `<quiz:score>.points`: a value a dynamic element publishes
        // (SPEC §10.6).
        if let Value::Label(label) = target {
            return Ok(super::runtime::published(label, name));
        }
        field(target, name, span)
    }
}

/// A field of a value, as it is stored.
fn field(target: Value, name: &str, span: Span) -> EvalResult<Value> {
    match &target {
        Value::Dict(dict) => match dict.get(name) {
            Some(value) => Ok(value.clone()),
            None => bail!(span, "dictionary does not contain key {name:?}"),
        },
        Value::Module(module) => match module.scope().get(name) {
            Some(value) => Ok(value.clone()),
            // `tok.warn`: a token reference (SPEC §5.4).
            None if let Some(token) = module.token(name) => Ok(token),
            None if module.failed(name) => Err(Stop::Reported),
            None => bail!(span, "module `{}` does not contain `{name}`", module.name()),
        },
        Value::Content(content) => match content.as_element() {
            Some(element) => match element.field(name) {
                Some(value) => Ok(value.clone()),
                None if name == "label" => {
                    Ok(element.label.clone().map_or(Value::None, Value::Label))
                }
                None => bail!(span, "`{}` has no field `{name}`", element.name),
            },
            None => bail!(span, "only content that is one element has fields"),
        },
        Value::Date(date) => match name {
            "year" => Ok(Value::Int(date.year.into())),
            "month" => Ok(Value::Int(date.month.into())),
            "day" => Ok(Value::Int(date.day.into())),
            _ => bail!(span, "a date has no field `{name}`"),
        },
        v => bail!(span, "{} has no fields", a_type(v.type_name())),
    }
}

/// Whether a call names `#in-variant` or `#except-variant`, which a grid's
/// body resolves itself ([`Vm::variant_rows`]).
fn is_variant_call(call: ast::FuncCall<'_>) -> bool {
    matches!(call.callee(), ast::Expr::Ident(ident)
        if matches!(ident.get().as_str(), "in-variant" | "except-variant"))
}

/// The name a call's callee is, for [`is_variant_call`].
fn callee_name(call: ast::FuncCall<'_>) -> EcoString {
    match call.callee() {
        ast::Expr::Ident(ident) => ident.get().clone(),
        _ => EcoString::new(),
    }
}

/// The document's language (`project.lang`), which dates are written in
/// (SPEC §4.4, D-594-1): a query of its own, so that other changes to the
/// manifest leave the evaluations that show dates as they are.
#[salsa::tracked(returns(ref))]
pub(crate) fn document_lang(db: &dyn Db, project: Project) -> folio_text::Lang {
    folio_text::Lang::new(project.manifest(db).project.lang.v.as_str())
        .unwrap_or_else(folio_text::Lang::english)
}

/// Text a script gave, as an error quotes it: at most 32 characters.
fn shortened(text: &str) -> EcoString {
    match text.char_indices().nth(32) {
        Some((end, _)) => eco_format!("{}…", &text[..end]),
        None => text.into(),
    }
}

pub(crate) fn numeric(value: f64, unit: Unit) -> Value {
    match unit {
        Unit::Pt => Value::Length(Length::abs(Abs::pt(value))),
        Unit::Mm => Value::Length(Length::abs(Abs::mm(value))),
        Unit::Cm => Value::Length(Length::abs(Abs::cm(value))),
        Unit::In => Value::Length(Length::abs(Abs::inches(value))),
        Unit::Em => Value::Length(Length::em(Em::new(value))),
        Unit::Rem => Value::Length(Length::rem(Em::new(value))),
        Unit::Rad => Value::Angle(Angle(Scalar::new(value))),
        Unit::Deg => Value::Angle(Angle(Scalar::new(value.to_radians()))),
        Unit::Fr => Value::Fraction(Fraction(Scalar::new(value))),
        Unit::Percent => Value::Ratio(Ratio::new(value / 100.0)),
        Unit::Ms => Value::Duration(Duration(Scalar::new(value / 1000.0))),
        Unit::S => Value::Duration(Duration(Scalar::new(value))),
        Unit::Min => Value::Duration(Duration(Scalar::new(value * 60.0))),
    }
}

/// How a positional parameter is named in "missing argument" errors.
fn pattern_name(pattern: ast::Pattern<'_>) -> EcoString {
    match pattern {
        ast::Pattern::Normal(ast::Expr::Ident(ident)) => ident.get().clone(),
        _ => pattern.to_untyped().full_text(),
    }
}

/// Where the label `label` among the children of `markup` follows a
/// heading on its line and content follows the label on that line, the
/// span of the first of that content: the parser ends a heading's line at
/// its label, so the content falls out of the heading (SPEC §4.2,
/// D-521-1). Comments count as the line breaks they hold; a node that does
/// not parse is reported already, and a `let` or an import makes no content.
fn after_heading_label(markup: &SyntaxNode, label: Span) -> Option<Span> {
    let children = markup.children().as_slice();
    let at = children.iter().position(|child| child.span() == label)?;
    // Spaces and comments within the line.
    let within = |node: &SyntaxNode| {
        !ends_line(node)
            && matches!(
                node.kind(),
                SyntaxKind::Space | SyntaxKind::BlockComment | SyntaxKind::LineComment
            )
    };
    let before = children[..at].iter().rev().find(|n| !within(n))?;
    if before.kind() != SyntaxKind::Heading {
        return None;
    }
    let after = children[at + 1..]
        .iter()
        .find(|n| !within(n) && !matches!(n.kind(), SyntaxKind::Label | SyntaxKind::Hash))?;
    match after.kind() {
        _ if ends_line(after) => None,
        SyntaxKind::Error | SyntaxKind::LetBinding | SyntaxKind::ModuleImport => None,
        _ => Some(after.span()),
    }
}

fn label_without_element(span: Span) -> EvalError {
    EvalError::new(span, "a label must follow an element").with_hint(
        "labels attach to the element before them, such as a heading, a figure or a call",
    )
}

/// The text of a float literal written as an argument, with a sign before
/// it if there is one: `3.00e8`, `-1.6e-19`. `qty` and `num` write the
/// number as it was written (D-324-1). `None` for any other expression.
pub(crate) fn float_spelling(expr: ast::Expr<'_>) -> Option<EcoString> {
    match expr {
        ast::Expr::Float(float) => Some(float.to_untyped().leaf_text().clone()),
        ast::Expr::Unary(unary) => {
            let sign = match unary.op() {
                ast::UnOp::Neg => "-",
                ast::UnOp::Pos => "",
                ast::UnOp::Not => return None,
            };
            let ast::Expr::Float(float) = unary.expr() else {
                return None;
            };
            Some(eco_format!("{sign}{}", float.to_untyped().leaf_text()))
        }
        _ => None,
    }
}

fn steps_exceeded(span: Span, limits: Limits) -> EvalError {
    EvalError::new(
        span,
        eco_format!("evaluation exceeded the limit of {} steps", limits.steps),
    )
    .with_hint("check for a loop that does not end")
}

/// The longest representation of a value that evaluation writes (#625):
/// far more than a document shows, and short enough to write in a few
/// hundred milliseconds, so that a value that holds one part many times
/// fails quickly rather than after writing a third of the memory limit.
pub(crate) const MAX_REPR: usize = 16 * 1024 * 1024;

fn repr_too_long(span: Span) -> EvalError {
    EvalError::new(
        span,
        eco_format!(
            "the representation of this value is longer than {} MiB",
            MAX_REPR / (1024 * 1024)
        ),
    )
    .with_hint("a value that holds the same array or content many times can have a very long representation")
}

fn memory_exceeded(span: Span, limits: Limits) -> EvalError {
    EvalError::new(
        span,
        eco_format!(
            "evaluation exceeded the memory limit of {} MiB",
            limits.memory / (1024 * 1024)
        ),
    )
    .with_hint("check for a string, array or content that keeps growing")
}

pub(super) fn nesting_exceeded(span: Span, what: &str) -> EvalError {
    EvalError::new(
        span,
        eco_format!("{what} nested more than {MAX_NESTING} deep"),
    )
    .with_hint("check for a loop that wraps a value in itself")
}

fn depth_exceeded(span: Span, limits: Limits) -> EvalError {
    EvalError::new(
        span,
        eco_format!(
            "calls and imports are nested more than {} deep",
            limits.depth
        ),
    )
    .with_hint("check for a function that calls itself without end")
}

// ---- Arguments ----

/// Converts a value into an argument type.
pub(crate) trait FromValue: Sized {
    fn from_value(value: Value) -> StrResult<Self>;
}

fn expected(what: &str, value: &Value) -> EcoString {
    eco_format!("expected {what}, found {}", a_type(value.type_name()))
}

impl FromValue for Value {
    fn from_value(value: Value) -> StrResult<Self> {
        Ok(value)
    }
}

impl FromValue for i64 {
    fn from_value(value: Value) -> StrResult<Self> {
        match value {
            Value::Int(v) => Ok(v),
            v => Err(expected("an integer", &v)),
        }
    }
}

impl FromValue for f64 {
    fn from_value(value: Value) -> StrResult<Self> {
        match value {
            Value::Int(v) => Ok(v as f64),
            Value::Float(v) => Ok(v.get()),
            v => Err(expected("a number", &v)),
        }
    }
}

impl FromValue for bool {
    fn from_value(value: Value) -> StrResult<Self> {
        match value {
            Value::Bool(v) => Ok(v),
            v => Err(expected("a boolean", &v)),
        }
    }
}

impl FromValue for EcoString {
    fn from_value(value: Value) -> StrResult<Self> {
        match value {
            Value::Str(v) => Ok(v),
            v => Err(expected("a string", &v)),
        }
    }
}

impl FromValue for Array {
    fn from_value(value: Value) -> StrResult<Self> {
        match value {
            Value::Array(v) => Ok(v),
            v => Err(expected("an array", &v)),
        }
    }
}

impl FromValue for Func {
    fn from_value(value: Value) -> StrResult<Self> {
        match value {
            Value::Func(v) => Ok(v),
            v => Err(expected("a function", &v)),
        }
    }
}

impl FromValue for Content {
    fn from_value(value: Value) -> StrResult<Self> {
        match value {
            Value::Content(v) => Ok(v),
            Value::None => Ok(Content::new()),
            Value::Str(text) => Ok(Content::node(Node::Text {
                text,
                span: Span::detached(),
            })),
            v => Err(expected("content", &v)),
        }
    }
}

impl Args {
    /// Takes the first positional argument.
    pub(crate) fn eat(&mut self) -> Option<Arg> {
        let index = self.items.iter().position(|arg| arg.name.is_none())?;
        let arg = self.items.remove(index);
        self.changed();
        Some(arg)
    }

    /// Takes the first positional argument, converted, if there is one.
    pub(crate) fn find<T: FromValue>(&mut self) -> EvalResult<Option<T>> {
        match self.eat() {
            Some(arg) => T::from_value(arg.value).at(arg.span).map(Some),
            None => Ok(None),
        }
    }

    /// Takes the first positional argument, converted.
    pub(crate) fn expect<T: FromValue>(&mut self, what: &str) -> EvalResult<T> {
        match self.eat() {
            Some(arg) => T::from_value(arg.value).at(arg.span),
            None => bail!(self.span, "missing argument: {what}"),
        }
    }

    /// Takes every named argument with a name (the last one wins), converted.
    pub(crate) fn named<T: FromValue>(&mut self, name: &str) -> EvalResult<Option<T>> {
        let mut found = None;
        while let Some(index) = self
            .items
            .iter()
            .position(|arg| arg.name.as_deref() == Some(name) && arg.scope.is_none())
        {
            let arg = self.items.remove(index);
            self.changed();
            found = Some(T::from_value(arg.value).at(arg.span)?);
        }
        Ok(found)
    }

    /// Takes every argument except the last `keep_pos` positional ones and
    /// the named ones in `keep_named`.
    fn take_sink(&mut self, keep_pos: usize, keep_named: &[&str]) -> Args {
        let positional = self.items.iter().filter(|a| a.name.is_none()).count();
        let mut take_pos = positional.saturating_sub(keep_pos);
        let mut sink = EcoVec::new();
        let mut rest = EcoVec::new();
        for arg in std::mem::take(&mut self.items) {
            let take = match &arg.name {
                None if take_pos > 0 => {
                    take_pos -= 1;
                    true
                }
                None => false,
                Some(name) => !keep_named.contains(&name.as_str()),
            };
            if take {
                sink.push(arg);
            } else {
                rest.push(arg);
            }
        }
        self.items = rest;
        self.changed();
        Args::new(self.span, sink)
    }

    /// Fails at the first argument nobody took.
    pub(crate) fn finish(self) -> EvalResult<()> {
        match self.items.first() {
            None => Ok(()),
            Some(Arg {
                name: Some(name),
                scope: Some(scope),
                span,
                ..
            }) => Err(
                EvalError::new(*span, eco_format!("unexpected argument: {name}@{scope}"))
                    .with_hint("only element fields can be limited to a variant or target")
                    .into(),
            ),
            Some(Arg {
                name: Some(name),
                span,
                ..
            }) => bail!(*span, "unexpected argument: {name}"),
            Some(arg) => bail!(arg.span, "unexpected argument"),
        }
    }
}

/// A memo of an evaluation, or an evaluation made without one (#901).
enum MemoRef<'m, T> {
    /// The memo of a query.
    Kept(&'m Memo<T>),
    /// An evaluation made where it was asked for, kept for the evaluation
    /// that asked.
    Made(Arc<Memo<T>>),
}

impl<T> Deref for MemoRef<'_, T> {
    type Target = Memo<T>;

    fn deref(&self) -> &Memo<T> {
        match self {
            Self::Kept(memo) => memo,
            Self::Made(memo) => memo,
        }
    }
}

/// The calls made without the memo of [`super::call_closure`], by what the
/// memo is keyed on: the closure, the arguments, the depth and the mode.
pub(super) type Made = std::collections::HashMap<(Closure, Args, u32, Mode), Arc<Memo<Value>>>;

impl Vm<'_> {
    /// Forgets the calls made without the memo (#901), once what made them,
    /// a plot's sampling, is done.
    pub(crate) fn forget_made(&mut self) {
        lock(&self.made).clear();
    }

    /// Bounds this evaluation and the calls it makes by `limits`, all of
    /// them made without the memo and kept in `made` meanwhile.
    pub(super) fn bound_by(&mut self, limits: Limits, made: Arc<std::sync::Mutex<Made>>) {
        self.limits = limits;
        self.bound = Some(limits);
        self.unmemoised = true;
        self.made = made;
    }
}

/// Locks a mutex, whose map stays whole if a thread panicked holding it.
fn lock<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// The variable a place is, where it is a whole variable rather than a part
/// of one: `x` or `(x)`.
/// Where a value that a method or field is read from keeps its storage,
/// so that what the read answers can be checked for sharing it, without
/// a copy of the value that would share it meanwhile (D-677-1).
struct Storage {
    at: Option<(usize, usize)>,
    content: bool,
}

impl Storage {
    fn of(value: &Value) -> Self {
        Self {
            at: value.storage(),
            content: matches!(value, Value::Content(_)),
        }
    }

    /// Whether `result` may share the storage: it is the value read from,
    /// or holds it as an item. Content, a function or arguments may hold it
    /// deeper, so anything but a plain value, a string, an array or a
    /// dictionary may keep it, and anything but a plain value read from
    /// content.
    fn kept_by(&self, result: &Value) -> bool {
        let Some(at) = self.at else {
            return false;
        };
        if self.content {
            return !result.is_plain();
        }
        let shares = |value: &Value| value.storage() == Some(at);
        match result {
            Value::Str(_) => shares(result),
            Value::Array(items) => shares(result) || items.iter().any(shares),
            Value::Dict(dict) => shares(result) || dict.iter().any(|(_, value)| shares(value)),
            _ => !result.is_plain(),
        }
    }
}

/// Whether a call's argument is a variable or a literal, whose evaluation
/// runs no other code ([`Vm::native_call`]).
fn plain_arg(arg: ast::Arg<'_>) -> bool {
    let plain = |expr: ast::Expr<'_>| {
        matches!(
            expr,
            ast::Expr::Ident(_)
                | ast::Expr::None(_)
                | ast::Expr::Auto(_)
                | ast::Expr::Bool(_)
                | ast::Expr::Int(_)
                | ast::Expr::Float(_)
                | ast::Expr::Numeric(_)
                | ast::Expr::Str(_)
        )
    };
    match arg {
        ast::Arg::Pos(expr) => plain(expr),
        ast::Arg::Named(named) => plain(named.expr()),
        ast::Arg::Spread(_) => false,
    }
}

fn variable_of(place: ast::Expr<'_>) -> Option<ast::Ident<'_>> {
    match place {
        ast::Expr::Ident(ident) => Some(ident),
        ast::Expr::Parenthesized(p) => variable_of(p.expr()),
        _ => None,
    }
}
