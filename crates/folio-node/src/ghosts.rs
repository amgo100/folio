//! A build's pages with what its variant hides faded in, for an editor
//! that shows it (SPEC §12.4, D-153-1; [`folio::ghosts`]): pages as
//! [`Host::pages`] lays them out, from the build that keeps what
//! `display: none`, `display: hidden`, `display: answer-space` and variant
//! conditions leave out,
//! painted faded and counted nowhere. They are never an output.

use serde_json::Value;

use crate::host::{Host, HostResult};
use crate::jobs::Waiting;
use crate::pages::{EditPages, PagesJob, lay_out, names};

impl Host {
    /// The pages of a build (`pdf`, or `live`) with what its variant hides
    /// faded in, with their caret map, for an editor ([`EditPages`]).
    /// Fails as [`Host::pages`] does.
    pub fn ghost_pages(
        &self,
        target: &str,
        variant: Option<&str>,
        version: Option<&str>,
    ) -> HostResult<EditPages> {
        let (target, variant, version) = names(target, variant, version)?;
        lay_out(
            self.world(),
            self.revision(),
            target,
            variant.as_ref(),
            version.as_ref(),
            true,
        )
    }

    /// A job that lays out [`Host::ghost_pages`] on any thread, cancelled
    /// as [`crate::jobs`] describes.
    pub fn ghost_pages_job(
        &mut self,
        target: &str,
        variant: Option<&str>,
        version: Option<&str>,
    ) -> HostResult<PagesJob> {
        let (target, variant, version) = names(target, variant, version)?;
        Ok(PagesJob {
            revision: self.revision(),
            waiting: Waiting::new(self),
            target,
            variant,
            version,
            ghosts: true,
        })
    }

    /// What a page of [`Host::ghost_pages`] shows at `x`, `y`, as
    /// [`Host::source_at`] answers for the build's own pages.
    pub fn ghost_source_at(
        &self,
        target: &str,
        variant: Option<&str>,
        version: Option<&str>,
        page: usize,
        x: f64,
        y: f64,
    ) -> HostResult<Option<Value>> {
        self.source_at_in(target, variant, version, page, x, y, true)
    }
}
