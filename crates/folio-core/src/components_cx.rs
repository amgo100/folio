//! What components read of each other (SPEC §3.2, D-1584-1): the
//! declarations of every component a project uses, which a component's
//! maths functions read through [`ComponentsCx`] (the units component reads
//! every component's units, prefixes and constants), and the problems each
//! component finds in them, which every build reports.

use folio_component::{ComponentsCx, Registered};
use folio_syntax::DiagSpan;

use crate::db::{Db, Project};
use crate::diag::{self, Diagnostic};

/// The context of a project's components: each one in use, packages and
/// the project's own declarations included, in the host's order.
#[salsa::tracked(returns(ref))]
pub fn components_cx(db: &dyn Db, project: Project) -> ComponentsCx {
    let Some(host) = crate::db::component_host(db, project).as_ref() else {
        return ComponentsCx::default();
    };
    ComponentsCx::new(
        host.components()
            .map(|c| (c.name().clone(), c.declarations.clone())),
    )
}

/// Reports what each component in use finds wrong in what the others
/// declare (`Component::check_components`), at the manifest's entry of
/// the component each problem is about.
#[salsa::tracked]
pub fn check_components(db: &dyn Db, project: Project) {
    let Some(host) = crate::db::component_host(db, project).as_ref() else {
        return;
    };
    let cx = components_cx(db, project);
    for component in host.components() {
        for issue in component.component().check_components(cx) {
            let at = host
                .components()
                .find(|c| c.name() == &issue.component)
                .map_or_else(DiagSpan::detached, |c| declared_at(db, project, c));
            diag::report(
                db,
                Diagnostic::error(at, issue.message.clone()).with_code(issue.code.clone()),
            );
        }
    }
}

/// Where a component is declared in the manifest, or nowhere for one the
/// host registers itself.
fn declared_at(db: &dyn Db, project: Project, component: &Registered) -> DiagSpan {
    project
        .manifest(db)
        .components
        .declared
        .iter()
        .find(|d| &d.name.v == component.name())
        .map_or_else(DiagSpan::detached, |d| d.name.span)
}

/// Plain text pieces a component answered, as the core's maths tree holds
/// them.
pub fn call_plain(pieces: &[folio_component::TextPiece]) -> ecow::EcoVec<folio_math::CallPlain> {
    use folio_component::TextPiece;
    pieces
        .iter()
        .filter_map(|piece| match piece {
            TextPiece::Text(text) => Some(folio_math::CallPlain::Text(text.clone())),
            TextPiece::Number(digits) => Some(folio_math::CallPlain::Number(digits.clone())),
            TextPiece::Raised(text) => Some(folio_math::CallPlain::Raised(text.clone())),
            _ => None,
        })
        .collect()
}

/// A value with its unit as plain text, as the maths function `qty` that a
/// component in use declares writes it (D-1584-1), or alone, as `num`
/// does: what a dynamic element shows on a live slide (SPEC §10.5). Where
/// no component declares `qty`, or it refuses the unit, the unit's text
/// follows the number as written. `keyword` gives the computed keyword of
/// a component property by its qualified name, which chooses the answer's
/// form as Select chooses a formula's (SPEC §8.4, D-1647-1).
pub fn plain_quantity(
    db: &dyn Db,
    project: Project,
    value: f64,
    unit: Option<&str>,
    format: &folio_math::NumberFormat,
    keyword: &dyn Fn(&str) -> Option<ecow::EcoString>,
) -> Option<ecow::EcoString> {
    use folio_component::{Decimal, MathArg, MathArgs, Measured, Name, QualifiedName, TextPiece};
    let number = if value.fract() == 0.0 && value.abs() < 1e15 {
        Decimal::from_int(value as i64)
    } else {
        Decimal::from_float(value)?
    };
    let from_component = unit.and_then(|unit| {
        let host = crate::db::component_host(db, project).as_ref()?;
        let name = QualifiedName::unqualified(Name::new("qty")?);
        let resolved = host.math_function(&name).ok()?;
        let positional: Vec<&Name> = resolved.item.positional().map(|p| &p.name).collect();
        let [value_param, unit_param] = positional.as_slice() else {
            return None;
        };
        let args = MathArgs::new()
            .with(
                (*value_param).clone(),
                MathArg::Number(number.to_string().into()),
            )
            .with((*unit_param).clone(), MathArg::Text(unit.into()));
        let output = resolved
            .component
            .math(
                resolved.item.name.as_str(),
                &args,
                components_cx(db, project),
            )?
            .ok()?;
        let namespace = resolved.component.manifest.namespace();
        let form = output.forms.iter().find(|form| {
            keyword(&format!("{namespace}.{}", form.property)).as_deref()
                == Some(form.value.as_str())
        });
        match form {
            Some(form) => form.output.plain.clone(),
            None => output.plain,
        }
    });
    let pieces = match from_component {
        Some(pieces) => pieces,
        None => {
            let mut pieces = Vec::new();
            Measured::new(number, None, None).plain(false, &mut pieces);
            if let Some(unit) = unit {
                pieces.push(TextPiece::text(ecow::eco_format!("\u{a0}{unit}")));
            }
            pieces.into_iter().collect()
        }
    };
    Some(folio_math::number::plain_text(&call_plain(&pieces), format))
}
