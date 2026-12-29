//! `#video`: an online video on a live slide (SPEC §13.10).

use std::time::Duration;

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{
    Body, ContentKind, Control, ElementKind, ElementSchema, Embed, Event, FallbackPiece, FieldDecl,
    FieldType, Instance, Key, LintDiagnostic, Name, PointerKind, RuntimeBehaviour,
    RuntimeSignature, Scalar, StateBlob, StaticFallback, Target, Trigger, Value, View,
};

use crate::source::Source;
use crate::{VIDEO, name};

/// The behaviour of a video.
///
/// Its state is one byte: [`IDLE`], [`PLAYING`] or [`PAUSED`]. It holds no
/// place in the video, which the window's player keeps.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub struct Video;

/// Not started, or played to its end: its poster is shown.
const IDLE: u8 = 0;
const PLAYING: u8 = 1;
const PAUSED: u8 = 2;

/// The states that stylesheets address.
pub(crate) fn states() -> Vec<Name> {
    vec![name("playing"), name("paused")]
}

/// The schema of `#video`.
pub(crate) fn schema() -> ElementSchema {
    let optional = |field: &str, ty| FieldDecl::with_default(name(field), ty, Value::None);
    let mut schema = ElementSchema::new(name(VIDEO), ElementKind::Block);
    schema.fields = [
        FieldDecl::required(name("url"), FieldType::Str),
        optional("alt", FieldType::Str),
        optional("poster", FieldType::Str),
        optional("from", FieldType::Duration),
        optional("to", FieldType::Duration),
        optional("start", FieldType::Start),
    ]
    .into_iter()
    .collect();
    schema.positional = EcoVec::from([name("url")]);
    // The picture, which the core writes when it evaluates an instance
    // (SPEC §10.5).
    schema.body = Body::Content(ContentKind::Inline);
    schema
}

fn string<'a>(fields: &'a Instance, field: &str) -> Option<&'a EcoString> {
    match fields.field(field) {
        Some(Value::Str(text)) if !text.trim().is_empty() => Some(text),
        _ => None,
    }
}

fn source(fields: &Instance) -> Option<Source> {
    Source::parse(string(fields, "url")?)
}

/// A time of the fields in seconds.
fn time(fields: &Instance, field: &str) -> Option<f64> {
    match fields.field(field) {
        Some(Value::Duration(seconds)) => Some(seconds.get()),
        _ => None,
    }
}

/// Where the video starts, in whole seconds, which is what the sites'
/// players and pages take: at `from`, or else where its address says.
fn from(fields: &Instance, source: &Source) -> u32 {
    time(fields, "from").map_or(source.from.unwrap_or(0), whole)
}

/// A time in whole seconds.
fn whole(seconds: f64) -> u32 {
    seconds.round().clamp(0.0, f64::from(u32::MAX)) as u32
}

impl RuntimeBehaviour for Video {
    fn signature(&self, _: &Instance) -> RuntimeSignature {
        states()
            .into_iter()
            .fold(RuntimeSignature::new(), RuntimeSignature::state)
            .control(true)
            // The arrows go on moving the deck after a click on the video.
            .focus_by_tab(true)
    }

    fn fallback(&self, fields: &Instance, _: Target) -> StaticFallback {
        let url = string(fields, "url").cloned().unwrap_or_default();
        let link = source(fields).map(|source| source.page(from(fields, &source)));
        StaticFallback::new([FallbackPiece::Picture {
            file: name("poster"),
            alt: string(fields, "alt").cloned().unwrap_or(url),
            link,
        }])
    }

    fn init(&self, _: &Instance) -> StateBlob {
        StateBlob::from_bytes(&[IDLE])
    }

    fn on_event(&self, _: &Instance, state: &mut StateBlob, event: &Event) {
        let was = state.bytes().first().copied().unwrap_or(IDLE);
        let toggled = if was == PLAYING { PAUSED } else { PLAYING };
        let now = match event {
            // A click, on the poster or in the presenter's view, starts the
            // video, whatever starts it otherwise, and then pauses it and
            // lets it go on.
            Event::Pointer {
                kind: PointerKind::Click,
                ..
            }
            | Event::Key(Key::Enter | Key::Char(' ')) => toggled,
            Event::Triggered(Trigger::Click) => was,
            Event::Triggered(_) => PLAYING,
            Event::Control(Control::Pause) if was == PLAYING => PAUSED,
            Event::Control(Control::Resume) if was == PAUSED => PLAYING,
            // What a person did in the site's own player.
            Event::Embed(word) => match word.as_str() {
                "playing" => PLAYING,
                // A player pauses as it ends, too.
                "paused" if was != IDLE => PAUSED,
                "ended" => IDLE,
                _ => was,
            },
            Event::SlideLeave => IDLE,
            _ => was,
        };
        if now != was {
            state.set(&[now]);
        }
    }

    fn tick_rate(&self, _: &Instance, state: &StateBlob) -> Option<Duration> {
        // It needs no ticks; asking for some says that it runs, which the
        // presenter's pause key goes by (SPEC §10.5).
        (state.bytes() == [PLAYING]).then_some(Duration::from_secs(1))
    }

    fn view(&self, _: &Instance, state: &StateBlob) -> View {
        match state.bytes() {
            [PLAYING] => View::new().state(name("playing")),
            [PAUSED] => View::new().state(name("paused")),
            _ => View::new(),
        }
    }

    fn embed(&self, fields: &Instance) -> Option<Embed> {
        let source = source(fields)?;
        let seconds = |n: u32| Value::Number(Scalar::new(f64::from(n)));
        let mut embed = Embed::new(name(VIDEO))
            .field(name("site"), Value::Str(source.site.as_str().into()))
            .field(name("id"), Value::Str(source.id.clone()))
            .field(name("from"), seconds(from(fields, &source)));
        if let Some(key) = &source.key {
            embed = embed.field(name("key"), Value::Str(key.clone()));
        }
        if let Some(to) = time(fields, "to") {
            embed = embed.field(name("to"), seconds(whole(to)));
        }
        if let Some(alt) = string(fields, "alt") {
            embed = embed.field(name("alt"), Value::Str(alt.clone()));
        }
        let poster = string(fields, "poster").is_some();
        Some(embed.field(name("poster"), Value::Bool(poster)))
    }
}

/// Checks a video's address and its times.
pub(crate) fn lint(instance: &Instance) -> Vec<LintDiagnostic> {
    let at = instance.location;
    let error = |code: &str, field: &str, message: EcoString| {
        LintDiagnostic::error(name(code), at, message).with_field(name(field))
    };
    let url = string(instance, "url").cloned().unwrap_or_default();
    let Some(source) = source(instance) else {
        return vec![error(
            "video-address",
            "url",
            eco_format!(
                "`{url}` is not the address of a video on YouTube or Vimeo, such as \
                 https://www.youtube.com/watch?v=aqz-KE-bpKQ"
            ),
        )];
    };
    let start = from(instance, &source);
    match time(instance, "to") {
        Some(to) if whole(to) <= start => vec![error(
            "video-times",
            "to",
            eco_format!("`to` must be later than the video's start, which is at {start} s"),
        )],
        _ => Vec::new(),
    }
}
