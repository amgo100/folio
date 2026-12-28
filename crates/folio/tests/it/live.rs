//! Live regions on static targets (SPEC §10.6): their functions read the
//! inputs in scope and bound values, they are sealed, and a deck shows
//! each of their samples on a page of its own.

use folio::{Diagnostic, Severity, Target, World};

use super::support::diagnostics;

const MANIFEST: &str = "[components]\nunits = {}\ninputs = {}\n\"@school/clock\" = { path = \"clock\" }\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en\"\nstyles = [\"styles/main.fsty\"]\n";

fn world(style: &str, text: &str) -> World {
    let mut world = World::new(MANIFEST).unwrap();
    super::clock::add(&mut world);
    world.set_source("styles/main.fsty", style).unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

fn errors(world: &World) -> Vec<Diagnostic> {
    diagnostics(world)
        .into_iter()
        .filter(|d| d.severity == Severity::Error)
        .collect()
}

/// The text of each page of the written PDF, its words separated by single
/// spaces.
fn pages(world: &World) -> Vec<String> {
    let compiled = folio::compile(world, Target::Pdf, None).unwrap();
    let pdf = compiled.output.expect("a PDF");
    folio_pdf::extract_text(&pdf)
        .expect("the PDF reads back")
        .pages
        .iter()
        .map(|p| p.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect()
}

const SLIDE: &str = "#slide[\n  #slider(\"angle\", label: [Angle], min: 10, max: 80, value: 45)\n\n  \
    #toggle(\"air\", label: [Air])\n\n  \
    #live((angle, air) => [Range at #angle degrees, air #air.])\n]\n";

#[test]
fn a_region_shows_its_inputs_defaults() {
    let w = world("", SLIDE);
    assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
    let shown = pages(&w).join(" ");
    assert!(shown.contains("Range at 45 degrees, air false."), "{shown}");
}

#[test]
fn parameters_name_inputs_in_scope_or_bindings() {
    let w = world(
        "",
        "#slide[\n  #slider(\"angle\", min: 0, max: 1)\n  #live((angel) => [x])\n]\n",
    );
    let found = errors(&w);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0]
            .message
            .contains("`angel` names no input in scope and no `bind:` entry"),
        "{found:?}"
    );
    assert!(found[0].hints.iter().any(|h| h.contains("`angle`")));
    // An input of an `#inputs` is in scope inside it only.
    let w = world(
        "",
        "#slide[\n  #inputs[#toggle(\"t\") #live((t) => [in])]\n  #live((t) => [out])\n]\n",
    );
    let found = errors(&w);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].message.contains("`t` names no input"), "{found:?}");
    // A bound value: how long a countdown's clock has run, at its default.
    let w = world(
        "",
        "#slide[\n  #countdown(5min) <timer:task>\n  \
         #live(bind: (run: <timer:task>.elapsed), (run) => [#run run])\n]\n",
    );
    assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
    assert!(pages(&w).join(" ").contains("0.0s run"), "{:?}", pages(&w));
}

#[test]
fn a_region_is_sealed() {
    for (inner, what) in [
        ("#footnote[n]", "a note"),
        ("#strong[x] <here>", "a label"),
        ("= Head", "a heading"),
        ("#pause", "a step control"),
    ] {
        let w = world(
            "",
            &format!("#slide[\n  #toggle(\"t\")\n  #live((t) => [{inner}])\n]\n"),
        );
        let found = errors(&w);
        assert!(
            found
                .iter()
                .any(|d| d.message.contains(&format!("cannot hold {what}"))),
            "{inner}: {found:?}"
        );
    }
    let w = world("", "#slide[#live((t) => [x])[body]]\n");
    assert!(
        errors(&w)
            .iter()
            .any(|d| d.message.contains("takes no content")),
        "{:?}",
        errors(&w)
    );
}

#[test]
fn a_region_stands_on_an_explicit_slide() {
    let w = world("", "#live(() => [x])\n");
    let found = errors(&w);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].message.contains("only a `#slide` can hold it"),
        "{found:?}"
    );
}

const SAMPLED: &str = "#slide[\n  \
    #slider(\"angle\", label: [Angle], min: 10, max: 80, value: 45, unit: \"deg\")\n\n  \
    #live(samples: ((angle: 30), (angle: 60)), (angle) => [Range at #angle degrees.])\n]\n\n\
    #slide[Next.]\n";

#[test]
fn a_deck_shows_each_sample_on_a_page_of_its_own() {
    let w = world("", SAMPLED);
    assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
    let shown = pages(&w);
    assert_eq!(shown.len(), 4, "{shown:?}");
    assert!(shown[0].contains("Range at 45 degrees."), "{shown:?}");
    assert!(!shown[0].contains("30"), "{shown:?}");
    // The sample's value, in the region and in its input's caption.
    assert!(shown[1].contains("Range at 30 degrees."), "{shown:?}");
    assert!(shown[1].contains("Angle: 30°"), "{shown:?}");
    assert!(shown[2].contains("Range at 60 degrees."), "{shown:?}");
    assert!(shown[2].contains("Angle: 60°"), "{shown:?}");
    assert_eq!(shown[3], "Next.");
    // Labelled 1, 1-s1, 1-s2, 2.
    let labels: Vec<(u32, Option<u32>, Option<u32>)> = folio::deck_pages(&w, Target::Pdf, None)
        .unwrap()
        .unwrap()
        .labels
        .iter()
        .map(|l| (l.slide, l.step, l.sample))
        .collect();
    assert_eq!(
        labels,
        [
            (1, None, None),
            (1, None, Some(1)),
            (1, None, Some(2)),
            (2, None, None)
        ]
    );
    // `live-static: default` shows the defaults alone.
    let w = world("live { live-static: default; }\n", SAMPLED);
    assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
    assert_eq!(pages(&w).len(), 2);
}

#[test]
fn a_sample_page_shows_the_last_step_its_region_is_on() {
    let w = world(
        "",
        "#slide[\n  #toggle(\"t\", label: [Drag])\n\n  First.\n\n  #only(\"2\")[\n    \
         #live(samples: ((t: true),), (t) => [Drag is #t.])\n  ]\n\n  #pause\n\n  Then.\n\n  \
         #pause\n\n  Last.\n]\n",
    );
    assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
    let shown = pages(&w);
    // Steps a, b, c, then the sample at step 2, where the region is last.
    assert_eq!(shown.len(), 4, "{shown:?}");
    assert!(shown[3].contains("Drag is true."), "{shown:?}");
    assert!(shown[3].contains("Drag: on"), "{shown:?}");
    assert!(shown[3].contains("Then."), "{shown:?}");
    assert!(!shown[3].contains("Last."), "{shown:?}");
}

#[test]
fn a_regions_reserve_is_a_sizing_hint() {
    // Allowed in strict mode, as layout data of the region.
    let manifest = format!("{MANIFEST}\n[formatting]\nmode = \"strict\"\n");
    let mut w = world(
        "",
        "#slide[\n  #toggle(\"t\")\n  #live(reserve: (6cm, 2cm), (t) => [x])\n]\n",
    );
    w.set_manifest(&manifest).unwrap();
    let found = diagnostics(&w);
    assert!(
        found.iter().all(|d| d.severity != Severity::Error),
        "{found:?}"
    );
}

/// The baseline of the first run that shows `word` on a page.
fn on_page(page: &folio::Fragment, word: &str) -> Option<f64> {
    fn walk(fragment: &folio::Fragment, y: f64, word: &str) -> Option<f64> {
        fragment.items.iter().find_map(|(pos, item)| {
            let y = y + pos.y.to_pt();
            match item {
                folio::FragmentItem::Group(group) => walk(group, y, word),
                folio::FragmentItem::Text(run) if run.text.contains(word) => Some(y),
                _ => None,
            }
        })
    }
    walk(page, 0.0, word)
}

/// The baseline of the first run that shows `word` on the first page.
fn baseline(world: &World, word: &str) -> f64 {
    let pages = folio::deck_pages(world, Target::Pdf, None)
        .unwrap()
        .unwrap();
    on_page(&pages.pages[0].fragment, word).unwrap()
}

/// What follows a region stands below the height its `reserve` gives it,
/// padding and borders included, so that a rendering at other values moves
/// nothing (SPEC §10.6, #2027).
#[test]
fn a_region_keeps_its_reserved_height() {
    let style = |extra: &str| {
        format!(
            "live {{ space-before: 0pt; space-after: 0pt; {extra} }}\nparagraph {{ space-before: 0pt; space-after: 0pt; }}\n"
        )
    };
    let text = |reserve: &str| {
        format!("#slide[\n  #toggle(\"t\")\n  #live({reserve}(t) => [Region])\n\n  After\n]\n")
    };
    let below = |style: &str, reserve: &str| {
        let w = world(style, &text(reserve));
        assert_eq!(errors(&w), []);
        baseline(&w, "After") - baseline(&w, "Region")
    };
    let plain = style("");
    let none = below(&plain, "");
    let four = below(&plain, "reserve: (100%, 4cm), ");
    let six = below(&plain, "reserve: (100%, 6cm), ");
    assert!(four > none + 60.0, "{four} {none}");
    let two = 2.0 / 2.54 * 72.0;
    assert!((six - four - two).abs() < 1e-6, "{six} {four}");
    // Its padding is part of its box: the text moves down in it, not what
    // follows it.
    let padded = below(&style("padding: 10pt;"), "reserve: (100%, 4cm), ");
    assert!((four - padded - 10.0).abs() < 1.0, "{four} {padded}");
    // A `min-height` that is more wins.
    let taller = below(&style("min-height: 6cm;"), "reserve: (100%, 4cm), ");
    assert!((taller - six).abs() < 1e-6, "{taller} {six}");
}

/// A step that restyles a region keeps the box its own style gives it.
#[test]
fn a_restyled_region_keeps_its_reserved_height() {
    let text = "#slide[\n  #toggle(\"t\")\n  #live(reserve: (100%, 4cm), (t) => [Region])\n\n  \
                After\n\n  #pause\n\n  Later\n]\n";
    let after = |rule: &str| {
        let compiled = world(&format!("live:step(2) {{ {rule} }}\n"), text);
        assert_eq!(errors(&compiled), []);
        let pages = folio::deck_pages(&compiled, Target::Pdf, None)
            .unwrap()
            .unwrap();
        assert_eq!(pages.pages.len(), 2);
        [0, 1].map(|page| on_page(&pages.pages[page].fragment, "After").unwrap())
    };
    for rule in ["min-height: 1cm;", "padding: 10pt;", "color: #ff0000;"] {
        let [first, second] = after(rule);
        assert!((first - second).abs() < 1e-6, "{rule} {first} {second}");
    }
}

/// The least height the overflow check accepts holds the region: the box is
/// no taller for the leading at its edges. The steps are half a point, and
/// a gap less than that at the foot may close.
#[test]
fn the_least_reserve_that_fits_is_kept() {
    let w = |tenths: u32| {
        let tall = f64::from(tenths) / 10.0;
        let text = format!(
            "#slide[\n  #toggle(\"t\")\n  #live(reserve: (100%, {tall}pt), (t) => [Region\n\n  \
             End])\n\n  After\n]\n"
        );
        world("", &text)
    };
    let fits = (200..900).step_by(5).find(|&t| errors(&w(t)).is_empty());
    let least = fits.unwrap();
    assert!(least > 200, "{least}");
    let (at, more) = (w(least), w(least + 100));
    let grown = baseline(&more, "After") - baseline(&at, "After");
    assert!((10.0 - 1e-6..10.5).contains(&grown), "{least}: {grown}");
}

#[test]
fn a_region_that_outgrows_its_box_fails_the_build() {
    // A paragraph per unit of `n`: one line at the default, nine at the
    // greatest value.
    let text = |reserve: &str, extra: &str| {
        format!(
            "#slide[\n  #stepper(\"n\", label: [Lines], min: 1, max: 9, value: 1)\n\n  \
             #live(reserve: {reserve}{extra}, (n) => [#for i in range(n) [Line #i.\\\n]])\n]\n"
        )
    };
    let w = world("", &text("(10cm, 1.2cm)", ""));
    let found = errors(&w);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0]
            .message
            .contains("this live region does not fit its reserved box: with `n` = 9,"),
        "{found:?}"
    );
    assert!(
        found[0].message.contains("but `reserve` gives it 1.2cm"),
        "{found:?}"
    );
    assert!(!found[0].span.is_detached());
    // A box that holds the tallest rendering.
    let w = world("", &text("(10cm, 10cm)", ""));
    assert!(errors(&w).is_empty(), "{:?}", errors(&w));
    // Accepted.
    let w = world("live { overflow: clip; }\n", &text("(10cm, 1.2cm)", ""));
    assert!(errors(&w).is_empty(), "{:?}", errors(&w));
    // The renderings measured take no space and are not shown.
    let w = world("", &text("(10cm, 10cm)", ""));
    let shown = pages(&w).join(" ");
    assert!(!shown.contains("Line 8."), "{shown}");
}

#[test]
fn a_region_of_many_combinations_is_checked_in_part() {
    let w = world(
        "",
        "#slide[\n  #slider(\"a\", min: 0, max: 1)\n  #slider(\"b\", min: 0, max: 1)\n  \
         #slider(\"c\", min: 0, max: 1)\n  #slider(\"d\", min: 0, max: 1)\n  \
         #live((a, b, c, d) => [#a #b #c #d])\n]\n",
    );
    let found = diagnostics(&w);
    assert!(
        found
            .iter()
            .any(|d| d.severity == Severity::Warning && d.message.contains("is partial")),
        "{found:?}"
    );
}

#[test]
fn sample_pages_are_no_leak() {
    // Two variants of one numbering group run the leak check (SPEC §6.4):
    // the renderings at the samples are the slide's own, not content a
    // variant hides.
    let manifest = format!(
        "{MANIFEST}\n[variants.slides]\ntargets = [\"pdf\"]\n\n\
         [variants.notes]\ntargets = [\"pdf\"]\n\n[numbering-groups.deck]\nvariants = [\"slides\", \"notes\"]\n"
    );
    let mut w = world("", SAMPLED);
    w.set_manifest(&manifest).unwrap();
    let slides = folio::Name::new("slides").unwrap();
    let compiled = folio::compile(&w, Target::Pdf, Some(&slides)).unwrap();
    assert!(
        compiled.diagnostics.is_empty(),
        "{:?}",
        compiled.diagnostics
    );
    assert!(compiled.output.is_some());
}

#[test]
fn a_region_in_inputs_off_a_slide_is_an_error() {
    let w = world(
        "",
        "#slide[One.]\n\n#inputs[#toggle(\"t\") #live((t) => [Value #t])]\n",
    );
    assert!(
        errors(&w)
            .iter()
            .any(|d| d.message.contains("only a `#slide` can hold it")),
        "{:?}",
        errors(&w)
    );
}

#[test]
fn a_stepped_input_is_checked_at_the_values_it_takes() {
    // 0, 0.1, 0.2 and 0.3: the greatest is checked, and a value between
    // steps is not.
    let w = world(
        "",
        "#slide[\n  #slider(\"k\", min: 0, max: 0.3, step: 0.1)\n\n  \
         #live(reserve: (10cm, 1cm), (k) => [#if k > 0.25 [#for i in range(12) [Tall.\\\n]] else [Short.]])\n]\n",
    );
    let found = errors(&w);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].message.contains("`k` = 0.3"), "{found:?}");
}

/// A value that shares its parts is walked in time that does not grow
/// with the parts it shares (#491), on a slide with a live region, by its
/// evaluation. A whole build waits on the slides' collection (#928).
#[test]
fn shared_values_with_a_region_are_walked_once() {
    let mut doubled = String::from("#let a = (rgb(\"000000\"),)\n");
    for _ in 0..40 {
        doubled.push_str("#let a = (a, a)\n");
    }
    let start = std::time::Instant::now();
    let w = world(
        "",
        &format!(
            "{doubled}#slide[\n  #toggle(\"t\")\n  #live(samples: ((t: true),), (t) => [Drag #t.])\n  \
             #figure(override: (padding: a))[]\n]\n"
        ),
    );
    folio::evaluate(&w, None).unwrap();
    assert!(
        start.elapsed() < std::time::Duration::from_secs(20),
        "{:?}",
        start.elapsed()
    );
}

#[test]
fn a_grid_shows_the_defaults_and_samples_as_small_multiples() {
    let w = world("live { live-static: grid; }\n", SAMPLED);
    assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
    let shown = pages(&w);
    // No sample pages: the slide and the next.
    assert_eq!(shown.len(), 2, "{shown:?}");
    // Each rendering, with a caption of its values beneath.
    for phrase in [
        "Range at 45 degrees. Angle: 45°",
        "Range at 30 degrees. Angle: 30°",
        "Range at 60 degrees. Angle: 60°",
    ] {
        assert!(
            shown[0].contains(phrase),
            "{phrase:?} not in {:?}",
            shown[0]
        );
    }
}

/// How far below the line before it `Plain` stands, on each page of a
/// deck of one slide that holds `made` between two lines, and how far the
/// line after it is below that.
fn gaps(made: &str) -> Vec<(f64, f64)> {
    let w = world(
        "",
        &format!("#slide[\n  Before\n\n  {made}\n\n  After\n]\n"),
    );
    assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
    let pages = folio::deck_pages(&w, Target::Pdf, None).unwrap().unwrap();
    (0..pages.pages.len())
        .map(|page| {
            let at = |word| super::support::baseline_on(&pages, page, word);
            (at("Plain") - at("Before"), at("After") - at("Plain"))
        })
        .collect()
}

/// A line that a region with samples, or an animation, shows stands where a
/// region without samples puts it, with no empty line above it (#2027).
#[test]
fn a_line_of_a_region_stands_under_the_text_before_it() {
    let plain = gaps("#live(() => [Plain])");
    assert_eq!(plain.len(), 1);
    assert_eq!(
        gaps("#live(samples: ((:),), () => [Plain])"),
        [plain[0], plain[0]]
    );
    assert_eq!(gaps("#animate(from: 0s, to: 1s, t => [Plain])"), plain);
}

/// Each rendering is laid out by its own content: one of two paragraphs at
/// a sample beside one line at the defaults, and the other way round.
#[test]
fn the_renderings_of_a_region_differ_in_shape() {
    for (first, second) in [("Plain", "Plain\n\nLast"), ("Plain\n\nLast", "Plain")] {
        let w = world(
            "",
            &format!(
                "#slide[\n  #toggle(\"t\", label: [T])\n\n  \
                 #live(samples: ((t: true),), (t) => [#if t [{second}] else [{first}]])\n]\n"
            ),
        );
        assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
        let pages = folio::deck_pages(&w, Target::Pdf, None).unwrap().unwrap();
        let line = |page, word| super::support::baseline_on(&pages, page, word);
        assert_eq!(line(0, "Plain"), line(1, "Plain"));
        let last = usize::from(second.contains("Last"));
        assert!(line(last, "Last") > line(last, "Plain") + 1.0);
    }
}

#[test]
fn every_multiple_names_every_input_the_samples_set() {
    let w = world(
        "live { live-static: grid; }\n",
        "#slide[\n  #slider(\"a\", label: [A], min: 0, max: 9, value: 1)\n\n  \
         #slider(\"b\", label: [B], min: 0, max: 9, value: 2)\n\n  \
         #live(samples: ((a: 3,), (b: 4,)), (a, b) => [Sum #(a + b).])\n]\n",
    );
    assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
    let shown = pages(&w).join(" ");
    for phrase in [
        "Sum 3. A: 1, B: 2",
        "Sum 5. A: 3, B: 2",
        "Sum 5. A: 1, B: 4",
    ] {
        assert!(shown.contains(phrase), "{phrase:?} not in {shown:?}");
    }
}

#[test]
fn small_multiples_are_no_leak() {
    let manifest = format!(
        "{MANIFEST}\n[variants.slides]\ntargets = [\"pdf\"]\n\n\
         [variants.notes]\ntargets = [\"pdf\"]\n\n[numbering-groups.deck]\nvariants = [\"slides\", \"notes\"]\n"
    );
    let mut w = world("live { live-static: grid; }\n", SAMPLED);
    w.set_manifest(&manifest).unwrap();
    for variant in ["slides", "notes"] {
        let name = folio::Name::new(variant).unwrap();
        let compiled = folio::compile(&w, Target::Pdf, Some(&name)).unwrap();
        assert!(
            compiled.diagnostics.is_empty(),
            "{:?}",
            compiled.diagnostics
        );
    }
}

#[test]
fn sample_slides_are_no_leak_in_pptx() {
    let manifest = format!(
        "{MANIFEST}\n[variants.slides]\ntargets = [\"pptx\"]\n\n\
         [variants.notes]\ntargets = [\"pptx\"]\n\n[numbering-groups.deck]\nvariants = [\"slides\", \"notes\"]\n"
    );
    let mut w = world("", SAMPLED);
    w.set_manifest(&manifest).unwrap();
    let name = folio::Name::new("slides").unwrap();
    let compiled = folio::compile(&w, Target::Pptx, Some(&name)).unwrap();
    let errors: Vec<_> = compiled
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(errors.is_empty(), "{errors:?}");
    assert!(compiled.output.is_some());
}
