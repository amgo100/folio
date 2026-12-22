//! A package's page-backdrop functions (SPEC §3.4, §7.1, D-1637-3): each a
//! function of the package's entry file that gives the graphic primitives
//! a page master draws on its pages.

use ecow::eco_format;
use folio_component::{Abs, Scalar};
use folio_syntax::Span;

use super::{packages, prefixed};
use crate::db::{Db, Project};
use crate::diag::Diagnostic;
use crate::eval::{Dict, Value};
use crate::style::{BackdropPage, unknown_function};

/// What the backdrop function `name` of the package with namespace
/// `namespace` gives for a page: the function it names, of the package's
/// entry file, is called with the page's measures as a dictionary. An error
/// for a call that names none, at `span`, and for a function that cannot be
/// evaluated, in the package.
pub(crate) fn backdrop(
    db: &dyn Db,
    project: Project,
    namespace: &str,
    name: &str,
    page: BackdropPage,
    span: Span,
) -> Result<Value, Diagnostic> {
    let packages = packages(db, project);
    let Some(package) = packages
        .iter()
        .find(|p| p.namespace().as_str() == namespace)
    else {
        return Err(unknown_function(namespace, name, &[], None, span));
    };
    let backdrops = &package.manifest.backdrops;
    let package_name = &package.manifest.name.v;
    let Some(decl) = backdrops.iter().find(|f| f.name.v.as_str() == name) else {
        let declared: Vec<&str> = backdrops.iter().map(|f| f.name.v.as_str()).collect();
        let component = eco_format!("{package_name}");
        return Err(unknown_function(
            namespace,
            name,
            &declared,
            Some(&component),
            span,
        ));
    };
    crate::eval::call_package_function(
        db,
        project,
        &package.entry,
        decl.function.v.as_str(),
        page_value(page),
    )
    .map_err(|mut error| {
        error.message = eco_format!("page backdrop `{namespace}.{name}`: {}", error.message);
        if error.span.is_detached() {
            error.span = decl.function.span;
        }
        prefixed(package_name, error)
    })
}

/// A page as a backdrop function receives it, its lengths numbers of
/// millimetres: `width` and `height`, `body`, a dictionary of the body's
/// left edge `x`, its foot `y` from the foot of the page, its `width` and
/// its `height`, `first` (whether it is the document's first page) and
/// `left` (whether it is a left-hand page). It is not told which page it
/// is, so that a master's backdrop is the same on each of its pages
/// (D-1637-3); on a slide's pages it is told the slide's deck section,
/// `section`, a number from 1 or `none`, and the titles of the deck's
/// outermost sections, `sections`, so that it can draw a deck's progress
/// (D-1638-2).
fn page_value(page: BackdropPage) -> Value {
    let mm = |length: Abs| Value::Float(Scalar::new(length.to_pt() / Abs::mm(1.0).to_pt()));
    let master = &page.master;
    let rect = master.body;
    let mut body = Dict::new();
    body.insert("x".into(), mm(rect.origin.x));
    body.insert(
        "y".into(),
        mm(master.size.height - rect.origin.y - rect.size.height),
    );
    body.insert("width".into(), mm(rect.size.width));
    body.insert("height".into(), mm(rect.size.height));
    let mut dict = Dict::new();
    dict.insert("width".into(), mm(master.size.width));
    dict.insert("height".into(), mm(master.size.height));
    dict.insert("body".into(), Value::Dict(body));
    dict.insert("first".into(), Value::Bool(page.first));
    dict.insert("left".into(), Value::Bool(page.left));
    // On a slide's pages, its deck section and the deck's (D-1638-2).
    dict.insert(
        "section".into(),
        page.section.map_or(Value::None, |n| {
            Value::Int(i64::try_from(n).unwrap_or(i64::MAX))
        }),
    );
    dict.insert(
        "sections".into(),
        Value::Array(page.sections.iter().cloned().map(Value::Str).collect()),
    );
    Value::Dict(dict)
}
