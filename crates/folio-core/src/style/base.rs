//! Stylesheets compiled ahead of time (SPEC §5.1, #438): the core's base
//! stylesheet, and the default stylesheets of components that the crate
//! registering them hands over.
//!
//! Every build's cascade starts with the base stylesheet's rules, and with
//! those of the components' default sheets. Parsing and compiling them in
//! every process and world cost several percent of a cold compile, so
//! their rules are kept as Rust code instead: `base_rules.rs`, which
//! [`rust_of_rules`] writes from the rules that compiling `base.fsty` gives
//! ([`super::rules::base_from_source`]), and, outside the core, code that
//! [`rust_of_component_sheets`] writes from components' default sheets
//! ([`super::rules::component_sheets_from_source`]), which the crate that
//! registers the components hands to the core with
//! [`register_precompiled`]: `folio` does so for the first-party ones
//! (`first_party_sheets.rs`), so the core names no component (#1558). A
//! component's sheet is taken from there only when its text is the one
//! compiled, byte for byte; any other sheet is parsed and compiled as
//! before. The tests `base_rules` and `component_rules` in `folio-core`
//! check that the files agree with the sheets and that the sheets compile
//! without diagnostics; `FOLIO_BLESS=1` on them writes the files again.

use std::fmt::{self, Write as _};
use std::sync::RwLock;

use ecow::EcoString;
use folio_component::{Abs, Em, Name, QualifiedName, Scalar, Target};
use folio_syntax::Span;

use super::props::{PropId, Properties};
use super::rules::{Block, Decl, DeclValue, Origin, Priority, Rule, SheetRules, StateRule};
use super::selector::{AttrOp, AttrTest, Combinator, Compound, NodeName, Pseudo, Selector};
use super::value::Declared;
use crate::component::{ComponentHost, Reason};
use crate::db::Db;
use crate::diag::{self, Diagnostic};
use crate::eval::{self, Fraction, Length};

#[path = "base_rules.rs"]
mod generated;

/// The number of rules written in `base.fsty`, each with its selector
/// list: the source order the rules after them continue from.
pub(super) const ITEMS: u32 = generated::ITEMS;

/// The base stylesheet's compiled rules, as compiling `base.fsty` with
/// `host` gives them, with the properties of `props`. A name that is not a
/// built-in element resolves through the components in use first, as in
/// any project stylesheet, and only then names a part.
pub(super) fn rules(db: &dyn Db, props: &Properties, host: Option<&ComponentHost>) -> Vec<Rule> {
    let mut builder = Builder {
        db,
        props,
        host,
        origin: Origin::Base,
        offset: 0,
        variant: None,
        target: Some(Target::Pdf),
        targeted: false,
        out: Vec::new(),
        states: Vec::new(),
    };
    generated::rules(&mut builder);
    builder.out
}

/// A component's default stylesheet compiled ahead of time, as code that
/// [`rust_of_component_sheets`] writes: the crate that registers the
/// component hands it to the core with [`register_precompiled`], so the
/// core holds no component's rules (#1558).
#[doc(hidden)]
pub struct Precompiled {
    /// The name of the component whose sheet it is: its rules name that
    /// component's elements and properties.
    pub component: &'static str,
    /// The sheet's text, as the component gives it.
    pub text: &'static str,
    /// The number of its items that take a place in source order.
    pub items: u32,
    /// Builds its rules.
    pub rules: fn(&mut Builder<'_>),
}

impl fmt::Debug for Precompiled {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Precompiled")
            .field("items", &self.items)
            .finish_non_exhaustive()
    }
}

/// The precompiled default sheets handed to the core, in the order they
/// were handed.
static REGISTERED: RwLock<Vec<&'static [Precompiled]>> = RwLock::new(Vec::new());

/// Hands the core default stylesheets compiled ahead of time (#438, #1558):
/// a component whose sheet's text is one of them, byte for byte, takes its
/// rules from there instead of parsing and compiling the sheet. The rules
/// are the ones compiling the text gives, so whether they are handed
/// changes nothing but the time a cold compile takes. Handing the same
/// sheets again does nothing.
#[doc(hidden)]
pub fn register_precompiled(sheets: &'static [Precompiled]) {
    let mut registered = REGISTERED.write().unwrap_or_else(|e| e.into_inner());
    if !registered.iter().any(|s| std::ptr::eq(*s, sheets)) {
        registered.push(sheets);
    }
}

/// The default stylesheet of the component named `component` compiled
/// ahead of time, if its text is `text`.
pub(crate) fn precompiled(component: &str, text: &str) -> Option<&'static Precompiled> {
    let registered = REGISTERED.read().unwrap_or_else(|e| e.into_inner());
    registered
        .iter()
        .flat_map(|sheets| sheets.iter())
        .find(|sheet| sheet.component == component && sheet.text == text)
}

/// Whether the default stylesheet of the component named `component`, of
/// text `text`, is compiled ahead of time.
#[doc(hidden)]
pub fn is_precompiled(component: &str, text: &str) -> bool {
    precompiled(component, text).is_some()
}

/// The number of items of the base stylesheet that take a place in source
/// order: where the components' default sheets continue from.
#[doc(hidden)]
pub fn base_items() -> u32 {
    ITEMS
}

/// The rules of a component's precompiled default stylesheet for a build
/// of `variant` for `target`, their source order following `offset`: those
/// in no block and in the blocks that apply to the build. A build styled
/// without its target's overlays has no `target`, and no `@target` block
/// applies to it. With its rules on component states, and whether a block
/// for the target applied.
pub(super) fn component_rules(
    db: &dyn Db,
    props: &Properties,
    sheet: &Precompiled,
    offset: u32,
    variant: Option<&Name>,
    target: Option<Target>,
) -> (Vec<Rule>, Vec<StateRule>, bool) {
    let mut builder = Builder {
        db,
        props,
        host: None,
        origin: Origin::ComponentDefault,
        offset,
        variant,
        target,
        targeted: false,
        out: Vec::new(),
        states: Vec::new(),
    };
    (sheet.rules)(&mut builder);
    (builder.out, builder.states, builder.targeted)
}

/// What the generated code builds rules with.
#[doc(hidden)]
pub struct Builder<'a> {
    db: &'a dyn Db,
    props: &'a Properties,
    /// The components in use, which the base sheet's part names resolve
    /// through; `None` for a component's sheet, whose names never do.
    host: Option<&'a ComponentHost>,
    origin: Origin,
    /// The source order the rules' own orders follow.
    offset: u32,
    variant: Option<&'a Name>,
    /// The target whose `@target` blocks apply; `None` for none.
    target: Option<Target>,
    /// Whether a rule in an `@target` block applied.
    targeted: bool,
    out: Vec<Rule>,
    /// The rules on component states.
    states: Vec<StateRule>,
}

impl fmt::Debug for Builder<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Builder")
            .field("origin", &self.origin)
            .field("offset", &self.offset)
            .finish_non_exhaustive()
    }
}

impl Builder<'_> {
    /// A rule of source order `order`, with its declarations as property
    /// names and values.
    pub fn rule(&mut self, order: u32, selector: Selector, decls: Vec<(&str, Declared)>) {
        self.rule_in(&[], order, selector, decls);
    }

    /// A rule in `@variant` and `@target` blocks, as their kinds and
    /// names, outermost first: kept when every block applies to the build.
    pub fn rule_in(
        &mut self,
        blocks: &[(&str, &[&str])],
        order: u32,
        mut selector: Selector,
        decls: Vec<(&str, Declared)>,
    ) {
        if !blocks
            .iter()
            .all(|&(kind, names)| self.applies(kind, names))
        {
            return;
        }
        self.targeted |= blocks.iter().any(|&(kind, _)| kind == "target");
        if let Some(host) = self.host {
            let mut ignored = false;
            for (_, compound) in selector.steps.make_mut() {
                ignored |= !self.resolve(host, compound);
            }
            if ignored {
                return;
            }
        }
        let declarations = decls
            .into_iter()
            .map(|(name, value)| Decl {
                prop: self.prop(name),
                value: DeclValue::Value(value),
                span: Span::detached(),
            })
            .collect();
        self.out.push(Rule {
            priority: Priority {
                origin: self.origin,
                specificity: selector.specificity(),
                order: self.offset + order,
            },
            selector,
            declarations,
            span: Span::detached(),
            selector_span: Span::detached(),
        });
    }

    /// A rule in blocks, as [`Builder::rule_in`] makes it, that applies in
    /// component `states` (`timer-arc:warning`).
    pub fn state_rule_in(
        &mut self,
        blocks: &[(&str, &[&str])],
        order: u32,
        selector: Selector,
        states: &[&str],
        decls: Vec<(&str, Declared)>,
    ) {
        let before = self.out.len();
        self.rule_in(blocks, order, selector, decls);
        if self.out.len() == before {
            return;
        }
        let Some(mut rule) = self.out.pop() else {
            return;
        };
        // Each state counts as a pseudo-class does.
        let count = u16::try_from(states.len()).unwrap_or(u16::MAX);
        rule.priority.specificity.1 = rule.priority.specificity.1.saturating_add(count);
        self.states.push(StateRule {
            rule,
            states: states.iter().map(|s| name_of(s)).collect(),
        });
    }

    /// A rule in blocks, as [`Builder::rule_in`] makes it, that also
    /// declares render templates, such as a `trailer`: each the text of
    /// its declaration, parsed again.
    pub fn rule_with_templates(
        &mut self,
        blocks: &[(&str, &[&str])],
        order: u32,
        selector: Selector,
        decls: Vec<(&str, Declared)>,
        templates: Vec<(&str, &str)>,
    ) {
        let before = self.out.len();
        self.rule_in(blocks, order, selector, decls);
        if self.out.len() == before {
            return;
        }
        for (name, text) in templates {
            let sheet = folio_syntax::parse_stylesheet(&format!("x {{ {text} }}"));
            let Some(node) = find_declaration(&sheet) else {
                continue;
            };
            let prop = self.prop(name);
            let Some(rule) = self.out.get_mut(before) else {
                return;
            };
            rule.declarations.push(Decl {
                prop,
                value: DeclValue::Template(node),
                span: Span::detached(),
            });
        }
    }

    /// Whether a block applies to the build, as the cascade decides it.
    fn applies(&self, kind: &str, names: &[&str]) -> bool {
        match kind {
            "variant" => self
                .variant
                .is_some_and(|v| names.iter().any(|n| v.as_str() == *n)),
            "target" => names
                .iter()
                .any(|n| self.target.is_some() && Target::from_name(n) == self.target),
            _ => false,
        }
    }

    /// A property by its name, qualified (`exam.gap`) or not.
    fn prop(&self, name: &str) -> PropId {
        match name.split_once('.') {
            Some((namespace, name)) => self
                .props
                .find(&QualifiedName::qualified(name_of(namespace), name_of(name)))
                .expect("a property of a component in use"),
            None => self.props.builtin(name),
        }
    }
}

impl Builder<'_> {
    /// Resolves the part names of a compound through the components in
    /// use, as compiling the sheet does: a component's element of that name
    /// is the element; an ambiguous or unusable one ignores the rule, with
    /// a warning. Answers whether the rule stays.
    fn resolve(&self, host: &ComponentHost, compound: &mut Compound) -> bool {
        let mut keep = true;
        if let Some(NodeName::Part(name)) = &compound.name {
            match host.element(&QualifiedName::unqualified(name.clone())) {
                Ok(resolved) => {
                    compound.name = Some(NodeName::Element(QualifiedName::qualified(
                        resolved.component.manifest.namespace(),
                        name.clone(),
                    )));
                }
                Err(error) if error.reason != Reason::Unknown => {
                    diag::report(
                        self.db,
                        Diagnostic::warning(
                            Span::detached(),
                            ecow::eco_format!(
                                "{error} (in the base stylesheet); the rule is ignored"
                            ),
                        ),
                    );
                    keep = false;
                }
                Err(_) => {}
            }
        }
        for pseudo in compound.pseudos.make_mut() {
            if let Pseudo::Has(inner) = pseudo {
                keep &= self.resolve(host, inner);
            }
        }
        keep
    }
}

// The pieces the generated code is written with. Some serve values the
// base sheet does not hold today, so a change to it needs no new piece.

#[doc(hidden)]
pub fn sel(steps: Vec<(Option<Combinator>, Compound)>) -> Selector {
    Selector {
        steps: steps.into_iter().collect(),
    }
}

#[doc(hidden)]
pub fn el(name: &str) -> Option<NodeName> {
    Some(NodeName::Element(QualifiedName::unqualified(name_of(name))))
}

#[doc(hidden)]
pub fn qel(namespace: &str, name: &str) -> Option<NodeName> {
    Some(NodeName::Element(QualifiedName::qualified(
        name_of(namespace),
        name_of(name),
    )))
}

#[doc(hidden)]
pub fn part(name: &str) -> Option<NodeName> {
    Some(NodeName::Part(name_of(name)))
}

#[doc(hidden)]
pub fn compound(
    name: Option<NodeName>,
    classes: &[&str],
    label: Option<&str>,
    attrs: Vec<AttrTest>,
    pseudos: Vec<Pseudo>,
) -> Compound {
    Compound {
        name,
        classes: classes.iter().map(|c| EcoString::from(*c)).collect(),
        label: label.map(EcoString::from),
        attrs: attrs.into_iter().collect(),
        pseudos: pseudos.into_iter().collect(),
    }
}

#[doc(hidden)]
pub fn attr(field: &str, test: Option<(AttrOp, eval::Value)>) -> AttrTest {
    AttrTest {
        field: field.into(),
        test,
    }
}

#[doc(hidden)]
pub fn kw(word: &str) -> Declared {
    Declared::Keyword(name_of(word))
}

#[doc(hidden)]
pub fn val(value: eval::Value) -> Declared {
    Declared::Value(value)
}

#[doc(hidden)]
pub fn list(items: Vec<Declared>) -> Declared {
    Declared::List(items.into_iter().collect())
}

#[allow(dead_code, reason = "for values base.fsty may hold")]
#[doc(hidden)]
pub fn call(name: &str, args: Vec<Declared>) -> Declared {
    Declared::Call(name_of(name), args.into_iter().collect())
}

#[doc(hidden)]
pub fn len(pt: f64, em: f64) -> eval::Value {
    eval::Value::Length(Length {
        abs: Abs::pt(pt),
        em: Em::new(em),
        ..Length::default()
    })
}

#[allow(dead_code, reason = "for values base.fsty may hold")]
#[doc(hidden)]
pub fn len_rem(pt: f64, em: f64, rem: f64) -> eval::Value {
    eval::Value::Length(Length {
        abs: Abs::pt(pt),
        em: Em::new(em),
        rem: Em::new(rem),
    })
}

#[doc(hidden)]
pub fn str(text: &str) -> eval::Value {
    eval::Value::Str(text.into())
}

#[allow(dead_code, reason = "for values base.fsty may hold")]
#[doc(hidden)]
pub fn float(value: f64) -> eval::Value {
    eval::Value::Float(Scalar::new(value))
}

#[allow(dead_code, reason = "for values base.fsty may hold")]
#[doc(hidden)]
pub fn rgba(r: u8, g: u8, b: u8, a: u8) -> eval::Value {
    eval::Value::Color(folio_component::Color::rgba(r, g, b, a))
}

#[allow(dead_code, reason = "for values base.fsty may hold")]
#[doc(hidden)]
pub fn fr(value: f64) -> eval::Value {
    eval::Value::Fraction(Fraction(Scalar::new(value)))
}

fn name_of(text: &str) -> Name {
    Name::new(text).expect("a precompiled sheet names identifiers")
}

/// The Rust code of `base_rules.rs` for rules, in their order: what
/// `rules` builds them from. A rule that needs a value this cannot write
/// yet (a colour, say) is written as a call of `unsupported`, which does
/// not compile; the test that writes the file refuses to write such code,
/// so the generator is extended first.
pub fn rust_of_rules(rules: &[Rule], props: &Properties) -> String {
    let items = rules.iter().map(|r| r.priority.order).max().unwrap_or(0);
    let mut out = String::new();
    out.push_str(
        "// The base stylesheet's rules (`base.fsty`), compiled: written by the\n\
         // test `base_rules` of `folio-core` (see `base.rs`), not by hand.\n\
         // `FOLIO_BLESS=1 cargo test -p folio-core --test it base_rules::` writes it\n\
         // again.\n\n\
         #![allow(clippy::all)]\n\n\
         use super::*;\n\n",
    );
    let _ = writeln!(out, "pub(super) const ITEMS: u32 = {items};\n");
    out.push_str("#[rustfmt::skip]\npub(super) fn rules(b: &mut Builder<'_>) {\n");
    for rule in rules {
        let _ = writeln!(out, "    {}", rule_call(&[], rule, props));
    }
    out.push_str("}\n");
    out
}

/// The Rust code of components' default sheets, compiled, which the crate
/// that registers them hands to [`register_precompiled`]: `folio`'s
/// `first_party_sheets.rs`.
pub fn rust_of_component_sheets(sheets: &[SheetRules], props: &Properties) -> String {
    let mut out = String::new();
    out.push_str(
        "// The default stylesheets of the first-party components, compiled:\n\
         // written by the test `component_rules` of `folio-core` (see its\n\
         // `style/base.rs`), not by hand, and handed to the core when the\n\
         // components are registered. `FOLIO_BLESS=1 cargo test -p folio-core\n\
         // --test it component_rules::` writes it again.\n\n\
         #![allow(clippy::all)]\n\n\
         use folio_core::style::precompiled::*;\n\n",
    );
    out.push_str("#[rustfmt::skip]\npub(crate) const SHEETS: &[Precompiled] = &[\n");
    for (i, sheet) in sheets.iter().enumerate() {
        let _ = writeln!(
            out,
            "    Precompiled {{ component: {:?}, text: TEXT_{i}, items: {}, rules: sheet_{i} }},",
            sheet.component.as_str(),
            sheet.items
        );
    }
    out.push_str("];\n");
    for (i, sheet) in sheets.iter().enumerate() {
        let _ = writeln!(
            out,
            "\n// The default stylesheet of the component `{}`.\n#[rustfmt::skip]\nconst TEXT_{i}: &str = {:?};\n",
            sheet.component,
            sheet.text.as_str()
        );
        // A sheet without rules, such as one of comments only, does not
        // use its builder.
        let b = if sheet.rules.is_empty() && sheet.states.is_empty() {
            "_b"
        } else {
            "b"
        };
        let _ = writeln!(
            out,
            "#[rustfmt::skip]\nfn sheet_{i}({b}: &mut Builder<'_>) {{"
        );
        for (blocks, rule) in &sheet.rules {
            let _ = writeln!(out, "    {}", rule_call(blocks, rule, props));
        }
        for (blocks, state) in &sheet.states {
            let _ = writeln!(out, "    {}", state_call(blocks, state, props));
        }
        out.push_str("}\n");
    }
    out
}

/// Blocks as the code of a rule's call names them.
fn block_code(blocks: &[Block]) -> String {
    let blocks: Vec<String> = blocks
        .iter()
        .map(|(kind, names)| {
            let names: Vec<String> = names.iter().map(|n| format!("{:?}", n.as_str())).collect();
            format!("({:?}, &[{}])", kind.as_str(), names.join(", "))
        })
        .collect();
    format!("&[{}]", blocks.join(", "))
}

/// The call that builds a rule on component states in blocks.
fn state_call(blocks: &[Block], state: &StateRule, props: &Properties) -> String {
    let decls: Vec<String> = state
        .rule
        .declarations
        .iter()
        .map(|d| {
            let value = match &d.value {
                DeclValue::Value(value) => declared(value),
                DeclValue::Template(_) => "unsupported(\"a template\")".into(),
            };
            format!("({:?}, {value})", props.get(d.prop).name.to_string())
        })
        .collect();
    let states: Vec<String> = state
        .states
        .iter()
        .map(|s| format!("{:?}", s.as_str()))
        .collect();
    format!(
        "b.state_rule_in({}, {}, {}, &[{}], vec![{}]);",
        block_code(blocks),
        state.rule.priority.order,
        selector(&state.rule.selector),
        states.join(", "),
        decls.join(", ")
    )
}

/// The call that builds a rule in blocks.
fn rule_call(blocks: &[Block], rule: &Rule, props: &Properties) -> String {
    let mut decls: Vec<String> = Vec::new();
    // Render templates, such as a `trailer`, as the text of their
    // declarations, which the builder parses again.
    let mut templates: Vec<String> = Vec::new();
    for d in &rule.declarations {
        let name = props.get(d.prop).name.to_string();
        match &d.value {
            DeclValue::Value(value) => decls.push(format!("({name:?}, {})", declared(value))),
            DeclValue::Template(node) => {
                templates.push(format!("({name:?}, {:?})", node.full_text().as_str()));
            }
        }
    }
    let selector = selector(&rule.selector);
    let order = rule.priority.order;
    let decls = decls.join(", ");
    if !templates.is_empty() {
        return format!(
            "b.rule_with_templates({}, {order}, {selector}, vec![{decls}], vec![{}]);",
            block_code(blocks),
            templates.join(", ")
        );
    }
    if blocks.is_empty() {
        format!("b.rule({order}, {selector}, vec![{decls}]);")
    } else {
        format!(
            "b.rule_in({}, {order}, {selector}, vec![{decls}]);",
            block_code(blocks)
        )
    }
}

fn selector(selector: &Selector) -> String {
    let steps: Vec<String> = selector
        .steps
        .iter()
        .map(|(combinator, compound)| {
            let combinator = match combinator {
                None => "None".to_string(),
                Some(c) => format!("Some(Combinator::{c:?})"),
            };
            format!("({combinator}, {})", compound_code(compound))
        })
        .collect();
    format!("sel(vec![{}])", steps.join(", "))
}

fn compound_code(compound: &Compound) -> String {
    let name = match &compound.name {
        None => "None".to_string(),
        Some(NodeName::Element(q)) => match &q.namespace {
            None => format!("el({:?})", q.name.as_str()),
            Some(namespace) => format!("qel({:?}, {:?})", namespace.as_str(), q.name.as_str()),
        },
        Some(NodeName::Part(p)) => format!("part({:?})", p.as_str()),
        Some(other) => format!("unsupported({:?})", format!("{other:?}")),
    };
    let classes: Vec<String> = compound.classes.iter().map(|c| format!("{c:?}")).collect();
    let label = match &compound.label {
        None => "None".to_string(),
        Some(l) => format!("Some({l:?})"),
    };
    let attrs: Vec<String> = compound
        .attrs
        .iter()
        .map(|a| {
            let test = match &a.test {
                None => "None".to_string(),
                Some((op, value)) => format!("Some((AttrOp::{op:?}, {}))", value_code(value)),
            };
            format!("attr({:?}, {test})", a.field.as_str())
        })
        .collect();
    let pseudos: Vec<String> = compound
        .pseudos
        .iter()
        .map(|p| match p {
            Pseudo::First => "Pseudo::First".to_string(),
            Pseudo::Last => "Pseudo::Last".to_string(),
            Pseudo::Nth(n) => format!("Pseudo::Nth({n})"),
            Pseudo::NthCol(n) => format!("Pseudo::NthCol({n})"),
            Pseudo::Has(inner) => format!("Pseudo::Has(Box::new({}))", compound_code(inner)),
            Pseudo::Left => "Pseudo::Left".to_string(),
            Pseudo::Right => "Pseudo::Right".to_string(),
        })
        .collect();
    format!(
        "compound({name}, &[{}], {label}, vec![{}], vec![{}])",
        classes.join(", "),
        attrs.join(", "),
        pseudos.join(", ")
    )
}

fn declared(value: &Declared) -> String {
    match value {
        Declared::Value(v) => format!("val({})", value_code(v)),
        Declared::Keyword(k) => format!("kw({:?})", k.as_str()),
        Declared::List(items) => {
            let items: Vec<String> = items.iter().map(declared).collect();
            format!("list(vec![{}])", items.join(", "))
        }
        Declared::Call(name, args) => {
            let args: Vec<String> = args.iter().map(declared).collect();
            format!("call({:?}, vec![{}])", name.as_str(), args.join(", "))
        }
    }
}

fn value_code(value: &eval::Value) -> String {
    match value {
        eval::Value::None => "eval::Value::None".into(),
        eval::Value::Auto => "eval::Value::Auto".into(),
        eval::Value::Bool(b) => format!("eval::Value::Bool({b})"),
        eval::Value::Int(n) => format!("eval::Value::Int({n})"),
        eval::Value::Float(f) => format!("float({:?})", f.get()),
        eval::Value::Length(l) if l.rem.is_zero() => {
            format!("len({:?}, {:?})", l.abs.to_pt(), l.em.get())
        }
        eval::Value::Length(l) => format!(
            "len_rem({:?}, {:?}, {:?})",
            l.abs.to_pt(),
            l.em.get(),
            l.rem.get()
        ),
        eval::Value::Fraction(f) => format!("fr({:?})", f.0.get()),
        eval::Value::Str(s) => format!("str({:?})", s.as_str()),
        eval::Value::Color(c) => format!("rgba({}, {}, {}, {})", c.r, c.g, c.b, c.a),
        other => format!("unsupported({:?})", other.type_name()),
    }
}

/// The first declaration in a parsed stylesheet.
fn find_declaration(node: &folio_syntax::SyntaxNode) -> Option<folio_syntax::SyntaxNode> {
    if node.kind() == folio_syntax::SyntaxKind::Declaration {
        return Some(node.clone());
    }
    node.children().find_map(find_declaration)
}
