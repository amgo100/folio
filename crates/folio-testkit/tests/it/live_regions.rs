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
        live::compose(page, 0, &[(region, &defaults)]),
        None,
        "the box at the defaults is the box laid out"
    );

    // Only the box changes: what stands around it is as it was.
    let composed = live::compose(page, 0, &[(region, &thirty)]).unwrap();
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

const MANIFEST: &str = "[components]\ninputs = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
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
    let height = region.rect_on(1).expect("shown").1.size.height;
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

/// Renders the first region of `world`'s deck at each of `values`, through
/// its sub-pipeline on its slide alone and through the whole deck, and
/// checks that both give the same box (SPEC §10.6, "Update path"; #1396).
fn assert_scoped_as_whole(
    world: &folio::World,
    variant: Option<&Name>,
    values: &[&[(&str, Value)]],
) {
    let (_, regions) = dynamics_and_regions_of(world, variant);
    let region = &regions.regions()[0];
    let mut scoped = regions.renderer(world);
    let mut whole = regions.renderer(world).in_whole_deck();
    for values in values {
        let values: Vec<(Name, Value)> = values.iter().map(|(n, v)| (name(n), v.clone())).collect();
        let step = (1..)
            .find(|&step| region.rect_on(step).is_some())
            .expect("a step that shows it");
        let alone = scoped
            .rendering(region.id(), step, &values, 7)
            .expect("a rendering");
        assert!(
            scoped.renders_on_its_slide(region.id()),
            "rendered on its slide alone"
        );
        let deck = whole
            .rendering(region.id(), step, &values, 7)
            .expect("a rendering");
        assert!(!whole.renders_on_its_slide(region.id()));
        assert_eq!(alone, deck, "at {values:?}");
    }
}

#[test]
fn a_region_renders_on_its_slide_as_in_the_whole_deck() {
    let (world, variant) = deck();
    assert_scoped_as_whole(
        &world,
        Some(&variant),
        &[
            &[],
            &[("angle", Value::Int(30))],
            &[("angle", Value::Int(72))],
        ],
    );
}

#[test]
fn the_lessons_region_renders_on_its_slide_as_in_the_whole_deck() {
    let variant = name("slides");
    let speed = |s: f64| Value::Number(s.into());
    let values: &[&[(&str, Value)]] = &[
        &[("angle", Value::Int(45)), ("speed", speed(12.0))],
        &[("angle", Value::Int(10)), ("speed", speed(19.5))],
        &[("angle", Value::Int(63)), ("speed", speed(7.25))],
    ];
    let lesson = folio_testkit::live_budget::lesson();
    assert_scoped_as_whole(&lesson.world(BuildMode::Ci), Some(&variant), values);
    // In a longer deck, as in the lesson.
    let padded = folio_testkit::live_budget::padded_lesson(40);
    assert_scoped_as_whole(&padded.world(BuildMode::Ci), Some(&variant), values);
}

#[test]
fn a_region_keeps_the_decks_references() {
    // Two figures before the region's slide, and in the region a reference
    // to the second: on the region's slide alone, the reference keeps the
    // number the whole deck gives the figure, as the region's references
    // resolve once against the static document (SPEC §10.6).
    let text = "= Before\n\n#slide[\n  #figure[One.][The first.] <fig:one>\n]\n\n\
                #slide[\n  #figure[Two.][The second.] <fig:two>\n]\n\n= The region\n\n\
                #slide[\n  #slider(\"angle\", label: [Angle], min: 10, max: 80, step: 1, \
                value: 45)\n\n  #live(reserve: (100%, 4cm), (angle) => [As @fig:two \
                shows, at #angle degrees.])\n]\n";
    let mut world = folio::World::new(MANIFEST).unwrap();
    world
        .set_source("styles/main.fsty", "figure { numbering: \"1\"; }\n")
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    let compiled = folio::compile(&world, folio::Target::Pdf, None).unwrap();
    assert!(
        compiled
            .diagnostics
            .iter()
            .all(|d| d.severity != folio::Severity::Error),
        "{:?}",
        compiled.diagnostics
    );
    let (_, regions) = dynamics_and_regions_of(&world, None);
    let region = &regions.regions()[0];
    let mut renderer = regions.renderer(&world);
    let rendering = renderer
        .rendering(region.id(), 1, &[(name("angle"), Value::Int(30))], 0)
        .expect("a rendering");
    assert!(renderer.renders_on_its_slide(region.id()));
    // The reference's number is bound to its word by a no-break space.
    let text = texts(&rendering.fragment).concat().replace('\u{a0}', " ");
    assert!(text.contains("Figure 2"), "{text}");
    assert!(text.contains("30"), "{text}");
    assert_scoped_as_whole(&world, None, &[&[], &[("angle", Value::Int(30))]]);
}

/// A deck of `text` with no stylesheet rules, checked to compile.
fn deck_of(text: &str) -> folio::World {
    let mut world = folio::World::new(MANIFEST).unwrap();
    world.set_source("styles/main.fsty", "").unwrap();
    world.set_source("main.fol", text).unwrap();
    let compiled = folio::compile(&world, folio::Target::Pdf, None).unwrap();
    assert!(
        compiled
            .diagnostics
            .iter()
            .all(|d| d.severity != folio::Severity::Error),
        "{:?}",
        compiled.diagnostics
    );
    world
}

/// Renders the first region of `world` at `angle` 30, checking that it
/// renders on its slide alone where `alone` and in the whole deck
/// otherwise, and as the whole deck renders it either way.
fn check_rendered_at_30(world: &folio::World, alone: bool) {
    let (_, regions) = dynamics_and_regions_of(world, None);
    let region = &regions.regions()[0];
    let mut renderer = regions.renderer(world);
    let rendering = renderer
        .rendering(region.id(), 1, &[(name("angle"), Value::Int(30))], 0)
        .expect("a rendering");
    assert_eq!(renderer.renders_on_its_slide(region.id()), alone);
    let text = texts(&rendering.fragment).concat();
    assert!(text.contains("30"), "{text}");
    let mut whole = regions.renderer(world).in_whole_deck();
    let deck = whole
        .rendering(region.id(), 1, &[(name("angle"), Value::Int(30))], 0)
        .expect("a rendering");
    assert_eq!(rendering, deck);
}

/// A slide with a slider and a region that reads it.
const REGION_SLIDE: &str = "slide[\n  = Slide #n\n\n  #slider(\"angle\", label: [Angle], \
                            min: 10, max: 80, step: 1, value: 45)\n\n  \
                            #live(reserve: (100%, 4cm), (angle) => [At #angle degrees.])\n]";

#[test]
fn a_region_made_in_a_loop_after_a_written_section_renders_on_its_slide() {
    // The region's slide is made by a loop's iteration, so its elements'
    // origins are those of the iteration, and the slide before it is
    // inside a written section: on its slide alone the region renders as
    // in the whole deck.
    let world = deck_of(&format!(
        "#section[\n= Before\n\n#slide[\n  = First\n\n  Text.\n]\n]\n\n\
         #for n in (2, 3, 4) [#{REGION_SLIDE}]\n"
    ));
    // Each iteration's region, all written at one place, renders on its
    // own slide.
    let (_, regions) = dynamics_and_regions_of(&world, None);
    assert_eq!(regions.regions().len(), 3);
    for region in regions.regions() {
        let mut renderer = regions.renderer(&world);
        let rendering = renderer
            .rendering(region.id(), 1, &[(name("angle"), Value::Int(30))], 0)
            .expect("a rendering");
        assert!(renderer.renders_on_its_slide(region.id()));
        let mut whole = regions.renderer(&world).in_whole_deck();
        let deck = whole
            .rendering(region.id(), 1, &[(name("angle"), Value::Int(30))], 0)
            .expect("a rendering");
        assert_eq!(rendering, deck);
    }
}

#[test]
fn a_region_keeps_the_rules_of_sections_closed_before_it() {
    // A scoped rule at the top level styles the whole document, though the
    // section it is written in closes before the region's slide.
    let world = deck_of(&format!(
        "= Part A\n\n#rule live {{ font-size: 20pt; }}\n\n#slide[\n  = First\n]\n\n\
         = Part B\n\n#let n = 2\n#{REGION_SLIDE}\n"
    ));
    check_rendered_at_30(&world, true);
    let (_, regions) = dynamics_and_regions_of(&world, None);
    let region = &regions.regions()[0];
    let rendering = regions
        .renderer(&world)
        .rendering(region.id(), 1, &[(name("angle"), Value::Int(30))], 0)
        .expect("a rendering");
    assert!(
        format!("{rendering:?}").contains("size: 20.0pt"),
        "{rendering:?}"
    );
}

#[test]
fn a_region_a_closure_call_makes_renders_in_the_whole_deck() {
    // What a closure call makes takes its place from the call as it
    // returns, which rendering the region's function alone cannot repeat:
    // the region renders in the whole deck.
    let world = deck_of(&format!(
        "#slide[\n  = First\n]\n\n#let make(n) = {REGION_SLIDE}\n\n#make(2)\n"
    ));
    check_rendered_at_30(&world, false);
}

#[test]
fn a_region_that_numbers_more_at_new_values_renders_them_numbered() {
    // At 4, the region makes enum items the deck at the defaults does not
    // have, which the deck's frozen numbers cannot number: that rendering
    // is made in the whole deck, as the slide's others still are alone.
    let world = deck_of(
        "#slide[\n  = First\n]\n\n#slide[\n  #slider(\"angle\", label: [Count], min: 1, max: 5, \
         step: 1, value: 2)\n\n  #live(reserve: (100%, 6cm), (angle) => [#for i in range(angle) \
         [+ Step #i\n]])\n]\n",
    );
    let (_, regions) = dynamics_and_regions_of(&world, None);
    let region = &regions.regions()[0];
    let mut renderer = regions.renderer(&world);
    let mut whole = regions.renderer(&world).in_whole_deck();
    for angle in [2, 4, 1] {
        let values = [(name("angle"), Value::Int(angle))];
        let alone = renderer
            .rendering(region.id(), 1, &values, 0)
            .expect("a rendering");
        assert!(renderer.renders_on_its_slide(region.id()));
        let deck = whole
            .rendering(region.id(), 1, &values, 0)
            .expect("a rendering");
        assert_eq!(alone, deck, "at {angle}");
    }
    let values = [(name("angle"), Value::Int(4))];
    let text = texts(
        &renderer
            .rendering(region.id(), 1, &values, 0)
            .unwrap()
            .fragment,
    )
    .concat();
    assert!(text.contains('4'), "{text}");
}

/// Paragraphs that fill most of a slide's page.
fn filler(lines: usize) -> String {
    (0..lines).map(|n| format!("  Line {n}.\n\n")).collect()
}

/// `tests/corpus/longslides`'s stylesheet over one slide of `body`.
fn long_slide(body: &str) -> folio::World {
    let mut world = folio::World::new(MANIFEST).unwrap();
    let style = include_str!("../../../../tests/corpus/longslides/styles/deck.fsty");
    world.set_source("styles/main.fsty", style).unwrap();
    let text = format!("#slide[\n  = Long\n\n{body}\n]\n");
    world.set_source("main.fol", &text).unwrap();
    world
}

#[test]
fn a_region_broken_across_pages_is_rendered_on_each() {
    // Of the lengths around a page's, some break the region (#2044).
    let mut broken = 0;
    for lines in 0..10 {
        let world = long_slide(&format!(
            "{}  #slider(\"n\", label: [N], min: 0, max: 60, step: 1, value: 30)\n\n  \
             #live((n) => [One #n.\n\n  Two #n.\n\n  Three #n.\n\n  Four #n.])\n",
            filler(lines)
        ));
        let (_, regions) = dynamics_and_regions_of(&world, None);
        let region = &regions.regions()[0];
        let pages: Vec<_> = region.rects_on(1).collect();
        if pages.len() < 2 {
            continue;
        }
        broken += 1;
        let mut renderer = regions.renderer(&world);
        let rendering = renderer
            .rendering(region.id(), 1, &[(name("n"), Value::Int(45))], 0)
            .expect("a rendering");
        assert_eq!(rendering.overflow, None);
        let slide = live::slide(&world, None, 0).unwrap().unwrap();
        let mut shown = String::new();
        for (part, _) in pages {
            assert!(slide.places.contains(&(1, part)));
            let page = &slide.at(1).pages[part];
            let page = live::compose(page, part, &[(region, &rendering)]).expect("changed");
            shown += &texts(&page.fragment).concat();
        }
        for line in ["One 45.", "Two 45.", "Three 45.", "Four 45."] {
            assert_eq!(shown.matches(line).count(), 1, "{line} in {shown}");
        }
    }
    assert!(broken > 0, "no length breaks the region");
}

#[test]
fn a_page_whose_region_is_still_empty_is_shown() {
    let world = long_slide(&format!(
        "  #slider(\"n\", label: [N], min: 0, max: 60, step: 1, value: 0)\n\n{}  \
         #live(reserve: (100%, 5cm), (n) => if n > 0 [Shown at #n.])\n",
        filler(6)
    ));
    let slide = live::slide(&world, None, 0).unwrap().unwrap();
    let (_, regions) = dynamics_and_regions_of(&world, None);
    let on = regions.regions()[0].rect_on(1).map(|(part, _)| part);
    assert_eq!(on, Some(1), "of {} pages", slide.at(1).pages.len());
    assert_eq!(slide.places, [(1, 0), (1, 1)]);
}

#[test]
fn a_jump_to_a_page_shows_it_as_it_stands_there() {
    // Step 2 changes both pages and step 3 the first one again, so the
    // second page's step 2 is first shown on step 3 (#2044).
    let world = long_slide(&format!(
        "  #uncover(\"2-\")[Early.]\n\n  #uncover(\"3-\")[Later.]\n\n{}  #uncover(\"2-\")[Below.]\n",
        filler(7)
    ));
    let slide = live::slide(&world, None, 0).unwrap().unwrap();
    assert_eq!(slide.places, [(1, 0), (1, 1), (2, 0), (3, 0), (3, 1)]);
    let place = |at: live::Position| (at.step, at.part);
    assert_eq!(place(slide.showing(2, 1)), (3, 1));
    assert_eq!(place(slide.showing(2, 0)), (2, 0));
    assert_eq!(place(slide.showing(3, 9)), (3, 1));
}
