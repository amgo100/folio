//! Elements a package draws in PowerPoint and Word (SPEC §10.5, §11.2,
//! §11.3, #1641): the first state as shapes, which PowerPoint plays through
//! the states a clock brings, for the package of `tests/corpus/timers`.

use std::io::{Cursor, Read};

use folio::{BuildKey, Name, Severity, Target, World};

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en-GB\"\nstyles = [\"deck.fsty\"]\n\n\
                        [components]\n\"@school/theme\" = { path = \"school\" }\n\n\
                        [variants.slides]\ntargets = [\"pptx\", \"docx\"]\n";
const PACKAGE: &str = include_str!("../../../../tests/corpus/timers/school/folio-package.toml");
const LIB: &str = include_str!("../../../../tests/corpus/timers/school/lib.fol");
const THEME: &str = include_str!("../../../../tests/corpus/timers/school/theme.fsty");
const DECK: &str = include_str!("../../../../tests/corpus/timers/styles/deck.fsty");

fn variant() -> Name {
    Name::new("slides").unwrap()
}

/// A deck with the example package, whose slides are `text`.
fn world(text: &str) -> World {
    world_of(MANIFEST, text)
}

fn world_of(manifest: &str, text: &str) -> World {
    let mut world = World::new(manifest).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    let package = PACKAGE.as_bytes().to_vec();
    world
        .set_file("school/folio-package.toml", package)
        .unwrap();
    world.set_source("school/lib.fol", LIB).unwrap();
    world.set_source("school/theme.fsty", THEME).unwrap();
    world.set_source("deck.fsty", DECK).unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

/// The parts of a build whose names start with `part`, in order.
fn parts(world: &World, target: Target, part: &str) -> Vec<String> {
    let compiled = folio::compile(world, target, Some(&variant())).unwrap();
    let errors: Vec<_> = compiled
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(errors.is_empty(), "{errors:?}");
    let bytes = compiled.output.expect("a file");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    let mut out = Vec::new();
    for n in 1.. {
        let name = part.replace('#', &n.to_string());
        let Ok(mut file) = archive.by_name(&name) else {
            break;
        };
        let mut xml = String::new();
        file.read_to_string(&mut xml).unwrap();
        out.push(xml);
        if name == part {
            break;
        }
    }
    out
}

fn slides(world: &World) -> Vec<String> {
    parts(world, Target::Pptx, "ppt/slides/slide#.xml")
}

fn document(world: &World) -> String {
    parts(world, Target::Docx, "word/document.xml").remove(0)
}

fn slide(body: &str) -> String {
    format!("#slide[\n  = Task\n\n{body}\n]\n")
}

/// What a slide plays: each effect's class, preset and delay, in order.
fn effects(slide: &str) -> Vec<(String, String, u64)> {
    let attr = |s: &str, name: &str| -> String {
        let at = s.find(&format!("{name}=\"")).unwrap() + name.len() + 2;
        s[at..].split('"').next().unwrap().to_owned()
    };
    slide
        .split("presetID=\"")
        .skip(1)
        .map(|s| {
            (
                attr(s, "presetClass"),
                s.split('"').next().unwrap().to_owned(),
                attr(&s[s.find("<p:cond ").unwrap()..], "delay")
                    .parse()
                    .unwrap(),
            )
        })
        .collect()
}

/// Which of the effects at `at` are of `class`, how many.
fn count(effects: &[(String, String, u64)], class: &str, at: u64) -> usize {
    effects
        .iter()
        .filter(|(c, _, delay)| c == class && *delay == at)
        .count()
}

/// The export report of a build, in full.
fn report(world: &World, target: Target) -> String {
    let key = BuildKey {
        variant: Some(variant()),
        version: None,
        target,
    };
    format!("{:?}", folio::export_report(world, [key]).unwrap())
}

#[test]
fn a_ring_empties_over_the_timers_time() {
    let text =
        slide("  #timer(6min, warn-at: 1min, start: on-step(1), after: [Next: *question 3*])");
    let world = world(&text);
    let slides = slides(&world);
    assert_eq!(slides.len(), 1);
    let slide = &slides[0];
    let effects = effects(slide);
    // With the slide, by one wheel exit over the whole time.
    assert!(slide.contains("evt=\"onBegin\""), "{slide}");
    assert_eq!(slide.matches("filter=\"wheel(1)\"").count(), 1);
    assert!(slide.contains("dur=\"360000\""), "{slide}");
    assert_eq!(count(&effects, "exit", 0), 1, "{effects:?}");
    // At the end, the figures leave and the words come in.
    assert!(count(&effects, "exit", 360_000) >= 1, "{effects:?}");
    assert!(count(&effects, "entr", 360_000) >= 1, "{effects:?}");
    assert!(slide.contains(">6:00<"), "{slide}");
    assert!(slide.contains("question 3"), "{slide}");
    // The figures' counting is what it does not play.
    assert!(
        report(&world, Target::Pptx).contains("Figures"),
        "{}",
        report(&world, Target::Pptx)
    );
}

#[test]
fn a_packages_states_play_at_their_times() {
    let world = world(&slide("  #timer(45s, warn-at: 10s, start: on-step(1))"));
    let slides = slides(&world);
    let effects = effects(&slides[0]);
    // At ten seconds left, the ring turns ink and its words come in.
    assert_eq!(count(&effects, "emph", 35_000), 1, "{effects:?}");
    assert_eq!(count(&effects, "entr", 35_000), 1, "{effects:?}");
    assert!(slides[0].contains("<p:attrName>stroke.color</p:attrName>"));
    assert_eq!(count(&effects, "exit", 45_000), 2, "{effects:?}");
}

#[test]
fn a_timer_plays_on_the_slide_of_its_start_step_on_a_split_slide() {
    let items: String = (1..=30).map(|n| format!("  - Item {n}.\n")).collect();
    let text = slide(&format!(
        "  #timer(1min, start: on-step(2))\n\n{items}\n  #uncover(\"3-\")[The end.]"
    ));
    let mut world = world(&text);
    let styles = format!("{DECK}\ndoc {{ slide-overflow: split; }}\n");
    world.set_source("deck.fsty", &styles).unwrap();
    let slides = slides(&world);
    // The first part looks alike on every step, and plays on the second.
    let playing: Vec<bool> = slides.iter().map(|s| !effects(s).is_empty()).collect();
    assert!(slides.len() > 2, "{playing:?}");
    assert!(playing[1], "{playing:?}");
    assert_eq!(playing.iter().filter(|p| **p).count(), 1, "{playing:?}");
    let last = slides.iter().filter(|s| s.contains("Item 30.")).count();
    assert!(last <= 2, "{last}");
}

#[test]
fn a_click_starts_a_timer_after_the_slides_steps() {
    let world = world(&slide("  First.\n\n  #pause\n\n  Then.\n\n  #timer(1min)"));
    let slides = slides(&world);
    assert_eq!(slides.len(), 1);
    // One click for the pause, one for the timer.
    assert_eq!(
        slides[0].matches("nodeType=\"clickEffect\"").count(),
        2,
        "{}",
        slides[0]
    );
    let wheel = slides[0].find("wheel(1)").unwrap();
    let clicks: Vec<usize> = slides[0]
        .match_indices("clickEffect")
        .map(|(at, _)| at)
        .collect();
    assert!(clicks[1] < wheel);
}

#[test]
fn a_timer_powerpoint_cannot_play_stands_still_and_is_reported() {
    for (body, reason) in [
        // The next click would end it.
        (
            "  #timer(1min, start: on-step(1))\n\n  #pause\n\n  Later.",
            "Clicks",
        ),
        ("  #timer(1min, start: manual)", "Start"),
    ] {
        let world = world(&slide(body));
        let slides = slides(&world);
        assert_eq!(slides.len(), 1, "{body}");
        assert!(!slides[0].contains("wheel(1)"), "{body}: {}", slides[0]);
        // As it starts, without a later state's words.
        assert!(slides[0].contains(">1:00<"), "{body}: {}", slides[0]);
        assert!(!slides[0].contains("Pens down"), "{body}: {}", slides[0]);
        assert!(
            report(&world, Target::Pptx).contains(reason),
            "{}",
            report(&world, Target::Pptx)
        );
    }
}

#[test]
fn word_shows_a_timer_as_it_starts_in_shapes() {
    let text = slide("  #timer(6min, after: [Next: *question 3*])");
    let document = document(&world(&text));
    assert_eq!(document.matches("<wpg:wgp>").count(), 1, "{document}");
    assert!(document.contains("name=\"Folio: timer\""), "{document}");
    // Its picture for applications without the shapes.
    assert!(document.contains("<mc:Fallback>"), "{document}");
    assert!(document.contains(">6:00<"), "{document}");
    assert!(document.contains("question 3"), "{document}");
    for later in ["Pens down", "Time’s up", "Last minute"] {
        assert!(!document.contains(later), "{later}: {document}");
    }
}

#[test]
fn a_timer_shapes_cannot_show_is_its_picture() {
    // The box of an inline element, which no text of a shape has.
    let text = slide("  #timer(6min, after: [see *the board*])");
    let mut world = world(&text);
    world
        .set_source("deck.fsty", "strong { background: #ffdd00; }\n")
        .unwrap();
    let document = document(&world);
    assert!(!document.contains("<wpg:wgp>"), "{document}");
    assert!(document.contains("<pic:pic"), "{document}");
    let slides = slides(&world);
    assert!(!slides[0].contains("Folio: timer"), "{}", slides[0]);
    assert!(slides[0].contains("<p:pic>"), "{}", slides[0]);
    assert!(!slides[0].contains("wheel(1)"), "{}", slides[0]);
    for target in [Target::Pptx, Target::Docx] {
        let report = report(&world, target);
        assert!(report.contains("the box of an inline element"), "{report}");
    }
}

#[test]
fn a_ring_in_its_warning_half_way_empties_all_the_same() {
    // Its warning begins half way, where the package draws another arc.
    let text = slide("  #timer(2min, start: on-step(1))");
    let deck = world(&text);
    let slides = slides(&deck);
    let effects = effects(&slides[0]);
    assert_eq!(slides[0].matches("filter=\"wheel(1)\"").count(), 1);
    assert_eq!(count(&effects, "exit", 0), 1, "{effects:?}");
    assert_eq!(count(&effects, "emph", 60_000), 1, "{effects:?}");
    // Without a warning, its figures still count down in no effect.
    let short = world(&slide_of_a_minute());
    assert!(report(&short, Target::Pptx).contains("Figures"));
}

fn slide_of_a_minute() -> String {
    slide("  #timer(1min, start: on-step(1))")
}

#[test]
fn a_ring_the_last_state_draws_comes_in_at_the_end() {
    let mut world = world(&slide_of_a_minute());
    let ring = "#let timer-draw(it, now) = path(..arc(if now.state == \"over\" { 1 } \
                else { calc.max(0.001, remaining(it, now) / it.duration) }), smooth: true)\n\n\
                #let other(it, now) = {";
    let lib = LIB.replace("#let timer-draw(it, now) = {", ring);
    world.set_source("school/lib.fol", &lib).unwrap();
    let slides = slides(&world);
    let effects = effects(&slides[0]);
    assert_eq!(slides[0].matches("filter=\"wheel(1)\"").count(), 1);
    assert_eq!(count(&effects, "entr", 60_000), 1, "{effects:?}");
}

/// The example's traffic light with `next` its states.
fn light(next: &str) -> World {
    let mut world = world(&slide("  #traffic-light()"));
    let start = LIB.find("#let light-next = (").unwrap();
    let end = start + LIB[start..].find("\n)\n").unwrap() + 3;
    let lib = format!(
        "{}#let light-next = ({next})\n{}",
        &LIB[..start],
        &LIB[end..]
    );
    world.set_source("school/lib.fol", &lib).unwrap();
    world
}

#[test]
fn an_element_without_a_start_plays_with_its_slide() {
    let world =
        light("\"red\": (state: \"red-amber\", next: 1s), \"red-amber\": (state: \"green\")");
    let slides = slides(&world);
    assert!(slides[0].contains("evt=\"onBegin\""), "{}", slides[0]);
    let effects = effects(&slides[0]);
    for at in [5000, 6000] {
        assert!(count(&effects, "entr", at) >= 1, "{at}: {effects:?}");
    }
}

#[test]
fn an_element_that_goes_round_stands_still() {
    let light = "\"red\": (state: \"amber\", next: 1s), \"amber\": (state: \"red\", next: 5s)";
    let mut by_clicks = world(&slide("  #traffic-light()"));
    let clicked = LIB
        .replace(
            "if event.kind == \"time\" { light-next",
            "if event.kind == \"click\" { light-next",
        )
        .replace(", next: 1s)", ")")
        .replace(", next: 2s)", ")")
        .replace(", next: 5s)", ")");
    assert!(clicked.contains("#let light-init(it) = (state: \"red\")"));
    by_clicks.set_source("school/lib.fol", &clicked).unwrap();
    // And a stopwatch, which clicks start and stop, has a clock.
    let watch = world(&slide("  #stopwatch()"));
    for world in [self::light(light), by_clicks, watch] {
        let slides = slides(&world);
        assert_eq!(slides.len(), 1);
        // Its first state in shapes, and nothing that plays.
        assert!(slides[0].contains("Folio: "), "{}", slides[0]);
        assert!(!slides[0].contains("<p:timing"), "{}", slides[0]);
        let report = report(&world, Target::Pptx);
        assert!(report.contains("Fallback"), "{report}");
    }
}

#[test]
fn a_step_that_repaints_a_timer_leaves_it_still() {
    let mut world = world(&slide(
        "  First.\n\n  #pause\n\n  Then.\n\n  #timer(6min, start: on-step(2))",
    ));
    world
        .set_source("deck.fsty", "timer:step(2) { background: #123456; }\n")
        .unwrap();
    let slides = slides(&world);
    let last = slides.last().unwrap();
    assert!(last.contains("123456"), "{last}");
    assert!(!last.contains("wheel(1)"), "{last}");
    let report = report(&world, Target::Pptx);
    assert!(report.contains("FinalState"), "{report}");
}

#[test]
fn a_footnote_of_a_timer_reaches_word() {
    let world = world(&slide(
        "  #timer(6min, after: [Next: question 3#footnote[Page 12 of the book.]])",
    ));
    // After the timer's picture, as no text of a shape anchors a note.
    let document = document(&world);
    let picture = document.find("<pic:pic").unwrap();
    let note = document.find("Page 12 of the book.").unwrap();
    assert!(picture < note, "{document}");
}

#[test]
fn a_state_s_changes_play_when_half_the_time_is_in_a_later_state() {
    // Red for five seconds, red and amber for seven, then green.
    let light = "\"red\": (state: \"red-amber\", next: 7s), \"red-amber\": (state: \"green\")";
    let slides = slides(&self::light(light));
    let effects = effects(&slides[0]);
    for at in [5000, 12000] {
        assert!(count(&effects, "entr", at) >= 1, "{at}: {effects:?}");
        assert!(count(&effects, "exit", at) >= 1, "{at}: {effects:?}");
    }
}

#[test]
fn a_note_in_the_margin_beside_an_element_reaches_powerpoint() {
    let text = "  #timer(6min, after: [Next: question 3#sidenote[Bring calculators.]])";
    let mut world = world(&slide(text));
    let style = format!("{DECK}sidenote {{ slide-role: notes; }}\n");
    world.set_source("deck.fsty", &style).unwrap();
    let notes = parts(&world, Target::Pptx, "ppt/notesSlides/notesSlide#.xml");
    assert!(notes[0].contains("Bring calculators."), "{notes:?}");
}

#[test]
fn an_emphasised_element_stands_still_as_one_group() {
    let text = slide("  First.\n\n  #alert(\"2-\")[#timer(6min, start: on-step(2))]");
    let mut world = world(&text);
    let style = format!("{DECK}alert {{ emphasis-effect: grow; }}\n");
    world.set_source("deck.fsty", &style).unwrap();
    let slides = slides(&world);
    let last = slides.last().unwrap();
    assert!(!last.contains("wheel(1)"), "{last}");
    assert_eq!(last.matches("name=\"Folio: timer\"").count(), 1, "{last}");
}

#[test]
fn a_quantity_s_power_stays_raised() {
    let manifest = MANIFEST.replace("[components]\n", "[components]\nunits = {}\n");
    let mut world = World::new(&manifest).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    for (path, text) in [
        ("school/lib.fol", LIB),
        ("school/theme.fsty", THEME),
        ("deck.fsty", DECK),
        (
            "main.fol",
            "#slide[\n  = Task\n\n  #timer(6min, after: [Use #qty(9.81, \"m s^-2\")])\n]\n",
        ),
    ] {
        world.set_source(path, text).unwrap();
    }
    let package = PACKAGE.as_bytes().to_vec();
    world
        .set_file("school/folio-package.toml", package)
        .unwrap();
    let slides = slides(&world);
    assert!(slides[0].contains("baseline=\"30000\""), "{}", slides[0]);
    let document = document(&world);
    assert!(document.contains("w:val=\"superscript\""), "{document}");
}

#[test]
fn text_that_goes_on_to_the_next_page_is_written_once_in_word() {
    let line = "Work through the questions on the sheet in order. ".repeat(250);
    let world = world(&format!("#timer(6min, after: [{line}])\n"));
    let document = document(&world);
    // Its picture, whose description holds the text.
    assert!(!document.contains("preserve\">Work"), "written as text");
    assert!(document.contains("<pic:pic"), "no picture");
    let report = report(&world, Target::Docx);
    assert!(report.contains("goes on to the next page"), "{report}");
}

#[test]
fn a_ring_that_empties_the_other_way_round_stays_whole() {
    // PowerPoint's wheel takes it away clockwise alone.
    let clockwise = "(360 - sweep * (pieces - i) / pieces)";
    assert!(LIB.contains(clockwise));
    let mut world = world(&slide("  #timer(6min, start: on-step(1))"));
    let lib = LIB.replace(clockwise, "(sweep * i / pieces)");
    world.set_source("school/lib.fol", &lib).unwrap();
    assert!(!slides(&world)[0].contains("wheel(1)"));
    assert!(report(&world, Target::Pptx).contains("Figures"));
}

#[test]
fn a_text_of_several_lines_keeps_its_alignment() {
    let line = "Work through the questions on the sheet. ".repeat(8);
    let mut world = world(&slide(&format!("  #timer(6min, after: [{line}])")));
    let style = format!("{DECK}timer-after {{ align: end; }}\n");
    world.set_source("deck.fsty", &style).unwrap();
    let slides = slides(&world);
    let text = slides[0].find(">Work through").unwrap();
    let paragraph = slides[0][..text].rfind("<a:pPr").unwrap();
    assert!(
        slides[0][paragraph..text].contains("algn=\"r\""),
        "{}",
        &slides[0][paragraph..text]
    );
}

#[test]
fn a_click_that_would_cut_a_moving_ball_short_starts_no_timer() {
    let ball = "  #animate(from: 0s, to: 20s, start: on-step(1), t => draw[\n    \
                #shape(circle((t / 1s, 0), 2))\n    #shape(rect((-5, -5), (30, 5)))\n  ])\n\n";
    let timer = "  #timer(1min, start: on-click)";
    let world = world(&slide(&format!("{ball}{timer}")));
    assert!(!slides(&world)[0].contains("wheel(1)"));
    assert!(report(&world, Target::Pptx).contains("Clicks"));
}

#[test]
fn a_fraction_s_bar_is_the_formula_s_alone() {
    let bars = |after: &str| {
        let world = world(&slide(&format!("  #timer(6min, after: [{after}])")));
        slides(&world)[0].matches("<p:sp>").count()
    };
    assert_eq!(bars("Find $x/2$"), bars("Find $x$"));
}

/// Word shows an element, and what its states restyle, in the state that
/// `static-state` names, which may be another than PDF's (SPEC §10.5,
/// D-1712-2).
#[test]
fn word_shows_the_static_state() {
    let text = slide(
        "  #timer(6min, after: [Next: *question 3*])\n\n  #hint[Swap papers]\n\n  #hint[Hand in]",
    );
    let rules = "timer:over + hint { visibility: visible; color: #1a7f37; }\n";
    let mut world = world(&text);
    world
        .set_source(
            "deck.fsty",
            &format!("{DECK}hint {{ visibility: hidden; }}\n{rules}"),
        )
        .unwrap();
    let first = document(&world);
    assert!(first.contains(">6:00<"), "{first}");
    assert!(!first.contains("Swap papers"), "{first}");
    let named = "@target docx { timer { static-state: over; } }\n";
    world
        .set_source(
            "deck.fsty",
            &format!("{DECK}hint {{ visibility: hidden; }}\n{rules}{named}"),
        )
        .unwrap();
    let over = document(&world);
    for shown in ["Pens down", "Time’s up", "Swap papers"] {
        assert!(over.contains(shown), "{shown}: {over}");
    }
    let styles = parts(&world, Target::Docx, "word/styles.xml").remove(0);
    assert!(styles.contains("1A7F37"), "{styles}");
    assert!(!over.contains(">6:00<"), "{over}");
    assert!(!over.contains("Hand in"), "{over}");
    let pages = folio::pages(&world, Target::Pdf, Some(&variant()));
    let pages = format!("{:?}", pages.unwrap().unwrap().pages);
    assert!(pages.contains("6:00") && !pages.contains("Swap papers"));
}

/// The description of an element's drawing is of the state it is drawn in.
#[test]
fn the_static_state_s_description_is_its_own() {
    let described = |alt: &str| {
        let mut world = world(&slide("  #timer(6min)"));
        let own = "#let timer-alt(it, now) = \"A timer of \" + amount(it.duration)";
        assert!(LIB.contains(own));
        let lib = LIB.replace(own, &format!("#let timer-alt(it, now) = {alt}"));
        world.set_source("school/lib.fol", &lib).unwrap();
        let sheet = format!("{DECK}timer {{ static-state: over; }}\n");
        world.set_source("deck.fsty", &sheet).unwrap();
        world
    };
    let over = described("\"A timer that is \" + now.state");
    assert!(document(&over).contains("A timer that is over"));
    let none = described("if now.state == \"over\" { none } else { \"A start\" }");
    assert!(!document(&none).contains("A start"));
    let wrong = described("if now.state == \"over\" { 3 } else { \"A start\" }");
    let checked = folio::check(&wrong, Target::Docx, Some(&variant())).unwrap();
    let errors: Vec<_> = checked
        .diagnostics
        .iter()
        .filter(|d| d.is_error())
        .collect();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(
        errors[0].message.contains("is no description"),
        "{errors:?}"
    );
}

/// A deck whose stylesheet has `rules` after the example's.
fn styled(rules: &str, text: &str) -> World {
    let mut world = world(text);
    world
        .set_source("deck.fsty", &format!("{DECK}{rules}"))
        .unwrap();
    world
}

/// The paragraphs that effects of a class play on, by what they play:
/// `(preset, delay, shape's id, paragraph)`.
fn on_paragraphs(slide: &str, class: &str) -> Vec<(String, u64, String)> {
    let until = |s: &str| s.split('"').next().unwrap().to_owned();
    slide
        .split("presetID=\"")
        .skip(1)
        .filter(|s| s.contains(&format!("presetClass=\"{class}\"")))
        .filter_map(|s| {
            let (_, paragraph) = s.split_once("<p:pRg st=\"")?;
            let (_, delay) = s.split_once("delay=\"")?;
            Some((until(s), until(delay).parse().unwrap(), until(paragraph)))
        })
        .collect()
}

const RESTYLED: &str = "  #timer(3min, warn-at: 1min, start: on-step(1))\n\n  \
                        #hint(class: \"task\")[Finish the table.]\n\n  \
                        #hint(class: \"tip\")[Use the gradient.]";

/// What a timer's states restyle plays at the times of those states: text in
/// another colour, and text that comes into view in its own place (SPEC
/// §10.5, D-1712-2).
#[test]
fn a_timers_states_restyle_other_elements_at_their_times() {
    let rules = ".task { visibility: visible; }\n\
                 section:has(timer:warning) .task { color: #c00000; }\n\
                 section:has(timer:over) .tip { visibility: visible; }\n";
    let world = styled(rules, &slide(RESTYLED));
    let slides = slides(&world);
    assert_eq!(slides.len(), 1);
    let slide = &slides[0];
    let coloured = on_paragraphs(slide, "emph");
    // In the last minute, and back again.
    let at = |time| ("3".to_owned(), time, "0".to_owned());
    assert_eq!(coloured, [at(120_000), at(180_000)]);
    assert!(slide.contains("C00000"));
    let entered = on_paragraphs(slide, "entr");
    assert_eq!(entered, [("1".into(), 180_000, "1".into())]);
    let report = report(&world, Target::Pptx);
    assert!(!report.contains("Restyled"), "{report}");
}

/// How many effects a deck's report lists of a class and preset.
fn listed(report: &str, class: &str, preset: &str) -> u32 {
    let of = format!("EffectCount {{ class: {class:?}, preset: {preset:?}, count: ");
    let Some((_, rest)) = report.split_once(&of) else {
        return 0;
    };
    rest.split(' ').next().unwrap().parse().unwrap()
}

/// A shape's colour that a state gives is a copy that fades in over the
/// first, a drawing's and a template's box alike.
#[test]
fn a_shape_a_state_repaints_fades_into_its_copy() {
    let boxed = "task { background: #eef2f7; padding: 6pt; }\n\
                 render task { header: strong(\"Task\"); body: slot(); }\n";
    let light = "  #timer(3min, warn-at: 1min, start: on-step(1))\n\n  \
                 #figure[#draw(alt: \"A box\")[#shape(rect((0, 0), (2, 1)))]]";
    for (rules, body) in [
        (
            "shape { fill: #eef2f7; }\nsection:has(timer:warning) shape { fill: #fde7e7; }\n"
                .to_owned(),
            light,
        ),
        (
            format!("{boxed}section:has(timer:warning) task {{ background: #fde7e7; }}\n"),
            "  #timer(3min, warn-at: 1min, start: on-step(1))\n\n  #task[Finish the table.]",
        ),
    ] {
        let text = format!("#element task() {{ kind: block }}\n\n{}", slide(body));
        let world = styled(&rules, &text);
        let slide = &slides(&world)[0];
        let report = report(&world, Target::Pptx);
        assert!(slide.contains("FDE7E7"), "{report}");
        // Into the last minute's and back.
        assert_eq!(listed(&report, "entrance", "Fade"), 2, "{report}");
        assert_eq!(listed(&report, "exit", "Fade"), 2, "{report}");
        assert!(!report.contains("Restyled"), "{report}");
    }
}

/// A block's box behind its text fades into its copy too, with its text's
/// new colour, and one that a state alone gives a box takes nothing from
/// what else plays on the slide.
#[test]
fn a_box_behind_text_follows_a_state() {
    let text = format!(
        "#element task() {{ kind: block }}\n\n{}",
        slide(
            "  #timer(3min, warn-at: 1min, start: on-step(1))\n\n  #task[Finish the table.]\n\n  Then stop.",
        )
    );
    let now = "section:has(timer:warning) task { background: #fde7e7; color: #c00000; }\n";
    for (rules, entered, left) in [
        (
            "task { background: #eef2f7; padding: 6pt; }\n",
            ("Fade", 2),
            ("Fade", 2),
        ),
        ("task { padding: 6pt; }\n", ("Appear", 1), ("Disappear", 1)),
    ] {
        let world = styled(&format!("{rules}{now}"), &text);
        let slides = slides(&world);
        let report = report(&world, Target::Pptx);
        assert_eq!(slides.len(), 1, "{report}");
        assert!(
            slides[0].contains("FDE7E7") && slides[0].contains("C00000"),
            "{report}"
        );
        assert!(!report.contains("Restyled"), "{report}");
        assert!(
            listed(&report, "entrance", entered.0) >= entered.1,
            "{report}"
        );
        assert!(listed(&report, "exit", left.0) >= left.1, "{report}");
    }
}

/// What of a paragraph alone a state restyles stays as the static state has
/// it, which the report lists, and the rest plays.
#[test]
fn part_of_a_paragraph_keeps_its_static_state() {
    let rules = ".task { visibility: visible; }\n\
                 section:has(timer:warning) strong { color: #c00000; }\n\
                 section:has(timer:over) .tip { visibility: visible; }\n";
    let text = RESTYLED.replace("the table", "the *table*");
    let first = styled(rules, &slide(&text));
    let shown = &slides(&first)[0];
    assert!(!shown.contains("C00000"));
    assert_eq!(on_paragraphs(shown, "entr").len(), 1);
    let listing = report(&first, Target::Pptx);
    assert!(
        listing.contains("element: \"strong\", reason: Restyled"),
        "{listing}"
    );
    let named = format!("{rules}timer {{ static-state: warning; }}\n");
    let named = styled(&named, &slide(&text));
    let shown = &slides(&named)[0];
    assert!(shown.contains("C00000"));
    assert!(shown.contains(">3:00<"), "it plays from its start");
}

/// A timer PowerPoint cannot play is in its static state, with what that
/// restyles, and what it hides is in no part of the file.
#[test]
fn a_timer_that_does_not_play_shows_its_static_state() {
    let rules = ".task { visibility: visible; }\n\
                 section:has(timer:warning) .task { color: #c00000; }\n\
                 section:has(timer:over) .tip { visibility: visible; }\n";
    let text = RESTYLED.replace("on-step(1)", "manual");
    let first = styled(rules, &slide(&text));
    let shown = &slides(&first)[0];
    assert!(shown.contains(">3:00<") && !shown.contains("gradient"));
    assert!(!shown.contains("C00000") && !shown.contains("<p:timing"));
    assert!(report(&first, Target::Pptx).contains("element: \"timer\", reason: Start"));
    let named = format!("{rules}timer {{ static-state: over; }}\n");
    let named = styled(&named, &slide(&text));
    let shown = &slides(&named)[0];
    assert!(shown.contains("gradient") && shown.contains("Pens down"));
    assert!(!shown.contains(">3:00<"));
}

/// Restyling follows a timer's start: after the clicks of its slide, or on a
/// click added for it.
#[test]
fn restyles_play_after_the_slides_steps() {
    let rules = ".task { visibility: visible; }\n\
                 section:has(timer:over) .tip { visibility: visible; }\n";
    for start in ["on-step(2)", "on-click"] {
        let text = RESTYLED.replace("on-step(1)", start);
        let text = format!("{text}\n\n  #pause\n\n  Then this.");
        let world = styled(rules, &slide(&text));
        let slides = slides(&world);
        assert_eq!(slides.len(), 1, "{start}");
        let entered = on_paragraphs(&slides[0], "entr");
        let tip = ("1".to_owned(), 180_000, "1".to_owned());
        assert!(entered.contains(&tip), "{start}: {entered:?}");
        assert_eq!(entered.len(), 2, "{start}: {entered:?}");
        let report = report(&world, Target::Pptx);
        assert!(report.contains("steps: 2, slides: 1"), "{report}");
    }
}

/// Another slide's elements are as the static state has them.
#[test]
fn a_timer_restyles_its_own_slide_alone() {
    let rules = ".task { visibility: visible; }\n\
                 doc:has(timer:over) .task { color: #c00000; }\n";
    let world = styled(rules, &slide(RESTYLED));
    let slides = slides(&world);
    assert!(!slides[0].contains("C00000"));
}

/// What a state hides comes and goes in the space it keeps: a drawing and a
/// group of shapes as text does.
#[test]
fn shapes_a_state_shows_come_into_view() {
    let rules = "figure, task { visibility: hidden; }\n\
                 render task { header: strong(\"Task\"); body: slot(); }\n\
                 section:has(timer:warning) figure { visibility: visible; }\n\
                 section:has(timer:over) task { visibility: visible; }\n";
    let body = "  #timer(3min, warn-at: 1min, start: on-step(1))\n\n  \
                #figure[#draw(alt: \"A box\")[#shape(rect((0, 0), (2, 1)))]]\n\n  \
                #task[Finish the table.]";
    let text = format!("#element task() {{ kind: block }}\n\n{}", slide(body));
    let hidden = styled(rules, &text);
    let report = report(&hidden, Target::Pptx);
    assert!(!report.contains("Restyled"), "{report}");
    let slide = &slides(&hidden)[0];
    assert!(slide.contains("A box") && slide.contains("Finish the table."));
    // The timer's own three, the drawing, which leaves again, and the task.
    assert_eq!(listed(&report, "entrance", "Appear"), 5, "{report}");
    assert_eq!(listed(&report, "exit", "Disappear"), 3, "{report}");
}

/// What a variant hides is in no state's slide, and what a state alone shows
/// is in the file only where it plays or its static state shows it.
#[test]
fn no_state_shows_what_the_variant_hides() {
    let rules = ".task { visibility: visible; }\n\
                 .tip { display: none; }\n\
                 section:has(timer:over) .tip { visibility: visible; }\n";
    let world = styled(rules, &slide(RESTYLED));
    assert!(!slides(&world)[0].contains("gradient"));
    let leaks = folio::check_leaks(&world, Target::Pptx, Some(&variant()), None).unwrap();
    assert!(leaks.is_empty(), "{leaks:?}");
}

/// Each slide's timer restyles its own slide, whatever another's is at then.
#[test]
fn timers_of_several_slides_restyle_each_its_own() {
    let rules = ".task { visibility: visible; }\n\
                 section:has(timer:waiting) .task { color: #0000c0; }\n\
                 section:has(timer:warning) .task { color: #c00000; }\n";
    let second = RESTYLED.replace("3min", "4min");
    let world = styled(rules, &format!("{}\n{}", slide(RESTYLED), slide(&second)));
    let slides = slides(&world);
    assert_eq!(slides.len(), 2);
    let report = report(&world, Target::Pptx);
    assert!(!report.contains("Restyled"), "{report}");
    for (slide, warned) in slides.iter().zip([120_000, 180_000]) {
        let coloured = on_paragraphs(slide, "emph");
        assert!(coloured.iter().any(|(_, at, _)| *at == warned));
        let end = warned + 60_000;
        assert!(coloured.iter().all(|(_, at, _)| *at <= end), "{coloured:?}");
    }
}

/// What a state brings into view gives nothing else another number: where it
/// would, it stays as the static state has it, and the report says so.
#[test]
fn what_a_state_shows_moves_no_number() {
    let rules = "task { visibility: hidden; }\n\
                 section:has(timer:over) task { visibility: visible; }\n";
    let figure = |name: &str| {
        format!(
            "#figure(caption: [{name}])[#draw(alt: \"{name}\")[\
             #shape(rect((0, 0), (2, 1)))]]"
        )
    };
    let deck = |body: String| {
        let timer = "  #timer(3min, warn-at: 1min, start: on-step(1))";
        let text = slide(&format!("{timer}\n\n  {body}"));
        styled(
            rules,
            &format!("#element task() {{ kind: block }}\n\n{text}"),
        )
    };
    let late = format!("#task[{}]", figure("Late"));
    let before = deck(format!("{late}\n\n  {}", figure("Last")));
    let shown = &slides(&before)[0];
    assert!(!shown.contains("Late") && shown.contains("Last"));
    let listed = report(&before, Target::Pptx);
    assert!(listed.contains("Restyled"), "{listed}");
    // After every other figure, it moves none.
    let after = deck(format!("{}\n\n  {late}", figure("First")));
    assert!(slides(&after)[0].contains("Late"));
    let listed = report(&after, Target::Pptx);
    assert!(!listed.contains("Restyled"), "{listed}");
}

/// A timer whose clock another's states restyle keeps its own look.
#[test]
fn a_timer_that_plays_is_not_restyled_by_another() {
    let rules = "section:has(timer.first:warning) timer.second { visibility: hidden; }\n";
    let body = "  #timer(3min, class: \"first\", warn-at: 1min, start: on-step(1))\n\n  \
                #timer(3min, class: \"second\", warn-at: 1min, start: on-step(1))";
    let world = styled(rules, &slide(body));
    let _ = slides(&world);
    let report = report(&world, Target::Pptx);
    assert!(report.contains("Restyled"), "{report}");
}

/// A backdrop's shapes are not played, which the report says.
#[test]
fn a_backdrop_keeps_its_static_state() {
    let rules = "task { padding: 6pt; }\n\
                 render task { body: slot(); backdrop: shape(rect((0%, 0%), (100%, 100%)), \
                 class: \"frame\"); }\n\
                 task > backdrop shape.frame { stroke: none; }\n\
                 task { fill: #eef2f7; }\n\
                 section:has(timer:warning) task { fill: #fde7e7; }\n";
    let body = "  #timer(3min, warn-at: 1min, start: on-step(1))\n\n  #task[Finish the table.]";
    let text = format!("#element task() {{ kind: block }}\n\n{}", slide(body));
    let world = styled(rules, &text);
    let shown = &slides(&world)[0];
    assert!(shown.contains("EEF2F7") && !shown.contains("FDE7E7"));
    let report = report(&world, Target::Pptx);
    assert!(report.contains("Restyled"), "{report}");
}

/// Of timers that start apart, the later plays what its states restyle; one
/// that a click elsewhere starts stands still.
#[test]
fn of_timers_that_start_apart_the_last_restyles() {
    let rules = ".task { visibility: visible; }\n\
                 section:has(timer:warning) .task { color: #c00000; }\n\
                 section:has(timer:over) .tip { visibility: visible; }\n";
    let first = RESTYLED.replace("on-step(1)", "manual");
    let both = format!("{first}\n\n  #timer(4min, warn-at: 1min, start: on-click)");
    let world = styled(rules, &slide(&both));
    let shown = &slides(&world)[0];
    let coloured = on_paragraphs(shown, "emph");
    assert!(
        coloured.iter().any(|(_, at, _)| *at == 180_000),
        "{coloured:?}"
    );
    assert!(report(&world, Target::Pptx).contains("element: \"timer\", reason: "));
}

/// A timer that restyles the block it stands in plays, and text of a
/// template's part keeps the part's look in the copy that fades in.
#[test]
fn a_timer_restyles_what_holds_it() {
    let rules = "task { background: #eef2f7; padding: 6pt; }\n\
                 render task { header: \"Task\"; body: slot(); }\n\
                 task header { color: #123456; font-weight: bold; }\n\
                 panel:has(timer:warning) { color: #c00000; }\n\
                 panel:has(timer:warning) task { background: #fde7e7; }\n";
    let body = "  #panel[\n#timer(3min, warn-at: 1min, start: on-step(1))\n\nA line.\n\n\
                #task[Finish the table.]\n]";
    let text = format!(
        "#element task() {{ kind: block }}\n#element panel() {{ kind: block }}\n\n{}",
        slide(body)
    );
    let world = styled(rules, &text);
    let shown = &slides(&world)[0];
    let report = report(&world, Target::Pptx);
    assert!(
        shown.contains("C00000") && shown.contains("FDE7E7"),
        "{report}"
    );
    assert!(
        !report.contains("reason: F") || report.contains("reason: Figures"),
        "{report}"
    );
    // Of its run and its paragraph's end.
    let headers = shown.matches("123456").count() / 2;
    assert_eq!(headers, shown.matches(">Task</a:t>").count() - 1, "{shown}");
}

/// What the effects of a moment cannot show changed is as the static state
/// has it, and listed: the slide's background, what a continuous animation
/// moves and what an alert colours.
#[test]
fn what_no_effect_shows_keeps_its_static_state() {
    let timer = "  #timer(3min, warn-at: 1min, start: on-step(1))\n\n";
    for (rules, body) in [
        (
            "slide:has(timer:over) { slide-background: #fde7e7; }\n",
            "  A line.",
        ),
        (
            "slide:has(timer:over) figure { visibility: hidden; }\n",
            "  #figure[#draw(alt: \"A ball\")[#animate(from: 0s, to: 2s, \
             start: on-step(1), t => shape(circle((t / 1s, 0), 0.2)))]]",
        ),
        (
            ".task { visibility: visible; }\n\
             slide:has(timer:warning) .task { color: #fde7e7; }\n",
            "  #alert(on: \"1\")[#hint(class: \"task\")[Finish the table.]]",
        ),
    ] {
        let world = styled(rules, &format!("#slide[\n{timer}{body}\n]\n"));
        assert!(!slides(&world)[0].contains("FDE7E7"));
        let report = report(&world, Target::Pptx);
        assert!(report.contains("reason: Restyled"), "{rules} {report}");
        assert!(report.contains("timed: 1"), "{rules} {report}");
    }
}

/// A display formula takes the colour a state gives what holds it.
#[test]
fn a_display_formula_is_restyled() {
    let rules = ".task { visibility: visible; }\n\
                 section:has(timer:warning) .task { color: #c00000; }\n";
    let body = "  #timer(3min, warn-at: 1min, start: on-step(1))\n\n  \
                #hint(class: \"task\")[$ a = b $]";
    let world = styled(rules, &slide(body));
    let report = report(&world, Target::Pptx);
    assert!(
        slides(&world)[0].contains("C00000") || report.contains("Restyled"),
        "{report}"
    );
}

/// A `:step` rule's fill is no change of a state's.
#[test]
fn a_backdrop_a_step_fills_does_not_keep_its_text_still() {
    let rules = "render task { body: slot(); backdrop: shape(rect((0%, 0%), (100%, 100%))); }\n\
                 task:step(2) { fill: #eef2f7; }\n\
                 section:has(timer:warning) task { color: #c00000; }\n";
    let body = "  #timer(3min, warn-at: 1min, start: on-step(2))\n\n  #task[Finish the table.]\n\n  \
                #pause\n\n  Then this.";
    let text = format!("#element task() {{ kind: block }}\n\n{}", slide(body));
    let world = styled(rules, &text);
    let report = report(&world, Target::Pptx);
    assert!(!report.contains("Restyled"), "{report}");
    assert!(slides(&world).concat().contains("C00000"), "{report}");
}

/// What a build's warnings say is left out is not in its deck: what a timer
/// that plays shows is not warned of, though the deck that plays nothing,
/// which the writer reads first, leaves it out.
#[test]
fn what_a_state_shows_is_not_warned_of() {
    let warned = |rules: &str, body: &str, message: &str| {
        let body = format!("  #timer(3min, warn-at: 1min, start: on-step(1))\n\n  {body}");
        let deck = styled(rules, &slide(&body));
        let compiled = folio::compile(&deck, Target::Pptx, Some(&variant())).unwrap();
        let checked = folio::check(&deck, Target::Pptx, Some(&variant())).unwrap();
        assert_eq!(compiled.diagnostics, checked.diagnostics);
        let says = compiled.diagnostics.iter();
        let says = says.filter(|d| d.message.contains(message)).count();
        (slides(&deck)[0].contains("Done"), says)
    };
    // An inline element, alone in its paragraph, plays; in the middle of
    // one it cannot, and its static state leaves it out.
    let inline = "strong { visibility: hidden; }\n\
                  section:has(timer:over) strong { visibility: visible; }\n";
    let spaceless = "takes no space";
    assert_eq!(warned(inline, "*Done*", spaceless), (true, 0));
    assert_eq!(warned(inline, "Now *Done* here", spaceless), (false, 1));
    // A reference to what a state shows has something to refer to.
    let hidden = "hint { visibility: hidden; }\n";
    let shown = format!("{hidden}section:has(timer:over) hint {{ visibility: visible; }}\n");
    let body = "#hint[= Done <done>]\n\n  See @done.";
    let nothing = "nothing to refer to";
    assert_eq!(warned(&shown, body, nothing), (true, 0));
    assert_eq!(warned(hidden, body, nothing), (false, 1));
}

/// A warning of what a deck shows stays the deck's own where the group's
/// other variants, or its PDF build, whose tree the group counts on, say
/// the same (#1712).
#[test]
fn a_decks_own_warning_stays_in_a_numbering_group() {
    let manifest = MANIFEST.replace(
        "[variants.slides]",
        "[numbering-groups.g]\nvariants = [\"slides\", \"other\"]\n\
         shared-counters = [\"figure\"]\n\n[variants.other]\ntargets = [\"pptx\"]\n\n\
         [variants.slides]",
    );
    let rules = "strong { display: hidden; }\n@target pptx { emph { color: red; } }\n";
    let mut deck = styled(rules, &slide("  Now *Done* here, _then_ on."));
    deck.set_manifest(&manifest).unwrap();
    let compiled = folio::compile(&deck, Target::Pptx, Some(&variant())).unwrap();
    let says = compiled.diagnostics.iter();
    let says = says
        .filter(|d| d.message.contains("takes no space"))
        .count();
    assert_eq!(says, 1, "{:?}", compiled.diagnostics);
}

/// What a sample of a live region alone leaves out is warned of too.
#[test]
fn a_samples_warning_reaches_the_build() {
    let body = "  #slider(\"a\", min: 0, max: 2, step: 1, value: 0)\n\n  \
                #live(reserve: (100%, 2cm), samples: ((a: 2),), a => \
                [#if a > 1 [Now *Done* here] else [None]])";
    let mut deck = styled("strong { display: hidden; }\n", &slide(body));
    let manifest = MANIFEST.replace("[components]\n", "[components]\ninputs = {}\n");
    deck.set_manifest(&manifest).unwrap();
    let compiled = folio::compile(&deck, Target::Pptx, Some(&variant())).unwrap();
    let says = compiled.diagnostics.iter();
    let says = says
        .filter(|d| d.message.contains("takes no space"))
        .count();
    assert_eq!(says, 1, "{:?}", compiled.diagnostics);
}

/// What each click on an element plays, by the elements that clicks change:
/// how many effects.
fn clicks(slide: &str) -> Vec<Vec<usize>> {
    slide
        .split("nodeType=\"interactiveSeq\"")
        .skip(1)
        .map(|sequence| {
            let clicks = sequence.split("nodeType=\"clickEffect\"").skip(1);
            clicks
                .map(|click| 1 + click.matches("nodeType=\"withEffect\"").count())
                .collect()
        })
        .collect()
}

const SCORES: &str = "  #score([Team A], target: 2)\n\n  #hint[A has won.]\n\n  \
                      #score([Team B], target: 3)\n\n  #hint[B has won.]";

/// A score plays a change for each click on it, and stays at its last
/// (SPEC §11.3, #1712).
#[test]
fn clicks_on_a_score_play_its_changes() {
    let world = world(&slide("  #score([Team A], target: 3)"));
    let slide = &slides(&world)[0];
    // The figure, and with the last click the disc too.
    assert_eq!(clicks(slide), [[2, 2, 4]], "{slide}");
    for points in ["0", "1", "2", "3"] {
        assert_eq!(slide.matches(&format!("<a:t>{points}</a:t>")).count(), 1);
    }
    // A further click does nothing, and one elsewhere is the slide's.
    assert!(slide.contains("restart=\"never\" fill=\"hold\" evtFilter=\"cancelBubble\""));
    assert!(!slide.contains("mainSeq"), "{slide}");
    // On a shape over all others that shows nothing.
    let (_, trigger) = slide.split_once("name=\"score trigger\"").unwrap();
    assert!(!trigger.contains("<p:cNvPr "), "{trigger}");
    assert!(trigger.contains("<a:alpha val=\"0\"/>"), "{trigger}");
    let report = report(&world, Target::Pptx);
    assert!(report.contains("interactive: 1"), "{report}");
    assert!(!report.contains("Fallback"), "{report}");
}

/// What a score's states restyle plays with the click that brings them, each
/// score apart from the other.
#[test]
fn clicks_restyle_other_elements() {
    let world = world(&slide(SCORES));
    let slide = &slides(&world)[0];
    assert_eq!(clicks(slide), [vec![2, 5], vec![2, 2, 5]], "{slide}");
    assert_eq!(on_paragraphs(slide, "entr").len(), 2);
    assert!(slide.contains("A has won.") && slide.contains("B has won."));
    let report = report(&world, Target::Pptx);
    assert!(report.contains("interactive: 2"), "{report}");
    assert!(!report.contains("Restyled"), "{report}");
}

/// Clicks on two elements come in any order, so what both change keeps its
/// static state; so does what a step or a clock changes too.
#[test]
fn what_clicks_and_something_else_change_keeps_its_static_state() {
    // A first win, or both.
    for rule in [
        "section:has(score:won) .both { visibility: visible; }",
        "section:has(score:won) .both { visibility: hidden; }\n\
         section:has(score.a:won):has(score.b:won) .both { visibility: visible; }",
        // The one what holds it, the other what it holds.
        "section:has(score.a:won) list { color: #c00000; }\n\
         section:has(score.b:won) .both { visibility: visible; }",
    ] {
        let text = "  #score(class: \"a\", [Team A], target: 2)\n\n  \
                    #score(class: \"b\", [Team B], target: 2)\n\n  \
                    - One\n\n    #hint(class: \"both\")[A team has won.]";
        let world = styled(rule, &slide(text));
        let slide = &slides(&world)[0];
        assert_eq!(clicks(slide), [[2, 4], [2, 4]], "{rule}: {slide}");
        assert!(!slide.contains("A team has won."), "{rule}: {slide}");
        let report = report(&world, Target::Pptx);
        assert!(report.contains("Restyled"), "{rule}: {report}");
    }
    // A timer beside it.
    let rules = "section:has(score:won) .tip { color: #c00000; }\n\
                 section:has(timer:over) .tip { visibility: visible; }";
    let text = "  #timer(3min, start: on-step(1))\n\n  #score([Team A], target: 2)\n\n  \
                #hint(class: \"tip\")[Use the gradient.]";
    let world = styled(rules, &slide(text));
    let slide = &slides(&world)[0];
    assert_eq!(clicks(slide), [[2, 4]], "{slide}");
    assert!(slide.contains("wheel(1)") && !slide.contains("gradient"));
    // And a step.
    let rules = ".tip { visibility: visible; }\n\
                 section:has(score:won) .tip { color: #c00000; }";
    let text = "  #score([Team A], target: 2)\n\n  #pause\n\n  \
                #hint(class: \"tip\")[Use the gradient.]";
    let world = styled(rules, &self::slide(text));
    let slide = slides(&world).pop().unwrap();
    assert_eq!(clicks(&slide), [[2, 4]], "{slide}");
    assert!(slide.contains("gradient") && !slide.contains("C00000"));
    // One that a step brings in after a click may have come: no action of the
    // step shows it where the first state hides it.
    let text = "  #score([Team A], target: 2)\n\n  #pause\n\n  Read on.\n\n  \
                #hint(class: \"tip\")[Use the gradient.]";
    let rules = "section:has(score:won) .tip { visibility: visible; }";
    let world = styled(rules, &self::slide(text));
    let slides = slides(&world);
    assert_eq!(slides.len(), 1);
    assert_eq!(clicks(&slides[0]), [[2, 4]], "{}", slides[0]);
    assert!(slides[0].contains("Read on.") && !slides[0].contains("gradient"));
    assert!(report(&world, Target::Pptx).contains("Restyled"));
}

/// A clock and clicks on one slide change each its own.
#[test]
fn a_timer_and_a_score_play_beside_each_other() {
    let rules = ".own { visibility: visible; }\n\
                 section:has(score:won) .own { color: #c00000; }\n\
                 section:has(timer:over) .tip { visibility: visible; }";
    let text =
        format!("{RESTYLED}\n\n  #score([Team A], target: 2)\n\n  #hint(class: \"own\")[Read on.]");
    let world = styled(rules, &slide(&text));
    let slide = &slides(&world)[0];
    assert_eq!(clicks(slide), [[2, 5]], "{slide}");
    let entered = on_paragraphs(slide, "entr");
    assert_eq!(entered, [("1".into(), 180_000, "1".into())]);
    let report = report(&world, Target::Pptx);
    assert!(report.contains("interactive: 1") && report.contains("timed: 1"));
}

/// An element that another's states change does not play by clicks, as the
/// two may come in any order: it is in its static state.
#[test]
fn a_score_that_something_else_changes_stands_still() {
    let hides = "section:has(timer:over) score { visibility: hidden; }";
    let text = "  #timer(3min, start: on-step(1))\n\n  #score([Team A], target: 2)\n\n  \
                #hint[A has won.]";
    let timed = styled(hides, &slide(text));
    // One that a step brings in, or that an earlier PowerPoint slide shows.
    let later = world(&slide(
        "  First.\n\n  #pause\n\n  #score([Team A], target: 2)",
    ));
    // One with a click that changes nothing in view before one that does.
    let mut unseen = world(&slide("  #score([Team A], target: 3)"));
    let lib = LIB.replace("[#now.points]", "[#calc.max(now.points, 1)]");
    unseen.set_source("school/lib.fol", &lib).unwrap();
    // One of whose drawing another score's state changes a part.
    let inside = "section:has(score.a:won) score.b score-drawing { visibility: hidden; }";
    let text = "  #score(class: \"a\", [Team A], target: 1)\n\n  \
                #score(class: \"b\", [Team B], target: 2)\n\n  End.";
    let world = styled(inside, &slide(text));
    let both = &slides(&world)[0];
    assert_eq!(clicks(both).len(), 2, "{both}");
    assert!(report(&world, Target::Pptx).contains("element: \"score-drawing\", reason: Restyled"));
    // Where its own states are read too, it stands still as a whole.
    let read = format!("{inside}\nsection:has(score.b:won) .tip {{ visibility: visible; }}");
    let text = format!("{text}\n\n  #hint(class: \"tip\")[Read on.]");
    let world = styled(&read, &slide(&text));
    let one = &slides(&world)[0];
    assert_eq!(clicks(one).len(), 1, "{one}");
    assert!(!one.contains("Read on."), "{one}");
    assert!(report(&world, Target::Pptx).contains("element: \"score\", reason: Fallback"));
    // And one beside an animation whose frames are slides of their own.
    let moving = "  #score([Team A], target: 2)\n\n  #animate(from: 0s, to: 1s, start: on-step(1), t => [\n    \
                  #draw[#shape(circle((0, 0), 5 + 10 * (t / 1s)), class: \"ball\")]\n  ])";
    let rules = "animate { animation-frames: 4; }\ndraw { export-as: native; width: 2cm; }";
    let frames = styled(rules, &slide(moving));
    assert!(slides(&frames).len() > 1);
    // On a slide whose other drawings a step changes too.
    let text = format!(
        "{moving}\n\n  #draw(class: \"mark\")[#shape(circle((0, 0), 5))]\n\n  \
         #pause\n\n  Read on."
    );
    let steps = format!("{rules}\ndraw.mark shape:step(2) {{ fill: #c00000; }}");
    let stepped = styled(&steps, &slide(&text));
    assert!(slides(&stepped).len() > 2);
    // An animation that never starts makes no slides, whatever else plays.
    let never = moving.replace("on-step(1)", "on-step(2)");
    let text = format!("{never}\n\n  #hint(class: \"tip\")[Read on.]");
    let shows = format!("{rules}\nsection:has(score:won) .tip {{ visibility: visible; }}");
    let never = slides(&styled(&shows, &slide(&text)));
    assert_eq!(never.len(), 1);
    assert_eq!(clicks(&never[0]).len(), 1, "{}", never[0]);
    for world in [timed, later, unseen, frames, stepped] {
        let slide = slides(&world).pop().unwrap();
        assert!(!slide.contains("interactiveSeq"), "{slide}");
        assert!(!slide.contains("A has won."), "{slide}");
        assert!(report(&world, Target::Pptx).contains("element: \"score\", reason: Fallback"));
    }
}

/// A click that starts an element is its first.
#[test]
fn a_click_starts_an_element_that_clicks_change() {
    let mut world = world(&slide("  #score([Team A], target: 2, start: on-click)"));
    let lib = LIB
        .replace(
            "team: content, target: int = 5)",
            "team: content, target: int = 5, start: start = none)",
        )
        .replace(
            "if event.kind == \"click\" and now.state == \"counting\"",
            "if event.kind in (\"start\", \"click\") and now.state == \"counting\"",
        );
    assert_ne!(lib, LIB);
    world.set_source("school/lib.fol", &lib).unwrap();
    let slide = &slides(&world)[0];
    assert_eq!(clicks(slide), [[2, 4]], "{slide}");
}

/// A step that only starts a video (D-2249-2) has its click before the one
/// added for a timer, which keeps its own.
#[test]
fn a_video_and_a_timer_have_a_click_each() {
    let manifest = MANIFEST.replace("[components]\n", "[components]\nmedia = {}\n");
    let text = slide(
        "  #video(\"https://vimeo.com/76979871\", alt: \"A\", start: on-step(2), width: 5cm)\n\n  \
         #timer(1min)",
    );
    let xml = slides(&world_of(&manifest, &text)).join("");
    let clicks: Vec<&str> = xml.split("nodeType=\"clickEffect\"").collect();
    assert!(clicks.len() >= 3, "{xml}");
    assert!(clicks[1].contains("playFrom(0.0)"), "{xml}");
    assert!(!clicks[2].contains("playFrom(0.0)"), "{xml}");
}

/// PowerPoint's next click ends a timer, so one that runs on over a video's
/// stands still, as one that runs on over a pause does.
#[test]
fn a_timer_stands_still_where_a_later_click_starts_a_video() {
    let manifest = MANIFEST.replace("[components]\n", "[components]\nmedia = {}\n");
    let made = |step: u32| {
        let text = slide(&format!(
            "  #video(\"https://vimeo.com/76979871\", alt: \"A\", start: on-step({step}), \
             width: 5cm)\n\n  #timer(1min, start: on-step(1))"
        ));
        report(&world_of(&manifest, &text), Target::Pptx)
    };
    assert_ne!(made(1), made(2));
    assert!(made(2).contains("Clicks"), "{}", made(2));
}
