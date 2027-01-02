//! The text of content as a shown block of it reads, and the text a link
//! shows (SPEC §4.2, §11.1).

use crate::eval::Value;
use ecow::EcoString;

use crate::db::{Build, Db};
use crate::eval::{Content, Element};
use crate::pipeline::{resolution, step_styled};
use crate::style::{TextPlace, languages};

/// Content as a shown block of it would read ([`Content::reading`]): its
/// formulas by their readings, its images by their `alt` text, its links
/// by their text or else their addresses, its
/// references, citations and totals by the text Resolve gave them, and its
/// numbers as the document's language writes them, with the
/// `decimal-marker` of its root, and its quotation marks as the language of
/// each text does (SPEC §4.4, §7.2, §11.1). The content is `at`.
pub fn reading(db: &dyn Db, build: Build<'_>, at: &TextPlace<'_>, content: &Content) -> EcoString {
    with_reader(db, build, |reader| content.reading(reader, at))
}

/// Content as [`reading`] gives it, in runs that keep its emphasis, code,
/// links and formulas ([`Content::reading_runs`]).
pub fn reading_runs(
    db: &dyn Db,
    build: Build<'_>,
    at: &TextPlace<'_>,
    content: &Content,
) -> Vec<crate::eval::Run> {
    with_reader(db, build, |reader| content.reading_runs(reader, at))
}

/// Calls `read` with what reads the build's content.
fn with_reader<T>(
    db: &dyn Db,
    build: Build<'_>,
    read: impl FnOnce(&crate::eval::Reader<'_>) -> T,
) -> T {
    let default = folio_text::Lang::new(build.project(db).manifest(db).project.lang.v.as_str())
        .unwrap_or_else(folio_text::Lang::english);
    let number = match step_styled(db, build) {
        Some(styled) => {
            let props = &styled.properties;
            let style = &styled.root.style;
            let lang = match style.value(props, props.builtin("lang")) {
                Some(folio_component::Value::Str(tag)) => {
                    folio_text::Lang::new(tag).unwrap_or(default)
                }
                _ => default,
            };
            let marker = style.value(props, props.builtin("decimal-marker"));
            crate::locale::number_format(&lang, marker)
        }
        None => crate::locale::number_format(&default, None),
    };
    let resolution = resolution(db, build);
    // As the text stage shows them: what Resolve gave them, or `??`.
    let shown = |element: &Element| {
        let builtin =
            |name: &str| element.name.namespace.is_none() && element.name.name.as_str() == name;
        let unresolved = || EcoString::from(crate::resolve::UNRESOLVED);
        if let Some(text) = resolution.and_then(|r| r.reference_text(element)) {
            return Some(text.into());
        }
        if builtin("ref") {
            return Some(
                resolution
                    .and_then(|r| r.reference(element.location))
                    .map_or_else(unresolved, |r| r.text.clone()),
            );
        }
        match resolution
            .and_then(|r| r.query(element.location))
            .map(|q| &q.result)
        {
            Some(crate::resolve::QueryResult::Total(text)) => Some(text.clone()),
            Some(crate::resolve::QueryResult::Value(pieces)) => {
                Some(crate::resolve::query::pieces_text(pieces))
            }
            _ => builtin("total").then(unresolved),
        }
    };
    let reader = crate::eval::Reader {
        number,
        quotes: &|at| languages(db, build).quotes(at),
        shown: &shown,
    };
    read(&reader)
}

/// The text a `link` element shows: its body as it reads ([`reading`]),
/// or, where it has none, its address; `None` for any other element.
/// The text stage sets it as one run of the link's own (SPEC §11.1), and
/// the PDF writer's link covers as many bytes of it.
pub fn link_text(db: &dyn Db, build: Build<'_>, element: &Element) -> Option<EcoString> {
    if let Some(address) = crate::eval::link_address(element) {
        return Some(address.clone());
    }
    if element.name.namespace.is_some() || element.name.name.as_str() != "link" {
        return None;
    }
    let Some(Value::Str(_)) = element.field("dest") else {
        return None;
    };
    match element.field(folio_component::BODY) {
        Some(Value::Content(body)) => {
            let at = TextPlace::new(element.location, folio_component::BODY);
            Some(reading(db, build, &at, body))
        }
        _ => None,
    }
}
