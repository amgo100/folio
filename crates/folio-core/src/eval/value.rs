//! The values scripts compute with (SPEC §4.4).

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::{self, Debug, Formatter, Write};
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;
use std::sync::{Arc, OnceLock};

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{Abs, Color, Em, Name, QualifiedName, Ratio, Scalar};
use folio_syntax::{Span, SyntaxNode};

use super::content::Content;
use super::vm::NativeFn;
use crate::project::{Date, ProjectPath};

/// How many bytes of a representation are written between calls of the
/// check that cancels it ([`Value::repr_within`]).
const REPR_CHECK_BYTES: usize = 64 * 1024;

/// A value: what an expression evaluates to.
///
/// Equality and hashing are structural, so values can be keys of memoised
/// calls and results can be compared for early cutoff (SPEC §2.3). The `==`
/// operator of the language is looser: it compares `1` and `1.0` as equal.
#[derive(Debug, Clone, Default)]
pub enum Value {
    /// `none`: no value.
    #[default]
    None,
    /// `auto`: a value the core decides.
    Auto,
    /// A boolean.
    Bool(bool),
    /// An integer.
    Int(i64),
    /// A float.
    Float(Scalar),
    /// A length: absolute, relative to the font size, or both.
    Length(Length),
    /// An angle.
    Angle(Angle),
    /// A ratio or percentage: `50%`.
    Ratio(Ratio),
    /// A fraction of the remaining space: `1fr`.
    Fraction(Fraction),
    /// A duration: `2.4s`, `5min`.
    Duration(Duration),
    /// A colour: `rgb("1f5fa8")`.
    Color(Color),
    /// A string.
    Str(EcoString),
    /// A label: `<fig:ball>`.
    Label(EcoString),
    /// A calendar date, such as `today`.
    Date(Date),
    /// Markup content.
    Content(Content),
    /// A formula of the math tree (SPEC §8): the `tree` field of a `math`
    /// element.
    Math(folio_math::Formula),
    /// An array.
    Array(Array),
    /// A dictionary.
    Dict(Dict),
    /// A function.
    Func(Func),
    /// The arguments a function was called with, as an argument sink
    /// (`..args`) holds them.
    Args(Args),
    /// A module: an imported file, or a namespace such as `calc`.
    Module(Module),
    /// A reference to a stylesheet token, `tok.warn` (SPEC §5.4). Content
    /// is evaluated once for every build, so the name is kept and the
    /// style stage resolves it against the tokens of each build.
    Token(EcoString),
    /// A keyword call for a property value, which a layout hint passes to
    /// the style stage as a stylesheet writes it: `minmax(2cm, 1fr)` and
    /// `repeat(3, auto)` in `column-tracks` (SPEC §7.4).
    Call(Name, Array),
}

impl Value {
    /// The name of the value's type, as `type` returns it.
    pub fn type_name(&self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Auto => "auto",
            Self::Bool(_) => "bool",
            Self::Int(_) => "int",
            Self::Float(_) => "float",
            Self::Length(_) => "length",
            Self::Angle(_) => "angle",
            Self::Ratio(_) => "ratio",
            Self::Fraction(_) => "fraction",
            Self::Duration(_) => "duration",
            Self::Color(_) => "color",
            Self::Str(_) => "str",
            Self::Label(_) => "label",
            Self::Date(_) => "date",
            Self::Content(_) => "content",
            Self::Array(_) => "array",
            Self::Dict(_) => "dictionary",
            Self::Func(_) => "function",
            Self::Args(_) => "arguments",
            Self::Module(_) => "module",
            Self::Token(_) => "token",
            Self::Call(name, _) if name.as_str() == "repeat" => "track list",
            Self::Call(..) => "track",
            Self::Math(_) => "formula",
        }
    }

    /// The content the value is or its lists hold, in order, each list it
    /// shares looked at once: `a = (a, a)` forty times is a list of 2^40
    /// items (#491).
    pub(crate) fn contents(&self) -> Vec<&Content> {
        self.contents_unseen(&mut HashSet::new())
    }

    /// [`Value::contents`], but for the lists of `seen`, by their storage
    /// and length, which it adds those it looks at to.
    pub(crate) fn contents_unseen(&self, seen: &mut HashSet<(usize, usize)>) -> Vec<&Content> {
        fn add<'v>(
            value: &'v Value,
            seen: &mut HashSet<(usize, usize)>,
            out: &mut Vec<&'v Content>,
        ) {
            match value {
                Value::Content(content) => out.push(content),
                Value::Array(items) if seen.insert((items.storage(), items.len())) => {
                    for item in items.iter() {
                        add(item, seen, out);
                    }
                }
                _ => {}
            }
        }
        let mut out = Vec::new();
        add(self, seen, &mut out);
        out
    }

    /// The value as source code would write it, where it can be written:
    /// `"text"`, `(1, 2)`, `12pt`.
    pub fn repr(&self) -> EcoString {
        let mut out = EcoString::new();
        let _ = self.write_repr(&mut out, usize::MAX);
        out
    }

    /// The value as [`Value::repr`] writes it, or [`TooLong`] as soon as it
    /// is longer than `limit` bytes.
    ///
    /// A value can hold one part many times, as `(a, a)` does, so its
    /// representation can be exponentially longer than the memory it takes.
    /// Every part writes at least one byte, so the work this does is bounded
    /// by the limit too. `check` is called every [`REPR_CHECK_BYTES`]
    /// bytes or so of an array's, a dictionary's or arguments' items, so
    /// that a long representation can be cancelled.
    pub(crate) fn repr_within(
        &self,
        limit: usize,
        check: &mut dyn FnMut(),
    ) -> Result<EcoString, TooLong> {
        let mut out = EcoString::new();
        self.write_repr_checked(&mut out, limit, check)?;
        Ok(out)
    }

    /// The value as [`Value::repr`] writes it, up to about `limit` bytes,
    /// and whether that is all of it. The work is bounded by the limit:
    /// every part writes at least one byte.
    pub fn repr_up_to(&self, limit: usize) -> (EcoString, bool) {
        let mut out = EcoString::new();
        let whole = self.write_repr(&mut out, limit).is_ok();
        (out, whole)
    }

    pub(crate) fn write_repr(&self, out: &mut EcoString, limit: usize) -> Result<(), TooLong> {
        self.write_repr_checked(out, limit, &mut || {})
    }

    fn write_repr_checked(
        &self,
        out: &mut EcoString,
        limit: usize,
        check: &mut dyn FnMut(),
    ) -> Result<(), TooLong> {
        // Writes an item, calling `check` when the text has passed into
        // another block of `REPR_CHECK_BYTES` bytes.
        let mut item = |value: &Value, out: &mut EcoString| {
            let block = out.len() / REPR_CHECK_BYTES;
            value.write_repr_checked(out, limit, check)?;
            if out.len() / REPR_CHECK_BYTES != block {
                check();
            }
            Ok(())
        };
        if out.len() > limit {
            return Err(TooLong);
        }
        match self {
            Self::None => out.push_str("none"),
            Self::Auto => out.push_str("auto"),
            Self::Bool(v) => out.push_str(if *v { "true" } else { "false" }),
            Self::Int(v) => write!(out, "{v}").unwrap(),
            Self::Float(v) => out.push_str(&repr_float(v.get())),
            Self::Length(v) => out.push_str(&v.repr()),
            Self::Angle(v) => write!(out, "{}deg", repr_float(v.to_deg())).unwrap(),
            Self::Ratio(v) => write!(out, "{}%", repr_float(v.get() * 100.0)).unwrap(),
            Self::Fraction(v) => write!(out, "{}fr", repr_float(v.get())).unwrap(),
            Self::Duration(v) => write!(out, "{}s", repr_float(v.seconds())).unwrap(),
            Self::Color(c) => {
                write!(out, "rgb(\"{:02x}{:02x}{:02x}", c.r, c.g, c.b).unwrap();
                if c.a != 255 {
                    write!(out, "{:02x}", c.a).unwrap();
                }
                out.push_str("\")");
            }
            Self::Str(s) => write_str_repr(out, s, limit)?,
            Self::Label(l) => write!(out, "<{l}>").unwrap(),
            Self::Date(d) => write!(out, "date({d})").unwrap(),
            Self::Content(c) => c.write_repr(out, limit)?,
            Self::Array(items) => {
                out.push('(');
                for (i, entry) in items.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    item(entry, out)?;
                }
                if items.len() == 1 {
                    out.push(',');
                }
                out.push(')');
            }
            Self::Dict(dict) => {
                if dict.is_empty() {
                    out.push_str("(:)");
                    return Ok(());
                }
                out.push('(');
                for (i, (key, value)) in dict.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    if folio_syntax::is_ident(key) {
                        out.push_str(key);
                    } else {
                        write_str_repr(out, key, limit)?;
                    }
                    out.push_str(": ");
                    item(value, out)?;
                }
                out.push(')');
            }
            Self::Func(func) => out.push_str(&func.repr()),
            Self::Args(args) => {
                out.push_str("arguments(");
                for (i, arg) in args.items.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    if let Some(name) = &arg.name {
                        write!(out, "{name}: ").unwrap();
                    }
                    item(&arg.value, out)?;
                }
                out.push(')');
            }
            Self::Module(m) => write!(out, "<module {}>", m.name()).unwrap(),
            Self::Token(name) => write!(out, "tok.{name}").unwrap(),
            Self::Call(name, args) => {
                write!(out, "{name}(").unwrap();
                for (i, arg) in args.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    item(arg, out)?;
                }
                out.push(')');
            }
            Self::Math(formula) => {
                // A formula is written whole, so its length is bounded
                // first: its nodes can share one long text.
                let mut budget = limit.saturating_sub(out.len()) as u64;
                for line in formula.lines() {
                    let label = line.label.as_ref().map_or(0, |label| label.name.len());
                    take(&mut budget, 16 + label as u64)?;
                    repr_budget(&line.row, &mut budget)?;
                }
                write!(out, "formula({})", formula.repr()).unwrap()
            }
        }
        if out.len() > limit {
            return Err(TooLong);
        }
        Ok(())
    }

    /// How deeply the value nests (SPEC §4.4): `0` for a value that holds
    /// no other values, and one more than its deepest part for an array, a
    /// dictionary, arguments, a closure, a function with arguments applied,
    /// and an element or slot in content. Content is as deep as its deepest
    /// node, a module as its deepest binding or its content, and a formula
    /// as its deepest row of the math tree. Every value caches its depth,
    /// so this takes constant time.
    pub fn depth(&self) -> u32 {
        match self {
            Self::Content(c) => c.depth(),
            Self::Array(a) | Self::Call(_, a) => a.depth(),
            Self::Dict(d) => d.depth(),
            Self::Func(f) => f.depth(),
            Self::Args(a) => a.depth(),
            Self::Module(m) => m.depth(),
            Self::Math(formula) => formula.depth(),
            _ => 0,
        }
    }

    /// What the content and the text the value holds cost where it is
    /// placed, in the bytes counted against the memory limit (D-1782-1): a
    /// string's length, content's [`Content::placed_size`], a formula's
    /// nodes and their text, and for an array or a dictionary that of its
    /// values, each as often as it occurs. Cached, so this takes constant
    /// time, and at most [`MAX_PLACED`].
    pub(crate) fn placed_size(&self) -> u64 {
        let size = match self {
            Self::Str(s) => s.len() as u64,
            Self::Content(c) => c.placed_size(),
            Self::Array(a) | Self::Call(_, a) => a.nesting.placed,
            Self::Dict(d) => d.placed_size(),
            Self::Math(formula) => formula
                .size()
                .saturating_mul(NODE)
                .saturating_add(formula.text_len()),
            _ => 0,
        };
        size.min(MAX_PLACED)
    }

    /// Where the value's storage is, for a string, array, content or
    /// dictionary: its address and length, which tell whether two values
    /// share it without holding either ([`Value::same_storage`]).
    pub(crate) fn storage(&self) -> Option<(usize, usize)> {
        fn at<T>(a: &[T]) -> Option<(usize, usize)> {
            Some((a.as_ptr() as usize, a.len()))
        }
        match self {
            // A short string keeps its bytes inside the value, where no
            // other value can share them, and where another value may be
            // put later: it has no storage of its own.
            Self::Str(s) => {
                let bytes = s.as_bytes().as_ptr() as usize;
                let value = std::ptr::from_ref(self) as usize;
                if (value..value + size_of::<Self>()).contains(&bytes) {
                    return None;
                }
                at(s.as_bytes())
            }
            Self::Array(a) => at(a.as_slice()),
            Self::Content(c) => at(c.nodes()),
            Self::Dict(d) => Some((d.storage_address(), d.len())),
            _ => None,
        }
    }

    /// Whether the value holds no storage that another value could share:
    /// a number, a length, a colour or another plain value, which a call
    /// can answer without keeping its arguments.
    pub(crate) fn is_plain(&self) -> bool {
        matches!(
            self,
            Self::None
                | Self::Auto
                | Self::Bool(_)
                | Self::Int(_)
                | Self::Float(_)
                | Self::Length(_)
                | Self::Angle(_)
                | Self::Ratio(_)
                | Self::Fraction(_)
                | Self::Duration(_)
                | Self::Color(_)
                | Self::Date(_)
        )
    }

    /// Whether two strings, arrays, dictionaries or content share their
    /// storage, so that they are the same value: shared storage is never
    /// changed in place. Two empty arrays or empty content always do, as
    /// they point at the same empty storage. Other values that share
    /// nothing, and values of other types, do not, even when they are
    /// equal.
    pub(crate) fn same_storage(&self, other: &Self) -> bool {
        fn same<T>(a: &[T], b: &[T]) -> bool {
            a.len() == b.len() && std::ptr::eq(a.as_ptr(), b.as_ptr())
        }
        match (self, other) {
            (Self::Str(a), Self::Str(b)) => same(a.as_bytes(), b.as_bytes()),
            (Self::Array(a), Self::Array(b)) => same(a.as_slice(), b.as_slice()),
            (Self::Content(a), Self::Content(b)) => same(a.nodes(), b.nodes()),
            (Self::Dict(a), Self::Dict(b)) => a.same_storage(b),
            _ => false,
        }
    }

    /// The number of bytes a value takes, as the memory limit counts them
    /// (SPEC §4.4): the length of a string, and a fixed size per item of an
    /// array ([`ITEM`]) or of a dictionary, content sequence or arguments
    /// ([`NODE`]). Items are not counted recursively, because they are
    /// shared rather than copied; what they hold counts where markup places
    /// them ([`Value::placed_size`]).
    pub(crate) fn shallow_size(&self) -> u64 {
        let (len, size) = match self {
            Self::Str(s) => return s.len() as u64,
            Self::Array(a) | Self::Call(_, a) => (a.len(), ITEM),
            Self::Dict(d) => (d.len(), NODE),
            Self::Content(c) => (c.len(), NODE),
            Self::Args(a) => (a.items.len(), NODE),
            _ => (1, ITEM),
        };
        len as u64 * size
    }
}

/// The bytes an item of an array counts against the memory limit
/// ([`Value::shallow_size`]): at least what a value takes.
///
/// The sizes are fixed rather than measured, so that whether a document is
/// within the limit does not depend on the platform.
pub(crate) const ITEM: u64 = 64;

/// The bytes a node of content, a pair of a dictionary or an argument
/// counts against the memory limit ([`Value::shallow_size`]): at least what
/// each takes.
pub(crate) const NODE: u64 = 144;

/// The most [`Value::placed_size`] tells: far more than any memory limit,
/// and little enough that a sum of as many as an array can hold is exact, so
/// that taking a value out leaves what the others count.
pub(crate) const MAX_PLACED: u64 = 1 << 36;

impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Str(a), Self::Str(b))
            | (Self::Label(a), Self::Label(b))
            | (Self::Token(a), Self::Token(b)) => same_key_text(a, b),
            (Self::Bool(a), Self::Bool(b)) => a == b,
            (Self::Int(a), Self::Int(b)) => a == b,
            (Self::Float(a), Self::Float(b)) => a == b,
            (Self::Length(a), Self::Length(b)) => a == b,
            (Self::Angle(a), Self::Angle(b)) => a == b,
            (Self::Ratio(a), Self::Ratio(b)) => a == b,
            (Self::Fraction(a), Self::Fraction(b)) => a == b,
            (Self::Duration(a), Self::Duration(b)) => a == b,
            (Self::Color(a), Self::Color(b)) => a == b,
            (Self::Date(a), Self::Date(b)) => a == b,
            (Self::Content(a), Self::Content(b)) => a == b,
            (Self::Math(a), Self::Math(b)) => a == b,
            (Self::Array(a), Self::Array(b)) => a == b,
            (Self::Dict(a), Self::Dict(b)) => a == b,
            (Self::Func(a), Self::Func(b)) => a == b,
            (Self::Args(a), Self::Args(b)) => a == b,
            (Self::Module(a), Self::Module(b)) => a == b,
            (Self::Call(a, x), Self::Call(b, y)) => a == b && x == y,
            (Self::None, Self::None) | (Self::Auto, Self::Auto) => true,
            // Every variant is listed, so that a new one is not forgotten
            // above.
            (
                Self::None
                | Self::Auto
                | Self::Bool(_)
                | Self::Int(_)
                | Self::Float(_)
                | Self::Length(_)
                | Self::Angle(_)
                | Self::Ratio(_)
                | Self::Fraction(_)
                | Self::Duration(_)
                | Self::Color(_)
                | Self::Str(_)
                | Self::Label(_)
                | Self::Date(_)
                | Self::Content(_)
                | Self::Math(_)
                | Self::Array(_)
                | Self::Dict(_)
                | Self::Func(_)
                | Self::Args(_)
                | Self::Module(_)
                | Self::Token(_)
                | Self::Call(..),
                _,
            ) => false,
        }
    }
}

impl Eq for Value {}

impl Hash for Value {
    fn hash<H: Hasher>(&self, state: &mut H) {
        std::mem::discriminant(self).hash(state);
        match self {
            Self::None | Self::Auto => {}
            Self::Bool(v) => v.hash(state),
            Self::Int(v) => v.hash(state),
            Self::Float(v) => v.hash(state),
            Self::Length(v) => v.hash(state),
            Self::Angle(v) => v.hash(state),
            Self::Ratio(v) => v.hash(state),
            Self::Fraction(v) => v.hash(state),
            Self::Duration(v) => v.hash(state),
            Self::Color(v) => v.hash(state),
            Self::Str(v) | Self::Label(v) | Self::Token(v) => hash_text(v, state),
            Self::Date(v) => v.hash(state),
            Self::Content(v) => v.hash(state),
            Self::Math(v) => v.hash(state),
            Self::Array(v) => v.hash(state),
            Self::Dict(v) => v.hash(state),
            Self::Func(v) => v.hash(state),
            Self::Args(v) => v.hash(state),
            Self::Module(v) => v.hash(state),
            Self::Call(name, args) => {
                name.hash(state);
                args.hash(state);
            }
        }
    }
}

/// From how many bytes a value is long, as the memory limit counts it
/// (D-1802-1): an array, a dictionary or content that costs this much to
/// hold and to place caches its hash, and a string of this many bytes is
/// hashed and compared once however often a value holds it.
pub(crate) const LONG: u64 = 1024;

/// Whether a container caches its hash: one that holds containers, whose
/// parts can be shared, or that is long, which is `size` bytes with what
/// it holds. Values that are equal agree on both.
pub(crate) fn caches_hash(depth: u32, size: u64) -> bool {
    depth >= 2 || size >= LONG
}

/// The long strings read in full on a thread, by the address of their
/// storage, while evaluations and hashes run on it ([`KeepTexts`]).
///
/// Each is held here, so that its storage is neither freed nor changed in
/// place, and what was read of it stays true.
#[derive(Default)]
struct Texts {
    /// How many evaluations and hashes run.
    running: u32,
    kept: HashMap<usize, KeptText>,
    /// The bytes of the strings kept because they were read, without those
    /// kept because they equal one.
    bytes: u64,
    /// The most bytes kept, after which it starts anew: the memory limit of
    /// the evaluations running. What an evaluation counts stops it before
    /// it reaches them, but a sum such as `d.x += y` does not count the
    /// string it may copy. Outside an evaluation nothing limits them, since
    /// the value being hashed holds them anyway.
    limit: Option<u64>,
}

struct KeptText {
    text: EcoString,
    hash: u64,
    /// The address of a kept string this one is known to be equal to, or its
    /// own: the lowest, so that joining strings one by one settles.
    same: usize,
}

thread_local! {
    static TEXTS: RefCell<Texts> = RefCell::default();
}

impl Texts {
    /// Keeps a string that was read in full, if anything runs.
    fn keep(&mut self, text: &EcoString, hash: u64) {
        if self.running == 0 {
            return;
        }
        let len = text.len() as u64;
        if self
            .limit
            .is_some_and(|limit| self.bytes.saturating_add(len) > limit)
        {
            self.kept.clear();
            self.bytes = 0;
        }
        self.bytes += len;
        let same = text.as_ptr() as usize;
        self.insert(text, hash, same);
    }

    /// Records that two strings are equal, if one is kept, and keeps the
    /// other with it. It takes nothing from the limit: it is a copy that
    /// the memo tables hold, and a string that fits must not be pushed out
    /// by its copies.
    fn join(&mut self, a: &EcoString, b: &EcoString) {
        let (x, y) = (self.get(a), self.get(b));
        let Some(hash) = x.or(y).map(|kept| kept.hash) else {
            return;
        };
        // One of the two is kept, so `same` names a string that is.
        let same = [x, y].into_iter().flatten().map(|kept| kept.same).min();
        let Some(same) = same else { return };
        if x.zip(y).is_none_or(|(x, y)| x.same != y.same) {
            self.insert(a, hash, same);
            self.insert(b, hash, same);
        }
    }

    fn insert(&mut self, text: &EcoString, hash: u64, same: usize) {
        let kept = KeptText {
            text: text.clone(),
            hash,
            same,
        };
        self.kept.insert(text.as_ptr() as usize, kept);
    }

    fn get(&self, text: &EcoString) -> Option<&KeptText> {
        let kept = self.kept.get(&(text.as_ptr() as usize))?;
        debug_assert_eq!(kept.text.len(), text.len());
        Some(kept)
    }
}

/// Hashes a string. A long one writes a hash of its own, which is computed
/// once per storage while an evaluation runs, or outside one while the hash
/// of a value that holds it does: `(s,) * 60000` holds one string that
/// often, and a loop can pass one to as many calls (D-1838-1).
pub(crate) fn hash_text<H: Hasher>(text: &EcoString, state: &mut H) {
    if (text.len() as u64) < LONG {
        text.hash(state);
        return;
    }
    state.write_u64(kept_hash(text).unwrap_or_else(|| {
        let hash = long_hash(text);
        TEXTS.with_borrow_mut(|texts| texts.keep(text, hash));
        hash
    }));
}

/// The hash of a long string, read in full.
pub(crate) fn long_hash(text: &str) -> u64 {
    let mut hasher = crate::hash::keyed();
    text.hash(&mut hasher);
    hasher.finish()
}

/// The hash of a long string ([`long_hash`]) that was read before.
pub(crate) fn kept_hash(text: &EcoString) -> Option<u64> {
    TEXTS.with_borrow(|texts| texts.get(text).map(|kept| kept.hash))
}

/// Remembers the long strings that are hashed ([`hash_text`]) until the
/// outermost of the evaluations and hashes running on the thread ends.
pub(crate) struct KeepTexts(
    /// It counts on the thread it was made on.
    PhantomData<*const ()>,
);

impl KeepTexts {
    fn enter() -> Self {
        TEXTS.with_borrow_mut(|texts| texts.running += 1);
        Self(PhantomData)
    }

    /// For an evaluation of this memory limit.
    pub(crate) fn evaluation(memory: u64) -> Self {
        TEXTS.with_borrow_mut(|texts| texts.limit = texts.limit.max(Some(memory)));
        Self::enter()
    }
}

impl Drop for KeepTexts {
    fn drop(&mut self) {
        TEXTS.with_borrow_mut(|texts| {
            texts.running -= 1;
            if texts.running == 0 {
                texts.limit = None;
                if !texts.kept.is_empty() {
                    *texts = Texts::default();
                }
            }
        });
    }
}

/// Whether two strings are equal. Two long ones are not compared where they
/// share their storage or are kept and known to be equal or not, and once
/// while a comparison of values that hold them runs ([`compare_once`]).
///
/// It keeps neither, as the operators of the language need: extending a
/// variable in place after comparing it copies nothing (D-677-1).
pub(crate) fn same_text(a: &EcoString, b: &EcoString) -> bool {
    if a.len() != b.len() || (a.len() as u64) < LONG {
        return a == b;
    }
    let (at, other) = (a.as_ptr() as usize, b.as_ptr() as usize);
    if at == other {
        return true;
    }
    let known = TEXTS.with_borrow(|texts| match (texts.get(a), texts.get(b)) {
        (Some(a), Some(b)) if a.same == b.same => Some(true),
        (Some(a), Some(b)) if a.hash != b.hash => Some(false),
        _ => None,
    });
    known.unwrap_or_else(|| compare_once(at, other, Equality::Strict, || a == b))
}

/// Whether two strings in the keys of memos are equal, as [`same_text`]
/// answers. Where one was hashed ([`hash_text`]) they are compared once
/// while an evaluation runs, since the memos an earlier evaluation left
/// hold strings of other storage, which each call compares with its own.
pub(crate) fn same_key_text(a: &EcoString, b: &EcoString) -> bool {
    let equal = same_text(a, b);
    if equal && a.len() as u64 >= LONG && a.as_ptr() != b.as_ptr() {
        TEXTS.with_borrow_mut(|texts| texts.join(a, b));
    }
    equal
}

/// Writes a string as code writes it, or fails without writing it when it
/// would make `out` longer than `limit` bytes: escaping can make a string
/// several times longer.
pub(crate) fn write_str_repr(out: &mut EcoString, s: &str, limit: usize) -> Result<(), TooLong> {
    let escaped = s.chars().try_fold(out.len().saturating_add(2), |len, c| {
        // A string's representation leaves `'` as it is.
        let escaped = match c {
            '\'' => 1,
            c => c.escape_debug().map(char::len_utf8).sum(),
        };
        let len = len.saturating_add(escaped);
        (len <= limit).then_some(len)
    });
    if escaped.is_none() {
        return Err(TooLong);
    }
    write!(out, "{s:?}").unwrap();
    Ok(())
}

/// Takes from `budget` at least the bytes the representation of `row`
/// writes, or fails once it is spent. Each node is visited once for each
/// time it occurs, which a formula's node limit bounds.
fn repr_budget(row: &folio_math::Row, budget: &mut u64) -> Result<(), TooLong> {
    use folio_math::Node;
    /// More than any node writes besides its text and its rows, and more
    /// than a row writes besides its nodes.
    const OWN: u64 = 64;
    take(budget, OWN)?;
    for node in row.nodes() {
        let text = match node {
            Node::Ident(atom) | Node::Number(atom) | Node::Symbol(atom) | Node::Text(atom) => {
                // Escaped, a character takes at most ten bytes.
                10 * atom.text.len() as u64
            }
            Node::Operator(op) => op.name.len() as u64,
            _ => 0,
        };
        take(budget, OWN + text)?;
        for inner in node.rows() {
            repr_budget(inner, budget)?;
        }
    }
    Ok(())
}

/// Takes `bytes` from `budget`, or fails when it has fewer.
fn take(budget: &mut u64, bytes: u64) -> Result<(), TooLong> {
    *budget = budget.checked_sub(bytes).ok_or(TooLong)?;
    Ok(())
}

/// A representation that would be longer than its limit
/// ([`Value::repr_within`]).
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub(crate) struct TooLong;

/// A cached depth, which equality and hashing ignore: it follows from the
/// value that holds it.
#[derive(Copy, Clone)]
struct Depth(u32);

impl PartialEq for Depth {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for Depth {}

impl Hash for Depth {
    fn hash<H: Hasher>(&self, _: &mut H) {}
}

impl Debug for Depth {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// The hash of a value that holds other values, computed when it is first
/// needed and shared by the value's clones.
///
/// Hashing walks a value as a tree. A value can hold one part many times,
/// as `(a, a)` does, and a loop that doubles an array this way makes one
/// whose tree is exponentially large. With the hash of each part cached
/// where its clones share it, hashing such a value hashes each part once.
/// A value whose hash is cached writes that hash where it would write its
/// parts, so values that are equal must agree on whether they cache: the
/// containers decide by their exact depth and size ([`caches_hash`]), and
/// arguments and functions with arguments applied always cache.
#[derive(Clone, Default)]
pub(crate) struct LazyHash(Option<Arc<OnceLock<u64>>>);

impl LazyHash {
    /// A hash that is cached, or written as the parts are.
    pub(crate) fn new(cached: bool) -> Self {
        Self(cached.then(Arc::default))
    }

    /// Writes the hash of a value whose parts `parts` writes: the cached
    /// hash, computed first if needed, or else the parts.
    pub(crate) fn write<H: Hasher>(&self, state: &mut H, parts: impl FnOnce(&mut dyn Hasher)) {
        match &self.0 {
            Some(cell) => state.write_u64(*cell.get_or_init(|| {
                let _texts = KeepTexts::enter();
                let mut hasher = crate::hash::keyed();
                parts(&mut hasher);
                hasher.finish()
            })),
            None => parts(state),
        }
    }

    /// The cached hash, if it was computed.
    pub(crate) fn get(&self) -> Option<u64> {
        self.0.as_ref()?.get().copied()
    }

    /// Whether two values certainly differ, because their cached hashes do.
    pub(crate) fn differ(&self, other: &Self) -> bool {
        matches!((self.get(), other.get()), (Some(a), Some(b)) if a != b)
    }

    /// Forgets the hash after the value changed. Its clones, which did not
    /// change, keep theirs.
    pub(crate) fn reset(&mut self, cached: bool) {
        match &mut self.0 {
            Some(cell) if cached => match Arc::get_mut(cell) {
                Some(cell) => {
                    cell.take();
                }
                None => *self = Self::new(true),
            },
            _ => *self = Self::new(cached),
        }
    }
}

/// Which equality a comparison of two values asks for.
#[derive(Copy, Clone, Eq, PartialEq, Hash)]
pub(crate) enum Equality {
    /// Structural equality: `Eq`.
    Strict,
    /// The language's `==`, which compares `1` and `1.0` as equal.
    Loose,
    /// The order of `<` and sorting: the pairs it found equal.
    Order,
    /// `==` on content: structural, but for the origins of elements
    /// ([`super::content::Content::same_but_origins`]).
    ButOrigins,
}

/// The comparisons running on a thread, and the pairs of containers they
/// found equal, by the address of their storage and the equality.
type Comparisons = (u32, HashSet<(usize, usize, Equality)>);

thread_local! {
    static EQUAL: RefCell<Comparisons> = RefCell::new((0, HashSet::new()));
}

/// Compares two containers that hold containers, whose storage is at `a`
/// and `b`, with `compare`, remembering the pairs found equal until the
/// outermost comparison ends.
///
/// Like hashing, comparing walks values as trees, and two values built
/// alike, each holding its parts many times, are exponentially large trees.
/// Comparing each pair of parts once makes it linear. While a comparison
/// runs, both values are borrowed, so their storage cannot move or change.
pub(crate) fn compare_once(
    a: usize,
    b: usize,
    equality: Equality,
    compare: impl FnOnce() -> bool,
) -> bool {
    /// Leaves a comparison, forgetting the pairs when it was the outermost,
    /// also when a comparison unwinds.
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

    let key = (a, b, equality);
    let known = EQUAL.with_borrow_mut(|(running, equal)| {
        *running += 1;
        equal.contains(&key)
    });
    let _leave = Leave;
    if known {
        return true;
    }
    let result = compare();
    if result {
        EQUAL.with_borrow_mut(|(_, equal)| equal.insert(key));
    }
    result
}

impl PartialEq for LazyHash {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for LazyHash {}

impl Debug for LazyHash {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str("..")
    }
}

/// Writes a float as code would: `1.0`, `0.25`, `1e30`.
pub(crate) fn repr_float(v: f64) -> String {
    if v.is_infinite() {
        return if v > 0.0 { "inf".into() } else { "-inf".into() };
    }
    format!("{v:?}")
}

/// An array of values.
///
/// It caches its depth ([`Value::depth`]), which its methods keep exact.
/// Equality, hashing and debug output are those of its items.
#[derive(Clone)]
pub struct Array {
    items: EcoVec<Value>,
    nesting: Nesting,
    hash: LazyHash,
}

impl Array {
    /// An empty array.
    pub fn new() -> Self {
        Self {
            items: EcoVec::new(),
            nesting: Nesting::EMPTY,
            hash: LazyHash::default(),
        }
    }

    /// An empty array with room for `capacity` items.
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            items: EcoVec::with_capacity(capacity),
            nesting: Nesting::EMPTY,
            hash: LazyHash::default(),
        }
    }

    /// How deeply the array nests: one more than its deepest item.
    pub fn depth(&self) -> u32 {
        self.nesting.depth
    }

    /// The items.
    pub fn as_slice(&self) -> &[Value] {
        &self.items
    }

    /// The address of the array's storage, for [`compare_once`].
    pub(crate) fn storage(&self) -> usize {
        self.items.as_ptr() as usize
    }

    /// Appends an item.
    pub fn push(&mut self, value: Value) {
        self.nesting.added(&value);
        self.items.push(value);
        self.changed();
    }

    /// Inserts an item at an index, shifting the ones after it.
    pub fn insert(&mut self, index: usize, value: Value) {
        self.nesting.added(&value);
        self.items.insert(index, value);
        self.changed();
    }

    /// Removes and returns the last item.
    pub fn pop(&mut self) -> Option<Value> {
        let value = self.items.pop()?;
        self.removed(Counted::of(&value));
        self.changed();
        Some(value)
    }

    /// Removes and returns the item at an index.
    pub fn remove(&mut self, index: usize) -> Value {
        let value = self.items.remove(index);
        self.removed(Counted::of(&value));
        self.changed();
        value
    }

    /// Changes the item at an index in place, and returns what `f`
    /// returns.
    pub(crate) fn update<R>(&mut self, index: usize, f: impl FnOnce(&mut Value) -> R) -> R {
        let item = &mut self.items.make_mut()[index];
        let before = Counted::of(item);
        let result = f(item);
        // The changed item counts as removed and added again.
        self.nesting.added(item);
        self.removed(before);
        self.changed();
        result
    }

    /// Whether the array caches its hash, and is compared once with
    /// another ([`compare_once`]).
    pub(crate) fn caches_hash(&self) -> bool {
        self.nesting.caches_hash(self.items.len(), ITEM)
    }

    /// Forgets the hash after a change.
    fn changed(&mut self) {
        self.hash.reset(self.caches_hash());
    }

    /// Uncounts an item that was removed or replaced.
    fn removed(&mut self, item: Counted) {
        let items = &self.items;
        self.nesting
            .removed(item, || Nesting::measure(items.iter()));
    }
}

/// One more than the deepest of some values.
pub(crate) fn depth_of<'a>(values: impl IntoIterator<Item = &'a Value>) -> u32 {
    Nesting::measure(values).depth
}

/// What a value counts in the array or dictionary that holds it.
#[derive(Copy, Clone)]
struct Counted {
    /// [`Value::depth`].
    depth: u32,
    /// [`Value::placed_size`].
    placed: u64,
}

impl Counted {
    fn of(value: &Value) -> Self {
        Self {
            depth: value.depth(),
            placed: value.placed_size(),
        }
    }
}

/// The depth of an array or a dictionary, and what placing its values costs
/// ([`Value::placed_size`]), kept exact as values come and go. The depth is
/// one more than its deepest value, and how many values are that deep. Only
/// removing the last of those lowers the depth, so only that rescans the
/// values, and taking items one by one from an array whose items are all
/// equally deep takes constant time each.
#[derive(Copy, Clone)]
struct Nesting {
    depth: u32,
    /// As many as an array can hold in 256 GB.
    deepest: u32,
    placed: u64,
}

impl Nesting {
    /// No values.
    const EMPTY: Self = Self {
        depth: 1,
        deepest: 0,
        placed: 0,
    };

    /// The nesting of some values.
    fn measure<'a>(values: impl IntoIterator<Item = &'a Value>) -> Self {
        let mut nesting = Self::EMPTY;
        for value in values {
            nesting.added(value);
        }
        nesting
    }

    /// Counts a value that was added.
    fn added(&mut self, value: &Value) {
        self.placed = self.placed.saturating_add(value.placed_size());
        let depth = value.depth().saturating_add(1);
        if depth > self.depth {
            self.depth = depth;
            self.deepest = 1;
        } else if depth == self.depth {
            self.deepest += 1;
        }
    }

    /// Whether the array or dictionary of this nesting, of `len` values
    /// that count `size` bytes each, caches its hash.
    fn caches_hash(&self, len: usize, size: u64) -> bool {
        caches_hash(self.depth, self.placed.saturating_add(len as u64 * size))
    }

    /// Uncounts a value that was removed, rescanning the values that are
    /// left when it was the last of the deepest.
    fn removed(&mut self, value: Counted, values: impl FnOnce() -> Self) {
        self.placed = self.placed.saturating_sub(value.placed);
        if value.depth.saturating_add(1) == self.depth {
            self.deepest -= 1;
            if self.deepest == 0 && self.depth > 1 {
                *self = values();
            }
        }
    }
}

impl Default for Array {
    fn default() -> Self {
        Self::new()
    }
}

impl std::ops::Deref for Array {
    type Target = [Value];

    fn deref(&self) -> &[Value] {
        &self.items
    }
}

impl PartialEq for Array {
    fn eq(&self, other: &Self) -> bool {
        let same = self.items.as_ptr() == other.items.as_ptr() && self.len() == other.len();
        if same || self.len() != other.len() || self.hash.differ(&other.hash) {
            return same;
        }
        if !self.caches_hash() {
            return self.items == other.items;
        }
        compare_once(
            self.items.as_ptr() as usize,
            other.items.as_ptr() as usize,
            Equality::Strict,
            || self.items == other.items,
        )
    }
}

impl Eq for Array {}

impl Hash for Array {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.hash
            .write(state, |mut state| self.items.hash(&mut state));
    }
}

impl Debug for Array {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        self.items.fmt(f)
    }
}

impl From<EcoVec<Value>> for Array {
    fn from(items: EcoVec<Value>) -> Self {
        let nesting = Nesting::measure(items.iter());
        Self {
            hash: LazyHash::new(nesting.caches_hash(items.len(), ITEM)),
            items,
            nesting,
        }
    }
}

impl<const N: usize> From<[Value; N]> for Array {
    fn from(items: [Value; N]) -> Self {
        Self::from(EcoVec::from(items))
    }
}

impl FromIterator<Value> for Array {
    fn from_iter<T: IntoIterator<Item = Value>>(iter: T) -> Self {
        Self::from(iter.into_iter().collect::<EcoVec<_>>())
    }
}

impl Extend<Value> for Array {
    fn extend<T: IntoIterator<Item = Value>>(&mut self, iter: T) {
        for value in iter {
            self.push(value);
        }
    }
}

impl IntoIterator for Array {
    type Item = Value;
    type IntoIter = ecow::vec::IntoIter<Value>;

    fn into_iter(self) -> Self::IntoIter {
        self.items.into_iter()
    }
}

impl<'a> IntoIterator for &'a Array {
    type Item = &'a Value;
    type IntoIter = std::slice::Iter<'a, Value>;

    fn into_iter(self) -> Self::IntoIter {
        self.items.iter()
    }
}

/// A length: an absolute part, a part relative to the font size and a part
/// relative to the root font size, `2em + 3pt + 1rem` (SPEC §4.4).
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Hash)]
pub struct Length {
    /// The absolute part.
    pub abs: Abs,
    /// The part relative to the font size.
    pub em: Em,
    /// The part relative to the root font size: the `doc` element's, or on
    /// a slide on another master than the deck's, the slide's (D-1635-1).
    pub rem: Em,
}

impl From<Abs> for Length {
    fn from(abs: Abs) -> Self {
        Self {
            abs,
            em: Em::zero(),
            rem: Em::zero(),
        }
    }
}

impl Length {
    /// Whether it is less than nothing at any font size: a part of it is
    /// negative and none is positive.
    pub fn is_negative(&self) -> bool {
        let parts = [self.abs.to_pt(), self.em.get(), self.rem.get()];
        parts.iter().any(|p| *p < 0.0) && parts.iter().all(|p| *p <= 0.0)
    }

    /// An absolute length.
    pub fn abs(abs: Abs) -> Self {
        Self {
            abs,
            ..Self::default()
        }
    }

    /// A length relative to the font size.
    pub fn em(em: Em) -> Self {
        Self {
            em,
            ..Self::default()
        }
    }

    /// A length relative to the root font size.
    pub fn rem(rem: Em) -> Self {
        Self {
            rem,
            ..Self::default()
        }
    }

    /// Whether it has no relative part, so that it is [`Self::abs`] alone.
    pub fn is_absolute(&self) -> bool {
        self.em.is_zero() && self.rem.is_zero()
    }

    /// The absolute length it is at a font size and a root font size.
    pub fn at(&self, font_size: Abs, root_size: Abs) -> Abs {
        self.abs + self.em.at(font_size) + self.rem.at(root_size)
    }

    fn repr(&self) -> String {
        let mut parts = Vec::new();
        if !self.abs.is_zero() || self.is_absolute() {
            parts.push(format!("{}pt", repr_float(self.abs.to_pt())));
        }
        if !self.em.is_zero() {
            parts.push(format!("{}em", repr_float(self.em.get())));
        }
        if !self.rem.is_zero() {
            parts.push(format!("{}rem", repr_float(self.rem.get())));
        }
        parts.join(" + ")
    }
}

/// An angle, stored in radians.
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct Angle(pub Scalar);

impl Angle {
    /// The angle in degrees.
    pub fn to_deg(self) -> f64 {
        self.0.get().to_degrees()
    }
}

/// A fraction of the remaining space: `1fr`.
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct Fraction(pub Scalar);

impl Fraction {
    /// The number of fractions.
    pub fn get(self) -> f64 {
        self.0.get()
    }
}

/// A duration, stored in seconds.
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct Duration(pub Scalar);

impl Duration {
    /// The duration in seconds.
    pub fn seconds(self) -> f64 {
        self.0.get()
    }
}

/// A dictionary: string keys in insertion order.
///
/// Two dictionaries are equal only when their pairs are in the same order,
/// because iteration order is visible to scripts.
#[derive(Clone)]
pub struct Dict {
    map: Arc<Pairs>,
    /// One more than the deepest value, kept exact by the methods.
    nesting: Nesting,
    hash: LazyHash,
}

impl Dict {
    /// An empty dictionary.
    pub fn new() -> Self {
        Self::default()
    }

    /// How deeply the dictionary nests: one more than its deepest value.
    pub fn depth(&self) -> u32 {
        self.nesting.depth
    }

    /// What placing its values costs ([`Value::placed_size`]).
    pub(crate) fn placed_size(&self) -> u64 {
        self.nesting.placed
    }

    /// The number of pairs.
    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// Whether two dictionaries share their storage.
    pub(crate) fn same_storage(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.map, &other.map)
    }

    /// The address of the pairs' storage ([`Value::storage`]).
    pub(crate) fn storage_address(&self) -> usize {
        Arc::as_ptr(&self.map) as *const u8 as usize
    }

    /// Whether there are no pairs.
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// The value of a key.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.map.get(key)
    }

    /// The pairs, in insertion order.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = (&EcoString, &Value)> {
        self.map.iter()
    }

    /// Inserts a pair, replacing the value of an existing key in place.
    pub fn insert(&mut self, key: EcoString, value: Value) {
        self.nesting.added(&value);
        if let Some(old) = Arc::make_mut(&mut self.map).insert(key, value) {
            self.removed(Counted::of(&old));
        }
        self.changed();
    }

    /// Removes a key, keeping the order of the others.
    pub fn remove(&mut self, key: &str) -> Option<Value> {
        let value = Arc::make_mut(&mut self.map).remove(key)?;
        self.removed(Counted::of(&value));
        self.changed();
        Some(value)
    }

    /// Changes the value of a key in place, inserting `none` first if the
    /// key is missing and `insert` is true, and returns what `f` returns;
    /// `None` if the key is missing and `insert` is false.
    pub(crate) fn update<R>(
        &mut self,
        key: &str,
        insert: bool,
        f: impl FnOnce(&mut Value) -> R,
    ) -> Option<R> {
        let map = Arc::make_mut(&mut self.map);
        let found = map.slot(key);
        let existed = found.is_some();
        let slot = match found {
            Some(slot) => slot,
            None if insert => map.push(key.into(), Value::None),
            None => return None,
        };
        let value = map.value_at(slot);
        let before = Counted::of(value);
        let result = f(value);
        // The changed value counts as removed and added again. A key that
        // was inserted held `none`, which counts as added.
        self.nesting.added(value);
        if existed {
            self.removed(before);
        }
        self.changed();
        Some(result)
    }

    /// Whether the dictionary caches its hash, and is compared once with
    /// another ([`compare_once`]).
    pub(crate) fn caches_hash(&self) -> bool {
        self.nesting.caches_hash(self.len(), NODE)
    }

    /// Forgets the hash after a change.
    fn changed(&mut self) {
        self.hash.reset(self.caches_hash());
    }

    /// Uncounts a value that was removed or replaced.
    fn removed(&mut self, value: Counted) {
        let map = &self.map;
        self.nesting
            .removed(value, || Nesting::measure(map.values()));
    }
}

impl Default for Dict {
    fn default() -> Self {
        Self {
            map: Arc::default(),
            nesting: Nesting::EMPTY,
            hash: LazyHash::default(),
        }
    }
}

impl PartialEq for Dict {
    fn eq(&self, other: &Self) -> bool {
        if Arc::ptr_eq(&self.map, &other.map) {
            return true;
        }
        if self.len() != other.len() || self.hash.differ(&other.hash) {
            return false;
        }
        let compare = || {
            self.map
                .iter()
                .zip(other.map.iter())
                .all(|((a, x), (b, y))| same_key_text(a, b) && x == y)
        };
        if !self.caches_hash() {
            return compare();
        }
        compare_once(
            Arc::as_ptr(&self.map) as usize,
            Arc::as_ptr(&other.map) as usize,
            Equality::Strict,
            compare,
        )
    }
}

impl Dict {
    /// The address of the dictionary's storage, for [`compare_once`].
    pub(crate) fn storage(&self) -> usize {
        Arc::as_ptr(&self.map) as usize
    }
}

impl Eq for Dict {}

impl Hash for Dict {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.hash.write(state, |mut state| {
            state.write_usize(self.map.len());
            for (key, value) in self.map.iter() {
                hash_text(key, &mut state);
                value.hash(&mut state);
            }
        });
    }
}

impl Debug for Dict {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_map().entries(self.map.iter()).finish()
    }
}

impl FromIterator<(EcoString, Value)> for Dict {
    fn from_iter<T: IntoIterator<Item = (EcoString, Value)>>(iter: T) -> Self {
        let iter = iter.into_iter();
        let mut map = Pairs::default();
        map.slots.reserve_exact(iter.size_hint().0);
        for (key, value) in iter {
            map.insert(key, value);
        }
        let nesting = Nesting::measure(map.values());
        Self {
            hash: LazyHash::new(nesting.caches_hash(map.len(), NODE)),
            map: Arc::new(map),
            nesting,
        }
    }
}

/// The pairs of a dictionary in insertion order. A removed pair leaves an
/// empty slot rather than shifting the pairs after it, which would make
/// removing keys in insertion order take quadratic time; the slots are
/// compacted once at least half of them are empty, which keeps removal
/// amortised constant time. Empty slots are invisible: iteration, length,
/// equality and hashing see only the pairs, in insertion order.
#[derive(Clone, Default)]
struct Pairs {
    /// The pairs in insertion order, `None` where one was removed.
    slots: Vec<Option<(EcoString, Value)>>,
    /// The number of pairs.
    count: usize,
    /// The slot of each key, once there have been more than [`SMALL`]
    /// pairs, until there are half as many:
    /// most dictionaries, an element's fields among them, are smaller, and
    /// finding a key among a few by comparing them is faster than hashing
    /// it, and copying them, as a copy-on-write change of a shared
    /// dictionary does, is one vector's copy (#622).
    index: Option<KeyIndex>,
}

/// The most pairs a dictionary finds its keys among by comparing them.
const SMALL: usize = 8;

/// The slot of each key of [`Pairs`], hashed with `foldhash`, which is
/// faster than the standard library's SipHash and, like it, seeded at
/// random, so that a script cannot choose keys that collide (#622).
///
/// It offers no way to iterate its keys, so the order of its hash table,
/// which the seed decides, can never reach a script or an output (SPEC
/// §2.4): only lookups read it, and [`Pairs::slots`] keeps the insertion
/// order.
#[derive(Clone, Default)]
struct KeyIndex(HashMap<EcoString, usize, foldhash::fast::RandomState>);

impl KeyIndex {
    fn get(&self, key: &str) -> Option<&usize> {
        self.0.get(key)
    }

    fn get_mut(&mut self, key: &str) -> Option<&mut usize> {
        self.0.get_mut(key)
    }

    fn insert(&mut self, key: EcoString, slot: usize) -> Option<usize> {
        self.0.insert(key, slot)
    }

    fn remove(&mut self, key: &str) -> Option<usize> {
        self.0.remove(key)
    }
}

impl Pairs {
    /// The number of pairs.
    fn len(&self) -> usize {
        self.count
    }

    /// Whether there are no pairs.
    fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// The slot of a key.
    fn slot(&self, key: &str) -> Option<usize> {
        match &self.index {
            Some(index) => index.get(key).copied(),
            None => self
                .slots
                .iter()
                .position(|pair| pair.as_ref().is_some_and(|(k, _)| k.as_str() == key)),
        }
    }

    /// The value of a key.
    fn get(&self, key: &str) -> Option<&Value> {
        let slot = self.slot(key)?;
        self.slots[slot].as_ref().map(|(_, value)| value)
    }

    /// The value in a slot that holds a pair, to change in place.
    fn value_at(&mut self, slot: usize) -> &mut Value {
        let (_, value) = self.slots[slot]
            .as_mut()
            .expect("a key's slot holds a pair");
        value
    }

    /// Inserts a pair at the end, or replaces the value of an existing key
    /// in place and returns the old value.
    fn insert(&mut self, key: EcoString, value: Value) -> Option<Value> {
        if let Some(slot) = self.slot(&key) {
            return Some(std::mem::replace(self.value_at(slot), value));
        }
        self.push(key, value);
        None
    }

    /// Adds a pair of a key it does not hold at the end, and returns its
    /// slot.
    fn push(&mut self, key: EcoString, value: Value) -> usize {
        let slot = self.slots.len();
        if let Some(index) = &mut self.index {
            index.insert(key.clone(), slot);
        }
        self.slots.push(Some((key, value)));
        self.count += 1;
        if self.index.is_none() && self.count > SMALL {
            self.index_slots();
        }
        slot
    }

    /// Indexes the slot of every pair.
    fn index_slots(&mut self) {
        let mut index = KeyIndex::default();
        for (slot, pair) in self.slots.iter().enumerate() {
            if let Some((key, _)) = pair {
                index.insert(key.clone(), slot);
            }
        }
        self.index = Some(index);
    }

    /// Removes a key, leaving an empty slot.
    fn remove(&mut self, key: &str) -> Option<Value> {
        let slot = match &mut self.index {
            Some(index) => index.remove(key)?,
            None => self.slot(key)?,
        };
        let (_, value) = self.slots[slot].take().expect("a key's slot holds a pair");
        self.count -= 1;
        if self.count == 0 {
            self.slots.clear();
            self.index = None;
            return Some(value);
        }
        // A dictionary that shrinks well below the threshold drops its
        // index; the slack keeps one near it from building and dropping
        // its index in turn.
        if self.count <= SMALL / 2 {
            self.index = None;
        }
        if self.slots.len() >= 2 * self.count {
            self.compact();
        }
        Some(value)
    }

    /// Drops the empty slots, keeping the order of the pairs.
    fn compact(&mut self) {
        self.slots.retain(Option::is_some);
        if let Some(index) = &mut self.index {
            for (slot, pair) in self.slots.iter().enumerate() {
                let (key, _) = pair.as_ref().expect("only pairs remain");
                *index.get_mut(key).expect("every pair is indexed") = slot;
            }
        }
    }

    /// The pairs, in insertion order.
    fn iter(&self) -> PairsIter<'_> {
        PairsIter {
            slots: self.slots.iter(),
            remaining: self.len(),
        }
    }

    /// The values, in insertion order.
    fn values(&self) -> impl Iterator<Item = &Value> {
        self.iter().map(|(_, value)| value)
    }
}

/// The pairs of a dictionary, skipping empty slots.
struct PairsIter<'a> {
    slots: std::slice::Iter<'a, Option<(EcoString, Value)>>,
    /// The number of pairs not yet yielded.
    remaining: usize,
}

impl<'a> Iterator for PairsIter<'a> {
    type Item = (&'a EcoString, &'a Value);

    fn next(&mut self) -> Option<Self::Item> {
        let (key, value) = self.slots.by_ref().flatten().next()?;
        self.remaining -= 1;
        Some((key, value))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.remaining, Some(self.remaining))
    }
}

impl ExactSizeIterator for PairsIter<'_> {}

/// Variables by name: the bindings of a module, or the variables a closure
/// captured.
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub struct Scope(Arc<BTreeMap<EcoString, Value>>);

impl Scope {
    /// The value of a variable.
    pub fn get(&self, name: &str) -> Option<&Value> {
        self.0.get(name)
    }

    /// The variables, by name.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = (&EcoString, &Value)> {
        self.0.iter()
    }

    /// The number of variables.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether there are no variables.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl From<BTreeMap<EcoString, Value>> for Scope {
    fn from(map: BTreeMap<EcoString, Value>) -> Self {
        Self(Arc::new(map))
    }
}

/// A module: the bindings and content of an evaluated file, or a namespace
/// of functions such as `calc`.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Module(Arc<ModuleRepr>);

#[derive(Debug, Eq, PartialEq, Hash)]
struct ModuleRepr {
    name: EcoString,
    scope: Scope,
    content: Content,
    failed: BTreeSet<EcoString>,
    /// The depth of its deepest binding or of its content.
    depth: Depth,
    /// Whether this is `tok`, whose every field is a token reference.
    tokens: bool,
}

impl Module {
    /// A module with a name, bindings and content.
    pub fn new(name: impl Into<EcoString>, scope: Scope, content: Content) -> Self {
        Self::partial(name, scope, content, BTreeSet::new())
    }

    /// A module of a file that was evaluated around failures: `failed`
    /// holds the names that a failed `let` or import would have bound.
    pub(crate) fn partial(
        name: impl Into<EcoString>,
        scope: Scope,
        content: Content,
        failed: BTreeSet<EcoString>,
    ) -> Self {
        let depth = scope
            .iter()
            .map(|(_, value)| value.depth())
            .max()
            .unwrap_or(0)
            .max(content.depth());
        Self(Arc::new(ModuleRepr {
            name: name.into(),
            scope,
            content,
            failed,
            depth: Depth(depth),
            tokens: false,
        }))
    }

    /// The `tok` namespace (SPEC §5.4): `tok.warn` is a reference to the
    /// stylesheet token `$warn`, which the style stage resolves for each
    /// build, since evaluation reads no stylesheet.
    pub fn tokens() -> Self {
        Self(Arc::new(ModuleRepr {
            name: "tok".into(),
            scope: Scope::default(),
            content: Content::new(),
            failed: BTreeSet::new(),
            depth: Depth(0),
            tokens: true,
        }))
    }

    /// The field `name` of the `tok` namespace: a token reference. `None`
    /// for any other module, whose fields are its bindings.
    pub fn token(&self, name: &str) -> Option<Value> {
        self.0.tokens.then(|| Value::Token(name.into()))
    }

    /// How deeply the module nests: as deeply as its deepest binding or its
    /// content. A module adds no depth of its own, because modules nest
    /// only through imports, which the depth limit of calls bounds.
    pub fn depth(&self) -> u32 {
        self.0.depth.0
    }

    /// The module's name: a file's stem, or the namespace.
    pub fn name(&self) -> &EcoString {
        &self.0.name
    }

    /// The top-level bindings.
    pub fn scope(&self) -> &Scope {
        &self.0.scope
    }

    /// The content of the file.
    pub fn content(&self) -> &Content {
        &self.0.content
    }

    /// Whether the module would bind a name but for a failure, which was
    /// reported where it happened.
    pub fn failed(&self, name: &str) -> bool {
        self.0.failed.contains(name)
    }

    /// The names the module would bind but for failures.
    pub(crate) fn failed_names(&self) -> &BTreeSet<EcoString> {
        &self.0.failed
    }
}

/// A function: built into the standard library, a closure defined in a
/// script, or an element.
#[derive(Clone, Eq, PartialEq, Hash)]
pub enum Func {
    /// A function of the standard library.
    Native(NativeFunc),
    /// A closure defined in a script.
    Closure(Closure),
    /// An element: calling it makes an instance (SPEC §4.3).
    Element(QualifiedName),
    /// A component's maths function: calling it in code makes an inline
    /// formula of the call (SPEC §8.4).
    Math(QualifiedName),
    /// A slot of an element, `statement` of `example`: calling it makes the
    /// sub-block that fills the slot. It is defined only while the
    /// arguments of a call of the element are evaluated.
    Slot(Arc<(QualifiedName, Name)>),
    /// A function with some arguments already applied: `f.with(x)`.
    With(Arc<Applied>),
}

impl Func {
    /// The function's name, if it has one.
    pub fn name(&self) -> Option<EcoString> {
        match self {
            Self::Native(f) => Some(f.name.into()),
            Self::Closure(c) => c.name().cloned(),
            Self::Element(name) | Self::Math(name) => Some(eco_format!("{name}")),
            Self::Slot(slot) => Some(slot.1.as_str().into()),
            Self::With(inner) => inner.func().name(),
        }
    }

    /// How deeply the function nests: a closure's depth, one more than the
    /// deeper of the function and the arguments for a function with
    /// arguments applied, and `0` otherwise.
    pub fn depth(&self) -> u32 {
        match self {
            Self::Closure(c) => c.depth(),
            Self::With(with) => with
                .func()
                .depth()
                .max(with.args().depth())
                .saturating_add(1),
            Self::Native(_) | Self::Element(_) | Self::Math(_) | Self::Slot(_) => 0,
        }
    }

    fn repr(&self) -> EcoString {
        match self {
            Self::Closure(c) if c.name().is_none() => "(..) => ..".into(),
            _ => self.name().unwrap_or_default(),
        }
    }
}

impl Debug for Func {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "Func({})", self.repr())
    }
}

/// A function of the standard library.
#[derive(Copy, Clone)]
pub struct NativeFunc {
    /// The name, unique in the library: `range`, `calc.sqrt`.
    pub name: &'static str,
    pub(crate) func: NativeFn,
}

impl PartialEq for NativeFunc {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
    }
}

impl Eq for NativeFunc {}

impl Debug for NativeFunc {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "NativeFunc({})", self.name)
    }
}

impl Hash for NativeFunc {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.name.hash(state);
    }
}

/// A closure: a function defined in a script, with the variables it
/// captured.
///
/// Its hash is computed once, when it is made, because calls are memoised
/// with the closure as part of the key and the key is hashed on every call
/// (SPEC §2.3).
#[derive(Clone)]
pub struct Closure(Arc<(u64, ClosureRepr)>);

#[derive(Eq, PartialEq)]
struct ClosureRepr {
    /// The `Closure` syntax node: parameters and body.
    node: SyntaxNode,
    /// The file it was defined in, which paths in its body are relative to.
    file: ProjectPath,
    /// The name of a closure defined with `let f(..) = ..`.
    name: Option<EcoString>,
    /// The values of the free variables of its body, when it was made.
    captured: Scope,
    /// The values of its named parameters' defaults, in order.
    defaults: EcoVec<Value>,
    /// One more than the deepest value it captured or holds as a default.
    depth: Depth,
}

impl Hash for ClosureRepr {
    fn hash<H: Hasher>(&self, state: &mut H) {
        let Self {
            node,
            file,
            name,
            captured,
            defaults,
            depth,
        } = self;
        hash_syntax(node, state);
        file.hash(state);
        name.hash(state);
        captured.hash(state);
        defaults.hash(state);
        depth.hash(state);
    }
}

/// Hashes the syntax under `node` without recursion: a chain of a math
/// operator such as `1/1/…/x` nests the syntax up to 2,048 levels deep
/// (#380), and the frames of a hasher that is not optimised would fill a
/// thread's stack on the way down.
///
/// A node counts by its span, kind, number of children and own text. The
/// messages of errors and warnings are left out, which equality compares.
fn hash_syntax(node: &SyntaxNode, state: &mut impl Hasher) {
    let mut left = vec![node];
    while let Some(node) = left.pop() {
        let children = node.children();
        node.span().hash(state);
        node.kind().hash(state);
        children.len().hash(state);
        if children.len() == 0 {
            node.leaf_text().hash(state);
        }
        left.extend(children);
    }
}

impl Closure {
    pub(crate) fn new(
        node: SyntaxNode,
        file: ProjectPath,
        name: Option<EcoString>,
        captured: Scope,
        defaults: EcoVec<Value>,
    ) -> Self {
        let depth = depth_of(captured.iter().map(|(_, v)| v).chain(defaults.iter()));
        let repr = ClosureRepr {
            node,
            file,
            name,
            captured,
            defaults,
            depth: Depth(depth),
        };
        let mut state = crate::hash::keyed();
        repr.hash(&mut state);
        Self(Arc::new((state.finish(), repr)))
    }

    /// The name of a closure defined with `let f(..) = ..`.
    pub fn name(&self) -> Option<&EcoString> {
        self.0.1.name.as_ref()
    }

    /// The closure's syntax: its parameters and body.
    pub fn node(&self) -> &SyntaxNode {
        &self.0.1.node
    }

    /// The file it was defined in.
    pub fn file(&self) -> &ProjectPath {
        &self.0.1.file
    }

    /// The variables it captured.
    pub fn captured(&self) -> &Scope {
        &self.0.1.captured
    }

    /// The values of its named parameters' defaults, in order.
    pub fn defaults(&self) -> &[Value] {
        &self.0.1.defaults
    }

    /// Whether it has an argument sink (`..rest`), which holds the
    /// arguments it takes, spans and all.
    pub(crate) fn has_sink(&self) -> bool {
        self.node()
            .cast::<folio_syntax::ast::Closure<'_>>()
            .is_some_and(|c| {
                c.params()
                    .children()
                    .any(|p| matches!(p, folio_syntax::ast::Param::Spread(_)))
            })
    }

    /// How deeply the closure nests: one more than the deepest value it
    /// captured or holds as a default.
    pub fn depth(&self) -> u32 {
        self.0.1.depth.0
    }
}

impl PartialEq for Closure {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || (self.0.0 == other.0.0 && self.0.1 == other.0.1)
    }
}

impl Eq for Closure {}

impl Hash for Closure {
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_u64(self.0.0);
    }
}

impl Debug for Closure {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("Closure")
            .field("name", &self.0.1.name)
            .field("file", &self.0.1.file)
            .field("captured", &self.0.1.captured)
            .finish_non_exhaustive()
    }
}

/// A function with some arguments already applied: `f.with(x)`. Its hash
/// is cached, because a function can be applied to itself, `f.with(f)`, and
/// a chain of those holds one function many times.
#[derive(Debug)]
pub struct Applied {
    func: Func,
    args: Args,
    hash: LazyHash,
}

impl Applied {
    /// A function with arguments applied.
    pub fn new(func: Func, args: Args) -> Self {
        Self {
            func,
            args,
            hash: LazyHash::new(true),
        }
    }

    /// The function.
    pub fn func(&self) -> &Func {
        &self.func
    }

    /// The arguments applied.
    pub fn args(&self) -> &Args {
        &self.args
    }
}

impl PartialEq for Applied {
    fn eq(&self, other: &Self) -> bool {
        if std::ptr::eq(self, other) {
            return true;
        }
        if self.hash.differ(&other.hash) {
            return false;
        }
        compare_once(
            std::ptr::from_ref(self) as usize,
            std::ptr::from_ref(other) as usize,
            Equality::Strict,
            || self.func == other.func && self.args == other.args,
        )
    }
}

impl Eq for Applied {}

impl Hash for Applied {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.hash.write(state, |mut state| {
            self.func.hash(&mut state);
            self.args.hash(&mut state);
        });
    }
}

/// The arguments of a call.
///
/// Their hash is cached, because a function can return its arguments
/// (`let f(..a) = a`), which can then be the arguments of another call
/// many times over: `f(a, a)`. A change to the arguments forgets it.
#[derive(Debug, Clone)]
pub struct Args {
    /// The span of the whole call.
    pub span: Span,
    /// The arguments, positional and named, in order.
    pub(crate) items: EcoVec<Arg>,
    /// One more than the deepest value, as the arguments were made. Taking
    /// arguments leaves it an upper bound; arguments that are a value are
    /// never changed, so theirs is exact.
    depth: Depth,
    hash: LazyHash,
}

impl Args {
    /// Arguments of a call.
    pub fn new(span: Span, items: EcoVec<Arg>) -> Self {
        let depth = depth_of(items.iter().map(|arg| &arg.value));
        Self {
            span,
            items,
            depth: Depth(depth),
            hash: LazyHash::new(true),
        }
    }

    /// Forgets the hash after the arguments changed.
    pub(crate) fn changed(&mut self) {
        self.hash.reset(true);
    }

    /// The arguments, positional and named, in order.
    pub fn items(&self) -> &[Arg] {
        &self.items
    }

    /// How deeply the arguments nest: one more than the deepest value.
    pub fn depth(&self) -> u32 {
        self.depth.0
    }

    /// The arguments with the spans of the call and of each argument
    /// detached, which makes the same call at two sites equal. The values
    /// keep their own spans. The spellings of float literals go too: a
    /// closure without a sink binds its arguments' values, which have none,
    /// so `f(2.0)` and `f(2.00)` are the same call.
    pub(crate) fn without_spans(&self) -> Self {
        let items = self
            .items
            .iter()
            .map(|arg| Arg {
                span: Span::detached(),
                spelling: None,
                ..arg.clone()
            })
            .collect();
        Self {
            span: Span::detached(),
            items,
            depth: self.depth,
            hash: LazyHash::new(true),
        }
    }
}

impl PartialEq for Args {
    fn eq(&self, other: &Self) -> bool {
        if self.span != other.span
            || self.items.len() != other.items.len()
            || self.hash.differ(&other.hash)
        {
            return false;
        }
        if self.items.as_ptr() == other.items.as_ptr() {
            return true;
        }
        compare_once(
            self.items.as_ptr() as usize,
            other.items.as_ptr() as usize,
            Equality::Strict,
            || self.items == other.items,
        )
    }
}

impl Eq for Args {}

impl Hash for Args {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.span.hash(state);
        self.hash
            .write(state, |mut state| self.items.hash(&mut state));
    }
}

/// One argument of a call.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Arg {
    /// The span of the argument.
    pub span: Span,
    /// The name of a named argument.
    pub name: Option<EcoString>,
    /// The variant or target a named element field is limited to:
    /// `markscheme` in `override@markscheme: (..)` (SPEC §5.4).
    pub scope: Option<EcoString>,
    /// The value.
    pub value: Value,
    /// The text of a float literal written as the argument, with its
    /// sign: `3.00e8`, `-1.6e-19`. `qty` and `num` write the number as
    /// it was written (D-324-1); a float from anywhere else has none. It is
    /// part of the argument's identity, so that a memoised call that hands
    /// its arguments on (`let f(..a) = qty(..a)`) is not reused for another
    /// spelling of the same float.
    pub spelling: Option<EcoString>,
}

#[cfg(test)]
mod tests {
    use std::hash::DefaultHasher;

    use super::*;

    /// Two strings found equal are known to be while both are kept, and what
    /// is known of them never names a string that is not kept, whose
    /// address another can take (#1838).
    #[test]
    fn long_strings_are_kept_within_the_limit() {
        let text = |c: &str| EcoString::from(c.repeat(2000));
        let hash = |text: &EcoString| hash_text(text, &mut DefaultHasher::new());
        let dangling = || {
            TEXTS.with_borrow(|texts| {
                let mut kept = texts.kept.values();
                kept.any(|kept| !texts.kept.contains_key(&kept.same))
            })
        };
        let running = KeepTexts::evaluation(3000);
        let (a, b, c) = (text("a"), text("a"), text("c"));
        hash(&a);
        assert!(same_text(&a, &b));
        assert_eq!(kept_hash(&b), None, "a comparison keeps nothing");
        // An equal string is kept too, and pushes nothing out.
        assert!(same_key_text(&a, &b));
        assert_eq!(kept_hash(&a), Some(long_hash(&a)));
        assert_eq!(kept_hash(&b), kept_hash(&a));
        assert!(same_key_text(&b, &a) && !same_key_text(&a, &c) && !dangling());
        // One more does not fit: the table starts anew.
        hash(&c);
        assert_eq!((kept_hash(&a), kept_hash(&b)), (None, None));
        assert!(kept_hash(&c).is_some());
        // Neither is kept, so neither becomes so.
        assert!(same_key_text(&a, &b));
        assert_eq!(kept_hash(&a), None);
        hash(&b);
        assert!(same_key_text(&a, &b) && !dangling());
        assert_eq!(kept_hash(&c), None);
        assert_eq!(kept_hash(&b), kept_hash(&a));
        drop(running);
        assert_eq!((kept_hash(&a), kept_hash(&b)), (None, None));
    }

    /// Dictionaries find keys by comparing them up to [`SMALL`] pairs and
    /// by an index beyond, and keep insertion order either way, across
    /// growing past the threshold, shrinking below it, emptying and growing
    /// again, with removals and compaction on both sides of it (#622). A
    /// vector of pairs is the model.
    #[test]
    fn small_and_indexed_dictionaries_agree_with_a_list() {
        let mut dict = Dict::new();
        let mut model: Vec<(String, i64)> = Vec::new();
        let check = |dict: &Dict, model: &Vec<(String, i64)>, step: i64| {
            assert_eq!(dict.len(), model.len(), "step {step}");
            let pairs: Vec<(String, i64)> = dict
                .iter()
                .map(|(k, v)| match v {
                    Value::Int(n) => (k.to_string(), *n),
                    _ => unreachable!(),
                })
                .collect();
            assert_eq!(&pairs, model, "step {step}");
            for (k, n) in model {
                assert!(matches!(dict.get(k), Some(Value::Int(m)) if m == n));
            }
            assert!(dict.get("missing").is_none());
            // The index is there past the threshold and gone well below it.
            if model.len() > SMALL {
                assert!(dict.map.index.is_some(), "step {step}");
            }
            if model.len() <= SMALL / 2 {
                assert!(dict.map.index.is_none(), "step {step}");
            }
        };
        let mut step = 0i64;
        // Twice: grow to 20 pairs with removals and replacements along the
        // way, then remove every key, out of insertion order.
        for _ in 0..2 {
            for n in 0..30i64 {
                step += 1;
                let key = format!("k{}", (n * 7) % 20);
                if n % 6 == 5 {
                    let gone = format!("k{}", (n * 7 + 3) % 20);
                    let removed = dict.remove(&gone).is_some();
                    let at = model.iter().position(|(k, _)| *k == gone);
                    assert_eq!(removed, at.is_some(), "step {step}");
                    if let Some(at) = at {
                        model.remove(at);
                    }
                } else {
                    dict.insert(key.as_str().into(), Value::Int(step));
                    match model.iter_mut().find(|(k, _)| *k == key) {
                        Some((_, value)) => *value = step,
                        None => model.push((key, step)),
                    }
                }
                check(&dict, &model, step);
            }
            assert!(dict.map.index.is_some());
            let mut keys: Vec<String> = model.iter().map(|(k, _)| k.clone()).collect();
            keys.reverse();
            keys.rotate_left(3);
            for key in keys {
                step += 1;
                assert!(dict.remove(&key).is_some());
                model.retain(|(k, _)| *k != key);
                check(&dict, &model, step);
            }
            assert!(dict.is_empty() && dict.map.slots.is_empty());
        }
        // `update` inserts a missing key and changes an existing one, on
        // both sides of the threshold.
        for n in 0..12i64 {
            let key = format!("u{n}");
            dict.update(&key, true, |value| *value = Value::Int(n));
            dict.update(&key, false, |value| *value = Value::Int(n + 100));
            assert!(dict.update("absent", false, |_| ()).is_none());
            assert!(matches!(dict.get(&key), Some(Value::Int(m)) if *m == n + 100));
        }
        assert_eq!(dict.len(), 12);
    }

    /// The sizes the memory limit counts are at least what the values take
    /// on a 64-bit platform, so that the limit bounds what is allocated.
    #[test]
    #[cfg(target_pointer_width = "64")]
    fn counted_sizes_bound_the_real_ones() {
        use std::mem::size_of;
        assert!(size_of::<Value>() as u64 <= ITEM);
        assert!(size_of::<Arg>() as u64 <= NODE);
        assert!(size_of::<super::super::content::Node>() as u64 <= NODE);
        assert!(size_of::<(EcoString, Value)>() as u64 + 32 <= NODE);
        assert!(size_of::<folio_math::Node>() as u64 <= 64);
    }

    /// An array nested `depth` deep: `((..),)`.
    fn nested(depth: u32) -> Value {
        let mut value = Value::Array(Array::new());
        for _ in 1..depth {
            value = Value::Array(Array::from([value]));
        }
        value
    }

    #[test]
    fn values_count_their_depth() {
        assert_eq!(Value::Int(1).depth(), 0);
        assert_eq!(nested(1).depth(), 1);
        assert_eq!(nested(5).depth(), 5);
        let dict: Dict = [("x".into(), nested(3)), ("y".into(), Value::None)]
            .into_iter()
            .collect();
        assert_eq!(dict.depth(), 4);
        assert_eq!(Dict::new().depth(), 1);
        let args = Args::new(
            Span::detached(),
            EcoVec::from([Arg {
                span: Span::detached(),
                name: None,
                scope: None,
                value: nested(2),
                spelling: None,
            }]),
        );
        assert_eq!(args.depth(), 3);
        let with = Func::With(Arc::new(Applied::new(
            Func::Element(QualifiedName::unqualified(Name::new("strong").unwrap())),
            args,
        )));
        assert_eq!(with.depth(), 4);
    }

    #[test]
    fn arrays_keep_their_depth_exact() {
        let mut array = Array::new();
        array.push(Value::Int(1));
        assert_eq!(array.depth(), 1);
        array.push(nested(4));
        array.insert(0, nested(2));
        assert_eq!(array.depth(), 5);
        // Removing the deepest item lowers the depth; another does not.
        assert_eq!(array.remove(0), nested(2));
        assert_eq!(array.depth(), 5);
        assert_eq!(array.pop(), Some(nested(4)));
        assert_eq!(array.depth(), 1);
        // A change in place, deeper and then shallower.
        array.update(0, |item| *item = nested(6));
        assert_eq!(array.depth(), 7);
        array.update(0, |item| *item = Value::None);
        assert_eq!(array.depth(), 1);
        // Two items at the greatest depth: removing one keeps it.
        let mut array = Array::from([nested(3), nested(3)]);
        array.pop();
        assert_eq!(array.depth(), 4);
        // Extending and collecting count every item.
        array.extend([nested(8)]);
        assert_eq!(array.depth(), 9);
        let collected: Array = array.iter().cloned().collect();
        assert_eq!(collected.depth(), 9);
    }

    #[test]
    fn only_the_last_of_the_deepest_items_lowers_the_depth() {
        let mut array: Array = (0..1000).map(|_| nested(3)).collect();
        array.push(Value::Int(0));
        array.insert(0, nested(1));
        assert_eq!(array.depth(), 4);
        // Every deep item but the last leaves the depth as it is.
        for _ in 0..999 {
            array.remove(1);
            assert_eq!(array.depth(), 4);
        }
        array.remove(1);
        assert_eq!(array.depth(), 2);
        // An item made deeper and then as deep as before is counted once.
        array.update(0, |item| *item = nested(5));
        array.update(0, |item| *item = nested(5));
        assert_eq!(array.depth(), 6);
        array.update(0, |item| *item = Value::None);
        assert_eq!(array.depth(), 1);

        let mut dict = Dict::new();
        dict.insert("a".into(), nested(2));
        dict.insert("b".into(), nested(2));
        dict.insert("a".into(), nested(2));
        assert_eq!(dict.depth(), 3);
        dict.remove("a");
        assert_eq!(dict.depth(), 3);
        dict.update("b", false, |v| *v = Value::None);
        assert_eq!(dict.depth(), 1);
    }

    #[test]
    fn dictionaries_keep_their_depth_exact() {
        let mut dict = Dict::new();
        dict.insert("a".into(), nested(3));
        dict.insert("b".into(), nested(1));
        assert_eq!(dict.depth(), 4);
        // Replacing the deepest value with a shallower one lowers it.
        dict.insert("a".into(), Value::Int(0));
        assert_eq!(dict.depth(), 2);
        // A change in place, inserting the key when asked.
        assert_eq!(dict.update("c", false, |_| ()), None);
        assert_eq!(dict.update("c", true, |v| *v = nested(5)), Some(()));
        assert_eq!(dict.depth(), 6);
        assert_eq!(dict.remove("c"), Some(nested(5)));
        assert_eq!(dict.depth(), 2);
        assert_eq!(dict.remove("b"), Some(nested(1)));
        assert_eq!(dict.depth(), 1);
    }

    fn hash_of(value: &impl Hash) -> u64 {
        let mut state = DefaultHasher::new();
        value.hash(&mut state);
        state.finish()
    }

    #[test]
    fn a_change_forgets_the_cached_hash() {
        // An array that holds arrays caches its hash. After each change it
        // hashes as a new array with the same items does, while a clone made
        // before the change keeps the old hash.
        let mut array = Array::from([nested(2), nested(2)]);
        let before = hash_of(&array);
        let clone = array.clone();
        array.push(nested(3));
        assert_eq!(
            hash_of(&array),
            hash_of(&Array::from([nested(2), nested(2), nested(3)]))
        );
        assert_ne!(hash_of(&array), before);
        assert_eq!(hash_of(&clone), before);
        array.update(0, |item| *item = Value::Int(1));
        assert_eq!(
            hash_of(&array),
            hash_of(&Array::from([Value::Int(1), nested(2), nested(3)]))
        );
        array.pop();
        array.remove(1);
        assert_eq!(hash_of(&array), hash_of(&Array::from([Value::Int(1)])));

        let mut dict: Dict = [("a".into(), nested(2))].into_iter().collect();
        let _ = hash_of(&dict);
        dict.insert("a".into(), nested(4));
        let fresh: Dict = [("a".into(), nested(4))].into_iter().collect();
        assert_eq!(hash_of(&dict), hash_of(&fresh));
        assert_eq!(dict, fresh);
        dict.update("a", false, |v| *v = Value::None);
        let fresh: Dict = [("a".into(), Value::None)].into_iter().collect();
        assert_eq!(hash_of(&dict), hash_of(&fresh));

        // Arguments forget theirs when an argument is taken.
        let arg = |value| Arg {
            span: Span::detached(),
            name: None,
            scope: None,
            value,
            spelling: None,
        };
        let mut args = Args::new(
            Span::detached(),
            EcoVec::from([arg(nested(3)), arg(Value::Int(1))]),
        );
        let _ = hash_of(&args);
        args.eat();
        let fresh = Args::new(Span::detached(), EcoVec::from([arg(Value::Int(1))]));
        assert_eq!(hash_of(&args), hash_of(&fresh));
        assert_eq!(args, fresh);
    }

    #[test]
    fn long_values_hash_alike_however_they_were_made() {
        // Whether a value caches its hash follows from what it holds, in
        // whatever order it came, and is forgotten as it changes.
        let long = || Value::Str("x".repeat(2000).into());
        let at_once = Array::from([Value::Int(1), long()]);
        assert!(at_once.caches_hash());
        let mut array = Array::from([long(), Value::Int(2)]);
        let _ = hash_of(&array);
        array.remove(1);
        array.insert(0, Value::Int(1));
        assert_eq!(hash_of(&array), hash_of(&at_once));
        assert_eq!(array, at_once);
        array.pop();
        assert!(!array.caches_hash());
        assert_eq!(hash_of(&array), hash_of(&Array::from([Value::Int(1)])));
        let mut dict: Dict = [("a".into(), long())].into_iter().collect();
        let _ = hash_of(&dict);
        dict.insert("a".into(), Value::Int(1));
        let fresh: Dict = [("a".into(), Value::Int(1))].into_iter().collect();
        assert_eq!(hash_of(&dict), hash_of(&fresh));
        // Many short items are long together.
        let many: Array = (0..100).map(Value::Int).collect();
        let mut pushed = Array::new();
        (0..100).for_each(|i| pushed.push(Value::Int(i)));
        assert!(many.caches_hash());
        assert_eq!(hash_of(&many), hash_of(&pushed));
        // A long string has the same hash inside a value being hashed and
        // on its own.
        TEXTS.with_borrow(|texts| assert!(texts.running == 0 && texts.kept.is_empty()));
        assert_eq!(hash_of(&long()), hash_of(&long()));
        assert_ne!(
            hash_of(&long()),
            hash_of(&Value::Str("x".repeat(2001).into()))
        );
    }

    #[test]
    fn values_that_differ_by_a_shared_part_are_unequal() {
        let mut a = Array::from([nested(2)]);
        let mut b = Array::from([nested(2)]);
        for _ in 0..40 {
            a = Array::from([Value::Array(a.clone()), Value::Array(a)]);
            b = Array::from([Value::Array(b.clone()), Value::Array(b)]);
        }
        assert_eq!(a, b);
        let c = b.clone();
        b.update(0, |item| *item = nested(2));
        assert_ne!(b, c);
        assert_ne!(a, b);
        // Hashes once computed tell unequal values apart at once.
        assert_ne!(hash_of(&a), hash_of(&b));
        assert_ne!(a, b);
    }

    #[test]
    fn arguments_and_applied_functions_built_alike_compare_once_per_part() {
        // Arguments that hold the arguments before them twice, and
        // functions applied to themselves, each 2^60 parts as trees.
        let args = |value: &Value| {
            let arg = Arg {
                span: Span::detached(),
                name: None,
                scope: None,
                value: value.clone(),
                spelling: None,
            };
            Args::new(Span::detached(), EcoVec::from([arg.clone(), arg]))
        };
        let applied = |func: &Func| {
            let args = args(&Value::Func(func.clone()));
            Func::With(Arc::new(Applied::new(func.clone(), args)))
        };
        let strong = || Func::Element(QualifiedName::unqualified(Name::new("strong").unwrap()));
        let (mut a, mut b, mut c) = (Value::Int(1), Value::Int(1), Value::Int(2));
        let (mut f, mut g) = (strong(), strong());
        for _ in 0..60 {
            a = Value::Args(args(&a));
            b = Value::Args(args(&b));
            c = Value::Args(args(&c));
            f = applied(&f);
            g = applied(&g);
        }
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_eq!(f, g);
        assert_eq!(hash_of(&a), hash_of(&b));
        assert_eq!(hash_of(&f), hash_of(&g));
    }

    #[test]
    fn depth_is_not_part_of_equality_or_hashing() {
        // A value made in place equals one made at once, and hashes alike.
        let mut a = Array::from([nested(4)]);
        a.update(0, |item| *item = Value::Int(1));
        let b = Array::from([Value::Int(1)]);
        assert_eq!(a, b);
        let hash = |v: &Array| {
            let mut state = DefaultHasher::new();
            v.hash(&mut state);
            state.finish()
        };
        assert_eq!(hash(&a), hash(&b));
        assert_eq!(a.depth(), b.depth());
    }

    #[test]
    fn what_values_place_is_kept_exact_as_they_change() {
        let string = |len: usize| Value::Str("x".repeat(len).into());
        // Forty doublings hold more than is ever counted.
        let mut huge = string(1);
        for _ in 0..40 {
            huge = Value::Array([huge.clone(), huge].into());
        }
        assert_eq!(huge.placed_size(), MAX_PLACED);
        let mut array = Array::from([string(5), huge.clone(), string(7)]);
        array.push(string(1));
        array.insert(0, huge.clone());
        assert_eq!(array.remove(0), huge);
        assert_eq!(array.remove(1), huge);
        array.update(0, |item| *item = string(20));
        assert_eq!(Value::Array(array.clone()).placed_size(), 28);
        array.pop();
        assert_eq!(Value::Array(array).placed_size(), 27);
        let mut dict = Dict::new();
        dict.insert("a".into(), string(5));
        dict.insert("a".into(), string(6));
        dict.insert("b".into(), huge);
        dict.update("c", true, |value| *value = string(3));
        dict.remove("b");
        assert_eq!(dict.placed_size(), 9);
    }

    #[test]
    fn removed_keys_leave_order_equality_hashing_and_depth_as_if_never_inserted() {
        // Removing keys from the front leaves empty slots, compacted along
        // the way; the result must match a dictionary built from what is
        // left, in every way a script or a memoised query can see.
        let mut dict = Dict::new();
        for i in 0..100 {
            let value = if i == 0 { nested(4) } else { Value::Int(i) };
            dict.insert(eco_format!("{i}"), value);
        }
        for i in 0..90 {
            dict.remove(&eco_format!("{i}"));
            let left: Dict = dict.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
            assert_eq!(dict.len(), 99 - i);
            assert_eq!(dict.iter().len(), 99 - i);
            assert_eq!(dict, left);
            assert_eq!(hash_of(&dict), hash_of(&left));
            assert_eq!(dict.depth(), left.depth());
            // Fewer than half of the slots are ever empty, so removal stays
            // amortised constant time rather than shifting later pairs.
            assert!(dict.map.slots.len() < 2 * dict.len());
        }
        // A removed key inserted again goes to the end; an existing one is
        // replaced in place.
        dict.insert("5".into(), Value::Int(5));
        dict.insert("95".into(), Value::Int(-1));
        let keys: Vec<_> = dict.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(
            keys,
            [
                "90", "91", "92", "93", "94", "95", "96", "97", "98", "99", "5"
            ]
        );
        assert_eq!(dict.get("95"), Some(&Value::Int(-1)));
        assert_eq!(dict.get("0"), None);
        assert_eq!(dict.remove("0"), None);
        // Two dictionaries with the same pairs in another order differ.
        let mut other = Dict::new();
        other.insert("b".into(), Value::Int(2));
        other.insert("a".into(), Value::Int(1));
        let mut ordered = Dict::new();
        ordered.insert("a".into(), Value::Int(1));
        ordered.insert("x".into(), Value::Int(0));
        ordered.insert("b".into(), Value::Int(2));
        ordered.remove("x");
        assert_ne!(ordered, other);
        other.remove("b");
        other.insert("b".into(), Value::Int(2));
        assert_eq!(ordered, other);
        assert_eq!(hash_of(&ordered), hash_of(&other));
        // Emptying a dictionary empties it.
        for key in ["a", "b"] {
            other.remove(key);
        }
        assert!(other.is_empty());
        assert_eq!(other, Dict::new());
        assert_eq!(hash_of(&other), hash_of(&Dict::new()));
    }

    #[test]
    fn the_tok_namespace_gives_token_references() {
        let tok = Module::tokens();
        assert_eq!(tok.name(), "tok");
        let warn = tok.token("body-size").unwrap();
        assert_eq!(warn, Value::Token("body-size".into()));
        assert_eq!(warn.type_name(), "token");
        assert_eq!(warn.repr(), "tok.body-size");
        assert_eq!(warn.depth(), 0);
        // Other modules have bindings, not token references, and a module
        // named `tok` is not the namespace.
        let file = Module::new("tok", Scope::default(), Content::new());
        assert_eq!(file.token("warn"), None);
        assert_ne!(file, tok);
    }
}
