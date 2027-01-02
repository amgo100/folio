//! `folio present` (SPEC §10.5, §11.4, §12.1): the live presentation of a
//! deck in browser windows.
//!
//! [`Presenter::start`] loads a project with the library's loader
//! ([`folio::loader`]) into a long-lived [`World`] in watch mode, checks
//! the presented variant (its live build, or else its PDF build or the
//! first it declares), and serves the audience view on `127.0.0.1`, with
//! the same security as the preview: the session token, the `Host` check
//! and the `Origin` check (see "Security" in the crate's documentation).
//! Every window shows the same place in the deck: a window that moves
//! tells the server, which tells the others.
//!
//! The deck is the variant's live build (`folio::live`). A thread of its
//! own keeps the slides around the one shown laid out
//! ([`folio::live::Presentation::prepare`]): the slide, the next and the
//! one before, each with every step's display lists, which it sends to
//! the windows before they are needed. A window moves at once, from lists
//! it has, and draws them with glyphs it fetched in advance, so that the
//! next step is on screen within one frame (SPEC §14.1). The windows draw
//! with the preview viewer's Canvas 2D renderer (`render.js`), from
//! glyphs the server rasterises (`/glyphs/`) and figures it converts
//! (`/figure/`), as the preview's viewer does.
//!
//! The deck's dynamic elements, those of packages and the controls of the inputs
//! component, run in the live runtime's session on a thread of their own
//! (`runtime` module, #1303), which every window's input on them reaches
//! and which tells every window how they look: where their views change a
//! step, the step's page painted for them, in their reserved boxes,
//! without laying anything out (SPEC §10.5, "No reflow").
//!
//! The presenter view (`/presenter`, #1301) is another window on the same
//! presentation: it shows the current step and the next, drawn from the
//! layouts it has, the current step as painted for its dynamic elements
//! where the audience sees it so (#1458), the slide's speaker notes, the time the presentation
//! has taken and a navigator of the slides by deck section, from the
//! deck's [`Outline`], which the server reads when it starts.
//!
//! Both views play the effects of each step change and each slide's
//! transition (SPEC §10.2, §11.4, #1302) from what the slide message says
//! of them (`effects.js`, on `EffectPlayer` of `@folio/viewer`): when a window moves forward one step, what
//! comes into view plays its `entrance`, what leaves its `exit` and an
//! `#alert` that starts its `emphasis-effect`; when it moves forward to
//! the next slide, that slide's `transition` plays.
//!
//! The project is read once, when the presentation starts: edits made
//! while it runs are not shown.
//!
//! # Protocol
//!
//! Version [`PRESENT_PROTOCOL`]. Every path takes `?token=<token>`.
//!
//! | Path | What it serves |
//! | --- | --- |
//! | `/` | The audience view, with `/render.js`, `/nav.js`, `/present.js`, `/runtime.js`, `/animate.js` and `/present.css` |
//! | `/presenter` | The presenter view, with `/render.js`, `/nav.js`, `/presenter.js` and `/presenter.css` |
//! | `/effects.js` | The effects both views play, loaded after the view's own script |
//! | `/ws` | The websocket |
//! | `/font/<n>`, `/glyphs/<n>?..`, `/figure/<hash>.svg` | As the preview serves them (see the crate's documentation), for the slides laid out |
//!
//! On the websocket, the server sends:
//!
//! - first, `{"type": "deck", "protocol": 4, "variant": v | null,
//!   "steps": [k, ..], "window": w}`: how many steps each slide has, in
//!   order, and the window's own number, for logs: no message names a
//!   window since version 2;
//! - for each slide laid out that the window does not have yet,
//!   `{"type": "slide", "slide": s, "steps": [l, ..], "pages": [n, ..],
//!   "places": [[k, p], ..], "effects": e}`: the layout each of its steps
//!   shows, by index, how many pages each layout has, the places the slide
//!   is shown at, in order, each a step (from 1) and a page of the step
//!   (from 0), of which only a slide longer than its page has more than one
//!   a step (SPEC §11.4, D-2044-1), and its effects, `{"transition": f |
//!   null, "controls": [{"kind": k, "steps": [[a, b | null], ..],
//!   "entrance": f | null, "exit": f | null, "emphasis": f | null}, ..],
//!   "chains": [[c, ..], ..], "layouts": [l, ..], "holders": [[[h, ..], ..], ..]}`: the
//!   slide's `transition`; its step controls in document order, each with
//!   its kind (`pause`, `paused`, `only`, `uncover`, `steps`, `alert` or
//!   `reveal`), its steps as ranges, a range open where its end is `null`,
//!   and its element's `entrance`, `exit` and `emphasis-effect`, each
//!   effect `f` as `{"name": n, "args": [a | null, ..], "ms": d | null}`
//!   (keywords and strings as text, and its duration, or the element's
//!   `duration`, in milliseconds); chains of controls, each the indices
//!   of the controls that hold an element, nearest first, the first
//!   empty; the layout of each step, as in `steps`; and for each layout,
//!   each page and each item of its display list, the index of the chain
//!   that holds what it draws, or a list of one for each glyph of a run
//!   whose glyphs are held differently (a page's list is empty where the
//!   slide has no controls); then one binary message per page of each
//!   layout, the slide, the layout and the page as four bytes each,
//!   little-endian, followed by a whole display list in `folio-render`'s
//!   wire format ([`folio_render::wire::encode`], every image's bytes in it);
//! - `{"type": "state", "slide": s, "step": k, "part": p, "blank": b,
//!   "pointer": [x, y] | null, "ack": n, "error": e | null}` whenever the
//!   place shown changes, and once after the first slides: the slide (from
//!   0), the step (from 1), the page of the step (from 0), whether the screen is blanked, where the pointer is on
//!   the slide, in points from its top-left corner, the number of the
//!   window's own last message the server had taken when it made the
//!   state (0 for none; see "Sequence numbers" below), and why the slide
//!   shown could not be laid out, if it could not;
//! - to a presenter view, after it says it is one, `{"type": "notes",
//!   "slides": [{"title": t | null, "notes": [{"steps": [[a, b | null],
//!   ..] | null, "paragraphs": [p, ..], "blocks": [b, ..]}, ..], "black":
//!   [[a, b | null], ..]}, ..], "sections":
//!   [{"title": t, "level": l, "first": s}, ..]}`: each slide's title and
//!   speaker notes, each with the steps it holds on (`null` for the whole
//!   slide), its paragraphs as plain text and the same text in blocks with
//!   its format ([`folio::live::NoteBlock`]), its black steps, and the deck
//!   sections, each with its heading's text, its level and its first
//!   slide; then `{"type": "clock", "elapsed": ms, "running": b}`, and
//!   again whenever the clock starts, at the first move, or a presenter
//!   view changes it: the time the presentation has taken, in
//!   milliseconds, when the message was sent, and whether the clock runs.
//! - for a deck with dynamic elements or `#animate` elements, `{"type":
//!   "views", "slide": s, "step": k, "part": p, "seq": n, "page": b,
//!   "painted": d,
//!   "elements": [..], "regions": [..], "mirror": [..], "waiting": w,
//!   "paused": b, "pausable": b, "missed": m, "cut": c, "ack": a}` whenever they change on the place shown, and
//!   once after the first state: the views' own number, counted up by the
//!   server; each element of the slide as `{"id": i, "rect": [x, y, w, h],
//!   "hidden": b, "focused": b, "states": [..]}`, its number as a string,
//!   its reserved box in points and whether it is out of sight, on the step
//!   or on another page of it; each live region the page shows as
//!   `{"id": i, "rect": [x, y, w, h], "overflow": h | null}`, whose box the
//!   painted page renders again whenever what the region reads changes
//!   (SPEC §10.6), with `overflow` the height in points of a rendering
//!   taller than the box, which the overflow check missed and the page
//!   shows clipped; the
//!   accessible mirror of the elements the step shows (SPEC §10.6), each
//!   `{"id": i, "role": r, "label": l | null, "text": t | null, "now": v |
//!   null, "min": a | null, "max": b | null, "checked": c | null,
//!   "options": [..], "states": [..], "focused": f}` with its ARIA role;
//!   how many elements wait for the start key; whether the slide is held:
//!   the presenter paused it, or nothing on it moves and something on it
//!   is paused, such as one a click paused (`Session::is_held`); whether
//!   the pause key does anything, as it does not once everything on the
//!   slide has ended (`Session::is_pausable`); how many updates of a slide
//!   shown have taken longer than a frame, or gave no rendering, since the
//!   presentation started, and how many times elements that set each other
//!   off were stopped (`Session::cut_cascades`), which the presenter view
//!   warns of as they go up (SPEC §10.5);
//!   and the number of the window's own last message the dynamic elements'
//!   session had taken when it made the views. Where `page` is true, the
//!   window shows, in place of the layout's page until the next `views`,
//!   that page painted for the elements' views, numbered `d`, with
//!   each live region's box rendered at what it reads. A binary message
//!   brings it, to every window unless the window was sent that page
//!   last (a presenter view shows it as its current step, #1458), as a slide's page is sent but with
//!   `0xFFFFFFFF` for the layout and the step for the page. The message
//!   also has `"clock": c, "animations": [{"id": i, "run": r, "elapsed":
//!   e, "places": [p | null, ..]}, ..], "now": n`: the session's time
//!   when the message was made, in microseconds; for each animation of
//!   the slide that moves (#1306), whether its timeline is `waiting`,
//!   `running` or `held` by the presenter's pause, how long it had run
//!   then, in microseconds, and where each of its drawings stands in the
//!   list the step shows (the painted page, or else the step's layout), as
//!   in the `animation` message; and the session's time when the message
//!   was sent, so that a running timeline has run `e + n − c` when it
//!   arrives. Timelines change only on events, so the message is not sent
//!   as they run: the window runs their clocks;
//! - for each slide with animations that move, once, to a window that has
//!   asked for them and as soon as they are sampled, when the deck first
//!   shows the slide or one beside it (#1306), the slide shown first,
//!   `{"type": "animation", "slide": s, "animations": [{"id": i, "from":
//!   a, "to": b, "duration": d, "start": n | null, "frames": f, "steps":
//!   [[[p | null, ..], ..], ..]}, ..]}`: each animation's number, its times in
//!   microseconds, the step whose entry moving forward starts it, for
//!   `on-step(n)`, how many frames after the first its table holds (60 a
//!   second of `duration`, 1,800 at most), and, for each step of the slide
//!   and each page of the step, where each of its drawings stands: `[k, c,
//!   x, y]`, the index of its box (a `Box` item) in the page's list, how
//!   many items after it draw it, and the box's top-left corner in points,
//!   or `null` where the page does not show it; then one binary
//!   message per frame of each drawing that differs from its final state,
//!   the slide, `0xFFFFFFFE`, the animation's index in the message, the
//!   drawing's and the frame's, four bytes each, little-endian, followed
//!   by the drawing's display list in its own box. Frame `k` of `f` is the
//!   drawing at time `a + (b − a) · k / f`, drawn as layout drew the
//!   final state, in the styles of the step that starts it where that
//!   shows it, else of the first step that shows it; a window
//!   shows, in the place of the `c` items after the box, the items of the
//!   frame nearest the time the timeline has reached, moved by the box's
//!   corner, and the items themselves where that frame is the final
//!   state or has not arrived (SPEC §10.3).
//!
//! An audience view sends `{"type": "animations"}`, without a number, when
//! it connects, to be sent the animations' tables (#1306): a presenter
//! view, which draws none, does not. A window sends `{"type": "go",
//! "slide": s, "step": k, "part": p, "seq": n}` to
//! move, to the step's last place at or before page `p` (the first page
//! where `part` is left out, its last with a number past them all), `{"type": "blank", "on": b, "seq": n}` to blank the screen or show
//! it again, and `{"type": "pointer", "at": [x, y] | null, "seq": n}` to
//! show the pointer, move it or hide it, numbering its messages upwards. A
//! presenter view sends `{"type": "presenter"}`, without a number, when it
//! connects; `{"type": "clock", "action": "pause" | "resume" | "reset",
//! "seq": n}` to pause the clock, run it again or set it to zero; and
//! `{"type": "start", "seq": n}` and `{"type": "pause", "seq": n}` for the
//! start key and the pause key (SPEC §10.5), which reach the dynamic
//! elements' session as the audience view's S and K keys do.
//! For the dynamic elements, a window sends
//! `{"type": "input", "pointer": "down" | "move" | "up" | "click", "at":
//! [x, y]}` for pointer input at a point of the slide, `{"type": "key",
//! "key": k}` for a key for the focused element, as the DOM names it
//! (`ArrowRight`, `Enter`, `a`), `{"type": "tab", "back": b}` for Tab and
//! Shift+Tab, `{"type": "blur"}` to take the focus away, `{"type":
//! "embed", "id": i, "event": e}` for what became of what the window shows
//! in an element's box (`playing`, `ended`), and the `start`
//! and `pause` messages above for the presenter's start and pause keys.
//! A window and the server ignore messages and fields they do not
//! know; the server still acknowledges such a message's `seq`.
//!
//! ## Sequence numbers
//!
//! The server owns the state of the presentation (SPEC §10.6, "Live
//! clients"): the place shown, the blank screen, the pointer, the clock
//! and the dynamic elements' session. A window only asks: it numbers every
//! message it sends but `presenter` from 1 upwards, starting again with
//! each connection, and the server takes each window's messages in order.
//! Every window hears of every change, its own too, with `ack`, the number
//! of its own last message the server had taken when it made the message:
//!
//! - A window moves at once, before the server answers. A `state` whose
//!   `ack` is below the number of the window's last `go` or `blank`
//!   answers a place that message has superseded, and the window drops it:
//!   the server's answer to the later message follows. One whose `ack` is
//!   below the window's last `pointer` gives a pointer the window has moved
//!   since, which keeps its own. The server
//!   records a window's number as it takes the message, so every `state`
//!   made after it carries it, and answers a `go`, `blank` or `pointer`
//!   that changes nothing with a `state` to that window alone.
//! - Keys a window sends after asking the focus to move (Tab, a press on an
//!   element, Escape) follow what it asked until a `views` acknowledges
//!   that message. The session sends `views` after every message it
//!   takes, even one that changes nothing.
//! - The dynamic elements' session takes the commands that come while it
//!   paints together, and paints and sends once for them, so the views of
//!   commands a later one superseded, such as each move of a drag, are
//!   never sent. A window that falls behind is sent the latest `state` and
//!   `views` alone, and never the same message twice in a row.
//!
//! The server tells every window what changed, as display lists in the
//! same wire format as the preview's, so windows on the same presentation
//! show the same slide, step and controls, whichever window a presenter
//! uses. The messages that carry the deck's content are `slide` and the
//! binary pages after it, `notes`, `views` (the mirror's labels and
//! values) with its painted page, and `animation` with its frames' binary
//! messages (the animations' drawings at each sampled time); `deck`,
//! `state` and `clock` carry places, numbers and times alone.

use std::collections::{HashMap, HashSet};
use std::net::{Ipv4Addr, SocketAddr, TcpListener as StdListener};
use std::path::PathBuf;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use folio::diag::{Files, TextFiles};
use folio::live::{LiveSlide, Outline, Position, Presentation, SlideEffects};
use folio::loader::{LoadError, Loader};
use folio::{BuildMode, Date, Diagnostic, FontCache, FormattingMode, Name, Target, World};
use folio_render::DisplayList;
use folio_syntax::DiagSpan;
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;
use tokio::sync::{broadcast, watch};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;

use self::runtime::{Command, Runtime};
use crate::Error;
use crate::engine::FontTable;
use crate::http;
use crate::server::{self, RENDER};

mod animate;
mod runtime;

/// What the layout thread is sent to end.
const STOP: usize = usize::MAX;

/// The version of the presentation's protocol.
pub const PRESENT_PROTOCOL: u32 = 4;

/// The origins whose pages the audience view may show in an element's box:
/// the players of the videos of the `media` component (SPEC §14.3). No
/// other page of the viewer shows any.
const EMBED_FRAMES: &str = "https://www.youtube-nocookie.com https://player.vimeo.com";

/// The audience view, its script and its stylesheet.
const PAGE: &str = include_str!("viewer/present.html");
const SCRIPT: &str = include_str!("viewer/present.js");
const STYLE: &str = include_str!("viewer/present.css");
/// The dynamic elements' script, loaded after `present.js`.
const RUNTIME_SCRIPT: &str = include_str!("viewer/runtime.js");

/// The presenter view, its script and its stylesheet.
const PRESENTER_PAGE: &str = include_str!("viewer/presenter.html");
const PRESENTER_SCRIPT: &str = include_str!("viewer/presenter.js");
const PRESENTER_STYLE: &str = include_str!("viewer/presenter.css");

/// The moves through a deck that both views make.
const NAV: &str = include_str!("viewer/nav.js");

/// The effects of step changes and slide transitions, which both views
/// play (#1302).
const EFFECTS: &str = include_str!("viewer/effects.js");

/// The animations the audience view draws itself (#1306).
const ANIMATE: &str = include_str!("viewer/animate.js");

/// What to present, and how.
#[derive(Debug, Clone)]
pub struct PresentOptions {
    root: PathBuf,
    variant: Option<String>,
    port: u16,
    system_fonts: bool,
    today: Option<Date>,
    entry: Option<folio::ProjectPath>,
}

impl PresentOptions {
    /// Presents the project in `root`, the directory that holds
    /// `folio.toml`, on any free port, with the fonts installed on the
    /// system.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            variant: None,
            port: 0,
            system_fonts: true,
            today: None,
            entry: None,
        }
    }

    /// The variant to present; by default the first the manifest builds
    /// for the live target, else the first it builds for PDF, else the
    /// first it declares.
    pub fn variant(mut self, variant: impl Into<String>) -> Self {
        self.variant = Some(variant.into());
        self
    }

    /// The port on `127.0.0.1`; 0, the default, for any free one.
    pub fn port(mut self, port: u16) -> Self {
        self.port = port;
        self
    }

    /// Whether to read the fonts installed on the system (by default, yes).
    pub fn system_fonts(mut self, read: bool) -> Self {
        self.system_fonts = read;
        self
    }

    /// The date that scripts see as `today`, in place of the manifest's.
    pub fn today(mut self, today: Option<Date>) -> Self {
        self.today = today;
        self
    }

    /// The content file to present, in place of `project.entry`.
    pub fn entry(mut self, entry: Option<folio::ProjectPath>) -> Self {
        self.entry = entry;
        self
    }
}

/// Why a presentation did not start: the problems found, with the files
/// they point into.
pub struct StartError {
    /// The files the diagnostics point into.
    pub files: Arc<dyn Files + Send + Sync>,
    /// The problems: errors, and the warnings found with them.
    pub diagnostics: Vec<Diagnostic>,
}

impl std::fmt::Debug for StartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StartError")
            .field("diagnostics", &self.diagnostics)
            .finish_non_exhaustive()
    }
}

impl StartError {
    /// A problem that points at no file.
    fn message(message: impl Into<String>) -> Self {
        Self {
            files: Arc::new(TextFiles::new()),
            diagnostics: vec![Diagnostic::error(DiagSpan::detached(), message.into())],
        }
    }
}

impl From<Error> for StartError {
    fn from(error: Error) -> Self {
        Self::message(error.0)
    }
}

/// A running presentation: the server and the thread that lays slides out.
pub struct Presenter {
    addr: SocketAddr,
    token: Arc<str>,
    variant: Option<Name>,
    slides: usize,
    diagnostics: Vec<Diagnostic>,
    files: Arc<dyn Files + Send + Sync>,
    stop: Option<watch::Sender<bool>>,
    /// Slides to lay out, which [`STOP`] ends.
    prepare: mpsc::Sender<usize>,
    server: Option<JoinHandle<()>>,
    layout: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for Presenter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Presenter")
            .field("addr", &self.addr)
            .field("variant", &self.variant)
            .field("slides", &self.slides)
            .finish_non_exhaustive()
    }
}

/// What the server shares with every connection and the layout thread.
struct Shared {
    token: Arc<str>,
    port: u16,
    /// How many steps each slide has.
    steps: Vec<u32>,
    variant: Option<Name>,
    /// The slides' titles and speaker notes and the deck's sections, for
    /// presenter views.
    outline: Outline,
    fonts: Arc<FontTable>,
    state: Mutex<State>,
    /// What changed, for every window.
    notes: broadcast::Sender<Note>,
    /// Slides to lay out, for the layout thread.
    prepare: Mutex<mpsc::Sender<usize>>,
    stop: watch::Receiver<bool>,
    /// The dynamic elements' session, for a deck that has any.
    runtime: Option<Runtime>,
}

/// What every window shows, and the slides laid out.
struct State {
    at: Position,
    blank: bool,
    pointer: Option<[f32; 2]>,
    /// The number of each open window's last message, by window: what a
    /// `state` message acknowledges to it.
    acks: HashMap<u64, u64>,
    /// The slides laid out, encoded, by index.
    laid: HashMap<usize, Arc<Encoded>>,
    /// Why each slide that could not be laid out the last time it was
    /// asked for could not be.
    failed: HashMap<usize, String>,
    /// The time the presentation has taken, which presenter views show.
    clock: Clock,
}

impl State {
    /// The place of the deck that `at` gives, where its slide is laid out.
    fn settled(&self, at: Position) -> Position {
        match self.laid.get(&at.slide) {
            Some(encoded) => encoded.live.settled(at.step, at.part),
            None => at,
        }
    }
}

/// The time a presentation has taken: it starts with the first move, or
/// when a presenter view starts it, and a presenter view can pause it and
/// set it back to zero.
#[derive(Debug, Clone, Copy)]
struct Clock {
    /// The time counted up to the last pause or reset.
    counted: Duration,
    /// Since when it has run, or `None` while it is paused.
    since: Option<Instant>,
    /// Whether it has run, so that the first move starts it and no later
    /// one runs it again once paused.
    started: bool,
}

impl Clock {
    /// A clock at zero, not started.
    fn new() -> Self {
        Self {
            counted: Duration::ZERO,
            since: None,
            started: false,
        }
    }

    /// Starts it at `now` unless it has run before. Returns whether it
    /// started.
    fn start(&mut self, now: Instant) -> bool {
        if self.started {
            return false;
        }
        self.set_running(true, now);
        true
    }

    /// The time counted at `now`.
    fn elapsed(&self, now: Instant) -> Duration {
        self.counted + self.since.map_or(Duration::ZERO, |since| now - since)
    }

    /// Pauses it at `now`, or runs it again.
    fn set_running(&mut self, run: bool, now: Instant) {
        match (run, self.since) {
            (true, None) => {
                self.since = Some(now);
                self.started = true;
            }
            (false, Some(_)) => {
                self.counted = self.elapsed(now);
                self.since = None;
            }
            _ => {}
        }
    }

    /// Sets it back to zero at `now`, running or paused as it was.
    fn reset(&mut self, now: Instant) {
        self.counted = Duration::ZERO;
        if self.since.is_some() {
            self.since = Some(now);
        }
    }
}

/// A slide's step layouts, ready to send.
struct Encoded {
    slide: usize,
    /// The slide, with the layout of each step and its places.
    live: Arc<LiveSlide>,
    /// The effects of its step changes and its transition (#1302).
    effects: SlideEffects,
    /// The display lists of each layout's pages.
    lists: Vec<Vec<Arc<DisplayList>>>,
    /// The display lists of the pages that hold more than they show, with
    /// what a state may show (`Page::whole`): their figures are served too.
    whole: Vec<DisplayList>,
    /// The binary message of each page of each layout, in order.
    messages: Vec<Arc<[u8]>>,
}

/// A change every window hears of.
#[derive(Debug, Clone, Copy)]
enum Note {
    /// The place shown, the blank screen, the pointer or a slide that
    /// could not be laid out.
    State,
    /// A slide was laid out.
    Laid(usize),
    /// The dynamic elements of the slide shown changed.
    Views,
    /// The presentation's clock was paused, run again or reset.
    Clock,
    /// A window's message changed nothing: that window alone is sent the
    /// state, which acknowledges it.
    Ack(u64),
    /// A window's message for the dynamic elements changed nothing: that
    /// window alone is sent the views, which acknowledge it.
    ViewsFor(u64),
    /// The animations of another slide were sampled (#1306).
    Animation,
}

/// The number of the next window.
static WINDOWS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

impl Presenter {
    /// Loads the project, checks the presented build, lays out its first
    /// slides and starts the server. Fails with the problems found when the
    /// project cannot be read, the variant is not declared, the build has
    /// errors, or it has no slides.
    pub fn start(options: PresentOptions) -> Result<Self, StartError> {
        let builder = World::builder()
            .long_lived(true)
            .mode(BuildMode::Watch)
            .entry(options.entry.clone());
        let mut loader =
            Loader::new(&options.root).map_err(|e| StartError::message(e.to_string()))?;
        let mut world = match loader.world(builder) {
            Ok(world) => world,
            Err(LoadError::Project(errors)) => {
                return Err(StartError {
                    files: Arc::new(errors.files),
                    diagnostics: errors.diagnostics,
                });
            }
            Err(e) => return Err(StartError::message(e.to_string())),
        };
        let mut warnings = Vec::new();
        if let Err(e) = loader.load(&mut world, &mut warnings) {
            return Err(StartError::message(e.to_string()));
        }
        let cache = FontCache::default_dir().map(FontCache::new);
        if let Err(e) = world.load_fonts(&options.root, cache.as_ref()) {
            return Err(StartError::message(format!(
                "cannot read the project's fonts: {e}"
            )));
        }
        if options.system_fonts {
            world.set_system_fonts(folio::system_fonts());
        }
        world.set_today(options.today);
        let variant = presented(&world, options.variant.as_deref())?;

        let files: Arc<dyn Files + Send + Sync> = Arc::new(world.snapshot());
        let failed = |diagnostics: Vec<Diagnostic>| StartError {
            files: files.clone(),
            diagnostics,
        };
        // The live build where the variant is built for the live target;
        // else the build of the first target it is built for, whose
        // diagnostics are those of the same document.
        let declared: Vec<Target> = world
            .builds()
            .into_iter()
            .filter(|(v, _)| *v == variant)
            .map(|(_, target)| target)
            .collect();
        let target = [Target::Live, Target::Pdf]
            .into_iter()
            .find(|t| declared.contains(t))
            .or_else(|| declared.first().copied())
            .unwrap_or(Target::Live);
        let checked = folio::check(&world, target, variant.as_ref())
            .map_err(|_| StartError::message("the check was cancelled"))?;
        let mut diagnostics = warnings;
        diagnostics.extend(checked.diagnostics.iter().cloned());
        // What the windows are sent is checked for leaks where the
        // project's builds are (SPEC §6.4, #138): the check of a world in
        // watch mode leaves it out, as it does for every edit.
        if folio::checks_leaks_by_default(&world) {
            let leaks = folio::check_leaks(&world, Target::Live, variant.as_ref(), None)
                .map_err(|_| StartError::message("the leak check was cancelled"))?;
            diagnostics.extend(leaks.iter().cloned());
        }
        if world.manifest().formatting.mode.v == FormattingMode::Strict {
            crate::engine::refuse_missing_images(&mut diagnostics);
        }
        if diagnostics.iter().any(Diagnostic::is_error) {
            return Err(failed(diagnostics));
        }
        let fail = |e: folio::Failed| {
            failed(vec![match e {
                folio::Failed::Internal(diagnostic) => diagnostic,
                folio::Failed::Cancelled => {
                    Diagnostic::error(DiagSpan::detached(), "the layout was cancelled")
                }
            }])
        };
        let Some(mut presentation) = Presentation::new(&world, variant.as_ref()).map_err(fail)?
        else {
            let mut diagnostics = diagnostics;
            diagnostics.push(Diagnostic::error(
                DiagSpan::detached(),
                "there is nothing to present: no `#slide` stands in the document",
            ));
            return Err(failed(diagnostics));
        };
        let steps: Vec<u32> = presentation
            .slides()
            .slides
            .iter()
            .map(|slide| slide.steps.max(1))
            .collect();
        // Only the first slide must be laid out to start; the second is
        // tried again as any slide is.
        presentation.prepare_one(&world, 0).map_err(fail)?;
        let mut failed = HashMap::new();
        if let Err(failures) = presentation.prepare(&world, 0) {
            failed.extend(failures.iter().map(|(i, e)| (*i, reason(e))));
        }
        let fonts = Arc::new(FontTable::new(
            &folio::fonts(&world).map_err(fail)?,
            folio::svg_fonts(&world, Target::Live, variant.as_ref()).map_err(fail)?,
        ));
        // A first slide whose first page draws nothing starts on a later one.
        let first = presentation.settled(Position::START);
        let laid = encode_laid(&presentation, &HashMap::new());
        let outline = presentation.outline(&world).map_err(fail)?;

        let listener = StdListener::bind((Ipv4Addr::LOCALHOST, options.port)).map_err(|e| {
            StartError::message(format!("cannot listen on 127.0.0.1:{}: {e}", options.port))
        })?;
        let addr = listener
            .local_addr()
            .and_then(|addr| listener.set_nonblocking(true).map(|()| addr))
            .map_err(|e| StartError::message(format!("cannot listen: {e}")))?;
        let token: Arc<str> = http::token()
            .map_err(|e| StartError::message(format!("cannot draw a session token: {e}")))?
            .into();
        let (stop_tx, stop) = watch::channel(false);
        let (notes, _) = broadcast::channel(64);
        let runtime = Runtime::start(&world, variant.as_ref(), notes.clone());
        let (prepare_tx, prepare_rx) = mpsc::channel();
        let shared = Arc::new(Shared {
            token: token.clone(),
            port: addr.port(),
            steps,
            variant: variant.clone(),
            outline,
            fonts,
            state: Mutex::new(State {
                at: first,
                blank: false,
                pointer: None,
                acks: HashMap::new(),
                laid,
                failed,
                clock: Clock::new(),
            }),
            notes,
            prepare: Mutex::new(prepare_tx.clone()),
            stop,
            runtime,
        });
        let slides = shared.steps.len();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_io()
            .enable_time()
            .build()
            .map_err(|e| StartError::message(format!("cannot start the server: {e}")))?;
        // The layout thread ends at `STOP`, which `shut_down` sends.
        let layout = {
            let shared = shared.clone();
            thread::Builder::new()
                .name("folio-present-layout".into())
                .spawn(move || lay_out(world, presentation, prepare_rx, &shared))
                .map_err(|e| StartError::message(format!("cannot start the layout: {e}")))?
        };
        let server = {
            let shared = shared.clone();
            thread::Builder::new()
                .name("folio-present-server".into())
                .spawn(move || {
                    let stop = shared.stop.clone();
                    runtime.block_on(server::serve(listener, stop, |stream| {
                        connection(stream, shared.clone())
                    }));
                })
                .map_err(|e| {
                    let _ = prepare_tx.send(STOP);
                    StartError::message(format!("cannot start the server: {e}"))
                })?
        };
        Ok(Self {
            addr,
            token,
            variant,
            slides,
            diagnostics,
            files,
            stop: Some(stop_tx),
            prepare: prepare_tx,
            server: Some(server),
            layout: Some(layout),
        })
    }

    /// The address the server listens on.
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// The session token.
    pub fn token(&self) -> &str {
        &self.token
    }

    /// The audience view's address, with the token.
    pub fn url(&self) -> String {
        format!("http://{}/?token={}", self.addr, self.token)
    }

    /// The presenter view's address, with the token.
    pub fn presenter_url(&self) -> String {
        format!("http://{}/presenter?token={}", self.addr, self.token)
    }

    /// The variant presented, or `None` for a project without variants.
    pub fn variant(&self) -> Option<&Name> {
        self.variant.as_ref()
    }

    /// How many slides the deck has.
    pub fn slides(&self) -> usize {
        self.slides
    }

    /// The warnings the check of the presented build found.
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }

    /// The files the diagnostics point into.
    pub fn files(&self) -> &Arc<dyn Files + Send + Sync> {
        &self.files
    }

    /// Serves until the server stops, which it does only when stopped.
    pub fn wait(mut self) -> Result<(), Error> {
        if let Some(server) = self.server.take() {
            server
                .join()
                .map_err(|_| Error("the presentation server failed".into()))?;
        }
        Ok(())
    }

    /// Stops the server and the layout thread.
    pub fn stop(mut self) {
        self.shut_down();
    }

    fn shut_down(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(true);
        }
        if let Some(server) = self.server.take() {
            let _ = server.join();
        }
        // The layout thread ends once it has laid out what it was asked.
        if let Some(layout) = self.layout.take() {
            let _ = self.prepare.send(STOP);
            let _ = layout.join();
        }
    }
}

impl Drop for Presenter {
    fn drop(&mut self) {
        self.shut_down();
    }
}

/// The variant to present: the one asked for, which the manifest must
/// declare; else the first the manifest builds for the live target, else
/// the first it builds for PDF, else the first it declares.
fn presented(world: &World, asked: Option<&str>) -> Result<Option<Name>, StartError> {
    let builds = world.builds();
    if let Some(asked) = asked {
        let Some((variant, _)) = builds
            .iter()
            .find(|(variant, _)| variant.as_ref().is_some_and(|v| v.as_str() == asked))
        else {
            return Err(StartError::message(format!(
                "the manifest declares no variant `{asked}`"
            )));
        };
        return Ok(variant.clone());
    }
    let first = |target: Target| {
        builds
            .iter()
            .find(|(_, t)| *t == target)
            .map(|(variant, _)| variant.clone())
    };
    Ok(first(Target::Live)
        .or_else(|| first(Target::Pdf))
        .or_else(|| builds.first().map(|(variant, _)| variant.clone()))
        .flatten())
}

/// The slides a presentation has laid out, encoded, reusing those of
/// `before`.
fn encode_laid(
    presentation: &Presentation,
    before: &HashMap<usize, Arc<Encoded>>,
) -> HashMap<usize, Arc<Encoded>> {
    (0..presentation.slides().slides.len())
        .filter_map(|i| {
            if let Some(kept) = before.get(&i) {
                return presentation.slide(i).map(|_| (i, kept.clone()));
            }
            let slide = presentation.slide(i)?;
            let mut messages = Vec::new();
            let mut lists = Vec::new();
            let pages = slide.layouts.iter().flat_map(|layout| &layout.pages);
            let whole = pages.filter_map(|page| page.whole.as_ref());
            let whole = whole.map(DisplayList::from_fragment).collect();
            for (l, layout) in slide.layouts.iter().enumerate() {
                for (p, list) in layout.lists.iter().enumerate() {
                    let mut message = Vec::new();
                    for n in [i, l, p] {
                        message
                            .extend_from_slice(&u32::try_from(n).unwrap_or(u32::MAX).to_le_bytes());
                    }
                    message.extend_from_slice(&folio_render::wire::encode(list));
                    messages.push(Arc::from(message));
                }
                lists.push(layout.lists.clone());
            }
            Some((
                i,
                Arc::new(Encoded {
                    slide: i,
                    live: slide.clone(),
                    effects: SlideEffects::of(slide),
                    lists,
                    whole,
                    messages,
                }),
            ))
        })
        .collect()
}

/// The layout thread: lays out the slides around each slide asked for,
/// and tells the windows of those it laid out, until the server goes.
fn lay_out(
    world: World,
    mut presentation: Presentation,
    asked: mpsc::Receiver<usize>,
    shared: &Shared,
) {
    while let Ok(mut slide) = asked.recv() {
        // Only the last of the slides asked for meanwhile matters.
        while let Ok(later) = asked.try_recv() {
            slide = later;
            if slide == STOP {
                break;
            }
        }
        if slide == STOP {
            return;
        }
        // A slide that fails is tried again with the next move to it, and
        // the windows show why while it is shown.
        let result = presentation.prepare(&world, slide);
        let new: Vec<usize> = {
            let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
            let before = state.failed.len();
            for i in [Some(slide), slide.checked_sub(1), Some(slide + 1)]
                .into_iter()
                .flatten()
            {
                if presentation.slide(i).is_some() {
                    state.failed.remove(&i);
                }
            }
            if let Err(failures) = &result {
                state
                    .failed
                    .extend(failures.iter().map(|(i, e)| (*i, reason(e))));
            }
            if result.is_err() || state.failed.len() != before {
                let _ = shared.notes.send(Note::State);
            }
            let laid = encode_laid(&presentation, &state.laid);
            let new = laid
                .keys()
                .filter(|i| !state.laid.contains_key(i))
                .copied()
                .collect();
            state.laid = laid;
            // A place asked for before its slide was laid out is brought to
            // where the slide stops, as every window brings it.
            let at = state.settled(state.at);
            if at != state.at {
                state.at = at;
                let _ = shared.notes.send(Note::State);
            }
            new
        };
        for i in new {
            let _ = shared.notes.send(Note::Laid(i));
        }
    }
}

/// Why a slide could not be laid out, for the windows to show.
fn reason(failed: &folio::Failed) -> String {
    match failed {
        folio::Failed::Internal(diagnostic) => diagnostic.message.to_string(),
        folio::Failed::Cancelled => "the layout was cancelled".to_owned(),
    }
}

/// Serves one connection: one request, or a websocket.
async fn connection(mut stream: TcpStream, shared: Arc<Shared>) {
    // A presentation is reached at its local addresses only: no editor
    // forwards it through another (D-397-1).
    let externals = http::Externals::default();
    let Some(request) = server::request(&mut stream, shared.port, &shared.token, &externals).await
    else {
        return;
    };
    let response = match request.path.as_str() {
        "/ws" => {
            if let Some(ws) = server::upgrade(stream, &request, shared.port, &externals).await {
                window(ws, shared).await;
            }
            return;
        }
        "/" => server::html(PAGE, &shared.token, EMBED_FRAMES),
        "/render.js" => server::script(RENDER),
        "/present.js" => server::script(SCRIPT),
        "/runtime.js" => server::script(RUNTIME_SCRIPT),
        "/present.css" => {
            http::response("200 OK", "text/css; charset=utf-8", &[], STYLE.as_bytes())
        }
        "/presenter" => server::html(PRESENTER_PAGE, &shared.token, ""),
        "/nav.js" => server::script(NAV),
        "/effects.js" => server::script(EFFECTS),
        "/animate.js" => server::script(ANIMATE),
        "/presenter.js" => server::script(PRESENTER_SCRIPT),
        "/presenter.css" => http::response(
            "200 OK",
            "text/css; charset=utf-8",
            &[],
            PRESENTER_STYLE.as_bytes(),
        ),
        path => {
            if let Some(n) = path.strip_prefix("/font/") {
                server::font(&shared.fonts, n)
            } else if let Some(n) = path.strip_prefix("/glyphs/") {
                server::glyphs(shared.fonts.clone(), n, &request).await
            } else if let Some(hash) = path
                .strip_prefix("/figure/")
                .and_then(|rest| rest.strip_suffix(".svg"))
            {
                figure(&shared, hash).await
            } else {
                http::error("404 Not Found")
            }
        }
    };
    let _ = stream.write_all(&response).await;
    let _ = stream.shutdown().await;
}

/// A figure of the slides laid out, as SVG.
async fn figure(shared: &Shared, hash: &str) -> Vec<u8> {
    let Some(hash) = folio_render::figure_hash(hash) else {
        return http::error("404 Not Found");
    };
    let found = {
        let state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
        state.laid.values().find_map(|encoded| {
            let lists = encoded.lists.iter().flatten().map(|list| &**list);
            let mut lists = lists.chain(&encoded.whole);
            lists.find_map(|list| list.figure(hash).cloned())
        })
    };
    let Some(image) = found else {
        return http::error("404 Not Found");
    };
    match server::convert_figure(image, shared.fonts.clone()).await {
        Some(svg) => server::figure_response(&svg),
        None => http::error("500 Internal Server Error"),
    }
}

/// A message a window sends.
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum FromWindow {
    Go {
        slide: usize,
        step: u32,
        #[serde(default)]
        part: usize,
        #[serde(default)]
        seq: u64,
    },
    Blank {
        on: bool,
        #[serde(default)]
        seq: u64,
    },
    Pointer {
        at: Option<[f32; 2]>,
        #[serde(default)]
        seq: u64,
    },
    /// Pointer input on the dynamic elements: `down`, `move`, `up` or
    /// `click` at a point of the slide.
    Input {
        pointer: String,
        at: [f32; 2],
        #[serde(default)]
        seq: u64,
    },
    /// A key for the focused dynamic element.
    Key {
        key: String,
        #[serde(default)]
        seq: u64,
    },
    /// Tab, or Shift+Tab, through the dynamic elements.
    Tab {
        #[serde(default)]
        back: bool,
        #[serde(default)]
        seq: u64,
    },
    /// Escape: the focus leaves the dynamic elements.
    Blur {
        #[serde(default)]
        seq: u64,
    },
    /// What became of an element's embed, in a word of its kind.
    Embed {
        id: String,
        event: String,
        #[serde(default)]
        seq: u64,
    },
    /// The window is a presenter view, which is sent the notes and the
    /// clock.
    Presenter,
    /// The window draws the animations itself, and is sent their tables
    /// (#1306).
    Animations,
    /// Pause the presentation's clock, run it again or set it to zero.
    Clock {
        action: ClockAction,
        #[serde(default)]
        seq: u64,
    },
    /// The presenter view's start button: the start key (SPEC §10.5).
    Start {
        #[serde(default)]
        seq: u64,
    },
    /// The presenter view's pause button: the pause key (SPEC §10.5).
    Pause {
        #[serde(default)]
        seq: u64,
    },
    #[serde(other)]
    Other,
}

impl FromWindow {
    /// The number the window gave the message, for a message that has one.
    fn seq(&self) -> Option<u64> {
        match *self {
            FromWindow::Go { seq, .. }
            | FromWindow::Blank { seq, .. }
            | FromWindow::Pointer { seq, .. }
            | FromWindow::Clock { seq, .. }
            | FromWindow::Start { seq }
            | FromWindow::Pause { seq }
            | FromWindow::Input { seq, .. }
            | FromWindow::Key { seq, .. }
            | FromWindow::Tab { seq, .. }
            | FromWindow::Blur { seq }
            | FromWindow::Embed { seq, .. } => Some(seq),
            FromWindow::Presenter | FromWindow::Animations | FromWindow::Other => None,
        }
    }
}

/// What a presenter view does to the presentation's clock.
#[derive(Debug, Clone, Copy, Eq, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum ClockAction {
    Pause,
    Resume,
    Reset,
}

/// The first message to a window.
#[derive(Serialize)]
struct DeckMessage<'a> {
    r#type: &'static str,
    protocol: u32,
    variant: Option<&'a str>,
    steps: &'a [u32],
    window: u64,
}

/// The message before a slide's display lists.
#[derive(Serialize)]
struct SlideMessage<'a> {
    r#type: &'static str,
    slide: usize,
    steps: &'a [usize],
    pages: Vec<usize>,
    places: &'a [(u32, usize)],
    effects: &'a SlideEffects,
}

/// The slides' titles and speaker notes and the deck's sections, for a
/// presenter view.
#[derive(Serialize)]
struct NotesMessage<'a> {
    r#type: &'static str,
    slides: Vec<NotesSlide<'a>>,
    sections: Vec<NotesSection<'a>>,
}

#[derive(Serialize)]
struct NotesSlide<'a> {
    title: Option<&'a str>,
    notes: Vec<StagedNote<'a>>,
    black: &'a [(u32, Option<u32>)],
}

/// A speaker note: the steps it holds on, as ranges, or `null` for the
/// whole slide, its paragraphs as plain text and its blocks.
#[derive(Serialize)]
struct StagedNote<'a> {
    steps: Option<&'a [(u32, Option<u32>)]>,
    paragraphs: &'a [String],
    blocks: Vec<folio::live::NoteBlock>,
}

#[derive(Serialize)]
struct NotesSection<'a> {
    title: &'a str,
    level: i64,
    first: usize,
}

/// The presentation's clock, for a presenter view: the time it has
/// counted, in milliseconds, when the message was sent, and whether it is
/// running.
#[derive(Serialize)]
struct ClockMessage {
    r#type: &'static str,
    elapsed: u64,
    running: bool,
}

/// The place shown.
#[derive(Serialize)]
struct StateMessage {
    r#type: &'static str,
    slide: usize,
    step: u32,
    part: usize,
    blank: bool,
    pointer: Option<[f32; 2]>,
    /// The number of the receiving window's last message the server had
    /// taken when it made the state.
    ack: u64,
    error: Option<String>,
}

/// Serves a window until it goes or the server stops, then forgets it.
async fn window(ws: WebSocketStream<TcpStream>, shared: Arc<Shared>) {
    // The windows count from 1, so that 0 is none.
    let me = WINDOWS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    serve_window(ws, shared.clone(), me).await;
    shared
        .state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .acks
        .remove(&me);
    if let Some(runtime) = &shared.runtime {
        runtime.send(me, 0, Command::Forget);
    }
}

/// Serves window `me`.
async fn serve_window(mut ws: WebSocketStream<TcpStream>, shared: Arc<Shared>, me: u64) {
    let mut notes = shared.notes.subscribe();
    let mut stop = shared.stop.clone();
    let mut sent: HashSet<usize> = HashSet::new();
    // The slides whose animations' tables the window has, once it asks
    // for them (#1306).
    let mut tables: Option<HashSet<usize>> = None;
    // Whether the window is a presenter view, which hears of the clock.
    let mut presenter = false;
    // The last `state` and `views` messages sent: a change heard of again,
    // or overtaken by a later one before the window was told of it, is not
    // sent again.
    let mut said = Said::default();
    let deck = DeckMessage {
        r#type: "deck",
        protocol: PRESENT_PROTOCOL,
        variant: shared.variant.as_ref().map(Name::as_str),
        steps: &shared.steps,
        window: me,
    };
    let Ok(text) = serde_json::to_string(&deck) else {
        return;
    };
    if ws.send(Message::text(text)).await.is_err() {
        return;
    }
    // The slides laid out, the one shown first.
    let (at, mut laid): (usize, Vec<Arc<Encoded>>) = {
        let state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
        (state.at.slide, state.laid.values().cloned().collect())
    };
    laid.sort_by_key(|encoded| (encoded.slide != at, encoded.slide));
    for encoded in laid {
        if send_slide(&mut ws, &encoded).await.is_err() {
            return;
        }
        sent.insert(encoded.slide);
    }
    if send_state(&mut ws, &shared, me, &mut said).await.is_err() {
        return;
    }
    if send_views(&mut ws, &shared, me, &mut said).await.is_err() {
        return;
    }
    loop {
        tokio::select! {
            note = notes.recv() => {
                let result = match note {
                    Ok(Note::State) => send_state(&mut ws, &shared, me, &mut said).await,
                    Ok(Note::Laid(i)) if !sent.contains(&i) => {
                        let encoded = {
                            let state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
                            state.laid.get(&i).cloned()
                        };
                        match encoded {
                            Some(encoded) => {
                                sent.insert(i);
                                send_slide(&mut ws, &encoded).await
                            }
                            None => Ok(()),
                        }
                    }
                    Ok(Note::Laid(_)) => Ok(()),
                    Ok(Note::Views) => send_views(&mut ws, &shared, me, &mut said).await,
                    Ok(Note::Clock) if presenter => send_clock(&mut ws, &shared).await,
                    Ok(Note::Clock) => Ok(()),
                    Ok(Note::Ack(window)) if window == me => {
                        send_state(&mut ws, &shared, me, &mut said).await
                    }
                    Ok(Note::Ack(_)) => Ok(()),
                    Ok(Note::ViewsFor(window)) if window == me => {
                        send_views(&mut ws, &shared, me, &mut said).await
                    }
                    Ok(Note::ViewsFor(_)) => Ok(()),
                    Ok(Note::Animation) => match &mut tables {
                        Some(sent) => send_tables(&mut ws, &shared, sent).await,
                        None => Ok(()),
                    },
                    // A window that fell behind is sent what it lacks and
                    // where the deck is.
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        let missing: Vec<Arc<Encoded>> = {
                            let state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
                            state
                                .laid
                                .values()
                                .filter(|encoded| !sent.contains(&encoded.slide))
                                .cloned()
                                .collect()
                        };
                        let mut result = Ok(());
                        for encoded in missing {
                            sent.insert(encoded.slide);
                            result = send_slide(&mut ws, &encoded).await;
                            if result.is_err() {
                                break;
                            }
                        }
                        if result.is_ok()
                            && let Some(sent) = &mut tables
                        {
                            result = send_tables(&mut ws, &shared, sent).await;
                        }
                        match result {
                            Ok(()) => match send_state(&mut ws, &shared, me, &mut said).await {
                                Ok(()) if presenter => match send_clock(&mut ws, &shared).await {
                                    Ok(()) => send_views(&mut ws, &shared, me, &mut said).await,
                                    Err(e) => Err(e),
                                },
                                Ok(()) => send_views(&mut ws, &shared, me, &mut said).await,
                                Err(e) => Err(e),
                            },
                            Err(e) => Err(e),
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => return,
                };
                if result.is_err() {
                    return;
                }
            }
            message = ws.next() => {
                let Some(Ok(message)) = message else { return };
                if let Message::Text(text) = message
                    && let Some(message) = parsed(&shared, me, &text)
                {
                    if matches!(message, FromWindow::Presenter) {
                        presenter = true;
                        if send_notes(&mut ws, &shared).await.is_err()
                            || send_clock(&mut ws, &shared).await.is_err()
                        {
                            return;
                        }
                    } else if matches!(message, FromWindow::Animations) {
                        let sent = tables.get_or_insert_with(HashSet::new);
                        if send_tables(&mut ws, &shared, sent).await.is_err() {
                            return;
                        }
                    } else {
                        received(&shared, me, message);
                    }
                }
            }
            _ = stop.changed() => {
                let _ = ws.close(None).await;
                return;
            }
        }
    }
}

/// Takes a window's message: hands what it asks of the dynamic elements
/// to their runtime, moves the deck, blanks it or moves the pointer, and
/// tells every window.
fn received(shared: &Shared, from: u64, message: FromWindow) {
    let moved_to = {
        let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
        // The window's number for its message is kept even when the message
        // changes nothing, so that the window takes the next state sent.
        let Some(seq) = message.seq() else {
            return;
        };
        let ack = state.acks.entry(from).or_insert(0);
        *ack = (*ack).max(seq);
        // The elements' session takes commands in the order the state
        // records them; a message for the elements that asks nothing it
        // reads is still acknowledged in its views.
        if let Some(runtime) = &shared.runtime {
            if let Some(command) = runtime_command(&message) {
                runtime.send(from, seq, command);
            } else if matches!(message, FromWindow::Input { .. } | FromWindow::Key { .. }) {
                runtime.send(from, seq, Command::Taken);
            }
        }
        // A move that changes nothing is still acknowledged to its window,
        // which drops every state until one does; the others were sent
        // the same state already and are not sent it again.
        let unchanged = || {
            let _ = shared.notes.send(Note::Ack(from));
        };
        match message {
            FromWindow::Go {
                slide, step, part, ..
            } => {
                let at = clamp(&shared.steps, Position { slide, step, part });
                let at = state.settled(at);
                if at == state.at {
                    return unchanged();
                }
                let moved = at.slide != state.at.slide;
                state.at = at;
                if let Some(runtime) = &shared.runtime {
                    runtime.send(from, seq, Command::Go(at));
                }
                // The first move starts the clock.
                if state.clock.start(Instant::now()) {
                    let _ = shared.notes.send(Note::Clock);
                }
                // The pointer stays where it is on the same slide only.
                if moved {
                    state.pointer = None;
                }
                // A slide not laid out, as one that failed, is asked for
                // again, and shows no reason until it fails again.
                let ask = moved || !state.laid.contains_key(&at.slide);
                if ask {
                    state.failed.remove(&at.slide);
                }
                ask.then_some(at.slide)
            }
            FromWindow::Blank { on, .. } => {
                if state.blank == on {
                    return unchanged();
                }
                state.blank = on;
                None
            }
            FromWindow::Pointer { at, .. } => {
                let at = at.filter(|[x, y]| x.is_finite() && y.is_finite());
                if state.pointer == at {
                    return unchanged();
                }
                state.pointer = at;
                None
            }
            FromWindow::Clock { action, .. } => {
                let now = Instant::now();
                match action {
                    ClockAction::Pause => state.clock.set_running(false, now),
                    ClockAction::Resume => state.clock.set_running(true, now),
                    ClockAction::Reset => state.clock.reset(now),
                }
                let _ = shared.notes.send(Note::Clock);
                return;
            }
            // The runtime's session took these above.
            FromWindow::Start { .. }
            | FromWindow::Pause { .. }
            | FromWindow::Input { .. }
            | FromWindow::Key { .. }
            | FromWindow::Tab { .. }
            | FromWindow::Blur { .. }
            | FromWindow::Embed { .. } => return,
            _ => return,
        }
    };
    // Every window hears of it, the one that made it too: a window drops a
    // state its own later change has overtaken by its `ack`.
    let _ = shared.notes.send(Note::State);
    if let Some(slide) = moved_to {
        let _ = shared
            .prepare
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .send(slide);
    }
}

/// A window's message, read; a message the server does not know, or cannot
/// read, is acknowledged by its number alone, if it has one, so that the
/// window does not wait for an answer to it.
fn parsed(shared: &Shared, from: u64, text: &str) -> Option<FromWindow> {
    match serde_json::from_str::<FromWindow>(text) {
        Ok(FromWindow::Other) | Err(_) => {
            #[derive(Deserialize)]
            struct Numbered {
                #[serde(default)]
                r#type: String,
                seq: u64,
            }
            if let Ok(Numbered { r#type, seq }) = serde_json::from_str(text) {
                let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
                let ack = state.acks.entry(from).or_insert(0);
                *ack = (*ack).max(seq);
                let _ = shared.notes.send(Note::Ack(from));
                // One for the elements is acknowledged in their views too.
                if let Some(runtime) = &shared.runtime
                    && ["input", "key", "tab", "blur", "start", "pause", "embed"]
                        .contains(&r#type.as_str())
                {
                    runtime.send(from, seq, Command::Taken);
                }
            }
            None
        }
        Ok(message) => Some(message),
    }
}

/// What a window's message asks of the dynamic elements, if it asks
/// anything of them.
fn runtime_command(message: &FromWindow) -> Option<Command> {
    Some(match message {
        FromWindow::Input { pointer, at, .. } if at.iter().all(|v| v.is_finite()) => {
            Command::Pointer(folio_runtime::pointer_named(pointer)?, *at)
        }
        FromWindow::Key { key, .. } => Command::Key(folio_runtime::key_named(key)?),
        FromWindow::Tab { back, .. } => Command::Tab(*back),
        FromWindow::Blur { .. } => Command::Blur,
        FromWindow::Embed { id, event, .. } => {
            Command::Embed(folio_runtime::ElementId(id.parse().ok()?), event.into())
        }
        FromWindow::Start { .. } => Command::Start,
        FromWindow::Pause { .. } => Command::Pause,
        _ => return None,
    })
}

/// A position within a deck of slides with these numbers of steps.
fn clamp(steps: &[u32], at: Position) -> Position {
    let slide = at.slide.min(steps.len().saturating_sub(1));
    let count = steps.get(slide).copied().unwrap_or(1).max(1);
    Position {
        slide,
        step: at.step.clamp(1, count),
        part: at.part,
    }
}

/// Sends a slide's step layouts.
async fn send_slide(
    ws: &mut WebSocketStream<TcpStream>,
    encoded: &Encoded,
) -> Result<(), tokio_tungstenite::tungstenite::Error> {
    let message = SlideMessage {
        r#type: "slide",
        slide: encoded.slide,
        steps: &encoded.live.steps,
        pages: encoded.lists.iter().map(Vec::len).collect(),
        places: &encoded.live.places,
        effects: &encoded.effects,
    };
    let text = serde_json::to_string(&message).unwrap_or_default();
    ws.send(Message::text(text)).await?;
    for bytes in &encoded.messages {
        ws.send(Message::binary(bytes.to_vec())).await?;
    }
    Ok(())
}

/// Sends the tables of the slides' animations sampled since the window was
/// last sent them (#1306), each once.
async fn send_tables(
    ws: &mut WebSocketStream<TcpStream>,
    shared: &Shared,
    sent: &mut HashSet<usize>,
) -> Result<(), tokio_tungstenite::tungstenite::Error> {
    let Some(runtime) = &shared.runtime else {
        return Ok(());
    };
    // The slide shown first, then the nearest.
    let at = shared
        .state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .at
        .slide;
    let mut all = runtime.tables();
    all.sort_by_key(|(slide, _)| slide.abs_diff(at));
    for (slide, table) in all {
        if !sent.insert(slide) {
            continue;
        }
        ws.send(Message::text(table.json.clone())).await?;
        for bytes in &table.frames {
            ws.send(Message::binary(bytes.to_vec())).await?;
        }
    }
    Ok(())
}

/// Sends what the dynamic elements of the slide shown look like, and the
/// slide's page painted for them where it differs from its layout, which
/// the audience view and a presenter view's current slide show (#1458).
async fn send_views(
    ws: &mut WebSocketStream<TcpStream>,
    shared: &Shared,
    me: u64,
    said: &mut Said,
) -> Result<(), tokio_tungstenite::tungstenite::Error> {
    let Some(shown) = shared.runtime.as_ref().and_then(Runtime::shown) else {
        return Ok(());
    };
    let json = shown.json(me);
    if said.views.as_deref() == Some(json.as_str()) {
        return Ok(());
    }
    said.views = Some(json);
    // With the session's time as it is sent, which the comparison above
    // leaves out (#1306).
    let json = shown.sent(me);
    // A painted page the window has is not sent again: the views name it.
    let again = matches!((&said.page, &shown.page), (Some(a), Some(b)) if Arc::ptr_eq(a, b));
    said.page = shown.page.clone();
    ws.send(Message::text(json)).await?;
    if !again && let Some(page) = &shown.page {
        ws.send(Message::binary(page.to_vec())).await?;
    }
    Ok(())
}

/// Sends a presenter view the slides' notes and the deck's sections.
async fn send_notes(
    ws: &mut WebSocketStream<TcpStream>,
    shared: &Shared,
) -> Result<(), tokio_tungstenite::tungstenite::Error> {
    let outline = &shared.outline;
    let message = NotesMessage {
        r#type: "notes",
        slides: outline
            .slides
            .iter()
            .map(|slide| NotesSlide {
                title: slide.title.as_deref(),
                notes: (slide.staged_notes.iter())
                    .map(|note| StagedNote {
                        steps: note.steps.as_deref(),
                        paragraphs: &note.paragraphs,
                        blocks: note.clone().for_clients().blocks,
                    })
                    .collect(),
                black: &slide.black,
            })
            .collect(),
        sections: outline
            .sections
            .iter()
            .map(|section| NotesSection {
                title: &section.title,
                level: section.level,
                first: section.first,
            })
            .collect(),
    };
    let text = serde_json::to_string(&message).unwrap_or_default();
    ws.send(Message::text(text)).await
}

/// Sends a presenter view the presentation's clock.
async fn send_clock(
    ws: &mut WebSocketStream<TcpStream>,
    shared: &Shared,
) -> Result<(), tokio_tungstenite::tungstenite::Error> {
    let message = {
        let state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
        ClockMessage {
            r#type: "clock",
            elapsed: u64::try_from(state.clock.elapsed(Instant::now()).as_millis())
                .unwrap_or(u64::MAX),
            running: state.clock.since.is_some(),
        }
    };
    let text = serde_json::to_string(&message).unwrap_or_default();
    ws.send(Message::text(text)).await
}

/// The last `state` and `views` messages a window was sent, and the
/// painted page of the views.
#[derive(Default)]
struct Said {
    state: Option<String>,
    views: Option<String>,
    page: Option<Arc<[u8]>>,
}

/// Sends where the deck is, unless the window was last sent the same.
async fn send_state(
    ws: &mut WebSocketStream<TcpStream>,
    shared: &Shared,
    me: u64,
    said: &mut Said,
) -> Result<(), tokio_tungstenite::tungstenite::Error> {
    let message = {
        let state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
        StateMessage {
            r#type: "state",
            slide: state.at.slide,
            step: state.at.step,
            part: state.at.part,
            blank: state.blank,
            pointer: state.pointer,
            ack: state.acks.get(&me).copied().unwrap_or(0),
            error: state.failed.get(&state.at.slide).cloned(),
        }
    };
    let text = serde_json::to_string(&message).unwrap_or_default();
    if said.state.as_deref() == Some(text.as_str()) {
        return Ok(());
    }
    said.state = Some(text.clone());
    ws.send(Message::text(text)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_are_clamped_to_the_deck() {
        let steps = [1, 3, 2];
        let at = Position::new;
        assert_eq!(clamp(&steps, at(1, 2)), at(1, 2));
        assert_eq!(clamp(&steps, at(1, 9)), at(1, 3));
        assert_eq!(clamp(&steps, at(0, 0)), at(0, 1));
        assert_eq!(clamp(&steps, at(7, 5)), at(2, 2));
    }

    #[test]
    fn window_messages_parse() {
        let go: FromWindow = serde_json::from_str(r#"{"type":"go","slide":2,"step":1}"#).unwrap();
        assert!(matches!(
            go,
            FromWindow::Go {
                slide: 2,
                step: 1,
                ..
            }
        ));
        let pointer: FromWindow =
            serde_json::from_str(r#"{"type":"pointer","at":[1.5,2]}"#).unwrap();
        assert!(matches!(pointer, FromWindow::Pointer { at: Some(_), .. }));
        let hidden: FromWindow = serde_json::from_str(r#"{"type":"pointer","at":null}"#).unwrap();
        assert!(matches!(hidden, FromWindow::Pointer { at: None, .. }));
        let other: FromWindow = serde_json::from_str(r#"{"type":"later","x":1}"#).unwrap();
        assert!(matches!(other, FromWindow::Other));
        let presenter: FromWindow = serde_json::from_str(r#"{"type":"presenter"}"#).unwrap();
        assert!(matches!(presenter, FromWindow::Presenter));
        let clock: FromWindow =
            serde_json::from_str(r#"{"type":"clock","action":"reset","seq":3}"#).unwrap();
        assert!(matches!(
            clock,
            FromWindow::Clock {
                action: ClockAction::Reset,
                seq: 3
            }
        ));
        let start: FromWindow = serde_json::from_str(r#"{"type":"start","seq":4}"#).unwrap();
        assert!(matches!(start, FromWindow::Start { seq: 4 }));
        let pause: FromWindow = serde_json::from_str(r#"{"type":"pause"}"#).unwrap();
        assert!(matches!(pause, FromWindow::Pause { seq: 0 }));
    }

    #[test]
    fn the_clock_pauses_runs_and_resets() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut clock = Clock::new();
        assert_eq!(clock.elapsed(at(500)), Duration::ZERO);
        assert!(clock.start(start));
        assert!(!clock.start(at(100)));
        assert_eq!(clock.elapsed(at(500)), Duration::from_millis(500));
        clock.set_running(false, at(1000));
        assert_eq!(clock.elapsed(at(5000)), Duration::from_millis(1000));
        clock.set_running(false, at(6000));
        assert_eq!(clock.elapsed(at(7000)), Duration::from_millis(1000));
        clock.set_running(true, at(8000));
        assert_eq!(clock.elapsed(at(8250)), Duration::from_millis(1250));
        clock.reset(at(9000));
        assert_eq!(clock.elapsed(at(9100)), Duration::from_millis(100));
        clock.set_running(false, at(9100));
        clock.reset(at(9500));
        assert_eq!(clock.elapsed(at(9900)), Duration::ZERO);
        // A paused clock stays paused at the next move.
        assert!(!clock.start(at(9900)));
        assert_eq!(clock.since, None);
    }
}
