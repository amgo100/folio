//! Icons (SPEC §7.2, #1642): an SVG drawing that paints in `currentColor`
//! takes the colour of its text, in an `icon` or an `image`; an `icon` is
//! one em high, its bottom on the baseline, and `height` sizes any image
//! whose `width` does not.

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
