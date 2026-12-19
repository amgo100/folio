//! The DOCX outline of a variant for an editor's target views (SPEC §12.4,
//! #153; `folio::docx_outline`), as a plain JSON value with byte offsets in
//! the sources' UTF-8 text:
//!
//! `{ paragraphs: [{ style, text, depth, source: { path, start, end } |
//! null }], styles: [{ id, name, basedOn, reused }] }`, or `null` where
//! the DOCX build makes no document (its diagnostics say why).

use folio::docx_outline::{DocxOutline, docx_outline};
use serde_json::{Value, json};

use crate::host::{Host, HostError, HostResult, failed};

impl Host {
    /// The DOCX outline of a variant and version: each paragraph of the
    /// Word document its DOCX build writes, with the Word style it
    /// receives and where its text is written. An error where the manifest
    /// declares no DOCX build of that variant and version.
    pub fn docx_outline(&self, variant: Option<&str>, version: Option<&str>) -> HostResult<Value> {
        let key = Host::build_key(variant, "docx", version)?;
        if !self.world().versioned_builds().contains(&key) {
            let mut build = String::from("a DOCX build");
            if let Some(name) = &key.variant {
                build.push_str(&format!(" of variant `{name}`"));
            }
            if let Some(name) = &key.version {
                build.push_str(&format!(" in version `{name}`"));
            }
            return Err(HostError(format!("the project declares no {build}")));
        }
        let outline = docx_outline(self.world(), key.variant.as_ref(), key.version.as_ref())
            .map_err(failed)?;
        Ok(outline.as_ref().map_or(Value::Null, outline_json))
    }
}

fn outline_json(outline: &DocxOutline) -> Value {
    json!({
        "paragraphs": outline.paragraphs.iter().map(|p| json!({
            "style": p.style.as_str(),
            "text": p.text,
            "depth": p.depth,
            "source": p.source.as_ref().map(|(path, bytes)| json!({
                "path": path.as_str(), "start": bytes.start, "end": bytes.end,
            })),
        })).collect::<Vec<_>>(),
        "styles": outline.styles.iter().map(|s| json!({
            "id": s.id.as_str(),
            "name": s.name.as_str(),
            "basedOn": s.based_on.as_deref(),
            "reused": s.reused,
        })).collect::<Vec<_>>(),
    })
}
