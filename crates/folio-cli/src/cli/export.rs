//! `--report export` on `folio build` and `folio check` (SPEC §2.5,
//! §11.2): the export report of each DOCX and PPTX build, which says what
//! the file could not say as Office says it.
//!
//! With `--diagnostics json` it is the document's `export`
//! (`docs/diagnostics-json.md`); otherwise a short listing on standard
//! output, a heading per build and an indented line per item:
//!
//! ```text
//! export report of notes (docx):
//!   main.fol:7:1: direct formatting (content override): break-before on paragraph
//!   style `heading 1` (paragraph): Folio's `Heading1`, based on `Normal`; sets font-size
//!   font Source Serif 4: not embedded, recipients need it
//! ```

use folio::diag::{Files, Location, locate};
use folio::{
    BuildKey, DirectReason, ExportItem, Failed, ReportItem, ReportStyleKind, StyleOrigin, World,
};
use folio_syntax::DiagSpan;
use serde::Serialize;

use super::build::{BuildName, Report, build_name_text, error};

/// The export report of one build in the JSON document.
#[derive(Debug, Clone, Serialize)]
pub(super) struct ExportEntry {
    /// The build.
    #[serde(flatten)]
    build: BuildName,
    /// Its items, in the order the writer first reported them.
    items: Vec<ItemEntry>,
}

/// One item of an export report in the JSON document.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
enum ItemEntry {
    /// A property Office cannot express, left out of the file.
    Unsupported {
        property: String,
        element: String,
        count: u32,
        location: Option<Location>,
    },
    /// A property written as direct formatting.
    Direct {
        property: String,
        element: String,
        reason: &'static str,
        count: u32,
        location: Option<Location>,
    },
    /// Where one of the document's styles landed (the mapping report).
    Style {
        name: String,
        styles: &'static str,
        origin: &'static str,
        id: String,
        based_on: Option<String>,
        differences: Vec<String>,
    },
    /// A drawing asked for as shapes and written as its picture.
    Picture {
        element: String,
        reason: String,
        count: u32,
        location: Option<Location>,
    },
    /// A font the file uses.
    Font { family: String, embedded: bool },
}

/// Lists the export reports of the DOCX and PPTX builds among `clean`,
/// the chosen builds that ran without errors and wrote their file or, for
/// `folio check`, would have ([`folio::export_report`]), in the JSON
/// document or on standard output. A build with errors writes no file, so
/// it has no report to list. It returns whether it failed.
pub(super) fn report_export(
    world: &World,
    _chosen: &[BuildKey],
    clean: &[BuildKey],
    report: &mut Report,
) -> bool {
    let reports = match folio::export_report(world, clean.iter().cloned()) {
        Ok(reports) => reports,
        Err(Failed::Internal(error)) => {
            report.diagnostics(world, &[error]);
            return true;
        }
        // Nothing edits the world of a command, so this does not happen.
        Err(Failed::Cancelled) => {
            let message = "listing the export reports was cancelled".to_owned();
            report.diagnostics(world, &[error(message)]);
            return true;
        }
    };
    let entries = reports
        .iter()
        .map(|r| ExportEntry {
            build: BuildName::from(&r.build),
            items: r.items.iter().filter_map(|i| entry(world, i)).collect(),
        })
        .collect();
    if report.export(entries) {
        return false;
    }
    for r in &reports {
        let name = build_name_text(
            r.build.variant.as_ref().map(|v| v.as_str()),
            r.build.version.as_ref().map(|v| v.as_str()),
            r.build.target.as_str(),
        );
        let lines: Vec<String> = r.items.iter().filter_map(|i| line(world, i)).collect();
        if lines.is_empty() {
            outln!("export report of {name}: nothing to report");
            continue;
        }
        outln!("export report of {name}:");
        for line in lines {
            outln!("  {line}");
        }
    }
    false
}

/// Where an item was first met, with its byte range counted from the
/// file's first byte, as those of diagnostics are.
fn location(world: &World, item: &ExportItem) -> Option<Location> {
    let mut location = locate(world, DiagSpan::from(item.span?))?;
    let start = world.text_start(location.id);
    location.bytes = location.bytes.start + start..location.bytes.end + start;
    Some(location)
}

/// An item in the JSON document; `None` for a kind of item this version
/// does not know how to show.
fn entry(world: &World, item: &ExportItem) -> Option<ItemEntry> {
    Some(match &item.item {
        ReportItem::Unsupported {
            property,
            element,
            count,
            ..
        } => ItemEntry::Unsupported {
            property: property.clone(),
            element: element.clone(),
            count: *count,
            location: location(world, item),
        },
        ReportItem::Direct {
            property,
            element,
            reason,
            count,
            ..
        } => ItemEntry::Direct {
            property: property.clone(),
            element: element.clone(),
            reason: reason_name(*reason)?,
            count: *count,
            location: location(world, item),
        },
        ReportItem::Style {
            name,
            kind,
            origin,
            id,
            based_on,
            differences,
            ..
        } => ItemEntry::Style {
            name: name.clone(),
            styles: kind_name(*kind)?,
            origin: origin_name(*origin)?,
            id: id.clone(),
            based_on: own_base(based_on, id).map(str::to_owned),
            differences: differences.clone(),
        },
        ReportItem::Picture {
            element,
            reason,
            count,
            ..
        } => ItemEntry::Picture {
            element: element.clone(),
            reason: reason.clone(),
            count: *count,
            location: location(world, item),
        },
        ReportItem::Font {
            family, embedded, ..
        } => ItemEntry::Font {
            family: family.clone(),
            embedded: *embedded,
        },
        _ => return None,
    })
}

/// An item as a line of the listing.
fn line(world: &World, item: &ExportItem) -> Option<String> {
    let at = || match location(world, item) {
        Some(at) => format!("{}:{}:{}: ", at.path, at.start.line, at.start.column),
        None => String::new(),
    };
    let times = |count: u32| match count {
        1 => String::new(),
        n => format!(" ({n} times)"),
    };
    Some(match &item.item {
        ReportItem::Unsupported {
            property,
            element,
            count,
            ..
        } => format!(
            "{}left out, as Office cannot express it: {property} on {element}{}",
            at(),
            times(*count)
        ),
        ReportItem::Direct {
            property,
            element,
            reason,
            count,
            ..
        } => {
            let why = match reason_name(*reason)? {
                "content-override" => "content override",
                "no-style-equivalent" => "no style equivalent",
                _ => "no export name",
            };
            format!(
                "{}direct formatting ({why}): {property} on {element}{}",
                at(),
                times(*count)
            )
        }
        ReportItem::Style {
            name,
            kind,
            origin,
            id,
            based_on,
            differences,
            ..
        } => {
            let mut line = format!("style `{name}` ({}): ", kind_name(*kind)?);
            match origin_name(*origin)? {
                "folio" => line.push_str(&format!("Folio's `{id}`")),
                _ => line.push_str(&format!("the template's `{id}`")),
            }
            if let Some(based_on) = own_base(based_on, id) {
                line.push_str(&format!(", based on `{based_on}`"));
            }
            if !differences.is_empty() {
                let list = differences.join(", ");
                match origin_name(*origin)? {
                    "folio" => line.push_str(&format!("; sets {list}")),
                    _ => line.push_str(&format!(
                        "; the stylesheets differ in {list}, which the file shows as the template has them"
                    )),
                }
            }
            line
        }
        ReportItem::Picture {
            element,
            reason,
            count,
            ..
        } => format!(
            "{}a picture, not shapes: {element}, for {reason}{}",
            at(),
            times(*count)
        ),
        ReportItem::Font {
            family, embedded, ..
        } => match embedded {
            true => format!("font {family}: embedded"),
            false => format!("font {family}: not embedded, recipients need it"),
        },
        _ => return None,
    })
}

/// The style a style is based on, if it is another: a style is never
/// listed as based on itself, which the writer reports for `Normal`
/// (#1011).
fn own_base<'a>(based_on: &'a Option<String>, id: &str) -> Option<&'a str> {
    based_on.as_deref().filter(|b| *b != id)
}

/// A reason for direct formatting, as the JSON document names it.
fn reason_name(reason: DirectReason) -> Option<&'static str> {
    Some(match reason {
        DirectReason::ContentOverride => "content-override",
        DirectReason::NoStyleEquivalent => "no-style-equivalent",
        DirectReason::NoExportName => "no-export-name",
        _ => return None,
    })
}

/// What a style styles, as the JSON document names it.
fn kind_name(kind: ReportStyleKind) -> Option<&'static str> {
    Some(match kind {
        ReportStyleKind::Paragraph => "paragraph",
        ReportStyleKind::Character => "character",
        ReportStyleKind::Table => "table",
        _ => return None,
    })
}

/// Where a style landed, as the JSON document names it.
fn origin_name(origin: StyleOrigin) -> Option<&'static str> {
    Some(match origin {
        StyleOrigin::Folio => "folio",
        StyleOrigin::Template => "template",
        _ => return None,
    })
}
