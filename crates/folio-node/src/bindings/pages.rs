//! A document's pages for an editor's page view (`crate::pages`; #140,
//! #145): `Project.pages(variant)` and the class `Document`.

use napi::bindgen_prelude::{Buffer, Result};
use napi_derive::napi;

use super::{JsFontBytes, JsProject, index, js, json};
use crate::pages::Document;

/// The pages a variant shows in PDF at one revision of the project
/// (`pages::Document`).
#[napi(js_name = "Document")]
pub struct JsDocument {
    document: Document,
}

/// A page's display list (`pages::PageList`).
#[napi(object, js_name = "PageList")]
pub struct JsPageList {
    /// Its width in points.
    pub width: f64,
    /// Its height in points.
    pub height: f64,
    /// The display list in `folio-render`'s wire format, with its span
    /// map and every image's bytes.
    pub list: Buffer,
}

#[napi]
impl JsProject {
    /// The pages a variant shows in PDF, laid out at the project as it
    /// stands, with the diagnostics of its PDF build. The document keeps
    /// them after an edit; ask again for the pages after it.
    #[napi]
    pub fn pages(&self, variant: Option<String>) -> Result<JsDocument> {
        self.host
            .pages(variant.as_deref())
            .map(|document| JsDocument { document })
            .map_err(js)
    }
}

#[napi]
impl JsDocument {
    /// The variant, or `null` for a project without variants.
    #[napi(getter)]
    pub fn variant(&self) -> Option<String> {
        self.document.variant().map(str::to_owned)
    }

    /// How many pages it has: none where the document could not be laid
    /// out.
    #[napi(getter)]
    pub fn page_count(&self) -> u32 {
        u32::try_from(self.document.count()).unwrap_or(u32::MAX)
    }

    /// Whether any diagnostic of its build is an error.
    #[napi(getter)]
    pub fn has_errors(&self) -> bool {
        self.document.has_errors()
    }

    /// The diagnostics of its build as a JSON array
    /// (`docs/diagnostics-json.md`).
    #[napi(getter)]
    pub fn diagnostics(&self) -> String {
        self.document.diagnostics().to_owned()
    }

    /// Each page's `{ width, height, hash, label }`: its size in points,
    /// its content hash as 16 hexadecimal digits, and for a page of a deck
    /// shown step by step `{ slide, step, sample, frame }`, else `null`.
    #[napi]
    pub fn info(&self) -> Result<serde_json::Value> {
        json(&self.document.info())
    }

    /// Page `page`'s display list, counted from 0.
    #[napi]
    pub fn page(&self, page: u32) -> Result<JsPageList> {
        let list = self.document.page(index(page)).map_err(js)?;
        Ok(JsPageList {
            width: f64::from(list.width),
            height: f64::from(list.height),
            list: Buffer::from(list.list),
        })
    }

    /// A PNG of a page `width` pixels wide, on white.
    #[napi]
    pub fn thumbnail(&self, page: u32, width: u32) -> Result<Buffer> {
        self.document
            .thumbnail(index(page), width)
            .map(Buffer::from)
            .map_err(js)
    }

    /// The font a display list names by id, or `null`.
    #[napi]
    pub fn font(&self, id: u32) -> Option<JsFontBytes> {
        self.document.font(id).map(|(data, index)| JsFontBytes {
            data: Buffer::from(data),
            index,
        })
    }

    /// Glyphs of a font the lists name, rasterised at `size` pixels, each
    /// written `id.sub`, as `@folio/viewer`'s `GlyphRequest` takes them;
    /// `null` where the document has no such font.
    #[napi]
    pub fn glyphs(&self, font: u32, size: f64, glyphs: Vec<String>) -> Result<Option<Buffer>> {
        let wanted = glyphs
            .iter()
            .map(|g| crate::glyphs::parse_glyph(g))
            .collect::<crate::host::HostResult<Vec<_>>>()
            .map_err(js)?;
        Ok(self
            .document
            .glyphs(font, size as f32, &wanted)
            .map_err(js)?
            .map(Buffer::from))
    }

    /// A vector figure a page shows, by the content hash `@folio/viewer`'s
    /// figure loader is given, as SVG text; `null` where no page shows it.
    #[napi]
    pub fn figure(&self, hash: String) -> Option<String> {
        self.document.figure(&hash)
    }
}
