//! The animation coverage of a PPTX build (SPEC §10.4, §11.3, #127): for
//! each slide of its deck, how PowerPoint plays its steps and animations,
//! read from the deck the writer is given and what the step planner made
//! of each slide's steps, so that it says what the file does.
//!
//! - **Native**: the clicks of each PowerPoint slide's build sequence and
//!   their effects by class and preset, as PowerPoint's animation pane
//!   lists them, with the swaps among them and the timed effects of
//!   dynamic elements; the motion paths of
//!   continuous animations; the flipbooks of sampled frames played on one
//!   slide.
//! - **Split**: each step that starts a PowerPoint slide of its own, with
//!   the planner's reason (a move, a partial change, an effect the writer
//!   does not write, a click that would play nothing), or because
//!   `slide-overflow` split the slide or its live regions have sample
//!   slides; and the slides of flipbooks of drawings written as shapes,
//!   one per frame.
//! - **Not at all**: continuous animations shown in their final state,
//!   dynamic elements as their static fallback and live regions as their
//!   static rendering.
//!
//! The export report lists it ([`crate::export_report`]); only slides with
//! more than one step, a transition, or an animation, dynamic element or
//! live region of some kind have an entry.

use std::collections::{HashMap, HashSet};

use folio_component::Location;
use folio_core::db::{Build, Db};
use folio_core::pipeline::{selected_root, sequence};
use folio_ooxml::deck::effects::{Class, Preset, Target};
use folio_ooxml::deck::{DeckSlide, Shape};
use folio_ooxml::provenance::ProvenanceId;
use folio_ooxml::report::{Coverage, Split, SplitReason, Still, StillReason};
use folio_syntax::Span;

use super::native::{Part, Planned};

/// What the step planner made of a slide's steps ([`super::Made::plannings`]).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum Planning {
    /// A slide of one step, which has nothing to plan.
    One,
    /// A slide whose steps the planner is to plan: [`Self::Joined`] once
    /// it has.
    Planned,
    /// A slide whose steps are slides of their own, for this reason
    /// ([`SplitReason::Overflow`] or [`SplitReason::Samples`]), with the step
    /// each slide after the first shows.
    Apart(SplitReason, Vec<u32>),
    /// A slide whose steps the planner joined where it could.
    Joined(Planned),
}

/// What the deck's making recorded of a slide for its coverage, in the
/// order of [`super::Made::groups`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Recorded {
    /// The slide's index.
    pub group: usize,
    /// What the step planner made of its steps.
    pub planning: Planning,
    /// The sample slides of its live regions.
    pub samples: u32,
}

/// The animation coverage of a PPTX build, slide by slide, each with its
/// slide's source; empty when the deck could not be made.
pub(crate) fn coverage(db: &dyn Db, build: Build<'_>) -> Vec<(Coverage, Span)> {
    let Some(made) = crate::pipeline::pptx_made(db, build).as_ref() else {
        return Vec::new();
    };
    // The build whose slides the deck shows.
    let build = build.with_played(db, made.played.clone());
    let Some(slides) = sequence(db, build).as_ref().and_then(|s| s.slides.clone()) else {
        return Vec::new();
    };
    let Some(root) = selected_root(db, build) else {
        return Vec::new();
    };
    let plannings: HashMap<usize, &Recorded> =
        made.plannings.iter().map(|r| (r.group, r)).collect();
    // The location each provenance id names.
    let located = |id: ProvenanceId| made.provenance.get(id.0 as usize).map(|&(_, at)| at);

    // The slide each element of the selected tree stands on.
    let parents = folio_core::mapping::parents_of(root);
    let mut tops: HashMap<Location, usize> = HashMap::new();
    for (index, slide) in slides.slides.iter().enumerate() {
        tops.insert(slide.start, index);
        for block in &slide.blocks {
            tops.entry(*block).or_insert(index);
        }
    }
    let slide_of = |location: Location| -> Option<usize> {
        let mut at = Some(location);
        // A tree, so the walk ends at the root; bounded all the same.
        for _ in 0..=parents.len() {
            let here = at?;
            if let Some(&index) = tops.get(&here) {
                return Some(index);
            }
            at = parents.get(&here).copied();
        }
        None
    };

    // What the states of its dynamic elements restyle that it does not play,
    // each once.
    let mut restyled: Vec<Location> = Vec::new();
    for (_, target) in folio_core::runtime::left_still(db, build) {
        if !restyled.contains(&target) {
            restyled.push(target);
        }
    }

    // The names of the elements a split names, and of those.
    let wanted: HashSet<Location> = plannings
        .values()
        .filter_map(|r| match &r.planning {
            Planning::Joined(planned) => Some(planned),
            _ => None,
        })
        .flat_map(|p| &p.splits)
        .filter_map(|(_, _, part)| match part {
            Some(Part::Shape(Some(at))) => Some(*at),
            _ => None,
        })
        .chain(restyled.iter().copied())
        .collect();
    let names: HashMap<Location, String> = folio_core::mapping::elements_at(root, &wanted)
        .into_iter()
        .map(|e| (e.location, e.name.name.to_string()))
        .collect();

    // What PowerPoint does not play, by slide.
    let mut still: HashMap<usize, Vec<Still>> = HashMap::new();
    // The animations of each slide, which the deck may play.
    let mut animations: HashMap<usize, Vec<&folio_core::motion::Animation>> = HashMap::new();
    for animation in folio_core::motion::animations(db, build) {
        if let Some(index) = slide_of(animation.location) {
            animations.entry(index).or_default().push(animation);
        }
    }
    // The pictures that play their videos.
    let playing: HashSet<Location> = (made.deck.slides.iter())
        .flat_map(|slide| {
            let pictures = slide.videos.iter();
            pictures.filter_map(|video| provenance_of(slide, video.target))
        })
        .filter_map(|id| Some(made.provenance.get(id.0 as usize)?.1))
        .collect();
    for site in folio_core::runtime::sites(db, build) {
        if site.held.iter().any(|at| playing.contains(at)) {
            continue;
        }
        let entry = still.entry(site.slide).or_default();
        // A dynamic element that is shapes says how it plays (`super::clock`).
        let element = site.element.name.name.as_str();
        let location = site.element.location;
        let played = made.dynamics.iter().find(|(at, _)| *at == location);
        match played {
            Some((_, reason)) => entry.extend(reason.map(|reason| Still::new(element, reason))),
            None => entry.push(Still::new(element, StillReason::Fallback)),
        }
    }
    for target in &restyled {
        if let (Some(slide), Some(name)) = (slide_of(*target), names.get(target)) {
            let entry = still.entry(slide).or_default();
            entry.push(Still::new(name, StillReason::Restyled));
        }
    }
    for region in folio_core::live::runtime_regions(db, build) {
        let entry = still.entry(region.slide).or_default();
        entry.push(Still::new("live", StillReason::Live));
    }

    // Whether layout sampled states of a drawing, which a frame slide's
    // shape of it shows: other drawings on a frame slide stand still.
    let pass = std::cell::OnceCell::new();
    let sampled = |at: Location| {
        let pass = pass.get_or_init(|| {
            let settled = folio_core::pipeline::settle(db, build).clone();
            build.pass_of(db, settled)
        });
        !folio_core::layout::placed_states(db, *pass, at).is_empty()
    };

    let mut out = Vec::new();
    for (group, range, steps) in &made.groups {
        // A slide that made no PowerPoint slide has nothing to play.
        let Some(source) = slides.slides.get(*group).filter(|_| !range.is_empty()) else {
            continue;
        };
        let deck: &[DeckSlide] = made.deck.slides.get(range.clone()).unwrap_or_default();
        let number = u32::try_from(group + 1).unwrap_or(u32::MAX);
        let steps = u32::try_from(*steps).unwrap_or(u32::MAX);
        let mut coverage = Coverage::new(number, steps);
        coverage.slides = u32::try_from(deck.len()).unwrap_or(u32::MAX);
        coverage.powerpoint_slide = u32::try_from(range.start + 1).unwrap_or(u32::MAX);
        coverage.title = deck.first().and_then(title);
        coverage.transition = deck
            .first()
            .and_then(|s| s.transition)
            .map(|t| transition_name(t.preset).to_owned());

        // The native effects and clicks of the build sequences.
        for slide in deck {
            coverage.clicks += slide.animation.clicks.len() as u32;
            for animated in slide.animation.clicks.iter().flatten() {
                let (class, preset) = effect_name(animated.effect.class, animated.effect.preset);
                coverage.effect(class, preset);
            }
            for timed in slide.timelines.iter().flat_map(|t| &t.effects) {
                let (class, preset) = effect_name(timed.effect.class, timed.effect.preset);
                coverage.effect(class, preset);
            }
            coverage.timed += slide.timelines.len() as u32;
            for animated in slide
                .interactive
                .iter()
                .flat_map(|i| i.clicks.iter().flatten())
            {
                let (class, preset) = effect_name(animated.effect.class, animated.effect.preset);
                coverage.effect(class, preset);
            }
            coverage.interactive += slide.interactive.len() as u32;
            coverage.motions += slide.motions.len() as u32;
            coverage.flipbooks += slide.flipbooks.len() as u32;
            coverage.frame_slides += u32::from(slide.advance.is_some());
        }

        // The splits.
        let recorded = plannings.get(group);
        match recorded.map(|r| &r.planning) {
            Some(Planning::Joined(planned)) => {
                coverage.swaps = planned.swaps;
                coverage.splits = planned
                    .splits
                    .iter()
                    .map(|(step, reason, part)| {
                        let object = part.map(|p| part_name(p, &names));
                        Split::new(*step, *reason, object)
                    })
                    .collect();
            }
            Some(Planning::Apart(reason, steps)) => {
                let splits = steps.iter().map(|step| Split::new(*step, *reason, None));
                coverage.splits = splits.collect();
            }
            _ => {}
        }
        coverage.samples = recorded.map_or(0, |r| r.samples);

        // The animations the deck plays, by the provenance of the shapes
        // it plays them on: a motion path's picture is of a primitive that
        // moves, a flipbook's frames and a frame slide's shapes are of the
        // drawing.
        let mut moving: HashSet<Location> = HashSet::new();
        let mut framed: HashSet<Location> = HashSet::new();
        for slide in deck {
            for motion in &slide.motions {
                moving.extend(provenance_of(slide, motion.target).and_then(located));
            }
            for flipbook in &slide.flipbooks {
                framed.extend(
                    flipbook
                        .frames
                        .iter()
                        .filter_map(|&t| provenance_of(slide, t).and_then(located)),
                );
            }
            if slide.advance.is_some() {
                framed.extend(
                    (0..slide.shapes.len())
                        .filter_map(|i| provenance_of(slide, Target::Shape(i)).and_then(located))
                        .filter(|&at| sampled(at)),
                );
            }
        }
        let mut stills: Vec<Still> = Vec::new();
        for animation in animations.get(group).into_iter().flatten() {
            let moves = animation
                .tracks
                .iter()
                .flat_map(|t| &t.primitives)
                .any(|p| moving.contains(p));
            let flips = animation.drawings.iter().any(|d| framed.contains(d));
            if moves || flips {
                continue;
            }
            let reason = match animation.start {
                folio_core::motion::Start::Step(_) => StillReason::FinalState,
                _ => StillReason::Start,
            };
            stills.push(Still::new("animate", reason));
        }
        // The animations, then the dynamic elements and live regions, each
        // in document order.
        stills.extend(still.remove(group).unwrap_or_default());
        coverage.still = stills;

        let animated = coverage.steps > 1
            || coverage.slides > 1
            || coverage.transition.is_some()
            || coverage.motions > 0
            || coverage.flipbooks > 0
            || coverage.timed > 0
            || coverage.interactive > 0
            || coverage.samples > 0
            || !coverage.still.is_empty();
        if animated {
            out.push((coverage, source.span));
        }
    }
    out
}

/// The text of a slide's title, where it has one with text.
fn title(slide: &DeckSlide) -> Option<String> {
    let body = slide.title.as_ref()?;
    let text: Vec<String> = body
        .paragraphs
        .iter()
        .map(|p| p.runs.iter().map(|r| r.text.as_str()).collect::<String>())
        .collect();
    let text = text.join(" ");
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    (!text.is_empty()).then_some(text)
}

/// The provenance of the shape an effect's target names on a slide: a
/// picture's, or a drawing's written as shapes.
fn provenance_of(slide: &DeckSlide, target: Target) -> Option<ProvenanceId> {
    match target {
        Target::Picture(index) => slide.pictures.get(index).map(|(p, _)| p.provenance),
        Target::Shape(index) => match slide.shapes.get(index)? {
            Shape::Picture { picture, .. } => Some(picture.provenance),
            Shape::Drawing { drawing, .. } => Some(drawing.provenance),
            Shape::Lone { shape, .. } => Some(shape.provenance),
            _ => None,
        },
        // A backdrop's group, behind the placeholders.
        Target::Behind(_) | Target::Title | Target::Body | Target::Area(_) => None,
    }
}

/// A part a split names, as the report says it.
fn part_name(part: Part, names: &HashMap<Location, String>) -> String {
    match part {
        Part::Title => "the title".to_owned(),
        Part::Body => "the body".to_owned(),
        Part::Paragraph(n) => format!("paragraph {} of the body", n + 1),
        Part::Area => "the text of an area".to_owned(),
        Part::AreaParagraph(n) => format!("paragraph {} of an area", n + 1),
        Part::Picture(n) => format!("picture {}", n + 1),
        Part::Shape(at) => match at.and_then(|at| names.get(&at)) {
            Some(name) => format!("a shape of `{name}`"),
            None => "a shape".to_owned(),
        },
    }
}

/// An effect's class and PowerPoint's name of its preset, as the
/// animation pane shows them.
fn effect_name(class: Class, preset: Preset) -> (&'static str, &'static str) {
    let class_name = match class {
        Class::Entrance => "entrance",
        Class::Exit => "exit",
        Class::Emphasis => "emphasis",
    };
    let exit = class == Class::Exit;
    let preset = match preset {
        Preset::Appear if exit => "Disappear",
        Preset::Appear => "Appear",
        Preset::Fade => "Fade",
        Preset::Wipe(_) => "Wipe",
        Preset::FlyIn(_) if exit => "Fly Out",
        Preset::FlyIn(_) => "Fly In",
        Preset::Zoom => "Zoom",
        Preset::FontColor(_) => "Change Font Color",
        Preset::Bold => "Bold Reveal",
        Preset::Grow => "Grow/Shrink",
        Preset::Pulse => "Pulse",
        Preset::Wheel => "Wheel",
        Preset::LineColor(_) => "Line Color",
    };
    (class_name, preset)
}

/// PowerPoint's name of the transition the writer writes for an effect
/// (`folio_ooxml::deck::transition`).
fn transition_name(preset: Preset) -> &'static str {
    match preset {
        Preset::Appear => "Cut",
        Preset::Fade => "Fade",
        Preset::Wipe(_) => "Wipe",
        Preset::FlyIn(_) => "Cover",
        Preset::Zoom => "Zoom",
        _ => "Fade",
    }
}
