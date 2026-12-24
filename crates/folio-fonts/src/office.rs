//! Faces made ready for embedding in DOCX and PPTX files (SPEC §2.5), as
//! fonts that Word, PowerPoint and LibreOffice can install for the
//! document: whole, so that any letter can be typed later (D-1885-1,
//! D-2006-1).
//!
//! Only faces with TrueType outlines are made ready: Word and PowerPoint
//! ignore an embedded face with CFF outlines (#1069), so a CFF face is
//! refused ([`EmbedError::Cff`]) and the document names it without
//! embedding it (D-1069-1; converting such faces to TrueType is #1077).
//!
//! An Office application installs an embedded font as a font of the
//! system, so this module gives the face the family name the document
//! writes, which can differ from the file's own (`NewComputerModern10` for
//! New Computer Modern), so that the application finds it by that name; the
//! copyright and licence notices are kept.
//!
//! The output is a function of the face's bytes and the names alone, so
//! the same inputs give the same bytes (SPEC §2.4).

use skrifa::raw::types::Tag;
use skrifa::{FontRef, MetadataProvider, string::StringId};

use crate::Font;

/// The style an embedded face takes in its family, as Office names its four
/// faces (`w:embedRegular` … `w:embedBoldItalic`, `p:regular` …
/// `p:boldItalic`).
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum OfficeStyle {
    /// Regular.
    Regular,
    /// Bold.
    Bold,
    /// Italic.
    Italic,
    /// Bold italic.
    BoldItalic,
}

impl OfficeStyle {
    /// The four, in the order Office writes them.
    pub const ALL: [Self; 4] = [Self::Regular, Self::Bold, Self::Italic, Self::BoldItalic];

    /// The style of a face of this weight and italic or not: bold from 600.
    pub fn of(weight: u16, italic: bool) -> Self {
        match (weight >= 600, italic) {
            (false, false) => Self::Regular,
            (true, false) => Self::Bold,
            (false, true) => Self::Italic,
            (true, true) => Self::BoldItalic,
        }
    }

    /// The weight a face of this style ideally has.
    pub fn weight(self) -> u16 {
        match self {
            Self::Regular | Self::Italic => 400,
            Self::Bold | Self::BoldItalic => 700,
        }
    }

    /// The subfamily name (`name` ID 2).
    pub fn subfamily(self) -> &'static str {
        match self {
            Self::Regular => "Regular",
            Self::Bold => "Bold",
            Self::Italic => "Italic",
            Self::BoldItalic => "Bold Italic",
        }
    }
}

/// Why a face cannot be embedded.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub enum EmbedError {
    /// Its licence forbids embedding it (OS/2 `fsType`), or allows only its
    /// bitmaps, which Office does not embed.
    Restricted,
    /// Its outlines are CFF, not TrueType, and Word and PowerPoint embed
    /// only TrueType outlines.
    Cff,
    /// It could not be read: the reason.
    Malformed(String),
}

impl std::fmt::Display for EmbedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Restricted => f.write_str("its licence forbids embedding it"),
            Self::Cff => f.write_str(
                "its outlines are CFF, and Word and PowerPoint embed only TrueType outlines",
            ),
            Self::Malformed(reason) => write!(f, "it cannot be read for embedding: {reason}"),
        }
    }
}

impl std::error::Error for EmbedError {}

/// Makes `font` ready to embed in an Office document as the face of
/// `style` in `family`: the whole face, as an OpenType font of its own.
/// Faces without TrueType outlines are refused, since Word and PowerPoint
/// ignore them, as are fonts whose licence forbids embedding and faces that
/// only allow their bitmaps.
///
/// It depends on the font, the family and the style alone, so every
/// document embeds the same one. A variable face is embedded at its default
/// instance, as Folio sets text in it.
pub fn office_face(font: &Font, family: &str, style: OfficeStyle) -> Result<Vec<u8>, EmbedError> {
    let face = font.font_ref();
    let truetype = face.table_data(Tag::new(b"glyf")).is_some();
    let cff = [*b"CFF ", *b"CFF2"]
        .iter()
        .any(|tag| face.table_data(Tag::new(tag)).is_some());
    if cff && !truetype {
        return Err(EmbedError::Cff);
    }
    if !font.info().embedding.allows_embedding() {
        return Err(EmbedError::Restricted);
    }
    let malformed = |what: &str| EmbedError::Malformed(what.to_owned());
    if face.table_data(Tag::new(b"OS/2")).is_none() {
        return Err(malformed("it has no OS/2 table"));
    }
    // Out of its collection where it is in one.
    let data: &[u8] = font.data();
    let offset = face_offset(data, font.index()).ok_or_else(|| malformed("bad collection"))?;
    let mut tables =
        read_tables(data, offset).ok_or_else(|| malformed("the face is unreadable"))?;
    tables.retain(|(tag, _)| tag != b"name" && tag != b"DSIG" && !VARIATION_TABLES.contains(tag));
    tables.push((*b"name", name_table(&face, family, style)));
    restyle(&mut tables, style);
    let flavor = data
        .get(offset..offset + 4)
        .ok_or_else(|| malformed("the face is unreadable"))?;
    Ok(assemble(flavor, tables))
}

/// The tables that make a font variable. Without them it is the static
/// font of its default instance.
const VARIATION_TABLES: [[u8; 4]; 8] = [
    *b"fvar", *b"gvar", *b"avar", *b"cvar", *b"HVAR", *b"VVAR", *b"MVAR", *b"STAT",
];

/// Makes the `OS/2` weight and selection and the `head` style of a face
/// those of the slot it is embedded in, which may differ from its own (a
/// semibold face embedded as the bold one), so that the face's family
/// links its faces as Office names them.
fn restyle(tables: &mut [([u8; 4], Vec<u8>)], style: OfficeStyle) {
    let bold = matches!(style, OfficeStyle::Bold | OfficeStyle::BoldItalic);
    let italic = matches!(style, OfficeStyle::Italic | OfficeStyle::BoldItalic);
    for (tag, data) in tables.iter_mut() {
        match &*tag {
            b"OS/2" if data.len() >= 64 => {
                data[4..6].copy_from_slice(&style.weight().to_be_bytes());
                let mut selection = u16::from_be_bytes([data[62], data[63]]);
                // ITALIC, BOLD and REGULAR; OBLIQUE goes with italic.
                selection &= !(0x0001 | 0x0020 | 0x0040 | 0x0200);
                if italic {
                    selection |= 0x0001;
                }
                if bold {
                    selection |= 0x0020;
                }
                if !bold && !italic {
                    selection |= 0x0040;
                }
                data[62..64].copy_from_slice(&selection.to_be_bytes());
            }
            b"head" if data.len() >= 46 => {
                let mut mac = u16::from_be_bytes([data[44], data[45]]);
                mac &= !0x0003;
                mac |= u16::from(bold) | (u16::from(italic) << 1);
                data[44..46].copy_from_slice(&mac.to_be_bytes());
            }
            _ => {}
        }
    }
}

/// The offset of the table directory of face `index` of a font file, which
/// may be a collection.
fn face_offset(data: &[u8], index: u32) -> Option<usize> {
    if data.get(..4)? != b"ttcf" {
        return (index == 0).then_some(0);
    }
    let count = read_u32(data, 8)?;
    if index >= count {
        return None;
    }
    let at = 12 + 4 * usize::try_from(index).ok()?;
    usize::try_from(read_u32(data, at)?).ok()
}

fn read_u16(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(data.get(at..at + 2)?.try_into().ok()?))
}

fn read_u32(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

/// The most tables a face may have; OpenType registers about 60.
const MAX_TABLES: usize = 256;

/// The tables of the font whose table directory is at `offset`, if they
/// are within limits: a crafted directory could name the whole file
/// thousands of times (SPEC §14.3). Together they may take twice the file,
/// since a few fonts give one table two tags.
fn read_tables(data: &[u8], offset: usize) -> Option<Vec<([u8; 4], Vec<u8>)>> {
    let count = usize::from(read_u16(data, offset + 4)?);
    if count > MAX_TABLES {
        return None;
    }
    let mut left = data.len().saturating_mul(2);
    (0..count)
        .map(|i| {
            let record = offset + 12 + 16 * i;
            let tag: [u8; 4] = data.get(record..record + 4)?.try_into().ok()?;
            let start = usize::try_from(read_u32(data, record + 8)?).ok()?;
            let len = usize::try_from(read_u32(data, record + 12)?).ok()?;
            left = left.checked_sub(len)?;
            Some((tag, data.get(start..start.checked_add(len)?)?.to_vec()))
        })
        .collect()
}

/// The checksum of a table, as the table directory records it.
fn checksum(data: &[u8]) -> u32 {
    data.chunks(4).fold(0u32, |sum, chunk| {
        let mut word = [0u8; 4];
        word[..chunk.len()].copy_from_slice(chunk);
        sum.wrapping_add(u32::from_be_bytes(word))
    })
}

/// A font of these tables, sorted by tag, with its checksums and the
/// `head` table's checksum adjustment.
fn assemble(flavor: &[u8], mut tables: Vec<([u8; 4], Vec<u8>)>) -> Vec<u8> {
    tables.sort_by_key(|(tag, _)| *tag);
    let count = u16::try_from(tables.len()).unwrap_or(u16::MAX);
    let mut selector = 0u16;
    while (2u32 << selector) <= u32::from(count) {
        selector += 1;
    }
    let range = (1u16 << selector) * 16;
    let mut out = Vec::new();
    out.extend_from_slice(flavor);
    out.extend_from_slice(&count.to_be_bytes());
    out.extend_from_slice(&range.to_be_bytes());
    out.extend_from_slice(&selector.to_be_bytes());
    out.extend_from_slice(&(count * 16 - range).to_be_bytes());
    let mut offset = 12 + 16 * tables.len();
    let mut adjustment = None;
    for (tag, data) in &mut tables {
        if tag == b"head" && data.len() >= 12 {
            data[8..12].fill(0);
            adjustment = Some(offset + 8);
        }
        out.extend_from_slice(tag);
        out.extend_from_slice(&checksum(data).to_be_bytes());
        out.extend_from_slice(&u32::try_from(offset).unwrap_or(0).to_be_bytes());
        out.extend_from_slice(&u32::try_from(data.len()).unwrap_or(0).to_be_bytes());
        offset += data.len().next_multiple_of(4);
    }
    for (_, data) in &tables {
        out.extend_from_slice(data);
        out.resize(out.len().next_multiple_of(4), 0);
    }
    if let Some(at) = adjustment {
        let value = 0xB1B0_AFBAu32.wrapping_sub(checksum(&out));
        out[at..at + 4].copy_from_slice(&value.to_be_bytes());
    }
    out
}

/// A `name` table that names the face `family` in `style`, in Windows
/// English records, keeping its copyright, trademark, manufacturer,
/// licence and PostScript name.
fn name_table(face: &FontRef<'_>, family: &str, style: OfficeStyle) -> Vec<u8> {
    let own = |id: StringId| -> Option<String> {
        let text = face.localized_strings(id).english_or_first()?.to_string();
        (!text.is_empty()).then_some(text)
    };
    let subfamily = style.subfamily();
    let full = if style == OfficeStyle::Regular {
        family.to_owned()
    } else {
        format!("{family} {subfamily}")
    };
    let postscript = own(StringId::POSTSCRIPT_NAME)
        .unwrap_or_else(|| full.chars().filter(|c| c.is_ascii_alphanumeric()).collect());
    let mut records: Vec<(u16, String)> = Vec::new();
    for (id, text) in [
        (0, own(StringId::COPYRIGHT_NOTICE)),
        (1, Some(family.to_owned())),
        (2, Some(subfamily.to_owned())),
        (3, Some(format!("{postscript};{full}"))),
        (4, Some(full.clone())),
        (5, own(StringId::VERSION_STRING)),
        (6, Some(postscript.clone())),
        (7, own(StringId::TRADEMARK)),
        (8, own(StringId::MANUFACTURER)),
        (13, own(StringId::LICENSE_DESCRIPTION)),
        (14, own(StringId::LICENSE_URL)),
    ] {
        if let Some(text) = text {
            records.push((id, text));
        }
    }
    // Strings within the 64 KB the table's offsets reach: each cut to whole
    // UTF-16 units, and a record that would not fit left out.
    let mut used = 0usize;
    let (records, strings): (Vec<(u16, String)>, Vec<Vec<u8>>) = records
        .into_iter()
        .filter_map(|(id, text)| {
            let mut bytes: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
            bytes.truncate(0x7FFE);
            if used + bytes.len() > 0xFFFF {
                return None;
            }
            used += bytes.len();
            Some(((id, text), bytes))
        })
        .unzip();
    let count = u16::try_from(records.len()).unwrap_or(0);
    let mut out = Vec::new();
    let push16 = |out: &mut Vec<u8>, v: u16| out.extend_from_slice(&v.to_be_bytes());
    push16(&mut out, 0);
    push16(&mut out, count);
    push16(&mut out, 6 + 12 * count);
    let mut offset = 0usize;
    for ((id, _), bytes) in records.iter().zip(&strings) {
        let len = bytes.len();
        for v in [3, 1, 0x409, *id] {
            push16(&mut out, v);
        }
        push16(&mut out, u16::try_from(len).unwrap_or(u16::MAX));
        push16(&mut out, u16::try_from(offset).unwrap_or(u16::MAX));
        offset += len;
    }
    for bytes in &strings {
        out.extend_from_slice(bytes);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bundled;
    use skrifa::raw::TableProvider;

    fn bundled_face(postscript: &str) -> Font {
        bundled()
            .iter()
            .flat_map(|file| file.faces().map(<[Font]>::to_vec).unwrap_or_default())
            .find(|f| f.info().postscript_name == postscript)
            .expect("a bundled face")
    }

    /// A face reads back as a font with the family it is given, every
    /// character of its own, and the same bytes every time.
    #[test]
    fn faces_read_back() {
        for postscript in ["STIXTwoText-Regular", "STIXTwoMath-Regular"] {
            let font = bundled_face(postscript);
            let make = || office_face(&font, "Folio Test", OfficeStyle::Regular);
            let data = make().expect("embeddable");
            assert_eq!(make().as_ref(), Ok(&data));
            let read = FontRef::new(&data).expect("a font");
            let family = read
                .localized_strings(StringId::FAMILY_NAME)
                .english_or_first()
                .map(|s| s.to_string());
            assert_eq!(family.as_deref(), Some("Folio Test"));
            assert!(read.os2().is_ok());
            assert!(read.head().is_ok());
            assert!(read.hhea().is_ok());
            assert!(read.table_data(Tag::new(b"DSIG")).is_none());
            assert_eq!(checksum(&data), 0xB1B0_AFBA, "{postscript}");
            let whole = Font::new(crate::FontData::from(data), 0).expect("a font");
            assert_eq!(whole.coverage(), font.coverage(), "{postscript}");
        }
    }

    /// #1069: faces with CFF outlines are refused, whatever their licence,
    /// since Word and PowerPoint ignore them.
    #[test]
    fn cff_faces_are_refused() {
        for postscript in [
            "SourceSans3-Regular",
            "SourceSerif4-Bold",
            "NewCM10-Regular",
            "NewCMMath-Regular",
        ] {
            let font = bundled_face(postscript);
            assert_eq!(
                office_face(&font, "F", OfficeStyle::Regular),
                Err(EmbedError::Cff),
                "{postscript}"
            );
        }
    }

    /// A variable face is embedded as the static font of its default
    /// instance.
    #[test]
    fn variable_faces_are_made_static() {
        let stix = bundled_face("STIXTwoText-Italic");
        let mut tables = read_tables(stix.data(), 0).expect("tables");
        tables.extend(VARIATION_TABLES.map(|tag| (tag, vec![0; 4])));
        let variable = Font::new(
            crate::FontData::from(assemble(&stix.data()[..4], tables)),
            0,
        )
        .expect("a font");
        let make = |font| office_face(font, "Whole", OfficeStyle::Italic).expect("embeddable");
        assert_eq!(make(&variable), make(&stix));
    }

    /// A directory that names the file over and over, or has more tables
    /// than any font, is refused before anything is copied.
    #[test]
    fn crafted_table_directories_are_refused() {
        let font = |records: u16, len: u32| {
            let mut data = b"\x00\x01\x00\x00".to_vec();
            data.extend_from_slice(&records.to_be_bytes());
            data.extend_from_slice(&[0; 6]);
            for _ in 0..records {
                data.extend_from_slice(b"junk\0\0\0\0\0\0\0\0");
                data.extend_from_slice(&len.to_be_bytes());
            }
            data
        };
        assert!(read_tables(&font(2, 44), 0).is_some());
        assert!(read_tables(&font(3, 60), 0).is_none());
        assert!(read_tables(&font(257, 0), 0).is_none());
    }

    /// A face embedded in a slot of another weight takes the slot's
    /// weight and style bits.
    #[test]
    fn restyles_faces_for_their_slot() {
        let font = bundled_face("STIXTwoText-Regular");
        let face = office_face(&font, "F", OfficeStyle::BoldItalic).expect("embeddable");
        let read = FontRef::new(&face).expect("a font");
        let os2 = read.os2().unwrap();
        assert_eq!(os2.us_weight_class(), 700);
        assert_eq!(os2.fs_selection().bits() & 0x61, 0x21);
        assert_eq!(read.head().unwrap().mac_style().bits() & 3, 3);
    }

    #[test]
    fn styles_by_weight() {
        assert_eq!(OfficeStyle::of(400, false), OfficeStyle::Regular);
        assert_eq!(OfficeStyle::of(700, true), OfficeStyle::BoldItalic);
        assert_eq!(OfficeStyle::of(600, false), OfficeStyle::Bold);
        assert_eq!(OfficeStyle::of(500, true), OfficeStyle::Italic);
    }
}
