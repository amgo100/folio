//! Fields (SPEC §11.2): `SEQ`, `STYLEREF`, `REF`, `PAGEREF`, `PAGE` and
//! `TOC`, each written as Word writes a complex field, with the result
//! Folio computed cached in it, so the document shows Folio's numbers
//! until Word updates its fields.
//!
//! The numbering of figures, tables and equations (#107) and
//! cross-references and contents (#108) are written with [`Field`] and
//! [`write_field`]; [`seq`] and [`chapter_number`] give the instructions
//! of numbers.

use crate::provenance::ProvenanceId;
use crate::xml::XmlWriter;

use super::body::write_run;
use super::styles::RunFormat;

/// A complex field: its instruction (`SEQ Figure \* ARABIC`, `PAGEREF
/// _Ref1 \h`) and its cached result.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Field {
    /// The instruction, without the spaces Word puts around it.
    pub instruction: String,
    /// The result Folio computed, which Word shows until it updates the
    /// field.
    pub result: String,
    /// The formatting of the instruction's and the result's runs beyond
    /// their paragraph's style.
    pub format: RunFormat,
    /// Where the result comes from (SPEC §6.4).
    pub provenance: ProvenanceId,
}

/// Writes a complex field: a run that begins it, a run of its
/// instruction, a run that separates it, its result's runs and a run that
/// ends it, each in `format`.
pub fn write_field(w: &mut XmlWriter, instruction: &str, result: &str, format: &RunFormat) {
    let char_run = |w: &mut XmlWriter, kind: &str| {
        w.start("w:r", &[]);
        format.write(w, None);
        w.empty("w:fldChar", &[("w:fldCharType", kind)]);
        w.end("w:r");
    };
    char_run(w, "begin");
    w.start("w:r", &[]);
    format.write(w, None);
    w.text_element(
        "w:instrText",
        &[("xml:space", "preserve")],
        &format!(" {} ", instruction.trim()),
    );
    w.end("w:r");
    char_run(w, "separate");
    if !result.is_empty() {
        write_run(w, result, format);
    }
    char_run(w, "end");
}

/// The instruction of a `SEQ` field (SPEC §11.2): the sequence
/// `identifier` (`Figure`, `Table`, `Equation`), its number in `format`,
/// restarted at each paragraph of the outline level `chapter` (from 1)
/// where the number follows a chapter's (`\s 1`), and reset to `reset`
/// where a numbering group leaves a gap before it (`\r 4`).
pub fn seq(
    identifier: &str,
    format: super::numbering::NumFormat,
    chapter: Option<u8>,
    reset: Option<u64>,
) -> String {
    let mut out = format!("SEQ {identifier}");
    if let Some(switch) = format.field_switch() {
        out.push_str(&format!(" \\* {switch}"));
    }
    if let Some(reset) = reset {
        out.push_str(&format!(" \\r {reset}"));
    }
    if let Some(level) = chapter {
        out.push_str(&format!(" \\s {}", level.clamp(1, 9)));
    }
    out
}

/// The instruction of a `STYLEREF` field that shows the number of the
/// nearest paragraph before it in the heading of outline level `level`
/// (from 1): a chapter number (`STYLEREF 1 \s`).
pub fn chapter_number(level: u8) -> String {
    format!("STYLEREF {} \\s", level.clamp(1, 9))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::docx::NumFormat;

    #[test]
    fn sequences_as_the_fixture_writes_them() {
        assert_eq!(
            seq("Figure", NumFormat::Decimal, Some(1), Some(4)),
            "SEQ Figure \\* ARABIC \\r 4 \\s 1"
        );
        assert_eq!(
            seq("Table", NumFormat::Decimal, None, None),
            "SEQ Table \\* ARABIC"
        );
        assert_eq!(
            seq("Figure", NumFormat::LowerRoman, None, None),
            "SEQ Figure \\* roman"
        );
        assert_eq!(chapter_number(1), "STYLEREF 1 \\s");
    }

    #[test]
    fn a_field_caches_its_result() {
        let mut w = XmlWriter::new();
        write_field(&mut w, "PAGE", "4", &RunFormat::default());
        let xml = String::from_utf8(w.finish()).unwrap();
        let begin = xml.find("begin").unwrap();
        let instr = xml.find("> PAGE <").unwrap();
        let separate = xml.find("separate").unwrap();
        let result = xml.find(">4<").unwrap();
        let end = xml.find("\"end\"").unwrap();
        assert!(begin < instr && instr < separate && separate < result && result < end);
    }
}
