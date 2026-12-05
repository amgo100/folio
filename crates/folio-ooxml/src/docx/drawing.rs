//! Drawings in the body (SPEC §9.4, §11.2): pictures in the line, as
//! `w:drawing` with `wp:inline`. Anchored drawings for floats and wrap
//! floats (#982) are written here too.

use crate::content::Picture;
use crate::ns;
use crate::xml::XmlWriter;

/// Writes an inline picture: `w:drawing` with `wp:inline`, its `docPr`
/// numbered `id` (from 1, in document order), its image named by `blip`.
pub(crate) fn write_inline_picture(
    w: &mut XmlWriter,
    picture: &Picture,
    id: u32,
    blip: impl FnOnce(&mut XmlWriter),
) {
    let id = id.to_string();
    let name = format!("Picture {id}");
    let cx = picture.width.max(0).to_string();
    let cy = picture.height.max(0).to_string();
    w.start("w:r", &[]);
    w.start("w:drawing", &[]);
    w.start(
        "wp:inline",
        &[
            ("distT", "0"),
            ("distB", "0"),
            ("distL", "0"),
            ("distR", "0"),
        ],
    );
    w.empty("wp:extent", &[("cx", &cx), ("cy", &cy)]);
    w.empty(
        "wp:effectExtent",
        &[("l", "0"), ("t", "0"), ("r", "0"), ("b", "0")],
    );
    w.empty(
        "wp:docPr",
        &[("id", &id), ("name", &name), ("descr", &picture.alt)],
    );
    w.start("wp:cNvGraphicFramePr", &[]);
    w.empty("a:graphicFrameLocks", &[("noChangeAspect", "1")]);
    w.end("wp:cNvGraphicFramePr");
    w.start("a:graphic", &[]);
    w.start("a:graphicData", &[("uri", ns::PICTURE)]);
    w.start("pic:pic", &[]);
    w.start("pic:nvPicPr", &[]);
    w.empty(
        "pic:cNvPr",
        &[("id", &id), ("name", &name), ("descr", &picture.alt)],
    );
    w.empty("pic:cNvPicPr", &[]);
    w.end("pic:nvPicPr");
    w.start("pic:blipFill", &[]);
    blip(w);
    w.start("a:stretch", &[]);
    w.empty("a:fillRect", &[]);
    w.end("a:stretch");
    w.end("pic:blipFill");
    w.start("pic:spPr", &[]);
    w.start("a:xfrm", &[]);
    w.empty("a:off", &[("x", "0"), ("y", "0")]);
    w.empty("a:ext", &[("cx", &cx), ("cy", &cy)]);
    w.end("a:xfrm");
    w.start("a:prstGeom", &[("prst", "rect")]);
    w.empty("a:avLst", &[]);
    w.end("a:prstGeom");
    w.end("pic:spPr");
    w.end("pic:pic");
    w.end("a:graphicData");
    w.end("a:graphic");
    w.end("wp:inline");
    w.end("w:drawing");
    w.end("w:r");
}
