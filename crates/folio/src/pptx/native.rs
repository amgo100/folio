//! The steps of a slide as PowerPoint plays them (SPEC §10.4, #1291): the
//! slides the writer makes of a slide's steps, joined where the step
//! planner (`folio_ooxml::deck::plan`) finds that PowerPoint can show a
//! change on one slide, with a click build sequence of entrances and
//! exits.
//!
//! Each step's slide is described by its parts: the title, the body's
//! paragraphs by their place in it, the pictures in placeholders by their
//! order, and the other shapes by the element each shows. A paragraph's
//! place stands for its box: a step that leaves out a paragraph moves the
//! paragraphs after it to other places, and a step that changes a
//! paragraph's look in any way but whole visibility makes the planner swap
//! or split, so two steps whose paragraphs share their places set them
//! alike. Only entrances and exits are written native so far: emphasis
//! effects (#1292) and swaps (#1293) split, as do changes on DrawingML
//! groups (#1142).

use std::collections::HashMap;

use folio_component::Location;
use folio_core::pipeline::steps::{Effect as Named, StepControl};
use folio_ooxml::deck::effects::{Animated, Animation, Class, Effect, Preset, Target};
use folio_ooxml::deck::plan::{self, Action, Kind, Object, Seen, Step, Supports};
use folio_ooxml::deck::transition::Transition;
use folio_ooxml::deck::{DeckPicture, DeckSlide, Frame, Paragraph, Shape, TextBody};
use folio_ooxml::provenance::ProvenanceId;

/// The native animation the writer writes: entrances and exits on
/// shapes, pictures and paragraphs.
const SUPPORTS: Supports = Supports {
    appear: true,
    ..Supports::NONE
};

/// The element each shape a step's slide holds outside its placeholders
/// shows, by its index in [`DeckSlide::shapes`] and [`DeckSlide::behind`],
/// as the writer placed them.
#[derive(Debug, Default, Clone)]
pub(super) struct Placed {
    /// The element of each of the slide's shapes.
    pub shapes: Vec<Option<Location>>,
    /// The element of each shape behind its placeholders.
    pub behind: Vec<Option<Location>>,
    /// The element whose shapes are being placed.
    current: Option<Location>,
}

impl Placed {
    /// Takes the shapes placed since the last note as the current
    /// element's, and `next` as the element whose shapes come next.
    pub(super) fn note(&mut self, slide: &DeckSlide, next: Option<Location>) {
        self.shapes.resize(slide.shapes.len(), self.current);
        self.behind.resize(slide.behind.len(), self.current);
        self.current = next;
    }
}

/// A step's slide as the writer made it, with the elements its parts show.
pub(super) struct Made {
    /// The slide.
    pub slide: DeckSlide,
    /// The block each body paragraph is the content of.
    pub owners: Vec<Location>,
    /// The elements of its shapes.
    pub placed: Placed,
}

/// What the effects of a slide's elements are: the controls that hide and
/// show them, with each element's parent.
pub(super) struct Controls<'a> {
    /// The slide's controls.
    pub controls: &'a [StepControl],
    /// Each element's parent.
    pub parents: &'a HashMap<Location, Location>,
}

/// A part of a slide, as the planner keys it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Key {
    Title,
    Body,
    /// A body paragraph, by its place in the body.
    Paragraph(usize),
    /// A picture in a placeholder, by its order.
    Picture(usize),
    /// A shape, by its element and the order of the element's shapes.
    Shape(Option<Location>, usize),
    /// A shape behind the placeholders, likewise.
    Behind(Option<Location>, usize),
}

/// How a part looks on a step, without where its content comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Look {
    Text(TextBody),
    Paragraph(Paragraph),
    Picture(DeckPicture),
    Shape(Shape),
}

/// A frame for a part whose box no step changes but through its parts.
const PLACED: Frame = Frame {
    x: 0,
    y: 0,
    width: 0,
    height: 0,
};

/// The slides of a slide's steps as PowerPoint shows them: where the
/// planner joins steps, one slide with a click for each change. Each with
/// the steps it shows, from 1: click `k` of a joined slide brings in the
/// `k`-th step after its first.
pub(super) fn join(
    made: Vec<Made>,
    controls: &Controls<'_>,
) -> Vec<(DeckSlide, std::ops::RangeInclusive<u32>)> {
    if made.len() < 2 {
        return made
            .into_iter()
            .enumerate()
            .map(|(k, m)| {
                let step = u32::try_from(k + 1).unwrap_or(u32::MAX);
                (m.slide, step..=step)
            })
            .collect();
    }
    let mut objects: Vec<Object<Key>> = Vec::new();
    let steps: Vec<Step<Key, Look, ()>> = made.iter().map(|m| describe(m, &mut objects)).collect();
    let planned = plan::plan(&objects, &steps, SUPPORTS);
    let mut out = Vec::with_capacity(planned.slides.len());
    for slide in &planned.slides {
        let range = (slide.first as usize - 1)..(slide.last() as usize);
        let shown = slide.first..=slide.last();
        if slide.clicks.is_empty() {
            out.push((made[range.start].slide.clone(), shown));
            continue;
        }
        out.push((
            joined(&made[range.clone()], &steps[range], &slide.clicks, controls),
            shown,
        ));
    }
    out
}

/// A step's slide with the provenance of what it writes left out, so that
/// steps that show the same compare alike.
fn plain(slide: &DeckSlide) -> DeckSlide {
    let mut slide = slide.clone();
    slide.provenances_mut(&mut |p| *p = ProvenanceId(0));
    slide.notes = None;
    slide
}

/// Whether a paragraph is in view, and whether only part of it is: the
/// writer hides what a step hides as text that shows nothing.
fn shown(paragraph: &Paragraph) -> (bool, bool) {
    let hidden = paragraph.runs.iter().filter(|r| r.style.hidden).count();
    if paragraph.runs.is_empty() {
        (!paragraph.hidden, false)
    } else if hidden == paragraph.runs.len() {
        (false, false)
    } else if hidden == 0 && !paragraph.hidden {
        (true, false)
    } else {
        (true, true)
    }
}

/// A paragraph wholly in view or wholly hidden as it shows in view.
fn in_view(paragraph: &Paragraph) -> Paragraph {
    let mut paragraph = paragraph.clone();
    paragraph.hidden = false;
    for run in &mut paragraph.runs {
        run.style.hidden = false;
    }
    paragraph
}

/// A step's parts, adding to `objects` those it is the first to hold.
fn describe(made: &Made, objects: &mut Vec<Object<Key>>) -> Step<Key, Look, ()> {
    let slide = plain(&made.slide);
    let mut step = Step::new();
    let mut put = |key: Key, kind: Kind<Key>, frame: Frame, shown: bool, partial: bool, look| {
        if !objects.iter().any(|o| o.key == key) {
            objects.push(Object { key, kind });
        }
        step.insert(
            key,
            Seen {
                frame,
                shown,
                look,
                emphasis: None,
                partial,
            },
        );
    };
    if let Some(title) = &slide.title {
        put(
            Key::Title,
            Kind::Shape,
            PLACED,
            true,
            false,
            Look::Text(title.clone()),
        );
    }
    if let Some(body) = &slide.body {
        let frame = slide.body_frame.unwrap_or(PLACED);
        // The body's own settings are its look: a change of them is a
        // change of the whole placeholder.
        put(
            Key::Body,
            Kind::Shape,
            frame,
            true,
            false,
            Look::Text(settings_of(body)),
        );
        for (n, paragraph) in body.paragraphs.iter().enumerate() {
            let (shown, partial) = shown(paragraph);
            let look = if partial {
                paragraph.clone()
            } else {
                in_view(paragraph)
            };
            let frame = Frame {
                y: n as i64,
                ..PLACED
            };
            put(
                Key::Paragraph(n),
                Kind::Paragraph(Key::Body),
                frame,
                shown,
                partial,
                Look::Paragraph(look),
            );
        }
    }
    for (n, (picture, frame)) in slide.pictures.iter().enumerate() {
        put(
            Key::Picture(n),
            Kind::Shape,
            *frame,
            true,
            false,
            Look::Picture(picture.clone()),
        );
    }
    for (key, shape) in keyed(&slide.behind, &made.placed.behind, true) {
        put(
            key,
            Kind::Group,
            frame_of(shape),
            true,
            false,
            Look::Shape(shape.clone()),
        );
    }
    for (key, shape) in keyed(&slide.shapes, &made.placed.shapes, false) {
        let kind = match shape {
            Shape::Drawing { .. } | Shape::Group { .. } => Kind::Group,
            _ => Kind::Shape,
        };
        put(
            key,
            kind,
            frame_of(shape),
            true,
            false,
            Look::Shape(shape.clone()),
        );
    }
    step
}

/// A step's shapes keyed by their elements: each the `n`th shape of its
/// element, behind the placeholders or above them.
fn keyed<'a>(
    shapes: &'a [Shape],
    owners: &[Option<Location>],
    behind: bool,
) -> Vec<(Key, &'a Shape)> {
    let mut seen: HashMap<Option<Location>, usize> = HashMap::new();
    shapes
        .iter()
        .enumerate()
        .map(|(n, shape)| {
            let owner = owners.get(n).copied().flatten();
            let count = seen.entry(owner).or_insert(0);
            *count += 1;
            let key = match behind {
                true => Key::Behind(owner, *count - 1),
                false => Key::Shape(owner, *count - 1),
            };
            (key, shape)
        })
        .collect()
}

/// A body's settings without its paragraphs.
fn settings_of(body: &TextBody) -> TextBody {
    let mut settings = body.clone();
    settings.paragraphs.clear();
    settings
}

/// Where a shape is on its slide.
fn frame_of(shape: &Shape) -> Frame {
    match shape {
        Shape::Math { frame, .. }
        | Shape::Text { frame, .. }
        | Shape::Picture { frame, .. }
        | Shape::Table { frame, .. }
        | Shape::Drawing { frame, .. }
        | Shape::Group { frame, .. } => *frame,
    }
}

/// One slide of the steps `made`, each object as the first of them that
/// shows it has it, with a click for each step after the first.
fn joined(
    made: &[Made],
    steps: &[Step<Key, Look, ()>],
    clicks: &[Vec<Action<Key, ()>>],
    controls: &Controls<'_>,
) -> DeckSlide {
    // The step whose part an object takes: the first that shows it, else
    // the first that holds it.
    let source = |key: Key| {
        steps
            .iter()
            .position(|s| s.get(&key).is_some_and(|seen| seen.shown))
            .or_else(|| steps.iter().position(|s| s.contains_key(&key)))
    };
    let first = &made[0].slide;
    let mut slide = first.clone();
    slide.title = source(Key::Title).and_then(|n| made[n].slide.title.clone());
    // The body: its settings from the first step that has one, each place
    // its paragraph from the step that shows it first, in view.
    let places = made
        .iter()
        .filter_map(|m| m.slide.body.as_ref().map(|b| b.paragraphs.len()))
        .max();
    slide.body = places.and_then(|places| {
        let mut body = made.iter().find_map(|m| m.slide.body.clone())?;
        body.paragraphs = (0..places)
            .filter_map(|n| {
                let at = source(Key::Paragraph(n))?;
                let paragraph = made[at].slide.body.as_ref()?.paragraphs.get(n)?;
                let shown = steps[at].get(&Key::Paragraph(n)).is_some_and(|s| s.shown);
                Some(if shown {
                    in_view(paragraph)
                } else {
                    paragraph.clone()
                })
            })
            .collect();
        Some(body)
    });
    let pictures = made
        .iter()
        .map(|m| m.slide.pictures.len())
        .max()
        .unwrap_or(0);
    slide.pictures = (0..pictures)
        .filter_map(|n| {
            let at = source(Key::Picture(n))?;
            made[at].slide.pictures.get(n).cloned()
        })
        .collect();
    // The shapes, in the order the steps first hold them.
    let mut order: Vec<Key> = Vec::new();
    for step in steps {
        let mut keys: Vec<Key> = step.keys().copied().collect();
        keys.sort_by_key(|k| place_of(k, step));
        for key in keys {
            if matches!(key, Key::Shape(..) | Key::Behind(..)) && !order.contains(&key) {
                order.push(key);
            }
        }
    }
    let shape = |key: Key| {
        let at = source(key)?;
        let (list, owners) = match key {
            Key::Behind(..) => (&made[at].slide.behind, &made[at].placed.behind),
            _ => (&made[at].slide.shapes, &made[at].placed.shapes),
        };
        let (owner, nth) = match key {
            Key::Shape(o, n) | Key::Behind(o, n) => (o, n),
            _ => return None,
        };
        list.iter()
            .zip(owners.iter().chain(std::iter::repeat(&None)))
            .filter(|(_, o)| **o == owner)
            .nth(nth)
            .map(|(s, _)| s.clone())
    };
    let mut shape_keys = Vec::new();
    slide.shapes.clear();
    slide.behind.clear();
    for key in order {
        let Some(item) = shape(key) else { continue };
        match key {
            Key::Behind(..) => slide.behind.push(item),
            _ => {
                slide.shapes.push(item);
                shape_keys.push(key);
            }
        }
    }
    // The clicks: each change's entrances and exits on their targets.
    slide.animation = Animation {
        clicks: clicks
            .iter()
            .enumerate()
            .map(|(n, actions)| {
                actions
                    .iter()
                    .filter_map(|action| {
                        let (key, class, at) = match action {
                            Action::Enter(key) => (*key, Class::Entrance, n + 1),
                            Action::Exit(key) => (*key, Class::Exit, n),
                            _ => return None,
                        };
                        let (target, paragraph) = match key {
                            Key::Title => (Target::Title, None),
                            Key::Body => (Target::Body, None),
                            Key::Paragraph(p) => (Target::Body, Some(p as u32)),
                            Key::Picture(p) => (Target::Picture(p), None),
                            Key::Shape(..) => (
                                Target::Shape(shape_keys.iter().position(|k| *k == key)?),
                                None,
                            ),
                            Key::Behind(..) => return None,
                        };
                        let element = match key {
                            Key::Paragraph(p) => made[at].owners.get(p).copied(),
                            Key::Shape(owner, _) => owner,
                            _ => None,
                        };
                        Some(Animated {
                            target,
                            paragraph,
                            effect: effect(element, class, controls),
                        })
                    })
                    .collect()
            })
            .collect(),
    };
    slide
}

/// The order of a shape among a step's shapes, behind ones first.
fn place_of(key: &Key, step: &Step<Key, Look, ()>) -> (u8, i64, i64) {
    let frame = step.get(key).map_or(PLACED, |s| s.frame);
    match key {
        Key::Behind(..) => (0, frame.y, frame.x),
        _ => (1, frame.y, frame.x),
    }
}

/// The effect an element comes in or goes out with: that of the nearest
/// control that holds it, else Appear, PowerPoint's own default being a
/// slide's split.
fn effect(element: Option<Location>, class: Class, controls: &Controls<'_>) -> Effect {
    let mut at = element;
    let mut found = None;
    for _ in 0..=controls.parents.len() {
        let Some(here) = at else { break };
        if let Some(control) = controls
            .controls
            .iter()
            .find(|c| same_element(c.location, here))
        {
            found = Some(control);
            break;
        }
        at = controls.parents.get(&here).copied();
    }
    let named = found.and_then(|c| {
        let named = match class {
            Class::Entrance => c.effects.entrance.as_ref(),
            Class::Exit => c.effects.exit.as_ref(),
        };
        named.map(|n| (n, c.effects.duration))
    });
    let Some((named, duration)) = named else {
        return Effect {
            class,
            preset: Preset::Appear,
            duration: Effect::DURATION,
        };
    };
    let seconds = named.duration.or(duration);
    Effect {
        class,
        preset: preset(named).unwrap_or(Preset::Appear),
        duration: seconds.map_or(Effect::DURATION, |s| {
            let ms = s.get() * 1000.0;
            if ms.is_finite() {
                ms.round().clamp(1.0, 3_600_000.0) as u32
            } else {
                Effect::DURATION
            }
        }),
    }
}

/// Whether a location is an element's, or that of what was made of it,
/// such as the paragraph of its text: what made it is in the instance's
/// top two bits (`folio_core::locate`).
fn same_element(element: Location, at: Location) -> bool {
    const MADE: u64 = 0b11 << 62;
    element.source == at.source && element.instance & !MADE == at.instance & !MADE
}

/// A slide's `transition` as PowerPoint's (SPEC §10.2, §11.3): the
/// preset of the entrance of its name, with its duration, or `None` for an
/// effect with arguments it does not take.
pub(super) fn transition(named: &Named) -> Option<Transition> {
    Some(Transition {
        preset: preset(named)?,
        duration: named.duration.and_then(|s| {
            let ms = s.get() * 1000.0;
            ms.is_finite()
                .then(|| ms.round().clamp(1.0, 3_600_000.0) as u32)
        }),
    })
}

/// The preset of an effect Folio names.
fn preset(named: &Named) -> Option<Preset> {
    let args: Vec<&str> = named
        .args
        .iter()
        .map(|a| match a {
            folio_component::Value::Keyword(k) => Some(k.as_str()),
            folio_component::Value::Str(s) => Some(s.as_str()),
            _ => None,
        })
        .collect::<Option<_>>()?;
    Preset::named(named.name.as_str(), &args)
}
