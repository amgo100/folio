//! What limits content, rules and rows to some variants (SPEC §6.1, §6.2):
//! variants' names, and tests of their switches (D-1329-1).
//!
//! `#in-variant(audience: "teacher")`, `@variant[audience=teacher]` and
//! `switch.audience` all read the same thing: the value the build's variant
//! gives a switch that the manifest declares, or the switch's first value
//! where the variant, or a project without variants, gives none.

use ecow::{EcoString, eco_format};
use folio_component::{ElementSchema, FieldDecl, FieldType, Name, Value as Constant};
use folio_syntax::ast;

use crate::db::{Db, Project};
use crate::eval::{Element, Value};
use crate::project::suggest;

/// The field of `#in-variant` and `#except-variant` that names one variant.
pub(crate) const VARIANT: &str = "variant";
/// Their field that names several variants, any of which is enough.
pub(crate) const VARIANTS: &str = "variants";
/// Their field of switches, all of which must have a value it gives.
pub(crate) const SWITCHES: &str = "switches";

/// The value each switch of a project has in a variant ([`values`]).
pub(crate) type Values = [(Name, Name)];

/// The value of one switch, if the project declares it.
fn value_of<'a>(values: &'a Values, switch: &str) -> Option<&'a Name> {
    let found = values.iter().find(|(name, _)| name.as_str() == switch);
    found.map(|(_, value)| value)
}

/// The switches a project declares, each with its values: what evaluation
/// checks a condition against. A query of its own, so that a change of a
/// variant's switch, or anything else in the manifest, leaves evaluations
/// that only name switches as they are.
#[salsa::tracked(returns(ref))]
pub(crate) fn declared(db: &dyn Db, project: Project) -> Vec<(Name, Vec<Name>)> {
    let manifest = project.manifest(db);
    manifest
        .switches
        .iter()
        .map(|s| {
            let values = s.values.iter().map(|v| v.v.clone()).collect();
            (s.name.v.clone(), values)
        })
        .collect()
}

/// The value of each switch in a variant, or without variants, in the order
/// the project declares them: what `switch` reads in scripts. A query of its
/// own, as [`declared`] is.
#[salsa::tracked(returns(ref))]
pub(crate) fn values(db: &dyn Db, project: Project, variant: Option<Name>) -> Vec<(Name, Name)> {
    project.manifest(db).switch_values(variant.as_ref())
}

/// The schemas of `#in-variant` and `#except-variant` as an editor offers
/// their fields ([`crate::model::editing_schema`]).
#[salsa::tracked(returns(ref))]
pub(crate) fn editing_schemas(db: &dyn Db, project: Project) -> Vec<ElementSchema> {
    let switches = declared(db, project);
    ["in-variant", "except-variant"]
        .iter()
        .filter_map(|name| crate::model::builtin(name))
        .map(|builtin| {
            let mut schema = builtin.schema.clone();
            schema
                .fields
                .extend(switches.iter().map(|(switch, values)| {
                    let values = values.iter().map(|v| v.as_str().into()).collect();
                    FieldDecl::with_default(
                        switch.clone(),
                        FieldType::Choice(values),
                        Constant::None,
                    )
                }));
            schema
        })
        .collect()
}

/// Why a test of a switch cannot be true: the switch, or the value, is not
/// one the project declares. The message and its hint; `None` for a test
/// that can be true.
pub(crate) fn undeclared(
    declared: &[(Name, Vec<Name>)],
    switch: &str,
    value: Option<&str>,
) -> Option<(EcoString, EcoString)> {
    fn close(word: &str, names: &[&str]) -> Option<EcoString> {
        suggest(word, names).map(|name| eco_format!("did you mean `{name}`?"))
    }
    fn list(names: &[&str]) -> String {
        let quoted: Vec<String> = names.iter().map(|n| format!("`{n}`")).collect();
        quoted.join(", ")
    }
    let Some((_, values)) = declared.iter().find(|(name, _)| name.as_str() == switch) else {
        let names: Vec<&str> = declared.iter().map(|(name, _)| name.as_str()).collect();
        let hint = close(switch, &names).unwrap_or_else(|| {
            if names.is_empty() {
                "switches are declared in `[switches]` in folio.toml, each with its values: \
                 `audience = [\"student\", \"teacher\"]`"
                    .into()
            } else {
                eco_format!("the manifest declares {}", list(&names))
            }
        });
        return Some((eco_format!("no switch `{switch}` is declared"), hint));
    };
    let value = value?;
    let names: Vec<&str> = values.iter().map(Name::as_str).collect();
    if names.contains(&value) {
        return None;
    }
    let hint =
        close(value, &names).unwrap_or_else(|| eco_format!("its values are {}", list(&names)));
    Some((
        eco_format!("the switch `{switch}` has no value `{value}`"),
        hint,
    ))
}

/// Whether a `@variant` scope of a stylesheet's block or a scoped rule
/// applies to a variant: one of its names is the variant's, or all the
/// tests of switches that stand together hold for it.
pub(crate) fn scope_applies(
    values: &Values,
    variant: Option<&Name>,
    scope: ast::RuleScope<'_>,
) -> bool {
    scope.tests().iter().any(|test| match test {
        ast::ScopeTest::Name(name) => variant.is_some_and(|v| v.as_str() == name.get()),
        ast::ScopeTest::Switches(tests) => tests.iter().all(|test| {
            let value = value_of(values, test.field().get());
            value.is_some_and(|v| test.word().is_some_and(|word| word == v.as_str()))
        }),
    })
}

/// What an `#in-variant` or `#except-variant` names: variants, any of which
/// is enough, or switches, all of which must have one of the values given.
#[derive(Debug, Clone, Default, Eq, PartialEq)]
pub(crate) struct Condition {
    pub names: Vec<EcoString>,
    pub switches: Vec<(EcoString, Vec<EcoString>)>,
}

impl Condition {
    /// The condition an element holds in its fields.
    fn of(element: &Element) -> Self {
        let names = [VARIANT, VARIANTS]
            .iter()
            .filter_map(|field| element.field(field))
            .flat_map(|value| strings(value).unwrap_or_default())
            .collect();
        let switches = match element.field(SWITCHES) {
            Some(Value::Dict(dict)) => dict
                .iter()
                .map(|(switch, value)| (switch.clone(), strings(value).unwrap_or_default()))
                .collect(),
            _ => Vec::new(),
        };
        Self { names, switches }
    }

    /// Whether it holds for a variant, whose switches have `values`.
    pub(crate) fn holds(&self, values: &Values, variant: Option<&Name>) -> bool {
        self.names
            .iter()
            .any(|name| variant.is_some_and(|v| v.as_str() == name))
            || (!self.switches.is_empty()
                && self.switches.iter().all(|(switch, given)| {
                    value_of(values, switch).is_some_and(|v| given.iter().any(|g| g == v.as_str()))
                }))
    }
}

/// A string, or an array of strings, as a list.
pub(crate) fn strings(value: &Value) -> Option<Vec<EcoString>> {
    match value {
        Value::Str(text) => Some(vec![text.clone()]),
        Value::Array(items) => items
            .iter()
            .map(|item| match item {
                Value::Str(text) => Some(text.clone()),
                _ => None,
            })
            .collect(),
        _ => None,
    }
}

/// The condition of an `#in-variant` or `#except-variant`, and whether its
/// content shows where the condition holds (`#in-variant`) or everywhere
/// else; `None` for every other element.
pub(crate) fn condition(element: &Element) -> Option<(Condition, bool)> {
    if element.name.namespace.is_some() {
        return None;
    }
    let inside = match element.name.name.as_str() {
        "in-variant" => true,
        "except-variant" => false,
        _ => return None,
    };
    Some((Condition::of(element), inside))
}

/// Whether a variant shows an element, as far as an `#in-variant` or
/// `#except-variant` says; `true` for every other element, for which the
/// variant's `values`, which a query gives, are not asked: styling asks this
/// of every element.
pub(crate) fn shows<'a>(
    values: impl FnOnce() -> &'a Values,
    variant: Option<&Name>,
    element: &Element,
) -> bool {
    condition(element)
        .is_none_or(|(condition, inside)| condition.holds(values(), variant) == inside)
}
