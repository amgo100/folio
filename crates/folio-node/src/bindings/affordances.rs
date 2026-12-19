//! Inspector forms and the insert menu (`crate::affordances`; #151):
//! `Project.inspectorForm` and `Project.insertMenu`.

use napi::bindgen_prelude::Result;
use napi_derive::napi;

use super::{JsProject, index, js};

#[napi]
impl JsProject {
    /// The form an inspector shows for the element of a build at byte
    /// `byte` of the source at `path`, or innermost around bytes `byte` to
    /// `end`: its fields' widgets, labels and help in language `lang`
    /// (English where `null`), its drag handles and snapping grid, or
    /// `null` (`host::Host::inspector_form`).
    #[napi]
    pub fn inspector_form(
        &self,
        target: String,
        variant: Option<String>,
        path: String,
        byte: u32,
        end: Option<u32>,
        lang: Option<String>,
    ) -> Result<Option<serde_json::Value>> {
        self.host
            .inspector_form(
                &target,
                variant.as_deref(),
                &path,
                index(byte),
                end.map(index),
                lang.as_deref(),
            )
            .map_err(js)
    }

    /// What the insert menu offers in language `lang` (English where
    /// `null`): the elements a call can make and the components' entries,
    /// each the fields and body of an `insertElement` operation
    /// (`host::Host::insert_menu`).
    #[napi]
    pub fn insert_menu(&self, lang: Option<String>) -> serde_json::Value {
        self.host.insert_menu(lang.as_deref())
    }
}
