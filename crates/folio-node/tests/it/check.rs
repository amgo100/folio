//! A build's diagnostics without its output and the figures of a build's
//! pages (`folio_node::check`; #140, #145), as Folio Studio's page view
//! asks for them.

use std::path::{Path, PathBuf};

use folio_render::wire::{self, Message};

fn acceptance_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/acceptance")
}

#[test]
fn a_build_is_checked_without_its_output() {
    let mut host = crate::open_in_memory(&acceptance_dir());
    let checked = host.check("pdf", Some("exam"), None).expect("it checks");
    assert!(!checked.has_errors, "{}", checked.diagnostics);
    assert!(checked.diagnostics.starts_with('['));
    assert!(host.check("pdf", Some("no such variant"), None).is_err());

    // A build that fails before layout has no pages, but its diagnostics.
    host.set_manifest(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.1.0-alpha.10\"\n\
         lang = \"en-GB\"\nstyles = [\"missing.fsty\"]\n\n[components]\nexam = {}\n",
    )
    .expect("the manifest reads");
    let checked = host.check("pdf", None, None).expect("it checks");
    assert!(checked.has_errors);
    assert!(checked.diagnostics.contains("missing.fsty"));
}

#[test]
fn the_pages_give_their_figures_as_svg() {
    let host = crate::open_in_memory(&acceptance_dir());
    let pages = host.pages("pdf", Some("exam"), None).expect("laid out");
    // The sledge drawing is an SVG figure.
    let hash = pages
        .lists
        .iter()
        .find_map(|bytes| {
            let Ok(Message::List(list)) = wire::decode(bytes) else {
                return None;
            };
            list.items.iter().find_map(|item| match &item.command {
                folio_render::Command::Image(image)
                    if image.image.format() == folio_component::ImageFormat::Svg =>
                {
                    Some(format!("{:016x}", image.image.content_hash()))
                }
                _ => None,
            })
        })
        .expect("a page shows the SVG figure");
    let svg = pages.figure(&hash).expect("the figure converts");
    assert!(svg.starts_with("<svg preserveAspectRatio=\"none\" "));
    assert!(pages.figure("0000000000000000").is_none());
    assert!(pages.figure("not a hash").is_none());
}

#[test]
fn the_pages_key_their_fonts() {
    let host = crate::open_in_memory(&acceptance_dir());
    let before = host.pages("pdf", Some("exam"), None).expect("laid out");
    let again = host.pages("pdf", Some("exam"), None).expect("laid out");
    assert_eq!(before.fonts_key(), again.fonts_key(), "the same faces");
    assert_eq!(before.fonts_key().len(), 16);

    // A font of the project's own is another face.
    let mut host = host;
    let fira = std::fs::read(acceptance_dir().join("../strict/fonts/FiraMath-Regular.otf"))
        .expect("the strict corpus's font");
    host.set_fonts(vec![("fonts/FiraMath-Regular.otf".into(), fira)]);
    let after = host.pages("pdf", Some("exam"), None).expect("laid out");
    assert_ne!(before.fonts_key(), after.fonts_key());

    // The same file changed in place, its length kept, is another face too.
    let mut changed = std::fs::read(acceptance_dir().join("../strict/fonts/FiraMath-Regular.otf"))
        .expect("the strict corpus's font");
    let last = changed.len() - 1;
    changed[last] ^= 1;
    host.set_fonts(vec![("fonts/FiraMath-Regular.otf".into(), changed)]);
    let patched = host.pages("pdf", Some("exam"), None).expect("laid out");
    assert_ne!(after.fonts_key(), patched.fonts_key());
}
