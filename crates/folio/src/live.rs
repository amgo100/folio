//! The live target (SPEC §11.4): a deck's slides as the live presenter
//! shows them, each step of each slide laid out through Folio's layout and
//! turned into display lists ([`folio_render::DisplayList`]).
//!
//! A step shows what PDF's step page of it shows (SPEC §10.4): what the
//! step leaves out is not laid out, what it hides keeps its space and is
//! not drawn, an `#alert` shows the state its emphasis leaves it in, and
//! `:step` rules restyle it. Each slide's steps are laid out once per
//! distinct layout ([`LiveSlide::layouts`]), so a step that only reveals
//! what the step before it laid out shares nothing it need not.
//!
//! The presenter keeps the current and the next slide laid out
//! ([`Presentation::prepare`]), so that the next step is on screen within
//! one frame (SPEC §14.1): moving to it draws display lists that exist.
//! The dynamic elements of the deck, placed where its slides are laid out,
//! and the pages painted for their views are [`Dynamics`] (#1303); its
//! live regions, rendered again as what they read changes, with only
//! their boxes repainted, are [`Regions`] (#136). The
//! presenter view shows each slide's speaker notes and the deck's
//! sections from the deck's [`Outline`]. Effects come later (#1302); a
//! [`LiveSlide`] carries its slide's [`Slide`] for them.

use std::sync::Arc;

use folio_component::{Name, Target};
use folio_render::DisplayList;

use crate::{Failed, Page, Slide, Slides, World, stage};

mod dynamic;
mod region;

pub use self::dynamic::{Dynamic, Dynamics};
pub use self::region::{LiveRegion, RegionRenderer, Regions, Rendering, compose};

/// One distinct layout of a slide: the pages it takes at a step, usually
/// one, since a slide taller than its body overflows its page.
#[derive(Debug, Clone)]
pub struct StepLayout {
    /// The display list of each page.
    pub lists: Vec<Arc<DisplayList>>,
    /// The pages, in the order of [`StepLayout::lists`].
    pub pages: Vec<Page>,
}

/// A slide as the live target shows it: the layout of each of its steps.
#[derive(Debug, Clone)]
pub struct LiveSlide {
    /// The slide, counted from 0.
    pub index: usize,
    /// The slide as the Sequence stage made it: its steps, title, speaker
    /// notes and transition.
    pub slide: Slide,
    /// Its distinct layouts, in the order of the first step that shows
    /// each.
    pub layouts: Vec<StepLayout>,
    /// For each step, from the first, the index of its layout in
    /// [`LiveSlide::layouts`].
    pub steps: Vec<usize>,
}

impl LiveSlide {
    /// How many steps the slide has, at least 1.
    pub fn step_count(&self) -> u32 {
        u32::try_from(self.steps.len()).unwrap_or(u32::MAX).max(1)
    }

    /// The layout of step `step`, counted from 1 and clamped to the
    /// slide's steps.
    pub fn at(&self, step: u32) -> &StepLayout {
        let i = usize::try_from(step.max(1) - 1)
            .unwrap_or(usize::MAX)
            .min(self.steps.len() - 1);
        &self.layouts[self.steps[i]]
    }
}

/// Lays out every step of slide `slide` (counted from 0) of a variant of
/// the world's document for the live target, or `None` where the build has
/// no such slide or a step of it cannot be laid out. Steps whose display
/// lists are equal share one layout. Fails when an edit to the world
/// cancels it, or a query panics in a long-lived world ([`Failed`]).
///
/// Each step is laid out as a build of the deck at that step, as PDF's
/// step pages are, and the page cache serves the slides a step leaves as
/// they were (SPEC §10.4), so laying out the next slide after this one
/// costs only what its own steps change.
pub fn slide(
    world: &World,
    variant: Option<&Name>,
    slide: usize,
) -> Result<Option<LiveSlide>, Failed> {
    stage(world, || {
        let db = world.db();
        let build = folio_core::db::Build::new(db, world.project(), Target::Live, variant.cloned());
        live_slide(db, build, slide)
    })
}

/// [`slide`] on the database.
fn live_slide(
    db: &dyn folio_core::db::Db,
    build: folio_core::db::Build<'_>,
    index: usize,
) -> Option<LiveSlide> {
    let sequenced = folio_core::pipeline::sequence(db, build).as_ref()?;
    let slides = sequenced.slides.as_ref()?;
    let slide = slides.slides.get(index)?.clone();
    let stepped: Vec<Vec<Page>> = (1..=slide.steps.max(1))
        .map(|step| folio_core::layout::slide_step_pages(db, build, index, step))
        .collect::<Option<_>>()?;
    let mut layouts: Vec<StepLayout> = Vec::new();
    let mut steps = Vec::new();
    for mut pages in stepped.iter().cloned() {
        // A step that lays nothing out is a blank page of the slide's
        // master, as PDF's step page of it is.
        if pages.is_empty() {
            let master = stepped
                .iter()
                .flatten()
                .next()
                .map(|page| page.master)
                .or_else(|| {
                    let plain = folio_core::layout::pages(db, build).as_ref()?;
                    let first = plain.pages_of(&[slide.start])[0].unwrap_or(0);
                    Some(
                        plain
                            .pages
                            .get(first)
                            .map_or(plain.master, |page| page.master),
                    )
                })?;
            pages.push(blank(master));
        }
        let layout = StepLayout {
            lists: pages
                .iter()
                .map(|page| Arc::new(DisplayList::from_fragment(&page.fragment)))
                .collect(),
            pages,
        };
        let at = match layouts.iter().position(|seen| seen.lists == layout.lists) {
            Some(at) => at,
            None => {
                layouts.push(layout);
                layouts.len() - 1
            }
        };
        steps.push(at);
    }
    Some(LiveSlide {
        index,
        slide,
        layouts,
        steps,
    })
}

/// Lays out every step of every slide of a live build, as the presenter
/// lays them out, so that a check of the build reports what laying them out
/// finds; a build without slides lays out its pages.
pub(crate) fn check(db: &dyn folio_core::db::Db, build: folio_core::db::Build<'_>) {
    let slides = folio_core::pipeline::sequence(db, build)
        .as_ref()
        .and_then(|sequenced| sequenced.slides.clone());
    let Some(slides) = slides else {
        folio_core::layout::pages(db, build);
        return;
    };
    for (i, slide) in slides.slides.iter().enumerate() {
        for step in 1..=slide.steps.max(1) {
            folio_core::layout::slide_step_pages(db, build, i, step);
        }
    }
}

/// A blank page of a master: its body, empty.
fn blank(master: folio_core::layout::PageMaster) -> Page {
    let mut fragment = folio_component::Fragment::new(master.size);
    fragment.push_fragment(
        master.body.origin,
        folio_component::Fragment::new(master.body.size),
    );
    Page {
        fragment,
        lines: Default::default(),
        contained: Default::default(),
        master,
        baselines: Default::default(),
    }
}

/// Where a presentation stands: a slide, counted from 0, and a step of it,
/// counted from 1.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub struct Position {
    /// The slide, counted from 0.
    pub slide: usize,
    /// The step, counted from 1.
    pub step: u32,
}

impl Position {
    /// The first step of the first slide.
    pub const START: Self = Self { slide: 0, step: 1 };

    /// The next step: the next step of this slide, or the first of the next
    /// slide after its last; the last step of the deck stays where it is.
    pub fn forward(self, slides: &Slides) -> Self {
        let steps = steps_of(slides, self.slide);
        if self.step < steps {
            Self {
                step: self.step + 1,
                ..self
            }
        } else if self.slide + 1 < slides.slides.len() {
            Self {
                slide: self.slide + 1,
                step: 1,
            }
        } else {
            self
        }
    }

    /// The step before: the step before on this slide, or the last step of
    /// the slide before from a slide's first; the first step of the deck
    /// stays where it is.
    pub fn back(self, slides: &Slides) -> Self {
        if self.step > 1 {
            Self {
                step: self.step - 1,
                ..self
            }
        } else if self.slide > 0 {
            Self {
                slide: self.slide - 1,
                step: steps_of(slides, self.slide - 1),
            }
        } else {
            self
        }
    }

    /// The first step of the next slide, or the last step of the last
    /// slide.
    pub fn next_slide(self, slides: &Slides) -> Self {
        if self.slide + 1 < slides.slides.len() {
            Self::at_slide(self.slide + 1)
        } else {
            self.last(slides)
        }
    }

    /// The first step of this slide where it is past its first, else of the
    /// slide before.
    pub fn previous_slide(self) -> Self {
        if self.step > 1 {
            Self::at_slide(self.slide)
        } else {
            Self::at_slide(self.slide.saturating_sub(1))
        }
    }

    /// The first step of slide `slide`.
    pub fn at_slide(slide: usize) -> Self {
        Self { slide, step: 1 }
    }

    /// The last step of the deck's last slide.
    pub fn last(self, slides: &Slides) -> Self {
        let slide = slides.slides.len().saturating_sub(1);
        Self {
            slide,
            step: steps_of(slides, slide),
        }
    }

    /// The position as the deck has it: its slide no further than the last
    /// and its step within the slide's steps.
    pub fn clamped(self, slides: &Slides) -> Self {
        let slide = self.slide.min(slides.slides.len().saturating_sub(1));
        Self {
            slide,
            step: self.step.clamp(1, steps_of(slides, slide)),
        }
    }
}

/// How many steps slide `slide` has: at least 1, and 1 for a slide the
/// deck does not have.
fn steps_of(slides: &Slides, slide: usize) -> u32 {
    slides
        .slides
        .get(slide)
        .map_or(1, |slide| slide.steps.max(1))
}

/// A deck for the live target, with the slides laid out around the one
/// shown: what the presenter keeps of a build (SPEC §10.4: all step
/// layouts of the current and next slide precomputed; SPEC §11.4: and of
/// the slide before).
///
/// A presentation is of the world's revision it was made in and of the
/// variant's unversioned build: after an edit, make a new one, whose
/// slides the page cache serves where the edit left them as they were.
#[derive(Debug, Clone)]
pub struct Presentation {
    variant: Option<Name>,
    slides: Arc<Slides>,
    laid: Vec<Option<Arc<LiveSlide>>>,
}

impl Presentation {
    /// The deck of a variant of the world's document for the live target,
    /// with no slide laid out yet; or `None` when nothing in it starts a
    /// slide, or the document could not be styled. Fails as [`slide`]
    /// does.
    pub fn new(world: &World, variant: Option<&Name>) -> Result<Option<Self>, Failed> {
        let Some(slides) = crate::slides(world, Target::Live, variant)? else {
            return Ok(None);
        };
        let laid = vec![None; slides.slides.len()];
        Ok(Some(Self {
            variant: variant.cloned(),
            slides,
            laid,
        }))
    }

    /// The deck's slides as the Sequence stage made them.
    pub fn slides(&self) -> &Arc<Slides> {
        &self.slides
    }

    /// The variant presented.
    pub fn variant(&self) -> Option<&Name> {
        self.variant.as_ref()
    }

    /// Lays out every step of slide `slide`, then of the slide after it and
    /// the slide before, where they are not laid out yet, so that the
    /// presenter can move to any step of them at once, and lets go of the
    /// layouts of the other slides. A slide that cannot be laid out stays
    /// without its layouts, and the others are still laid out. Fails as
    /// [`slide`] does, with each slide that failed.
    pub fn prepare(&mut self, world: &World, slide: usize) -> Result<(), Vec<(usize, Failed)>> {
        let keep = slide.saturating_sub(1)..=slide + 1;
        for (i, laid) in self.laid.iter_mut().enumerate() {
            if !keep.contains(&i) {
                *laid = None;
            }
        }
        let mut order = vec![slide, slide + 1];
        if slide > 0 {
            order.push(slide - 1);
        }
        let failed: Vec<(usize, Failed)> = order
            .into_iter()
            .filter_map(|i| self.lay_out(world, i).err().map(|failed| (i, failed)))
            .collect();
        if failed.is_empty() {
            Ok(())
        } else {
            Err(failed)
        }
    }

    /// Lays out every step of slide `slide`, where it is not laid out yet,
    /// and keeps the layouts of the other slides. Fails as [`slide`] does.
    pub fn prepare_one(&mut self, world: &World, slide: usize) -> Result<(), Failed> {
        self.lay_out(world, slide)
    }

    /// Lays out every step of every slide not laid out yet. Fails as
    /// [`slide`] does.
    pub fn prepare_all(&mut self, world: &World) -> Result<(), Failed> {
        for i in 0..self.laid.len() {
            self.lay_out(world, i)?;
        }
        Ok(())
    }

    /// Lays out slide `i` unless it is laid out or the deck has no such
    /// slide.
    fn lay_out(&mut self, world: &World, i: usize) -> Result<(), Failed> {
        if matches!(self.laid.get(i), Some(None)) {
            self.laid[i] = slide(world, self.variant.as_ref(), i)?.map(Arc::new);
        }
        Ok(())
    }

    /// Slide `slide` with its step layouts, where it has been laid out.
    pub fn slide(&self, slide: usize) -> Option<&Arc<LiveSlide>> {
        self.laid.get(slide)?.as_ref()
    }

    /// The layout a position shows, where its slide has been laid out.
    pub fn layout(&self, at: Position) -> Option<&StepLayout> {
        Some(self.slide(at.slide)?.at(at.step))
    }

    /// The titles and speaker notes of the deck's slides and its deck
    /// sections, for the presenter view ([`outline`]): an empty outline
    /// for each slide where the document cannot be styled. Fails as
    /// [`slide`] does.
    pub fn outline(&self, world: &World) -> Result<Outline, Failed> {
        let outline = outline(world, self.variant.as_ref())?;
        Ok(outline.unwrap_or_else(|| Outline {
            slides: vec![OutlineSlide::default(); self.slides.slides.len()],
            sections: Vec::new(),
        }))
    }
}

/// What the presenter view shows of a deck besides its slides (SPEC
/// §11.4): each slide's title and speaker notes, and the deck's sections,
/// as plain text.
#[derive(Debug, Clone, Default, Eq, PartialEq)]
pub struct Outline {
    /// Each slide's title and notes, in the order of [`Slides::slides`].
    pub slides: Vec<OutlineSlide>,
    /// The deck sections (D-1014-3), in document order.
    pub sections: Vec<OutlineSection>,
}

/// A slide's title and speaker notes, as plain text.
#[derive(Debug, Clone, Default, Eq, PartialEq)]
pub struct OutlineSlide {
    /// The text of its title (its element whose `slide-role` is `title`),
    /// or `None` for a slide without one.
    pub title: Option<String>,
    /// Its speaker notes (D-1014-4), a paragraph each: each block of a
    /// `#speaker` and each other element whose `slide-role` is `notes`.
    /// Never its handout notes.
    pub notes: Vec<String>,
}

/// A deck section: its heading's text, its level and its slides.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct OutlineSection {
    /// The text of its heading.
    pub title: String,
    /// The heading's level.
    pub level: i64,
    /// The index of its first slide ([`folio_core::pipeline::slides::DeckSection::first`]).
    pub first: usize,
}

/// The outline of a variant of the world's document for the live target:
/// the titles and speaker notes of its slides and its deck sections; or
/// `None` when nothing in it starts a slide, or the document could not be
/// styled. Fails as [`slide`] does.
pub fn outline(world: &World, variant: Option<&Name>) -> Result<Option<Outline>, Failed> {
    stage(world, || {
        let db = world.db();
        let build = folio_core::db::Build::new(db, world.project(), Target::Live, variant.cloned());
        live_outline(db, build)
    })
}

/// [`outline`] on the database.
fn live_outline(db: &dyn folio_core::db::Db, build: folio_core::db::Build<'_>) -> Option<Outline> {
    use std::collections::{HashMap, HashSet};

    use folio_component::Location;
    use folio_core::eval::Element;

    let sequenced = folio_core::pipeline::sequence(db, build).as_ref()?;
    let slides = sequenced.slides.as_ref()?;
    let root = folio_core::pipeline::selected_root(db, build)?;
    let wanted: HashSet<Location> = slides
        .slides
        .iter()
        .flat_map(|slide| slide.title.iter().chain(&slide.notes).copied())
        .chain(slides.sections.iter().map(|section| section.heading))
        .collect();
    let elements: HashMap<Location, &Element> = folio_core::mapping::elements_at(root, &wanted)
        .into_iter()
        .map(|element| (element.location, element))
        .collect();
    let text = |location: &Location| {
        elements
            .get(location)
            .map(|element| element_text(db, build, element))
    };
    let outline_slides = slides
        .slides
        .iter()
        .map(|slide| {
            let mut notes = Vec::new();
            for location in &slide.notes {
                let Some(element) = elements.get(location) else {
                    continue;
                };
                // A `#speaker`'s blocks are a paragraph each (D-1014-4);
                // another note element is one.
                if folio_core::model::is_speaker(&element.name) {
                    for (_, value) in element.fields.iter() {
                        if let folio_core::eval::Value::Content(content) = value {
                            note_blocks(db, build, content, &mut notes);
                        }
                    }
                } else {
                    notes.push(element_text(db, build, element));
                }
            }
            notes.retain(|note| !note.is_empty());
            OutlineSlide {
                title: slide
                    .title
                    .as_ref()
                    .and_then(text)
                    .filter(|t| !t.is_empty()),
                notes,
            }
        })
        .collect();
    let sections = slides
        .sections
        .iter()
        .map(|section| OutlineSection {
            title: text(&section.heading).unwrap_or_default(),
            level: section.level,
            first: section.first,
        })
        .collect();
    Some(Outline {
        slides: outline_slides,
        sections,
    })
}

/// The text of an element's content fields as each reads
/// ([`folio_core::model::reading`]), white space collapsed.
fn element_text(
    db: &dyn folio_core::db::Db,
    build: folio_core::db::Build<'_>,
    element: &folio_core::eval::Element,
) -> String {
    let texts: Vec<String> = element
        .fields
        .iter()
        .filter_map(|(_, value)| match value {
            folio_core::eval::Value::Content(content) => Some(read(db, build, content)),
            _ => None,
        })
        .collect();
    collapse(&texts.join(" "))
}

/// Content as it reads ([`folio_core::model::reading`]), white space
/// collapsed and without the object characters that stand for a note's
/// anchor, a formula or an image without `alt` text.
fn read(
    db: &dyn folio_core::db::Db,
    build: folio_core::db::Build<'_>,
    content: &folio_core::eval::Content,
) -> String {
    collapse(&folio_core::model::reading(db, build, content).replace("\u{FFFC}", ""))
}

/// The paragraphs of blocks of speaker notes: one for each block that
/// holds no blocks, such as a paragraph, a heading or a list's item, and
/// one for each paragraph of inline content between blocks. A block that
/// holds blocks gives those of each of its content fields.
fn note_blocks(
    db: &dyn folio_core::db::Db,
    build: folio_core::db::Build<'_>,
    content: &folio_core::eval::Content,
    out: &mut Vec<String>,
) {
    use folio_core::eval::{Content, Node, Value};

    let is_block =
        |node: &Node| matches!(node, Node::Element(e) if folio_core::model::is_block(e.kind));
    let holds_blocks = |content: &Content| content.nodes().iter().any(is_block);
    let mut inline: Vec<Node> = Vec::new();
    let flush = |inline: &mut Vec<Node>, out: &mut Vec<String>| {
        if !inline.is_empty() {
            let content: Content = inline.drain(..).collect();
            out.push(read(db, build, &content));
        }
    };
    for node in content.nodes() {
        match node {
            Node::Element(element) if folio_core::model::is_block(element.kind) => {
                flush(&mut inline, out);
                let fields: Vec<&Content> = element
                    .fields
                    .iter()
                    .filter_map(|(_, value)| match value {
                        Value::Content(content) => Some(content),
                        _ => None,
                    })
                    .collect();
                if fields.iter().any(|content| holds_blocks(content)) {
                    for content in fields {
                        if holds_blocks(content) {
                            note_blocks(db, build, content, out);
                        } else {
                            out.push(read(db, build, content));
                        }
                    }
                } else {
                    out.push(element_text(db, build, element));
                }
            }
            Node::Parbreak(_) => flush(&mut inline, out),
            _ => inline.push(node.clone()),
        }
    }
    flush(&mut inline, out);
}

/// Text with each run of white space one space, and none at its ends.
fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
