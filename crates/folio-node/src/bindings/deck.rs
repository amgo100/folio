//! A deck a host composes from many sources (#1383): jumps by label
//! (`Deck.goToLabel`) and a deck opened again after an edit with its
//! session kept (`Project.reopen`).

use napi::bindgen_prelude::Result;
use napi_derive::napi;

use super::{JsDeck, JsProject, js};

#[napi]
impl JsDeck {
    /// Moves to the first step of the slide a label names (a `#slide`, an
    /// element on one, or a deck section's heading); whether it moved.
    /// Throws when nothing on a slide has the label.
    #[napi]
    pub fn go_to_label(&mut self, label: String) -> Result<bool> {
        self.deck.go_to_label(&label).map_err(js)
    }
}

#[napi]
impl JsProject {
    /// Opens a deck again at the project as it stands, in place, keeping
    /// its session: the dynamic elements and `#animate` timelines an edit
    /// keeps keep their state, and the session stays on the slide it
    /// showed. Throws where nothing in its variant starts a slide any
    /// longer, leaving the deck as it was.
    #[napi]
    pub fn reopen(&mut self, deck: &mut JsDeck) -> Result<()> {
        self.host.reopen(&mut deck.deck).map_err(js)
    }
}
