//! The JSON form of export reports (SPEC §2.5, §11.2): what
//! `folio build --report export` and `folio check --report export` write as
//! the JSON document's `export` (`docs/diagnostics-json.md`), and what a
//! host application is given beside a DOCX or PPTX build's bytes.
//!
//! [`report_json`] gives one build's report: its items and, for a deck,
//! its animation coverage in sum. The names this form gives the reports'
//! reasons and kinds ([`split_name`], [`still_name`], [`reason_name`],
//! [`kind_name`], [`origin_name`]) are shared with the command line's
//! listing.

use folio_syntax::DiagSpan;
use serde::Serialize;

use crate::diag::{Files, Location, locate};
use crate::{
    CoverageSummary, DirectReason, ExportItem, ExportReport, ReportItem, ReportStyleKind,
    SplitReason, StillReason, StyleOrigin, World,
};

/// An export report in its JSON form, without its build: its items, in
/// the order the writer first reported them, and a deck's animation
/// coverage in sum.
#[derive(Debug, Clone, Serialize)]
pub struct ReportJson {
    /// Its items; those of a kind this version cannot show are left out.
    items: Vec<ItemEntry>,
    /// The animation coverage of a deck in sum, where a slide has steps or
    /// animates.
    #[serde(skip_serializing_if = "Option::is_none")]
    coverage: Option<SummaryEntry>,
}

/// An export report in its JSON form ([`ReportJson`]).
pub fn report_json(world: &World, report: &ExportReport) -> ReportJson {
    ReportJson {
        items: report
            .items
            .iter()
            .filter_map(|i| entry(world, i))
            .collect(),
        coverage: report.coverage_summary().map(SummaryEntry::from),
    }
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
    timed: u32,
    interactive: u32,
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
            timed: s.timed,
            interactive: s.interactive,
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
    /// A block a Word file holds as a paragraph for each of its lines.
    FixedLines {
        element: String,
        count: u32,
        location: Option<Location>,
    },
    /// A grid a PowerPoint file holds as shapes, not as a table (#1639).
    Grid {
        reason: &'static str,
        holds: Option<String>,
        ungrouped: bool,
        location: Option<Location>,
    },
    /// An inline box a PowerPoint file draws as a shape where Folio's
    /// layout sets it.
    Placed {
        element: String,
        count: u32,
        location: Option<Location>,
    },
    /// A picture a PowerPoint file places over a slide's text where
    /// Folio's layout sets it, such as an icon.
    OverText {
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
        timed: u32,
        interactive: u32,
        frame_slides: u32,
        samples: u32,
        transition: Option<String>,
        still: Vec<StillEntry>,
        location: Option<Location>,
    },
}

/// Where an item was first met, with its byte range counted from the
/// file's first byte, as those of diagnostics are.
pub fn item_location(world: &World, item: &ExportItem) -> Option<Location> {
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
            location: item_location(world, item),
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
            location: item_location(world, item),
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
            location: item_location(world, item),
        },
        ReportItem::FromPages { element, count, .. } => ItemEntry::FromPages {
            element: element.clone(),
            count: *count,
            location: item_location(world, item),
        },
        ReportItem::FixedLines { element, count, .. } => ItemEntry::FixedLines {
            element: element.clone(),
            count: *count,
            location: item_location(world, item),
        },
        ReportItem::Grid {
            holds, ungrouped, ..
        } => ItemEntry::Grid {
            reason: match holds {
                Some(_) => "content",
                None => "asked",
            },
            holds: holds.clone(),
            ungrouped: *ungrouped,
            location: item_location(world, item),
        },
        ReportItem::Placed { element, count, .. } => ItemEntry::Placed {
            element: element.clone(),
            count: *count,
            location: item_location(world, item),
        },
        ReportItem::OverText { element, count, .. } => ItemEntry::OverText {
            element: element.clone(),
            count: *count,
            location: item_location(world, item),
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
            timed: c.timed,
            interactive: c.interactive,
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
            location: item_location(world, item),
        },
        _ => return None,
    })
}

/// Why a step starts a slide, as the JSON document names it.
pub fn split_name(reason: SplitReason) -> Option<&'static str> {
    Some(match reason {
        SplitReason::Moved => "moved",
        SplitReason::Partial => "partial",
        SplitReason::Unsupported => "unsupported",
        SplitReason::Still => "still",
        SplitReason::Black => "black",
        SplitReason::Overflow => "overflow",
        SplitReason::Samples => "samples",
        _ => return None,
    })
}

/// Why PowerPoint does not play something, as the JSON document names it.
pub fn still_name(reason: StillReason) -> Option<&'static str> {
    Some(match reason {
        StillReason::Start => "start",
        StillReason::FinalState => "final-state",
        StillReason::Fallback => "fallback",
        StillReason::Live => "live",
        StillReason::Clicks => "clicks",
        StillReason::Figures => "figures",
        StillReason::Restyled => "restyled",
        _ => return None,
    })
}

/// The style a style is based on, if it is another: a style is never
/// listed as based on itself, which the writer reports for `Normal`
/// (#1011).
pub fn own_base<'a>(based_on: &'a Option<String>, id: &str) -> Option<&'a str> {
    based_on.as_deref().filter(|b| *b != id)
}

/// A reason for direct formatting, as the JSON document names it.
pub fn reason_name(reason: DirectReason) -> Option<&'static str> {
    Some(match reason {
        DirectReason::ContentOverride => "content-override",
        DirectReason::NoStyleEquivalent => "no-style-equivalent",
        DirectReason::FixedPlace => "fixed-place",
        DirectReason::FittedToSlide => "fitted-to-slide",
        DirectReason::NoExportName => "no-export-name",
        DirectReason::FixedText => "fixed-text",
        _ => return None,
    })
}

/// What a style styles, as the JSON document names it.
pub fn kind_name(kind: ReportStyleKind) -> Option<&'static str> {
    Some(match kind {
        ReportStyleKind::Paragraph => "paragraph",
        ReportStyleKind::Character => "character",
        ReportStyleKind::Table => "table",
        _ => return None,
    })
}

/// Where a style landed, as the JSON document names it.
pub fn origin_name(origin: StyleOrigin) -> Option<&'static str> {
    Some(match origin {
        StyleOrigin::Folio => "folio",
        StyleOrigin::Template => "template",
        _ => return None,
    })
}
