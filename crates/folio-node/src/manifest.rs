//! A deck's manifest (#1382) as the JSON object a host is given
//! ([`crate::host::Host::deck_manifest`]): the pages of a deck build in
//! order, each with its slide, step, label and kind, and the deck's slides
//! and sections with their node identities, labels, titles and notes.
//!
//! Slides and pages count from 0 and steps from 1, as everywhere in the
//! host API. A node identity is a string, as element numbers are: it can
//! pass 2^53. The host keys its own data to a slide by it, or by its label,
//! across edits.

use folio::deck_manifest::{ManifestPage, ManifestSection, ManifestSlide, PageKind};
use folio::{DeckManifest, NodeId};
use serde::Serialize;

#[derive(Serialize)]
struct Manifest<'a> {
    pages: Vec<Page<'a>>,
    slides: Vec<Slide<'a>>,
    sections: Vec<Section<'a>>,
    handout_notes: &'a [String],
}

#[derive(Serialize)]
struct Page<'a> {
    index: usize,
    label: &'a str,
    slide: usize,
    step: u32,
    /// `step`, `frame` or `sample`.
    kind: &'static str,
    /// The frame or sample's number, from 1, for those kinds.
    #[serde(skip_serializing_if = "Option::is_none")]
    number: Option<u32>,
    part: usize,
    black: bool,
}

#[derive(Serialize)]
struct Slide<'a> {
    index: usize,
    node: Option<String>,
    label: Option<&'a str>,
    steps: u32,
    section: Option<usize>,
    title: Option<&'a str>,
    speaker_notes: &'a [String],
    notes: Vec<Note<'a>>,
    handout_notes: &'a [String],
    first_page: Option<usize>,
}

/// A speaker note: its steps as ranges, `null` for the whole slide, its text
/// as plain paragraphs and in blocks, and where it is written.
#[derive(Serialize)]
struct Note<'a> {
    steps: Option<&'a [(u32, Option<u32>)]>,
    paragraphs: &'a [String],
    blocks: &'a [folio::live::NoteBlock],
    source: Option<&'a folio::live::NoteSource>,
}

#[derive(Serialize)]
struct Section<'a> {
    title: &'a str,
    level: i64,
    node: Option<String>,
    label: Option<&'a str>,
    first: usize,
    slide: Option<usize>,
    handout_notes: &'a [String],
}

fn node(node: Option<NodeId>) -> Option<String> {
    node.map(|n| n.into_raw().to_string())
}

fn page(page: &ManifestPage) -> Page<'_> {
    let (kind, number) = match page.kind {
        PageKind::Frame(n) => ("frame", Some(n)),
        PageKind::Sample(n) => ("sample", Some(n)),
        _ => ("step", None),
    };
    Page {
        index: page.index,
        label: &page.label,
        slide: page.slide,
        step: page.step,
        kind,
        number,
        part: page.part,
        black: page.black,
    }
}

fn slide(slide: &ManifestSlide) -> Slide<'_> {
    Slide {
        index: slide.index,
        node: node(slide.node),
        label: slide.label.as_deref(),
        steps: slide.steps,
        section: slide.section,
        title: slide.title.as_deref(),
        speaker_notes: &slide.speaker_notes,
        notes: (slide.notes.iter())
            .map(|note| Note {
                steps: note.steps.as_deref(),
                paragraphs: &note.paragraphs,
                blocks: &note.blocks,
                source: note.source.as_ref(),
            })
            .collect(),
        handout_notes: &slide.handout_notes,
        first_page: slide.first_page,
    }
}

fn section(section: &ManifestSection) -> Section<'_> {
    Section {
        title: &section.title,
        level: section.level,
        node: node(section.node),
        label: section.label.as_deref(),
        first: section.first,
        slide: section.slide,
        handout_notes: &section.handout_notes,
    }
}

/// The manifest as a JSON object: `pages`, `slides`, `sections` and the
/// deck's own `handout_notes`.
pub(crate) fn to_json(manifest: &DeckManifest) -> String {
    let manifest = Manifest {
        pages: manifest.pages.iter().map(page).collect(),
        slides: manifest.slides.iter().map(slide).collect(),
        sections: manifest.sections.iter().map(section).collect(),
        handout_notes: &manifest.handout_notes,
    };
    serde_json::to_string(&manifest).unwrap_or_else(|_| "{}".to_owned())
}
