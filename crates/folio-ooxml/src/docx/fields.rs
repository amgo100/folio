//! Fields (SPEC §11.2): `SEQ`, `STYLEREF`, `REF`, `PAGEREF`, `PAGE` and
//! `TOC`, each written as Word writes a complex field, with the result
//! Folio computed cached in it, so the document shows Folio's numbers
//! until Word updates its fields.
//!
//! The numbering of figures and equations (#107) and cross-references and
//! contents (#108) are written with [`Field`] and [`write_field`].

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

#[cfg(test)]
mod tests {
    use super::*;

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
