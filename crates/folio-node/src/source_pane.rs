//! What the source pane asks of the core (SPEC §12.3, §12.4, #157), as
//! plain JSON values with byte offsets in the sources' UTF-8 text:
//!
//! - [`Host::definition`]: where what is written at a place is defined
//!   (`folio::definition`): places in the project's sources, or the schema
//!   page of an element no file declares.
//! - [`Host::rename`]: the edits of each file that rename the label written
//!   at a place (`folio::rename`), which the editor makes as `editSource`
//!   transactions, or why it cannot be renamed. The core changes nothing.
//! - [`Host::source_at`]: *Edit source* from the pages. What a page shows
//!   at a point, with its editability class (`folio::editable`) and where
//!   the source pane jumps to edit it: the text itself where it is
//!   written as it is, else the call, the definition, the loop or the row
//!   of the data file that made it.

use folio::definition::Target as Defined;
use folio::editable::{Class, Classifier, Editable, Place};
use folio::span_map;
use folio_component::{Fragment, FragmentItem, Point};
use serde_json::{Value, json};

use crate::host::{Host, HostError, HostResult, failed};

fn place(place: &Place) -> Value {
    json!({
        "path": place.path.as_str(),
        "range": { "start": place.bytes.start, "end": place.bytes.end },
    })
}

fn class(class: Class) -> &'static str {
    match class {
        Class::Literal => "literal",
        Class::Instance => "instance",
        Class::Generated => "generated",
    }
}

fn editable(found: &Editable) -> Value {
    json!({
        "class": class(found.class),
        "node": place(&found.node),
        "call": found.call.as_ref().map(place),
        "definition": found.definition.as_ref().map(place),
        "jump": place(&found.jump),
    })
}

/// The glyph a point falls on, painted last where several do: between its
/// pen position and its advance across, and from a size above its baseline
/// to a quarter of a size below.
fn glyph_at<'a>(page: &'a Fragment, at: Point) -> Option<span_map::Placed<'a>> {
    let (x, y) = (at.x.to_pt(), at.y.to_pt());
    span_map::glyphs(page).into_iter().rev().find(|placed| {
        let size = placed.run.size.to_pt();
        let left = placed.pos.x.to_pt();
        let advance = placed.glyph.x_advance.at(placed.run.size).to_pt();
        let (left, right) = if advance < 0.0 {
            (left + advance, left)
        } else {
            (left, left + advance)
        };
        let base = placed.pos.y.to_pt();
        left <= x && x <= right && base - size <= y && y <= base + size / 4.0
    })
}

/// What is drawn at a point that no glyph covers: the innermost object box
/// or image, or else fragment, of a source node that holds it, inside `fragment` and,
/// where `own`, `fragment` itself (not the page's, which would answer for
/// its margins).
fn box_at(
    fragment: &Fragment,
    origin: Point,
    at: Point,
    classifier: &Classifier<'_>,
    own: bool,
) -> Option<Editable> {
    let inside = |pos: Point, w: f64, h: f64| {
        let (x, y) = (at.x.to_pt() - pos.x.to_pt(), at.y.to_pt() - pos.y.to_pt());
        (0.0..=w).contains(&x) && (0.0..=h).contains(&y)
    };
    if !inside(
        origin,
        fragment.size.width.to_pt(),
        fragment.size.height.to_pt(),
    ) {
        return None;
    }
    for (pos, item) in fragment.items.iter().rev() {
        let pos = Point::new(origin.x + pos.x, origin.y + pos.y);
        match item {
            FragmentItem::Group(group) => {
                if let Some(found) = box_at(group, pos, at, classifier, true) {
                    return Some(found);
                }
            }
            FragmentItem::Object(object)
                if !object.location.source.is_detached()
                    && inside(pos, object.size.width.to_pt(), object.size.height.to_pt()) =>
            {
                if let Some(found) = classifier.object(object) {
                    return Some(found);
                }
            }
            FragmentItem::Image(image)
                if !image.location.source.is_detached()
                    && inside(pos, image.size.width.to_pt(), image.size.height.to_pt()) =>
            {
                if let Some(found) = classifier.image(image) {
                    return Some(found);
                }
            }
            _ => {}
        }
    }
    if !own || fragment.source.is_detached() {
        None
    } else {
        classifier.fragment(fragment)
    }
}

impl Host {
    /// Where what is written at byte `byte` of the source at `path` is
    /// defined: a list of `{ kind: "source", path, range }` and `{ kind:
    /// "schema", name, text }`, the schema page's Markdown. Empty where
    /// nothing defined is written there.
    pub fn definition(&self, path: &str, byte: usize) -> Value {
        let world = self.world();
        let found: Vec<Value> = folio::definition::definition(world, path, byte)
            .iter()
            .filter_map(|target| match target {
                Defined::Source { path, range } => Some(json!({
                    "kind": "source",
                    "path": path.as_str(),
                    "range": { "start": range.start, "end": range.end },
                })),
                Defined::Schema(name) => Some(json!({
                    "kind": "schema",
                    "name": name.as_str(),
                    "text": folio::definition::schema_text(world, name),
                })),
                _ => None,
            })
            .collect();
        Value::Array(found)
    }

    /// The edits that rename the label written at byte `byte` of the
    /// source at `path` to `to`: `{ from, to, files: [{ path, edits: [{
    /// range, text }] }] }`, each file's edits in the order of their
    /// ranges. Fails, with why, where nothing there can be renamed to
    /// `to`. Changes nothing.
    pub fn rename(&self, path: &str, byte: usize, to: &str) -> HostResult<Value> {
        let renamed = folio::rename::rename(self.world(), path, byte, to)
            .map_err(|error| HostError(error.to_string()))?;
        let files: Vec<Value> = renamed
            .files
            .iter()
            .map(|(path, edits)| {
                let edits: Vec<Value> = edits
                    .iter()
                    .map(|edit| {
                        json!({
                            "range": { "start": edit.range.start, "end": edit.range.end },
                            "text": edit.text.as_str(),
                        })
                    })
                    .collect();
                json!({ "path": path.as_str(), "edits": edits })
            })
            .collect();
        Ok(json!({
            "from": renamed.from.as_str(),
            "to": renamed.to.as_str(),
            "files": files,
        }))
    }

    /// What page `page` of a build (`pdf` or `live`) shows at `x`, `y`
    /// (points from the page's top-left corner): `{ class, node, call,
    /// definition, jump }`, its class `literal`, `instance` or
    /// `generated`, each place `{ path, range }` and `jump` where *Edit
    /// source* opens the source pane. `null` where nothing of a source is
    /// drawn there.
    pub fn source_at(
        &self,
        target: &str,
        variant: Option<&str>,
        version: Option<&str>,
        page: usize,
        x: f64,
        y: f64,
    ) -> HostResult<Option<Value>> {
        self.source_at_in(target, variant, version, page, x, y, false)
    }

    /// [`Host::source_at`] on the build's pages, or with `ghosts` on its
    /// pages with what its variant hides faded in ([`folio::ghosts`]).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn source_at_in(
        &self,
        target: &str,
        variant: Option<&str>,
        version: Option<&str>,
        page: usize,
        x: f64,
        y: f64,
        ghosts: bool,
    ) -> HostResult<Option<Value>> {
        let key = Host::build_key(variant, target, version)?;
        if matches!(key.target, folio::Target::Docx | folio::Target::Pptx) {
            return Err(HostError(format!(
                "a {} build is not laid out in pages: edit the PDF build",
                key.target.as_str()
            )));
        }
        let world = self.world();
        let (variant, version) = (key.variant.as_ref(), key.version.as_ref());
        let pages = if ghosts {
            folio::ghosts::ghost_pages(world, key.target, variant, version)
                .map_err(failed)?
                .map(|ghosts| ghosts.pages)
        } else {
            folio::pages_versioned(world, key.target, variant, version).map_err(failed)?
        }
        .ok_or_else(|| HostError("the build has no pages: it fails before layout".into()))?;
        let Some(page) = pages.pages.get(page) else {
            return Ok(None);
        };
        let classifier = Classifier::new(world, key.variant.as_ref()).map_err(failed)?;
        let at = Point::new(folio_component::Abs::pt(x), folio_component::Abs::pt(y));
        let found = match glyph_at(&page.fragment, at) {
            Some(placed) => classifier.placed(&placed),
            None => None,
        }
        .or_else(|| box_at(&page.fragment, Point::zero(), at, &classifier, false));
        Ok(found.as_ref().map(editable))
    }
}
