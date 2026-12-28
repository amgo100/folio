//! Graphic editing for hosts (SPEC §9.6, §12.4, #156): a drawing read as
//! parts a pointer selects and drags ([`Host::graphic`]), points written by
//! dragging as one transaction each ([`Editing::graphic_edit`]), and a
//! label dragged along its line as a `label-position` change
//! ([`Host::graphic_label`]), which a host makes as an `editSource`
//! operation, as the style edits of [`crate::style_edit`] are made.
//!
//! Offsets are bytes of the sources' UTF-8 text; places on the page are in
//! points from the page's top-left corner; coordinates of a drawing are in
//! its units, `y` growing upwards.

use std::ops::Range;

use folio::Point;
use folio::edit::graphic::NewPrimitive;
use folio::graphic::{Graphic, OwnPoint, Part};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::edit::{EditEvent, Editing, error};
use crate::host::{Host, HostError, HostResult};

/// One drag as JSON gives it.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum GraphicOp {
    /// `{"op": "setPoint", "point": {start, end}, "x": 2, "y": 3.5}`: new
    /// coordinates for the point whose literal is at `point`.
    SetPoint {
        /// The point's bytes.
        point: Range<usize>,
        /// Its new `x`, in the drawing's units.
        x: f64,
        /// Its new `y`.
        y: f64,
    },
    /// `{"op": "move", "call": {start, end}, "dx": 0.5, "dy": 0}`: every
    /// point of the primitive whose call is at `call` moved.
    Move {
        /// The call's bytes.
        call: Range<usize>,
        /// How far along `x`, in the drawing's units.
        dx: f64,
        /// How far along `y`.
        dy: f64,
    },
    /// `{"op": "add", "draw": {start, end}, "primitive": {"kind": "rect",
    /// "from": [0, 0], "to": [2, 1]}}`: a new primitive at the end of the
    /// body of the `#draw` call at `draw` (API 0.2.37).
    Add {
        /// The `#draw` call's bytes, as the graphic's `call` gives them.
        draw: Range<usize>,
        /// What it gains.
        primitive: NewPrimitiveJson,
    },
    /// `{"op": "delete", "call": {start, end}}`: the primitive whose call
    /// is at `call` taken away (API 0.2.37).
    Delete {
        /// The call's bytes.
        call: Range<usize>,
    },
    /// `{"op": "setCenter", "draw": {start, end}, "x": 1.5, "y": 0}`: the
    /// drawing's own centre (API 0.2.54).
    SetCenter {
        /// The `#draw` call's bytes.
        draw: Range<usize>,
        /// Its `x`, in the drawing's units.
        x: f64,
        /// Its `y`.
        y: f64,
    },
    /// `{"op": "setBaseline", "draw": {start, end}, "y": 0.5}`: the
    /// drawing's own baseline (API 0.2.54).
    SetBaseline {
        /// The `#draw` call's bytes.
        draw: Range<usize>,
        /// Its height, in the drawing's units.
        y: f64,
    },
}

/// A new primitive as JSON gives it, in the drawing's units.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum NewPrimitiveJson {
    /// `{"kind": "rect", "from": [x, y], "to": [x, y]}`.
    Rect {
        /// One corner.
        from: [f64; 2],
        /// The opposite corner.
        to: [f64; 2],
    },
    /// `{"kind": "circle", "centre": [x, y], "radius": r}`.
    Circle {
        /// Its centre.
        centre: [f64; 2],
        /// Its radius.
        radius: f64,
    },
    /// `{"kind": "path", "points": [[x, y], ..]}`.
    Path {
        /// Its points.
        points: Vec<[f64; 2]>,
    },
    /// `{"kind": "arrow", "from": [x, y], "to": [x, y]}`.
    Arrow {
        /// Where it starts.
        from: [f64; 2],
        /// Where its head is.
        to: [f64; 2],
    },
    /// `{"kind": "label", "at": [x, y], "text": "v"}`.
    Label {
        /// Where it stands.
        at: [f64; 2],
        /// Its text.
        text: String,
    },
}

impl From<&NewPrimitiveJson> for NewPrimitive {
    fn from(p: &NewPrimitiveJson) -> Self {
        match p {
            NewPrimitiveJson::Rect { from, to } => Self::Rect {
                from: *from,
                to: *to,
            },
            NewPrimitiveJson::Circle { centre, radius } => Self::Circle {
                centre: *centre,
                radius: *radius,
            },
            NewPrimitiveJson::Path { points } => Self::Path {
                points: points.clone(),
            },
            NewPrimitiveJson::Arrow { from, to } => Self::Arrow {
                from: *from,
                to: *to,
            },
            NewPrimitiveJson::Label { at, text } => Self::Label {
                at: *at,
                text: text.as_str().into(),
            },
        }
    }
}

fn range(r: &Range<usize>) -> Value {
    json!({ "start": r.start, "end": r.end })
}

fn point(p: Point) -> Value {
    json!({ "x": p.x.to_pt(), "y": p.y.to_pt() })
}

fn own_json(p: &OwnPoint) -> Value {
    json!({
        "at": p.at,
        "page": point(p.page),
        "written": p.written,
        "draggable": p.draggable,
    })
}

fn part_json(part: &Part) -> Value {
    json!({
        "element": part.element.as_str(),
        "classes": part.classes,
        "label": part.label.as_deref(),
        "call": part.call.as_ref().map(range),
        "geometry": part.geometry.as_deref(),
        "outline": part.outline.iter().map(|p| point(*p)).collect::<Vec<_>>(),
        "closed": part.closed,
        "labelBox": part.label_box.map(|r| json!({
            "x": r.origin.x.to_pt(),
            "y": r.origin.y.to_pt(),
            "width": r.size.width.to_pt(),
            "height": r.size.height.to_pt(),
        })),
        "points": part.points.iter().map(|p| json!({
            "at": p.at,
            "page": point(p.page),
            "range": range(&p.range),
            "draggable": p.draggable,
        })).collect::<Vec<_>>(),
        "movable": part.movable,
        "deletable": part.deletable,
        "rules": part.rules.iter().map(|r| json!({
            "selector": r.selector.as_str(),
            "path": r.place.as_ref().map(|(p, _)| p.as_str()),
            "range": r.place.as_ref().map(|(_, b)| range(b)),
            "properties": r.properties,
        })).collect::<Vec<_>>(),
    })
}

/// A drawing as JSON: `{ path, call, page, frame, origin, unit, grid, parts,
/// extendable, center, baseline }`, `frame` its box on the page (`{ x, y, width, height }`), `origin`
/// where its point `(0, 0)` stands, `unit` the length of its units in
/// points along `x` and `y`, `grid` the grid drags snap to in its units,
/// and each part `{ element, classes, label, call, geometry, outline,
/// closed, labelBox, points, movable, deletable, rules }`, each point `{ at: [x, y],
/// page: { x, y }, range, draggable }`, each rule `{ selector, path,
/// range, properties }`, highest priority first. `center` and `baseline`
/// are its own points (SPEC §7.1), or the middle and the foot of its box:
/// `{ at, page, written, draggable }`.
pub fn graphic_json(graphic: &Graphic) -> Value {
    json!({
        "path": graphic.path.as_str(),
        "call": range(&graphic.call),
        "page": graphic.page,
        "frame": {
            "x": graphic.frame.origin.x.to_pt(),
            "y": graphic.frame.origin.y.to_pt(),
            "width": graphic.frame.size.width.to_pt(),
            "height": graphic.frame.size.height.to_pt(),
        },
        "origin": point(graphic.origin),
        "unit": graphic.unit,
        "grid": graphic.grid,
        "parts": graphic.parts.iter().map(part_json).collect::<Vec<_>>(),
        "extendable": graphic.extendable,
        "center": own_json(&graphic.center),
        "baseline": own_json(&graphic.baseline),
    })
}

impl Host {
    fn read_graphic(
        &self,
        target: &str,
        variant: Option<&str>,
        version: Option<&str>,
        path: &str,
        at: usize,
    ) -> HostResult<Option<(Graphic, folio::BuildKey)>> {
        let key = Host::build_key(variant, target, version)?;
        let found = folio::graphic::graphic_versioned(
            self.world(),
            key.target,
            key.variant.as_ref(),
            key.version.as_ref(),
            path,
            at,
        )
        .map_err(|e| HostError(e.to_string()))?;
        Ok(found.map(|g| (g, key)))
    }

    /// The drawing written around byte `at` of the content file at `path`,
    /// as the build of `target` and `variant` lays it out
    /// ([`graphic_json`]), or `null`.
    pub fn graphic(
        &self,
        target: &str,
        variant: Option<&str>,
        path: &str,
        at: usize,
    ) -> HostResult<Value> {
        self.graphic_in(target, variant, None, path, at)
    }

    /// The drawing around byte `at` of `path` in a shuffled version, placed on
    /// that version's pages (API 0.2.29); without a
    /// version it is [`Host::graphic`].
    pub fn graphic_in(
        &self,
        target: &str,
        variant: Option<&str>,
        version: Option<&str>,
        path: &str,
        at: usize,
    ) -> HostResult<Value> {
        Ok(self
            .read_graphic(target, variant, version, path, at)?
            .map_or(Value::Null, |(g, _)| graphic_json(&g)))
    }

    /// The change that sets the `label-position` of part `part` of the
    /// drawing around byte `at` to where its label was dragged, `(x, y)` on
    /// the page: `{ files: [{ path, range, text }], label }`, a local
    /// override in local mode, an id rule of the overrides sheet in strict
    /// mode.
    #[allow(clippy::too_many_arguments)]
    pub fn graphic_label(
        &self,
        target: &str,
        variant: Option<&str>,
        path: &str,
        at: usize,
        part: usize,
        x: f64,
        y: f64,
    ) -> HostResult<Value> {
        self.graphic_label_in(target, variant, None, path, at, part, x, y)
    }

    /// [`Host::graphic_label`] for a drawing on the pages of a shuffled version (API 0.2.29).
    #[allow(clippy::too_many_arguments)]
    pub fn graphic_label_in(
        &self,
        target: &str,
        variant: Option<&str>,
        version: Option<&str>,
        path: &str,
        at: usize,
        part: usize,
        x: f64,
        y: f64,
    ) -> HostResult<Value> {
        let (graphic, key) = self
            .read_graphic(target, variant, version, path, at)?
            .ok_or_else(|| HostError(format!("no drawing is written at byte {at} of {path}")))?;
        // A label's position is written as a style edit of the element the
        // variant's build has at the call, which a drawing only some
        // versions make (under `#if version == ..`) lacks.
        if key.version.is_some()
            && self
                .read_graphic(target, variant, None, path, at)?
                .is_none()
        {
            return Err(HostError(
                "only some versions draw this drawing, so its labels cannot be dragged yet: \
                 set `label-position` in the source"
                    .into(),
            ));
        }
        let point = Point::new(folio::Abs::pt(x), folio::Abs::pt(y));
        folio::graphic::label_position(
            self.world(),
            key.target,
            key.variant.as_ref(),
            &graphic,
            part,
            point,
        )
        .map(|c| crate::style_edit::change_json(&c))
        .map_err(|e| HostError(e.to_string()))
    }
}

impl Editing {
    /// Makes one drag of a drawing's points as a transaction of the buffer
    /// at `path`, merged into the last step of `group` if given (a drag's
    /// moves, one undo step); answers the editing event.
    pub fn graphic_edit(
        &mut self,
        host: &mut Host,
        path: &str,
        label: &str,
        group: Option<u64>,
        op: &GraphicOp,
    ) -> HostResult<EditEvent> {
        let changes = self
            .editor
            .transact(host.world_mut(), path, label, group, |tx| match op {
                GraphicOp::SetPoint { point, x, y } => tx.graphic_set_point(point.clone(), *x, *y),
                GraphicOp::Move { call, dx, dy } => tx.graphic_move(call.clone(), *dx, *dy),
                GraphicOp::Add { draw, primitive } => tx
                    .graphic_add(draw.clone(), &NewPrimitive::from(primitive))
                    .map(drop),
                GraphicOp::Delete { call } => tx.graphic_delete(call.clone()),
                GraphicOp::SetCenter { draw, x, y } => tx.graphic_set_center(draw.clone(), *x, *y),
                GraphicOp::SetBaseline { draw, y } => tx.graphic_set_baseline(draw.clone(), *y),
            })
            .map_err(error)?;
        self.event(path, changes)
    }
}
