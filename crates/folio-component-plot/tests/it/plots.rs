//! Plots built with `folio` (SPEC §13.3): function and data series drawn
//! through the graphic-generator extension point, styled by rules on their
//! elements, and an edit to a data file drawing only its plot again.

use folio::{Diagnostic, Fragment, FragmentItem, Point, Severity, Target, World};

const MANIFEST: &str = "[components]\nplot = {}\nunits = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en\"\nstyles = [\"styles/main.fsty\"]\n";

const DATA: &str = "t,v\n0,0.1\n1,4.8\n2,9.9\n3,14.6\n";

fn world(style: &str, text: &str) -> World {
    let mut world = World::new(MANIFEST).unwrap();
    world
        .set_source(
            "styles/main.fsty",
            &format!("doc {{ font: \"Source Serif 4\"; }}\n{style}"),
        )
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    world
        .set_file("data/a.csv", DATA.as_bytes().to_vec())
        .unwrap();
    world
        .set_file("data/b.csv", DATA.as_bytes().to_vec())
        .unwrap();
    world
}

fn diagnostics(world: &World) -> Vec<Diagnostic> {
    folio::compile(world, Target::Pdf, None)
        .unwrap()
        .diagnostics
        .to_vec()
}

/// The shapes on the first page, as their debug forms, and the number of
/// text runs.
fn walk(fragment: &Fragment, shapes: &mut Vec<String>, runs: &mut usize) {
    for (_, item) in &fragment.items {
        match item {
            FragmentItem::Group(group) => walk(group, shapes, runs),
            FragmentItem::Text(_) => *runs += 1,
            FragmentItem::Shape { shape, .. } => shapes.push(format!("{shape:?}")),
            _ => {}
        }
    }
}

fn drawn(world: &World) -> (Vec<String>, usize) {
    let pages = folio::pages(world, Target::Pdf, None).unwrap().unwrap();
    let (mut shapes, mut runs) = (Vec::new(), 0);
    walk(&pages.pages[0].fragment, &mut shapes, &mut runs);
    let _ = Point::zero();
    (shapes, runs)
}

const PLOT: &str = "#plot(x: (0, 4, \"t\", \"s\"), y: (0, 20, \"v\", \"m s^-1\"), alt: \"A plot.\")[\n\
  #series(data: csv(\"data/a.csv\"), x: \"t\", y: \"v\", class: \"measured\")\n\
  #series(fn: t => 4.9 * t, domain: (0, 4), class: \"answer\")\n\
]\n";

/// A function and a data series on one plot: two axes with their ticks
/// and titles, the data's points and the function's line.
#[test]
fn a_function_and_data_plot() {
    let w = world(
        "series.measured { stroke: none; symbol: cross 3pt; }\n",
        PLOT,
    );
    let found = diagnostics(&w);
    assert!(found.is_empty(), "{found:?}");
    let (shapes, runs) = drawn(&w);
    // The axes and their ticks, four crosses and the function's line; the
    // gridlines are hidden by default.
    let crosses = shapes
        .iter()
        .filter(|s| s.contains("r: 31, g: 95, b: 168"))
        .count();
    assert_eq!(crosses, 4, "{shapes:#?}");
    let line = shapes
        .iter()
        .filter(|s| s.contains("r: 192, g: 57, b: 43"))
        .count();
    assert_eq!(line, 1, "{shapes:#?}");
    // Nine ticks across, eleven up, and the two titles.
    assert!(runs >= 9 + 11 + 2, "{runs}");
}

/// Rules address a plot's parts by name: gridlines shown, an answer
/// series hidden.
#[test]
fn rules_address_the_parts() {
    let plain = world("", PLOT);
    let paper = world(
        "plot gridline { display: block; }\nseries.answer { display: none; }\n",
        PLOT,
    );
    let (a, _) = drawn(&plain);
    let (b, _) = drawn(&paper);
    // Twenty gridlines more, one line fewer.
    assert_eq!(b.len(), a.len() + 9 + 11 - 1, "{} {}", a.len(), b.len());
    assert!(diagnostics(&paper).is_empty(), "{:?}", diagnostics(&paper));
}

/// A series needs a function or data, and the data's columns must exist.
#[test]
fn problems_are_warnings_at_the_series() {
    let w = world(
        "",
        "#plot[\n#series(data: csv(\"data/a.csv\"), x: \"time\")\n#series()\n]\n",
    );
    let messages: Vec<String> = diagnostics(&w)
        .into_iter()
        .inspect(|d| assert_eq!(d.severity, Severity::Warning))
        .map(|d| d.message.to_string())
        .collect();
    assert!(
        messages.iter().any(|m| m.contains("no column `time`")),
        "{messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.starts_with("this series draws nothing")),
        "{messages:?}"
    );
}

/// Editing a data file draws only the plot that reads it again: the other
/// plot's page keeps its content.
#[test]
fn a_data_edit_redraws_only_its_plot() {
    let text = "= First\n\n#plot[#series(data: csv(\"data/a.csv\"), x: \"t\", y: \"v\")]\n\n\
                = Second\n\n#plot[#series(data: csv(\"data/b.csv\"), x: \"t\", y: \"v\")]\n";
    let mut w = world("heading { break-before: page; }\n", text);
    let before = folio::pages(&w, Target::Pdf, None).unwrap().unwrap();
    assert_eq!(before.pages.len(), 2);
    w.set_file("data/b.csv", "t,v\n0,1\n1,2\n2,8\n".as_bytes().to_vec())
        .unwrap();
    let after = folio::pages(&w, Target::Pdf, None).unwrap().unwrap();
    assert_eq!(after.changed(&before), [1]);
}

/// A series a variant hides is not drawn; a function that fails is
/// reported where it is written; one that reads `variant` is drawn in each
/// variant as that variant has it.
#[test]
fn hidden_failing_and_variant_series() {
    let hidden = world("series.answer { display: hidden; }\n", PLOT);
    let shown = world("", PLOT);
    let (a, _) = drawn(&shown);
    let (b, _) = drawn(&hidden);
    assert_eq!(b.len(), a.len() - 1, "{} {}", a.len(), b.len());

    let failing = world("", "#plot(x: (0, 4))[#series(fn: t => 4.9 * tt)]\n");
    let messages: Vec<String> = diagnostics(&failing)
        .into_iter()
        .map(|d| d.message.to_string())
        .collect();
    assert!(
        messages
            .iter()
            .any(|m| m.starts_with("this function fails at some points") && m.contains("tt")),
        "{messages:?}"
    );

    let manifest = format!(
        "{MANIFEST}\n[variants.exam]\ntargets = [\"pdf\"]\n\n[variants.markscheme]\ntargets = [\"pdf\"]\n"
    );
    // A series for one variant: drawn in that variant only.
    let mut only = world(
        "",
        "#plot(x: (0, 4), y: (0, 20))[\n  #series(fn: t => 2 * t)\n  #in-variant(\"markscheme\")[#series(fn: t => 4.9 * t)]\n  #series(fn: t => 3 * t)\n]\n",
    );
    only.set_manifest(&manifest).unwrap();
    let mut lines = Vec::new();
    for variant in ["exam", "markscheme"] {
        let name = folio::Name::new(variant).unwrap();
        let compiled = folio::compile(&only, Target::Pdf, Some(&name)).unwrap();
        assert!(
            compiled.diagnostics.is_empty(),
            "{variant}: {:?}",
            compiled.diagnostics
        );
        let pages = folio::pages(&only, Target::Pdf, Some(&name))
            .unwrap()
            .unwrap();
        let (mut shapes, mut runs) = (Vec::new(), 0);
        walk(&pages.pages[0].fragment, &mut shapes, &mut runs);
        lines.push(shapes);
    }
    assert_eq!(lines[1].len(), lines[0].len() + 1);
    // Places are counted among the series a variant shows: the last is
    // the second of the palette in the paper, the third in the mark scheme.
    let last = |shapes: &[String]| shapes.last().cloned().unwrap();
    assert!(last(&lines[0]).contains("r: 192, g: 57, b: 43"));
    assert!(last(&lines[1]).contains("r: 46, g: 133, b: 64"));
    // A series only the mark scheme shows leaves the paper's axes as
    // they are without it.
    let answer = "#plot[\n  #series(data: ((0, 1), (1, 3)))\n  #in-variant(\"markscheme\")[#series(fn: t => 100 * t)]\n]\n";
    let given = "#plot[\n  #series(data: ((0, 1), (1, 3)))\n]\n";
    let mut with = world("", answer);
    with.set_manifest(&manifest).unwrap();
    let mut without = world("", given);
    without.set_manifest(&manifest).unwrap();
    let exam = folio::Name::new("exam").unwrap();
    let shapes = |w: &World| {
        let pages = folio::pages(w, Target::Pdf, Some(&exam)).unwrap().unwrap();
        let (mut shapes, mut runs) = (Vec::new(), 0);
        walk(&pages.pages[0].fragment, &mut shapes, &mut runs);
        (shapes, runs)
    };
    assert_eq!(shapes(&with), shapes(&without));
    // Cut off in the mark scheme, it is a warning that says how to show it.
    let compiled = folio::compile(&with, Target::Pdf, Some(&exam)).unwrap();
    assert!(
        compiled
            .diagnostics
            .iter()
            .any(|d| d.message.contains("runs past the plot's ranges")),
        "{:?}",
        compiled.diagnostics
    );
    // Every series for some variants: the axes would tell, a warning.
    let mut all = world(
        "",
        "#plot[#in-variant(\"markscheme\")[#series(fn: t => 9.8 * t, domain: (0, 5))]]\n",
    );
    all.set_manifest(&manifest).unwrap();
    let compiled = folio::compile(&all, Target::Pdf, Some(&exam)).unwrap();
    assert!(
        compiled.diagnostics.iter().any(|d| d
            .message
            .starts_with("every series of this plot is for some variants")),
        "{:?}",
        compiled.diagnostics
    );
    let mut w = world(
        "",
        "#plot(x: (0, 4), y: (0, 20))[#series(fn: t => if variant == \"markscheme\" { 4.9 * t } else { 1 })]\n",
    );
    w.set_manifest(&manifest).unwrap();
    for variant in ["exam", "markscheme"] {
        let name = folio::Name::new(variant).unwrap();
        let compiled = folio::compile(&w, Target::Pdf, Some(&name)).unwrap();
        assert!(
            compiled.diagnostics.is_empty(),
            "{variant}: {:?}",
            compiled.diagnostics
        );
    }
}

/// Data far from the drawing units' bounds, one point, rows of
/// dictionaries and a bad unit in a title: each drawn, or a warning.
#[test]
fn awkward_data() {
    let large = world(
        "",
        "#plot(x: (0, 1e15))[#series(data: ((1e14, 2e14), (5e14, 9e14)))]\n",
    );
    // Drawn, though its long tick numbers may crowd each other (warnings).
    assert!(
        diagnostics(&large)
            .iter()
            .all(|d| d.severity == Severity::Warning),
        "{:?}",
        diagnostics(&large)
    );
    assert!(!drawn(&large).0.is_empty());
    // Picocoulombs: a range far below the drawing's units.
    let tiny = world(
        "",
        "#plot[#series(data: ((0, 1e-12), (1, 3e-12), (2, 2e-12)))]\n",
    );
    assert!(diagnostics(&tiny).is_empty(), "{:?}", diagnostics(&tiny));
    assert!(!drawn(&tiny).0.is_empty());
    let huge = world("", "#plot[#series(data: ((0, 1e308), (1, -1e308)))]\n");
    assert!(
        diagnostics(&huge)
            .iter()
            .any(|d| d.message == "the plot's values are too large to draw"),
        "{:?}",
        diagnostics(&huge)
    );
    // Keys that are no names cannot be read by name: a warning that says so.
    let keys = world(
        "",
        "#plot[#series(data: ((\"t (s)\": 0, v: 1),), x: \"t (s)\", y: \"v\")]\n",
    );
    assert!(
        diagnostics(&keys)
            .iter()
            .any(|d| d.message.contains("`t (s)` is not one")),
        "{:?}",
        diagnostics(&keys)
    );
    // A symbol's size without its kind is no symbol.
    for sheet in [
        "series { symbol: 3pt; }\n",
        "series { symbol: cross -3pt; }\n",
    ] {
        let bad = world(sheet, PLOT);
        assert!(
            diagnostics(&bad)
                .iter()
                .any(|d| d.message.contains("symbol")),
            "{sheet}: {:?}",
            diagnostics(&bad)
        );
    }
    let one = world("", "#plot[#series(data: ((1, 2),))]\n");
    assert!(diagnostics(&one).is_empty(), "{:?}", diagnostics(&one));
    let dicts = world(
        "",
        "#plot[#series(data: ((t: 0, v: 1), (t: 1, v: 3)), x: \"t\", y: \"v\")]\n",
    );
    assert!(diagnostics(&dicts).is_empty(), "{:?}", diagnostics(&dicts));
    let unit = world(
        "",
        "#plot(y: (0, 1, \"v\", \"m^\"))[#series(data: ((0, 1),))]\n",
    );
    let found = diagnostics(&unit);
    assert!(
        found.iter().all(|d| d.severity == Severity::Warning),
        "{found:?}"
    );
    assert!(
        found
            .iter()
            .any(|d| d.message.starts_with("the axis title's unit is left out")),
        "{found:?}"
    );
}

/// One rule fills each series' bars, and its swatch in the legend, in the
/// series' own palette colour (SPEC §9.2, #1231); the legend's frame keeps
/// its white, and a frame told to take the palette is not filled.
#[test]
fn bars_filled_by_series() {
    let text = "#plot(alt: \"Bars.\")[\n\
        #series(name: \"A\", data: ((\"coal\", 40), (\"gas\", 30)), kind: \"bar\")\n\
        #series(name: \"B\", data: ((\"coal\", 17), (\"gas\", 31)), kind: \"bar\")\n\
        #series(name: \"C\", data: ((\"coal\", 2), (\"gas\", 28)), kind: \"bar\")\n]\n";
    let filled = |sheet: &str, colour: &str| {
        let w = world(sheet, text);
        assert!(diagnostics(&w).is_empty(), "{:?}", diagnostics(&w));
        let (shapes, _) = drawn(&w);
        shapes
            .iter()
            .filter(|s| {
                let fill = s.split("fill: ").nth(1).unwrap();
                fill.split("stroke: ").next().unwrap().contains(colour)
            })
            .count()
    };
    let rule = "series { fill: palette; stroke-color: #000000; }\n";
    for colour in [
        "r: 31, g: 95, b: 168",
        "r: 192, g: 57, b: 43",
        "r: 46, g: 133, b: 64",
    ] {
        // Two bars and the swatch.
        assert_eq!(filled(rule, colour), 3, "{colour}");
        assert_eq!(filled("", colour), 0, "{colour}");
    }
    let white = "r: 255, g: 255, b: 255";
    assert_eq!(filled(rule, white), 1);
    assert_eq!(filled("legend { fill: palette; }\n", white), 0);
}
