//! Where text stands that a slide leaves to its layout, for the tests that
//! read slides of PowerPoint decks.

use std::io::{Read, Seek};

/// `slide`, the part of the deck's `n`th slide, with the frame its layout
/// gives each placeholder that has none of its own, in a comment after the
/// empty `p:spPr` it keeps.
pub(crate) fn with_layout_frames<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    slide: &str,
    n: usize,
) -> String {
    let read = |name: &str| {
        let mut out = String::new();
        let mut file = archive.by_name(name).unwrap();
        file.read_to_string(&mut out).unwrap();
        out
    };
    placed(read, slide, n)
}

/// The same of a deck whose parts `read` gives.
pub(crate) fn placed(mut read: impl FnMut(&str) -> String, slide: &str, n: usize) -> String {
    let rels = read(&format!("ppt/slides/_rels/slide{n}.xml.rels"));
    let layout = rels.split("../slideLayouts/").nth(1).unwrap();
    let layout = read(&format!(
        "ppt/slideLayouts/{}",
        layout.split('"').next().unwrap()
    ));
    // The placeholder of a shape, and the frame it has.
    let placeholder = |shape: &str| {
        let ph = &shape[shape.find("<p:ph")?..];
        Some(ph[..=ph.find('>')?].to_owned())
    };
    let frame = |ph: &str| {
        let mut shapes = layout.split("<p:sp>").skip(1);
        let shape = shapes.find(|shape| placeholder(shape).as_deref() == Some(ph))?;
        let from = shape.find("<a:xfrm>")?;
        let to = shape.find("</a:xfrm>")? + "</a:xfrm>".len();
        Some(shape[from..to].to_owned())
    };
    let shapes =
        slide
            .split("<p:sp>")
            .map(|shape| match placeholder(shape).and_then(|ph| frame(&ph)) {
                Some(frame) => shape.replacen("<p:spPr/>", &format!("<p:spPr/><!--{frame}-->"), 1),
                None => shape.to_owned(),
            });
    shapes.collect::<Vec<_>>().join("<p:sp>")
}
