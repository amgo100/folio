//! The slides of one source slide's steps, with their text and content set
//! where Folio's layout has them.

use std::collections::{BTreeMap, HashMap, HashSet};

use folio_component::Location;
use folio_core::layout::AlignContent;
use folio_ooxml::deck::{Color, DeckSlide, Frame, PlaceholderKind};
use folio_syntax::Span;

use super::super::figures::{Caption, report_long_caption};
use super::super::fit::{Fitting, INSET_X, INSET_Y, fit_area, kept_rooms};
use super::super::lines::LineSet;
use super::super::looks::Look;
use super::super::measured::Measured;
use super::super::place::{Free, FreeKind, LaidOut, place};
use super::super::placeholders::stand_in;
use super::super::seat::{Lift, Seat, across, hang_items, lowest, text_across};
use super::super::table::grid_overflows;
use super::super::{grid, native, ruled};
use super::draft::{Draft, Part};
use super::slides::Fitter;
use super::title::TitleOf;

/// The slides of a source slide's steps, which are fitted together.
pub(super) struct Seated {
    /// The slide of the build, by its index.
    pub group: usize,
    pub span: Span,
    pub fitting: Fitting,
    /// The colour of its body text, where Folio knows it.
    pub text: Option<Color>,
    pub title: TitleOf,
    /// The frame of its body's placeholder.
    pub body_frame: Frame,
    /// Whether text stands where layout sets it with nothing above it: not in
    /// its placeholder on a template, nor beside the placeholder of a
    /// picture, which layout set in the text.
    alone: bool,
    /// Whether every step with a body has its own step layout.
    stepped: bool,
    /// Whether its text stands where layout aligns it, rather than as
    /// PowerPoint anchors it, and the areas whose text does.
    pub placed_text: bool,
    pub placed_areas: HashSet<usize>,
    /// Each step's slide, the block of each paragraph of its body, and what
    /// leaves its body.
    pub slides: Vec<(DeckSlide, Vec<Location>, Vec<Location>)>,
    pub steps: Vec<Step>,
    /// The texts of each step's areas.
    pub parts: Vec<Vec<Part>>,
    /// The element of each shape each step places, for the planner.
    pub placements: Vec<native::Placed>,
    /// Each area's text, by its area: its step, its place among the step's
    /// areas and its lift.
    area_lifts: BTreeMap<usize, Vec<(usize, usize, Lift)>>,
}

/// What a step's slide is of.
pub(super) struct Step {
    pub step: u32,
    /// The elements that are its title and its pictures.
    pub title: Option<Location>,
    pub pictured: Vec<Location>,
    /// Whether shapes stand on its body's lines.
    pub lined: bool,
    /// What layout places beside its body.
    pub laid: Vec<Location>,
    /// Where its body starts, if it has one.
    lift: Option<Lift>,
}

/// Where the body of a slide's steps stands once it is lifted.
pub(super) struct Bodies {
    /// The smallest frame a step gives its body.
    pub frame: Frame,
    /// The highest of what must stand clear of the title: a lifted body, on
    /// any step, and where its text starts.
    pub highest: Option<i64>,
    pub text_top: Option<i64>,
}

/// The boxes of ruled lines behind the text of a slide.
pub(super) struct RuledBoxes {
    /// The area that each block stands in.
    pub within: HashMap<Location, usize>,
    /// The area of the slide's body.
    pub body: Option<usize>,
    /// The boxes, each with the area it stands in.
    pub boxes: HashMap<Location, Option<usize>>,
    /// The room each text keeps for what stands there, on each step.
    pub rooms: Vec<Vec<(Option<usize>, Vec<bool>)>>,
}

impl RuledBoxes {
    /// Whether ruled lines stand behind the text of an area.
    pub(super) fn lines(&self, area: Option<usize>) -> bool {
        self.boxes.values().any(|of| *of == area)
    }
}

impl Seated {
    pub(super) fn lifts(&self) -> Vec<Lift> {
        self.steps.iter().filter_map(|step| step.lift).collect()
    }

    /// Whether its text has nothing beside it, which starts as high on each
    /// slide that its length splits it into, but where layout aligned them all
    /// together.
    pub(super) fn text_alone(&self) -> bool {
        self.alone
            && !self.placed_text
            && lowest(&self.lifts()).is_some()
            && self.steps.iter().all(|s| s.laid.is_empty() && !s.lined)
    }
}

impl Fitter<'_, '_> {
    /// Sets the drafts of a slide's steps where layout has their content.
    pub(super) fn seat(&mut self, made: Vec<Draft>) -> Seated {
        let first = &made[0];
        let source = self.setup.slides.slides.get(first.group);
        let layout = self.setup.layouts.get(first.out.layout);
        let beside_picture = source.is_some_and(|s| s.areas.is_none() && !s.pictures.is_empty())
            && layout.is_some_and(|l| {
                (l.placeholders.iter()).any(|p| p.kind == PlaceholderKind::Picture)
            });
        let mut seated = Seated {
            group: first.group,
            span: first.span,
            fitting: first.fitting,
            text: first.text,
            title: self.title_of(&made, beside_picture),
            body_frame: first.body_frame,
            alone: self.setup.template.is_none() && !beside_picture,
            stepped: true,
            placed_text: false,
            placed_areas: HashSet::new(),
            slides: Vec::new(),
            steps: Vec::new(),
            parts: Vec::new(),
            placements: Vec::new(),
            area_lifts: BTreeMap::new(),
        };
        for made in made {
            self.seat_step(&mut seated, made);
        }
        seated
    }

    fn seat_step(&mut self, seated: &mut Seated, mut made: Draft) {
        let at = (seated.group, made.step);
        self.keep_on_page(&mut made);
        if !self.texts.has_step(at) {
            seated.stepped &= made.out.body.is_none() && made.areas.is_empty();
        }
        let measured = self.texts.measured_on(at);
        self.settle_cells(&mut made.free, at, measured);
        let lift = self.seat_texts(seated, &mut made, measured);
        let placed = self.place_free(&mut made, seated);
        seated.placements.push(placed);
        seated.steps.push(Step {
            step: made.step,
            title: made.title,
            pictured: made.pictured,
            lined: made.lined,
            laid: made.laid,
            lift,
        });
        seated.parts.push(made.areas);
        (seated.slides).push((made.out, made.owners, made.elsewhere));
    }

    /// Leaves out the boxes that layout sets on a later page of the slide, in
    /// part or whole, which have no place on the one slide PowerPoint has.
    fn keep_on_page(&mut self, made: &mut Draft) {
        let extents = self.laid.extents_of((made.group, made.step));
        let page = |l: Location| extents.get(&l)?.first().map(|(page, _)| *page);
        let last_page = |l: Location| extents.get(&l)?.last().map(|(page, _)| *page);
        let owners = made.owners.iter();
        let owners = owners.chain(made.areas.iter().flat_map(|a| &a.owners));
        let all = owners.copied().chain(made.free.iter().map(|f| f.location));
        let first_page = all.filter_map(page).min();
        made.free.retain(|item| {
            let on = !matches!(item.kind, FreeKind::Backdrop(_))
                || last_page(item.location).is_none_or(|p| Some(p) == first_page);
            if !on {
                self.left_boxes.push(item.location);
            }
            on
        });
        for item in &made.free {
            let of = match &item.kind {
                FreeKind::Group(grouped) => &grouped.ruled[..],
                FreeKind::Backdrop(b) | FreeKind::Over(b) => &b.ruled[..],
                _ => &[],
            };
            let whole = page(item.location);
            let cut = of.iter().filter(|r| last_page(r.location()) != whole);
            let cut = cut.map(ruled::Ruled::id);
            self.cx.report.lines_cut.extend(cut);
        }
    }

    /// Sets the text of grids' cells and of groups where layout has it.
    fn settle_cells(&mut self, free: &mut [Free], at: (usize, u32), measured: Measured<'_>) {
        let (props, scale) = (self.cx.props, self.setup.scale);
        // The boxes of a grid's cells as they are.
        let outer = Measured {
            extents: self.laid.extents_of(at),
            spaces: None,
            ..self.texts.measured()
        };
        let pad = |at: Location| match self.cx.blocks.get(&at) {
            Some(block) => Look::of(props, block, self.master_under).padding,
            None => [0; 4],
        };
        for span in grid::settle(free, outer, scale, &pad) {
            if self.overflowing.insert(span) {
                grid_overflows(self.cx.db, span);
            }
        }
        if self.setup.template.is_none() {
            for item in free {
                if let FreeKind::Group(grouped) = &mut item.kind {
                    grouped.space(item.location, measured, scale);
                }
            }
        }
    }

    /// Sets the text of a step's body and areas where layout has it; how far
    /// that lifts the body.
    fn seat_texts(
        &self,
        seated: &mut Seated,
        made: &mut Draft,
        measured: Measured<'_>,
    ) -> Option<Lift> {
        let (group, scale) = (made.group, self.setup.scale);
        let extents = self.laid.extents_of((group, made.step));
        let page = |l: Location| extents.get(&l)?.first().map(|(page, _)| *page);
        // Text alone that layout sets on a later page than the title's has no
        // place below it.
        let below_title = |owners: &[Location]| {
            let text = owners.iter().filter_map(|o| page(*o)).min();
            made.title.and_then(page).is_none_or(|on| text == Some(on))
        };
        // Where layout aligns the slide's content (SPEC §11.3, D-1634-2): how
        // far down it moves it.
        let moved_in = |area| {
            let moved = self.laid.moves.get(&(group, made.step, area)).copied();
            moved.map(|moved| (moved, self.uneven.contains(&(group, area))))
        };
        let uneven = |seat: &Seat<'_>| seat.moved.is_some_and(|(_, uneven)| uneven);
        let sides = |area| self.texts.sides.get(&(group, area)).copied();
        let source = self.setup.slides.slides.get(group);
        let body = made.out.body.as_mut().map(|body| {
            let seat = Seat {
                owners: &made.owners,
                laid: &made.laid,
                elsewhere: &made.elsewhere,
                lined: made.lined,
                sides: sides(None),
                align: source.map_or(AlignContent::Start, |s| s.align_content),
                moved: moved_in(None),
                alone: seated.alone && below_title(&made.owners),
            };
            seated.placed_text |= uneven(&seat);
            seat.set(body, made.body_frame, measured, scale)
        });
        for (n, (text, part)) in made.out.areas.iter_mut().zip(&made.areas).enumerate() {
            let area = source.and_then(|s| s.areas.as_ref()?.areas.get(part.area));
            let seat = Seat {
                owners: &part.owners,
                laid: &part.laid,
                elsewhere: &part.elsewhere,
                lined: part.lined,
                sides: sides(Some(part.area)),
                align: area.map_or(AlignContent::Start, |a| a.align),
                moved: moved_in(Some(part.area)),
                alone: seated.alone && below_title(&part.owners),
            };
            let lift = seat.set(&mut text.body, text.frame, measured, scale);
            if uneven(&seat) {
                seated.placed_areas.insert(part.area);
            }
            let lifts = seated.area_lifts.entry(part.area).or_default();
            lifts.push((seated.slides.len(), n, lift));
        }
        body
    }

    /// Places a step's free content and the captions of its pictures.
    fn place_free(&mut self, made: &mut Draft, seated: &Seated) -> native::Placed {
        let at = (made.group, made.step);
        let free = std::mem::take(&mut made.free);
        let cells: Vec<Location> = free.iter().flat_map(Free::measured).collect();
        let stepped_inline = self.laid.step_inline.get(&at);
        // The slide's page of the build's own layout.
        let page = || {
            let owners = made.owners.iter();
            owners
                .chain(made.areas.iter().flat_map(|part| &part.owners))
                .chain(&cells)
                .find_map(|o| self.laid.extents.get(o)?.first().map(|(page, _)| *page))
                .unwrap_or(usize::MAX)
        };
        let from = LaidOut {
            boxes: &self.laid.boxes,
            stepped: self.laid.step_boxes.get(&at),
            drawings: &self.laid.drawings,
            step: made.step,
            inline: stepped_inline.unwrap_or(&self.laid.inline),
            page: stepped_inline.is_none().then(page),
            scale: self.setup.scale,
        };
        let render = &mut self.cx.render;
        let mut placed = place(&mut made.out, free, made.body_frame, &from, render);
        for caption in std::mem::take(&mut made.captions) {
            placed.note(&made.out, Some(caption.location));
            self.set_caption(caption, &mut made.out, seated);
            placed.note(&made.out, None);
        }
        placed
    }

    /// Sets the caption of a picture under it, and reports the first of one
    /// too long for its place.
    fn set_caption(&mut self, caption: Caption, out: &mut DeckSlide, seated: &Seated) {
        let location = caption.location;
        let paragraphs = &self.cx.collected.paragraphs;
        let lines = |index: usize| {
            let laid = self.caption_lines?;
            let text = &paragraphs.get(index)?.paragraph.text;
            Some((text.as_str(), &**laid.paragraphs.get(index)?))
        };
        if let Some(ratio) = caption.set(out, lines, seated.fitting)
            && self.long_captions.insert(location)
        {
            report_long_caption(self.cx.db, ratio, seated.fitting, seated.span);
        }
    }

    /// Starts the body below the pictures above all its text, on every step at
    /// the lowest place a step needs (D-907-1); on a slide whose steps change
    /// a drawing, each step below its own pictures, as its step page sets its
    /// text (#1274).
    pub(super) fn lift_bodies(&self, seated: &mut Seated) -> Bodies {
        let first = seated.body_frame;
        let mut bodies = Bodies {
            frame: first,
            highest: None,
            text_top: None,
        };
        let Some(lifted) = lowest(&seated.lifts()) else {
            return bodies;
        };
        for ((out, ..), step) in seated.slides.iter_mut().zip(&seated.steps) {
            if let Some(own) = step.lift {
                out.body_frame = own.frame(seated.stepped, lifted);
            }
        }
        let with_body = || {
            let slides = seated.slides.iter();
            slides.filter(|(out, ..)| out.body.is_some())
        };
        bodies.frame = with_body()
            .map(|(out, ..)| out.body_frame.unwrap_or(first))
            .max_by_key(|f| f.y)
            .unwrap_or(lifted);
        // The title clear of the highest body a step has, on every step alike,
        // so that the steps still look like one slide. Not a title beside the
        // body.
        if across(text_across(seated.title.frame), text_across(first)) {
            // Its box starts higher by what its first line has above its text,
            // which shows nothing.
            let top = |own: Frame, owners: &[Location]| {
                let set = owners.first().and_then(|o| self.texts.line_sets.get(o));
                let set = set.filter(|_| self.setup.template.is_none());
                own.y + (set.map_or(0, LineSet::blank) as f64 * self.setup.scale.1) as i64
            };
            // In its placeholder, its text, as its box may reach into the
            // title's.
            let tops = |inset: i64| {
                let tops = with_body().map(|(out, owners, _)| match out.body_frame {
                    Some(own) => top(own, owners) + inset,
                    None => first.y + INSET_Y,
                });
                tops.min()
            };
            bodies.highest = tops(0);
            bodies.text_top = tops(INSET_Y);
        }
        bodies
    }

    /// Ends the frame of text that layout moved down where its placeholder
    /// does, as it is fitted to the room it had above.
    pub(super) fn end_at_foot(&self, seated: &mut Seated) {
        if !seated.placed_text {
            return;
        }
        let first = seated.body_frame;
        let foot = first.y + first.height + self.past_foot();
        for (out, ..) in &mut seated.slides {
            if let Some(at) = &mut out.body_frame {
                at.height = at.height.min(foot - at.y);
            }
        }
    }

    /// How far the text of a template's placeholder may reach past its foot:
    /// the inset below it.
    fn past_foot(&self) -> i64 {
        match self.setup.template {
            Some(_) => INSET_Y,
            None => 0,
        }
    }

    /// The boxes of ruled lines behind a slide's text.
    pub(super) fn ruled_boxes(&self, seated: &Seated) -> RuledBoxes {
        let source = self.setup.slides.slides.get(seated.group);
        let set = source.and_then(|s| s.areas.as_deref());
        let body = set.and_then(|areas| areas.body());
        let mut within = HashMap::new();
        for (block, area) in set.into_iter().flat_map(|areas| &areas.blocks) {
            if let Some(block) = self.cx.blocks.get(block) {
                stand_in(block, *area, &mut within);
            }
        }
        let behind = seated.placements.iter();
        let boxes = behind
            .flat_map(|placed| placed.behind.iter().flatten())
            .filter(|location| self.cx.matched.ruled_boxes.contains_key(location))
            .map(|location| (*location, within.get(location).copied().or(body)))
            .collect();
        let steps = seated.slides.iter().zip(&seated.parts);
        let rooms = steps.map(|((out, ..), parts)| {
            let areas = parts.iter().map(|part| Some(part.area));
            areas.chain([body]).zip(kept_rooms(out)).collect()
        });
        RuledBoxes {
            rooms: rooms.collect(),
            within,
            body,
            boxes,
        }
    }

    /// Lifts the areas' texts likewise, each in its own area, and shrinks
    /// them to it where they are too long.
    pub(super) fn fit_areas(&self, seated: &mut Seated, ruled: &RuledBoxes) {
        for (area, lifts) in &seated.area_lifts {
            let own: Vec<Lift> = lifts.iter().map(|(.., lift)| *lift).collect();
            // The foot of each step's area.
            let mut feet = Vec::with_capacity(lifts.len());
            for &(at, n, own_lift) in lifts {
                let text = &mut seated.slides[at].0.areas[n];
                // A template's own placeholder, or a box as large as the area
                // and its insets.
                let placeholder = text.placeholder.as_ref();
                let past = placeholder.map_or(0, |_| self.past_foot());
                feet.push(text.frame.y + text.frame.height + past);
                let frame = lowest(&own).and_then(|l| own_lift.frame(seated.stepped, l));
                if let Some(frame) = frame {
                    text.frame = frame;
                    text.moved = true;
                }
            }
            let texts: Vec<(usize, usize)> = lifts.iter().map(|&(at, n, _)| (at, n)).collect();
            let lines = ruled.lines(Some(*area));
            fit_area(
                self.cx.db,
                &mut seated.slides,
                &seated.parts,
                &texts,
                (seated.fitting, lines, own.contains(&Lift::There)),
                seated.span,
                self.texts.measured(),
            );
            // Fitted to the room it had above, as the body is.
            if seated.placed_areas.contains(area) {
                for (&(at, n, _), foot) in lifts.iter().zip(feet) {
                    let frame = &mut seated.slides[at].0.areas[n].frame;
                    frame.height = frame.height.min(foot - frame.y);
                }
            }
        }
    }

    /// Hangs the list items of the texts shapes stand on from where layout
    /// sets them, now that their frames are known.
    pub(super) fn hang_lists(&self, seated: &mut Seated) {
        let scale = self.setup.scale;
        let inside = |frame: Frame| (frame.x + INSET_X, frame.width - 2 * INSET_X);
        let steps = seated.steps.iter().zip(&seated.parts);
        for ((out, owners, _), (step, parts)) in seated.slides.iter_mut().zip(steps) {
            let measured = self.texts.measured_on((seated.group, step.step));
            if step.lined
                && let Some(body) = &mut out.body
            {
                let frame = out.body_frame.unwrap_or(seated.body_frame);
                hang_items(body, owners, inside(frame), measured, scale);
            }
            for (text, part) in out.areas.iter_mut().zip(parts) {
                if part.lined {
                    let across = inside(text.frame);
                    hang_items(&mut text.body, &part.owners, across, measured, scale);
                }
            }
        }
    }
}
