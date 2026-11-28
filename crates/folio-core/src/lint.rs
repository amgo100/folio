//! Component lints (SPEC §3.2): each component in use reads the instances
//! of its own elements through an [`InstanceTree`] made from the document
//! tree, and the diagnostics its lints return are reported like the core's,
//! at the instances they point at.
//!
//! The core's lint `variant-condition` (SPEC §6.2) reads the syntax of the
//! content files a build reads: an `#if` that tests only which variant is
//! built, where content is written rather than generated, would be clearer
//! as an element the variant's stylesheet hides or as `#in-variant`.

use std::collections::HashMap;

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{
    BODY, Body, ElementSchema, FieldType, Instance, InstanceTree, LintDiagnostic, Location, Name,
    Part, Registered, Severity, Value as Plain,
};
use folio_syntax::ast::{self, AstNode, BinOp, Expr};
use folio_syntax::{Span, SyntaxKind, SyntaxNode};

use crate::db::{Build, Db, Project, SourceFile, build_files, component_host};
use crate::diag::{self, Diagnostic};
use crate::eval::{Content, Element, Node, Value};
use crate::model::document;

/// Runs the lints of the components a build uses, over its variant's
/// document tree, and reports what they find. The document tree is the same
/// for every target of a variant, so the lints run once per variant. A
/// build whose components declare no elements has nothing to lint, and
/// does not read the document tree here.
pub fn check_lints(db: &dyn Db, build: Build<'_>) {
    for &file in build_files(db, build) {
        if file.path(db).extension() == Some("fol") {
            for diagnostic in variant_conditions(db, file) {
                diag::report(db, diagnostic.clone());
            }
        }
    }
    let project = build.project(db);
    let linted = component_host(db, project)
        .as_ref()
        .is_some_and(|host| host.components().any(has_elements));
    if linted {
        lint_variant(
            db,
            project,
            build.variant(db).clone(),
            build.version(db).clone(),
        );
    }
}

/// The lint `variant-condition` over a content file (SPEC §6.2): a warning
/// at each `if` whose condition only compares `variant` with names and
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
/// either way round.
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
    let is_variant =
        |expr: Expr<'_>| matches!(expr, Expr::Ident(ident) if ident.as_str() == "variant");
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
    let listed = match op {
        // `in` a string tests for a substring, so only a list names
        // variants.
        BinOp::Eq | BinOp::Neq if is_variant(lhs) => name(rhs)?,
        BinOp::Eq | BinOp::Neq if is_variant(rhs) => name(lhs)?,
        BinOp::In | BinOp::NotIn if is_variant(lhs) => names(rhs)?,
        _ => return None,
    };
    // `variant in ()` names no variant: it is always false, not a choice
    // of variant.
    if listed.is_empty() {
        return None;
    }
    let quoted: Vec<String> = listed.iter().map(|n| format!("{n:?}")).collect();
    let hint = match (op, &listed[..]) {
        (BinOp::Eq | BinOp::In, [name]) => eco_format!(
            "write the content as `#in-variant({name:?})[..]`, or give it an element that \
             `@variant` rules in the stylesheet show or hide"
        ),
        (BinOp::Neq | BinOp::NotIn, [name]) => eco_format!(
            "write the content as `#except-variant({name:?})[..]`, or give it an element that \
             `@variant` rules in the stylesheet show or hide"
        ),
        _ => eco_format!(
            "give the content an element that `@variant {}` rules in the stylesheet show or \
             hide",
            listed.join(", ")
        ),
    };
    Some(
        Diagnostic::warning(
            binary.to_untyped().span(),
            eco_format!(
                "this `if` only tests whether the variant is {}, which the content can say \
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
/// elements does not walk its document tree for them.
fn has_elements(component: &Registered) -> bool {
    !crate::eval::is_project(component) && !component.declarations.elements.is_empty()
}

#[salsa::tracked]
fn lint_variant(db: &dyn Db, project: Project, variant: Option<Name>, version: Option<Name>) {
    let Some(host) = component_host(db, project).as_ref() else {
        return;
    };
    let Some(document) = document(db, project, variant, version) else {
        return;
    };
    for component in host.components().filter(|c| has_elements(c)) {
        let namespace = component.manifest.namespace();
        let mut spans = HashMap::new();
        let lint_reads = &component.declarations.lint_reads;
        let view = view(
            component,
            &document.root,
            &|field| lint_reads.reads(field),
            &mut spans,
        );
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
        .map(|component| component.lint(&view))
        .unwrap_or_default()
}

/// A lint diagnostic as the core reports it: at its instance's span, with
/// its code qualified by the component's namespace.
fn diagnostic(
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

/// What walking the document tree for one component needs.
struct Cx<'a> {
    component: &'a Registered,
    namespace: &'a Name,
    /// The span of each instance, to report diagnostics at.
    spans: &'a mut HashMap<Location, Span>,
    /// Which fields the view holds (SPEC §3.5): those the call reads.
    reads: &'a dyn Fn(&str) -> bool,
}

/// The view of a component's instances in a tree (SPEC §3.2), holding only
/// the fields `reads` accepts, and the span of each instance in `spans`.
pub(crate) fn view(
    component: &Registered,
    root: &Element,
    reads: &dyn Fn(&str) -> bool,
    spans: &mut HashMap<Location, Span>,
) -> InstanceTree {
    let namespace = component.manifest.namespace();
    let mut cx = Cx {
        component,
        namespace: &namespace,
        spans,
        reads,
    };
    InstanceTree::new(cx.in_element(root))
}

impl Cx<'_> {
    /// The component's instances in an element: the element itself if it
    /// is one, else those in its fields, in their order.
    fn in_element(&mut self, element: &Element) -> Vec<Instance> {
        if element.name.namespace.as_ref() == Some(self.namespace) {
            // An aggregate's element shows its value; it is not one of the
            // instances the aggregate reads (D-72-1).
            if self
                .component
                .aggregate_decl(element.name.name.as_str())
                .is_some()
            {
                return Vec::new();
            }
            return vec![self.instance(element)];
        }
        let mut out = Vec::new();
        for (_, value) in element.fields.iter() {
            self.in_value(value, &mut out);
        }
        out
    }

    /// The component's instances in a field's value, at any depth that no
    /// other instance of the component is between.
    fn in_value(&mut self, value: &Value, out: &mut Vec<Instance>) {
        match value {
            Value::Content(content) => out.extend(self.in_content(content)),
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

    fn in_content(&mut self, content: &Content) -> Vec<Instance> {
        let mut out = Vec::new();
        for node in content.nodes() {
            if let Node::Element(element) = node {
                out.extend(self.in_element(element));
            }
        }
        out
    }

    /// The view of one of the component's instances: its fields that are
    /// not content as plain values, and a part for each field that holds
    /// content. Every slot and content field its schema declares has a
    /// part, empty when the call left it out.
    fn instance(&mut self, element: &Element) -> Instance {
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
                    let children = self.in_content(content);
                    parts.push(Part::new(name, children).with_empty(content.is_empty()));
                }
                _ if !(self.reads)(key) => {}
                _ => {
                    if let Some(plain) = plain(value) {
                        fields.push((name, plain));
                    }
                }
            }
        }
        if let Some(schema) = self.component.element(element.name.name.as_str()) {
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
fn plain(value: &Value) -> Option<Plain> {
    Some(match value {
        Value::None => Plain::None,
        Value::Auto => Plain::Auto,
        Value::Bool(b) => Plain::Bool(*b),
        Value::Int(i) => Plain::Int(*i),
        Value::Float(f) => Plain::Number(*f),
        Value::Str(s) | Value::Label(s) => Plain::Str(s.clone()),
        Value::Length(length) if length.em.is_zero() => Plain::Length(length.abs),
        Value::Length(length) if length.abs.is_zero() => Plain::Em(length.em),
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
