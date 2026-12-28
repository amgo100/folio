//! A package's page-furniture functions (SPEC §3.2, §3.4, §7.8, #1562):
//! each a function of the package's entry file that gives the text a
//! header or footer prints for a page.

use ecow::{EcoString, eco_format};
use folio_component::{Name, PageView};

use super::{packages, prefixed};
use crate::db::{Db, Project};
use crate::diag::{self, Diagnostic};
use crate::eval::{Array, Dict, Value};

/// The text of the furniture function `name` of the package with
/// namespace `namespace` for a page (SPEC §3.4, #1562): the function it
/// names, of the package's entry file, is called with the page as a
/// dictionary of its number, side, last page, language and marks, and
/// returns a string, or `none` to print nothing. What it cannot evaluate,
/// or a value of another kind, is an error in the package.
pub fn furniture(
    db: &dyn Db,
    project: Project,
    namespace: &Name,
    name: &str,
    page: &PageView,
) -> Option<FurnitureRuns> {
    let packages = packages(db, project);
    let package = packages.iter().find(|p| &p.namespace() == namespace)?;
    let decl = package
        .manifest
        .furniture
        .iter()
        .find(|f| f.name.v.as_str() == name)?;
    let package_name = &package.manifest.name.v;
    let what = eco_format!("furniture function `{namespace}.{name}`");
    let value = match crate::eval::call_package_function(
        db,
        project,
        &package.entry,
        decl.function.v.as_str(),
        page_value(page),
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
    let wrong = |other: &Value| {
        diag::report(
            db,
            prefixed(
                package_name,
                Diagnostic::error(
                    decl.function.span,
                    eco_format!("{what}: a {} is not text", other.type_name()),
                )
                .with_hint(
                    "a furniture function returns a string, an array of strings and pieces \
                     `(text: .., class: ..)`, or `none` to print nothing",
                ),
            ),
        );
    };
    match value {
        Value::None => None,
        Value::Str(text) => Some(vec![(text, None)]),
        // Runs of text and pieces (D-1638-1), which rules on
        // `page footer piece.<class>` style.
        Value::Array(items) => {
            let mut runs = Vec::new();
            for item in items.iter() {
                match item {
                    Value::None => {}
                    Value::Str(text) => runs.push((text.clone(), None)),
                    Value::Dict(dict) => match (dict.get("text"), dict.get("class")) {
                        (Some(Value::Str(text)), Some(Value::Str(class))) => {
                            runs.push((text.clone(), Some(class.clone())));
                        }
                        (Some(Value::Str(text)), None) => {
                            runs.push((text.clone(), Some(EcoString::new())));
                        }
                        _ => {
                            wrong(item);
                            return None;
                        }
                    },
                    other => {
                        wrong(other);
                        return None;
                    }
                }
            }
            (!runs.is_empty()).then_some(runs)
        }
        other => {
            wrong(&other);
            None
        }
    }
}

/// What the furniture function `name` of `component` prints on a page: a
/// package's is a function of the package (#1562), a native component's
/// its own call.
pub fn component_furniture(
    db: &dyn Db,
    project: Project,
    component: &folio_component::Registered,
    name: &str,
    page: &PageView,
) -> Option<FurnitureRuns> {
    if super::is_package(db, project, component) {
        return furniture(db, project, &component.manifest.namespace(), name, page);
    }
    (component.furniture(name, page)).map(|text| vec![(text, None)])
}

/// What a furniture function prints (D-1638-1): runs of text, each plain
/// or a piece of the classes given, separated by spaces.
pub type FurnitureRuns = Vec<(EcoString, Option<EcoString>)>;

/// A page as a furniture function receives it: `number` (its place,
/// counted from 1), `label` (its number as `page-number()` prints it,
/// D-881-1), `left` (whether it is a left-hand page), `last` (whether it is the
/// last page with content), `lang` (the document's language) and `marks`,
/// the running marks it reads (SPEC §7.8), each a dictionary with
/// `element` (qualified for a component's, `exam.question`), `text`,
/// `number` (its counters' values joined by `.`, or `none`), `here`
/// (whether it is set on the page, not carried into it) and `continues`
/// (whether its element continues on the next page), and `deck`, whether
/// it is a slide's page in a deck.
fn page_value(page: &PageView) -> Value {
    let mut dict = Dict::new();
    dict.insert("number".into(), Value::Int(page.number as i64));
    dict.insert("label".into(), Value::Str(page.label.clone()));
    dict.insert("left".into(), Value::Bool(page.left));
    dict.insert("last".into(), Value::Bool(page.last));
    dict.insert("lang".into(), Value::Str(page.lang.clone()));
    let marks: Array = page
        .marks
        .iter()
        .map(|mark| {
            let mut m = Dict::new();
            m.insert(
                "element".into(),
                Value::Str(eco_format!("{}", mark.element)),
            );
            m.insert("text".into(), Value::Str(mark.text.clone()));
            m.insert(
                "number".into(),
                mark.number
                    .as_ref()
                    .map_or(Value::None, |n| Value::Str(n.clone())),
            );
            m.insert("here".into(), Value::Bool(mark.here));
            m.insert("continues".into(), Value::Bool(page.continues(mark)));
            Value::Dict(m)
        })
        .collect();
    dict.insert("marks".into(), Value::Array(marks));
    // In a deck (#1638): the number of the section the page's slide is
    // in, `none` outside one, and the titles of the deck's sections.
    dict.insert(
        "section".into(),
        page.section
            .map_or(Value::None, |section| Value::Int(section as i64)),
    );
    let sections: Array = page
        .sections
        .iter()
        .map(|title| Value::Str(title.clone()))
        .collect();
    dict.insert("sections".into(), Value::Array(sections));
    // The named fields of the slide the page shows (D-1638-1), content as
    // its text.
    let mut slide = Dict::new();
    for (name, value) in &page.slide {
        if let Some(value) = slide_value(value) {
            slide.insert(name.clone(), value);
        }
    }
    dict.insert("slide".into(), Value::Dict(slide));
    // Whether the page is a slide's, in a deck.
    dict.insert("deck".into(), Value::Bool(page.deck));
    Value::Dict(dict)
}

/// A slide's field as a package's function receives it (D-1638-1).
fn slide_value(value: &folio_component::Value) -> Option<Value> {
    use folio_component::Value as V;
    Some(match value {
        V::Str(text) => Value::Str(text.clone()),
        V::Int(n) => Value::Int(*n),
        V::Number(n) => Value::Float(*n),
        V::Bool(b) => Value::Bool(*b),
        V::Array(items) => Value::Array(items.iter().filter_map(slide_value).collect()),
        _ => return None,
    })
}
