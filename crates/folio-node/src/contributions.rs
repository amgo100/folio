//! What a project's components add to an editor's window (SPEC §3.2,
//! §12.4, #1563), computed for a build: [`Host::contributions`], the
//! status items with their values, the summary panels with their rows, the
//! commands and the variant roles (`folio::contributions`), as JSON.

use serde_json::Value;

use crate::host::{Host, HostResult, failed};

impl Host {
    /// What the components the project uses add to an editor's window for
    /// the build of `target`, `variant` and `version`, in language `lang`
    /// (English where none is given): `{ status: [{ component, name,
    /// label, value }], panels: [{ component, name, title, columns, rows:
    /// [{ element, depth, cells, location: { path, bytes: { start, end },
    /// start, end } }] }], commands: [{ component, name, label, action: {
    /// kind: "insert", entry } | { kind: "setField", element, field, value
    /// } }], roles: [{ component, variant, label, colour }] }`.
    pub fn contributions(
        &self,
        target: &str,
        variant: Option<&str>,
        version: Option<&str>,
        lang: Option<&str>,
    ) -> HostResult<Value> {
        let key = Host::build_key(variant, target, version)?;
        let found = folio::contributions::contributions(self.world(), &key, lang.unwrap_or("en"))
            .map_err(failed)?;
        Ok(serde_json::to_value(found).expect("contributions are JSON"))
    }
}

#[cfg(test)]
mod tests {
    use folio::store::MemoryStore;

    use super::*;

    const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \
                            \"0.0.0\"\n\n[components]\nexam = {}\n\n[variants.exam]\ntargets = \
                            [\"pdf\"]\n\n[variants.markscheme]\ntargets = [\"pdf\"]\n\n\
                            [numbering-groups.paper]\nvariants = [\"exam\", \"markscheme\"]\n\
                            shared-counters = [\"question\", \"part\"]\n";

    const MAIN: &str =
        "#question[\n  Lift.\n  #part(marks: 2)[Work.]\n  #part(marks: 3)[Power.]\n]\n";

    fn host() -> Host {
        let mut store = MemoryStore::from_files([
            ("folio.toml".to_owned(), MANIFEST.as_bytes().to_vec()),
            ("main.fol".to_owned(), MAIN.as_bytes().to_vec()),
        ]);
        crate::store::open(&mut store).unwrap()
    }

    #[test]
    fn the_exam_contributes_for_a_build() {
        let found = host()
            .contributions("pdf", Some("markscheme"), None, Some("en"))
            .unwrap();
        assert_eq!(found["status"][0]["label"], "Marks");
        assert_eq!(found["status"][0]["value"], "5");
        let rows = &found["panels"][0]["rows"];
        assert_eq!(
            rows[0]["cells"],
            serde_json::json!(["1", "Lift. Work. Power.", "5"])
        );
        assert_eq!(rows[2]["depth"], 1);
        assert_eq!(rows[2]["location"]["path"], "main.fol");
        let at = rows[2]["location"]["bytes"]["start"].as_u64().unwrap() as usize;
        assert!(MAIN[at..].starts_with("part(marks: 3)"), "{}", &MAIN[at..]);
        assert_eq!(found["commands"][0]["action"]["kind"], "insert");
        assert_eq!(found["roles"][1]["colour"], "#b4540a");
        assert!(
            host()
                .contributions("pdf", Some("nope!"), None, None)
                .is_err()
        );
    }
}
