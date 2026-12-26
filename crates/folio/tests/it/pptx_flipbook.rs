//! Flipbooks of sampled frames in PowerPoint (SPEC §10.3, #1324): an
//! `#animate` with `animation-frames` that is not a pure translation plays
//! its states one after another in one place.

use std::io::{Cursor, Read};

use folio::{Name, Severity, Target, World};

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n\n\
                        [variants.slides]\ntargets = [\"pdf\", \"pptx\"]\n";

/// Four frames of every animation.
const FRAMES: &str = "animate { animation-frames: 4; }\n";

/// A slide whose line grows from 1cm to 4cm over 3 seconds, starting as
/// `start` says, the slide's text before and after it as given.
fn growing(start: &str, before: &str, after: &str) -> String {
    format!(
        "#slide[\n  = A line grows\n\n{before}  #animate(from: 0.5s, to: 2s, duration: 3s, \
         start: {start}, t => [\n    \
         #draw(unit: 1cm, alt: \"A line that grows.\")[\n      \
         #path((0, 0), (t / 1s * 2, t / 1s), class: \"line\")\n    ]\n  ])\n{after}]\n"
    )
}

fn world(style: &str, text: &str) -> World {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world.set_source("styles/main.fsty", style).unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

/// The slides of a PPTX build, as XML, and how many PNG pictures its
/// package holds.
fn pptx_slides(style: &str, text: &str) -> (Vec<String>, usize) {
    let w = world(style, text);
    let slides = Name::new("slides").unwrap();
    let compiled = folio::compile(&w, Target::Pptx, Some(&slides)).unwrap();
    let errors: Vec<_> = compiled
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(errors.is_empty(), "{errors:?}");
    let bytes = compiled.output.expect("a PPTX");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    let names: Vec<String> = (0..archive.len())
        .map(|i| archive.by_index(i).unwrap().name().unwrap().to_string())
        .collect();
    let mut out = Vec::new();
    for n in 1.. {
        let Ok(mut file) = archive.by_name(&format!("ppt/slides/slide{n}.xml")) else {
            break;
        };
        let mut xml = String::new();
        file.read_to_string(&mut xml).unwrap();
        out.push(xml);
    }
    let pictures = names
        .iter()
        .filter(|n| n.starts_with("ppt/media/") && n.ends_with(".png"))
        .count();
    (out, pictures)
}

/// The frames of a slide's pictures, in EMU, and the image each shows.
fn pictures(slide: &str) -> Vec<((i64, i64, i64, i64), String)> {
    let number = |s: &str, key: &str| -> i64 {
        let at = s.find(&format!("{key}=\"")).unwrap() + key.len() + 2;
        s[at..].split('"').next().unwrap().parse().unwrap()
    };
    slide
        .split("<p:pic>")
        .skip(1)
        .map(|pic| {
            let off = &pic[pic.find("<a:off ").unwrap()..];
            let ext = &pic[pic.find("<a:ext cx").unwrap()..];
            let embed = &pic[pic.find("r:embed=\"").unwrap() + 9..];
            (
                (
                    number(off, "x"),
                    number(off, "y"),
                    number(ext, "cx"),
                    number(ext, "cy"),
                ),
                embed.split('"').next().unwrap().to_owned(),
            )
        })
        .collect()
}

/// The delays of a slide's time nodes that start a stage, in order.
fn stage_delays(slide: &str) -> Vec<u64> {
    slide
        .split("<p:cond delay=\"")
        .skip(1)
        .filter_map(|s| s.split('"').next()?.parse().ok())
        .collect()
}

#[test]
fn a_growing_line_is_a_flipbook_on_one_slide() {
    let (slides, pngs) = pptx_slides(FRAMES, &growing("on-step(1)", "", ""));
    assert_eq!(slides.len(), 1);
    let slide = &slides[0];
    // Five states, the state at `from` and four frames, each a picture of
    // its own in one place.
    let shown = pictures(slide);
    assert_eq!(shown.len(), 5, "{slide}");
    assert!(shown.iter().all(|(frame, _)| *frame == shown[0].0));
    let images: std::collections::HashSet<&String> = shown.iter().map(|(_, i)| i).collect();
    assert_eq!(images.len(), 5);
    assert_eq!(pngs, 5);
    // It plays as the slide comes in: the state at `from` stays 750 ms,
    // then each frame appears as the one before disappears, 750 ms apart,
    // the final state at the animation's 3 s (#1325).
    assert!(slide.contains("evt=\"onBegin\""), "{slide}");
    assert_eq!(slide.matches("presetClass=\"entr\"").count(), 4);
    assert_eq!(slide.matches("presetClass=\"exit\"").count(), 4);
    assert_eq!(slide.matches("nodeType=\"afterEffect\"").count(), 4);
    let delays = stage_delays(slide);
    for at in [750, 1500, 2250, 3000] {
        assert!(delays.contains(&at), "{at}: {delays:?}");
    }
    assert!(!delays.contains(&3750), "{delays:?}");
    // No motion paths: the line does not only move.
    assert!(!slide.contains("<p:animMotion "));
}

#[test]
fn without_frames_the_final_state_stays() {
    let (slides, pngs) = pptx_slides("", &growing("on-step(1)", "", ""));
    assert_eq!(slides.len(), 1);
    assert_eq!(pictures(&slides[0]).len(), 1);
    assert_eq!(pngs, 1);
    assert!(!slides[0].contains("<p:timing>"));
}

#[test]
fn a_flipbook_starts_with_the_click_of_its_step() {
    // The line shows from the first step at its start, and grows on the
    // click into the second, which also brings in a paragraph.
    let text = growing("on-step(2)", "", "\n  #pause\n\n  It grew.\n");
    let (slides, _) = pptx_slides(FRAMES, &text);
    assert_eq!(slides.len(), 1, "one slide with a click");
    let slide = &slides[0];
    assert!(!slide.contains("evt=\"onBegin\""), "{slide}");
    assert_eq!(slide.matches("<p:cond delay=\"indefinite\"/>").count(), 1);
    assert_eq!(slide.matches("nodeType=\"clickEffect\"").count(), 1);
    // The paragraph's entrance and the flipbook's.
    assert_eq!(slide.matches("presetClass=\"entr\"").count(), 5, "{slide}");
    assert_eq!(pictures(slide).len(), 5);
}

#[test]
fn a_slide_before_the_start_shows_the_state_at_from() {
    // A pause inside a paragraph splits the steps into slides: the first
    // shows the line at its start, the second plays it.
    let text = growing("on-step(2)", "", "\n  It #pause grew.\n");
    let (slides, _) = pptx_slides(FRAMES, &text);
    assert_eq!(slides.len(), 2);
    let first = pictures(&slides[0]);
    let second = pictures(&slides[1]);
    assert_eq!(first.len(), 1, "{}", slides[0]);
    assert_eq!(second.len(), 5);
    // The first slide's picture is the second's state at `from`, not its
    // final state.
    let (_, start) = &second[0];
    let (_, last) = &second[4];
    assert_ne!(start, last);
    assert!(slides[1].contains("evt=\"onBegin\""));
    assert!(!slides[0].contains("presetClass=\"entr\""));
}

#[test]
fn a_pure_translation_keeps_its_motion_paths() {
    let moving = "#slide[\n  = A ball rolls\n\n  #animate(to: 2s, duration: 2s, start: on-step(1), \
                  t => [\n    #draw(unit: 1cm, alt: \"A ball.\")[\n      \
                  #shape(circle((0, 0), 4), class: \"floor\")\n      \
                  #shape(circle((t / 1s * 3, 0), 0.4), class: \"ball\")\n    ]\n  ])\n]\n";
    let (slides, _) = pptx_slides(FRAMES, moving);
    assert_eq!(slides.len(), 1);
    assert!(slides[0].contains("<p:animMotion "), "{}", slides[0]);
    assert_eq!(slides[0].matches("presetClass=\"entr\"").count(), 0);
}

#[test]
fn a_start_that_is_not_a_step_keeps_the_final_state() {
    for start in ["on-click", "manual"] {
        let (slides, pngs) = pptx_slides(FRAMES, &growing(start, "", ""));
        assert_eq!((slides.len(), pngs), (1, 1), "{start}");
    }
}

#[test]
fn native_shapes_split_into_a_slide_per_frame() {
    let style = format!("{FRAMES}draw {{ export-as: native; }}\n");
    let (slides, _) = pptx_slides(&style, &growing("on-step(1)", "", ""));
    // A slide for each frame, the state at `from` first: the first four
    // move on by themselves after 750 ms, so that the final state comes in
    // at the animation's 3 s (#1325); the last, the final state, waits for
    // a click.
    assert_eq!(slides.len(), 5, "{slides:?}");
    for slide in &slides[..4] {
        assert!(slide.contains("<p:transition advTm=\"750\"/>"), "{slide}");
        assert!(slide.contains("<p:grpSp>"), "{slide}");
    }
    assert!(!slides[4].contains("advTm"));
    assert!(slides[4].contains("<p:grpSp>"));
    // Each a different state.
    let group = |slide: &str| slide[slide.find("<p:grpSp>").unwrap()..].to_owned();
    let groups: std::collections::HashSet<String> = slides.iter().map(|s| group(s)).collect();
    assert_eq!(groups.len(), 5);
}

#[test]
fn native_shapes_before_the_start_show_the_state_at_from() {
    let style = format!("{FRAMES}draw {{ export-as: native; }}\n");
    let text = growing("on-step(2)", "", "\n  #pause\n\n  It grew.\n");
    let (slides, _) = pptx_slides(&style, &text);
    // The first step at the start, then a slide per frame, the state at
    // `from` again first, so that it stays 750 ms after the click (#1325):
    // the change of a group of shapes splits the steps.
    assert_eq!(slides.len(), 6, "{slides:?}");
    assert!(!slides[0].contains("advTm"));
    assert!(slides[1].contains("advTm=\"750\""));
    // The same state: the group of shapes alone, as the paragraph beside
    // it comes in with the next step.
    let group = |slide: &str| {
        let at = slide.find("<p:grpSp>").unwrap();
        slide[at..at + slide[at..].find("</p:grpSp>").unwrap()].to_owned()
    };
    assert_eq!(group(&slides[0]), group(&slides[1]));
    assert_ne!(slides[0], slides[5]);
    // The paragraph comes in with the second step, so every frame shows
    // it, and nothing waits for a click.
    assert!(slides.iter().all(|s| !s.contains("<p:timing>")));
}

#[test]
fn every_frame_passes_the_leak_check() {
    // A word only the other variant shows, beside the line in every state.
    let manifest = MANIFEST.replace(
        "targets = [\"pdf\", \"pptx\"]\n",
        "targets = [\"pdf\", \"pptx\"]\n\n[variants.key]\ntargets = [\"pptx\"]\n\n\
         [numbering-groups.lesson]\nvariants = [\"slides\", \"key\"]\n",
    );
    let text = growing("on-step(1)", "", "").replace(
        "class: \"line\")\n",
        "class: \"line\")\n      #in-variant(\"key\")[#label((1, 1))[confidential]]\n",
    );
    let mut w = World::new(&manifest).unwrap();
    w.set_office_mode(folio::OfficeMode::MatchPdf);
    w.set_source("styles/main.fsty", FRAMES).unwrap();
    w.set_source("main.fol", &text).unwrap();
    let slides = Name::new("slides").unwrap();
    let leaks = folio::check_leaks(&w, Target::Pptx, Some(&slides), None).unwrap();
    assert!(leaks.is_empty(), "{leaks:?}");
}

#[test]
fn a_drawing_that_does_not_change_plays_nothing() {
    let still = growing("on-step(1)", "", "").replace("t / 1s * 2, t / 1s", "2, 1");
    let (slides, pngs) = pptx_slides(FRAMES, &still);
    assert_eq!((slides.len(), pngs), (1, 1));
    assert!(!slides[0].contains("<p:timing>"));
}

#[test]
fn native_shapes_whose_start_never_comes_keep_the_final_state() {
    let style = format!("{FRAMES}draw {{ export-as: native; }}\n");
    let late = growing("on-step(5)", "", "\n  #pause\n\n  It grew.\n");
    let on_time = growing("on-step(2)", "", "\n  #pause\n\n  It grew.\n");
    let (late, _) = pptx_slides(&style, &late);
    let (on_time, _) = pptx_slides(&style, &on_time);
    // No split slides, and the first step shows the final state: not the
    // state at `from` that the slide which plays the frames starts with.
    assert_eq!(late.len(), 1, "{late:?}");
    let group = |slide: &str| slide[slide.find("<p:grpSp>").unwrap()..].to_owned();
    assert_ne!(group(&late[0]), group(&on_time[0]));
}

#[test]
fn shapes_and_pictures_that_start_together_play_together() {
    // A second animation, a picture, beside the shapes of the first.
    let style = format!("{FRAMES}draw.shapes {{ export-as: native; }}\n");
    let text = growing("on-step(1)", "", "").replace(
        "#draw(unit: 1cm, alt:",
        "#draw(class: \"shapes\", unit: 1cm, alt:",
    );
    let second = growing("on-step(1)", "", "");
    let at = second.find("  #animate").unwrap();
    let end = second.rfind("  ])\n").unwrap() + 5;
    let text = text.replacen("  ])\n", &format!("  ])\n\n{}", &second[at..end]), 1);
    let (slides, pngs) = pptx_slides(&style, &text);
    // Five slides, a state of both on each, the state at `from` first:
    // five pictures of the second, and the first's shapes different on
    // each.
    assert_eq!(slides.len(), 5, "{slides:?}");
    assert_eq!(pngs, 5);
    let group = |slide: &str| slide[slide.find("<p:grpSp>").unwrap()..].to_owned();
    let groups: std::collections::HashSet<String> = slides.iter().map(|s| group(s)).collect();
    assert_eq!(groups.len(), 5);
    // The last shows the final state, with no flipbook left to play.
    assert!(!slides[4].contains("<p:timing>"));
    assert_eq!(pictures(&slides[4]).len(), 1);
}
