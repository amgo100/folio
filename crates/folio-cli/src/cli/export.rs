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

use folio::diag::{Files, Location, locate};
use folio::{
    BuildKey, Coverage, CoverageSummary, DirectReason, ExportItem, Failed, ReportItem,
    ReportStyleKind, SplitReason, StillReason, StyleOrigin, World,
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
    /// The animation coverage of a deck in sum, where a slide has steps or
    /// animates.
    #[serde(skip_serializing_if = "Option::is_none")]
    coverage: Option<SummaryEntry>,
}

/// [`CoverageSummary`] in the JSON document.
#[derive(Debug, Clone, Serialize)]
struct SummaryEntry {
    slides: u32,
    powerpoint_slides: u32,
    steps: u32,
    clicks: u32,
    effects: u32,
    slides_with_effects: u32,
    swaps: u32,
    splits: u32,
    motions: u32,
    flipbooks: u32,
    frame_slides: u32,
    samples: u32,
    transitions: u32,
    still: u32,
}

impl From<CoverageSummary> for SummaryEntry {
    fn from(s: CoverageSummary) -> Self {
        Self {
            slides: s.slides,
            powerpoint_slides: s.powerpoint_slides,
            steps: s.steps,
            clicks: s.clicks,
            effects: s.effects,
            slides_with_effects: s.slides_with_effects,
            swaps: s.swaps,
            splits: s.splits,
            motions: s.motions,
            flipbooks: s.flipbooks,
            frame_slides: s.frame_slides,
            samples: s.samples,
            transitions: s.transitions,
            still: s.still,
        }
    }
}

/// A native effect count of a slide in the JSON document.
#[derive(Debug, Clone, Serialize)]
struct EffectEntry {
    class: String,
    preset: String,
    count: u32,
}

/// A split of a slide in the JSON document.
#[derive(Debug, Clone, Serialize)]
struct SplitEntry {
    step: u32,
    reason: &'static str,
    object: Option<String>,
}

/// Something PowerPoint does not play, in the JSON document.
#[derive(Debug, Clone, Serialize)]
struct StillEntry {
    element: String,
    reason: &'static str,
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
    /// A block decoration a Word file draws as Folio's pages set it.
    FromPages {
        element: String,
        count: u32,
        location: Option<Location>,
    },
    /// A font the file uses.
    Font { family: String, embedded: bool },
    /// How PowerPoint plays a slide's steps and animations (#127).
    Animation {
        slide: u32,
        powerpoint_slide: u32,
        title: Option<String>,
        steps: u32,
        slides: u32,
        clicks: u32,
        effects: Vec<EffectEntry>,
        swaps: u32,
        splits: Vec<SplitEntry>,
        motions: u32,
        flipbooks: u32,
        frame_slides: u32,
        samples: u32,
        transition: Option<String>,
        still: Vec<StillEntry>,
        location: Option<Location>,
    },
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
            coverage: r.coverage_summary().map(SummaryEntry::from),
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
        ReportItem::FromPages { element, count, .. } => ItemEntry::FromPages {
            element: element.clone(),
            count: *count,
            location: location(world, item),
        },
        ReportItem::Font {
            family, embedded, ..
        } => ItemEntry::Font {
            family: family.clone(),
            embedded: *embedded,
        },
        ReportItem::Animation(c) => ItemEntry::Animation {
            slide: c.slide,
            powerpoint_slide: c.powerpoint_slide,
            title: c.title.clone(),
            steps: c.steps,
            slides: c.slides,
            clicks: c.clicks,
            effects: c
                .effects
                .iter()
                .map(|e| EffectEntry {
                    class: e.class.clone(),
                    preset: e.preset.clone(),
                    count: e.count,
                })
                .collect(),
            swaps: c.swaps,
            splits: c
                .splits
                .iter()
                .filter_map(|s| {
                    Some(SplitEntry {
                        step: s.step,
                        reason: split_name(s.reason)?,
                        object: s.object.clone(),
                    })
                })
                .collect(),
            motions: c.motions,
            flipbooks: c.flipbooks,
            frame_slides: c.frame_slides,
            samples: c.samples,
            transition: c.transition.clone(),
            still: c
                .still
                .iter()
                .filter_map(|s| {
                    Some(StillEntry {
                        element: s.element.clone(),
                        reason: still_name(s.reason)?,
                    })
                })
                .collect(),
            location: location(world, item),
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
        ReportItem::FromPages { element, count, .. } => format!(
            "{}frame placed from Folio's pages: {element}; it follows Folio's page breaks and can \
             drift from the text after edits in Word{}",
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

/// Why a step starts a slide, as the JSON document names it.
fn split_name(reason: SplitReason) -> Option<&'static str> {
    Some(match reason {
        SplitReason::Moved => "moved",
        SplitReason::Partial => "partial",
        SplitReason::Unsupported => "unsupported",
        SplitReason::Still => "still",
        SplitReason::Overflow => "overflow",
        SplitReason::Samples => "samples",
        _ => return None,
    })
}

/// Why PowerPoint does not play something, as the JSON document names it.
fn still_name(reason: StillReason) -> Option<&'static str> {
    Some(match reason {
        StillReason::Start => "start",
        StillReason::FinalState => "final-state",
        StillReason::Fallback => "fallback",
        StillReason::Live => "live",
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
