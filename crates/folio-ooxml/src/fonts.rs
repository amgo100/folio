//! Embedded fonts in DOCX and PPTX (SPEC §2.5, §11.2, §11.3).
//!
//! The caller gives the families a file uses, each with the faces to embed
//! in it, if any ([`OfficeFont`]); the faces are font files ready to embed
//! (`folio_fonts::office_face`). This module writes them as each format
//! keeps them, and reports every family in the export report, embedded or
//! needed by the recipients:
//!
//! - **DOCX** (ECMA-376 Part 1 §17.8): `fontTable.xml`, with a `w:font` per
//!   family and its faces as `w:embedRegular`, `w:embedBold`,
//!   `w:embedItalic` and `w:embedBoldItalic`, each an obfuscated font part
//!   in `word/fonts/` with the `w:fontKey` it is obfuscated with
//!   (§17.8.1), and `w:embedTrueTypeFonts`, with `w:saveSubsetFonts` where
//!   a face is a subset, in the settings ([`docx_settings`]).
//! - **PPTX** (§19.2.1.9): `p:embeddedFontLst` in `presentation.xml`, a
//!   `p:embeddedFont` per family with its faces as `p:regular`, `p:bold`,
//!   `p:italic` and `p:boldItalic`, each a font part in `ppt/fonts/` in the
//!   Embedded OpenType form PowerPoint writes there (W3C EOT, version 2.1,
//!   uncompressed).
//!
//! Keys are derived from the faces' bytes, never drawn at random, so the
//! same faces give the same files (SPEC §2.4).

use crate::opc::{Error, Package, PartId, RelId};
use crate::report::ExportReport;
use crate::xml::XmlWriter;

/// The relationship to an embedded font (ECMA-376 Part 1 §15.2.13).
pub const FONT_REL: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/font";
/// The relationship from a Word document to its font table.
pub const FONT_TABLE_REL: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/fontTable";
/// The content type of a Word font table.
pub const FONT_TABLE: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.fontTable+xml";
/// The content type of an obfuscated font in a Word document.
pub const OBFUSCATED_FONT: &str = "application/vnd.openxmlformats-officedocument.obfuscatedFont";
/// The content type of a font in a presentation, as PowerPoint writes it.
pub const FONT_DATA: &str = "application/x-fontdata";

/// Which of a family's four faces a face is.
#[derive(Debug, Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FaceSlot {
    /// Regular.
    Regular,
    /// Bold.
    Bold,
    /// Italic.
    Italic,
    /// Bold italic.
    BoldItalic,
}

impl FaceSlot {
    fn docx(self) -> &'static str {
        match self {
            Self::Regular => "w:embedRegular",
            Self::Bold => "w:embedBold",
            Self::Italic => "w:embedItalic",
            Self::BoldItalic => "w:embedBoldItalic",
        }
    }

    fn pptx(self) -> &'static str {
        match self {
            Self::Regular => "p:regular",
            Self::Bold => "p:bold",
            Self::Italic => "p:italic",
            Self::BoldItalic => "p:boldItalic",
        }
    }
}

/// A face to embed: an OpenType font of one face.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EmbeddedFace {
    /// Which face of its family it is.
    pub slot: FaceSlot,
    /// The font file.
    pub data: Vec<u8>,
    /// Whether it holds only the glyphs the file uses.
    pub subset: bool,
}

/// A family a file uses, with the faces embedded for it: none where the
/// file does not embed it, when recipients need it installed.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct OfficeFont {
    /// The family, as the file's runs and theme name it.
    pub family: String,
    /// Its embedded faces, at most one per slot, in slot order.
    pub faces: Vec<EmbeddedFace>,
    /// Whether a face of it that the text is set in is not among
    /// [`Self::faces`], such as a CFF face (#1069), so that recipients
    /// need the family installed even where other faces are embedded.
    pub incomplete: bool,
}

impl OfficeFont {
    /// Whether any face of it is embedded.
    pub fn embedded(&self) -> bool {
        !self.faces.is_empty()
    }
}

/// Reports each family as embedded, or needed where no face of it is
/// embedded or a face the text uses is not.
pub fn report(fonts: &[OfficeFont], report: &mut ExportReport) {
    for font in fonts {
        report.font(&font.family, font.embedded() && !font.incomplete);
    }
}

/// Whether any face is embedded.
pub fn any_embedded(fonts: &[OfficeFont]) -> bool {
    fonts.iter().any(OfficeFont::embedded)
}

/// FNV-1a over `data`, from `seed`.
fn fnv(seed: u64, data: &[u8]) -> u64 {
    data.iter().fold(seed, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01B3)
    })
}

/// The 16 bytes of a face's key, from its bytes and its place.
fn key_bytes(family: &str, slot: FaceSlot, data: &[u8]) -> [u8; 16] {
    let mut seeded = Vec::with_capacity(family.len() + 1);
    seeded.extend_from_slice(family.as_bytes());
    seeded.push(slot as u8);
    let a = fnv(fnv(0xCBF2_9CE4_8422_2325, &seeded), data);
    let b = fnv(fnv(0x6C62_272E_07BB_0142, data), &seeded);
    let mut key = [0u8; 16];
    key[..8].copy_from_slice(&a.to_be_bytes());
    key[8..].copy_from_slice(&b.to_be_bytes());
    // A version 4 GUID's form, though no part of it is random.
    key[6] = (key[6] & 0x0F) | 0x40;
    key[8] = (key[8] & 0x3F) | 0x80;
    key
}

/// The key as `w:fontKey` writes it: `{XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX}`.
fn guid(key: &[u8; 16]) -> String {
    let hex: String = key.iter().map(|b| format!("{b:02X}")).collect();
    format!(
        "{{{}-{}-{}-{}-{}}}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

/// Obfuscates a font with a `w:fontKey` (ECMA-376 Part 1 §17.8.1): its
/// first 32 bytes XORed with the key's 16 bytes, read from the last hex
/// pair of the GUID to the first. Obfuscating twice gives the font back.
pub fn obfuscate(data: &[u8], font_key: &str) -> Vec<u8> {
    let hex: Vec<u8> = font_key
        .chars()
        .filter_map(|c| c.to_digit(16))
        .map(|d| d as u8)
        .collect();
    let mut out = data.to_vec();
    if hex.len() != 32 {
        return out;
    }
    let bytes: Vec<u8> = hex.chunks(2).map(|p| p[0] * 16 + p[1]).rev().collect();
    for (i, byte) in out.iter_mut().take(32).enumerate() {
        *byte ^= bytes[i % 16];
    }
    out
}

/// `fontTable.xml` of a Word document and its font parts, related to the
/// document, where any family's faces are embedded. Families without
/// embedded faces are left to Word.
pub fn add_docx(pkg: &mut Package, document: PartId, fonts: &[OfficeFont]) -> Result<(), Error> {
    if !any_embedded(fonts) {
        return Ok(());
    }
    let table = pkg.add_part("/word/fontTable.xml", FONT_TABLE, Vec::new())?;
    pkg.relate(document, FONT_TABLE_REL, table);
    let mut w = XmlWriter::new();
    w.start(
        "w:fonts",
        &[
            ("xmlns:w", crate::ns::WORDML),
            ("xmlns:r", crate::opc::rel_type::NAMESPACE),
        ],
    );
    let mut n = 0;
    for font in fonts.iter().filter(|f| f.embedded()) {
        w.start("w:font", &[("w:name", &font.family)]);
        w.empty("w:charset", &[("w:val", "00")]);
        w.empty("w:family", &[("w:val", "auto")]);
        w.empty("w:pitch", &[("w:val", "variable")]);
        let mut faces: Vec<&EmbeddedFace> = font.faces.iter().collect();
        faces.sort_by_key(|f| f.slot);
        for face in faces {
            n += 1;
            let key = guid(&key_bytes(&font.family, face.slot, &face.data));
            let part = pkg.add_part(
                &format!("/word/fonts/font{n}.odttf"),
                OBFUSCATED_FONT,
                obfuscate(&face.data, &key),
            )?;
            let rel = pkg.relate(table, FONT_REL, part);
            let mut attrs = vec![("r:id", rel.as_str()), ("w:fontKey", key.as_str())];
            if face.subset {
                attrs.push(("w:subsetted", "1"));
            }
            w.empty(face.slot.docx(), &attrs);
        }
        w.end("w:font");
    }
    w.end("w:fonts");
    pkg.set_data(table, w.finish());
    Ok(())
}

/// Writes the settings that make Word keep a document's embedded fonts
/// (`w:embedTrueTypeFonts`, `w:saveSubsetFonts`): the first children of
/// `w:settings` that a Folio document writes.
pub fn docx_settings(w: &mut XmlWriter, fonts: &[OfficeFont]) {
    if any_embedded(fonts) {
        w.empty("w:embedTrueTypeFonts", &[]);
        if fonts.iter().flat_map(|f| &f.faces).any(|f| f.subset) {
            w.empty("w:saveSubsetFonts", &[]);
        }
    }
}

/// The font parts of a presentation, related to it, with the relationship
/// of each face of each embedded family, in order.
pub fn add_pptx(
    pkg: &mut Package,
    presentation: PartId,
    fonts: &[OfficeFont],
) -> Result<Vec<Vec<(FaceSlot, RelId)>>, Error> {
    let mut n = 0;
    let mut out = Vec::new();
    for font in fonts.iter().filter(|f| f.embedded()) {
        let mut faces: Vec<&EmbeddedFace> = font.faces.iter().collect();
        faces.sort_by_key(|f| f.slot);
        let mut rels = Vec::new();
        for face in faces {
            n += 1;
            let part = pkg.add_part(
                &format!("/ppt/fonts/font{n}.fntdata"),
                FONT_DATA,
                eot(&face.data, &font.family, face.slot, face.subset),
            )?;
            rels.push((face.slot, pkg.relate(presentation, FONT_REL, part)));
        }
        out.push(rels);
    }
    Ok(out)
}

/// Writes `p:embeddedFontLst` for the relationships [`add_pptx`] made,
/// where there are any: after `p:notesSz` in `p:presentation`.
pub fn pptx_list(w: &mut XmlWriter, fonts: &[OfficeFont], rels: &[Vec<(FaceSlot, RelId)>]) {
    if rels.is_empty() {
        return;
    }
    w.start("p:embeddedFontLst", &[]);
    for (font, rels) in fonts.iter().filter(|f| f.embedded()).zip(rels) {
        w.start("p:embeddedFont", &[]);
        w.empty(
            "p:font",
            &[
                ("typeface", &font.family),
                ("pitchFamily", "2"),
                ("charset", "0"),
            ],
        );
        for (slot, rel) in rels {
            w.empty(slot.pptx(), &[("r:id", rel.as_str())]);
        }
        w.end("p:embeddedFont");
    }
    w.end("p:embeddedFontLst");
}

/// The bytes of table `tag` of a single-face OpenType font, if it has it.
fn table<'a>(font: &'a [u8], tag: &[u8; 4]) -> Option<&'a [u8]> {
    let count = usize::from(u16::from_be_bytes(font.get(4..6)?.try_into().ok()?));
    (0..count).find_map(|i| {
        let record = font.get(12 + 16 * i..28 + 16 * i)?;
        if &record[..4] != tag {
            return None;
        }
        let offset = u32::from_be_bytes(record[8..12].try_into().ok()?) as usize;
        let len = u32::from_be_bytes(record[12..16].try_into().ok()?) as usize;
        font.get(offset..offset.checked_add(len)?)
    })
}

/// The Windows (Unicode) string of name `id` of a font's `name` table.
fn name_string(font: &[u8], id: u16) -> Option<String> {
    let name = table(font, b"name")?;
    let be16 = |at: usize| Some(u16::from_be_bytes(name.get(at..at + 2)?.try_into().ok()?));
    let count = usize::from(be16(2)?);
    let storage = usize::from(be16(4)?);
    (0..count).find_map(|i| {
        let record = 6 + 12 * i;
        if be16(record)? != 3 || be16(record + 6)? != id {
            return None;
        }
        let len = usize::from(be16(record + 8)?);
        let start = storage + usize::from(be16(record + 10)?);
        let bytes = name.get(start..start + len)?;
        let units: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|p| u16::from_be_bytes([p[0], p[1]]))
            .collect();
        String::from_utf16(&units).ok()
    })
}

/// A font in the Embedded OpenType form, version 2.1 without compression
/// or root strings (W3C Member Submission, EOT), as PowerPoint stores
/// embedded fonts: a header of the font's names and classification, in
/// little-endian order, then the font. A subset carries the
/// `TTEMBED_SUBSET` flag.
pub fn eot(font: &[u8], family: &str, slot: FaceSlot, subset: bool) -> Vec<u8> {
    let os2 = table(font, b"OS/2").unwrap_or_default();
    let head = table(font, b"head").unwrap_or_default();
    let be16 = |data: &[u8], at: usize| {
        data.get(at..at + 2)
            .map_or(0, |b| u16::from_be_bytes([b[0], b[1]]))
    };
    let be32 = |data: &[u8], at: usize| {
        data.get(at..at + 4)
            .map_or(0, |b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    };
    let style = match slot {
        FaceSlot::Regular => "Regular",
        FaceSlot::Bold => "Bold",
        FaceSlot::Italic => "Italic",
        FaceSlot::BoldItalic => "Bold Italic",
    };
    let full = if slot == FaceSlot::Regular {
        family.to_owned()
    } else {
        format!("{family} {style}")
    };
    let utf16 = |s: &str| -> Vec<u8> { s.encode_utf16().flat_map(u16::to_le_bytes).collect() };

    let mut h = Vec::new();
    h.extend_from_slice(&[0; 4]); // EOTSize, set below.
    h.extend_from_slice(&u32::try_from(font.len()).unwrap_or(0).to_le_bytes());
    h.extend_from_slice(&0x0002_0001u32.to_le_bytes());
    // Flags: `TTEMBED_SUBSET` for a subset, and no compression.
    h.extend_from_slice(&u32::from(subset).to_le_bytes());
    let mut panose = [0u8; 10];
    if let Some(p) = os2.get(32..42) {
        panose.copy_from_slice(p);
    }
    h.extend_from_slice(&panose);
    h.push(1); // DEFAULT_CHARSET
    h.push(u8::from(matches!(
        slot,
        FaceSlot::Italic | FaceSlot::BoldItalic
    )));
    h.extend_from_slice(&u32::from(be16(os2, 4)).to_le_bytes());
    h.extend_from_slice(&be16(os2, 8).to_le_bytes());
    h.extend_from_slice(&0x504Cu16.to_le_bytes());
    for at in [42, 46, 50, 54] {
        h.extend_from_slice(&be32(os2, at).to_le_bytes());
    }
    for at in [78, 82] {
        h.extend_from_slice(&be32(os2, at).to_le_bytes());
    }
    h.extend_from_slice(&be32(head, 8).to_le_bytes());
    h.extend_from_slice(&[0; 16]); // Reserved1–4.
    let version = name_string(font, 5).unwrap_or_else(|| "Version 1.0".to_owned());
    for name in [family, style, &version, &full] {
        h.extend_from_slice(&0u16.to_le_bytes()); // Padding.
        let bytes = utf16(name);
        h.extend_from_slice(&u16::try_from(bytes.len()).unwrap_or(0).to_le_bytes());
        h.extend_from_slice(&bytes);
    }
    h.extend_from_slice(&0u16.to_le_bytes()); // Padding5.
    h.extend_from_slice(&0u16.to_le_bytes()); // RootStringSize.
    h.extend_from_slice(font);
    let size = u32::try_from(h.len()).unwrap_or(0).to_le_bytes();
    h[..4].copy_from_slice(&size);
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The example of ECMA-376 Part 1 §17.8.1: the key's bytes are read
    /// from its last hex pair to its first, and obfuscating twice gives
    /// the font back.
    #[test]
    fn obfuscates_as_word_does() {
        let key = "{00112233-4455-6677-8899-AABBCCDDEEFF}";
        let data: Vec<u8> = (0..40).collect();
        let out = obfuscate(&data, key);
        assert_eq!(out[0], 0xFF);
        assert_eq!(out[1], 1 ^ 0xEE);
        assert_eq!(out[15], 15, "the first byte of the GUID, 0x00");
        assert_eq!(out[16], 16 ^ 0xFF);
        assert_eq!(&out[32..], &data[32..]);
        assert_eq!(obfuscate(&out, key), data);
    }

    /// #1069: a family is reported as embedded only where every face its
    /// text uses is; one with a face left out, such as a CFF face, is a
    /// font recipients need.
    #[test]
    fn reports_partly_embedded_families_as_needed() {
        let face = EmbeddedFace {
            slot: FaceSlot::Regular,
            data: b"font".to_vec(),
            subset: true,
        };
        let font = |family: &str, faces: Vec<EmbeddedFace>, incomplete| OfficeFont {
            family: family.to_owned(),
            faces,
            incomplete,
        };
        let mut out = ExportReport::default();
        report(
            &[
                font("Whole", vec![face.clone()], false),
                font("Part", vec![face], true),
                font("None", Vec::new(), true),
            ],
            &mut out,
        );
        assert_eq!(out.fonts_needed().collect::<Vec<_>>(), ["Part", "None"]);
    }

    /// Keys depend on the face alone, and look like GUIDs.
    #[test]
    fn derives_keys() {
        let a = guid(&key_bytes("A", FaceSlot::Regular, b"font"));
        assert_eq!(a, guid(&key_bytes("A", FaceSlot::Regular, b"font")));
        assert_ne!(a, guid(&key_bytes("A", FaceSlot::Bold, b"font")));
        assert_ne!(a, guid(&key_bytes("A", FaceSlot::Regular, b"fonts")));
        assert_eq!(a.len(), 38);
        assert_eq!(&a[15..16], "4");
    }

    /// The EOT header ends with the font, and gives its total size.
    #[test]
    fn wraps_eot() {
        let font = b"\x00\x01\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00".to_vec();
        let out = eot(&font, "Fam", FaceSlot::Bold, true);
        assert_eq!(&out[12..16], &1u32.to_le_bytes());
        assert_eq!(
            u32::from_le_bytes(out[..4].try_into().unwrap()) as usize,
            out.len()
        );
        assert!(out.ends_with(&font));
        assert_eq!(&out[34..36], &0x504Cu16.to_le_bytes());
    }
}
