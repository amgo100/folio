//! The size an image's file says it has (SPEC §11.5): PowerPoint never makes
//! a picture larger than that when a slide is reset, so the files of an
//! easy-to-edit deck say one larger than any place on a slide. Only what
//! says the size changes; the pixels and shapes stay as they are.

use quick_xml::events::Event;

use crate::media::Image;

/// How many times larger than fits a slide an image says it is, so that one
/// cropped to a part of itself is large enough too. On a widescreen slide
/// that is 53 inches, within what PowerPoint takes.
const TIMES: f64 = 4.0;
const EMU_PER_POINT: f64 = 12_700.0;
const EMU_PER_INCH: f64 = 914_400.0;
const EMU_PER_METRE: f64 = 36_000_000.0;

/// The image, its file saying it is at least [`TIMES`] as large as fits a
/// slide of `slide` EMU. `None` for one that cannot be read or needs no
/// change.
pub(crate) fn enlarged(image: &Image, slide: (i64, i64)) -> Option<Image> {
    Some(match image {
        Image::Png(data) => Image::Png(png(data, slide)?),
        Image::Jpeg(data) => Image::Jpeg(jpeg(data, slide)?),
        Image::Svg { svg: own, fallback } => {
            let raster = png(fallback.bytes(), slide);
            let drawing = svg(own, slide);
            if raster.is_none() && drawing.is_none() {
                return None;
            }
            Image::Svg {
                svg: drawing.unwrap_or_else(|| own.clone()),
                fallback: raster.map_or_else(|| fallback.clone(), Into::into),
            }
        }
    })
}

/// The pixels in a length of `unit` EMU at which an image of `size` pixels
/// has the size asked for: whole, and rounded down, to a larger size.
fn density(size: (u32, u32), slide: (i64, i64), unit: f64) -> u32 {
    let of = |pixels: u32, room: i64| f64::from(pixels) * unit / (room.max(1) as f64 * TIMES);
    (of(size.0, slide.0).max(of(size.1, slide.1)) as u32).max(1)
}

fn be32(data: &[u8], at: usize) -> Option<u32> {
    let bytes = data.get(at..at.checked_add(4)?)?;
    Some(u32::from_be_bytes(bytes.try_into().ok()?))
}

fn be16(data: &[u8], at: usize) -> Option<u16> {
    let bytes = data.get(at..at.checked_add(2)?)?;
    Some(u16::from_be_bytes(bytes.try_into().ok()?))
}

/// A PNG file with the density in its `pHYs` chunk.
fn png(data: &[u8], slide: (i64, i64)) -> Option<Vec<u8>> {
    const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
    /// The end of the header's chunk, always the first.
    const HEADER: usize = 33;
    if !data.starts_with(SIGNATURE) || data.get(12..16)? != b"IHDR" {
        return None;
    }
    let size = (be32(data, 16)?, be32(data, 20)?);
    let density = density(size, slide, EMU_PER_METRE).to_be_bytes();
    let mut chunk = b"pHYs".to_vec();
    chunk.extend(density);
    chunk.extend(density);
    chunk.push(1);
    let mut crc = flate2::Crc::new();
    crc.update(&chunk);

    let mut out = data.get(..HEADER)?.to_vec();
    out.extend(9u32.to_be_bytes());
    out.extend(&chunk);
    out.extend(crc.sum().to_be_bytes());
    // The chunk stands before the image's data; what follows is copied.
    let mut at = HEADER;
    loop {
        let kind = data.get(at + 4..at + 8)?;
        if kind == b"IDAT" {
            break;
        }
        let end = at.checked_add(be32(data, at)? as usize)?.checked_add(12)?;
        let whole = data.get(at..end)?;
        if kind != b"pHYs" {
            out.extend(whole);
        }
        at = end;
    }
    out.extend(data.get(at..)?);
    Some(out)
}

/// A JPEG file with the density in its JFIF segment, which it gets where it
/// has none. The segment also says that three components are YCbCr, so a
/// file without it whose colours are others, such as RGB or CMYK, is left as
/// it is but for its Exif data. Where that gives a resolution, it says the
/// density too, as PowerPoint follows it before the segment.
fn jpeg(data: &[u8], slide: (i64, i64)) -> Option<Vec<u8>> {
    if !data.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut at = 2;
    let mut jfif = None;
    let mut other_colours = false;
    let mut exif = None;
    let size = loop {
        if *data.get(at)? != 0xFF {
            return None;
        }
        let marker = *data.get(at + 1)?;
        if marker == 0xFF {
            // A byte that fills up.
            at += 1;
            continue;
        }
        let length = usize::from(be16(data, at + 2)?);
        match marker {
            0xE0 if length >= 16 && data.get(at + 4..at + 9)? == b"JFIF\0" => {
                jfif = jfif.or(Some(at));
            }
            0xE1 if data.get(at + 4..at + 10)? == b"Exif\0\0" => {
                exif = exif.or(Some(at + 10..at.checked_add(2 + length)?));
            }
            // Adobe's, whose last byte is 0 for RGB and CMYK.
            0xEE if length >= 14 && data.get(at + 4..at + 9)? == b"Adobe" => {
                other_colours |= *data.get(at + 15)? == 0;
            }
            // The headers of a frame, which share this range with tables.
            0xC0..=0xCF if !matches!(marker, 0xC4 | 0xC8 | 0xCC) => {
                let id = |n: usize| data.get(at + 10 + 3 * n);
                other_colours |= match *data.get(at + 9)? {
                    1 => false,
                    3 => [id(0)?, id(1)?, id(2)?] == [&b'R', &b'G', &b'B'],
                    _ => true,
                };
                break (be16(data, at + 7)?, be16(data, at + 5)?);
            }
            // The image's data, or its end.
            0xD9 | 0xDA => return None,
            _ => {}
        }
        at = at.checked_add(2 + length)?;
    };
    let density = density((size.0.into(), size.1.into()), slide, EMU_PER_INCH);
    let [high, low] = u16::try_from(density).unwrap_or(u16::MAX).to_be_bytes();
    // In dots an inch, across and down.
    let says = [1, high, low, high, low];
    let mut out = data.to_vec();
    let in_exif = exif
        .and_then(|range| out.get_mut(range))
        .and_then(|tiff| exif_density(tiff, density));
    match jfif {
        Some(at) => out.get_mut(at + 11..at + 16)?.copy_from_slice(&says),
        None if other_colours => return in_exif.map(|()| out),
        None => {
            let mut segment = b"\xFF\xE0\x00\x10JFIF\0\x01\x01".to_vec();
            segment.extend(says);
            // No thumbnail.
            segment.extend([0, 0]);
            out.splice(2..2, segment);
        }
    }
    Some(out)
}

/// Writes the density in dots an inch over the resolutions of Exif data, a
/// TIFF file, in its first image directory. `None` where it gives none.
fn exif_density(tiff: &mut [u8], density: u32) -> Option<()> {
    let big = match tiff.get(..4)? {
        b"MM\0*" => true,
        b"II*\0" => false,
        _ => return None,
    };
    let short = |tiff: &[u8], at: usize| {
        let value = be16(tiff, at)?;
        Some(if big { value } else { value.swap_bytes() })
    };
    let long = |tiff: &[u8], at: usize| {
        let value = be32(tiff, at)?;
        Some(if big { value } else { value.swap_bytes() } as usize)
    };
    let written = |value: u32| match big {
        true => value.to_be_bytes(),
        false => value.to_le_bytes(),
    };
    let directory = long(tiff, 4)?;
    let mut found = None;
    for n in 0..usize::from(short(tiff, directory)?) {
        let entry = directory.checked_add(2 + 12 * n)?;
        match (short(tiff, entry)?, short(tiff, entry + 2)?) {
            // Across and down, each a fraction that stands elsewhere.
            (0x011A | 0x011B, 5) => {
                let value = long(tiff, entry + 8)?;
                let place = tiff.get_mut(value..value.checked_add(8)?)?;
                place[..4].copy_from_slice(&written(density));
                place[4..].copy_from_slice(&written(1));
                found = Some(());
            }
            // The unit, inches.
            (0x0128, 3) => {
                let inches = if big { [0, 2] } else { [2, 0] };
                tiff.get_mut(entry + 8..entry + 10)?
                    .copy_from_slice(&inches);
            }
            _ => {}
        }
    }
    found
}

/// An SVG drawing with the size on its root element, whose `viewBox` keeps
/// what it shows. Its size is in points or pixels, as Folio and `usvg` write
/// it; one in another unit is left as it is.
fn svg(data: &[u8], slide: (i64, i64)) -> Option<Vec<u8>> {
    let text = std::str::from_utf8(data).ok()?;
    let mut reader = quick_xml::Reader::from_str(text);
    let root = loop {
        match reader.read_event().ok()? {
            Event::Start(root) => break root,
            Event::Eof | Event::Empty(_) => return None,
            _ => {}
        }
    };
    let end = usize::try_from(reader.buffer_position()).ok()?;
    let start = end.checked_sub(root.len() + 2)?;

    let read = |name: &str| root.try_get_attribute(name).ok().flatten();
    let (width, height) = (read("width")?, read("height")?);
    let number = |value: &str| -> Option<f64> {
        let value = value.strip_suffix("pt").unwrap_or(value);
        let value: f64 = value.parse().ok()?;
        (value.is_finite() && value > 0.0).then_some(value)
    };
    let own = (number(&width.value)?, number(&height.value)?);
    let has_box = read("viewBox").is_some();
    if !has_box && width.value.ends_with("pt") {
        return None;
    }
    let of = |room: i64, own: f64| room as f64 * TIMES / EMU_PER_POINT / own;
    let scale = of(slide.0, own.0).min(of(slide.1, own.1));

    let mut tag = String::from("<");
    tag.push_str(root.name().as_ref());
    for (name, own) in [("width", own.0), ("height", own.1)] {
        tag.push_str(&format!(" {name}=\"{:.3}pt\"", own * scale));
    }
    if !has_box {
        tag.push_str(&format!(" viewBox=\"0 0 {} {}\"", own.0, own.1));
    }
    for attribute in root.attributes() {
        let attribute = attribute.ok()?;
        let name = attribute.key.as_ref();
        if !matches!(name, "width" | "height") {
            // As the file has it, escaped, but for its quotes.
            let value = attribute.value.replace('"', "&quot;");
            tag.push_str(&format!(" {name}=\"{value}\""));
        }
    }
    tag.push('>');
    Some([&text[..start], &tag, &text[end..]].concat().into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A widescreen slide.
    const SLIDE: (i64, i64) = (12_192_000, 6_858_000);

    fn chunk(kind: &[u8], data: &[u8]) -> Vec<u8> {
        let mut out = (data.len() as u32).to_be_bytes().to_vec();
        out.extend(kind);
        out.extend(data);
        let mut crc = flate2::Crc::new();
        crc.update(&out[4..]);
        out.extend(crc.sum().to_be_bytes());
        out
    }

    /// Its density replaces the one the file had, and nothing else changes.
    #[test]
    fn a_png_says_a_larger_size() {
        let mut header = [800u32.to_be_bytes(), 400u32.to_be_bytes()].concat();
        header.extend([8, 2, 0, 0, 0]);
        let file = |phys: &[u8]| {
            let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
            out.extend(chunk(b"IHDR", &header));
            out.extend(chunk(b"pHYs", phys));
            out.extend(chunk(b"gAMA", &[0, 0, 0, 1]));
            out.extend(chunk(b"IDAT", b"pHYs"));
            out.extend(chunk(b"IEND", b""));
            out
        };
        // 800 pixels over four slides of 0.33867 m.
        let mut says = [590u32.to_be_bytes(), 590u32.to_be_bytes()].concat();
        says.push(1);
        let own = [[0, 0, 0x2E, 0x23], [0, 0, 0x2E, 0x23]].concat();
        let own = [own, vec![1]].concat();
        assert_eq!(png(&file(&own), SLIDE).unwrap(), file(&says));
        assert_eq!(png(b"png", SLIDE), None);
        assert_eq!(png(&file(&own)[..40], SLIDE), None);
    }

    /// The JFIF segment says the density, one of its own where a file has
    /// none.
    #[test]
    fn a_jpeg_says_a_larger_size() {
        let frame = [0xFF, 0xC0, 0, 11, 8, 1, 0x90, 3, 0x20, 1, 1, 0x11, 0];
        let rest = [&frame[..], &[0xFF, 0xDA, 0, 2, 7, 0xFF, 0xD9]].concat();
        let jfif = |unit: u8, density: u8| {
            let mut out = b"\xFF\xE0\x00\x10JFIF\0\x01\x01".to_vec();
            out.extend([unit, 0, density, 0, density, 0, 0]);
            out
        };
        let file = |segments: &[u8]| [&[0xFF, 0xD8], segments, &rest].concat();
        // 800 pixels over 53.3 inches.
        let wanted = jfif(1, 15);
        assert_eq!(jpeg(&file(&jfif(2, 118)), SLIDE).unwrap(), file(&wanted));
        let exif = b"\xFF\xE1\x00\x08Exif\0\0";
        let both = [&wanted[..], exif].concat();
        assert_eq!(jpeg(&file(exif), SLIDE).unwrap(), file(&both));
        assert_eq!(jpeg(b"\xFF\xD8\xFF\xD9", SLIDE), None);
        // Of RGB, which the segment would deny.
        let adobe = |transform: u8| {
            let mut out = b"\xFF\xEE\x00\x0EAdobe\0\x64\0\0\0\0".to_vec();
            out.push(transform);
            out
        };
        assert_eq!(jpeg(&file(&adobe(0)), SLIDE), None);
        assert!(jpeg(&file(&adobe(1)), SLIDE).is_some());
        // Exif data's own resolution, which PowerPoint follows first.
        for big in [true, false] {
            let exif = |unit: u16, dots: u32| {
                let short = |v: u16| {
                    if big {
                        v.to_be_bytes()
                    } else {
                        v.to_le_bytes()
                    }
                };
                let long = |v: u32| {
                    if big {
                        v.to_be_bytes()
                    } else {
                        v.to_le_bytes()
                    }
                };
                let mut out = b"\xFF\xE1\x00\x44Exif\0\0".to_vec();
                out.extend(if big { b"MM" } else { b"II" });
                out.extend(short(42));
                out.extend(long(8));
                out.extend(short(3));
                for (tag, at) in [(0x011A, 46), (0x011B, 46)] {
                    out.extend([short(tag), short(5)].concat());
                    out.extend([long(1), long(at)].concat());
                }
                out.extend([short(0x0128), short(3)].concat());
                out.extend([&long(1)[..], &short(unit), &[0, 0]].concat());
                out.extend([long(dots), long(1)].concat());
                out.extend([0, 0, 0, 0, 0, 0]);
                out
            };
            let both = [&wanted[..], &exif(2, 15)].concat();
            assert_eq!(jpeg(&file(&exif(3, 118)), SLIDE).unwrap(), file(&both));
            let rgb = |exif: Vec<u8>| file(&[exif, adobe(0)].concat());
            assert_eq!(jpeg(&rgb(exif(3, 118)), SLIDE).unwrap(), rgb(exif(2, 15)));
        }
    }

    /// The root element says the size, and its `viewBox` keeps the drawing.
    #[test]
    fn an_svg_says_a_larger_size() {
        let of = |text: &str| Some(String::from_utf8(svg(text.as_bytes(), SLIDE)?).unwrap());
        let own = "<svg xmlns=\"ns\" width=\"192pt\" height=\"54pt\" viewBox=\"0 0 192 54\"><g width=\"1\"/></svg>";
        assert_eq!(
            of(own).unwrap(),
            "<svg width=\"3840.000pt\" height=\"1080.000pt\" xmlns=\"ns\" viewBox=\"0 0 192 54\"><g width=\"1\"/></svg>"
        );
        let own = "<?xml version=\"1.0\"?>\n<svg width=\"16\" height=\"16\" a='\"'>\n</svg>\n";
        assert_eq!(
            of(own).unwrap(),
            "<?xml version=\"1.0\"?>\n<svg width=\"2160.000pt\" height=\"2160.000pt\" viewBox=\"0 0 16 16\" a=\"&quot;\">\n</svg>\n"
        );
        for other in [
            "<svg/>",
            "<svg></svg>",
            "<svg width=\"100%\" height=\"1\"></svg>",
        ] {
            assert_eq!(of(other), None, "{other}");
        }
    }
}
