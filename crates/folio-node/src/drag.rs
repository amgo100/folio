//! Dropping a dragged block for an editor (SPEC §12.4, "Page view";
//! #150): the snap target a block was dropped on, among the marks
//! `Pages.overlay` gives for a dragged element, as a transaction's
//! operation that moves the block's lines in source (`folio::drag`).

use crate::host::{Host, HostError, HostResult, failed};
use crate::pages::EditPages;

/// What a drop does: the file to edit and the operations of a
/// transaction on it, as `Editor.transact` takes them.
#[derive(Debug, Clone, PartialEq)]
pub struct Drop {
    /// The project path of the file.
    pub path: String,
    /// The operations: one `moveBlocks`.
    pub ops: serde_json::Value,
}

impl Host {
    /// The drop of the element `dragged` on the snap target that names
    /// `target` (a block it goes before, or the parent it goes last in),
    /// both by their index among the pages' elements; `None` where the
    /// target is no such place or a block is not written in source as it
    /// stands (made by a loop, say). Fails where the pages are of another
    /// revision of the project than its sources now, whose offsets would
    /// be wrong.
    pub fn drop_block(
        &self,
        pages: &EditPages,
        dragged: usize,
        target: usize,
    ) -> HostResult<Option<Drop>> {
        if pages.revision != self.revision() {
            return Err(HostError(
                "the pages are of an earlier revision: lay them out again".into(),
            ));
        }
        let Some(place) = folio::drag::drop_place(self.world(), pages.handles(), dragged, target)
        else {
            return Ok(None);
        };
        Ok(Some(Drop {
            path: place.path.into(),
            ops: serde_json::json!([{
                "op": "moveBlocks",
                "first": place.first,
                "last": place.last,
                "to": place.to,
                "after": place.after,
            }]),
        }))
    }
}

impl EditPages {
    /// The element of an instance, as a handle's or a snap target's mark
    /// names it (its node and instance number), by its index among the
    /// pages' elements.
    pub fn element_of(&self, node: u64, instance: u64) -> Option<usize> {
        self.handles().of_location(folio_component::Location {
            source: folio_component::SourceRef(node),
            instance,
        })
    }
}

impl Host {
    /// The outline of a build's pages for a navigator (`folio::outline`):
    /// its sections, slides, and the elements a component declares slides
    /// with their numbered parts, each `{ kind, element, name, depth,
    /// number, title, parent, at }`, `element` naming it among the pages' elements
    /// as `dropBlock` does and `at` its first page and top in points. Fails
    /// where the pages are of another revision of the project than its
    /// sources now.
    pub fn outline(&self, pages: &EditPages) -> HostResult<serde_json::Value> {
        if pages.revision != self.revision() {
            return Err(HostError(
                "the pages are of an earlier revision: lay them out again".into(),
            ));
        }
        let key = pages.key();
        let world = self.world();
        let document = folio::document_versioned(world, key.variant.as_ref(), key.version.as_ref())
            .map_err(failed)?
            .ok_or_else(|| HostError("the document could not be evaluated".into()))?;
        let entries = folio::outline::outline(
            world,
            key.target,
            key.variant.as_ref(),
            key.version.is_none(),
            &document,
            pages.handles(),
        )
        .map_err(failed)?;
        serde_json::to_value(entries).map_err(|e| HostError(e.to_string()))
    }
}
