//! The core's base stylesheet, compiled ahead of time (SPEC §5.1, #438).
//!
//! Every build's cascade starts with the base stylesheet's rules. Parsing
//! and compiling `base.fsty` cost about 1.6% of a cold compile, paid by every
//! process, so its rules are kept as Rust code instead: `base_rules.rs`,
//! which [`rust_of_rules`] writes from the rules that compiling `base.fsty`
//! gives ([`super::rules::base_from_source`]). The test `base_rules` in
//! `folio-core` checks that the two agree and that the sheet compiles
//! without diagnostics; `FOLIO_BLESS=1 cargo test -p folio-core --test
//! base_rules` writes the file again after `base.fsty` changes.

use std::fmt::Write as _;

use ecow::EcoString;
use folio_component::{Abs, Em, Name, QualifiedName, Scalar};
use folio_syntax::Span;

use super::props::Properties;
use super::rules::{Decl, DeclValue, Origin, Priority, Rule};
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
        out: Vec::new(),
    };
    generated::rules(&mut builder);
    builder.out
}

/// What the generated code builds rules with.
pub(super) struct Builder<'a> {
    db: &'a dyn Db,
    props: &'a Properties,
    host: Option<&'a ComponentHost>,
    out: Vec<Rule>,
}

impl Builder<'_> {
    /// A rule of source order `order`, with its declarations as property
    /// names and values.
    pub(super) fn rule(
        &mut self,
        order: u32,
        mut selector: Selector,
        decls: Vec<(&str, Declared)>,
    ) {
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
                prop: self.props.builtin(name),
                value: DeclValue::Value(value),
                span: Span::detached(),
            })
            .collect();
        self.out.push(Rule {
            priority: Priority {
                origin: Origin::Base,
                specificity: selector.specificity(),
                order,
            },
            selector,
            declarations,
            span: Span::detached(),
            selector_span: Span::detached(),
        });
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

pub(super) fn sel(steps: Vec<(Option<Combinator>, Compound)>) -> Selector {
    Selector {
        steps: steps.into_iter().collect(),
    }
}

pub(super) fn el(name: &str) -> Option<NodeName> {
    Some(NodeName::Element(QualifiedName::unqualified(name_of(name))))
}

pub(super) fn part(name: &str) -> Option<NodeName> {
    Some(NodeName::Part(name_of(name)))
}

pub(super) fn compound(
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

pub(super) fn attr(field: &str, test: Option<(AttrOp, eval::Value)>) -> AttrTest {
    AttrTest {
        field: field.into(),
        test,
    }
}

pub(super) fn kw(word: &str) -> Declared {
    Declared::Keyword(name_of(word))
}

pub(super) fn val(value: eval::Value) -> Declared {
    Declared::Value(value)
}

pub(super) fn list(items: Vec<Declared>) -> Declared {
    Declared::List(items.into_iter().collect())
}

#[allow(dead_code, reason = "for values base.fsty may hold")]
pub(super) fn call(name: &str, args: Vec<Declared>) -> Declared {
    Declared::Call(name_of(name), args.into_iter().collect())
}

pub(super) fn len(pt: f64, em: f64) -> eval::Value {
    eval::Value::Length(Length {
        abs: Abs::pt(pt),
        em: Em::new(em),
    })
}

pub(super) fn str(text: &str) -> eval::Value {
    eval::Value::Str(text.into())
}

#[allow(dead_code, reason = "for values base.fsty may hold")]
pub(super) fn float(value: f64) -> eval::Value {
    eval::Value::Float(Scalar::new(value))
}

#[allow(dead_code, reason = "for values base.fsty may hold")]
pub(super) fn fr(value: f64) -> eval::Value {
    eval::Value::Fraction(Fraction(Scalar::new(value)))
}

fn name_of(text: &str) -> Name {
    Name::new(text).expect("the base stylesheet names identifiers")
}

/// The Rust code of `base_rules.rs` for rules, in their order: what
/// [`rules`] builds them from. A rule that needs a value this cannot write
/// yet (a colour, say) is written as a call of `unsupported`, which does
/// not compile; the test that writes the file refuses to write such code,
/// so the generator is extended first.
pub fn rust_of_rules(rules: &[Rule], props: &Properties) -> String {
    let items = rules.iter().map(|r| r.priority.order).max().unwrap_or(0);
    let mut out = String::new();
    out.push_str(
        "// The base stylesheet's rules (`base.fsty`), compiled: written by the\n\
         // test `base_rules` of `folio-core` (see `base.rs`), not by hand.\n\
         // `FOLIO_BLESS=1 cargo test -p folio-core --test base_rules` writes it\n\
         // again.\n\n\
         #![allow(clippy::all)]\n\n\
         use super::*;\n\n",
    );
    let _ = writeln!(out, "pub(super) const ITEMS: u32 = {items};\n");
    out.push_str("#[rustfmt::skip]\npub(super) fn rules(b: &mut Builder<'_>) {\n");
    for rule in rules {
        let decls: Vec<String> = rule
            .declarations
            .iter()
            .map(|d| {
                let name = props.get(d.prop).name.to_string();
                let value = match &d.value {
                    DeclValue::Value(value) => declared(value),
                    DeclValue::Template(_) => "unsupported(\"template\")".into(),
                };
                format!("({name:?}, {value})")
            })
            .collect();
        let _ = writeln!(
            out,
            "    b.rule({}, {}, vec![{}]);",
            rule.priority.order,
            selector(&rule.selector),
            decls.join(", ")
        );
    }
    out.push_str("}\n");
    out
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
        Some(NodeName::Element(q)) if q.namespace.is_none() => format!("el({:?})", q.name.as_str()),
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
        eval::Value::Length(l) => format!("len({:?}, {:?})", l.abs.to_pt(), l.em.get()),
        eval::Value::Fraction(f) => format!("fr({:?})", f.0.get()),
        eval::Value::Str(s) => format!("str({:?})", s.as_str()),
        other => format!("unsupported({:?})", other.type_name()),
    }
}
