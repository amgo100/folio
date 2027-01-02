//! A deck's manifest for embedders (SPEC §11.1, #1382): the pages of a
//! deck build in PDF page order, each with its slide, step and page label,
//! and the deck's slides and sections with their identities, labels and
//! notes as plain text.
//!
//! A host that shows a deck, in PDF or through the live target, keys its
//! own data (its notes, its timings, what it has shown) to the manifest's
//! pages or slides. The pages of a PDF build and the steps of a live build
//! of one deck line up page for page: each page names the live
//! [`Position`] that shows it ([`ManifestPage::position`]), and each
//! position the pages that show it ([`DeckManifest::pages_at`]). A slide
//! is known across edits by its node identity ([`ManifestSlide::node`],
//! [`World::node_span`]) and, where its author gave one, by its label.

use std::collections::{HashMap, HashSet};

use folio_component::{Location, Name, Target};
use folio_core::eval::{Element, Value};
use folio_syntax::{NodeId, Span};

use crate::live::Position;
use crate::{Failed, World, stage};

/// What a deck build shows, page by page, and the slides and sections the
/// pages belong to.
#[derive(Debug, Clone, Default, Eq, PartialEq)]
pub struct DeckManifest {
    /// The build's pages as [`crate::deck_pages`] gives them, in order.
    pub pages: Vec<ManifestPage>,
    /// The deck's slides, in the order of [`crate::Slides::slides`].
    pub slides: Vec<ManifestSlide>,
    /// The deck sections (D-1014-3), in document order.
    pub sections: Vec<ManifestSection>,
    /// The deck's own handout notes (D-1014-5), a paragraph per block: the
    /// blocks before the first slide and the first deck section.
    pub handout_notes: Vec<String>,
}

/// A page of a deck build.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct ManifestPage {
    /// The page's index among the build's pages, counted from 0.
    pub index: usize,
    /// The page's label as a PDF viewer shows it (SPEC §10.1): `4` for a
    /// slide of one step, `4a`, `4b` … for its steps, `4b-f1` for a frame
    /// page (§10.3), `4-s1` for a sample page (§10.6); the page's number
    /// where the build labels pages by number, as a deck whose slides
    /// all have one step does.
    pub label: String,
    /// The slide it shows, counted from 0.
    pub slide: usize,
    /// The step of the slide it shows, counted from 1: for a frame page
    /// the step its animation plays on, for a sample page the step of the
    /// page before it, the slide's last.
    pub step: u32,
    /// What kind of page it is.
    pub kind: PageKind,
    /// Which page of its step it is, counted from 0: a slide taller than
    /// its body takes more than one page at a step (SPEC §11.3), each
    /// with the same label.
    pub part: usize,
    /// Whether the step is black (`#blackout`, SPEC §10.1): the page shows
    /// nothing.
    pub black: bool,
}

impl ManifestPage {
    /// The live position that shows this page: its slide, its step and which
    /// page of the step it is. The live target stops there unless the step
    /// left the page as it was, and else settles on a place of the step
    /// that shows it ([`crate::live::LiveSlide::settled`]). A frame page and a sample page are a PDF's own (SPEC §10.3, §10.6); the
    /// live target plays the animation or renders the region at that
    /// position instead.
    pub fn position(&self) -> Position {
        Position {
            slide: self.slide,
            step: self.step,
            part: match self.kind {
                PageKind::Step | PageKind::Sample(_) => self.part,
                // Its pages are only those with an animation.
                PageKind::Frame(_) => 0,
            },
        }
    }
}

/// What a page of a deck shows.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum PageKind {
    /// A step of a slide, as the live target shows it.
    Step,
    /// A frame of a continuous animation with sampled frames, counted from
    /// 1 (SPEC §10.3).
    Frame(u32),
    /// A sample of a live region, counted from 1 (SPEC §10.6).
    Sample(u32),
}

/// A slide of a deck.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct ManifestSlide {
    /// The slide, counted from 0.
    pub index: usize,
    /// The element that starts it in its source: the `#slide` element, a
    /// section-header slide's heading, or the element a component
    /// declares a slide.
    pub span: Span,
    /// That element's node identity, which lasts across edits
    /// ([`World::node_id`]); `None` where the element comes from no node
    /// of a source.
    pub node: Option<NodeId>,
    /// The label on that element, if any.
    pub label: Option<String>,
    /// How many steps it has, at least 1.
    pub steps: u32,
    /// The deck section it is in, an index in [`DeckManifest::sections`];
    /// `None` for a slide before the first deck section.
    pub section: Option<usize>,
    /// The text of its title (its element whose `slide-role` is `title`).
    pub title: Option<String>,
    /// Its speaker notes (D-1014-4), a paragraph each, as the presenter
    /// view shows them ([`crate::live::Outline`]).
    pub speaker_notes: Vec<String>,
    /// The same notes one by one, each with the steps it holds on.
    pub notes: Vec<crate::live::StagedNote>,
    /// Its handout notes (D-1014-5), a paragraph per block: the blocks
    /// outside the slides after it, up to the next slide or deck section.
    pub handout_notes: Vec<String>,
    /// The index in [`DeckManifest::pages`] of its first page; `None`
    /// where it takes none.
    pub first_page: Option<usize>,
}

/// A deck section: a heading outside the slides and the slides after it.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct ManifestSection {
    /// The text of its heading.
    pub title: String,
    /// The heading's level.
    pub level: i64,
    /// The heading in its source.
    pub span: Span,
    /// The heading's node identity ([`World::node_id`]).
    pub node: Option<NodeId>,
    /// The label on the heading, or on the section it starts, if any.
    pub label: Option<String>,
    /// The index of its first slide in [`DeckManifest::slides`].
    pub first: usize,
    /// Its section-header slide (SPEC §11.3), where the heading is a slide
    /// of its own.
    pub slide: Option<usize>,
    /// Its handout notes, a paragraph per block: the blocks after its
    /// heading and before its first slide.
    pub handout_notes: Vec<String>,
}

impl DeckManifest {
    /// The pages that show the step of a live position, in order: the pages
    /// of that step of that slide, then its frame and sample pages, if any. Empty
    /// for a position the deck does not have, or a step that shows
    /// nothing.
    pub fn pages_at(&self, at: Position) -> impl Iterator<Item = &ManifestPage> {
        self.pages
            .iter()
            .filter(move |page| page.slide == at.slide && page.step == at.step)
    }

    /// The page that shows a live position as the live target shows it
    /// ([`PageKind::Step`]): the page of its step that it names, or the
    /// step's first where the step has no such page.
    pub fn page_of(&self, at: Position) -> Option<&ManifestPage> {
        let mut pages = self.pages_at(at).filter(|page| page.kind == PageKind::Step);
        let first = pages.next()?;
        Some(match first.part == at.part {
            true => first,
            false => pages.find(|page| page.part == at.part).unwrap_or(first),
        })
    }
}

/// The manifest of a deck build of a variant of the world's document for a
/// target (PDF or live): its pages as [`crate::deck_pages`] lays them out,
/// with their slides, steps and labels, and its slides and sections; or
/// `None` when nothing in it starts a slide, or it cannot be laid out.
/// The live target's notes are read for every target: they are on no page.
/// Fails when an edit to the world cancels it, or a query panics in a
/// long-lived world ([`Failed`]).
pub fn deck_manifest(
    world: &World,
    target: Target,
    variant: Option<&Name>,
) -> Result<Option<DeckManifest>, Failed> {
    let outline = crate::live::outline(world, variant)?;
    let manifest = stage(world, || {
        let db = world.db();
        let build = folio_core::db::Build::new(db, world.project(), target, variant.cloned());
        manifest(world, db, build)
    })?;
    Ok(manifest.map(|mut manifest| {
        // Titles and speaker notes as the presenter view shows them, where
        // the live build has the same slides.
        if let Some(outline) = outline.filter(|o| o.slides.len() == manifest.slides.len()) {
            for (slide, outlined) in manifest.slides.iter_mut().zip(outline.slides) {
                slide.speaker_notes = outlined.notes;
                slide.notes = outlined.staged_notes;
                if slide.title.is_none() {
                    slide.title = outlined.title;
                }
            }
        }
        manifest
    }))
}

/// [`deck_manifest`] on the database, without speaker notes.
fn manifest(
    world: &World,
    db: &dyn folio_core::db::Db,
    build: folio_core::db::Build<'_>,
) -> Option<DeckManifest> {
    let sequenced = folio_core::pipeline::sequence(db, build).as_ref()?;
    let slides = sequenced.slides.as_ref()?;
    let deck = folio_core::layout::deck_pages(db, build)?;

    // Each page's slide, step and kind.
    let mut pages = Vec::with_capacity(deck.pages.len());
    if deck.labels.is_empty() {
        // Every slide has one step and the pages are labelled by number:
        // each slide takes the pages from where it starts to where the
        // next does.
        let starts = folio_core::layout::slide_starts(deck, slides);
        let mut slide = 0;
        let mut part = 0;
        for index in 0..deck.pages.len() {
            let next = starts
                .iter()
                .enumerate()
                .skip(slide + 1)
                .find_map(|(s, start)| start.map(|start| (s, start)));
            if let Some((s, start)) = next
                && start <= index
            {
                slide = s;
                part = 0;
            }
            pages.push(ManifestPage {
                index,
                label: (index + 1).to_string(),
                slide,
                step: 1,
                kind: PageKind::Step,
                part,
                // A deck with a black step labels its pages by step.
                black: false,
            });
            part += 1;
        }
    } else {
        // A flattened slide shows its last step that is not black.
        let flat = slides.flattened(&sequenced.styled);
        let mut last: Option<(u32, Option<u32>, PageKind)> = None;
        let mut part = 0;
        for (index, label) in deck.labels.iter().enumerate() {
            let slide = usize::try_from(label.slide.saturating_sub(1)).unwrap_or(usize::MAX);
            let kind = match (label.sample, label.frame) {
                (Some(sample), _) => PageKind::Sample(sample),
                (None, Some(frame)) => PageKind::Frame(frame),
                (None, None) => PageKind::Step,
            };
            let step = match kind {
                // A sample page follows the slide's last step.
                PageKind::Sample(_) => pages
                    .last()
                    .filter(|page: &&ManifestPage| page.slide == slide)
                    .map_or(
                        slides.slides.get(slide).map_or(1, |s| s.steps.max(1)),
                        |page| page.step,
                    ),
                _ => label.step.unwrap_or(1),
            };
            let key = (label.slide, label.step, kind);
            part = if last == Some(key) { part + 1 } else { 0 };
            last = Some(key);
            pages.push(ManifestPage {
                index,
                label: crate::pipeline::page_label(label).text().to_string(),
                slide,
                step,
                kind,
                part,
                black: kind == PageKind::Step
                    && (slides.slides.get(slide)).is_some_and(|s| match flat[slide] {
                        true => s.flat_step().is_none(),
                        false => s.is_black(step),
                    }),
            });
        }
    }

    // The text of the titles, notes and headings, and the labels of the
    // slides and sections.
    let root = folio_core::pipeline::selected_root(db, build)?;
    let wanted: HashSet<Location> = slides
        .slides
        .iter()
        .flat_map(|slide| {
            std::iter::once(&slide.start)
                .chain(&slide.title)
                .chain(&slide.handout_notes)
                .copied()
        })
        .chain(
            slides
                .sections
                .iter()
                .flat_map(|section| {
                    std::iter::once(&section.heading)
                        .chain(&section.holder)
                        .chain(&section.handout_notes)
                })
                .copied(),
        )
        .chain(slides.handout_notes.iter().copied())
        .collect();
    let elements: HashMap<Location, &Element> = folio_core::mapping::elements_at(root, &wanted)
        .into_iter()
        .map(|element| (element.location, element))
        .collect();
    let text = |location: &Location| {
        elements
            .get(location)
            .map(|element| element_text(db, build, element))
            .filter(|text| !text.is_empty())
    };
    let notes =
        |locations: &[Location]| -> Vec<String> { locations.iter().filter_map(text).collect() };
    let label = |location: &Location| {
        elements
            .get(location)
            .and_then(|element| element.label.as_ref())
            .map(|label| label.to_string())
    };

    let manifest_slides = slides
        .slides
        .iter()
        .enumerate()
        .map(|(index, slide)| ManifestSlide {
            index,
            span: slide.span,
            node: world.node_id(slide.span),
            label: label(&slide.start),
            steps: slide.steps.max(1),
            section: slide.section,
            title: slide.title.as_ref().and_then(text),
            speaker_notes: Vec::new(),
            notes: Vec::new(),
            handout_notes: notes(&slide.handout_notes),
            first_page: pages.iter().position(|page| page.slide == index),
        })
        .collect();
    let sections = slides
        .sections
        .iter()
        .map(|section| ManifestSection {
            title: text(&section.heading).unwrap_or_default(),
            level: section.level,
            span: section.span,
            node: world.node_id(section.span),
            label: label(&section.heading).or_else(|| section.holder.as_ref().and_then(label)),
            first: section.first,
            slide: section.slide,
            handout_notes: notes(&section.handout_notes),
        })
        .collect();
    Some(DeckManifest {
        pages,
        slides: manifest_slides,
        sections,
        handout_notes: notes(&slides.handout_notes),
    })
}

/// The text of an element's content fields as each reads
/// ([`folio_core::model::reading`]), white space collapsed and without the
/// object characters that stand for a note's anchor, a formula or an
/// image without `alt` text.
fn element_text(
    db: &dyn folio_core::db::Db,
    build: folio_core::db::Build<'_>,
    element: &Element,
) -> String {
    let texts: Vec<String> = element
        .fields
        .iter()
        .filter_map(|(name, value)| match value {
            Value::Content(content) => {
                let at = folio_core::style::TextPlace::new(element.location, name);
                let text = folio_core::model::reading(db, build, &at, content);
                Some(text.replace("\u{FFFC}", "").to_string())
            }
            _ => None,
        })
        .collect();
    texts
        .join(" ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
