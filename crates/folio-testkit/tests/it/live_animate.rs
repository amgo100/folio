//! Continuous animation in a live presentation (SPEC §10.3, #133): the
//! corpus deck's `#animate` run as a timeline of the runtime's session and
//! its drawing drawn at the time the timeline has reached.

use std::sync::Arc;
use std::time::{Duration, Instant};

use folio::live::{self, Animations, Dynamics};
use folio::{BuildMode, Name};
use folio_component::{Fragment, FragmentItem, SessionTime};
use folio_runtime::Start;
use folio_testkit::corpus;

/// The `dynamic` corpus deck and its `slides` variant.
fn deck() -> (folio::World, Name) {
    let project = corpus::projects()
        .into_iter()
        .find(|project| project.name == "dynamic")
        .expect("the dynamic corpus project");
    (project.world(BuildMode::Ci), Name::new("slides").unwrap())
}

fn animations(world: &folio::World, variant: &Name) -> (Dynamics, Animations) {
    let slide = |i| Ok(live::slide(world, Some(variant), i)?.map(Arc::new));
    let dynamics = Dynamics::new(world, Some(variant), slide).unwrap();
    let animations = Animations::new(world, Some(variant), &dynamics, slide).unwrap();
    (dynamics, animations)
}

/// Every shape of a fragment, with where it stands on the page.
fn shapes(fragment: &Fragment) -> Vec<String> {
    fn walk(fragment: &Fragment, x: f64, y: f64, out: &mut Vec<String>) {
        for (pos, item) in fragment.items.iter() {
            let (x, y) = (x + pos.x.to_pt(), y + pos.y.to_pt());
            match item {
                FragmentItem::Group(inner) => walk(inner, x, y, out),
                FragmentItem::Shape { shape, .. } => out.push(format!("{x:.2},{y:.2} {shape:?}")),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(fragment, 0.0, 0.0, &mut out);
    out
}

#[test]
fn the_projectile_is_a_timeline_that_starts_on_its_step() {
    let (world, variant) = deck();
    let (dynamics, animations) = animations(&world, &variant);
    let [animated] = animations.items() else {
        panic!("one animation: {:?}", animations.items());
    };
    let timeline = &animated.timeline;
    assert_eq!(timeline.from, Duration::ZERO);
    assert_eq!(timeline.to, Duration::from_millis(2400));
    assert_eq!(timeline.duration, Duration::from_secs(4));
    assert_eq!(timeline.start, Start::Step(1));
    assert!(timeline.rect.size.width.to_pt() > 10.0);
    assert!(!animated.is_still());
    // Its number is no dynamic element's.
    assert!(dynamics.get(animated.id).is_none());

    // The session runs it: it waits at `from` until its slide's first step
    // is entered, then runs for its duration and stays at `to`.
    let mut session = dynamics.session();
    session.set_timelines(animations.timelines());
    session.start();
    assert_eq!(session.timeline_time(animated.id), Some(Duration::ZERO));
    session.go_to(timeline.slide, 1);
    session.advance_to(SessionTime::from_millis(2000));
    assert_eq!(
        session.timeline_time(animated.id),
        Some(Duration::from_millis(1200))
    );
    session.advance_to(SessionTime::from_millis(9000));
    assert_eq!(
        session.timeline_time(animated.id),
        Some(Duration::from_millis(2400))
    );
}

#[test]
fn a_frame_moves_the_ball_and_shortens_its_path() {
    let (world, variant) = deck();
    let (_, animations) = animations(&world, &variant);
    let animated = &animations.items()[0];
    let slide = animated.timeline.slide;
    let laid = live::slide(&world, Some(&variant), slide).unwrap().unwrap();
    let page = &laid.at(1).pages[0];
    // At its end, the frame is the final state that layout drew.
    let last = animations
        .paint(&world, page, slide, 1, |_| {
            Some(Duration::from_millis(2400))
        })
        .unwrap();
    assert!(last.is_none());
    let laid_out = shapes(&page.fragment);
    let half = animations
        .paint(&world, page, slide, 1, |_| {
            Some(Duration::from_millis(1200))
        })
        .unwrap()
        .expect("half way, the drawing moves");
    let moved = shapes(&half.fragment);
    // The page keeps its size, and the drawing its path and its ball: two
    // shapes, both somewhere else than at the end.
    assert_eq!(half.fragment.size, page.fragment.size);
    assert_eq!(moved.len(), laid_out.len());
    let differ = laid_out.iter().zip(&moved).filter(|(a, b)| a != b).count();
    assert_eq!(differ, 2, "{laid_out:#?}\n{moved:#?}");
    // The start differs from half way.
    let start = animations
        .paint(&world, page, slide, 1, |_| Some(Duration::ZERO))
        .unwrap()
        .expect("at the start, the drawing moves");
    assert_ne!(shapes(&start.fragment), moved);
    // Frames are drawn alike every time.
    let again = animations
        .paint(&world, page, slide, 1, |_| {
            Some(Duration::from_millis(1200))
        })
        .unwrap()
        .unwrap();
    assert_eq!(again.fragment, half.fragment);
}

#[test]
fn samples_are_the_drawing_as_frames_draw_it() {
    // A table for a client that draws the frames itself (#1306): each
    // sample is the drawing's box as `paint` draws it at that time.
    let (world, variant) = deck();
    let (_, animations) = animations(&world, &variant);
    let animated = &animations.items()[0];
    let slide = animated.timeline.slide;
    let laid = live::slide(&world, Some(&variant), slide).unwrap().unwrap();
    let page = &laid.at(1).pages[0];
    let [draw] = animated.draws() else {
        panic!("one drawing: {:?}", animated.draws());
    };
    let times = [
        Duration::ZERO,
        Duration::from_millis(1200),
        Duration::from_millis(2400),
    ];
    let samples = animations
        .sample(&world, page, 1, animated.id, &times)
        .unwrap();
    assert_eq!(samples.len(), 3);
    assert!(samples.iter().all(|s| s.len() == 1));
    // At `to`, the final state, which layout draws.
    assert!(samples[2][0].is_none());
    let half = samples[1][0].as_ref().expect("half way, the drawing moves");
    assert_eq!(half.location(), *draw);
    let painted = animations
        .paint(&world, page, slide, 1, |_| {
            Some(Duration::from_millis(1200))
        })
        .unwrap()
        .unwrap();
    assert_eq!(shapes(half).len(), 2);
    assert!(
        shapes(&painted.fragment)
            .iter()
            .any(|s| s.ends_with(&shapes(half)[1].split_once(' ').unwrap().1)),
        "the sampled ball is the painted one"
    );
    assert_ne!(samples[0][0], samples[1][0]);
}

/// The frame budget of SPEC §14.1 in process: a frame of the projectile
/// drawn within a sixtieth of a second, 30 frames a second at the least.
/// Debug builds are slower than the release builds that `folio present`
/// runs, so this asserts the hard limit there and prints what it measures
/// (`cargo test --release -- live_animate --nocapture` for the figures).
#[test]
fn frames_of_the_projectile_are_drawn_within_the_frame_budget() {
    let (world, variant) = deck();
    let (_, animations) = animations(&world, &variant);
    let animated = &animations.items()[0];
    let slide = animated.timeline.slide;
    let laid = live::slide(&world, Some(&variant), slide).unwrap().unwrap();
    let page = &laid.at(1).pages[0];
    let frames = 120;
    let mut times = Vec::with_capacity(frames);
    for k in 0..frames {
        let t = Duration::from_micros(2_400_000 * k as u64 / frames as u64);
        let started = Instant::now();
        let painted = animations
            .paint(&world, page, slide, 1, |_| Some(t))
            .unwrap()
            .expect("a frame before the end moves");
        let list = folio_render::DisplayList::from_fragment(&painted.fragment);
        let bytes = folio_render::wire::encode(&list);
        times.push(started.elapsed());
        assert!(!bytes.is_empty());
    }
    times.sort();
    let median = times[frames / 2];
    let worst = times[frames - 1];
    println!(
        "projectile frame: median {:.2} ms, worst {:.2} ms",
        median.as_secs_f64() * 1e3,
        worst.as_secs_f64() * 1e3
    );
    let limit = if cfg!(debug_assertions) {
        Duration::from_millis(1000 / 30)
    } else {
        Duration::from_micros(16_667)
    };
    assert!(median < limit, "median {median:?}");
}

#[test]
fn every_animation_of_the_motion_deck_moves_half_way() {
    // `tests/corpus/motion`: a projectile, a falling ball whose label falls
    // with it, and a ball that grows as it rolls; none is only drawn in
    // its final state.
    let project = corpus::projects()
        .into_iter()
        .find(|project| project.name == "motion")
        .expect("the motion corpus project");
    let (world, variant) = (project.world(BuildMode::Ci), Name::new("slides").unwrap());
    let (_, animations) = animations(&world, &variant);
    assert_eq!(animations.items().len(), 3);
    for animated in animations.items() {
        let timeline = &animated.timeline;
        let slide = timeline.slide;
        let laid = live::slide(&world, Some(&variant), slide).unwrap().unwrap();
        let step = match timeline.start {
            Start::Step(n) => n,
            _ => 1,
        };
        let page = &laid.at(step).pages[0];
        let half = (timeline.from + timeline.to) / 2;
        let painted = animations
            .paint(&world, page, slide, step, |_| Some(half))
            .unwrap()
            .unwrap_or_else(|| panic!("slide {slide} moves half way"));
        let (before, after) = (shapes(&page.fragment), shapes(&painted.fragment));
        assert_eq!(before.len(), after.len());
        assert_ne!(before, after, "slide {slide}");
    }
}

#[test]
fn an_animation_with_content_its_variant_leaves_out_still_moves() {
    // The function's state at a time is compared with the final state as
    // evaluation made it, before Select left out what the variant does
    // not show, looking into the paragraph the document model made of the
    // inline content.
    let project = corpus::projects()
        .into_iter()
        .find(|project| project.name == "motion")
        .expect("the motion corpus project");
    let mut world = project.world(BuildMode::Ci);
    world
        .set_source(
            "main.fol",
            r#"#doc(title: "Hidden in the variant")

#slide[
  = Rolling

  #animate(to: 2s, start: on-step(1), t => [
    #except-variant("slides")[Only in other variants.]
    #draw(unit: 1cm, alt: "A ball rolling 6 metres.")[
      #path((0, 0), (6, 0))
      #shape(circle((3 * (t / 1s), 0), 0.2), class: "ball")
    ]
  ])
]
"#,
        )
        .unwrap();
    let variant = Name::new("slides").unwrap();
    let (_, animations) = animations(&world, &variant);
    let [animated] = animations.items() else {
        panic!("one animation: {:?}", animations.items());
    };
    let slide = animated.timeline.slide;
    let laid = live::slide(&world, Some(&variant), slide).unwrap().unwrap();
    let page = &laid.at(1).pages[0];
    let painted = animations
        .paint(&world, page, slide, 1, |_| Some(Duration::from_secs(1)))
        .unwrap()
        .expect("half way, the ball moves");
    assert_ne!(shapes(&page.fragment), shapes(&painted.fragment));
}

/// The `motion` corpus deck with `main.fol` replaced by one slide that
/// holds `body`.
fn one_slide(body: &str) -> (folio::World, Name) {
    let project = corpus::projects()
        .into_iter()
        .find(|project| project.name == "motion")
        .expect("the motion corpus project");
    let mut world = project.world(BuildMode::Ci);
    // The motion project declares no components, and these slides plot.
    world
        .set_manifest(&format!(
            "[components]\nplot = {{}}\n\n{}",
            project.manifest
        ))
        .unwrap();
    world
        .set_source(
            "main.fol",
            &format!("#doc(title: \"Plots in time\")\n\n#slide[\n  = Growing\n\n{body}\n]\n"),
        )
        .unwrap();
    (world, Name::new("slides").unwrap())
}

/// The first animation of a world's deck painted at `at`, with the shapes
/// of its step's page as laid out; `None` for the frame where it is the
/// final state.
fn painted(
    world: &folio::World,
    variant: &Name,
    at: Duration,
) -> (Vec<String>, Option<Vec<String>>) {
    let (_, animations) = animations(world, variant);
    let [animated] = animations.items() else {
        panic!("one animation: {:?}", animations.items());
    };
    let slide = animated.timeline.slide;
    let laid = live::slide(world, Some(variant), slide).unwrap().unwrap();
    let page = &laid.at(1).pages[0];
    let painted = animations
        .paint(world, page, slide, 1, |_| Some(at))
        .unwrap()
        .map(|page| shapes(&page.fragment));
    (shapes(&page.fragment), painted)
}

/// Of two lists of shapes of the same length, how many differ.
fn differ(a: &[String], b: &[String]) -> usize {
    assert_eq!(a.len(), b.len(), "{a:#?}\n{b:#?}");
    a.iter().zip(b).filter(|(a, b)| a != b).count()
}

#[test]
fn a_plot_series_that_reads_the_time_grows_with_it() {
    // SPEC §13.3, #1119: the series' domain reads `t`, so the plot is
    // drawn again at each frame, its line moved where the generator puts
    // it at the time and everything else where the final state has it.
    let (world, variant) = one_slide(
        r#"  #animate(to: 2s, start: on-step(1), t => [
    #plot(x: (0, 2, "t", "s"), y: (0, 20, "v", "m s^-1"), alt: "A speed that grows.")[
      #series(fn: s => 9.81 * s, domain: (0, t / 1s))
    ]
  ])"#,
    );
    let (laid_out, half) = painted(&world, &variant, Duration::from_secs(1));
    let half = half.expect("half way, the series is shorter");
    assert_eq!(differ(&laid_out, &half), 1, "only the series' line moves");
    // At the start, its line has no length, and is still drawn.
    let (_, start) = painted(&world, &variant, Duration::ZERO);
    let start = start.expect("at the start, the series is drawn again");
    assert_eq!(differ(&laid_out, &start), 1);
    assert_ne!(start, half);
    // A function that captures the time, rather than a domain that reads
    // it, is sampled again too.
    let (world, variant) = one_slide(
        r#"  #animate(to: 2s, start: on-step(1), t => [
    #plot(x: (0, 2, "x", "m"), y: (0, 20, "y", "m"), alt: "A line that turns.")[
      #series(fn: x => (t / 1s) * 5 * x, domain: (0, 2))
    ]
  ])"#,
    );
    let (laid_out, half) = painted(&world, &variant, Duration::from_secs(1));
    assert_eq!(differ(&laid_out, &half.expect("the line turns")), 1);
    // A series in a step control, which the document model sets in a
    // paragraph of the plot's body, grows as well.
    let (world, variant) = one_slide(
        r#"  #animate(to: 2s, start: on-step(1), t => [
    #plot(x: (0, 2, "t", "s"), y: (0, 20, "v", "m s^-1"), alt: "A speed that grows.")[
      #only("1-")[#series(fn: s => 9.81 * s, domain: (0, t / 1s))]
    ]
  ])"#,
    );
    let (laid_out, half) = painted(&world, &variant, Duration::from_secs(1));
    assert_eq!(differ(&laid_out, &half.expect("the series grows")), 1);
}

#[test]
fn a_plot_that_does_not_read_the_time_stays_as_laid_out() {
    // Beside a ball that moves, a plot whose series does not read `t` is
    // not drawn again: only the ball moves.
    let (world, variant) = one_slide(
        r#"  #animate(to: 2s, start: on-step(1), t => [
    #draw(unit: 1cm, alt: "A ball rolling 6 metres.")[
      #shape(circle((3 * (t / 1s), 0), 0.2), class: "ball")
    ]
    #plot(x: (0, 2, "t", "s"), y: (0, 20, "v", "m s^-1"), alt: "A speed that grows.")[
      #series(fn: s => 9.81 * s, domain: (0, 2))
    ]
  ])"#,
    );
    let (laid_out, half) = painted(&world, &variant, Duration::from_secs(1));
    // The ball is drawn as two shapes, its fill and its outline.
    assert_eq!(differ(&laid_out, &half.expect("the ball moves")), 2);
    // Nor is a plot written without children, whose final state holds the
    // axes its generator drew.
    let (world, variant) = one_slide(
        r#"  #animate(to: 2s, start: on-step(1), t => [
    #draw(unit: 1cm, alt: "A ball rolling 6 metres.")[
      #shape(circle((3 * (t / 1s), 0), 0.2), class: "ball")
    ]
    #plot(x: (0, 2, "t", "s"), y: (0, 20, "v", "m s^-1"), alt: "Empty axes.")
  ])"#,
    );
    let (laid_out, half) = painted(&world, &variant, Duration::from_secs(1));
    assert_eq!(differ(&laid_out, &half.expect("the ball moves")), 2);
}

#[test]
fn a_plot_whose_ranges_read_the_time_shows_its_final_state() {
    // The plot's own fields set its box and its axes: a plot whose ranges
    // change with the time is drawn in its final state (SPEC §13.3).
    let (world, variant) = one_slide(
        r#"  #animate(to: 2s, start: on-step(1), t => [
    #plot(x: (0, 1 + t / 1s, "t", "s"), y: (0, 20, "v", "m s^-1"), alt: "A speed that grows.")[
      #series(fn: s => 9.81 * s, domain: (0, 1))
    ]
  ])"#,
    );
    let (_, half) = painted(&world, &variant, Duration::from_secs(1));
    assert_eq!(half, None);
    // Beside it, a ball still moves (its fill and its outline).
    let (world, variant) = one_slide(
        r#"  #animate(to: 2s, start: on-step(1), t => [
    #draw(unit: 1cm, alt: "A ball rolling 6 metres.")[
      #shape(circle((3 * (t / 1s), 0), 0.2), class: "ball")
    ]
    #plot(x: (0, 1 + t / 1s, "t", "s"), y: (0, 20, "v", "m s^-1"), alt: "A speed that grows.")[
      #series(fn: s => 9.81 * s, domain: (0, 1))
    ]
  ])"#,
    );
    let (laid_out, half) = painted(&world, &variant, Duration::from_secs(1));
    assert_eq!(differ(&laid_out, &half.expect("the ball moves")), 2);
}

#[test]
fn the_lesson_graph_grows_beside_the_ball() {
    // SPEC §15, #1119: the acceptance lesson's projectile and, in an
    // animation of its own on the same timing, the graph of its vertical
    // velocity growing beside it: the path, the ball (its fill and its
    // outline) and the graph's line move, and the axes, ticks and
    // gridlines stay.
    let project = corpus::projects()
        .into_iter()
        .find(|project| project.name == "lesson")
        .expect("the acceptance lesson");
    let (world, variant) = (project.world(BuildMode::Ci), Name::new("slides").unwrap());
    let (_, animations) = animations(&world, &variant);
    let [flight, graph] = animations.items() else {
        panic!("two animations: {:?}", animations.items());
    };
    assert_eq!(flight.timeline.slide, graph.timeline.slide);
    assert_eq!(flight.timeline.start, graph.timeline.start);
    assert_eq!(flight.timeline.duration, graph.timeline.duration);
    assert!(!graph.is_still());
    let slide = graph.timeline.slide;
    let laid = live::slide(&world, Some(&variant), slide).unwrap().unwrap();
    let page = &laid.at(1).pages[0];
    let laid_out = shapes(&page.fragment);
    let half = animations
        .paint(&world, page, slide, 1, |_| Some(Duration::from_millis(900)))
        .unwrap()
        .expect("half way, the drawing and the graph move");
    assert_eq!(differ(&laid_out, &shapes(&half.fragment)), 4);

    // The graph is sampled again at each frame, within the frame budget
    // the projectile alone keeps (SPEC §14.1; see above).
    let frames = 60;
    let mut times = Vec::with_capacity(frames);
    for k in 0..frames {
        let t = Duration::from_micros(1_870_000 * k as u64 / frames as u64);
        let started = Instant::now();
        let painted = animations
            .paint(&world, page, slide, 1, |_| Some(t))
            .unwrap()
            .expect("a frame before the end moves");
        let list = folio_render::DisplayList::from_fragment(&painted.fragment);
        assert!(!folio_render::wire::encode(&list).is_empty());
        times.push(started.elapsed());
    }
    times.sort();
    let median = times[frames / 2];
    println!(
        "projectile and graph frame: median {:.2} ms, worst {:.2} ms",
        median.as_secs_f64() * 1e3,
        times[frames - 1].as_secs_f64() * 1e3
    );
    let limit = if cfg!(debug_assertions) {
        Duration::from_millis(1000 / 30)
    } else {
        Duration::from_micros(16_667)
    };
    assert!(median < limit, "median {median:?}");
}
