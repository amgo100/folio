//! The round trip of visual edits (SPEC §12.4, §15; #149): random but
//! valid sequences of the editor's transactions, made on the acceptance
//! documents through [`folio::edit::Editor`] as the page view makes them,
//! after which
//!
//! - the world the editor changed, compiled incrementally, gives the
//!   outputs and diagnostics of a world built afresh from the edited text,
//!   for every build of the project;
//! - the edits each call answered, applied to the original text as views
//!   apply them, give the buffer's text, and the world holds that text;
//! - no edit gives a file more syntax errors than it had (#2083);
//! - undoing every step gives back the original bytes of every source, and
//!   the world compiles to the outputs it had before the sequence.
//!
//! An edit is a transaction that changed the text: an operation the
//! editor refused, as it refuses typed text outside markup or a field
//! that is not the element's, is no edit, and the generator tries
//! another. Operations are chosen from the syntax of the text as it
//! stands, so most are valid: typed words (with characters markup reads as
//! syntax among them), split and joined blocks, selections deleted across
//! elements, fields set and removed on the calls of elements by their
//! schemas, classes and layout hints, words wrapped in an element,
//! elements inserted, deleted and moved, and words typed through an input
//! method's composition, committed or cancelled, text deleted and typed
//! over, often right beside emphasis and references, selections across the
//! edges of emphasis deleted and typed over, and emphasis toggled.
//! Typing
//! runs in undo groups, and some steps are undone and redone at once.
//!
//! The generator is a fixed function of its seed ([`Rng`]), so a failing
//! sequence is replayed by its seed.

use std::collections::BTreeMap;
use std::ops::Range;

use folio::edit::{
    Buffer, EditError, Editor, Edits, Emphasis, Schemas, Shown, Transaction, WorldSchemas,
};
use folio::{BuildMode, Diagnostic, NodeId, World};
use folio_component::{FieldType, LAYOUT_HINTS};
use folio_syntax::ast;
use folio_syntax::{LinkedNode, SyntaxKind, SyntaxNode};

use crate::corpus;

/// The corpus projects the round trip edits: the acceptance exam and its
/// mark scheme, and the acceptance lesson (SPEC §15).
pub const PROJECTS: &[&str] = &["acceptance", "lesson"];

/// A small generator of random numbers, the same on every platform:
/// SplitMix64.
#[derive(Debug, Clone)]
pub struct Rng(u64);

impl Rng {
    /// A generator from a seed.
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    /// The next number.
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// A number below `n`, which is above zero.
    pub fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n as u64) as usize
    }

    /// One of the items, which are not empty.
    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }

    /// One of the words, which are not empty.
    pub fn word(&mut self, words: &[&'static str]) -> &'static str {
        words[self.below(words.len())]
    }

    /// Whether an event of chance `percent` in a hundred happens.
    pub fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }
}

/// Words typed on the page: plain, Polish, and characters that markup
/// reads as syntax, which typed text escapes where they would be read.
const WORDS: &[&str] = &[
    "speed",
    "the",
    " force ",
    "Zażółć gęślą",
    "x*y",
    "#",
    "_a_",
    "$",
    "[note]",
    "]",
    "\\",
    "<lab>",
    "@ref",
    "1.",
    "- item",
    "= Head",
    "a/b",
    "//",
    "`code`",
    "~",
    "'quoted'",
    "\"said\"",
    "...",
    "--",
    "3.0",
];

/// Classes set on elements.
const CLASSES: &[&str] = &["core", "extension", "wide", "boxed"];

/// Elements wrapped around words and inserted.
const WRAPPERS: &[&str] = &["strong", "emph"];

/// The outputs and diagnostics of every build of a world.
type Built = Vec<(Option<folio::Bytes>, String)>;

/// Compiles every build of a world: each output, and its diagnostics as
/// JSON.
fn compile(world: &World) -> Built {
    let builds = world.versioned_builds();
    folio::compile_versioned_builds(world, builds.iter().cloned())
        .into_iter()
        .map(|output| {
            let compiled = output.result.expect("nothing cancels the compile");
            let diagnostics: Vec<Diagnostic> = compiled.diagnostics.to_vec();
            (compiled.output, folio::diag::to_json(world, &diagnostics))
        })
        .collect()
}

/// What one sequence did.
#[derive(Debug, Clone, Default)]
pub struct Outcome {
    /// The edits made: transactions that changed the text.
    pub edits: usize,
    /// The operations the editor refused.
    pub refused: usize,
    /// The edits made by kind of operation, in name order.
    pub kinds: BTreeMap<&'static str, usize>,
    /// The builds compiled after the edits, and how many of them gave an
    /// output: a build whose edited source has errors gives none, and
    /// then only its diagnostics are compared.
    pub builds: usize,
    /// See [`Self::builds`].
    pub outputs: usize,
}

/// Runs one sequence of `edits` edits on a corpus project from `seed`,
/// and checks the round trip.
///
/// # Panics
///
/// When a check fails, naming the project, the seed and the operations
/// made so far.
pub fn check(project: &corpus::Project, seed: u64, edits: usize) -> Outcome {
    let mut rng = Rng::new(seed);
    let mut world = project.world(BuildMode::Ci);
    let original = compile(&world);
    let paths: Vec<String> = project
        .sources
        .keys()
        .filter(|path| path.ends_with(".fol"))
        .cloned()
        .collect();
    let mut editor = Editor::new();
    for path in &paths {
        editor.open(&world, path).expect("a corpus source opens");
    }
    // The text each view has, following the edits the calls answer.
    let mut followed: BTreeMap<String, String> = paths
        .iter()
        .map(|path| (path.clone(), project.sources[path].clone()))
        .collect();
    let mut log: Vec<String> = Vec::new();
    let mut outcome = Outcome::default();
    let mut group = 0;
    let mut attempts = 0;
    while outcome.edits < edits {
        attempts += 1;
        assert!(
            attempts < edits * 50 + 100,
            "{} seed {seed}: the editor refused almost every operation: {outcome:?}",
            project.name
        );
        let path = rng.pick(&paths).clone();
        // Typing goes on in its group half of the time.
        if !rng.chance(50) {
            group += 1;
        }
        let buffer = editor.buffer(&path).expect("open");
        let before = buffer.text().to_owned();
        let errors = errors(buffer.source().root());
        let Some(op) = Op::random(&mut rng, buffer, &world) else {
            continue;
        };
        let changes = match op.apply(&mut editor, &mut world, &path, group) {
            Ok(changes) => changes,
            Err(_) => {
                outcome.refused += 1;
                continue;
            }
        };
        follow(followed.get_mut(&path).expect("followed"), &changes);
        let after = editor.buffer(&path).expect("open");
        assert!(
            self::errors(after.source().root()) <= errors,
            "{} seed {seed}: {op:?} left a syntax error in {path}, after {log:#?}\n{}",
            project.name,
            after.text()
        );
        // A composition taken back changes nothing in the end, and is no
        // edit.
        if editor.buffer(&path).expect("open").text() == before {
            continue;
        }
        log.push(format!("{path}: {op:?}"));
        outcome.edits += 1;
        *outcome.kinds.entry(op.kind()).or_default() += 1;
        // Now and then, undo the step and redo it at once.
        if rng.chance(5) {
            let undone = editor
                .undo(&mut world, &path)
                .expect("undo")
                .expect("a step");
            follow(followed.get_mut(&path).expect("followed"), &undone);
            let redone = editor
                .redo(&mut world, &path)
                .expect("redo")
                .expect("a step");
            follow(followed.get_mut(&path).expect("followed"), &redone);
        }
    }
    let context = || {
        format!(
            "{} seed {seed} ({edits} edits; rerun with FOLIO_ROUNDTRIP_SEED={seed} \
             FOLIO_ROUNDTRIP_EDITS={edits} FOLIO_ROUNDTRIP_SEQUENCE={edits}) after {:#?}",
            project.name, log
        )
    };

    // The views, the buffers and the world hold one text.
    for path in &paths {
        let buffer = editor.buffer(path).expect("open").text();
        assert_eq!(
            followed[path],
            buffer,
            "{}: the edits answered do not lead to {path}",
            context()
        );
        assert_eq!(
            world.source(path).expect("a source").text(),
            buffer,
            "{}: the world's {path} is not the buffer's",
            context()
        );
    }

    // The incremental world compiles as a fresh one from the edited text.
    let incremental = compile(&world);
    outcome.builds = incremental.len();
    outcome.outputs = incremental
        .iter()
        .filter(|(output, _)| output.is_some())
        .count();
    let mut edited = project.clone();
    for path in &paths {
        edited.sources.insert(
            path.clone(),
            editor.buffer(path).expect("open").text().to_owned(),
        );
    }
    let fresh = compile(&edited.world(BuildMode::Ci));
    compare(&incremental, &fresh, &world, || {
        format!("{}: the edited world against a fresh one", context())
    });

    // Undoing every step gives back the original bytes and outputs.
    for path in &paths {
        while let Some(changes) = editor.undo(&mut world, path).expect("undo") {
            follow(followed.get_mut(path).expect("followed"), &changes);
        }
        assert_eq!(
            editor.buffer(path).expect("open").text(),
            project.sources[path],
            "{}: undo does not give back {path}",
            context()
        );
        assert_eq!(followed[path], project.sources[path]);
        assert!(!editor.buffer(path).expect("open").is_modified());
    }
    let undone = compile(&world);
    compare(&undone, &original, &world, || {
        format!(
            "{}: the world after undoing everything against the original",
            context()
        )
    });
    outcome
}

/// Checks two compiles of the same builds alike.
fn compare(a: &Built, b: &Built, world: &World, context: impl Fn() -> String) {
    let builds = world.versioned_builds();
    assert_eq!(a.len(), b.len(), "{}", context());
    for ((build, a), b) in builds.iter().zip(a).zip(b) {
        let name = format!(
            "{} {}",
            build.variant.as_ref().map_or("-", |v| v.as_str()),
            build.target.as_str()
        );
        assert_eq!(a.1, b.1, "{}: the diagnostics of {name} differ", context());
        assert!(a.0 == b.0, "{}: the output of {name} differs", context());
    }
}

/// Applies the edits a call answered to a view's text, as a view does.
fn follow(text: &mut String, changes: &[Edits]) {
    for edits in changes {
        for edit in edits.iter().rev() {
            text.replace_range(edit.range.clone(), &edit.text);
        }
    }
}

/// One operation of the page view, chosen from the text as it stands.
#[derive(Debug, Clone)]
enum Op {
    InsertText {
        at: usize,
        text: &'static str,
    },
    ReplaceText {
        range: Range<usize>,
        text: &'static str,
    },
    ReplaceSelection {
        range: Range<usize>,
        text: &'static str,
    },
    ToggleEmphasis {
        range: Range<usize>,
        emphasis: Emphasis,
    },
    SplitBlock {
        at: usize,
    },
    JoinBlocks {
        at: usize,
    },
    DeleteRange {
        range: Range<usize>,
    },
    SetField {
        call: NodeId,
        field: String,
        value: String,
    },
    RemoveField {
        call: NodeId,
        field: String,
    },
    SetClass {
        call: NodeId,
        classes: Vec<&'static str>,
    },
    SetHint {
        call: NodeId,
        hint: &'static str,
        value: Option<&'static str>,
    },
    WrapIn {
        range: Range<usize>,
        callee: &'static str,
    },
    InsertElement {
        at: usize,
        callee: &'static str,
        body: &'static str,
    },
    DeleteNode {
        node: NodeId,
    },
    MoveNode {
        node: NodeId,
        to: usize,
    },
    Compose {
        range: Range<usize>,
        steps: Vec<&'static str>,
        commit: bool,
    },
}

impl Op {
    /// The operation's kind, for the outcome.
    fn kind(&self) -> &'static str {
        match self {
            Self::InsertText { .. } => "insert_text",
            Self::ReplaceText { .. } => "replace_text",
            Self::ReplaceSelection { .. } => "replace_selection",
            Self::ToggleEmphasis { .. } => "toggle_emphasis",
            Self::SplitBlock { .. } => "split_block",
            Self::JoinBlocks { .. } => "join_blocks",
            Self::DeleteRange { .. } => "delete_range",
            Self::SetField { .. } => "set_field",
            Self::RemoveField { .. } => "remove_field",
            Self::SetClass { .. } => "set_class",
            Self::SetHint { .. } => "set_hint",
            Self::WrapIn { .. } => "wrap_in",
            Self::InsertElement { .. } => "insert_element",
            Self::DeleteNode { .. } => "delete_node",
            Self::MoveNode { .. } => "move_node",
            Self::Compose { .. } => "compose",
        }
    }

    /// A random operation on a buffer's source, `None` where the source
    /// offers nothing for the kind chosen.
    fn random(rng: &mut Rng, buffer: &Buffer, world: &World) -> Option<Self> {
        let source = buffer.source();
        let root = LinkedNode::new(source.root());
        let mut texts = Vec::new();
        let mut calls = Vec::new();
        collect(&root, &mut texts, &mut calls);
        let text = source.text();
        // An offset in a run of markup text, at a character boundary.
        let offset = |rng: &mut Rng| {
            let range = rng.pick(&texts).clone();
            let mut at = range.start + rng.below(range.len() + 1);
            while !text.is_char_boundary(at) {
                at -= 1;
            }
            at
        };
        let id = |node: &LinkedNode<'_>| buffer.node_id(node.span());
        Some(match rng.below(100) {
            0..13 if !texts.is_empty() => Self::InsertText {
                at: offset(rng),
                text: rng.word(WORDS),
            },
            // Text deleted or typed over: a character or a few.
            13..16 if !texts.is_empty() => {
                let at = offset(rng);
                let mut end = (at + 1 + rng.below(4)).min(text.len());
                while !text.is_char_boundary(end) {
                    end += 1;
                }
                if !texts.iter().any(|t| t.start <= at && end <= t.end) {
                    return None;
                }
                Self::ReplaceText {
                    range: at..end,
                    text: rng.word(&["", "", "a", ", ", "#"]),
                }
            }
            // A space beside emphasis, a reference, a link or an embedded
            // expression, so that a letter comes to stand right beside it.
            16..20 => {
                let mut spaces = Vec::new();
                spaces_beside(&root, &mut spaces);
                if spaces.is_empty() {
                    return None;
                }
                Self::ReplaceText {
                    range: rng.pick(&spaces).clone(),
                    text: rng.word(&["", "", "", "a"]),
                }
            }
            20..23 if !texts.is_empty() => {
                let range = rng.pick(&texts).clone();
                let words = words(&text[range.clone()]);
                if words.is_empty() {
                    return None;
                }
                let word = rng.pick(&words).clone();
                Self::ToggleEmphasis {
                    range: word.start + range.start..word.end + range.start,
                    emphasis: *rng.pick(&[Emphasis::Strong, Emphasis::Emph]),
                }
            }
            // The start of a run of text, often a block's start.
            23..25 if !texts.is_empty() => Self::JoinBlocks {
                at: rng.pick(&texts).start,
            },
            // A selection from a place in text to one a little after it,
            // often across the edge of emphasis, deleted or typed over.
            25..27 if !texts.is_empty() => {
                let i = rng.below(texts.len());
                let j = (i + rng.below(4)).min(texts.len() - 1);
                let mut place = |range: &Range<usize>| {
                    let mut at = range.start + rng.below(range.len() + 1);
                    while !text.is_char_boundary(at) {
                        at -= 1;
                    }
                    at
                };
                let (a, b) = (place(&texts[i]), place(&texts[j]));
                Self::ReplaceSelection {
                    range: a.min(b)..a.max(b),
                    text: rng.word(&["", "", "a", "#x "]),
                }
            }
            // A selection between two places in text, often across
            // elements and blocks.
            27..30 if !texts.is_empty() => {
                let (a, b) = (offset(rng), offset(rng));
                Self::DeleteRange {
                    range: a.min(b)..a.max(b),
                }
            }
            30..36 if !texts.is_empty() => Self::SplitBlock { at: offset(rng) },
            36..50 if !calls.is_empty() => {
                let call = rng.pick(&calls);
                let callee = callee(call)?;
                let schemas = WorldSchemas::new(world);
                let schema = schemas.element(&callee)?;
                let fields: Vec<_> = schema
                    .fields
                    .iter()
                    .filter(|field| field.ty != FieldType::Content)
                    .collect();
                if fields.is_empty() {
                    return None;
                }
                let field = rng.pick(&fields);
                Self::SetField {
                    call: id(call)?,
                    field: field.name.to_string(),
                    value: value(rng, &field.ty)?,
                }
            }
            50..55 if !calls.is_empty() => {
                let call = rng.pick(&calls);
                let named = named_args(call);
                if named.is_empty() {
                    return None;
                }
                Self::RemoveField {
                    call: id(call)?,
                    field: rng.pick(&named).clone(),
                }
            }
            55..60 if !calls.is_empty() => {
                let call = rng.pick(&calls);
                let count = rng.below(3);
                let classes = (0..count).map(|_| *rng.pick(CLASSES)).collect();
                Self::SetClass {
                    call: id(call)?,
                    classes,
                }
            }
            60..64 if !calls.is_empty() => {
                let call = rng.pick(&calls);
                let hint = *rng.pick(LAYOUT_HINTS);
                let value = match hint {
                    "width" => Some(*rng.pick(&["50%", "4cm", "auto"])),
                    "keep-with-next" => Some(*rng.pick(&["true", "false"])),
                    "break-before" => Some(*rng.pick(&["page", "auto"])),
                    _ => None,
                };
                Self::SetHint {
                    call: id(call)?,
                    hint,
                    value,
                }
            }
            64..74 if !texts.is_empty() => {
                // A word of a run of text.
                let range = rng.pick(&texts).clone();
                let words: Vec<Range<usize>> = words(&text[range.clone()])
                    .into_iter()
                    .map(|w| w.start + range.start..w.end + range.start)
                    .collect();
                if words.is_empty() {
                    return None;
                }
                Self::WrapIn {
                    range: rng.pick(&words).clone(),
                    callee: rng.word(WRAPPERS),
                }
            }
            74..82 if !texts.is_empty() => Self::InsertElement {
                at: offset(rng),
                callee: rng.word(WRAPPERS),
                body: rng.word(&["new", "Nowe słowo", "x"]),
            },
            82..86 if !calls.is_empty() => Self::DeleteNode {
                node: id(rng.pick(&calls))?,
            },
            86..90 if !calls.is_empty() && !texts.is_empty() => Self::MoveNode {
                node: id(rng.pick(&calls))?,
                to: offset(rng),
            },
            90..100 if !texts.is_empty() => {
                let at = offset(rng);
                let range = if rng.chance(30) {
                    let end = words(&text[at..]).first().map_or(at, |w| at + w.end);
                    at..end
                } else {
                    at..at
                };
                let steps = match rng.below(3) {
                    0 => vec!["´", "ó"],
                    1 => vec!["n", "ń"],
                    _ => vec!["ż", "że"],
                };
                Self::Compose {
                    range,
                    steps,
                    commit: rng.chance(80),
                }
            }
            _ => return None,
        })
    }

    /// Makes the operation through the editor; the edits made, in order.
    fn apply(
        &self,
        editor: &mut Editor,
        world: &mut World,
        path: &str,
        group: u64,
    ) -> Result<Vec<Edits>, folio::edit::EditorError> {
        let label = self.kind();
        let typing = matches!(self, Self::InsertText { .. });
        let group = typing.then_some(group);
        match self {
            Self::Compose {
                range,
                steps,
                commit,
            } => {
                let mut changes = Vec::new();
                for step in steps {
                    match editor.compose(world, path, range.clone(), step) {
                        Ok(made) => changes.extend(made),
                        Err(error) => {
                            // A refused first step starts no composition;
                            // a later one keeps the one before.
                            if editor.buffer(path).is_some_and(|b| b.is_composing()) {
                                changes.extend(
                                    editor.end_composition(world, path, label, None, false)?,
                                );
                                return Ok(changes);
                            }
                            return Err(error);
                        }
                    }
                }
                changes.extend(editor.end_composition(
                    world,
                    path,
                    label,
                    Some(u64::MAX),
                    *commit,
                )?);
                Ok(changes)
            }
            op => editor.transact(world, path, label, group, |tx| op.make(tx)),
        }
    }

    /// Makes an operation other than a composition in a transaction.
    fn make(&self, tx: &mut Transaction<'_>) -> Result<(), EditError> {
        match self {
            Self::InsertText { at, text } => tx.insert_text(*at, text),
            Self::ReplaceText { range, text } => tx.replace_text(range.clone(), text),
            Self::ReplaceSelection { range, text } => {
                let shown = Shown {
                    ranges: None,
                    objects: true,
                };
                tx.replace_selection(range.clone(), text, shown)
            }
            Self::ToggleEmphasis { range, emphasis } => {
                tx.toggle_emphasis(range.clone(), *emphasis)
            }
            Self::SplitBlock { at } => tx.split_block(*at),
            Self::JoinBlocks { at } => tx.join_blocks(*at),
            Self::DeleteRange { range } => tx.delete_range(range.clone()),
            Self::SetField { call, field, value } => tx.set_field(*call, field, value),
            Self::RemoveField { call, field } => tx.remove_field(*call, field),
            Self::SetClass { call, classes } => tx.set_class(*call, classes),
            Self::SetHint { call, hint, value } => tx.set_hint(*call, hint, *value),
            Self::WrapIn { range, callee } => tx.wrap_in(range.clone(), callee),
            Self::InsertElement { at, callee, body } => {
                tx.insert_element(*at, callee, &[], Some(body))
            }
            Self::DeleteNode { node } => tx.delete_node(*node),
            Self::MoveNode { node, to } => tx.move_node(*node, *to),
            Self::Compose { .. } => unreachable!("compositions go through the editor"),
        }
    }
}

/// Collects the runs of markup text and the calls of elements in markup.
fn collect<'a>(
    node: &LinkedNode<'a>,
    texts: &mut Vec<Range<usize>>,
    calls: &mut Vec<LinkedNode<'a>>,
) {
    match node.kind() {
        SyntaxKind::Text if node.parent_kind() == Some(SyntaxKind::Markup) => {
            texts.push(node.range());
        }
        SyntaxKind::FuncCall
            if node.parent_kind() == Some(SyntaxKind::Markup)
                || node.parent().is_some_and(|p| {
                    p.kind() == SyntaxKind::Hash || p.parent_kind() == Some(SyntaxKind::Markup)
                }) =>
        {
            calls.push(node.clone());
        }
        _ => {}
    }
    for child in node.children() {
        collect(&child, texts, calls);
    }
}

/// Collects the spaces of a line of markup that stand right beside
/// emphasis, a reference, a link or an embedded expression.
fn spaces_beside(node: &LinkedNode<'_>, out: &mut Vec<Range<usize>>) {
    let markup = |kind: Option<SyntaxKind>| {
        matches!(
            kind,
            Some(
                SyntaxKind::Strong
                    | SyntaxKind::Emph
                    | SyntaxKind::Ref
                    | SyntaxKind::Link
                    | SyntaxKind::Ident
                    | SyntaxKind::FieldAccess
                    | SyntaxKind::FuncCall
            )
        )
    };
    if node.kind() == SyntaxKind::Space
        && node.parent_kind() == Some(SyntaxKind::Markup)
        && !node.get().leaf_text().contains(['\n', '\r'])
        && (markup(node.prev_sibling_kind()) || markup(node.next_sibling_kind()))
    {
        out.push(node.range());
    }
    for child in node.children() {
        spaces_beside(&child, out);
    }
}

/// The number of syntax errors in a tree.
fn errors(node: &SyntaxNode) -> usize {
    usize::from(node.kind() == SyntaxKind::Error) + node.children().map(errors).sum::<usize>()
}

/// The name a call calls, as the file's scope names it.
fn callee(call: &LinkedNode<'_>) -> Option<String> {
    let call = call.cast::<ast::FuncCall<'_>>()?;
    match call.callee() {
        ast::Expr::Ident(ident) => Some(ident.get().to_string()),
        ast::Expr::FieldAccess(access) => {
            let ast::Expr::Ident(namespace) = access.target() else {
                return None;
            };
            Some(format!("{}.{}", namespace.get(), access.field().get()))
        }
        _ => None,
    }
}

/// The names of a call's named arguments.
fn named_args(call: &LinkedNode<'_>) -> Vec<String> {
    let Some(call) = call.cast::<ast::FuncCall<'_>>() else {
        return Vec::new();
    };
    call.args()
        .items()
        .filter_map(|arg| match arg {
            ast::Arg::Named(named) => Some(named.name().get().to_string()),
            _ => None,
        })
        .collect()
}

/// A value of a field's type, as source text; sometimes one that does not
/// fit, which the editor refuses.
fn value(rng: &mut Rng, ty: &FieldType) -> Option<String> {
    Some(match ty {
        FieldType::Int => rng.below(12).to_string(),
        FieldType::Number => rng.pick(&["1", "2.5", "0.5"]).to_string(),
        FieldType::Bool => rng.pick(&["true", "false"]).to_string(),
        FieldType::Str => rng.pick(&["\"A1\"", "\"note\"", "\"M1\""]).to_string(),
        FieldType::Choice(options) => {
            if options.is_empty() || rng.chance(10) {
                "\"nothing\"".to_string()
            } else {
                format!("\"{}\"", rng.pick(options))
            }
        }
        FieldType::Length => rng.pick(&["2cm", "12pt"]).to_string(),
        _ => return None,
    })
}

/// The words of a text: runs of letters and digits.
fn words(text: &str) -> Vec<Range<usize>> {
    let mut words = Vec::new();
    let mut start = None;
    for (i, c) in text.char_indices() {
        match (c.is_alphanumeric(), start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                words.push(s..i);
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        words.push(s..text.len());
    }
    words
}
