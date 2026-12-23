//! A Word document on a template (SPEC §11.2, `docx-template`, D-111-1):
//! the `.dotx` file the document's root names, read within limits, and
//! what the document sets itself that replaces what the template gives
//! (`@export theme`, a declared page size and margins). The writer
//! ([`folio_ooxml::docx::dotx`]) reuses the template's styles by name and
//! writes the mapping report.

use std::sync::Arc;

use ecow::{EcoString, eco_format};
use folio_component::Value;
use folio_core::db::{Build, Db, FileKind, data_file, report_read};
use folio_core::diag::{self, Diagnostic};
use folio_core::project::ProjectPath;
use folio_core::style::{DeclValue, Declared, Styled};
use folio_ooxml::docx::{DocxTemplate, Dotx, read_dotx};
use folio_ooxml::template::Limits;
use folio_ooxml::theme::{ColorSlot, FontSlot, Rgb};
use folio_syntax::Span;

/// The code of the errors and warnings about a Word template.
pub(crate) const CODE: &str = "docx-template";

/// The template the document's root names, read, with what the document
/// maps over it; `None` where it names none, or, with an error at the
/// declaration, a file that is missing or that Folio cannot use, when the
/// document is written on Folio's own styles instead.
pub(super) fn template(db: &dyn Db, build: Build<'_>, styled: &Styled) -> Option<DocxTemplate> {
    let props = &*styled.properties;
    let Some(Value::Str(text)) = styled
        .root
        .style
        .value(props, props.builtin("docx-template"))
    else {
        return None;
    };
    let path = ProjectPath::new(text)?;
    let cascade = folio_core::style::cascade(db, build);
    let id = props.builtin("docx-template");
    // The declaration that named it: the last in the cascade to name this
    // file, else the document.
    let span = cascade
        .rules
        .iter()
        .rev()
        .flat_map(|rule| rule.declarations.iter().rev())
        .find(|decl| {
            decl.prop == id
                && matches!(&decl.value, DeclValue::Value(Declared::Value(
                    folio_core::eval::Value::Str(s))) if s.as_str() == path.as_str())
        })
        .map_or(styled.root.span, |decl| decl.span);
    let dotx = load(db, build, &path, span)?;
    let mut template = DocxTemplate::new(dotx);
    let exported = &cascade.theme;
    template.colors = exported
        .colors
        .iter()
        .filter_map(|(name, c)| Some((ColorSlot::from_name(name)?, Rgb(c.r, c.g, c.b))))
        .collect();
    template.colors.sort_by_key(|(slot, _)| *slot);
    if let Some(major) = &exported.major_font {
        template.fonts.push((FontSlot::Major, major.to_string()));
    }
    if let Some(minor) = &exported.minor_font {
        template.fonts.push((FontSlot::Minor, minor.to_string()));
    }
    // What the stylesheets declare of the page is the document's own.
    let declares = |names: &[&str]| {
        cascade.rules.iter().any(|rule| {
            rule.declarations.iter().any(|decl| {
                let property = props.get(decl.prop);
                property.name.namespace.is_none() && names.contains(&property.name.name.as_str())
            })
        })
    };
    template.page_size = declares(&["page-size"]);
    template.margins = declares(&[
        "margin-top",
        "margin-bottom",
        "margin-inner",
        "margin-outer",
    ]);
    Some(template)
}

/// The template at `path`, read; `None`, with an error at `span`, for a
/// file that is missing or that Folio cannot use.
fn load(db: &dyn Db, build: Build<'_>, path: &ProjectPath, span: Span) -> Option<Arc<Dotx>> {
    let project = build.project(db);
    report_read(db, path.clone(), FileKind::Template);
    let error = |message: EcoString| {
        diag::report(
            db,
            Diagnostic::error(span, message)
                .with_code(CODE)
                .with_hint("the document is written with Folio's own styles instead"),
        );
    };
    // A file the project has but cannot read: why, at the declaration.
    if let Some(file) = project.files(db).get(path)
        && let Err(why) = file.content(db).try_load()
    {
        error(eco_format!(
            "cannot read the template `{}`: {why}",
            path.as_str()
        ));
        return None;
    }
    let Some(file) = data_file(db, project, path.clone()) else {
        error(eco_format!(
            "the template `{}` does not exist",
            path.as_str()
        ));
        return None;
    };
    let read = match read_dotx(file.bytes(db), Limits::default()) {
        Ok(read) => read,
        Err(why) => {
            error(eco_format!(
                "cannot use the template `{}`: {why}",
                path.as_str()
            ));
            return None;
        }
    };
    if !read.unsupported.is_empty() {
        error(eco_format!(
            "the headers, footers, theme or numbering of the template `{}` name parts Folio does not copy: {}",
            path.as_str(),
            read.unsupported
                .iter()
                .map(|name| format!("`{name}`"))
                .collect::<Vec<_>>()
                .join(", ")
        ));
        return None;
    }
    if read.macros {
        diag::report(
            db,
            Diagnostic::warning(
                span,
                eco_format!(
                    "the template `{}` holds macros, which are left out",
                    path.as_str()
                ),
            )
            .with_code(CODE),
        );
    }
    Some(Arc::new(read))
}
