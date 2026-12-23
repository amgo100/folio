//! Dragging floats and resizing objects for an editor (SPEC §12.4,
//! "Editing objects"; #150): the places a float may be dropped on a page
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
    /// the project's mode says: one replacement per file, from the
    /// sources as they are. A setting after the first is made in a world
    /// detached from the project, so the project is never changed. Fails
    /// where the pages are of another revision than the sources, where the
    /// element is not a float written in a file, and where
    /// `format_element_hint` refuses (in strict mode without an overrides
    /// sheet, say).
    pub fn format_float(
        &self,
        pages: &EditPages,
        element: usize,
        set: &[(String, Option<String>)],
    ) -> HostResult<Value> {
        if element >= pages.handles().len() || !pages.handles().is_float(element) {
            return Err(HostError("the element is not a float".into()));
        }
        self.format_written(pages, element, set)
    }

    /// The change that makes the image or drawing `element` of `pages` as
    /// wide as `width` points on page `page`: its `width` as a whole
    /// percentage of the box around it, or in a `wrap` float of the width
    /// there is in the body ([`float_drag::object_width`]), set
    /// as [`Host::format_float`] sets a float's properties.
    pub fn resize_object(
        &self,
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
            return Err(HostError("a width is positive".into()));
        }
        let handles = pages.handles();
        let floats = element < handles.len()
            && (handles.ancestors(element).into_iter()).any(|i| handles.is_float(i));
        let wrapped = if floats && pages.revision == self.revision() {
            let key = pages.key();
            let (variant, version) = (key.variant.as_ref(), key.version.as_ref());
            let text = folio::text_versioned(self.world(), key.target, variant, version);
            let styled = folio::styles(self.world(), key.target, variant);
            match (text, styled) {
                (Ok(Some(text)), Ok(Some(styled))) => {
                    float_drag::wrapped_line(handles, &frame, element, &text, &styled)
                }
                _ => None,
            }
        } else {
            None
        };
        let value = float_drag::object_width(
            pages.handles(),
            &frame,
            page,
            element,
            folio_component::Abs::pt(width),
            wrapped,
        )
        .ok_or_else(|| HostError("only an image or a drawing on the page is resized".into()))?;
        self.format_written(pages, element, &[("width".into(), Some(value.into()))])
    }

    pub(crate) fn format_written(
        &self,
        pages: &EditPages,
        element: usize,
        set: &[(String, Option<String>)],
    ) -> HostResult<Value> {
        if pages.revision != self.revision() {
            return Err(HostError(
                "the pages are of an earlier revision: lay them out again".into(),
            ));
        }
        let Some((path, mut range)) = float_drag::written(self.world(), pages.handles(), element)
        else {
            return Err(HostError("the element is not written in a file".into()));
        };
        let key = pages.key();
        // Each file's text before, and as the settings so far leave it.
        let mut before: BTreeMap<String, String> = BTreeMap::new();
        let mut now: BTreeMap<String, String> = BTreeMap::new();
        let mut scratch: Option<folio::World> = None;
        let mut label = None;
        for (i, (property, value)) in set.iter().enumerate() {
            let world = scratch.as_ref().unwrap_or(self.world());
            let change = style_edit::format_element_hint(
                world,
                key.target,
                key.variant.as_ref(),
                &path,
                range.clone(),
                property,
                value.as_deref(),
            )
            .map_err(|e| HostError(e.to_string()))?;
            label = change.label.clone().or(label);
            for file in &change.files {
                let text = match now.get(file.path.as_str()) {
                    Some(text) => text.clone(),
                    None => world
                        .source(&file.path)
                        .map(|s| s.text().to_string())
                        .ok_or_else(|| HostError(format!("no source at {}", file.path)))?,
                };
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
                now.insert(file.path.to_string(), new);
                if file.path == path {
                    range = moved(range, file);
                }
            }
            if i + 1 < set.len() && !change.files.is_empty() {
                let world = scratch.get_or_insert_with(|| self.world().detached());
                for file in &change.files {
                    world
                        .set_source(&file.path, &now[file.path.as_str()])
                        .map_err(|e| HostError(e.to_string()))?;
                }
            }
        }
        let files = before
            .iter()
            .filter(|(file, old)| now.get(file.as_str()) != Some(old))
            .map(|(file, old)| difference(file, old, &now[file.as_str()]))
            .collect();
        Ok(change_json(&StyleChange { files, label }))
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
        // The change overlaps the element: it starts where the change does,
        // if that is before it, and ends where its end moved.
        let start = range.start.min(change.range.start);
        start..shift(range.end).max(start)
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
