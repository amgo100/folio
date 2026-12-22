//! A project's switches (SPEC §6.1) as editors show them: where a variant
//! or a switch may be written in a scope (`@variant[audience=teacher]`),
//! which switch a place names, and what a hover says of it.

use ecow::EcoString;
use folio_syntax::{LinkedNode, SyntaxKind, ast};

use crate::World;

/// What may be written at the end of a variant scope half typed.
#[derive(Debug, Clone, Eq, PartialEq)]
pub(crate) enum InScope {
    /// A variant's name, after `@variant` or a comma.
    Variant,
    /// A switch's name, after `[`.
    Switch,
    /// A value of the switch named, after `=`.
    Value(EcoString),
}

/// What may be written at the end of `lead`, the text before the name
/// typed, if that is in an `@variant` scope of a stylesheet's block or of a
/// scoped rule.
pub(crate) fn in_scope(lead: &str) -> Option<InScope> {
    let (_, scope) = lead.rsplit_once("@variant")?;
    if scope.contains(['{', '}', ';', '@']) {
        return None;
    }
    let (closed, open) = scope.rsplit_once('[').unwrap_or((scope, ""));
    if closed.len() < scope.len() && !open.contains(']') {
        // A bracket after a name is a test in a selector, not of a switch:
        // `#rule @variant exam heading[level=1]`.
        let before = closed.trim_end();
        if !(before.is_empty() || before.ends_with([',', ']'])) {
            return None;
        }
        return Some(match open.split_once('=') {
            None if open.trim().is_empty() => InScope::Switch,
            Some((switch, rest)) if rest.trim_matches([' ', '"']).is_empty() => {
                InScope::Value(switch.trim().into())
            }
            _ => return None,
        });
    }
    let before = scope.trim_end();
    let spaced = before.len() < scope.len();
    ((before.is_empty() && spaced) || before.ends_with(',')).then_some(InScope::Variant)
}

/// Whether an element's name is one that switches are given to.
pub(crate) fn takes_switches(element: &folio_component::QualifiedName) -> bool {
    element.namespace.is_none() && matches!(element.name.as_str(), "in-variant" | "except-variant")
}

/// The values of a switch, the default first; none for one the project does
/// not declare.
pub(crate) fn values(world: &World, switch: &str) -> Vec<EcoString> {
    let manifest = world.manifest();
    let declared = manifest
        .switches
        .iter()
        .find(|s| s.name.v.as_str() == switch);
    declared.map_or_else(Vec::new, |s| {
        s.values.iter().map(|v| v.v.as_str().into()).collect()
    })
}

/// The switch a script reads at a node: `audience` for
/// `switch.audience`.
pub(crate) fn read_by(expr: ast::Expr<'_>) -> Option<EcoString> {
    let ast::Expr::FieldAccess(access) = expr else {
        return None;
    };
    match access.target() {
        ast::Expr::Ident(target) if target.get() == "switch" => Some(access.field().get().clone()),
        _ => None,
    }
}

/// The switch whose name a leaf writes: in a script (`switch.audience`),
/// in a scope (`[audience=teacher]`) or in a call that takes switches
/// (`audience: "teacher"`).
pub(crate) fn named_at(world: &World, leaf: &LinkedNode<'_>) -> Option<EcoString> {
    if leaf.kind() != SyntaxKind::Ident {
        return None;
    }
    let parent = leaf.parent()?;
    let first = || {
        parent
            .children()
            .find(|c| c.kind() == SyntaxKind::Ident)
            .is_some_and(|c| c.range() == leaf.range())
    };
    let name = match parent.kind() {
        SyntaxKind::FieldAccess if !first() => read_by(parent.cast()?)?,
        SyntaxKind::AttrSelector
            if first()
                && parent
                    .parent()
                    .is_some_and(|p| p.kind() == SyntaxKind::RuleScope) =>
        {
            leaf.leaf_text().clone()
        }
        SyntaxKind::Named if first() => {
            let call = parent.parent()?.parent()?.cast::<ast::FuncCall<'_>>()?;
            let ast::Expr::Ident(callee) = call.callee() else {
                return None;
            };
            let element = crate::definition::resolve_element(world, None, callee.get())?;
            takes_switches(&element).then(|| leaf.leaf_text().clone())?
        }
        _ => return None,
    };
    (!values(world, &name).is_empty()).then_some(name)
}

/// What a hover says of a switch: its values, and the variants that have
/// each.
pub(crate) fn describe(world: &World, switch: &str) -> String {
    let manifest = world.manifest();
    let mut out = format!("`{switch}`: a switch of the project's variants\n");
    for (i, value) in values(world, switch).iter().enumerate() {
        let variants: Vec<String> = manifest
            .variants
            .iter()
            .filter(|v| {
                let given = manifest.switch_value(Some(&v.name.v), switch);
                given.is_some_and(|g| g.as_str() == value)
            })
            .map(|v| format!("`{}`", v.name.v))
            .collect();
        out.push_str(&format!("\n- `{value}`"));
        if i == 0 {
            out.push_str(", the default");
        }
        if !variants.is_empty() {
            out.push_str(&format!(": {}", variants.join(", ")));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{InScope, in_scope};

    #[test]
    fn places_in_a_scope() {
        let value = |s: &str| Some(InScope::Value(s.into()));
        for (lead, expected) in [
            ("@variant ", Some(InScope::Variant)),
            ("@variant exam, ", Some(InScope::Variant)),
            ("@variant[", Some(InScope::Switch)),
            ("@variant exam, [", Some(InScope::Switch)),
            ("@variant[a=b][", Some(InScope::Switch)),
            ("@variant[audience=", value("audience")),
            ("@variant[a=b], [audience = \"", value("audience")),
            ("#rule @variant[a=b] ", None),
            ("#rule @variant exam ", None),
            ("#rule @variant exam heading[", None),
            ("@variant", None),
            ("@variant exam { ", None),
            ("@variant exam @target ", None),
        ] {
            assert_eq!(in_scope(lead), expected, "{lead:?}");
        }
    }
}
