//! Content collected at a named point (SPEC §6.2, D-1335-1): `collect` in
//! a stylesheet moves what a variant shows to the `#collected` of that
//! name, and leaves its numbers, totals and lints as they are where it is
//! written.

use folio::{Fragment, FragmentItem, Name, Severity, Target, World};

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
    compiler = \"0.0.0\"\nlang = \"en\"\nstyles = [\"main.fsty\"]\n\n\
    [components]\nexam = {}\n\n\
    [variants.exam]\ntargets = [\"pdf\", \"docx\"]\n\n\
    [variants.teacher]\ntargets = [\"pdf\", \"docx\", \"pptx\"]\n\n\
    [variants.markscheme]\ntargets = [\"pdf\"]\n\n\
    [variants.unprinted]\ntargets = [\"pdf\"]\n\n\
    [numbering-groups.paper]\nvariants = [\"exam\", \"teacher\", \"markscheme\", \"unprinted\"]\n\
    shared-counters = [\"question\", \"figure\", \"equation\"]\n\n\
    [leaks]\ncheck = true\n";

/// The exam hides its schemes, the mark scheme shows them where they are
/// written, the teacher's copy collects them, and `unprinted` collects
/// them in a name that nothing prints.
const STYLE: &str = "figure { placement: here; }\n\
    .scheme { display: none; }\n\
    @variant teacher { .scheme { display: block; collect: \"schemes\"; } }\n\
    @variant markscheme { .scheme { display: block; } }\n\
    @variant unprinted { .scheme { display: block; collect: \"elsewhere\"; } }\n";

/// A plain block, which the papers' schemes are.
const DECLARE: &str = "#element block() {\n  kind: block\n  body: blocks\n}\n\n";

fn world_with(style: &str, text: &str) -> World {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("main.fsty", style).unwrap();
    world
        .set_source("main.fol", &format!("{DECLARE}{text}"))
        .unwrap();
    world
}

fn world(text: &str) -> World {
    world_with(STYLE, text)
}

fn variant(name: &str) -> Name {
    Name::new(name).unwrap()
}

fn paragraphs(world: &World, target: Target, name: &str) -> Vec<String> {
    folio::text(world, target, Some(&variant(name)))
        .unwrap()
        .unwrap()
        .paragraphs
        .iter()
        .map(|p| p.shaped.text().replace('\u{a0}', "~"))
        .collect()
}

fn diagnostics(world: &World, target: Target, name: &str) -> Vec<(Severity, String)> {
    folio::compile(world, target, Some(&variant(name)))
        .unwrap()
        .diagnostics
        .iter()
        .filter(|d| d.code.as_deref() != Some("underfull-line"))
        .map(|d| (d.severity, d.message.to_string()))
        .collect()
}

const PAPER: &str = "\
#question(marks: 2)[A ball falls.
  #block(class: \"scheme\")[It falls at nine point eight metres per second squared.]
]

#question[Answer both.
  #part(marks: 1)[Why?
    #block(class: \"scheme\")[Because gravity pulls it down towards the ground.]
    #block(class: \"scheme\")[Accept weight.]
  ]
  #part[When?
    #part(marks: 1)[Then?
      #block(class: \"scheme\")[Two seconds after it was let go.]
    ]
  ]
]

= Mark schemes

#collected(\"schemes\")

The end.
";

#[test]
fn schemes_are_printed_at_the_end_under_their_full_numbers() {
    let world = world(PAPER);
    let found = paragraphs(&world, Target::Pdf, "teacher");
    let at = found.iter().position(|p| p == "Mark schemes").unwrap();
    assert_eq!(
        &found[at + 1..],
        [
            "Question~1",
            "It falls at nine point eight metres per second squared.",
            "Question~2(a)",
            "Because gravity pulls it down towards the ground.",
            "Accept weight.",
            "Question~2(b)(i)",
            "Two seconds after it was let go.",
            "The end.",
        ],
        "{found:?}"
    );
    assert!(!found[..at].iter().any(|p| p.contains("gravity")));
    for target in [Target::Pdf, Target::Docx, Target::Pptx] {
        assert_eq!(diagnostics(&world, target, "teacher"), []);
    }
}

/// The exam hides them, and prints nothing where they are collected; the
/// mark scheme shows them where they are written.
#[test]
fn a_collection_with_nothing_in_it_prints_nothing() {
    let world = world(PAPER);
    let found = paragraphs(&world, Target::Pdf, "exam");
    assert_eq!(&found[found.len() - 2..], ["Mark schemes", "The end."]);
    assert!(!found.iter().any(|p| p.contains("gravity")), "{found:?}");
    let found = paragraphs(&world, Target::Pdf, "markscheme");
    assert_eq!(&found[found.len() - 2..], ["Mark schemes", "The end."]);
    assert!(found.iter().any(|p| p.contains("gravity")));
    for name in ["exam", "markscheme"] {
        assert_eq!(diagnostics(&world, Target::Pdf, name), []);
    }
}

/// The leak check of each: hidden, collected and printed, and collected
/// and printed nowhere. All three pass, and what is not printed is hidden.
#[test]
fn what_is_collected_and_not_printed_does_not_leak() {
    let world = world(PAPER);
    for name in ["exam", "teacher", "markscheme", "unprinted"] {
        let leaks = folio::check_leaks(&world, Target::Pdf, Some(&variant(name)), None).unwrap();
        assert!(leaks.is_empty(), "{name}: {leaks:?}");
    }
    let leaks = folio::check_leaks(&world, Target::Docx, Some(&variant("teacher")), None).unwrap();
    assert!(leaks.is_empty(), "{leaks:?}");
    let found = paragraphs(&world, Target::Pdf, "unprinted");
    assert!(!found.iter().any(|p| p.contains("gravity")), "{found:?}");
    let found = diagnostics(&world, Target::Pdf, "unprinted");
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, Severity::Warning);
    assert_eq!(
        found[0].1,
        "this is collected in `elsewhere`, which nothing prints, so it is left out; so are 3 more \
         elements"
    );
}

/// A subject that repeats what is collected and not printed is a leak, and
/// one that repeats what is printed is none.
#[test]
fn the_leak_check_searches_for_what_is_not_printed() {
    let world = world(&format!(
        "#doc(title: [Forces], subject: \"Because gravity pulls it down towards the ground\")\n\n\
         {PAPER}"
    ));
    let leaks = |name| folio::check_leaks(&world, Target::Pdf, Some(&variant(name)), None).unwrap();
    assert_eq!(leaks("teacher").len(), 0);
    for name in ["exam", "unprinted"] {
        let found = leaks(name);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].code.as_deref(), Some(folio::leaks::LEAK_TEXT));
    }
}

/// Figures and equations in a scheme count where they are written, so a
/// later one has the same number in every variant, and references lead to
/// where they are printed.
#[test]
fn numbers_are_the_same_whoever_collects() {
    let world = world(
        "#collected(\"schemes\")\n\n\
         #question(marks: 1)[A.\n\
         #block(class: \"scheme\")[See @inner below.\n\n#figure(caption: [Scheme.])[S.] <inner>]\n]\n\n\
         #figure(caption: [Paper.])[P.] <outer>\n\n\
         #question(marks: 1)[See @outer.]\n",
    );
    for name in ["exam", "teacher", "markscheme"] {
        let found = paragraphs(&world, Target::Pdf, name);
        assert!(found.iter().any(|p| p.contains("Figure~2")), "{found:?}");
        assert!(
            found
                .iter()
                .any(|p| p.contains("See") && p.contains("Figure~2.")),
            "{name}: {found:?}"
        );
        assert_eq!(diagnostics(&world, Target::Pdf, name), []);
    }
    let found = paragraphs(&world, Target::Pdf, "teacher");
    assert_eq!(
        &found[..2],
        ["Question~1", "See Figure~1 below."],
        "{found:?}"
    );
}

/// Totals and lints see what is collected in its question.
#[test]
fn totals_see_what_is_collected_where_it_is_written() {
    let style = format!("{STYLE}@variant teacher {{ exam.part.last {{ collect: \"parts\"; }} }}\n");
    let world = world_with(
        &style,
        "Total #exam.total-marks().\n\n\
         #question(marks: 3)[Both.\n  #part(marks: 1)[One.]\n  #part(marks: 2, class: \"last\")[Two.]\n]\n\n\
         #collected(\"parts\")\n",
    );
    let found = paragraphs(&world, Target::Pdf, "teacher");
    assert_eq!(found[0], "Total 3.");
    let at = found.iter().position(|p| p.contains("Two.")).unwrap();
    assert_eq!(
        found[at - 2..],
        ["Question~1", "(b)", "Two.\u{2003}[2]"],
        "{found:?}"
    );
    assert_eq!(diagnostics(&world, Target::Pdf, "teacher"), []);
}

/// Content in no numbered element has no line, and one of the same name
/// inside another stays in it.
#[test]
fn content_in_no_question_has_no_line() {
    let style = "figure { placement: here; }\n.a { collect: \"x\"; }\n.b { collect: \"y\"; }\n";
    let world = world_with(
        style,
        "First.\n\n#block(class: \"a\")[One.\n\n#block(class: \"a\")[Inside.]\n\n\
         #block(class: \"b\")[Other.]]\n\n\
         #block(class: \"a\")[Two.]\n\nBetween.\n\n#collected(\"x\")\n\n#collected(\"y\")\n\nEnd.\n",
    );
    assert_eq!(
        paragraphs(&world, Target::Pdf, "teacher"),
        [
            "First.", "Between.", "One.", "Inside.", "Two.", "Other.", "End."
        ]
    );
    assert_eq!(diagnostics(&world, Target::Pdf, "teacher"), []);
}

/// An item of a `+` list gives its number, with those around it.
#[test]
fn a_list_item_gives_its_number() {
    let world = world_with(
        ".a { collect: \"x\"; }\n",
        "+ One.\n+ Two.\n  #block(class: \"a\")[Why two.]\n+ Three.\n\n#collected(\"x\")\n",
    );
    let found = paragraphs(&world, Target::Pdf, "teacher");
    assert_eq!(&found[found.len() - 2..], ["2", "Why two."], "{found:?}");
}

#[test]
fn a_collection_is_printed_once_and_not_in_another() {
    let style = ".a { collect: \"x\"; }\n";
    let world = world_with(
        style,
        "#block(class: \"a\")[One.]\n\n#collected(\"x\")\n\n#collected(\"x\")\n",
    );
    let found = diagnostics(&world, Target::Pdf, "teacher");
    assert_eq!(
        found,
        [(
            Severity::Error,
            "the collection `x` is printed twice".into()
        )]
    );
    assert_eq!(paragraphs(&world, Target::Pdf, "teacher"), ["One."]);
    let world = world_with(
        style,
        "#block(class: \"a\")[One.\n\n#collected(\"y\")]\n\n#collected(\"x\")\n",
    );
    let found = diagnostics(&world, Target::Pdf, "teacher");
    assert_eq!(
        found,
        [(
            Severity::Error,
            "`#collected(\"y\")` stands in content that is collected".into()
        )]
    );
    // Two variants may print it at a place each.
    let world = world_with(
        style,
        "#block(class: \"a\")[One.]\n\n#in-variant(\"exam\")[#collected(\"x\")]\n\nMiddle.\n\n\
         #in-variant(\"teacher\")[#collected(\"x\")]\n",
    );
    for (name, order) in [
        ("exam", ["One.", "Middle."]),
        ("teacher", ["Middle.", "One."]),
    ] {
        assert_eq!(diagnostics(&world, Target::Pdf, name), []);
        assert_eq!(paragraphs(&world, Target::Pdf, name), order);
    }
}

/// `display: none` leaves an element out wherever it would be printed, and
/// a space stays where it is written.
#[test]
fn only_what_is_shown_moves() {
    let style = ".a { collect: \"x\"; }\n.gone { display: none; }\n.blank { display: space; }\n\
        .unseen { display: hidden; }\n";
    let world = world_with(
        style,
        "#block(class: \"a gone\")[Gone.]\n\n#block(class: \"a blank\")[Blank.]\n\n\
         #block(class: \"a unseen\")[Unseen.]\n\n#block(class: \"a\")[Shown.]\n\nMiddle.\n\n\
         #collected(\"x\")\n",
    );
    let found = paragraphs(&world, Target::Pdf, "teacher");
    // What the spaces measure comes before, where they stand.
    let at = found.iter().position(|p| p == "Middle.").unwrap();
    assert_eq!(found[at..], ["Middle.", "Shown."]);
    let text = folio::text(&world, Target::Pdf, Some(&variant("teacher")))
        .unwrap()
        .unwrap();
    assert_eq!(text.spaces.len(), 2);
}

#[test]
fn inline_content_and_steps_cannot_be_collected() {
    let world = world_with(
        "strong { collect: \"x\"; }\n",
        "A *word*.\n\n#collected(\"x\")\n",
    );
    let found = diagnostics(&world, Target::Pdf, "teacher");
    assert_eq!(
        found,
        [(
            Severity::Error,
            "a `strong` cannot be collected in `x`, as it is not a block of its own".into()
        )]
    );
    let world = world_with(
        ".a { collect: \"x\"; }\n",
        "#slide[= One\n\n#block(class: \"a\")[Now. #uncover(on: \"2\")[Later.]]]\n\n\
         #slide[= Two\n\n#collected(\"x\")]\n",
    );
    let found = diagnostics(&world, Target::Pptx, "teacher");
    assert_eq!(
        found,
        [(
            Severity::Error,
            "content that holds a slide step cannot be collected".into()
        )]
    );
}

/// In a deck, what is collected goes to the slide that prints it.
#[test]
fn a_deck_prints_a_collection_on_its_slide() {
    let world = world_with(
        ".a { collect: \"x\"; }\n",
        "#slide[= One\n\nFirst. #uncover(on: \"2\")[Later.]\n\n#block(class: \"a\")[Answer.]]\n\n\
         #slide[= Two\n\nThen.\n\n#collected(\"x\")]\n",
    );
    assert_eq!(diagnostics(&world, Target::Pptx, "teacher"), []);
    let found = paragraphs(&world, Target::Pptx, "teacher");
    assert_eq!(found[found.len() - 2..], ["Then.", "Answer."], "{found:?}");
}

/// The style of an element is that of where it is written, and its header
/// is styled as `collected header`.
#[test]
fn a_header_is_styled_and_content_keeps_its_style() {
    let style = "exam.question { font-size: 14pt; }\n.a { collect: \"x\"; }\n\
        collected header { font-size: 20pt; }\n";
    let world = world_with(
        style,
        "#question(marks: 1)[A.\n  #block(class: \"a\")[Red.]\n]\n\n#collected(\"x\")\n",
    );
    assert_eq!(diagnostics(&world, Target::Pdf, "teacher"), []);
    let pages = folio::pages(&world, Target::Pdf, Some(&variant("teacher")))
        .unwrap()
        .unwrap();
    let size = |needle: &str| {
        fn find(fragment: &Fragment, needle: &str) -> Option<f64> {
            fragment.items.iter().find_map(|(_, item)| match item {
                FragmentItem::Text(run) if run.text.starts_with(needle) => Some(run.size.to_pt()),
                FragmentItem::Group(child) => find(child, needle),
                _ => None,
            })
        }
        pages.pages.iter().find_map(|p| find(&p.fragment, needle))
    };
    assert_eq!(size("Question"), Some(20.0));
    assert_eq!(size("Red"), size("A."));
}

/// An edit of what is collected reuses nothing stale: the pages are those
/// of a fresh world.
#[test]
fn edits_give_what_a_fresh_world_gives() {
    let mut world = world(PAPER);
    let bytes = |world: &World, name: &str| {
        folio::compile(world, Target::Pdf, Some(&variant(name)))
            .unwrap()
            .output
            .map(|o| o.to_vec())
    };
    bytes(&world, "teacher");
    let edited = PAPER.replace("Accept weight.", "Accept its weight.");
    world
        .set_source("main.fol", &format!("{DECLARE}{edited}"))
        .unwrap();
    let fresh = self::world(&edited);
    for name in ["exam", "teacher"] {
        assert!(bytes(&world, name) == bytes(&fresh, name));
    }
}

/// A collection that a variant hides prints nothing, and what is collected
/// in it is left out; one that is a space keeps no content.
#[test]
fn a_hidden_collection_leaves_its_content_out() {
    for (element, display) in ["collected", "collected-entry"]
        .into_iter()
        .flat_map(|e| ["none", "hidden", "space", "placeholder(\"Later\")"].map(|d| (e, d)))
    {
        let style = format!(".a {{ collect: \"x\"; }}\n{element} {{ display: {display}; }}\n");
        let world = world_with(
            &style,
            "Start.\n\n#block(class: \"a\")[A long secret answer that nobody may read here.]\n\n\
             #collected(\"x\")\n\nEnd.\n",
        );
        let found = paragraphs(&world, Target::Pdf, "teacher");
        assert!(
            !found.iter().any(|p| p.contains("secret")),
            "{display}: {found:?}"
        );
        let found = diagnostics(&world, Target::Pdf, "teacher");
        assert_eq!(found.len(), 1, "{display}: {found:?}");
        assert!(found[0].1.contains("which nothing prints"), "{found:?}");
    }
}

/// An editor that shows what a variant hides shows a scheme where it is
/// written, not in the collection.
#[test]
fn ghosts_stay_where_they_are_written() {
    let style = ".scheme { display: none; collect: \"schemes\"; }\n\
        @variant teacher { .scheme { display: block; } }\n";
    let world = world_with(style, PAPER);
    let text = world.source("main.fol").unwrap().text().to_string();
    let ghosts = folio::ghosts::ghost_pages(&world, Target::Pdf, Some(&variant("exam")), None)
        .unwrap()
        .unwrap();
    let fragments: Vec<_> = ghosts.pages.pages.iter().map(|p| &p.fragment).collect();
    let y = |needle: &str| {
        let at = text.find(needle).unwrap();
        let found = folio::span_map::find(&world, &fragments, "main.fol", at..at + needle.len());
        assert_eq!(found.len(), 1, "{needle}: {found:?}");
        (found[0].page, found[0].pos.y)
    };
    assert!(y("Because gravity") > y("Why?"));
    assert!(y("Because gravity") < y("When?"));
    let found = paragraphs(&world, Target::Pdf, "exam");
    assert_eq!(&found[found.len() - 2..], ["Mark schemes", "The end."]);
}

/// Each variant's own place prints a collection in the editor's view of
/// what the variant hides, whatever the other variants' places.
#[test]
fn a_ghost_of_another_variants_place_prints_nothing() {
    let world = world_with(
        ".a { collect: \"x\"; }\n",
        "#block(class: \"a\")[One.]\n\n#in-variant(\"exam\")[For the exam. #collected(\"x\")]\n\n\
         Middle.\n\n#in-variant(\"teacher\")[#collected(\"x\")]\n",
    );
    let ghosts = folio::ghosts::ghost_pages(&world, Target::Pdf, Some(&variant("teacher")), None)
        .unwrap()
        .unwrap();
    let fragments: Vec<_> = ghosts.pages.pages.iter().map(|p| &p.fragment).collect();
    let text = world.source("main.fol").unwrap().text().to_string();
    let y = |needle: &str| {
        let at = text.find(needle).unwrap();
        let found = folio::span_map::find(&world, &fragments, "main.fol", at..at + needle.len());
        assert_eq!(found.len(), 1, "{needle}: {found:?}");
        found[0].pos.y
    };
    assert!(y("For the exam") < y("Middle"));
    assert!(y("One.") > y("Middle"));
}

/// The pages that print a scheme lead back to where it is written.
#[test]
fn a_collected_scheme_is_found_from_its_source() {
    let world = world(PAPER);
    let pages = folio::pages(&world, Target::Pdf, Some(&variant("teacher")))
        .unwrap()
        .unwrap();
    let fragments: Vec<_> = pages.pages.iter().map(|p| &p.fragment).collect();
    let text = world.source("main.fol").unwrap().text().to_string();
    let y = |needle: &str| {
        let at = text.find(needle).unwrap();
        let found = folio::span_map::find(&world, &fragments, "main.fol", at..at + needle.len());
        assert_eq!(found.len(), 1, "{needle}: {found:?}");
        (found[0].page, found[0].pos.y)
    };
    assert!(y("Because gravity") > y("Mark schemes"));
    assert!(y("Accept weight") > y("Because gravity"));
}

/// A rule for a step styles what a slide prints of a collection as it
/// styles what is written there.
#[test]
fn step_rules_reach_what_a_slide_prints() {
    let world = world_with(
        ".a { collect: \"x\"; }\nblock:step(2) { color: #d62728; }\n",
        "#slide[= One\n\nFirst.\n\n#block(class: \"a\")[Answer.]]\n\n\
         #slide[= Two\n\nThen. #uncover(on: \"2\")[More.]\n\n#collected(\"x\")]\n",
    );
    assert_eq!(diagnostics(&world, Target::Pdf, "teacher"), []);
    let steps = folio::steps(&world, Target::Pdf, Some(&variant("teacher")))
        .unwrap()
        .unwrap();
    let restyled: Vec<_> = steps
        .slides
        .iter()
        .map(|slide| {
            slide
                .steps
                .iter()
                .map(|s| s.restyled.len())
                .collect::<Vec<_>>()
        })
        .collect();
    // The block and what it holds, on the second step of the second slide.
    assert_eq!(restyled[0], [0]);
    assert_eq!(restyled[1][0], 0);
    assert!(restyled[1][1] > 0, "{restyled:?}");
}

/// Footnotes in what is collected are numbered as they are printed, on
/// each page anew where the pages number them.
#[test]
fn footnotes_are_numbered_where_they_are_printed() {
    let text = "Start.\n\n#block(class: \"a\")[Scheme.#footnote[In the scheme.]]\n\n\
         Body.#footnote[In the body.]\n\n#collected(\"x\")\n\n\
         End.#footnote[At the end.]\n";
    let notes = |style: &str, target| {
        let style =
            format!(".a {{ collect: \"x\"; }}\ncollected {{ break-before: page; }}\n{style}");
        let world = world_with(&style, text);
        assert_eq!(diagnostics(&world, target, "teacher"), []);
        let found = paragraphs(&world, target, "teacher");
        ["In the body.", "In the scheme.", "At the end."].map(|note| {
            let found = found.iter().find(|p| p.contains(note)).unwrap();
            found
                .split(note)
                .next()
                .unwrap()
                .trim_matches('~')
                .trim()
                .to_string()
        })
    };
    assert_eq!(notes("", Target::Pdf), ["1", "2", "3"]);
    assert_eq!(notes("", Target::Docx), ["1", "2", "3"]);
    let page = "page { counter-reset: footnote; }\n";
    assert_eq!(notes(page, Target::Pdf), ["1", "1", "2"]);
}

/// An element that restarts the footnotes restarts them where it stands,
/// though its first footnote is printed elsewhere.
#[test]
fn a_restart_of_the_footnotes_stays_where_it_is_written() {
    let world = world_with(
        ".a { collect: \"x\"; }\n.again { counter-reset: footnote; }\n",
        "One.#footnote[First.]\n\nTwo.#footnote[Second.]\n\n#block(class: \"again\")[Again.\n\n\
         #block(class: \"a\")[Scheme.#footnote[Moved.]]\n\nThree.#footnote[Third.]]\n\n\
         #collected(\"x\")\n",
    );
    let found = paragraphs(&world, Target::Pdf, "teacher");
    let numbers = ["First.", "Second.", "Third.", "Moved."].map(|note| {
        let found = found.iter().find(|p| p.contains(note)).unwrap();
        found
            .split(note)
            .next()
            .unwrap()
            .trim_matches('~')
            .to_string()
    });
    assert_eq!(numbers, ["1", "2", "1", "2"]);
}

/// What stands in a slide step would leave it.
#[test]
fn content_in_a_slide_step_is_not_collected() {
    let world = world_with(
        ".a { collect: \"x\"; }\n",
        "#slide[= One\n\n#uncover(on: \"2\")[#block(class: \"a\")[Later.]]]\n\n\
         #slide[= Two\n\n#collected(\"x\")]\n",
    );
    assert_eq!(
        diagnostics(&world, Target::Pptx, "teacher"),
        [(
            Severity::Error,
            "a `project.block` in a slide step cannot be collected".into()
        )]
    );
}

/// A body sets each entry, with what is collected in place of its slot and
/// what it shows of the question or part it is of.
#[test]
fn a_body_sets_each_entry() {
    let world = world(&PAPER.replace(
        "#collected(\"schemes\")",
        "#collected(\"schemes\")[Answer to #full-number(), #term() #counter(), of \
         #field(\"marks\"):\n\n#slot()\n\nDone.]",
    ));
    let found = paragraphs(&world, Target::Pdf, "teacher");
    let at = found.iter().position(|p| p == "Mark schemes").unwrap();
    assert_eq!(
        &found[at + 1..],
        [
            "Answer to 1, Question 1, of 2:",
            "It falls at nine point eight metres per second squared.",
            "Done.",
            "Answer to 2(a), Part (a), of 1:",
            "Because gravity pulls it down towards the ground.",
            "Accept weight.",
            "Done.",
            "Answer to 2(b)(i), Part (i), of 1:",
            "Two seconds after it was let go.",
            "Done.",
            "The end.",
        ],
        "{found:?}"
    );
    for target in [Target::Pdf, Target::Docx, Target::Pptx] {
        assert_eq!(diagnostics(&world, target, "teacher"), []);
    }
    let found = paragraphs(&world, Target::Pdf, "exam");
    assert_eq!(&found[found.len() - 2..], ["Mark schemes", "The end."]);
}

const TABLE: &str = "#grid(column-tracks: (20mm, 1fr, 1fr))[\n  | Part | Scheme | Marks |\n  \
     |---|---|---|\n  #collected(\"schemes\")[\n    | #full-number() | #slot() | #field(\"marks\") |\n  ]\n  \
     | Total | | 4 |\n]";

/// Directly in a grid, the rows of the body are the grid's.
#[test]
fn rows_of_a_body_are_the_grids() {
    let world = world(&PAPER.replace("#collected(\"schemes\")", TABLE));
    let found = paragraphs(&world, Target::Pdf, "teacher");
    let at = found.iter().position(|p| p == "Mark schemes").unwrap();
    assert_eq!(
        &found[at + 1..],
        [
            "Part",
            "Scheme",
            "Marks",
            "1",
            "It falls at nine point eight metres per second squared.",
            "2",
            "2(a)",
            "Because gravity pulls it down towards the ground.",
            "Accept weight.",
            "1",
            "2(b)(i)",
            "Two seconds after it was let go.",
            "1",
            "Total",
            "4",
            "The end.",
        ],
        "{found:?}"
    );
    for target in [Target::Pdf, Target::Docx, Target::Pptx] {
        assert_eq!(diagnostics(&world, target, "teacher"), []);
    }
    let found = paragraphs(&world, Target::Pdf, "exam");
    let at = found.iter().position(|p| p == "Mark schemes").unwrap();
    assert_eq!(
        &found[at + 1..],
        ["Part", "Scheme", "Marks", "Total", "4", "The end."],
        "{found:?}"
    );
    for name in ["exam", "teacher", "markscheme", "unprinted"] {
        let leaks = folio::check_leaks(&world, Target::Pdf, Some(&variant(name)), None).unwrap();
        assert!(leaks.is_empty(), "{name}: {leaks:?}");
    }
    assert_eq!(diagnostics(&world, Target::Pdf, "unprinted").len(), 1);
}

/// Two collections may share a grid, but not a name; and one whose slot a
/// stylesheet hides prints nothing.
#[test]
fn rows_of_two_collections_stay_apart() {
    let style = ".a { collect: \"x\"; }\n.b { collect: \"y\"; }\n";
    let text = "#block(class: \"a\")[One.]\n\n#block(class: \"b\")[Two.]\n\n\
        #grid(column-tracks: (1fr, 1fr))[\n  #collected(\"y\")[\n    | Y | #slot() |\n  ]\n  \
        #collected(\"x\")[\n    | X | #slot() |\n  ]\n]\n";
    let world = world_with(style, text);
    assert_eq!(diagnostics(&world, Target::Pdf, "teacher"), []);
    assert_eq!(
        paragraphs(&world, Target::Pdf, "teacher"),
        ["Y", "Two.", "X", "One."]
    );
    let world = world_with(style, &text.replace("(\"y\")", "(\"x\")"));
    let found: Vec<_> = diagnostics(&world, Target::Pdf, "teacher")
        .into_iter()
        .map(|(_, message)| message)
        .collect();
    assert_eq!(
        found,
        [
            "the collection `x` is printed twice",
            "this is collected in `y`, which nothing prints, so it is left out"
        ]
    );
    let world = world_with(
        &format!("{style}cell:nth-col(2) {{ display: hidden; }}\n"),
        text,
    );
    let found = paragraphs(&world, Target::Pdf, "teacher");
    assert!(
        !found.iter().any(|p| p == "One." || p == "Two."),
        "{found:?}"
    );
}

#[test]
fn a_body_has_one_slot_and_no_other_collection() {
    let style = ".a { collect: \"x\"; }\n";
    for (body, message) in [
        (
            "Nothing",
            "the body of `collected` has no `#slot()`, so what is collected would not be printed",
        ),
        (
            "#slot() #slot()",
            "the body of `collected` prints its `#slot()` more than once, and content is printed once",
        ),
        (
            "#list-of(question)[#slot()]",
            "the body of `collected` prints its `#slot()` more than once, and content is printed once",
        ),
        (
            "#slot() #collected(\"y\")",
            "the body of a `collected` cannot hold another collection",
        ),
    ] {
        let world = world_with(
            style,
            &format!("#block(class: \"a\")[One.]\n\n#collected(\"x\")[{body}]\n"),
        );
        let found = diagnostics(&world, Target::Pdf, "teacher");
        assert!(
            found.contains(&(Severity::Error, message.into())),
            "{found:?}"
        );
    }
}

/// Entries in no question show nothing of one.
#[test]
fn a_body_shows_no_number_outside_questions() {
    let world = world_with(
        ".a { collect: \"x\"; }\n",
        "#block(class: \"a\")[One.]\n\n#collected(\"x\")[No. #full-number()#counter():\n\n#slot()]\n",
    );
    assert_eq!(diagnostics(&world, Target::Pdf, "teacher"), []);
    assert_eq!(
        paragraphs(&world, Target::Pdf, "teacher"),
        ["No. :", "One."]
    );
}

/// What the body itself holds is printed with every entry, whatever rules
/// collect; a space in it keeps its room in each, and a bare slot in a
/// grid is a cell.
#[test]
fn what_a_body_holds_is_set_in_each_entry() {
    let style = ".a { collect: \"x\"; }\n.room { display: space; rule-lines: 2; }\n";
    let text = "+ Q.\n  #block(class: \"a\")[One.]\n+ R.\n  #block(class: \"a\")[Two.]\n\n\
        #collected(\"x\")[#block(class: \"a\")[Of #full-number(): #slot()]\n\n\
        #block(class: \"room\")[Room.]]\n";
    let world = world_with(style, text);
    assert_eq!(diagnostics(&world, Target::Pdf, "teacher"), []);
    let found = paragraphs(&world, Target::Pdf, "teacher");
    assert_eq!(
        &found[found.len() - 4..],
        ["Of 1:", "One.", "Of 2:", "Two."]
    );
    let text = folio::text(&world, Target::Pdf, Some(&variant("teacher")))
        .unwrap()
        .unwrap();
    assert_eq!(text.spaces.len(), 2);

    let world = world_with(
        style,
        "#block(class: \"a\")[One.\n\nMore.]\n\n#grid(column-tracks: (1fr, 1fr))[\n  \
         #collected(\"x\")[#slot()]\n]\n",
    );
    assert_eq!(diagnostics(&world, Target::Pdf, "teacher"), []);
    assert_eq!(
        paragraphs(&world, Target::Pdf, "teacher"),
        ["One.", "More."]
    );
}

/// An outline lists a heading of the body with its full number.
#[test]
fn an_outline_shows_full_numbers() {
    let world = world(&format!(
        "#outline(heading)\n\n{}",
        PAPER.replace(
            "#collected(\"schemes\")",
            "#collected(\"schemes\")[== Answer to #full-number()\n\n#slot()]"
        )
    ));
    let found = paragraphs(&world, Target::Pdf, "teacher");
    assert!(
        found[..6].iter().any(|p| p.contains("Answer to 2(a)")),
        "{found:?}"
    );
}

/// A body that is not written in the call is checked as one that is, and
/// one too long for its entries is an error.
#[test]
fn a_body_from_a_script_is_checked() {
    let world = world_with(
        ".a { collect: \"x\"; }\n",
        "#let b = [See below.]\n\n#block(class: \"a\")[One.]\n\n#collected(\"x\", b)\n",
    );
    let found = diagnostics(&world, Target::Pdf, "teacher");
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].1.contains("has no `#slot()`"), "{found:?}");
    let items = "+ Q.\n  #block(class: \"a\")[One.]\n".repeat(60);
    let world = world_with(
        ".a { collect: \"x\"; }\n",
        &format!("{items}\n#collected(\"x\")[#slot()\n\n#for i in range(2000) [#block[A.]\n\n]]\n"),
    );
    let found = diagnostics(&world, Target::Pdf, "teacher");
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].1.contains("collections hold more than 16 MiB"),
        "{found:?}"
    );
}

/// Hiding the collection of a grid's rows hides its rows, as elsewhere.
#[test]
fn hidden_rows_are_not_printed() {
    let text = "+ Q.\n  #block(class: \"a\")[One.]\n\n\
        #grid(column-tracks: (1fr, 1fr))[\n  | Q | A |\n  \
        #collected(\"x\", class: \"answers\")[\n  | #full-number() | #slot() |\n  ]\n]\n";
    let style = ".a { collect: \"x\"; }\n";
    let shown = world_with(style, text);
    assert_eq!(diagnostics(&shown, Target::Pdf, "teacher"), []);
    let found = paragraphs(&shown, Target::Pdf, "teacher");
    assert_eq!(&found[found.len() - 2..], ["1", "One."]);
    for rule in [
        "collected { display: none; }",
        ".answers { display: none; }",
        "collected { display: hidden; }",
    ] {
        let hidden = world_with(&format!("{style}{rule}\n"), text);
        let found = paragraphs(&hidden, Target::Pdf, "teacher");
        assert_eq!(&found[found.len() - 2..], ["Q", "A"], "{rule}");
        assert!(!found.iter().any(|p| p == "One."), "{rule}: {found:?}");
    }
    // Hiding the first cell alone leaves the others, and does not show the
    // cells of a collection that is hidden.
    let text = text
        .replace(
            "| #full-number() |",
            "#cell(class: \"key\")[#full-number()]\n  #cell[#slot()]\n%",
        )
        .replace("% #slot() |", "");
    for (rule, printed) in [
        (".key { display: hidden; }", true),
        ("cell { show-only: body; }", true),
        (".key, collected { display: none; }", false),
    ] {
        let world = world_with(&format!("{style}{rule}\n"), &text);
        let found = paragraphs(&world, Target::Pdf, "teacher");
        assert_eq!(
            found.iter().any(|p| p == "One."),
            printed,
            "{rule}: {found:?}"
        );
    }
}

/// What a body cannot hold is reported.
#[test]
fn a_body_holds_nothing_that_cannot_be_copied() {
    let grid = |body: &str| {
        format!("#grid(column-tracks: (1fr, 1fr))[\n  #collected(\"x\")[\n  {body}\n  ]\n]\n")
    };
    for (text, message) in [
        (
            "#collected(\"x\")[== Answer <ans>\n\n#slot()]\n".to_string(),
            "a label in it would name more than one element",
        ),
        (
            "#collected(\"x\")[#pause\n\n#slot()]\n".to_string(),
            "the body of a `collected` cannot hold a slide step",
        ),
        (
            grid("| A | #slot() |\n  #list-of(block)[\n  | B | C |\n  ]"),
            "a `list-of` cannot add rows to those of a `collected`",
        ),
    ] {
        let world = world_with(
            ".a { collect: \"x\"; }\n",
            &format!("#block(class: \"a\")[One.]\n\n{text}"),
        );
        let found = diagnostics(&world, Target::Pdf, "teacher");
        assert!(
            found.iter().any(|(_, m)| m.contains(message)),
            "{text}: {found:?}"
        );
    }
}

/// A query lists what each entry prints of the body.
#[test]
fn a_query_lists_the_elements_of_entries() {
    let world = world_with(
        ".a { collect: \"x\"; }\n",
        "+ Q.\n  #block(class: \"a\")[One.]\n+ R.\n  #block(class: \"a\")[Two.]\n\n\
         #collected(\"x\")[== Answer to #full-number()\n\n#block(class: \"note\")[N.]\n\n#slot()]\n",
    );
    let build = folio::BuildKey {
        target: Target::Pdf,
        variant: Some(variant("teacher")),
        version: None,
    };
    let query = folio::query::Query::new(&world, "heading, block.note").unwrap();
    let found = folio::query::run(&world, &build, &query).unwrap();
    let found: Vec<_> = found
        .matches
        .unwrap()
        .into_iter()
        .map(|m| m.element.to_string())
        .collect();
    assert_eq!(
        found,
        ["heading", "project.block", "heading", "project.block"]
    );
}

/// An editor that shows what a variant hides shows what the body of a
/// collection hides there, in each entry.
#[test]
fn ghosts_of_a_body_stand_in_each_entry() {
    let text = "+ Q.\n  #block(class: \"a\")[One.]\n+ R.\n  #block(class: \"a\")[Two.]\n\n\
        #collected(\"x\")[#block(class: \"note\")[For markers.]\n\n#slot()]\n";
    let world = world_with(
        ".a { collect: \"x\"; }\n@variant exam { .note { display: none; } }\n",
        text,
    );
    let ghosts = folio::ghosts::ghost_pages(&world, Target::Pdf, Some(&variant("exam")), None)
        .unwrap()
        .unwrap();
    let fragments: Vec<_> = ghosts.pages.pages.iter().map(|p| &p.fragment).collect();
    let at = world
        .source("main.fol")
        .unwrap()
        .text()
        .find("For markers")
        .unwrap();
    let found = folio::span_map::find(&world, &fragments, "main.fol", at..at + 11);
    assert_eq!(found.len(), 2, "{found:?}");
    let found = paragraphs(&world, Target::Pdf, "exam");
    assert_eq!(&found[found.len() - 2..], ["One.", "Two."]);
}
