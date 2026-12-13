//! Live regions rendered at what they read in a session, and their
//! render cache (SPEC §10.6, "Update path").

use std::cell::RefCell;
use std::rc::Rc;

use folio_component::{Key, Name, PointerKind, Value};
use folio_runtime::{ElementId, LiveRegionSet, Placement, Region, RegionId, Session, Slide};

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
fn pipeline(calls: &Calls) -> impl FnMut(RegionId, u32, &[(Name, Value)]) -> Option<String> {
    let calls = calls.clone();
    move |region, step, values| {
        calls.borrow_mut().push((region.0, step, values.to_vec()));
        Some(format!("{}@{step}:{values:?}", region.0))
    }
}

#[test]
fn a_region_is_rendered_at_what_it_reads_and_cached() {
    let (mut session, regions) = knob_and_region(&[]);
    let calls = Calls::default();
    let mut set = LiveRegionSet::new(pipeline(&calls), regions);
    session.start();
    let shown = set.shown(&session);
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
        set.shown(&session);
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
    set.shown(&session);
    assert_eq!(set.renders(), 5);
    assert_eq!(calls.borrow().last().unwrap().1, 2);

    // The next slide shows its own region, at the knob's value.
    session.forward();
    let shown = set.shown(&session);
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
    assert_eq!(set.shown(&session)[0].1.values[0].1, value);

    // The step that hides the knob: the region sees its default.
    session.back();
    assert_eq!(set.shown(&session)[0].1.values[0].1, Value::Int(0));

    // A region a step hides is not rendered.
    session.go_to(1, 1);
    assert!(set.shown(&session).is_empty());
}

#[test]
fn the_cache_forgets_the_rendering_used_least_recently() {
    let (mut session, regions) = knob_and_region(&[]);
    let calls = Calls::default();
    let mut set = LiveRegionSet::with_capacity(pipeline(&calls), regions, 2);
    session.start();
    for x in [10., 20.] {
        session.pointer(PointerKind::Down, pt(x, 10.));
        set.shown(&session);
    }
    assert_eq!(set.cached(RegionId(7)), 2);
    // 10 is used again, so 20 is the one forgotten for 30.
    session.pointer(PointerKind::Down, pt(10., 10.));
    set.shown(&session);
    assert_eq!(set.renders(), 2);
    session.pointer(PointerKind::Down, pt(30., 10.));
    set.shown(&session);
    assert_eq!(set.renders(), 3);
    session.pointer(PointerKind::Down, pt(10., 10.));
    set.shown(&session);
    assert_eq!(set.renders(), 3, "10 stayed");
    session.pointer(PointerKind::Down, pt(20., 10.));
    set.shown(&session);
    assert_eq!(set.renders(), 4, "20 was forgotten");
    assert_eq!(set.cached(RegionId(7)), 2);

    set.clear();
    assert_eq!(set.cached(RegionId(7)), 0);
}

#[test]
fn a_rendering_that_fails_is_tried_again() {
    let (mut session, regions) = knob_and_region(&[]);
    let mut fails = true;
    let pipeline = move |_: RegionId, _: u32, _: &[(Name, Value)]| {
        let rendering = (!fails).then_some("drawn");
        fails = false;
        rendering
    };
    let mut set = LiveRegionSet::new(pipeline, regions);
    session.start();
    assert_eq!(set.shown(&session)[0].2, None);
    assert_eq!(set.cached(RegionId(7)), 0);
    assert_eq!(set.shown(&session)[0].2, Some("drawn"));
    assert_eq!(set.renders(), 2);
}
