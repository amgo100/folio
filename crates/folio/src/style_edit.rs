//! Editing styles from an editor's panels (SPEC §5.4, §5.5, §12.4, #152):
//! the style panel's rule edits, formatting one element as the project's
//! mode allows, promotion of a local override, and the master editor.
//!
//! Every function answers with the change to make, which it does not make:
//! for each file, one replacement of a byte range of the world's text
//! ([`StyleChange`]), the smallest that turns the text into the edited
//! one, so an editor makes it as one `edit_source` operation, an undo step
//! of the file's buffer. Edits keep everything around them, comments and
//! layout included: a value is replaced where it is written, a declaration
//! goes after the last one of its block at its indentation (inside the
//! braces of a one-line rule), and a new rule goes at the end of the
//! stylesheet in the canonical layout of `folio fmt` (§12.1), so a
//! formatted sheet stays formatted.
//!
//! - [`stylesheets`] and [`rules`]: the project's stylesheets and the rules
//!   of one, with their declarations.
//! - [`set_declaration`]: sets or removes a property's declaration in a
//!   rule, an existing one or one to add ([`RuleRef`]).
//! - [`element_style`]: for an element of a build, the project's rules
//!   that style it, the new rules a panel can offer for it, and how the
//!   project lets an editor format it alone ([`ElementFormatting`], the
//!   table of §5.5).
//! - [`format_element`]: formats one element as its file's mode says: a
//!   tracked local override in local mode, an id rule in the overrides
//!   sheet in strict mode, and nothing in strict mode without one, where
//!   only class and element rules change a look, so strict mode never
//!   writes formatting into content.
//! - [`promote()`]: moves a local override into an id or class rule as
//!   `folio promote` does, checked to leave every PDF build's pages as
//!   they were.
//! - [`masters`] and [`set_master_property`]: the page masters (`page`,
//!   `page:first`, `page.landscape`, their headers and footers), slide
//!   masters with their placeholders, and slide layouts, and their
//!   properties written to the stylesheet.

use std::fmt::{self, Display, Formatter};
use std::ops::Range;

use ecow::{EcoString, eco_format};
use folio_component::{LAYOUT_HINTS, QualifiedName, Target};
use folio_core::package::own_styles;
use folio_core::project::FormattingMode;
use folio_core::style::Origin;
use folio_syntax::ast::{self, AstNode};
use folio_syntax::fmt::Edits;
use folio_syntax::{LinkedNode, SyntaxKind};

use crate::promote::{self, PromoteError, PromoteTo};
use crate::{Failed, Name, World};

/// A replacement of a byte range of a file's text, as the world holds it.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct FileChange {
    /// The file, as a project path.
    pub path: EcoString,
    /// The bytes replaced.
    pub range: Range<usize>,
    /// What replaces them.
    pub text: EcoString,
}

/// What a style edit changes: at most one replacement per file.
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub struct StyleChange {
    /// The replacements, the content file's first where there is one.
    pub files: Vec<FileChange>,
    /// The label generated for an element that had none, which an id rule
    /// names.
    pub label: Option<EcoString>,
}

impl StyleChange {
    /// Whether it changes nothing.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }
}

/// Why a style edit cannot be made. Nothing is changed.
#[derive(Debug, Clone, Eq, PartialEq)]
#[non_exhaustive]
pub enum StyleEditError {
    /// The path is not one of the project's stylesheets, or the world has
    /// no source there.
    NoSheet(EcoString),
    /// No rule starts at that byte of the stylesheet.
    NoRule(usize),
    /// No property has the name.
    UnknownProperty(EcoString),
    /// The value would not read as one: the value.
    BadValue(EcoString),
    /// The selector would not read as one: the selector.
    BadSelector(EcoString),
    /// The build styles no element there.
    NoElement,
    /// The element is written as markup, with no call to carry an
    /// override or an `id`: its name.
    Markup(EcoString),
    /// The value cannot be written in content: the value.
    ContentValue(EcoString),
    /// The property cannot be set in content, as a component's qualified
    /// property or an Office export property: its name.
    ContentProperty(EcoString),
    /// The element's `override` is computed by the script: its text.
    Script(EcoString),
    /// The call sets the hint for some targets or variants only: the
    /// argument's text.
    ScopedHint(EcoString),
    /// The file is strict and the project has no overrides sheet that may
    /// hold id rules, so only class and element rules change a look
    /// (SPEC §5.5).
    ClassesOnly,
    /// The element is made in a loop or by a function, so the label an id
    /// rule needs would be given to every element it makes.
    Repeated,
    /// No page master, slide master or layout has the name.
    NoMaster(EcoString),
    /// The slide master or layout is a package's: its name and the
    /// package's.
    PackageMaster(EcoString, EcoString),
    /// Promoting the override failed ([`crate::promote`]).
    Promote(PromoteError),
    /// The compilation failed: cancelled, or a panic in a long-lived world.
    Failed(Failed),
}

impl Display for StyleEditError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSheet(path) => write!(f, "`{path}` is not a stylesheet of the project"),
            Self::NoRule(at) => write!(f, "no rule starts at byte {at} of the stylesheet"),
            Self::UnknownProperty(name) => write!(f, "no property is called `{name}`"),
            Self::BadValue(value) => write!(f, "`{value}` is not a value a stylesheet reads"),
            Self::BadSelector(selector) => write!(f, "`{selector}` is not a selector"),
            Self::NoElement => f.write_str("no element is written there"),
            Self::Markup(name) => write!(
                f,
                "this `{name}` is written as markup, which has no call to carry an override: \
                 change its rule, or give it a class"
            ),
            Self::ContentValue(value) => write!(
                f,
                "`{value}` cannot be written in content: change a stylesheet rule instead"
            ),
            Self::ContentProperty(name) => write!(
                f,
                "`{name}` cannot be set in content: change a stylesheet rule instead"
            ),
            Self::Script(text) => write!(
                f,
                "the element's override `{text}` is computed by the script: edit it in the source"
            ),
            Self::ScopedHint(text) => write!(
                f,
                "`{text}` sets it for some builds only: edit it in the source"
            ),
            Self::ClassesOnly => f.write_str(
                "strict mode without an overrides sheet: format elements by creating or \
                 editing classes",
            ),
            Self::Repeated => f.write_str(
                "the element is made in a loop or by a function, so an id rule would style \
                 every element made there: give it a class instead",
            ),
            Self::NoMaster(name) => write!(f, "no master or layout is called `{name}`"),
            Self::PackageMaster(name, package) => write!(
                f,
                "`{name}` is defined by the package `{package}`: to change it, define one of \
                 that name in a stylesheet of the project, which replaces it"
            ),
            Self::Promote(error) => write!(f, "{error}"),
            Self::Failed(failed) => write!(f, "{failed}"),
        }
    }
}

impl std::error::Error for StyleEditError {}

impl From<Failed> for StyleEditError {
    fn from(failed: Failed) -> Self {
        Self::Failed(failed)
    }
}

// ---- Stylesheets and rules ----

/// The project's own stylesheets, as project paths: `project.styles`, then
/// the variants' overlays, then the overrides sheet, each once. An optional
/// stylesheet of a package is the package's (D-2046-1).
pub fn stylesheets(world: &World) -> Vec<EcoString> {
    let manifest = world.manifest();
    let mut out: Vec<EcoString> = Vec::new();
    let mut add = |path: &str| {
        if !out.iter().any(|p| p == path) {
            out.push(path.into());
        }
    };
    for sheet in own_styles(manifest, &manifest.project.styles) {
        add(sheet.as_str());
    }
    for variant in &manifest.variants {
        for sheet in own_styles(manifest, &variant.styles) {
            add(sheet.as_str());
        }
    }
    if let Some(sheet) = &manifest.formatting.overrides_sheet {
        add(sheet.v.as_str());
    }
    out
}

/// What a rule of a stylesheet is.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub enum RuleKind {
    /// A style rule: `heading { .. }`, `page.landscape footer { .. }`.
    Style,
    /// A slide master's own declarations: `slide-master "School" { .. }`.
    SlideMaster,
    /// A placeholder rule in a slide master: `title { .. }`.
    Placeholder {
        /// The slide master's name.
        master: EcoString,
    },
    /// A slide layout: `slide-layout "Title and Content" { .. }`.
    SlideLayout,
}

/// A rule of a stylesheet, with its declarations.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct SheetRule {
    /// The stylesheet.
    pub path: EcoString,
    /// The package whose stylesheet it is, which the project cannot
    /// change; `None` for the project's own.
    pub package: Option<EcoString>,
    /// The bytes of the whole rule. Its start names it ([`RuleRef::At`]).
    pub range: Range<usize>,
    /// What it is.
    pub kind: RuleKind,
    /// Its selectors as written, each run of whitespace one space; a
    /// slide master's, layout's or placeholder's name.
    pub selector: EcoString,
    /// The overlays around it, outermost first: `variant markscheme`,
    /// `target pptx`.
    pub scopes: Vec<EcoString>,
    /// Its declarations, in order.
    pub declarations: Vec<SheetDeclaration>,
}

/// A declaration of a rule.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct SheetDeclaration {
    /// The property as written: `space-before`, `multicol.columns`.
    pub property: EcoString,
    /// The value as written.
    pub value: EcoString,
    /// The bytes of the declaration.
    pub range: Range<usize>,
    /// The bytes of its value.
    pub value_range: Range<usize>,
}

/// The rules of one of the project's stylesheets, in source order, those
/// inside overlays and slide masters included.
pub fn rules(world: &World, path: &str) -> Result<Vec<SheetRule>, StyleEditError> {
    let source = sheet_source(world, path)?;
    let root = LinkedNode::new(source.root());
    let mut out = Vec::new();
    collect_rules(&root, path, &mut Vec::new(), &mut out);
    Ok(out)
}

/// The source of a stylesheet of the project.
fn sheet_source(world: &World, path: &str) -> Result<folio_syntax::Source, StyleEditError> {
    if !path.ends_with(".fsty") || !stylesheets(world).iter().any(|p| p == path) {
        return Err(StyleEditError::NoSheet(path.into()));
    }
    world
        .source(path)
        .ok_or_else(|| StyleEditError::NoSheet(path.into()))
}

fn collect_rules(
    node: &LinkedNode<'_>,
    path: &str,
    scopes: &mut Vec<EcoString>,
    out: &mut Vec<SheetRule>,
) {
    for child in node.children() {
        match child.kind() {
            SyntaxKind::StyleRule => {
                let rule = child.get().cast::<ast::StyleRule<'_>>().expect("a rule");
                out.push(SheetRule {
                    path: path.into(),
                    package: None,
                    range: child.range(),
                    kind: RuleKind::Style,
                    selector: squeeze(&rule.selectors().to_untyped().full_text()),
                    scopes: scopes.clone(),
                    declarations: declarations(&child),
                });
            }
            SyntaxKind::Overlay => {
                let overlay = child.get().cast::<ast::Overlay<'_>>().expect("an overlay");
                let added: Vec<EcoString> = overlay
                    .scopes()
                    .map(|s| scope_text(&s.to_untyped().full_text()))
                    .collect();
                let depth = scopes.len();
                scopes.extend(added);
                if let Some(body) = child
                    .children()
                    .find(|c| c.kind() == SyntaxKind::OverlayBody)
                {
                    collect_rules(&body, path, scopes, out);
                }
                scopes.truncate(depth);
            }
            SyntaxKind::SlideMaster => {
                let master = child
                    .get()
                    .cast::<ast::SlideMaster<'_>>()
                    .expect("a master");
                let name: EcoString = master.name().get().clone();
                let block = child
                    .children()
                    .find(|c| c.kind() == SyntaxKind::MasterBlock);
                out.push(SheetRule {
                    path: path.into(),
                    package: None,
                    range: child.range(),
                    kind: RuleKind::SlideMaster,
                    selector: name.clone(),
                    scopes: scopes.clone(),
                    declarations: block.as_ref().map(declarations).unwrap_or_default(),
                });
                for placeholder in block
                    .iter()
                    .flat_map(|b| b.children())
                    .filter(|c| c.kind() == SyntaxKind::PlaceholderRule)
                {
                    let rule = placeholder
                        .get()
                        .cast::<ast::PlaceholderRule<'_>>()
                        .expect("a placeholder");
                    out.push(SheetRule {
                        path: path.into(),
                        package: None,
                        range: placeholder.range(),
                        kind: RuleKind::Placeholder {
                            master: name.clone(),
                        },
                        selector: rule.name().get().clone(),
                        scopes: scopes.clone(),
                        declarations: declarations(&placeholder),
                    });
                }
            }
            SyntaxKind::SlideLayout => {
                let layout = child
                    .get()
                    .cast::<ast::SlideLayout<'_>>()
                    .expect("a layout");
                out.push(SheetRule {
                    path: path.into(),
                    package: None,
                    range: child.range(),
                    kind: RuleKind::SlideLayout,
                    selector: layout.name().get().clone(),
                    scopes: scopes.clone(),
                    declarations: declarations(&child),
                });
            }
            _ => {}
        }
    }
}

/// The declarations directly in a rule's block (or a master's block), or
/// in the node itself.
fn declarations(node: &LinkedNode<'_>) -> Vec<SheetDeclaration> {
    let block = node
        .children()
        .find(|c| matches!(c.kind(), SyntaxKind::RuleBlock | SyntaxKind::MasterBlock))
        .unwrap_or_else(|| node.clone());
    block
        .children()
        .filter(|c| matches!(c.kind(), SyntaxKind::Declaration | SyntaxKind::TokenDecl))
        .map(|decl| {
            // A token set for the subtree, `$mode: $mode-solo;`, is listed
            // by its name as written (SPEC §5.1, D-1636-1).
            let property: EcoString = if decl.kind() == SyntaxKind::TokenDecl {
                decl.children()
                    .find(|c| c.kind() == SyntaxKind::TokenName)
                    .map(|name| name.get().full_text())
                    .unwrap_or_default()
            } else {
                let typed = decl
                    .get()
                    .cast::<ast::Declaration<'_>>()
                    .expect("a declaration");
                match typed.namespace() {
                    Some(ns) => eco_format!("{}.{}", ns.get(), typed.property().get()),
                    None => typed.property().get().clone(),
                }
            };
            let value_range = value_range(&decl);
            let text = decl.get().full_text();
            let start = decl.range().start;
            let value = text
                .get(value_range.start - start..value_range.end - start)
                .unwrap_or_default()
                .into();
            SheetDeclaration {
                property,
                value,
                range: decl.range(),
                value_range,
            }
        })
        .collect()
}

/// The bytes of a declaration's value: from the first piece after its
/// colon to the last before its semicolon.
fn value_range(decl: &LinkedNode<'_>) -> Range<usize> {
    let children: Vec<LinkedNode<'_>> = decl.children().collect();
    let colon = children.iter().position(|c| c.kind() == SyntaxKind::Colon);
    let after = colon.map_or(children.len(), |i| i + 1);
    let pieces: Vec<&LinkedNode<'_>> = children[after..]
        .iter()
        .filter(|c| !c.kind().is_trivia() && c.kind() != SyntaxKind::Semicolon)
        .collect();
    match (pieces.first(), pieces.last()) {
        (Some(first), Some(last)) => first.range().start..last.range().end,
        _ => {
            let at = children
                .get(after.saturating_sub(1))
                .map_or(decl.range().end, |c| c.range().end);
            at..at
        }
    }
}

/// An overlay scope as `write_rule` writes it: `variant markscheme`.
fn scope_text(text: &str) -> EcoString {
    squeeze(text.trim().trim_start_matches('@'))
}

/// Text with each run of whitespace as one space.
fn squeeze(text: &str) -> EcoString {
    let words: Vec<&str> = text.split_whitespace().collect();
    words.join(" ").into()
}

// ---- Setting declarations ----

/// The rule a declaration goes in.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub enum RuleRef {
    /// The rule that starts at a byte of a stylesheet ([`SheetRule::range`]).
    At {
        /// The stylesheet.
        path: EcoString,
        /// The rule's first byte.
        start: usize,
    },
    /// A style rule for a selector, inside overlays: the last such rule of
    /// the stylesheet, or a new one at its end.
    New {
        /// The stylesheet.
        path: EcoString,
        /// The selector: `heading`, `figure.wide`, `#{fig:ball}`.
        selector: EcoString,
        /// The overlays, outermost first: `variant markscheme`.
        scopes: Vec<EcoString>,
    },
}

/// Sets the declaration of `property` in a rule to `value`, written as a
/// stylesheet writes it (`12pt`, `$accent`, `A4 landscape`), or removes
/// every declaration of it with `None`. Where the rule declares the
/// property more than once, the last declaration, which wins, takes the
/// value. A property must be one the project's builds know (or an Office
/// export property); the value must read as a value, which the builds then
/// check as they check any declaration.
pub fn set_declaration(
    world: &World,
    rule: &RuleRef,
    property: &str,
    value: Option<&str>,
) -> Result<StyleChange, StyleEditError> {
    let (path, text, edits) = declaration_edits(world, rule, property, value)?;
    Ok(StyleChange {
        files: changed(&path, &text, &edits).into_iter().collect(),
        label: None,
    })
}

/// The edits of [`set_declaration`], on the stylesheet's text.
fn declaration_edits(
    world: &World,
    rule: &RuleRef,
    property: &str,
    value: Option<&str>,
) -> Result<(EcoString, String, Edits), StyleEditError> {
    let path = match rule {
        RuleRef::At { path, .. } | RuleRef::New { path, .. } => path.clone(),
    };
    let source = sheet_source(world, &path)?;
    let text = source.text().to_owned();
    let all = rules(world, &path)?;
    let existing = match rule {
        RuleRef::At { start, .. } => Some(
            all.iter()
                .find(|r| r.range.start == *start)
                .ok_or(StyleEditError::NoRule(*start))?,
        ),
        RuleRef::New {
            selector, scopes, ..
        } => {
            check_selector(selector)?;
            let selector = squeeze(selector);
            let scopes: Vec<EcoString> = scopes.iter().map(|s| squeeze(s)).collect();
            all.iter()
                .rev()
                .find(|r| r.kind == RuleKind::Style && r.selector == selector && r.scopes == scopes)
        }
    };
    // A declaration is taken away whatever its property: one no build
    // knows any more, such as a misspelt one, included.
    // A token set for the rule's subtree, `$mode`, is checked by the
    // build as any other use of a token is (D-1636-1); a master's block,
    // which cannot set one, is refused by the parse below.
    let token = property.strip_prefix('$').is_some_and(is_token_name);
    if value.is_some()
        && !token
        && existing.is_none_or(|r| !matches!(r.kind, RuleKind::SlideLayout))
    {
        check_property(world, property)?;
    }
    let mut edits = Edits::new();
    match (existing, value) {
        (Some(rule), Some(value)) => {
            let value = check_value(value)?;
            let decls: Vec<&SheetDeclaration> = rule
                .declarations
                .iter()
                .filter(|d| d.property == property)
                .collect();
            match decls.last() {
                // Written by its new name where it had an old one (#1559).
                Some(decl) if decl.property != property => edits.replace(
                    decl.range.start..decl.value_range.end,
                    eco_format!("{property}: {value}"),
                ),
                Some(decl) => edits.replace(decl.value_range.clone(), value),
                None => insert_declaration(&mut edits, &text, rule, property, &value),
            }
        }
        (Some(rule), None) => {
            for decl in rule.declarations.iter().filter(|d| d.property == property) {
                edits.delete(declaration_extent(&text, decl));
            }
        }
        (None, Some(value)) => {
            let RuleRef::New {
                selector, scopes, ..
            } = rule
            else {
                unreachable!("an existing rule is found or refused");
            };
            let value = check_value(value)?;
            let body = eco_format!("{property}: {value};");
            let new = write_rule(selector.trim(), scopes, &[body]);
            edits.insert(text.len(), append(&text, &new));
        }
        (None, None) => {}
    }
    check_parses(&path, &text, &edits)?;
    Ok((path, text, edits))
}

/// Whether a name after `$` reads as a token's name.
fn is_token_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_alphabetic() || c == '_')
        && chars.all(|c| c.is_alphanumeric() || c == '_' || c == '-')
}

/// Refuses a property that no build knows.
fn check_property(world: &World, property: &str) -> Result<(), StyleEditError> {
    let registry = promote::registry(world);
    let known = promote::property(&registry, property).is_some()
        || folio_core::style::Properties::is_office(property);
    if known {
        Ok(())
    } else {
        Err(StyleEditError::UnknownProperty(property.into()))
    }
}

/// A value trimmed, refused unless it reads as the whole value of one
/// declaration: a `;` or a brace outside a string would end it, and a
/// comment would hide the rest. What strings hold is kept as written.
fn check_value(value: &str) -> Result<EcoString, StyleEditError> {
    let trimmed = value.trim();
    let bad = || StyleEditError::BadValue(value.into());
    if trimmed.is_empty() {
        return Err(bad());
    }
    let probe = format!("x {{ p: {trimmed}; }}\n");
    let root = folio_syntax::parse_stylesheet(&probe);
    if !root.errors_and_warnings().0.is_empty() {
        return Err(bad());
    }
    let whole = root.cast::<ast::Stylesheet<'_>>().is_some_and(|sheet| {
        let items: Vec<ast::StyleItem<'_>> = sheet.items().collect();
        let [ast::StyleItem::Rule(rule)] = items.as_slice() else {
            return false;
        };
        let decls: Vec<ast::Declaration<'_>> = rule.declarations().collect();
        let [decl] = decls.as_slice() else {
            return false;
        };
        let pieces: Vec<EcoString> = decl
            .to_untyped()
            .children()
            .skip_while(|c| c.kind() != SyntaxKind::Colon)
            .skip(1)
            .filter(|c| c.kind() != SyntaxKind::Semicolon)
            .map(|c| {
                if c.kind().is_trivia() && !matches!(c.kind(), SyntaxKind::Space) {
                    // A comment inside the value.
                    EcoString::from("\u{0}")
                } else {
                    c.full_text()
                }
            })
            .collect();
        let text: String = pieces.concat();
        text.trim() == trimmed
    });
    if !whole {
        return Err(bad());
    }
    Ok(trimmed.into())
}

/// Refuses a selector that does not read as one selector list.
fn check_selector(selector: &str) -> Result<(), StyleEditError> {
    let trimmed = selector.trim();
    let probe = format!("{trimmed} {{ }}\n");
    let root = folio_syntax::parse_stylesheet(&probe);
    let one_rule = root.errors_and_warnings().0.is_empty()
        && root.cast::<ast::Stylesheet<'_>>().is_some_and(|sheet| {
            let items: Vec<ast::StyleItem<'_>> = sheet.items().collect();
            matches!(items.as_slice(), [ast::StyleItem::Rule(rule)]
                if rule.selectors().to_untyped().full_text().trim() == trimmed)
        });
    if trimmed.is_empty() || trimmed.contains("//") || trimmed.contains("/*") || !one_rule {
        return Err(StyleEditError::BadSelector(selector.into()));
    }
    Ok(())
}

/// The number of syntax errors of a stylesheet's text.
fn errors(text: &str) -> usize {
    folio_syntax::parse_stylesheet(text)
        .errors_and_warnings()
        .0
        .len()
}

/// Refuses edits after which the stylesheet has syntax errors it did not
/// have: a value that does not read as one.
fn check_parses(path: &str, text: &str, edits: &Edits) -> Result<(), StyleEditError> {
    if edits.is_empty() {
        return Ok(());
    }
    let after = edits.apply(text);
    if errors(&after) > errors(text) {
        let value = edits
            .iter()
            .map(|e| e.text.trim())
            .find(|t| !t.is_empty())
            .unwrap_or(path);
        return Err(StyleEditError::BadValue(value.into()));
    }
    Ok(())
}

/// Puts a declaration into a rule's block: after its last declaration, on
/// a line of its own at its indentation where the block spans lines, and
/// inside the braces of a one-line block.
fn insert_declaration(
    edits: &mut Edits,
    text: &str,
    rule: &SheetRule,
    property: &str,
    value: &str,
) {
    let decl = eco_format!("{property}: {value};");
    let (open, close) = braces(text, rule);
    let inner = &text[open + 1..close];
    let multiline = inner.contains('\n');
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    // A slide master's placeholder rules come after its declarations.
    let last = rule.declarations.last();
    match (last, multiline) {
        (Some(last), true) => {
            let end = semicolon_after(edits, text, last);
            let indent = indentation(text, last.range.start);
            edits.insert(end, eco_format!("{newline}{indent}{decl}"));
        }
        (None, true) => {
            // The first declaration of a block that spans lines: at the
            // indentation of what the block holds, or one step in.
            // Before the line break after `{`, a CRLF one whole.
            let line_end = open + 1 + inner.find(['\r', '\n']).unwrap_or(0);
            let indent = first_inner_indent(inner).map_or_else(
                || eco_format!("{}  ", indentation(text, rule.range.start)),
                Into::into,
            );
            edits.insert(line_end, eco_format!("{newline}{indent}{decl}"));
        }
        (Some(last), false) => {
            let end = semicolon_after(edits, text, last);
            edits.insert(end, eco_format!(" {decl}"));
        }
        (None, false) => {
            if inner.trim().is_empty() {
                edits.replace(open + 1..close, eco_format!(" {decl} "));
            } else {
                // A one-line master with placeholders only.
                edits.insert(open + 1, eco_format!(" {decl}"));
            }
        }
    }
}

/// The end of a declaration, with a semicolon added where it has none.
fn semicolon_after(edits: &mut Edits, text: &str, decl: &SheetDeclaration) -> usize {
    let own = &text[decl.range.clone()];
    if own.trim_end().ends_with(';') {
        decl.range.start + own.trim_end().len()
    } else {
        let end = decl.value_range.end;
        edits.insert(end, ";");
        end
    }
}

/// The bytes of a rule's opening and closing braces.
fn braces(text: &str, rule: &SheetRule) -> (usize, usize) {
    let own = &text[rule.range.clone()];
    // The selector holds no brace (`#{fig:a}` does: skip past the
    // selector's id braces by taking the first `{` after the selector).
    let open = match rule.kind {
        RuleKind::Style => {
            let mut depth = 0usize;
            let mut found = None;
            for (i, c) in own.char_indices() {
                match c {
                    '#' if own[i + 1..].starts_with('{') => depth += 1,
                    '{' if depth > 0 => {}
                    '}' if depth > 0 => depth -= 1,
                    '{' => {
                        found = Some(i);
                        break;
                    }
                    _ => {}
                }
            }
            found.unwrap_or(0)
        }
        _ => own.find('{').unwrap_or(0),
    };
    let close = own.rfind('}').unwrap_or(own.len());
    (rule.range.start + open, rule.range.start + close)
}

/// The whitespace a line starts with, up to a byte.
fn indentation(text: &str, at: usize) -> EcoString {
    let start = text[..at].rfind('\n').map_or(0, |i| i + 1);
    text[start..at]
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect::<String>()
        .into()
}

/// The indentation of the first line inside a block that holds anything.
fn first_inner_indent(inner: &str) -> Option<String> {
    inner
        .split('\n')
        .skip(1)
        .find(|line| !line.trim().is_empty() && !line.trim_start().starts_with('}'))
        .map(|line| {
            line.chars()
                .take_while(|c| *c == ' ' || *c == '\t')
                .collect()
        })
}

/// The bytes a declaration's removal takes: its whole line where nothing
/// else stands on it, else the declaration and the spaces before it.
fn declaration_extent(text: &str, decl: &SheetDeclaration) -> Range<usize> {
    let line_start = text[..decl.range.start].rfind('\n').map_or(0, |i| i + 1);
    let line_end = text[decl.range.end..]
        .find('\n')
        .map_or(text.len(), |i| decl.range.end + i + 1);
    let before = &text[line_start..decl.range.start];
    let after = &text[decl.range.end..line_end];
    if before.trim().is_empty() && after.trim().is_empty() {
        line_start..line_end
    } else {
        let spaces = before.len() - before.trim_end().len();
        decl.range.start - spaces..decl.range.end
    }
}

/// A rule in the canonical layout, inside its overlays.
fn write_rule(selector: &str, scopes: &[EcoString], body: &[EcoString]) -> EcoString {
    let indent = |depth: usize| "  ".repeat(depth);
    let depth = scopes.len();
    let mut rule = EcoString::new();
    for (i, scope) in scopes.iter().enumerate() {
        rule.push_str(&eco_format!("{}@{} {{\n", indent(i), squeeze(scope)));
    }
    rule.push_str(&eco_format!("{}{selector} {{\n", indent(depth)));
    for line in body {
        for piece in line.split('\n') {
            rule.push_str(&eco_format!("{}{piece}\n", indent(depth + 1)));
        }
    }
    rule.push_str(&eco_format!("{}}}\n", indent(depth)));
    for i in (0..depth).rev() {
        rule.push_str(&eco_format!("{}}}\n", indent(i)));
    }
    rule
}

/// A rule appended to a stylesheet: a blank line after what the sheet
/// holds, in its line endings.
fn append(sheet: &str, rule: &str) -> EcoString {
    let mut out = String::new();
    if !sheet.is_empty() && !sheet.ends_with('\n') {
        out.push('\n');
    }
    if !sheet.trim().is_empty() {
        out.push('\n');
    }
    out.push_str(rule);
    if sheet.contains("\r\n") {
        out = out.replace("\r\n", "\n").replace('\n', "\r\n");
    }
    out.into()
}

/// The smallest replacement that makes `edits` on `text`, or none where
/// they change nothing.
fn changed(path: &str, text: &str, edits: &Edits) -> Option<FileChange> {
    if edits.is_empty() {
        return None;
    }
    diff(path, text, &edits.apply(text))
}

/// The smallest replacement that turns `old` into `new`, at character
/// boundaries; none where they are the same.
fn diff(path: &str, old: &str, new: &str) -> Option<FileChange> {
    if old == new {
        return None;
    }
    let (a, b) = (old.as_bytes(), new.as_bytes());
    let mut start = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    while !old.is_char_boundary(start) || !new.is_char_boundary(start) {
        start -= 1;
    }
    let max = (a.len() - start).min(b.len() - start);
    let mut suffix = a
        .iter()
        .rev()
        .zip(b.iter().rev())
        .take(max)
        .take_while(|(x, y)| x == y)
        .count();
    while !old.is_char_boundary(a.len() - suffix) || !new.is_char_boundary(b.len() - suffix) {
        suffix -= 1;
    }
    Some(FileChange {
        path: path.into(),
        range: start..a.len() - suffix,
        text: new[start..b.len() - suffix].into(),
    })
}

// ---- Elements ----

/// How an editor may format one element alone, by its file's mode (SPEC
/// §5.5).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub enum ElementFormatting {
    /// Local mode: a local formatting panel writes tracked overrides on
    /// the element's call.
    Overrides,
    /// Strict mode: formatting one element writes an id rule to the
    /// overrides sheet.
    IdRule {
        /// The overrides sheet.
        sheet: EcoString,
    },
    /// Strict mode without an overrides sheet that may hold id rules: only
    /// class and element rules change a look.
    ClassesOnly,
}

/// How the project lets an editor format an element written in the
/// content file at `path`: its mode, `strict-paths`, and its overrides
/// sheet.
pub fn element_formatting(world: &World, path: &str) -> ElementFormatting {
    let formatting = &world.manifest().formatting;
    let strict = crate::strict_mode(world) == FormattingMode::Strict
        && folio_core::lint::in_strict_paths(&formatting.strict_paths, path);
    if !strict {
        return ElementFormatting::Overrides;
    }
    match &formatting.overrides_sheet {
        Some(sheet) if formatting.allow_overrides_sheet.v => ElementFormatting::IdRule {
            sheet: sheet.v.as_str().into(),
        },
        _ => ElementFormatting::ClassesOnly,
    }
}

/// The styles of an element an editor can change.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct ElementStyle {
    /// The element's name.
    pub name: QualifiedName,
    /// Its label, if it has one.
    pub label: Option<EcoString>,
    /// Its classes, as its call writes them.
    pub classes: Vec<EcoString>,
    /// The bytes of the element in its source.
    pub range: Range<usize>,
    /// Whether it is written as a call, which can carry overrides.
    pub call: bool,
    /// How it can be formatted alone.
    pub formatting: ElementFormatting,
    /// The rules of the project's stylesheets that apply to it, each once,
    /// in the cascade's order, weakest first.
    pub rules: Vec<SheetRule>,
    /// New rules a panel can offer to write for it: for its element, for
    /// each of its classes, and for its label in the overrides sheet where
    /// the project allows id rules.
    pub suggestions: Vec<RuleRef>,
}

/// The styles of the element of a build written innermost around bytes
/// `range` of the content file at `path`, as the inspector finds it.
/// `None` where the build styles no element there.
pub fn element_style(
    world: &World,
    target: Target,
    variant: Option<&Name>,
    path: &str,
    range: Range<usize>,
) -> Result<Option<ElementStyle>, StyleEditError> {
    let Some(element) = element_written(world, target, variant, path, range)? else {
        return Ok(None);
    };
    let inspection = crate::inspect::inspect(world, target, variant, path, element.range.clone())?;
    let (classes, call) = inspection
        .as_ref()
        .map_or((Vec::new(), false), |i| (i.classes.clone(), i.call));
    let explanation = crate::explain::explain(world, target, variant, element.location)?;
    let sheets = stylesheets(world);
    let mut found: Vec<SheetRule> = Vec::new();
    if let Some(explanation) = &explanation {
        let snapshot = world.snapshot();
        let mut decls: Vec<&crate::explain::Declaration> = Vec::new();
        for entry in &explanation.entries {
            // The weakest first, the winner last.
            decls.extend(entry.overridden.iter().rev());
            decls.extend(entry.declaration.iter());
        }
        let mut cache: Vec<(EcoString, Vec<SheetRule>)> = Vec::new();
        let mut ranked = Vec::new();
        for decl in decls {
            if !matches!(
                decl.origin,
                Origin::Project | Origin::Variant | Origin::Target | Origin::Overrides
            ) {
                continue;
            }
            let Some(at) = crate::diag::locate(&snapshot, decl.span.into()) else {
                continue;
            };
            if !sheets.iter().any(|s| s.as_str() == at.path.as_str()) {
                continue;
            }
            let path: EcoString = at.path.as_str().into();
            if !cache.iter().any(|(p, _)| *p == path) {
                cache.push((path.clone(), rules(world, &path).unwrap_or_default()));
            }
            let (_, sheet_rules) = cache.iter().find(|(p, _)| *p == path).expect("cached");
            // The innermost rule around the declaration.
            let Some(rule) = sheet_rules
                .iter()
                .filter(|r| r.range.start <= at.bytes.start && at.bytes.end <= r.range.end)
                .min_by_key(|r| r.range.len())
            else {
                continue;
            };
            if ranked.iter().any(|(_, r)| r == rule) {
                continue;
            }
            // The cascade's order: origin, specificity, then source order,
            // sheets in the order the project lists them.
            let rank = (
                origin_rank(decl.origin),
                decl.specificity.map_or((0, 0, 0), |s| (s.0, s.1, s.2)),
                sheets.iter().position(|s| *s == rule.path),
                rule.range.start,
            );
            ranked.push((rank, rule.clone()));
        }
        ranked.sort_by_key(|(rank, _)| *rank);
        found = ranked.into_iter().map(|(_, rule)| rule).collect();
    }
    let formatting = element_formatting(world, path);
    let name = element.name.to_string();
    let mut suggestions = Vec::new();
    if let Some(first) = own_styles(world.manifest(), &world.manifest().project.styles).next() {
        let sheet: EcoString = first.as_str().into();
        suggestions.push(RuleRef::New {
            path: sheet.clone(),
            selector: name.as_str().into(),
            scopes: Vec::new(),
        });
        for class in &classes {
            suggestions.push(RuleRef::New {
                path: sheet.clone(),
                selector: eco_format!("{name}.{class}"),
                scopes: Vec::new(),
            });
        }
    }
    let overrides = &world.manifest().formatting;
    if let (Some(label), Some(sheet)) = (&element.label, &overrides.overrides_sheet)
        && (overrides.allow_overrides_sheet.v
            || crate::strict_mode(world) != FormattingMode::Strict)
    {
        suggestions.push(RuleRef::New {
            path: sheet.v.as_str().into(),
            selector: eco_format!("#{{{label}}}"),
            scopes: Vec::new(),
        });
    }
    Ok(Some(ElementStyle {
        name: element.name.clone(),
        label: element.label.clone(),
        classes,
        range: element.range.clone(),
        call,
        formatting,
        rules: found,
        suggestions,
    }))
}

/// The element the inspector finds around bytes of a source, or, where
/// that element's first child is written in the same place, as a section
/// is by the heading that starts it, that child: the element a style
/// panel styles, since a section draws nothing of its own.
fn element_written(
    world: &World,
    target: Target,
    variant: Option<&Name>,
    path: &str,
    range: Range<usize>,
) -> Result<Option<crate::explain::ElementAt>, Failed> {
    use folio_core::style::{NodeName, StyledNode};
    let Some((mut element, _)) =
        crate::inspect::element_around(world, target, variant, path, range)?
    else {
        return Ok(None);
    };
    let Some(styled) = crate::styles(world, target, variant)? else {
        return Ok(Some(element));
    };
    fn find(node: &StyledNode, location: crate::locate::Location) -> Option<&StyledNode> {
        if node.location == location && matches!(node.name, NodeName::Element(_)) {
            return Some(node);
        }
        node.children.iter().find_map(|c| find(c, location))
    }
    let mut node = find(&styled.root, element.location);
    while let Some(here) = node {
        let child = here
            .children
            .iter()
            .find(|c| matches!(c.name, NodeName::Element(_)));
        match child {
            Some(child) if child.span == here.span => {
                if let NodeName::Element(name) = &child.name {
                    element.name = name.clone();
                }
                element.location = child.location;
                node = Some(child);
            }
            _ => break,
        }
    }
    if let Some(doc) = crate::document(world, variant)?.as_ref() {
        element.label = crate::explain::label_of(&doc.root, element.location);
    }
    Ok(Some(element))
}

/// The cascade's order of the stylesheet origins, weakest first.
fn origin_rank(origin: Origin) -> usize {
    match origin {
        Origin::Project => 1,
        Origin::Variant => 2,
        Origin::Target => 3,
        Origin::Overrides => 4,
        _ => 0,
    }
}

/// Formats the element of a build written innermost around bytes `range`
/// of the content file at `path` alone, as its file's mode says (SPEC
/// §5.5), setting `property` to `value`, written as a stylesheet writes it,
/// or taking the element's own declaration of it away with `None`:
///
/// - In local mode, the element's call gets a tracked local override
///   (§5.4): its `override` gets the property, or a layout hint the call
///   writes takes the value. The value is written as content writes it
///   (`$accent` as `tok.accent`, a keyword as a string, `#d62728` as
///   `rgb("d62728")`).
/// - In strict mode with an overrides sheet that may hold id rules, the
///   element's id rule there gets the declaration, and the element a
///   generated label where it has none (`figure:3`), as `folio promote`
///   gives one. Nothing else of the content changes.
/// - In strict mode without one, it is refused
///   ([`StyleEditError::ClassesOnly`]): change a class or element rule
///   with [`set_declaration`].
pub fn format_element(
    world: &World,
    target: Target,
    variant: Option<&Name>,
    path: &str,
    range: Range<usize>,
    property: &str,
    value: Option<&str>,
) -> Result<StyleChange, StyleEditError> {
    format_with(world, target, variant, path, range, property, value, false)
}

/// Formats an element as [`format_element`] does, but in local mode writes
/// a layout hint (§5.4) as a field of its call, `placement: "top"`, where
/// the property is one and its `override` does not set it already: what a
/// page view's float handles write (SPEC §12.4, "Editing objects").
pub fn format_element_hint(
    world: &World,
    target: Target,
    variant: Option<&Name>,
    path: &str,
    range: Range<usize>,
    property: &str,
    value: Option<&str>,
) -> Result<StyleChange, StyleEditError> {
    format_with(world, target, variant, path, range, property, value, true)
}

#[allow(clippy::too_many_arguments)]
fn format_with(
    world: &World,
    target: Target,
    variant: Option<&Name>,
    path: &str,
    range: Range<usize>,
    property: &str,
    value: Option<&str>,
    hint: bool,
) -> Result<StyleChange, StyleEditError> {
    let Some(element) = element_written(world, target, variant, path, range)? else {
        return Err(StyleEditError::NoElement);
    };
    if value.is_some() {
        check_property(world, property)?;
    }
    let source = world.source(path).ok_or(StyleEditError::NoElement)?;
    let root = LinkedNode::new(source.root());
    let call = find_call(&root, &element.range);
    let mut formatting = element_formatting(world, path);
    // A sizing hint stays the call's own in strict mode too (§5.5), so a
    // resize writes the call's field, which outranks any id rule.
    if hint
        && call.is_some()
        && folio_core::lint::SIZING_HINTS.contains(&property)
        && matches!(
            formatting,
            ElementFormatting::IdRule { .. } | ElementFormatting::ClassesOnly
        )
    {
        formatting = ElementFormatting::Overrides;
    }
    match formatting {
        ElementFormatting::ClassesOnly => Err(StyleEditError::ClassesOnly),
        ElementFormatting::Overrides => {
            let Some(call) = call else {
                return Err(StyleEditError::Markup(element.name.to_string().into()));
            };
            if property.contains('.') || folio_core::style::Properties::is_office(property) {
                return Err(StyleEditError::ContentProperty(property.into()));
            }
            let value = value.map(content_value).transpose()?;
            let new = override_text(
                world,
                path,
                &source,
                &call,
                property,
                value.as_deref(),
                hint,
            )?;
            let errors = |text: &str| folio_syntax::parse(text).errors_and_warnings().0.len();
            if errors(&new) > errors(source.text()) {
                return Err(StyleEditError::ContentValue(value.unwrap_or_default()));
            }
            Ok(StyleChange {
                files: diff(path, source.text(), &new).into_iter().collect(),
                label: None,
            })
        }
        ElementFormatting::IdRule { sheet } => {
            // The element's label, or one to give it.
            let mut content = source.text().to_owned();
            let mut generated = None;
            let label = match (&element.label, &call) {
                (Some(label), _) => label.clone(),
                (None, None) => {
                    return Err(StyleEditError::Markup(element.name.to_string().into()));
                }
                (None, Some(call)) => {
                    if let Some(label) = promote::label_written(world, call) {
                        label
                    } else {
                        if promote::is_repeated(call) {
                            return Err(StyleEditError::Repeated);
                        }
                        if value.is_none() {
                            // Nothing to take away from an element without a label.
                            return Ok(StyleChange::default());
                        }
                        let mut edits = Edits::new();
                        let (label, _, arg) = promote::label_of(world, call, &mut edits, &[]);
                        content = edits.apply(&content);
                        if arg.is_some() {
                            content = with_field(
                                world,
                                path,
                                &source,
                                call,
                                "id",
                                &eco_format!("<{label}>"),
                            )?;
                        }
                        generated = Some(label.clone());
                        label
                    }
                }
            };
            let rule = RuleRef::New {
                path: sheet,
                selector: eco_format!("#{{{label}}}"),
                scopes: Vec::new(),
            };
            let (sheet_path, sheet_text, edits) = declaration_edits(world, &rule, property, value)?;
            let mut files: Vec<FileChange> =
                diff(path, source.text(), &content).into_iter().collect();
            files.extend(changed(&sheet_path, &sheet_text, &edits));
            Ok(StyleChange {
                files,
                label: generated,
            })
        }
    }
}

/// The element call written at bytes `range`, or around them where a `#`
/// stands before it.
fn find_call<'a>(node: &LinkedNode<'a>, range: &Range<usize>) -> Option<LinkedNode<'a>> {
    if node.kind() == SyntaxKind::FuncCall && node.range() == *range {
        return Some(node.clone());
    }
    let own = node.range();
    if own.end < range.start || own.start > range.end {
        return None;
    }
    node.children().find_map(|child| find_call(&child, range))
}

/// The value of a stylesheet as content writes it in an `override` entry
/// or a hint: a token `$accent` as `tok.accent`, a colour `#d62728` as
/// `rgb("d62728")`, a keyword as a string, a list as an array, anything
/// else as written. A value of several words (`1pt solid $rule`) is
/// refused: it belongs in a stylesheet.
fn content_value(value: &str) -> Result<EcoString, StyleEditError> {
    let value = check_value(value)?;
    let probe = format!("x {{ p: {value}; }}\n");
    let root = folio_syntax::parse_stylesheet(&probe);
    if !root.errors_and_warnings().0.is_empty() {
        return Err(StyleEditError::BadValue(value));
    }
    let sheet = root.cast::<ast::Stylesheet<'_>>().expect("a stylesheet");
    let Some(ast::StyleItem::Rule(rule)) = sheet.items().next() else {
        return Err(StyleEditError::BadValue(value));
    };
    let Some(decl) = rule.declarations().next() else {
        return Err(StyleEditError::BadValue(value));
    };
    let groups = decl.groups();
    let mut items = Vec::new();
    for group in &groups {
        let [item] = group.as_slice() else {
            return Err(StyleEditError::ContentValue(value));
        };
        let text = item.to_untyped().full_text();
        let text = text.trim();
        let converted: EcoString = if let Some(token) = text.strip_prefix('$') {
            eco_format!("tok.{token}")
        } else if let Some(hex) = text.strip_prefix('#') {
            eco_format!("rgb(\"{hex}\")")
        } else if matches!(item, ast::Expr::Ident(_))
            && !matches!(text, "auto" | "none" | "true" | "false")
        {
            eco_format!("\"{text}\"")
        } else {
            text.into()
        };
        items.push(converted);
    }
    Ok(match items.as_slice() {
        [one] => one.clone(),
        many => eco_format!("({},)", many.join(", ")),
    })
}

/// The content file's text with a call's field set by `folio-edit`'s
/// `set_field`, which writes it as an editor's inspector does.
fn with_field(
    world: &World,
    path: &str,
    source: &folio_syntax::Source,
    call: &LinkedNode<'_>,
    field: &str,
    value: &str,
) -> Result<String, StyleEditError> {
    edit_call(world, path, source, call, |tx, node| {
        tx.set_field(node, field, value)
    })
}

/// The content file's text after an operation of `folio-edit` on a call.
fn edit_call(
    world: &World,
    path: &str,
    source: &folio_syntax::Source,
    call: &LinkedNode<'_>,
    op: impl FnOnce(
        &mut folio_edit::Transaction<'_>,
        folio_syntax::NodeId,
    ) -> Result<(), folio_edit::EditError>,
) -> Result<String, StyleEditError> {
    let mut buffer =
        folio_edit::Buffer::from_source(folio_edit::FileKind::Content, source.clone(), false);
    let node = buffer
        .node_id(call.span())
        .ok_or(StyleEditError::NoElement)?;
    let schemas = crate::edit::WorldSchemas::new(world);
    buffer
        .transact(&schemas, "format", |tx| op(tx, node))
        .map_err(|e| StyleEditError::BadValue(eco_format!("{e} ({path})")))?;
    Ok(buffer.text().to_owned())
}

/// The content file's text with an element call's own declaration of a
/// property set to a value written as content writes it, or taken away.
fn override_text(
    world: &World,
    path: &str,
    source: &folio_syntax::Source,
    call: &LinkedNode<'_>,
    property: &str,
    value: Option<&str>,
    hint: bool,
) -> Result<String, StyleEditError> {
    let text = source.text();
    let args = call.children().find(|c| c.kind() == SyntaxKind::Args);
    let named = |name: &str| {
        args.as_ref().and_then(|args| {
            args.children().find(|arg| {
                arg.get()
                    .cast::<ast::Named<'_>>()
                    .is_some_and(|n| n.name().get() == name && n.scope().is_none())
            })
        })
    };
    // Whether the call's `override` sets the property.
    let overridden = named("override").is_some_and(|arg| {
        arg.children()
            .filter(|c| c.kind() == SyntaxKind::Dict)
            .flat_map(|dict| dict.children().collect::<Vec<_>>())
            .any(|pair| {
                pair.get()
                    .cast::<ast::Named<'_>>()
                    .is_some_and(|n| n.name().get() == property)
            })
    });
    // A hint asked for where the call sets the property in a way it cannot
    // edit, for some targets or variants alone or through a value it does
    // not read, is refused rather than written beside it.
    if hint {
        let override_script = named("override").and_then(|arg| {
            let expr = arg.get().cast::<ast::Named<'_>>()?.expr();
            (!matches!(expr, ast::Expr::Dict(_))).then(|| expr.to_untyped().full_text())
        });
        if let Some(text) = override_script {
            return Err(StyleEditError::Script(text));
        }
        let scoped = args.as_ref().and_then(|args| {
            args.children().find_map(|arg| {
                let n = arg.get().cast::<ast::Named<'_>>()?;
                (n.name().get() == property && n.scope().is_some()).then(|| arg.get().full_text())
            })
        });
        if let Some(text) = scoped {
            return Err(StyleEditError::ScopedHint(text));
        }
    }
    // A hint the call writes takes the value, as does one asked for.
    if LAYOUT_HINTS.contains(&property)
        && (named(property).is_some() || (hint && value.is_some() && !overridden))
    {
        return match value {
            Some(value) => with_field(world, path, source, call, property, value),
            None => edit_call(world, path, source, call, |tx, node| {
                tx.remove_field(node, property)
            }),
        };
    }
    let Some(arg) = named("override") else {
        return match value {
            Some(value) => with_field(
                world,
                path,
                source,
                call,
                "override",
                &eco_format!("({property}: {value})"),
            ),
            None => Ok(text.to_owned()),
        };
    };
    let named_arg = arg
        .get()
        .cast::<ast::Named<'_>>()
        .expect("a named argument");
    let ast::Expr::Dict(_) = named_arg.expr() else {
        return Err(StyleEditError::Script(
            named_arg.expr().to_untyped().full_text(),
        ));
    };
    let dict_node = arg
        .children()
        .find(|c| c.kind() == SyntaxKind::Dict)
        .expect("the dictionary");
    let pairs: Vec<LinkedNode<'_>> = dict_node
        .children()
        .filter(|c| {
            c.kind() == SyntaxKind::Named
                || c.kind() == SyntaxKind::Keyed
                || c.kind() == SyntaxKind::Spread
        })
        .collect();
    let mut edits = Edits::new();
    let mine = pairs.iter().rposition(|p| {
        p.get()
            .cast::<ast::Named<'_>>()
            .is_some_and(|n| n.name().get() == property)
    });
    match (mine, value) {
        // Written by its new name where it had an old one (#1559).
        (Some(i), Some(value))
            if pairs[i]
                .get()
                .cast::<ast::Named<'_>>()
                .is_some_and(|n| n.name().get() != property) =>
        {
            edits.replace(pairs[i].range(), eco_format!("{property}: {value}"));
        }
        (Some(i), Some(value)) => {
            let pair = &pairs[i];
            let expr = pair
                .children()
                .rev()
                .find(|c| !c.kind().is_trivia())
                .expect("a value");
            edits.replace(expr.range(), value);
        }
        (Some(_), None) if pairs.len() == 1 => {
            return edit_call(world, path, source, call, |tx, node| {
                tx.remove_field(node, "override")
            });
        }
        (Some(i), None) => {
            // The pair with the comma after it, or before it for the last.
            let pair = &pairs[i];
            let range = if i + 1 < pairs.len() {
                pair.range().start..pairs[i + 1].range().start
            } else {
                let prev = &pairs[i - 1];
                prev.range().end..pair.range().end
            };
            edits.delete(range);
        }
        (None, Some(value)) => match pairs.last() {
            Some(last) => edits.insert(last.range().end, eco_format!(", {property}: {value}")),
            None => edits.replace(dict_node.range(), eco_format!("({property}: {value})")),
        },
        (None, None) => {}
    }
    Ok(edits.apply(text))
}

// ---- Promotion ----

/// Promotes the innermost local override around a byte of a content file,
/// as `folio promote` does (SPEC §5.4): into an id rule of the overrides
/// sheet, or a rule for a class the element is given. The move is checked
/// first: every PDF build must lay out the same pages and gain no error,
/// or it is refused. The check makes the edits in the world and takes
/// them back, so the world's text is as it was either way.
pub fn promote(
    world: &mut World,
    path: &str,
    byte: usize,
    to: &PromoteTo,
) -> Result<StyleChange, StyleEditError> {
    let promotion = promote::promote_at(world, path, byte, to).map_err(StyleEditError::Promote)?;
    promote::check(world, &promotion).map_err(StyleEditError::Promote)?;
    let mut files = Vec::new();
    for (file, edits) in &promotion.files {
        let text = world
            .source(file)
            .map(|s| s.text().to_owned())
            .unwrap_or_default();
        files.extend(changed(file, &text, edits));
    }
    Ok(StyleChange {
        files,
        label: promotion.label.clone(),
    })
}

// ---- Masters ----

/// Which pages a page master's rules choose.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub enum PageMasterName {
    /// `page`: the default master.
    Default,
    /// `page:first`, `page:left` or `page:right`: the pseudo-class.
    Pseudo(EcoString),
    /// `page.landscape`: a named master, which `break-before:
    /// page(landscape)` starts.
    Named(EcoString),
}

impl PageMasterName {
    /// The master a selector names: `page`, `page:first`, `page:left`,
    /// `page:right` or `page.landscape`; `None` for another selector.
    pub fn parse(selector: &str) -> Option<Self> {
        let rest = selector.trim().strip_prefix("page")?;
        if rest.is_empty() {
            Some(Self::Default)
        } else if let Some(pseudo) = rest.strip_prefix(':') {
            matches!(pseudo, "first" | "left" | "right").then(|| Self::Pseudo(pseudo.into()))
        } else if let Some(class) = rest.strip_prefix('.') {
            folio_component::is_ident(class).then(|| Self::Named(class.into()))
        } else {
            None
        }
    }

    /// The master's selector: `page`, `page:first`, `page.landscape`.
    pub fn selector(&self) -> EcoString {
        match self {
            Self::Default => "page".into(),
            Self::Pseudo(name) => eco_format!("page:{name}"),
            Self::Named(name) => eco_format!("page.{name}"),
        }
    }
}

/// A page master and the rules that style it.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct PageMaster {
    /// Which pages it is.
    pub name: PageMasterName,
    /// The rules of its page: page size, margins, columns, grid.
    pub rules: Vec<SheetRule>,
    /// The rules of its header (`page header`).
    pub header: Vec<SheetRule>,
    /// The rules of its footer (`page footer`).
    pub footer: Vec<SheetRule>,
}

/// A slide master and its placeholders' rules.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct SlideMasterInfo {
    /// Its name.
    pub name: EcoString,
    /// Its own declarations, from each block that defines it.
    pub rules: Vec<SheetRule>,
    /// The rules of its placeholders, by placeholder.
    pub placeholders: Vec<SheetRule>,
}

/// The masters of a project's stylesheets, for the master editor.
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub struct Masters {
    /// The page masters: the default first, then `:first`, `:left`,
    /// `:right` and the named ones, in the order the sheets first style
    /// them; named masters a `break-before` asks for but no rule styles
    /// are not listed.
    pub pages: Vec<PageMaster>,
    /// The slide masters, in the order the sheets define them.
    pub slides: Vec<SlideMasterInfo>,
    /// The slide layouts, in the order the sheets define them.
    pub layouts: Vec<SheetRule>,
    /// The properties of the `page` group, which a page master takes.
    pub page_properties: Vec<EcoString>,
    /// The properties of the `slides` group, which a slide master takes.
    pub slide_properties: Vec<EcoString>,
}

/// The stylesheets of the packages the project uses, each with its
/// package's name: their default ones, then the optional ones that the
/// project or a variant lists.
pub(crate) fn package_sheets(world: &World) -> Vec<(EcoString, EcoString)> {
    let listed = || {
        let (db, project) = (world.db(), world.project());
        let mut out: Vec<(EcoString, EcoString)> = Vec::new();
        for package in folio_core::package::packages(db, project) {
            let name: EcoString = package.manifest.name.v.as_str().into();
            out.extend((package.sheets.iter()).map(|s| (s.as_str().into(), name.clone())));
        }
        let variants = world.manifest().variants.iter().map(|v| v.name.v.clone());
        for variant in std::iter::once(None).chain(variants.map(Some)) {
            for sheet in folio_core::package::listed_styles(db, project, variant) {
                let Some(name) = &sheet.package else {
                    continue;
                };
                let entry = (sheet.path.as_str().into(), name.as_str().into());
                if !out.contains(&entry) {
                    out.push(entry);
                }
            }
        }
        out
    };
    crate::stage(world, listed).unwrap_or_default()
}

/// The rules of a package's stylesheet, as [`rules`] gives the project's.
fn package_rules(world: &World, path: &str, package: &EcoString) -> Vec<SheetRule> {
    let Some(source) = world.source(path) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    collect_rules(
        &LinkedNode::new(source.root()),
        path,
        &mut Vec::new(),
        &mut out,
    );
    for rule in &mut out {
        rule.package = Some(package.clone());
    }
    out
}

/// The page masters, slide masters and slide layouts of the stylesheets of
/// the project and of the packages it uses, with the rules that style each,
/// the packages' first ([`SheetRule::package`]). A package's slide master
/// or layout that the project defines again is not listed (D-2047-1).
/// Rules inside overlays are listed too, with their scopes.
pub fn masters(world: &World) -> Masters {
    let mut out = Masters::default();
    let own: Vec<SheetRule> = stylesheets(world)
        .iter()
        .filter_map(|sheet| rules(world, sheet).ok())
        .flatten()
        .collect();
    let replaced = |rule: &SheetRule| {
        let (kind, name) = match &rule.kind {
            RuleKind::Style => return false,
            RuleKind::Placeholder { master } => (&RuleKind::SlideMaster, master),
            kind => (kind, &rule.selector),
        };
        // In the project's own sheets, as [`set_master_property`] looks: one
        // that only a variant's overlay defines leaves the package's to the
        // other variants.
        own.iter().any(|r| {
            r.scopes.is_empty()
                && r.kind == *kind
                && r.selector == *name
                && own_styles(world.manifest(), &world.manifest().project.styles)
                    .any(|s| s.as_str() == r.path)
        })
    };
    let mut sheets: Vec<Vec<SheetRule>> = package_sheets(world)
        .iter()
        .map(|(path, package)| {
            let mut rules = package_rules(world, path, package);
            rules.retain(|rule| !replaced(rule));
            rules
        })
        .collect();
    sheets.push(own.clone());
    for rules in sheets {
        for rule in rules {
            match &rule.kind {
                RuleKind::Style => {
                    for (master, part) in page_selectors(&rule.selector) {
                        let entry = match out.pages.iter_mut().position(|p| p.name == master) {
                            Some(i) => &mut out.pages[i],
                            None => {
                                out.pages.push(PageMaster {
                                    name: master,
                                    rules: Vec::new(),
                                    header: Vec::new(),
                                    footer: Vec::new(),
                                });
                                out.pages.last_mut().expect("pushed")
                            }
                        };
                        let list = match part.as_deref() {
                            Some("header") => &mut entry.header,
                            Some("footer") => &mut entry.footer,
                            _ => &mut entry.rules,
                        };
                        if !list.contains(&rule) {
                            list.push(rule.clone());
                        }
                    }
                }
                RuleKind::SlideMaster => {
                    match out.slides.iter_mut().find(|m| m.name == rule.selector) {
                        Some(master) => master.rules.push(rule),
                        None => out.slides.push(SlideMasterInfo {
                            name: rule.selector.clone(),
                            rules: vec![rule],
                            placeholders: Vec::new(),
                        }),
                    }
                }
                RuleKind::Placeholder { master } => {
                    if let Some(info) = out.slides.iter_mut().find(|m| m.name == *master) {
                        info.placeholders.push(rule.clone());
                    }
                }
                RuleKind::SlideLayout => out.layouts.push(rule),
            }
        }
    }
    // The default master first; the rest as the sheets first style them.
    out.pages
        .sort_by_key(|p| !matches!(p.name, PageMasterName::Default));
    let registry = promote::registry(world);
    for (_, prop) in registry.iter() {
        let name: EcoString = prop.name.to_string().into();
        match registry.group_name(prop.group) {
            "page" => out.page_properties.push(name),
            "slides" => out.slide_properties.push(name),
            _ => {}
        }
    }
    out
}

/// The page masters and parts a rule's selector list names: `page`,
/// `page:first header`, `page.landscape`. Selectors that name other
/// elements, or pages by more than one class or pseudo-class, name none.
fn page_selectors(selectors: &str) -> Vec<(PageMasterName, Option<EcoString>)> {
    let mut out = Vec::new();
    for selector in selectors.split(',') {
        let words: Vec<&str> = selector.split_whitespace().collect();
        let (page, part) = match words.as_slice() {
            [page] => (*page, None),
            [page, part] if matches!(*part, "header" | "footer") => {
                (*page, Some(EcoString::from(*part)))
            }
            _ => continue,
        };
        let Some(name) = PageMasterName::parse(page) else {
            continue;
        };
        out.push((name, part));
    }
    out
}

/// What the master editor sets a property of.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub enum MasterTarget {
    /// A page master, or its header or footer.
    Page {
        /// The master.
        master: PageMasterName,
        /// `header` or `footer`, or `None` for the page.
        part: Option<EcoString>,
    },
    /// A slide master, or one of its placeholders (`title`, `body`).
    Slide {
        /// The master's name.
        name: EcoString,
        /// The placeholder, or `None` for the master itself.
        placeholder: Option<EcoString>,
    },
    /// A slide layout.
    Layout {
        /// The layout's name.
        name: EcoString,
    },
}

/// Sets a property of a master, or takes its declaration away with `None`:
/// in the last rule of the project's stylesheets that styles exactly that
/// master or part outside any overlay, which wins, or else in a new one
/// at the end of `sheet` (the first of `project.styles` when `None`). A
/// new named page master (`page.landscape`) or slide master is made this
/// way; a layout must exist.
pub fn set_master_property(
    world: &World,
    sheet: Option<&str>,
    target: &MasterTarget,
    property: &str,
    value: Option<&str>,
) -> Result<StyleChange, StyleEditError> {
    let default_sheet = || -> Result<EcoString, StyleEditError> {
        match sheet {
            Some(path) => Ok(path.into()),
            None => own_styles(world.manifest(), &world.manifest().project.styles)
                .next()
                .map(|s| s.as_str().into())
                .ok_or_else(|| StyleEditError::NoSheet("".into())),
        }
    };
    // The masters of the project's own stylesheets, outside any overlay:
    // a variant's overlay sheet, which only that variant reads, and the
    // overrides sheet are not edited here.
    let own: Vec<EcoString> = own_styles(world.manifest(), &world.manifest().project.styles)
        .map(|s| s.as_str().into())
        .collect();
    let all: Vec<SheetRule> = own
        .iter()
        .filter_map(|s| rules(world, s).ok())
        .flatten()
        .filter(|r| r.scopes.is_empty())
        .collect();
    match target {
        MasterTarget::Page { master, part } => {
            if let Some(part) = part
                && !matches!(part.as_str(), "header" | "footer")
            {
                return Err(StyleEditError::BadSelector(part.clone()));
            }
            let selector = match part {
                Some(part) => eco_format!("{} {part}", master.selector()),
                None => master.selector(),
            };
            let rule = match all
                .iter()
                .rev()
                .find(|r| r.kind == RuleKind::Style && r.selector == selector)
            {
                Some(rule) => RuleRef::At {
                    path: rule.path.clone(),
                    start: rule.range.start,
                },
                None => RuleRef::New {
                    path: default_sheet()?,
                    selector,
                    scopes: Vec::new(),
                },
            };
            set_declaration(world, &rule, property, value)
        }
        MasterTarget::Layout { name } => {
            let rule = all
                .iter()
                .rev()
                .find(|r| r.kind == RuleKind::SlideLayout && r.selector == *name)
                .ok_or_else(|| {
                    in_package(world, &RuleKind::SlideLayout, name)
                        .unwrap_or_else(|| StyleEditError::NoMaster(name.clone()))
                })?;
            let at = RuleRef::At {
                path: rule.path.clone(),
                start: rule.range.start,
            };
            set_declaration(world, &at, property, value)
        }
        MasterTarget::Slide { name, placeholder } => {
            if value.is_some() {
                check_property(world, property)?;
            }
            let found =
                |kind: &dyn Fn(&SheetRule) -> bool| all.iter().rev().find(|r| kind(r)).cloned();
            let target_rule = match placeholder {
                None => found(&|r| r.kind == RuleKind::SlideMaster && r.selector == *name),
                Some(p) => found(&|r| {
                    r.kind
                        == RuleKind::Placeholder {
                            master: name.clone(),
                        }
                        && r.selector == *p
                }),
            };
            if let Some(rule) = target_rule {
                let at = RuleRef::At {
                    path: rule.path.clone(),
                    start: rule.range.start,
                };
                return set_declaration(world, &at, property, value);
            }
            let Some(value) = value else {
                return Ok(StyleChange::default());
            };
            let value = check_value(value)?;
            let decl = eco_format!("{property}: {value};");
            let master = found(&|r| r.kind == RuleKind::SlideMaster && r.selector == *name);
            let mut edits = Edits::new();
            let (path, text) = match (master, placeholder) {
                // A placeholder rule added to the master's block, after
                // what it holds.
                (Some(master), Some(placeholder)) => {
                    if !folio_component::is_ident(placeholder) {
                        return Err(StyleEditError::BadSelector(placeholder.clone()));
                    }
                    let text = sheet_source(world, &master.path)?.text().to_owned();
                    let (_, close) = braces(&text, &master);
                    let indent = indentation(&text, master.range.start);
                    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
                    let before_close = text[..close].trim_end().len();
                    let inner = format!(
                        "{indent}  {placeholder} {{{newline}{indent}    {decl}{newline}{indent}  }}"
                    );
                    edits.replace(
                        before_close..close,
                        eco_format!("{newline}{newline}{inner}{newline}{indent}"),
                    );
                    (master.path.clone(), text)
                }
                (Some(_), None) => unreachable!("the master's own rule is found above"),
                // A new slide master at the end of the sheet, unless it
                // would replace a package's.
                (None, placeholder) => {
                    if let Some(error) = in_package(world, &RuleKind::SlideMaster, name) {
                        return Err(error);
                    }
                    let path = default_sheet()?;
                    let text = sheet_source(world, &path)?.text().to_owned();
                    let body = match placeholder {
                        Some(placeholder) => {
                            if !folio_component::is_ident(placeholder) {
                                return Err(StyleEditError::BadSelector(placeholder.clone()));
                            }
                            vec![eco_format!("{placeholder} {{\n  {decl}\n}}")]
                        }
                        None => vec![decl],
                    };
                    let rule =
                        write_rule(&eco_format!("slide-master {}", quoted(name)), &[], &body);
                    edits.insert(text.len(), append(&text, &rule));
                    (path, text)
                }
            };
            check_parses(&path, &text, &edits)?;
            Ok(StyleChange {
                files: changed(&path, &text, &edits).into_iter().collect(),
                label: None,
            })
        }
    }
}

/// Why a slide master or layout that no sheet of the project defines
/// cannot be edited, where a package does.
fn in_package(world: &World, kind: &RuleKind, name: &EcoString) -> Option<StyleEditError> {
    package_sheets(world).iter().find_map(|(path, package)| {
        package_rules(world, path, package)
            .iter()
            .any(|r| r.kind == *kind && r.selector == *name)
            .then(|| StyleEditError::PackageMaster(name.clone(), package.clone()))
    })
}

/// A name as a stylesheet string: `"School"`.
fn quoted(name: &str) -> EcoString {
    eco_format!("\"{}\"", name.replace('\\', "\\\\").replace('"', "\\\""))
}
