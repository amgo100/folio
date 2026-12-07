//! Faces made ready for embedding in DOCX and PPTX files (SPEC §2.5): a
//! subset of the glyphs a document's text uses, made with `subsetter`, as a
//! font that Word, PowerPoint and LibreOffice can install for the document,
//! or the whole face where its licence forbids subsetting.
//!
//! Only faces with TrueType outlines are subset. `subsetter` turns a CFF
//! face into a CID-keyed one, which FreeType draws but which LibreOffice
//! 24.2 draws as black polygons when it exports the document to PDF; a CFF
//! face is embedded whole, name-keyed as it was, which every reader tried
//! draws.
//!
//! `subsetter` makes subsets for PDF, which maps characters to glyphs
//! itself: it drops `cmap` and `OS/2`. An Office application installs an
//! embedded font as a font of the system, so this module puts back a
//! `cmap` of the subset's characters and the face's `OS/2`. It also gives
//! the face the family name the document writes, which can differ from the
//! file's own (`NewComputerModern10` for New Computer Modern), so that the
//! application finds it by that name; the copyright and licence notices are
//! kept.
//!
//! The output is a function of the face's bytes, the characters and the
//! names alone, so the same inputs give the same bytes (SPEC §2.4).

use skrifa::raw::types::Tag;
use skrifa::{FontRef, MetadataProvider, string::StringId};
use subsetter::GlyphRemapper;

use crate::{Font, Permission};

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
    /// It could not be subset or read: the reason.
    Malformed(String),
}

impl std::fmt::Display for EmbedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Restricted => f.write_str("its licence forbids embedding it"),
            Self::Malformed(reason) => write!(f, "it cannot be read for embedding: {reason}"),
        }
    }
}

impl std::error::Error for EmbedError {}

/// A face ready to embed in an Office document.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct OfficeFace {
    /// The font file: an OpenType font of one face.
    pub data: Vec<u8>,
    /// Whether it is a subset, rather than the whole face.
    pub subset: bool,
    /// Whether its outlines are TrueType (`glyf`), rather than CFF.
    pub truetype: bool,
    /// Whether its licence allows only previewing and printing the
    /// documents it is embedded in.
    pub preview_only: bool,
}

/// Makes `font` ready to embed in an Office document as the face of
/// `style` in `family`, with the glyphs of `chars`: a subset of a TrueType
/// face whose licence allows subsetting, else the whole face. Fonts whose
/// licence forbids embedding are refused, as are faces that only allow
/// their bitmaps.
pub fn office_face(
    font: &Font,
    chars: &[char],
    family: &str,
    style: OfficeStyle,
) -> Result<OfficeFace, EmbedError> {
    let embedding = font.info().embedding;
    if !embedding.allows_embedding() {
        return Err(EmbedError::Restricted);
    }
    let face = font.font_ref();
    let malformed = |what: &str| EmbedError::Malformed(what.to_owned());
    let os2 = face
        .table_data(Tag::new(b"OS/2"))
        .map(|d| d.as_bytes().to_vec())
        .ok_or_else(|| malformed("it has no OS/2 table"))?;
    let name = name_table(&face, family, style);

    let truetype = face.table_data(Tag::new(b"glyf")).is_some();
    let (data, subset) = if embedding.subsetting && truetype {
        let mut mapped: Vec<(u32, u16)> = chars
            .iter()
            .filter_map(|&c| {
                let glyph = face.charmap().map(c)?.to_u32();
                Some((u32::from(c), u16::try_from(glyph).ok()?))
            })
            .collect();
        mapped.sort_unstable();
        mapped.dedup();
        let glyphs: Vec<u16> = mapped.iter().map(|&(_, g)| g).collect();
        let remapper = GlyphRemapper::new_from_glyphs_sorted(&glyphs);
        let data: &[u8] = font.data();
        let sub = subsetter::subset(data, font.index(), &remapper)
            .map_err(|e| EmbedError::Malformed(e.to_string()))?;
        let mut tables =
            read_tables(&sub, 0).ok_or_else(|| malformed("the subset is unreadable"))?;
        let cmap: Vec<(u32, u16)> = mapped
            .iter()
            .filter_map(|&(c, g)| Some((c, remapper.get(g)?)))
            .collect();
        tables.retain(|(tag, _)| !matches!(tag, b"cmap" | b"OS/2" | b"name"));
        tables.push((*b"cmap", cmap_table(&cmap)));
        tables.push((*b"OS/2", os2_with_range(os2, &cmap)));
        tables.push((*b"name", name));
        (assemble(&sub[..4], tables), true)
    } else {
        // The whole face, out of its collection where it is in one.
        let data: &[u8] = font.data();
        let offset = face_offset(data, font.index()).ok_or_else(|| malformed("bad collection"))?;
        let mut tables =
            read_tables(data, offset).ok_or_else(|| malformed("the face is unreadable"))?;
        tables.retain(|(tag, _)| tag != b"name" && tag != b"DSIG");
        tables.push((*b"name", name));
        let flavor = data
            .get(offset..offset + 4)
            .ok_or_else(|| malformed("the face is unreadable"))?;
        (assemble(flavor, tables), false)
    };
    Ok(OfficeFace {
        data,
        subset,
        truetype,
        preview_only: embedding.permission == Permission::PreviewAndPrint,
    })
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

/// The tables of the font whose table directory is at `offset`.
fn read_tables(data: &[u8], offset: usize) -> Option<Vec<([u8; 4], Vec<u8>)>> {
    let count = usize::from(read_u16(data, offset + 4)?);
    (0..count)
        .map(|i| {
            let record = offset + 12 + 16 * i;
            let tag: [u8; 4] = data.get(record..record + 4)?.try_into().ok()?;
            let start = usize::try_from(read_u32(data, record + 8)?).ok()?;
            let len = usize::try_from(read_u32(data, record + 12)?).ok()?;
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

/// Runs of consecutive characters with consecutive glyphs: the first
/// character, the last and the first glyph.
fn runs(map: &[(u32, u16)]) -> Vec<(u32, u32, u16)> {
    let mut runs: Vec<(u32, u32, u16)> = Vec::new();
    for &(c, g) in map {
        match runs.last_mut() {
            Some((first, last, glyph))
                if c == *last + 1 && u32::from(g) == u32::from(*glyph) + (c - *first) =>
            {
                *last = c;
            }
            _ => runs.push((c, c, g)),
        }
    }
    runs
}

/// A `cmap` of the characters of `map`, sorted, to their glyphs: format 4
/// for the Basic Multilingual Plane (Windows, Unicode BMP), and format 12
/// for all of them where any is beyond it (Windows, Unicode full).
fn cmap_table(map: &[(u32, u16)]) -> Vec<u8> {
    let bmp: Vec<(u32, u16)> = map.iter().copied().filter(|&(c, _)| c < 0xFFFF).collect();
    let mut segments = runs(&bmp);
    // The required last segment.
    segments.push((0xFFFF, 0xFFFF, 1));
    let mut format4 = Vec::new();
    let seg_count = u16::try_from(segments.len()).unwrap_or(u16::MAX);
    let mut selector = 0u16;
    while (2u32 << selector) <= u32::from(seg_count) {
        selector += 1;
    }
    let range = 2 * (1u16 << selector);
    let length = 16 + 8 * segments.len();
    let push16 = |out: &mut Vec<u8>, v: u16| out.extend_from_slice(&v.to_be_bytes());
    push16(&mut format4, 4);
    push16(&mut format4, u16::try_from(length).unwrap_or(u16::MAX));
    push16(&mut format4, 0);
    push16(&mut format4, seg_count * 2);
    push16(&mut format4, range);
    push16(&mut format4, selector);
    push16(&mut format4, seg_count * 2 - range);
    for &(_, last, _) in &segments {
        push16(&mut format4, u16::try_from(last).unwrap_or(u16::MAX));
    }
    push16(&mut format4, 0);
    for &(first, _, _) in &segments {
        push16(&mut format4, u16::try_from(first).unwrap_or(u16::MAX));
    }
    for &(first, _, glyph) in &segments {
        // `glyph = c + delta`, modulo 65,536.
        let delta = u32::from(glyph).wrapping_sub(first) as u16;
        push16(&mut format4, delta);
    }
    for _ in &segments {
        push16(&mut format4, 0);
    }

    let wide = map.iter().any(|&(c, _)| c > 0xFFFF);
    let mut format12 = Vec::new();
    if wide {
        let groups = runs(map);
        format12.extend_from_slice(&12u16.to_be_bytes());
        format12.extend_from_slice(&0u16.to_be_bytes());
        let len = u32::try_from(16 + 12 * groups.len()).unwrap_or(u32::MAX);
        format12.extend_from_slice(&len.to_be_bytes());
        format12.extend_from_slice(&0u32.to_be_bytes());
        let n = u32::try_from(groups.len()).unwrap_or(u32::MAX);
        format12.extend_from_slice(&n.to_be_bytes());
        for (first, last, glyph) in groups {
            format12.extend_from_slice(&first.to_be_bytes());
            format12.extend_from_slice(&last.to_be_bytes());
            format12.extend_from_slice(&u32::from(glyph).to_be_bytes());
        }
    }

    let tables: u16 = if wide { 2 } else { 1 };
    let header = 4 + 8 * u32::from(tables);
    let mut out = Vec::new();
    push16(&mut out, 0);
    push16(&mut out, tables);
    push16(&mut out, 3);
    push16(&mut out, 1);
    out.extend_from_slice(&header.to_be_bytes());
    if wide {
        push16(&mut out, 3);
        push16(&mut out, 10);
        let at = header + u32::try_from(format4.len()).unwrap_or(0);
        out.extend_from_slice(&at.to_be_bytes());
    }
    out.extend_from_slice(&format4);
    out.extend_from_slice(&format12);
    out
}

/// The face's `OS/2` table with its first and last characters those of
/// the subset.
fn os2_with_range(mut os2: Vec<u8>, map: &[(u32, u16)]) -> Vec<u8> {
    if os2.len() >= 68 {
        let clamp = |c: u32| u16::try_from(c.min(0xFFFF)).unwrap_or(u16::MAX);
        let first = map.first().map_or(0x20, |&(c, _)| clamp(c));
        let last = map.last().map_or(0x20, |&(c, _)| clamp(c));
        os2[64..66].copy_from_slice(&first.to_be_bytes());
        os2[66..68].copy_from_slice(&last.to_be_bytes());
    }
    os2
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
    let strings: Vec<Vec<u8>> = records
        .iter()
        .map(|(_, text)| text.encode_utf16().flat_map(u16::to_be_bytes).collect())
        .collect();
    let count = u16::try_from(records.len()).unwrap_or(0);
    let mut out = Vec::new();
    let push16 = |out: &mut Vec<u8>, v: u16| out.extend_from_slice(&v.to_be_bytes());
    push16(&mut out, 0);
    push16(&mut out, count);
    push16(&mut out, 6 + 12 * count);
    let mut offset = 0usize;
    for ((id, _), bytes) in records.iter().zip(&strings) {
        let len = bytes.len().min(0xFFFF);
        for v in [3, 1, 0x409, *id] {
            push16(&mut out, v);
        }
        push16(&mut out, u16::try_from(len).unwrap_or(u16::MAX));
        push16(&mut out, u16::try_from(offset).unwrap_or(u16::MAX));
        offset += len;
    }
    for bytes in &strings {
        out.extend_from_slice(&bytes[..bytes.len().min(0xFFFF)]);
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

    /// A face reads back as a font with the family it is given, its
    /// characters mapped to glyphs, a TrueType subset with nothing else,
    /// and the same bytes every time.
    #[test]
    fn faces_read_back() {
        for postscript in [
            "STIXTwoText-Regular",
            "SourceSerif4-Regular",
            "NewCM10-Regular",
        ] {
            let font = bundled_face(postscript);
            let chars: Vec<char> = "Hello, world! ≈ 9.81".chars().collect();
            let face =
                office_face(&font, &chars, "Folio Test", OfficeStyle::Regular).expect("embeddable");
            assert_eq!(face.subset, face.truetype, "{postscript}");
            if face.subset {
                assert!(face.data.len() < font.data().len() / 2, "{postscript}");
            }
            let again = office_face(&font, &chars, "Folio Test", OfficeStyle::Regular);
            assert_eq!(again.as_ref().map(|f| &f.data), Ok(&face.data));
            let read = FontRef::new(&face.data).expect("a font");
            let family = read
                .localized_strings(StringId::FAMILY_NAME)
                .english_or_first()
                .map(|s| s.to_string());
            assert_eq!(family.as_deref(), Some("Folio Test"));
            for c in chars.into_iter().filter(|&c| font.has_char(c)) {
                let glyph = read.charmap().map(c);
                assert!(glyph.is_some_and(|g| g.to_u32() != 0), "{postscript} {c:?}");
            }
            assert_eq!(read.charmap().map('Z').is_none(), face.subset);
            assert!(read.os2().is_ok());
            assert!(read.head().is_ok());
            assert!(read.hhea().is_ok());
            assert_eq!(checksum(&face.data), 0xB1B0_AFBA, "{postscript}");
        }
    }

    /// Characters beyond the Basic Multilingual Plane get a format 12
    /// subtable.
    #[test]
    fn maps_characters_beyond_the_bmp() {
        let font = bundled_face("STIXTwoMath-Regular");
        let chars = ['x', '𝑥'];
        let face = office_face(&font, &chars, "Math", OfficeStyle::Regular).expect("embeddable");
        let read = FontRef::new(&face.data).expect("a font");
        assert!(read.charmap().map('𝑥').is_some_and(|g| g.to_u32() != 0));
        assert!(read.charmap().map('x').is_some_and(|g| g.to_u32() != 0));
    }

    #[test]
    fn styles_by_weight() {
        assert_eq!(OfficeStyle::of(400, false), OfficeStyle::Regular);
        assert_eq!(OfficeStyle::of(700, true), OfficeStyle::BoldItalic);
        assert_eq!(OfficeStyle::of(600, false), OfficeStyle::Bold);
        assert_eq!(OfficeStyle::of(500, true), OfficeStyle::Italic);
    }
}
