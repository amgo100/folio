//! Locations (SPEC §1.5, §2.3): every element instance of the document tree
//! has its own, which lasts across edits elsewhere, and later trees are
//! paired with the document tree by location rather than by position.

use folio::eval::{Element, Node, Value};
use folio::locate::{Location, StyledChildren};
use folio::model::Document;
use folio::style::{NodeName, Styled, StyledNode};
use folio::{Fragment, FragmentItem, Target, TextFlow, World};

const STYLE: &str = "doc { font: \"Source Serif 4\"; }\n\
                     heading { font-size: 20pt; }\n\
                     paragraph { color: #c00; }\n\
                     strong { font-weight: bold; }\n";

fn world(text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n";
    let mut world = World::new(manifest).unwrap();
    world.set_source("styles/main.fsty", STYLE).unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

fn document(world: &World) -> Document {
    folio::document(world, None).unwrap().unwrap()
}

fn styles(world: &World) -> Styled {
    folio::styles(world, Target::Pdf, None).unwrap().unwrap()
}

/// Every element of the tree, depth first, with its name and plain text.
fn elements(doc: &Document) -> Vec<(String, String, Location)> {
    fn walk(element: &Element, out: &mut Vec<(String, String, Location)>) {
        let text = match element.field("body") {
            Some(Value::Content(body)) => body.plain_text().to_string(),
            _ => String::new(),
        };
        out.push((element.name.to_string(), text, element.location));
        for (_, value) in element.fields.iter() {
            if let Value::Content(content) = value {
                for node in content.nodes() {
                    if let Node::Element(child) = node {
                        walk(child, out);
                    }
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(&doc.root, &mut out);
    out
}

/// The boxes of the pages, depth first.
fn boxes(world: &World) -> Vec<Fragment> {
    fn walk(fragment: &Fragment, out: &mut Vec<Fragment>) {
        out.push(fragment.clone());
        for (_, item) in &fragment.items {
            if let FragmentItem::Group(group) = item {
                walk(group, out);
            }
        }
    }
    let pages = folio::pages(world, Target::Pdf, None).unwrap().unwrap();
    let mut out = Vec::new();
    for page in &pages.pages {
        walk(&page.fragment, &mut out);
    }
    out
}

#[test]
fn loop_iterations_get_distinct_locations() {
    let world = world("#for i in (1, 2) [Again a *bold* word.\n\n]\n");
    let doc = document(&world);
    let all = elements(&doc);
    let paragraphs: Vec<_> = all.iter().filter(|(n, ..)| n == "paragraph").collect();
    let strongs: Vec<_> = all.iter().filter(|(n, ..)| n == "strong").collect();
    assert_eq!((paragraphs.len(), strongs.len()), (2, 2), "{all:?}");
    for pair in [&paragraphs, &strongs] {
        let (a, b) = (pair[0].2, pair[1].2);
        // Made from one node, as two instances of it.
        assert_eq!(a.source, b.source);
        assert!(!a.source.is_detached());
        assert_ne!(a, b);
    }
    // Every location in the tree is unique.
    let mut locations: Vec<_> = all.iter().map(|(.., l)| (l.source, l.instance)).collect();
    locations.sort();
    locations.dedup();
    assert_eq!(locations.len(), all.len());

    // The styled tree, the text stage and the boxes on the pages carry
    // them.
    let styled = styles(&world);
    for (_, _, location) in &all {
        let nodes = styled
            .nodes()
            .into_iter()
            .filter(|node| node.location == *location)
            .count();
        assert_eq!(nodes, 1, "{location:?}");
    }
    let text = folio::text(&world, Target::Pdf, None).unwrap().unwrap();
    let located: Vec<Location> = text.paragraphs.iter().map(|p| p.location).collect();
    assert_eq!(located, [paragraphs[0].2, paragraphs[1].2]);
    let blocks: Vec<Location> = text
        .root
        .children
        .iter()
        .filter_map(|child| match child {
            TextFlow::Block(block) => Some(block.location),
            TextFlow::Paragraph(_) => None,
        })
        .collect();
    assert_eq!(blocks, located);
    let boxes = boxes(&world);
    for location in located {
        let found = boxes.iter().filter(|b| b.location() == location).count();
        assert_eq!(found, 1, "{location:?}");
    }
}

#[test]
fn locations_last_across_an_insertion_elsewhere() {
    let text = "First paragraph.\n\n= Heading\n\nSome *bold* text.\n\n\
                #for i in (1, 2) [Again a *bold* word.\n\n]\n";
    let mut world = world(text);
    let before = elements(&document(&world));
    let before_boxes: Vec<Location> = boxes(&world).iter().map(Fragment::location).collect();

    let inserted = "An unrelated paragraph.\n\n";
    world.edit_source("main.fol", 0..0, inserted).unwrap();
    let after = elements(&document(&world));
    // The new paragraph is the root's first element; every other element
    // keeps its location.
    let new = after
        .iter()
        .position(|(name, text, _)| name == "paragraph" && text.starts_with("An unrelated"))
        .unwrap();
    let mut kept = after.clone();
    kept.remove(new);
    // The root's text has the new paragraph; the rest is as it was.
    kept[0].1 = before[0].1.clone();
    assert_eq!(kept, before);
    assert!(before.iter().all(|(.., l)| *l != after[new].2));

    // So does every box on the pages, after the new paragraph's.
    let after_boxes: Vec<Location> = boxes(&world).iter().map(Fragment::location).collect();
    for location in &before_boxes {
        assert!(after_boxes.contains(location), "{location:?} lost");
    }
}

/// The styled node of every element of the document, found as the text
/// stage finds them: by location, from the root down.
fn paired<'a>(doc: &'a Document, styled: &'a Styled) -> Vec<(&'a Element, &'a StyledNode)> {
    fn walk<'a>(
        element: &'a Element,
        node: &'a StyledNode,
        out: &mut Vec<(&'a Element, &'a StyledNode)>,
    ) {
        out.push((element, node));
        let mut kids = StyledChildren::new(node);
        for (key, value) in element.fields.iter() {
            let Value::Content(content) = value else {
                continue;
            };
            let mut part = None;
            if key != "body" {
                part = kids.part(&folio::Name::new(key).unwrap());
            }
            let mut part_kids = part.map(StyledChildren::new);
            for node in content.nodes() {
                if let Node::Element(child) = node {
                    let kids = part_kids.as_mut().unwrap_or(&mut kids);
                    if let Some(styled) = kids.element(child) {
                        walk(child, styled, out);
                    }
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(&doc.root, &styled.root, &mut out);
    out
}

#[test]
fn a_stub_resolve_that_inserts_generated_text_keeps_styles_aligned() {
    let world = world("= Heading\n\nText one.\n\nText *two*.\n");
    let doc = document(&world);
    let styled = styles(&world);
    let expected: Vec<_> = paired(&doc, &styled)
        .into_iter()
        .map(|(element, node)| (element.location, node.style.clone()))
        .collect();
    assert_eq!(expected.len(), elements(&doc).len());

    // A stub of Resolve: generated text, such as a reference's text or a
    // footnote marker, inserted as a node of its own before the heading,
    // with a location that no element of the document has and the style of
    // a paragraph.
    let mut resolved = styled.clone();
    let section = resolved
        .root
        .children
        .make_mut()
        .iter_mut()
        .find(|node| matches!(&node.name, NodeName::Element(n) if n.to_string() == "section"))
        .unwrap();
    let paragraph = section.children[1].clone();
    let generated = StyledNode {
        location: Location {
            source: paragraph.location.source,
            instance: 99,
        },
        children: Default::default(),
        ..paragraph
    };
    let heading = section.children[0].style.clone();
    section.children.insert(0, generated);

    // Pairing by position would now give the heading a paragraph's style.
    assert_ne!(section.children[0].style, heading);

    // By location, every element keeps its style, and the generated node
    // styles none.
    let found: Vec<_> = paired(&doc, &resolved)
        .into_iter()
        .map(|(element, node)| {
            assert_eq!(element.location, node.location);
            (element.location, node.style.clone())
        })
        .collect();
    assert_eq!(found, expected);
}

#[test]
fn another_iteration_keeps_the_locations_of_the_earlier_ones() {
    // Headings open sections with their own span, and a paragraph takes
    // the span of its first node, a `strong` here: each is counted apart
    // from the elements that share its span.
    // The data is edited, not the loop, whose spans a reparse would
    // renumber.
    let mut world = world("#let parts = (1, 2)\n\n#for i in parts [= Part\n\n*Bold* start.\n\n]\n");
    let before = elements(&document(&world));
    let text = world.source("main.fol").unwrap().text().to_owned();
    let at = text.find("2)").unwrap() + 1;
    world.edit_source("main.fol", at..at, ", 3").unwrap();
    let after = elements(&document(&world));
    // The root and the first two iterations keep their locations; the
    // third adds a section, heading, paragraph and strong.
    assert_eq!(after.len(), before.len() + 4);
    let kept: Vec<_> = after.iter().map(|(n, _, l)| (n, l)).collect();
    for (name, _, location) in &before {
        assert!(kept.contains(&(name, location)), "{name} {location:?} lost");
    }
}

/// Every glyph run on the pages, with the location of the box around it.
fn runs(world: &World) -> Vec<(folio::GlyphRun, Location)> {
    fn walk(fragment: &Fragment, out: &mut Vec<(folio::GlyphRun, Location)>) {
        for (_, item) in &fragment.items {
            match item {
                FragmentItem::Group(group) => walk(group, out),
                FragmentItem::Text(run) => out.push((run.clone(), fragment.location())),
                _ => {}
            }
        }
    }
    let pages = folio::pages(world, Target::Pdf, None).unwrap().unwrap();
    let mut out = Vec::new();
    for page in &pages.pages {
        walk(&page.fragment, &mut out);
    }
    out
}

#[test]
fn glyphs_name_the_instance_they_come_from() {
    // SPEC §6.4: of two instances made from one node, each glyph names its
    // own, so the leak check can tell a hidden one from a shown one.
    let world = world("#for i in (1, 2) [Again a *bold* word.\n\n]\n");
    let all = elements(&document(&world));
    let strongs: Vec<Location> = all
        .iter()
        .filter(|(n, ..)| n == "strong")
        .map(|(.., l)| *l)
        .collect();
    let paragraphs: Vec<Location> = all
        .iter()
        .filter(|(n, ..)| n == "paragraph")
        .map(|(.., l)| *l)
        .collect();
    let mut bold = vec![String::new(); 2];
    for (run, around) in runs(&world) {
        for (i, glyph) in run.glyphs.iter().enumerate() {
            let text = &run.text[glyph.range.start as usize..glyph.range.end as usize];
            let instance = match run.instance(i) {
                Location::DETACHED => around,
                instance => instance,
            };
            match strongs.iter().position(|l| *l == instance) {
                Some(n) => bold[n].push_str(text),
                None => assert!(paragraphs.contains(&instance), "{text:?}: {instance:?}"),
            }
        }
    }
    // The glyphs of each `bold` name their own `strong`.
    assert_eq!(bold, ["bold", "bold"]);
}

/// A world with variants `exam` and `markscheme` in numbering group
/// `paper`, which shares the heading counter.
fn grouped(text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [variants.exam]\ntargets = [\"pdf\"]\n\n\
                    [variants.markscheme]\ntargets = [\"pdf\"]\n\n\
                    [numbering-groups.paper]\nvariants = [\"exam\", \"markscheme\"]\n\
                    shared-counters = [\"heading\"]\n";
    let mut world = World::new(manifest).unwrap();
    world.set_source("styles/main.fsty", STYLE).unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

const BANK: &str = "#let bank = ((t: \"Forces\", hidden: false), \
                    (t: \"Energy\", hidden: true), (t: \"Waves\", hidden: false))\n";

/// The location of each heading of a variant, by its text.
fn headings(world: &World, variant: &str) -> Vec<(String, Location)> {
    let variant = folio::Name::new(variant).unwrap();
    let doc = folio::document(world, Some(&variant)).unwrap().unwrap();
    elements(&doc)
        .into_iter()
        .filter(|(name, ..)| name == "heading")
        .map(|(_, text, location)| (text, location))
        .collect()
}

/// The `variant-loop-differs` errors of a variant's build.
fn loop_errors(world: &World, variant: &str) -> Vec<String> {
    let variant = folio::Name::new(variant).unwrap();
    folio::check(world, Target::Pdf, Some(&variant))
        .unwrap()
        .diagnostics
        .iter()
        .filter(|d| d.code.as_deref() == Some("variant-loop-differs"))
        .map(|d| d.message.to_string())
        .collect()
}

#[test]
fn a_variant_dependent_iteration_pairs_across_variants() {
    // SPEC §6.1: the mark scheme shows a question the exam leaves out, and
    // the questions after it still pair by the iteration that made them.
    let world = grouped(&format!(
        "{BANK}#bank.map(q => if variant == \"markscheme\" or not q.hidden \
         [= #q.t\n\n]).join()\n"
    ));
    let exam = headings(&world, "exam");
    let markscheme = headings(&world, "markscheme");
    let texts = |h: &[(String, Location)]| h.iter().map(|(t, _)| t.clone()).collect::<Vec<_>>();
    assert_eq!(texts(&exam), ["Forces", "Waves"]);
    assert_eq!(texts(&markscheme), ["Forces", "Energy", "Waves"]);
    assert_eq!(exam[0].1, markscheme[0].1);
    assert_eq!(exam[1].1, markscheme[2].1);
    assert_ne!(markscheme[1].1, markscheme[2].1);
    assert!(loop_errors(&world, "exam").is_empty());
}

#[test]
fn a_loop_over_different_items_is_an_error() {
    // Filtering before the loop changes what iteration 1 is, so the
    // shared numbering cannot pair: the build says so at the loop.
    let world = grouped(&format!(
        "{BANK}#bank.filter(q => variant == \"markscheme\" or not q.hidden)\
         .map(q => [= #q.t\n\n]).join()\n"
    ));
    for variant in ["exam", "markscheme"] {
        let errors = loop_errors(&world, variant);
        assert_eq!(errors.len(), 1, "{variant}: {errors:?}");
        assert!(errors[0].contains("this `heading`"), "{errors:?}");
    }
    // Each variant's build reports the same error, so it is shown once.
    assert_eq!(
        loop_errors(&world, "exam"),
        loop_errors(&world, "markscheme")
    );
    // A loop that makes nothing a shared counter counts may differ.
    let world = grouped(&format!(
        "{BANK}#bank.filter(q => variant == \"markscheme\" or not q.hidden)\
         .map(q => [*#q.t*\n\n]).join()\n"
    ));
    assert!(loop_errors(&world, "exam").is_empty());
}

/// Items that are long strings alike but at their ends are told apart, in
/// each of the loops (#1802).
#[test]
fn a_loop_over_long_texts_in_another_order_is_an_error() {
    for makes in [
        "#for t in texts [= #t.slice(3000)\n\n]\n",
        "#texts.map(t => [= #t.slice(3000)\n\n]).join()\n",
        "#texts.fold([], (all, t) => all + [= #t.slice(3000)\n\n])\n",
    ] {
        let world = grouped(&format!(
            "#let start = \"x\" * 3000\n#let texts = (start + \"a\", start + \"b\")\n\
             #if variant == \"markscheme\" {{ texts = texts.rev() }}\n{makes}"
        ));
        assert_eq!(loop_errors(&world, "exam").len(), 1, "{makes}");
    }
}

#[test]
fn the_issue_example_pairs_in_a_for_loop() {
    // #339's example: a `#for` loop whose body reads `variant`.
    let world = grouped(&format!(
        "{BANK}#for q in bank {{ if variant == \"markscheme\" or not q.hidden \
         [= #q.t\n\n] }}\n"
    ));
    let exam = headings(&world, "exam");
    let markscheme = headings(&world, "markscheme");
    assert_eq!(exam.len(), 2);
    assert_eq!(markscheme.len(), 3);
    assert_eq!(exam[0], markscheme[0]);
    assert_eq!(exam[1], markscheme[2]);
    assert!(loop_errors(&world, "exam").is_empty());
    assert!(loop_errors(&world, "markscheme").is_empty());

    // Filtered before the loop, iteration 1 is another question in each
    // variant: a clear error at the loop instead of wrong numbering.
    let world = grouped(&format!(
        "{BANK}#for q in bank.filter(q => variant == \"markscheme\" or not q.hidden) \
         [= #q.t\n\n]\n"
    ));
    for variant in ["exam", "markscheme"] {
        assert_eq!(loop_errors(&world, variant).len(), 1, "{variant}");
    }
}

#[test]
fn an_inserted_call_renumbers_nothing() {
    // Each call is named by its call site, so a new call of a helper
    // before the others leaves their instances alone (#339, item 3).
    let text = "#let q(t) = [= #t\n\n]\n#q(\"Forces\")\n#q(\"Energy\")\n";
    let mut world = world(text);
    let before = elements(&document(&world));
    let heads = |all: &[(String, String, Location)]| {
        all.iter()
            .filter(|(n, ..)| n == "heading")
            .map(|(_, t, l)| (t.clone(), *l))
            .collect::<Vec<_>>()
    };
    let at = text.find("#q(\"Forces\")").unwrap();
    world
        .edit_source("main.fol", at..at, "#q(\"Waves\")\n")
        .unwrap();
    let after = elements(&document(&world));
    let (before, after) = (heads(&before), heads(&after));
    assert_eq!(after.len(), 3);
    assert_eq!(&after[1..], &before[..]);
}

#[test]
fn a_loop_run_only_for_shown_items_is_no_error() {
    // An inner loop that runs only for the questions a variant shows
    // iterates over the same parts wherever it runs: its instances pair,
    // and the check says nothing (#360 review).
    let world = grouped(
        "#let bank = ((parts: (\"a\", \"b\"), hidden: false), \
         (parts: (\"c\",), hidden: true), (parts: (\"d\", \"e\"), hidden: false))\n\
         #for q in bank { if variant == \"markscheme\" or not q.hidden { \
         for p in q.parts [= #p\n\n] } }\n\
         #if variant == \"markscheme\" { for x in (\"x\", \"y\") [= #x\n\n] }\n",
    );
    assert!(loop_errors(&world, "exam").is_empty());
    assert!(loop_errors(&world, "markscheme").is_empty());
    let exam = headings(&world, "exam");
    let markscheme = headings(&world, "markscheme");
    for (text, location) in &exam {
        let paired = markscheme.iter().find(|(t, _)| t == text).unwrap();
        assert_eq!(*location, paired.1, "{text}");
    }
}

#[test]
fn elements_of_a_paragraph_pair_whatever_comes_first() {
    // The model's paragraph takes the origin of its first element, but
    // what it holds keeps its own (#360 review): the second iteration's
    // `strong` pairs whether or not the first iteration made one.
    let world = grouped("#for i in (0, 1) [#if variant == \"markscheme\" or i != 0 [*b#i* ]]\n");
    let strongs = |variant: &str| {
        let variant = folio::Name::new(variant).unwrap();
        let doc = folio::document(&world, Some(&variant)).unwrap().unwrap();
        elements(&doc)
            .into_iter()
            .filter(|(n, ..)| n == "strong")
            .map(|(_, t, l)| (t, l))
            .collect::<Vec<_>>()
    };
    let (exam, markscheme) = (strongs("exam"), strongs("markscheme"));
    assert_eq!(exam.len(), 1);
    assert_eq!(markscheme.len(), 2);
    assert_eq!(exam[0], markscheme[1]);
}

#[test]
fn where_content_was_made_does_not_change_equality() {
    // `==` compares content as it was before origins: content from two
    // calls or two iterations of one node is equal (#360 review), while
    // content written elsewhere is other content, as its span says.
    let world = world(
        "#let mk() = [*x*]\n\
         #let made = for i in range(2) { ([*a*],) }\n\
         #(mk() == mk()) #(made.at(0) == made.at(1)) #(made.contains([*a*]))\n",
    );
    let doc = document(&world);
    let text = match doc.root.field("body") {
        Some(Value::Content(body)) => body.plain_text().to_string(),
        _ => String::new(),
    };
    assert_eq!(text.trim(), "true true false");
}

/// Checks that the exam's headings pair with the mark scheme's headings of
/// the same text, and that neither variant reports `variant-loop-differs`.
fn pairs_by_text(world: &World) {
    assert!(loop_errors(world, "exam").is_empty());
    assert!(loop_errors(world, "markscheme").is_empty());
    let exam = headings(world, "exam");
    let markscheme = headings(world, "markscheme");
    assert!(!exam.is_empty());
    for (text, location) in &exam {
        let paired = markscheme.iter().find(|(t, _)| t == text).unwrap();
        assert_eq!(*location, paired.1, "{text}");
    }
}

#[test]
fn content_kept_in_a_variable_pairs_by_iteration() {
    // An element takes the iteration it is made in, wherever the loop
    // puts it (#360 review): pushed into an array, or returned from a
    // function inside the loop.
    pairs_by_text(&grouped(&format!(
        "{BANK}#let qs = ()\n\
         #for q in bank {{ if variant == \"markscheme\" or not q.hidden {{ \
         qs.push([= #q.t\n\n]) }} }}\n#qs.join()\n"
    )));
    pairs_by_text(&grouped(&format!(
        "{BANK}#let last(bank) = {{ let out = none; for q in bank {{ \
         if variant == \"markscheme\" or not q.hidden {{ out = [= #q.t\n\n] }} }}; \
         out }}\n#let second(bank) = {{ for (i, q) in bank.enumerate() {{ \
         if i == 1 {{ return [= #q.t\n\n] }} }} }}\n#second(bank)\n#last(bank)\n"
    )));
}

#[test]
fn a_fold_keeps_what_earlier_steps_made() {
    // Anchoring a call reaches only what the call made, so an element of
    // an early step keeps its location however many steps follow.
    let headings = |world: &World| {
        elements(&document(world))
            .into_iter()
            .filter(|(n, ..)| n == "heading")
            .map(|(_, t, l)| (t, l))
            .collect::<Vec<_>>()
    };
    let text = "#let bank = (\"q0\", \"q1\", \"q2\")\n\n\
                #bank.fold([], (acc, t) => acc + [= #t\n\n])\n";
    let mut world = world(text);
    let three = headings(&world);
    let at = text.find(")").unwrap();
    world
        .edit_source("main.fol", at..at, ", \"q3\", \"q4\"")
        .unwrap();
    let five = headings(&world);
    assert_eq!(five.len(), 5);
    assert_eq!(&five[..3], &three[..]);
}

#[test]
fn content_of_an_item_does_not_tell_items_apart() {
    // An item whose content differs by variant (an answer shown only in
    // the mark scheme) is the same item: no error (#360 review).
    let world = grouped(
        "#let bank = ((t: \"Forces\", ans: if variant == \"markscheme\" { [Yes] } else { none }, \
         hidden: false), (t: \"Energy\", ans: [No], hidden: true), \
         (t: \"Waves\", ans: [Maybe], hidden: false))\n\
         #for q in bank { if variant == \"markscheme\" or not q.hidden [= #q.t\n\n] }\n",
    );
    pairs_by_text(&world);
}

#[test]
fn content_made_before_a_loop_and_closures_in_items() {
    // Content made before a loop keeps the location it was made with:
    // a loop that places some of it by variant pairs each piece with
    // itself, so it is no error (#360 review).
    pairs_by_text(&grouped(
        "#let qs = ([= A\n\n], [= B\n\n], [= C\n\n])\n\
         #for q in qs.enumerate().filter(p => variant == \"markscheme\" or p.at(0) != 1) { \
         q.at(1) }\n",
    ));
    pairs_by_text(&grouped(&format!(
        "{BANK}#let qs = bank.map(q => [= #q.t\n\n])\n\
         #for q in qs.enumerate().filter(p => variant == \"markscheme\" or p.at(0) != 1) {{ \
         q.at(1) }}\n"
    )));
    // A closure in an item, which captures what a variant sets, does not
    // make the items differ.
    pairs_by_text(&grouped(&format!(
        "{BANK}#let mark = if variant == \"markscheme\" {{ 2 }} else {{ 0 }}\n\
         #for q in bank.map(q => (t: q.t, hidden: q.hidden, fmt: x => x * mark)) {{ \
         if variant == \"markscheme\" or not q.hidden [= #q.t\n\n] }}\n"
    )));
}

#[test]
fn fourth_review_cases() {
    // `fold` calls are iterations: leaving items out inside the step
    // pairs by item.
    pairs_by_text(&grouped(&format!(
        "{BANK}#bank.fold((), (acc, q) => if variant == \"markscheme\" or not q.hidden \
         {{ acc + ([= #q.t\n\n],) }} else {{ acc }}).join()\n"
    )));
    // An item that is content which a variant changes is the same item.
    let world = grouped(
        "#let qs = ([Q1 #if variant == \"markscheme\" [*Ans* 4]], [Q2])\n\
         #for q in qs [= #q\n\n]\n",
    );
    assert!(loop_errors(&world, "exam").is_empty());
    assert!(loop_errors(&world, "markscheme").is_empty());
}

#[test]
fn every_build_of_a_group_reports_the_same_error() {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [variants.a]\ntargets = [\"pdf\"]\n\n[variants.b]\ntargets = [\"pdf\"]\n\n\
                    [variants.c]\ntargets = [\"pdf\"]\n\n\
                    [numbering-groups.paper]\nvariants = [\"a\", \"b\", \"c\"]\n\
                    shared-counters = [\"heading\"]\n";
    let mut world = World::new(manifest).unwrap();
    world.set_source("styles/main.fsty", STYLE).unwrap();
    world
        .set_source(
            "main.fol",
            &format!(
                "{BANK}#for q in bank.filter(q => variant != \"a\" or not q.hidden) \
                 [= #q.t\n\n]\n"
            ),
        )
        .unwrap();
    let (a, b, c) = (
        loop_errors(&world, "a"),
        loop_errors(&world, "b"),
        loop_errors(&world, "c"),
    );
    assert_eq!(a.len(), 1, "{a:?}");
    assert!(a[0].contains("in `a`, `b` and `c`"), "{a:?}");
    assert_eq!(a, b);
    assert_eq!(a, c);
}

/// Content kept in a variable and inserted into two blocks, in two
/// sections, has the same span and origin in both: its instances are told
/// apart by their number in document order. The model locates each block
/// on its own and takes the result over only where none of its instances
/// was counted before, so the second block is numbered in place; after an
/// edit elsewhere, the tree is the one a fresh world makes (#647).
#[test]
fn content_inserted_into_two_blocks_keeps_distinct_locations() {
    let text = "#let c = [a *bold* word]\n\n= One\n\nFirst #c here.\n\n\
                = Two\n\nSecond #c there.\n\nThird says little.\n";
    let mut world = world(text);
    let doc = document(&world);
    let all = elements(&doc);
    let strongs: Vec<_> = all.iter().filter(|(n, ..)| n == "strong").collect();
    assert_eq!(strongs.len(), 2);
    assert_ne!(strongs[0].2, strongs[1].2);
    let mut locations: Vec<Location> = all.iter().map(|(.., l)| *l).collect();
    locations.sort_by_key(|l| format!("{l:?}"));
    locations.dedup();
    assert_eq!(locations.len(), all.len(), "{all:?}");

    // The edited paragraph's spans are numbered otherwise by a reparse
    // than by a fresh parse; the instance numbers are the same.
    let at = text.find("says").unwrap();
    world.edit_source("main.fol", at..at + 4, "said").unwrap();
    let instances = |doc: &Document| -> Vec<(String, String, u64)> {
        elements(doc)
            .into_iter()
            .map(|(name, text, location)| (name, text, location.instance))
            .collect()
    };
    let fresh = document(&self::world(&text.replacen("says", "said", 1)));
    assert_eq!(instances(&document(&world)), instances(&fresh));
}
