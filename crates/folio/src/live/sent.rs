//! What a live presentation sends its clients (SPEC §6.4, §11.4), for the
//! leak check (#138): the content of every message of `folio present`'s
//! protocol that carries the deck's content, made by the functions the
//! presenter calls.
//!
//! - the display lists of every step of every slide ([`super::slide`],
//!   the `slide` message and its binary pages);
//! - the frames of each animation's table ([`super::Animations::sample`],
//!   the `animation` message's binary frames), at [`FRAMES`] times of its
//!   range on each distinct layout of its slide that shows it: a frame
//!   draws the final state's items, styled as layout styled them, with
//!   only where primitives stand changed (SPEC §10.3), so the times
//!   sampled stand for all of them;
//! - each step's page painted for the views of its dynamic elements
//!   ([`super::Dynamics::paint`], the `views` message's binary page), in
//!   the state they start in and, for a package's, in each state the
//!   build tried ([`folio_core::runtime::tried_views`]), and what the accessible mirror says of them: their
//!   accessible names, the options of a choice, units and the values they
//!   publish as text;
//! - the presenter view's `notes` message ([`super::outline`]): each
//!   slide's title and speaker notes and the deck sections' headings.
//!
//! The `deck`, `state` and `clock` messages carry places, numbers and times
//! alone, and the `animation` message's places, as the runtime state
//! (`views.animations`), are numbers. A live region is sent as the step
//! pages show it, at its defaults; the renderings at other values are made
//! by the region's sub-pipeline from the same selected tree, with the
//! same Select.

use std::time::Duration;

use ecow::EcoString;
use folio_component::{Fragment, Value, ValueKind};
use folio_core::db::{Build, Db};

use super::animate::sample_frames;
use super::{live_outline, live_slide};

/// How many times of its range each animation is sampled at for the leak
/// check, from `from` on, short of `to`, which is the final state the step
/// pages hold.
pub(crate) const FRAMES: u32 = 8;

/// What a live build's presentation sends its clients, as the leak check
/// reads it.
#[derive(Debug, Default)]
pub(crate) struct Sent {
    /// The boxes a client draws, each as a fragment, with what it is in a
    /// message (`a slide`, `a frame of an animation`).
    pub boxes: Vec<(Fragment, &'static str)>,
    /// The text sent as text: titles, speaker notes, section headings, and
    /// the accessible mirror's names, options, units and values.
    pub strings: Vec<String>,
    /// The slides that could not be laid out, by the span of their
    /// element, whose content was not checked: the presenter shows why in
    /// their place, but may send them once an edit lets them be laid out.
    pub unlaid: Vec<folio_syntax::Span>,
}

/// What the presentation of a live build sends its clients; `None` where
/// the build has no slides or could not be laid out.
pub(crate) fn sent(db: &dyn Db, build: Build<'_>) -> Option<Sent> {
    let slides = folio_core::pipeline::sequence(db, build)
        .as_ref()?
        .slides
        .clone()?;
    let mut sent = Sent::default();
    let mut laid = Vec::with_capacity(slides.slides.len());
    for index in 0..slides.slides.len() {
        let slide = live_slide(db, build, index);
        match &slide {
            Some(slide) => {
                for layout in &slide.layouts {
                    for page in &layout.pages {
                        sent.boxes.push((page.fragment.clone(), "a slide"));
                        // What a state may show of it.
                        if let Some(whole) = &page.whole {
                            sent.boxes.push((whole.clone(), "a slide"));
                        }
                    }
                }
            }
            None => sent.unlaid.push(folio_core::span_map::span(
                slides.slides[index].start.source,
            )),
        }
        laid.push(slide);
    }
    // The frames of each animation that moves.
    for animation in folio_core::runtime::animations(db, build) {
        if animation.still {
            continue;
        }
        let Some(Some(slide)) = laid.get(animation.slide) else {
            continue;
        };
        let times: Vec<Duration> = (0..FRAMES)
            .map(|k| {
                let span = animation.to.saturating_sub(animation.from);
                animation.from + span * k / FRAMES
            })
            .collect();
        for (at, layout) in slide.layouts.iter().enumerate() {
            // The first step that shows the layout styles its frames.
            let step = slide.steps.iter().position(|&l| l == at).unwrap_or(0) + 1;
            let step = u32::try_from(step).unwrap_or(u32::MAX);
            for page in &layout.pages {
                if folio_core::runtime::frame_area(&page.fragment, &animation).is_none() {
                    continue;
                }
                for frame in sample_frames(db, build, &animation, page, step, &times) {
                    for drawing in frame.into_iter().flatten() {
                        sent.boxes.push((drawing, "a frame of an animation"));
                    }
                }
            }
        }
    }
    // The dynamic elements, painted for the views they start with and for
    // each state a package's were tried in: each step's page painted for the
    // elements it shows, together, as `Dynamics::paint` paints it.
    let host = folio_core::db::component_host(db, build.project(db)).as_ref();
    let mut views = Vec::new();
    for site in folio_core::runtime::sites(db, build) {
        if let Some(name) = &site.accessible_name {
            sent.strings.push(name.to_string());
        }
        let Some(component) = host.and_then(|host| {
            host.components()
                .find(|c| Some(&c.manifest.namespace()) == site.element.name.namespace.as_ref())
        }) else {
            continue;
        };
        let Some(behaviour) = component
            .component()
            .runtime(site.element.name.name.as_str())
        else {
            continue;
        };
        let signature = behaviour.signature(&site.fields);
        for value in &signature.values {
            if let ValueKind::Choice(options) = &value.kind {
                sent.strings.extend(options.iter().map(|o| o.to_string()));
            }
            sent.strings
                .extend(value.unit.iter().map(|u| u.to_string()));
        }
        let mut shows = vec![behaviour.view(&site.fields, &behaviour.init(&site.fields))];
        for view in folio_core::runtime::tried_views(db, build.project(db), &site) {
            if !shows.contains(&view) {
                shows.push(view);
            }
        }
        for view in &shows {
            sent.strings
                .extend(view.values.iter().filter_map(|(_, value)| text(value)));
            sent.strings
                .extend(view.words.iter().map(|w| w.to_string()));
        }
        views.push((site, shows));
    }
    for (index, slide) in laid.iter().enumerate() {
        let Some(slide) = slide else { continue };
        let on: Vec<&(folio_core::runtime::Site, Vec<folio_component::View>)> = views
            .iter()
            .filter(|(site, _)| site.slide == index)
            .collect();
        if on.is_empty() {
            continue;
        }
        // Steps that share a layout show the same elements: an element is
        // hidden on a step none of whose pages places it.
        for (at, layout) in slide.layouts.iter().enumerate() {
            // The first step that shows the layout.
            let step = slide.steps.iter().position(|&l| l == at).unwrap_or(0) + 1;
            let step = u32::try_from(step).unwrap_or(u32::MAX);
            let shown: Vec<_> = on
                .iter()
                .filter(|(site, _)| {
                    let mut pages = layout.pages.iter();
                    pages.any(|page| folio_core::runtime::area(&page.fragment, site).is_some())
                })
                .collect();
            // What a state can show stands on the page, seen or not, so
            // the whole page holds what every set of states shows of it
            // (D-1712-1); the elements' own text and drawings are painted
            // for the first state of each, the second of each and so on.
            let states = shown.iter().map(|(_, views)| views.len()).max();
            for page in &layout.pages {
                for state in 0..states.unwrap_or(0) {
                    let views: Vec<_> = shown
                        .iter()
                        .filter_map(|(site, views)| Some((site, views.get(state)?)))
                        .collect();
                    let painted = folio_core::runtime::paint(db, build, index, step, page, &views);
                    if let Some(painted) = painted {
                        sent.boxes
                            .push((painted, "a slide painted for its dynamic elements"));
                    }
                }
            }
        }
    }
    // The presenter view's notes.
    if let Some(outline) = live_outline(None, db, build) {
        for slide in outline.slides {
            sent.strings.extend(slide.title);
            sent.strings.extend(slide.notes);
            for note in &slide.staged_notes {
                // Blocks hold more than the paragraphs of an element that is
                // no `#speaker`.
                super::notes::plain(&note.blocks, &mut sent.strings);
                let runs = note.blocks.iter().flat_map(super::NoteBlock::runs);
                for run in runs {
                    sent.strings.extend(run.link.clone());
                    let mathml = run.math.as_ref().and_then(|math| math.mathml.as_deref());
                    sent.strings.extend(mathml.map(untagged));
                }
            }
        }
        sent.strings
            .extend(outline.sections.into_iter().map(|s| s.title));
    }
    Some(sent)
}

/// The text of MathML, without its tags.
fn untagged(mathml: &str) -> String {
    let parts = mathml.split('<');
    parts
        .map(|part| part.split_once('>').map_or(part, |p| p.1))
        .collect()
}

/// The text of a published value that a client shows as text.
fn text(value: &Value) -> Option<String> {
    match value {
        Value::Str(text) => Some(text.to_string()),
        Value::Keyword(name) => Some(EcoString::from(name.as_str()).to_string()),
        _ => None,
    }
}
