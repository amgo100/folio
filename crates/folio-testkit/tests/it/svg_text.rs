//! Text in SVG images in page images and SVG output (SPEC §11.1, #293):
//! `folio-render` sets it in the project's fonts, as the PDF writer does.

use folio::{Target, World};
use folio_testkit::golden;

/// A one-page document whose image is an SVG drawing showing `text`.
fn world(text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source(
            "styles/main.fsty",
            "page { page-size: (100mm, 60mm); }\ndoc { font: \"Source Serif 4\"; }\n",
        )
        .unwrap();
    world
        .set_source("main.fol", "#image(\"t.svg\", alt: \"t\")\n")
        .unwrap();
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="40"><text x="0" y="30" font-size="24">{text}</text></svg>"#
    );
    world.set_file("t.svg", svg.into_bytes()).unwrap();
    world
}

/// How many pixels of a build's page images are not white.
fn inked(world: &World) -> usize {
    let pages = folio::pages(world, Target::Pdf, None).unwrap().unwrap();
    golden::page_images(world, &pages)
        .iter()
        .map(|image| {
            image
                .rgba
                .chunks(4)
                .filter(|p| p[..3] != [255, 255, 255])
                .count()
        })
        .sum()
}

#[test]
fn svg_text_is_drawn_in_page_images() {
    assert_eq!(inked(&world("")), 0);
    assert!(inked(&world("Forces")) > 50);
}

#[test]
fn svg_output_draws_svg_text_as_outlines() {
    let world = world("Forces");
    let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    let fonts = golden::FontTable::new(&world);
    let list = &golden::display_lists(&pages)[0];
    let uri = |svg: String| svg.split("base64,").nth(1).map(str::to_owned).unwrap();
    let with_fonts = uri(folio_render::svg(
        list,
        &fonts,
        &mut folio_render::Outlines::new(),
    ));
    // Without fonts for SVG text the drawing is embedded as it is.
    let none: Vec<folio_render::FontBytes<'_>> = Vec::new();
    let as_is = uri(folio_render::svg(
        list,
        &none,
        &mut folio_render::Outlines::new(),
    ));
    assert_ne!(with_fonts, as_is);
}
