//! Moving a local override out of content into a stylesheet (SPEC §5.4):
//! `folio promote`, the strict-mode quick fix and the editor's write-back.
//!
//! An element call's layout hints and `override` fields become the
//! declarations of a rule for the element, an id rule in the overrides
//! sheet or a class rule in a stylesheet; a scoped `#rule` becomes a rule
//! for what it styles inside the element around it. Fields and rules
//! limited to a variant or target go into `@variant` and `@target` blocks.
//! Content values are written as a stylesheet writes them: `tok.warn` as
//! `$warn`, a keyword given as a string as the bare word.
//!
//! The rewrite answers with text edits of each file ([`Edits`]), made on
//! the lossless syntax trees, so comments and formatting outside what moves
//! stay as they are, and a formatted stylesheet stays formatted.

use std::fmt::{self, Display, Formatter};

use ecow::{EcoString, eco_format};
use folio_component::{LAYOUT_HINTS, QualifiedName, Target as OutputTarget};
use folio_core::style::{Properties, Property};
use folio_syntax::ast::{self, AstNode};
use folio_syntax::fmt::Edits;
use folio_syntax::{LinkedNode, SyntaxKind};

use crate::World;

/// Where an override goes.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub enum PromoteTo {
    /// An id rule in the overrides sheet (`formatting.overrides-sheet`),
    /// for the element's label, which is generated when it has none.
    Id,
    /// A rule for a class, which the element is given, in a stylesheet:
    /// the one named, or the first of `project.styles`.
    Class {
        /// The class: `wide-figure`.
        name: EcoString,
        /// The stylesheet, as a project path.
        sheet: Option<EcoString>,
    },
}

/// What promoting an override changes.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct Promotion {
    /// The edits of each file, by project path: the content file and the
    /// stylesheet.
    pub files: Vec<(EcoString, Edits)>,
    /// The label generated for the element, if it had none.
    pub label: Option<EcoString>,
    /// The rule written, as stylesheet text.
    pub rule: EcoString,
    /// The element the rule is for, with the label and classes it has
    /// after the move, and the properties it declares: what [`apply`]
    /// looks for among the rules that could win over it. `None` for a
    /// scoped rule, which styles what is inside the element.
    pub target: Option<RuleTarget>,
    /// The class the promotion gives the element, for `--class`.
    pub class: Option<EcoString>,
}

/// The element an id or class rule is written for.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct RuleTarget {
    /// The element.
    pub element: QualifiedName,
    /// Its label, if it has one.
    pub label: Option<EcoString>,
    /// Its classes.
    pub classes: Vec<EcoString>,
    /// The properties the rule declares.
    pub properties: Vec<EcoString>,
    /// The stylesheet the rule goes into, and where it starts there.
    pub sheet: (EcoString, usize),
}

/// Why an override cannot be promoted.
#[derive(Debug, Clone, Eq, PartialEq)]
pub enum PromoteError {
    /// The file is not a content file of the project.
    NoFile(EcoString),
    /// The line is past the end of the file.
    NoLine(usize),
    /// Nothing that starts on the line (at the column) is a local override.
    NoOverride,
    /// Several overrides start on the line: their columns.
    Ambiguous(Vec<usize>),
    /// A value is a script variable or expression, which a stylesheet
    /// cannot read: the text of the value.
    Script(EcoString),
    /// A `styled` span has no element to carry a class or a label.
    Styled,
    /// The project has no overrides sheet for an id rule.
    NoOverridesSheet,
    /// The project has no stylesheet for a class rule, or the one named is
    /// not one of its stylesheets.
    NoSheet(Option<EcoString>),
    /// The class is not a class name.
    BadClass(EcoString),
    /// Moving it would change what the builds show: the builds, as
    /// `variant/version/target`, whose pages differ, and the rules that
    /// would win over the moved declarations, as `property (path:line)`.
    Changed(Vec<EcoString>, Vec<EcoString>),
    /// Moving it would give builds errors they did not have: the builds,
    /// and the messages of the new errors.
    NewErrors(Vec<EcoString>, Vec<EcoString>),
    /// The element is made in a loop or by a function, so the label an id
    /// rule needs would be given to every element it makes.
    Repeated,
    /// Other elements already have the class, so its rule would style
    /// them too: the class, and the builds whose pages would differ.
    ClassInUse(EcoString, Vec<EcoString>),
    /// The project is strict and its overrides sheet may hold no id
    /// rules (`allow-overrides-sheet = false`).
    IdRulesForbidden,
    /// The compilation failed: cancelled, or a panic in a long-lived world.
    Failed(crate::Failed),
}

impl Display for PromoteError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoFile(path) => write!(f, "`{path}` is not a content file of the project"),
            Self::NoLine(line) => write!(f, "the file has no line {line}"),
            Self::NoOverride => f.write_str("no local override starts there"),
            Self::Ambiguous(columns) => {
                let columns: Vec<String> = columns.iter().map(ToString::to_string).collect();
                write!(
                    f,
                    "several local overrides start on that line, at columns {}: \
                     name one as `file:line:column`",
                    columns.join(", ")
                )
            }
            Self::Script(text) => write!(
                f,
                "`{text}` is computed by the script, which a stylesheet cannot read: \
                 write the value itself, or a token (`tok.name`), first"
            ),
            Self::Styled => f.write_str(
                "a `styled` span has no element to carry a class or a label: wrap its \
                 content in an element, and style that",
            ),
            Self::NoOverridesSheet => f.write_str(
                "the project has no overrides sheet for an id rule: set \
                 `formatting.overrides-sheet` in folio.toml, or promote to a class",
            ),
            Self::NoSheet(None) => f.write_str(
                "the project has no stylesheet for the class rule: list one in \
                 `project.styles`, or name it",
            ),
            Self::NoSheet(Some(path)) => {
                write!(f, "`{path}` is not one of the project's stylesheets")
            }
            Self::BadClass(name) => write!(f, "`{name}` is not a class name"),
            Self::Changed(builds, winners) if winners.is_empty() => write!(
                f,
                "moving it would change the output of {}: a stylesheet rule ranks below a \
                 local override, so another rule wins over it; nothing was changed",
                builds.join(", ")
            ),
            Self::Changed(builds, winners) => write!(
                f,
                "moving it would change the output of {}, as another rule would win over it: \
                 {}; nothing was changed",
                builds.join(", "),
                winners.join(", ")
            ),
            Self::NewErrors(builds, errors) => write!(
                f,
                "moving it would give {} {}: {}; nothing was changed",
                builds.join(", "),
                if errors.len() == 1 {
                    "an error"
                } else {
                    "errors"
                },
                errors.join("; ")
            ),
            Self::Repeated => f.write_str(
                "the element is made in a loop or by a function, so the label an id rule \
                 needs would be given to every element it makes: promote to a class with \
                 `--class`; nothing was changed",
            ),
            Self::ClassInUse(name, builds) => write!(
                f,
                "moving it would change the output of {}: other elements already have the \
                 class `{name}`, and its rule would style them too: choose another class \
                 name; nothing was changed",
                builds.join(", ")
            ),
            Self::IdRulesForbidden => f.write_str(
                "strict mode allows no id rules in the overrides sheet \
                 (`allow-overrides-sheet = false`): promote to a class with `--class`",
            ),
            Self::Failed(failed) => write!(f, "{failed}"),
        }
    }
}

impl std::error::Error for PromoteError {}

/// A declaration to write: its property and value, as stylesheet text.
#[derive(Debug, Clone)]
struct Declaration {
    property: EcoString,
    value: EcoString,
}

/// The rules an override becomes, before their selector is known: the
/// declarations of each scope (`None`, `variant markscheme`, `target
/// pptx`), each with the selectors that follow the element's own
/// (`question` for a scoped rule; none for the element itself).
#[derive(Debug, Clone, Default)]
struct Moved {
    blocks: Vec<(Option<EcoString>, Vec<EcoString>, Vec<Declaration>)>,
}

/// What is found at the place: an element call's overrides or a scoped
/// rule.
enum Found<'a> {
    /// An element call, with the named arguments that are overrides.
    Call {
        call: LinkedNode<'a>,
        element: QualifiedName,
        args: Vec<LinkedNode<'a>>,
    },
    /// A scoped rule.
    Rule(LinkedNode<'a>),
}

/// Promotes the local override that starts on a line (counted from 1) of
/// a content file, at a column (counted from 1, in characters) when given.
/// Answers with the edits to make, which it does not make: the caller
/// writes them and checks that the output did not change.
pub fn promote(
    world: &World,
    path: &str,
    line: usize,
    column: Option<usize>,
    to: &PromoteTo,
) -> Result<Promotion, PromoteError> {
    let source = content_source(world, path)?;
    let text = source.text();
    let lines = source.lines();
    let start = lines
        .line_to_byte(line.wrapping_sub(1))
        .ok_or(PromoteError::NoLine(line))?;
    let end = lines.line_to_byte(line).unwrap_or(text.len());
    let at = match column {
        Some(column) => Some(
            lines
                .line_column_to_byte(line - 1, column.saturating_sub(1))
                .ok_or(PromoteError::NoLine(line))?,
        ),
        None => None,
    };

    let root = LinkedNode::new(source.root());
    let mut found = Vec::new();
    collect(world, &root, start..end, &mut found);
    if let Some(at) = at {
        // The column of the call itself, or of the `#` before it.
        let after_hash = if text[at..].starts_with('#') {
            at + 1
        } else {
            at
        };
        found.retain(|f| {
            let start = f.node().range().start;
            start == at || start == after_hash
        });
    }
    let found = match found.len() {
        0 => return Err(PromoteError::NoOverride),
        1 => found.pop().expect("one"),
        _ => {
            let columns = found
                .iter()
                .map(|f| {
                    lines
                        .byte_to_line_column(f.node().range().start)
                        .map_or(0, |(_, c)| c + 1)
                })
                .collect();
            return Err(PromoteError::Ambiguous(columns));
        }
    };
    promote_found(world, path, text, found, to, &[])
}

/// Promotes the innermost local override around a byte of a content file:
/// the element call or scoped rule that holds it, as an editor's cursor or a
/// diagnostic names it.
pub fn promote_at(
    world: &World,
    path: &str,
    byte: usize,
    to: &PromoteTo,
) -> Result<Promotion, PromoteError> {
    promote_at_reserving(world, path, byte, to, &[])
}

/// [`promote_at`], with labels it may not generate: those of other fixes
/// offered beside it.
fn promote_at_reserving(
    world: &World,
    path: &str,
    byte: usize,
    to: &PromoteTo,
    reserved: &[EcoString],
) -> Result<Promotion, PromoteError> {
    let source = content_source(world, path)?;
    let root = LinkedNode::new(source.root());
    let innermost = innermost(world, &root, byte).ok_or(PromoteError::NoOverride)?;
    promote_found(world, path, source.text(), innermost, to, reserved)
}

/// The innermost local override around a byte of a file.
fn innermost<'a>(world: &World, root: &LinkedNode<'a>, byte: usize) -> Option<Found<'a>> {
    let mut found = Vec::new();
    collect(world, root, 0..root.len() + 1, &mut found);
    found.retain(|f| {
        let range = f.node().range();
        range.start <= byte && byte <= range.end
    });
    found.into_iter().min_by_key(|f| f.node().range().len())
}

/// The source of a content file of the project.
fn content_source(world: &World, path: &str) -> Result<folio_syntax::Source, PromoteError> {
    world
        .source(path)
        .filter(|_| path.ends_with(".fol"))
        .ok_or_else(|| PromoteError::NoFile(path.into()))
}

/// Promotes what was found.
fn promote_found(
    world: &World,
    path: &str,
    text: &str,
    found: Found<'_>,
    to: &PromoteTo,
    reserved: &[EcoString],
) -> Result<Promotion, PromoteError> {
    let mut content = Edits::new();
    let (owner, moved) = match &found {
        Found::Call {
            call,
            element,
            args,
        } => {
            if is_styled(element) {
                return Err(PromoteError::Styled);
            }
            let moved = call_rules(world, args)?;
            (Some(call.clone()), moved)
        }
        Found::Rule(rule) => {
            let moved = scoped_rule(rule);
            // A `styled` span cannot carry a class or a label for it.
            if let Some(call) = enclosing_call(world, rule)
                && call
                    .get()
                    .cast::<ast::FuncCall<'_>>()
                    .and_then(|c| element_of(world, c.callee()))
                    .is_some_and(|e| is_styled(&e))
            {
                return Err(PromoteError::Styled);
            }
            // The rule, and the line it stands on when nothing else does.
            content.delete(whole_lines(text, rule.range()));
            (enclosing_call(world, rule), moved)
        }
    };

    // The selector of the element the override is for, and what the
    // content gets for it: a label, a class, or an argument to add.
    let manifest = world.manifest();
    let mut added: Option<EcoString> = None;
    let (sheet, selector, label) = match to {
        PromoteTo::Id => {
            let formatting = &manifest.formatting;
            if formatting.overrides_sheet.is_some()
                && !formatting.allow_overrides_sheet.v
                && formatting.mode.v == crate::FormattingMode::Strict
            {
                return Err(PromoteError::IdRulesForbidden);
            }
            let sheet = manifest
                .formatting
                .overrides_sheet
                .as_ref()
                .ok_or(PromoteError::NoOverridesSheet)?
                .v
                .as_str()
                .into();
            match &owner {
                Some(call) => {
                    // A label written in a loop or a function is the
                    // project's problem already; a new one would be ours.
                    if label_written(world, call).is_none() && is_repeated(call) {
                        return Err(PromoteError::Repeated);
                    }
                    let (label, generated, arg) = label_of(world, call, &mut content, reserved);
                    added = arg;
                    (
                        sheet,
                        Some(eco_format!("#{{{label}}}")),
                        generated.then_some(label),
                    )
                }
                // A rule at the top of the document styles the whole
                // document: its selector is its own.
                None => (sheet, None, None),
            }
        }
        PromoteTo::Class { name, sheet } => {
            if !folio_component::is_ident(name) {
                return Err(PromoteError::BadClass(name.clone()));
            }
            let styles = &manifest.project.styles;
            let sheet: EcoString = match sheet {
                Some(path) => {
                    if !styles.iter().any(|s| s.v.as_str() == path.as_str()) {
                        return Err(PromoteError::NoSheet(Some(path.clone())));
                    }
                    path.clone()
                }
                None => styles
                    .first()
                    .ok_or(PromoteError::NoSheet(None))?
                    .v
                    .as_str()
                    .into(),
            };
            match &owner {
                Some(call) => {
                    added = add_class(&mut content, call, name);
                    (sheet, Some(eco_format!(".{name}")), None)
                }
                None => (sheet, None, None),
            }
        }
    };

    match (&found, &owner) {
        (Found::Call { call, args, .. }, _) => {
            rewrite_args(&mut content, call, args, added.as_deref(), text);
        }
        // The element around a scoped rule gets its class or label.
        (Found::Rule(_), Some(call)) if added.is_some() => {
            rewrite_args(&mut content, call, &[], added.as_deref(), text);
        }
        _ => {}
    }
    let rule = write_rules(&moved, selector.as_deref());
    let sheet_text = world
        .source(&sheet)
        .map(|s| s.text().to_owned())
        .unwrap_or_default();
    let mut styles = Edits::new();
    // The sheet's line ending, or the content file's for a sheet without
    // lines yet, so that no file mixes the two.
    let crlf = if sheet_text.contains('\n') {
        sheet_text.contains("\r\n")
    } else {
        text.contains("\r\n")
    };
    styles.insert(sheet_text.len(), append(&sheet_text, &rule, crlf));

    let mut files = vec![(EcoString::from(path), content)];
    if sheet.as_str() == path {
        unreachable!("a stylesheet is not a content file");
    }
    files.push((sheet, styles));
    let target = match (&found, &owner) {
        (Found::Call { element, .. }, Some(call)) => {
            let mut classes = written_classes(call);
            if let PromoteTo::Class { name, .. } = to {
                classes.push(name.clone());
            }
            let label = label.clone().or_else(|| label_written(world, call));
            Some(RuleTarget {
                element: element.clone(),
                label,
                classes,
                properties: moved
                    .blocks
                    .iter()
                    .flat_map(|(_, _, decls)| decls.iter().map(|d| d.property.clone()))
                    .collect(),
                sheet: (files[1].0.clone(), sheet_text.len()),
            })
        }
        _ => None,
    };
    // A class the element has already is not one the promotion gives it.
    let class = match (to, &owner) {
        (PromoteTo::Class { name, .. }, Some(call)) if written_classes(call).contains(name) => None,
        (PromoteTo::Class { name, .. }, _) => Some(name.clone()),
        (PromoteTo::Id, _) => None,
    };
    Ok(Promotion {
        files,
        label,
        rule,
        target,
        class,
    })
}

/// Whether a call stands in the body of a loop or a function, which may
/// make its element more than once.
pub(crate) fn is_repeated(call: &LinkedNode<'_>) -> bool {
    let mut node = call.parent();
    while let Some(n) = node {
        if matches!(
            n.kind(),
            SyntaxKind::ForLoop | SyntaxKind::WhileLoop | SyntaxKind::Closure
        ) {
            return true;
        }
        node = n.parent();
    }
    false
}

impl Found<'_> {
    fn node(&self) -> &LinkedNode<'_> {
        match self {
            Self::Call { call, .. } => call,
            Self::Rule(rule) => rule,
        }
    }
}

/// The overrides that start in a byte range: element calls with override
/// arguments, `styled` calls and scoped rules.
fn collect<'a>(
    world: &World,
    node: &LinkedNode<'a>,
    range: std::ops::Range<usize>,
    out: &mut Vec<Found<'a>>,
) {
    let starts = range.contains(&node.range().start);
    match node.kind() {
        SyntaxKind::ScopedRule if starts => out.push(Found::Rule(node.clone())),
        SyntaxKind::FuncCall if starts => {
            if let Some(call) = node.get().cast::<ast::FuncCall<'_>>()
                && let Some(element) = element_of(world, call.callee())
            {
                let args = override_args(node);
                if !args.is_empty() || is_styled(&element) {
                    out.push(Found::Call {
                        call: node.clone(),
                        element,
                        args,
                    });
                }
            }
        }
        _ => {}
    }
    // Only nodes that overlap the range can hold one that starts in it.
    for child in node.children() {
        let r = child.range();
        if r.start < range.end && r.end >= range.start {
            collect(world, &child, range.clone(), out);
        }
    }
}

/// The element a callee names, as the global scope finds it: a built-in or
/// qualified element, or a component's element by its plain name.
fn element_of(world: &World, callee: ast::Expr<'_>) -> Option<QualifiedName> {
    let text = match callee {
        ast::Expr::Ident(ident) => ident.get().clone(),
        ast::Expr::FieldAccess(access) => match access.target() {
            ast::Expr::Ident(namespace) => {
                eco_format!("{}.{}", namespace.get(), access.field().get())
            }
            _ => return None,
        },
        _ => return None,
    };
    let name = QualifiedName::new(&text)?;
    let db = world.db();
    let project = world.project();
    if folio_core::model::schema(db, project, &name).is_some() {
        return Some(name);
    }
    let host = folio_core::db::component_host(db, project).as_ref()?;
    let resolved = host.element(&name).ok()?;
    Some(QualifiedName::qualified(
        resolved.component.manifest.namespace(),
        name.name.clone(),
    ))
}

fn is_styled(name: &QualifiedName) -> bool {
    name.namespace.is_none() && name.name.as_str() == folio_core::style::STYLED
}

/// The named arguments of a call that are overrides: `override`, layout
/// hints, and their versions limited to a variant or target.
fn override_args<'a>(call: &LinkedNode<'a>) -> Vec<LinkedNode<'a>> {
    let Some(args) = call.children().find(|c| c.kind() == SyntaxKind::Args) else {
        return Vec::new();
    };
    args.children()
        .filter(|arg| {
            arg.get().cast::<ast::Named<'_>>().is_some_and(|named| {
                let field = named.name().get();
                field == "override" || LAYOUT_HINTS.contains(&field.as_str())
            })
        })
        .collect()
}

/// The rules an element call's override arguments become.
fn call_rules(world: &World, args: &[LinkedNode<'_>]) -> Result<Moved, PromoteError> {
    let registry = registry(world);
    let mut moved = Moved::default();
    for arg in args {
        let named = arg
            .get()
            .cast::<ast::Named<'_>>()
            .expect("a named argument");
        let field = named.name().get().clone();
        let scope = named
            .scope()
            .map(|scope| scope_of(world, scope.get().as_str()));
        let mut declarations = Vec::new();
        if field == "override" {
            let ast::Expr::Dict(dict) = named.expr() else {
                return Err(PromoteError::Script(named.expr().to_untyped().full_text()));
            };
            for item in dict.items() {
                let ast::DictItem::Named(pair) = item else {
                    return Err(PromoteError::Script(item.to_untyped().full_text()));
                };
                let property = pair.name().get().clone();
                let value =
                    stylesheet_value(self::property(&registry, &property), false, pair.expr())?;
                declarations.push(Declaration { property, value });
            }
        } else {
            let bare = BARE_KEYWORD_HINTS.contains(&field.as_str());
            let value = stylesheet_value(property(&registry, &field), bare, named.expr())?;
            declarations.push(Declaration {
                property: field,
                value,
            });
        }
        match moved.blocks.iter_mut().find(|(s, ..)| *s == scope) {
            Some((.., list)) => list.extend(declarations),
            None => moved.blocks.push((scope, Vec::new(), declarations)),
        }
    }
    // Unscoped declarations first, as the cascade ranks them below the
    // scoped ones, and a target's after a variant's, as a target scope
    // ranks above a variant scope (SPEC §5.4, D-592-1): in one sheet the
    // later block wins.
    moved.blocks.sort_by_key(|(scope, ..)| {
        (
            scope.is_some(),
            scope.as_ref().is_some_and(|s| s.starts_with("target ")),
        )
    });
    Ok(moved)
}

/// The layout hints whose value content may write as a bare word, which
/// evaluation reads as a keyword when no variable has the name: those of
/// `KEYWORD_FIELDS` in the core's evaluator that are hints.
const BARE_KEYWORD_HINTS: &[&str] = &["placement", "side", "wrap-shape", "break-before"];

/// A field's scope as an overlay block names it: `variant markscheme` for
/// a variant the manifest declares, `target pptx` for a target.
fn scope_of(world: &World, scope: &str) -> EcoString {
    let is_variant = world
        .manifest()
        .variants
        .iter()
        .any(|v| v.name.v.as_str() == scope);
    if is_variant || OutputTarget::from_name(scope).is_none() {
        eco_format!("variant {scope}")
    } else {
        eco_format!("target {scope}")
    }
}

/// A value of content as a stylesheet writes it: a token reference
/// `tok.warn` as `$warn`, a keyword given as a string (`"bold"`) or, in a
/// layout hint, as a bare word, as the word, a list as its items separated
/// by commas, and anything else as written. Whether a word is a keyword is
/// the property registry's to say ([`Property::keyword_form`]). A variable
/// or a computation the stylesheet cannot read is refused.
fn stylesheet_value(
    property: Option<&Property>,
    hint: bool,
    expr: ast::Expr<'_>,
) -> Result<EcoString, PromoteError> {
    let refuse = || PromoteError::Script(expr.to_untyped().full_text());
    Ok(match expr {
        ast::Expr::FieldAccess(access) => match access.target() {
            ast::Expr::Ident(ns) if ns.get() == "tok" => eco_format!("${}", access.field().get()),
            _ => return Err(refuse()),
        },
        ast::Expr::Str(text) if property.is_some_and(|p| p.keyword_form(&text.get())) => text.get(),
        // A hint that may give a keyword bare, as a stylesheet does
        // (`placement: wrap`), when no variable has the name.
        ast::Expr::Ident(ident)
            if hint && property.is_some_and(|p| p.accepts_keyword(ident.get())) =>
        {
            ident.get().clone()
        }
        ast::Expr::Ident(_) => return Err(refuse()),
        ast::Expr::Array(array) => {
            let mut items = Vec::new();
            for item in array.items() {
                let ast::ArrayItem::Pos(item) = item else {
                    return Err(refuse());
                };
                items.push(stylesheet_value(property, hint, item)?);
            }
            items.join(", ").into()
        }
        ast::Expr::Parenthesized(inner) => stylesheet_value(property, hint, inner.expr())?,
        // Calls other than those of the standard library are scripts.
        ast::Expr::FuncCall(call) => match call.callee() {
            ast::Expr::Ident(name) if name.get() == "rgb" => expr.to_untyped().full_text(),
            _ => return Err(refuse()),
        },
        _ if is_literal(expr) => expr.to_untyped().full_text(),
        _ => return Err(refuse()),
    })
}

/// The properties a project's builds know: the built-in ones and those of
/// its components.
pub(crate) fn registry(world: &World) -> Properties {
    let host = folio_core::db::component_host(world.db(), world.project());
    Properties::new(host.as_ref(), std::iter::empty())
}

/// A property of the registry by the name content gives it.
pub(crate) fn property<'p>(registry: &'p Properties, name: &str) -> Option<&'p Property> {
    let name = QualifiedName::new(name)?;
    registry.find(&name).map(|id| registry.get(id))
}

/// Whether an expression is a literal a stylesheet reads alike: a number,
/// length, ratio, string, boolean, `auto` or `none`, or arithmetic on them.
fn is_literal(expr: ast::Expr<'_>) -> bool {
    match expr {
        ast::Expr::Int(_)
        | ast::Expr::Float(_)
        | ast::Expr::Numeric(_)
        | ast::Expr::Str(_)
        | ast::Expr::Bool(_)
        | ast::Expr::Auto(_)
        | ast::Expr::None(_) => true,
        ast::Expr::Unary(unary) => is_literal(unary.expr()),
        ast::Expr::Binary(binary) => is_literal(binary.lhs()) && is_literal(binary.rhs()),
        ast::Expr::Parenthesized(inner) => is_literal(inner.expr()),
        _ => false,
    }
}

/// The rule of a scoped `#rule`: its declarations as written, its
/// selectors, and its scopes.
fn scoped_rule(node: &LinkedNode<'_>) -> Moved {
    let rule = node
        .get()
        .cast::<ast::ScopedRule<'_>>()
        .expect("a scoped rule");
    let scopes: Vec<EcoString> = rule
        .scopes()
        .map(|scope| {
            let names: Vec<&str> = scope.names().map(|n| n.get().as_str()).collect();
            eco_format!("{} {}", scope.kind(), names.join(", "))
        })
        .collect();
    // Several scopes nest, one block each.
    let scope = (!scopes.is_empty()).then(|| scopes.join(";").into());
    let selectors: Vec<EcoString> = rule
        .selectors()
        .to_untyped()
        .children()
        .filter(|c| c.kind() == SyntaxKind::Selector)
        .map(|c| squeeze(&c.full_text()))
        .collect();
    let declarations = rule
        .declarations()
        .map(|decl| {
            let node = decl.to_untyped();
            let text = node.full_text();
            let (property, value) = text.split_once(':').unwrap_or((&text, ""));
            Declaration {
                property: property.trim().into(),
                value: value.trim().trim_end_matches(';').trim().into(),
            }
        })
        .collect();
    Moved {
        blocks: vec![(scope, selectors, declarations)],
    }
}

/// The element call whose content holds a node, if any: the element a
/// scoped rule styles inside.
fn enclosing_call<'a>(world: &World, node: &LinkedNode<'a>) -> Option<LinkedNode<'a>> {
    let mut parent = node.parent().cloned();
    while let Some(ancestor) = parent {
        if ancestor.kind() == SyntaxKind::FuncCall
            && let Some(call) = ancestor.get().cast::<ast::FuncCall<'_>>()
            && element_of(world, call.callee()).is_some()
        {
            return Some(ancestor);
        }
        parent = ancestor.parent().cloned();
    }
    None
}

/// The label of an element call, written after it or as its `id`, or a
/// generated one, which is added to the content: after the call in markup,
/// or as an `id` argument to add in code: `(label, generated, argument)`.
pub(crate) fn label_of(
    world: &World,
    call: &LinkedNode<'_>,
    edits: &mut Edits,
    reserved: &[EcoString],
) -> (EcoString, bool, Option<EcoString>) {
    if let Some(label) = label_written(world, call) {
        return (label, false, None);
    }
    let label = fresh_label(world, call, reserved);
    // In markup a label follows the call; in code, and where a label after
    // it would be another element's, it is the `id` field.
    let in_markup = call
        .parent()
        .is_some_and(|p| p.kind() == SyntaxKind::Markup);
    let end = call.range().end;
    if in_markup && !in_labelled_markup(call) {
        edits.insert(end, eco_format!(" <{label}>"));
        (label, true, None)
    } else {
        let arg = eco_format!("id: <{label}>");
        (label, true, Some(arg))
    }
}

/// A label that no element of the project has, that no stylesheet rule
/// names (`#{figure:1}`, which would start to style the element), that no
/// reference names (`@figure:1`, which would start to resolve) and that is
/// not one of `reserved`: the element's name and the first free number,
/// `figure:1`.
fn fresh_label(world: &World, call: &LinkedNode<'_>, reserved: &[EcoString]) -> EcoString {
    let short = call
        .get()
        .cast::<ast::FuncCall<'_>>()
        .map(|c| match c.callee() {
            ast::Expr::Ident(i) => i.get().clone(),
            ast::Expr::FieldAccess(a) => a.field().get().clone(),
            _ => "element".into(),
        })
        .unwrap_or_else(|| "element".into());
    let taken: Vec<String> = world
        .source_paths()
        .filter(|p| p.as_str().ends_with(".fol") || p.as_str().ends_with(".fsty"))
        .filter_map(|p| world.source(p.as_str()))
        .map(|s| s.text().to_owned())
        .collect();
    (1..)
        .map(|n| eco_format!("{short}:{n}"))
        .find(|label| {
            // A reference that names it too: the label would make it
            // resolve.
            let forms = [
                format!("<{label}>"),
                format!("\"{label}\""),
                format!("#{{{label}}}"),
                format!("@{label}"),
            ];
            !reserved.contains(label)
                && !taken
                    .iter()
                    .any(|t| forms.iter().any(|form| t.contains(form)))
        })
        .expect("a free number")
}

/// The label written for a call: after it in markup, or as its `id`.
pub(crate) fn label_written(world: &World, call: &LinkedNode<'_>) -> Option<EcoString> {
    if let Some(args) = call.children().find(|c| c.kind() == SyntaxKind::Args) {
        for arg in args.children() {
            if let Some(named) = arg.get().cast::<ast::Named<'_>>()
                && named.name().get() == "id"
            {
                match named.expr() {
                    ast::Expr::Str(s) => return Some(s.get()),
                    ast::Expr::Label(l) => return Some(l.get().into()),
                    _ => {}
                }
            }
        }
    }
    // A label on the next line follows the call too; one after a blank
    // line follows nothing.
    let mut sibling = call.next_sibling_with_trivia();
    while let Some(node) = sibling {
        match node.kind() {
            // At the end of the line of a heading, an item or a cell, the
            // label is theirs, unless a block before it keeps it.
            SyntaxKind::Label if takes_label(&node) && !is_block_call(world, call) => {
                return None;
            }
            SyntaxKind::Label => {
                return node.get().cast::<ast::Label<'_>>().map(|l| l.get().into());
            }
            SyntaxKind::Space | SyntaxKind::LineComment | SyntaxKind::BlockComment => {}
            _ => return None,
        }
        sibling = node.next_sibling_with_trivia();
    }
    None
}

/// Whether a call stands in markup whose labels can be another element's:
/// the body of a heading, the term or body of a list, enum or term item,
/// whose first line's final label labels the item (SPEC §4.2, D-348-1,
/// D-348-2), or a table cell, whose final label labels the cell (§7.4).
/// Its label there is its `id` field.
fn in_labelled_markup(call: &LinkedNode<'_>) -> bool {
    call.parent()
        .filter(|p| p.kind() == SyntaxKind::Markup)
        .and_then(|markup| markup.parent())
        .is_some_and(|container| {
            matches!(
                container.kind(),
                SyntaxKind::Heading
                    | SyntaxKind::ListItem
                    | SyntaxKind::EnumItem
                    | SyntaxKind::TermItem
                    | SyntaxKind::TableRow
            )
        })
}

/// Whether a label in markup labels the heading, item or cell whose markup
/// it is in, not the element before it: it ends a heading or a cell, or
/// the first line of a list or enum item's body or a term item's
/// description (SPEC §4.2, §7.4, D-348-1, D-348-2).
fn takes_label(label: &LinkedNode<'_>) -> bool {
    let Some(markup) = label.parent().filter(|p| p.kind() == SyntaxKind::Markup) else {
        return false;
    };
    let Some(container) = markup.parent() else {
        return false;
    };
    // Whether a line break comes before the label in the markup.
    let first_line = || {
        !markup
            .children()
            .take_while(|c| c.range().start < label.range().start)
            .any(|c| {
                c.kind() == SyntaxKind::Parbreak
                    || (c.kind() == SyntaxKind::Space && c.get().leaf_text().contains('\n'))
            })
    };
    match container.kind() {
        SyntaxKind::Heading | SyntaxKind::TableRow => ends_line(label),
        SyntaxKind::ListItem | SyntaxKind::EnumItem => ends_line(label) && first_line(),
        // The description, not the term, is the item's body.
        SyntaxKind::TermItem => {
            let description = container
                .children()
                .rfind(|c| c.kind() == SyntaxKind::Markup);
            description.is_some_and(|d| d.range() == markup.range())
                && ends_line(label)
                && first_line()
        }
        _ => false,
    }
}

/// Whether a call makes a block element, such as a figure, which keeps a
/// label after it in an item or a cell (D-348-1, SPEC §7.4).
fn is_block_call(world: &World, call: &LinkedNode<'_>) -> bool {
    call.get()
        .cast::<ast::FuncCall<'_>>()
        .and_then(|c| element_of(world, c.callee()))
        .and_then(|name| folio_core::model::schema(world.db(), world.project(), &name))
        .is_some_and(|schema| folio_core::model::is_block(schema.kind))
}

/// Whether nothing but spaces follows a node on its line of the markup.
fn ends_line(node: &LinkedNode<'_>) -> bool {
    let mut sibling = node.next_sibling_with_trivia();
    while let Some(next) = sibling {
        match next.kind() {
            SyntaxKind::Space if !next.get().leaf_text().contains('\n') => {}
            SyntaxKind::Space | SyntaxKind::Parbreak | SyntaxKind::LineComment => return true,
            SyntaxKind::BlockComment => {}
            _ => return false,
        }
        sibling = next.next_sibling_with_trivia();
    }
    true
}

/// The classes a call's `class` argument writes as a string.
fn written_classes(call: &LinkedNode<'_>) -> Vec<EcoString> {
    let Some(args) = call.children().find(|c| c.kind() == SyntaxKind::Args) else {
        return Vec::new();
    };
    for arg in args.children() {
        if let Some(named) = arg.get().cast::<ast::Named<'_>>()
            && named.name().get() == "class"
            && let ast::Expr::Str(text) = named.expr()
        {
            return text.get().split_whitespace().map(EcoString::from).collect();
        }
    }
    Vec::new()
}

/// The first class of the element call around a byte of a content file, if
/// its `class` argument names one: what strict mode's quick fix can move an
/// override to without asking for a name.
pub fn class_at(world: &World, path: &str, byte: usize) -> Option<EcoString> {
    let source = content_source(world, path).ok()?;
    let root = LinkedNode::new(source.root());
    let mut found = Vec::new();
    collect(world, &root, 0..source.text().len() + 1, &mut found);
    let call = found
        .into_iter()
        .filter_map(|f| match f {
            Found::Call { call, .. } => Some(call),
            Found::Rule(_) => None,
        })
        .filter(|c| c.range().start <= byte && byte <= c.range().end)
        .min_by_key(|c| c.range().len())?;
    written_classes(&call).into_iter().next()
}

/// Adds the name to a call's class field, or answers the argument
/// `class: "name"` to add.
fn add_class(edits: &mut Edits, call: &LinkedNode<'_>, name: &str) -> Option<EcoString> {
    if let Some(args) = call.children().find(|c| c.kind() == SyntaxKind::Args) {
        for arg in args.children() {
            if let Some(named) = arg.get().cast::<ast::Named<'_>>()
                && named.name().get() == "class"
                && let ast::Expr::Str(_) = named.expr()
            {
                // The value's closing quote.
                let value = arg
                    .children()
                    .next_back()
                    .expect("a named argument has a value");
                edits.insert(value.range().end - 1, eco_format!(" {name}"));
                return None;
            }
        }
    }
    Some(eco_format!("class: \"{name}\""))
}

/// Rewrites a call's arguments: removes those that move, with the commas
/// and spaces between them, and adds `added` after those kept. With no
/// argument left in them, the parentheses go when a content block follows
/// (`#figure[..]`); a call without them gets them for `added`.
fn rewrite_args(
    edits: &mut Edits,
    call: &LinkedNode<'_>,
    moved: &[LinkedNode<'_>],
    added: Option<&str>,
    text: &str,
) {
    let Some(args) = call.children().find(|c| c.kind() == SyntaxKind::Args) else {
        return;
    };
    let open = args.children().find(|c| c.kind() == SyntaxKind::LeftParen);
    let close = args.children().find(|c| c.kind() == SyntaxKind::RightParen);
    let (Some(open), Some(close)) = (open, close) else {
        // Only trailing content blocks: the parentheses go first.
        if let Some(added) = added {
            edits.insert(args.range().start, eco_format!("({added})"));
        }
        return;
    };
    let is_moved = |item: &LinkedNode<'_>| moved.iter().any(|m| m.range() == item.range());
    let inside: Vec<LinkedNode<'_>> = args
        .children()
        .filter(|c| {
            c.range().start >= open.range().end
                && c.range().end <= close.range().start
                && !is_trivia(c.kind())
        })
        .collect();
    let kept: Vec<&LinkedNode<'_>> = inside.iter().filter(|i| !is_moved(i)).collect();
    // A comment between the arguments is not the override's: where each
    // moved argument has lines of its own, those lines go and the
    // comments stay.
    let has_comment = args
        .children()
        .any(|c| matches!(c.kind(), SyntaxKind::LineComment | SyntaxKind::BlockComment));
    let own: Option<Vec<std::ops::Range<usize>>> = has_comment
        .then(|| {
            inside
                .iter()
                .filter(|i| is_moved(i))
                .map(|i| {
                    let last = inside.last().is_some_and(|l| l.range() == i.range());
                    own_lines(text, i.range(), last)
                })
                .collect()
        })
        .flatten();
    if let Some(ranges) = own {
        for range in ranges {
            edits.delete(range);
        }
        if let Some(added) = added {
            match kept.last() {
                None => edits.insert(open.range().end, eco_format!("{added}, ")),
                Some(last) => {
                    let end = last.range().end;
                    match text[end..close.range().start].trim_start().starts_with(',') {
                        true => {
                            let comma = end + text[end..].find(',').map_or(0, |i| i + 1);
                            edits.insert(comma, eco_format!(" {added},"));
                        }
                        false => edits.insert(end, eco_format!(", {added}")),
                    }
                }
            }
        }
        return;
    }
    if kept.is_empty() {
        let has_block = args.range().end > close.range().end;
        match added {
            Some(added) => edits.replace(open.range().end..close.range().start, added),
            None if has_block => edits.delete(open.range().start..close.range().end),
            None => edits.delete(open.range().end..close.range().start),
        }
        return;
    }
    // Each moved argument goes with what separates it from the next one,
    // or, after the last one kept, from the previous one.
    let last_kept = kept.last().map(|k| k.range().end).unwrap_or(0);
    // The comments between the arguments, which stay.
    let comments: Vec<LinkedNode<'_>> = args
        .children()
        .filter(|c| matches!(c.kind(), SyntaxKind::LineComment | SyntaxKind::BlockComment))
        .collect();
    for (i, item) in inside.iter().enumerate() {
        if !is_moved(item) {
            continue;
        }
        let range = if item.range().start > last_kept {
            // After the last one kept: from the end of the argument before,
            // or of the last comment before it, past the end of its line.
            let mut start = inside[i - 1].range().end;
            if let Some(comment) = comments
                .iter()
                .rfind(|c| c.range().start >= start && c.range().end <= item.range().start)
            {
                start = comment.range().end;
                if comment.kind() == SyntaxKind::LineComment {
                    start += text[start..].find('\n').map_or(0, |i| i + 1);
                }
            }
            start..item.range().end
        } else {
            // Up to the next argument, or to the first comment before it.
            let next = inside
                .get(i + 1)
                .map_or(item.range().end, |n| n.range().start);
            let end = comments
                .iter()
                .find(|c| c.range().start >= item.range().end && c.range().end <= next)
                .map_or(next, |c| c.range().start);
            item.range().start..end
        };
        edits.delete(range);
    }
    if let Some(added) = added {
        // A trailing comma after the last argument stays after the one
        // added; when moved arguments follow the last one kept, what is
        // after it is deleted, so the argument goes right after it.
        let moved_after = inside
            .last()
            .is_some_and(|last| last.range().end > last_kept);
        let trailing_comma =
            !moved_after && text[last_kept..close.range().start].trim().starts_with(',');
        let at = if trailing_comma {
            last_kept + text[last_kept..].find(',').map_or(0, |i| i + 1)
        } else {
            last_kept
        };
        let text = if trailing_comma {
            eco_format!(" {added},")
        } else {
            eco_format!(", {added}")
        };
        edits.insert(at, text);
    }
}

/// The lines of an argument that holds them alone, with the comma after
/// it, which only the `last` argument may lack: `None` when anything else
/// shares its first or last line.
fn own_lines(
    text: &str,
    range: std::ops::Range<usize>,
    last: bool,
) -> Option<std::ops::Range<usize>> {
    let line_start = text[..range.start].rfind('\n').map_or(0, |i| i + 1);
    if !text[line_start..range.start].trim().is_empty() {
        return None;
    }
    let line_end = range.end + text[range.end..].find('\n')?;
    let tail = text[range.end..line_end].trim();
    (tail == "," || (last && tail.is_empty())).then_some(line_start..line_end + 1)
}

fn is_trivia(kind: SyntaxKind) -> bool {
    kind.is_trivia()
        || matches!(
            kind,
            SyntaxKind::Comma | SyntaxKind::LeftParen | SyntaxKind::RightParen
        )
}

/// The byte range of a node with the rest of its lines when they hold
/// nothing else, so that removing it leaves no blank line behind.
fn whole_lines(text: &str, range: std::ops::Range<usize>) -> std::ops::Range<usize> {
    let line_start = text[..range.start].rfind('\n').map_or(0, |i| i + 1);
    let line_end = text[range.end..]
        .find('\n')
        .map_or(text.len(), |i| range.end + i + 1);
    let before = &text[line_start..range.start];
    let after = &text[range.end..line_end];
    // `#rule` is embedded code: its `#` is before the node.
    let before_trimmed = before.trim_end_matches('#');
    if before_trimmed.trim().is_empty() && after.trim().is_empty() {
        line_start..line_end
    } else {
        // With the spaces after it, so what follows on the line (a
        // comment) takes its place.
        let hash = if before.ends_with('#') { 1 } else { 0 };
        let spaces = after.len() - after.trim_start_matches([' ', '\t']).len();
        let end = if after.trim().is_empty() {
            range.end
        } else {
            range.end + spaces
        };
        range.start - hash..end
    }
}

/// The rules to write, in the canonical layout of `folio fmt` (SPEC
/// §12.1): one declaration per line, scoped ones in `@variant` and
/// `@target` blocks, a blank line between rules.
fn write_rules(moved: &Moved, selector: Option<&str>) -> EcoString {
    let mut rules = Vec::new();
    for (scope, selectors, declarations) in &moved.blocks {
        let selectors: Vec<EcoString> = match (selector, selectors.is_empty()) {
            (Some(own), true) => vec![own.into()],
            (Some(own), false) => selectors.iter().map(|s| eco_format!("{own} {s}")).collect(),
            (None, _) => selectors.clone(),
        };
        // The blocks of the scopes, outermost first: `variant markscheme`.
        let scopes: Vec<&str> = scope
            .as_deref()
            .map_or(Vec::new(), |s| s.split(';').collect());
        let indent = |depth: usize| "  ".repeat(depth);
        let depth = scopes.len();
        let mut rule = EcoString::new();
        for (i, scope) in scopes.iter().enumerate() {
            let (kind, names) = scope.split_once(' ').unwrap_or((scope, ""));
            rule.push_str(&eco_format!("{}@{kind} {names} {{\n", indent(i)));
        }
        rule.push_str(&eco_format!(
            "{}{} {{\n",
            indent(depth),
            selectors.join(", ")
        ));
        for decl in declarations {
            rule.push_str(&eco_format!(
                "{}{}: {};\n",
                indent(depth + 1),
                decl.property,
                decl.value
            ));
        }
        rule.push_str(&eco_format!("{}}}\n", indent(depth)));
        for i in (0..depth).rev() {
            rule.push_str(&eco_format!("{}}}\n", indent(i)));
        }
        rules.push(rule);
    }
    rules.join("\n").into()
}

/// What to append to a stylesheet to add rules: a line break if it does
/// not end in one, and a blank line before them if it holds anything;
/// with CRLF line endings when `crlf`.
fn append(sheet: &str, rules: &str, crlf: bool) -> EcoString {
    let mut out = String::new();
    if !sheet.is_empty() && !sheet.ends_with('\n') {
        out.push('\n');
    }
    if !sheet.trim().is_empty() {
        out.push('\n');
    }
    out.push_str(rules);
    if crlf {
        out = out.replace("\r\n", "\n").replace('\n', "\r\n");
    }
    out.into()
}

/// Text with each run of whitespace as one space.
fn squeeze(text: &str) -> EcoString {
    let words: Vec<&str> = text.split_whitespace().collect();
    words.join(" ").into()
}

/// Makes a promotion's edits in the world, and keeps them only if every
/// PDF build lays out the same pages as before and has no error it did not
/// have (SPEC §5.4: promotion does not change the output). Otherwise the
/// world is left as it was. Answers with the new text of each file the
/// promotion changed, for the caller to write.
pub fn apply(
    world: &mut World,
    promotion: &Promotion,
) -> Result<Vec<(EcoString, String)>, PromoteError> {
    try_apply(world, promotion, true)
}

/// Checks a promotion as [`apply`] does, and leaves the world as it was
/// either way: what the quick fix of strict mode checks before it offers
/// a promotion (SPEC §5.5).
pub fn check(world: &mut World, promotion: &Promotion) -> Result<(), PromoteError> {
    try_apply(world, promotion, false).map(|_| ())
}

/// Makes a promotion's edits in the world and checks them ([`apply`]),
/// keeping them only with `keep` and when the check passes.
fn try_apply(
    world: &mut World,
    promotion: &Promotion,
    keep: bool,
) -> Result<Vec<(EcoString, String)>, PromoteError> {
    let builds: Vec<crate::BuildKey> = world
        .versioned_builds()
        .into_iter()
        .filter(|b| b.target == OutputTarget::Pdf)
        .collect();
    let before = outcomes(world, &builds)?;
    let mut old = Vec::new();
    let mut new = Vec::new();
    for (path, edits) in &promotion.files {
        let text = world.source(path).map(|s| {
            let start = crate::diag::Files::text_start(&*world, s.id());
            (s.text().to_owned(), start)
        });
        let changed = edits.apply(text.as_ref().map_or("", |(t, _)| t.as_str()));
        let unreadable = world
            .unreadable_sources()
            .find(|(p, _)| p.as_str() == path.as_str())
            .map(|(_, why)| why.clone());
        if world.set_source(path, &changed).is_err() {
            restore(world, old);
            return Err(PromoteError::NoFile(path.clone()));
        }
        old.push((path.clone(), text, unreadable));
        new.push((path.clone(), changed));
    }
    let after = match outcomes(world, &builds) {
        Ok(after) => after,
        Err(error) => {
            restore(world, old);
            return Err(error);
        }
    };
    // Each build that gained errors, with the messages of those it gained.
    let mut gained_builds = Vec::new();
    let mut gained = Vec::new();
    for (key, (b, a)) in builds.iter().zip(before.iter().zip(&after)) {
        let here = gained_errors(&b.1, &a.1);
        if !here.is_empty() {
            gained_builds.push(build_name(key));
        }
        for message in here {
            if !gained.contains(&message) {
                gained.push(message);
            }
        }
    }
    let differ: Vec<&crate::BuildKey> = builds
        .iter()
        .zip(before.iter().zip(&after))
        .filter(|(_, (b, a))| b.0 != a.0)
        .map(|(key, _)| key)
        .collect();
    if gained.is_empty() && differ.is_empty() {
        if !keep {
            restore(world, old);
        }
        return Ok(new);
    }
    // Why it is refused, worked out before the world is restored: the rules
    // that win over the moved declarations are read from it as it would be.
    let winners = match (&promotion.target, differ.first()) {
        (Some(target), Some(key)) if gained.is_empty() => winners(world, key, target),
        _ => Vec::new(),
    };
    restore(world, old);
    // The label generated for it given twice: the element is made more
    // than once, as content a variable holds can be.
    if let Some(label) = &promotion.label {
        let twice = eco_format!("label `<{label}>` is used twice");
        if gained.contains(&twice) {
            return Err(PromoteError::Repeated);
        }
    }
    if !gained.is_empty() {
        return Err(PromoteError::NewErrors(gained_builds, gained));
    }
    let names: Vec<EcoString> = differ.iter().map(|key| build_name(key)).collect();
    if winners.is_empty()
        && let Some(class) = &promotion.class
        && class_in_use(world, differ[0], class)
    {
        return Err(PromoteError::ClassInUse(class.clone(), names));
    }
    Err(PromoteError::Changed(names, winners))
}

/// Whether an element of a build, as the world is, has the class: one the
/// promotion would give the element, which does not have it yet. Only an
/// explanation: when the query fails, the refusal is the general one.
fn class_in_use(world: &World, key: &crate::BuildKey, class: &str) -> bool {
    let Ok(query) = crate::query::Query::new(world, &format!(".{class}")) else {
        return false;
    };
    crate::query::run(world, key, &query)
        .is_ok_and(|found| found.matches.is_some_and(|m| !m.is_empty()))
}

/// The messages of the errors a build has after a move that it did not
/// have before, by code and message: an error the move only carries from
/// content into a stylesheet, as a value that neither accepts, reads
/// differently there and counts as gained.
fn gained_errors(before: &[Error], after: &[Error]) -> Vec<EcoString> {
    let mut left: Vec<&Error> = before.iter().collect();
    let mut out = Vec::new();
    for error in after {
        match left.iter().position(|e| *e == error) {
            Some(i) => {
                left.swap_remove(i);
            }
            None => out.push(error.1.clone()),
        }
    }
    out
}

/// The text of a file before a promotion's edits, with the bytes before it
/// in its file on disk (a byte order mark), and why the loader could not
/// take the file, if it could not.
type Old = (
    EcoString,
    Option<(String, usize)>,
    Option<folio_core::db::Unreadable>,
);

/// Gives files their old texts back, with the bytes before them, removes
/// those that had none, and records again why the loader could not take
/// one.
fn restore(world: &mut World, old: Vec<Old>) {
    for (path, text, unreadable) in old {
        match text {
            Some((text, start)) => {
                if let Ok(id) = world.set_source(&path, &text) {
                    world.set_text_start(id, start);
                }
            }
            None => {
                world.remove_source(&path);
            }
        }
        if unreadable.is_some() {
            world.set_unreadable(&path, unreadable);
        }
    }
}

/// An error of a build: its code, if it has one, and its message.
type Error = (Option<EcoString>, EcoString);

/// What a build shows: the content hashes of its pages, if it has them,
/// and its errors other than strict mode's, which a move out of content
/// fixes.
type Outcome = (Option<Vec<u64>>, Vec<Error>);

/// What each build shows.
fn outcomes(world: &World, builds: &[crate::BuildKey]) -> Result<Vec<Outcome>, PromoteError> {
    builds
        .iter()
        .map(|key| {
            let pages = crate::pages_versioned(
                world,
                key.target,
                key.variant.as_ref(),
                key.version.as_ref(),
            )
            .map_err(PromoteError::Failed)?;
            let checked = crate::check_versioned(
                world,
                key.target,
                key.variant.as_ref(),
                key.version.as_ref(),
            )
            .map_err(|cancelled| PromoteError::Failed(cancelled.into()))?;
            let errors = checked
                .diagnostics
                .iter()
                .filter(|d| d.is_error() && d.code.as_deref() != Some(crate::STRICT_MODE))
                .map(|d| (d.code.clone(), d.message.clone()))
                .collect();
            Ok((pages.map(|p| p.hashes.iter().copied().collect()), errors))
        })
        .collect()
}

/// A build as `variant/version/target`, with the parts it has.
fn build_name(key: &crate::BuildKey) -> EcoString {
    let mut parts: Vec<&str> = Vec::new();
    if let Some(variant) = &key.variant {
        parts.push(variant.as_str());
    }
    if let Some(version) = &key.version {
        parts.push(version.as_str());
    }
    parts.push(key.target.as_str());
    parts.join("/").into()
}

/// The quick fix of a promotion, as a diagnostic carries it (SPEC §5.5):
/// its edits with the spans of the files they are in. `None` when a file
/// is not in the world.
pub fn fix(world: &World, promotion: &Promotion, title: &str) -> Option<crate::Fix> {
    let mut edits = ecow::EcoVec::new();
    for (path, file_edits) in &promotion.files {
        let id = world.id(path)?;
        for edit in file_edits.iter() {
            edits.push(crate::Edit {
                span: folio_syntax::DiagSpan::from_range(id, edit.range.clone()),
                replacement: edit.text.clone(),
            });
        }
    }
    Some(crate::Fix {
        title: title.into(),
        edits,
    })
}

/// Gives each `strict-mode` diagnostic at a local override in content the
/// quick fix that moves it into an id rule of the overrides sheet, when
/// the project has one whose id rules strict mode allows, and the one that
/// moves it into a rule for the element's class, when it has one. A fix is
/// offered only when `folio promote` would make it: when it leaves every
/// build's output as it was, as [`check_together`] finds for all of them
/// at once. The world is left as it was.
pub fn add_fixes(world: &mut World, diagnostics: &mut [crate::Diagnostic]) {
    let formatting = &world.manifest().formatting;
    if formatting.overrides_sheet.is_none() || !formatting.allow_overrides_sheet.v {
        return;
    }
    let wanted =
        |d: &crate::Diagnostic| d.code.as_deref() == Some(crate::STRICT_MODE) && d.fixes.is_empty();
    if !diagnostics.iter().any(wanted) {
        return;
    }
    // The checks edit sources and take the edits back, which renumbers the
    // spans of what they reparse: the diagnostics point by byte range.
    for diagnostic in diagnostics.iter_mut() {
        as_range(world, &mut diagnostic.span);
        for related in diagnostic.related.make_mut() {
            as_range(world, &mut related.span);
        }
        for fix in diagnostic.fixes.make_mut() {
            for edit in fix.edits.make_mut() {
                as_range(world, &mut edit.span);
            }
        }
    }
    // The labels the fixes generate, which each fix leaves to the others,
    // and the fixes to offer for each override, by file, where the override
    // starts and title: several diagnostics at one override share them.
    let mut reserved: Vec<EcoString> = Vec::new();
    let mut candidates: Vec<Candidate> = Vec::new();
    // The overrides and titles whose fix cannot be written.
    let mut failed: Vec<(EcoString, usize, String)> = Vec::new();
    // For each wanted diagnostic, the candidates it offers.
    let mut wants: Vec<(usize, Vec<usize>)> = Vec::new();
    for (index, diagnostic) in diagnostics.iter().enumerate() {
        if !wanted(diagnostic) {
            continue;
        }
        let Some(location) = crate::diag::locate(world, diagnostic.span) else {
            continue;
        };
        let (path, byte) = (location.path, location.bytes.start);
        let Some(start) = world.source(&path).and_then(|source| {
            innermost(world, &LinkedNode::new(source.root()), byte).map(|f| f.node().range().start)
        }) else {
            continue;
        };
        let mut offered = Vec::new();
        let mut offer = |to: PromoteTo, title: String| {
            let key = (path.clone(), start, title.clone());
            if let Some(i) = candidates.iter().position(|c| c.key == key) {
                offered.push(i);
                return;
            }
            if failed.contains(&key) {
                return;
            }
            let made = promote_at_reserving(world, &path, byte, &to, &reserved)
                .ok()
                // The fix first: it needs every file in the world.
                .and_then(|promotion| Some((fix(world, &promotion, &title)?, promotion)));
            let Some((fix, promotion)) = made else {
                failed.push(key);
                return;
            };
            reserved.extend(promotion.label.clone());
            offered.push(candidates.len());
            candidates.push(Candidate {
                key,
                promotion,
                fix,
            });
        };
        offer(
            PromoteTo::Id,
            "Move to an id rule in the overrides sheet".into(),
        );
        // And to a rule for the element's class, when it has one.
        if let Some(class) = class_at(world, &path, byte) {
            offer(
                PromoteTo::Class {
                    name: class.clone(),
                    sheet: None,
                },
                format!("Move to a rule for class `{class}`"),
            );
        }
        wants.push((index, offered));
    }
    // Only the fixes that leave every build as it was are offered, as
    // `folio promote` would make them; checked together (D-639-1).
    let passed = check_together(
        world,
        &candidates.iter().map(|c| &c.promotion).collect::<Vec<_>>(),
    )
    .passed;
    for (index, offered) in wants {
        for i in offered {
            if passed[i] {
                diagnostics[index].fixes.push(candidates[i].fix.clone());
            }
        }
    }
}

/// A fix that [`add_fixes`] may offer: the override it is for, by file,
/// where the override starts and title; its promotion, and the fix.
struct Candidate {
    key: (EcoString, usize, String),
    promotion: Promotion,
    fix: crate::Fix,
}

/// Which of several promotions leave every PDF build as it was, as
/// [`check`] says of each, at the cost of few build passes rather than one
/// for each: those whose edits do not overlap are made together and
/// checked against one "before", and only a group that fails, or that takes
/// an error away and so may hide one, is split in halves and checked again,
/// down to the promotions that fail alone. It takes promotions that pass
/// together to pass apart, as moves of different elements' overrides do.
/// The world is left as it was.
pub fn check_together(world: &mut World, promotions: &[&Promotion]) -> GroupCheck {
    let mut checked = GroupCheck {
        passed: vec![false; promotions.len()],
        passes: 0,
    };
    if promotions.is_empty() {
        return checked;
    }
    let builds: Vec<crate::BuildKey> = world
        .versioned_builds()
        .into_iter()
        .filter(|b| b.target == OutputTarget::Pdf)
        .collect();
    let Ok(before) = outcomes(world, &builds) else {
        return checked;
    };
    // Groups of promotions whose edits can be made together: an id rule
    // and a class rule for one element edit the same call.
    let mut groups: Vec<(Vec<usize>, FileEdits)> = Vec::new();
    for (i, promotion) in promotions.iter().enumerate() {
        match groups
            .iter_mut()
            .find(|(_, files)| fits(files, &promotion.files))
        {
            Some((members, files)) => {
                members.push(i);
                merge(files, &promotion.files);
            }
            None => groups.push((vec![i], promotion.files.clone())),
        }
    }
    let mut queue: Vec<Vec<usize>> = groups.into_iter().map(|(m, _)| m).collect();
    while let Some(members) = queue.pop() {
        let mut files: Vec<(EcoString, Edits)> = Vec::new();
        for &i in &members {
            merge(&mut files, &promotions[i].files);
        }
        checked.passes += 1;
        match unchanged(world, &files, &builds, &before) {
            // A group that took an error away may hide one that a member
            // gives: its members are checked apart.
            Some((true, true)) if members.len() > 1 => {
                let (a, b) = members.split_at(members.len() / 2);
                queue.push(b.to_vec());
                queue.push(a.to_vec());
            }
            Some((true, _)) => {
                for i in members {
                    checked.passed[i] = true;
                }
            }
            Some((false, _)) if members.len() > 1 => {
                let (a, b) = members.split_at(members.len() / 2);
                queue.push(b.to_vec());
                queue.push(a.to_vec());
            }
            // It fails alone, or the check could not run.
            _ => {}
        }
    }
    checked
}

/// Edits by project path.
type FileEdits = Vec<(EcoString, Edits)>;

/// What [`check_together`] found.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct GroupCheck {
    /// Whether each promotion leaves every build as it was.
    pub passed: Vec<bool>,
    /// How many times it laid out the builds with edits made: once for each
    /// group of promotions that could be made together, and again for each
    /// half of a group that failed.
    pub passes: usize,
}

/// Whether edits can be made with others: they overlap none of them.
fn fits(files: &[(EcoString, Edits)], new: &[(EcoString, Edits)]) -> bool {
    new.iter().all(|(path, edits)| {
        let Some((_, made)) = files.iter().find(|(p, _)| p == path) else {
            return true;
        };
        edits.iter().all(|e| {
            made.iter().all(|m| {
                // Touching is allowed; an insertion inside a replacement is
                // not.
                !(e.range.start < m.range.end && m.range.start < e.range.end)
                    && !(e.range.is_empty()
                        && m.range.start < e.range.start
                        && e.range.start < m.range.end)
                    && !(m.range.is_empty()
                        && e.range.start < m.range.start
                        && m.range.start < e.range.end)
            })
        })
    })
}

/// Adds edits to those made, which they fit ([`fits`]).
fn merge(files: &mut Vec<(EcoString, Edits)>, new: &[(EcoString, Edits)]) {
    for (path, edits) in new {
        let index = match files.iter().position(|(p, _)| p == path) {
            Some(index) => index,
            None => {
                files.push((path.clone(), Edits::new()));
                files.len() - 1
            }
        };
        for edit in edits.iter() {
            files[index]
                .1
                .replace(edit.range.clone(), edit.text.clone());
        }
    }
}

/// Whether edits leave every build as `before` shows it, the same pages and
/// no error gained, and whether they take an error away. The world is left
/// as it was; `None` when the edits cannot be made or the builds cannot be
/// checked.
fn unchanged(
    world: &mut World,
    files: &[(EcoString, Edits)],
    builds: &[crate::BuildKey],
    before: &[Outcome],
) -> Option<(bool, bool)> {
    let mut old = Vec::new();
    let mut made = true;
    for (path, edits) in files {
        let text = world.source(path).map(|s| {
            let start = crate::diag::Files::text_start(&*world, s.id());
            (s.text().to_owned(), start)
        });
        let changed = edits.apply(text.as_ref().map_or("", |(t, _)| t.as_str()));
        let unreadable = world
            .unreadable_sources()
            .find(|(p, _)| p.as_str() == path.as_str())
            .map(|(_, why)| why.clone());
        if world.set_source(path, &changed).is_err() {
            made = false;
            break;
        }
        old.push((path.clone(), text, unreadable));
    }
    let after = made.then(|| outcomes(world, builds).ok()).flatten();
    restore(world, old);
    let after = after?;
    let same = before
        .iter()
        .zip(&after)
        .all(|(b, a)| b.0 == a.0 && gained_errors(&b.1, &a.1).is_empty());
    let fewer = before
        .iter()
        .zip(&after)
        .any(|(b, a)| !gained_errors(&a.1, &b.1).is_empty());
    Some((same, fewer))
}

/// A span as the byte range it points to now, which stays valid after an
/// edit that is taken back.
fn as_range(world: &World, span: &mut folio_syntax::DiagSpan) {
    if let folio_syntax::DiagSpanKind::Number { .. } = span.get()
        && let Some(at) = crate::diag::locate(world, *span)
    {
        *span = folio_syntax::DiagSpan::from_range(at.id, at.bytes);
    }
}

/// The rules of a build that would win over a moved declaration: for each
/// property, the rule of the highest priority, other than the one written,
/// that declares it and whose subject the element can be (its name,
/// classes and label), as `property (path:line)`.
fn winners(world: &World, key: &crate::BuildKey, target: &RuleTarget) -> Vec<EcoString> {
    let db = world.db();
    let build = folio_core::db::Build::versioned(
        db,
        world.project(),
        key.target,
        key.variant.clone(),
        key.version.clone(),
    );
    let cascade = folio_core::style::cascade(db, build);
    let written = world.id(&target.sheet.0);
    let mut out = Vec::new();
    for property in &target.properties {
        let Some(name) = QualifiedName::new(property) else {
            continue;
        };
        let Some(prop) = cascade.properties.find(&name) else {
            continue;
        };
        let winner =
            cascade.rules.iter().rev().find(|rule| {
                let subject = rule.selector.subject();
                let fits = subject.name.as_ref().is_none_or(|n| {
                matches!(n, folio_core::style::NodeName::Element(e) if *e == target.element)
            }) && subject.label.as_ref().is_none_or(|l| target.label.as_ref() == Some(l))
                && subject.classes.iter().all(|c| target.classes.contains(c));
                let ours = crate::diag::locate(world, rule.span.into())
                    .is_some_and(|at| Some(at.id) == written && at.bytes.start >= target.sheet.1);
                fits && !ours && rule.declarations.iter().any(|d| d.prop == prop)
            });
        if let Some(rule) = winner
            && let Some(at) = crate::diag::locate(world, rule.span.into())
        {
            out.push(eco_format!("`{property}` ({}:{})", at.path, at.start.line));
        }
    }
    out
}
