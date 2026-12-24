//! Component lints (SPEC §3.2): each component in use reads the instances
//! of its own elements through an [`InstanceTree`] made from the document
//! tree, and the diagnostics its lints return are reported like the core's,
//! at the instances they point at.
//!
//! The core's lint `variant-condition` (SPEC §6.2) reads the syntax of the
//! content files a build reads: an `#if` that tests only which variant is
//! built, where content is written rather than generated, would be clearer
//! as an element the variant's stylesheet hides or as `#in-variant`.
//!
//! Strict mode (SPEC §5.5) is checked here too, syntactically: in a strict
//! file, a scoped rule, a `styled` span and an element call's `override`,
//! layout hints other than those that size it ([`SIZING_HINTS`]) and
//! other fields limited to a variant or target are errors (or
//! warnings with `--strict=report`); so is an id rule in the overrides
//! sheet when `allow-overrides-sheet = false`. The lint
//! `presentational-class` warns, in strict mode, about class names that
//! say how something looks, such as `.red`.

use std::collections::HashMap;

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{
    BODY, Body, ElementSchema, FieldType, Instance, InstanceTree, LAYOUT_HINTS, LintDiagnostic,
    Location, Name, Part, QualifiedName, Registered, Severity, Value as Plain,
};
use folio_syntax::ast::{self, AstNode, BinOp, Expr};
use folio_syntax::{Span, SyntaxKind, SyntaxNode};

use crate::db::{Build, Db, Project, SourceFile, build_files, component_host, source_file};
use crate::diag::{self, Diagnostic};
use crate::eval::{Content, Element, Node, Value};
use crate::model::document;
use crate::project::{FormattingMode, PathPattern, Spanned};

/// Runs the lints of the components a build uses, over what its variant
/// shows: the document tree after Select, as every later stage reads it,
/// so a lint sees no part that the variant hides, replaces or condenses
/// away (#606). A build that cannot be styled lints its document tree. A
/// lint whose view is the same in every target of a variant reuses its
/// result (`run_lint`). A build whose components have no elements to lint has
/// nothing to lint, and does not read the tree here.
pub fn check_lints(db: &dyn Db, build: Build<'_>) {
    for &file in build_files(db, build) {
        if file.path(db).extension() == Some("fol") {
            for diagnostic in variant_conditions(db, file) {
                diag::report(db, diagnostic.clone());
            }
        }
    }
    check_strict(db, build);
    let project = build.project(db);
    let linted = component_host(db, project)
        .as_ref()
        .is_some_and(|host| host.components().any(|c| has_elements(db, project, c)));
    if linted {
        lint_variant(db, build.base(db));
    }
}

/// The lint `variant-condition` over a content file (SPEC §6.2): a warning
/// at each `if` whose condition only compares `variant`, or a switch, with
/// names and
/// whose branches are markup that `#in-variant` and `#except-variant`
/// could hold as it is: inline markup, or blocks without headings, list
/// items or labels where the `if` stands alone between paragraph breaks.
/// It is written in markup or in code that a loop or closure does not
/// repeat. Content that a loop or a function generates is what scripts
/// are for, so `if` there is left alone.
#[salsa::tracked(returns(ref))]
fn variant_conditions(db: &dyn Db, file: SourceFile) -> EcoVec<Diagnostic> {
    let mut out = EcoVec::new();
    walk_conditions(file.source(db).root(), true, &mut out);
    out
}

/// Walks a node for the lint; `top` for the file's own markup, whose edges
/// are the edges of paragraphs.
fn walk_conditions(node: &SyntaxNode, top: bool, out: &mut EcoVec<Diagnostic>) {
    match node.kind() {
        // Generated content: a loop or a closure repeats its body.
        SyntaxKind::ForLoop | SyntaxKind::WhileLoop | SyntaxKind::Closure => return,
        SyntaxKind::Conditional => {
            // In code, or the `else if` arm of an `if`: where its value
            // lands is not known, so only inline branches are flagged.
            if let Some(conditional) = node.cast::<ast::Conditional<'_>>()
                && let Some(diagnostic) = variant_condition(conditional, false)
            {
                out.push(diagnostic);
            }
        }
        _ => {}
    }
    if node.kind() != SyntaxKind::Markup {
        for child in node.children() {
            walk_conditions(child, false, out);
        }
        return;
    }
    let children = node.children().as_slice();
    for (i, child) in children.iter().enumerate() {
        // An `if` in markup stands alone when nothing but space and
        // comments is between it and a paragraph break, or the edge of the
        // file's markup: the edge of a content block may be in a sentence.
        if child.kind() == SyntaxKind::Conditional {
            let skip = |n: &&SyntaxNode| {
                matches!(
                    n.kind(),
                    SyntaxKind::Space
                        | SyntaxKind::Hash
                        | SyntaxKind::LineComment
                        | SyntaxKind::BlockComment
                )
            };
            let before = children[..i].iter().rev().find(|n| !skip(n));
            let after = children[i + 1..].iter().find(|n| !skip(n));
            // A list goes on across paragraph breaks, so an `if` between
            // two of its items is in the list, which an element would end.
            let item = |n: &SyntaxNode| {
                matches!(
                    n.kind(),
                    SyntaxKind::ListItem | SyntaxKind::EnumItem | SyntaxKind::TermItem
                )
            };
            let near_item = children[..i]
                .iter()
                .rev()
                .find(|n| !skip(n) && n.kind() != SyntaxKind::Parbreak)
                .is_some_and(item)
                && children[i + 1..]
                    .iter()
                    .find(|n| !skip(n) && n.kind() != SyntaxKind::Parbreak)
                    .is_some_and(item);
            let alone = !near_item
                && [before, after].iter().all(|n| match n {
                    Some(n) => n.kind() == SyntaxKind::Parbreak,
                    None => top,
                });
            // Between two items of a list, any element would end it.
            if !near_item
                && let Some(conditional) = child.cast::<ast::Conditional<'_>>()
                && let Some(diagnostic) = variant_condition(conditional, alone)
            {
                out.push(diagnostic);
            }
            for grandchild in child.children() {
                walk_conditions(grandchild, false, out);
            }
            continue;
        }
        walk_conditions(child, false, out);
    }
}

/// The warning for an `if` that tests only the variant: `variant == "a"`,
/// `variant != "a"`, `variant in ("a", "b")` or `variant not in (..)`,
/// either way round, or a switch of it in the same ways,
/// `switch.audience == "teacher"`.
fn variant_condition(conditional: ast::Conditional<'_>, alone: bool) -> Option<Diagnostic> {
    // `#in-variant` holds markup, inline or blocks, so an `if` that
    // chooses such markup could be written with it. Blocks in running text
    // would split its paragraph in every variant, so an `if` there is left
    // alone unless its branches are inline.
    let fits = |body: Expr<'_>| {
        if alone {
            is_markup(body)
        } else {
            is_inline_markup(body)
        }
    };
    if !fits(conditional.if_body()) || conditional.else_body().is_some_and(|body| !fits(body)) {
        return None;
    }
    let mut condition = conditional.condition();
    while let Expr::Parenthesized(inner) = condition {
        condition = inner.expr();
    }
    let Expr::Binary(binary) = condition else {
        return None;
    };
    // What it tests: `variant`, or a switch, `switch.audience`.
    let subject = |expr: Expr<'_>| -> Option<Option<EcoString>> {
        match expr {
            Expr::Ident(ident) if ident.as_str() == "variant" => Some(None),
            Expr::FieldAccess(access) => match access.target() {
                Expr::Ident(ident) if ident.as_str() == "switch" => {
                    Some(Some(access.field().get().clone()))
                }
                _ => None,
            },
            _ => None,
        }
    };
    let name = |expr: Expr<'_>| match expr {
        Expr::Str(text) => Some(vec![text.get()]),
        _ => None,
    };
    let names = |expr: Expr<'_>| -> Option<Vec<EcoString>> {
        match expr {
            Expr::Array(array) => array
                .items()
                .map(|item| match item {
                    ast::ArrayItem::Pos(Expr::Str(text)) => Some(text.get()),
                    _ => None,
                })
                .collect(),
            _ => None,
        }
    };
    let (lhs, rhs) = (binary.lhs(), binary.rhs());
    let op = binary.op();
    let (switch, listed) = match op {
        // `in` a string tests for a substring, so only a list names
        // variants.
        BinOp::Eq | BinOp::Neq => match (subject(lhs), subject(rhs)) {
            (Some(tested), _) => (tested, name(rhs)?),
            (_, Some(tested)) => (tested, name(lhs)?),
            _ => return None,
        },
        BinOp::In | BinOp::NotIn => (subject(lhs)?, names(rhs)?),
        _ => return None,
    };
    // `variant in ()` names no variant: it is always false, not a choice
    // of variant.
    if listed.is_empty() {
        return None;
    }
    let quoted: Vec<String> = listed.iter().map(|n| format!("{n:?}")).collect();
    let element = match op {
        BinOp::Eq | BinOp::In => "in-variant",
        _ => "except-variant",
    };
    let (argument, scope, tested) = match &switch {
        None => (
            quoted.join(", "),
            format!("@variant {}", listed.join(", ")),
            "the variant".to_string(),
        ),
        Some(switch) => (
            match &quoted[..] {
                [value] => format!("{switch}: {value}"),
                values => format!("{switch}: ({})", values.join(", ")),
            },
            format!(
                "@variant{}",
                listed
                    .iter()
                    .map(|value| format!("[{switch}={value}]"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            format!("the switch `{switch}`"),
        ),
    };
    let hint = eco_format!(
        "write the content as `#{element}({argument})[..]`, or give it an element that `{scope}` \
         rules in the stylesheet show or hide"
    );
    Some(
        Diagnostic::warning(
            binary.to_untyped().span(),
            eco_format!(
                "this `if` only tests whether {tested} is {}, which the content can say \
                 without a script",
                quoted.join(" or ")
            ),
        )
        .with_code("variant-condition")
        .with_hint(hint),
    )
}

/// Whether an expression is a content block of plain markup that
/// `#in-variant` can hold as it is, giving the same structure: text,
/// emphasis, maths and paragraphs, with no code (a call, a code block, a
/// nested content block or a variable, any of which may make headings,
/// lists or labels the syntax does not show), no headings, whose sections
/// would stay inside the element (SPEC §4.2), no list items, whose list the
/// element would end, and no labels, which one document tree holds once
/// for every variant.
fn is_markup(expr: Expr<'_>) -> bool {
    matches!(expr, Expr::ContentBlock(_)) && plain_markup(expr.to_untyped(), false)
}

/// Whether an expression is a content block of inline plain markup, which
/// `#in-variant` keeps inline: [`is_markup`], with no paragraph break,
/// display equation or raw block either.
fn is_inline_markup(expr: Expr<'_>) -> bool {
    matches!(expr, Expr::ContentBlock(_)) && plain_markup(expr.to_untyped(), true)
}

/// Whether a node holds a label, or code embedded in maths, anywhere.
fn holds_code_or_label(node: &SyntaxNode) -> bool {
    node.children().any(|child| {
        matches!(
            child.kind(),
            SyntaxKind::Label
                | SyntaxKind::FuncCall
                | SyntaxKind::CodeBlock
                | SyntaxKind::ContentBlock
                | SyntaxKind::ModuleInclude
        ) || holds_code_or_label(child)
    })
}

/// Whether the content of a content block is plain markup, as
/// [`is_markup`] and, when `inline`, [`is_inline_markup`] ask.
fn plain_markup(block: &SyntaxNode, inline: bool) -> bool {
    fn walk(node: &SyntaxNode, inline: bool) -> bool {
        node.children().all(|child| {
            let refused = match child.kind() {
                SyntaxKind::Heading
                | SyntaxKind::ListItem
                | SyntaxKind::EnumItem
                | SyntaxKind::TermItem
                | SyntaxKind::Label
                | SyntaxKind::FuncCall
                | SyntaxKind::CodeBlock
                | SyntaxKind::ContentBlock
                | SyntaxKind::Ident
                | SyntaxKind::FieldAccess
                | SyntaxKind::ModuleInclude
                | SyntaxKind::ModuleImport => true,
                SyntaxKind::Parbreak => inline,
                SyntaxKind::Equation => {
                    inline && child.cast::<ast::Equation<'_>>().is_some_and(|e| e.block())
                }
                SyntaxKind::TexEquation => {
                    inline
                        && child
                            .cast::<ast::TexEquation<'_>>()
                            .is_some_and(|e| e.block())
                }
                SyntaxKind::Raw => {
                    inline && child.cast::<ast::Raw<'_>>().is_some_and(|r| r.block())
                }
                _ => false,
            };
            // Maths is plain but for the labels of its lines; markup is
            // walked.
            let inside = if matches!(child.kind(), SyntaxKind::Equation | SyntaxKind::TexEquation) {
                !holds_code_or_label(child)
            } else {
                walk(child, inline)
            };
            !refused && inside
        })
    }
    // The block's own brackets hold one markup node.
    block
        .children()
        .filter(|child| child.kind() == SyntaxKind::Markup)
        .all(|markup| walk(markup, inline))
}

/// Whether a component has elements whose lints can run: the project's
/// own elements have none (SPEC §4.3), so a project that declares
/// elements does not walk its document tree for them. A package without
/// elements of its own may lint those of the components it uses
/// (D-1338-1).
fn has_elements(db: &dyn Db, project: Project, component: &Registered) -> bool {
    !crate::eval::is_project(component)
        && (!component.declarations.elements.is_empty()
            || crate::package::lints_used(db, project, component))
}

#[salsa::tracked]
fn lint_variant<'db>(db: &'db dyn Db, build: Build<'db>) {
    let project = build.project(db);
    let Some(host) = component_host(db, project).as_ref() else {
        return;
    };
    let root = match crate::pipeline::counted_root(db, build) {
        Some(root) => root,
        None => match document(
            db,
            project,
            build.variant(db).clone(),
            build.version(db).clone(),
        ) {
            Some(doc) => &doc.root,
            None => return,
        },
    };
    // The checks of dynamic elements and inputs, over the same tree (SPEC
    // §10.5, §10.6).
    crate::runtime::check(db, build, root);
    // What the document uses, so that a component none of whose elements it
    // holds gets its empty view without a walk of the tree (#967).
    let uses = crate::model::uses(
        db,
        project,
        build.variant(db).clone(),
        build.version(db).clone(),
    );
    for component in host.components().filter(|c| has_elements(db, project, c)) {
        let namespace = component.manifest.namespace();
        let mut spans = HashMap::new();
        let lint_reads = &component.declarations.lint_reads;
        let used: Vec<&Registered> = host
            .components()
            .filter(|c| crate::package::is_used(db, project, component, c.name()))
            .collect();
        let shown = |uses: &crate::model::Uses| {
            uses.namespace(&namespace)
                || used.iter().any(|c| uses.namespace(&c.manifest.namespace()))
        };
        let view = match uses {
            Some(uses) if !shown(uses) => InstanceTree::new(Vec::new()),
            _ => view(
                component,
                &used,
                root,
                &|field| lint_reads.reads(field),
                &mut spans,
            ),
        };
        for found in run_lint(db, project, namespace.clone(), view).iter() {
            diag::report(db, diagnostic(&namespace, found, &spans));
        }
    }
}

/// A component's lints over a view: a query of its own, so that an edit
/// that leaves the component's instances as they were reuses its result.
#[salsa::tracked(returns(ref))]
fn run_lint(
    db: &dyn Db,
    project: Project,
    namespace: Name,
    view: InstanceTree,
) -> EcoVec<LintDiagnostic> {
    component_host(db, project)
        .as_ref()
        .and_then(|host| {
            host.components()
                .find(|c| c.manifest.namespace() == namespace)
        })
        .map(|component| {
            // A package's lints are functions of the package, which the
            // evaluator runs (D-1148-1).
            if crate::package::is_package(db, project, component) {
                crate::package::lint(db, project, &namespace, &view)
            } else {
                component.lint(&view)
            }
        })
        .unwrap_or_default()
}

/// A lint diagnostic as the core reports it: at its instance's span, with
/// its code qualified by the component's namespace.
pub(crate) fn diagnostic(
    namespace: &Name,
    found: &LintDiagnostic,
    spans: &HashMap<Location, Span>,
) -> Diagnostic {
    let span = |at: &Location| spans.get(at).copied().unwrap_or_else(Span::detached);
    let message = match &found.field {
        Some(field) => eco_format!("{} (field `{field}`)", found.message),
        None => found.message.clone(),
    };
    let mut out = match found.severity {
        Severity::Error => Diagnostic::error(span(&found.at), message),
        _ => Diagnostic::warning(span(&found.at), message),
    }
    .with_code(eco_format!("{namespace}.{}", found.code));
    for related in &found.related {
        out = out.with_related(span(&related.at), related.message.clone());
    }
    for hint in &found.hints {
        out = out.with_hint(hint.clone());
    }
    out
}

/// Whether a field of an element holds style values rather than anything a
/// document shows (D-735-1): an `override` entry, a layout hint, or a
/// property given to `#styled`, scoped to a variant or target or not.
/// Content there is an error in the style stage, so the walks that look
/// for elements (labels, a component's instances, the text a variant
/// shows) skip these fields: their values can share parts without limit,
/// as `a = (a, a)` forty times does, and no type bounds them.
pub fn holds_style_values(element: &Element, key: &str) -> bool {
    let field = key.split_once('@').map_or(key, |(field, _)| field);
    field == "override"
        || LAYOUT_HINTS.contains(&field)
        || (crate::style::is_styled(&element.name) && crate::style::is_style_field(field))
}

/// Finds whether values hold content or a formula, at any depth, looking
/// at each list and dictionary once however often it is shared (#491).
///
/// Values share their parts: `a = (a, a)` forty times is a list of 2^40
/// items in a few lines of script. A walk that looks for elements in a
/// field (labels, a component's instances, the text a variant shows) asks
/// first whether a list or dictionary holds content, and skips it when it
/// does not, so such a value costs a walk of its distinct parts only. A
/// finder remembers what it found by the address of each list's and
/// dictionary's storage, and keeps a copy of each, which shares that
/// storage, so that no address it remembers is freed and reused while it
/// lives: shared storage never changes in place.
#[derive(Debug, Default)]
pub struct ContentFinder {
    known: crate::hash::FastMap<(usize, usize), bool>,
    /// The values remembered, which keep their storage alive.
    kept: Vec<Value>,
}

impl ContentFinder {
    /// Whether a value is or holds content or a formula.
    pub fn holds(&mut self, value: &Value) -> bool {
        let key = match value {
            Value::Content(_) | Value::Math(_) => return true,
            Value::Array(items) | Value::Call(_, items) => (items.storage(), items.len()),
            Value::Dict(dict) => (dict.storage(), dict.len()),
            _ => return false,
        };
        if let Some(&known) = self.known.get(&key) {
            return known;
        }
        let found = match value {
            Value::Array(items) | Value::Call(_, items) => {
                items.as_slice().iter().any(|item| self.holds(item))
            }
            Value::Dict(dict) => dict.iter().any(|(_, item)| self.holds(item)),
            _ => false,
        };
        self.known.insert(key, found);
        self.kept.push(value.clone());
        found
    }
}

/// What walking the document tree for one component needs.
struct Cx<'a> {
    /// The component, then those it uses (D-1338-1), with their
    /// namespaces.
    components: Vec<(Name, &'a Registered)>,
    /// The span of each instance, to report diagnostics at.
    spans: &'a mut HashMap<Location, Span>,
    /// Which fields the view holds (SPEC §3.5): those the call reads.
    reads: &'a dyn Fn(&str) -> bool,
    /// Which shared lists and dictionaries hold content (#491).
    content: ContentFinder,
}

/// The view of a component's instances in a tree (SPEC §3.2), holding only
/// the fields `reads` accepts, and the span of each instance in `spans`.
/// The instances of the components in `used`, which a package builds on
/// (D-1338-1), are in it as the component's own are.
pub(crate) fn view(
    component: &Registered,
    used: &[&Registered],
    root: &Element,
    reads: &dyn Fn(&str) -> bool,
    spans: &mut HashMap<Location, Span>,
) -> InstanceTree {
    let components = std::iter::once(component).chain(used.iter().copied());
    let mut cx = Cx {
        components: components.map(|c| (c.manifest.namespace(), c)).collect(),
        spans,
        reads,
        content: ContentFinder::default(),
    };
    let mut roots = Vec::new();
    cx.in_element(root, &mut roots);
    InstanceTree::new(roots)
}

impl Cx<'_> {
    /// The component's instances in an element: the element itself if it
    /// is one, else those in its fields, in their order.
    fn in_element(&mut self, element: &Element, out: &mut Vec<Instance>) {
        let namespace = element.name.namespace.as_ref();
        let owner = self
            .components
            .iter()
            .find(|(n, _)| Some(n) == namespace)
            .map(|(_, component)| *component);
        if let Some(component) = owner {
            // An aggregate's element shows its value; it is not one of the
            // instances the aggregate reads (D-72-1).
            if component
                .aggregate_decl(element.name.name.as_str())
                .is_some()
            {
                return;
            }
            let instance = self.instance(element, component);
            out.push(instance);
            return;
        }
        for (key, value) in element.fields.iter() {
            // Most fields are plain values, which hold no instance.
            if matches!(value, Value::Content(_) | Value::Array(_) | Value::Dict(_))
                && !holds_style_values(element, key)
            {
                self.in_value(value, out);
            }
        }
    }

    /// The component's instances in a field's value, at any depth that no
    /// other instance of the component is between.
    fn in_value(&mut self, value: &Value, out: &mut Vec<Instance>) {
        match value {
            Value::Content(content) => self.in_content(content, out),
            // A list or dictionary without content holds no instance: it is
            // not walked, as its shared parts could take exponential time.
            _ if !self.content.holds(value) => {}
            Value::Array(items) => {
                for item in items.as_slice() {
                    self.in_value(item, out);
                }
            }
            Value::Dict(dict) => {
                for (_, item) in dict.iter() {
                    self.in_value(item, out);
                }
            }
            _ => {}
        }
    }

    fn in_content(&mut self, content: &Content, out: &mut Vec<Instance>) {
        for node in content.nodes() {
            if let Node::Element(element) = node {
                self.in_element(element, out);
            }
        }
    }

    /// The view of one of the component's instances: its fields that are
    /// not content as plain values, and a part for each field that holds
    /// content. Every slot and content field its schema declares has a
    /// part, empty when the call left it out.
    fn instance(&mut self, element: &Element, component: &Registered) -> Instance {
        self.spans.insert(element.location, element.span);
        let mut out = Instance::new(element.name.clone(), element.location);
        out.label = element.label.clone();
        let mut fields = EcoVec::new();
        let mut parts: EcoVec<Part> = EcoVec::new();
        for (key, value) in element.fields.iter() {
            // Fields scoped to a variant or target (`override@markscheme`)
            // are not names; the view holds the fields that apply to every
            // build.
            let Some(name) = Name::new(key) else {
                continue;
            };
            match value {
                Value::Content(content) => {
                    let mut children = Vec::new();
                    self.in_content(content, &mut children);
                    parts.push(Part::new(name, children).with_empty(content.is_empty()));
                }
                // Style values are no part of an instance a lint judges,
                // and are bounded by no type (D-735-1).
                _ if !(self.reads)(key) || holds_style_values(element, key) => {}
                _ => {
                    if let Some(plain) = plain(value) {
                        fields.push((name, plain));
                    }
                }
            }
        }
        if let Some(schema) = component.element(element.name.name.as_str()) {
            for declared in content_parts(schema) {
                if !parts.iter().any(|p| p.name == declared) {
                    parts.push(Part::new(declared, []));
                }
            }
        }
        out.fields = fields;
        out.parts = parts;
        out
    }
}

/// The names of the parts a schema declares: its body, its slots and its
/// content fields.
fn content_parts(schema: &ElementSchema) -> Vec<Name> {
    let mut out = Vec::new();
    match &schema.body {
        Body::None => {}
        Body::Slots(slots) => out.extend(slots.iter().map(|s| s.name.clone())),
        Body::Content(_) => out.extend(Name::new(BODY)),
    }
    out.extend(
        schema
            .fields
            .iter()
            .filter(|f| f.ty == FieldType::Content)
            .map(|f| f.name.clone()),
    );
    out
}

/// A value as plain data, if it has a plain form. Content, functions and
/// the like have none, nor have a length that mixes `em` and absolute
/// units and a dictionary whose keys are not names: the view leaves such
/// fields out, as it leaves out fields that are not given and default to
/// `none`. A label becomes a string.
pub(crate) fn plain(value: &Value) -> Option<Plain> {
    Some(match value {
        Value::None => Plain::None,
        Value::Auto => Plain::Auto,
        Value::Bool(b) => Plain::Bool(*b),
        Value::Int(i) => Plain::Int(*i),
        Value::Float(f) => Plain::Number(*f),
        Value::Str(s) | Value::Label(s) => Plain::Str(s.clone()),
        Value::Length(length) if length.is_absolute() => Plain::Length(length.abs),
        Value::Length(length) if length.abs.is_zero() && length.rem.is_zero() => {
            Plain::Em(length.em)
        }
        Value::Ratio(ratio) => Plain::Ratio(*ratio),
        Value::Color(color) => Plain::Color(*color),
        Value::Duration(duration) => Plain::Duration(duration.0),
        Value::Angle(angle) => Plain::Angle(angle.0),
        Value::Fraction(fraction) => Plain::Fraction(fraction.0),
        Value::Array(items) => {
            Plain::Array(items.as_slice().iter().map(plain).collect::<Option<_>>()?)
        }
        Value::Dict(dict) => Plain::Dict(
            dict.iter()
                .map(|(k, v)| Some((Name::new(k)?, plain(v)?)))
                .collect::<Option<_>>()?,
        ),
        _ => return None,
    })
}

// ---- Strict mode (SPEC §5.5) ----

/// The layout hints that size an instance, which strict mode allows
/// (SPEC §5.5, decision D-70-2 = B): an image's `width`, a grid's
/// `column-tracks`, a live region's `reserve` (§10.6). The other hints
/// place or break it, which is formatting.
pub const SIZING_HINTS: &[&str] = &["width", "column-tracks", "reserve"];

/// The code of a violation of strict mode: formatting in content, or an id
/// rule in an overrides sheet that strict mode does not allow.
pub const STRICT_MODE: &str = "strict-mode";

/// The code of the lint that warns, in strict mode, about a class name that
/// says how something looks rather than what it is (SPEC §5.5).
pub const PRESENTATIONAL_CLASS: &str = "presentational-class";

/// Reports the violations of strict mode in a build: errors when the
/// project is strict, or warnings in any mode when they are only listed
/// (`folio build --strict=report`, [`crate::project::Formatting::report`]).
fn check_strict(db: &dyn Db, build: Build<'_>) {
    let project = build.project(db);
    let manifest = project.manifest(db);
    let formatting = &manifest.formatting;
    let severity = if formatting.report {
        diag::Severity::Warning
    } else if formatting.mode.v == FormattingMode::Strict {
        diag::Severity::Error
    } else {
        return;
    };
    let sheet = formatting.overrides_sheet.is_some() && formatting.allow_overrides_sheet.v;
    for &file in build_files(db, build) {
        let path = file.path(db);
        // A package's stylesheet is its author's to change.
        if crate::package::package_of(crate::package::packages(db, project), path).is_some() {
            continue;
        }
        match path.extension() {
            Some("fol") if in_strict_paths(&formatting.strict_paths, path.as_str()) => {
                for found in content_formatting(db, file) {
                    if let Some(diagnostic) = violation(db, project, found, severity, sheet) {
                        diag::report(db, diagnostic);
                    }
                }
                for (span, name) in content_classes(db, file) {
                    diag::report(db, presentational(*span, name));
                }
            }
            Some("fsty") => {
                for (span, name) in content_classes(db, file) {
                    diag::report(db, presentational(*span, name));
                }
            }
            _ => {}
        }
    }
    // The overrides sheet is read by the cascade, not among the build's
    // files; its class selectors are linted too.
    if let Some(sheet) = &formatting.overrides_sheet
        && let Some(file) = source_file(db, project, sheet.v.clone())
        && !build_files(db, build).contains(&file)
    {
        for (span, name) in content_classes(db, file) {
            diag::report(db, presentational(*span, name));
        }
    }
    if !formatting.allow_overrides_sheet.v {
        for item in crate::style::local_overrides(db, build) {
            if item.form != crate::style::OverrideForm::IdRule {
                continue;
            }
            diag::report(
                db,
                Diagnostic::new(
                    severity,
                    item.span,
                    eco_format!(
                        "the id rule `{}` in the overrides sheet is a local override, which \
                         strict mode does not allow here (`allow-overrides-sheet = false`)",
                        item.subject
                    ),
                )
                .with_code(STRICT_MODE)
                .with_hint("give the element a class, and style the class in a stylesheet"),
            );
        }
    }
}

/// Whether a file is strict: every file when `strict-paths` is empty, or
/// one that a pattern matches. The project's mode decides whether any file
/// is (SPEC §5.5).
pub fn in_strict_paths(patterns: &[Spanned<PathPattern>], path: &str) -> bool {
    patterns.is_empty()
        || patterns.iter().any(|p| {
            // A pattern that names a directory names what is in it.
            glob(p.v.as_str(), path) || glob(&format!("{}/**", p.v.as_str()), path)
        })
}

/// Whether a glob pattern matches a project path: `**` matches any number
/// of segments, `*` any characters within a segment, `?` one character,
/// and `[...]` one of a set (`[!...]` one not in it, `a-z` a range; a `]`
/// first in the set is one of it).
fn glob(pattern: &str, path: &str) -> bool {
    let pattern: Vec<&str> = pattern.split('/').collect();
    let path: Vec<&str> = path.split('/').collect();
    glob_segments(&pattern, &path)
}

fn glob_segments(pattern: &[&str], path: &[&str]) -> bool {
    match pattern.split_first() {
        None => path.is_empty(),
        Some((&"**", rest)) => (0..=path.len()).any(|i| glob_segments(rest, &path[i..])),
        Some((first, rest)) => match path.split_first() {
            Some((segment, tail)) => {
                let p: Vec<char> = first.chars().collect();
                let s: Vec<char> = segment.chars().collect();
                glob_segment(&p, &s) && glob_segments(rest, tail)
            }
            None => false,
        },
    }
}

fn glob_segment(pattern: &[char], text: &[char]) -> bool {
    match pattern.split_first() {
        None => text.is_empty(),
        Some(('*', rest)) => (0..=text.len()).any(|i| glob_segment(rest, &text[i..])),
        Some(('?', rest)) => !text.is_empty() && glob_segment(rest, &text[1..]),
        Some(('[', rest)) => {
            // A `]` right after `[` or `[!` is a member, not the end.
            let skip = match rest {
                ['!', ']', ..] => 2,
                [']', ..] | ['!', ..] => 1,
                _ => 0,
            };
            let Some(end) = rest[skip..]
                .iter()
                .position(|&c| c == ']')
                .map(|i| i + skip)
            else {
                return text.first() == Some(&'[') && glob_segment(rest, &text[1..]);
            };
            let Some(&c) = text.first() else {
                return false;
            };
            let (negate, set) = match rest[..end].split_first() {
                Some(('!', set)) => (true, set),
                _ => (false, &rest[..end]),
            };
            let mut hit = false;
            let mut i = 0;
            while i < set.len() {
                if i + 2 < set.len() && set[i + 1] == '-' {
                    hit |= set[i] <= c && c <= set[i + 2];
                    i += 3;
                } else {
                    hit |= set[i] == c;
                    i += 1;
                }
            }
            hit != negate && glob_segment(&rest[end + 1..], &text[1..])
        }
        Some((&p, rest)) => text.first() == Some(&p) && glob_segment(rest, &text[1..]),
    }
}

/// Formatting written in content, found by its syntax (SPEC §5.5).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
enum Formatting {
    /// A scoped rule: `#rule question { .. }`.
    Rule(Span),
    /// A named argument of a call that is formatting if the callee is an
    /// element: `override`, a layout hint, or any field limited to a
    /// variant or target. The callee as written, the field, and the
    /// argument.
    Field(EcoString, EcoString, Span),
    /// A call of the callee, which is formatting if it is `styled`.
    Call(EcoString, Span),
}

/// The formatting a content file writes, by its syntax: what may be a local
/// override, before its callee is resolved.
#[salsa::tracked(returns(ref))]
fn content_formatting(db: &dyn Db, file: SourceFile) -> EcoVec<Formatting> {
    fn walk(node: &SyntaxNode, out: &mut EcoVec<Formatting>) {
        match node.kind() {
            SyntaxKind::ScopedRule => {
                out.push(Formatting::Rule(node.span()));
                return;
            }
            SyntaxKind::FuncCall => {
                if let Some(call) = node.cast::<ast::FuncCall<'_>>()
                    && let Some(callee) = callee_name(call.callee())
                {
                    out.push(Formatting::Call(callee.clone(), node.span()));
                    let mut named = Vec::new();
                    for arg in call.args().items() {
                        match arg {
                            ast::Arg::Named(arg) => named.push(arg),
                            // A dictionary spread into the call gives its
                            // pairs as named arguments, as written (#591).
                            ast::Arg::Spread(spread) => spread_pairs(spread.expr(), &mut named),
                            ast::Arg::Pos(_) => {}
                        }
                    }
                    for named in named {
                        let field = named.name().get().clone();
                        // A sizing hint is allowed as the instance's own
                        // size; limited to a variant or target, it is
                        // formatting that differs by build.
                        let sizing = SIZING_HINTS.contains(&field.as_str());
                        if field == "override"
                            || (LAYOUT_HINTS.contains(&field.as_str()) && !sizing)
                            || named.scope().is_some()
                        {
                            out.push(Formatting::Field(
                                callee.clone(),
                                field,
                                named.to_untyped().span(),
                            ));
                        }
                    }
                }
            }
            _ => {}
        }
        for child in node.children() {
            walk(child, out);
        }
    }
    let mut out = EcoVec::new();
    walk(file.source(db).root(), &mut out);
    out
}

/// The named pairs of a dictionary literal spread into a call
/// (`..(override: ov)`), and of the literals spread into it in turn. A
/// spread of anything else, such as a variable, is not seen, as a
/// variable holding an element is not (SPEC §5.5).
fn spread_pairs<'a>(expr: Expr<'a>, out: &mut Vec<ast::Named<'a>>) {
    match expr {
        Expr::Dict(dict) => {
            for item in dict.items() {
                match item {
                    ast::DictItem::Named(named) => out.push(named),
                    ast::DictItem::Spread(spread) => spread_pairs(spread.expr(), out),
                    ast::DictItem::Keyed(_) => {}
                }
            }
        }
        Expr::Parenthesized(inner) => spread_pairs(inner.expr(), out),
        _ => {}
    }
}

/// A callee as written, when it may name an element: `figure`,
/// `exam.question`.
fn callee_name(callee: Expr<'_>) -> Option<EcoString> {
    match callee {
        Expr::Ident(ident) => Some(ident.get().clone()),
        Expr::FieldAccess(access) => match access.target() {
            Expr::Ident(namespace) => {
                Some(eco_format!("{}.{}", namespace.get(), access.field().get()))
            }
            _ => None,
        },
        _ => None,
    }
}

/// The diagnostic for formatting in a strict file, if what was found is a
/// local override: its callee is an element. `sheet` says whether the
/// project's overrides sheet may hold id rules.
fn violation(
    db: &dyn Db,
    project: Project,
    found: &Formatting,
    severity: diag::Severity,
    sheet: bool,
) -> Option<Diagnostic> {
    // The element a callee names, as the evaluator's global scope finds
    // it: a built-in or qualified element, or a component's element by its
    // plain name, through the lockfile's bindings (SPEC §3.6).
    let element = |callee: &str| {
        let name = QualifiedName::new(callee)?;
        if crate::model::schema(db, project, &name).is_some() {
            return Some(name);
        }
        let host = component_host(db, project).as_ref()?;
        let resolved = host.element(&name).ok()?;
        Some(QualifiedName::qualified(
            resolved.component.manifest.namespace(),
            name.name.clone(),
        ))
    };
    let move_hint: EcoString = if sheet {
        "move it to a stylesheet: a rule for a class the element is given, or an id rule \
         (`#{label} { .. }`) in the overrides sheet"
            .into()
    } else {
        "move it to a stylesheet, as a rule for a class the element is given".into()
    };
    let (span, message) = match found {
        Formatting::Rule(span) => (
            *span,
            EcoString::from("a scoped rule is a local override, which strict mode does not allow"),
        ),
        Formatting::Call(callee, span) => {
            let name = element(callee)?;
            if !crate::style::is_styled(&name) {
                return None;
            }
            (
                *span,
                EcoString::from("`styled` is a local override, which strict mode does not allow"),
            )
        }
        Formatting::Field(callee, field, span) => {
            let name = element(callee)?;
            // A styled span is reported whole.
            if crate::style::is_styled(&name) {
                return None;
            }
            let what = if field == "override" {
                eco_format!("`override` of `{name}`")
            } else if SIZING_HINTS.contains(&field.as_str()) {
                eco_format!("`{field}` of `{name}`, limited to a variant or target,")
            } else if LAYOUT_HINTS.contains(&field.as_str()) {
                eco_format!("the layout hint `{field}` of `{name}`")
            } else {
                eco_format!("`{field}` of `{name}`, limited to a variant or target,")
            };
            (
                *span,
                eco_format!("{what} is a local override, which strict mode does not allow"),
            )
        }
    };
    let hint = match found {
        Formatting::Rule(_) => EcoString::from(
            "move the rule to a stylesheet; give the elements it styles a class, if it should \
             not style every one",
        ),
        Formatting::Call(..) => {
            EcoString::from("give the content an element or a class, and style it in a stylesheet")
        }
        Formatting::Field(..) => move_hint,
    };
    Some(
        Diagnostic::new(severity, span, message)
            .with_code(STRICT_MODE)
            .with_hint(hint),
    )
}

/// The class names a file writes that say how something looks, with the
/// spans they are written at: class arguments of calls in content
/// (`class: "red"`), class selectors in a stylesheet (`.red`).
#[salsa::tracked(returns(ref))]
fn content_classes(db: &dyn Db, file: SourceFile) -> EcoVec<(Span, EcoString)> {
    fn walk(node: &SyntaxNode, out: &mut EcoVec<(Span, EcoString)>) {
        match node.kind() {
            // A class field of a call; a dictionary's `class` key is no
            // class.
            SyntaxKind::Args => {
                for named in node.children().filter_map(|c| c.cast::<ast::Named<'_>>()) {
                    if named.name().get() != "class" {
                        continue;
                    }
                    // A string of names, or an array of them.
                    let strings: Vec<ast::Str<'_>> = match named.expr() {
                        Expr::Str(text) => vec![text],
                        Expr::Array(array) => array
                            .items()
                            .filter_map(|item| match item {
                                ast::ArrayItem::Pos(Expr::Str(text)) => Some(text),
                                _ => None,
                            })
                            .collect(),
                        _ => Vec::new(),
                    };
                    for text in strings {
                        for name in text.get().split_whitespace() {
                            out.push((text.to_untyped().span(), name.into()));
                        }
                    }
                }
            }
            SyntaxKind::ClassSelector => {
                let name: String = node
                    .children()
                    .filter(|c| c.kind() == SyntaxKind::Ident)
                    .map(|c| c.leaf_text().to_string())
                    .collect();
                if !name.is_empty() {
                    out.push((node.span(), name.into()));
                }
            }
            _ => {}
        }
        for child in node.children() {
            walk(child, out);
        }
    }
    let mut all = EcoVec::new();
    walk(file.source(db).root(), &mut all);
    all.into_iter()
        .filter(|(_, name)| is_presentational(name))
        .collect()
}

/// Words that say how something looks: colours, weights, styles and sizes.
const PRESENTATIONAL: &[&str] = &[
    "red",
    "green",
    "blue",
    "yellow",
    "orange",
    "purple",
    "pink",
    "black",
    "white",
    "grey",
    "gray",
    "brown",
    "bold",
    "italic",
    "underline",
    "underlined",
    "big",
    "bigger",
    "small",
    "smaller",
    "large",
    "larger",
    "tiny",
    "huge",
    "centered",
    "centred",
    "center",
    "centre",
    "uppercase",
];

/// Whether a class name says how something looks: it is, or has as a part
/// between hyphens or underscores, a word such as `red` or `bold`.
fn is_presentational(name: &str) -> bool {
    // Names of what text is, though their parts are words of looks.
    const TERMS: &[&str] = &["small-caps", "white-space"];
    if TERMS.contains(&name.to_ascii_lowercase().as_str()) {
        return false;
    }
    name.split(['-', '_'])
        .any(|part| PRESENTATIONAL.contains(&part.to_ascii_lowercase().as_str()))
}

fn presentational(span: Span, name: &str) -> Diagnostic {
    Diagnostic::warning(
        span,
        eco_format!("the class name `{name}` says how something looks, not what it is"),
    )
    .with_code(PRESENTATIONAL_CLASS)
    .with_hint("name the class after what the content is, such as `warning` or `key-term`")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs() {
        for (pattern, path, matches) in [
            ("questions/**", "questions/q1.fol", true),
            ("questions/**", "questions/a/b.fol", true),
            ("questions/**", "main.fol", false),
            ("questions/*.fol", "questions/q1.fol", true),
            ("questions/*.fol", "questions/a/q1.fol", false),
            ("q?.fol", "q1.fol", true),
            ("q?.fol", "q12.fol", false),
            ("q[0-9].fol", "q7.fol", true),
            ("q[!0-9].fol", "q7.fol", false),
            ("[]a]*.fol", "]x.fol", true),
            ("[!]a]*.fol", "]x.fol", false),
            ("[!]a]*.fol", "b.fol", true),
        ] {
            assert_eq!(glob(pattern, path), matches, "{pattern} {path}");
        }
    }

    #[test]
    fn presentational_names() {
        for (name, presentational) in [
            ("red", true),
            ("big-text", true),
            ("text_Bold", true),
            ("warning", false),
            ("key-term", false),
            ("small-caps", false),
            ("white-space", false),
        ] {
            assert_eq!(is_presentational(name), presentational, "{name}");
        }
    }
}
