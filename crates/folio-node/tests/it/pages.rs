//! A document's pages for an editor's page view (`folio_node::pages`;
//! #140, #145): the acceptance exam's pages as display lists, with their
//! diagnostics, glyphs and figures, kept across an edit.

use std::path::{Path, PathBuf};

use folio_render::wire::{self, Message};

fn acceptance_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/acceptance")
}

#[test]
fn a_variant_s_pages_are_display_lists() {
    let mut host = crate::open_in_memory(&acceptance_dir());
    let document = host.pages(Some("exam")).expect("the pages lay out");
    assert_eq!(document.variant(), Some("exam"));
    assert!(!document.has_errors(), "{}", document.diagnostics());
    assert!(document.diagnostics().starts_with('['));
    let info = document.info();
    assert!(info.len() > 1, "the paper has more than one page");
    assert_eq!(info.len(), document.count());
    for page in &info {
        assert!(page.width > 0.0 && page.height > 0.0);
        assert_eq!(page.hash.len(), 16);
        assert!(page.label.is_none(), "a paper's pages are numbered");
    }

    // Page 1 decodes as a whole list with glyph runs, and names a font
    // whose glyphs the document rasterises.
    let first = document.page(0).expect("page 1");
    assert_eq!((first.width, first.height), (info[0].width, info[0].height));
    let Ok(Message::List(list)) = wire::decode(&first.list) else {
        panic!("page 1 is a whole display list");
    };
    let font = list
        .items
        .iter()
        .find_map(|item| match &item.command {
            folio_render::Command::Glyphs(run) => Some(run.font.0),
            _ => None,
        })
        .expect("page 1 shows text");
    assert!(document.font(font).is_some());
    let glyphs = document
        .glyphs(font, 16.0, &[(3, 0), (4, 2)])
        .expect("glyphs rasterise");
    assert!(glyphs.is_some_and(|g| !g.is_empty()));
    assert!(
        document
            .glyphs(u32::MAX, 16.0, &[(3, 0)])
            .expect("no font")
            .is_none()
    );
    assert!(document.font(u32::MAX).is_none());
    assert!(document.page(document.count()).is_err());
    let png = document.thumbnail(0, 120).expect("a thumbnail");
    assert!(png.starts_with(b"\x89PNG"));

    // The sledge drawing is an SVG figure, which the document converts.
    let figure = (0..document.count())
        .find_map(|i| {
            let page = document.page(i).expect("a page");
            let Ok(Message::List(list)) = wire::decode(&page.list) else {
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
    let svg = document.figure(&figure).expect("the figure converts");
    assert!(svg.starts_with("<svg preserveAspectRatio=\"none\" "));
    assert!(document.figure("0000000000000000").is_none());
    assert!(document.figure("not a hash").is_none());

    // An edit leaves the document as it was; the pages asked for again
    // change only where the edit shows.
    let main = std::fs::read_to_string(acceptance_dir().join("main.fol")).expect("main.fol");
    let edited = main.replacen("*Time allowed:*", "*Time allowed for this paper:*", 1);
    assert_ne!(edited, main);
    host.set_source("main.fol", &edited)
        .expect("the edit applies");
    assert_eq!(document.info(), info);
    let after = host.pages(Some("exam")).expect("the pages lay out");
    let changed: Vec<usize> = after
        .info()
        .iter()
        .zip(&info)
        .enumerate()
        .filter(|(_, (a, b))| a.hash != b.hash)
        .map(|(i, _)| i)
        .collect();
    assert_eq!(changed, [0], "only page 1 shows the edit");
}

#[test]
fn a_document_that_cannot_be_laid_out_keeps_its_diagnostics() {
    let mut host = crate::open_in_memory(&acceptance_dir());
    assert!(host.pages(Some("no-such variant")).is_err());
    host.set_manifest(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
         lang = \"en-GB\"\nstyles = [\"missing.fsty\"]\n",
    )
    .expect("the manifest reads");
    let document = host.pages(None).expect("the call answers");
    assert!(document.has_errors());
    assert!(document.diagnostics().contains("missing.fsty"));
}

#[test]
fn a_deck_s_step_pages_are_labelled() {
    let host = crate::open_in_memory(&crate::lesson_dir());
    let document = host.pages(Some("slides")).expect("the pages lay out");
    let info = document.info();
    let labels: Vec<_> = info.iter().filter_map(|page| page.label).collect();
    assert_eq!(labels.len(), info.len(), "every step page has a label");
    assert_eq!(labels[0].slide, 1);
    assert!(labels.iter().any(|l| l.step == Some(2)));
}
