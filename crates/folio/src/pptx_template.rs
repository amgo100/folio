//! A PowerPoint deck on a template (SPEC §11.3, `pptx-template`): the
//! `.potx` file a slide master names, read within limits, whose master,
//! theme, slide size and layouts the deck is written on (D-903-2), the
//! slides' layouts matched to its layouts by name (D-903-3).
//!
//! Each choice those decisions cover is a function of its own here, so
//! that another answer changes one function.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use ecow::{EcoString, eco_format};
use folio_core::db::{Build, Db, FileKind, data_file, report_read};
use folio_core::diag::{self, Diagnostic};
use folio_core::pipeline::slides::{PptxTemplate, SlideLayout, SlideMaster};
use folio_core::style::{ExportTheme, GroupId, Properties};
use folio_ooxml::deck::{Layout, LayoutPlaceholder, PlaceholderKind};
use folio_ooxml::template::{Limits, Template, read_template};
use folio_syntax::Span;

/// The code of the errors and warnings about a template.
pub(crate) const CODE: &str = "pptx-template";

/// The code of the warnings about what a template replaces.
pub(crate) const IGNORED: &str = "pptx-template-ignored";

/// The code of the warning about a layout the template lacks.
pub(crate) const LAYOUT: &str = "pptx-template-layout";

/// The template a slide master names, read; `None`, with an error at the
/// declaration, for a file that is missing or that Folio cannot use, when
/// the deck is written on its own master instead.
pub(crate) fn load(
    db: &dyn Db,
    build: Build<'_>,
    template: &PptxTemplate,
) -> Option<Arc<Template>> {
    let project = build.project(db);
    let path = &template.path;
    report_read(db, path.clone(), FileKind::Template);
    let error = |message: EcoString| {
        diag::report(
            db,
            Diagnostic::error(template.span, message)
                .with_code(CODE)
                .with_hint("the slides are written on a master of Folio's own instead"),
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
    let read = match read_template(file.bytes(db), Limits::default()) {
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
            "the template `{}` holds parts Folio does not copy: {}",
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
                template.span,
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

/// Warns of what the template replaces (D-903-2 A): the master's own look,
/// `@export theme`, and a `slide-size` other than the template's. The
/// template's master, theme and slide size are written as they are.
pub(crate) fn warn_replaced(
    db: &dyn Db,
    props: &Properties,
    master: &SlideMaster,
    template: &PptxTemplate,
    read: &Template,
    exported: &ExportTheme,
    laid: (i64, i64),
) {
    let warn = |span: Span, message: EcoString| {
        diag::report(
            db,
            Diagnostic::warning(span, message)
                .with_code(IGNORED)
                .with_hint("the template's slide master gives it; change it in the template"),
        );
    };
    for placeholder in &master.placeholders {
        warn(
            placeholder.rule.span(),
            eco_format!(
                "the `{}` placeholder of a slide master with a `pptx-template` is left out of \
                 the PowerPoint file",
                placeholder.name
            ),
        );
    }
    // Page properties set the pages of PDF slides, which a template does
    // not change; the others are the master's look in PowerPoint.
    for decl in master
        .declarations
        .iter()
        .filter(|d| props.get(d.prop).group != GroupId::PAGE)
    {
        warn(
            decl.span,
            "the declarations of a slide master with a `pptx-template` are left out of the \
             PowerPoint file"
                .into(),
        );
    }
    if !exported.colors.is_empty() || exported.major_font.is_some() || exported.minor_font.is_some()
    {
        warn(
            template.span,
            "`@export theme` is left out of a PowerPoint file written on a template, whose \
             theme it keeps"
                .into(),
        );
    }
    if let Some(span) = master.sized
        && laid != read.size
    {
        warn(
            span,
            "the slides take the template's size, not this one; what Folio places on them is \
             scaled to fit"
                .into(),
        );
    }
}

/// The deck's layouts from the template's, in its order, each with its
/// title, body and picture placeholders and its other text placeholders by
/// their type, where they are (D-903-4 A): the frames slides are measured
/// and fitted in. The template's date, footer, header and slide-number
/// placeholders are its own, and left as they are.
pub(crate) fn layouts(read: &Template) -> Vec<Layout> {
    read.layouts
        .iter()
        .map(|layout| {
            let mut placeholders: Vec<(u8, u32, LayoutPlaceholder)> = layout
                .placeholders
                .iter()
                .filter_map(|ph| {
                    let (rank, kind) = match ph.kind.as_str() {
                        "title" | "ctrTitle" => (0, PlaceholderKind::Title),
                        "body" | "obj" => (1, PlaceholderKind::Body),
                        "pic" => (2, PlaceholderKind::Picture),
                        "dt" | "ftr" | "hdr" | "sldNum" => return None,
                        other => (3, PlaceholderKind::Other(other.to_owned())),
                    };
                    let frame = read.frame(ph)?;
                    let anchor = None;
                    Some((
                        rank,
                        ph.idx,
                        LayoutPlaceholder {
                            shape: None,
                            align: None,
                            kind,
                            frame,
                            anchor,
                        },
                    ))
                })
                .collect();
            // The body slides fill is the one of the lowest index; pictures
            // go in order of their index.
            placeholders.sort_by_key(|(rank, idx, _)| (*rank, *idx));
            Layout {
                name: layout.name.clone(),
                placeholders: placeholders.into_iter().map(|(_, _, p)| p).collect(),
            }
        })
        .collect()
}

/// Matches the stylesheets' layouts to the template's by name (D-903-3 A).
/// A name the template lacks is warned of, once, at its `slide-layout`, and
/// takes the template's first layout with the same placeholders (title,
/// body, pictures), or else its "Title and Content", or else its first.
pub(crate) struct Matcher<'a> {
    layouts: &'a [Layout],
    by_name: HashMap<&'a str, usize>,
    sheet: &'a [SlideLayout],
    warned: BTreeSet<EcoString>,
}

impl<'a> Matcher<'a> {
    /// A matcher for the template's layouts ([`layouts`]).
    pub(crate) fn new(layouts: &'a [Layout], sheet: &'a [SlideLayout]) -> Self {
        let mut by_name = HashMap::new();
        for (i, layout) in layouts.iter().enumerate() {
            by_name.entry(layout.name.as_str()).or_insert(i);
        }
        Self {
            layouts,
            by_name,
            sheet,
            warned: BTreeSet::new(),
        }
    }

    /// The template layout of a slide that asks for a layout by name, or
    /// for none, which takes the stylesheets' first.
    pub(crate) fn index(&mut self, db: &dyn Db, name: Option<&EcoString>) -> usize {
        let name = name.or_else(|| self.sheet.first().map(|l| &l.name));
        let Some(name) = name else {
            return self.fallback(None);
        };
        if let Some(&i) = self.by_name.get(name.as_str()) {
            return i;
        }
        let own = self.sheet.iter().rev().find(|l| &l.name == name);
        let index = self.fallback(own);
        if self.warned.insert(name.clone()) {
            let span = own.map_or(Span::detached(), |l| l.span);
            diag::report(
                db,
                Diagnostic::warning(
                    span,
                    eco_format!(
                        "the template has no layout `{name}`, so its slides take the layout \
                         `{}`",
                        self.layouts.get(index).map_or("", |l| l.name.as_str())
                    ),
                )
                .with_code(LAYOUT)
                .with_hint("name a layout of the template, or add this one to the template"),
            );
        }
        index
    }

    fn fallback(&self, own: Option<&SlideLayout>) -> usize {
        let kinds = |names: &mut dyn Iterator<Item = PlaceholderKind>| {
            let mut out: Vec<PlaceholderKind> = names
                .filter(|k| !matches!(k, PlaceholderKind::Other(_)))
                .collect();
            out.sort_by_key(|k| match k {
                PlaceholderKind::Title => 0,
                PlaceholderKind::Body => 1,
                _ => 2,
            });
            out
        };
        if let Some(own) = own {
            let wanted = kinds(&mut own.areas.iter().map(|a| match a.name.as_str() {
                "title" => PlaceholderKind::Title,
                "body" => PlaceholderKind::Body,
                "picture" => PlaceholderKind::Picture,
                other => PlaceholderKind::Other(other.to_owned()),
            }));
            if let Some(i) = self
                .layouts
                .iter()
                .position(|l| kinds(&mut l.placeholders.iter().map(|p| p.kind.clone())) == wanted)
            {
                return i;
            }
        }
        self.layouts
            .iter()
            .position(|l| l.name == "Title and Content")
            .unwrap_or(0)
    }
}
