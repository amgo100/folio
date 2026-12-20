//! Definitions (SPEC §12.4, #160): the `#let` bindings written at the top
//! level of a project's content files, as an editor's Definitions panel
//! lists and edits them, so that a teacher keeps a lesson's constants,
//! formulas and functions (`#let g = 9.81`, `#let height(x, u: 1) = ..`)
//! without opening the source.
//!
//! [`definitions`] lists each file's top-level bindings of one name,
//! values and functions, in source order: the expression or body as
//! written, a function's parameters, what a value evaluates to and how
//! often its name is read. A binding that destructures (`#let (a, b) =
//! ..`) or binds nothing is left out, as are bindings inside code blocks,
//! functions and loops, and the files of packages.
//!
//! [`edit`] answers a [`Change`] with the replacement of the file's text
//! that makes it, as style edits answer ([`StyleChange`]): an editor makes
//! it as an `edit_source` transaction, one undo step. Nothing is changed
//! by the call. A definition is set where it is written, keeping what is
//! around it; a new one goes on a line of its own after the file's last
//! top-level `#let`, else after the imports the file starts with, else at
//! its start. Each change is read back
//! before it is answered: the file must read the binding as written, with
//! no more syntax errors than before, and so an expression that runs past
//! its end (`1 #let y = 2`) is refused. Evaluation checks the rest, as it
//! checks any source.

use std::collections::HashMap;
use std::ops::Range;

use ecow::{EcoString, eco_format};
use folio_core::project::{ComponentSource, ProjectPath};
use folio_syntax::ast::{self, AstNode};
use folio_syntax::{LinkedNode, Source, SyntaxKind, SyntaxNode};

use crate::style_edit::{FileChange, StyleChange};
use crate::{Failed, Name, World};

/// The most characters of a value's representation a definition keeps.
const VALUE_CHARS: usize = 120;

/// A top-level `#let` binding of a content file.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Definition {
    /// The file, as a project path.
    pub path: EcoString,
    /// The name it binds.
    pub name: EcoString,
    /// For a function, its parameters as written between the parentheses
    /// (`x, u: 1, angle: 45`); `None` for a value.
    pub params: Option<EcoString>,
    /// The expression, or a function's body, as written.
    pub expr: EcoString,
    /// The bytes of the binding, from `let` to the end of its expression.
    pub range: Range<usize>,
    /// The bytes of the expression or body.
    pub expr_range: Range<usize>,
    /// What a value evaluates to, as a script's `repr` writes it (cut to
    /// 120 characters, with `…`), where evaluation bound it;
    /// `None` for a function, and for a binding of a name the file binds
    /// again later.
    pub value: Option<EcoString>,
    /// How many times the project's content files read its name, outside
    /// the binding itself: a count of the identifiers that name it, which
    /// a parameter or binding of the same name inside a function may
    /// shadow.
    pub uses: usize,
}

impl Definition {
    /// Whether it defines a function.
    pub fn is_function(&self) -> bool {
        self.params.is_some()
    }
}

/// A change to a file's definitions.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub enum Change {
    /// The definition whose binding starts at byte `start` of `path` set
    /// to `params` (a function's, or `None` for a value) and `expr`.
    Set {
        /// The file.
        path: EcoString,
        /// The first byte of its binding (its `let`).
        start: usize,
        /// The parameters, as written between parentheses.
        params: Option<EcoString>,
        /// The expression or body.
        expr: EcoString,
    },
    /// A new definition in `path`.
    Add {
        /// The file.
        path: EcoString,
        /// The name it binds.
        name: EcoString,
        /// The parameters of a function.
        params: Option<EcoString>,
        /// The expression or body.
        expr: EcoString,
    },
    /// The definition whose binding starts at byte `start` of `path`
    /// taken out, with its line where it stands alone on one.
    Remove {
        /// The file.
        path: EcoString,
        /// The first byte of its binding.
        start: usize,
    },
}

/// Why a definition cannot be changed. Nothing is changed.
#[derive(Debug, Clone, Eq, PartialEq)]
#[non_exhaustive]
pub enum DefinitionError {
    /// The project has no content file at the path.
    NoFile(EcoString),
    /// No top-level definition starts at that byte of the file.
    NoDefinition(usize),
    /// The name is not one a binding can have: the name.
    BadName(EcoString),
    /// The file defines the name already at its top level.
    Taken(EcoString),
    /// The expression or parameters would not read as written: what was
    /// written.
    BadExpression(EcoString),
    /// The compilation failed: cancelled, or a panic in a long-lived world.
    Failed(Failed),
}

impl std::fmt::Display for DefinitionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoFile(path) => write!(f, "the project has no content file `{path}`"),
            Self::NoDefinition(at) => write!(f, "no definition starts at byte {at}"),
            Self::BadName(name) => write!(f, "`{name}` cannot be a definition's name"),
            Self::Taken(name) => write!(f, "`{name}` is defined in this file already"),
            Self::BadExpression(text) => {
                write!(f, "`{text}` does not read as one expression here")
            }
            Self::Failed(failed) => write!(f, "{failed}"),
        }
    }
}

impl std::error::Error for DefinitionError {}

/// The content files a project's definitions are listed from: the entry
/// file first, then the others by path. A package's files are its own,
/// pinned by `folio.lock`, so they are left out: those read from outside
/// the project (`@scope/name/…`) and those under the directory of a
/// package the manifest declares by path.
fn content_files(world: &World) -> Vec<EcoString> {
    let manifest = world.manifest();
    let entry = manifest.project.entry.v.as_str().to_owned();
    let packages: Vec<String> = manifest
        .components
        .declared
        .iter()
        .filter_map(|c| match &c.source {
            ComponentSource::Path(dir) => ProjectPath::new(dir.v.as_str()),
            ComponentSource::Version(_) => None,
        })
        .map(|dir| format!("{}/", dir.as_str()))
        .collect();
    let mut paths: Vec<EcoString> = world
        .source_paths()
        .map(ProjectPath::as_str)
        .filter(|p| p.ends_with(".fol") && !p.starts_with('@'))
        .filter(|p| !packages.iter().any(|dir| p.starts_with(dir.as_str())))
        .map(EcoString::from)
        .collect();
    paths.sort_by_key(|p| (p.as_str() != entry, p.clone()));
    paths
}

/// A top-level binding as the syntax writes it.
struct Binding<'a> {
    node: LinkedNode<'a>,
    name: EcoString,
    /// The end of its name: where `(params) = expr` or ` = expr` starts.
    name_end: usize,
    params: Option<Range<usize>>,
    expr: Range<usize>,
}

/// The top-level `#let` bindings of a file's syntax, in source order.
fn bindings(root: &SyntaxNode) -> Vec<Binding<'_>> {
    let root = LinkedNode::new(root);
    let mut out = Vec::new();
    for child in root.children() {
        if child.kind() != SyntaxKind::LetBinding {
            continue;
        }
        let Some(binding) = child.cast::<ast::LetBinding<'_>>() else {
            continue;
        };
        let found = match binding.kind() {
            ast::LetBindingKind::Closure(name) => {
                let Some(ast::Expr::Closure(closure)) = binding.init() else {
                    continue;
                };
                let (Some(name_node), Some(params), Some(body)) = (
                    child.find(name.span()),
                    child.find(closure.params().span()),
                    child.find(closure.body().span()),
                ) else {
                    continue;
                };
                // The parameters' parentheses are part of their node.
                let params = params.range();
                let inner = params.start + 1..params.end.saturating_sub(1).max(params.start + 1);
                Binding {
                    name: name.get().clone(),
                    name_end: name_node.range().end,
                    params: Some(inner),
                    expr: body.range(),
                    node: child.clone(),
                }
            }
            ast::LetBindingKind::Normal(ast::Pattern::Normal(ast::Expr::Ident(name))) => {
                let (Some(name_node), Some(init)) = (child.find(name.span()), binding.init())
                else {
                    continue;
                };
                let Some(init) = child.find(init.span()) else {
                    continue;
                };
                Binding {
                    name: name.get().clone(),
                    name_end: name_node.range().end,
                    params: None,
                    expr: init.range(),
                    node: child.clone(),
                }
            }
            _ => continue,
        };
        out.push(found);
    }
    out
}

/// The identifiers of `root` that may read a definition, by name: where
/// each that reads a variable stands, in code and in math (not a field's
/// or argument's name, a parameter or a binding's pattern), and apart,
/// where each field of a field access stands, which reads a definition of
/// a file imported as a module (`c.g`).
#[derive(Default)]
struct Reads {
    variables: HashMap<EcoString, Vec<usize>>,
    fields: HashMap<EcoString, Vec<usize>>,
}

fn reads_in(root: &SyntaxNode) -> Reads {
    fn walk(node: &LinkedNode<'_>, out: &mut Reads) {
        let text = node.get().leaf_text();
        // A single letter in math reads a variable too (SPEC §8.1).
        let letter = node.kind() == SyntaxKind::MathText && text.chars().count() == 1;
        if matches!(node.kind(), SyntaxKind::Ident | SyntaxKind::MathIdent) || letter {
            if reads(node) {
                out.variables
                    .entry(text.clone())
                    .or_default()
                    .push(node.offset());
            } else if node.parent_kind() == Some(SyntaxKind::FieldAccess) {
                out.fields
                    .entry(text.clone())
                    .or_default()
                    .push(node.offset());
            }
        }
        for child in node.children() {
            walk(&child, out);
        }
    }
    let mut out = Reads::default();
    walk(&LinkedNode::new(root), &mut out);
    out
}

/// Whether an identifier reads a variable, rather than naming a field, an
/// argument, a parameter or what a binding binds.
fn reads(ident: &LinkedNode<'_>) -> bool {
    let Some(parent) = ident.parent() else {
        return true;
    };
    let first = |of: &LinkedNode<'_>| {
        of.children()
            .find(|c| !c.kind().is_trivia())
            .is_some_and(|c| c.range() == ident.range())
    };
    // The pattern of `let` and `for`: the first child after the keyword.
    let pattern = |of: &LinkedNode<'_>| {
        of.children()
            .find(|c| !c.kind().is_trivia() && !c.kind().is_keyword())
            .is_some_and(|c| c.range() == ident.range())
    };
    match parent.kind() {
        // `a.b`: `b` is a field.
        SyntaxKind::FieldAccess => first(parent),
        // `u: 12`: `u` names the argument or the parameter.
        SyntaxKind::Named => !first(parent),
        // A parameter, or a name a pattern binds.
        SyntaxKind::Params | SyntaxKind::Destructuring => false,
        // `..rest` binds in parameters and patterns, and reads in arguments.
        SyntaxKind::Spread => !matches!(
            parent.parent_kind(),
            Some(SyntaxKind::Params | SyntaxKind::Destructuring)
        ),
        // `let x = ..` and `for x in ..`: the name bound.
        SyntaxKind::LetBinding | SyntaxKind::ForLoop => !pattern(parent),
        // `let f(..) = ..`: the name before the parameters.
        SyntaxKind::Closure => !parent
            .children()
            .skip_while(|c| c.range() != ident.range())
            .any(|c| c.kind() == SyntaxKind::Params),
        _ => true,
    }
}

/// The project's top-level definitions, the entry file's first, then each
/// other content file's by path, each in source order. Values are as the
/// build of `variant` and `version` (a shuffled paper's, else `None`)
/// evaluates each file. Fails when an edit to the world cancels it, or a
/// query panics in a long-lived world.
pub fn definitions(
    world: &World,
    variant: Option<&Name>,
    version: Option<&Name>,
) -> Result<Vec<Definition>, Failed> {
    let files = content_files(world);
    let sources: Vec<(EcoString, Source)> = files
        .iter()
        .filter_map(|p| Some((p.clone(), world.source(p)?)))
        .collect();
    let read: Vec<Reads> = sources.iter().map(|(_, s)| reads_in(s.root())).collect();
    let entry = world.manifest().project.entry.v.as_str().to_owned();
    let mut out = Vec::new();
    for (path, source) in &sources {
        let scope = match ProjectPath::new(path) {
            Some(project_path) => crate::stage(world, || {
                folio_core::eval::file_bindings(
                    world.db(),
                    world.project(),
                    project_path,
                    variant.cloned(),
                    version.cloned(),
                )
            })?,
            None => None,
        };
        let text = source.text();
        let found = bindings(source.root());
        for binding in &found {
            let range = binding.node.range();
            // Every read of the name, but those in the binding itself, and
            // for a file other files may import as a module, every field
            // of that name they read: more than it may be, rather than
            // fewer, so that a definition in use is not taken for unused.
            let module = path.as_str() != entry;
            let uses = sources
                .iter()
                .zip(&read)
                .map(|((other, _), read)| {
                    let of = |map: &HashMap<EcoString, Vec<usize>>| {
                        map.get(&binding.name).map_or(0, |at| {
                            at.iter()
                                .filter(|&&at| other != path || !range.contains(&at))
                                .count()
                        })
                    };
                    of(&read.variables)
                        + if module && other != path {
                            of(&read.fields)
                        } else {
                            0
                        }
                })
                .sum();
            // The file's scope holds what its last binding of a name
            // binds: an earlier one's value is not known.
            // A later import or destructuring that binds the name hides it
            // as well.
            let last = !source
                .root()
                .children()
                .skip_while(|child| !std::ptr::eq(*child, binding.node.get()))
                .skip(1)
                .any(|child| rebinds(child, &binding.name, true));
            let value = match (&binding.params, &scope) {
                (None, Some(scope)) if last => scope.get(&binding.name).map(|v| {
                    let (text, whole) = v.repr_up_to(VALUE_CHARS * 4);
                    cut(&text, whole)
                }),
                _ => None,
            };
            out.push(Definition {
                path: path.clone(),
                params: binding.params.as_ref().map(|p| text[p.clone()].into()),
                expr: text[binding.expr.clone()].into(),
                expr_range: binding.expr.clone(),
                range,
                value,
                uses,
                name: binding.name.clone(),
            });
        }
    }
    Ok(out)
}

/// Whether a top-level item binds `name`: a `#let` of any pattern, or an
/// import that names it or imports a module by that name, and where
/// `wildcard` is set, one that imports all of a module's names, which may
/// hold it.
fn rebinds(item: &SyntaxNode, name: &str, wildcard: bool) -> bool {
    if let Some(binding) = item.cast::<ast::LetBinding<'_>>() {
        return binding.kind().bindings().iter().any(|i| i.get() == name);
    }
    let Some(import) = item.cast::<ast::ModuleImport<'_>>() else {
        return false;
    };
    match import.imports() {
        Some(ast::Imports::Wildcard) => wildcard,
        Some(ast::Imports::Items(items)) => items.iter().any(|i| i.bound_name().get() == name),
        None => match import.new_name() {
            Some(renamed) => renamed.get() == name,
            None => import.bare_name().is_ok_and(|bare| bare == name),
        },
    }
}

/// Whether a module the file imports all of binds `name`: the file's
/// scope holds it, though the file binds it by no `#let` or named import.
fn wildcard_holds(world: &World, source: &Source, path: &str, name: &str) -> bool {
    let wildcard = source.root().children().any(|item| {
        item.cast::<ast::ModuleImport<'_>>()
            .is_some_and(|i| matches!(i.imports(), Some(ast::Imports::Wildcard)))
    });
    let Some(project_path) = ProjectPath::new(path).filter(|_| wildcard) else {
        return false;
    };
    crate::stage(world, || {
        folio_core::eval::file_bindings(world.db(), world.project(), project_path, None, None)
    })
    .ok()
    .flatten()
    .is_some_and(|scope| scope.get(name).is_some())
}

/// `text` cut to [`VALUE_CHARS`] with an ellipsis, which also ends a text
/// that is not `whole`.
fn cut(text: &str, whole: bool) -> EcoString {
    if whole && text.chars().count() <= VALUE_CHARS {
        return text.into();
    }
    let mut out: EcoString = text.chars().take(VALUE_CHARS - 1).collect();
    out.push('…');
    out
}

/// What `(params) = expr` or ` = expr` writes after a binding's name.
fn tail(params: Option<&str>, expr: &str) -> EcoString {
    match params {
        Some(params) => eco_format!("({}) = {}", params.trim(), expr.trim()),
        None => eco_format!(" = {}", expr.trim()),
    }
}

/// Whether a name can be bound: one identifier, read as one.
fn check_name(name: &str) -> Result<(), DefinitionError> {
    let root = folio_syntax::parse_code(name);
    let ok = folio_syntax::is_ident(name)
        && root.errors_and_warnings().0.is_empty()
        && !matches!(
            name,
            "none" | "auto" | "true" | "false" | "variant" | "version"
        );
    ok.then_some(())
        .ok_or_else(|| DefinitionError::BadName(name.into()))
}

/// The replacement answered for `change`, checked by reading the file
/// again.
pub fn edit(world: &World, change: &Change) -> Result<StyleChange, DefinitionError> {
    let path = match change {
        Change::Set { path, .. } | Change::Add { path, .. } | Change::Remove { path, .. } => path,
    };
    // Only the files the definitions are listed from: not a package's.
    let source = Some(path)
        .filter(|path| content_files(world).contains(path))
        .and_then(|path| world.source(path))
        .ok_or_else(|| DefinitionError::NoFile(path.clone()))?;
    let text = source.text();
    let found = bindings(source.root());
    let at = |start: usize| {
        found
            .iter()
            .find(|b| b.node.range().start == start)
            .ok_or(DefinitionError::NoDefinition(start))
    };
    let (range, replacement, expect) = match change {
        Change::Set {
            start,
            params,
            expr,
            ..
        } => {
            let binding = at(*start)?;
            let replacement = tail(params.as_deref(), expr);
            let range = binding.name_end..binding.expr.end;
            let expect = Some((binding.name.clone(), params.clone(), expr.clone()));
            (range, replacement, expect)
        }
        Change::Add {
            name, params, expr, ..
        } => {
            check_name(name)?;
            // A name the file binds already, by a `#let`, a destructuring
            // or an import, would be hidden or would hide.
            if source
                .root()
                .children()
                .any(|item| rebinds(item, name, false))
                || wildcard_holds(world, &source, path, name)
            {
                return Err(DefinitionError::Taken(name.clone()));
            }
            let line = eco_format!("#let {name}{}", tail(params.as_deref(), expr));
            // After the line the last binding or import ends on, so that
            // the expression may read what the file binds.
            let after = LinkedNode::new(source.root())
                .children()
                .filter(|c| matches!(c.kind(), SyntaxKind::LetBinding | SyntaxKind::ModuleImport))
                .map(|c| c.range().end)
                .max();
            let (at, replacement) = match after {
                Some(end) => {
                    let end = text[end..].find('\n').map_or(text.len(), |n| end + n);
                    (end, eco_format!("\n{line}"))
                }
                None => (0, eco_format!("{line}\n")),
            };
            let expect = Some((name.clone(), params.clone(), expr.clone()));
            (at..at, replacement, expect)
        }
        Change::Remove { start, .. } => {
            let binding = at(*start)?;
            let mut range = binding.node.range();
            // With its `#`.
            if range.start > 0 && text.as_bytes()[range.start - 1] == b'#' {
                range.start -= 1;
            }
            // With the semicolon that ends the statement (`#let a = 1;`),
            // which would else be text.
            if text[range.end..].starts_with(';') {
                range.end += 1;
            }
            let line_start = text[..range.start].rfind('\n').map_or(0, |n| n + 1);
            let line_end = text[range.end..]
                .find('\n')
                .map_or(text.len(), |n| range.end + n);
            let alone = text[line_start..range.start].trim().is_empty()
                && text[range.end..line_end].trim().is_empty();
            if alone {
                range = line_start..(line_end + 1).min(text.len());
            }
            (range, EcoString::new(), None)
        }
    };
    let mut after = text.to_owned();
    after.replace_range(range.clone(), &replacement);
    let before_errors = source.root().errors_and_warnings().0.len();
    // Numbered, so that the syntax finds its nodes by span.
    let parsed = Source::detached(after.clone());
    if parsed.root().errors_and_warnings().0.len() > before_errors {
        return Err(bad(change));
    }
    if let Some((name, params, expr)) = expect {
        let read = bindings(parsed.root());
        let ok = read.iter().any(|b| {
            b.name == name
                && b.params.as_ref().map(|p| after[p.clone()].trim())
                    == params.as_deref().map(str::trim)
                && after[b.expr.clone()].trim() == expr.trim()
        });
        if !ok {
            return Err(bad(change));
        }
    }
    Ok(StyleChange {
        files: vec![FileChange {
            path: path.clone(),
            range,
            text: replacement,
        }],
        label: None,
    })
}

fn bad(change: &Change) -> DefinitionError {
    let text = match change {
        Change::Set { params, expr, .. } | Change::Add { params, expr, .. } => match params {
            Some(params) => eco_format!("({params}) = {expr}"),
            None => expr.clone(),
        },
        Change::Remove { .. } => EcoString::new(),
    };
    DefinitionError::BadExpression(text)
}
