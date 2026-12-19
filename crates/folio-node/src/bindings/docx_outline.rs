//! The DOCX outline (`crate::docx_outline`) as `Project.docxOutline`.

use napi::bindgen_prelude::Result;
use napi_derive::napi;

use super::{JsProject, js};

#[napi]
impl JsProject {
    /// The DOCX outline of a variant and version: `{ paragraphs: [{ style,
    /// text, depth, source }], styles: [{ id, name, basedOn, reused }] }`,
    /// each paragraph of the Word document the DOCX build writes with the
    /// Word style it receives, or `null` where the build makes none.
    #[napi]
    pub fn docx_outline(
        &self,
        variant: Option<String>,
        version: Option<String>,
    ) -> Result<serde_json::Value> {
        self.host
            .docx_outline(variant.as_deref(), version.as_deref())
            .map_err(js)
    }
}
