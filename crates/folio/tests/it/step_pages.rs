//! PDF step pages and handouts (SPEC §10.1, §10.4): a deck shows each slide
//! once per step, with what the step hides left out, its pages labelled
//! 4a, 4b … and every page but each slide's last a copy; a handout shows
//! each slide once, at its last step. Each case is a golden file of the
//! pages in `tests/step_pages/`; `FOLIO_BLESS=1` rewrites them.

use std::fmt::Write as _;
use std::path::PathBuf;

use folio::{Fragment, FragmentItem, Name, Pages, Target, World};
use folio_component::Paint;

/// A world of a slides variant and a handout variant, whose overlay
/// flattens the deck.
fn world(sheet: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [variants.slides]\ntargets = [\"pdf\"]\n\n\
                    [variants.handout]\ntargets = [\"pdf\"]\n\
                    styles = [\"styles/handout.fsty\"]\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source(
            "styles/main.fsty",
            &format!("doc {{ font: \"Source Serif 4\"; }}\n{sheet}"),
        )
        .unwrap();
    world
        .set_source("styles/handout.fsty", "doc { animation: flatten; }\n")
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

fn variant(name: &str) -> Option<Name> {
    Some(Name::new(name).unwrap())
}

/// The text of a page's runs, each with its colour where it is not black;
/// whether any of it is a copy (an artifact); and the text that is not,
/// which a copy keeps tagged as the last page that shows it (#913).
fn page_text(fragment: &Fragment) -> (String, bool, String) {
    fn walk(
        fragment: &Fragment,
        artifact: bool,
        out: &mut Vec<String>,
        tagged: &mut Vec<String>,
        copy: &mut bool,
    ) {
        for (_, item) in &fragment.items {
            match item {
                FragmentItem::Group(group) => {
                    *copy |= group.artifact;
                    walk(group, artifact || group.artifact, out, tagged, copy);
                }
                FragmentItem::Text(run) => {
                    let text: String = run
                        .glyphs
                        .iter()
                        .map(|g| &run.text[g.range.start as usize..g.range.end as usize])
                        .collect();
                    if !artifact {
                        tagged.push(text.clone());
                    }
                    match run.fill {
                        Paint::Solid(color) if color != folio_component::Color::BLACK => {
                            out.push(format!("{text} [{color:?}]"));
                        }
                        _ => out.push(text),
                    }
                }
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    let mut tagged = Vec::new();
    let mut copy = false;
    walk(fragment, false, &mut out, &mut tagged, &mut copy);
    (out.join(" "), copy, tagged.join(" "))
}

/// A build's pages, as the golden files write them: diagnostics, then each
/// page with its label.
fn dump(world: &World, name: &str) -> String {
    let mut out = String::new();
    let compiled = folio::compile(world, Target::Pdf, variant(name).as_ref()).unwrap();
    for diagnostic in &compiled.diagnostics {
        writeln!(
            out,
            "{}: {}",
            diagnostic.severity.name(),
            diagnostic.message
        )
        .unwrap();
    }
    let pages: Pages = folio::deck_pages(world, Target::Pdf, variant(name).as_ref())
        .unwrap()
        .unwrap();
    for (i, page) in pages.pages.iter().enumerate() {
        let label = match pages.labels.get(i) {
            Some(label) => match label.step {
                Some(step) => format!("{}{}", label.slide, letters(step)),
                None => label.slide.to_string(),
            },
            None => (i + 1).to_string(),
        };
        let (text, copy, tagged) = page_text(&page.fragment);
        let copy = match (copy, tagged.trim().is_empty()) {
            (false, _) => String::new(),
            (true, true) => " (copy)".into(),
            (true, false) => format!(" (copy, tagged: {:?})", tagged.trim()),
        };
        writeln!(out, "page {label}{copy}: {text}").unwrap();
    }
    out
}

/// A step as its label writes it: a, b … z, aa, ab.
fn letters(mut n: u32) -> String {
    let mut out = Vec::new();
    while n > 0 {
        n -= 1;
        out.push(char::from(b'a' + (n % 26) as u8));
        n /= 26;
    }
    out.iter().rev().collect()
}

/// Checks a case against its golden file, or writes it with `FOLIO_BLESS`.
fn check(name: &str, actual: &str) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/step_pages")
        .join(format!("{name}.txt"));
    if std::env::var_os("FOLIO_BLESS").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, actual).unwrap();
        return;
    }
    let expected = std::fs::read_to_string(&path)
        .unwrap_or_else(|_| panic!("no golden file {}: run with FOLIO_BLESS=1", path.display()));
    assert_eq!(
        actual, expected,
        "{name}: the pages differ from their golden file"
    );
}

const EXAMPLE_SHEET: &str = "alert { emphasis-effect: color(#d62728); }\n\
                             emph:step(4) { color: #1f77b4; }\n";

/// The example of SPEC §10.1, with a slide after it of one step, and
/// content the handout keeps.
const EXAMPLE: &str = "#slide[\n\
                       = Projectile motion\n\
                       #only(\"1-2\", handout: \"keep\")[Kept on the handout.]\n\
                       + Horizontal velocity is _constant_ #pause\n\
                       + Vertical acceleration is $g$ #pause\n\
                       #only(\"3\")[#figure[A parabola.]]\n\
                       #uncover(\"3-\")[The path is a parabola.]\n\
                       #alert(\"4\")[Air resistance is neglected.]\n\
                       ]\n\n\
                       #slide[A slide of one step.]\n";

/// One page per step: the first three steps are copies; `#only` content
/// is on its steps only, what a pause or `#uncover` hides is left out with
/// its space kept, and the alert and the `:step` rule colour their text.
#[test]
fn step_pages_of_the_example() {
    let world = world(EXAMPLE_SHEET, EXAMPLE);
    check("example", &dump(&world, "slides"));
}

/// The handout: each slide once, in its final state, keeping what
/// `handout: keep` marks and warning of the `#only` content it leaves out.
#[test]
fn a_handout_shows_each_slide_once() {
    let world = world(EXAMPLE_SHEET, EXAMPLE);
    check("handout", &dump(&world, "handout"));
}

/// Labels: a slide of 28 steps goes on past `z` to `aa` and `ab`, with a
/// warning; a slide of one step is labelled with its number alone.
#[test]
fn labels_past_z() {
    let pauses: String = (1..28).map(|i| format!("{i} #pause ")).collect();
    let world = world("", &format!("#slide[One.]\n\n#slide[{pauses}28]\n"));
    let out = dump(&world, "slides");
    let labels: Vec<&str> = out
        .lines()
        .filter_map(|line| line.strip_prefix("page "))
        .map(|line| line.split([' ', ':']).next().unwrap())
        .collect();
    let mut expected = vec!["1".to_string()];
    expected.extend((1..=28).map(|i| format!("2{}", letters(i))));
    assert_eq!(labels, expected);
    assert!(out.contains("warning: this slide has 28 steps"), "{out}");
}

/// A deck whose slides have one step each keeps its pages and plain
/// numbers.
#[test]
fn a_deck_without_steps_is_its_pages() {
    let world = world("", "#slide[One.]\n\n#slide[Two.]\n");
    let pages = folio::deck_pages(&world, Target::Pdf, variant("slides").as_ref())
        .unwrap()
        .unwrap();
    assert_eq!(pages.pages.len(), 2);
    assert!(pages.labels.is_empty());
}

/// The written PDF has one page per step, labelled 1a … 1d and 2.
#[test]
fn the_pdf_is_labelled_by_slide_and_step() {
    let world = world(EXAMPLE_SHEET, EXAMPLE);
    let compiled = folio::compile(&world, Target::Pdf, variant("slides").as_ref()).unwrap();
    let pdf = compiled.output.expect("a PDF");
    let count = pdf.windows(11).filter(|w| w == b"/Type/Page/").count();
    assert_eq!(count, 5);
    assert!(pdf.windows(11).any(|w| w == b"/PageLabels"));
}

/// A slide of which a step lays nothing out keeps a blank page on that
/// step, so its steps and labels stay in order (SPEC §10.4).
#[test]
fn a_step_with_nothing_laid_out_is_a_blank_page() {
    let world = world(
        "",
        "#slide[First.]\n\n#slide[#only(\"2-\")[Later.]]\n\n#slide[Last.]\n",
    );
    check("blank-step", &dump(&world, "slides"));
}

/// Flattening is for slides and the `doc` element: elsewhere it warns, and
/// a deck that flattens one slide warns of no other slide's `#only`.
#[test]
fn flatten_where_it_applies() {
    let world = world(
        "paragraph { animation: flatten; }\nslide.flat { animation: flatten; }\n",
        "#slide(class: \"flat\")[Flat. #pause Later.]\n\n\
         #slide[Shown. #only(\"1\")[On one only.]\n\n#pause\n\nMore.]\n",
    );
    check("flatten-where", &dump(&world, "slides"));
}

/// Each slide's transition plays on its first page only, not on its later
/// steps (SPEC §10.4): `wipe(from-left)` is a `Wipe` from the left edge
/// over 0.4 s, `fade` a `Fade` at the viewer's speed.
#[test]
fn a_slide_transition_is_on_its_first_page() {
    let world = world(
        &format!(
            "{EXAMPLE_SHEET}slide {{ transition: wipe(from-left) 400ms; }}\n\
             slide.last {{ transition: fade; }}\n"
        ),
        &EXAMPLE.replace(
            "#slide[A slide of one step.]",
            "#slide(class: \"last\")[A slide of one step.]",
        ),
    );
    let slides = variant("slides");
    let pages = folio::deck_pages(&world, Target::Pdf, slides.as_ref())
        .unwrap()
        .unwrap();
    let at: Vec<(usize, &str)> = pages
        .transitions
        .iter()
        .map(|(page, effect)| (*page, effect.name.as_str()))
        .collect();
    assert_eq!(at, vec![(0, "wipe"), (4, "fade")]);
    let compiled = folio::compile(&world, Target::Pdf, slides.as_ref()).unwrap();
    let pdf = compiled.output.expect("a PDF");
    let text = String::from_utf8_lossy(&pdf);
    assert_eq!(text.matches("/Type/Trans").count(), 2, "one per slide");
    assert!(text.contains("/Type/Trans/S/Wipe/D 0.4/Di 0"), "the wipe");
    assert!(text.contains("/Type/Trans/S/Fade>>"), "the fade");
}

/// A deck of slides of one step each keeps its plain pages, with each
/// slide's transition on its page.
#[test]
fn a_deck_without_steps_has_its_transitions() {
    let world = world(
        "slide { transition: zoom 1s; }\n",
        "#slide[One.]\n\n#slide[Two.]\n",
    );
    let compiled = folio::compile(&world, Target::Pdf, variant("slides").as_ref()).unwrap();
    let pdf = compiled.output.expect("a PDF");
    let text = String::from_utf8_lossy(&pdf);
    assert_eq!(
        text.matches("/Type/Trans/S/Box/D 1/M/O").count(),
        2,
        "{}",
        text.matches("/Type/Trans").count()
    );
}

/// A transition without a duration of its own takes the slide's
/// `duration`; a handout, which is for paper, has no transitions; and of
/// an empty first slide and the next, which start on the same page, the
/// next's transition is the page's.
#[test]
fn transitions_take_duration_and_skip_handouts() {
    let world = world(
        "slide { transition: fade; duration: 300ms; }\n\
         slide.empty { transition: zoom; }\n",
        "#slide(class: \"empty\")[]\n\n#slide[Two.]\n\n#slide[Three.]\n",
    );
    let pdf = |name: &str| {
        let compiled = folio::compile(&world, Target::Pdf, variant(name).as_ref()).unwrap();
        String::from_utf8_lossy(&compiled.output.expect("a PDF")).into_owned()
    };
    let slides = pdf("slides");
    assert_eq!(
        slides.matches("/Type/Trans/S/Fade/D 0.3>>").count(),
        2,
        "{slides:.0}"
    );
    assert!(!slides.contains("/S/Box"), "the empty slide's zoom");
    assert!(!pdf("handout").contains("/Type/Trans"));
}

/// Text after a `#pause` in its paragraph is left out on the steps before
/// the pause, on its line and on later lines, with the text before it
/// kept (#910): in a paragraph that runs over several lines, in a loop
/// whose text repeats one node, with a variable shown before and after the
/// pause, in a list item, with a variable whose text has a combining mark
/// or runs from right to left, and with one of a single glyph shown twice
/// in a row.
#[test]
fn text_after_a_pause_in_its_paragraph_waits_for_its_step() {
    let long = "And a long sentence that runs on past the end of its line. ".repeat(6);
    let world = world(
        "slide.he { font: \"New Computer Modern\"; }\n",
        &format!(
            "#let x = [hi]\n\n\
             #slide[A. #pause B. #pause C. {long}]\n\n\
             #slide[#for i in range(3) [Item #pause ]]\n\n\
             #slide[#x #pause #x]\n\n\
             #slide[- One #pause two.]\n\n\
             #let e = [Cafe\u{301}]\n\n\
             #slide[#e #pause #e]\n\n\
             #let h = [שלום עולם]\n\n\
             #slide(class: \"he\")[#h #pause #h]\n\n\
             #let a = [a]\n\n\
             #slide[#a#a #pause #a]\n"
        ),
    );
    let pages = folio::deck_pages(&world, Target::Pdf, variant("slides").as_ref())
        .unwrap()
        .unwrap();
    assert!(
        pages.pages[2].lines.len() > 1,
        "the paragraph runs over lines"
    );
    check("pause-in-paragraph", &dump(&world, "slides"));
}

/// Every element instance a deck's pages show is tagged on one page at
/// least, outside a copy: `#only` content of earlier steps is tagged on
/// the last page that shows it, so the structure holds all of the slide
/// (SPEC §11.1, #913), also where that step runs over several pages.
#[test]
fn every_element_is_tagged_on_some_page() {
    fn walk(
        fragment: &Fragment,
        artifact: bool,
        all: &mut std::collections::HashSet<folio_component::Location>,
        tagged: &mut std::collections::HashSet<folio_component::Location>,
    ) {
        let mut locations = vec![fragment.location()];
        for (_, item) in &fragment.items {
            match item {
                FragmentItem::Group(group) => walk(group, artifact || group.artifact, all, tagged),
                FragmentItem::Text(run) => {
                    locations.extend((0..run.glyphs.len()).map(|i| run.instance(i)));
                }
                FragmentItem::Object(object) => locations.push(object.location),
                FragmentItem::Image(image) => locations.push(image.location),
                _ => {}
            }
        }
        for location in locations {
            if location != folio_component::Location::DETACHED {
                all.insert(location);
                if !artifact {
                    tagged.insert(location);
                }
            }
        }
    }
    let world = world(
        EXAMPLE_SHEET,
        &format!(
            "{EXAMPLE}\n#slide[Shown #only(\"1\")[on one] then. #pause More.]\n\n\
             #slide[#only(\"1\")[{}]\n\n#pause\n\nMore.]\n",
            "A sentence long enough to fill a slide's lines. ".repeat(120)
        ),
    );
    let pages = folio::deck_pages(&world, Target::Pdf, variant("slides").as_ref())
        .unwrap()
        .unwrap();
    // The last slide's first step runs over two pages or more.
    let first_steps = pages
        .labels
        .iter()
        .filter(|label| label.slide == 4 && label.step == Some(1))
        .count();
    assert!(first_steps > 1, "the step overflows its slide");
    let mut all = std::collections::HashSet::new();
    let mut tagged = std::collections::HashSet::new();
    for page in pages.pages.iter() {
        walk(&page.fragment, false, &mut all, &mut tagged);
    }
    let untagged: Vec<_> = all.difference(&tagged).collect();
    assert!(untagged.is_empty(), "shown but never tagged: {untagged:?}");
}

/// Text after a pause in a drawing's label waits for its step on the PDF
/// step pages, as text after a pause in a paragraph does (#1270): a label
/// has no box of its own on the page.
#[test]
fn text_after_a_pause_in_a_drawing_label_waits_for_its_step() {
    let world = world(
        "",
        "#slide[\n\
         #draw(unit: 1cm, alt: \"A force.\")[\n\
         \x20 #arrow((0, 0), (3, 0), label: [Force #pause Hidden])\n\
         ]\n]\n",
    );
    let pages = folio::deck_pages(&world, Target::Pdf, variant("slides").as_ref())
        .unwrap()
        .unwrap();
    let texts: Vec<String> = pages
        .pages
        .iter()
        .map(|page| page_text(&page.fragment).0)
        .collect();
    assert_eq!(texts.len(), 2, "{texts:?}");
    assert!(
        texts[0].contains("Force") && !texts[0].contains("Hidden"),
        "{texts:?}"
    );
    assert!(texts[1].contains("Hidden"), "{texts:?}");
}

/// A label's text after its pause is left out only in its own drawing's
/// line: the same node elsewhere, in the body or in another drawing whose
/// pause the step has reached, stays (#1270).
#[test]
fn a_label_s_pause_leaves_out_only_its_own_text() {
    let world = world(
        "",
        "#let v = [speed]\n\n\
         #slide[\n\
         The #v of it.\n\n\
         #draw(unit: 1cm, alt: \"A force.\")[\n\
         \x20 #arrow((0, 0), (3, 0), label: [Force #pause #v])\n\
         ]\n\n\
         #for i in range(2) [\n\
         \x20 #draw(unit: 1cm, alt: \"An arrow.\")[#arrow((0, 0), (1, 0), label: [F #pause G])]\n\n\
         ]\n]\n",
    );
    let pages = folio::deck_pages(&world, Target::Pdf, variant("slides").as_ref())
        .unwrap()
        .unwrap();
    let texts: Vec<String> = pages
        .pages
        .iter()
        .map(|page| page_text(&page.fragment).0)
        .collect();
    assert_eq!(texts.len(), 4, "{texts:?}");
    // Step 1: the body's `speed` shows; no label's text after its pause.
    assert_eq!(texts[0].matches("speed").count(), 1, "{texts:?}");
    assert_eq!(texts[0].matches('G').count(), 0, "{texts:?}");
    // Step 2 reaches the first label's pause; step 3 the first loop
    // drawing's, step 4 the second's.
    assert_eq!(texts[1].matches("speed").count(), 2, "{texts:?}");
    assert_eq!(texts[2].matches('G').count(), 1, "{texts:?}");
    assert_eq!(texts[3].matches('G').count(), 2, "{texts:?}");
}

/// Each label of a drawing is a box of its own, so a pause in one leaves
/// out only its own text, even where another label of the same drawing
/// shows the same node (#1276).
#[test]
fn a_label_s_pause_spares_another_label_of_its_drawing() {
    let world = world(
        "",
        "#let v = [speed]\n\n\
         #slide[\n\
         #draw(unit: 1cm, alt: \"Two arrows.\")[\n\
         \x20 #arrow((0, 0), (3, 0), label: [#v])\n\
         \x20 #arrow((0, 0), (0, 3), label: [Force #pause #v])\n\
         ]\n]\n",
    );
    let pages = folio::deck_pages(&world, Target::Pdf, variant("slides").as_ref())
        .unwrap()
        .unwrap();
    let texts: Vec<String> = pages
        .pages
        .iter()
        .map(|page| page_text(&page.fragment).0)
        .collect();
    assert_eq!(texts.len(), 2, "{texts:?}");
    assert_eq!(texts[0].matches("speed").count(), 1, "{texts:?}");
    assert_eq!(texts[1].matches("speed").count(), 2, "{texts:?}");
}
