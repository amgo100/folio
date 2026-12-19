//! Dragging and resizing floats for an editor (SPEC §12.4, "Editing
//! objects"; #150): the places a float may be dropped on a page
//! (`folio::float_drag`), and the style change a drop or a resize makes,
//! as `Project.formatElement` makes one: a layout hint on the float's call
//! in local mode, its id rule in strict mode.

use std::collections::BTreeMap;

use folio::float_drag::{self, FloatTarget};
use folio::style_edit::{self, FileChange, StyleChange};
use serde_json::{Value, json};

use crate::host::{Host, HostError, HostResult};
use crate::pages::EditPages;
use crate::style_edit::change_json;

impl EditPages {
    /// The places on page `page` where the float `element` (by its index
    /// among the pages' elements) may be dropped: each `{ set, x, y,
    /// width, height }`, `set` the properties a drop there sets with
    /// their values (`[["placement", "top"]]`), the rest its area in
    /// points from the page's top left. Empty where the element is not a
    /// float or the page shows none of it.
    pub fn float_targets(&self, page: usize, element: usize) -> Vec<Value> {
        let Some(frame) = self.frames().get(page) else {
            return Vec::new();
        };
        float_drag::float_targets(self.handles(), frame, page, element)
            .iter()
            .map(target_json)
            .collect()
    }
}

fn target_json(target: &FloatTarget) -> Value {
    let r = target.rect;
    json!({
        "set": target.set.iter().map(|(p, v)| json!([p, v])).collect::<Vec<_>>(),
        "x": r.origin.x.to_pt(),
        "y": r.origin.y.to_pt(),
        "width": r.size.width.to_pt(),
        "height": r.size.height.to_pt(),
    })
}

impl Host {
    /// The change that sets the properties `set` (each a name and a value
    /// as a stylesheet writes it, or `None` to take the float's own
    /// declaration away) on the float `element` of `pages`, in order, as
    /// the project's mode says: one replacement per file, made from the
    /// sources as they are. Fails where the pages are of another revision
    /// than the sources, where the element is not a float written in a
    /// file, and where `format_element` refuses (in strict mode without an
    /// overrides sheet, say).
    pub fn format_float(
        &mut self,
        pages: &EditPages,
        element: usize,
        set: &[(String, Option<String>)],
    ) -> HostResult<Value> {
        if pages.revision != self.revision() {
            return Err(HostError(
                "the pages are of an earlier revision: lay them out again".into(),
            ));
        }
        if element >= pages.handles().len() || !pages.handles().is_float(element) {
            return Err(HostError("the element is not a float".into()));
        }
        let Some((path, mut range)) = float_drag::written(self.world(), pages.handles(), element)
        else {
            return Err(HostError("the float is not written in a file".into()));
        };
        let key = pages.key();
        // Each setting is made on the sources the one before left, then
        // they are put back: the change is the difference.
        let mut before: BTreeMap<String, String> = BTreeMap::new();
        let mut label = None;
        let mut failure = None;
        for (property, value) in set {
            let made = style_edit::format_element_hint(
                self.world(),
                key.target,
                key.variant.as_ref(),
                &path,
                range.clone(),
                property,
                value.as_deref(),
            );
            let change = match made {
                Ok(change) => change,
                Err(error) => {
                    failure = Some(HostError(error.to_string()));
                    break;
                }
            };
            label = change.label.clone().or(label);
            if let Err(error) = self.apply(&change, &mut before) {
                failure = Some(error);
                break;
            }
            for file in &change.files {
                if file.path == path {
                    range = moved(range, file);
                }
            }
        }
        let mut files = Vec::new();
        for (file, old) in &before {
            let now = self
                .world()
                .source(file)
                .map(|s| s.text().to_string())
                .unwrap_or_default();
            if &now != old {
                files.push(difference(file, old, &now));
            }
        }
        for (file, old) in &before {
            self.set_source(file, old)?;
        }
        if let Some(error) = failure {
            return Err(error);
        }
        Ok(change_json(&StyleChange { files, label }))
    }

    /// The change that makes the float `element` of `pages` as wide as
    /// `width` points on page `page`: its `width` as a whole percentage of
    /// the body's width there ([`float_drag::float_width`]), set as
    /// [`Host::format_float`] sets it.
    pub fn resize_float(
        &mut self,
        pages: &EditPages,
        element: usize,
        page: usize,
        width: f64,
    ) -> HostResult<Value> {
        let frame = *pages
            .frames()
            .get(page)
            .ok_or_else(|| HostError(format!("the pages have no page {page}")))?;
        if !width.is_finite() || width <= 0.0 {
            return Err(HostError("a float's width is positive".into()));
        }
        let value = float_drag::float_width(&frame, folio_component::Abs::pt(width));
        self.format_float(pages, element, &[("width".into(), Some(value.into()))])
    }

    /// Makes a change in the project, keeping each file's text before the
    /// first change to it in `before`.
    fn apply(
        &mut self,
        change: &StyleChange,
        before: &mut BTreeMap<String, String>,
    ) -> HostResult<()> {
        for file in &change.files {
            let text = self
                .world()
                .source(&file.path)
                .map(|s| s.text().to_string())
                .ok_or_else(|| HostError(format!("no source at {}", file.path)))?;
            if file.range.end > text.len()
                || !text.is_char_boundary(file.range.start)
                || !text.is_char_boundary(file.range.end)
            {
                return Err(HostError(format!("a change out of {}", file.path)));
            }
            before
                .entry(file.path.to_string())
                .or_insert_with(|| text.clone());
            let mut new = text;
            new.replace_range(file.range.clone(), &file.text);
            self.set_source(&file.path, &new)?;
        }
        Ok(())
    }
}

/// Where the bytes `range` stand after `change` in their file: moved by a
/// change before them, grown or shrunk by one inside them.
fn moved(range: std::ops::Range<usize>, change: &FileChange) -> std::ops::Range<usize> {
    let delta = change.text.len() as isize - change.range.len() as isize;
    let shift = |at: usize| (at as isize + delta).max(0) as usize;
    if change.range.end <= range.start {
        shift(range.start)..shift(range.end)
    } else if change.range.start >= range.end {
        range
    } else {
        range.start..shift(range.end).max(range.start)
    }
}

/// The one replacement that turns `old` into `new`.
fn difference(path: &str, old: &str, new: &str) -> FileChange {
    let mut start = old
        .bytes()
        .zip(new.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    while !old.is_char_boundary(start) || !new.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = old[start..]
        .bytes()
        .rev()
        .zip(new[start..].bytes().rev())
        .take_while(|(a, b)| a == b)
        .count();
    while !old.is_char_boundary(old.len() - end) || !new.is_char_boundary(new.len() - end) {
        end -= 1;
    }
    FileChange {
        path: path.into(),
        range: start..old.len() - end,
        text: new[start..new.len() - end].into(),
    }
}
