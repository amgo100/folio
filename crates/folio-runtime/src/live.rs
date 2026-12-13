//! The live-region sub-pipeline, as the runtime sees it (SPEC §10.6).

use folio_component::{Name, Value};

/// A `#live` region of the presentation, as the host numbers them.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct RegionId(pub u64);

/// The live-region sub-pipeline, which the `folio` library injects into the
/// runtime: it evaluates a `#live` region with its bound values, styles it
/// and lays it out in its reserved box (SPEC §10.6), sealed from the rest
/// of the document.
///
/// The runtime depends on no core crate, so that it compiles to
/// WebAssembly (SPEC §2.2); what a rendering is, such as a display list,
/// is the host's choice. A closure from a region and its values to a
/// rendering is one.
pub trait LiveRegions {
    /// What a region renders to.
    type Rendering;

    /// The region rendered with its bound values, each by the name the
    /// region binds it by.
    fn render(&mut self, region: RegionId, values: &[(Name, Value)]) -> Self::Rendering;
}

impl<R, F> LiveRegions for F
where
    F: FnMut(RegionId, &[(Name, Value)]) -> R,
{
    type Rendering = R;

    fn render(&mut self, region: RegionId, values: &[(Name, Value)]) -> R {
        self(region, values)
    }
}
