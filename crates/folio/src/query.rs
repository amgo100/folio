//! Querying the elements of a build (SPEC §12.1): the elements of a
//! variant's document that a selector matches, with their fields and
//! resolved numbers, as `folio query` prints them
//! (`docs/query-json.md`).
//!
//! A query is written in the selector syntax of stylesheets (SPEC §5.1):
//! element names, qualified (`exam.question`) or not, classes, labels
//! (`#{q:ball}`), attribute tests (`[marks>=3]`), the pseudo-classes
//! `:first`, `:last`, `:nth(n)` and `:has(..)`, the descendant, child and
//! next-sibling combinators, and lists separated by commas. It matches as
//! a stylesheet rule's selector would, through the same matcher. Attribute
//! tests compare with literal values only, since a query has no
//! stylesheet whose tokens an expression could read (decision recorded:
//! D-74-4 = A): numbers, strings, booleans, `none`, words (read as
//! strings, as in stylesheets) and lengths in `pt`, `mm`, `cm`, `in` or
//! `em`, or percentages. Selectors name elements, not parts.
//!
//! A query matches on the document tree, as the style stage does, so
//! positions count elements a variant hides too, and reports the elements
//! the build shows after Select (SPEC §6.2), with the numbers Resolve gave
//! them: a mark scheme's answers are found in the mark scheme only, and a
//! question in a numbering group has the group's number.

use std::collections::HashMap;

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{Abs, Em, Location as Location2, Name, QualifiedName, Ratio, Scalar};
use folio_core::eval::{self, Content, Element, Length};
use folio_core::resolve::Target as ResolveTarget;
use folio_core::style::{
    AttrTest, CellPlace, Combinator, Compound, NodeName, NodeView, Position, Pseudo, Selector,
    Subject,
};
use folio_syntax::DiagSpan;
use folio_syntax::ast::{self, AstNode, StyleItem};
use serde::Serialize;

use crate::diag::{self, Files, Location};
use crate::{BuildKey, Diagnostic, Failed, World};

/// A compiled query: the selectors of `folio query <selector>`.
#[derive(Debug, Clone)]
pub struct Query {
    text: EcoString,
    selectors: Vec<Selector>,
    /// How many previous siblings a selector looks back through (`+`).
    prev: usize,
    /// Whether a selector tests a cell's place (`:nth-col(n)`, `:nth-row(n)`,
    /// `:header`): only then
    /// are the build's grids placed for it (#644).
    places: bool,
}

/// Why a query's text is not a query: an error in the command line, not
/// in the document.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct QueryError {
    /// What is wrong.
    pub message: EcoString,
    /// How to fix it, if there is a hint.
    pub hint: Option<EcoString>,
    /// The errors found hosting the project's components and the elements
    /// it declares, when there are any: they may be why a name is unknown,
    /// so the problem is the project's, not the query's.
    pub project: Vec<Diagnostic>,
}

impl QueryError {
    fn new(message: impl Into<EcoString>) -> Self {
        Self {
            message: message.into(),
            hint: None,
            project: Vec::new(),
        }
    }

    fn hint(mut self, hint: impl Into<EcoString>) -> Self {
        self.hint = Some(hint.into());
        self
    }
}

impl std::fmt::Display for QueryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for QueryError {}

impl Query {
    /// Compiles a query for the elements of `world`'s project: its
    /// built-in elements, those of its components and those it declares
    /// with `#element`, so the project's files are loaded first.
    ///
    /// When a name does not resolve and hosting the project's components
    /// or its own elements reported errors, those are in
    /// [`QueryError::project`].
    pub fn new(world: &World, text: &str) -> Result<Self, QueryError> {
        Self::compile(Some(world), text).map_err(|mut error| {
            let db = world.db();
            error.project =
                folio_core::db::component_host::accumulated::<folio_core::diag::Reported>(
                    db,
                    world.project(),
                )
                .into_iter()
                .map(|reported| reported.0.clone())
                .filter(Diagnostic::is_error)
                .collect();
            error
        })
    }

    /// Checks a query's form without a project: everything [`Query::new`]
    /// checks but the element names, which only a project's components and
    /// files declare. A front end checks this first, so that a query that
    /// is not one is reported as such whatever the project holds.
    pub fn check(text: &str) -> Result<(), QueryError> {
        Self::compile(None, text).map(drop)
    }

    fn compile(world: Option<&World>, text: &str) -> Result<Self, QueryError> {
        if text.trim().is_empty() {
            return Err(QueryError::new("the query is empty")
                .hint("name an element, such as `folio query question`"));
        }
        let root = folio_syntax::parse_stylesheet(&format!("{text} {{}}"));
        let invalid = || {
            QueryError::new(eco_format!("`{text}` is not a selector"))
                .hint("write it as a stylesheet rule's selector, such as `exam.question:first`")
        };
        if root.diagnosis().errors {
            return Err(invalid());
        }
        let sheet = root.cast::<ast::Stylesheet<'_>>().ok_or_else(invalid)?;
        let mut items = sheet.items();
        // One rule, with no declarations: the selector, and the braces
        // added after it.
        let (Some(StyleItem::Rule(rule)), None) = (items.next(), items.next()) else {
            return Err(invalid());
        };
        if rule.declarations().next().is_some() {
            return Err(invalid());
        }
        let compiler = Compiler { world };
        let mut selectors = Vec::new();
        let mut prev = 0;
        for selector in rule.selectors().iter() {
            let mut steps = EcoVec::new();
            for (combinator, compound) in selector.steps() {
                if combinator == Some(Combinator::NextSibling) {
                    prev += 1;
                }
                steps.push((combinator, compiler.compound(compound)?));
            }
            if steps.is_empty() {
                return Err(invalid());
            }
            selectors.push(Selector { steps });
        }
        if selectors.is_empty() {
            return Err(invalid());
        }
        Ok(Self {
            text: text.trim().into(),
            places: selectors.iter().any(|s| {
                s.steps
                    .iter()
                    .any(|(_, c)| c.pseudos.iter().any(tests_place))
            }),
            selectors,
            prev,
        })
    }

    /// The query's text.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Whether the query matches a node, whose view is `chain[0]`, with
    /// the views of its ancestors after it, nearest first.
    fn matches(&self, chain: &[&NodeView]) -> bool {
        self.selectors.iter().any(|s| s.matches(chain))
    }
}

/// Compiles the selectors of a query.
struct Compiler<'a> {
    /// The world whose elements names resolve to; `None` when only the
    /// form is checked, and any name is taken.
    world: Option<&'a World>,
}

impl Compiler<'_> {
    fn host(&self) -> Option<&folio_core::component::ComponentHost> {
        let world = self.world?;
        folio_core::db::component_host(world.db(), world.project()).as_ref()
    }

    fn compound(&self, compound: ast::CompoundSelector<'_>) -> Result<Compound, QueryError> {
        let mut parts: Vec<ast::SimpleSelector<'_>> = compound.parts().collect();
        let mut out = Compound::default();
        if let Some(ident) = compound.element() {
            let text = ident.get();
            // `exam.question` is a qualified name when `exam` is the
            // namespace of a component in use (SPEC §5.1).
            let qualified = match parts.first() {
                Some(ast::SimpleSelector::Class(class)) if self.is_namespace(text) => {
                    Some(QualifiedName {
                        namespace: Name::new(text),
                        name: Name::new(class.name().get()).ok_or_else(|| {
                            QueryError::new(eco_format!("`{}` is not a name", class.name().get()))
                        })?,
                    })
                }
                _ => None,
            };
            if qualified.is_some() {
                parts.remove(0);
            }
            out.name = Some(NodeName::Element(self.name(text, qualified)?));
        }
        for part in parts {
            match part {
                ast::SimpleSelector::Class(class) => out.classes.push(class.name().get().clone()),
                ast::SimpleSelector::Id(id) => out.label = Some(id.label().into()),
                ast::SimpleSelector::Attr(attr) => out.attrs.push(self.attr(attr)?),
                ast::SimpleSelector::Pseudo(pseudo) => out.pseudos.push(self.pseudo(pseudo)?),
            }
        }
        Ok(out)
    }

    /// Whether a name is the namespace of a component in use.
    fn is_namespace(&self, name: &str) -> bool {
        self.host().is_some_and(|h| {
            h.components()
                .any(|c| c.manifest.namespace().as_str() == name)
        })
    }

    /// Resolves an element name, as a stylesheet's selector resolves it.
    fn name(
        &self,
        text: &str,
        qualified: Option<QualifiedName>,
    ) -> Result<QualifiedName, QueryError> {
        let unknown = |name: &dyn std::fmt::Display| {
            QueryError::new(eco_format!("there is no element `{name}`")).hint(
                "a query names elements: built-in (`heading`), of a component in use \
                 (`question`, `exam.question`), or declared by the project with `#element`",
            )
        };
        if self.world.is_none() {
            if text == "page" {
                return Err(QueryError::new(
                    "pages are not elements, so a query cannot find them",
                ));
            }
            let name = Name::new(text).ok_or_else(|| unknown(&text))?;
            return Ok(qualified.unwrap_or_else(|| QualifiedName::unqualified(name)));
        }
        if let Some(qualified) = qualified {
            return match self.host().map(|h| h.element(&qualified)) {
                Some(Ok(_)) => Ok(qualified),
                Some(Err(error)) => Err(QueryError::new(eco_format!("{error}"))),
                None => Err(unknown(&qualified)),
            };
        }
        if text == "page" {
            return Err(QueryError::new(
                "pages are not elements, so a query cannot find them",
            ));
        }
        let name = Name::new(text).ok_or_else(|| unknown(&text))?;
        if folio_core::model::builtin(text).is_some() {
            return Ok(QualifiedName::unqualified(name));
        }
        match self
            .host()
            .map(|h| h.element(&QualifiedName::unqualified(name.clone())))
        {
            Some(Ok(resolved)) => Ok(QualifiedName::qualified(
                resolved.component.manifest.namespace(),
                name,
            )),
            Some(Err(error)) if error.reason != folio_core::component::Reason::Unknown => {
                Err(QueryError::new(eco_format!("{error}"))
                    .hint("qualify the name with its component's namespace, as `exam.question`"))
            }
            _ => match self.host().and_then(|h| {
                h.undeclared(
                    folio_core::component::Kind::Element,
                    &QualifiedName::unqualified(name.clone()),
                )
            }) {
                // An element of a first-party component the project does
                // not declare (D-1557-1).
                Some(undeclared) => Err(QueryError::new(
                    undeclared.message(Some(folio_core::component::Kind::Element), text),
                )
                .hint(undeclared.hint())),
                None => Err(unknown(&text)),
            },
        }
    }

    fn attr(&self, attr: ast::AttrSelector<'_>) -> Result<AttrTest, QueryError> {
        let field = attr.field().get().clone();
        let test = match (attr.op(), attr.value()) {
            (Some(op), Some(expr)) => Some((op, literal(expr)?)),
            _ => None,
        };
        Ok(AttrTest { field, test })
    }

    fn pseudo(&self, pseudo: ast::PseudoClass<'_>) -> Result<Pseudo, QueryError> {
        let name = pseudo.name().get().clone();
        let position = || match pseudo.position().and_then(|n| u32::try_from(n).ok()) {
            Some(n) if n >= 1 => Ok(n),
            _ => Err(QueryError::new(eco_format!("`:{name}(n)` counts from 1"))),
        };
        Ok(match name.as_str() {
            "first" => Pseudo::First,
            "last" => Pseudo::Last,
            "nth" => Pseudo::Nth(position()?),
            "has" => {
                let inner = pseudo.has().ok_or_else(|| {
                    QueryError::new("`:has(..)` names a child, such as `:has(answer)`")
                })?;
                let inner = self.compound(inner)?;
                // As the style stage allows (D-1342-1).
                let plain = |p: &Pseudo| matches!(p, Pseudo::Not(n) if n.pseudos.is_empty());
                if !inner.pseudos.iter().all(plain) {
                    return Err(QueryError::new(
                        "the child in `:has(..)` cannot have pseudo-classes, but for \
                         `:not(..)` without any",
                    ));
                }
                Pseudo::Has(Box::new(inner))
            }
            "not" => {
                let inner = pseudo.negated().ok_or_else(|| {
                    QueryError::new("`:not(..)` names what to leave out, such as `:not(.hard)`")
                })?;
                Pseudo::Not(Box::new(self.compound(inner)?))
            }
            // A cell's place, as the style stage finds it (#644).
            "nth-col" => Pseudo::NthCol(position()?),
            "nth-row" => Pseudo::NthRow(position()?),
            "header" => Pseudo::Header,
            "step" => {
                return Err(QueryError::new(
                    "`:step(..)` belongs to slides, which a query does not step through",
                ));
            }
            other => {
                return Err(
                    QueryError::new(eco_format!("unknown pseudo-class `:{other}`"))
                        .hint("a query takes `:first`, `:last`, `:nth(n)`, `:nth-col(n)`, `:nth-row(n)`, `:header`, `:has(..)` and `:not(..)`"),
                );
            }
        })
    }
}

/// Whether a pseudo-class tests a cell's place, in a `:not` too.
fn tests_place(pseudo: &Pseudo) -> bool {
    match pseudo {
        Pseudo::NthCol(_) | Pseudo::NthRow(_) | Pseudo::Header => true,
        Pseudo::Not(inner) => inner.pseudos.iter().any(tests_place),
        _ => false,
    }
}

/// The value of an attribute test: a literal (D-74-4).
fn literal(expr: ast::Expr<'_>) -> Result<eval::Value, QueryError> {
    let not_literal = || {
        QueryError::new(eco_format!(
            "`{}` is not a literal value, which an attribute test in a query compares with",
            expr.to_untyped().full_text()
        ))
        .hint("compare with a number, a string, a boolean, `none`, a word or a length, as `[marks>=3]`")
    };
    Ok(match expr {
        ast::Expr::None(_) => eval::Value::None,
        ast::Expr::Bool(v) => eval::Value::Bool(v.get()),
        ast::Expr::Int(v) => eval::Value::Int(v.get()),
        ast::Expr::Float(v) => eval::Value::Float(Scalar::new(v.get())),
        ast::Expr::Str(v) => eval::Value::Str(v.get()),
        // `[difficulty=extension]` compares with a string, as in
        // stylesheets.
        ast::Expr::Ident(v) => eval::Value::Str(v.get().clone()),
        ast::Expr::Numeric(v) => {
            let (value, unit) = v.get();
            numeric(value, unit).ok_or_else(not_literal)?
        }
        ast::Expr::Unary(unary) if unary.op() == ast::UnOp::Neg => match literal(unary.expr())? {
            eval::Value::Int(v) => eval::Value::Int(v.checked_neg().ok_or_else(not_literal)?),
            eval::Value::Float(v) => eval::Value::Float(Scalar::new(-v.get())),
            eval::Value::Length(Length { abs, em, rem }) => eval::Value::Length(Length {
                abs: Abs::pt(-abs.to_pt()),
                em: Em::new(-em.get()),
                rem: Em::new(-rem.get()),
            }),
            eval::Value::Ratio(v) => eval::Value::Ratio(Ratio::new(-v.get())),
            _ => return Err(not_literal()),
        },
        _ => return Err(not_literal()),
    })
}

/// A length or a ratio, as the evaluator reads the literal.
fn numeric(value: f64, unit: ast::Unit) -> Option<eval::Value> {
    use ast::Unit;
    Some(match unit {
        Unit::Pt => eval::Value::Length(Length::abs(Abs::pt(value))),
        Unit::Mm => eval::Value::Length(Length::abs(Abs::mm(value))),
        Unit::Cm => eval::Value::Length(Length::abs(Abs::cm(value))),
        Unit::In => eval::Value::Length(Length::abs(Abs::inches(value))),
        Unit::Em => eval::Value::Length(Length::em(Em::new(value))),
        Unit::Rem => eval::Value::Length(Length::rem(Em::new(value))),
        Unit::Percent => eval::Value::Ratio(Ratio::new(value / 100.0)),
        _ => return None,
    })
}

/// An element that a query matched.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Match {
    /// The element's name, qualified when a component provides it:
    /// `exam.question`, `heading`.
    pub element: String,
    /// Its label, without angle brackets, if it has one.
    pub label: Option<String>,
    /// Its classes.
    pub classes: Vec<String>,
    /// The number it shows, formatted by its `numbering`, if it has one:
    /// `"1"`, `"(a)"`.
    pub number: Option<String>,
    /// The counter that numbers it, if it is numbered: `exam.question`.
    pub counter: Option<String>,
    /// The counter's values for it, as Resolve counted them: `[1, 2]` for
    /// heading 1.2. A counter that counts within another element starts
    /// again in each, so part (b) of any question has `[2]`. Empty when it
    /// is not numbered.
    pub values: Vec<u64>,
    /// Its fields other than the body, `class` and those that are `none`,
    /// and the fields its component computes (D-477-1), as JSON: content
    /// as its plain text, lengths and other values that JSON has no type
    /// for as their source text (`"12pt"`).
    pub fields: serde_json::Map<String, serde_json::Value>,
    /// The plain text of its body.
    pub text: String,
    /// Where it is written; `None` when it comes from no file, such as an
    /// element a template made.
    pub location: Option<Location>,
}

/// What a query found in a build.
#[derive(Debug, Clone, PartialEq)]
pub struct Queried {
    /// The elements matched, in document order; `None` when the document
    /// could not be styled, as the diagnostics explain.
    pub matches: Option<Vec<Match>>,
    /// The problems found on the way to the build's resolved tree: those
    /// that [`check`](crate::check) reports for the build up to Resolve.
    pub diagnostics: EcoVec<Diagnostic>,
    /// For each match, how many matches the document tree holds it in: 0
    /// for a question, 1 for its part (`folio::contributions`).
    pub(crate) depths: Vec<usize>,
    /// For each match, its instance (`folio::outputs`).
    pub(crate) instances: Vec<Location2>,
}

impl Queried {
    /// Whether any diagnostic is an error.
    pub fn has_errors(&self) -> bool {
        self.diagnostics.iter().any(Diagnostic::is_error)
    }
}

/// Runs a query on a build of the world's document: the elements of the
/// tree the build shows that `query` matches, with the numbers Resolve
/// gave them. Fails as the stage functions fail ([`Failed`]): when an
/// edit cancels it, or, in a long-lived world, when a query panics.
pub fn run(world: &World, build: &BuildKey, query: &Query) -> Result<Queried, Failed> {
    crate::stage(world, || run_in(world, build, query))
}

/// [`run`], letting cancellation and panics unwind: for a caller that is
/// a stage itself.
pub(crate) fn run_in(world: &World, build: &BuildKey, query: &Query) -> Queried {
    {
        let db = world.db();
        let key = folio_core::db::Build::versioned(
            db,
            world.project(),
            build.target,
            build.variant.clone(),
            build.version.clone(),
        );
        let resolved = folio_core::pipeline::resolve_counters(db, key).as_ref();
        let mut diagnostics = crate::own(
            world,
            key,
            crate::collect(folio_core::pipeline::resolve_counters::accumulated::<
                folio_core::diag::Reported,
            >(db, key)),
        );
        match &build.version {
            Some(version) => diagnostics.extend(crate::version_pairing(
                world,
                build.variant.as_ref(),
                version,
            )),
            None => diagnostics.extend(crate::pairing(world, build.variant.as_ref())),
        }
        let matches = resolved.and_then(|resolved| {
            // Selectors match on the document tree, as the style stage
            // matches them, so positions and previous siblings count what
            // the variant hides too; what is reported is what it shows.
            let full = folio_core::model::document(
                db,
                world.project(),
                build.variant.clone(),
                build.version.clone(),
            )
            .as_ref()?;
            let shown_root = folio_core::pipeline::selected_root(db, key)?;
            let mut shown = HashMap::new();
            collect_shown(Child::Element(shown_root), &mut shown);
            let mut copies: HashMap<_, Vec<_>> = HashMap::new();
            let mut order = HashMap::new();
            if let Some(selected) = folio_core::pipeline::select(db, key) {
                for (i, &(written, copy)) in selected.copies.iter().enumerate() {
                    order.insert(copy, i);
                    copies.entry(written).or_default().push(copy);
                }
            }
            // Where the style stage placed the build's grid blocks, which
            // `:nth-col(n)`, `:nth-row(n)` and `:header` test.
            let places = if query.places {
                folio_core::style::cell_places(db, key)
                    .iter()
                    .copied()
                    .collect()
            } else {
                HashMap::new()
            };
            let mut walk = Walk {
                world,
                build: key,
                query,
                resolution: &resolved.resolution,
                shown,
                copies,
                places,
                out: Vec::new(),
                depths: Vec::new(),
                instances: Vec::new(),
                within: 0,
                too_large: Default::default(),
                budget: std::cell::Cell::new(MAX_JSON_ITEMS),
            };
            // What generators draw is matched where the style stage
            // styles it (SPEC §3.2).
            let drawn = folio_core::style::styles(db, key)
                .as_ref()
                .and_then(|s| s.document.clone());
            let root = Child::Element(drawn.as_deref().unwrap_or(&full.root));
            let view = walk.view(&[root], 0);
            walk.visit(root, &mut vec![view]);
            let mut found: Vec<_> = walk
                .out
                .into_iter()
                .zip(walk.depths)
                .zip(walk.instances)
                .collect();
            // The elements of a collection come entry by entry.
            for run in
                found.chunk_by_mut(|(_, a), (_, b)| order.contains_key(a) && order.contains_key(b))
            {
                run.sort_by_key(|(_, instance)| order.get(instance).copied());
            }
            let ((out, depths), instances): ((Vec<_>, Vec<_>), Vec<_>) = found.into_iter().unzip();
            Some((out, depths, instances, walk.too_large.into_inner()))
        });
        let mut depths = Vec::new();
        let mut instances = Vec::new();
        let matches = matches.map(|(matches, found, located, too_large)| {
            depths = found;
            instances = located;
            for (span, key) in too_large {
                diagnostics.push(Diagnostic::warning(
                    span,
                    eco_format!(
                        "the field `{key}` is too large to write, so the query writes it as \
                         \"{TOO_LARGE}\""
                    ),
                ));
            }
            matches
        });
        Queried {
            matches,
            diagnostics,
            depths,
            instances,
        }
    }
}

/// A node of the tree a selector sees: an element, or a part (a content
/// field other than the body) with the elements in it.
#[derive(Copy, Clone)]
enum Child<'a> {
    Element(&'a Element),
    Part(&'a str, &'a Content),
}

impl<'a> Child<'a> {
    /// The children of a node: an element's body elements, and a part for
    /// each of its other content fields, in the order of its fields, as
    /// the style stage sees them.
    fn children(self) -> Vec<Child<'a>> {
        match self {
            Self::Element(element) => {
                let mut out = Vec::new();
                for (key, value) in element.fields.iter() {
                    let eval::Value::Content(content) = value else {
                        continue;
                    };
                    if key == "body" {
                        out.extend(elements(content).map(Child::Element));
                    } else if Name::new(key).is_some() {
                        out.push(Child::Part(key, content));
                    }
                }
                out
            }
            Self::Part(_, content) => elements(content).map(Child::Element).collect(),
        }
    }

    /// What selectors see of the node itself.
    fn subject(self) -> Subject {
        match self {
            Self::Element(element) => {
                let classes = match element.field("class") {
                    Some(eval::Value::Array(items)) => items
                        .iter()
                        .filter_map(|v| match v {
                            eval::Value::Str(s) => Some(s.clone()),
                            _ => None,
                        })
                        .collect(),
                    _ => EcoVec::new(),
                };
                let mut fields: Vec<_> = element
                    .fields
                    .iter()
                    .filter_map(|(k, v)| Some((k.clone(), folio_core::style::Attr::of(v)?)))
                    .collect();
                fields.sort_by(|a, b| a.0.cmp(&b.0));
                Subject {
                    name: NodeName::Element(element.name.clone()),
                    classes,
                    label: element.label.clone(),
                    fields: fields.into_iter().collect(),
                }
            }
            Self::Part(name, _) => Subject {
                name: NodeName::Part(Name::new(name).expect("parts are named by identifiers")),
                classes: EcoVec::new(),
                label: None,
                fields: EcoVec::new(),
            },
        }
    }
}

/// The elements of content as selectors see them: a number or a date a
/// script shows (`script-number`, `script-date`) is seen as the text it
/// shows, so it is no element's sibling or child, and a query does not
/// list it (D-648-1, #716).
fn elements(content: &Content) -> impl Iterator<Item = &Element> {
    content.nodes().iter().filter_map(|node| match node {
        eval::Node::Element(element)
            if !(element.name.namespace.is_none()
                && matches!(element.name.name.as_str(), SCRIPT_NUMBER | SCRIPT_DATE)) =>
        {
            Some(element)
        }
        _ => None,
    })
}

/// The name of the element a number a script shows becomes (SPEC §4.4).
const SCRIPT_NUMBER: &str = "script-number";

/// The field that names the instance an entry of a list is for, which
/// the document model gives it for its own use (D-1328-1).
const LIST_ENTRY: &str = "list-entry";

/// The field that names the collection a cell printed by a `#collected` is
/// in, for the document model's own use too (D-1335-1).
const COLLECTED_ROW: &str = "collected-row";

/// The element a date a script shows in markup is (#716).
const SCRIPT_DATE: &str = "script-date";

/// A walk of a build's tree that collects the elements a query matches.
struct Walk<'a> {
    world: &'a World,
    /// The build queried, whose numbering group computed fields read.
    build: folio_core::db::Build<'a>,
    query: &'a Query,
    resolution: &'a folio_core::resolve::Resolution,
    /// The elements the build shows, after Select, by location.
    shown: HashMap<Location2, &'a Element>,
    /// The copies printed of each element in the body of a `#collected`,
    /// one for each entry (SPEC §6.2).
    copies: HashMap<Location2, Vec<Location2>>,
    /// Where each block of a grid starts, as the style stage placed it, by
    /// location: what `:nth-col(n)`, `:nth-row(n)` and `:header` test (#644).
    places: HashMap<Location2, CellPlace>,
    out: Vec<Match>,
    /// How many matches the tree holds each of `out` in.
    depths: Vec<usize>,
    /// The instance of each of `out`.
    instances: Vec<Location2>,
    /// How many matches hold the node visited.
    within: usize,
    /// The elements one of whose fields was too large to write, with the
    /// field (D-735-1).
    too_large: std::cell::RefCell<Vec<(folio_syntax::Span, EcoString)>>,
    /// The JSON items the fields may still write ([`MAX_JSON_ITEMS`]).
    budget: std::cell::Cell<u64>,
}

/// The most items the fields of a build's matches may write as JSON:
/// lists, dictionaries and the values in them, each counted every time it
/// is written. A value shares its parts, so `a = (a, a)` forty times would
/// write 2^40 items, and many elements can share one value; a field that
/// would pass what is left of this is written as [`TOO_LARGE`] (D-735-1).
const MAX_JSON_ITEMS: u64 = 1_000_000;

/// What a field too large to write is written as.
const TOO_LARGE: &str = "<value too large to write>";

/// Whether a value writes at most `budget` items as JSON, counting each
/// shared part every time it is written, and stopping as soon as it is
/// over: the work is bounded by the budget too.
fn fits(value: &eval::Value, budget: &mut u64) -> bool {
    if *budget == 0 {
        return false;
    }
    *budget -= 1;
    match value {
        eval::Value::Array(items) => items.iter().all(|v| fits(v, budget)),
        eval::Value::Dict(dict) => dict.iter().all(|(_, v)| fits(v, budget)),
        _ => true,
    }
}

/// Collects the elements of a tree by location.
fn collect_shown<'a>(node: Child<'a>, out: &mut HashMap<Location2, &'a Element>) {
    if let Child::Element(element) = node {
        out.insert(element.location, element);
    }
    for child in node.children() {
        collect_shown(child, out);
    }
}

impl Walk<'_> {
    /// Visits `node`, whose view is the first of `chain`, which holds the
    /// views of its ancestors after it, outermost last, and its children.
    fn visit(&mut self, node: Child<'_>, chain: &mut Vec<NodeView>) {
        let mut matched = false;
        if let Child::Element(element) = node {
            let views: Vec<&NodeView> = chain.iter().rev().collect();
            if self.query.matches(&views) {
                let own = std::slice::from_ref(&element.location);
                let printed = match self.copies.get(&element.location) {
                    Some(copies) if !self.shown.contains_key(&element.location) => &copies[..],
                    _ => own,
                };
                let printed: Vec<_> = printed
                    .iter()
                    .filter_map(|&location| Some((location, *self.shown.get(&location)?)))
                    .collect();
                if !printed.is_empty() {
                    // A component's computed fields are computed from the
                    // documents as written, as templates read them (D-477-1,
                    // D-794-1).
                    let names = self.computed_names(element);
                    let computed = folio_core::aggregate::computed_fields(
                        self.world.db(),
                        self.build,
                        element,
                        &names,
                    );
                    for (location, shown) in printed {
                        self.out.push(self.matched(shown, &computed));
                        self.depths.push(self.within);
                        self.instances.push(location);
                    }
                    matched = true;
                }
            }
        }
        self.within += usize::from(matched);
        let children = node.children();
        for i in 0..children.len() {
            let view = self.view(&children, i);
            chain.push(view);
            self.visit(children[i], chain);
            chain.pop();
        }
        self.within -= usize::from(matched);
    }

    /// The view of child `i` of `siblings`: its position and previous
    /// siblings among the body's elements (SPEC §5.1), and its children.
    /// Script numbers are not among them ([`elements`], D-648-1).
    fn view(&self, siblings: &[Child<'_>], i: usize) -> NodeView {
        self.view_with(siblings, i, true)
    }

    /// [`view`](Self::view), with previous siblings only if `prev`: as the
    /// style stage sees them, those of a previous sibling are not seen.
    fn view_with(&self, siblings: &[Child<'_>], i: usize, prev: bool) -> NodeView {
        let is_element = |c: &Child<'_>| matches!(c, Child::Element(_));
        let body = match siblings.iter().position(is_element) {
            Some(start) => {
                start
                    ..siblings
                        .iter()
                        .rposition(is_element)
                        .map_or(start, |e| e + 1)
            }
            None => 0..0,
        };
        let (pos, prev) = if body.contains(&i) {
            let pos = Position {
                first: i == body.start,
                last: i + 1 == body.end,
                index: u32::try_from(i - body.start + 1).unwrap_or(u32::MAX),
                cell: match siblings[i] {
                    Child::Element(element) => {
                        let place = self.places.get(&element.location);
                        place.copied().unwrap_or_default()
                    }
                    Child::Part(..) => CellPlace::default(),
                },
                ..Position::default()
            };
            let count = if prev { self.query.prev } else { 0 };
            let prev = (1..=count)
                .filter_map(|k| i.checked_sub(k).filter(|&j| j >= body.start))
                .map(|j| self.view_with(siblings, j, false))
                .collect();
            (pos, prev)
        } else {
            (Position::default(), EcoVec::new())
        };
        NodeView {
            subject: siblings[i].subject(),
            pos,
            prev,
            children: siblings[i].children().iter().map(|c| c.subject()).collect(),
        }
    }

    /// The names of the fields the component of `element` computes for it.
    fn computed_names(&self, element: &Element) -> Vec<Name> {
        let Some(namespace) = &element.name.namespace else {
            return Vec::new();
        };
        folio_core::db::component_host(self.world.db(), self.world.project())
            .as_ref()
            .and_then(|host| {
                host.components()
                    .find(|c| c.manifest.namespace() == *namespace)
            })
            .map(|component| {
                component
                    .declarations
                    .computed_fields
                    .iter()
                    .filter(|d| d.element == element.name.name)
                    .map(|d| d.name.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    fn matched(&self, element: &Element, computed: &[(Name, eval::Value)]) -> Match {
        let number = self
            .resolution
            .number(ResolveTarget::element(element.location));
        let classes = match element.field("class") {
            Some(eval::Value::Array(items)) => items
                .iter()
                .filter_map(|v| match v {
                    eval::Value::Str(s) => Some(s.to_string()),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        };
        let computed = computed
            .iter()
            .filter(|(name, _)| element.field(name.as_str()).is_none())
            .map(|(name, value)| (EcoString::from(name.as_str()), value));
        let fields = element
            .fields
            .iter()
            .map(|(key, value)| (key.clone(), value))
            .chain(computed)
            .filter(|(key, value)| {
                !matches!(key.as_str(), "body" | "class" | LIST_ENTRY | COLLECTED_ROW)
                    && !eval::is_core_field(key)
                    && **value != eval::Value::None
            })
            .map(|(key, value)| {
                let mut left = self.budget.get();
                if fits(value, &mut left) {
                    self.budget.set(left);
                    (key.to_string(), self.json(value))
                } else {
                    self.too_large
                        .borrow_mut()
                        .push((element.span, key.clone()));
                    (key.to_string(), serde_json::Value::String(TOO_LARGE.into()))
                }
            })
            .collect();
        let text = match element.field("body") {
            Some(eval::Value::Content(content)) => self.text(content),
            _ => String::new(),
        };
        let location = diag::locate(self.world, DiagSpan::from_span(element.span, None)).map(
            |mut location| {
                let start = self.world.text_start(location.id);
                location.bytes = location.bytes.start + start..location.bytes.end + start;
                location
            },
        );
        Match {
            element: element.name.to_string(),
            label: element.label.as_ref().map(|l| l.to_string()),
            classes,
            number: number
                .and_then(|n| n.number.as_ref())
                .map(|n| n.to_string()),
            counter: number.map(|n| n.counter.to_string()),
            values: number.map(|n| n.values.to_vec()).unwrap_or_default(),
            fields,
            text,
            location,
        }
    }
}

impl Walk<'_> {
    /// A field's value as JSON (see [`Match::fields`]).
    fn json(&self, value: &eval::Value) -> serde_json::Value {
        use serde_json::Value as J;
        match value {
            eval::Value::None => J::Null,
            eval::Value::Bool(v) => J::Bool(*v),
            eval::Value::Int(v) => J::from(*v),
            eval::Value::Float(v) => {
                serde_json::Number::from_f64(v.get()).map_or(J::Null, J::Number)
            }
            eval::Value::Str(v) | eval::Value::Label(v) => J::String(v.to_string()),
            eval::Value::Content(content) => J::String(self.text(content)),
            eval::Value::Array(items) => J::Array(items.iter().map(|v| self.json(v)).collect()),
            eval::Value::Dict(dict) => J::Object(
                dict.iter()
                    .map(|(k, v)| (k.to_string(), self.json(v)))
                    .collect(),
            ),
            other => J::String(source_form(other)),
        }
    }

    /// The plain text of content: its text, each formula as it is written
    /// (`$v = f lambda$`), and the text of the content fields of the
    /// elements in it, with one space between words, blocks and formulas.
    fn text(&self, content: &Content) -> String {
        let mut out = String::new();
        self.write_text(content, &mut out);
        out.trim_end_matches(' ').to_owned()
    }

    fn write_text(&self, content: &Content, out: &mut String) {
        for node in eval::read_nodes(content.nodes()) {
            match node {
                eval::Node::Text { text, .. } => out.push_str(text),
                eval::Node::Space(_) | eval::Node::Linebreak(_) | eval::Node::Parbreak(_) => {
                    space(out);
                }
                eval::Node::Quote { double, .. } => out.push(if *double { '"' } else { '\'' }),
                eval::Node::Element(element) => {
                    let block = element.kind != folio_component::ElementKind::Inline;
                    if block {
                        space(out);
                    }
                    if element.name.namespace.is_none() && element.name.name.as_str() == "math" {
                        out.push_str(&self.source_text(element.span));
                    } else {
                        for (_, value) in element.fields.iter() {
                            if let eval::Value::Content(inner) = value {
                                self.write_text(inner, out);
                            }
                        }
                    }
                    if block {
                        space(out);
                    }
                }
                eval::Node::Slot(slot) => self.write_text(&slot.body, out),
                eval::Node::Rule(_) => {}
            }
        }
    }
}

/// Separates what follows in plain text by one space: none at the start,
/// and none after a space already there.
fn space(out: &mut String) {
    if !out.is_empty() && !out.ends_with(' ') {
        out.push(' ');
    }
}

impl Walk<'_> {
    /// The source text a span covers, or nothing when it covers none.
    fn source_text(&self, span: folio_syntax::Span) -> String {
        let Some(location) = diag::locate(self.world, DiagSpan::from_span(span, None)) else {
            return String::new();
        };
        Files::source(self.world, location.id)
            .and_then(|source| source.text().get(location.bytes).map(str::to_owned))
            .unwrap_or_default()
    }
}

/// A value that JSON has no type for, as source code writes it: a number
/// with a unit as the shortest literal that evaluates to the value, so a
/// whole number has no decimal point (`12pt`, `60%`, `2fr`, `30deg`, as
/// `folio fmt` keeps them) and a ratio or angle no float noise (`29%`, not
/// `28.999999999999996%`); a colour, a date or a label as
/// [`eval::Value::repr`] writes it. Lengths are given in points (and em).
fn source_form(value: &eval::Value) -> String {
    use eval::Value as V;
    let plain = |v: f64| shortest(v, v, |x| x);
    match value {
        V::Length(length) => {
            // Each part that is not zero, in points, em and rem, the
            // absolute part alone where the others are zero.
            let mut out = String::new();
            let parts = [
                (length.abs.to_pt(), "pt", length.is_absolute()),
                (length.em.get(), "em", false),
                (length.rem.get(), "rem", false),
            ];
            for (value, unit, always) in parts {
                if value == 0.0 && !always {
                    continue;
                }
                if out.is_empty() {
                    out = format!("{}{unit}", plain(value));
                } else {
                    let sign = if value < 0.0 { '-' } else { '+' };
                    out += &format!(" {sign} {}{unit}", plain(value.abs()));
                }
            }
            out
        }
        // As a literal evaluates them: `29%` is 29 / 100, `30deg` is 30
        // turned to radians.
        V::Ratio(v) => format!("{}%", shortest(v.get(), v.get() * 100.0, |x| x / 100.0)),
        V::Fraction(v) => format!("{}fr", plain(v.get())),
        V::Angle(v) => format!("{}deg", shortest(v.0.get(), v.to_deg(), f64::to_radians)),
        V::Duration(v) => format!("{}s", plain(v.seconds())),
        other => other.repr().to_string(),
    }
}

/// The number before a unit: the decimal with the fewest digits after the
/// point that `back` turns into `stored`, where `shown` is `stored` in the
/// unit written (`12`, not `12.0`; `29` for a ratio of 0.29). A value no
/// decimal gives back is written as `shown` is, in full.
fn shortest(stored: f64, shown: f64, back: impl Fn(f64) -> f64) -> String {
    if shown.is_infinite() {
        return if shown > 0.0 {
            "inf".into()
        } else {
            "-inf".into()
        };
    }
    if !shown.is_finite() {
        return format!("{shown:?}");
    }
    for digits in 0..=17 {
        let text = format!("{shown:.digits$}");
        if text.parse::<f64>().is_ok_and(|x| back(x) == stored) {
            // `-0` is written `0`.
            return match text.as_str() {
                "-0" => "0".into(),
                _ => text,
            };
        }
    }
    format!("{shown:?}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_written_in_source_form() {
        use eval::Value as V;
        use folio_core::eval::{Angle, Duration, Fraction};
        // Every whole percentage and angle a literal gives is written back
        // as it was, without float noise (#601).
        for n in 0..=400 {
            let ratio = V::Ratio(Ratio::new(f64::from(n) / 100.0));
            assert_eq!(source_form(&ratio), format!("{n}%"));
            let angle = V::Angle(Angle(Scalar::new(f64::from(n).to_radians())));
            assert_eq!(source_form(&angle), format!("{n}deg"));
        }
        let ratio = V::Ratio(Ratio::new(12.5 / 100.0));
        assert_eq!(source_form(&ratio), "12.5%");
        let fraction = V::Fraction(Fraction(Scalar::new(1.5)));
        assert_eq!(source_form(&fraction), "1.5fr");
        let length = V::Length(Length {
            abs: Abs::pt(12.0),
            em: Em::new(-0.5),
            ..Length::default()
        });
        assert_eq!(source_form(&length), "12pt - 0.5em");
        let length = V::Length(Length {
            em: Em::new(0.5),
            rem: Em::new(-2.0),
            ..Length::default()
        });
        assert_eq!(source_form(&length), "0.5em - 2rem");
        assert_eq!(source_form(&V::Length(Length::abs(Abs::pt(0.0)))), "0pt");
        let duration = V::Duration(Duration(Scalar::new(250.0 / 1000.0)));
        assert_eq!(source_form(&duration), "0.25s");
    }

    fn world() -> World {
        World::new(
            "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\n\
             [components]\nexam = {}\n",
        )
        .unwrap()
    }

    #[test]
    fn rejects_what_is_not_a_selector() {
        let world = world();
        for text in [
            "",
            "  ",
            "heading {}",
            "heading { size: 1pt; } x",
            "heading { size: 1pt;",
            "heading; x",
            "heading[",
            "page",
            "nothing",
        ] {
            assert!(Query::new(&world, text).is_err(), "{text:?}");
        }
        assert!(Query::new(&world, "heading:step(2)").is_err());
        assert!(Query::new(&world, "heading:wobbly").is_err());
    }

    #[test]
    fn takes_literals_only() {
        let world = world();
        for text in [
            "heading[level=1]",
            "heading[level>=-1]",
            "heading[level!=none]",
            "heading[title=\"Forces\"]",
            "heading[kind=intro]",
            "heading[size>12pt]",
            "heading[ok=true]",
            "heading[x=1.5]",
            "heading[w=50%]",
        ] {
            assert!(Query::new(&world, text).is_ok(), "{text:?}");
        }
        let error = Query::new(&world, "heading[t=2s]").unwrap_err();
        assert!(error.message.contains("`2s` is not a literal"), "{error}");
        assert!(Query::new(&world, "heading[level=1+1]").is_err());
    }

    #[test]
    fn checks_the_form_without_a_project() {
        assert!(Query::check("tip > hint:first, exam.question[marks>=2]").is_ok());
        assert!(Query::check("tip[").is_err());
        assert!(Query::check("tip[t=2s]").is_err());
        assert!(Query::check("tip:step(1)").is_err());
        assert!(Query::check("page").is_err());
    }

    #[test]
    fn resolves_component_elements() {
        let world = world();
        assert!(Query::new(&world, "question").is_ok());
        assert!(Query::new(&world, "exam.question > exam.part:first").is_ok());
        assert!(Query::new(&world, "exam.nothing").is_err());
        assert!(Query::new(&world, "question, heading").is_ok());
    }
}
