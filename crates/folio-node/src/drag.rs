//! Dropping a dragged block for an editor (SPEC §12.4, "Page view";
//! #150): the snap target a block was dropped on, among the marks
//! `Pages.overlay` gives for a dragged element, as a transaction's
//! operation that moves the block's lines in source (`folio::drag`).

use crate::host::{Host, HostError, HostResult};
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
