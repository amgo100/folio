//! Page backdrops in Word (SPEC §7.1, §11.2, D-1637-4): the graphics a page
//! master draws on each of its pages, as shapes anchored in the headers of
//! its section, behind the text and placed from the page's corner, so that
//! Word repeats them on every page of the section. The first page and even
//! pages have a header of their own where their backdrop differs.

use folio_core::layout::PageMaster;
use folio_core::style::MasterStyle;
use folio_ooxml::content::Picture;
use folio_ooxml::docx::drawing::{
    Anchored, Distance, Floated, InlineDrawing, Position, Relative, Wrap,
};
use folio_ooxml::docx::{Inline, Paragraph, ParagraphFormat};

use super::Cx;

/// The backdrop of a master on its pages as drawings anchored in a header,
/// back to front; `mirrored` on the left-hand pages of a two-sided
/// document.
pub(super) fn anchors(cx: &mut Cx<'_>, style: &MasterStyle, mirrored: bool) -> Vec<Anchored> {
    let Some(backdrop) = &style.backdrop else {
        return Vec::new();
    };
    let master = PageMaster::of(&style.page, cx.props);
    let master = if mirrored { master.mirrored() } else { master };
    let (db, build) = (cx.db, cx.build);
    let pieces =
        crate::office_backdrops::pieces(db, build, backdrop, &master, &mut |span, location| {
            cx.id(span, location)
        });
    let emu = |length: folio_component::Abs| {
        (length.to_pt() * folio_ooxml::content::EMU_PER_PT as f64).round() as i64
    };
    let mut out = Vec::new();
    for piece in pieces {
        let provenance = piece.drawing.provenance;
        let name = piece.drawing.name.clone();
        let (width, height) = (emu(piece.size.width), emu(piece.size.height));
        let Some(image) = cx.render.svg_of(&piece.fragment, Some("")) else {
            omit(cx, style);
            continue;
        };
        let picture = Picture {
            image,
            width,
            height,
            alt: String::new(),
            clip: None,
            provenance,
        };
        let content = match folio_ooxml::shapes::coverage(&piece.drawing) {
            Ok(()) => Floated::Drawing(Box::new(InlineDrawing {
                drawing: piece.drawing,
                fallback: picture,
                position: None,
            })),
            Err(uncovered) => {
                cx.pictures.push(folio_ooxml::shapes::Fallback {
                    element: name.clone(),
                    uncovered,
                });
                Floated::Picture(picture)
            }
        };
        out.push(Anchored {
            content,
            width,
            height,
            horizontal: Position::Offset(Relative::Page, emu(piece.at.x)),
            vertical: Position::Offset(Relative::Page, emu(piece.at.y)),
            wrap: Wrap::Behind,
            distance: Distance::default(),
            name,
            alt: String::new(),
            overlap: true,
            look: None,
            provenance,
        });
    }
    out
}

/// Lists a backdrop, or a part of it, that the document leaves out.
pub(super) fn omit(cx: &mut Cx<'_>, style: &MasterStyle) {
    let element = match &style.name {
        Some(name) => format!("page.{name}"),
        None => "page".to_owned(),
    };
    cx.omitted.push(folio_ooxml::docx::Omitted {
        property: "backdrop".to_owned(),
        element,
        at: None,
    });
}

/// Anchors a backdrop in a header: in its first paragraph, or in an empty one
/// a point high where the header prints nothing.
pub(super) fn into_header(header: &mut Vec<Paragraph>, anchors: Vec<Anchored>) {
    if anchors.is_empty() {
        return;
    }
    if header.is_empty() {
        header.push(Paragraph {
            format: ParagraphFormat {
                space_before: Some(0),
                space_after: Some(0),
                line_exact: Some(20),
                ..ParagraphFormat::default()
            },
            ..Paragraph::default()
        });
    }
    let anchors = anchors.into_iter().map(|a| Inline::Anchored(Box::new(a)));
    header[0].content.splice(0..0, anchors);
}
