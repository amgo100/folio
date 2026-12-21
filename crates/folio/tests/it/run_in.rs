//! Run-in headings (`display: run-in`, SPEC §7.2, D-1643-1): an element's
//! text at the start of the paragraph after it, still a heading of its own
//! for tags, bookmarks, outlines and running marks.

use folio::{
    Abs, BuildKey, Diagnostic, Fragment, FragmentItem, Page, Point, Severity, Target, World,
};

/// A5 with 15mm margins.
const PAGE: &str = "page { page-size: A5; margin-top: 15mm; margin-bottom: 15mm; \
                    margin-inner: 15mm; margin-outer: 15mm; }\n\
                    doc { font: \"Source Serif 4\"; font-size: 10pt; }\n";

const RUN_IN: &str = "heading { display: run-in; font-size: 1em; }\n";

const DECLS: &str = "#element idea() {\n  kind: block\n  body: inline\n}\n\n";

fn world(style: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source("styles/main.fsty", &format!("{PAGE}{style}"))
        .unwrap();
    world
        .set_source("main.fol", &format!("{DECLS}{text}"))
        .unwrap();
    world
}

fn pages(world: &World) -> Vec<Page> {
    let pages = folio::pages(world, Target::Pdf, None).unwrap().unwrap();
    pages.pages.iter().cloned().collect()
}

fn diagnostics(world: &World, target: Target) -> Vec<Diagnostic> {
    folio::compile(world, target, None)
        .unwrap()
        .diagnostics
        .to_vec()
}

/// The runs of a fragment: the baseline, the text, and the text of the
/// innermost box around it.
fn runs(fragment: &Fragment, at: Point, out: &mut Vec<(Abs, String, usize)>, boxes: &mut usize) {
    *boxes += 1;
    let own = *boxes;
    for (pos, item) in &fragment.items {
        let here = Point::new(at.x + pos.x, at.y + pos.y);
        match item {
            FragmentItem::Group(group) => runs(group, here, out, boxes),
            FragmentItem::Text(run) => out.push((here.y, run.text.to_string(), own)),
            _ => {}
        }
    }
}

/// The lines of a page: the texts of its runs, those of one box together,
/// boxes parted by `|`.
fn lines(page: &Page) -> Vec<String> {
    let mut found = Vec::new();
    runs(&page.fragment, Point::zero(), &mut found, &mut 0);
    let mut out: Vec<(Abs, usize, String)> = Vec::new();
    for (y, text, own) in found {
        match out.last_mut() {
            Some((line, last, all)) if (y.to_pt() - line.to_pt()).abs() < 0.01 => {
                if *last != own {
                    all.push('|');
                    *last = own;
                }
                all.push_str(&text);
            }
            _ => out.push((y, own, text)),
        }
    }
    out.into_iter().map(|(_, _, text)| text).collect()
}

/// The baseline of the line that holds `text`.
fn baseline(page: &Page, text: &str) -> f64 {
    let mut found = Vec::new();
    runs(&page.fragment, Point::zero(), &mut found, &mut 0);
    found
        .iter()
        .find(|(_, t, _)| t.contains(text))
        .unwrap_or_else(|| panic!("`{text}` is not on the page: {found:?}"))
        .0
        .to_pt()
}

#[test]
fn a_heading_starts_the_paragraph_after_it() {
    let world = world(RUN_IN, "== Inertia\n\nA body stays at rest.\n");
    assert_eq!(diagnostics(&world, Target::Pdf), []);
    assert_eq!(
        lines(&pages(&world)[0]),
        ["Inertia\u{2003}|A body stays at rest."]
    );
}

#[test]
fn the_separator_and_the_number_are_in_the_headings_style() {
    let world = world(
        "heading { display: run-in; run-in-separator: \". \"; numbering: \"1.\"; }",
        "= Inertia\n\nA body.\n",
    );
    assert_eq!(diagnostics(&world, Target::Pdf), []);
    let page = &pages(&world)[0];
    assert_eq!(lines(page), ["1.\u{a0}Inertia. |A body."]);
    let empty = self::world(
        "heading { display: run-in; run-in-separator: \"\"; }",
        "= “In”\n\nA body.\n",
    );
    assert_eq!(lines(&pages(&empty)[0]), ["“In”|A body."]);
}

#[test]
fn a_block_of_the_project_runs_in_and_so_do_two_in_a_row() {
    let world = world(
        "heading, idea { display: run-in; font-size: 1em; run-in-separator: \" \"; }",
        "= Head\n\n#idea[Idea]\n\nText.\n",
    );
    assert_eq!(diagnostics(&world, Target::Pdf), []);
    assert_eq!(lines(&pages(&world)[0]), ["Head |Idea |Text."]);
}

#[test]
fn an_element_with_a_template_runs_in_as_its_template_shows_it() {
    let world = world(
        "idea { display: run-in; }\nrender idea { body: \"[\" slot() \"]\"; }",
        "#idea[Idea]\n\nText.\n",
    );
    assert_eq!(diagnostics(&world, Target::Pdf), []);
    assert_eq!(lines(&pages(&world)[0]), ["[Idea]\u{2003}|Text."]);
}

#[test]
fn a_list_items_marker_comes_first() {
    let world = world("idea { display: run-in; }", "- #idea[Idea]\n\n  Text.\n");
    assert_eq!(diagnostics(&world, Target::Pdf), []);
    assert_eq!(lines(&pages(&world)[0]), ["•\u{a0}|Idea\u{2003}|Text."]);
}

#[test]
fn without_a_paragraph_after_it_the_element_is_a_block_with_a_warning() {
    for after in [
        "- a list\n",
        "$ x = 1 $\n",
        "== Another heading\n",
        "",
        "#figure(caption: [C])[x]\n",
    ] {
        let world = world(
            "heading[level=1] { display: run-in; }",
            &format!("= Alone\n\n{after}\nLast.\n"),
        );
        // An empty rest leaves the paragraph right after it.
        let warned: Vec<_> = diagnostics(&world, Target::Pdf)
            .into_iter()
            .filter(|d| d.message.contains("cannot run in"))
            .collect();
        let expected = usize::from(!after.is_empty());
        assert_eq!(warned.len(), expected, "{after:?}");
        assert!(warned.iter().all(|d| d.severity == Severity::Warning));
        let page = &pages(&world)[0];
        assert_eq!(lines(page)[0] == "Alone", !after.is_empty(), "{after:?}");
    }
}

#[test]
fn a_block_that_holds_blocks_does_not_run_in() {
    let world = world("list { display: run-in; }", "- One\n\n- Two\n\nText.\n");
    let messages = diagnostics(&world, Target::Pdf);
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(messages[0].message.contains("cannot run in"));
}

#[test]
fn the_space_before_the_heading_and_its_page_break_stand_above_the_paragraph() {
    let text = "First.\n\n== Head\n\nText.\n";
    let at = |style: &str| {
        let pages = pages(&world(style, text));
        baseline(&pages[0], "Head") - baseline(&pages[0], "First")
    };
    let base = "paragraph { space-before: 0pt; space-after: 0pt; }\n";
    let none = at(&format!(
        "{base}heading {{ display: run-in; font-size: 1em; space-before: 0pt; space-after: 40pt; }}"
    ));
    let some = at(&format!(
        "{base}heading {{ display: run-in; font-size: 1em; space-before: 20pt; space-after: 40pt; }}"
    ));
    assert!((some - none - 20.0).abs() < 0.01, "{some} {none}");

    let broken = pages(&world(
        "heading { display: run-in; break-before: page; }",
        text,
    ));
    assert_eq!(broken.len(), 2);
    assert_eq!(lines(&broken[1]), ["Head\u{2003}|Text."]);
}

#[test]
fn a_heading_that_breaks_over_two_lines_has_a_box_on_each() {
    let long = "A run-in heading that is long enough to break over the end of the line";
    let world = world(
        RUN_IN,
        &format!("== {long} it starts on\n\nThe paragraph goes on.\n"),
    );
    let lines = lines(&pages(&world)[0]);
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(!lines[0].contains('|'), "{lines:?}");
    assert!(lines[1].contains("\u{2003}|The paragraph"), "{lines:?}");
}

#[test]
fn the_running_mark_and_the_outline_hold_the_heading_alone() {
    let world = world(
        "heading { display: run-in; run-in-separator: \": \"; numbering: \"1.\"; }\n\
         page header { content: first-mark(heading) \" / \" first-mark(section); }",
        "#outline(heading)\n\n= Inertia\n\nA body stays at rest.\n",
    );
    assert_eq!(diagnostics(&world, Target::Pdf), []);
    let lines = lines(&pages(&world)[0]);
    assert!(
        lines.contains(&"1.\u{a0}Inertia / 1.\u{a0}Inertia".to_owned()),
        "{lines:?}"
    );
    assert!(lines.iter().any(|l| l.contains("Inertia, 1")), "{lines:?}");
}

#[test]
fn a_block_trailer_stands_at_the_end_of_the_paragraph_a_heading_starts() {
    let world = world(
        "idea { display: run-in; }\nbox { trailer: \"[3]\"; }",
        "#element box() {\n  kind: block\n  body: blocks\n}\n\n#box[\n  #idea[Idea]\n\n  Text.\n]\n",
    );
    assert_eq!(diagnostics(&world, Target::Pdf), []);
    assert_eq!(lines(&pages(&world)[0]), ["Idea\u{2003}|Text.\u{2003}[3]"]);
}

#[test]
fn notes_and_formulas_of_the_heading_are_in_its_node() {
    let world = world(
        RUN_IN,
        "== Rest, $v = 0$#footnote[In one frame.]\n\nA body#footnote[Any body.] with $a = 0$.\n",
    );
    assert_eq!(diagnostics(&world, Target::Pdf), []);
    let nodes = mirror(&world);
    let heading = nodes.find("heading").expect("a heading");
    assert!(heading.contains("Rest"), "{heading}");
    assert!(!heading.contains("A body"), "{heading}");
    assert!(heading.contains("In one frame."), "{heading}");
    assert!(heading.contains("v equals 0"), "{heading}");
    let paragraph = nodes
        .0
        .iter()
        .find(|(role, text)| role == "paragraph" && text.contains("A body"))
        .expect("the paragraph");
    assert!(!paragraph.1.contains("Rest"), "{paragraph:?}");
}

#[test]
fn a_variant_that_hides_the_heading_or_the_paragraph_leaks_nothing() {
    let text = "== Secret title\n\n#except-variant(\"exam\")[A long hidden paragraph of text.]\n\n\
                Shown text.\n\n#except-variant(\"exam\")[#idea[Hidden idea title]]\n\nMore text.\n";
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n[variants.exam]\ntargets = [\"pdf\", \"docx\", \"pptx\"]\n[variants.key]\ntargets = [\"pdf\"]\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source(
            "styles/main.fsty",
            &format!("{PAGE}heading, idea {{ display: run-in; font-size: 1em; }}"),
        )
        .unwrap();
    world
        .set_source("main.fol", &format!("{DECLS}{text}"))
        .unwrap();
    let exam = folio::Name::new("exam").unwrap();
    let pages = folio::pages(&world, Target::Pdf, Some(&exam))
        .unwrap()
        .unwrap();
    assert_eq!(
        lines(&pages.pages[0]),
        ["Secret title\u{2003}|Shown text.", "More text."]
    );
    for target in [Target::Pdf, Target::Docx, Target::Pptx] {
        let leaks = folio::check_leaks(&world, target, Some(&exam), None).unwrap();
        assert!(leaks.is_empty(), "{target:?}: {leaks:?}");
    }
}

/// The nodes of the first page's accessible mirror, by role, with all their
/// text.
struct Nodes(Vec<(String, String)>);

impl Nodes {
    fn find(&self, role: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(r, _)| r == role)
            .map(|(_, text)| text.as_str())
    }
}

fn mirror(world: &World) -> Nodes {
    let key = BuildKey {
        target: Target::Pdf,
        variant: None,
        version: None,
    };
    let nodes = folio::mirror::page_mirror(world, &key, 0).unwrap().unwrap();
    fn walk(nodes: &[folio::mirror::MirrorNode], out: &mut Vec<(String, String)>) {
        for node in nodes {
            out.push((node.role.name().to_owned(), format!("{node:?}")));
            walk(&node.children, out);
        }
    }
    let mut out = Vec::new();
    walk(&nodes, &mut out);
    Nodes(out)
}
