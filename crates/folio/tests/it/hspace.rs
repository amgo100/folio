//! Horizontal space in content (SPEC §4.2, #1345): `#h(18pt)` is as wide
//! as it says, a line breaks at it and drops it as it does a space, and
//! `breakable: false` keeps it.

use folio::typing::{Slow, Typist};
use folio::{Fragment, FragmentItem, Target, World};

const MANIFEST: &str = r#"
[project]
entry = "main.fol"
edition = "2027"
compiler = "0.0.0"
lang = "en"
styles = ["main.fsty"]

[variants.main]
targets = ["pdf", "docx", "pptx"]

[variants.other]
targets = ["pdf"]
"#;

const PAGE: &str = "page { page-size: (300pt, 400pt); margin-inner: 50pt; margin-outer: 50pt; }\n\
                    doc { font: \"Source Serif 4\"; font-size: 10pt; justify: false; }\n";

fn world(main: &str, sheet: &str) -> World {
    let mut world = World::builder().build(MANIFEST, None).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world
        .set_source("main.fsty", &format!("{PAGE}{sheet}"))
        .unwrap();
    world.set_source("main.fol", main).unwrap();
    world
}

/// A character set on a page: what it is, its left and right edges and its
/// baseline, in points from the page's top left corner.
#[derive(Debug, Clone, Copy)]
struct Char {
    c: char,
    left: f64,
    right: f64,
    y: f64,
}

/// The characters of the first page, in the order they are drawn.
fn chars(world: &World) -> Vec<Char> {
    let name = folio_component::Name::new("main").unwrap();
    let compiled = folio::compile(world, Target::Pdf, Some(&name)).unwrap();
    assert!(
        compiled.diagnostics.is_empty(),
        "{:#?}",
        compiled.diagnostics
    );
    set(world)
}

/// As [`chars`], whatever the build reports.
fn set(world: &World) -> Vec<Char> {
    fn walk(fragment: &Fragment, x: f64, y: f64, out: &mut Vec<Char>) {
        for (pos, item) in &fragment.items {
            let (x, y) = (x + pos.x.to_pt(), y + pos.y.to_pt());
            match item {
                FragmentItem::Group(group) => walk(group, x, y, out),
                FragmentItem::Text(run) => {
                    let mut pen = x;
                    for glyph in &run.glyphs {
                        let right = pen + glyph.x_advance.at(run.size).to_pt();
                        let shown = &run.text[glyph.range.start as usize..];
                        if let Some(c) = shown.chars().next() {
                            out.push(Char {
                                c,
                                left: pen,
                                right,
                                y,
                            });
                        }
                        pen = right;
                    }
                }
                _ => {}
            }
        }
    }
    let name = folio_component::Name::new("main").unwrap();
    let pages = folio::pages(world, Target::Pdf, Some(&name))
        .unwrap()
        .unwrap();
    let mut out = Vec::new();
    walk(&pages.pages[0].fragment, 0.0, 0.0, &mut out);
    out
}

/// The character `c`, set once.
fn at(chars: &[Char], c: char) -> Char {
    let mut found = chars.iter().filter(|x| x.c == c);
    let first = *found.next().unwrap_or_else(|| panic!("no {c}: {chars:?}"));
    assert!(found.next().is_none(), "{c} twice");
    first
}

/// How far apart `a` and `b` stand.
fn between(world: &World, a: char, b: char) -> f64 {
    let chars = chars(world);
    at(&chars, b).left - at(&chars, a).right
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-3
}

fn messages(world: &World) -> Vec<String> {
    let name = folio_component::Name::new("main").unwrap();
    let compiled = folio::compile(world, Target::Pdf, Some(&name)).unwrap();
    let messages = compiled.diagnostics.iter();
    messages.map(|d| d.message.to_string()).collect()
}

#[test]
fn a_space_is_as_wide_as_it_says_whatever_is_typed_around_it() {
    for source in [
        "A#h(18pt)B",
        "A #h(18pt) B",
        "A\n#h(18pt)\nB",
        "*A* #h(18pt) _B_",
        "A #h(10pt) #h(8pt) B",
        "A #h(10pt)#h(8pt) B",
        "A #h(18pt, breakable: false) B",
    ] {
        let gap = between(&world(source, ""), 'A', 'B');
        assert!(close(gap, 18.0), "{source}: {gap}");
    }
    // Letter spacing does not widen it: the 2pt are those after the A.
    let gap = between(&world("A #h(18pt) B", "doc { tracking: 2pt; }"), 'A', 'B');
    assert!(close(gap, 18.0), "{gap}");
}

#[test]
fn a_space_can_be_measured_by_its_text() {
    let sheet = "strong { font-size: 20pt; }";
    for (source, width) in [
        ("A#h(2em)B", 20.0),
        ("A#h(2rem)B", 20.0),
        ("A#h(1em + 3pt)B", 13.0),
        ("*A#h(1em)B*", 20.0),
        ("*A#h(1rem)B*", 10.0),
        ("A#h(0pt)B", 0.0),
    ] {
        let gap = between(&world(source, sheet), 'A', 'B');
        assert!(close(gap, width), "{source}: {gap}");
    }
}

#[test]
fn a_justified_line_does_not_stretch_it() {
    let text =
        "Aa bb cc dd ee ff gg #h(30pt) Bhh ii jj kk ll mm nn oo pp qq rr ss tt uu vv ww xx yy";
    let world = world(text, "doc { justify: true; hyphenate: false; }");
    let chars = chars(&world);
    let line: Vec<Char> = {
        let y = at(&chars, 'A').y;
        chars.iter().copied().filter(|c| close(c.y, y)).collect()
    };
    // The line is stretched to the margin.
    assert!(close(line.last().unwrap().right, 250.0), "{line:?}");
    let b = at(&line, 'B');
    let g = line.iter().rfind(|c| c.c == 'g').unwrap();
    assert!(close(b.left - g.right, 30.0), "{line:?}");
}

#[test]
fn a_line_breaks_at_it_and_drops_it() {
    // The words before it leave less room than it takes.
    let words = "aaaaaaaa bbbbbbbb cccccccc dddddddd";
    let broken = chars(&world(&format!("{words} #h(60pt) Next"), ""));
    let n = at(&broken, 'N');
    assert!(close(n.left, 50.0), "{n:?}");
    assert!(n.y > broken[0].y);
    // It takes no width at the end of a line, so centred text does not
    // move with it.
    let centred = "doc { align: center; }";
    let with = chars(&world("One#h(40pt) \\ Two#h(40pt)", centred));
    let without = chars(&world("One \\ Two", centred));
    assert!(close(at(&with, 'O').left, at(&without, 'O').left));
    assert!(close(at(&with, 'T').left, at(&without, 'T').left));
}

#[test]
fn an_unbreakable_space_keeps_the_text_around_it_together() {
    let words = "aaaaaaaa bbbbbbbb cccccccc dddddddd";
    let source = format!("{words} Kept#h(20pt, breakable: false)Pair");
    let kept = chars(&world(&source, ""));
    let (k, p) = (at(&kept, 'K'), at(&kept, 'P'));
    assert!(close(k.y, p.y));
    assert!(k.y > kept[0].y);
    // Also after a dash, where a line may break before a no-break space.
    let source = format!("{words} Pre-#h(20pt, breakable: false)Kost");
    let kept = chars(&world(&source, ""));
    assert!(close(at(&kept, 'P').y, at(&kept, 'K').y));
    // One that may break does where the line needs it.
    let (a, b) = ("a".repeat(24), "b".repeat(24));
    let broken = chars(&world(&format!("K{a}#h(20pt)P{b}"), ""));
    assert!(at(&broken, 'K').y < at(&broken, 'P').y);
}

#[test]
fn a_space_that_starts_a_line_stays() {
    let start = chars(&world("#h(18pt) Start", ""));
    assert!(close(at(&start, 'S').left, 68.0), "{start:?}");
    let after = chars(&world("One \\ #h(18pt) Two", ""));
    assert!(close(at(&after, 'T').left, 68.0), "{after:?}");
}

#[test]
fn a_space_that_starts_a_list_item_stays_beside_its_marker() {
    // The word fits the line on its own, not beside the marker and gap.
    let wide = "M".repeat(18);
    let item = set(&world(
        &format!("- #h(18pt) {wide}x"),
        "page { page-size: (270pt, 400pt); }",
    ));
    let bullet = item[0];
    let x = at(&item, 'x');
    assert!(close(bullet.y, x.y), "{item:?}");
    // Two in a row start a line as one of their widths together does.
    let wide = "M".repeat(18);
    let two = set(&world(&format!("#h(40pt) #h(40pt) {wide}x"), ""));
    assert!(close(two[0].y, at(&two, 'x').y), "{two:?}");
}

#[test]
fn a_space_after_a_run_in_heading_keeps_its_separator() {
    let sheet = "heading { display: run-in; font-size: 1em; run-in-separator: \". \"; }";
    let name = folio_component::Name::new("main").unwrap();
    for call in ["#h(18pt)", "#h(18pt, breakable: false)"] {
        let world = world(&format!("= Inertia\n\n{call} Text"), sheet);
        let chars = chars(&world);
        let dot = at(&chars, '.');
        // The separator's own space, then the gap.
        let gap = at(&chars, 'T').left - dot.right;
        assert!(gap > 19.0 && gap < 22.0, "{call}: {gap}");
        let compiled = folio::compile(&world, Target::Docx, Some(&name)).unwrap();
        assert!(compiled.output.is_some(), "{:#?}", compiled.diagnostics);
    }
}

#[test]
fn a_pause_and_a_box_before_it_keep_their_places() {
    let sheet = "strong { background: #dde6ff; }";
    for source in [
        "*A* #h(18pt, breakable: false) B",
        "*A *#h(18pt, breakable: false) B",
        "*A#h(18pt, breakable: false)*B",
        "A *#h(18pt, breakable: false)B*",
        "A *#h(18pt)B*",
    ] {
        let gap = between(&world(source, sheet), 'A', 'B');
        assert!(close(gap, 18.0), "{source}: {gap}");
    }
    let world = world(
        "#slide[A #pause#h(18pt, breakable: false) B]",
        "slide-master \"Base\" { slide-size: 300pt 200pt; }",
    );
    let name = folio_component::Name::new("main").unwrap();
    let compiled = folio::compile(&world, Target::Pptx, Some(&name)).unwrap();
    assert!(compiled.output.is_some(), "{:#?}", compiled.diagnostics);
    // A pause writes nothing: the spaces on both its sides are the gap's.
    for source in ["A #pause #h(18pt) B", "A #h(18pt) #pause B"] {
        let gap = between(&self::world(&format!("#slide[{source}]"), ""), 'A', 'B');
        assert!(close(gap, 18.0), "{source}: {gap}");
    }
    // Nor does the text of an element that starts with the gap lose any.
    let slide = "#slide[A #pause #strong[#h(18pt)B]]";
    let world = self::world(slide, sheet);
    let text = folio::text(&world, Target::Pdf, Some(&name))
        .unwrap()
        .unwrap();
    let boxed: Vec<&str> = text
        .paragraphs
        .iter()
        .flat_map(|p| p.boxes.iter().map(|b| &p.shaped.text()[b.range.clone()]))
        .collect();
    assert_eq!(boxed, ["B"]);
}

#[test]
fn extracted_text_has_a_space_between_the_words() {
    let name = folio_component::Name::new("main").unwrap();
    let world = world("Mass#h(40pt)Speed", "");
    let pdf = folio::compile(&world, Target::Pdf, Some(&name)).unwrap();
    let text = folio_pdf::extract_text(&pdf.output.unwrap()).unwrap();
    let text = text.pages.join("\n");
    assert!(text.contains("Mass Speed"), "{text}");
}

#[test]
fn word_and_powerpoint_write_a_space() {
    let name = folio_component::Name::new("main").unwrap();
    for (source, target, expected) in [
        ("Mass #h(40pt) Speed", Target::Docx, "Mass Speed"),
        (
            "Mass #h(40pt, breakable: false) Speed",
            Target::Docx,
            "Mass\u{a0}Speed",
        ),
        ("#slide[Mass #h(40pt) Speed]", Target::Pptx, "Mass Speed"),
    ] {
        let world = world(source, "");
        let compiled = folio::compile(&world, target, Some(&name)).unwrap();
        let output = compiled.output.expect("a file");
        let text = folio_ooxml::extract::extract_text(&output).unwrap();
        assert!(format!("{text:?}").contains(&format!("{expected:?}")[1..expected.len()]));
    }
}

/// The part `name` of the Office file a build of the variant writes.
fn part(world: &World, target: Target, name: &str) -> String {
    use std::io::Read;
    let variant = folio_component::Name::new("main").unwrap();
    let compiled = folio::compile(world, target, Some(&variant)).unwrap();
    let output = compiled.output.expect("a file");
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(output.to_vec())).unwrap();
    let mut text = String::new();
    zip.by_name(name)
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    text
}

/// The number between `before` and the next quote, after `from`.
fn number(xml: &str, from: &str, before: &str) -> f64 {
    let xml = &xml[xml.find(from).unwrap_or_else(|| panic!("{from} in {xml}"))..];
    let xml = &xml[xml
        .find(before)
        .unwrap_or_else(|| panic!("{before} in {xml}"))
        + before.len()..];
    xml[..xml.find('"').unwrap()].parse().unwrap()
}

#[test]
fn word_and_powerpoint_make_the_space_as_wide_by_its_character_spacing() {
    // An ordinary space, in ems of the font.
    let space = between(&world("x y", ""), 'x', 'y') / 10.0;
    for width in [1.0, 18.0, 60.0] {
        let source = format!("Mass#h({width}pt)Speed");
        let xml = part(&world(&source, ""), Target::Docx, "word/document.xml");
        let spacing = number(&xml, "Mass", "<w:spacing w:val=\"") / 20.0;
        assert!(
            (spacing + 10.0 * space - width).abs() < 0.03,
            "{width}: {xml}"
        );
        // In the size of its text.
        let source = format!("#slide[Mass#h({width}pt)Speed]");
        let slide =
            "slide-master \"Base\" { slide-size: 600pt 300pt; }\nslide { font-size: 20pt; }";
        let xml = part(
            &world(&source, slide),
            Target::Pptx,
            "ppt/slides/slide1.xml",
        );
        let spacing = number(&xml, "Mass", " spc=\"") / 100.0;
        assert!(
            (spacing + 20.0 * space - width).abs() < 0.01,
            "{width}: {xml}"
        );
    }
}

#[test]
fn a_space_that_starts_a_line_stays_in_word_and_powerpoint() {
    let xml = part(
        &world("#h(36pt)Speed", ""),
        Target::Docx,
        "word/document.xml",
    );
    assert!(xml.contains("\u{a0}</w:t>"), "{xml}");
    let xml = part(
        &world("#slide[#h(36pt)Speed]", ""),
        Target::Pptx,
        "ppt/slides/slide1.xml",
    );
    assert!(xml.contains("<a:t>\u{a0}</a:t>"), "{xml}");
    // One that ends a paragraph goes, as a word space does.
    let xml = part(
        &world("Speed#h(36pt)", ""),
        Target::Docx,
        "word/document.xml",
    );
    assert!(!xml.contains("<w:spacing w:val="), "{xml}");
    // As does one before a forced break.
    let ends = "One#h(20pt)#h(40pt) \\ Two#h(20pt)#h(40pt)";
    let xml = part(&world(ends, ""), Target::Docx, "word/document.xml");
    assert!(!xml.contains("<w:spacing w:val="), "{xml}");
    let slide = "ppt/slides/slide1.xml";
    let xml = part(&world(&format!("#slide[{ends}]"), ""), Target::Pptx, slide);
    assert!(!xml.contains(" spc="), "{xml}");
    // One that starts a list's item stands after its marker.
    let xml = part(
        &world("#slide[\n- #h(36pt) Speed\n]", ""),
        Target::Pptx,
        slide,
    );
    assert!(xml.contains("<a:t>\u{a0}</a:t>"), "{xml}");
    let xml = part(
        &world("- #h(36pt) Speed", ""),
        Target::Docx,
        "word/document.xml",
    );
    assert!(
        number(&xml, "<w:body>", "<w:spacing w:val=\"") > 600.0,
        "{xml}"
    );
}

#[test]
fn a_space_that_starts_an_item_beside_shapes_is_not_in_its_indent() {
    // A shape stands behind the pill, so Folio sets the indents of items
    // whose markers do not hang as the master's.
    let sheet = "list-item { marker-position: inside; }\npill { border: 1pt solid #000000; padding: 0pt 3pt; }";
    let indent = |gap: &str| {
        let source = format!(
            "#element pill() {{\n  kind: inline\n  body: inline\n}}\n\n#slide[\n- {gap}Speed #pill[one]\n]"
        );
        let xml = part(
            &world(&source, sheet),
            Target::Pptx,
            "ppt/slides/slide1.xml",
        );
        let start = number(&xml, "Content", " marL=\"") + number(&xml, "Content", " indent=\"");
        (start, xml)
    };
    let (plain, _) = indent("");
    let (gapped, xml) = indent("#h(36pt) ");
    assert!(plain > 0.0, "{plain}");
    assert!((plain - gapped).abs() < 2.0, "{plain} {gapped} {xml}");
    assert!(xml.contains("<a:t>\u{a0}</a:t>"), "{xml}");
}

#[test]
fn a_space_in_a_slide_title_says_the_size_it_is_made_up_at() {
    let sheet = "heading { font-size: 28pt; }";
    let world = world("#slide[\n= Mass#h(30pt)Speed\n]", sheet);
    let xml = part(&world, Target::Pptx, "ppt/slides/slide1.xml");
    let at = xml.find(" spc=").unwrap_or_else(|| panic!("{xml}"));
    let run = &xml[xml[..at].rfind("<a:rPr").unwrap()..];
    assert!(run[..run.find('>').unwrap()].contains(" sz=\""), "{xml}");
}

#[test]
fn a_space_in_a_label_and_in_speaker_notes() {
    let drawing = "#draw[#shape(rect((0, 0), (3, 1.5)))#label((1, 1))[a#h(20pt)b]]";
    let sheet = "draw { export-as: native; }";
    let xml = part(&world(drawing, sheet), Target::Docx, "word/document.xml");
    assert!(number(&xml, ">a<", "<w:spacing w:val=\"") > 300.0, "{xml}");
    let xml = part(
        &world(&format!("#slide[{drawing}]"), sheet),
        Target::Pptx,
        "ppt/slides/slide1.xml",
    );
    assert!(number(&xml, ">a<", " spc=\"") > 1500.0, "{xml}");
    let notes = "#slide[Text #speaker[Say #h(20pt) this]]";
    let xml = part(
        &world(notes, ""),
        Target::Pptx,
        "ppt/notesSlides/notesSlide1.xml",
    );
    assert!(xml.contains("Say this"), "{xml}");
}

#[test]
fn a_heading_with_a_space_reads_with_one_in_the_contents() {
    for (call, space) in [
        ("#h(30pt)", ' '),
        (" #h(30pt) ", ' '),
        (" #h(30pt, breakable: false) ", '\u{a0}'),
    ] {
        let source = format!("#outline(heading)\n\n= Mass{call}Speed\n\nText.");
        let set: String = chars(&world(&source, "")).iter().map(|c| c.c).collect();
        let expected = format!("Mass{space}Speed");
        assert_eq!(set.matches(&expected).count(), 2, "{call}: {set}");
    }
}

#[test]
fn a_width_that_is_none_is_refused() {
    let one = |source: &str| {
        let messages = messages(&world(source, ""));
        assert_eq!(messages.len(), 1, "{source}: {messages:?}");
        messages[0].clone()
    };
    assert_eq!(one("A#h(-3pt)B"), "a horizontal space cannot be negative");
    assert_eq!(
        one("A#h(1em - 30pt)B"),
        "this horizontal space is negative at the font size of its text, so it has no width"
    );
    assert_eq!(one("A#h()B"), "`h` needs the field `amount`");
    assert_eq!(one("A#h(18pt)[x]B"), "unexpected argument");
    assert_eq!(
        one("A#h(1fr)B"),
        "field `amount` of `h`: expected a length, found a fraction"
    );
}

#[test]
fn typing_beside_it_sets_the_full_compiles_page() {
    let mut world = World::builder()
        .build(
            "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
             lang = \"en\"\nstyles = [\"main.fsty\"]\n",
            None,
        )
        .unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world.set_source("main.fsty", PAGE).unwrap();
    world
        .set_source("main.fol", "First.\n\nMass one#h(40pt)two speed.\n")
        .unwrap();
    let mut typist = Typist::new(Target::Pdf, None);
    assert!(typist.settle(&world).unwrap());
    let clock = Stopped;
    let find = |world: &World, needle: &str| {
        let source = world.source("main.fol").unwrap();
        source.text().find(needle).unwrap()
    };
    let end = find(&world, "one") + 3;
    let typed = typist
        .edit(&mut world, "main.fol", end..end, "x", &clock)
        .unwrap()
        .expect("the fast path");
    let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    let text = |fragment: &Fragment| -> Vec<(String, f64)> {
        fn walk(f: &Fragment, x: f64, out: &mut Vec<(String, f64)>) {
            for (pos, item) in &f.items {
                let x = x + pos.x.to_pt();
                match item {
                    FragmentItem::Group(g) => walk(g, x, out),
                    FragmentItem::Text(run) => out.push((run.text.to_string(), x)),
                    _ => {}
                }
            }
        }
        let mut out = Vec::new();
        walk(fragment, 0.0, &mut out);
        out
    };
    assert_eq!(text(&typed.fragment), text(&pages.pages[0].fragment));
    // A space typed beside it is part of it, which the full compile drops.
    let start = find(&world, "two");
    let typed = typist
        .edit(&mut world, "main.fol", start..start, " ", &clock)
        .unwrap();
    assert!(typed.is_err());
    let _: Slow = typed.unwrap_err();
}

/// A clock that never moves, so that total fit always finishes.
struct Stopped;

impl folio::layout::Clock for Stopped {
    fn now(&self) -> std::time::Duration {
        std::time::Duration::ZERO
    }
}

#[test]
fn strict_mode_allows_it() {
    let manifest = format!("{MANIFEST}\n[formatting]\nmode = \"strict\"\n");
    let mut world = World::builder().build(&manifest, None).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world.set_source("main.fsty", PAGE).unwrap();
    world.set_source("main.fol", "A #h(18pt) B").unwrap();
    assert!(messages(&world).is_empty(), "{:?}", messages(&world));
}
