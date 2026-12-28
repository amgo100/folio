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
//!
//! A deck's report ends with its animation coverage (#127): a line per
//! slide that has steps or animates, then the totals.
//!
//! ```text
//! export report of slides (pptx):
//!   main.fol:12:2: slide 3 `The range` (PowerPoint's slide 4): 4 steps on 2 slides; 2 clicks: entrance Fade ×2, exit Fade; split at step 3 (moved: paragraph 2 of the body); transition Fade
//!   animation coverage of 1 slide, on 2 PowerPoint slides: 3 native effects on 1 slide, 1 split, 1 transition
//! ```

use folio::export_json::{
    ReportJson, item_location as location, kind_name, origin_name, own_base, reason_name,
    report_json, split_name, still_name,
};
use folio::{BuildKey, Coverage, CoverageSummary, ExportItem, Failed, ReportItem, World};
use serde::Serialize;

use super::build::{BuildName, Report, build_name_text, error};

/// The export report of one build in the JSON document: the build, then
/// the report as [`folio::export_json`] writes it.
#[derive(Debug, Clone, Serialize)]
pub(super) struct ExportEntry {
    /// The build.
    #[serde(flatten)]
    build: BuildName,
    /// Its items and a deck's coverage.
    #[serde(flatten)]
    report: ReportJson,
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
            report: report_json(world, r),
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
        let mut lines: Vec<String> = r.items.iter().filter_map(|i| line(world, i)).collect();
        lines.extend(r.coverage_summary().map(|s| summary_line(&s)));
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
                "fitted-to-slide" => "smaller than set, to fit its PowerPoint slide",
                "fixed-place" => "placed as Folio's pages set it, which does not follow edits",
                "fixed-text" => {
                    return Some(format!(
                        "{}written as fixed text, which does not follow edits: {property} on \
                         {element}{}",
                        at(),
                        times(*count)
                    ));
                }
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
        ReportItem::FromPages { element, count, .. } => format!(
            "{}frame placed from Folio's pages: {element}; it follows Folio's page breaks and can \
             drift from the text after edits in Word{}",
            at(),
            times(*count)
        ),
        ReportItem::FixedLines { element, count, .. } => format!(
            "{}lines that do not re-wrap in Word: {element}; each line over its ruled lines is a \
             paragraph of its own{}",
            at(),
            times(*count)
        ),
        ReportItem::Grid {
            holds, ungrouped, ..
        } => {
            let why = match holds {
                Some(element) => format!("a PowerPoint table cannot hold its {element}"),
                None => "`pptx-grid: shapes`".to_owned(),
            };
            let apart = match ungrouped {
                true => ", ungrouped for steps",
                false => "",
            };
            format!("{}grid written as shapes{apart}, not a table: {why}", at())
        }
        ReportItem::Placed { element, count, .. } => format!(
            "{}box drawn as a shape where Folio sets it: {element}; it stays behind its text \
             until the text is edited in PowerPoint{}",
            at(),
            times(*count)
        ),
        ReportItem::OverText { element, count, .. } => format!(
            "{}picture placed over the text where Folio sets it: {element}; it stays there \
             until the text is edited in PowerPoint{}",
            at(),
            times(*count)
        ),
        ReportItem::Font {
            family, embedded, ..
        } => match embedded {
            true => format!("font {family}: embedded"),
            false => format!("font {family}: not embedded, recipients need it"),
        },
        ReportItem::Animation(c) => format!("{}{}", at(), coverage_line(c)),
        _ => return None,
    })
}

/// A number of things, in the singular or the plural.
fn count(n: u32, one: &str, many: &str) -> String {
    match n {
        1 => format!("1 {one}"),
        n => format!("{n} {many}"),
    }
}

/// A slide's animation coverage as a line of the listing.
fn coverage_line(c: &Coverage) -> String {
    let mut line = format!("slide {}", c.slide);
    if let Some(title) = &c.title {
        line.push_str(&format!(" `{title}`"));
    }
    // Where the slides before it made more than one each, PowerPoint
    // numbers it otherwise.
    if c.powerpoint_slide != c.slide {
        line.push_str(&format!(" (PowerPoint's slide {})", c.powerpoint_slide));
    }
    line.push_str(&format!(
        ": {} on {}",
        count(c.steps, "step", "steps"),
        count(c.slides, "slide", "slides")
    ));
    let mut parts = Vec::new();
    if c.clicks > 0 || !c.effects.is_empty() {
        let effects: Vec<String> = c
            .effects
            .iter()
            .map(|e| match e.count {
                1 => format!("{} {}", e.class, e.preset),
                n => format!("{} {} ×{n}", e.class, e.preset),
            })
            .collect();
        let mut part = count(c.clicks, "click", "clicks");
        if !effects.is_empty() {
            part.push_str(&format!(": {}", effects.join(", ")));
        }
        if c.swaps > 0 {
            part.push_str(&format!(
                " ({} among them)",
                count(c.swaps, "swap", "swaps")
            ));
        }
        parts.push(part);
    }
    for split in &c.splits {
        let Some(reason) = split_name(split.reason) else {
            continue;
        };
        let reason = match &split.object {
            Some(object) => format!("{reason}: {object}"),
            None => reason.to_owned(),
        };
        parts.push(format!("split at step {} ({reason})", split.step));
    }
    if c.motions > 0 {
        parts.push(count(c.motions, "motion path", "motion paths"));
    }
    if c.flipbooks > 0 {
        parts.push(count(c.flipbooks, "flipbook", "flipbooks"));
    }
    if c.timed > 0 {
        parts.push(count(c.timed, "timed animation", "timed animations"));
    }
    if c.interactive > 0 {
        parts.push(count(
            c.interactive,
            "element changed by clicks on it",
            "elements changed by clicks on them",
        ));
    }
    if c.frame_slides > 0 {
        // PowerPoint takes 10–33 ms longer than each frame's time over each
        // slide change, so a long run plays late (SPEC §16.2, #1325).
        parts.push(format!(
            "{}, which PowerPoint plays a little late",
            count(c.frame_slides, "frame slide", "frame slides")
        ));
    }
    if c.samples > 0 {
        parts.push(count(c.samples, "sample slide", "sample slides"));
    }
    if let Some(transition) = &c.transition {
        parts.push(format!("transition {transition}"));
    }
    for still in &c.still {
        let why = match still_name(still.reason) {
            Some("start") => "not played: starts other than on a step",
            Some("final-state") => "not played: its final state",
            Some("fallback") => "not played: its static fallback",
            Some("live") => "not played: its static rendering",
            Some("clicks") => "not played: a click after its start would end it",
            Some("figures") => "played, its figures as they start until its time is up",
            Some("restyled") => "not changed with the states of a dynamic element",
            _ => continue,
        };
        parts.push(format!("{} {why}", still.element));
    }
    if !parts.is_empty() {
        line.push_str("; ");
        line.push_str(&parts.join("; "));
    }
    line
}

/// A deck's animation coverage in sum, as the last line of its listing.
fn summary_line(s: &CoverageSummary) -> String {
    let mut line = format!(
        "animation coverage of {}, on {}: {} on {}",
        count(s.slides, "slide", "slides"),
        count(s.powerpoint_slides, "PowerPoint slide", "PowerPoint slides"),
        count(s.effects, "native effect", "native effects"),
        count(s.slides_with_effects, "slide", "slides"),
    );
    for (n, one, many) in [
        (s.splits, "split", "splits"),
        (s.motions, "motion path", "motion paths"),
        (s.flipbooks, "flipbook", "flipbooks"),
        (s.timed, "timed animation", "timed animations"),
        (
            s.interactive,
            "element changed by clicks on it",
            "elements changed by clicks on them",
        ),
        (s.frame_slides, "frame slide", "frame slides"),
        (s.samples, "sample slide", "sample slides"),
        (s.transitions, "transition", "transitions"),
        (s.still, "thing not played", "things not played"),
    ] {
        if n > 0 {
            line.push_str(&format!(", {}", count(n, one, many)));
        }
    }
    line
}
