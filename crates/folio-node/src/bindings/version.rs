//! The bindings of the API version (`crate::version`, #1385): `version()`,
//! `compatible(wanted)` and `Project.pin()`.

// napi-rs registers the functions with Node only outside unit tests, so
// that there they are never called.
#![cfg_attr(test, allow(dead_code))]

use napi::bindgen_prelude::{Error, Result};
use napi_derive::napi;

use super::JsProject;
use crate::version;

/// The addon's versions (`version::Versions`).
#[napi(object, js_name = "Versions")]
pub(crate) struct JsVersions {
    /// The host API version, which a host pins.
    pub api: String,
    /// The compiler version, which fixes output.
    pub compiler: String,
    /// The commit the addon was built from, or `null` when its build did
    /// not name one in `FOLIO_COMMIT`.
    pub commit: Option<String>,
    /// The optional parts of the compiler the addon has: `citations`
    /// and `spell` where it was built with them.
    pub features: Vec<String>,
}

/// The addon's host API and compiler versions.
#[napi(js_name = "version")]
pub(crate) fn js_version() -> JsVersions {
    let versions = version::versions();
    JsVersions {
        api: versions.api.to_owned(),
        compiler: versions.compiler.to_owned(),
        commit: versions.commit.map(str::to_owned),
        features: versions.features.into_iter().map(str::to_owned).collect(),
    }
}

/// Whether this addon serves a host written against API version `wanted`
/// (`major.minor.patch`): before 1.0 the same minor version at this patch
/// or later, from 1.0 the same major version at this minor version or
/// later.
#[napi(js_name = "compatible")]
pub(crate) fn js_compatible(wanted: String) -> Result<bool> {
    version::compatible(&wanted)
        .ok_or_else(|| Error::from_reason(format!("`{wanted}` is not major.minor.patch")))
}

/// A project's compiler pin against the addon's compiler (`version::Pin`).
#[napi(object, js_name = "Pin")]
pub struct JsPin {
    /// The compiler version the project pins.
    pub pinned: String,
    /// The compiler version that builds it: the addon's.
    pub compiler: String,
    /// Whether the two are the same.
    pub matches: bool,
}

/// `Project.pin()`, which `bindings.rs` registers in the class's one
/// `#[napi]` impl block: napi-rs names a class by the impl blocks it sees
/// in the struct's own file.
pub(super) fn pin(project: &JsProject) -> JsPin {
    let pin = version::pin(project.host.world());
    JsPin {
        pinned: pin.pinned,
        compiler: pin.compiler.to_owned(),
        matches: pin.matches,
    }
}
