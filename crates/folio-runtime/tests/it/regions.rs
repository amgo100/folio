//! Live regions rendered at what they read in a session, their render
//! cache, the rates they render at and their seeds (SPEC §10.6, "Update
//! path", "Randomness").

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use folio_component::{Key, Name, PointerKind, SessionTime, Value};
use folio_runtime::{
    BOUND_INTERVAL, ElementId, INPUT_INTERVAL, LiveRegionSet, LiveRegions, Placement, Region,
    RegionId, RenderKey, Session, Slide, region_seed,
};

use crate::session::{add, name, pt, rect};

/// A knob on the first of two slides, hidden on the steps given, and a
/// region beside it that reads its value as `angle` and a value nobody
/// publishes as `speed`; the second slide has a region of its own.
fn knob_and_region(hidden: &[u32]) -> (Session, Vec<Region>) {
    let mut session = Session::new([Slide::new(2), Slide::new(1)]);
    add(
        &mut session,
        1,
        "knob",
        Placement::new(0, rect(0., 0., 50., 20.)).hidden_on(hidden.iter().copied()),
    );
    let regions = vec![
        Region::new(RegionId(7), 0)
            .param(name("angle"), Some((ElementId(1), name("value"))))
            .param(name("speed"), None),
        Region::new(RegionId(8), 1).param(name("angle"), Some((ElementId(1), name("value")))),
    ];
    (session, regions)
}

type Calls = Rc<RefCell<Vec<(u64, u32, Vec<(Name, Value)>)>>>;

/// A sub-pipeline that renders a region as its number, step and values,
/// and records each call.
fn pipeline(calls: &Calls) -> impl FnMut(RegionId, &RenderKey) -> Option<String> {
    let calls = calls.clone();
    move |region, key| {
        calls
            .borrow_mut()
            .push((region.0, key.step, key.values.to_vec()));
        Some(format!("{}@{}:{:?}", region.0, key.step, key.values))
    }
}

/// A clock a second on at each look, which no rate holds back.
static LATER: AtomicU64 = AtomicU64::new(0);

/// The regions shown, at a time no rate holds them back at.
fn show<L: LiveRegions>(
    set: &mut LiveRegionSet<L>,
    session: &Session,
) -> Vec<(RegionId, RenderKey, Option<L::Rendering>)>
where
    L::Rendering: Clone,
{
    let later = LATER.fetch_add(1, Ordering::Relaxed) + 1;
    set.shown(session, SessionTime::from_millis(later * 1000))
        .regions
}

#[test]
fn a_region_is_rendered_at_what_it_reads_and_cached() {
    let (mut session, regions) = knob_and_region(&[]);
    let calls = Calls::default();
    let mut set = LiveRegionSet::new(pipeline(&calls), regions);
    session.start();
    let shown = show(&mut set, &session);
    assert_eq!(shown.len(), 1, "only the region of the slide shown");
    assert_eq!(shown[0].0, RegionId(7));
    assert_eq!(shown[0].1.step, 1);
    assert_eq!(
        shown[0].1.values.as_slice(),
        &[(name("angle"), Value::Int(0))]
    );

    // Dragging renders each new value once, and a value it passed again
    // comes from the cache.
    for x in [10., 20., 30., 20., 10.] {
        session.pointer(PointerKind::Down, pt(x, 10.));
        show(&mut set, &session);
    }
    assert_eq!(set.renders(), 4);
    assert_eq!(set.cached(RegionId(7)), 4);
    let angles: Vec<Value> = calls
        .borrow()
        .iter()
        .map(|(_, _, values)| values[0].1.clone())
        .collect();
    assert_eq!(
        angles,
        [0, 10, 20, 30].map(Value::Int).to_vec(),
        "each value rendered once"
    );

    // The step is part of the key.
    session.forward();
    show(&mut set, &session);
    assert_eq!(set.renders(), 5);
    assert_eq!(calls.borrow().last().unwrap().1, 2);

    // The next slide shows its own region, at the knob's value.
    session.forward();
    let shown = show(&mut set, &session);
    assert_eq!(shown[0].0, RegionId(8));
    assert_eq!(
        shown[0].1.values.as_slice(),
        &[(name("angle"), Value::Int(10))]
    );
}

#[test]
fn a_hidden_input_is_read_at_its_default_and_a_hidden_region_renders_nothing() {
    let (mut session, regions) = knob_and_region(&[1]);
    let calls = Calls::default();
    let regions: Vec<Region> = regions
        .into_iter()
        .map(|r| {
            if r.id == RegionId(8) {
                r.hidden_on([1])
            } else {
                r
            }
        })
        .collect();
    let mut set = LiveRegionSet::new(pipeline(&calls), regions);
    session.go_to(0, 2);
    session.key(Key::Up);
    session.tab(false);
    session.key(Key::Up);
    session.key(Key::Up);
    let value = session.seen_value(ElementId(1), "value").unwrap();
    assert_ne!(value, Value::Int(0));
    assert_eq!(show(&mut set, &session)[0].1.values[0].1, value);

    // The step that hides the knob: the region sees its default.
    session.back();
    assert_eq!(show(&mut set, &session)[0].1.values[0].1, Value::Int(0));

    // A region a step hides is not rendered.
    session.go_to(1, 1);
    assert!(show(&mut set, &session).is_empty());
}

#[test]
fn the_cache_forgets_the_rendering_used_least_recently() {
    let (mut session, regions) = knob_and_region(&[]);
    let calls = Calls::default();
    let mut set = LiveRegionSet::with_capacity(pipeline(&calls), regions, 2);
    session.start();
    for x in [10., 20.] {
        session.pointer(PointerKind::Down, pt(x, 10.));
        show(&mut set, &session);
    }
    assert_eq!(set.cached(RegionId(7)), 2);
    // 10 is used again, so 20 is the one forgotten for 30.
    session.pointer(PointerKind::Down, pt(10., 10.));
    show(&mut set, &session);
    assert_eq!(set.renders(), 2);
    session.pointer(PointerKind::Down, pt(30., 10.));
    show(&mut set, &session);
    assert_eq!(set.renders(), 3);
    session.pointer(PointerKind::Down, pt(10., 10.));
    show(&mut set, &session);
    assert_eq!(set.renders(), 3, "10 stayed");
    session.pointer(PointerKind::Down, pt(20., 10.));
    show(&mut set, &session);
    assert_eq!(set.renders(), 4, "20 was forgotten");
    assert_eq!(set.cached(RegionId(7)), 2);

    set.clear();
    assert_eq!(set.cached(RegionId(7)), 0);
}

#[test]
fn a_rendering_that_fails_is_tried_again() {
    let (mut session, regions) = knob_and_region(&[]);
    let mut fails = true;
    let pipeline = move |_: RegionId, _: &RenderKey| {
        let rendering = (!fails).then_some("drawn");
        fails = false;
        rendering
    };
    let mut set = LiveRegionSet::new(pipeline, regions);
    session.start();
    assert_eq!(show(&mut set, &session)[0].2, None);
    assert_eq!(set.cached(RegionId(7)), 0);
    assert_eq!(show(&mut set, &session)[0].2, Some("drawn"));
    assert_eq!(set.renders(), 2);
}

#[test]
fn a_failing_rendering_is_tried_again_at_the_slower_rate() {
    let (mut session, regions) = knob_and_region(&[]);
    let mut set = LiveRegionSet::new(|_: RegionId, _: &RenderKey| None::<&str>, regions);
    session.start();
    assert_eq!(set.shown(&session, ms(0)).regions[0].2, None);
    // The same values: not again within a tenth of a second.
    let shown = set.shown(&session, ms(20));
    assert_eq!(shown.next, Some(SessionTime::ZERO.after(BOUND_INTERVAL)));
    assert_eq!(set.renders(), 1);
    // A move of the knob waits a frame, not the slower interval.
    session.pointer(PointerKind::Down, pt(10., 10.));
    let shown = set.shown(&session, ms(8));
    assert_eq!(shown.next, Some(SessionTime::ZERO.after(INPUT_INTERVAL)));
    set.shown(&session, SessionTime::ZERO.after(INPUT_INTERVAL));
    assert_eq!(set.renders(), 2);
    // Its failure is tried again a tenth of a second after it.
    let shown = set.shown(&session, ms(50));
    assert_eq!(
        shown.next,
        Some(
            SessionTime::ZERO
                .after(INPUT_INTERVAL)
                .after(BOUND_INTERVAL)
        )
    );
    set.shown(
        &session,
        SessionTime::ZERO
            .after(INPUT_INTERVAL)
            .after(BOUND_INTERVAL),
    );
    assert_eq!(set.renders(), 3);
}

fn ms(millis: u64) -> SessionTime {
    SessionTime::from_millis(millis)
}

#[test]
fn a_drag_is_coalesced_to_the_frame_rate() {
    let (mut session, regions) = knob_and_region(&[]);
    let calls = Calls::default();
    let mut set = LiveRegionSet::new(pipeline(&calls), regions);
    session.start();
    assert!(set.shown(&session, ms(0)).next.is_none());
    // Three moves within the frame after that rendering: held back, the
    // region shows what it showed, and says when the change is due.
    for (t, x) in [(4, 10.), (8, 20.), (12, 30.)] {
        session.pointer(PointerKind::Down, pt(x, 10.));
        let shown = set.shown(&session, ms(t));
        assert_eq!(shown.regions[0].1.values[0].1, Value::Int(0));
        assert_eq!(shown.next, Some(SessionTime::ZERO.after(INPUT_INTERVAL)));
    }
    assert_eq!(set.renders(), 1);
    // Once the frame is over, the last value renders, and the ones it
    // passed never do.
    let shown = set.shown(&session, SessionTime::ZERO.after(INPUT_INTERVAL));
    assert_eq!(shown.regions[0].1.values[0].1, Value::Int(30));
    assert_eq!(shown.next, None);
    assert_eq!(set.renders(), 2);
    let angles: Vec<Value> = calls.borrow().iter().map(|c| c.2[0].1.clone()).collect();
    assert_eq!(angles, [Value::Int(0), Value::Int(30)]);
    // Back at once to a value the cache holds: shown at once, and the
    // frame still runs from the last rendering.
    let frame = SessionTime::ZERO.after(INPUT_INTERVAL);
    session.pointer(PointerKind::Down, pt(0., 10.));
    let shown = set.shown(&session, frame);
    assert_eq!(shown.regions[0].1.values[0].1, Value::Int(0));
    assert_eq!(shown.next, None);
    session.pointer(PointerKind::Down, pt(20., 10.));
    let shown = set.shown(&session, frame);
    assert_eq!(shown.regions[0].1.values[0].1, Value::Int(0));
    assert_eq!(shown.next, Some(frame.after(INPUT_INTERVAL)));
    assert_eq!(set.renders(), 2);
}

#[test]
fn a_new_step_renders_at_once() {
    let (mut session, regions) = knob_and_region(&[]);
    let calls = Calls::default();
    let mut set = LiveRegionSet::new(pipeline(&calls), regions);
    session.start();
    set.shown(&session, ms(0));
    session.forward();
    let shown = set.shown(&session, ms(1));
    assert_eq!(shown.regions[0].1.step, 2);
    assert_eq!(set.renders(), 2);
}

/// A knob and a region that binds its value with `bind:`, as `level`,
/// on one slide.
fn knob_and_binder() -> (Session, Vec<Region>) {
    let mut session = Session::new([Slide::new(1)]);
    add(
        &mut session,
        1,
        "knob",
        Placement::new(0, rect(0., 0., 50., 20.)),
    );
    let regions = vec![
        Region::new(RegionId(7), 0).bound_param(name("level"), Some((ElementId(1), name("value")))),
    ];
    (session, regions)
}

#[test]
fn bound_values_render_at_most_ten_times_a_second() {
    let (mut session, regions) = knob_and_binder();
    let calls = Calls::default();
    let mut set = LiveRegionSet::new(pipeline(&calls), regions);
    session.start();
    set.shown(&session, ms(0));
    // A change of the bound value alone waits for a tenth of a second,
    // though a frame has passed.
    session.pointer(PointerKind::Down, pt(10., 10.));
    let held = set.shown(&session, ms(50));
    assert_eq!(set.renders(), 1);
    assert_eq!(held.next, Some(SessionTime::ZERO.after(BOUND_INTERVAL)));
    let due = set.shown(&session, ms(100));
    assert_eq!(due.next, None);
    assert_eq!(set.renders(), 2);
    assert_eq!(due.regions[0].1.values[0].1, Value::Int(10));
}

#[test]
fn randomness_is_seeded_by_the_region_and_its_presses() {
    // The seed of the region alone, and with presses, differ; the same
    // presses give the same seed.
    assert_eq!(region_seed(5, []), region_seed(5, []));
    assert_ne!(region_seed(5, []), region_seed(6, []));
    assert_ne!(region_seed(5, [0]), region_seed(5, [1]));
    assert_eq!(region_seed(5, [3]), region_seed(5, [3]));
    // A static target's seed is the runtime's before any press.
    let mut session = Session::new([Slide::new(1)]);
    add(
        &mut session,
        1,
        "knob",
        Placement::new(0, rect(0., 0., 50., 20.)),
    );
    let region = Region::new(RegionId(7), 0)
        .param(name("presses"), Some((ElementId(1), name("value"))))
        .reads_presses(name("presses"))
        .seeded(42);
    let calls = Calls::default();
    let mut set = LiveRegionSet::new(pipeline(&calls), [region.clone()]);
    session.start();
    let first = set.key(&session, &region, 1);
    assert_eq!(first.seed, region_seed(42, [0]));
    // A new press, a new draw; back to the same count, the same seed,
    // from the cache.
    session.pointer(PointerKind::Down, pt(3., 10.));
    let pressed = set.key(&session, &region, 1);
    assert_eq!(pressed.seed, region_seed(42, [3]));
    assert_ne!(pressed.seed, first.seed);
    show(&mut set, &session);
    session.pointer(PointerKind::Down, pt(0., 10.));
    show(&mut set, &session);
    session.pointer(PointerKind::Down, pt(3., 10.));
    show(&mut set, &session);
    assert_eq!(set.renders(), 2);
    // A region that reads no press count is seeded by its own seed alone.
    let plain = Region::new(RegionId(8), 0).seeded(42);
    assert_eq!(set.key(&session, &plain, 1).seed, region_seed(42, []));
}
