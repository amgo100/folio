//! A deck's steps and live regions' samples for an editor's step strip
//! (`crate::step_edit`; #154): `Project.deckSteps`, `Project.moveStep`,
//! `Project.setSteps`, `Project.liveSamples` and `Project.setSamples`.

use napi::bindgen_prelude::Result;
use napi_derive::napi;

use super::{JsProject, index, js};

#[napi]
impl JsProject {
    /// Each slide of a build with its steps and step controls, or `null`
    /// for a build without slides (`host::Host::deck_steps`).
    #[napi]
    pub fn deck_steps(
        &self,
        target: String,
        variant: Option<String>,
    ) -> Result<Option<serde_json::Value>> {
        self.host
            .deck_steps(&target, variant.as_deref())
            .map_err(js)
    }

    /// The change that moves the step control written at bytes `byte` to
    /// `end` of `path` to start at step `to` (`host::Host::move_step`).
    #[napi]
    pub fn move_step(
        &self,
        target: String,
        variant: Option<String>,
        path: String,
        byte: u32,
        end: Option<u32>,
        to: u32,
    ) -> Result<serde_json::Value> {
        self.host
            .move_step(
                &target,
                variant.as_deref(),
                &path,
                index(byte),
                end.map(index),
                to,
            )
            .map_err(js)
    }

    /// The change that writes `steps` as the steps of the control written
    /// at bytes `byte` to `end` of `path` (`host::Host::set_steps`).
    #[napi]
    pub fn set_steps(
        &self,
        target: String,
        variant: Option<String>,
        path: String,
        byte: u32,
        end: Option<u32>,
        steps: String,
    ) -> Result<serde_json::Value> {
        self.host
            .set_steps(
                &target,
                variant.as_deref(),
                &path,
                index(byte),
                end.map(index),
                &steps,
            )
            .map_err(js)
    }

    /// The samples of the live region written at bytes `byte` to `end` of
    /// `path` (`host::Host::live_samples`).
    #[napi]
    pub fn live_samples(
        &self,
        target: String,
        variant: Option<String>,
        path: String,
        byte: u32,
        end: Option<u32>,
    ) -> Result<serde_json::Value> {
        self.host
            .live_samples(
                &target,
                variant.as_deref(),
                &path,
                index(byte),
                end.map(index),
            )
            .map_err(js)
    }

    /// The change that writes `samples`, arrays of `[name, value]` pairs, as
    /// the region's samples (`host::Host::set_samples`).
    #[napi]
    pub fn set_samples(
        &self,
        target: String,
        variant: Option<String>,
        path: String,
        byte: u32,
        end: Option<u32>,
        samples: serde_json::Value,
    ) -> Result<serde_json::Value> {
        self.host
            .set_samples(
                &target,
                variant.as_deref(),
                &path,
                index(byte),
                end.map(index),
                &samples,
            )
            .map_err(js)
    }
}
