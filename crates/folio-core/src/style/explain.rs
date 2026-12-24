//! Why each computed property of an element has its value (SPEC §5.1,
//! §12.3): the computed-style inspector's answer.
//!
//! The build is styled again as the style stage styles it, and the walk
//! records, for the one element asked about, what its style was computed
//! from: its parent's style, the rules that match it, and the declarations
//! of content (scoped rules, `override` fields and layout hints, SPEC
//! §5.4). Each property then takes the last of its declarations in cascade
//! order, as [`Styler`](super::computed) takes it: origin, then
//! specificity, then source order, an element's own declarations last. A
//! declaration whose value does not fit its property sets nothing, and the
//! property falls back as if it were not declared: to its parent's value
//! where it inherits, else to its initial value.

use std::sync::Arc;

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::Abs;
use folio_syntax::Span;

use super::builtin_id;
use super::computed::{Computed, ComputedStyle};
use super::props::{PropId, Properties};
use super::rules::{Decl, DeclValue, Origin, Rule, cascade};
use super::selector::Specificity;
use super::selector::{AttrOp, Combinator, Compound, NodeName, Pseudo, Selector};
use super::value::{coerce, compute_sized};
use crate::db::{Build, Db};
use crate::locate::Location;

/// What the walk used to compute an element's style
/// ([`super::tree::explain_walk`]).
#[derive(Debug, Clone, Eq, PartialEq)]
pub(super) struct Recorded {
    /// The parent's style; `None` for the root.
    pub parent: Option<ComputedStyle>,
    /// The rules of the cascade that apply to it, by index, lowest
    /// priority first.
    pub rules: EcoVec<u32>,
    /// The declarations of content that apply to it, lowest priority
    /// first: those of scoped rules, then its own.
    pub local: EcoVec<Decl>,
    /// For each of [`Self::local`], the scoped rule it comes from; `None`
    /// for the element's own declarations.
    pub scoped: Vec<Option<Rule>>,
    /// The style computed.
    pub style: ComputedStyle,
}

/// A declaration that applies to an element.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Declaration {
    /// The declaration: in a stylesheet or a scoped rule, or an element's
    /// `override` entry or layout hint.
    pub span: Span,
    /// The selector of its rule in its source; `None` for an element's own
    /// declaration, which no selector chooses. A rule compiled ahead of
    /// time (the base stylesheet's, a component's default sheet's) has a
    /// detached span.
    pub selector: Option<Span>,
    /// The selector of its rule, as a stylesheet writes it; `None` for an
    /// element's own declaration.
    pub selector_text: Option<EcoString>,
    /// Where it comes from.
    pub origin: Origin,
    /// Its rule's specificity; `None` for an element's own declaration.
    pub specificity: Option<Specificity>,
    /// Whether its value fits the property: one that does not sets
    /// nothing.
    pub fits: bool,
}

impl Declaration {
    /// Whether it is a local override (SPEC §5.4): a declaration of content
    /// or of the overrides sheet.
    pub fn is_override(&self) -> bool {
        matches!(self.origin, Origin::Local | Origin::Overrides)
    }
}

/// Where a computed value comes from.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum PropertySource {
    /// A declaration sets it.
    Declared,
    /// The parent's value: the property inherits, and no declaration that
    /// fits sets it.
    Inherited,
    /// The property's initial value.
    Initial,
    /// The language of the manifest, which the root takes below every
    /// declaration (`project.lang`).
    Manifest,
}

/// Why one computed property of an element has its value.
#[derive(Debug, Clone)]
pub struct Explained {
    /// The property.
    pub property: PropId,
    /// Its computed value.
    pub value: Computed,
    /// Where the value comes from.
    pub source: PropertySource,
    /// The declaration that sets it, when [`Self::source`] is
    /// [`PropertySource::Declared`].
    pub declaration: Option<Declaration>,
    /// The other declarations of the property that apply to the element,
    /// highest priority first: those the winning one overrides, and one of
    /// the highest priority whose value does not fit.
    pub overridden: Vec<Declaration>,
}

/// Why each computed property of an element has its value.
#[derive(Debug, Clone)]
pub struct Explanation {
    /// The properties of the build.
    pub properties: Arc<Properties>,
    /// The element's computed style.
    pub style: ComputedStyle,
    /// Every property, in the registry's order.
    pub entries: Vec<Explained>,
}

/// Explains the computed style of the element at `location` in a build:
/// for every property, its value, where it comes from and the
/// declarations that apply. `None` when the document could not be built
/// or has no such element.
pub fn explain(db: &dyn Db, build: Build<'_>, location: Location) -> Option<Explanation> {
    // A step's or sample's build is styled as its base is.
    let mut base = build;
    if base.step(db).is_some() {
        base = base.base(db);
    }
    if base.sample(db).is_some() {
        base = base.without_sample(db);
    }
    base = base.without_ghosts(db);
    let recorded = super::tree::explain_walk(db, base)
        .as_ref()?
        .get(&location)?
        .clone();
    let cascade = cascade(db, base);
    let props = &cascade.properties;
    let size = match recorded.style.value(props, builtin_id!("font-size")) {
        Some(folio_component::Value::Length(size)) => *size,
        _ => Abs::pt(11.0),
    };
    let size = super::Sizes {
        font: size,
        root: recorded.style.root_size(),
    };
    // Every declaration, in cascade order, with what describes it.
    let mut all: Vec<(&Decl, Declaration)> = Vec::new();
    for &index in &recorded.rules {
        let rule = &cascade.rules[index as usize];
        for decl in &rule.declarations {
            all.push((decl, described(props, decl, Some(rule), size)));
        }
    }
    for (decl, from) in recorded.local.iter().zip(&recorded.scoped) {
        all.push((decl, described(props, decl, from.as_ref(), size)));
    }

    let padding = builtin_id!("padding");
    let sides = [builtin_id!("padding-start"), builtin_id!("padding-end")];
    let lang = builtin_id!("lang");
    let last_of = |id: PropId| all.iter().rposition(|(d, _)| d.prop == id);
    let entries = props
        .iter()
        .map(|(id, prop)| {
            let mut of: Vec<usize> = all
                .iter()
                .enumerate()
                .filter(|(_, (d, _))| d.prop == id)
                .map(|(i, _)| i)
                .collect();
            // `padding` that outranks `padding-start` or `padding-end`, and
            // fits, sets that side too (D-733-1).
            if sides.contains(&id)
                && let Some(p) = last_of(padding)
                && all[p].1.fits
                && last_of(id).is_none_or(|side| side < p)
            {
                of.push(p);
            }
            let mut declared: Vec<Declaration> =
                of.iter().rev().map(|&i| all[i].1.clone()).collect();
            let winner = declared.first().filter(|d| d.fits).cloned();
            let source = if winner.is_some() {
                declared.remove(0);
                PropertySource::Declared
            } else if id == lang && recorded.parent.is_none() && declared.is_empty() {
                PropertySource::Manifest
            } else if prop.inherited && recorded.parent.is_some() {
                PropertySource::Inherited
            } else {
                PropertySource::Initial
            };
            Explained {
                property: id,
                value: recorded.style.get(props, id).clone(),
                source,
                declaration: winner,
                overridden: declared,
            }
        })
        .collect();
    Some(Explanation {
        properties: props.clone(),
        style: recorded.style,
        entries,
    })
}

/// A declaration as the inspector describes it, with the selector and
/// priority of the rule it is in, if any: an element's own declarations
/// are in none.
fn described(
    props: &Properties,
    decl: &Decl,
    rule: Option<&Rule>,
    size: super::Sizes,
) -> Declaration {
    let prop = props.get(decl.prop);
    let fits = match &decl.value {
        DeclValue::Template(_) => true,
        DeclValue::Value(value) | DeclValue::Drawn(value, _) => {
            compute_sized(value, size).is_ok_and(|v| prop.ty.accepts(&coerce(v, &prop.ty, true)))
        }
    };
    Declaration {
        span: decl.span,
        selector: rule.map(|r| r.selector_span),
        selector_text: rule.map(|r| selector_text(&r.selector)),
        origin: rule.map_or(Origin::Local, |r| r.priority.origin),
        specificity: rule.map(|r| r.priority.specificity),
        fits,
    }
}

/// A selector as a stylesheet writes it: `.wide figure > caption:first`.
fn selector_text(selector: &Selector) -> EcoString {
    let mut out = EcoString::new();
    for (combinator, compound) in &selector.steps {
        match combinator {
            Some(Combinator::Child) => out.push_str(" > "),
            Some(Combinator::NextSibling) => out.push_str(" + "),
            Some(Combinator::Descendant) => out.push(' '),
            None if !out.is_empty() => out.push(' '),
            None => {}
        }
        compound_text(compound, &mut out);
    }
    out
}

/// A compound selector as a stylesheet writes it.
fn compound_text(compound: &Compound, out: &mut EcoString) {
    match &compound.name {
        Some(NodeName::Element(name)) => out.push_str(&name.to_string()),
        Some(NodeName::Part(name)) => out.push_str(name.as_str()),
        Some(NodeName::Page) => out.push_str("page"),
        None => {}
    }
    for class in &compound.classes {
        out.push('.');
        out.push_str(class);
    }
    if let Some(label) = &compound.label {
        out.push_str(&eco_format!("#{{{label}}}"));
    }
    for attr in &compound.attrs {
        out.push('[');
        out.push_str(&attr.field);
        if let Some((op, value)) = &attr.test {
            out.push_str(match op {
                AttrOp::Eq => "=",
                AttrOp::Neq => "!=",
                AttrOp::Lt => "<",
                AttrOp::Leq => "<=",
                AttrOp::Gt => ">",
                AttrOp::Geq => ">=",
            });
            out.push_str(&value.repr());
        }
        out.push(']');
    }
    if compound.name.is_none()
        && compound.classes.is_empty()
        && compound.label.is_none()
        && compound.attrs.is_empty()
        && compound.pseudos.is_empty()
    {
        out.push('*');
    }
    for pseudo in &compound.pseudos {
        match pseudo {
            Pseudo::First => out.push_str(":first"),
            Pseudo::Last => out.push_str(":last"),
            Pseudo::Nth(n) => out.push_str(&eco_format!(":nth({n})")),
            Pseudo::NthCol(n) => out.push_str(&eco_format!(":nth-col({n})")),
            Pseudo::NthRow(n) => out.push_str(&eco_format!(":nth-row({n})")),
            Pseudo::Header => out.push_str(":header"),
            Pseudo::Has(inner) => {
                out.push_str(":has(");
                compound_text(inner, out);
                out.push(')');
            }
            Pseudo::Not(inner) => {
                out.push_str(":not(");
                compound_text(inner, out);
                out.push(')');
            }
            Pseudo::Left => out.push_str(":left"),
            Pseudo::Right => out.push_str(":right"),
        }
    }
}
