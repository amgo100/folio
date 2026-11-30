// Folio: the Exif orientation of a JPEG image, so that an image an SVG
// drawing embeds is shown turned as browsers show it (Folio's SPEC §11.1,
// decision D-708-1, #708). This module is Folio's own, as Folio reads the
// orientation of its own images (`folio_component::Orientation`).

use tiny_skia_path::Transform;

use crate::Size;

/// The Exif `Orientation` (1 to 8) of a JPEG file, or 1 when it has none.
pub(crate) fn orientation(bytes: &[u8]) -> u16 {
    exif_tiff(bytes)
        .and_then(tiff_orientation)
        .filter(|value| (1..=8).contains(value))
        .unwrap_or(1)
}

/// Whether an orientation shows the image on its side.
pub(crate) fn swaps_sides(orientation: u16) -> bool {
    (5..=8).contains(&orientation)
}

/// The size an image of `stored` size is shown at.
pub(crate) fn shown_size(stored: Size, orientation: u16) -> Size {
    if swaps_sides(orientation) {
        Size::from_wh(stored.height(), stored.width()).unwrap_or(stored)
    } else {
        stored
    }
}

/// The transform from an image of `stored` size, as stored, to the image
/// shown: the stored pixels turned or mirrored into `shown_size`.
pub(crate) fn transform(stored: Size, orientation: u16) -> Transform {
    let (w, h) = (stored.width(), stored.height());
    match orientation {
        2 => Transform::from_row(-1.0, 0.0, 0.0, 1.0, w, 0.0),
        3 => Transform::from_row(-1.0, 0.0, 0.0, -1.0, w, h),
        4 => Transform::from_row(1.0, 0.0, 0.0, -1.0, 0.0, h),
        5 => Transform::from_row(0.0, 1.0, 1.0, 0.0, 0.0, 0.0),
        6 => Transform::from_row(0.0, 1.0, -1.0, 0.0, h, 0.0),
        7 => Transform::from_row(0.0, -1.0, -1.0, 0.0, h, w),
        8 => Transform::from_row(0.0, -1.0, 1.0, 0.0, 0.0, w),
        _ => Transform::default(),
    }
}

/// The TIFF data of a JPEG file's first Exif segment (APP1 that starts
/// with `Exif\0\0`), among the segments before the scan.
fn exif_tiff(bytes: &[u8]) -> Option<&[u8]> {
    if bytes.get(..2)? != [0xFF, 0xD8] {
        return None;
    }
    let mut at: usize = 2;
    loop {
        if *bytes.get(at)? != 0xFF {
            return None;
        }
        let marker = *bytes.get(at.checked_add(1)?)?;
        match marker {
            // Fill bytes before a marker.
            0xFF => {
                at = at.checked_add(1)?;
                continue;
            }
            // Markers without a length.
            0x01 | 0xD0..=0xD7 => {
                at = at.checked_add(2)?;
                continue;
            }
            // The start of the scan, or the end of the image.
            0xDA | 0xD9 => return None,
            _ => {}
        }
        let len = usize::from(u16::from_be_bytes([
            *bytes.get(at.checked_add(2)?)?,
            *bytes.get(at.checked_add(3)?)?,
        ]))
        .max(2);
        let end = at.checked_add(2)?.checked_add(len)?;
        let data = bytes.get(at.checked_add(4)?..end)?;
        if marker == 0xE1 {
            if let Some(tiff) = data.strip_prefix(b"Exif\0\0") {
                return Some(tiff);
            }
        }
        at = end;
    }
}

/// The value of the `Orientation` tag (0x0112, one SHORT) in the first
/// image directory of TIFF data.
fn tiff_orientation(tiff: &[u8]) -> Option<u16> {
    let big = match tiff.get(..2)? {
        b"II" => false,
        b"MM" => true,
        _ => return None,
    };
    let u16_at = |at: usize| -> Option<u16> {
        let b: [u8; 2] = tiff.get(at..at.checked_add(2)?)?.try_into().ok()?;
        Some(if big {
            u16::from_be_bytes(b)
        } else {
            u16::from_le_bytes(b)
        })
    };
    let u32_at = |at: usize| -> Option<u32> {
        let b: [u8; 4] = tiff.get(at..at.checked_add(4)?)?.try_into().ok()?;
        Some(if big {
            u32::from_be_bytes(b)
        } else {
            u32::from_le_bytes(b)
        })
    };
    if u16_at(2)? != 42 {
        return None;
    }
    let ifd = usize::try_from(u32_at(4)?).ok()?;
    let count = usize::from(u16_at(ifd)?);
    (0..count).find_map(|i| {
        let entry = ifd.checked_add(2)?.checked_add(12usize.checked_mul(i)?)?;
        let at = |offset: usize| entry.checked_add(offset);
        (u16_at(entry)? == 0x0112 && u16_at(at(2)?)? == 3 && u32_at(at(4)?)? == 1)
            .then(|| u16_at(at(8)?))
            .flatten()
    })
}
