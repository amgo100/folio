// Folio: this file is Folio's own (Folio's SPEC §14.3, #377).

//! How much work the filters of a drawing take to rasterise, from the tree
//! alone, so that a drawing can be refused, or drawn with fewer pixels,
//! before any pixmap is made.
//!
//! The estimate walks the tree as `render` does and counts, for each group
//! with filters and all that is drawn inside it, the pixels of each layer
//! and of each filter primitive's result. It is a little more than what
//! `render` does.

use std::collections::HashMap;

use tiny_skia::Transform;
use usvg::filter::{Input, Kind};
use usvg::{Group, Node, Paint};

/// The most work the filters of one drawing may take. A unit is one pass
/// over a pixel, about 25 ns on the machines of 2026, and a filter keeps
/// the result of each primitive, of four bytes a pixel, for at least one
/// unit a pixel: about 3 seconds and 512 MB.
pub const MAX_FILTER_WORK: f64 = (1u32 << 27) as f64;

/// The most work the layers and pattern tiles outside filters may take: a
/// unit is one pass over a pixel, as in [`MAX_FILTER_WORK`]. About 25
/// seconds, as drawings hold many clipped groups (#1821).
pub const MAX_LAYER_WORK: f64 = (1u32 << 30) as f64;

/// The most pixels that layers, masks and pattern tiles may hold at once, of
/// four bytes each: 1 GB (#1821).
pub const MAX_LAYER_PIXELS: f64 = (1u32 << 28) as f64;

/// Why a drawing that does not [fit](TreeFilterWork::fits) is refused.
pub const TOO_MUCH_WORK: &str = "its filters, masks or patterns take more work to draw than \
     Folio does; make the filter regions smaller or use fewer filters";

/// The side, in pixels, that a drawing with filters can always be drawn at:
/// one whose filters take more than [`MAX_FILTER_WORK`] even with its longer
/// side at this size is refused, and any other is drawn with as many pixels
/// as the limit allows.
const LEAST_SIDE: f64 = 256.0;

/// The most octaves `feTurbulence` adds up. Each has half the strength of
/// the one before, so the rest would change no channel of eight bits by more
/// than a hundredth of a step.
pub(crate) const MAX_OCTAVES: u32 = 16;

/// What a node drawn inside a filter counts for.
const NODE: f64 = 16.0;

/// The most a drawing may draw, counted as often as its masks, patterns and
/// filters draw it: one for each shape or group and for 16 segments of a
/// path, and [`REUSE`] for each use of a pattern, mask or clip path. So a drawing whose
/// parts draw each other again and again ends the walk.
const MAX_DRAWN: u32 = 1 << 25;

/// What each use of a pattern, mask or clip path counts for, as it can write a stream
/// of its own or makes a pixmap.
const REUSE: u32 = 32;

/// The work of filters as a function of the scale they are drawn at, in
/// pixels per user unit.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FilterWork {
    /// Units that grow with the area: the pixels at scale 1.
    area: f64,
    /// Units that grow with the scale: the pixels layers are rounded out by.
    edge: f64,
    /// Units that do not depend on the scale.
    fixed: f64,
}

impl FilterWork {
    /// The work at a scale.
    pub fn at(&self, scale: f64) -> f64 {
        self.scaled(scale) + self.fixed
    }

    fn scaled(&self, scale: f64) -> f64 {
        (self.area * scale + self.edge) * scale
    }

    /// The largest scale at which what depends on the scale takes at most
    /// `work`; infinite when nothing depends on it.
    pub fn scale_within(&self, work: f64) -> f64 {
        // The root of area·s² + edge·s = work, in the form that loses no
        // digits and holds without an area.
        let root = self.edge + (self.edge * self.edge + 4.0 * self.area * work).sqrt();
        if root > 0.0 {
            2.0 * work / root
        } else {
            f64::INFINITY
        }
    }

    fn add(&mut self, other: FilterWork) {
        self.area += other.area;
        self.edge += other.edge;
        self.fixed += other.fixed;
    }
}

/// The work of all filters of a tree, and of each group with filters that
/// no other such group holds.
#[derive(Clone, Debug, Default)]
pub struct TreeFilterWork {
    total: FilterWork,
    layers: FilterWork,
    peak: FilterWork,
    groups: HashMap<*const Group, FilterWork>,
    drawn: u32,
}

impl TreeFilterWork {
    /// Walks a tree drawn on a canvas of its own size.
    pub fn of(tree: &usvg::Tree) -> Self {
        let size = tree.size();
        Self::on_canvas(tree, size.width(), size.height())
    }

    /// Walks a tree drawn on a canvas of a size in the tree's units, which
    /// layers are cut by.
    pub fn on_canvas(tree: &usvg::Tree, width: f32, height: f32) -> Self {
        Self::of_group(tree.root(), Canvas::new(width, height))
    }

    /// Walks what a node draws on a canvas as large as its layer.
    pub fn of_node(node: &Node) -> Self {
        match (node, node.abs_layer_bounding_box()) {
            (Node::Group(group), Some(b)) => {
                Self::of_group(group, Canvas::new(b.width(), b.height()))
            }
            _ => Self::default(),
        }
    }

    fn of_group(group: &Group, canvas: Canvas) -> Self {
        let mut walk = Walk {
            work: FilterWork::default(),
            layers: FilterWork::default(),
            held: FilterWork::default(),
            peak: FilterWork::default(),
            groups: HashMap::new(),
            drawn: 0,
            inside: false,
            canvas,
        };
        walk.group(group, Transform::identity(), canvas.pixmap());
        TreeFilterWork {
            total: walk.work,
            layers: walk.layers,
            peak: walk.peak,
            groups: walk.groups,
            drawn: walk.drawn,
        }
    }

    /// Whether the filters of a tree take at most [`MAX_FILTER_WORK`] with
    /// its longer side at 256 pixels, so that it can be drawn. False too for
    /// a tree whose masks, patterns or filters draw each other again and
    /// again.
    pub fn fits(tree: &usvg::Tree) -> bool {
        let side = f64::from(tree.size().width().max(tree.size().height()));
        let work = Self::of(tree);
        work.drawn <= MAX_DRAWN && work.total.at(LEAST_SIDE / side) <= MAX_FILTER_WORK
    }

    /// The work of them all, at scales of the tree's own units. Past
    /// [`MAX_FILTER_WORK`] it may leave out the rest of the tree.
    pub fn total(&self) -> FilterWork {
        self.total
    }

    /// The scale, at most, to rasterise the whole tree at, in pixels per
    /// unit: where its filters take at most [`MAX_FILTER_WORK`], the layers
    /// and pattern tiles outside them at most [`MAX_LAYER_WORK`], and what is
    /// held at once at most [`MAX_LAYER_PIXELS`].
    pub fn tree_scale(&self) -> f64 {
        self.total
            .scale_within(MAX_FILTER_WORK)
            .min(self.layers.scale_within(MAX_LAYER_WORK))
            .min(self.peak.scale_within(MAX_LAYER_PIXELS))
    }

    /// The scale, at most, to draw one of the groups at in its own units
    /// (its transform included), so that all of them together take at most
    /// [`MAX_FILTER_WORK`]: each gets its part of that work, by its part
    /// of the area. `None` for a group the walk did not find.
    pub fn group_scale(&self, group: &Group) -> Option<f64> {
        let part = self.groups.get(&std::ptr::from_ref(group))?;
        // At the scale where all fit, what this one takes.
        let scale = self.total.scale_within(MAX_FILTER_WORK);
        if !scale.is_finite() {
            return None;
        }
        let layer = group.layer_bounding_box().transform(group.transform())?;
        let own = Self::of_group(group, Canvas::new(layer.width(), layer.height())).total;
        Some(own.scale_within(part.scaled(scale)))
    }
}

struct Walk {
    work: FilterWork,
    /// The work of the layers and pattern tiles outside filters.
    layers: FilterWork,
    /// The pixels that are held where the walk is, and the most that were.
    held: FilterWork,
    peak: FilterWork,
    groups: HashMap<*const Group, FilterWork>,
    drawn: u32,
    /// Whether the walk is inside a filter.
    inside: bool,
    canvas: Canvas,
}

/// The largest layer: `render` cuts layers to two canvases around the
/// canvas.
#[derive(Clone, Copy)]
struct Canvas {
    width: f64,
    height: f64,
}

impl Canvas {
    fn new(width: f32, height: f32) -> Self {
        Canvas {
            width: f64::from(width) * 5.0,
            height: f64::from(height) * 5.0,
        }
    }

    /// The canvas itself.
    fn pixmap(self) -> Layer {
        Layer {
            width: self.width / 5.0,
            height: self.height / 5.0,
        }
    }
}

/// The pixels of a layer at scale 1, with those it is rounded out by.
#[derive(Clone, Copy)]
struct Layer {
    width: f64,
    height: f64,
}

impl Layer {
    /// So many times its pixels.
    fn pixels(self, times: f64) -> FilterWork {
        FilterWork {
            area: self.width * self.height * times,
            // Up to two pixels and the rounding on each side.
            edge: 5.0 * (self.width + self.height) * times,
            fixed: 25.0 * times,
        }
    }

    fn new(width: f32, height: f32) -> Self {
        Layer {
            width: f64::from(width),
            height: f64::from(height),
        }
    }

    fn cut(self, width: f64, height: f64) -> Self {
        Layer {
            width: self.width.min(width),
            height: self.height.min(height),
        }
    }
}

impl Walk {
    fn over(&self) -> bool {
        // Not `>`, so that a sum that is no number ends the walk too.
        self.drawn > MAX_DRAWN || !(self.work.fixed <= MAX_FILTER_WORK)
    }

    /// Counts a node drawn, inside a filter as work too.
    fn node(&mut self, segments: usize) {
        let sixteens = u32::try_from(segments / 16).unwrap_or(u32::MAX);
        self.drawn = self.drawn.saturating_add(sixteens).saturating_add(1);
        if self.inside {
            self.work.fixed += NODE + segments as f64;
        }
    }

    /// Counts passes over a layer.
    fn passes(&mut self, layer: Layer, passes: f64) {
        let work = if self.inside {
            &mut self.work
        } else {
            &mut self.layers
        };
        work.add(layer.pixels(passes));
    }

    /// Counts the pixels of `layers` layers, held until `held` is set back.
    fn hold(&mut self, layer: Layer, layers: f64) {
        self.held.add(layer.pixels(layers));
        // Each of the three at its most, which is no less than any sum of
        // them that was held.
        self.peak = FilterWork {
            area: self.peak.area.max(self.held.area),
            edge: self.peak.edge.max(self.held.edge),
            fixed: self.peak.fixed.max(self.held.fixed),
        };
    }

    /// A group drawn into `layer`.
    fn group(&mut self, group: &Group, ts: Transform, layer: Layer) {
        self.node(0);
        if self.over() {
            return;
        }
        let ts = ts.pre_concat(group.transform());
        if !self.inside && !group.filters().is_empty() {
            let before = std::mem::take(&mut self.work);
            self.inside = true;
            self.isolated(group, ts);
            self.inside = false;
            let own = std::mem::replace(&mut self.work, before);
            // A group drawn more than once, by a pattern or a mask, may
            // take the least of its parts each time.
            self.groups
                .entry(std::ptr::from_ref(group))
                .and_modify(|least| {
                    if own.scaled(1.0) < least.scaled(1.0) {
                        *least = own;
                    }
                })
                .or_insert(own);
            self.work.add(own);
        } else if group.should_isolate() {
            self.isolated(group, ts);
        } else {
            self.children(group, ts, layer);
        }
    }

    /// A group rasterised in a layer of its own.
    fn isolated(&mut self, group: &Group, ts: Transform) {
        let Some(bounds) = group.layer_bounding_box().transform(ts) else {
            return;
        };
        let layer =
            Layer::new(bounds.width(), bounds.height()).cut(self.canvas.width, self.canvas.height);
        let held = self.held;
        self.hold(layer, 1.0);
        self.passes(layer, 2.0);
        self.children(group, ts, layer);
        for filter in group.filters() {
            // `render` keeps the whole region of a filter with a tile.
            let mut layer = layer;
            if has_tile(filter)
                && let Some(region) = filter.rect().transform(ts)
            {
                layer = Layer::new(region.width(), region.height());
            }
            for primitive in filter.primitives() {
                if self.over() {
                    return;
                }
                self.passes(layer, passes_of(primitive.kind()));
                if let Kind::Image(image) = primitive.kind() {
                    let (sx, sy) = ts.get_scale();
                    self.group(image.root(), Transform::from_scale(sx, sy), layer);
                }
            }
        }
        self.clip_and_mask(group, ts, layer);
        self.held = held;
    }

    fn children(&mut self, group: &Group, ts: Transform, layer: Layer) {
        for node in group.children() {
            if self.over() {
                return;
            }
            match node {
                Node::Group(group) => self.group(group, ts, layer),
                Node::Path(path) => self.path(path, ts, layer),
                Node::Text(text) => self.group(text.flattened(), ts, layer),
                Node::Image(image) => {
                    let drawing = match image.kind() {
                        usvg::ImageKind::SVG(tree) => Some(tree),
                        _ => None,
                    };
                    // A drawing is drawn into a layer as large as the one it
                    // is in, and has it as its canvas; outside filters, a
                    // raster is drawn as a shape is.
                    if self.inside || drawing.is_some() {
                        self.passes(layer, 2.0);
                    }
                    if let Some(tree) = drawing {
                        let (canvas, held) = (self.canvas, self.held);
                        self.hold(layer, 1.0);
                        self.canvas = Canvas {
                            width: layer.width * 5.0,
                            height: layer.height * 5.0,
                        };
                        self.group(tree.root(), ts, layer);
                        (self.canvas, self.held) = (canvas, held);
                    }
                }
            }
        }
    }

    fn path(&mut self, path: &usvg::Path, ts: Transform, layer: Layer) {
        self.node(path.data().len());
        if self.inside {
            // Painting a shape is much faster than a pass of a filter.
            const PAINT: f64 = 1.0 / 16.0;
            let bounds = path.stroke_bounding_box().transform(ts);
            let painted = bounds.map_or(layer, |b| {
                Layer::new(b.width(), b.height()).cut(layer.width, layer.height)
            });
            self.passes(painted, PAINT);
        }
        let paints = [
            path.fill().map(usvg::Fill::paint),
            path.stroke().map(usvg::Stroke::paint),
        ];
        for paint in paints.into_iter().flatten() {
            if let Paint::Pattern(pattern) = paint {
                self.drawn = self.drawn.saturating_add(REUSE);
                let (sx, sy) = ts.pre_concat(pattern.transform()).get_scale();
                let rect = pattern.rect();
                // A tile is not cut to the canvas.
                let tile = Layer::new(rect.width() * sx, rect.height() * sy);
                let held = self.held;
                self.hold(tile, 1.0);
                self.passes(tile, 1.0);
                self.group(pattern.root(), Transform::from_scale(sx, sy), tile);
                self.held = held;
            }
        }
    }

    fn clip_and_mask(&mut self, group: &Group, ts: Transform, layer: Layer) {
        if let Some(clip) = group.clip_path() {
            self.clip(clip, ts, layer);
        }
        let held = self.held;
        let mut mask = group.mask();
        while let Some(this) = mask {
            if self.over() {
                return;
            }
            self.hold(layer, 1.25);
            self.passes(layer, 3.0);
            self.drawn = self.drawn.saturating_add(REUSE);
            self.group(this.root(), ts, layer);
            mask = this.mask();
        }
        self.held = held;
    }

    fn clip(&mut self, clip: &usvg::ClipPath, ts: Transform, layer: Layer) {
        let held = self.held;
        let mut clip = Some(clip);
        while let Some(this) = clip {
            if self.over() {
                return;
            }
            self.hold(layer, 1.25);
            self.passes(layer, 2.0);
            self.drawn = self.drawn.saturating_add(REUSE);
            self.clip_children(this.root(), ts.pre_concat(this.transform()), layer);
            clip = this.clip_path();
        }
        self.held = held;
    }

    /// What a clip path draws: paths alone, a group with a clip path of its
    /// own in a layer as large as the one it clips.
    fn clip_children(&mut self, group: &Group, ts: Transform, layer: Layer) {
        self.node(0);
        for node in group.children() {
            if self.over() {
                return;
            }
            match node {
                Node::Group(group) => {
                    let ts = ts.pre_concat(group.transform());
                    let held = self.held;
                    if let Some(clip) = group.clip_path() {
                        self.hold(layer, 1.0);
                        self.passes(layer, 2.0);
                        self.clip(clip, ts, layer);
                    }
                    self.clip_children(group, ts, layer);
                    self.held = held;
                }
                Node::Path(path) => self.path(path, ts, layer),
                Node::Text(text) => self.clip_children(text.flattened(), ts, layer),
                Node::Image(_) => {}
            }
        }
    }
}

/// Whether a filter repeats a tile, which may lie outside its layer.
pub(crate) fn has_tile(filter: &usvg::filter::Filter) -> bool {
    let mut primitives = filter.primitives().iter();
    primitives.any(|primitive| matches!(primitive.kind(), Kind::Tile(_)))
}

/// How many passes over its layer a filter primitive takes, as measured.
fn passes_of(kind: &Kind) -> f64 {
    // The layer is copied for each input that is the source itself.
    let copies = [Input::SourceGraphic, Input::SourceAlpha]
        .iter()
        .filter(|input| kind.has_input(input))
        .count() as f64;
    copies
        + match kind {
            Kind::Offset(_) | Kind::Flood(_) | Kind::Tile(_) | Kind::Image(_) => 2.0,
            Kind::Merge(merge) => 1.0 + 2.0 * merge.inputs().len() as f64,
            Kind::Blend(_)
            | Kind::Composite(_)
            | Kind::ColorMatrix(_)
            | Kind::ComponentTransfer(_)
            | Kind::DisplacementMap(_) => 3.0,
            Kind::DiffuseLighting(_) | Kind::SpecularLighting(_) => 5.0,
            Kind::Morphology(_) => 6.0,
            Kind::GaussianBlur(_) => 10.0,
            Kind::DropShadow(_) => 12.0,
            Kind::ConvolveMatrix(fe) => {
                let matrix = fe.matrix();
                2.0 + f64::from(matrix.columns()) * f64::from(matrix.rows()) / 2.0
            }
            Kind::Turbulence(fe) => 5.0 + 2.0 * f64::from(fe.num_octaves().min(MAX_OCTAVES)),
        }
}
