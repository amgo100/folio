//! Dynamic elements in a live presentation (SPEC §10.5, §10.6, #1303):
//! the corpus deck's countdowns and controls placed in their reserved
//! boxes, run by the runtime, and the slides' pages painted for their
//! views.

use std::sync::Arc;

use folio::live::{self, Dynamics};
use folio::{BuildMode, Name};
use folio_component::{Abs, FragmentItem, Key, Point, PointerKind, Role};
use folio_runtime::{ElementId, Start};
use folio_testkit::corpus;

/// The `dynamic` corpus deck and its `slides` variant.
fn deck() -> (folio::World, Name) {
    let project = corpus::projects()
        .into_iter()
        .find(|project| project.name == "dynamic")
        .expect("the dynamic corpus project");
    (project.world(BuildMode::Ci), Name::new("slides").unwrap())
}

fn dynamics(world: &folio::World, variant: &Name) -> Dynamics {
    Dynamics::new(world, Some(variant), |i| {
        Ok(live::slide(world, Some(variant), i)?.map(Arc::new))
    })
    .unwrap()
}

/// The text of every glyph run of a fragment, in order.
fn texts(fragment: &folio_component::Fragment) -> Vec<String> {
    let mut out = Vec::new();
    for (_, item) in fragment.items.iter() {
        match item {
            FragmentItem::Group(inner) => out.extend(texts(inner)),
            FragmentItem::Text(run) => out.push(run.text.to_string()),
            _ => {}
        }
    }
    out
}

#[test]
fn the_deck_places_its_countdowns_and_controls() {
    let (world, variant) = deck();
    let dynamics = dynamics(&world, &variant);
    let names: Vec<(usize, String)> = dynamics
        .elements()
        .iter()
        .map(|d| (d.placement.slide, d.fields().name.to_string()))
        .collect();
    assert_eq!(
        names,
        [
            (0, "clock.countdown"),
            (1, "inputs.slider"),
            (1, "inputs.slider"),
            (1, "inputs.toggle"),
            (1, "inputs.choice"),
            (1, "inputs.button"),
            (1, "clock.countdown"),
            (2, "inputs.slider"),
            (2, "inputs.slider"),
        ]
        .map(|(s, n)| (s, n.to_owned()))
    );
    let elements = dynamics.elements();
    // Inputs are numbered by scope and name, with the top bit set; other
    // elements by their nodes.
    assert!(elements[1].id.0 & 1 << 63 != 0);
    assert!(elements[0].id.0 & 1 << 63 == 0);
    // The starter's countdown starts on step 1; the second waits for the
    // button's presses.
    assert_eq!(elements[0].placement.start, Some(Start::Step(1)));
    assert!(matches!(
        &elements[6].placement.start,
        Some(Start::Label { source, .. }) if *source == elements[5].id
    ));
    // Each has a reserved box on its slide, and the controls are named.
    for dynamic in elements {
        let size = dynamic.placement.rect.size;
        assert!(size.width > Abs::zero() && size.height > Abs::zero());
    }
    assert_eq!(elements[1].placement.label.as_deref(), Some("Launch angle"));
    // Two elements never share a number.
    let mut ids: Vec<ElementId> = elements.iter().map(|d| d.id).collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), elements.len());
}

#[test]
fn a_dragged_slider_repaints_its_value_in_its_box() {
    let (world, variant) = deck();
    let dynamics = dynamics(&world, &variant);
    let mut session = dynamics.session();
    session.start();
    session.go_to(1, 1);
    let angle = &dynamics.elements()[1];
    let sliders = [angle.id, dynamics.elements()[2].id];
    let rect = angle.placement.rect;
    // Dragged to the far end of its box: the largest angle.
    let y = rect.origin.y + rect.size.height * 0.5;
    let at = |x: Abs| Point::new(x, y);
    session.pointer(PointerKind::Down, at(rect.origin.x + Abs::pt(1.0)));
    session.pointer(
        PointerKind::Move,
        at(rect.origin.x + rect.size.width + Abs::pt(10.0)),
    );
    session.pointer(PointerKind::Up, at(rect.origin.x + rect.size.width));
    let view = session.runtime().view(angle.id).unwrap();
    assert_eq!(
        view.get("value"),
        Some(&folio_component::Value::Number(80.0.into()))
    );

    let slide = live::slide(&world, Some(&variant), 1).unwrap().unwrap();
    let page = &slide.at(1).pages[0];
    let before = texts(&page.fragment).join("");
    assert!(before.contains("45°"), "{before}");
    let painted = dynamics
        .paint(&world, page, 1, 1, |id| session.runtime().view(id))
        .unwrap()
        .expect("the slider's value changed");
    let after = texts(&painted.fragment).join("");
    assert!(after.contains("80°"), "{after}");
    assert!(after.contains("Launch angle"), "{after}");
    // Only the slider's value changed: the speed is still at its default.
    assert!(after.contains("12"), "{after}");
    assert_eq!(painted.fragment.size, page.fragment.size);

    // Nothing to paint for views at the defaults but the sliders' tracks.
    let fresh = dynamics.session();
    let unchanged = |tracks: bool| {
        let view = |id| {
            let slider = sliders.contains(&id);
            fresh.runtime().view(id).filter(|_| tracks || !slider)
        };
        dynamics.paint(&world, page, 1, 1, view).unwrap()
    };
    assert!(unchanged(false).is_none());
    let tracks = unchanged(true).expect("the sliders' tracks");
    assert_eq!(texts(&tracks.fragment), texts(&page.fragment));
}

#[test]
fn keys_and_tab_reach_the_focused_control_and_the_mirror_shows_it() {
    let (world, variant) = deck();
    let dynamics = dynamics(&world, &variant);
    let mut session = dynamics.session();
    session.start();
    session.go_to(1, 1);
    session.tab(false);
    let angle = dynamics.elements()[1].id;
    assert_eq!(session.focus(), Some(angle));
    session.key(Key::Right);
    assert_eq!(
        session.runtime().view(angle).unwrap().get("value"),
        Some(&folio_component::Value::Number(46.0.into()))
    );
    let mirror = session.mirror();
    let item = mirror.iter().find(|m| m.element == angle).unwrap();
    assert_eq!(item.role, Role::Slider);
    assert_eq!(item.label.as_deref(), Some("Launch angle"));
    assert!(item.focused);
}

#[test]
fn the_countdown_counts_down_from_its_step_and_repaints() {
    let (world, variant) = deck();
    let dynamics = dynamics(&world, &variant);
    let mut session = dynamics.session();
    session.start();
    let starter = dynamics.elements()[0].id;
    // The host moves the clock on a frame at a time.
    for ms in (0..=61_500).step_by(50) {
        session.advance_to(folio_component::SessionTime::from_millis(ms));
    }
    let view = session.runtime().view(starter).unwrap();
    assert!(view.is("running"), "{view:?}");
    let slide = live::slide(&world, Some(&variant), 0).unwrap().unwrap();
    let page = &slide.at(1).pages[0];
    let painted = dynamics
        .paint(&world, page, 0, 1, |id| session.runtime().view(id))
        .unwrap()
        .expect("the countdown runs");
    let after = texts(&painted.fragment).join("");
    assert_eq!(
        after,
        "StarterSketch the path of a ball thrown at an angle.03:59"
    );
}

#[test]
fn a_value_with_a_unit_moves_its_unit_along() {
    let (world, variant) = deck();
    let dynamics = dynamics(&world, &variant);
    let mut session = dynamics.session();
    session.start();
    session.go_to(1, 1);
    session.tab(false);
    session.tab(false);
    let speed = dynamics.elements()[2].id;
    assert_eq!(session.focus(), Some(speed));
    session.key(Key::Right);
    let slide = live::slide(&world, Some(&variant), 1).unwrap().unwrap();
    let page = &slide.at(1).pages[0];
    let painted = dynamics
        .paint(&world, page, 1, 1, |id| session.runtime().view(id))
        .unwrap()
        .expect("the speed changed");
    let after = texts(&painted.fragment).join("");
    assert!(after.contains("Launch speed: 12.5ms−1"), "{after}");
    // The unit stands after the longer number, still inside the box.
    let x_of = |fragment: &folio_component::Fragment, text: &str| {
        fn find(f: &folio_component::Fragment, at: Abs, text: &str) -> Option<Abs> {
            f.items.iter().find_map(|(pos, item)| match item {
                FragmentItem::Group(inner) => find(inner, at + pos.x, text),
                FragmentItem::Text(run) if run.text == text => Some(at + pos.x),
                _ => None,
            })
        }
        find(fragment, Abs::zero(), text).unwrap()
    };
    let moved = x_of(&painted.fragment, "m") - x_of(&page.fragment, "m");
    assert!(moved > Abs::zero(), "{moved:?}");
    let rect = dynamics.elements()[2].placement.rect;
    assert!(x_of(&painted.fragment, "1") < rect.origin.x + rect.size.width);
}

/// Where the shapes of a fragment stand, in order.
fn shapes(fragment: &folio_component::Fragment, at: Point, out: &mut Vec<Point>) {
    for (pos, item) in fragment.items.iter() {
        let at = Point::new(at.x + pos.x, at.y + pos.y);
        match item {
            FragmentItem::Group(inner) => shapes(inner, at, out),
            FragmentItem::Shape { .. } => out.push(at),
            _ => {}
        }
    }
}

/// A slider has its track from the start, a line under its caption with the
/// thumb where its value stands (D-2027-1), and a press on the track reaches
/// it; the other controls have none.
#[test]
fn a_slider_shows_its_track_and_where_its_value_stands() {
    let (world, variant) = deck();
    let dynamics = dynamics(&world, &variant);
    let mut session = dynamics.session();
    session.start();
    session.go_to(1, 1);
    let laid = live::slide(&world, Some(&variant), 1).unwrap().unwrap();
    let page = &laid.at(1).pages[0];
    let drawn = |fragment: &folio_component::Fragment| {
        let mut out = Vec::new();
        shapes(fragment, Point::zero(), &mut out);
        out
    };
    let plain = drawn(&page.fragment);
    let painted = |session: &folio_runtime::Session| {
        let view = |id| session.runtime().view(id);
        let page = dynamics.paint(&world, page, 1, 1, view).unwrap().unwrap();
        let mut shapes = drawn(&page.fragment);
        shapes.retain(|at| !plain.contains(at));
        shapes
    };
    // Launch angle, 45 of 10 to 80, and launch speed, 12 of 5 to 25.
    let sliders = &dynamics.elements()[1..3];
    let tracks = painted(&session);
    assert_eq!(tracks.len(), 4, "{tracks:?}");
    for ((slider, track), at) in sliders.iter().zip(tracks.chunks(2)).zip([0.5, 0.35]) {
        let rect = slider.placement.rect;
        let &[line, thumb] = track else {
            panic!("a line and a thumb");
        };
        assert_eq!(line.x, rect.origin.x);
        let along = (thumb.x - line.x).to_pt() / rect.size.width.to_pt();
        assert!((along - at).abs() < 1e-6, "{along} is not {at}");
        assert_eq!(line.y, thumb.y);
        // Inside the box that presses reach.
        assert!(line.y > rect.origin.y + rect.size.height * 0.8);
        assert!(line.y < rect.origin.y + rect.size.height);
    }
    // Pressed on its left end, the thumb goes there.
    session.pointer(PointerKind::Down, tracks[0]);
    session.pointer(PointerKind::Up, tracks[0]);
    let moved = painted(&session);
    assert_eq!(moved[1], moved[0]);
    assert_eq!(moved[2..], tracks[2..]);
}

#[test]
fn a_slider_s_track_keeps_clear_of_a_line_close_below() {
    let (mut world, variant) = deck();
    let roomy = dynamics(&world, &variant).elements()[1].placement.clone();
    world
        .set_source(
            "styles/lesson.fsty",
            "paragraph, slider { space-before: 0pt; space-after: 0pt; } doc { line-height: 1.25em; }",
        )
        .unwrap();
    let dynamics = dynamics(&world, &variant);
    let [first, second] = &dynamics.elements()[1..3] else {
        panic!("two sliders");
    };
    let (first, second) = (&first.placement, &second.placement);
    let (tight, full) = (first.track, roomy.track);
    assert!(
        tight > Abs::zero() && tight < full,
        "{tight:?} {full:?} {:?} {:?}",
        first.rect,
        second.rect
    );
    // The box reaches into the next one's, whose capitals start below it.
    let foot = first.rect.origin.y + first.rect.size.height;
    assert!(foot > second.rect.origin.y);
    let mut session = dynamics.session();
    session.start();
    session.go_to(1, 1);
    let on_track = Point::new(first.rect.origin.x, foot - first.track * 0.1);
    session.pointer(PointerKind::Down, on_track);
    assert_eq!(session.focus(), Some(dynamics.elements()[1].id));
}
