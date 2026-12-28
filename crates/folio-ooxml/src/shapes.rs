//! Drawings as editable Office shapes (SPEC §9.4, §11.2, §11.3): a
//! drawing's primitives as a DrawingML group, `p:grpSp` of `p:sp` in a
//! slide and `wpg:wgp` of `wps:wsp` in a Word document.
//!
//! The writer takes a [`Drawing`], a drawing as its primitives, which the
//! caller makes from the drawing layout resolved (#1130): every length in
//! EMU from the drawing's top-left corner, `y` growing downwards. A shape
//! is a preset where its primitive is one (a rectangle, an ellipse) and a
//! custom geometry otherwise. A line's dashes, caps, joins and alpha are
//! the line's own; hatching comes as the strokes it draws, and symbols as
//! the outlines they draw. A head or tail is written as a DrawingML line
//! end only where [`native_end`] says Office draws that kind as Folio
//! does, else as the outline Folio draws, a shape of its own beside the
//! line. A label is a text box of runs and Office Math. Groups nest.
//!
//! [`coverage`] says whether the writer can express a drawing: one it
//! cannot is written as its picture instead, with an export-report entry
//! saying why ([`crate::report::ReportItem::Picture`]).
//!
//! Every shape and label is named in the selection pane by its element
//! and classes, and logged with its provenance for the leak check
//! (SPEC §6.4), as runs and pictures are.

use crate::omml::{self, Math};
use crate::provenance::ProvenanceId;
use crate::theme::{ColorSlot, Rgb};
use crate::xml::XmlWriter;

/// The namespace of Word 2010's groups of shapes (`wpg:`).
pub const WORD_GROUP: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingGroup";

/// The largest coordinate, in EMU, that a shape of the writer takes: a
/// little over 200 feet, well inside DrawingML's `ST_Coordinate`, and far
/// more than any page or slide.
pub const MAX_COORDINATE: i64 = 2_000_000_000;

/// The widest line, in EMU, that DrawingML takes (`ST_LineWidth`).
pub const MAX_LINE_WIDTH: i64 = 20_116_800;

/// A drawing as editable shapes (see the module docs).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Drawing {
    /// Its width, in EMU.
    pub width: i64,
    /// Its height, in EMU.
    pub height: i64,
    /// Its name in the selection pane: its element's, such as `draw`.
    pub name: String,
    /// Its description (`alt`), on the group.
    pub alt: String,
    /// Its primitives and groups, back to front.
    pub items: Vec<Item>,
    /// Where it comes from (SPEC §6.4).
    pub provenance: ProvenanceId,
}

impl Drawing {
    /// Calls `f` on every provenance the drawing holds: its own, its
    /// groups', shapes', labels', their runs' and formulas', and what it
    /// cannot express: for a caller that renumbers them.
    pub fn provenances_mut(&mut self, f: &mut dyn FnMut(&mut ProvenanceId)) {
        fn items(list: &mut [Item], f: &mut dyn FnMut(&mut ProvenanceId)) {
            for item in list {
                match item {
                    Item::Shape(shape) => shape.provenances_mut(f),
                    Item::Label(label) => label_provenances(label, f),
                    Item::Group(group) => {
                        f(&mut group.provenance);
                        items(&mut group.items, f);
                    }
                    Item::Unsupported { provenance, .. } => f(provenance),
                }
            }
        }
        f(&mut self.provenance);
        items(&mut self.items, f);
    }

    /// The drawing in the box of what it draws, its lines' width aside,
    /// with the place of that box in its own; `None` where it draws
    /// nothing.
    pub fn trimmed(mut self) -> Option<(Pt, Self)> {
        let (left, top, right, bottom) = items_bounds(&self.items, Flavour::Slide)?;
        shift(&mut self.items, (-left, -top));
        self.width = (right - left).max(1);
        self.height = (bottom - top).max(1);
        Some(((left, top), self))
    }

    /// Its labels, in document order, those written as a shape's own
    /// text among them.
    pub fn labels(&self) -> Vec<&Label> {
        fn items<'a>(list: &'a [Item], out: &mut Vec<&'a Label>) {
            for item in list {
                match item {
                    Item::Shape(shape) => out.extend(shape.text.as_deref()),
                    Item::Label(label) => out.push(label),
                    Item::Group(group) => items(&group.items, out),
                    _ => {}
                }
            }
        }
        let mut out = Vec::new();
        items(&self.items, &mut out);
        out
    }
}

fn label_provenances(label: &mut Label, f: &mut dyn FnMut(&mut ProvenanceId)) {
    f(&mut label.provenance);
    for piece in &mut label.pieces {
        match piece {
            Piece::Run { provenance, .. } => f(provenance),
            Piece::Math { math, .. } => f(&mut math.provenance),
        }
    }
}

/// Moves items by `by`.
pub fn shift(items: &mut [Item], by: Pt) {
    let move_by = |p: &mut Pt| *p = (p.0 + by.0, p.1 + by.1);
    let paths = |paths: &mut Vec<Path>| {
        for segment in paths.iter_mut().flat_map(|p| &mut p.segments) {
            match segment {
                Segment::Move(p) | Segment::Line(p) => move_by(p),
                Segment::Cubic(a, b, c) => [a, b, c].into_iter().for_each(move_by),
                Segment::Close => {}
            }
        }
    };
    for item in items {
        match item {
            Item::Shape(shape) => {
                match &mut shape.geometry {
                    Geometry::Preset { at, .. } => move_by(at),
                    Geometry::Line { from, to } => [from, to].into_iter().for_each(move_by),
                    Geometry::Custom(custom) => paths(custom),
                }
                if let Some(line) = &mut shape.line {
                    for end in line.head.iter_mut().chain(&mut line.tail) {
                        paths(&mut end.drawn);
                    }
                }
                if let Some(label) = &mut shape.text {
                    move_by(&mut label.at);
                }
            }
            Item::Label(label) => move_by(&mut label.at),
            Item::Group(group) => shift(&mut group.items, by),
            Item::Unsupported { .. } => {}
        }
    }
}

/// A primitive, a label or a group of them.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Item {
    /// A shape.
    Shape(Shape),
    /// A label: a text box.
    Label(Label),
    /// A group of items.
    Group(Group),
    /// Something the writer cannot express, which makes the drawing a
    /// picture ([`coverage`]): why, as the export report says it.
    Unsupported {
        /// Why, as a phrase: `a label holding an image`.
        reason: String,
        /// Where it comes from.
        provenance: ProvenanceId,
    },
}

/// A group of items: a `group` element, or a generated drawing's element
/// that holds primitives, such as a series.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Group {
    /// Its name in the selection pane.
    pub name: String,
    /// What it holds, back to front.
    pub items: Vec<Item>,
    /// Where it comes from.
    pub provenance: ProvenanceId,
}

/// A shape: a geometry, its fill and its line.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Shape {
    /// Its name in the selection pane: its element and classes
    /// (`arrow.force`).
    pub name: String,
    /// Its outline.
    pub geometry: Geometry,
    /// Its fill; `None` for none. A geometry of open paths fills nothing.
    pub fill: Option<Rgba>,
    /// Its line; `None` for none.
    pub line: Option<Line>,
    /// A label set in its middle, written as the shape's own text, centred
    /// in it: a disc's number (#1644), which the teacher edits inside the
    /// disc. A label with a formula is never one (a slide writes those
    /// twice, SPEC §8.3).
    pub text: Option<Box<Label>>,
    /// Where it comes from.
    pub provenance: ProvenanceId,
}

impl Shape {
    /// Calls `f` on every provenance the shape holds: its own, and its
    /// text's.
    pub fn provenances_mut(&mut self, f: &mut dyn FnMut(&mut ProvenanceId)) {
        f(&mut self.provenance);
        if let Some(label) = &mut self.text {
            label_provenances(label, f);
        }
    }
}

/// A colour with its alpha, as DrawingML's `srgbClr` or `schemeClr` with
/// `alpha` writes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rgba {
    /// The colour.
    pub rgb: Rgb,
    /// Its opacity, from 0 (transparent) to 255 (opaque).
    pub alpha: u8,
    /// The slot of the theme it is written as, which a theme change
    /// restyles; `None` for the fixed colour.
    pub slot: Option<ColorSlot>,
}

impl Rgba {
    /// An opaque colour.
    pub fn opaque(rgb: Rgb) -> Self {
        Self {
            rgb,
            alpha: 255,
            slot: None,
        }
    }
}

/// A point, in EMU from the drawing's top-left corner.
pub type Pt = (i64, i64);

/// The outline of a shape.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Geometry {
    /// A preset: the shape `kind` fills the box from `at`, `width` by
    /// `height`.
    Preset {
        /// Which.
        kind: Preset,
        /// The box's top-left corner.
        at: Pt,
        /// Its width.
        width: i64,
        /// Its height.
        height: i64,
    },
    /// A straight line from one point to another (preset `line`), which
    /// can take line ends.
    Line {
        /// Where it starts.
        from: Pt,
        /// Where it ends.
        to: Pt,
    },
    /// Paths, in the drawing's coordinates.
    Custom(Vec<Path>),
}

/// A preset geometry that a primitive is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Preset {
    /// A rectangle (`rect`).
    Rect,
    /// An ellipse, a circle in a square box (`ellipse`).
    Ellipse,
    /// A rectangle with rounded corners (`border-radius`, SPEC §7.2): the
    /// radii of its corners in EMU, top-left, top-right, bottom-right and
    /// bottom-left. Equal corners are the preset `roundRect`, unequal ones
    /// a custom geometry of quarter arcs.
    Rounded([i64; 4]),
}

impl Preset {
    fn name(self) -> &'static str {
        match self {
            Preset::Rect => "rect",
            Preset::Ellipse => "ellipse",
            Preset::Rounded(_) => "roundRect",
        }
    }
}

/// Writes the geometry of a box `width` by `height` EMU whose corners are
/// rounded by `radii` (top-left, top-right, bottom-right, bottom-left, in
/// EMU; SPEC §7.2): `rect` where every radius is zero, `roundRect` with
/// its `adj` (the radius as a share of the shorter side, in hundred
/// thousandths, at most half) where all four are equal, and otherwise a
/// custom geometry of lines and quarter arcs (`a:arcTo`), which
/// PowerPoint and Word draw as exact circles.
pub(crate) fn write_box_geometry(w: &mut XmlWriter, width: i64, height: i64, radii: [i64; 4]) {
    let (cx, cy) = (width.max(1), height.max(1));
    let short = cx.min(cy);
    // Radii fitted as CSS fits them: scaled down together where two of a
    // side would be longer than it.
    let r = fit_emu(cx, cy, radii);
    if r.iter().all(|&v| v == 0) {
        w.start("a:prstGeom", &[("prst", "rect")]);
        w.empty("a:avLst", &[]);
        w.end("a:prstGeom");
        return;
    }
    if r.iter().all(|&v| v == r[0]) {
        let adj = (i128::from(r[0]) * 100_000 / i128::from(short)).clamp(0, 50_000);
        w.start("a:prstGeom", &[("prst", "roundRect")]);
        w.start("a:avLst", &[]);
        w.empty("a:gd", &[("name", "adj"), ("fmla", &format!("val {adj}"))]);
        w.end("a:avLst");
        w.end("a:prstGeom");
        return;
    }
    w.start("a:custGeom", &[]);
    w.empty("a:avLst", &[]);
    w.empty("a:gdLst", &[]);
    w.empty("a:ahLst", &[]);
    w.empty("a:cxnLst", &[]);
    w.empty("a:rect", &[("l", "0"), ("t", "0"), ("r", "r"), ("b", "b")]);
    w.start("a:pathLst", &[]);
    w.start("a:path", &[("w", &cx.to_string()), ("h", &cy.to_string())]);
    let pt = |w: &mut XmlWriter, tag: &str, x: i64, y: i64| {
        w.start(tag, &[]);
        w.empty("a:pt", &[("x", &x.to_string()), ("y", &y.to_string())]);
        w.end(tag);
    };
    // A quarter arc of radius `r` starting at angle `start` (in 60,000ths
    // of a degree, clockwise from the x axis), turning clockwise.
    let arc = |w: &mut XmlWriter, r: i64, start: i64| {
        if r > 0 {
            let r = r.to_string();
            w.empty(
                "a:arcTo",
                &[
                    ("wR", &r),
                    ("hR", &r),
                    ("stAng", &start.to_string()),
                    ("swAng", "5400000"),
                ],
            );
        }
    };
    pt(w, "a:moveTo", r[0], 0);
    pt(w, "a:lnTo", cx - r[1], 0);
    arc(w, r[1], 16_200_000);
    pt(w, "a:lnTo", cx, cy - r[2]);
    arc(w, r[2], 0);
    pt(w, "a:lnTo", r[3], cy);
    arc(w, r[3], 5_400_000);
    pt(w, "a:lnTo", 0, r[0]);
    arc(w, r[0], 10_800_000);
    w.empty("a:close", &[]);
    w.end("a:path");
    w.end("a:pathLst");
    w.end("a:custGeom");
}

/// Writes the geometry of a text box `width` by `height` EMU: a
/// rectangle, or with rounded corners a custom geometry of lines and
/// quarter arcs whose text rectangle is the whole shape, as a preset's is
/// not (`roundRect` insets its text by its corners). Its outline runs
/// `inset` EMU inside the edges, each radius less `inset`, so that a line
/// twice as wide as `inset` stands inside the box, as a border does. Its
/// path is sized as the box is: where Word grows the box to fit its text,
/// it stretches the corners with it (LibreOffice draws no path written in
/// the shape's own coordinates, which would keep them).
pub(crate) fn write_text_box_geometry(
    w: &mut XmlWriter,
    width: i64,
    height: i64,
    radii: [i64; 4],
    inset: i64,
) {
    let (cx, cy) = (width.max(1), height.max(1));
    let d = inset.clamp(0, cx.min(cy) / 2);
    let r = fit_emu(cx, cy, radii).map(|v| (v - d).max(0));
    if r.iter().all(|&v| v == 0) && d == 0 {
        w.start("a:prstGeom", &[("prst", "rect")]);
        w.empty("a:avLst", &[]);
        w.end("a:prstGeom");
        return;
    }
    w.start("a:custGeom", &[]);
    w.empty("a:avLst", &[]);
    w.empty("a:gdLst", &[]);
    w.empty("a:ahLst", &[]);
    w.empty("a:cxnLst", &[]);
    w.empty("a:rect", &[("l", "l"), ("t", "t"), ("r", "r"), ("b", "b")]);
    w.start("a:pathLst", &[]);
    w.start("a:path", &[("w", &cx.to_string()), ("h", &cy.to_string())]);
    let pt = |w: &mut XmlWriter, tag: &str, x: i64, y: i64| {
        w.start(tag, &[]);
        w.empty("a:pt", &[("x", &x.to_string()), ("y", &y.to_string())]);
        w.end(tag);
    };
    let arc = |w: &mut XmlWriter, r: i64, start: i64| {
        if r > 0 {
            let r = r.to_string();
            w.empty(
                "a:arcTo",
                &[
                    ("wR", &r),
                    ("hR", &r),
                    ("stAng", &start.to_string()),
                    ("swAng", "5400000"),
                ],
            );
        }
    };
    let (right, bottom) = (cx - d, cy - d);
    pt(w, "a:moveTo", d + r[0], d);
    pt(w, "a:lnTo", right - r[1], d);
    arc(w, r[1], 16_200_000);
    pt(w, "a:lnTo", right, bottom - r[2]);
    arc(w, r[2], 0);
    pt(w, "a:lnTo", d + r[3], bottom);
    arc(w, r[3], 5_400_000);
    pt(w, "a:lnTo", d, d + r[0]);
    arc(w, r[0], 10_800_000);
    w.empty("a:close", &[]);
    w.end("a:path");
    w.end("a:pathLst");
    w.end("a:custGeom");
}

/// Writes the `a:xfrm` and custom geometry of an open path that a line
/// draws and nothing fills, its points in EMU on the slide or page.
pub(crate) fn write_open_path(w: &mut XmlWriter, segments: &[Segment]) {
    write_geometry(
        w,
        &Geometry::Custom(vec![Path {
            segments: segments.to_vec(),
            filled: false,
            stroked: true,
        }]),
    );
}

/// `radii` scaled down by one factor where two corners of a side would be
/// longer than it, as CSS fits them; negative radii made zero.
fn fit_emu(width: i64, height: i64, radii: [i64; 4]) -> [i64; 4] {
    let r = radii.map(|v| v.max(0));
    let mut num = 1i128;
    let mut den = 1i128;
    for (side, a, b) in [(width, 0, 1), (height, 1, 2), (width, 2, 3), (height, 3, 0)] {
        let sum = i128::from(r[a]) + i128::from(r[b]);
        // side / sum < num / den
        if sum > i128::from(side) && i128::from(side) * den < num * sum {
            num = i128::from(side.max(0));
            den = sum;
        }
    }
    r.map(|v| (i128::from(v) * num / den) as i64)
}

/// A path of a custom geometry.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Path {
    /// Its segments, the first a move.
    pub segments: Vec<Segment>,
    /// Whether the shape's fill fills it.
    pub filled: bool,
    /// Whether the shape's line draws it.
    pub stroked: bool,
}

/// A segment of a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Segment {
    /// Starts a subpath at a point.
    Move(Pt),
    /// A straight line to a point.
    Line(Pt),
    /// A cubic Bézier curve through two control points to a point.
    Cubic(Pt, Pt, Pt),
    /// Closes the subpath.
    Close,
}

/// A line's look.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Line {
    /// Its colour.
    pub color: Rgba,
    /// Its width, in EMU.
    pub width: i64,
    /// Its dashes and gaps, in EMU, in turn; empty for a solid line.
    pub dash: Vec<i64>,
    /// The shape of its open ends.
    pub cap: Cap,
    /// The shape of its corners.
    pub join: Join,
    /// The head at its end, where one is drawn.
    pub head: Option<End>,
    /// The tail at its start, where one is drawn.
    pub tail: Option<End>,
}

/// The shape of a line's open ends (`cap`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Cap {
    /// Cut at the end (`flat`).
    Butt,
    /// A half circle past the end (`rnd`).
    Round,
    /// A half square past the end (`sq`).
    Square,
}

/// The shape of a line's corners.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Join {
    /// Pointed (`a:miter`).
    Miter,
    /// Rounded (`a:round`).
    Round,
    /// Cut off (`a:bevel`).
    Bevel,
}

/// A head or tail of a line.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct End {
    /// Its kind.
    pub kind: EndKind,
    /// Its length along the line, in EMU.
    pub size: i64,
    /// The outline Folio draws for it, filled with the line's colour where
    /// filled and stroked with the line where not: what is written where
    /// Office draws the kind otherwise ([`native_end`]).
    pub drawn: Vec<Path>,
}

/// The kinds of head and tail (SPEC §9.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EndKind {
    /// A filled, swept-back point (`stealth`).
    Stealth,
    /// A filled triangle (`triangle`).
    Triangle,
    /// Two strokes meeting at the end (`open`).
    Open,
    /// A stroke across the end (`bar`).
    Bar,
    /// A filled dot on the end (`dot`).
    Dot,
}

/// The DrawingML line end Office draws a kind as Folio does, if any: the
/// one table that says which heads are native. None is: in #1142's probes
/// in Word, PowerPoint and LibreOffice, `triangle`, `open` and `dot` match
/// a line end within 10% only at 1.2 and 2.4pt, none at 0.6pt (`open` in
/// LibreOffice not at all), `stealth` nowhere, and no line end draws a
/// `bar` (`tests/office/README.md`), so every head is drawn as its
/// outline; turning one on is one line here.
pub fn native_end(kind: EndKind) -> Option<&'static str> {
    match kind {
        EndKind::Stealth => None,  // `stealth`, narrower than DrawingML's.
        EndKind::Triangle => None, // `triangle`
        EndKind::Open => None,     // `arrow`
        EndKind::Bar => None,      // no DrawingML line end draws a bar.
        EndKind::Dot => None,      // `oval`
    }
}

/// How the lines of a text box stand between its sides.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum TextAlign {
    /// Flush left.
    #[default]
    Start,
    /// Centred.
    Center,
    /// Flush right.
    End,
}

/// A twentieth of a point, the unit of Word's line spacing, in EMU.
pub(crate) const TWIP: i64 = 635;

/// Where a label stands from what it labels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Stands {
    /// Above it, so that its foot must stay clear of it.
    Above,
    /// Below it, so that its top must.
    Below,
    /// Beside it, in the middle of it, or by itself.
    Beside,
}

/// A label: a box of text at a place in the drawing.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Label {
    /// Its name in the selection pane: its primitive's.
    pub name: String,
    /// The top-left corner of its box.
    pub at: Pt,
    /// Its width.
    pub width: i64,
    /// Its height.
    pub height: i64,
    /// Its text, in order.
    pub pieces: Vec<Piece>,
    /// Whether its text breaks into lines as wide as its box; a label of a
    /// drawing stands on one.
    pub wraps: bool,
    /// How its lines stand in its box.
    pub align: TextAlign,
    /// How many quarter turns its text takes clockwise in its box, whose
    /// width and height are as the box stands: sideways, the width is the
    /// height of the text's line.
    pub turns: u8,
    /// How far below its box's top the baseline of its line stands, where
    /// Folio knows, its first line's where it has several; 0 otherwise.
    pub baseline: i64,
    /// How far apart the baselines of its lines stand, where it has several
    /// and Folio knows; 0 for as far as their font says.
    pub line: i64,
    /// Where it stands from what it labels.
    pub stands: Stands,
    /// Where it comes from.
    pub provenance: ProvenanceId,
}

impl Label {
    /// How tall a line Word must set, exactly, for the baseline of a
    /// shape's own text, centred in the shape on one line, to stand where
    /// Folio's does, in twentieths of a point; `None` where its line is not
    /// known. Word sets the baseline of an exactly spaced line four fifths
    /// of the spacing below its top, in every font (measured, #1728).
    pub(crate) fn word_line(&self) -> Option<i64> {
        let line = (2 * self.baseline - self.height) * 5 / 3;
        // Not so short that Word cuts its letters, nor taller than its box.
        (!self.wraps && self.baseline > 0 && self.breaks() == 0)
            .then(|| line.clamp(self.height * 3 / 4, self.height) / TWIP)
    }

    /// The label as large as a group `scale` times its drawing shows it.
    fn scaled(&self, scale: (f64, f64)) -> Self {
        // Its lines stand one below the other as it is turned.
        let down = match self.turns % 2 {
            0 => scale.1,
            _ => scale.0,
        };
        Self {
            at: (times(self.at.0, scale.0), times(self.at.1, scale.1)),
            width: times(self.width, scale.0),
            height: times(self.height, scale.1),
            baseline: times(self.baseline, down),
            line: times(self.line, down),
            ..self.clone()
        }
    }

    /// How many line breaks its text has.
    fn breaks(&self) -> i64 {
        let breaks = |p: &Piece| match p {
            Piece::Run { text, .. } => text.matches('\n').count(),
            Piece::Math { .. } => 0,
        };
        self.pieces.iter().map(breaks).sum::<usize>() as i64
    }

    /// How far below its box's top the baseline of the line Office sets it
    /// on is to stand: Folio's. A formula of several lines is an array in
    /// Office, centred on the formula's axis, a quarter of its size above
    /// the baseline, where Folio's baseline is its first line's.
    fn office_baseline(&self) -> i64 {
        let several = |p: &Piece| {
            matches!(p, Piece::Math { math, .. }
                if math.line.is_none() && math.formula.lines().len() > 1)
        };
        match self.pieces.iter().any(several) {
            true => self.depth() / 2 + self.size() / 4,
            false => self.baseline,
        }
    }

    /// The height of its box as its text stands, not turned.
    fn depth(&self) -> i64 {
        match self.turns % 2 {
            0 => self.height,
            _ => self.width,
        }
    }

    /// Its largest font size, in EMU.
    fn size(&self) -> i64 {
        let look = |p: &Piece| match p {
            Piece::Run { look, .. } | Piece::Math { look, .. } => look.size,
        };
        // From hundredths of a point.
        i64::from(self.pieces.iter().map(look).max().unwrap_or(0)) * 127
    }

    /// How Office sets a label that is no shape's own text; `None` where
    /// its lines are not known. Its lines are exactly spaced, which puts
    /// their baselines where Folio has them whatever font Office sets
    /// ([`Flavour::above`]).
    ///
    /// Word cuts what reaches past the box of a label (#1900), and sets it
    /// in fonts of its own: a formula in Cambria Math, whose fractions are
    /// up to a third taller than Folio's and reach half as far down again
    /// (measured), and text in another font where Folio's is missing. So a
    /// formula with something taller than letters has room for that, and
    /// other labels have what common fonts reach. PowerPoint cuts nothing,
    /// but its formulas are as tall, so its box holds them too (#1912).
    pub(crate) fn room(&self, flavour: Flavour) -> Option<LabelRoom> {
        if self.wraps || self.baseline <= 0 {
            return None;
        }
        let (size, first) = (self.size(), self.office_baseline());
        let breaks = self.breaks();
        let after = breaks * self.line;
        let below = (self.depth() - first - after).max(0);
        let tall = |p: &Piece| matches!(p, Piece::Math { math, .. } if math.tall());
        let tall = self.pieces.iter().any(tall);
        let (above, below) = match tall {
            true => (first * 27 / 20 + size / 10, below * 5 / 4 + size / 4),
            false => (first.max(size * 9 / 10), below.max(size * 3 / 10)),
        };
        let (unit, (share, whole)) = (flavour.spacing_unit(), flavour.above());
        let line = match breaks {
            0 => above * whole / share,
            // Lines too close for Word to show their letters whole, or
            // that formulas set apart, are Office's.
            _ if self.has_math() || self.line < size => return None,
            _ => self.line,
        };
        let mut line = ((line + unit / 2) / unit).max(1);
        // PowerPoint takes a spacing of 1.2 times the font size for its own
        // 100%, whose baseline is the font's (measured, #1728): half a point
        // more is not that. Several lines keep their distance, which is then
        // PowerPoint's own.
        if flavour == Flavour::Slide && (line * unit - size * 6 / 5).abs() < 25 * unit {
            match breaks {
                0 => line += 50,
                _ => return None,
            }
        }
        // PowerPoint sets a formula with something taller than letters about
        // 0.07 of its size higher in its line (measured, #1912; a root over
        // a fraction and a limit up to 0.25, by no rule of their heights).
        let higher = match flavour {
            Flavour::Slide if tall => size * 7 / 100,
            _ => 0,
        };
        let baseline = line * unit * share / whole - higher;
        // The parts of a small fraction stand 0.17 of its size further from
        // its bar there than in Folio (measured, #1912): the part next to
        // what the label labels stays where Folio has it, clear of it.
        // A root over one stands higher by itself: its foot is level with
        // Folio's, and its top higher still.
        let (small, rooted) = self.pieces.iter().fold((false, false), |found, p| match p {
            Piece::Math { math, .. } => {
                let (small, rooted) = math.small_fractions();
                (found.0 || small, found.1 || rooted)
            }
            Piece::Run { .. } => found,
        });
        let first = match (flavour, self.stands) {
            (Flavour::Slide, Stands::Above) if small => first - size * 17 / 100,
            (Flavour::Slide, Stands::Below) if rooted => first + size * 28 / 100,
            (Flavour::Slide, Stands::Below) if small => first + size * 17 / 100,
            _ => first,
        };
        // A line's spacing is whole units: less than one is no reason to
        // move the box.
        let up = baseline - first;
        Some(LabelRoom {
            line,
            up: if up.abs() < unit { 0 } else { up },
            height: (baseline + breaks * line * unit + below).max((breaks + 1) * line * unit),
        })
    }

    /// Whether it holds a formula, which a slide writes in a shape of its
    /// own twice (SPEC §8.3).
    pub fn has_math(&self) -> bool {
        self.pieces.iter().any(|p| matches!(p, Piece::Math { .. }))
    }
}

/// A length `scale` times as long.
fn times(length: i64, scale: f64) -> i64 {
    (length as f64 * scale).round() as i64
}

/// The lines Office sets a label on, and the box they need
/// ([`Label::room`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LabelRoom {
    /// The exact height of each line, in the format's own unit
    /// ([`Flavour::spacing_unit`]).
    pub(crate) line: i64,
    /// How far above Folio's box Office's first line starts, in EMU.
    up: i64,
    /// How tall Office's lines are together, with room for what they hold, in
    /// EMU.
    height: i64,
}

/// A piece of a label's text.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Piece {
    /// A run of text in one look.
    Run {
        /// The text.
        text: String,
        /// How it looks.
        look: Look,
        /// Where it comes from.
        provenance: ProvenanceId,
    },
    /// A formula, as Office Math.
    Math {
        /// The formula.
        math: Math,
        /// How its runs look: their size and colour; their font is the
        /// application's math font.
        look: Look,
        /// What stands for it where Office Math is not read: its reading.
        fallback: String,
    },
}

/// How a label's run looks.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Look {
    /// The font family.
    pub font: String,
    /// The size, in hundredths of a point.
    pub size: u32,
    /// The colour.
    pub color: Rgb,
    /// Bold.
    pub bold: bool,
    /// Italic.
    pub italic: bool,
    /// In capitals, which Office sets itself (`text-transform: uppercase`,
    /// D-1339-1).
    pub caps: bool,
    /// How far it is raised from the baseline, in thousandths of a percent of
    /// its size, below it where negative: a quantity's powers. Word raises
    /// or lowers it as a superscript or subscript.
    pub baseline: i32,
    /// The space added after each character, in hundredths of a point:
    /// what makes a horizontal space as wide as it is (D-1345-4).
    pub spacing: i32,
    /// Hidden: it keeps its place and shows nothing, as text a step hides
    /// does (SPEC §10.4). Only a deck's step slides hide a label's text;
    /// the Word writer, which has no steps, does not read it.
    pub hidden: bool,
}

/// Why a drawing is written as a picture rather than as shapes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Uncovered {
    /// Why, as a phrase.
    pub reason: String,
    /// Where it comes from.
    pub provenance: ProvenanceId,
}

/// A drawing written as its picture where shapes were asked for, for the
/// export report ([`crate::report::ReportItem::Picture`]).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Fallback {
    /// The drawing's element, or the element whose backdrop it is.
    pub element: String,
    /// Why, and where.
    pub uncovered: Uncovered,
}

/// Whether the writer can express a drawing as shapes: `Err` with the
/// first thing it cannot, in document order. A drawing is written whole
/// or as its picture, never in part.
pub fn coverage(drawing: &Drawing) -> Result<(), Uncovered> {
    fn far(p: Pt) -> bool {
        p.0.abs() > MAX_COORDINATE || p.1.abs() > MAX_COORDINATE
    }
    /// Whether a box from `at`, `width` by `height`, has a size and lies
    /// within the coordinates the writer takes.
    fn boxed(at: Pt, width: i64, height: i64) -> bool {
        let within = |a: i64, d: i64| a.checked_add(d).is_some_and(|b| b.abs() <= MAX_COORDINATE);
        width >= 0 && height >= 0 && !far(at) && within(at.0, width) && within(at.1, height)
    }
    let out = |what: &str, provenance| Uncovered {
        reason: format!("{what} too far outside the drawing"),
        provenance,
    };
    fn paths(paths: &[Path], provenance: ProvenanceId) -> Result<(), Uncovered> {
        for path in paths {
            if !matches!(path.segments.first(), Some(Segment::Move(_))) {
                return Err(Uncovered {
                    reason: "a path that does not start at a point".into(),
                    provenance,
                });
            }
            let out = path.segments.iter().any(|s| match *s {
                Segment::Move(p) | Segment::Line(p) => far(p),
                Segment::Cubic(a, b, c) => far(a) || far(b) || far(c),
                Segment::Close => false,
            });
            if out {
                return Err(Uncovered {
                    reason: "a primitive too far outside the drawing".into(),
                    provenance,
                });
            }
        }
        Ok(())
    }
    fn items(
        list: &[Item],
        out: &dyn Fn(&str, ProvenanceId) -> Uncovered,
    ) -> Result<(), Uncovered> {
        for item in list {
            match item {
                Item::Shape(shape) => {
                    let p = shape.provenance;
                    match &shape.geometry {
                        Geometry::Preset {
                            at, width, height, ..
                        } => {
                            if !boxed(*at, *width, *height) {
                                return Err(out("a primitive", p));
                            }
                        }
                        Geometry::Line { from, to } => {
                            if far(*from) || far(*to) {
                                return Err(out("a primitive", p));
                            }
                        }
                        Geometry::Custom(custom) => paths(custom, p)?,
                    }
                    if let Some(line) = &shape.line {
                        if !(0..=MAX_LINE_WIDTH).contains(&line.width)
                            || line.dash.iter().any(|d| !(0..=MAX_COORDINATE).contains(d))
                        {
                            return Err(Uncovered {
                                reason: "a line wider than Office draws".into(),
                                provenance: p,
                            });
                        }
                        for end in line.head.iter().chain(&line.tail) {
                            paths(&end.drawn, p)?;
                        }
                    }
                    if let Some(label) = &shape.text
                        && !boxed(label.at, label.width, label.height)
                    {
                        return Err(out("a label", label.provenance));
                    }
                }
                Item::Label(label) => {
                    if !boxed(label.at, label.width, label.height) {
                        return Err(out("a label", label.provenance));
                    }
                    for piece in &label.pieces {
                        if let Piece::Math { math, .. } = piece
                            && !omml::fits(&math.formula)
                        {
                            return Err(Uncovered {
                                reason: "a label's formula too large for Office Math".into(),
                                provenance: math.provenance,
                            });
                        }
                    }
                }
                Item::Group(group) => items(&group.items, out)?,
                Item::Unsupported { reason, provenance } => {
                    return Err(Uncovered {
                        reason: reason.clone(),
                        provenance: *provenance,
                    });
                }
            }
        }
        Ok(())
    }
    if drawing.width <= 0
        || drawing.height <= 0
        || drawing.width > MAX_COORDINATE
        || drawing.height > MAX_COORDINATE
    {
        return Err(Uncovered {
            reason: "a drawing of no size or too large".into(),
            provenance: drawing.provenance,
        });
    }
    items(&drawing.items, &out)
}

/// Whether a drawing holds a formula in a label: a slide writes it twice,
/// with Office Math and with its readings (SPEC §8.3).
pub fn has_math(drawing: &Drawing) -> bool {
    fn any(items: &[Item]) -> bool {
        items.iter().any(|item| match item {
            Item::Label(label) => label.has_math(),
            Item::Group(group) => any(&group.items),
            _ => false,
        })
    }
    any(&drawing.items)
}

/// How many ids writing a drawing on a slide takes beside the group's own:
/// one for each shape, label and nested group, and one for each head drawn
/// as its outline.
pub fn id_count(drawing: &Drawing) -> usize {
    fn count(items: &[Item]) -> usize {
        items
            .iter()
            .map(|item| match item {
                Item::Shape(shape) => {
                    let (head, tail) = native_ends(shape);
                    1 + drawn_ends(shape, head, tail).count()
                }
                Item::Label(_) => 1,
                Item::Group(group) => 1 + count(&group.items),
                Item::Unsupported { .. } => 0,
            })
            .sum()
    }
    count(&drawing.items)
}

/// What a writer of shapes asks of the part it writes into.
pub(crate) trait Host {
    /// The next id of a shape (`cNvPr`'s `id`), unique in the part.
    fn next_id(&mut self) -> u32;
    /// Logs a shape for the leak check.
    fn shape(&mut self, name: &str, provenance: ProvenanceId);
    /// Writes a label's text: a slide's `p:txBody`, or a Word text box's
    /// paragraphs, logging its runs. `fallback` writes formulas as their
    /// readings, for a slide's fallback shapes; `align` sets the
    /// paragraph, for a shape's own text.
    fn label(&mut self, w: &mut XmlWriter, label: &Label, fallback: bool, align: TextAlign);
}

/// Which file a group is written into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Flavour {
    /// A slide: `p:grpSp`, `p:sp`.
    Slide,
    /// A Word document: `wpg:wgp`, `wps:wsp`.
    Word,
}

impl Flavour {
    fn sp(self) -> &'static str {
        match self {
            Flavour::Slide => "p:sp",
            Flavour::Word => "wps:wsp",
        }
    }
    fn sp_pr(self) -> &'static str {
        match self {
            Flavour::Slide => "p:spPr",
            Flavour::Word => "wps:spPr",
        }
    }
    fn grp_sp_pr(self) -> &'static str {
        match self {
            Flavour::Slide => "p:grpSpPr",
            Flavour::Word => "wpg:grpSpPr",
        }
    }

    /// The unit of an exact line spacing, in EMU: a hundredth of a point in
    /// PowerPoint, a twentieth in Word.
    fn spacing_unit(self) -> i64 {
        match self {
            Flavour::Slide => 127,
            Flavour::Word => TWIP,
        }
    }

    /// The share of an exactly spaced line above its baseline, in every
    /// font: three quarters in PowerPoint, four fifths in Word (measured,
    /// #1728, #1912).
    fn above(self) -> (i64, i64) {
        match self {
            Flavour::Slide => (3, 4),
            Flavour::Word => (4, 5),
        }
    }
}

/// The frame a drawing is placed in, in EMU: on a slide, where it stands;
/// in a Word document, `(0, 0)` and its size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Placed {
    /// Its left edge.
    pub x: i64,
    /// Its top edge.
    pub y: i64,
    /// Its width.
    pub width: i64,
    /// Its height.
    pub height: i64,
}

impl Placed {
    /// How much larger the frame is than the drawing, across and down, as on
    /// a template's slides of another size: 1 where they differ by rounding.
    fn scale(self, drawing: &Drawing) -> (f64, f64) {
        let scale = |placed: i64, own: i64| {
            let scale = placed.max(1) as f64 / own.max(1) as f64;
            match (scale - 1.0).abs() < 0.001 {
                true => 1.0,
                false => scale,
            }
        };
        (
            scale(self.width, drawing.width),
            scale(self.height, drawing.height),
        )
    }
}

/// Writes a drawing as a slide's group (`p:grpSp`) at `placed`, its id
/// `id`. The caller has checked its [`coverage`].
pub(crate) fn write_slide_group(
    w: &mut XmlWriter,
    drawing: &Drawing,
    placed: Placed,
    id: u32,
    host: &mut dyn Host,
    fallback: bool,
) {
    let mut writer = Writer {
        flavour: Flavour::Slide,
        host,
        fallback,
        scale: placed.scale(drawing),
    };
    w.start("p:grpSp", &[]);
    w.start("p:nvGrpSpPr", &[]);
    w.empty(
        "p:cNvPr",
        &[
            ("id", &id.to_string()),
            ("name", &drawing.name),
            ("descr", &drawing.alt),
        ],
    );
    w.empty("p:cNvGrpSpPr", &[]);
    w.empty("p:nvPr", &[]);
    w.end("p:nvGrpSpPr");
    let size = (drawing.width, drawing.height);
    write_group_xfrm(w, Flavour::Slide, placed, (0, 0), size);
    writer.host.shape(&drawing.name, drawing.provenance);
    writer.items(w, &drawing.items);
    w.end("p:grpSp");
}

/// Writes a shape of a drawing on a slide in no group, in the slide's
/// coordinates, with the first id `host` gives.
pub(crate) fn write_slide_shape(w: &mut XmlWriter, shape: &Shape, host: &mut dyn Host) {
    let mut shape = shape.clone();
    if let Some(line) = &mut shape.line {
        line.head = None;
        line.tail = None;
    }
    Writer {
        flavour: Flavour::Slide,
        host,
        fallback: false,
        scale: UNSCALED,
    }
    .shape(w, &shape);
}

/// Writes a drawing as a Word group's `a:graphic` (`wpg:wgp`), sized as
/// the drawing. The caller has checked its [`coverage`] and writes the
/// `wp:inline` or `wp:anchor` around it, whose `docPr` names and
/// describes the drawing.
///
/// The group reaches past the drawing by `reach` on each side
/// ([`word_reach`]).
pub(crate) fn write_word_graphic(
    w: &mut XmlWriter,
    drawing: &Drawing,
    reach: [i64; 4],
    host: &mut dyn Host,
) {
    let mut writer = Writer {
        flavour: Flavour::Word,
        host,
        fallback: false,
        scale: UNSCALED,
    };
    w.start("a:graphic", &[]);
    w.start("a:graphicData", &[("uri", WORD_GROUP)]);
    w.start("wpg:wgp", &[]);
    w.empty("wpg:cNvGrpSpPr", &[]);
    let [left, top, right, bottom] = reach;
    let size = (drawing.width + left + right, drawing.height + top + bottom);
    let placed = Placed {
        x: 0,
        y: 0,
        width: size.0,
        height: size.1,
    };
    write_group_xfrm(w, Flavour::Word, placed, (-left, -top), size);
    writer.host.shape(&drawing.name, drawing.provenance);
    writer.items(w, &drawing.items);
    w.end("wpg:wgp");
    w.end("a:graphicData");
    w.end("a:graphic");
}

/// Writes a drawing of one label as a Word text box's `a:graphic`
/// (`wps:wsp`), as [`write_word_graphic`] writes a group's: it stands where
/// the anchor around it does.
pub(crate) fn write_word_shape(w: &mut XmlWriter, drawing: &Drawing, host: &mut dyn Host) {
    let mut writer = Writer {
        flavour: Flavour::Word,
        host,
        fallback: false,
        scale: UNSCALED,
    };
    w.start("a:graphic", &[]);
    w.start(
        "a:graphicData",
        &[("uri", crate::docx::drawing::WORD_SHAPE)],
    );
    writer.items(w, &drawing.items);
    w.end("a:graphicData");
    w.end("a:graphic");
}

/// A group's `grpSpPr`: placed at `placed`, its children in the drawing's
/// coordinates, `size` across from `from`.
fn write_group_xfrm(
    w: &mut XmlWriter,
    flavour: Flavour,
    placed: Placed,
    from: Pt,
    size: (i64, i64),
) {
    w.start(flavour.grp_sp_pr(), &[]);
    w.start("a:xfrm", &[]);
    w.empty(
        "a:off",
        &[("x", &placed.x.to_string()), ("y", &placed.y.to_string())],
    );
    w.empty(
        "a:ext",
        &[
            ("cx", &placed.width.max(1).to_string()),
            ("cy", &placed.height.max(1).to_string()),
        ],
    );
    w.empty(
        "a:chOff",
        &[("x", &from.0.to_string()), ("y", &from.1.to_string())],
    );
    w.empty(
        "a:chExt",
        &[
            ("cx", &size.0.max(1).to_string()),
            ("cy", &size.1.max(1).to_string()),
        ],
    );
    w.end("a:xfrm");
    w.end(flavour.grp_sp_pr());
}

struct Writer<'a> {
    flavour: Flavour,
    host: &'a mut dyn Host,
    fallback: bool,
    /// How much larger its group is than the drawing, across and down
    /// ([`Placed::scale`]).
    scale: (f64, f64),
}

/// The scale of a group as large as its drawing.
const UNSCALED: (f64, f64) = (1.0, 1.0);

impl Writer<'_> {
    fn items(&mut self, w: &mut XmlWriter, items: &[Item]) {
        for item in items {
            match item {
                Item::Shape(shape) => self.shape(w, shape),
                Item::Label(label) => self.label(w, label),
                Item::Group(group) => self.group(w, group),
                // The caller checks coverage first.
                Item::Unsupported { .. } => {}
            }
        }
    }

    /// A nested group, its children in the drawing's coordinates.
    fn group(&mut self, w: &mut XmlWriter, group: &Group) {
        let bounds = items_bounds(&group.items, self.flavour).unwrap_or((0, 0, 1, 1));
        let placed = Placed {
            x: bounds.0,
            y: bounds.1,
            width: bounds.2 - bounds.0,
            height: bounds.3 - bounds.1,
        };
        let id = self.host.next_id().to_string();
        match self.flavour {
            Flavour::Slide => {
                w.start("p:grpSp", &[]);
                w.start("p:nvGrpSpPr", &[]);
                w.empty("p:cNvPr", &[("id", &id), ("name", &group.name)]);
                w.empty("p:cNvGrpSpPr", &[]);
                w.empty("p:nvPr", &[]);
                w.end("p:nvGrpSpPr");
            }
            Flavour::Word => {
                w.start("wpg:grpSp", &[]);
                w.empty("wpg:cNvPr", &[("id", &id), ("name", &group.name)]);
                w.empty("wpg:cNvGrpSpPr", &[]);
            }
        }
        // The children keep the drawing's coordinates: the group's own
        // offset and extent are its children's.
        w.start(self.flavour.grp_sp_pr(), &[]);
        w.start("a:xfrm", &[]);
        let (x, y) = (placed.x.to_string(), placed.y.to_string());
        let (cx, cy) = (
            placed.width.max(1).to_string(),
            placed.height.max(1).to_string(),
        );
        w.empty("a:off", &[("x", &x), ("y", &y)]);
        w.empty("a:ext", &[("cx", &cx), ("cy", &cy)]);
        w.empty("a:chOff", &[("x", &x), ("y", &y)]);
        w.empty("a:chExt", &[("cx", &cx), ("cy", &cy)]);
        w.end("a:xfrm");
        w.end(self.flavour.grp_sp_pr());
        self.host.shape(&group.name, group.provenance);
        self.items(w, &group.items);
        match self.flavour {
            Flavour::Slide => w.end("p:grpSp"),
            Flavour::Word => w.end("wpg:grpSp"),
        }
    }

    /// A shape, and the outlines of its heads that Office does not draw
    /// as Folio does, each a shape of its own after it.
    fn shape(&mut self, w: &mut XmlWriter, shape: &Shape) {
        let line = shape.line.as_ref();
        let (head, tail) = native_ends(shape);
        // Text too wide for the shape's text rectangle in Word is a label
        // over it.
        let (text, over) = match shape.text.as_deref() {
            Some(text) if self.flavour == Flavour::Word && !holds_text(&shape.geometry, text) => {
                (None, Some(text))
            }
            text => (text, None),
        };
        let own = text.map(|text| (&shape.geometry, text));
        self.sp(w, &shape.name, shape.provenance, own, |w| {
            write_geometry(w, &shape.geometry);
            write_fill(w, shape.fill);
            match line {
                Some(line) => write_line(w, line, head, tail),
                None => write_no_line(w),
            }
        });
        if let Some(over) = over {
            self.label(
                w,
                &Label {
                    align: TextAlign::Center,
                    ..over.clone()
                },
            );
        }
        let Some(line) = line else { return };
        for end in drawn_ends(shape, head, tail) {
            // Filled kinds take the line's colour as their fill; stroked
            // ones its look, solid.
            let filled = !matches!(end.kind, EndKind::Open | EndKind::Bar);
            let name = format!("{} {}", shape.name, end_name(end.kind));
            self.sp(w, &name, shape.provenance, None, |w| {
                write_geometry(w, &Geometry::Custom(end.drawn.clone()));
                if filled {
                    write_fill(w, Some(line.color));
                    write_no_line(w);
                } else {
                    write_fill(w, None);
                    let solid = Line {
                        dash: Vec::new(),
                        head: None,
                        tail: None,
                        ..line.clone()
                    };
                    write_line(w, &solid, None, None);
                }
            });
        }
    }

    /// A shape: `p:sp` or `wps:wsp`, its properties written by `props`
    /// inside `spPr`, and `text`, where it has some, as its own text in its
    /// geometry ([`write_own_body`]).
    fn sp(
        &mut self,
        w: &mut XmlWriter,
        name: &str,
        provenance: ProvenanceId,
        text: Option<(&Geometry, &Label)>,
        props: impl FnOnce(&mut XmlWriter),
    ) {
        let id = self.host.next_id().to_string();
        let sp = self.flavour.sp();
        w.start(sp, &[]);
        match self.flavour {
            Flavour::Slide => {
                w.start("p:nvSpPr", &[]);
                w.empty("p:cNvPr", &[("id", &id), ("name", name)]);
                w.empty("p:cNvSpPr", &[]);
                w.empty("p:nvPr", &[]);
                w.end("p:nvSpPr");
            }
            Flavour::Word => {
                w.empty("wps:cNvPr", &[("id", &id), ("name", name)]);
                w.empty("wps:cNvSpPr", &[]);
            }
        }
        w.start(self.flavour.sp_pr(), &[]);
        props(w);
        w.end(self.flavour.sp_pr());
        match (self.flavour, text) {
            (Flavour::Slide, Some((geometry, label))) => {
                w.start("p:txBody", &[]);
                write_own_body(w, "a:bodyPr", geometry, label, self.flavour);
                w.empty("a:lstStyle", &[]);
                self.host.label(w, label, self.fallback, own_align(label));
                w.end("p:txBody");
            }
            (Flavour::Slide, None) => {}
            (Flavour::Word, Some((geometry, label))) => {
                w.start("wps:txbx", &[]);
                w.start("w:txbxContent", &[]);
                self.host.label(w, label, false, own_align(label));
                w.end("w:txbxContent");
                w.end("wps:txbx");
                write_own_body(w, "wps:bodyPr", geometry, label, self.flavour);
            }
            (Flavour::Word, None) => w.empty("wps:bodyPr", &[]),
        }
        w.end(sp);
        self.host.shape(name, provenance);
    }

    /// A label: a text box without fill, line or insets, at its box.
    fn label(&mut self, w: &mut XmlWriter, label: &Label) {
        // A group's scale moves and sizes boxes but not text, whose line is
        // laid out as the slide shows it.
        let (across, down) = self.scale;
        let label = &label.scaled(self.scale);
        let id = self.host.next_id().to_string();
        let sp = self.flavour.sp();
        let wrap = match label.wraps || stands_in_box(label, self.flavour) {
            true => "square",
            false => "none",
        };
        let mut body = vec![
            ("wrap", wrap),
            ("lIns", "0"),
            ("tIns", "0"),
            ("rIns", "0"),
            ("bIns", "0"),
            ("anchor", "t"),
        ];
        match label.turns % 4 {
            1 => body.insert(0, ("vert", "vert")),
            3 => body.insert(0, ("vert", "vert270")),
            _ => {}
        }
        w.start(sp, &[]);
        match self.flavour {
            Flavour::Slide => {
                w.start("p:nvSpPr", &[]);
                w.empty("p:cNvPr", &[("id", &id), ("name", &label.name)]);
                w.empty("p:cNvSpPr", &[("txBox", "1")]);
                w.empty("p:nvPr", &[]);
                w.end("p:nvSpPr");
            }
            Flavour::Word => {
                w.empty("wps:cNvPr", &[("id", &id), ("name", &label.name)]);
                w.empty("wps:cNvSpPr", &[("txBox", "1")]);
            }
        }
        w.start(self.flavour.sp_pr(), &[]);
        // Text turned sideways runs down or up its box (`vert`), which
        // stays where it is, as a box turned by a quarter would not in
        // Word; upside down, the box is turned, about its middle.
        let half: &[(&str, &str)] = match label.turns % 4 {
            2 => &[("rot", "10800000")],
            _ => &[],
        };
        let (at, size) = label_box(label, self.flavour);
        let at = (times(at.0, 1.0 / across), times(at.1, 1.0 / down));
        let size = (times(size.0, 1.0 / across), times(size.1, 1.0 / down));
        write_xfrm(w, half, at, size);
        w.start("a:prstGeom", &[("prst", Preset::Rect.name())]);
        w.empty("a:avLst", &[]);
        w.end("a:prstGeom");
        write_fill(w, None);
        write_no_line(w);
        w.end(self.flavour.sp_pr());
        match self.flavour {
            Flavour::Slide => {
                w.start("p:txBody", &[]);
                w.start("a:bodyPr", &body);
                w.empty("a:noAutofit", &[]);
                w.end("a:bodyPr");
                w.empty("a:lstStyle", &[]);
                self.host.label(w, label, self.fallback, label.align);
                w.end("p:txBody");
            }
            Flavour::Word => {
                w.start("wps:txbx", &[]);
                w.start("w:txbxContent", &[]);
                self.host.label(w, label, false, label.align);
                w.end("w:txbxContent");
                w.end("wps:txbx");
                w.start("wps:bodyPr", &body);
                w.empty("a:noAutofit", &[]);
                w.end("wps:bodyPr");
            }
        }
        w.end(sp);
        self.host.shape(&label.name, label.provenance);
    }
}

/// The body of a shape's own text: without insets, in the shape's middle.
/// On a slide it does not wrap; in Word it wraps at the shape's sides, as
/// Word shrinks a shape whose text does not wrap to its text (#1728).
fn centred_body(flavour: Flavour) -> [(&'static str, &'static str); 6] {
    let wrap = match flavour {
        Flavour::Slide => "none",
        Flavour::Word => "square",
    };
    [
        ("wrap", wrap),
        ("lIns", "0"),
        ("tIns", "0"),
        ("rIns", "0"),
        ("bIns", "0"),
        ("anchor", "ctr"),
    ]
}

/// How the lines of a shape's own text stand in it: in its middle, or, for
/// text that wraps, as the text says.
fn own_align(label: &Label) -> TextAlign {
    match label.wraps {
        true => label.align,
        false => TextAlign::Center,
    }
}

/// Writes the body properties of a shape's own text: those of
/// [`centred_body`]; for text that wraps, in the middle of its label's box
/// too, by the insets that make the shape's text rectangle that box.
fn write_own_body(
    w: &mut XmlWriter,
    name: &str,
    geometry: &Geometry,
    label: &Label,
    flavour: Flavour,
) {
    let mut body = centred_body(flavour);
    let mut insets = [0; 4];
    if let (
        true,
        Geometry::Preset {
            kind,
            at,
            width,
            height,
        },
    ) = (label.wraps, geometry)
    {
        body[0].1 = "square";
        // What the curves of a rounded rectangle take of it already
        // ([`holds_text`]); unequal corners are a path, whose text rectangle
        // is all of it ([`write_box_geometry`]).
        let curve = match kind {
            Preset::Rounded(radii) => match fit_emu(*width, *height, *radii) {
                [r, rest @ ..] if rest.iter().all(|other| *other == r) => {
                    let inset = 1.0 - std::f64::consts::FRAC_1_SQRT_2;
                    (r as f64 * inset).round() as i64
                }
                _ => 0,
            },
            _ => 0,
        };
        let (left, top) = (label.at.0 - at.0, label.at.1 - at.1);
        insets = [
            left,
            top,
            width - left - label.width,
            height - top - label.height,
        ]
        .map(|inset| (inset - curve).max(0));
    }
    let insets = insets.map(|inset| inset.to_string());
    for (slot, inset) in body[1..5].iter_mut().zip(&insets) {
        slot.1 = inset;
    }
    w.start(name, &body);
    w.empty("a:noAutofit", &[]);
    w.end(name);
}

/// Whether a label on one line is written to wrap at its box's sides all
/// the same: in Word, one that its box centres or sets flush right. Word
/// shrinks the box of text that does not wrap to that text from the left,
/// which moves the text off its place where its font is narrower there
/// (#1728). Text flush left stands where the box starts either way.
fn stands_in_box(label: &Label, flavour: Flavour) -> bool {
    flavour == Flavour::Word && !label.wraps && label.align != TextAlign::Start
}

/// A label's box as it is written: its own, with room for what Office sets,
/// as the box shows nothing itself. In Word, where Word would break the
/// one line that fills it ([`stands_in_box`]) as soon as it sets it wider
/// than Folio, there is room beside it, on the sides its text does not stand
/// against: half its line's height on each. Above and below, the box holds
/// Office's line with its baseline where Folio's is ([`Label::room`]).
fn label_box(label: &Label, flavour: Flavour) -> (Pt, (i64, i64)) {
    let (mut at, mut size) = (label.at, (label.width.max(1), label.height.max(1)));
    if stands_in_box(label, flavour) {
        let sideways = label.turns % 2 == 1;
        let room = if sideways { size.0 } else { size.1 } / 2;
        // How much of it is before the box's left or top: both sides of
        // centred text, else the side its line starts on, which a half
        // turn and three quarter turns swap.
        let (before, both) = match label.align {
            TextAlign::Center => (room, 2 * room),
            _ if matches!(label.turns % 4, 2 | 3) => (0, room),
            _ => (room, room),
        };
        match sideways {
            true => (at.1, size.1) = (at.1 - before, size.1 + both),
            false => (at.0, size.0) = (at.0 - before, size.0 + both),
        }
    }
    if let Some(LabelRoom { up, height, .. }) = label.room(flavour) {
        // At least Folio's own box.
        let depth = height.max(label.depth() + up);
        // Its text's top is its box's top, or as it is turned.
        match label.turns % 4 {
            0 => at.1 -= up,
            1 => at.0 += label.width + up - depth,
            2 => at.1 += label.height + up - depth,
            _ => at.0 -= up,
        }
        match label.turns % 2 {
            0 => size.1 = depth,
            _ => size.0 = depth,
        }
    }
    (at, size)
}

/// How far what Word needs for a drawing's shapes and labels reaches past
/// each side of it: left, top, right and bottom, none negative.
///
/// Word sizes a group by what it holds, moving some of its labels where
/// that is more than the group says (measured, #1900), so the writer says
/// it.
pub(crate) fn word_reach(drawing: &Drawing) -> [i64; 4] {
    fn add(items: &[Item], drawing: &Drawing, reach: &mut [i64; 4]) {
        for item in items {
            let label = match item {
                Item::Label(label) => label.clone(),
                // Text over its shape, which `Writer::shape` centres there;
                // text in it has no box.
                Item::Shape(shape) => match shape.text.as_deref() {
                    Some(text) if !holds_text(&shape.geometry, text) => Label {
                        align: TextAlign::Center,
                        ..text.clone()
                    },
                    _ => continue,
                },
                Item::Group(group) => {
                    add(&group.items, drawing, reach);
                    continue;
                }
                Item::Unsupported { .. } => continue,
            };
            let past = |(x, y): Pt, (width, height): (i64, i64)| {
                [
                    -x,
                    -y,
                    x + width - drawing.width,
                    y + height - drawing.height,
                ]
            };
            // Not where the label's own box reaches as far, as Folio's
            // layout places it past the drawing's edge on purpose.
            let own = past(label.at, (label.width, label.height));
            let (at, size) = label_box(&label, Flavour::Word);
            for ((reach, past), own) in reach.iter_mut().zip(past(at, size)).zip(own) {
                if past > own {
                    *reach = past.max(*reach);
                }
            }
        }
    }
    let mut reach = [0; 4];
    add(&drawing.items, drawing, &mut reach);
    reach
}

/// Whether a shape's own text fits on one line between the sides of the
/// rectangle Word sets it in: an ellipse's or a rounded rectangle's is
/// inside its curves, and text wider than it would break.
fn holds_text(geometry: &Geometry, label: &Label) -> bool {
    // One that breaks into lines does so between those sides.
    if label.wraps {
        return true;
    }
    let Geometry::Preset {
        kind,
        width,
        height,
        ..
    } = geometry
    else {
        return true;
    };
    // The insets of `ellipse` and `roundRect` in DrawingML's definitions:
    // the corner of a box drawn on the curve at 45 degrees.
    let inset = 1.0 - std::f64::consts::FRAC_1_SQRT_2;
    let within = match kind {
        Preset::Rect => *width as f64,
        Preset::Ellipse => *width as f64 * (1.0 - inset),
        Preset::Rounded(radii) => {
            let radius = fit_emu(*width, *height, *radii).into_iter().max();
            *width as f64 - 2.0 * inset * radius.unwrap_or(0) as f64
        }
    };
    // With some room, as Word may set the text a little wider.
    label.width as f64 * 1.05 <= within
}

/// A native line end: its DrawingML type and its length.
type Native = Option<(&'static str, i64)>;

/// The ends of a shape's line that are written as DrawingML line ends, by
/// [`native_end`]: on lines and open paths only.
fn native_ends(shape: &Shape) -> (Native, Native) {
    let native = |end: &Option<End>| {
        end.as_ref()
            .and_then(|e| native_end(e.kind).map(|name| (name, e.size)))
    };
    match (&shape.geometry, &shape.line) {
        (Geometry::Line { .. } | Geometry::Custom(_), Some(line)) => {
            (native(&line.head), native(&line.tail))
        }
        _ => (None, None),
    }
}

/// The ends of a shape's line written as their outlines, each a shape of
/// its own: those not native that have an outline.
fn drawn_ends(shape: &Shape, head: Native, tail: Native) -> impl Iterator<Item = &End> {
    shape.line.iter().flat_map(move |line| {
        [(&line.head, head), (&line.tail, tail)]
            .into_iter()
            .filter_map(|(end, native)| {
                end.as_ref()
                    .filter(|end| native.is_none() && !end.drawn.is_empty())
            })
    })
}

fn end_name(kind: EndKind) -> &'static str {
    match kind {
        EndKind::Stealth | EndKind::Triangle | EndKind::Open => "head",
        EndKind::Bar => "bar",
        EndKind::Dot => "dot",
    }
}

/// The bounds of points, as (left, top, right, bottom).
type Bounds = (i64, i64, i64, i64);

fn add(bounds: &mut Option<Bounds>, p: Pt) {
    *bounds = Some(match *bounds {
        None => (p.0, p.1, p.0, p.1),
        Some((l, t, r, b)) => (l.min(p.0), t.min(p.1), r.max(p.0), b.max(p.1)),
    });
}

fn paths_bounds(paths: &[Path]) -> Option<Bounds> {
    let mut bounds = None;
    for path in paths {
        for segment in &path.segments {
            match *segment {
                Segment::Move(p) | Segment::Line(p) => add(&mut bounds, p),
                Segment::Cubic(a, b, c) => {
                    add(&mut bounds, a);
                    add(&mut bounds, b);
                    add(&mut bounds, c);
                }
                Segment::Close => {}
            }
        }
    }
    bounds
}

fn geometry_bounds(geometry: &Geometry) -> Option<Bounds> {
    match geometry {
        Geometry::Preset {
            at, width, height, ..
        } => Some((at.0, at.1, at.0 + width, at.1 + height)),
        Geometry::Line { from, to } => {
            let mut bounds = None;
            add(&mut bounds, *from);
            add(&mut bounds, *to);
            bounds
        }
        Geometry::Custom(paths) => paths_bounds(paths),
    }
}

fn items_bounds(items: &[Item], flavour: Flavour) -> Option<Bounds> {
    let mut bounds = None;
    for item in items {
        let inner = match item {
            Item::Shape(shape) => {
                let mut b = geometry_bounds(&shape.geometry);
                if let Some(line) = &shape.line {
                    for end in line.head.iter().chain(&line.tail) {
                        if let Some((l, t, r, bt)) = paths_bounds(&end.drawn) {
                            add(&mut b, (l, t));
                            add(&mut b, (r, bt));
                        }
                    }
                }
                b
            }
            Item::Label(label) => {
                let ((x, y), (width, height)) = label_box(label, flavour);
                Some((x, y, x + width, y + height))
            }
            Item::Group(group) => items_bounds(&group.items, flavour),
            Item::Unsupported { .. } => None,
        };
        if let Some((l, t, r, b)) = inner {
            add(&mut bounds, (l, t));
            add(&mut bounds, (r, b));
        }
    }
    bounds
}

/// Writes a geometry's `a:xfrm` and `a:prstGeom` or `a:custGeom`. A box
/// is at least one EMU across, which a custom geometry's paths need.
fn write_geometry(w: &mut XmlWriter, geometry: &Geometry) {
    let (l, t, r, b) = geometry_bounds(geometry).unwrap_or((0, 0, 0, 0));
    let (cx, cy) = ((r - l).max(1), (b - t).max(1));
    match geometry {
        Geometry::Line { from, to } => {
            // A line runs from its frame's top-left to its bottom-right;
            // flips turn it to the other corners.
            let mut attrs = Vec::new();
            if to.0 < from.0 {
                attrs.push(("flipH", "1"));
            }
            if to.1 < from.1 {
                attrs.push(("flipV", "1"));
            }
            write_xfrm(w, &attrs, (l, t), (cx, cy));
            w.start("a:prstGeom", &[("prst", "line")]);
            w.empty("a:avLst", &[]);
            w.end("a:prstGeom");
        }
        Geometry::Preset {
            kind: Preset::Rounded(radii),
            ..
        } => {
            write_xfrm(w, &[], (l, t), (cx, cy));
            write_box_geometry(w, cx, cy, *radii);
        }
        Geometry::Preset { kind, .. } => {
            write_xfrm(w, &[], (l, t), (cx, cy));
            w.start("a:prstGeom", &[("prst", kind.name())]);
            w.empty("a:avLst", &[]);
            w.end("a:prstGeom");
        }
        Geometry::Custom(paths) => {
            write_xfrm(w, &[], (l, t), (cx, cy));
            w.start("a:custGeom", &[]);
            w.empty("a:avLst", &[]);
            w.empty("a:gdLst", &[]);
            w.empty("a:ahLst", &[]);
            w.empty("a:cxnLst", &[]);
            w.empty("a:rect", &[("l", "0"), ("t", "0"), ("r", "r"), ("b", "b")]);
            w.start("a:pathLst", &[]);
            let (pw, ph) = (cx.to_string(), cy.to_string());
            for path in paths {
                let mut attrs = vec![("w", pw.as_str()), ("h", ph.as_str())];
                if !path.filled {
                    attrs.push(("fill", "none"));
                }
                if !path.stroked {
                    attrs.push(("stroke", "0"));
                }
                w.start("a:path", &attrs);
                let pt = |w: &mut XmlWriter, p: Pt| {
                    w.empty(
                        "a:pt",
                        &[("x", &(p.0 - l).to_string()), ("y", &(p.1 - t).to_string())],
                    );
                };
                for segment in &path.segments {
                    match *segment {
                        Segment::Move(p) => {
                            w.start("a:moveTo", &[]);
                            pt(w, p);
                            w.end("a:moveTo");
                        }
                        Segment::Line(p) => {
                            w.start("a:lnTo", &[]);
                            pt(w, p);
                            w.end("a:lnTo");
                        }
                        Segment::Cubic(a, b, c) => {
                            w.start("a:cubicBezTo", &[]);
                            pt(w, a);
                            pt(w, b);
                            pt(w, c);
                            w.end("a:cubicBezTo");
                        }
                        Segment::Close => w.empty("a:close", &[]),
                    }
                }
                w.end("a:path");
            }
            w.end("a:pathLst");
            w.end("a:custGeom");
        }
    }
}

fn write_xfrm(w: &mut XmlWriter, attrs: &[(&str, &str)], at: Pt, size: Pt) {
    w.start("a:xfrm", attrs);
    w.empty(
        "a:off",
        &[("x", &at.0.to_string()), ("y", &at.1.to_string())],
    );
    w.empty(
        "a:ext",
        &[("cx", &size.0.to_string()), ("cy", &size.1.to_string())],
    );
    w.end("a:xfrm");
}

/// Writes a colour: `a:schemeClr` for a slot of the theme, else
/// `a:srgbClr`, with its alpha where it is not opaque.
fn write_color(w: &mut XmlWriter, color: Rgba) {
    let hex = color.rgb.hex();
    let (name, value) = match color.slot {
        Some(slot) => ("a:schemeClr", slot.reference()),
        None => ("a:srgbClr", hex.as_str()),
    };
    if color.alpha == 255 {
        w.empty(name, &[("val", value)]);
    } else {
        // In thousandths of a percent.
        let alpha = (u32::from(color.alpha) * 100_000 + 127) / 255;
        w.start(name, &[("val", value)]);
        w.empty("a:alpha", &[("val", &alpha.to_string())]);
        w.end(name);
    }
}

pub(crate) fn write_fill(w: &mut XmlWriter, fill: Option<Rgba>) {
    match fill {
        Some(color) => {
            w.start("a:solidFill", &[]);
            write_color(w, color);
            w.end("a:solidFill");
        }
        None => w.empty("a:noFill", &[]),
    }
}

pub(crate) fn write_no_line(w: &mut XmlWriter) {
    w.start("a:ln", &[]);
    w.empty("a:noFill", &[]);
    w.end("a:ln");
}

/// Writes a line (`a:ln`) without ends.
pub(crate) fn write_plain_line(w: &mut XmlWriter, line: &Line) {
    write_line(w, line, None, None);
}

/// Writes a line (`a:ln`): its width, cap, colour, dashes and join, and
/// the native ends given (`a:headEnd` at its start, `a:tailEnd` at its
/// end, as DrawingML names them), each a DrawingML end type and size.
fn write_line(
    w: &mut XmlWriter,
    line: &Line,
    head: Option<(&str, i64)>,
    tail: Option<(&str, i64)>,
) {
    let cap = match line.cap {
        Cap::Butt => "flat",
        Cap::Round => "rnd",
        Cap::Square => "sq",
    };
    let width = line.width.max(0);
    w.start("a:ln", &[("w", &width.to_string()), ("cap", cap)]);
    write_fill(w, Some(line.color));
    if line.dash.is_empty() || width == 0 {
        w.empty("a:prstDash", &[("val", "solid")]);
    } else {
        // Dashes and gaps in thousandths of a percent of the line's width.
        let part = |emu: i64| (emu.max(0).saturating_mul(100_000) / width).max(1);
        w.start("a:custDash", &[]);
        // An odd number of dashes and gaps repeats once more, as SVG and
        // PDF repeat it, so that each dash is followed by its gap.
        let repeated = if line.dash.len() % 2 == 1 {
            line.dash.repeat(2)
        } else {
            line.dash.clone()
        };
        let mut parts = repeated.into_iter();
        while let Some(dash) = parts.next() {
            let space = parts.next().unwrap_or(dash);
            w.empty(
                "a:ds",
                &[
                    ("d", &part(dash).to_string()),
                    ("sp", &part(space).to_string()),
                ],
            );
        }
        w.end("a:custDash");
    }
    match line.join {
        Join::Round => w.empty("a:round", &[]),
        Join::Bevel => w.empty("a:bevel", &[]),
        Join::Miter => w.empty("a:miter", &[("lim", "800000")]),
    }
    // An end's size, by its length against the line's width.
    let size = |length: i64| match length.checked_div(width).unwrap_or(3) {
        ..=2 => "sm",
        3..=4 => "med",
        _ => "lg",
    };
    for (name, end) in [("a:headEnd", tail), ("a:tailEnd", head)] {
        if let Some((kind, length)) = end {
            let size = size(length);
            w.empty(name, &[("type", kind), ("w", size), ("len", size)]);
        }
    }
    w.end("a:ln");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line() -> Line {
        Line {
            color: Rgba {
                rgb: Rgb(0x25, 0x63, 0xEB),
                alpha: 128,
                slot: None,
            },
            width: 12_700,
            dash: vec![50_800, 25_400],
            cap: Cap::Round,
            join: Join::Round,
            head: None,
            tail: None,
        }
    }

    #[test]
    fn a_line_writes_its_alpha_dashes_cap_and_join() {
        let mut w = XmlWriter::new();
        write_line(&mut w, &line(), None, None);
        let xml = String::from_utf8(w.finish()).unwrap();
        assert!(xml.contains(r#"<a:ln w="12700" cap="rnd">"#), "{xml}");
        assert!(xml.contains(r#"<a:alpha val="50196"/>"#), "{xml}");
        assert!(xml.contains(r#"<a:ds d="400000" sp="200000"/>"#), "{xml}");
        assert!(xml.contains("<a:round/>"), "{xml}");
    }

    fn label(width: i64, height: i64, align: TextAlign) -> Label {
        Label {
            name: "label".into(),
            at: (100_000, 200_000),
            width,
            height,
            pieces: Vec::new(),
            wraps: false,
            align,
            turns: 0,
            baseline: 0,
            line: 0,
            stands: Stands::Beside,
            provenance: ProvenanceId(0),
        }
    }

    #[test]
    fn a_label_centred_in_word_has_room_on_both_sides_of_its_line() {
        let centred = label(60_000, 20_000, TextAlign::Center);
        assert!(stands_in_box(&centred, Flavour::Word));
        assert_eq!(
            label_box(&centred, Flavour::Word),
            ((90_000, 200_000), (80_000, 20_000))
        );
        // Sideways, its line runs down the box.
        let sideways = Label {
            width: 20_000,
            height: 60_000,
            turns: 1,
            ..centred.clone()
        };
        assert_eq!(
            label_box(&sideways, Flavour::Word),
            ((100_000, 190_000), (20_000, 80_000))
        );
        // Flush right, only on the left; half a turn, on the right.
        let end = label(60_000, 20_000, TextAlign::End);
        assert_eq!(
            label_box(&end, Flavour::Word),
            ((90_000, 200_000), (70_000, 20_000))
        );
        let turned = Label { turns: 2, ..end };
        assert_eq!(
            label_box(&turned, Flavour::Word),
            ((100_000, 200_000), (70_000, 20_000))
        );
        // Flush left, and on a slide, it keeps its box and does not wrap.
        for (label, flavour) in [
            (label(60_000, 20_000, TextAlign::Start), Flavour::Word),
            (centred, Flavour::Slide),
        ] {
            assert!(!stands_in_box(&label, flavour));
            assert_eq!(
                label_box(&label, flavour),
                ((100_000, 200_000), (60_000, 20_000))
            );
        }
    }

    /// A piece of 11pt text.
    fn text(text: &str) -> Piece {
        Piece::Run {
            text: text.into(),
            look: look(),
            provenance: ProvenanceId(0),
        }
    }

    fn look() -> Look {
        Look {
            font: "Source Serif 4".into(),
            size: 1100,
            color: Rgb(0, 0, 0),
            bold: false,
            italic: false,
            caps: false,
            baseline: 0,
            spacing: 0,
            hidden: false,
        }
    }

    #[test]
    fn a_line_in_word_puts_its_baseline_where_folio_does() {
        // A shape's own text: Folio's baseline 11pt down a box of 15pt, so
        // 3.5pt below the middle. Word's is four fifths of the line's
        // height below its top.
        let own = Label {
            baseline: 139_700,
            ..label(300_000, 190_500, TextAlign::Start)
        };
        let line = own.word_line().unwrap() * TWIP;
        assert!((line * 4 / 5 - line / 2 - 44_450).abs() <= TWIP, "{line}");
        // Where its line is not known, or it has several, Word sets its own.
        let unknown = Label {
            baseline: 0,
            ..own.clone()
        };
        let several = Label {
            pieces: vec![text("one\ntwo")],
            ..own
        };
        for label in [unknown, several] {
            assert_eq!(label.word_line(), None);
            assert_eq!(label.room(Flavour::Word), None);
        }
    }

    #[test]
    fn a_label_in_word_has_room_for_what_word_sets() {
        // Text whose font fits its box keeps the box.
        let words = Label {
            baseline: 144_780,
            pieces: vec![text("gravity")],
            ..label(300_000, 191_770, TextAlign::Start)
        };
        let ((_, y), (_, height)) = label_box(&words, Flavour::Word);
        assert_eq!((y, height), (200_000, 191_770));
        // A formula's box grows above and below, its baseline kept: 11pt
        // `W = m g`, 8.8pt above its baseline and 2.3pt below it.
        for align in [TextAlign::Start, TextAlign::Center, TextAlign::End] {
            let formula = Label {
                baseline: 111_760,
                pieces: vec![Piece::Math {
                    math: Math {
                        formula: folio_math::Formula::default(),
                        number: folio_math::NumberFormat::POINT,
                        vector: folio_math::layout::VectorStyle::BoldUpright,
                        bold: false,
                        line: None,
                        display: false,
                        enlarge: None,
                        upright_text: false,
                        paragraph: false,
                        provenance: ProvenanceId(0),
                    },
                    look: look(),
                    fallback: String::new(),
                }],
                ..label(500_000, 140_970, align)
            };
            let ((_, y), (_, height)) = label_box(&formula, Flavour::Word);
            let LabelRoom { line, .. } = formula.room(Flavour::Word).unwrap();
            let baseline = line * TWIP * 4 / 5;
            assert!((y + baseline - 311_760).abs() <= 1, "{baseline}");
            // Cambria Math's letters reach 0.75 of its size above the
            // baseline and 0.25 below it.
            assert!(baseline > 11 * 12_700 * 75 / 100);
            assert!(height - baseline > 11 * 12_700 / 4);
            assert!(height >= line * TWIP);
            // On a slide too, three quarters down its exact line.
            let ((_, y), (_, height)) = label_box(&formula, Flavour::Slide);
            let LabelRoom { line, .. } = formula.room(Flavour::Slide).unwrap();
            assert!((y + line * 127 * 3 / 4 - 311_760).abs() <= 1, "{line}");
            assert!(height >= line * 127);
        }
    }

    #[test]
    fn a_label_in_a_scaled_group_keeps_its_baseline() {
        // On a slide three quarters as large the text keeps its size, and
        // its baseline stands three quarters as far down.
        struct Lines(Vec<i64>);
        impl Host for Lines {
            fn next_id(&mut self) -> u32 {
                2
            }
            fn shape(&mut self, _: &str, _: ProvenanceId) {}
            fn label(&mut self, _: &mut XmlWriter, label: &Label, _: bool, _: TextAlign) {
                self.0.push(label.room(Flavour::Slide).unwrap().line);
            }
        }
        let words = Label {
            baseline: 144_780,
            pieces: vec![text("gravity")],
            ..label(300_000, 191_770, TextAlign::Start)
        };
        let drawing = Drawing {
            width: 1_000_000,
            height: 800_000,
            items: vec![Item::Label(words)],
            name: "draw".into(),
            alt: String::new(),
            provenance: ProvenanceId(0),
        };
        let placed = Placed {
            x: 0,
            y: 0,
            width: 750_000,
            height: 600_000,
        };
        let (mut w, mut lines) = (XmlWriter::new(), Lines(Vec::new()));
        write_slide_group(&mut w, &drawing, placed, 1, &mut lines, false);
        let xml = String::from_utf8(w.finish()).unwrap();
        let shape = &xml[xml.find("<p:sp>").unwrap()..];
        let y = shape.split(" y=\"").nth(1).unwrap();
        let y: i64 = y[..y.find('"').unwrap()].parse().unwrap();
        let baseline = y * 3 / 4 + lines.0[0] * 127 * 3 / 4;
        assert!((baseline - 344_780 * 3 / 4).abs() < 130, "{baseline}");
    }

    #[test]
    fn a_label_on_a_slide_is_not_spaced_as_powerpoint_spaces_its_own() {
        // 11pt text whose line would be 13.2pt, 1.2 of its size: its
        // baseline 9.9pt down.
        let words = Label {
            baseline: 125_730,
            pieces: vec![text("gravity")],
            ..label(300_000, 167_640, TextAlign::Start)
        };
        let LabelRoom { line, .. } = words.room(Flavour::Slide).unwrap();
        assert_eq!(line, 1370);
        // Its box starts as much higher as its line is taller above.
        let ((_, y), _) = label_box(&words, Flavour::Slide);
        assert!((y + line * 127 * 3 / 4 - 325_730).abs() <= 1, "{y}");
    }

    #[test]
    fn a_turned_label_in_word_grows_as_its_text_stands() {
        // 11pt text whose box ends at its baseline, so that its foot needs
        // 0.3 of its size more: 41,910.
        let words = |turns, width, height| Label {
            turns,
            baseline: 127_000,
            pieces: vec![text("gyp")],
            ..label(width, height, TextAlign::Start)
        };
        let grown = 127_000 + 41_910;
        for (turns, at, size) in [
            (0, (100_000, 200_000), (300_000, grown)),
            (1, (100_000 - 41_910, 200_000), (grown, 300_000)),
            (2, (100_000, 200_000 - 41_910), (300_000, grown)),
            (3, (100_000, 200_000), (grown, 300_000)),
        ] {
            let label = match turns % 2 {
                0 => words(turns, 300_000, 127_000),
                _ => words(turns, 127_000, 300_000),
            };
            assert_eq!(label_box(&label, Flavour::Word), (at, size), "{turns}");
        }
    }

    #[test]
    fn a_label_of_two_lines_in_word_keeps_their_distance() {
        // 11pt text, its lines 23pt apart.
        let lines = Label {
            baseline: 233_680,
            line: 292_100,
            pieces: vec![text("one\ntwo")],
            ..label(300_000, 584_200, TextAlign::Start)
        };
        assert_eq!(lines.room(Flavour::Word).unwrap().line, 460);
        assert_eq!(
            label_box(&lines, Flavour::Word),
            ((100_000, 200_000), (300_000, 584_200))
        );
        // On a slide too, except where they are 1.2 of the size apart, which
        // is PowerPoint's own spacing.
        assert_eq!(lines.room(Flavour::Slide).unwrap().line, 2300);
        let own = Label {
            line: 167_640,
            ..lines.clone()
        };
        assert_eq!(own.room(Flavour::Slide), None);
        // Lines closer than their font's size are Word's.
        let close = Label {
            line: 100_000,
            ..lines
        };
        assert_eq!(close.room(Flavour::Word), None);
    }

    #[test]
    fn a_drawing_reaches_as_far_as_the_boxes_of_its_labels() {
        // A disc of 100,000 across whose text needs room in a box of its
        // own: only where the text stands over the disc.
        let disc = |width| Drawing {
            width: 100_000,
            height: 100_000,
            items: vec![Item::Shape(Shape {
                text: Some(Box::new(Label {
                    at: ((100_000 - width) / 2, 0),
                    baseline: 60_000,
                    pieces: vec![text("12")],
                    ..label(width, 100_000, TextAlign::Start)
                })),
                name: "shape".into(),
                geometry: Geometry::Preset {
                    kind: Preset::Ellipse,
                    at: (0, 0),
                    width: 100_000,
                    height: 100_000,
                },
                fill: None,
                line: None,
                provenance: ProvenanceId(0),
            })],
            name: "draw".into(),
            alt: String::new(),
            provenance: ProvenanceId(0),
        };
        assert_eq!(word_reach(&disc(60_000)), [0; 4]);
        let [left, top, right, _] = word_reach(&disc(90_000));
        assert!(left > 0 && right == left, "{left} {right}");
        assert!(top > 0);
    }

    #[test]
    fn a_disc_holds_the_text_that_fits_inside_its_curve() {
        let disc = Geometry::Preset {
            kind: Preset::Ellipse,
            at: (0, 0),
            width: 100_000,
            height: 100_000,
        };
        // 70,711 between the sides of the rectangle inside it.
        assert!(holds_text(&disc, &label(67_000, 20_000, TextAlign::Center)));
        assert!(!holds_text(
            &disc,
            &label(68_000, 20_000, TextAlign::Center)
        ));
    }

    #[test]
    fn no_head_is_native_until_the_probes_say_so() {
        for kind in [
            EndKind::Stealth,
            EndKind::Triangle,
            EndKind::Open,
            EndKind::Bar,
            EndKind::Dot,
        ] {
            assert_eq!(native_end(kind), None);
        }
    }

    #[test]
    fn coverage_names_what_it_cannot_write() {
        let drawing = Drawing {
            width: 100,
            height: 100,
            name: "draw".into(),
            alt: String::new(),
            items: vec![Item::Group(Group {
                name: "group".into(),
                items: vec![Item::Unsupported {
                    reason: "a label holding an image".into(),
                    provenance: ProvenanceId(7),
                }],
                provenance: ProvenanceId(1),
            })],
            provenance: ProvenanceId(0),
        };
        let uncovered = coverage(&drawing).unwrap_err();
        assert_eq!(uncovered.reason, "a label holding an image");
        assert_eq!(uncovered.provenance, ProvenanceId(7));
        let far = Drawing {
            items: vec![Item::Shape(Shape {
                name: "path".into(),
                geometry: Geometry::Line {
                    from: (0, 0),
                    to: (MAX_COORDINATE + 1, 0),
                },
                fill: None,
                line: Some(line()),
                text: None,
                provenance: ProvenanceId(3),
            })],
            ..drawing
        };
        assert_eq!(coverage(&far).unwrap_err().provenance, ProvenanceId(3));
        let huge = Drawing {
            items: vec![Item::Label(Label {
                name: "label".into(),
                at: (10, 10),
                width: i64::MAX,
                height: 10,
                pieces: Vec::new(),
                wraps: false,
                align: TextAlign::Start,
                turns: 0,
                baseline: 0,
                line: 0,
                stands: Stands::Beside,
                provenance: ProvenanceId(4),
            })],
            ..far
        };
        assert_eq!(coverage(&huge).unwrap_err().provenance, ProvenanceId(4));
    }

    #[test]
    fn an_odd_dash_pattern_repeats_as_svg_repeats_it() {
        let mut w = XmlWriter::new();
        let odd = Line {
            dash: vec![76_200, 25_400, 12_700],
            ..line()
        };
        write_line(&mut w, &odd, None, None);
        let xml = String::from_utf8(w.finish()).unwrap();
        // 6, 2, 1 then 6, 2, 1 again: dash 6 gap 2, dash 1 gap 6, dash 2
        // gap 1, in hundreds of percent of the 1pt width.
        for (d, sp) in [(600_000, 200_000), (100_000, 600_000), (200_000, 100_000)] {
            assert!(
                xml.contains(&format!(r#"<a:ds d="{d}" sp="{sp}"/>"#)),
                "{xml}"
            );
        }
    }
}
