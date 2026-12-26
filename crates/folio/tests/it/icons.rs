//! Icons (SPEC §7.2, #1642): an SVG drawing that paints in `currentColor`
//! takes the colour of its text, in an `icon` or an `image`; an `icon` is
//! one em high, its bottom on the baseline, and `height` sizes any image
//! whose `width` does not.

use crate::pptx_layouts::placed;
use folio::{Fragment, FragmentItem, Target, World};
use folio_component::{ImageBox, Point};

const MANIFEST: &str = r#"
[project]
entry = "main.fol"
edition = "2027"
compiler = "0.0.0"
lang = "en"
styles = ["styles/main.fsty"]

[variants.light]
targets = ["pdf"]

[variants.dark]
targets = ["pdf"]
styles = ["styles/dark.fsty"]
"#;

const PAGE: &str = "page { page-size: (300pt, 400pt); margin-inner: 72pt; margin-outer: 72pt; }\n\
    doc { font: \"Source Serif 4\"; font-size: 10pt; color: #333333; }\n";

/// A clock drawn in `currentColor`, 24 by 24 CSS pixels.
const CLOCK: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor"><circle cx="12" cy="12" r="9"/></svg>"#;

/// A badge in its own colours, 32 by 24 CSS pixels.
const BADGE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="24"><rect width="32" height="24" fill="#f2c14e"/></svg>"##;

fn world(main: &str, sheet: &str) -> World {
    let mut world = World::builder().build(MANIFEST, None).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world.set_file("clock.svg", CLOCK.as_bytes()).unwrap();
    world.set_file("badge.svg", BADGE.as_bytes()).unwrap();
    world
        .set_source("styles/main.fsty", &format!("{PAGE}{sheet}"))
        .unwrap();
    world
        .set_source("styles/dark.fsty", "doc { color: #eeeeee; }\n")
        .unwrap();
    world.set_source("main.fol", main).unwrap();
    world
}

/// The images and glyph runs of a variant's first page, each where it
/// stands.
/// The images and the glyph runs of a page, each where it stands.
type Items = (Vec<(ImageBox, Point)>, Vec<(String, Point)>);

fn items(world: &World, variant: &str) -> Items {
    fn walk(
        fragment: &Fragment,
        at: Point,
        images: &mut Vec<(ImageBox, Point)>,
        runs: &mut Vec<(String, Point)>,
    ) {
        for (pos, item) in &fragment.items {
            let origin = at + *pos;
            match item {
                FragmentItem::Group(group) => walk(group, origin, images, runs),
                FragmentItem::Image(image) => images.push((image.clone(), origin)),
                FragmentItem::Text(run) => runs.push((run.text.to_string(), origin)),
                _ => {}
            }
        }
    }
    let name = folio_component::Name::new(variant).unwrap();
    let variant = Some(&name);
    let compiled = folio::compile(world, Target::Pdf, variant).unwrap();
    assert!(
        compiled.diagnostics.is_empty(),
        "{:#?}",
        compiled.diagnostics
    );
    let pages = folio::pages(world, Target::Pdf, variant).unwrap().unwrap();
    let (mut images, mut runs) = (Vec::new(), Vec::new());
    walk(
        &pages.pages[0].fragment,
        Point::zero(),
        &mut images,
        &mut runs,
    );
    (images, runs)
}

/// The colour an image's SVG root sets in its style, if any.
fn root_color(image: &ImageBox) -> Option<String> {
    let text = std::str::from_utf8(image.image.bytes()).ok()?;
    let start = text.find("color:")? + 6;
    let end = start + text[start..].find('"')?;
    Some(text[start..end].to_string())
}

#[test]
fn an_icon_is_one_em_high_with_its_bottom_on_the_baseline() {
    let w = world("Allow #icon(\"clock.svg\") ten minutes.\n", "");
    let (images, runs) = items(&w, "light");
    let [(icon, at)] = &images[..] else {
        panic!("{images:?}")
    };
    assert!((icon.size.height.to_pt() - 10.0).abs() < 1e-6, "{icon:?}");
    assert!((icon.size.width.to_pt() - 10.0).abs() < 1e-6, "{icon:?}");
    let baseline = runs
        .iter()
        .find(|(t, _)| t.starts_with("Allow"))
        .unwrap()
        .1
        .y;
    assert!(
        (at.y + icon.size.height - baseline).to_pt().abs() < 1e-6,
        "{at:?} {baseline:?}"
    );
    // In a heading, an em of the heading's font.
    let w = world(
        "= #icon(\"clock.svg\") Timing\n",
        "heading { font-size: 20pt; }\n",
    );
    let (images, _) = items(&w, "light");
    assert!((images[0].0.size.height.to_pt() - 20.0).abs() < 1e-6);
}

#[test]
fn current_color_takes_the_colour_of_the_text_in_icons_and_images() {
    let w = world(
        "A #icon(\"clock.svg\") and *#icon(\"clock.svg\")*.\n\n#image(\"clock.svg\")\n",
        "strong { color: #d62728; }\n",
    );
    let (images, _) = items(&w, "light");
    let colours: Vec<_> = images.iter().map(|(i, _)| root_color(i)).collect();
    assert_eq!(
        colours,
        [
            Some("#333333".to_string()),
            Some("#d62728".to_string()),
            Some("#333333".to_string())
        ]
    );
    // The image keeps its natural size: only an icon is an em high.
    assert!((images[2].0.size.width.to_pt() - 18.0).abs() < 1e-6);
    // The same drawing in the same colour is one image.
    let (a, b) = (&images[0].0.image, &images[2].0.image);
    assert_eq!(a, b);
}

#[test]
fn a_drawing_in_its_own_colours_keeps_them() {
    let w = world("A #icon(\"badge.svg\") badge.\n", "");
    let (images, _) = items(&w, "light");
    assert_eq!(&images[0].0.image.bytes()[..], BADGE.as_bytes());
    // An em high, as wide as its shape.
    let size = images[0].0.size;
    assert!((size.height.to_pt() - 10.0).abs() < 1e-6);
    assert!((size.width.to_pt() - 10.0 * 32.0 / 24.0).abs() < 1e-6);
}

#[test]
fn icons_recolour_by_variant() {
    let w = world("A #icon(\"clock.svg\") clock.\n", "");
    let light = items(&w, "light").0;
    let dark = items(&w, "dark").0;
    assert_eq!(root_color(&light[0].0).as_deref(), Some("#333333"));
    assert_eq!(root_color(&dark[0].0).as_deref(), Some("#eeeeee"));
}

#[test]
fn height_sizes_an_image_whose_width_does_not() {
    let w = world(
        "#image(\"badge.svg\")\n\n#image(\"badge.svg\", alt: \"b\")\n",
        "image { height: 30pt; }\nimage[alt] { width: 20pt; }\n",
    );
    let (images, _) = items(&w, "light");
    // `height` keeps the shape: 30pt high, 40pt wide.
    assert!((images[0].0.size.height.to_pt() - 30.0).abs() < 1e-6);
    assert!((images[0].0.size.width.to_pt() - 40.0).abs() < 1e-6);
    // `width` wins over `height`, and a height of none is no height.
    assert!((images[1].0.size.width.to_pt() - 20.0).abs() < 1e-6);
    assert!((images[1].0.size.height.to_pt() - 15.0).abs() < 1e-6);
    let w = world("#image(\"badge.svg\")\n", "image { height: 0pt; }\n");
    let (images, _) = items(&w, "light");
    assert!((images[0].0.size.width.to_pt() - 24.0).abs() < 1e-6);
}

#[test]
fn an_icon_root_colour_is_replaced_not_doubled() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" style="color: #00ff00" width="10" height="10"><rect width="10" height="10" fill="currentColor"/></svg>"##;
    let mut w = world("A #icon(\"own.svg\") square.\n", "");
    w.set_file("own.svg", svg.as_bytes()).unwrap();
    let (images, _) = items(&w, "light");
    let text = std::str::from_utf8(images[0].0.image.bytes()).unwrap();
    assert_eq!(text.matches("color:").count(), 1, "{text}");
    assert!(!text.contains("#00ff00"), "{text}");
    assert_eq!(root_color(&images[0].0).as_deref(), Some("#333333"));
}

const OFFICE: &str = r#"
[components]
multicol = {}
[project]
entry = "main.fol"
edition = "2027"
compiler = "0.0.0"
lang = "en"
styles = ["styles/main.fsty"]

[variants.notes]
targets = ["docx"]

[variants.deck]
targets = ["pptx"]
"#;

/// The parts of a variant's Office file, by name, and its export report
/// as the command line lists it.
fn office(main: &str, sheet: &str, variant: &str, target: Target) -> Vec<(String, Vec<u8>)> {
    use std::io::Read as _;
    let mut world = World::builder().build(OFFICE, None).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world.set_file("clock.svg", CLOCK.as_bytes()).unwrap();
    world
        .set_source("styles/main.fsty", &format!("{PAGE}{sheet}"))
        .unwrap();
    world.set_source("main.fol", main).unwrap();
    let name = folio_component::Name::new(variant).unwrap();
    let compiled = folio::compile(&world, target, Some(&name)).unwrap();
    assert!(
        compiled.diagnostics.is_empty(),
        "{:#?}",
        compiled.diagnostics
    );
    let bytes = compiled.output.expect("an Office build writes a file");
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes.to_vec())).unwrap();
    (0..archive.len())
        .map(|i| {
            let mut file = archive.by_index(i).unwrap();
            let name = file.name().unwrap().into_owned();
            let mut data = Vec::new();
            file.read_to_end(&mut data).unwrap();
            (name, data)
        })
        .collect()
}

fn text_of<'a>(parts: &'a [(String, Vec<u8>)], name: &str) -> &'a str {
    let part = parts
        .iter()
        .find(|(n, _)| n == name)
        .unwrap_or_else(|| panic!("no part {name}"));
    std::str::from_utf8(&part.1).unwrap()
}

/// The SVG parts of a package's media.
fn svgs(parts: &[(String, Vec<u8>)]) -> Vec<&str> {
    parts
        .iter()
        .filter(|(n, _)| n.ends_with(".svg"))
        .map(|(_, data)| std::str::from_utf8(data).unwrap())
        .collect()
}

#[test]
fn word_gets_the_icon_as_vectors_in_its_colour_and_its_tag_shading() {
    let parts = office(
        "#element tag() {\n  kind: inline\n  body: inline\n}\n\n\
         A #icon(\"clock.svg\") clock and a #tag[#icon(\"clock.svg\") timed] task.\n",
        "tag { background: #b5487a; color: #ffffff; }\n",
        "notes",
        Target::Docx,
    );
    let svgs = svgs(&parts);
    assert_eq!(svgs.len(), 2, "{svgs:?}");
    // The drawing itself, its colour resolved: no picture of a rendering.
    assert!(
        svgs.iter().all(|s| !s.contains("data:image/png")),
        "{svgs:?}"
    );
    assert!(svgs.iter().any(|s| s.contains("#333333")), "{svgs:?}");
    assert!(svgs.iter().any(|s| s.contains("#ffffff")), "{svgs:?}");
    // The icon on the tag takes the tag's shading.
    let document = text_of(&parts, "word/document.xml");
    assert!(
        document.contains(r#"<w:r><w:rPr><w:shd w:val="clear" w:color="auto" w:fill="B5487A"/></w:rPr><w:drawing>"#),
        "{document}"
    );
}

#[test]
fn a_slide_keeps_room_for_an_icon_in_its_text() {
    let parts = office(
        "#slide[\n= Timing\n\nAllow #icon(\"clock.svg\") ten minutes.\n]\n",
        "",
        "deck",
        Target::Pptx,
    );
    let slide = text_of(&parts, "ppt/slides/slide1.xml");
    // A picture over the text, and a no-break space with spacing for it.
    assert_eq!(slide.matches("<p:pic>").count(), 1, "{slide}");
    assert!(slide.contains("<a:t>\u{a0}</a:t>"), "{slide}");
    assert!(svgs(&parts).iter().all(|s| s.contains("#333333")));
}

#[test]
fn a_paused_icon_keeps_its_room_on_the_step_before() {
    let parts = office(
        "#slide[\n= Timing\n\nAllow #pause #icon(\"clock.svg\") ten minutes.\n]\n",
        "",
        "deck",
        Target::Pptx,
    );
    let slides: Vec<&str> = parts
        .iter()
        .filter(|(n, _)| n.starts_with("ppt/slides/slide") && n.ends_with(".xml"))
        .map(|(_, d)| std::str::from_utf8(d).unwrap())
        .collect();
    // Every slide the steps make keeps the space, whether or not the icon
    // shows on it, so the words after it do not move.
    for slide in &slides {
        assert!(slide.contains("<a:t>\u{a0}</a:t>"), "{slide}");
    }
    let pictures: usize = slides.iter().map(|s| s.matches("<p:pic>").count()).sum();
    assert!(pictures >= 1, "{slides:?}");
}

#[test]
fn an_icon_ending_a_line_keeps_its_room() {
    let parts = office(
        "#slide[\n= Timing\n\nTen minutes #icon(\"clock.svg\")\n]\n",
        "",
        "deck",
        Target::Pptx,
    );
    let slide = text_of(&parts, "ppt/slides/slide1.xml");
    assert!(slide.contains("<a:t>\u{a0}</a:t>"), "{slide}");
}

#[test]
fn an_icon_in_a_highlighted_tag_on_a_slide_keeps_the_highlight() {
    let parts = office(
        "#element tag() {\n  kind: inline\n  body: inline\n}\n\n\
         #slide[\n= Timing\n\nA #tag[#icon(\"clock.svg\") timed] task.\n]\n",
        "tag { background: #b5487a; color: #ffffff; }\n",
        "deck",
        Target::Pptx,
    );
    let slide = text_of(&parts, "ppt/slides/slide1.xml");
    let at = slide.find("<a:t>\u{a0}</a:t>").expect("the icon's room");
    let run = &slide[slide[..at].rfind("<a:r>").unwrap()..at];
    assert!(run.contains("<a:highlight>"), "{run}");
}

/// The `marL` and `indent` of the first list item on a deck's slide, and
/// where its icon, with `fields`, starts, all from the left of the body's
/// text, in EMU.
fn item_with_icon(sheet: &str, fields: &str) -> (i64, i64, i64) {
    let parts = office(
        &format!("#slide[\n= Timing\n\n- #icon(\"clock.svg\"{fields}) Allow ten minutes.\n]\n"),
        sheet,
        "deck",
        Target::Pptx,
    );
    let read = |name: &str| text_of(&parts, name).to_string();
    let slide = placed(read, &read("ppt/slides/slide1.xml"), 1);
    let number = |xml: &str, attribute: &str| -> i64 {
        let start = xml.find(attribute).unwrap() + attribute.len();
        let end = start + xml[start..].find('"').unwrap();
        xml[start..end].parse().unwrap()
    };
    let content = &slide[slide.find("name=\"Content\"").unwrap()..];
    let text = number(content, "<a:off x=\"") + 91_440;
    let item = &content[content.rfind("<a:pPr").unwrap()..];
    assert!(!item[..item.find("</a:pPr>").unwrap()].contains("buNone"));
    let picture = &slide[slide.find("<p:pic>").unwrap()..];
    (
        number(item, "marL=\""),
        number(item, "indent=\""),
        number(picture, "<a:off x=\"") - text,
    )
}

#[test]
fn a_list_item_on_a_slide_has_its_bullet_then_its_icon_then_its_words() {
    // The bullet in the line, where the lines after the first start: the
    // text of the first line starts where the icon stands (#1728).
    let (margin, indent, icon) = item_with_icon("list-item { marker-position: inside; }\n", "");
    assert!(margin >= 0 && indent > 0, "{margin} {indent}");
    assert!(
        (margin + indent - icon).abs() <= 2,
        "{margin} {indent} {icon}"
    );
    // And one hanging in a gutter, before the text of every line.
    let (margin, indent, icon) =
        item_with_icon("list-item { marker-position: hanging 18pt; }\n", "");
    assert!((indent + 18 * 12_700).abs() <= 2, "{indent}");
    assert!((margin - icon).abs() <= 2, "{margin} {icon}");
}

/// An icon that hangs below its line, or stands clear above it, starts its
/// item as one on the line does (SPEC §7.1).
#[test]
fn an_icon_off_its_line_still_starts_its_item() {
    let item = |fields: &str| item_with_icon("list-item { marker-position: inside; }\n", fields);
    let on = item("");
    assert_eq!(item(", baseline: -40%"), on);
    assert_eq!(item(", baseline: 140%"), on);
}

#[test]
fn list_items_in_columns_on_a_slide_are_indented_in_their_column() {
    let item = "- #icon(\"clock.svg\") Allow ten minutes.\n";
    let parts = office(
        &format!(
            "#element notes() {{\n  kind: block\n  body: blocks\n}}\n\n\
             #slide[\n#notes(class: \"two\")[\n{}]\n]\n",
            item.repeat(4)
        ),
        "list-item { marker-position: inside; }\n.two { columns: 2; column-gap: 24pt; }\n",
        "deck",
        Target::Pptx,
    );
    let slide = text_of(&parts, "ppt/slides/slide1.xml");
    assert!(slide.contains("numCol=\"2\""), "{slide}");
    let margins: Vec<i64> = slide
        .split("marL=\"")
        .skip(1)
        .map(|rest| rest[..rest.find('"').unwrap()].parse().unwrap())
        .collect();
    assert_eq!(margins.len(), 4, "{slide}");
    // In the second column as in the first.
    let spread = margins.iter().max().unwrap() - margins.iter().min().unwrap();
    assert!(spread < 1_000, "{margins:?} {slide}");
}

#[test]
fn a_tall_icon_in_a_line_does_not_change_how_many_lines_a_slide_counts() {
    let words = "words that go on and on across the whole slide ".repeat(8);
    let spacing = |icon: &str| -> i64 {
        let parts = office(
            &format!("#slide[\n#icon(\"clock.svg\") {words}\n]\n"),
            icon,
            "deck",
            Target::Pptx,
        );
        let slide = text_of(&parts, "ppt/slides/slide1.xml");
        let spacing = slide.split("<a:lnSpc><a:spcPts val=\"").nth(1).unwrap();
        spacing[..spacing.find('"').unwrap()].parse().unwrap()
    };
    // A first line twice as tall moves no line after it, so its lines stand
    // as far apart as without it.
    let (plain, tall) = (spacing(""), spacing("icon { height: 2.5em; }\n"));
    assert!((plain - tall).abs() <= 1, "{plain} {tall}");
}

/// An icon that stands clear above its line is on that line, not on one of
/// its own, also in text that a column breaks at its own width.
#[test]
fn a_raised_icon_does_not_change_how_many_lines_a_slide_counts() {
    let words = "words that go on and on down a column of the slide ".repeat(4);
    let spacing = |fields: &str| -> i64 {
        let parts = office(
            &format!(
                "#element notes() {{\n  kind: block\n  body: blocks\n}}\n\n\
                 #slide[\n#notes(class: \"two\")[\n#icon(\"clock.svg\"{fields}) {words}\n]\n]\n"
            ),
            ".two { columns: 2; column-gap: 24pt; column-fill: auto; }\n",
            "deck",
            Target::Pptx,
        );
        let slide = text_of(&parts, "ppt/slides/slide1.xml");
        let spacing = slide.split("<a:lnSpc><a:spcPts val=\"").nth(1).unwrap();
        spacing[..spacing.find('"').unwrap()].parse().unwrap()
    };
    let (plain, raised) = (spacing(""), spacing(", baseline: 140%"));
    assert!((plain - raised).abs() <= 1, "{plain} {raised}");
}

#[test]
fn a_column_set_on_a_slide_spans_its_columns_whatever_they_hold() {
    // Where the first column holds prose and the second a list, and where
    // the first is padded on the right, the text spans the same columns.
    let frame = |content: &str| -> (String, String) {
        let parts = office(
            &format!(
                "#element notes() {{\n  kind: block\n  body: blocks\n}}\n\n\
                 #slide[\n#notes(class: \"two\")[\n{content}]\n]\n"
            ),
            ".two { columns: 2; column-gap: 24pt; }\n.in { padding: 0pt 20pt; }\n",
            "deck",
            Target::Pptx,
        );
        let slide = text_of(&parts, "ppt/slides/slide1.xml");
        let content = &slide[slide.find("name=\"Content\"").unwrap()..];
        let number = |attribute: &str| {
            let start = content.find(attribute).unwrap() + attribute.len();
            content[start..].split('"').next().unwrap().to_owned()
        };
        (number("<a:off x=\""), number("<a:ext cx=\""))
    };
    let icon = "#icon(\"clock.svg\")";
    let prose = frame(&format!("{icon} One.\n\n{icon} Two.\n"));
    let mixed = frame(&format!(
        "{icon} Prose.\n\n- {icon} One\n- {icon} Two\n- {icon} Three\n"
    ));
    let padded = frame(&format!(
        "#notes(class: \"in\")[\n{icon} One.\n]\n\n{icon} Two.\n"
    ));
    assert_eq!(prose, mixed);
    assert_eq!(prose, padded);
}

#[test]
fn a_line_of_an_icon_alone_counts_as_a_line() {
    let parts = office(
        "#slide[\nOne line \\\n#icon(\"clock.svg\") \\\nand a third.\n]\n",
        "",
        "deck",
        Target::Pptx,
    );
    let slide = text_of(&parts, "ppt/slides/slide1.xml");
    let spacing = slide.split("<a:lnSpc><a:spcPts val=\"").nth(1).unwrap();
    let spacing: i64 = spacing[..spacing.find('"').unwrap()].parse().unwrap();
    // Not twice the pitch of its 10pt text.
    assert!((1_300..2_400).contains(&spacing), "{spacing}");
}
