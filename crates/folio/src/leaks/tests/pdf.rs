//! The check of PDF builds.

use std::ops::Range;

use ecow::EcoString;
use folio_component::{FragmentItem, Name, SourceRef, Target};
use folio_core::db::Build;
use folio_core::fonts::fonts;
use folio_core::layout::pages;
use folio_core::pipeline::selected_root;
use folio_pdf::{Extracted, Provenance, Role, Tag};
use folio_syntax::{DiagSpan, Span};

use crate::World;
use crate::leaks::found::Found;
use crate::leaks::hidden::{Hidden, Passage};
use crate::leaks::pdf::search_pdf;
use crate::leaks::provenance::{Follow, provenance, shows};
use crate::leaks::search::{normalise, search, six_words, words};
use crate::leaks::{LEAK, LEAK_TEXT, LEAK_UNSEARCHED, leaks};
use crate::pipeline::{FontTable, emit, pdf_input};

use super::{
    ANSWER, MANIFEST, by_provenance, codes, exam, figure, find, leaks_of, named, passages, world,
};

#[test]
fn a_build_that_hides_its_answer_does_not_leak() {
    exam(|db, build, hidden, _, input| {
        assert_eq!(leaks_of(db, build, hidden, &input), vec![]);
        assert!(leaks(db, build).is_empty());
    });
}

#[test]
fn a_hidden_answer_in_alt_text_is_caught() {
    exam(|db, build, hidden, answer, mut input| {
        // The formula's alternate description is the answer.
        let tag = find(&mut input.structure, Role::Formula).unwrap();
        tag.text = Some(ANSWER.into());
        let found = leaks_of(db, build, hidden, &input);
        assert_eq!(codes(&found), [LEAK_TEXT], "{found:?}");
        // A node of the hidden answer, with an alternate description.
        let mut tag = Tag::new(Role::Figure, answer);
        tag.text = Some(ANSWER.into());
        input.structure.children.push(tag);
        let found = by_provenance(db, build, hidden, &input);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].contains("an alternate description"), "{found:?}");
    });
}

#[test]
fn a_hidden_answer_in_a_bookmark_is_caught() {
    exam(|db, build, hidden, answer, mut input| {
        // The heading's bookmark shows the answer.
        let tag = find(&mut input.structure, Role::Heading).unwrap();
        tag.text = Some(ANSWER.into());
        let found = leaks_of(db, build, hidden, &input);
        assert_eq!(codes(&found), [LEAK_TEXT], "{found:?}");
        // The heading names the hidden answer as its source.
        let tag = find(&mut input.structure, Role::Heading).unwrap();
        tag.source = answer.source;
        tag.instance = answer.instance;
        let found = by_provenance(db, build, hidden, &input);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].contains("a bookmark"), "{found:?}");
    });
}

#[test]
fn a_destination_at_an_answer_shown_as_answer_space_is_caught() {
    // #606, D-606-1: the label of an element whose content the variant
    // replaces reaches no output.
    let mut world = World::new(MANIFEST).unwrap();
    world
        .set_source(
            "paper.fsty",
            "figure.answer { display: space; }\n\
             @variant markscheme { figure.answer { display: block; } }\n",
        )
        .unwrap();
    world
        .set_source(
            "main.fol",
            &format!("A ball is dropped.\n\n#figure(class: \"answer\")[{ANSWER}.] <ans>\n"),
        )
        .unwrap();
    let db = world.db();
    let build = Build::new(
        db,
        world.project(),
        Target::Pdf,
        Some(Name::new("exam").unwrap()),
    );
    let hidden = Hidden::of(db, build).unwrap();
    let answer = figure(selected_root(db, build).unwrap()).unwrap();
    assert!(hidden.replaced.contains(&answer));
    let input = pdf_input(db, build).clone().unwrap();
    let pages = pages(db, build).as_ref().unwrap();
    let fonts = FontTable(fonts(db, build.project(db)));
    let check = |navigation: &folio_pdf::Navigation| {
        let mut document = input.document(pages, &fonts);
        document.navigation = navigation;
        let mut found = Found::new(Some("exam"));
        provenance(&hidden, &document, &mut found);
        found
            .diagnostics
            .iter()
            .map(|d| d.message.clone())
            .collect::<Vec<_>>()
    };
    // The build itself writes none.
    assert_eq!(
        check(input.document(pages, &fonts).navigation),
        Vec::<EcoString>::new()
    );
    let navigation = folio_pdf::Navigation {
        destinations: vec![folio_pdf::Destination {
            name: "ans".into(),
            location: answer,
        }],
        ..folio_pdf::Navigation::default()
    };
    let found = check(&navigation);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].contains("the name of a named destination"),
        "{found:?}"
    );
    // Nor may a link name it.
    let navigation = folio_pdf::Navigation {
        links: vec![folio_pdf::Link {
            source: SourceRef::DETACHED,
            target: Some(folio_pdf::LinkTarget::Destination("ans".into())),
            text: "Figure 1".into(),
            instances: Vec::new(),
        }],
        ..folio_pdf::Navigation::default()
    };
    let found = check(&navigation);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].contains("the destination of a link"), "{found:?}");
}

#[test]
fn a_hidden_answer_in_the_metadata_is_caught() {
    exam(|db, build, hidden, answer, mut input| {
        input.info.subject = Some(ANSWER.into());
        input.info.provenance.push(Provenance {
            source: answer.source,
            location: answer,
        });
        let found = leaks_of(db, build, hidden, &input);
        assert_eq!(codes(&found), [LEAK, LEAK_TEXT], "{found:?}");
        assert!(
            found.iter().any(|(m, _)| m.contains("metadata")),
            "{found:?}"
        );
        assert!(
            found.iter().any(|(m, _)| m.contains("nineteen point six")),
            "{found:?}"
        );
    });
}

#[test]
fn page_text_is_read_through_the_fonts() {
    let world = world();
    let db = world.db();
    let variant = Name::new("markscheme").unwrap();
    let build = Build::new(db, world.project(), Target::Pdf, Some(variant));
    let bytes = emit(db, build).as_ref().unwrap();
    let extracted = folio_pdf::extract_text(bytes).unwrap();
    let pages = normalise(&extracted.pages.concat());
    assert!(pages.contains(&normalise(ANSWER)), "{:?}", extracted.pages);
    // Whole words, with a space between lines.
    let page_words = words(&extracted.pages.concat());
    let answer: Vec<String> = six_words(&words(ANSWER)).collect();
    let grams: Vec<String> = six_words(&page_words).collect();
    assert!(answer.iter().all(|g| grams.contains(g)), "{page_words:?}");
    // The title is a string of the file: in the Info dictionary.
    assert!(extracted.strings.iter().any(|s| s == "Forces"));
    assert!(!pages.is_empty() && !leaks(db, build).iter().any(|d| d.is_error()));
}

#[test]
fn hidden_text_drawn_on_a_page_is_not_counted_as_shown() {
    // #570: the text of the pages counts as shown only where
    // provenance traces it to what the variant shows. The mark
    // scheme's page, which draws the hidden answer, in the exam.
    exam(|db, build, hidden, _, input| {
        let world_pages = pages(db, build).as_ref().unwrap();
        let markscheme = Build::new(
            db,
            build.project(db),
            Target::Pdf,
            Some(Name::new("markscheme").unwrap()),
        );
        let theirs = pages(db, markscheme).as_ref().unwrap();
        let fonts = FontTable(fonts(db, build.project(db)));
        let mut document = input.document(world_pages, &fonts);
        document.pages[0] = &theirs.pages[0].fragment;
        let mut found = Found::new(Some("exam"));
        provenance(hidden, &document, &mut found);
        assert!(!normalise(&found.drawn).contains("nineteenpointsix"));
        let written = folio_pdf::write(&document).unwrap();
        let extracted = folio_pdf::extract_text(&written.bytes).unwrap();
        search(hidden, &extracted, &[], &mut found);
        let codes: Vec<_> = found
            .diagnostics
            .iter()
            .filter_map(|d| d.code.as_deref())
            .collect();
        assert!(
            codes.contains(&LEAK) && codes.contains(&LEAK_TEXT),
            "{codes:?}"
        );
    });
}

#[test]
fn a_glyph_shows_only_the_bytes_of_its_node() {
    let (text, element, other) = (SourceRef(7), SourceRef(8), SourceRef(9));
    let mut hidden = Hidden::default();
    hidden.shown_texts.insert(
        text,
        ["Find the time.".into(), "Straße".into()]
            .into_iter()
            .collect(),
    );
    hidden.shown_sources.extend([text, element]);
    let glyph = |source: SourceRef, range: Range<u32>| folio_component::Glyph {
        id: 0,
        x_advance: folio_component::Em::new(0.0),
        x_offset: folio_component::Em::new(0.0),
        y_offset: folio_component::Em::new(0.0),
        range: 0..1,
        source: (source, range),
    };
    // Each glyph on its own: the first of an instance.
    let shows = |source, range, drawn: &str| {
        shows(
            &hidden,
            &mut Follow::default(),
            &glyph(source, range),
            drawn,
        )
        .map(|t| t.to_string())
    };
    // A ligature, the same letters in capitals, and a capital that is
    // two letters.
    assert_eq!(shows(text, 0..2, "fi").as_deref(), Some("fi"));
    assert_eq!(shows(text, 0..4, "FIND").as_deref(), Some("FIND"));
    assert_eq!(shows(text, 4..7, "SSE").as_deref(), Some("SSE"));
    // Another text than the node's, as a loop's hidden iteration.
    assert_eq!(shows(text, 0..4, "safe"), None);
    // A ligature into the next node keeps only this node's part.
    assert_eq!(shows(text, 3..4, "dx").as_deref(), Some("d"));
    // A hyphen a break inserts.
    assert_eq!(shows(text, 4..4, "-").as_deref(), Some(""));
    assert_eq!(shows(text, 4..5, " ").as_deref(), Some(" "));
    // Generated text of a shown element, and none of a node the
    // variant does not show or of no node.
    assert_eq!(
        shows(element, 0..0, "Question 1").as_deref(),
        Some("Question 1")
    );
    assert_eq!(shows(other, 0..0, "Question 1"), None);
    assert_eq!(shows(SourceRef::DETACHED, 0..0, "Question 1"), None);
    assert_eq!(
        shows(SourceRef::DETACHED, 0..0, "\u{a0}").as_deref(),
        Some(" ")
    );
}

#[test]
fn an_instances_glyphs_follow_one_text() {
    // A loop shows "cat" and "dog" from one node; "cog", made of their
    // letters at the same places, is not shown.
    let node = SourceRef(7);
    let mut hidden = Hidden::default();
    hidden
        .shown_texts
        .insert(node, vec!["cat".into(), "dog".into()]);
    hidden.shown_sources.insert(node);
    let glyph = |at: u32| folio_component::Glyph {
        id: 0,
        x_advance: folio_component::Em::new(0.0),
        x_offset: folio_component::Em::new(0.0),
        y_offset: folio_component::Em::new(0.0),
        range: 0..1,
        source: (node, at..at + 1),
    };
    let mut follow = Follow::default();
    let mut drawn = |text: &str| -> Vec<Option<EcoString>> {
        text.char_indices()
            .map(|(i, c)| shows(&hidden, &mut follow, &glyph(i as u32), &c.to_string()))
            .collect()
    };
    assert!(drawn("cat").iter().all(Option::is_some));
    assert!(drawn("dog").iter().all(Option::is_some));
    let cog = drawn("cog");
    assert!(cog[0].is_some() && cog[1].is_none(), "{cog:?}");
}

#[test]
fn a_text_shown_only_in_another_iteration_is_a_passage() {
    // The exam shows the loop's first text from the node, and leaves
    // out the second, which is searched for.
    let found = passages(
        "",
        "#for a in (\"public words\", \"the secret worked answer to part b\") {\n  \
         if variant == \"markscheme\" or a == \"public words\" [#a ]\n}\n",
    );
    assert!(
        found.iter().any(|p| p.contains("secret worked answer")),
        "{found:?}"
    );
    assert!(!found.iter().any(|p| p.contains("public")), "{found:?}");
}

#[test]
fn an_aggregate_is_not_counted_as_shown() {
    // Its value comes from the numbering group's common tree, which
    // other variants' content is in.
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("paper.fsty", "").unwrap();
    world
        .set_source(
            "main.fol",
            "Total: #exam.total-marks().\n\n#question(marks: 2)[Why?\n  \
             #answer(lines: 2)[Because.]]\n",
        )
        .unwrap();
    let db = world.db();
    let exam = Build::new(
        db,
        world.project(),
        Target::Pdf,
        Some(Name::new("exam").unwrap()),
    );
    let hidden = Hidden::of(db, exam).unwrap();
    let total = named(selected_root(db, exam).unwrap(), "total-marks").unwrap();
    assert!(hidden.common.contains(&total.source));
    let glyph = folio_component::Glyph {
        id: 0,
        x_advance: folio_component::Em::new(0.0),
        x_offset: folio_component::Em::new(0.0),
        y_offset: folio_component::Em::new(0.0),
        range: 0..1,
        source: (total.source, 0..1),
    };
    assert_eq!(shows(&hidden, &mut Follow::default(), &glyph, "2"), None);
    assert!(leaks(db, exam).is_empty(), "{:?}", leaks(db, exam));
}

#[test]
fn a_box_of_hidden_content_is_caught() {
    exam(|db, build, hidden, answer, _| {
        let pages = pages(db, build).as_ref().unwrap();
        let mut page = pages.pages[0].fragment.clone();
        page.push_fragment(
            folio_component::Point::zero(),
            folio_component::Fragment::new(folio_component::Size::zero()).with_location(answer),
        );
        let input = pdf_input(db, build).as_ref().unwrap();
        let fonts = FontTable(fonts(db, build.project(db)));
        let mut document = input.document(pages, &fonts);
        document.pages[0] = &page;
        let mut found = Found::new(Some("exam"));
        provenance(hidden, &document, &mut found);
        assert_eq!(found.diagnostics.len(), 1);
        assert!(found.diagnostics[0].message.contains("a box on a page"));
        assert_eq!(found.diagnostics[0].code.as_deref(), Some(LEAK));
    });
}

#[test]
fn a_formula_whose_element_is_a_space_is_caught() {
    // #564: the exam keeps the formula's element as answer space, so
    // the instance is shown, but its formula is not.
    // Native math, and LaTeX math, whose nodes name its body.
    let mut last = None;
    for formula in ["$ a = 42 $", "$:tex a = 42 $"] {
        let mut world = World::new(MANIFEST).unwrap();
        world
            .set_source(
                "paper.fsty",
                "math { display: space; }\n\
                 @variant markscheme { math { display: auto; } }\n",
            )
            .unwrap();
        world
            .set_source("main.fol", &format!("Before.\n\n{formula}\n\nAfter.\n"))
            .unwrap();
        let db = world.db();
        let exam = Build::new(
            db,
            world.project(),
            Target::Pdf,
            Some(Name::new("exam").unwrap()),
        );
        let markscheme = Build::new(
            db,
            world.project(),
            Target::Pdf,
            Some(Name::new("markscheme").unwrap()),
        );
        let hidden = Hidden::of(db, exam).unwrap();
        let math = named(selected_root(db, exam).unwrap(), "math").unwrap();
        assert!(!hidden.locations.contains(&math));
        assert!(hidden.emptied.contains(&math));
        // What the exam writes names nothing hidden.
        let input = pdf_input(db, exam).clone().unwrap();
        assert_eq!(
            by_provenance(db, exam, &hidden, &input),
            Vec::<EcoString>::new()
        );
        // The mark scheme's page, which draws the formula, in the exam.
        let fonts = FontTable(fonts(db, world.project()));
        let theirs = pages(db, markscheme).as_ref().unwrap();
        let ours = pages(db, exam).as_ref().unwrap();
        let mut document = input.document(ours, &fonts);
        document.pages[0] = &theirs.pages[0].fragment;
        let mut found = Found::new(Some("exam"));
        provenance(&hidden, &document, &mut found);
        let messages: Vec<&str> = found
            .diagnostics
            .iter()
            .map(|d| d.message.as_str())
            .collect();
        assert_eq!(messages.len(), 1, "{messages:?}");
        assert!(messages[0].contains("the text of a page"), "{messages:?}");
        // Its alternate description.
        let mut input = input;
        let mut tag = Tag::new(Role::Formula, math);
        tag.text = Some("a equals 42".into());
        input.structure.children.push(tag);
        let found = by_provenance(db, exam, &hidden, &input);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].contains("an alternate description"), "{found:?}");
        last = Some(world);
    }
    // A placeholder's text, which comes from no node, is no leak.
    let mut world = last.unwrap();
    world
        .set_source(
            "paper.fsty",
            "math { display: placeholder(\"[formula]\"); }\n\
             @variant markscheme { math { display: auto; } }\n",
        )
        .unwrap();
    let db = world.db();
    let exam = Build::new(
        db,
        world.project(),
        Target::Pdf,
        Some(Name::new("exam").unwrap()),
    );
    assert!(leaks(db, exam).is_empty(), "{:?}", leaks(db, exam));
}

/// A fragment with its glyph runs left out, at every depth.
fn without_text(fragment: &folio_component::Fragment) -> folio_component::Fragment {
    let mut out = fragment.clone();
    out.items = fragment
        .items
        .iter()
        .filter(|(_, item)| !matches!(item, FragmentItem::Text(_)))
        .map(|(at, item)| match item {
            FragmentItem::Group(inner) => (*at, FragmentItem::Group(without_text(inner))),
            other => (*at, other.clone()),
        })
        .collect();
    out
}

#[test]
fn a_formula_rule_in_a_space_is_caught() {
    // A fraction's bar, drawn where answer space stands, without its
    // glyphs.
    let mut world = World::new(MANIFEST).unwrap();
    world
        .set_source(
            "paper.fsty",
            "math { display: space; }\n\
             @variant markscheme { math { display: auto; } }\n",
        )
        .unwrap();
    world
        .set_source("main.fol", "Before.\n\n$ a = 1/2 $\n\nAfter.\n")
        .unwrap();
    let db = world.db();
    let build = |name: &str| {
        Build::new(
            db,
            world.project(),
            Target::Pdf,
            Some(Name::new(name).unwrap()),
        )
    };
    let (exam, markscheme) = (build("exam"), build("markscheme"));
    let hidden = Hidden::of(db, exam).unwrap();
    let input = pdf_input(db, exam).clone().unwrap();
    let fonts = FontTable(fonts(db, world.project()));
    let theirs = without_text(&pages(db, markscheme).as_ref().unwrap().pages[0].fragment);
    let mut document = input.document(pages(db, exam).as_ref().unwrap(), &fonts);
    document.pages[0] = &theirs;
    let mut found = Found::new(Some("exam"));
    provenance(&hidden, &document, &mut found);
    let messages: Vec<&str> = found
        .diagnostics
        .iter()
        .map(|d| d.message.as_str())
        .collect();
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(messages[0].contains("a shape on a page"), "{messages:?}");
}

#[test]
fn placeholder_code_and_links_are_no_leak() {
    let mut world = World::new(MANIFEST).unwrap();
    world
        .set_source(
            "paper.fsty",
            "raw, link { display: placeholder(\"[left out]\"); }\n\
             @variant markscheme { raw, link { display: auto; } }\n",
        )
        .unwrap();
    world
        .set_source(
            "main.fol",
            "Before https://example.org today.\n\n\
             ```\nlet x = 42;\n```\n\nAfter.\n",
        )
        .unwrap();
    let db = world.db();
    let exam = Build::new(
        db,
        world.project(),
        Target::Pdf,
        Some(Name::new("exam").unwrap()),
    );
    let hidden = Hidden::of(db, exam).unwrap();
    let root = selected_root(db, exam).unwrap();
    for name in ["raw", "link"] {
        let at = named(root, name).unwrap_or_else(|| panic!("no {name}"));
        assert!(hidden.emptied.contains(&at), "{name}");
    }
    assert!(leaks(db, exam).is_empty(), "{:?}", leaks(db, exam));
}

#[test]
fn a_script_number_a_placeholder_replaces_is_emptied() {
    // Select leaves out the number's `value` with its body (#655), so the
    // check knows the instance as emptied. Were Select to keep the
    // value, the selected tree would keep it too, and it would not be.
    let mut world = World::new(MANIFEST).unwrap();
    world
        .set_source(
            "paper.fsty",
            "script-number { display: placeholder(\"[n]\"); }\n\
             @variant markscheme { script-number { display: auto; } }\n",
        )
        .unwrap();
    world
        .set_source("main.fol", "The answer is #(7319) units.\n")
        .unwrap();
    let db = world.db();
    let exam = Build::new(
        db,
        world.project(),
        Target::Pdf,
        Some(Name::new("exam").unwrap()),
    );
    let hidden = Hidden::of(db, exam).unwrap();
    let number = named(selected_root(db, exam).unwrap(), "script-number").unwrap();
    assert!(hidden.emptied.contains(&number));
    assert!(leaks(db, exam).is_empty(), "{:?}", leaks(db, exam));
}

#[test]
fn an_image_whose_file_a_placeholder_left_out_is_emptied() {
    // Without an `alt`, Select leaves out only its file. (An image is
    // inline, so a space leaves it out whole.)
    let mut world = World::new(MANIFEST).unwrap();
    world
        .set_source(
            "paper.fsty",
            "image { display: placeholder(\"[image]\"); }\n\
             @variant markscheme { image { display: auto; } }\n",
        )
        .unwrap();
    world
        .set_file(
            "wave.svg",
            b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"20\" height=\"10\">\
              <rect width=\"20\" height=\"10\"/></svg>"
                .to_vec(),
        )
        .unwrap();
    world
        .set_source(
            "main.fol",
            "Before.\n\n#figure[#image(\"wave.svg\")]\n\nAfter.\n",
        )
        .unwrap();
    let db = world.db();
    let exam = Build::new(
        db,
        world.project(),
        Target::Pdf,
        Some(Name::new("exam").unwrap()),
    );
    let hidden = Hidden::of(db, exam).unwrap();
    let image = named(selected_root(db, exam).unwrap(), "image").unwrap();
    assert!(hidden.emptied.contains(&image));
    assert!(leaks(db, exam).is_empty(), "{:?}", leaks(db, exam));
}

/// #1841: a PDF that could not be read back, or not to the end of
/// every page, fails the check, and what was read is still searched.
#[test]
fn a_pdf_not_read_whole_fails_the_check() {
    let answer = "one two three four five six seven";
    let hidden = Hidden {
        passages: vec![Passage {
            at: Span::detached(),
            text: answer.into(),
            marks: Vec::new(),
        }],
        ..Hidden::default()
    };
    let check = |extracted: Option<Extracted>| -> Vec<(bool, String, String)> {
        let mut found = Found::new(Some("exam"));
        let whole = DiagSpan::from(Span::detached());
        search_pdf(&hidden, extracted.as_ref(), &[], whole, &mut found);
        found
            .diagnostics
            .iter()
            .map(|d| {
                (
                    d.is_error(),
                    d.code.as_deref().unwrap_or_default().to_owned(),
                    d.message.to_string(),
                )
            })
            .collect()
    };
    let read = |text: &str, unread: Vec<usize>| {
        Some(Extracted {
            pages: vec!["a".into(), text.into(), "b".into()],
            unread,
            ..Extracted::default()
        })
    };
    assert_eq!(check(read("nothing", Vec::new())), []);
    let one = check(read("nothing", vec![2]));
    assert_eq!(one.len(), 1, "{one:?}");
    assert!(one[0].0 && one[0].1 == LEAK_UNSEARCHED, "{one:?}");
    assert!(one[0].2.contains("page 3 of the file draws"), "{one:?}");
    let both = check(read(answer, vec![0, 2]));
    assert_eq!(both.len(), 2, "{both:?}");
    assert_eq!(both[0].1, LEAK_TEXT);
    assert!(
        both[1].2.contains("pages 1, 3 of the file draw "),
        "{both:?}"
    );
    let none = check(None);
    assert_eq!(none.len(), 1, "{none:?}");
    assert!(none[0].0 && none[0].1 == LEAK_UNSEARCHED, "{none:?}");
}
