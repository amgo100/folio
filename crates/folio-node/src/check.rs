//! A build's diagnostics without its output, and the vector figures a
//! build's pages show, for an editor's page view (SPEC §12.4; #140, #145):
//! Folio Studio shows the diagnostics beside the pages, also when the build
//! fails before layout and has no pages, and draws the figures through
//! `@folio/viewer`'s figure loader, as the preview's `/figure/` serves them.

use folio::LayoutDiagnostics;
use folio_render::wire;

use crate::host::{Host, HostResult, failed};
use crate::pages::EditPages;

/// What [`Host::check`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    /// Whether any diagnostic is an error.
    pub has_errors: bool,
    /// The diagnostics as a JSON array, each as `docs/diagnostics-json.md`
    /// writes one, as `folio check` shows them.
    pub diagnostics: String,
}

impl Host {
    /// Checks a build without emitting it (`folio::check_versioned`): its
    /// diagnostics as `folio check` shows them, the compiler-pin warning
    /// among them. Fails for names that are not valid, and as cancelled
    /// where the project changes while it runs.
    pub fn check(
        &self,
        target: &str,
        variant: Option<&str>,
        version: Option<&str>,
    ) -> HostResult<Checked> {
        let key = Host::build_key(variant, target, version)?;
        let world = self.world();
        let checked = folio::check_versioned(
            world,
            key.target,
            key.variant.as_ref(),
            key.version.as_ref(),
        )
        .map_err(|_| failed(folio::Failed::Cancelled))?;
        let diagnostics = LayoutDiagnostics::default().filter(checked.diagnostics);
        Ok(Checked {
            has_errors: diagnostics.iter().any(folio::Diagnostic::is_error),
            diagnostics: folio::diag::to_json(
                world,
                &crate::version::with_pin_warning(world, &diagnostics),
            ),
        })
    }
}

impl EditPages {
    /// A key of the faces the display lists' font ids name, in id order:
    /// each face's origin, names, pin and size, and for the faces held in
    /// memory (bundled, the project's own and its packages') their first and last 4 KB, so
    /// that a project font replaced by another file changes it. System
    /// faces are not read for it: one changed on disk while the project is
    /// open keeps its key.
    pub fn fonts_key(&self) -> String {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        for face in self.font_table().faces() {
            face.hash(&mut hasher);
            if matches!(
                face.pin,
                folio::Pin::Bundled | folio::Pin::Project | folio::Pin::Package
            ) && let Some(font) = face.font()
            {
                let data = font.data();
                data[..data.len().min(4096)].hash(&mut hasher);
                data[data.len().saturating_sub(4096)..].hash(&mut hasher);
            }
        }
        format!("{:016x}", hasher.finish())
    }

    /// A vector figure the pages show (an SVG or PDF image), found by its
    /// content hash as 16 hexadecimal digits, the key `@folio/viewer`'s
    /// figure loader is given: SVG that `folio-render` draws at the size of
    /// the first box that holds it, its root not keeping its aspect ratio,
    /// as the preview's `/figure/` answers. `None` where no page shows
    /// such a figure.
    pub fn figure(&self, hash: &str) -> Option<String> {
        let hash = folio_render::figure_hash(&hash.to_ascii_lowercase())?;
        let image = self.lists.iter().find_map(|bytes| {
            let Ok(wire::Message::List(list)) = wire::decode(bytes) else {
                return None;
            };
            list.figure(hash).cloned()
        })?;
        Some(folio_render::figure_svg(image, &**self.font_table()))
    }
}
