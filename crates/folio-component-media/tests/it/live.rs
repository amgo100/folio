//! Videos in a live session (SPEC §10.5, §13.10): what starts, pauses and
//! ends one, what a window reports, and what a window is told to show.

use std::sync::Arc;
use std::time::Duration;

use folio_component::{
    Abs, Event, Instance, Location, Name, Point, PointerKind, QualifiedName, Rect,
    RuntimeBehaviour, Scalar, Size, Value,
};
use folio_component_media::{Media, VIDEO, Video};
use folio_runtime::{Behaviour, ElementId, Placement, Session, Slide, Start};

const URL: &str = "https://www.youtube.com/watch?v=aqz-KE-bpKQ&t=30";

fn name(text: &str) -> Name {
    Name::new(text).unwrap()
}

fn text(value: &str) -> Value {
    Value::Str(value.into())
}

pub(crate) fn video(fields: &[(&str, Value)]) -> Instance {
    let mut instance = Instance::new(
        QualifiedName::qualified(name("media"), name(VIDEO)),
        Location::DETACHED,
    );
    instance.fields = fields.iter().map(|(n, v)| (name(n), v.clone())).collect();
    instance
}

/// A session of two slides with a video on the first, started.
fn session() -> Session {
    session_with(|placement| placement)
}

fn session_with(placed: impl FnOnce(Placement) -> Placement) -> Session {
    let mut session = Session::new([Slide::new(2), Slide::new(1)]);
    let behaviour = Behaviour::new(Arc::new(Media::new()), name(VIDEO)).unwrap();
    let rect = Rect::new(Point::default(), Size::new(Abs::pt(160.), Abs::pt(90.)));
    session.add(
        ElementId(1),
        behaviour,
        video(&[("url", text(URL))]),
        placed(Placement::new(0, rect)),
    );
    session.start();
    session
}

/// The states of the video: `playing`, `paused` or nothing.
#[track_caller]
fn is(session: &Session, states: &[&str]) {
    let view = session.runtime().view(ElementId(1)).unwrap();
    let shown: Vec<&str> = view.states.iter().map(Name::as_str).collect();
    assert_eq!(shown, states);
}

fn click(session: &mut Session) {
    let at = Point::new(Abs::pt(80.), Abs::pt(45.));
    for kind in [PointerKind::Down, PointerKind::Up, PointerKind::Click] {
        session.pointer(kind, at);
    }
}

fn says(session: &mut Session, word: &str) {
    session.deliver(ElementId(1), Event::Embed(word.into()));
}

#[test]
fn a_click_plays_and_pauses_it_and_takes_no_keys() {
    let mut s = session();
    is(&s, &[]);
    click(&mut s);
    is(&s, &["playing"]);
    assert_eq!(s.focus(), None, "the arrows go on moving the deck");
    click(&mut s);
    is(&s, &["paused"]);
    click(&mut s);
    is(&s, &["playing"]);
}

#[test]
fn the_presenters_keys_start_and_pause_it() {
    let mut s = session_with(|placement| placement.start(Start::Manual));
    s.start_key();
    is(&s, &["playing"]);
    s.pause_key();
    is(&s, &["paused"]);
    s.pause_key();
    is(&s, &["playing"]);
}

#[test]
fn a_click_lets_a_video_go_on_that_the_pause_key_holds() {
    let mut s = session_with(|placement| placement.start(Start::Click));
    click(&mut s);
    is(&s, &["playing"]);
    s.pause_key();
    is(&s, &["paused"]);
    click(&mut s);
    is(&s, &["playing"]);
    s.pause_key();
    is(&s, &["paused"]);
    s.pause_key();
    is(&s, &["playing"]);
}

#[test]
fn a_report_that_comes_after_its_slide_is_left_starts_nothing() {
    let mut s = session();
    s.go_to(1, 1);
    says(&mut s, "playing");
    s.go_to(0, 1);
    is(&s, &[]);
}

#[test]
fn it_follows_what_a_window_reports() {
    let mut s = session();
    // A player that loads says that it rests, which is no news.
    says(&mut s, "paused");
    is(&s, &[]);
    says(&mut s, "playing");
    is(&s, &["playing"]);
    says(&mut s, "paused");
    is(&s, &["paused"]);
    says(&mut s, "no such word");
    is(&s, &["paused"]);
    says(&mut s, "playing");
    says(&mut s, "ended");
    is(&s, &[]);
}

#[test]
fn it_plays_on_through_the_steps_and_stops_with_its_slide() {
    let mut s = session();
    click(&mut s);
    s.forward();
    is(&s, &["playing"]);
    s.forward();
    s.back();
    is(&s, &[]);
}

#[test]
fn it_runs_only_while_it_plays() {
    let tick =
        |state: &[u8]| Video.tick_rate(&video(&[]), &folio_component::StateBlob::from_bytes(state));
    assert_eq!(tick(&[0]), None);
    assert_eq!(tick(&[1]), Some(Duration::from_secs(1)));
    assert_eq!(tick(&[2]), None);
}

#[test]
fn a_window_is_told_the_site_and_the_video_and_no_address() {
    let embed = Video.embed(&video(&[
        ("url", text(URL)),
        ("to", Value::Duration(Scalar::new(45.0))),
        ("alt", text("A feather and a hammer")),
    ]));
    let embed = embed.unwrap();
    assert_eq!(embed.kind.as_str(), "video");
    let field = |name: &str| {
        let found = embed.fields.iter().find(|(n, _)| n.as_str() == name);
        found.map(|(_, value)| value.clone())
    };
    let number = |n: f64| Some(Value::Number(Scalar::new(n)));
    assert_eq!(field("site"), Some(text("youtube")));
    assert_eq!(field("id"), Some(text("aqz-KE-bpKQ")));
    assert_eq!(field("from"), number(30.0));
    assert_eq!(field("to"), number(45.0));
    assert_eq!(field("poster"), Some(Value::Bool(false)));
    assert_eq!(field("url"), None);
    // Any other address shows nothing but its picture.
    for other in [
        "https://example.com/watch?v=aqz-KE-bpKQ",
        "javascript:alert(1)",
    ] {
        assert_eq!(Video.embed(&video(&[("url", text(other))])), None);
    }
}
