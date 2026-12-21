//! SVG output of display lists.

use std::collections::HashSet;
use std::fmt::Write as _;

use folio_component::{Color, FillRule, FontId, LineCap, LineJoin};
use tiny_skia::PathSegment;

use crate::export::MAX_FALLBACK_PIXELS;
use crate::list::{Command, DisplayList, FRAME_THICKNESS, PathShape, Segment};
use crate::raster::{Fonts, MAX_SIDE, Outlines};

/// A display list as an SVG document, one unit per point.
///
/// Each glyph's outline is written once, in font units, and placed with
/// `<use>`; a glyph whose font or outline cannot be read is left out, as
/// [`crate::render`] leaves it. Numbers are written to three decimals, so
/// the same list gives the same text everywhere. An SVG image is embedded
/// as `usvg` reads it, with its text as outlines in the fonts
/// [`Fonts::svg_fonts`] gives, so that a browser draws it as
/// [`crate::render`] does and not in the machine's fonts.
pub fn svg(list: &DisplayList, fonts: &dyn Fonts, outlines: &mut Outlines) -> String {
    write(list, fonts, outlines, &Style::default())
}

/// A display list with an editor's overlay drawn over it, as one SVG
/// document: the page as [`svg`] writes it, then the overlay's marks as
/// [`overlay_svg`](crate::overlay_svg) writes them.
pub fn svg_with_overlay(
    list: &DisplayList,
    overlay: &crate::Overlay,
    fonts: &dyn Fonts,
    outlines: &mut Outlines,
) -> String {
    let mut out = svg(list, fonts, outlines);
    let end = out.len() - "</svg>\n".len();
    out.insert_str(end, &crate::overlay::svg_marks(overlay));
    out
}

/// How [`write`] writes a list.
#[derive(Debug, Default)]
pub(crate) struct Style<'a> {
    /// Each glyph as a path of its own, not a `<use>` of one defined
    /// once, and links as SVG 1.1's `xlink:href`: for applications whose
    /// SVG reader is older than browsers', such as Office's (SPEC §9.4).
    pub standalone: bool,
    /// A `<title>`, the drawing's description.
    pub title: Option<&'a str>,
    /// With `standalone`, the pixels per point that an image other than a
    /// PNG or an upright JPEG is rendered at, as a PNG.
    pub raster_scale: f32,
}

/// The size in pixels of a box at a scale, at least one pixel, at most
/// [`MAX_SIDE`] a side and about [`MAX_FALLBACK_PIXELS`] in all, as the
/// fallback of a drawing is.
fn pixels(width: f32, height: f32, scale: f32) -> (u32, u32) {
    let (width, height) = (width.max(0.0), height.max(0.0));
    let mut scale = scale;
    let area = width * height;
    if area > 0.0 && area * scale * scale > MAX_FALLBACK_PIXELS {
        // `sqrt` is correctly rounded on every platform (IEEE 754).
        scale = (MAX_FALLBACK_PIXELS / area).sqrt();
    }
    let side = |v: f32| (v * scale).ceil().clamp(1.0, MAX_SIDE as f32) as u32;
    (side(width), side(height))
}

/// A display list as an SVG document, in a style.
pub(crate) fn write(
    list: &DisplayList,
    fonts: &dyn Fonts,
    outlines: &mut Outlines,
    style: &Style<'_>,
) -> String {
    let href = if style.standalone {
        "xlink:href"
    } else {
        "href"
    };
    let mut defs = String::new();
    let mut body = String::new();
    let mut defined: HashSet<(FontId, u16)> = HashSet::new();
    let mut clips = 0usize;
    for item in &list.items {
        match &item.command {
            Command::Glyphs(run) => {
                let Some(upem) = outlines.units_per_em(fonts, run.font) else {
                    continue;
                };
                let k = run.size / upem;
                let _ = write!(body, "<g fill=\"{}\"", hex(run.fill));
                if run.fill.a != 255 {
                    let _ = write!(
                        body,
                        " fill-opacity=\"{}\"",
                        num(f32::from(run.fill.a) / 255.0)
                    );
                }
                body.push('>');
                for (at, glyph) in run.positioned() {
                    let Some(outline) = outlines.outline(fonts, run.font, glyph.id) else {
                        continue;
                    };
                    let transform = format!(
                        "matrix({} 0 0 {} {} {})",
                        fine(k),
                        fine(-k),
                        num(at.x),
                        num(at.y)
                    );
                    if style.standalone {
                        let _ = write!(body, "<path transform=\"{transform}\" d=\"");
                        outline_data(&mut body, outline);
                        body.push_str("\"/>");
                        continue;
                    }
                    let id = format!("g{}-{}", run.font.0, glyph.id);
                    if defined.insert((run.font, glyph.id)) {
                        let _ = write!(defs, "<path id=\"{id}\" d=\"");
                        outline_data(&mut defs, outline);
                        defs.push_str("\"/>");
                    }
                    let _ = write!(body, "<use href=\"#{id}\" transform=\"{transform}\"/>");
                }
                body.push_str("</g>");
            }
            Command::Path(shape) => path(&mut body, shape),
            Command::Frame(rect) => {
                let half = FRAME_THICKNESS / 2.0;
                let inner = |side: f32| (side - FRAME_THICKNESS).max(0.0);
                let _ = write!(
                    body,
                    "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" fill=\"none\" \
                     stroke=\"#000000\" stroke-width=\"{}\"/>",
                    num(rect.x + half),
                    num(rect.y + half),
                    num(inner(rect.width)),
                    num(inner(rect.height)),
                    num(FRAME_THICKNESS)
                );
            }
            Command::Image(item) => {
                let r = item.rect;
                let uri = if style.standalone {
                    let whole = item.clip.map_or(r, |clip| clip.view);
                    let size = pixels(whole.width, whole.height, style.raster_scale);
                    crate::image::raster_data_uri(&item.image, fonts.svg_fonts(), size)
                } else {
                    crate::image::data_uri(&item.image, fonts.svg_fonts())
                };
                if let Some(uri) = uri {
                    // A cropped or rounded image is drawn whole in its view,
                    // clipped to its box.
                    let (v, clip) = match &item.clip {
                        Some(clip) => {
                            let id = format!("c{clips}");
                            clips += 1;
                            let _ = write!(defs, "<clipPath id=\"{id}\"><path d=\"");
                            rounded_data(&mut defs, r, clip.radii);
                            defs.push_str("\"/></clipPath>");
                            (clip.view, format!(" clip-path=\"url(#{id})\""))
                        }
                        None => (r, String::new()),
                    };
                    let _ = write!(
                        body,
                        "<image x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" \
                         preserveAspectRatio=\"none\"{clip} {href}=\"{uri}\"/>",
                        num(v.x),
                        num(v.y),
                        num(v.width),
                        num(v.height),
                    );
                }
            }
            Command::Box(_) | Command::Unknown(_) => {}
        }
    }
    let mut out = String::from("<svg xmlns=\"http://www.w3.org/2000/svg\"");
    if style.standalone {
        out.push_str(" xmlns:xlink=\"http://www.w3.org/1999/xlink\" version=\"1.1\"");
    }
    let _ = write!(
        out,
        " width=\"{w}pt\" height=\"{h}pt\" viewBox=\"0 0 {w} {h}\">",
        w = num(list.width),
        h = num(list.height)
    );
    if let Some(title) = style.title {
        let _ = write!(out, "<title>{}</title>", escape(title));
    }
    if !defs.is_empty() {
        let _ = write!(out, "<defs>{defs}</defs>");
    }
    out.push_str(&body);
    out.push_str("</svg>\n");
    out
}

/// A number with at most three decimals, without trailing zeros or a
/// negative zero.
pub(crate) fn num(value: f32) -> String {
    let text = format!("{value:.3}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" {
        "0".into()
    } else {
        text.into()
    }
}

/// A scale, such as a font size over its units per em, with seven
/// decimals, so that a glyph keeps its size to a millionth of an em.
fn fine(value: f32) -> String {
    let text = format!("{value:.7}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" {
        "0".into()
    } else {
        text.into()
    }
}

/// Text with the characters XML gives a meaning escaped, and those it
/// cannot hold left out.
pub(crate) fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\t' | '\n' | '\r' => out.push(c),
            c if c < ' ' || c == '\u{fffe}' || c == '\u{ffff}' => {}
            c => out.push(c),
        }
    }
    out
}

pub(crate) fn hex(color: Color) -> String {
    format!("#{:02x}{:02x}{:02x}", color.r, color.g, color.b)
}

fn outline_data(out: &mut String, path: &tiny_skia::Path) {
    for segment in path.segments() {
        match segment {
            PathSegment::MoveTo(p) => {
                let _ = write!(out, "M{} {}", num(p.x), num(p.y));
            }
            PathSegment::LineTo(p) => {
                let _ = write!(out, "L{} {}", num(p.x), num(p.y));
            }
            PathSegment::QuadTo(a, p) => {
                let _ = write!(out, "Q{} {} {} {}", num(a.x), num(a.y), num(p.x), num(p.y));
            }
            PathSegment::CubicTo(a, b, p) => {
                let _ = write!(
                    out,
                    "C{} {} {} {} {} {}",
                    num(a.x),
                    num(a.y),
                    num(b.x),
                    num(b.y),
                    num(p.x),
                    num(p.y)
                );
            }
            PathSegment::Close => out.push('Z'),
        }
    }
}

fn path(out: &mut String, shape: &PathShape) {
    out.push_str("<path d=\"");
    for segment in &shape.segments {
        match *segment {
            Segment::MoveTo(p) => {
                let _ = write!(out, "M{} {}", num(p.x), num(p.y));
            }
            Segment::LineTo(p) => {
                let _ = write!(out, "L{} {}", num(p.x), num(p.y));
            }
            Segment::CubicTo(a, b, p) => {
                let _ = write!(
                    out,
                    "C{} {} {} {} {} {}",
                    num(a.x),
                    num(a.y),
                    num(b.x),
                    num(b.y),
                    num(p.x),
                    num(p.y)
                );
            }
            Segment::Close => out.push('Z'),
        }
    }
    out.push('"');
    match shape.fill {
        Some(color) => {
            let _ = write!(out, " fill=\"{}\"", hex(color));
            if color.a != 255 {
                let _ = write!(out, " fill-opacity=\"{}\"", num(f32::from(color.a) / 255.0));
            }
            if shape.fill_rule == FillRule::EvenOdd {
                out.push_str(" fill-rule=\"evenodd\"");
            }
        }
        None => out.push_str(" fill=\"none\""),
    }
    if let Some(stroke) = &shape.stroke {
        let _ = write!(
            out,
            " stroke=\"{}\" stroke-width=\"{}\"",
            hex(stroke.color),
            num(stroke.thickness)
        );
        if stroke.color.a != 255 {
            let _ = write!(
                out,
                " stroke-opacity=\"{}\"",
                num(f32::from(stroke.color.a) / 255.0)
            );
        }
        match stroke.cap {
            LineCap::Butt => {}
            LineCap::Round => out.push_str(" stroke-linecap=\"round\""),
            LineCap::Square => out.push_str(" stroke-linecap=\"square\""),
        }
        match stroke.join {
            LineJoin::Miter => {
                let _ = write!(out, " stroke-miterlimit=\"{}\"", num(stroke.miter_limit));
            }
            LineJoin::Round => out.push_str(" stroke-linejoin=\"round\""),
            LineJoin::Bevel => out.push_str(" stroke-linejoin=\"bevel\""),
        }
        if let Some((array, phase)) = &stroke.dash {
            let array: Vec<String> = array.iter().map(|&d| num(d)).collect();
            let _ = write!(out, " stroke-dasharray=\"{}\"", array.join(" "));
            if *phase != 0.0 {
                let _ = write!(out, " stroke-dashoffset=\"{}\"", num(*phase));
            }
        }
    }
    out.push_str("/>");
}

/// The path data of a box with rounded corners, top left first, each an
/// elliptical arc.
fn rounded_data(out: &mut String, r: crate::Rect, radii: [f32; 4]) {
    let [tl, tr, br, bl] = radii.map(|k| k.clamp(0.0, r.width.min(r.height) / 2.0));
    let (x, y, w, h) = (r.x, r.y, r.width, r.height);
    let _ = write!(out, "M{} {}H{}", num(x + tl), num(y), num(x + w - tr));
    let _ = write!(
        out,
        "A{t} {t} 0 0 1 {} {}",
        num(x + w),
        num(y + tr),
        t = num(tr)
    );
    let _ = write!(out, "V{}", num(y + h - br));
    let _ = write!(
        out,
        "A{t} {t} 0 0 1 {} {}",
        num(x + w - br),
        num(y + h),
        t = num(br)
    );
    let _ = write!(out, "H{}", num(x + bl));
    let _ = write!(
        out,
        "A{t} {t} 0 0 1 {} {}",
        num(x),
        num(y + h - bl),
        t = num(bl)
    );
    let _ = write!(out, "V{}", num(y + tl));
    let _ = write!(
        out,
        "A{t} {t} 0 0 1 {} {}Z",
        num(x + tl),
        num(y),
        t = num(tl)
    );
}
