//! The labels a build can refer to (`folio::labels`, #160), for a host's
//! reference picker: `Project.labels`.

use folio::Name;
use serde_json::Value;

use crate::host::{Host, HostError, HostResult, failed, target};

impl Host {
    /// The labels of the elements a build shows, in the order the build
    /// resolves them, then those written in the project that it does not
    /// show (`folio::labels::LabelEntry`).
    pub fn labels(&self, target_name: &str, variant: Option<&str>) -> HostResult<Value> {
        let target = target(target_name)?;
        let variant = variant
            .map(|v| {
                Name::new(v).ok_or_else(|| HostError(format!("`{v}` is not a valid variant name")))
            })
            .transpose()?;
        let labels =
            folio::labels::labels(self.world(), target, variant.as_ref()).map_err(failed)?;
        serde_json::to_value(labels).map_err(|e| HostError(e.to_string()))
    }
}
