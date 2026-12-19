//! A build's pages for editing (SPEC §12.4): each page's display list in
//! `folio-render`'s wire format, its span map with it, and the caret map
//! of the pages as data, so that an editor draws the pages through
//! `@folio/viewer` and moves the caret on its own side at every key
//! ([`folio::caret::CaretMap::to_json`]).
//!
//! The pages are made at the project's revision ([`Host::revision`]): an
//! editor that sends an edit asks for them again and keeps the answer with
//! the later revision. They keep the fonts their lists name, so glyphs
//! are still rasterised for them after the project changed.

use std::sync::Arc;

use folio::caret::CaretMap;
use folio::{Name, Target, World};
use folio_render::DisplayList;

use crate::host::{FontTable, Host, HostError, HostResult, build_fonts, failed};
use crate::jobs::{Cancel, Waiting};

/// The pages of one build, laid out for editing.
#[derive(Debug, Clone)]
pub struct EditPages {
    /// The revision of the project they were made at.
    pub revision: u64,
    /// Each page's display list with its span map, encoded.
    pub lists: Vec<Vec<u8>>,
    /// Each page's width and height in points.
    pub sizes: Vec<(f32, f32)>,
    /// The caret map of the pages, as [`CaretMap::to_json`] writes it.
    pub caret: serde_json::Value,
    fonts: Arc<FontTable>,
}

impl EditPages {
    /// Glyphs of a font the display lists name, rasterised at `size`
    /// pixels, as [`crate::host::Deck::glyphs`] answers; `None` where the
    /// lists name no such font.
    pub fn glyphs(
        &self,
        font: u32,
        size: f32,
        wanted: &[(u16, u8)],
    ) -> HostResult<Option<Vec<u8>>> {
        crate::glyphs::message(&*self.fonts, font, size, wanted)
    }

    /// The bytes of the font a display list names by id, with its index in
    /// its file.
    pub fn font(&self, id: u32) -> Option<(Vec<u8>, u32)> {
        folio_render::Fonts::font(&*self.fonts, folio_component::FontId(id))
            .map(|font| (font.data.to_vec(), font.index))
    }
}

/// The build's key from its names, checked.
fn names(
    target: &str,
    variant: Option<&str>,
    version: Option<&str>,
) -> HostResult<(Target, Option<Name>, Option<Name>)> {
    let key = Host::build_key(variant, target, version)?;
    if matches!(key.target, Target::Docx | Target::Pptx) {
        return Err(HostError(format!(
            "a {} build is not laid out in pages: edit the PDF build",
            key.target.as_str()
        )));
    }
    Ok((key.target, key.variant, key.version))
}

/// Lays the build out on `world`.
fn lay_out(
    world: &World,
    revision: u64,
    target: Target,
    variant: Option<&Name>,
    version: Option<&Name>,
) -> HostResult<EditPages> {
    let pages = folio::pages_versioned(world, target, variant, version)
        .map_err(failed)?
        .ok_or_else(|| HostError("the build has no pages: it fails before layout".into()))?;
    let fragments: Vec<_> = pages.pages.iter().map(|p| &p.fragment).collect();
    let fonts = folio::fonts(world).map_err(failed)?;
    let caret = CaretMap::with_fonts(world, &fragments, &fonts).to_json();
    let lists: Vec<DisplayList> = fragments
        .iter()
        .map(|f| DisplayList::from_fragment(f))
        .collect();
    Ok(EditPages {
        revision,
        sizes: lists.iter().map(|l| (l.width, l.height)).collect(),
        lists: lists.iter().map(folio_render::wire::encode).collect(),
        caret,
        fonts: build_fonts(world, target, variant)?,
    })
}

impl Host {
    /// The pages of a build (`pdf`, or `live`), with its caret map, for an
    /// editor ([`EditPages`]). Fails as the stages do, and for a target
    /// that is not laid out in pages.
    pub fn pages(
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
        )
    }

    /// A job that lays out a build's pages ([`Host::pages`]) on any thread,
    /// cancelled as [`crate::jobs`] describes.
    pub fn pages_job(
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
        })
    }
}

/// A build's pages, laid out off the host's thread ([`Host::pages_job`]).
#[derive(Debug)]
pub struct PagesJob {
    waiting: Waiting,
    revision: u64,
    target: Target,
    variant: Option<Name>,
    version: Option<Name>,
}

impl PagesJob {
    /// What cancels it.
    pub fn cancel(&self) -> Cancel {
        self.waiting.cancel()
    }

    /// Lays the pages out, as [`Host::pages`] does, and gives the
    /// project's handle up before it answers.
    pub fn run(self) -> HostResult<EditPages> {
        let world = self.waiting.start()?;
        let result = lay_out(
            &world,
            self.revision,
            self.target,
            self.variant.as_ref(),
            self.version.as_ref(),
        );
        drop(world);
        self.waiting.answer(result)
    }
}
