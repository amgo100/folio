//! A presentation session that a host drives (SPEC §10.5, §12.4): the
//! host draws its own audience and presenter windows and owns the keyboard
//! and the clock, and the session follows what the host reports.
//!
//! A [`Present`] wraps a [`Deck`] with what a host's windows need beyond
//! the deck's own calls:
//!
//! - navigation that answers with where the session stands, and the place
//!   after it, which a presenter window shows beside the current one;
//! - the clock as the host's ticks, so that a simulated clock works as
//!   well as a real one ([`Present::tick`]);
//! - pointer input from any window, mapped from the box the host draws the
//!   slide in to the slide's points ([`Viewport`]), so that a slider
//!   dragged in a presenter window's thumbnail moves as one dragged on the
//!   audience screen;
//! - the one-frame budget: the host reports how long each paint took and
//!   the session keeps the count of missed frames ([`Present::frame`]);
//! - two states, one per kind of window: [`AudienceState`], which carries
//!   only what the audience sees (no source labels, no speaker notes, no
//!   values of elements the step hides), and [`PresenterState`], which adds
//!   the next step, the elements waiting for the start key, whether the
//!   slide is held, the missed frames and the cascades cut short;
//! - the leak check of the live build (SPEC §6.4, #138) through
//!   [`folio::check_leaks`], which a host runs before it opens an audience
//!   window: what the audience state and the step lists carry is what that
//!   check reads (`folio::live::sent`).
//!
//! `@folio/present` (`packages/present`) is the controller that keeps
//! every window in step over MessagePorts on top of this API.

use std::time::Duration;

use folio::live::Position;
use folio::{Diagnostic, Target};
use folio_runtime::Frames;
use serde::Serialize;

use crate::host::{Deck, ElementView, HostError, HostResult, Views};

#[cfg(feature = "napi")]
#[allow(unsafe_code)]
mod js;

/// The box a window draws a slide in, in that window's own units (CSS
/// pixels, say): its left and top edges, width and height.
#[derive(Debug, Copy, Clone, PartialEq)]
pub struct Viewport {
    /// The left edge.
    pub x: f64,
    /// The top edge.
    pub y: f64,
    /// The width, more than 0.
    pub width: f64,
    /// The height, more than 0.
    pub height: f64,
}

impl Viewport {
    /// A box from its edges and size; an error unless its size is finite
    /// and more than 0 and its edges finite.
    pub fn new(x: f64, y: f64, width: f64, height: f64) -> HostResult<Self> {
        let finite = [x, y, width, height].iter().all(|v| v.is_finite());
        if !finite || width <= 0.0 || height <= 0.0 {
            return Err(HostError(format!(
                "a viewport has a finite place and a size more than 0, not {x}, {y}, {width} × {height}"
            )));
        }
        Ok(Self {
            x,
            y,
            width,
            height,
        })
    }

    /// A point of the window as a point of a slide `size` points large,
    /// stretched as the box stretches the slide. Points outside the box map
    /// outside the slide, so that a drag the session has captured goes on
    /// past the box's edge.
    pub fn to_slide(&self, x: f64, y: f64, size: (f32, f32)) -> (f64, f64) {
        (
            (x - self.x) / self.width * f64::from(size.0),
            (y - self.y) / self.height * f64::from(size.1),
        )
    }
}

/// A place in a deck: a page of a step of a slide (SPEC §11.4, D-2044-1),
/// slides counted from 0, steps from 1 and the pages of a step from 0.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Serialize)]
pub struct Place {
    /// The slide.
    pub slide: usize,
    /// The step.
    pub step: u32,
    /// The page of the step: 0 but on a slide longer than its page.
    pub part: usize,
}

impl From<Position> for Place {
    fn from(at: Position) -> Self {
        let Position { slide, step, part } = at;
        Self { slide, step, part }
    }
}

/// A dynamic element as the audience sees it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AudienceElement {
    /// Its number, as a string.
    pub id: String,
    /// Its reserved box on the slide in points: x, y, width, height.
    pub rect: [f64; 4],
    /// Whether the step shown hides it, or it stands on another page than
    /// the one shown; a hidden element carries no states and no values.
    pub hidden: bool,
    /// Whether it has the focus.
    pub focused: bool,
    /// The states it is in.
    pub states: Vec<String>,
    /// Its published values, by name.
    pub values: serde_json::Map<String, serde_json::Value>,
    /// What a window shows in its box, for an element that is more than
    /// drawn; none for a hidden one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub embed: Option<serde_json::Value>,
}

impl From<&ElementView> for AudienceElement {
    fn from(view: &ElementView) -> Self {
        let shown = !view.hidden;
        Self {
            id: view.id.clone(),
            rect: view.rect,
            hidden: view.hidden,
            focused: shown && view.focused,
            states: if shown {
                view.states.clone()
            } else {
                Vec::new()
            },
            values: if shown {
                view.values.clone()
            } else {
                serde_json::Map::new()
            },
            embed: view.embed.clone().filter(|_| shown),
        }
    }
}

/// What an audience window is sent: where the session stands and its
/// elements' views, nothing the audience does not see.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AudienceState {
    /// The place shown.
    pub place: Place,
    /// Whether the step shown is black (`#blackout`): what plays on the
    /// slide waits. Apart from the screen a presenter blanks.
    pub black: bool,
    /// The session's time in microseconds.
    pub now: u64,
    /// The dynamic elements of the slide shown, in document order.
    pub elements: Vec<AudienceElement>,
}

/// A missed frame, as the presenter view warns of it.
#[derive(Debug, Copy, Clone, PartialEq, Serialize)]
pub struct MissedFrame {
    /// The session time of the update, in microseconds.
    pub at: u64,
    /// How long it took in microseconds, or `None` for an update that gave
    /// no rendering.
    pub took: Option<u64>,
}

/// What a presenter window is sent: the audience's state and what only
/// the presenter sees.
#[derive(Debug, Clone, Serialize)]
pub struct PresenterState {
    /// The place shown.
    pub place: Place,
    /// The place after it, which the next press shows, or `None` at the
    /// deck's last.
    pub next: Option<Place>,
    /// Whether the step shown is black (`#blackout`).
    pub black: bool,
    /// The session's time in microseconds.
    pub now: u64,
    /// The dynamic elements of the slide shown with their source labels
    /// and values, hidden ones included.
    pub elements: Vec<ElementView>,
    /// The elements and timelines of the slide shown that wait for the
    /// start key, by number.
    pub waiting: Vec<String>,
    /// Whether the slide is held: paused by the presenter, or still with
    /// something on it paused.
    pub held: bool,
    /// Whether the pause key does anything: not once everything on the
    /// slide has ended, where a host offers no pause button.
    pub pausable: bool,
    /// How many paints have missed the one-frame budget in all.
    pub missed_count: u64,
    /// The latest of them.
    pub missed: Vec<MissedFrame>,
    /// How many times elements that bind each other's values set each other
    /// off without an end and were stopped, which a presenter window warns
    /// of ([`folio_runtime::Session::cut_cascades`]).
    pub cut_cascades: u64,
}

/// A presentation session that a host drives (the module's documentation).
#[derive(Debug)]
pub struct Present {
    deck: Deck,
    frames: Frames<()>,
}

impl Present {
    /// A session of a deck, at the deck's first step, with the one-frame
    /// budget of SPEC §10.5.
    pub fn new(deck: Deck) -> Self {
        Self {
            deck,
            frames: Frames::default(),
        }
    }

    /// The deck, for its step lists, thumbnails, fonts and outline.
    pub fn deck(&self) -> &Deck {
        &self.deck
    }

    /// The deck, for what lays a slide out on demand: its step lists,
    /// thumbnails and painted pages.
    pub fn deck_mut(&mut self) -> &mut Deck {
        &mut self.deck
    }

    /// The place the session shows.
    pub fn place(&self) -> Option<Place> {
        self.deck.position().map(Place::from)
    }

    /// The place the next press shows, or `None` at the deck's last.
    pub fn next(&self) -> Option<Place> {
        self.deck.next().map(Place::from)
    }

    /// Moves to a page of a step of a slide ([`Deck::go_to`]); whether it
    /// moved.
    pub fn go_to(&mut self, slide: usize, step: u32, part: impl Into<Option<usize>>) -> bool {
        self.deck.go_to(slide, step, part)
    }

    /// Moves to the first place of the slide a label names: a `#slide`
    /// with the label or holding the element that has it, or the heading
    /// of a deck section, whose header slide or first slide it moves to
    /// (`folio::live::labelled_slide`, #1383); whether it moved. A host
    /// that composes a lesson from many sources jumps by the labels its
    /// sources carry, which stay where they are across edits and
    /// reorderings. Fails when no element the deck shows on a slide, or
    /// heading of a deck section, has the label, or when the project
    /// changed since the deck was opened.
    pub fn go_to_label(&mut self, label: &str) -> HostResult<bool> {
        self.deck.go_to_label(label)
    }

    /// Opens the deck again at the project as it stands, keeping the
    /// session and the frame budget ([`crate::host::Host::reopen`],
    /// #1383): what a host calls after it edits or recomposes the
    /// project while it presents.
    pub fn reopen(&mut self, host: &mut crate::host::Host) -> HostResult<()> {
        host.reopen(&mut self.deck)
    }

    /// The next place: the next step, or the next page of a slide longer
    /// than its page; whether it moved.
    pub fn next_step(&mut self) -> bool {
        self.deck.forward()
    }

    /// The place before; whether it moved.
    pub fn previous_step(&mut self) -> bool {
        self.deck.back()
    }

    /// The presenter's start key.
    pub fn start(&mut self) {
        self.deck.start_key();
    }

    /// The presenter's pause key.
    pub fn pause(&mut self) {
        self.deck.pause_key();
    }

    /// A tick of the host's clock: the session's time in microseconds
    /// since it started. The host's clock may be simulated; an earlier
    /// time than the last is ignored.
    pub fn tick(&mut self, micros: u64) {
        self.deck.advance_to(micros);
    }

    /// Pointer input at a point of a window that draws the slide shown in
    /// `viewport` (`down`, `move`, `up` or `click`), mapped to the slide's
    /// points.
    pub fn pointer(&mut self, kind: &str, x: f64, y: f64, viewport: Viewport) -> HostResult<()> {
        let Some(place) = self.place() else {
            return Ok(());
        };
        let size = self
            .deck
            .slide_size(place.slide)
            .ok_or_else(|| HostError(format!("slide {} has no page", place.slide)))?;
        let (x, y) = viewport.to_slide(x, y, size);
        self.deck.pointer(kind, x, y)
    }

    /// A key for the focused element, as `KeyboardEvent.key` names it.
    pub fn key(&mut self, name: &str) -> HostResult<()> {
        self.deck.key(name)
    }

    /// Tab, or Shift+Tab with `backwards`.
    pub fn tab(&mut self, backwards: bool) {
        self.deck.tab(backwards);
    }

    /// Escape: the focus leaves the focused element.
    pub fn blur(&mut self) {
        self.deck.blur();
    }

    /// A window says what became of an element's embed
    /// ([`Deck::embed_event`]).
    pub fn embed_event(&mut self, id: &str, word: &str) -> HostResult<()> {
        self.deck.embed_event(id, word)
    }

    /// Reports how long the host took to paint the last update, in
    /// microseconds, and whether it painted it at all; whether it was
    /// within the one-frame budget.
    pub fn frame(&mut self, took_micros: u64, painted: bool) -> bool {
        let at = self.deck.session().runtime().now();
        let took = Duration::from_micros(took_micros);
        let in_time = painted && took <= self.frames.budget();
        self.frames.offer(at, took, painted.then_some(()));
        in_time
    }

    /// What an audience window is sent, or `None` before the session
    /// starts.
    pub fn audience(&self) -> Option<AudienceState> {
        let Views {
            slide,
            step,
            part,
            black,
            now,
            elements,
        } = self.deck.views()?;
        Some(AudienceState {
            place: Place { slide, step, part },
            black,
            now,
            elements: elements.iter().map(AudienceElement::from).collect(),
        })
    }

    /// What a presenter window is sent, or `None` before the session
    /// starts.
    pub fn presenter(&self) -> Option<PresenterState> {
        let Views {
            slide,
            step,
            part,
            black,
            now,
            elements,
        } = self.deck.views()?;
        let session = self.deck.session();
        Some(PresenterState {
            place: Place { slide, step, part },
            next: self.next(),
            black,
            now,
            elements,
            waiting: session
                .waiting()
                .into_iter()
                .map(|id| id.0.to_string())
                .collect(),
            held: session.is_held(slide),
            pausable: session.is_pausable(slide),
            missed_count: self.frames.missed_count(),
            missed: self
                .frames
                .missed()
                .iter()
                .map(|m| MissedFrame {
                    at: m.at.as_micros(),
                    took: m.took.map(duration_micros),
                })
                .collect(),
            cut_cascades: session.cut_cascades(),
        })
    }

    /// The leak check of the deck's live build (SPEC §6.4): its
    /// diagnostics as a JSON array, each as `docs/diagnostics-json.md`
    /// writes one, and whether any is an error. A host opens audience
    /// windows only where none is.
    pub fn check_leaks(&self) -> HostResult<(String, bool)> {
        let variant = self.deck.variant().cloned();
        self.deck.with_world(|world| {
            let diagnostics = folio::check_leaks(world, Target::Live, variant.as_ref(), None)
                .map_err(|_| HostError("the leak check was cancelled".into()))?;
            let has_errors = diagnostics.iter().any(Diagnostic::is_error);
            let json = folio::diag::to_json(world, &diagnostics);
            Ok((json, has_errors))
        })
    }
}

fn duration_micros(d: Duration) -> u64 {
    u64::try_from(d.as_micros()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::Host;

    #[test]
    fn a_long_session_keeps_no_record_of_its_ticks() {
        let manifest = format!(
            "[components]\ninputs = {{}}\n\n[project]\nentry = \"main.fol\"\n\
             edition = \"2027\"\ncompiler = \"{}\"\nlang = \"en-GB\"\n",
            folio::VERSION
        );
        let mut host = Host::new(&manifest, None).expect("the manifest reads");
        let source = "#slide[#slider(\"n\", label: [N], min: 1, max: 9, step: 1, value: 5)]\n";
        host.set_source("main.fol", source).expect("a source path");
        let mut present = Present::new(host.deck(None).expect("lays out").expect("a deck"));
        let size = present.deck_mut().slide_size(0).expect("a size");
        let slide = Viewport::new(0.0, 0.0, size.0.into(), size.1.into()).expect("a viewport");
        let [x, y, w, h] = present.presenter().expect("started").elements[0].rect;
        // Ten minutes at 20 ticks a second, with the pointer moving.
        for tick in 0..12_000_u32 {
            present.tick(u64::from(tick) * 50_000);
            let along = x + w * f64::from(tick % 100) / 100.0;
            let moved = present.pointer("move", along, y + h / 2.0, slide);
            moved.expect("a move");
        }
        let session = present.deck().session();
        assert_eq!(session.runtime().now().as_micros(), 11_999 * 50_000);
        assert!(session.deliveries().is_empty());
        assert!(session.log().inputs.is_empty());
    }
}
