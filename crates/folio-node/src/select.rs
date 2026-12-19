//! Choosing from the page view what the step editor edits (SPEC §10.7,
//! §12.4; #150, #154): an input or another dynamic element by a click on
//! its box, a live region by an Alt-click anywhere inside it
//! (`folio::select`), answered with the place its call is written, which
//! an editor inspects.

use folio::float_drag;
use folio::select;
use folio_component::{Abs, Point};
use serde_json::{Value, json};

use crate::host::{Host, HostError, HostResult, failed};
use crate::pages::EditPages;

impl Host {
    /// The element a click at (`x`, `y`) points of page `page` of `pages`
    /// chooses for the step editor ([`select::selectable_at`]; `anywhere`
    /// for an Alt-click): `{ element, name, path, range: { start, end } }`,
    /// its index among the pages' elements, its name and the bytes of the
    /// file its call is written at; `null` where the click chooses nothing
    /// or the element is not written in a file. Pages of an earlier
    /// revision are refused.
    pub fn selectable_at(
        &self,
        pages: &EditPages,
        page: usize,
        x: f64,
        y: f64,
        anywhere: bool,
    ) -> HostResult<Value> {
        if pages.revision != self.revision() {
            return Err(HostError(
                "the pages are of an earlier revision: lay them out again".into(),
            ));
        }
        let point = Point::new(Abs::pt(x), Abs::pt(y));
        let handles = pages.handles();
        // The dynamic elements' boxes on the page clicked, from the same
        // layout (memoised at this revision), found only when asked.
        let key = pages.key();
        let laid = folio::pages_versioned(
            self.world(),
            key.target,
            key.variant.as_ref(),
            key.version.as_ref(),
        )
        .map_err(failed)?;
        let areas = match laid.as_ref().and_then(|l| l.pages.get(page)) {
            Some(shown) => select::dynamic_areas(
                self.world(),
                key.target,
                key.variant.as_ref(),
                key.version.as_ref(),
                &[(page, &shown.fragment)],
            )
            .map_err(failed)?,
            None => Vec::new(),
        };
        let Some(element) = select::selectable_at(handles, &areas, page, point, anywhere) else {
            return Ok(Value::Null);
        };
        let Some((path, range)) = float_drag::written(self.world(), handles, element) else {
            return Ok(Value::Null);
        };
        Ok(json!({
            "element": element,
            "name": handles.name(element),
            "path": path.as_str(),
            "range": { "start": range.start, "end": range.end },
        }))
    }
}
