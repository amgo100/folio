//! Wall-clock benchmarks (SPEC §14.1): times compiles of generated
//! documents and compares their 95th percentile with the targets and hard
//! limits of SPEC §14.1 and the exit checks of SPEC §15.
//!
//! ```text
//! folio-wall [--iterations N] [--keystrokes N] [--check] [--only SCENARIO]...
//! ```
//!
//! It reports three tables:
//!
//! - the scenarios: each runs once to warm up, then `N` times (20 by
//!   default; without `--iterations`, a scenario stops after five or more
//!   once its runs have taken 20 s), and its 95th percentile is compared with its bounds. The
//!   M1 exit check, the preview updated within 80 ms of an edit, is
//!   `watch-edit`: the acceptance exam of the test corpus served by `folio watch`'s
//!   preview ([`folio_preview`]), an edit written to disk, and the time
//!   until a websocket client has received the display lists of the pages
//!   it changed. `watch-paint` times the same edit to the completed canvas:
//!   until the preview's viewer, in Chromium, shows the edited page with
//!   every glyph (SPEC §12.2). It runs when Node.js can load Playwright and
//!   its Chromium, and is left out with a note otherwise. `watch-image`
//!   times an edit on a page with a 4 MB photograph, which the client
//!   shows, to the first update it receives and decodes: the photograph is
//!   sent once per connection, and the lists after name it by its content
//!   hash. Glyphs drawn
//!   from another quarter-pixel offset while the right one is fetched
//!   count as drawn;
//! - the stages of the reference document's builds: how long each query
//!   from evaluation to emit takes in a full compile, after a one-word
//!   edit and after a stylesheet edit, measured by running the public
//!   queries in pipeline order, so that each finds the stages before it
//!   memoised;
//! - typing: one character every 100 ms into a paragraph in the middle of
//!   the reference document (`N` keystrokes, 40 by default), each timed
//!   from the edit to the pages (the preview path), against the preview
//!   limit; then the same keystrokes as the editor makes them, through
//!   the typing fast path (`folio::typing`), each timed from the edit to
//!   the encoded display list of the page it sets again, against the 5 ms
//!   of SPEC §14.1, with the full compile after each outside the timing.
//!
//! `--check` exits with an error when a scenario that is gated exceeds its
//! hard limit; the others are release criteria (M1, M8, 1.0) and are
//! reported only. Timings mean something only on the reference machine of
//! SPEC §14.1 and in an optimised build: `scripts/bench.sh --wall` runs
//! this with `--release --check`.
//!
//! `variants-three` builds the three variants of a generated project in
//! parallel in one process, `variants-apart` builds each of them at the
//! same time in a process of its own (this binary, run with
//! `--child-variant VARIANT`), and `variants-one` one of them alone: the
//! three-variant target of SPEC §14.1 compares the first with the second
//! (1.2×, D-859-1, D-859-2), its limit the first with the third (2×).
//!
//! `live-animate` and `live-region` time what the live target evaluates
//! for one frame (SPEC §10.3, §10.6, #1307), through
//! [`folio_testkit::live_budget`]: a frame of the acceptance lesson's
//! animation, and its live region rendered at a slider value not rendered
//! before, each to its page's encoded display list. `live-step`,
//! `live-second` and `live-slider` time the live targets of SPEC §14.1
//! in process (#1310): the next step as `folio present`'s runtime makes
//! it with every step laid out ahead (the session moved, the dynamic
//! elements and regions painted in), a second of the animation (sixty
//! frames back to back), and a drag of the slider through the runtime's
//! session to its repainted, encoded page. The lesson is compiled once
//! and kept between runs, so that each run is a frame in the middle of a
//! presentation. `live-region-long` is `live-region` in the lesson
//! padded to 80 slides, which a region's sub-pipeline, running on the
//! region's slide alone, should render in the same time (#1396).
//!
//! `structural-question` and `structural-figure` time a structural edit
//! made in the editor to everything the core answers it with (every page's
//! display list, the caret map and the handles), `reflow-first` an edit
//! that reflows every following page to its first visible one,
//! `rebalance` the page stage after an edit in a balanced column set and
//! `columns-edit` the same edit from its start. `cold-full` runs a build
//! in a process of its own (this binary, run with `--child-cold DIR`),
//! from its start to its exit. `docx-export` and `pptx-export` time the
//! first Office export of a project that is open and laid out, and
//! `docx-full` and `pptx-full` the same in a fresh world. `memory` runs an
//! editing session on the reference document in a few processes of its own
//! (`--child-memory`) and reports the most memory each held; it has a line
//! of its own and runs on Linux only. The workloads are in
//! [`folio_testkit::targets`] (#165).
//!
//! `--only SCENARIO`, which may be given more than once, runs only the
//! scenarios named and reports them alone, without the reference document,
//! the ratios, the stages or typing. Among them are `paper-preview`,
//! `paper-check` and `paper-sibling`, which time a one-word edit to the
//! generated exam paper, in a numbering group with its mark scheme, to
//! the preview's pages, to the check that pairs its instances, and to the
//! mark scheme's document that the pairing reads. `--only typing-fast`
//! runs the typing fast path's measurement alone.

#![forbid(unsafe_code)]

use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use folio::{BuildMode, Name, Target, World};
use folio_preview::{Event, Preview};
use folio_render::wire;
use folio_testkit::corpus;
use folio_testkit::corpus::Project;
use folio_testkit::live_budget::{self, AnimationFrames, RegionFrames, SliderFrames, StepFrames};
use folio_testkit::refdoc::{self, Edit, Spec};
use folio_testkit::targets::{self, Timed};
use tokio_tungstenite::tungstenite::{self, Message, WebSocket};

/// What a scenario is measured against.
#[derive(Debug, Copy, Clone)]
struct Bounds {
    /// Where the limit comes from.
    source: &'static str,
    /// The target for the 95th percentile, if the source sets one apart
    /// from the limit.
    target: Option<Duration>,
    /// The hard limit for the 95th percentile.
    limit: Duration,
    /// Whether `--check` fails when the limit is exceeded.
    gated: bool,
}

/// A scenario: how to set up a run, and what to time.
struct Scenario {
    name: &'static str,
    what: &'static str,
    /// What the scenario is measured against; `None` for one that is only
    /// reported, such as a part of a ratio.
    bounds: Option<Bounds>,
    /// Prepares a run, outside the timing; returns what `run` takes.
    setup: Setup,
    /// The timed part.
    run: fn(Prepared) -> usize,
}

/// Prepares a run of a scenario, outside the timing.
type Setup = fn() -> Prepared;

/// Applies an edit to a world.
fn apply(edit: &Edit, world: &mut World) {
    world
        .edit_source(&edit.path, edit.range.clone(), edit.with)
        .expect("a valid edit");
}

/// What a scenario's setup prepares.
enum Prepared {
    /// A project to compile in a fresh world.
    Project(Project),
    /// A compiled world and an edit to make to it.
    Compiled(Box<World>, Edit),
    /// A project served by the preview, with a client that has every page.
    Watching(Box<Watching>),
    /// A project served by the preview, shown by the viewer in Chromium.
    Painting(Box<Painting>),
    /// Child processes, each with a project generated and waiting to be
    /// told to compile it ([`CHILD_VARIANT`]).
    Processes(Vec<std::process::Child>),
    /// The acceptance lesson's animated slide, drawn frame by frame.
    Animation(Box<AnimationFrames>),
    /// The acceptance lesson's live region, rendered at new values.
    Region(Box<RegionFrames>),
    /// The acceptance lesson presented step by step.
    Step(Box<StepFrames>),
    /// The acceptance lesson's slider, dragged.
    Slider(Box<SliderFrames>),
    /// A workload of [`targets`].
    Timed(Timed),
}

/// A copy of a corpus project served by the preview and shown by its
/// viewer in Chromium, driven by `paint.cjs`, with an edit to write.
struct Painting {
    /// `paint.cjs`: dropped first, so that its browser closes before the
    /// preview stops.
    painter: Painter,
    _preview: Preview,
    _dir: tempfile::TempDir,
    /// The revisions the preview starts, which tie a paint to the edit.
    edited_revisions: std::sync::mpsc::Receiver<u64>,
    /// The file to edit, and its text after the edit.
    file: PathBuf,
    edited: String,
}

/// The directory of `paint.cjs`, the script that watches what the
/// preview's viewer paints, which Node.js runs from there.
fn paint_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../folio-preview/tests")
}

/// Whether Node.js can load Playwright and Playwright has its Chromium,
/// which `watch-paint` needs.
fn playwright() -> bool {
    let probe = "process.exit(require('fs').existsSync(\
                 require('playwright').chromium.executablePath()) ? 0 : 1)";
    std::process::Command::new("node")
        .current_dir(paint_dir())
        .args(["-e", probe])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// `paint.cjs` showing a page of a preview: its lines arrive on a channel,
/// and dropping it closes its standard input, which stops it.
struct Painter {
    child: std::process::Child,
    lines: std::sync::mpsc::Receiver<String>,
}

impl Painter {
    /// Starts `paint.cjs` showing page `page` (from 0) of the preview at
    /// `url`, and waits until the viewer shows it; returns the revision.
    fn start(url: &str, page: usize) -> (Self, u64) {
        let mut child = std::process::Command::new("node")
            .current_dir(paint_dir())
            .args(["paint.cjs", url, &page.to_string()])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::inherit())
            .spawn()
            .expect("Node.js runs paint.cjs");
        let stdout = child.stdout.take().expect("its output");
        let (tx, lines) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            use std::io::BufRead;
            for line in std::io::BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let mut painter = Self { child, lines };
        let revision = painter.until("ready", 0).0;
        (painter, revision)
    }

    /// Waits for a line `<word> <revision>` with a revision after `after`;
    /// returns the revision and how many frames with holes came before.
    fn until(&mut self, word: &str, after: u64) -> (u64, usize) {
        let mut holes = 0;
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let line = self
                .lines
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap_or_else(|_| panic!("no `{word}` from paint.cjs in time"));
            assert!(!line.starts_with("error "), "the viewer failed: {line}");
            let (w, r) = line.split_once(' ').expect("a word and a revision");
            let r: u64 = r.parse().expect("a revision");
            holes += usize::from(w == "holes" && r > after);
            if w == word && r > after {
                return (r, holes);
            }
        }
    }
}

impl Drop for Painter {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        // A browser that hangs as it closes is killed.
        let deadline = Instant::now() + Duration::from_secs(30);
        while self.child.try_wait().ok().flatten().is_none() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A copy of a corpus project served by the preview, with a websocket
/// client that has received every page, and an edit to write to disk.
struct Watching {
    /// Fields drop in order: the preview stops before its directory goes.
    _preview: Preview,
    /// Removed, with the copy, when the run ends.
    _dir: tempfile::TempDir,
    client: WebSocket<TcpStream>,
    /// The revision the client has.
    revision: u64,
    /// The file to edit, and its text after the edit.
    file: PathBuf,
    edited: String,
    /// The images the connection carried, for a client that decodes.
    images: wire::Images,
}

/// The corpus project that `watch-edit` previews: the acceptance exam of
/// SPEC §15, whose preview the M1 exit check times.
const WATCHED: &str = "acceptance";

/// The variant of [`WATCHED`] that `watch-edit` previews: the question
/// paper, with its answer space.
const WATCHED_VARIANT: &str = "exam";

/// The edit `watch-edit` writes: a quantity in a part of question 3 on the
/// third page, under the figure of the sledge.
const WATCH_EDIT: (&str, &str) = ("sledge moves #qty(25,", "sledge moves #qty(26,");

/// The page, counted from 0, that [`WATCH_EDIT`] changes.
const WATCH_EDIT_PAGE: usize = 2;

/// Copies a directory into another, recursively.
fn copy_dir(from: &Path, to: &Path) {
    for entry in std::fs::read_dir(from).expect("a readable corpus") {
        let entry = entry.expect("a readable corpus");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("a file type").is_dir() {
            std::fs::create_dir(&target).expect("a temporary directory");
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).expect("a temporary copy");
        }
    }
}

/// Serves a copy of [`WATCHED`] with `folio watch`'s preview, watching the
/// disk, and connects a client that receives every page.
fn watching() -> Prepared {
    let dir = tempfile::tempdir().expect("a temporary directory");
    copy_dir(&corpus::dir().join(WATCHED), dir.path());
    let (tx, rx) = std::sync::mpsc::channel();
    let options = folio_preview::Options::new(dir.path())
        .variant(WATCHED_VARIANT)
        .system_fonts(false)
        .on_event(move |event| {
            if let Event::Updated(update) = event {
                let _ = tx.send(update.revision);
            }
        });
    let preview = Preview::start(options).expect("the preview starts");
    let revision = rx.recv().expect("the first revision");
    let url = format!("ws://{}/ws?token={}", preview.addr(), preview.token());
    let stream = TcpStream::connect(preview.addr()).expect("the server");
    let (mut client, _) = tungstenite::client(url, stream).expect("the websocket opens");
    while received(&mut client) < revision {}
    let file = dir.path().join("main.fol");
    let text = std::fs::read_to_string(&file).expect("the entry file");
    assert!(
        text.contains(WATCH_EDIT.0),
        "the edit's text is in the acceptance exam"
    );
    let edited = text.replacen(WATCH_EDIT.0, WATCH_EDIT.1, 1);
    Prepared::Watching(Box::new(Watching {
        _preview: preview,
        _dir: dir,
        client,
        revision,
        file,
        edited,
        images: wire::Images::new(),
    }))
}

/// Serves a copy of [`WATCHED`] with `folio watch`'s preview, watching the
/// disk, and shows the page [`WATCH_EDIT`] changes in the viewer.
fn painting() -> Prepared {
    let dir = tempfile::tempdir().expect("a temporary directory");
    copy_dir(&corpus::dir().join(WATCHED), dir.path());
    let (tx, rx) = std::sync::mpsc::channel();
    let (edits, edited_revisions) = std::sync::mpsc::channel();
    let options = folio_preview::Options::new(dir.path())
        .variant(WATCHED_VARIANT)
        .system_fonts(false)
        .on_event(move |event| match event {
            Event::Updated(_) => {
                let _ = tx.send(());
            }
            Event::Edited { revision } => {
                let _ = edits.send(*revision);
            }
            _ => {}
        });
    let preview = Preview::start(options).expect("the preview starts");
    rx.recv().expect("the first revision");
    // The part under the figure of the sledge, on the third page.
    let (painter, _) = Painter::start(&preview.url(), WATCH_EDIT_PAGE);
    // The revisions so far are not the edit's.
    while edited_revisions.try_recv().is_ok() {}
    let file = dir.path().join("main.fol");
    let text = std::fs::read_to_string(&file).expect("the entry file");
    assert!(
        text.contains(WATCH_EDIT.0),
        "the edit's text is in the acceptance exam"
    );
    let edited = text.replacen(WATCH_EDIT.0, WATCH_EDIT.1, 1);
    Prepared::Painting(Box::new(Painting {
        painter,
        _preview: preview,
        _dir: dir,
        edited_revisions,
        file,
        edited,
    }))
}

/// Writes the edit to disk and waits until the viewer shows the edited
/// page with every glyph: the preview path of `folio watch` to the
/// completed canvas. Panics when a frame with holes was shown. The
/// preview is stopped after the time is taken.
fn paint_after_edit(prepared: Prepared) -> usize {
    let Prepared::Painting(mut painting) = prepared else {
        unreachable!("set up as a painted project")
    };
    std::fs::write(&painting.file, &painting.edited).expect("the edit is written");
    let edit = painting
        .edited_revisions
        .recv_timeout(Duration::from_secs(60))
        .expect("the edit starts a revision");
    let (_, holes) = painting.painter.until("painted", edit - 1);
    assert_eq!(holes, 0, "the viewer showed text with holes");
    defer_drop(painting);
    1
}

/// The side of the photograph `watch-image` shows, in pixels: an RGB
/// image of about 4 MB.
const PHOTO_SIDE: u32 = 1160;

/// A PNG of `side` × `side` pixels of noise, its image data stored without
/// compression: about three bytes a pixel.
fn photo_png(side: u32) -> Vec<u8> {
    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = !0u32;
        for &b in bytes {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = if crc & 1 != 0 {
                    (crc >> 1) ^ 0xedb8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        let crc = crc32(&out[start..]);
        out.extend_from_slice(&crc.to_be_bytes());
    }
    // Rows of RGB noise, each after its filter byte (none).
    let mut raw = Vec::with_capacity((side * (side * 3 + 1)) as usize);
    let mut state = 0x2545_f491_u32;
    for _ in 0..side {
        raw.extend(std::iter::once(0).chain((0..side * 3).map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as u8
        })));
    }
    // A zlib stream of stored blocks.
    let mut z = vec![0x78, 0x01];
    let blocks: Vec<&[u8]> = raw.chunks(65_535).collect();
    for (i, block) in blocks.iter().enumerate() {
        z.push(u8::from(i + 1 == blocks.len()));
        let len = block.len() as u16;
        z.extend_from_slice(&len.to_le_bytes());
        z.extend_from_slice(&(!len).to_le_bytes());
        z.extend_from_slice(block);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in &raw {
        a = (a + u32::from(byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    z.extend_from_slice(&((b << 16) | a).to_be_bytes());
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut header = Vec::new();
    header.extend_from_slice(&side.to_be_bytes());
    header.extend_from_slice(&side.to_be_bytes());
    header.extend_from_slice(&[8, 2, 0, 0, 0]);
    chunk(&mut png, b"IHDR", &header);
    chunk(&mut png, b"IDAT", &z);
    chunk(&mut png, b"IEND", &[]);
    png
}

/// The sentence `watch-image` edits, on the photograph's page.
const IMAGE_EDIT: (&str, &str) = ("The photograph was taken", "The photograph was then taken");

/// Serves a project whose first page holds a 4 MB photograph with `folio
/// watch`'s preview, watching the disk, and connects a client that
/// receives and decodes every page.
fn watching_image() -> Prepared {
    let dir = tempfile::tempdir().expect("a temporary directory");
    std::fs::write(
        dir.path().join("folio.toml"),
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\nlang = \"en-GB\"\n",
    )
    .expect("the manifest");
    std::fs::write(dir.path().join("photo.png"), photo_png(PHOTO_SIDE)).expect("the photograph");
    // The photograph on the first page, and pages of text after it.
    let mut text = String::from(
        "= A photograph\n\n#image(\"photo.png\", alt: \"Noise\", width: 8cm)\n\n\
         The photograph was taken with a long exposure, so the noise in it is even.\n\n",
    );
    for p in 0..40 {
        for s in 0..8 {
            text.push_str(&format!(
                "Sentence {s} of paragraph {p} after the photograph. "
            ));
        }
        text.push_str("\n\n");
    }
    std::fs::write(dir.path().join("main.fol"), text).expect("the entry file");
    let (tx, rx) = std::sync::mpsc::channel();
    let options = folio_preview::Options::new(dir.path())
        .system_fonts(false)
        .on_event(move |event| {
            if let Event::Updated(update) = event {
                let _ = tx.send(update.revision);
            }
        });
    let preview = Preview::start(options).expect("the preview starts");
    let revision = rx.recv().expect("the first revision");
    let url = format!("ws://{}/ws?token={}", preview.addr(), preview.token());
    let stream = TcpStream::connect(preview.addr()).expect("the server");
    let (mut client, _) = tungstenite::client(url, stream).expect("the websocket opens");
    let mut images = wire::Images::new();
    while decoded_lists(&mut client, &mut images).0 < revision {}
    assert_eq!(images.len(), 1, "the photograph was sent");
    // The client shows the first page, which is laid out and sent first,
    // and keeps the images it was sent, which the lists after name alone.
    client
        .send(Message::text(
            r#"{"type":"visible","pages":[0],"images":true}"#,
        ))
        .expect("the client says what it shows");
    // A click is answered once the server has read that.
    let click = format!(r#"{{"type":"click","revision":{revision},"page":0,"x":1,"y":1}}"#);
    client
        .send(Message::text(click))
        .expect("the client clicks");
    while !matches!(
        client.read().expect("the preview's messages"),
        Message::Text(text) if text.contains(r#""type":"source""#)
    ) {}
    let file = dir.path().join("main.fol");
    let text = std::fs::read_to_string(&file).expect("the entry file");
    let edited = text.replacen(IMAGE_EDIT.0, IMAGE_EDIT.1, 1);
    Prepared::Watching(Box::new(Watching {
        _preview: preview,
        _dir: dir,
        client,
        revision,
        file,
        edited,
        images,
    }))
}

/// Writes the edit on the photograph's page to disk and waits until the
/// client, which shows that page, has decoded the lists of the first
/// update of the edit's revision: the visible page, sent before the
/// revision is checked (SPEC §12.2).
fn watch_image_after_edit(prepared: Prepared) -> usize {
    let Prepared::Watching(mut watching) = prepared else {
        unreachable!("set up as a watched project")
    };
    std::fs::write(&watching.file, &watching.edited).expect("the edit is written");
    loop {
        let (revision, lists) = decoded_lists(&mut watching.client, &mut watching.images);
        if revision > watching.revision {
            assert!(lists > 0, "the edit changed a page");
            defer_drop(watching);
            return lists;
        }
    }
}

/// [`received_lists`], decoding each list as a client does, with the
/// images the connection carried before.
fn decoded_lists(client: &mut WebSocket<TcpStream>, images: &mut wire::Images) -> (u64, usize) {
    let mut lists = 0;
    loop {
        match client.read().expect("the preview's messages") {
            Message::Binary(frame) => {
                let message = wire::decode_with(&frame[4..], images).expect("a valid list");
                std::hint::black_box(message);
                lists += 1;
            }
            Message::Text(text) if text.starts_with(r#"{"type":"done""#) => {
                return (done_revision(&text), lists);
            }
            _ => {}
        }
    }
}

/// The revision of a `done` message.
fn done_revision(text: &str) -> u64 {
    text.trim_end_matches('}')
        .rsplit(':')
        .next()
        .and_then(|n| n.parse().ok())
        .expect("a revision")
}

/// Reads one revision from the preview's websocket, to its `done`
/// message; returns the revision and how many pages' display lists came.
fn received_lists(client: &mut WebSocket<TcpStream>) -> (u64, usize) {
    let mut lists = 0;
    loop {
        match client.read().expect("the preview's messages") {
            Message::Binary(_) => lists += 1,
            Message::Text(text) if text.starts_with(r#"{"type":"done""#) => {
                let revision = text
                    .trim_end_matches('}')
                    .rsplit(':')
                    .next()
                    .and_then(|n| n.parse().ok())
                    .expect("a revision");
                return (revision, lists);
            }
            _ => {}
        }
    }
}

/// [`received_lists`]: the revision only.
fn received(client: &mut WebSocket<TcpStream>) -> u64 {
    received_lists(client).0
}

thread_local! {
    /// What a timed run leaves to be dropped after its time is taken, such
    /// as a preview whose threads take time to stop ([`bury`]).
    static GRAVEYARD: std::cell::RefCell<Vec<Box<dyn std::any::Any>>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Keeps a value until [`bury`] drops it, outside the timing. The edit
/// scenarios hand their world here: dropping the database of a laid-out
/// document takes some 15 ms for the reference document, which the
/// long-lived world of `folio watch` or the language server never pays
/// after an edit (#409). The fresh compiles keep their drop, which
/// `folio build` pays.
fn defer_drop(value: Box<dyn std::any::Any>) {
    GRAVEYARD.with(|graveyard| graveyard.borrow_mut().push(value));
}

/// Drops what timed runs left ([`defer_drop`]).
fn bury() {
    GRAVEYARD.with(|graveyard| graveyard.borrow_mut().clear());
}

/// Writes the edit to disk and waits until the client has the display
/// lists of the pages it changed: the preview path of `folio watch`.
/// Returns how many pages were sent, and panics when none were. The
/// preview is stopped after the time is taken.
fn watch_after_edit(prepared: Prepared) -> usize {
    let Prepared::Watching(mut watching) = prepared else {
        unreachable!("set up as a watched project")
    };
    std::fs::write(&watching.file, &watching.edited).expect("the edit is written");
    loop {
        let (revision, lists) = received_lists(&mut watching.client);
        if revision > watching.revision {
            assert!(lists > 0, "the edit changed a page");
            defer_drop(watching);
            return lists;
        }
    }
}

/// A world of a project that has compiled its PDF, and an edit to make.
fn compiled(project: Project, edit: fn(&Project) -> Edit) -> Prepared {
    let world = project.world(BuildMode::Build);
    folio::compile(&world, Target::Pdf, None).expect("not cancelled");
    let edit = edit(&project);
    Prepared::Compiled(Box::new(world), edit)
}

/// The preview path: the pages, without emit, which is what a preview
/// repaints from; returns the number of pages, and panics when the build
/// cannot be laid out, so that a broken edit is not timed as a fast one.
/// The check path, which also runs the PDF writer's check and gathers the
/// diagnostics, is [`check_after_edit`].
fn preview(world: &World) -> usize {
    folio::pages(world, Target::Pdf, None)
        .expect("not cancelled")
        .expect("the build is laid out")
        .pages
        .len()
}

/// Compiles a project in a fresh world, from its sources to the PDF's
/// bytes; returns the PDF's size.
fn compile_fresh(prepared: Prepared) -> usize {
    let Prepared::Project(project) = prepared else {
        unreachable!("set up as a project")
    };
    let world = project.world(BuildMode::Build);
    let compiled = folio::compile(&world, Target::Pdf, None).expect("not cancelled");
    compiled.output.map_or(0, |bytes| bytes.len())
}

/// Edits a compiled world and compiles it again to PDF.
fn recompile_after_edit(prepared: Prepared) -> usize {
    let Prepared::Compiled(mut world, edit) = prepared else {
        unreachable!("set up as a compiled world")
    };
    apply(&edit, &mut world);
    let compiled = folio::compile(&world, Target::Pdf, None).expect("not cancelled");
    defer_drop(Box::new(world));
    compiled.output.map_or(0, |bytes| bytes.len())
}

/// Edits a compiled world and lays it out again: the preview path.
fn preview_after_edit(prepared: Prepared) -> usize {
    let Prepared::Compiled(mut world, edit) = prepared else {
        unreachable!("set up as a compiled world")
    };
    apply(&edit, &mut world);
    let pages = preview(&world);
    defer_drop(Box::new(world));
    pages
}

/// Edits a world and checks it again ([`folio::check`]): every stage
/// before Emit and the PDF writer's check, as `folio check` runs them;
/// returns the number of diagnostics.
fn check_after_edit(prepared: Prepared) -> usize {
    let Prepared::Compiled(mut world, edit) = prepared else {
        unreachable!("set up as a compiled world")
    };
    apply(&edit, &mut world);
    let checked = folio::check(&world, Target::Pdf, None).expect("not cancelled");
    defer_drop(Box::new(world));
    checked.diagnostics.len()
}

/// The variant of the generated paper that the paper's edit scenarios
/// build, as `folio watch` previews it.
const PAPER_PREVIEWED: &str = refdoc::PAPER_VARIANTS[0];

/// The generated paper (a numbering group of two variants), checked once
/// as `folio watch` checks its previewed variant, with a one-word edit to
/// make (#401).
fn paper_word_edit() -> Prepared {
    let project = refdoc::generate_paper(refdoc::PAPER_QUESTIONS);
    let world = project.world(BuildMode::Build);
    let variant = Name::new(PAPER_PREVIEWED).expect("a name");
    folio::check(&world, Target::Pdf, Some(&variant)).expect("not cancelled");
    // The paper's questions start no paragraph with "The", which
    // `Edit::word` looks for: the first " the " after the middle of its
    // text becomes " this ".
    let text = &project.sources["main.fol"];
    let middle = text.ceil_char_boundary(text.len() / 2);
    let start = text[middle..]
        .find(" the ")
        .map(|i| middle + i + 1)
        .expect("a \"the\" after the middle of the paper");
    let edit = Edit {
        path: "main.fol".into(),
        range: start..start + "the".len(),
        with: "this",
    };
    Prepared::Compiled(Box::new(world), edit)
}

/// Edits the paper and lays out its previewed variant's pages, which do
/// not pair the variants of its group.
fn paper_preview_after_edit(prepared: Prepared) -> usize {
    let Prepared::Compiled(mut world, edit) = prepared else {
        unreachable!("set up as a compiled world")
    };
    apply(&edit, &mut world);
    let variant = Name::new(PAPER_PREVIEWED).expect("a name");
    let pages = folio::pages(&world, Target::Pdf, Some(&variant))
        .expect("not cancelled")
        .expect("the build is laid out")
        .pages
        .len();
    defer_drop(Box::new(world));
    pages
}

/// Edits the paper and checks its previewed variant, as `folio watch`
/// does after its pages: every stage before Emit, the PDF writer's check
/// and the pairing of the group's variants, which reads the other
/// variant's document (`variants::check_pairing`).
fn paper_check_after_edit(prepared: Prepared) -> usize {
    let Prepared::Compiled(mut world, edit) = prepared else {
        unreachable!("set up as a compiled world")
    };
    apply(&edit, &mut world);
    let variant = Name::new(PAPER_PREVIEWED).expect("a name");
    let checked = folio::check(&world, Target::Pdf, Some(&variant)).expect("not cancelled");
    defer_drop(Box::new(world));
    checked.diagnostics.len()
}

/// Edits the paper and makes the document of the variant the preview
/// does not show: what pairing adds to the check of the previewed one.
fn paper_sibling_after_edit(prepared: Prepared) -> usize {
    let Prepared::Compiled(mut world, edit) = prepared else {
        unreachable!("set up as a compiled world")
    };
    apply(&edit, &mut world);
    let sibling = Name::new(refdoc::PAPER_VARIANTS[1]).expect("a name");
    let document = folio::document(&world, Some(&sibling)).expect("not cancelled");
    defer_drop(Box::new(world));
    usize::from(document.is_some())
}

/// The variant that [`compile_one_variant`] compiles: the teacher's, which
/// shows everything and shares its styles with the exam.
const ONE_VARIANT: &str = refdoc::VARIANTS[2];

/// Compiles [`ONE_VARIANT`] of a project with variants in a fresh world.
fn compile_one_variant(prepared: Prepared) -> usize {
    let Prepared::Project(project) = prepared else {
        unreachable!("set up as a project")
    };
    let world = project.world(BuildMode::Build);
    let variant = Name::new(ONE_VARIANT).expect("a name");
    let compiled = folio::compile(&world, Target::Pdf, Some(&variant)).expect("not cancelled");
    compiled.output.map_or(0, |bytes| bytes.len())
}

/// The argument that runs this binary as a child of `variants-apart`,
/// followed by the variant to build: it generates the variants project,
/// compiles the variant once to warm up as the parent's warm-up run does,
/// prints `ready`, waits for a line on its standard input, then compiles
/// the variant in a fresh world and exits.
const CHILD_VARIANT: &str = "--child-variant";

/// Starts a child for each variant of the variants project
/// ([`refdoc::VARIANTS`]), each ready to compile its variant: the builds
/// `variants-three` makes, each in a process of its own.
fn apart_processes() -> Prepared {
    use std::io::BufRead;
    use std::process::{Command, Stdio};
    let exe = std::env::current_exe().expect("this binary's path");
    let mut children: Vec<_> = refdoc::VARIANTS
        .iter()
        .map(|variant| {
            Command::new(&exe)
                .args([CHILD_VARIANT, variant])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .expect("a child starts")
        })
        .collect();
    let ready = children.iter_mut().all(|child| {
        let mut line = String::new();
        let out = child.stdout.as_mut().expect("piped");
        std::io::BufReader::new(out).read_line(&mut line).is_ok() && line.trim() == "ready"
    });
    if !ready {
        for child in &mut children {
            let _ = child.kill();
            let _ = child.wait();
        }
        panic!("a child of variants-apart did not get ready");
    }
    Prepared::Processes(children)
}

/// Tells each child to compile, and waits until every one has exited.
fn compile_apart(prepared: Prepared) -> usize {
    use std::io::Write;
    let Prepared::Processes(mut children) = prepared else {
        unreachable!("set up as processes")
    };
    for child in &mut children {
        let stdin = child.stdin.as_mut().expect("piped");
        let _ = stdin.write_all(b"go\n").and_then(|()| stdin.flush());
    }
    // Every child is waited for before any failure is reported.
    let statuses: Vec<_> = children.iter_mut().map(|child| child.wait()).collect();
    for status in &statuses {
        let status = status.as_ref().expect("the child runs");
        assert!(status.success(), "a child failed: {status}");
    }
    statuses.len()
}

/// The child's side of `variants-apart` ([`CHILD_VARIANT`]).
fn child_variant(variant: &str) -> ! {
    use std::io::{BufRead, Write};
    let project = refdoc::generate_variants(&Spec::REFERENCE);
    let variant = Name::new(variant).expect("a variant's name");
    let compile = || {
        let world = project.world(BuildMode::Build);
        let compiled = folio::compile(&world, Target::Pdf, Some(&variant)).expect("not cancelled");
        std::hint::black_box(compiled);
        world
    };
    // Warmed up as the parent's process is before it times a scenario.
    drop(compile());
    println!("ready");
    std::io::stdout().flush().expect("the parent listens");
    let mut line = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut line)
        .expect("the parent says go");
    let world = compile();
    // Exits with the world alive: tearing it down is not the build's time.
    std::mem::forget(world);
    std::process::exit(0)
}

/// Compiles every variant of a project in a fresh world, in parallel.
fn compile_variants(prepared: Prepared) -> usize {
    let Prepared::Project(project) = prepared else {
        unreachable!("set up as a project")
    };
    let world = project.world(BuildMode::Build);
    folio::compile_all(&world)
        .into_iter()
        .map(|output| {
            output
                .result
                .expect("not cancelled")
                .output
                .map_or(0, |bytes| bytes.len())
        })
        .sum()
}

/// The reference document, to compile in a fresh world.
fn reference_project() -> Prepared {
    Prepared::Project(refdoc::generate(&Spec::REFERENCE))
}

/// The reference document, compiled, with a one-word edit to make.
fn reference_word_edit() -> Prepared {
    compiled(refdoc::generate(&Spec::REFERENCE), Edit::word)
}

/// The reference document, compiled, with a stylesheet edit to make.
fn reference_style_edit() -> Prepared {
    compiled(refdoc::generate(&Spec::REFERENCE), Edit::style)
}

/// The bounds of the preview after an edit: the M1 exit check of SPEC §15,
/// the preview updated within 80 ms of an edit. The edits here may reflow
/// the pages after them, so the 30 ms target of §14.1 for an edit inside
/// one paragraph does not apply.
const PREVIEW: Bounds = Bounds {
    source: "preview within 80 ms of an edit: M1 exit (§15)",
    target: None,
    limit: Duration::from_millis(80),
    gated: false,
};

/// The bounds of a warm full compile (SPEC §14.1).
const WARM_FULL: Bounds = Bounds {
    source: "warm full compile (§14.1), the world's caches empty",
    target: Some(Duration::from_millis(400)),
    limit: Duration::from_secs(1),
    gated: false,
};

/// One frame at 60 frames a second (SPEC §14.1).
const FRAME: Duration = Duration::from_micros(16_667);

/// The live scenarios' lessons, each kept once its first run made it.
#[derive(Default)]
struct Live {
    animation: Option<Box<AnimationFrames>>,
    region: Option<Box<RegionFrames>>,
    /// The same region in the lesson padded to [`LONG_DECK`] slides.
    region_long: Option<Box<RegionFrames>>,
    step: Option<Box<StepFrames>>,
    slider: Option<Box<SliderFrames>>,
}

thread_local! {
    /// The live scenarios' lesson, kept from one run to the next: each run
    /// draws one frame of a run that goes on, as a presentation does,
    /// rather than compiling the lesson again ([`animation_frames`],
    /// [`region_frames`]). `main` drops it once the scenarios have run.
    static LIVE: std::cell::RefCell<Live> = std::cell::RefCell::new(Live::default());
}

/// The lesson's animated slide, compiled and warmed by its first use (SPEC
/// §10.3, #1307).
fn animation_frames() -> Prepared {
    let kept = LIVE.with(|live| live.borrow_mut().animation.take());
    Prepared::Animation(kept.unwrap_or_else(|| Box::new(AnimationFrames::new())))
}

/// Draws the animation's next frame, and keeps the lesson for the next
/// run.
fn animation_frame(prepared: Prepared) -> usize {
    let Prepared::Animation(mut frames) = prepared else {
        unreachable!("set up as the lesson's animated slide")
    };
    let bytes = frames.frame();
    LIVE.with(|live| live.borrow_mut().animation = Some(frames));
    bytes
}

/// The lesson's live region, compiled and warmed by its first use (SPEC
/// §10.6, #1307).
fn region_frames() -> Prepared {
    let kept = LIVE.with(|live| live.borrow_mut().region.take());
    Prepared::Region(kept.unwrap_or_else(|| Box::new(RegionFrames::new())))
}

/// Renders the region at its next values, and keeps the lesson for the
/// next run.
fn region_frame(prepared: Prepared) -> usize {
    let Prepared::Region(mut frames) = prepared else {
        unreachable!("set up as the lesson's live region")
    };
    let bytes = frames.frame();
    LIVE.with(|live| live.borrow_mut().region = Some(frames));
    bytes
}

/// The slides of the padded lesson of `live-region-long`.
const LONG_DECK: usize = 80;

/// The lesson's live region in the lesson padded to [`LONG_DECK`] slides,
/// compiled and warmed by its first use (SPEC §10.6, #1396).
fn long_region_frames() -> Prepared {
    let kept = LIVE.with(|live| live.borrow_mut().region_long.take());
    Prepared::Region(
        kept.unwrap_or_else(|| Box::new(RegionFrames::of(&live_budget::padded_lesson(LONG_DECK)))),
    )
}

/// Renders the padded lesson's region at its next values, and keeps the
/// lesson for the next run.
fn long_region_frame(prepared: Prepared) -> usize {
    let Prepared::Region(mut frames) = prepared else {
        unreachable!("set up as the padded lesson's live region")
    };
    let bytes = frames.frame();
    LIVE.with(|live| live.borrow_mut().region_long = Some(frames));
    bytes
}

/// A second of the lesson's animation: sixty frames back to back, at 60
/// frames a second (SPEC §14.1, #1310).
fn animation_second(prepared: Prepared) -> usize {
    let Prepared::Animation(mut frames) = prepared else {
        unreachable!("set up as the lesson's animated slide")
    };
    let bytes = (0..60).map(|_| frames.frame()).sum();
    LIVE.with(|live| live.borrow_mut().animation = Some(frames));
    bytes
}

/// The lesson presented with every slide laid out ahead (SPEC §14.1,
/// #1310): the runs step through the deck from its first step, each
/// step's views painted for the first time on the first pass.
fn step_frames() -> Prepared {
    let kept = LIVE.with(|live| live.borrow_mut().step.take());
    Prepared::Step(kept.unwrap_or_else(|| Box::new(StepFrames::new())))
}

/// Moves to the next step, and keeps the lesson for the next run.
fn next_step(prepared: Prepared) -> usize {
    let Prepared::Step(mut frames) = prepared else {
        unreachable!("set up as the lesson presented")
    };
    let bytes = frames.step();
    LIVE.with(|live| live.borrow_mut().step = Some(frames));
    bytes
}

/// The lesson's slider, pressed and moved once (SPEC §14.1, #1310).
fn slider_frames() -> Prepared {
    let kept = LIVE.with(|live| live.borrow_mut().slider.take());
    Prepared::Slider(kept.unwrap_or_else(|| Box::new(SliderFrames::new())))
}

/// Drags the slider to its next value, and keeps the lesson for the next
/// run.
fn slider_move(prepared: Prepared) -> usize {
    let Prepared::Slider(mut frames) = prepared else {
        unreachable!("set up as the lesson's slider")
    };
    let bytes = frames.frame();
    LIVE.with(|live| live.borrow_mut().slider = Some(frames));
    bytes
}

/// The generated exam paper of the benchmarks, to compile in a fresh world.
fn paper_project() -> Prepared {
    Prepared::Project(refdoc::generate_paper(refdoc::PAPER_QUESTIONS))
}

/// Compiles a generated exam paper and its mark scheme one after the other
/// in a fresh CI world, which runs the leak check in each compile (SPEC
/// §6.4), as `compile_paper` of the instruction-count benchmarks does.
fn compile_paper(prepared: Prepared) -> usize {
    let Prepared::Project(project) = prepared else {
        unreachable!("set up as a project")
    };
    let world = project.world(BuildMode::Ci);
    let mut size = 0;
    for variant in refdoc::PAPER_VARIANTS {
        let variant = Name::new(variant).expect("a name");
        let compiled = folio::compile(&world, Target::Pdf, Some(&variant)).expect("not cancelled");
        size += compiled.output.map_or(0, |bytes| bytes.len());
    }
    size
}

/// Runs a workload of [`targets`]; what it leaves is dropped after its
/// time is taken.
fn run_timed(prepared: Prepared) -> usize {
    let Prepared::Timed(timed) = prepared else {
        unreachable!("set up as a workload")
    };
    defer_drop(timed());
    1
}

/// The argument that runs this binary as the child of `cold-full`, followed
/// by the project's directory ([`targets::build_from_disk`]).
const CHILD_COLD: &str = "--child-cold";

/// The reference document on disk, to be built by a process of its own.
fn cold_process() -> Prepared {
    let dir = tempfile::tempdir().expect("a temporary directory");
    targets::write_project(&refdoc::generate(&Spec::REFERENCE), dir.path());
    let exe = std::env::current_exe().expect("this binary's path");
    Prepared::Timed(Box::new(move || {
        let status = std::process::Command::new(exe)
            .arg(CHILD_COLD)
            .arg(dir.path())
            .status()
            .expect("the child starts");
        assert!(status.success(), "the child failed: {status}");
        Box::new(dir)
    }))
}

/// The bounds of a structural edit (SPEC §14.1).
const STRUCTURAL: Bounds = Bounds {
    source: "structural visual edit (§14.1), in the core",
    target: Some(Duration::from_millis(50)),
    limit: Duration::from_millis(120),
    gated: false,
};

/// The bounds of an Office export (SPEC §14.1).
const EXPORT: Bounds = Bounds {
    source: "DOCX or PPTX export, warm (§14.1)",
    target: Some(Duration::from_millis(150)),
    limit: Duration::from_millis(500),
    gated: false,
};

/// The scenarios of [`targets`].
fn target_scenarios() -> Vec<Scenario> {
    let scenario = |name, what, bounds, setup| Scenario {
        name,
        what,
        bounds,
        setup,
        run: run_timed,
    };
    vec![
        scenario(
            "structural-question",
            "the acceptance exam in the editor, a question inserted, to its pages, carets and handles",
            Some(STRUCTURAL),
            || Prepared::Timed(targets::insert_question()),
        ),
        scenario(
            "structural-figure",
            "100 pages in the editor, a figure dragged past a paragraph, to their pages, carets and handles",
            Some(STRUCTURAL),
            || Prepared::Timed(targets::drag_figure()),
        ),
        scenario(
            "reflow-first",
            "100 pages, a paragraph inserted near the start, to the display list of its page",
            Some(Bounds {
                source: "edit that reflows, to the first visible page (§14.1)",
                target: Some(Duration::from_millis(150)),
                limit: Duration::from_millis(600),
                gated: false,
            }),
            || Prepared::Timed(targets::reflow()),
        ),
        scenario(
            "rebalance",
            "a word added in a balanced column set, the page stage alone",
            Some(Bounds {
                source: "re-balance of one column set (§14.1)",
                target: Some(Duration::from_millis(2)),
                limit: Duration::from_millis(10),
                gated: false,
            }),
            || Prepared::Timed(targets::rebalance()),
        ),
        scenario(
            "columns-edit",
            "the same word, every stage from the edit to the pages",
            None,
            || Prepared::Timed(targets::column_edit()),
        ),
        scenario(
            "cold-full",
            "100 pages from disk to a PDF on disk in a new process, from its start to its exit",
            Some(Bounds {
                source: "cold full compile (§14.1), fonts cached",
                target: Some(Duration::from_millis(1500)),
                limit: Duration::from_secs(4),
                gated: false,
            }),
            cold_process,
        ),
        scenario(
            "docx-export",
            "100 pages, open and laid out, exported to Word for the first time",
            Some(EXPORT),
            || Prepared::Timed(targets::export_docx(true)),
        ),
        scenario(
            "docx-full",
            "100 pages to Word in a fresh world in a warm process",
            None,
            || Prepared::Timed(targets::export_docx(false)),
        ),
        scenario(
            "pptx-export",
            "a deck of 40 slides, open and laid out, exported to PowerPoint for the first time",
            Some(EXPORT),
            || Prepared::Timed(targets::export_pptx(true)),
        ),
        scenario(
            "pptx-full",
            "the same deck to PowerPoint in a fresh world in a warm process",
            None,
            || Prepared::Timed(targets::export_pptx(false)),
        ),
    ]
}

/// The name `--only` gives the measurement of peak memory.
const MEMORY_NAME: &str = "memory";

/// The argument that runs this binary as a child of `memory`: it goes
/// through [`targets::editing_session`] and prints the most bytes the
/// process has held after each part.
const CHILD_MEMORY: &str = "--child-memory";

/// The sessions `memory` measures, at most: their peaks differ little.
const MEMORY_RUNS: usize = 3;

/// The target and the limit of the core process's peak memory (SPEC
/// §14.1), in megabytes.
const MEMORY: (f64, f64) = (300.0, 600.0);

/// Runs the editing session in `runs` processes, one after another, and
/// prints the most memory they held after each part.
fn report_memory(runs: usize) {
    if targets::peak_memory().is_none() {
        println!("peak memory: not run: needs Linux's /proc");
        return;
    }
    let exe = std::env::current_exe().expect("this binary's path");
    let mut parts: Vec<Vec<f64>> = vec![Vec::new(); targets::SESSION.len()];
    for _ in 0..runs {
        let out = std::process::Command::new(&exe)
            .arg(CHILD_MEMORY)
            .stderr(std::process::Stdio::inherit())
            .output()
            .expect("the child starts");
        assert!(out.status.success(), "the child failed: {}", out.status);
        let text = String::from_utf8(out.stdout).expect("numbers");
        let peaks: Vec<f64> = text
            .lines()
            .map(|line| line.parse::<f64>().expect("a number of bytes") / 1e6)
            .collect();
        assert_eq!(peaks.len(), parts.len(), "a peak after each part");
        for (part, peak) in parts.iter_mut().zip(peaks) {
            part.push(peak);
        }
    }
    let largest = |part: &[f64]| part.iter().copied().fold(0.0, f64::max);
    let by_part: Vec<String> = targets::SESSION
        .iter()
        .zip(&parts)
        .map(|(name, part)| format!("{name} {:.0} MB", largest(part)))
        .collect();
    let peak = largest(parts.last().expect("a part"));
    let (target, limit) = MEMORY;
    let status = if peak > limit {
        "over limit (release criterion)"
    } else if peak > target {
        "over target"
    } else {
        "ok"
    };
    println!(
        "peak memory of an editing session on the reference document, the largest of {runs} \
         processes: {peak:.0} MB, target {target:.0} MB, limit {limit:.0} MB: {status}, core \
         process (§14.1); after each part: {}",
        by_part.join(", ")
    );
}

fn scenarios() -> Vec<Scenario> {
    let mut all = compile_scenarios();
    all.extend(target_scenarios());
    all
}

/// The scenarios of compiles, the preview and the live target.
fn compile_scenarios() -> Vec<Scenario> {
    vec![
        Scenario {
            name: "m0-exit",
            what: "10 pages, full compile in a fresh world",
            bounds: Some(Bounds {
                source: "M0 exit (§15)",
                target: None,
                limit: Duration::from_millis(200),
                gated: true,
            }),
            setup: || Prepared::Project(refdoc::generate(&Spec::M0_EXIT)),
            run: compile_fresh,
        },
        Scenario {
            name: "reference-full",
            what: "100 pages, full compile in a fresh world in a warm process",
            bounds: Some(WARM_FULL),
            setup: reference_project,
            run: compile_fresh,
        },
        Scenario {
            name: "reference-edit",
            what: "100 pages, a one-word edit in the middle, to PDF",
            bounds: Some(Bounds {
                source: "edit that reflows (§14.1)",
                target: None,
                limit: Duration::from_millis(600),
                gated: false,
            }),
            setup: reference_word_edit,
            run: recompile_after_edit,
        },
        Scenario {
            name: "preview-edit",
            what: "100 pages, a one-word edit in the middle, to the pages",
            bounds: Some(PREVIEW),
            setup: reference_word_edit,
            run: preview_after_edit,
        },
        Scenario {
            name: "watch-edit",
            what: "the acceptance exam in `folio watch`, an edit on disk to changed display lists",
            bounds: Some(Bounds {
                gated: true,
                ..PREVIEW
            }),
            setup: watching,
            run: watch_after_edit,
        },
        Scenario {
            name: "watch-paint",
            what: "the acceptance exam in `folio watch`, an edit on disk to the completed canvas",
            bounds: Some(Bounds {
                gated: true,
                ..PREVIEW
            }),
            setup: painting,
            run: paint_after_edit,
        },
        Scenario {
            name: "watch-image",
            what: "a page with a 4 MB photograph in `folio watch`, an edit on disk to its decoded list",
            bounds: Some(PREVIEW),
            setup: watching_image,
            run: watch_image_after_edit,
        },
        Scenario {
            name: "check-edit",
            what: "100 pages, a one-word edit in the middle, checked without emit",
            bounds: None,
            setup: reference_word_edit,
            run: check_after_edit,
        },
        Scenario {
            name: "stylesheet-edit",
            what: "100 pages, the body's font size changed, to PDF",
            bounds: Some(Bounds {
                source: "stylesheet edit (§14.1)",
                target: Some(Duration::from_millis(400)),
                limit: Duration::from_secs(1),
                gated: false,
            }),
            setup: reference_style_edit,
            run: recompile_after_edit,
        },
        Scenario {
            name: "paper",
            what: "the generated exam paper and its mark scheme, leak check on, in a fresh world",
            bounds: None,
            setup: paper_project,
            run: compile_paper,
        },
        Scenario {
            name: "paper-preview",
            what: "the paper (two variants in a group), a one-word edit, to the exam's pages",
            bounds: None,
            setup: paper_word_edit,
            run: paper_preview_after_edit,
        },
        Scenario {
            name: "paper-check",
            what: "the paper, a one-word edit, the exam checked with its group paired",
            bounds: None,
            setup: paper_word_edit,
            run: paper_check_after_edit,
        },
        Scenario {
            name: "paper-sibling",
            what: "the paper, a one-word edit, the mark scheme's document, which pairing reads",
            bounds: None,
            setup: paper_word_edit,
            run: paper_sibling_after_edit,
        },
        Scenario {
            name: "variants-one",
            what: "100 pages and answers, the teacher variant of three, in a fresh world",
            bounds: None,
            setup: || Prepared::Project(refdoc::generate_variants(&Spec::REFERENCE)),
            run: compile_one_variant,
        },
        Scenario {
            name: "variants-apart",
            what: "100 pages and answers, each of the three variants in a process of its own, at once",
            bounds: None,
            setup: apart_processes,
            run: compile_apart,
        },
        Scenario {
            name: "variants-three",
            what: "100 pages and answers, three variants in parallel, in a fresh world",
            bounds: None,
            setup: || Prepared::Project(refdoc::generate_variants(&Spec::REFERENCE)),
            run: compile_variants,
        },
        Scenario {
            name: "live-animate",
            what: "the lesson's animated slide, a frame: projectile and graph at a time, redrawn, encoded",
            bounds: Some(Bounds {
                source: "continuous animation (§14.1), 60 frames a second",
                target: Some(FRAME),
                limit: Duration::from_micros(33_333),
                gated: false,
            }),
            setup: animation_frames,
            run: animation_frame,
        },
        Scenario {
            name: "live-region",
            what: "the lesson's live region at a new slider value: rendered, composed, encoded",
            bounds: Some(Bounds {
                source: "live input (§14.1), in process",
                target: Some(FRAME),
                limit: FRAME * 3,
                gated: false,
            }),
            setup: region_frames,
            run: region_frame,
        },
        Scenario {
            name: "live-region-long",
            what: "the same in the lesson padded to 80 slides, which should cost no more (#1396)",
            bounds: Some(Bounds {
                source: "live input (§14.1), in process",
                target: Some(FRAME),
                limit: FRAME * 3,
                gated: false,
            }),
            setup: long_region_frames,
            run: long_region_frame,
        },
        Scenario {
            name: "live-step",
            what: "the lesson presented, every step laid out ahead: the next step moved to and painted",
            bounds: Some(Bounds {
                source: "next step on screen (§14.1), in process",
                target: Some(FRAME),
                limit: FRAME * 2,
                gated: false,
            }),
            setup: step_frames,
            run: next_step,
        },
        Scenario {
            name: "live-second",
            what: "the lesson's animated slide, sixty frames back to back: a second at 60 fps",
            bounds: Some(Bounds {
                source: "continuous animation (§14.1), 60 frames in a second",
                target: Some(Duration::from_secs(1)),
                limit: Duration::from_secs(2),
                gated: false,
            }),
            setup: animation_frames,
            run: animation_second,
        },
        Scenario {
            name: "live-slider",
            what: "the lesson's slider dragged to a new value: session, region, page painted, encoded",
            bounds: Some(Bounds {
                source: "live input (§14.1), in process",
                target: Some(FRAME),
                limit: FRAME * 3,
                gated: false,
            }),
            setup: slider_frames,
            run: slider_move,
        },
    ]
}

/// The target of three variants built at once against three single-variant
/// builds in processes of their own at once on the same machine (SPEC
/// §14.1, D-859-1, D-859-2): what sharing work between variants must at
/// least make up for on that machine.
const VARIANTS_TARGET: f64 = 1.2;
/// The limit of three variants against one (SPEC §14.1).
const VARIANTS_LIMIT: f64 = 2.0;

/// The stages of a build, in pipeline order, that [`stage_times`] times.
const STAGES: [&str; 8] = [
    "edit", "evaluate", "document", "style", "text", "lines", "pages", "emit",
];

/// Runs a build's queries one after another, each finding the ones before
/// it memoised, and returns how long each took, in the order of
/// [`STAGES`]: applying the edit (parsing the file again and matching its
/// node identities; nothing for a fresh world, where parsing is part of
/// evaluation), then `evaluate`, `document`, `styles`, `text` (with the
/// fonts), `lines`, `pages`, and the rest of `compile`: the PDF and the
/// build's checks.
fn stage_times(prepared: Prepared) -> [Duration; STAGES.len()] {
    fn time<T>(f: impl FnOnce() -> T) -> Duration {
        let start = Instant::now();
        std::hint::black_box(f());
        start.elapsed()
    }
    let (world, edit) = match prepared {
        Prepared::Project(project) => (project.world(BuildMode::Build), Duration::ZERO),
        Prepared::Compiled(mut world, edit) => {
            let took = time(|| apply(&edit, &mut world));
            (*world, took)
        }
        Prepared::Watching(_)
        | Prepared::Painting(_)
        | Prepared::Processes(_)
        | Prepared::Animation(_)
        | Prepared::Region(_)
        | Prepared::Step(_)
        | Prepared::Slider(_)
        | Prepared::Timed(_) => {
            unreachable!("stages are timed on worlds")
        }
    };
    let target = Target::Pdf;
    [
        edit,
        time(|| folio::evaluate(&world, None).expect("not cancelled")),
        time(|| folio::document(&world, None).expect("not cancelled")),
        time(|| folio::styles(&world, target, None).expect("not cancelled")),
        time(|| folio::text(&world, target, None).expect("not cancelled")),
        time(|| folio::lines(&world, target, None).expect("not cancelled")),
        time(|| folio::pages(&world, target, None).expect("not cancelled")),
        time(|| folio::compile(&world, target, None).expect("not cancelled")),
    ]
}

/// A scenario whose timed runs have taken this long stops before it has
/// made all its iterations, once it has made [`FEWEST_RUNS`], unless
/// `--iterations` asks for them.
const LONG_ENOUGH: Duration = Duration::from_secs(20);

/// The runs a slow scenario makes at least ([`LONG_ENOUGH`]).
const FEWEST_RUNS: usize = 5;

/// The interval between keystrokes of the typing scenario.
const KEYSTROKE: Duration = Duration::from_millis(100);

/// What the typing scenario types.
const TYPED: &str = "The pendulum swings with a constant period. ";

/// Types `keystrokes` characters of [`TYPED`] into a compiled reference
/// document, one every [`KEYSTROKE`], at the start of a paragraph in its
/// middle; returns how long each took from the edit to the pages.
fn typing(keystrokes: usize) -> Vec<Duration> {
    let Prepared::Compiled(mut world, edit) = reference_word_edit() else {
        unreachable!("set up as a compiled world")
    };
    preview(&world);
    let mut at = edit.range.start;
    let mut next = Instant::now();
    TYPED
        .chars()
        .cycle()
        .take(keystrokes)
        .map(|c| {
            std::thread::sleep(next.saturating_duration_since(Instant::now()));
            next = Instant::now() + KEYSTROKE;
            let start = Instant::now();
            let mut buf = [0; 4];
            world
                .edit_source(&edit.path, at..at, c.encode_utf8(&mut buf))
                .expect("a valid edit");
            std::hint::black_box(preview(&world));
            let took = start.elapsed();
            at += c.len_utf8();
            took
        })
        .collect()
}

/// The name `--only` gives the typing fast path's measurement.
const TYPING_FAST_NAME: &str = "typing-fast";

/// The editor's typing target (SPEC §14.1): the core returns the edited
/// paragraph's display list within 5 ms, 10 ms at most.
const TYPING_FAST: Bounds = Bounds {
    source: "editor typing: core returns the edited paragraph's display list (§14.1)",
    target: Some(Duration::from_millis(5)),
    limit: Duration::from_millis(10),
    gated: false,
};

/// Types `keystrokes` characters of [`TYPED`] into a compiled reference
/// document as the editor does (SPEC §12.4, #147): each through the typing
/// fast path ([`folio::typing::Typist`]), timed from the edit to the
/// encoded display list of the page it sets again; then, outside the
/// timing, the edit made to the world, the full compile of the preview
/// path and the typist settled on it. Returns each keystroke's time, how
/// many took the fast path and the median time of making the edit to the
/// world, which the host does once the page is on its way to the screen.
fn typing_fast(keystrokes: usize) -> (Vec<Duration>, usize, Duration) {
    let Prepared::Compiled(mut world, edit) = reference_word_edit() else {
        unreachable!("set up as a compiled world")
    };
    preview(&world);
    let clock = folio::layout::SystemClock::new();
    let mut typist = folio::typing::Typist::new(Target::Pdf, None);
    typist.settle(&world).expect("not cancelled");
    let mut at = edit.range.start;
    let mut fast = 0;
    let mut commits = Vec::new();
    let times = TYPED
        .chars()
        .cycle()
        .take(keystrokes)
        .map(|c| {
            let start = Instant::now();
            let mut buf = [0; 4];
            let typed = typist
                .type_text(&world, &edit.path, at..at, c.encode_utf8(&mut buf), &clock)
                .expect("a valid edit");
            if let Ok(page) = &typed.page {
                std::hint::black_box(wire::encode(&page.list));
                fast += 1;
            }
            let took = start.elapsed();
            let commit = Instant::now();
            typist.commit(&mut world, typed).expect("a valid edit");
            commits.push(commit.elapsed());
            at += c.len_utf8();
            preview(&world);
            typist.settle(&world).expect("not cancelled");
            took
        })
        .collect();
    commits.sort();
    (times, fast, percentile(&commits, 50))
}

/// Runs [`typing_fast`] and prints its line.
fn report_typing_fast(keystrokes: usize) {
    let (mut times, fast, commit) = typing_fast(keystrokes);
    times.sort();
    let bounds = TYPING_FAST;
    let p95 = percentile(&times, 95);
    println!(
        "typing, fast path: {keystrokes} characters, {fast} on the fast path, edit to the page's \
         encoded display list: median {}, p95 {}, max {}, target {}, limit {}: {}, {}; \
         the edit then made to the world: median {}",
        ms(percentile(&times, 50)),
        ms(p95),
        ms(*times.last().expect("a keystroke")),
        ms(bounds.target.expect("a target")),
        ms(bounds.limit),
        status(p95, bounds),
        bounds.source,
        ms(commit),
    );
}

/// The `p`-th percentile of sorted durations, by the nearest rank.
fn percentile(sorted: &[Duration], p: usize) -> Duration {
    let rank = (sorted.len() * p).div_ceil(100).max(1);
    sorted[rank - 1]
}

fn ms(d: Duration) -> String {
    format!("{:.1} ms", d.as_secs_f64() * 1000.0)
}

/// Whether the 95th percentile is within its bounds, as a status.
fn status(p95: Duration, bounds: Bounds) -> &'static str {
    match (p95 > bounds.limit, bounds.gated) {
        (false, _) if bounds.target.is_some_and(|t| p95 > t) => "over target",
        (false, _) => "ok",
        (true, true) => "FAILED",
        (true, false) => "over limit (release criterion)",
    }
}

/// Prints the reference document's page count and the threads the
/// scenarios run on.
fn print_reference() {
    let reference = refdoc::generate(&Spec::REFERENCE);
    let world = reference.world(BuildMode::Build);
    println!(
        "reference document: {} pages (meant for {}), {} threads",
        // Tolerant here, so that the M0 exit check still runs when the
        // reference document cannot be laid out.
        folio::pages(&world, Target::Pdf, None)
            .expect("not cancelled")
            .map_or(0, |pages| pages.pages.len()),
        Spec::REFERENCE.pages,
        std::thread::available_parallelism().map_or(1, |n| n.get())
    );
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some(CHILD_VARIANT) {
        child_variant(args.get(2).map_or("", String::as_str));
    }
    if args.get(1).map(String::as_str) == Some(CHILD_COLD) {
        targets::build_from_disk(Path::new(args.get(2).map_or("", String::as_str)));
        return ExitCode::SUCCESS;
    }
    if args.get(1).map(String::as_str) == Some(CHILD_MEMORY) {
        targets::editing_session(&Spec::REFERENCE, |_| {
            println!("{}", targets::peak_memory().expect("Linux's /proc"));
        });
        return ExitCode::SUCCESS;
    }
    let mut iterations = 20;
    // Whether `--iterations` was given: then every scenario makes them all.
    let mut all_iterations = false;
    let mut keystrokes = 40;
    let mut check = false;
    let mut only: Vec<String> = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let count = match arg.as_str() {
            "--check" => {
                check = true;
                continue;
            }
            "--only" => {
                match args.next() {
                    Some(name) => only.push(name),
                    None => {
                        eprintln!("--only needs a scenario's name");
                        return ExitCode::from(2);
                    }
                }
                continue;
            }
            "--iterations" => {
                all_iterations = true;
                &mut iterations
            }
            "--keystrokes" => &mut keystrokes,
            _ => {
                eprintln!(
                    "usage: folio-wall [--iterations N] [--keystrokes N] [--check] [--only SCENARIO]..."
                );
                return ExitCode::from(2);
            }
        };
        match args.next().and_then(|n| n.parse().ok()) {
            Some(n) if n > 0 => *count = n,
            _ => {
                eprintln!("{arg} needs a positive number");
                return ExitCode::from(2);
            }
        }
    }
    if cfg!(debug_assertions) {
        eprintln!("warning: an unoptimised build; run with `cargo run --release`");
    }
    let mut known: Vec<&str> = scenarios().iter().map(|s| s.name).collect();
    known.extend([TYPING_FAST_NAME, MEMORY_NAME]);
    if let Some(name) = only.iter().find(|name| !known.contains(&name.as_str())) {
        eprintln!(
            "no scenario `{name}`; the scenarios are {}",
            known.join(", ")
        );
        return ExitCode::from(2);
    }
    if only.is_empty() {
        print_reference();
    }

    println!(
        "\n{:<19} {:>10} {:>10} {:>10} {:>10}  status",
        "scenario", "median", "p95", "target", "limit"
    );
    let mut failed = false;
    let mut p95s = Vec::new();
    let painted =
        (only.is_empty() || only.iter().any(|name| name == "watch-paint")) && playwright();
    for scenario in scenarios() {
        if !only.is_empty() && !only.iter().any(|name| name == scenario.name) {
            continue;
        }
        if scenario.name == "watch-paint" && !painted {
            println!(
                "{:<19} not run: needs Node.js with Playwright and its Chromium",
                scenario.name
            );
            continue;
        }
        (scenario.run)((scenario.setup)());
        bury();
        let mut times: Vec<Duration> = Vec::new();
        while times.len() < iterations
            && (all_iterations
                || times.len() < FEWEST_RUNS
                || times.iter().sum::<Duration>() < LONG_ENOUGH)
        {
            let prepared = (scenario.setup)();
            let start = Instant::now();
            std::hint::black_box((scenario.run)(prepared));
            times.push(start.elapsed());
            bury();
        }
        if times.len() < iterations {
            println!("{}: slow, so run {} times", scenario.name, times.len());
        }
        times.sort();
        let p95 = percentile(&times, 95);
        p95s.push((scenario.name, p95));
        let (target, limit, status, source) = match scenario.bounds {
            Some(bounds) => {
                failed |= p95 > bounds.limit && bounds.gated;
                (
                    bounds.target.map_or_else(|| "-".into(), ms),
                    ms(bounds.limit),
                    status(p95, bounds),
                    bounds.source,
                )
            }
            None => ("-".into(), "-".into(), "reported", "no bounds of its own"),
        };
        println!(
            "{:<19} {:>10} {:>10} {target:>10} {limit:>10}  {status}: {}, {source}",
            scenario.name,
            ms(percentile(&times, 50)),
            ms(p95),
            scenario.what,
        );
    }
    // The live scenarios' lessons are kept between their runs; nothing
    // after the scenarios shares the process with them.
    LIVE.with(|live| *live.borrow_mut() = Live::default());
    // With `--only`, the scenarios chosen are the whole report;
    // `typing-fast` is the typing fast path's measurement alone.
    if !only.is_empty() {
        if only.iter().any(|name| name == TYPING_FAST_NAME) {
            report_typing_fast(keystrokes);
        }
        if only.iter().any(|name| name == MEMORY_NAME) {
            report_memory(iterations.min(MEMORY_RUNS));
        }
        return if check && failed {
            ExitCode::FAILURE
        } else {
            ExitCode::SUCCESS
        };
    }
    let p95_of = |name| {
        p95s.iter()
            .find(|(n, _)| *n == name)
            .map(|(_, d)| d.as_secs_f64())
            .expect("a scenario of that name")
    };
    let target_ratio = p95_of("variants-three") / p95_of("variants-apart");
    let limit_ratio = p95_of("variants-three") / p95_of("variants-one");
    let ratio_status = if limit_ratio > VARIANTS_LIMIT {
        "over limit (release criterion)"
    } else if target_ratio > VARIANTS_TARGET {
        "over target"
    } else {
        "ok"
    };
    println!(
        "three variants against three single-variant builds apart, at once (p95): \
         {target_ratio:.2}×, target {VARIANTS_TARGET}×; against one variant: {limit_ratio:.2}×, \
         limit {VARIANTS_LIMIT}×: {ratio_status} (§14.1, D-859-2)"
    );

    let columns: [(&str, Setup); 3] = [
        ("full", reference_project),
        ("word edit", reference_word_edit),
        ("style edit", reference_style_edit),
    ];
    println!("\nstages of the reference document's PDF build, median / p95:");
    print!("{:<10}", "stage");
    for (name, _) in &columns {
        print!(" {name:>23}");
    }
    println!();
    let timed: Vec<Vec<[Duration; STAGES.len()]>> = columns
        .iter()
        .map(|(_, setup)| {
            stage_times(setup());
            (0..iterations).map(|_| stage_times(setup())).collect()
        })
        .collect();
    let cell = |runs: &[[Duration; STAGES.len()]], stage: Option<usize>| {
        let mut times: Vec<Duration> = runs
            .iter()
            .map(|run| stage.map_or_else(|| run.iter().sum(), |i| run[i]))
            .collect();
        times.sort();
        format!(
            "{} / {}",
            ms(percentile(&times, 50)),
            ms(percentile(&times, 95))
        )
    };
    for (i, stage) in STAGES.iter().enumerate() {
        print!("{stage:<10}");
        for runs in &timed {
            print!(" {:>23}", cell(runs, Some(i)));
        }
        println!();
    }
    print!("{:<10}", "total");
    for runs in &timed {
        print!(" {:>23}", cell(runs, None));
    }
    println!();
    println!("(the preview path is every stage but emit; emit includes the build's checks)");

    let mut times = typing(keystrokes);
    times.sort();
    let bounds = PREVIEW;
    let p95 = percentile(&times, 95);
    println!(
        "\ntyping: {keystrokes} characters, one every {} ms, edit to pages: median {}, p95 {}, \
         max {}, limit {}: {}, {}",
        KEYSTROKE.as_millis(),
        ms(percentile(&times, 50)),
        ms(p95),
        ms(*times.last().expect("a keystroke")),
        ms(bounds.limit),
        status(p95, bounds),
        bounds.source,
    );

    report_typing_fast(keystrokes);
    report_memory(iterations.min(MEMORY_RUNS));

    if check && failed {
        eprintln!("a gated scenario exceeded its limit");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
