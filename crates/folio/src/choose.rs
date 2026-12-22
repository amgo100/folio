//! Choosing from the page view what the step editor edits (SPEC §10.7,
//! §12.4; #150, #154): an input or another dynamic element by a click on
//! its frame or its label, and a live region, or a dynamic element, by an
//! Alt-click anywhere inside it.
//!
//! [`dynamic_areas`] finds the boxes the dynamic elements a build shows
//! take on its pages (their reserved boxes, as the live runtime hit-tests
//! them), and [`selectable_at`] answers the element a click chooses, by
//! its index among a [`Handles`]' elements. An editor then inspects the
//! element written there, which the step editor follows.

use folio_component::{Fragment, Location, Point, Rect};

use crate::handles::Handles;
use crate::{Failed, Name, Target, World, stage};

/// The box a dynamic element takes on a page.
///
/// It is `#[non_exhaustive]`: [`dynamic_areas`] makes it.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct DynamicArea {
    /// The page, counted from 0.
    pub page: usize,
    /// Its reserved box there, in the page's coordinates.
    pub rect: Rect,
    /// Which instance of the document tree it is.
    pub location: Location,
    /// Whether it is an input (SPEC §10.6), rather than a package's element or
    /// another dynamic element.
    pub input: bool,
}

/// The boxes the dynamic elements of a build's variant (and version) take
/// on `pages`, each a page's number and its fragment, which must have been
/// laid out for that build: each on every page given that shows it, in
/// the order given. An editor asks for the page clicked alone. Empty for a build without slides,
/// whose elements cannot be dynamic (SPEC §10.5).
///
/// Fails when an edit to the world cancels it, or a query panics in a
/// long-lived world ([`Failed`]).
pub fn dynamic_areas(
    world: &World,
    target: Target,
    variant: Option<&Name>,
    version: Option<&Name>,
    pages: &[(usize, &Fragment)],
) -> Result<Vec<DynamicArea>, Failed> {
    stage(world, || {
        let db = world.db();
        let build = folio_core::db::Build::versioned(
            db,
            world.project(),
            target,
            variant.cloned(),
            version.cloned(),
        );
        let sites = folio_core::runtime::sites(db, build);
        let mut areas = Vec::new();
        for &(page, fragment) in pages {
            for site in &sites {
                if let Some(rect) = folio_core::runtime::area(fragment, site) {
                    areas.push(DynamicArea {
                        page,
                        rect,
                        location: site.element.location,
                        input: site.input,
                    });
                }
            }
        }
        areas
    })
}

/// The element a click at `point` of page `page` chooses for the step
/// editor, by its index among `handles`' elements: the dynamic element
/// whose box holds the point (the smallest, where boxes nest), and else,
/// where `anywhere` (an Alt-click), the nearest live region (`#live`)
/// around the innermost block there. `None` where the click chooses
/// nothing, and the editor places the caret as for any click.
pub fn selectable_at(
    handles: &Handles,
    areas: &[DynamicArea],
    page: usize,
    point: Point,
    anywhere: bool,
) -> Option<usize> {
    let dynamic = areas
        .iter()
        .filter(|a| a.page == page && contains(a.rect, point))
        .filter_map(|a| {
            let element = handles.of_location(a.location)?;
            let area = a.rect.size.width.to_pt() * a.rect.size.height.to_pt();
            Some((element, area))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(element, _)| element);
    if dynamic.is_some() || !anywhere {
        return dynamic;
    }
    let block = handles.block_at(page, point)?;
    std::iter::once(block)
        .chain(handles.ancestors(block))
        .find(|&element| handles.name(element) == "live")
}

fn contains(rect: Rect, point: Point) -> bool {
    rect.origin.x <= point.x
        && point.x <= rect.origin.x + rect.size.width
        && rect.origin.y <= point.y
        && point.y <= rect.origin.y + rect.size.height
}
