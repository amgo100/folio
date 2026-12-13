//! Live regions in a live presentation (SPEC §10.6, "Update path", #136):
//! the corpus deck's graph, rendered again through its sub-pipeline as
//! its sliders move, and only its box repainted on the slide's page.

use std::sync::Arc;
use std::time::Instant;

use folio::live::{self, Dynamics, Regions};
use folio::{BuildMode, Name};
use folio_component::{FragmentItem, Key, SessionTime, Value};
use folio_testkit::corpus;

/// The `dynamic` corpus deck and its `slides` variant.
fn deck() -> (folio::World, Name) {
    let project = corpus::projects()
        .into_iter()
        .find(|project| project.name == "dynamic")
        .expect("the dynamic corpus project");
    (project.world(BuildMode::Ci), Name::new("slides").unwrap())
}

fn dynamics_and_regions(world: &folio::World, variant: &Name) -> (Dynamics, Regions) {
    let slide = |i| Ok(live::slide(world, Some(variant), i)?.map(Arc::new));
    let dynamics = Dynamics::new(world, Some(variant), slide).unwrap();
    let regions = Regions::new(world, Some(variant), &dynamics, slide).unwrap();
    (dynamics, regions)
}

fn name(text: &str) -> Name {
    Name::new(text).unwrap()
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
fn the_graph_reads_the_sliders_of_its_slide() {
    let (world, variant) = deck();
    let (dynamics, regions) = dynamics_and_regions(&world, &variant);
    let [region] = regions.regions() else {
        panic!("one region, not {}", regions.regions().len());
    };
    assert_eq!(region.region.slide, 2);
    let sliders: Vec<_> = dynamics.on_slide(2).map(|d| d.id).collect();
    let params: Vec<_> = region
        .region
        .params
        .iter()
        .map(|(n, s)| (n.to_string(), s.clone()))
        .collect();
    assert_eq!(
        params,
        [
            ("angle".to_owned(), Some((sliders[0], name("value")))),
            ("speed".to_owned(), Some((sliders[1], name("value")))),
        ]
    );
    // Its box is as tall as `reserve` gives it, 8cm.
    assert_eq!(
        region.reserved.map(|h| (h.to_pt() * 100.0).round()),
        Some(22677.0)
    );
    assert!((region.rect.size.height.to_pt() - region.reserved.unwrap().to_pt()).abs() < 0.01);
    assert!(region.rect.size.width.to_pt() > 100.0);
}

#[test]
fn the_graph_is_rendered_again_at_the_sliders_values() {
    let (world, variant) = deck();
    let (_, regions) = dynamics_and_regions(&world, &variant);
    let region = &regions.regions()[0];
    let mut renderer = regions.renderer(&world);
    let at = |renderer: &mut live::RegionRenderer, angle: i64| {
        renderer
            .rendering(region.id(), 1, &[(name("angle"), Value::Int(angle))], 0)
            .expect("a rendering")
    };
    let defaults = renderer
        .rendering(region.id(), 1, &[], 0)
        .expect("a rendering");
    let thirty = at(&mut renderer, 30);
    let sixty = at(&mut renderer, 60);
    // R = u² sin 2θ / g, with u = 12 m/s.
    let text = |r: &live::Rendering| texts(&r.fragment).concat();
    assert!(text(&defaults).contains("14.7"), "{}", text(&defaults));
    assert!(text(&thirty).contains("12.7"), "{}", text(&thirty));
    assert!(text(&sixty).contains("12.7"), "{}", text(&sixty));
    assert_ne!(thirty.fragment, sixty.fragment, "the paths differ");
    // The same values render the same box again.
    assert_eq!(at(&mut renderer, 30), thirty);

    // The defaults render as the slide shows the region.
    let slide = live::slide(&world, Some(&variant), 2).unwrap().unwrap();
    let page = &slide.at(1).pages[0];
    assert_eq!(
        live::compose(page, &[(region, &defaults)]),
        None,
        "the box at the defaults is the box laid out"
    );

    // Only the box changes: what stands around it is as it was.
    let composed = live::compose(page, &[(region, &thirty)]).unwrap();
    let before = texts(&page.fragment);
    let after = texts(&composed.fragment);
    assert_eq!(before.len(), after.len());
    let changed: Vec<_> = before
        .iter()
        .zip(&after)
        .filter(|(a, b)| a != b)
        .map(|(_, b)| b.clone())
        .collect();
    assert!(!changed.is_empty());
    assert!(changed.iter().all(|t| texts(&thirty.fragment).contains(t)));
}

#[test]
fn moving_a_slider_repaints_the_graph_from_the_session() {
    let (world, variant) = deck();
    let (dynamics, regions) = dynamics_and_regions(&world, &variant);
    let mut session = dynamics.session();
    let mut set = regions.set(&world);
    session.start();
    session.go_to(2, 1);
    // Each look a second later, which no rate holds back.
    let mut clock = 0;
    let mut later = || {
        clock += 1000;
        SessionTime::from_millis(clock)
    };
    let shown = set.shown(&session, later()).regions;
    assert_eq!(shown.len(), 1);
    assert_eq!(set.renders(), 1);
    let first = shown[0].2.clone().expect("a rendering");
    // The angle slider has the focus first; each key moves it a degree.
    session.tab(false);
    let mut times = Vec::new();
    for _ in 0..5 {
        session.key(Key::Right);
        let started = Instant::now();
        let shown = set.shown(&session, later()).regions;
        times.push(started.elapsed());
        assert_eq!(
            shown[0].1.values[0],
            (
                name("angle"),
                session
                    .seen_value(shown_slider(&dynamics), "value")
                    .unwrap()
            )
        );
        assert_ne!(shown[0].2.as_ref().unwrap().fragment, first.fragment);
    }
    assert_eq!(set.renders(), 6);
    // Back over the values it passed: all from the cache.
    for _ in 0..5 {
        session.key(Key::Left);
        set.shown(&session, later());
    }
    assert_eq!(set.renders(), 6);
    eprintln!("renderings after a key: {times:?}");
}

/// The angle slider of the graph's slide.
fn shown_slider(dynamics: &Dynamics) -> folio_runtime::ElementId {
    dynamics.on_slide(2).next().unwrap().id
}

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en\"\nstyles = [\"styles/main.fsty\"]\n";

/// A slide whose region is short but at an angle of 47°, which the
/// overflow check does not render, where it is far taller than its box.
fn tall_at_47(style: &str) -> folio::World {
    tall_at_47_reserving(style, "reserve: (100%, 2cm), ")
}

/// [`tall_at_47`] with `reserve` as the region's arguments before its
/// function.
fn tall_at_47_reserving(style: &str, reserve: &str) -> folio::World {
    let lines: String = (1..=30).map(|i| format!("Line {i}.\n\n")).collect();
    let text = format!(
        "#slide[\n  #slider(\"angle\", label: [Angle], min: 10, max: 80, step: 1, value: \
         45)\n\n  #live({reserve}(angle) => if angle == 47 [{lines}] else \
         [Short.])\n]\n"
    );
    let mut world = folio::World::new(MANIFEST).unwrap();
    world.set_source("styles/main.fsty", style).unwrap();
    world.set_source("main.fol", &text).unwrap();
    world
}

#[test]
fn overflow_the_check_missed_is_clipped_and_warned() {
    let world = tall_at_47("");
    let compiled = folio::compile(&world, folio::Target::Pdf, None).unwrap();
    assert!(
        compiled
            .diagnostics
            .iter()
            .all(|d| d.severity != folio::Severity::Error),
        "the static check passes: {:?}",
        compiled.diagnostics
    );
    let (_, regions) = dynamics_and_regions_of(&world, None);
    let region = &regions.regions()[0];
    let reserved = region.reserved.expect("2cm");
    let mut renderer = regions.renderer(&world);
    let short = renderer
        .rendering(region.id(), 1, &[(name("angle"), Value::Int(46))], 0)
        .unwrap();
    assert_eq!(short.overflow, None);
    assert!(!short.warns());
    let tall = renderer
        .rendering(region.id(), 1, &[(name("angle"), Value::Int(47))], 0)
        .unwrap();
    let height = tall.overflow.expect("taller than its box");
    assert!(height > reserved * 3.0, "{height:?}");
    assert!(tall.warns());
    assert!(tall.fragment.size.height <= reserved);
    assert_paints_within(
        &folio::fonts(&world).unwrap(),
        &tall.fragment,
        0.0,
        reserved.to_pt(),
    );
    assert!(texts(&tall.fragment).len() < 30, "what lies below is cut");

    // `overflow: clip` accepts it: clipped, without a warning.
    let world = tall_at_47("live { overflow: clip; }");
    let (_, regions) = dynamics_and_regions_of(&world, None);
    let region = &regions.regions()[0];
    let mut renderer = regions.renderer(&world);
    let tall = renderer
        .rendering(region.id(), 1, &[(name("angle"), Value::Int(47))], 0)
        .unwrap();
    assert!(tall.overflow.is_some());
    assert!(!tall.warns());
}

#[test]
fn a_region_without_a_reserved_height_is_clipped_to_its_static_box() {
    let world = tall_at_47_reserving("live { overflow: clip; }", "");
    let (_, regions) = dynamics_and_regions_of(&world, None);
    let region = &regions.regions()[0];
    let height = region.rect_on(1).expect("shown").size.height;
    let mut renderer = regions.renderer(&world);
    let tall = renderer
        .rendering(region.id(), 1, &[(name("angle"), Value::Int(47))], 0)
        .unwrap();
    assert!(tall.overflow.expect("taller than its box") > height * 3.0);
    assert_paints_within(
        &folio::fonts(&world).unwrap(),
        &tall.fragment,
        0.0,
        height.to_pt(),
    );
}

/// Checks that nothing in `fragment`, at `top` from the region's box, paints
/// below `bottom`: no group, image or object is taller and no glyph's
/// outline, in the font `fonts` gives it, reaches lower.
fn assert_paints_within(
    fonts: &folio::Fonts,
    fragment: &folio_component::Fragment,
    top: f64,
    bottom: f64,
) {
    assert!(top + fragment.size.height.to_pt() <= bottom + 0.01);
    for (at, item) in fragment.items.iter() {
        let y = top + at.y.to_pt();
        match item {
            FragmentItem::Group(inner) => assert_paints_within(fonts, inner, y, bottom),
            FragmentItem::Text(run) => {
                let font = fonts.faces()[run.font.0 as usize].font().unwrap();
                let depths = font.depths(run.glyphs.iter().map(|g| g.id));
                for (glyph, depth) in run.glyphs.iter().zip(depths) {
                    let depth = depth.expect("the face has the glyph");
                    let lowest = y + (depth - glyph.y_offset.get()) * run.size.to_pt();
                    assert!(lowest <= bottom + 0.01, "{:?} reaches {lowest}", run.text);
                }
            }
            FragmentItem::Image(image) => assert!(y + image.size.height.to_pt() <= bottom + 0.01),
            FragmentItem::Object(object) => {
                assert!(y + object.size.height.to_pt() <= bottom + 0.01)
            }
            _ => {}
        }
    }
}

fn dynamics_and_regions_of(world: &folio::World, variant: Option<&Name>) -> (Dynamics, Regions) {
    let slide = |i| Ok(live::slide(world, variant, i)?.map(Arc::new));
    let dynamics = Dynamics::new(world, variant, slide).unwrap();
    let regions = Regions::new(world, variant, &dynamics, slide).unwrap();
    (dynamics, regions)
}
