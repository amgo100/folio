//! Continuous animation on static targets (SPEC §10.3): `#animate` shows
//! its final state, its fields are checked, and the parts of its function
//! that do not depend on the time are found.

use std::io::{Cursor, Read};

use folio::{Diagnostic, Name, Severity, Target, World};

const MANIFEST: &str = "[components]\ninputs = {}\n\"@school/clock\" = { path = \"clock\" }\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n\n\
                        [variants.slides]\ntargets = [\"pdf\", \"pptx\"]\n";

/// The §10.3 projectile, its trajectory and the ball's place at time `t`
/// written in the document's script.
const PROJECTILE: &str = "#let g = 9.81\n\
#let position(u: 1, angle: 45, at: 0s) = {\n  \
  let t = at / 1s\n  let a = angle * calc.pi / 180\n  \
  (u * calc.cos(a) * t, u * calc.sin(a) * t - g * t * t / 2)\n}\n\
#let trajectory(u: 1, angle: 45, until: 0s) = range(0, 25).map(k => position(u: u, angle: angle, at: until * k / 24))\n\
#slide[\n  = The path of a ball\n\n  \
  #animate(from: 0s, to: 2.4s, duration: 4s, start: on-step(2), t => [\n    \
    #draw(unit: 1cm, alt: \"The path of a ball launched at 50 degrees, until \" + repr(t) + \".\")[\n      \
      #path(..trajectory(u: 12, angle: 50, until: t), class: \"trajectory\")\n      \
      #shape(circle(position(u: 12, angle: 50, at: t), 0.15), class: \"ball\")\n    \
    ]\n\n    Time: #t\n  \
  ])\n]\n";

fn world(text: &str) -> World {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    super::clock::add(&mut world);
    world.set_source("styles/main.fsty", "").unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

fn slides() -> Name {
    Name::new("slides").unwrap()
}

fn diagnostics(world: &World) -> Vec<Diagnostic> {
    folio::compile(world, Target::Pdf, Some(&slides()))
        .unwrap()
        .diagnostics
        .to_vec()
}

fn errors(world: &World) -> Vec<Diagnostic> {
    diagnostics(world)
        .into_iter()
        .filter(|d| d.severity == Severity::Error)
        .collect()
}

#[test]
fn the_projectile_shows_its_final_state_in_pdf() {
    let w = world(PROJECTILE);
    assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
    let compiled = folio::compile(&w, Target::Pdf, Some(&slides())).unwrap();
    let pdf = compiled.output.expect("a PDF");
    let text = folio_pdf::extract_text(&pdf).unwrap().pages.join(" ");
    // The time it ends at, 2.4 s.
    assert!(text.contains("Time: 2.4s"), "{text}");
}

#[test]
fn the_projectile_shows_its_final_state_in_pptx() {
    let w = world(PROJECTILE);
    let compiled = folio::compile(&w, Target::Pptx, Some(&slides())).unwrap();
    let errors: Vec<_> = compiled
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(errors.is_empty(), "{errors:?}");
    let bytes = compiled.output.expect("a PPTX");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    let mut slide = String::new();
    archive
        .by_name("ppt/slides/slide1.xml")
        .unwrap()
        .read_to_string(&mut slide)
        .unwrap();
    let text: String = slide
        .split("<a:t>")
        .skip(1)
        .filter_map(|t| t.split("</a:t>").next())
        .collect();
    assert!(text.contains("Time: 2.4s"), "{text}");
    // The drawing, a picture of its final state.
    assert!(slide.contains("<p:pic>"), "{slide}");
}

#[test]
fn fields_are_checked() {
    for (call, message) in [
        (
            "#animate(from: 2s, to: 1s, t => [x])",
            "ends at 1s before it starts at 2s",
        ),
        (
            "#animate(to: 1s, duration: 0s, t => [x])",
            "must be more than 0s",
        ),
        (
            "#animate(to: 1s, start: 2, t => [x])",
            "starts on a start condition",
        ),
        (
            "#animate(to: 1s, retrigger: \"again\", t => [x])",
            "retrigger",
        ),
        ("#animate(to: 1s, (a, b) => [x])", "takes one parameter"),
        ("#animate(to: 1s, t => [x])[body]", "takes no content"),
        ("#animate(to: 1, t => [x])", "duration"),
        ("#animate(to: none, t => [x])", "needs a value for `to`"),
        (
            "#animate(to: 1s, independent: (0,), t => [x])",
            "not a field to set",
        ),
    ] {
        let w = world(&format!("#slide[{call}]\n"));
        assert!(
            errors(&w).iter().any(|d| d.message.contains(message)),
            "{call}: {:?}",
            errors(&w)
        );
    }
    // A start that names a button checks it as any trigger does (§10.5).
    let w = world("#slide[#animate(to: 1s, start: on(<nothing>), t => [x])]\n");
    assert!(
        errors(&w)
            .iter()
            .any(|d| d.message.contains("no element is labelled `<nothing>`")),
        "{:?}",
        errors(&w)
    );
}

#[test]
fn a_published_value_is_read_in_a_live_region() {
    let w = world(
        "#slide[\n  #countdown(5min) <timer:task>\n  \
         #animate(to: <timer:task>.left, t => [x])\n]\n",
    );
    let found = errors(&w);
    assert!(
        found
            .iter()
            .any(|d| d.message.contains("which only a live region reads") && !d.span.is_detached()),
        "{found:?}"
    );
    // Inside a live region, a bound value is a parameter like any other.
    let w = world(
        "#slide[\n  #slider(\"speed\", min: 1, max: 3, value: 2)\n  \
         #live((speed) => [#animate(to: speed * 1s, t => [At #t.])])\n]\n",
    );
    assert!(errors(&w).is_empty(), "{:?}", errors(&w));
}

/// The `independent` field of the first `animate` in a document.
fn independent(text: &str) -> Vec<i64> {
    use folio::eval::{Node, Value};
    fn find(content: &folio::eval::Content) -> Option<Vec<i64>> {
        for node in content.nodes() {
            let Node::Element(element) = node else {
                continue;
            };
            if element.name.name.as_str() == "animate" {
                return Some(match element.field("independent") {
                    Some(Value::Array(items)) => items
                        .iter()
                        .filter_map(|v| match v {
                            Value::Int(i) => Some(*i),
                            _ => None,
                        })
                        .collect(),
                    _ => Vec::new(),
                });
            }
            for (_, value) in element.fields.iter() {
                if let Value::Content(inner) = value
                    && let Some(found) = find(inner)
                {
                    return Some(found);
                }
            }
        }
        None
    }
    let w = world(text);
    let content = folio::evaluate(&w, Some(&slides())).unwrap().unwrap();
    find(&content).expect("an animation")
}

#[test]
fn the_parts_that_do_not_depend_on_the_time_are_found() {
    // The first item uses no `t`; the second does.
    assert_eq!(
        independent("#slide[#animate(to: 1s, t => [#strong[Still] #emph[#t]])]\n"),
        [0]
    );
    // A binding that depends on `t` makes every item after it depend.
    assert_eq!(
        independent(
            "#slide[#animate(to: 1s, t => [\n  #strong[Before]\n  #let x = t\n  #strong[a]\n  #emph[#x]\n])]\n"
        ),
        [0]
    );
    // An assignment that depends on `t` makes every item after it depend.
    assert_eq!(
        independent(
            "#slide[#animate(to: 1s, t => [\n  #let x = 0\n  #(x = t)\n  #strong[a]\n])]\n"
        ),
        [0]
    );
    // A function that does not name the time, or takes none.
    assert_eq!(
        independent("#slide[#animate(to: 1s, _ => [#strong[a] #strong[b]])]\n"),
        [0, 1]
    );
    assert_eq!(
        independent("#slide[#animate(to: 1s, () => [#strong[a]])]\n"),
        [0]
    );
    // A function whose body is no markup, and does not use `t`.
    assert_eq!(
        independent("#slide[#animate(to: 1s, t => \"Still\")]\n"),
        [0]
    );
}

/// The slides of a PPTX build of `text`, as XML, and how many pictures its
/// package holds.
fn pptx_slides(text: &str) -> (Vec<String>, usize) {
    let w = world(text);
    let compiled = folio::compile(&w, Target::Pptx, Some(&slides())).unwrap();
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
    let mut slides = Vec::new();
    for n in 1.. {
        let Ok(mut file) = archive.by_name(&format!("ppt/slides/slide{n}.xml")) else {
            break;
        };
        let mut xml = String::new();
        file.read_to_string(&mut xml).unwrap();
        slides.push(xml);
    }
    let pictures = names
        .iter()
        .filter(|n| n.starts_with("ppt/media/") && n.ends_with(".png"))
        .count();
    (slides, pictures)
}

/// The frames of a slide's pictures, in EMU: `(x, y, width, height)`.
fn picture_frames(slide: &str) -> Vec<(i64, i64, i64, i64)> {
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
            (
                number(off, "x"),
                number(off, "y"),
                number(ext, "cx"),
                number(ext, "cy"),
            )
        })
        .collect()
}

/// A slide whose animation starts with it: the projectile of §10.3.
fn moving(start: &str) -> String {
    PROJECTILE.replace("start: on-step(2)", start)
}

#[test]
fn a_translating_shape_is_a_picture_of_its_own_in_pptx() {
    let (slides, pictures) = pptx_slides(&moving("start: on-step(1)"));
    assert_eq!(slides.len(), 1);
    // The drawing without the ball, and the ball.
    assert_eq!(pictures, 2);
    let frames = picture_frames(&slides[0]);
    assert_eq!(frames.len(), 2, "{}", slides[0]);
    let (drawing, ball) = (frames[0], frames[1]);
    // The ball is cropped to itself: as wide as it is tall, about 0.3cm
    // and its outline.
    assert!((ball.2 - ball.3).abs() <= 1, "{ball:?}");
    assert!(ball.2 > 100_000 && ball.2 < 150_000, "{ball:?}");
    // It starts at the launch point, the trajectory's first point, at the
    // left of the drawing, not where it lands at the right.
    let centre = ball.0 + ball.2 / 2;
    assert!((centre - drawing.0).abs() < 20_000, "{ball:?} {drawing:?}");
    // It moves as the slide comes in, along chained motion paths of equal
    // time that add up to the animation's 4 seconds, the first from where
    // it stands.
    let slide = &slides[0];
    assert!(slide.contains("evt=\"onBegin\""), "{slide}");
    let paths = slide.matches("<p:animMotion ").count();
    assert!((4..=40).contains(&paths), "{paths}");
    assert!(slide.contains("path=\"M 0.000000 0.000000 C "), "{slide}");
    let total: u64 = slide
        .split("<p:animMotion ")
        .skip(1)
        .map(|m| {
            let at = m.find("dur=\"").unwrap() + 5;
            m[at..].split('"').next().unwrap().parse::<u64>().unwrap()
        })
        .sum();
    assert_eq!(total, 4000);
    // Each segment has its build group on the ball.
    assert_eq!(slide.matches("presetClass=\"path\"").count(), paths);
    assert_eq!(slide.matches("<p:bldP ").count(), paths);
}

#[test]
fn a_motion_starts_with_the_click_of_its_step() {
    // Two steps: a paragraph appears on the second, and the ball flies
    // with it.
    let text =
        moving("start: on-step(2)").replace("  ])\n]\n", "  ])\n\n  #pause\n\n  It lands.\n]\n");
    let (slides, _) = pptx_slides(&text);
    assert_eq!(slides.len(), 1, "one slide with a click");
    let slide = &slides[0];
    assert!(!slide.contains("evt=\"onBegin\""), "{slide}");
    assert_eq!(slide.matches("<p:cond delay=\"indefinite\"/>").count(), 1);
    assert!(slide.matches("<p:animMotion ").count() >= 4);
    // The click's entrance first, the motion with it.
    assert_eq!(slide.matches("nodeType=\"clickEffect\"").count(), 1);
    assert_eq!(slide.matches("<p:cond delay=\"indefinite\"/>").count(), 1);
    // Where PowerPoint shows the steps as two slides, as for a pause in a
    // paragraph, the ball stands at the start on the first and flies as
    // the second comes in.
    let split = moving("start: on-step(2)").replace("  ])\n]\n", "  ])\n\n  It #pause lands.\n]\n");
    let (slides, _) = pptx_slides(&split);
    assert_eq!(slides.len(), 2);
    assert_eq!(picture_frames(&slides[0]).len(), 2);
    assert!(!slides[0].contains("<p:animMotion "));
    assert!(slides[1].contains("evt=\"onBegin\""));
    assert_eq!(picture_frames(&slides[0]), picture_frames(&slides[1]));
    // A drawing that comes into view on the step that starts it: the ball
    // comes in with it, and flies.
    let late = moving("start: on-step(2)").replace(
        "  = The path of a ball\n",
        "  = The path of a ball\n\n  Watch.\n\n  #pause\n",
    );
    let (slides, _) = pptx_slides(&late);
    assert_eq!(slides.len(), 1);
    let slide = &slides[0];
    let entrances = slide.matches("presetClass=\"entr\"").count();
    assert!(
        entrances >= 3,
        "the drawing, the ball and the text: {entrances}"
    );
    assert!(slide.contains("presetClass=\"path\""));
}

#[test]
fn a_motion_plays_only_while_its_drawing_shows() {
    // The drawing leaves after the first step; the ball would fly on the
    // third, unseen.
    let gone = moving("start: on-step(3)")
        .replace("  #animate(", "  #uncover(\"1\")[#animate(")
        .replace(
            "  ])\n]\n",
            "  ])]\n\n  #pause\n\n  Then.\n\n  #pause\n\n  Last.\n]\n",
        );
    let (slides, _) = pptx_slides(&gone);
    assert_eq!(slides.len(), 1, "one slide with clicks");
    let slide = &slides[0];
    assert!(slide.contains("presetClass=\"exit\""), "{slide}");
    assert!(!slide.contains("<p:animMotion "), "{slide}");
    assert_eq!(picture_frames(slide).len(), 1, "the final state alone");
}

#[test]
fn what_does_not_only_translate_keeps_its_final_state() {
    // The ball grows as it flies: it changes otherwise.
    let grows = moving("start: on-step(1)").replace(
        "0.15), class: \"ball\")",
        "0.15 + 0.01 * (t / 1s)), class: \"ball\")",
    );
    assert_ne!(grows, moving("start: on-step(1)"));
    let (slides, pictures) = pptx_slides(&grows);
    assert_eq!((slides.len(), pictures), (1, 1));
    // A start that is not a step has no place in the build sequence.
    for start in ["start: on-click", "start: manual"] {
        let (slides, pictures) = pptx_slides(&moving(start));
        assert_eq!((slides.len(), pictures), (1, 1), "{start}");
    }
    // Nor does a step the slide never reaches.
    let (_, pictures) = pptx_slides(PROJECTILE);
    assert_eq!(pictures, 1);
}

#[test]
fn primitives_that_move_alike_move_as_one() {
    let two = moving("start: on-step(1)").replace(
        "class: \"ball\")\n",
        "class: \"ball\")\n      #shape(circle(position(u: 12, angle: 50, at: t), 0.05), class: \"core\")\n",
    );
    assert_ne!(two, moving("start: on-step(1)"));
    let (slides, pictures) = pptx_slides(&two);
    assert_eq!(pictures, 2);
    assert_eq!(picture_frames(&slides[0]).len(), 2);
}

#[test]
fn what_the_variant_leaves_out_moves_nothing_else() {
    // A label the build leaves out stands before the ball: the ball still
    // moves, and only the ball.
    let text = moving("start: on-step(1)").replace(
        "      #shape(circle(",
        "      #except-variant(\"slides\")[#label((0, 0))[launch]]\n      #shape(circle(",
    );
    assert_ne!(text, moving("start: on-step(1)"));
    let (slides, pictures) = pptx_slides(&text);
    assert_eq!(pictures, 2);
    let frames = picture_frames(&slides[0]);
    let ball = frames[1];
    assert!((ball.2 - ball.3).abs() <= 1, "{ball:?}");
    assert!(slides[0].contains("<p:animMotion "));
}

#[test]
fn a_drawing_shown_later_moves_once_it_shows() {
    // It starts on step 1, but a pause shows its drawing on step 2: the
    // ball waits for the click that shows it.
    let text = moving("start: on-step(1)").replace(
        "  = The path of a ball\n",
        "  = The path of a ball\n\n  Watch.\n\n  #pause\n",
    );
    let (slides, _) = pptx_slides(&text);
    assert_eq!(slides.len(), 1);
    let slide = &slides[0];
    assert!(!slide.contains("evt=\"onBegin\""), "{slide}");
    assert!(slide.contains("<p:animMotion "));
}
