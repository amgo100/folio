//! Folio's layout of the slides of a PDF-matching deck: where it has their
//! text and free content, as the build lays them out and as their steps do.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use folio_component::{Location, SourceRef};
use folio_core::db::{Build, Db};
use folio_core::layout::{AlignContent, Pages};
use folio_core::text::collect_text;

use super::super::EMU_PER_PT;
use super::super::cx::Cx;
use super::super::extents::{Boxes, Extents, Marks, Raised, boxes, raised};
use super::super::flipbook::laid_pass;
use super::super::inline_boxes::{InlineParts, inline_parts};
use super::super::place::{Drawings, Free, FreeKind, with_paragraphs_of};
use super::super::setup::Setup;
use super::draft::{Draft, Drafts};

/// A slide of the build, by its index, and a step of it.
pub(super) type SlideStep = (usize, u32);

/// Where layout has what the drafts of a deck hold (D-92-2).
///
/// The slides a step of which changes a drawing on them place their free
/// content from the step's pages as PDF shows them, and write their native
/// drawings as the step's build resolves them (SPEC §10.4, #1262, #1269):
/// what the step leaves out is not there, what it hides is left out of the
/// pictures with its space kept, and its alerts and `:step` rules apply.
#[derive(Default)]
pub(super) struct LaidSlides {
    /// The boxes of the free content, and of a table's cells, which size its
    /// tracks.
    pub boxes: Boxes,
    /// Those of the blocks of the slides' text, which measure whether it fits
    /// its placeholder (SPEC §11.3).
    pub extents: Extents,
    /// The inline boxes drawn as shapes (SPEC §7.2).
    pub inline: InlineParts,
    /// The drawings written as shapes, as layout resolved them (SPEC §9.4).
    pub drawings: Drawings,
    /// Those of each step on slides whose steps differ, so that each step's
    /// body starts below that step's own pictures (D-907-1, #1274).
    pub step_boxes: HashMap<SlideStep, Boxes>,
    pub step_inline: HashMap<SlideStep, InlineParts>,
    pub step_extents: HashMap<SlideStep, Extents>,
    /// How far down layout moves the content of each aligned slide, where it
    /// has several, on its step, and in its area where not `body`, in EMU on
    /// the slide.
    pub moves: HashMap<(usize, u32, Option<usize>), i64>,
}

impl LaidSlides {
    /// The boxes of a slide's text on a step.
    pub(super) fn extents_of(&self, step: SlideStep) -> &Extents {
        self.step_extents.get(&step).unwrap_or(&self.extents)
    }
}

/// Lays the drafts out: the build only where they hold something it places or
/// measures, and only those steps of slides that need their own.
pub(super) fn lay_out(cx: &Cx<'_>, setup: &Setup<'_>, drafts: &mut Drafts) -> LaidSlides {
    let mut marks = Marks {
        markers: &cx.measuring.markers,
        led: HashSet::new(),
        footed: HashSet::new(),
        columned: HashSet::new(),
    };
    marks.add(&cx.collected.root, cx.props);
    let free = drafts.slides.iter().flat_map(|made| &made.free);
    let inline_wanted = free.filter_map(|f| match &f.kind {
        FreeKind::Inline(boxed) | FreeKind::OverInline(boxed) => Some(boxed.source),
        _ => None,
    });
    let mut reader = Reader {
        cx,
        setup,
        marks,
        inline_wanted: inline_wanted.collect(),
        laid: LaidSlides::default(),
    };
    reader.build(&drafts.slides);
    reader.drawings(&drafts.slides);
    if setup.template.is_none() {
        changed_starts(drafts);
    }
    reader.steps(drafts);
    reader.laid
}

/// Notes the slides whose text starts with another block on another step: it
/// stands where that step's pages set it, as the build's own layout sets the
/// blocks one below the other (D-1969-1).
fn changed_starts(drafts: &mut Drafts) {
    let mut starts: HashMap<(usize, Option<usize>), Location> = HashMap::new();
    for made in &drafts.slides {
        for (area, owners, _) in made.parts() {
            if let Some(first) = owners.first()
                && starts.entry((made.group, area)).or_insert(*first) != first
            {
                drafts.changed.insert(made.group);
            }
        }
    }
}

/// Reads the layout of drafts ([`lay_out`]).
struct Reader<'r, 'a> {
    cx: &'r Cx<'a>,
    setup: &'r Setup<'a>,
    marks: Marks<'r>,
    /// The nodes of the inline boxes drawn as shapes.
    inline_wanted: HashSet<SourceRef>,
    laid: LaidSlides,
}

impl Reader<'_, '_> {
    /// Reads the build's own layout. Its last layout pass lays it out for
    /// measurement and reports nothing (SPEC §2.3); the PPTX build itself
    /// reports no layout warnings.
    fn build(&mut self, slides: &[Draft]) {
        let free = slides.iter().flat_map(|made| &made.free);
        let wanted: HashSet<Location> = free.flat_map(Free::placed_at).collect();
        let measured: HashSet<Location> = slides.iter().flat_map(Draft::measured).collect();
        if wanted.is_empty() && measured.is_empty() {
            return;
        }
        let (db, scale) = (self.cx.db, self.setup.scale);
        let pass = laid_pass(db, self.cx.build);
        let Some(pages) = folio_core::layout::pages(db, pass).as_ref() else {
            return;
        };
        self.note_moves(pages, None);
        let raised = raised(db, pass);
        (self.laid.boxes, self.laid.extents) =
            boxes(pages, &wanted, &measured, &self.marks, &raised, scale);
        if !self.inline_wanted.is_empty() {
            self.laid.inline = inline_parts(pages, &self.inline_wanted, scale);
        }
    }

    /// Notes how far `pages` move the content of aligned slides: of all, or
    /// of the one slide on the step they are of.
    fn note_moves(&mut self, pages: &Pages, only: Option<SlideStep>) {
        let slides = &self.setup.slides.slides;
        for aligned in &pages.aligned {
            let Some(group) = slides.iter().position(|s| s.start == aligned.slide) else {
                continue;
            };
            let step = match only {
                None => 0,
                Some((of, step)) if of == group => step,
                Some(_) => continue,
            };
            let set = slides[group].areas.as_deref();
            let place = set.zip(aligned.area.as_ref()).and_then(|(set, name)| {
                let at = set.areas.iter().position(|a| a.name == *name)?;
                Some((set, at))
            });
            // A row at the top (`align-areas: start`) is where Folio's own
            // placeholders set it; a template's may set each text elsewhere.
            if place.is_some_and(|(set, at)| set.areas[at].align == AlignContent::Start)
                && self.setup.template.is_none()
            {
                continue;
            }
            let area = place.filter(|(set, at)| Some(*at) != set.body());
            let moved = aligned.moved.to_pt() * EMU_PER_PT * self.setup.scale.1;
            let at = (group, step, area.map(|(_, at)| at));
            self.laid.moves.insert(at, moved.round() as i64);
        }
    }

    /// Reads the drawings written as shapes.
    fn drawings(&mut self, slides: &[Draft]) {
        let natives: Vec<Location> = slides.iter().flat_map(natives_of).collect();
        if natives.is_empty() {
            return;
        }
        let db = self.cx.db;
        let pass = laid_pass(db, self.cx.build);
        for location in natives {
            if let Some(drawing) = folio_core::layout::placed_drawing(db, pass, location) {
                self.laid.drawings.insert((location, 0), drawing.clone());
            }
        }
    }

    /// Reads the steps of the slides whose steps differ.
    fn steps(&mut self, drafts: &Drafts) {
        let slides = drafts.slides.iter();
        let changed: Vec<&Draft> = slides
            .filter(|made| made.step != 0 && drafts.changed.contains(&made.group))
            .collect();
        if changed.is_empty() {
            return;
        }
        let db = self.cx.db;
        let pass = laid_pass(db, self.cx.build);
        let steps: BTreeSet<u32> = changed.iter().map(|m| m.step).collect();
        for step in steps {
            folio_core::layout::check_fitted_step(db, pass, step);
        }
        let Some(plain) = folio_core::layout::pages(db, pass).as_ref() else {
            return;
        };
        for made in changed {
            self.step(made, plain, pass);
        }
    }

    /// Reads a slide's step from its own pages; where the step cannot be laid
    /// out, the slide keeps the build's own layout, `plain`.
    fn step(&mut self, made: &Draft, plain: &Pages, pass: Build<'_>) {
        let (db, scale) = (self.cx.db, self.setup.scale);
        let at = (made.group, made.step);
        // A black step's own page shows nothing to place.
        let slide = self.setup.slides.slides.get(made.group);
        let lit = slide.and_then(|slide| slide.lit_step(made.step));
        let step = lit.unwrap_or(made.step);
        let pages = folio_core::layout::slide_step_pages(db, pass, made.group, step);
        let Some(pages) = pages else {
            return;
        };
        let mut on = plain.clone();
        on.pages = pages.into_iter().collect();
        let none = HashSet::new();
        let wanted: HashSet<Location> = made.free.iter().flat_map(Free::placed_at).collect();
        let (placed, _) = boxes(&on, &wanted, &none, &self.marks, &Raised::new(), scale);
        self.laid.step_boxes.insert(at, placed);
        // And the inline boxes on the step's pages, all of them this slide's.
        if !self.inline_wanted.is_empty() {
            let inline = inline_parts(&on, &self.inline_wanted, scale);
            self.laid.step_inline.insert(at, inline);
        }
        // Its text is measured on the step build's own pages, before what the
        // step hides is left out of them: a picture it hides keeps its space
        // there, as on its PDF step page.
        let stepped = pass.base(db).with_step(db, step);
        if let Some(laid) = folio_core::layout::pages(db, stepped).as_ref() {
            self.note_moves(laid, Some(at));
            let measured = wanted.into_iter().chain(made.measured()).collect();
            let raised = raised(db, stepped);
            let (_, extents) = boxes(laid, &none, &measured, &self.marks, &raised, scale);
            self.laid.step_extents.insert(at, extents);
        }
        self.step_drawings(db, made);
    }

    /// Reads the drawings of a slide's step as the step's build resolves them.
    fn step_drawings(&mut self, db: &dyn Db, made: &Draft) {
        let stepped = self.cx.build.base(db).with_step(db, made.step);
        let Some(text) = collect_text(db, stepped).as_ref() else {
            return;
        };
        let drawings = &mut self.laid.drawings;
        for location in natives_of(made) {
            if let (Some(drawing), Some(plain)) = (
                folio_core::layout::placed_drawing(db, stepped, location),
                drawings.get(&(location, 0)),
            ) {
                let drawing = with_paragraphs_of(drawing, text, plain, self.cx.collected);
                drawings.insert((location, made.step), Arc::new(drawing));
            }
        }
    }
}

/// The drawings a slide writes as shapes.
fn natives_of(made: &Draft) -> Vec<Location> {
    let of = |f: &Free| match &f.kind {
        FreeKind::Native(_) => vec![f.location],
        FreeKind::Dynamic(dynamic) => dynamic.drawings.iter().copied().collect(),
        _ => Vec::new(),
    };
    made.free.iter().flat_map(of).collect()
}
