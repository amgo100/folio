//! A package's computed fields (SPEC §3.2, §3.4, #1562): the
//! [`ComputedFieldDecl`]s its manifest declares, and their values, which a
//! function of the package's entry file computes for each instance.

use ecow::{EcoVec, eco_format};
use folio_component::{ComputedFieldDecl, ElementSchema, Instance, Name, Value as Plain};

use super::{Package, instance_value, packages, prefixed};
use crate::db::{Db, Project};
use crate::diag::{self, Diagnostic};
use crate::eval::Value;
use crate::project::{ComponentName, PackageManifest};

/// The package's computed fields, each reading fields its elements have,
/// or every field of them when its manifest names none; `None` after
/// reporting one that reads a field no element has.
pub(super) fn declarations(
    db: &dyn Db,
    name: &ComponentName,
    manifest: &PackageManifest,
    elements: &[ElementSchema],
) -> Option<EcoVec<ComputedFieldDecl>> {
    let mut every_field: EcoVec<Name> = EcoVec::new();
    for field in elements.iter().flat_map(|e| e.fields.iter()) {
        if !every_field.contains(&field.name) {
            every_field.push(field.name.clone());
        }
    }
    let mut ok = true;
    let mut out = EcoVec::new();
    for decl in &manifest.computed {
        let reads = match &decl.reads {
            None => every_field.clone(),
            Some(fields) => {
                let mut reads = EcoVec::new();
                for field in fields {
                    if !every_field.contains(&field.v)
                        && !folio_component::UNIVERSAL_FIELDS.contains(&field.v.as_str())
                    {
                        diag::report(
                            db,
                            prefixed(
                                name,
                                Diagnostic::error(
                                    field.span,
                                    eco_format!(
                                        "computed field `{}` of `{}` reads `{}`, which no \
                                         element of the package has",
                                        decl.name.v,
                                        decl.element.v,
                                        field.v
                                    ),
                                ),
                            ),
                        );
                        ok = false;
                    } else if !reads.contains(&field.v) {
                        reads.push(field.v.clone());
                    }
                }
                reads
            }
        };
        out.push(
            ComputedFieldDecl::new(
                decl.element.v.clone(),
                decl.name.v.clone(),
                decl.ty.v.clone(),
            )
            .reading(reads),
        );
    }
    ok.then_some(out)
}

/// The value of the computed field `field` of `element`, of the package
/// with namespace `namespace`, for one instance (SPEC §3.4, #1562): the
/// function the field names, of the package's entry file, is called with
/// the instance as the dictionary a lint receives, holding the fields the
/// field reads. It returns the value as plain data, or `none` for no value.
/// What it cannot evaluate, or a value without a plain form, such as
/// content or a function, is an error in the package.
pub fn compute(
    db: &dyn Db,
    project: Project,
    namespace: &Name,
    element: &Name,
    field: &Name,
    instance: &Instance,
) -> Option<Plain> {
    let packages = packages(db, project);
    let package: &Package = packages.iter().find(|p| &p.namespace() == namespace)?;
    let decl = package
        .manifest
        .computed
        .iter()
        .find(|c| &c.element.v == element && &c.name.v == field)?;
    let package_name = &package.manifest.name.v;
    let what = eco_format!("computed field `{field}` of `{namespace}.{element}`");
    let value = match crate::eval::call_package_function(
        db,
        project,
        &package.entry,
        decl.function.v.as_str(),
        instance_value(instance, namespace),
    ) {
        Ok(value) => value,
        Err(mut error) => {
            error.message = eco_format!("{what}: {}", error.message);
            if error.span.is_detached() {
                error.span = decl.function.span;
            }
            diag::report(db, prefixed(package_name, error));
            return None;
        }
    };
    match value {
        Value::None => None,
        value => match crate::eval::plain(&value) {
            Some(plain) => Some(plain),
            None => {
                diag::report(
                    db,
                    prefixed(
                        package_name,
                        Diagnostic::error(
                            decl.function.span,
                            eco_format!("{what}: a {} is not plain data", value.type_name()),
                        )
                        .with_hint(
                            "a computed field's function returns a number, a string or other \
                             plain data, or `none` for no value",
                        ),
                    ),
                );
                None
            }
        },
    }
}
