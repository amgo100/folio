//! `text-transform` (SPEC §5.2, D-1339-1): letters set in capitals or small
//! letters while the text stays as written in a PDF's text.

use folio::{Name, Target, World};

fn world(styles: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [variants.notes]\ntargets = [\"pdf\"]\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source(
            "styles/main.fsty",
            &format!("doc {{ font: \"Source Serif 4\"; font-size: 11pt; }}\n{styles}"),
        )
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

fn notes() -> Name {
    Name::new("notes").unwrap()
}

/// The compiled file of a target, and its diagnostics' messages.
fn compile(world: &World, target: Target) -> (Vec<u8>, Vec<String>) {
    let compiled = folio::compile(world, target, Some(&notes())).unwrap();
    let messages = compiled
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        .collect();
    (compiled.output.expect("a file").to_vec(), messages)
}

/// How wide the text of the build's first page is: the advance of its
/// glyph runs.
fn text_width(world: &World) -> f64 {
    let pages = folio::pages(world, Target::Pdf, Some(&notes()))
        .unwrap()
        .unwrap();
    let mut width = 0.0f64;
    fn walk(fragment: &folio::Fragment, width: &mut f64) {
        for (_, item) in &fragment.items {
            match item {
                folio::FragmentItem::Text(run) => *width += run.width().to_pt(),
                folio::FragmentItem::Group(group) => walk(group, width),
                _ => {}
            }
        }
    }
    walk(&pages.pages[0].fragment, &mut width);
    width
}

const LABEL: &str = "#strong[Misconception] heavier objects fall faster.\n";

#[test]
fn capitals_are_set_but_the_text_stays_as_written() {
    let plain = world("", LABEL);
    let upper = world("strong { text-transform: uppercase; }\n", LABEL);
    // The capitals are wider than the small letters they show.
    assert!(text_width(&upper) > text_width(&plain) + 10.0);
    let (pdf, messages) = compile(&upper, Target::Pdf);
    assert!(messages.is_empty(), "{messages:?}");
    let text = folio_pdf::extract_text(&pdf).unwrap().pages.join(" ");
    assert!(text.contains("Misconception"), "{text}");
    assert!(!text.contains("MISCONCEPTION"), "{text}");
    // Small letters too.
    let lower = world(
        "strong { text-transform: lowercase; }\n",
        "#strong[MISCONCEPTION] heavier objects fall faster.\n",
    );
    let shouted = world("", "#strong[MISCONCEPTION] heavier objects fall faster.\n");
    assert!(text_width(&lower) + 10.0 < text_width(&shouted));
}

/// A capital the face lacks is an error, as a written letter it lacks is:
/// the face is chosen by the written letters (D-1339-1).
#[test]
fn a_capital_the_face_lacks_is_reported() {
    let data = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../folio-fonts/bundled/SourceSerif4-Regular.otf"
    ))
    .unwrap();
    let font = folio_fonts::Font::new(folio_fonts::FontData::from(data), 0).unwrap();
    // A small letter the face has whose one capital it lacks.
    let letter = (0x00E0..0x2C00u32)
        .filter_map(char::from_u32)
        .find(|&c| {
            let mut upper = c.to_uppercase();
            let (Some(u), None) = (upper.next(), upper.next()) else {
                return false;
            };
            u != c && font.has_char(c) && !font.has_char(u)
        })
        .expect("a letter whose capital Source Serif 4 lacks");
    let text = format!("Fine {letter}.\n");
    let plain = world("", &text);
    let (_, messages) = compile(&plain, Target::Pdf);
    assert!(messages.is_empty(), "{messages:?}");
    let upper = world("doc { text-transform: uppercase; }\n", &text);
    let (_, messages) = compile(&upper, Target::Pdf);
    assert!(
        messages
            .iter()
            .any(|m| m.contains("no font of the `font` chain has")),
        "{letter}: {messages:?}"
    );
}
