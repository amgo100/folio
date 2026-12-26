//! Page masters (SPEC §7.1) and the block properties of the box model:
//! what the page builder reads of the `page` style and of a block's style.

use std::sync::Arc;

use ecow::EcoString;
use folio_component::{
    Abs, Color, Dash, GridLevel, LineCap, Paint, Point, Ratio, Rect, Scalar, Size, Stroke, Value,
};
use folio_syntax::Span;

use crate::style::{ComputedStyle, Properties};

/// A page master: the size of its pages and its body region (SPEC §7.1),
/// from which the other regions follow ([`PageMaster::region`]).
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub struct PageMaster {
    /// The size of a page.
    pub size: Size,
    /// The body region, relative to the page's top-left corner: the page
    /// without its margins, at least a point in each direction.
    pub body: Rect,
    /// The width of the margin on the other side of the body from its
    /// origin's: the right margin, or the left one where the inner margin
    /// is on the right. Kept, rather than computed from the page's width,
    /// so that mirroring swaps the margins exactly.
    pub far: Abs,
    /// Whether the inner margin is on the right of the page, as on a
    /// left-hand page of a two-sided document ([`PageMaster::mirrored`]).
    pub inner_right: bool,
    /// The margin column, where margin notes are set (SPEC §7.6): its side
    /// and size (`margin-column`), if the master has one.
    pub margin_column: Option<MarginColumn>,
    /// The baseline grid of the body (SPEC §7.3), if the master has one.
    pub grid: Option<BaselineGrid>,
    /// The step of the secondary grid of footnotes and margin notes
    /// (`footnote-grid`, SPEC §7.3), if the master has one.
    pub note_grid: Option<Abs>,
    /// The colour its pages are filled with behind all they show: a
    /// slide's background (SPEC §11.3), which only the masters of slides
    /// have ([`crate::style::MasterStyle::background`]).
    pub background: Option<Color>,
    /// The top and the foot of the `body` area of a slide's layout, from
    /// the top of the page's body, between which `align-content` places
    /// the slide's content (SPEC §11.3): the whole body where it is `None`
    /// ([`crate::style::MasterStyle::body_area`]).
    pub body_area: Option<(Abs, Abs)>,
}

/// A master's baseline grid (SPEC §7.3): `baseline-grid` and
/// `grid-offset`. Its lines stand `offset`, then every `step`, below the
/// body's top.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub struct BaselineGrid {
    /// The distance between two lines of the grid: positive.
    pub step: Abs,
    /// Where its first line stands, from the body's top.
    pub offset: Abs,
}

impl BaselineGrid {
    /// The grid of a `page { .. }` style: `None` without a positive
    /// `baseline-grid`.
    fn of(page: &ComputedStyle, props: &Properties) -> Option<Self> {
        let step = match page.value(props, super::builtin(props, "baseline-grid")) {
            Some(Value::Length(step)) if *step > Abs::zero() => *step,
            _ => return None,
        };
        // The offset is within one step, so that it only moves the grid.
        let offset = length(page, props, "grid-offset");
        let offset = Abs::pt(offset.to_pt().rem_euclid(step.to_pt()));
        Some(Self { step, offset })
    }

    /// The finer grid of `fraction` of the step, from the same offset.
    pub fn fraction(self, fraction: Scalar) -> Self {
        Self {
            step: (self.step * fraction.get()).max(Abs::pt(0.01)),
            offset: self.offset,
        }
    }

    /// The grid as it stands from `top`, below the top it stands from now,
    /// so that what is laid out there on its own lands on it.
    pub fn below(self, top: Abs) -> Self {
        let step = self.step.to_pt();
        let offset = (self.offset - top).to_pt().rem_euclid(step);
        Self {
            step: self.step,
            // From zero up to the step: float noise near a line of the grid
            // can make the remainder the step itself.
            offset: Abs::pt(if offset >= step - 1e-6 { 0.0 } else { offset }),
        }
    }

    /// `height` rounded up to a whole number of the grid's steps.
    pub fn whole(self, height: Abs) -> Abs {
        let steps = (height.to_pt() / self.step.to_pt() - 1e-6).ceil().max(0.0);
        self.step * steps
    }

    /// The first line of the grid at or below `y`, from the body's top.
    pub fn snap(self, y: Abs) -> Abs {
        let lines = ((y - self.offset).to_pt() / self.step.to_pt() - 1e-6).ceil();
        self.offset + self.step * lines
    }
}

/// A master's margin column (SPEC §7.1, §7.6): `margin-column: outer,
/// width 32mm, gap 6mm`.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub struct MarginColumn {
    /// Whether it stands in the outer margin, rather than the inner one.
    pub outer: bool,
    /// How wide it is.
    pub width: Abs,
    /// How far it stands from the body.
    pub gap: Abs,
}

impl MarginColumn {
    /// The gap from the body where `margin-column` gives none.
    const GAP: Abs = Abs::mm(5.0);

    /// The margin column `margin-column` gives: `none`, or a side (`outer`
    /// or `inner`) with `width` and, optionally, `gap` each followed by a
    /// length, in any order. `None` without a positive width.
    fn of(value: Option<&Value>) -> Option<Self> {
        fn flat<'v>(value: &'v Value, out: &mut Vec<&'v Value>) {
            match value {
                Value::Array(items) => items.iter().for_each(|v| flat(v, out)),
                v => out.push(v),
            }
        }
        let mut items = Vec::new();
        flat(value?, &mut items);
        let mut column = Self {
            outer: true,
            width: Abs::zero(),
            gap: Self::GAP,
        };
        let mut i = 0;
        while i < items.len() {
            match (items[i], items.get(i + 1)) {
                (Value::Keyword(k), _) if k.as_str() == "inner" => column.outer = false,
                (Value::Keyword(k), _) if k.as_str() == "outer" => column.outer = true,
                (Value::Keyword(k), Some(Value::Length(l))) if k.as_str() == "width" => {
                    column.width = *l;
                    i += 1;
                }
                (Value::Keyword(k), Some(Value::Length(l))) if k.as_str() == "gap" => {
                    column.gap = (*l).max(Abs::zero());
                    i += 1;
                }
                _ => {}
            }
            i += 1;
        }
        (column.width > Abs::zero() && column.width.is_finite()).then_some(column)
    }
}

/// A named region of a page master (SPEC §7.1).
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum Region {
    /// The body, which the flow fills.
    Body,
    /// The top margin, as wide as the body.
    Header,
    /// The bottom margin, as wide as the body.
    Footer,
    /// The margin on the binding side, as tall as the body.
    MarginInner,
    /// The margin on the other side, as tall as the body.
    MarginOuter,
}

/// The size of a paper `page-size` names, upright.
fn paper(name: &str) -> Option<Size> {
    Some(match name {
        "A3" => Size::new(Abs::mm(297.0), Abs::mm(420.0)),
        "A4" => Size::new(Abs::mm(210.0), Abs::mm(297.0)),
        "A5" => Size::new(Abs::mm(148.0), Abs::mm(210.0)),
        "letter" => Size::new(Abs::inches(8.5), Abs::inches(11.0)),
        "legal" => Size::new(Abs::inches(8.5), Abs::inches(14.0)),
        _ => return None,
    })
}

/// The smallest width or height of a page: PDF's limit (SPEC §11.1).
pub(crate) const MIN_PAGE_SIDE: Abs = Abs::pt(3.0);

/// The largest width or height of a page: PDF's limit of 14,400 units of
/// 1pt, 200 inches (SPEC §11.1).
pub(crate) const MAX_PAGE_SIDE: Abs = Abs::pt(14_400.0);

impl PageMaster {
    /// The master of a `page { .. }` style: `page-size` (a paper size or
    /// a width and a height), and the margins. The inner margin is on the
    /// left of every page: documents are one-sided until masters mirror
    /// (§7.1). A side outside PDF's limits is clamped to them
    /// ([`PageMaster::checked`]).
    pub fn of(page: &ComputedStyle, props: &Properties) -> Self {
        Self::checked(page, props).0
    }

    /// The master of a `page { .. }` style, as [`PageMaster::of`] makes
    /// it, and the size `page-size` asked for when a side of it was outside
    /// PDF's limits of 3pt and 14,400pt, and so was clamped.
    pub fn checked(page: &ComputedStyle, props: &Properties) -> (Self, Option<Size>) {
        let a4 = paper("A4").expect("A4 is a paper size");
        // `style::value` checks the forms (D-77-3); any other reads as A4.
        let size = match page.value(props, super::builtin(props, "page-size")) {
            Some(Value::Keyword(k)) => paper(k.as_str()).unwrap_or(a4),
            Some(Value::Array(items)) => match items.as_slice() {
                [Value::Keyword(k), Value::Keyword(turn)] => {
                    let size = paper(k.as_str()).unwrap_or(a4);
                    if turn.as_str() == "landscape" {
                        Size::new(size.height, size.width)
                    } else {
                        size
                    }
                }
                [Value::Length(width), Value::Length(height)] => Size::new(*width, *height),
                _ => a4,
            },
            _ => a4,
        };
        let clamp = |side: Abs| side.max(MIN_PAGE_SIDE).min(MAX_PAGE_SIDE);
        let requested = size;
        let size = Size::new(clamp(size.width), clamp(size.height));
        let clamped = (size != requested).then_some(requested);
        // A margin as wide as the page leaves the body a point inside it,
        // where content is still drawn on the page.
        let margin = |name: &str, side: Abs| {
            length(page, props, name)
                .max(Abs::zero())
                .min(side - Abs::pt(1.0))
        };
        let (top, bottom) = (
            margin("margin-top", size.height),
            margin("margin-bottom", size.height),
        );
        let (inner, outer) = (
            margin("margin-inner", size.width),
            margin("margin-outer", size.width),
        );
        let body = Size::new(
            (size.width - inner - outer).max(Abs::pt(1.0)),
            (size.height - top - bottom).max(Abs::pt(1.0)),
        );
        let master = Self {
            size,
            body: Rect::new(Point::new(inner, top), body),
            far: (size.width - inner - body.width).max(Abs::zero()),
            inner_right: false,
            margin_column: MarginColumn::of(
                page.value(props, super::builtin(props, "margin-column")),
            ),
            grid: BaselineGrid::of(page, props),
            note_grid: match page.value(props, super::builtin(props, "footnote-grid")) {
                Some(Value::Length(step)) if *step > Abs::zero() => Some(*step),
                _ => None,
            },
            background: None,
            body_area: None,
        };
        (master, clamped)
    }

    /// The master with its inner and outer margins swapped, as on the
    /// other side of a leaf: the body moves, keeping its size, and the
    /// margins' regions follow it. Mirrored twice, a master is itself.
    pub fn mirrored(self) -> Self {
        Self {
            body: Rect::new(Point::new(self.far, self.body.origin.y), self.body.size),
            far: self.body.origin.x,
            inner_right: !self.inner_right,
            ..self
        }
    }

    /// The margin column on this page, relative to its top-left corner: as
    /// tall as the body, beside it on the side of its margin (the outer one
    /// is on the right but where the inner margin is), and kept on the
    /// page.
    pub fn margin_column(&self) -> Option<Rect> {
        let column = self.margin_column?;
        let body = self.body;
        let right = column.outer != self.inner_right;
        let x = if right {
            body.origin.x + body.size.width + column.gap
        } else {
            body.origin.x - column.gap - column.width
        };
        // A column too wide for its margin is cut at the page's edge, never
        // reaching into the body.
        let (x, width) = if x < Abs::zero() {
            (Abs::zero(), (column.width + x).max(Abs::zero()))
        } else {
            (x, column.width.min((self.size.width - x).max(Abs::zero())))
        };
        Some(Rect::new(
            Point::new(x, body.origin.y),
            Size::new(width, body.size.height),
        ))
    }

    /// The region of a header or footer that takes in the margin column on
    /// the sides `extend` says (SPEC §7.8, D-2051-1): `region` out to the
    /// column's far edge, or as it is where the page has no column there.
    pub fn furniture_region(&self, region: Region, extend: Extend) -> Rect {
        let rect = self.region(region);
        let covered = self
            .margin_column
            .is_some_and(|column| extend.covers(column.outer));
        // A margin narrower than the gap leaves a column of no width.
        let column = self
            .margin_column()
            .filter(|column| covered && column.size.width > Abs::zero());
        let Some(column) = column else {
            return rect;
        };
        let left = rect.origin.x.min(column.origin.x);
        let right = (rect.origin.x + rect.size.width).max(column.origin.x + column.size.width);
        Rect::new(
            Point::new(left, rect.origin.y),
            Size::new(right - left, rect.size.height),
        )
    }

    /// A region of a page, relative to its top-left corner: the body; the
    /// header and footer above and below it, as wide as it; and the inner
    /// and outer margins beside it, as tall as it. A margin of no width
    /// is a region of no width.
    pub fn region(&self, region: Region) -> Rect {
        let body = self.body;
        let right = body.origin.x + body.size.width;
        let bottom = body.origin.y + body.size.height;
        let left_margin = Rect::new(
            Point::new(Abs::zero(), body.origin.y),
            Size::new(body.origin.x, body.size.height),
        );
        let right_margin = Rect::new(
            Point::new(right, body.origin.y),
            Size::new(self.far, body.size.height),
        );
        match region {
            Region::Body => body,
            Region::Header => Rect::new(
                Point::new(body.origin.x, Abs::zero()),
                Size::new(body.size.width, body.origin.y),
            ),
            Region::Footer => Rect::new(
                Point::new(body.origin.x, bottom),
                Size::new(
                    body.size.width,
                    (self.size.height - bottom).max(Abs::zero()),
                ),
            ),
            Region::MarginInner if self.inner_right => right_margin,
            Region::MarginInner => left_margin,
            Region::MarginOuter if self.inner_right => left_margin,
            Region::MarginOuter => right_margin,
        }
    }
}

/// Four values, one per side of a box.
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub struct Sides<T> {
    /// The top side.
    pub top: T,
    /// The right side.
    pub right: T,
    /// The bottom side.
    pub bottom: T,
    /// The left side.
    pub left: T,
}

/// A block's box as the page builder reads it from the block's style
/// (SPEC §5.2), placed in the body: where its border box sits
/// horizontally, its spaces, padding, borders and background, and its
/// keep and break constraints.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct BlockBox {
    /// The element the block is, or whose part it is.
    pub span: Span,
    /// The left edge of its border box, from the left of the body.
    pub x: Abs,
    /// The width of its border box.
    pub width: Abs,
    /// The space above it, which collapses with the spaces it meets and is
    /// dropped at a page break.
    pub space_before: Abs,
    /// The space below it.
    pub space_after: Abs,
    /// The padding inside its borders.
    pub padding: Sides<Abs>,
    /// Its borders: `border-top` and the other sides, where they are `auto`
    /// the value of `border`. Each takes up its thickness inside the box.
    pub border: Sides<Option<Stroke>>,
    /// The paint of its border box, if any.
    pub background: Option<Paint>,
    /// The radii of its border box's corners (`border-radius`, SPEC §7.2):
    /// top-left, top-right, bottom-right and bottom-left. Its background
    /// and borders follow them; its layout does not.
    pub radius: [Radius; 4],
    /// Whether a page break directly after it is avoided.
    pub keep_with_next: bool,
    /// Whether a page break inside it is avoided.
    pub keep_together: bool,
    /// Whether it is to be seen on one spread (`keep-on-spread`, SPEC
    /// §7.1): a page break inside it is avoided where a right-hand page of
    /// a two-sided document ends.
    pub keep_on_spread: bool,
    /// What a page break inside it costs (`break-cost`, SPEC §7.1), of the
    /// [`FILL`](super::FILL) an empty page costs: zero for nothing.
    pub break_cost: Scalar,
    /// Whether it may be broken across pages at all: `false` avoids a
    /// break inside it more strongly than `keep-together`.
    pub breakable: bool,
    /// Whether it starts a new page, and on which side.
    pub break_before: BreakBefore,
    /// The height its content box has at least (`min-height`): a block
    /// whose content is shorter grows at its foot (SPEC §6.3).
    pub min_height: Abs,
    /// Where its content stands in a box taller than it (`align-content`,
    /// SPEC §7.2).
    pub align_content: AlignContent,
    /// The ruled lines set after its content, as answer space has them
    /// (SPEC §6.3), if any.
    pub rules: Option<Rules>,
    /// Whether its content lies over the space that stands for it
    /// (`display: overlay`, SPEC §6.3, D-1327-1): its ruled lines are drawn
    /// behind its content, not after it.
    pub overlay: bool,
    /// How far apart the lines of the finest level of its
    /// `background-grid` are (SPEC §7.2), if it has one.
    pub squares: Option<Abs>,
    /// The margin column its extent takes in besides the body (`extend`,
    /// SPEC §7.1): the page builder widens it, and the blocks inside it,
    /// on each page whose master has a margin column on that side.
    pub extend: Extend,
    /// How its lines meet the page's baseline grid (`grid-snap`, SPEC
    /// §7.3).
    pub grid_snap: GridSnap,
    /// Where the excess goes where it snaps as a block
    /// (`grid-snap-align`).
    pub grid_align: GridAlign,
    /// Its template's backdrop (SPEC §5.3), drawn in each slice's border
    /// box after its background and borders, behind its content.
    pub backdrop: Option<Arc<crate::text::TextBackdrop>>,
    /// How `width` sized it (SPEC §7.2, D-1632-1), where it did: what
    /// places it again where its parent's content is wider or narrower
    /// than in the flow, in a layout container's region or a block that
    /// reaches into the margin column (#1649).
    pub fit: Option<Fit>,
    /// Whether it stands in the body's box and not in its parent's content
    /// (`align-box: body`, D-1646-1), and is placed again with that.
    pub in_body: bool,
    /// Whether its content is that box for the blocks inside it, as a
    /// float's is; the outermost block of a flow's always is.
    pub frames: bool,
}

/// How `width` sized a block's border box in its parent's content, kept
/// so that the block can be placed again in another width
/// ([`Fit::place`], #1649).
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub struct Fit {
    /// What `width` asks for.
    asked: FitWidth,
    /// Where its parent's content starts in the flow, from the left of
    /// the body.
    pub parent_x: Abs,
    /// How wide its parent's content is in the flow.
    pub available: Abs,
    /// Where `align` places it in the free width: 0 at the start, 1 at
    /// the end, ½ in the centre, from the left.
    at: FitAt,
}

/// What `width` asks for, as [`Fit`] keeps it.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
enum FitWidth {
    /// Its max-content width, with its padding and borders, measured in
    /// the flow.
    Content(Abs),
    /// A length.
    Length(Abs),
    /// A part of the width there is, as the bits of the `f64`.
    Part(u64),
}

/// Where `align` places a sized block in the width left beside it.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
enum FitAt {
    Left,
    Centre,
    Right,
}

impl Fit {
    /// Where its border box starts, from the left of the body, and how
    /// wide it is, in a parent whose content starts at `parent_x` and is
    /// `available` wide: as wide as `width` asks there, at most the width
    /// there is and at least a point, placed by `align`.
    pub fn place(&self, parent_x: Abs, available: Abs) -> (Abs, Abs) {
        let width = match self.asked {
            FitWidth::Content(width) | FitWidth::Length(width) => width,
            FitWidth::Part(bits) => available * f64::from_bits(bits),
        }
        .min(available)
        .max(Abs::pt(1.0));
        let free = available - width;
        let offset = match self.at {
            FitAt::Left => Abs::zero(),
            FitAt::Centre => free * 0.5,
            FitAt::Right => free,
        };
        (parent_x + offset, width)
    }
}

/// Where a block's content stands in a box taller than it
/// (`align-content`, SPEC §7.2, D-1634-1).
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Hash)]
pub enum AlignContent {
    /// At its top (`start`, and `auto`).
    #[default]
    Start,
    /// Half of the height left above it and half below (`center`).
    Center,
    /// At its foot (`end`).
    End,
}

impl AlignContent {
    /// The value of `align-content` in `style`; `None` for `auto`.
    pub fn of(style: &ComputedStyle, props: &Properties) -> Option<Self> {
        Self::of_value(style.value(props, super::builtin(props, "align-content"))?)
    }

    /// What a value of `align-content` says; `None` for `auto`.
    pub fn of_value(value: &Value) -> Option<Self> {
        match value {
            Value::Keyword(k) => match k.as_str() {
                "start" => Some(Self::Start),
                "center" => Some(Self::Center),
                "end" => Some(Self::End),
                _ => None,
            },
            _ => None,
        }
    }

    /// Its keyword.
    pub fn name(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Center => "center",
            Self::End => "end",
        }
    }

    /// The part of the height left that goes above the content.
    pub fn above(self, left: Abs) -> Abs {
        match self {
            Self::Start => Abs::zero(),
            Self::Center => left / 2.0,
            Self::End => left,
        }
    }
}

/// How a block's lines meet the page's baseline grid (`grid-snap`, SPEC
/// §7.3).
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Hash)]
pub enum GridSnap {
    /// A paragraph's lines snap each, another leaf as a block.
    #[default]
    Auto,
    /// Nothing snaps.
    None,
    /// Every baseline snaps.
    Lines,
    /// The block snaps as a whole: the line after it lands on the grid.
    Block,
    /// A table's rows are whole grid lines tall; any other block snaps as
    /// `auto` does.
    Rows,
    /// Every baseline snaps to a finer grid: this fraction of the page's
    /// step, above 0 and at most 1, its lines from the same offset.
    Fraction(Scalar),
}

/// Where the excess of a block that snaps as a whole goes
/// (`grid-snap-align`, SPEC §7.3).
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Hash)]
pub enum GridAlign {
    /// After the block: the block stays where it is.
    #[default]
    Below,
    /// Before the block: it moves down to end where the excess began.
    Above,
    /// Half before, half after.
    Centre,
}

/// The margin columns a block's extent takes in besides the body
/// (`extend`, SPEC §7.1).
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Hash)]
pub enum Extend {
    /// The body alone (`none`).
    #[default]
    None,
    /// The margin column on the outer side.
    Outer,
    /// The margin column on the inner side.
    Inner,
    /// The margin column on either side, where the master has one.
    Both,
}

impl Extend {
    /// What the `extend` of a block's style, or of a header's or footer's,
    /// gives.
    pub fn of(style: &ComputedStyle, props: &Properties) -> Self {
        match style.value(props, super::builtin(props, "extend")) {
            Some(Value::Keyword(k)) => match k.as_str() {
                "outer" => Self::Outer,
                "inner" => Self::Inner,
                "both" => Self::Both,
                _ => Self::None,
            },
            _ => Self::None,
        }
    }

    /// Whether it takes in a margin column that stands in the outer margin
    /// (`outer`) or the inner one.
    pub fn covers(self, outer: bool) -> bool {
        match self {
            Self::None => false,
            Self::Outer => outer,
            Self::Inner => !outer,
            Self::Both => true,
        }
    }
}

/// The most ruled lines a block has (SPEC §6.3): more than the tallest
/// page holds at the smallest spacing, so that a stylesheet cannot make a
/// build lay out lines without end.
pub const MAX_RULE_LINES: usize = 15_000;

/// How much a style's `space-scale` scales its space for writing: its
/// `rule-lines`, and the height of a space without them (SPEC §6.3,
/// D-1336-1).
pub(super) fn space_scale(style: &ComputedStyle, props: &Properties) -> f64 {
    scale(style, props, "space-scale")
}

/// How much more room than its content a style's `space-allowance` gives a
/// space as tall as its content (SPEC §6.3, D-1336-1).
pub(super) fn space_allowance(style: &ComputedStyle, props: &Properties) -> f64 {
    scale(style, props, "space-allowance")
}

/// The factor `name`, one of the scales of a space, holds in a style.
fn scale(style: &ComputedStyle, props: &Properties, name: &str) -> f64 {
    style
        .value(props, super::builtin(props, name))
        .and_then(crate::style::scale)
        .map_or(1.0, |n| n.clamp(0.0, super::MAX_ANSWER_SCALE))
}

/// `lines` ruled lines times `scale`, in whole lines: to the nearest, a
/// half up, and at least one, so that a scaled space still asks for writing
/// (D-1336-1).
fn scaled_lines(lines: usize, scale: f64) -> usize {
    // Without the float's last digits, so that 29% of 50 lines, 14.5, is
    // 15 however the product falls.
    let lines = (lines as f64 * scale * 1e6).round() / 1e6;
    (lines.round() as usize).clamp(1, MAX_RULE_LINES)
}

/// Ruled lines of a block (SPEC §6.3): `rule-lines` times `space-scale`,
/// `rule-spacing`, `rule-stroke` and `rule-breakable`.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Rules {
    /// How many lines there are: at least one.
    pub count: usize,
    /// How tall each line is: the distance between two rules, at least a
    /// point.
    pub spacing: Abs,
    /// The rule at the foot of each line; `None` for blank lines
    /// (`rule-stroke: none`).
    pub stroke: Option<Stroke>,
    /// Whether a page break may fall between two lines; otherwise they
    /// stay on one page unless they cannot fit on any.
    pub breakable: bool,
}

impl Rules {
    /// The ruled lines of a block's style, or `None` without `rule-lines`
    /// or with fewer than one.
    fn of(style: &ComputedStyle, props: &Properties) -> Option<Self> {
        let value = |name: &str| style.value(props, super::builtin(props, name));
        let count = match value("rule-lines") {
            Some(Value::Int(n)) => {
                let lines = usize::try_from(*n).ok().filter(|&n| n > 0)?;
                scaled_lines(lines, space_scale(style, props))
            }
            _ => return None,
        };
        let stroke = match value("rule-stroke") {
            Some(Value::Auto) | None => Some(Stroke::solid(Color::BLACK, Abs::pt(0.5))),
            Some(v) => stroke(v),
        };
        Some(Self {
            count,
            spacing: length(style, props, "rule-spacing").max(Abs::pt(1.0)),
            stroke,
            breakable: matches!(value("rule-breakable"), Some(Value::Bool(true))),
        })
    }
}

/// Whether a block starts a new page (`break-before`).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub enum BreakBefore {
    /// Where it falls: `auto`.
    Auto,
    /// In the next region of the layout container whose child flow holds
    /// it, such as the next column (`column`, SPEC §13.2): where it falls
    /// in the page's own flow.
    Column,
    /// On a new page.
    Page,
    /// On a new odd page, after a blank even one if need be.
    OddPage,
    /// On a new even page, after a blank odd one if need be.
    EvenPage,
    /// On pages of the named master, `page(name)` (SPEC §7.1): the
    /// block's pages are that master's, and a page break comes where the
    /// master changes.
    Named(EcoString),
}

impl BlockBox {
    /// The box of a block of a style, whose border box starts `x` from the
    /// left of the body and is `width` wide.
    pub fn of(style: &ComputedStyle, props: &Properties, span: Span, x: Abs, width: Abs) -> Self {
        // What the style alone decides is read once per style: blocks
        // share their styles, and a typing edit lays out thousands.
        let derived = style.derived(|| Self::of_style(style, props));
        Self {
            span,
            x,
            width,
            ..Self::clone(&derived)
        }
    }

    /// Whether the box is seen where it holds nothing: by a background, a
    /// border, a `min-height` or ruled lines. The leading above its first
    /// line then stands inside it, also at the top of a container.
    pub fn shows(&self) -> bool {
        let Sides {
            top,
            right,
            bottom,
            left,
        } = &self.border;
        self.background.is_some()
            || [top, right, bottom, left].iter().any(|s| s.is_some())
            || self.min_height > Abs::zero()
            || self.rules.is_some()
    }

    /// The box of a block of a style as the Office writers read it, wherever
    /// it stands and however wide it is: a border that draws no line
    /// (`border-color: none`) is none, its room padding.
    pub fn for_office(style: &ComputedStyle, props: &Properties, span: Span) -> Self {
        let mut boxed = Self::of(style, props, span, Abs::zero(), Abs::zero());
        let Sides {
            top,
            right,
            bottom,
            left,
        } = &mut boxed.border;
        let padding = &mut boxed.padding;
        for (stroke, padding) in [
            (top, &mut padding.top),
            (right, &mut padding.right),
            (bottom, &mut padding.bottom),
            (left, &mut padding.left),
        ] {
            if let Some(stroke) = stroke.take_if(|stroke| unseen(stroke)) {
                *padding += stroke.thickness;
            }
        }
        boxed
    }

    /// The lines of the space its content lies over (`display: overlay`,
    /// SPEC §6.3), as a baseline grid from the top of its content: its
    /// ruled lines, or, without any, those of the finest level of its
    /// `background-grid`, which are counted from the top of its border box.
    /// `None` where it lies over none.
    pub(super) fn lines(&self) -> Option<BaselineGrid> {
        if !self.overlay {
            return None;
        }
        if let Some(rules) = &self.rules {
            return Some(BaselineGrid {
                step: rules.spacing,
                offset: Abs::zero(),
            });
        }
        let step = self.squares?;
        let above = self.inset().top.to_pt();
        Some(BaselineGrid {
            step,
            offset: Abs::pt((-above).rem_euclid(step.to_pt())),
        })
    }

    /// The box of a style, with no span and no width: what
    /// [`Self::of`] keeps with the style. It reads built-in properties
    /// only, as [`ComputedStyle::derived`] requires, and nothing of where
    /// the block stands.
    fn of_style(style: &ComputedStyle, props: &Properties) -> Self {
        let (span, x, width) = (Span::detached(), Abs::zero(), Abs::zero());
        let value = |name: &str| style.value(props, super::builtin(props, name));
        let flag = |name: &str| matches!(value(name), Some(Value::Bool(true)));
        let all = value("border").and_then(stroke);
        // A side's `auto` takes `border`'s value, and its `none` removes it.
        let side = |name: &str| match value(name) {
            Some(Value::Auto) | None => all.clone(),
            Some(v) => stroke(v),
        };
        // `border-color` paints the borders there are (D-1641-3): `none`
        // keeps their room without a line.
        let painted = |stroke: Option<Stroke>| {
            let paint = match value("border-color") {
                Some(Value::Color(color)) => *color,
                Some(Value::None) => Color {
                    a: 0,
                    ..Color::BLACK
                },
                _ => return stroke,
            };
            stroke.map(|stroke| Stroke {
                paint: Paint::Solid(paint),
                ..stroke
            })
        };
        let side = |name: &str| painted(side(name));
        Self {
            span,
            x,
            width,
            space_before: length(style, props, "space-before").max(Abs::zero()),
            space_after: length(style, props, "space-after").max(Abs::zero()),
            padding: gutter(
                logical(
                    padding(value("padding")),
                    value("padding-start"),
                    value("padding-end"),
                    value("lang"),
                ),
                hanging(style, props),
            ),
            border: Sides {
                top: side("border-top"),
                right: side("border-right"),
                bottom: side("border-bottom"),
                left: side("border-left"),
            },
            background: match value("background") {
                Some(Value::Color(color)) => Some(Paint::Solid(*color)),
                _ => None,
            },
            radius: radii(value("border-radius")),
            keep_with_next: flag("keep-with-next"),
            keep_together: flag("keep-together"),
            keep_on_spread: flag("keep-on-spread"),
            break_cost: Scalar::new(match value("break-cost") {
                Some(Value::Int(n)) => *n as f64,
                Some(Value::Number(n)) => n.get(),
                _ => 0.0,
            }),
            breakable: !matches!(value("breakable"), Some(Value::Bool(false))),
            break_before: match value("break-before") {
                Some(Value::Keyword(k)) => match k.as_str() {
                    "page" => BreakBefore::Page,
                    "odd-page" => BreakBefore::OddPage,
                    "even-page" => BreakBefore::EvenPage,
                    "column" => BreakBefore::Column,
                    _ => BreakBefore::Auto,
                },
                Some(Value::Call(name, args)) if name.as_str() == "page" => match args.first() {
                    Some(Value::Keyword(master)) => BreakBefore::Named(master.as_str().into()),
                    _ => BreakBefore::Auto,
                },
                _ => BreakBefore::Auto,
            },
            min_height: length(style, props, "min-height").max(Abs::zero()),
            align_content: AlignContent::of(style, props).unwrap_or_default(),
            rules: Rules::of(style, props),
            overlay: matches!(
                value("display"),
                Some(Value::Keyword(k)) if k.as_str() == "overlay"
            ),
            squares: value("background-grid")
                .and_then(|v| GridLevel::list(v).ok())
                .and_then(|levels| levels.first().map(|level| level.spacing)),
            grid_snap: match value("grid-snap") {
                Some(Value::None) => GridSnap::None,
                Some(Value::Keyword(k)) if k.as_str() == "lines" => GridSnap::Lines,
                Some(Value::Keyword(k)) if k.as_str() == "block" => GridSnap::Block,
                Some(Value::Keyword(k)) if k.as_str() == "rows" => GridSnap::Rows,
                Some(Value::Ratio(r)) if r.get() > 0.0 && r.get() <= 1.0 => {
                    GridSnap::Fraction(Scalar::new(r.get()))
                }
                Some(v @ (Value::Int(_) | Value::Number(_))) => {
                    match crate::style::number(v).filter(|&n| n > 0.0 && n <= 1.0) {
                        Some(n) => GridSnap::Fraction(Scalar::new(n)),
                        None => GridSnap::Auto,
                    }
                }
                _ => GridSnap::Auto,
            },
            grid_align: match value("grid-snap-align") {
                Some(Value::Keyword(k)) if k.as_str() == "above" => GridAlign::Above,
                Some(Value::Keyword(k)) if k.as_str() == "centre" => GridAlign::Centre,
                _ => GridAlign::Below,
            },
            // A template's, which no style alone gives
            // ([`crate::layout::flow`]).
            backdrop: None,
            fit: None,
            in_body: false,
            frames: false,
            extend: Extend::of(style, props),
        }
    }

    /// Whether it is the box of a slide (SPEC §11.3): of the block that
    /// asks for the page master the Sequence stage makes for it
    /// ([`crate::pipeline::slides::master_name`]). The boxes around a slide
    /// ask for it too, so a slide's is the innermost.
    pub fn is_slide(&self) -> bool {
        matches!(&self.break_before, BreakBefore::Named(name) if name.starts_with("_slide-"))
    }

    /// The radii of the corners of a slice of its border box `size` large
    /// (SPEC §7.2), in points, fitted to it: only the top corners where the
    /// block `starts` in the slice and the bottom ones where it `ends`
    /// there, as CSS's `box-decoration-break: slice` rounds them.
    /// A ratio is of the slice's shorter side where the slice is the whole
    /// block, and of its width where the block is broken (D-1630-1).
    pub fn radii(&self, size: Size, starts: bool, ends: bool) -> folio_draw::Radii {
        if self.radius.iter().all(Radius::is_zero) {
            return [0.0; 4];
        }
        // A ratio is of the box's shorter side; a block broken across
        // pages takes it of its width, the one side every slice shares, so
        // that its corners are alike on every page (D-1630-1).
        let side = if starts && ends {
            size.width.min(size.height)
        } else {
            size.width
        }
        .max(Abs::zero());
        let mut r = self.radius.map(|r| r.resolve(side).to_pt());
        if !starts {
            r[0] = 0.0;
            r[1] = 0.0;
        }
        if !ends {
            r[2] = 0.0;
            r[3] = 0.0;
        }
        folio_draw::fit_radii(size.width.to_pt(), size.height.to_pt(), r)
    }

    /// How far its content is inset from its border box: its border and
    /// padding on each side.
    pub fn inset(&self) -> Sides<Abs> {
        let thick = |s: &Option<Stroke>| s.as_ref().map_or(Abs::zero(), |s| s.thickness);
        Sides {
            top: self.padding.top + thick(&self.border.top),
            right: self.padding.right + thick(&self.border.right),
            bottom: self.padding.bottom + thick(&self.border.bottom),
            left: self.padding.left + thick(&self.border.left),
        }
    }

    /// The box of a block inside this one: its border box spans this
    /// one's content width.
    pub fn child(&self, style: &ComputedStyle, props: &Properties, span: Span) -> Arc<Self> {
        Self::within(self.content(), style, props, span)
    }

    /// The box of a block in the width `at`, a content box's: where it
    /// starts, from the left of the body, and how wide it is.
    pub(super) fn within(
        at: (Abs, Abs),
        style: &ComputedStyle,
        props: &Properties,
        span: Span,
    ) -> Arc<Self> {
        Arc::new(Self::of(style, props, span, at.0, at.1))
    }

    /// The box of a block in the width `at`, whose `width` sizes it (SPEC
    /// §7.2, D-1632-1): its border box as wide as `width` asks, at most
    /// that width and at least a point, placed in it
    /// by its `align`. `fit` gives the width of its widest line with its
    /// padding and borders, its max-content width, in a width `available`
    /// wide, for `fit-content`; it is called for that alone.
    pub(super) fn fitted_within(
        at: (Abs, Abs),
        style: &ComputedStyle,
        props: &Properties,
        span: Span,
        asked: BlockWidth,
        fit: impl FnOnce(Abs) -> Abs,
    ) -> Arc<Self> {
        let (x, available) = at;
        let asked = match asked {
            BlockWidth::Fit => FitWidth::Content(fit(available)),
            BlockWidth::Length(length) => FitWidth::Length(length),
            BlockWidth::Part(part) => FitWidth::Part(part.to_bits()),
        };
        let value = |name: &str| style.value(props, super::builtin(props, name));
        let rtl = matches!(value("lang"), Some(Value::Str(tag))
            if folio_text::Lang::new(tag).is_some_and(|lang| lang.dir() == folio_text::Dir::Rtl));
        let at = match value("align") {
            Some(Value::Keyword(k)) if k.as_str() == "center" => FitAt::Centre,
            Some(Value::Keyword(k)) if k.as_str() == "end" => {
                if rtl {
                    FitAt::Left
                } else {
                    FitAt::Right
                }
            }
            _ if rtl => FitAt::Right,
            _ => FitAt::Left,
        };
        let fit = Fit {
            asked,
            parent_x: x,
            available,
            at,
        };
        let (x, width) = fit.place(x, available);
        Arc::new(Self {
            fit: Some(fit),
            ..Self::of(style, props, span, x, width)
        })
    }

    /// Whether its `width` is a part of the width around it.
    pub(super) fn takes_part(&self) -> bool {
        matches!(&self.fit, Some(fit) if matches!(fit.asked, FitWidth::Part(_)))
    }

    /// It asking for the width it has, not for the part it is of the width
    /// around it.
    pub(super) fn held(&self) -> Arc<Self> {
        Arc::new(Self {
            fit: self.fit.map(|fit| Fit {
                asked: FitWidth::Length(self.width),
                ..fit
            }),
            ..self.clone()
        })
    }

    /// How much wider than its content the content would be of it and the
    /// blocks around it as wide as their content (`fit-content`), were they
    /// to fill the width there is; `around` is the same of what is around
    /// it.
    pub(super) fn beyond(&self, around: Abs) -> Abs {
        // One in the body's box is as wide whatever is around it.
        let around = if self.in_body { Abs::zero() } else { around };
        match &self.fit {
            None => around,
            Some(fit) => match fit.asked {
                FitWidth::Content(_) => around + (fit.available - self.width),
                FitWidth::Length(_) => Abs::zero(),
                FitWidth::Part(bits) => around * f64::from_bits(bits),
            },
        }
    }

    /// It on a page where its parent's content starts `dx` further right
    /// and is `dw` wider than in the flow (#1649): a block that `width`
    /// sizes placed again in that content as `Fit::place` places it,
    /// any other moved and widened with it.
    pub fn moved(self: &Arc<Self>, dx: Abs, dw: Abs) -> Arc<Self> {
        if dx == Abs::zero() && dw == Abs::zero() {
            return self.clone();
        }
        let (x, width) = match &self.fit {
            Some(fit) => fit.place(fit.parent_x + dx, fit.available + dw),
            None => (self.x + dx, self.width + dw),
        };
        Arc::new(Self {
            x,
            width,
            ..(**self).clone()
        })
    }

    /// Where its content starts, from the left of the body, and how wide
    /// it is: at least a point.
    pub fn content(&self) -> (Abs, Abs) {
        let inset = self.inset();
        (
            self.x + inset.left,
            (self.width - inset.left - inset.right).max(Abs::pt(1.0)),
        )
    }
}

/// How `width` sizes the border box of a block (SPEC §7.2, D-1632-1).
#[derive(Debug, Copy, Clone, PartialEq)]
pub(super) enum BlockWidth {
    /// `fit-content`: as wide as its widest line, up to the width there is.
    Fit,
    /// A length.
    Length(Abs),
    /// A part of the width there is: a ratio, or a number of that width.
    Part(f64),
}

impl BlockWidth {
    /// How `width` sizes a block of `style`; `None` for `auto`, the width
    /// there is, and for a width of zero or below, which the style stage
    /// reports (`style::value::check_property`).
    pub(super) fn of(style: &ComputedStyle, props: &Properties) -> Option<Self> {
        let asked = match style.value(props, super::builtin(props, "width"))? {
            Value::Keyword(k) if k.as_str() == "fit-content" => Self::Fit,
            Value::Length(length) if *length > Abs::zero() => Self::Length(*length),
            Value::Ratio(ratio) if ratio.get() > 0.0 => Self::Part(ratio.get()),
            value => match crate::style::number(value) {
                Some(part) if part > 0.0 => Self::Part(part),
                _ => return None,
            },
        };
        Some(asked)
    }
}

/// The gutter a hanging marker hangs in (SPEC §4.5, D-1332-1):
/// `marker-position: hanging <length>` gives its width, and `hanging`
/// alone [`HANGING_EMS`] of the element's font size. `None` for `auto` and
/// `inside`, and in a language written right to left, whose markers stay
/// in the first line. The gutter is the start of the element's box: its
/// content starts after it, and its first paragraph's marker at its start.
pub fn hanging(style: &ComputedStyle, props: &Properties) -> Option<Abs> {
    let size = || length(style, props, "font-size");
    let rtl = || {
        matches!(style.value(props, super::builtin(props, "lang")), Some(Value::Str(tag))
            if folio_text::Lang::new(tag).is_some_and(|lang| lang.dir() == folio_text::Dir::Rtl))
    };
    match style.value(props, super::builtin(props, "marker-position"))? {
        Value::Keyword(k) if k.as_str() == "hanging" => Some(size() * HANGING_EMS),
        Value::Array(items) => {
            let mut hanging = false;
            let mut gutter = None;
            for item in items {
                match item {
                    Value::Keyword(k) if k.as_str() == "hanging" => hanging = true,
                    Value::Length(l) => gutter = Some((*l).max(Abs::zero())),
                    _ => {}
                }
            }
            hanging.then(|| gutter.unwrap_or_else(|| size() * HANGING_EMS))
        }
        _ => None,
    }
    .filter(|_| !rtl())
}

/// The width of the gutter of `marker-position: hanging` without a
/// length, in ems of the element's font size: as wide as the base
/// stylesheet indents a list (D-1332-2).
pub const HANGING_EMS: f64 = 1.5;

/// The value of a length property, or zero.
pub(super) fn length(style: &ComputedStyle, props: &Properties, name: &str) -> Abs {
    match style.value(props, super::builtin(props, name)) {
        Some(Value::Length(abs)) => *abs,
        _ => Abs::zero(),
    }
}

/// A corner's radius as `border-radius` gives it (SPEC §7.2): a length,
/// or a ratio of the shorter side of the box it rounds (D-1630-1).
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Hash)]
pub struct Radius {
    /// The length.
    pub length: Abs,
    /// The ratio of the box's shorter side.
    pub ratio: Ratio,
}

impl Radius {
    /// Whether it rounds nothing.
    pub fn is_zero(&self) -> bool {
        self.length <= Abs::zero() && self.ratio.get() <= 0.0
    }

    /// Its length in a box whose shorter side is `side`.
    pub fn resolve(&self, side: Abs) -> Abs {
        (self.length + self.ratio.of(side)).max(Abs::zero())
    }
}

/// `border-radius`: one radius for every corner, or two to four in CSS
/// order (top-left and bottom-right, then top-right and bottom-left;
/// top-left, top-right and bottom-left, bottom-right; each corner from
/// the top-left, clockwise). Negative radii count as zero.
pub(crate) fn radii(value: Option<&Value>) -> [Radius; 4] {
    let one = |v: &Value| match v {
        Value::Length(l) => Radius {
            length: (*l).max(Abs::zero()),
            ratio: Ratio::zero(),
        },
        Value::Ratio(r) => Radius {
            length: Abs::zero(),
            ratio: Ratio::new(r.get().max(0.0)),
        },
        _ => Radius::default(),
    };
    let items: Vec<Radius> = match value {
        Some(Value::Array(items)) => items.iter().map(one).collect(),
        Some(v) => vec![one(v)],
        None => Vec::new(),
    };
    match items.as_slice() {
        [] => [Radius::default(); 4],
        [a] => [*a; 4],
        [a, b] => [*a, *b, *a, *b],
        [a, b, c] => [*a, *b, *c, *b],
        [a, b, c, d, ..] => [*a, *b, *c, *d],
    }
}

/// `padding`: one length for every side, or two to four in CSS order
/// (vertical and horizontal; top, horizontal and bottom; top, right,
/// bottom and left). Negative lengths count as zero.
pub(crate) fn padding(value: Option<&Value>) -> Sides<Abs> {
    let lengths: Vec<Abs> = match value {
        Some(Value::Length(l)) => vec![*l],
        Some(Value::Array(items)) => items
            .iter()
            .map(|v| match v {
                Value::Length(l) => *l,
                _ => Abs::zero(),
            })
            .collect(),
        _ => Vec::new(),
    };
    let l: Vec<Abs> = lengths.into_iter().map(|l| l.max(Abs::zero())).collect();
    let (top, right, bottom, left) = match l.as_slice() {
        [] => Default::default(),
        [a] => (*a, *a, *a, *a),
        [v, h] => (*v, *h, *v, *h),
        [t, h, b] => (*t, *h, *b, *h),
        [t, r, b, left, ..] => (*t, *r, *b, *left),
    };
    Sides {
        top,
        right,
        bottom,
        left,
    }
}

/// The sides of `padding` with `padding-start` and `padding-end` where
/// they are lengths: start is the left in a language written left to right
/// and the right in one written right to left, by the block's `lang`
/// (D-733-1, D-733-3). Negative lengths count as zero.
pub(crate) fn logical(
    mut sides: Sides<Abs>,
    start: Option<&Value>,
    end: Option<&Value>,
    lang: Option<&Value>,
) -> Sides<Abs> {
    // Most blocks set neither side: the language, which is parsed, is
    // read only for those that do.
    let length = |v: Option<&Value>| matches!(v, Some(Value::Length(_)));
    if !length(start) && !length(end) {
        return sides;
    }
    let rtl = matches!(lang, Some(Value::Str(tag))
        if folio_text::Lang::new(tag).is_some_and(|lang| lang.dir() == folio_text::Dir::Rtl));
    let (start_side, end_side) = if rtl {
        (&mut sides.right, &mut sides.left)
    } else {
        (&mut sides.left, &mut sides.right)
    };
    if let Some(Value::Length(l)) = start {
        *start_side = (*l).max(Abs::zero());
    }
    if let Some(Value::Length(l)) = end {
        *end_side = (*l).max(Abs::zero());
    }
    sides
}

/// Whether a border draws no line, only keeping its room (`border-color:
/// none`).
pub(super) fn unseen(stroke: &Stroke) -> bool {
    matches!(stroke.paint, Paint::Solid(color) if color.a == 0)
}

/// `sides` with the gutter of a hanging marker added at the start of the
/// block's lines (SPEC §4.5), the left: only text written left to right
/// hangs its markers ([`hanging`]).
fn gutter(mut sides: Sides<Abs>, gutter: Option<Abs>) -> Sides<Abs> {
    if let Some(gutter) = gutter {
        sides.left += gutter;
    }
    sides
}

/// The word of a keyword or string.
fn item_word(value: &Value) -> &str {
    match value {
        Value::Keyword(k) => k.as_str(),
        Value::Str(s) => s.as_str(),
        _ => "",
    }
}

/// A border from its value: a thickness, a style keyword (`solid`,
/// `dashed`, `dotted`, `none`) and a colour, in any order and each
/// optional (`1.5pt solid $accent`). A thickness alone is solid black; a
/// colour or style alone is a point thick. `None` for no border.
pub fn stroke(value: &Value) -> Option<Stroke> {
    let items: &[Value] = match value {
        Value::Array(items) => items,
        Value::None | Value::Auto => return None,
        single => std::slice::from_ref(single),
    };
    let mut thickness = None;
    let mut color = None;
    let mut style = "solid";
    for item in items {
        match item {
            Value::Length(l) => thickness = Some(*l),
            Value::Color(c) => color = Some(*c),
            // Content writes the style as a string (SPEC §4.2).
            Value::Keyword(_) | Value::Str(_) => match item_word(item) {
                "none" | "hidden" => return None,
                "dashed" => style = "dashed",
                "dotted" => style = "dotted",
                _ => style = "solid",
            },
            Value::None => return None,
            _ => {}
        }
    }
    let thickness = thickness.unwrap_or(Abs::pt(1.0));
    if thickness <= Abs::zero() {
        return None;
    }
    let mut stroke = Stroke::solid(color.unwrap_or(Color::BLACK), thickness);
    match style {
        "dashed" => {
            stroke.dash = Some(Dash {
                array: [thickness * 3.0, thickness * 2.0].into_iter().collect(),
                phase: Abs::zero(),
            });
        }
        "dotted" => {
            stroke.cap = LineCap::Round;
            stroke.dash = Some(Dash {
                array: [Abs::zero(), thickness * 2.0].into_iter().collect(),
                phase: Abs::zero(),
            });
        }
        _ => {}
    }
    Some(stroke)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ecow::EcoVec;
    use folio_component::Name;

    /// An A4 master with margins of 10mm at the top, 20mm at the bottom,
    /// 30mm inside and 15mm outside.
    fn a4() -> PageMaster {
        let size = Size::new(Abs::mm(210.0), Abs::mm(297.0));
        PageMaster {
            size,
            body: Rect::new(
                Point::new(Abs::mm(30.0), Abs::mm(10.0)),
                Size::new(Abs::mm(165.0), Abs::mm(267.0)),
            ),
            far: Abs::mm(15.0),
            inner_right: false,
            margin_column: None,
            grid: None,
            note_grid: None,
            background: None,
            body_area: None,
        }
    }

    #[test]
    fn a_margin_column_stands_beside_the_body_and_never_over_it() {
        let mut master = a4();
        master.margin_column = Some(MarginColumn {
            outer: true,
            width: Abs::mm(10.0),
            gap: Abs::mm(3.0),
        });
        let column = master.margin_column().unwrap();
        assert_eq!(column.origin.x, Abs::mm(198.0));
        assert_eq!(column.size.width, Abs::mm(10.0));
        assert_eq!(column.size.height, master.body.size.height);
        // An inner column too wide for the inner margin of 30mm is cut at
        // the page's edge.
        master.margin_column = Some(MarginColumn {
            outer: false,
            width: Abs::mm(40.0),
            gap: Abs::mm(5.0),
        });
        let column = master.margin_column().unwrap();
        assert_eq!(column.origin.x, Abs::zero());
        assert!((column.size.width - Abs::mm(25.0)).to_pt().abs() < 1e-9);
    }

    #[test]
    fn regions_surround_the_body() {
        let master = a4();
        let rect = |r: Rect| {
            [r.origin.x, r.origin.y, r.size.width, r.size.height]
                .map(|a| (a.to_pt() / Abs::mm(1.0).to_pt() * 1e6).round() / 1e6)
        };
        assert_eq!(rect(master.region(Region::Body)), rect(master.body));
        assert_eq!(
            rect(master.region(Region::Header)),
            [30.0, 0.0, 165.0, 10.0]
        );
        assert_eq!(
            rect(master.region(Region::Footer)),
            [30.0, 277.0, 165.0, 20.0]
        );
        assert_eq!(
            rect(master.region(Region::MarginInner)),
            [0.0, 10.0, 30.0, 267.0]
        );
        assert_eq!(
            rect(master.region(Region::MarginOuter)),
            [195.0, 10.0, 15.0, 267.0]
        );
    }

    #[test]
    fn mirroring_swaps_inner_and_outer() {
        let master = a4();
        let left = master.mirrored();
        let rect = |r: Rect| {
            [r.origin.x, r.origin.y, r.size.width, r.size.height]
                .map(|a| (a.to_pt() / Abs::mm(1.0).to_pt() * 1e6).round() / 1e6)
        };
        assert!(left.inner_right);
        assert_eq!(left.body.size, master.body.size);
        assert_eq!(rect(left.region(Region::Body)), [15.0, 10.0, 165.0, 267.0]);
        assert_eq!(
            rect(left.region(Region::MarginInner)),
            [180.0, 10.0, 30.0, 267.0]
        );
        assert_eq!(
            rect(left.region(Region::MarginOuter)),
            [0.0, 10.0, 15.0, 267.0]
        );
        assert_eq!(rect(left.region(Region::Header)), [15.0, 0.0, 165.0, 10.0]);
        assert_eq!(left.mirrored(), master);
    }

    #[test]
    fn logical_padding_follows_the_language() {
        let pt = |v: f64| Value::Length(Abs::pt(v));
        let arr = |v: &[f64]| Value::Array(v.iter().map(|&x| pt(x)).collect::<EcoVec<_>>());
        let base = padding(Some(&arr(&[1.0, 2.0, 3.0, 4.0])));
        let start = pt(9.0);
        let he = Value::Str("he".into());
        let en = Value::Str("en-GB".into());
        // Left to right: start is the left.
        let p = logical(base.clone(), Some(&start), None, Some(&en));
        assert_eq!((p.left, p.right), (Abs::pt(9.0), Abs::pt(2.0)));
        let p = logical(base.clone(), Some(&start), None, None);
        assert_eq!((p.left, p.right), (Abs::pt(9.0), Abs::pt(2.0)));
        // Right to left: start is the right, end the left.
        let p = logical(base.clone(), Some(&start), Some(&pt(5.0)), Some(&he));
        assert_eq!((p.left, p.right), (Abs::pt(5.0), Abs::pt(9.0)));
        // `auto` keeps `padding`'s sides.
        let p = logical(
            base.clone(),
            Some(&Value::Auto),
            Some(&Value::Auto),
            Some(&he),
        );
        assert_eq!(p, base);
    }

    #[test]
    fn radii_in_css_order_and_by_slice() {
        let pt = |v: f64| Value::Length(Abs::pt(v));
        let arr = |v: &[Value]| Value::Array(v.iter().cloned().collect::<EcoVec<_>>());
        let len = |r: &Radius| r.length.to_pt();
        let r = radii(Some(&arr(&[pt(1.0), pt(2.0)])));
        assert_eq!(r.map(|r| len(&r)), [1.0, 2.0, 1.0, 2.0]);
        let r = radii(Some(&arr(&[pt(1.0), pt(2.0), pt(3.0)])));
        assert_eq!(r.map(|r| len(&r)), [1.0, 2.0, 3.0, 2.0]);
        assert_eq!(radii(None), [Radius::default(); 4]);
        // A ratio is of the shorter side: 50% of a box 20pt tall is 10pt.
        let pill = BlockBox {
            radius: radii(Some(&Value::Ratio(Ratio::new(0.5)))),
            span: Span::detached(),
            x: Abs::zero(),
            width: Abs::pt(100.0),
            space_before: Abs::zero(),
            space_after: Abs::zero(),
            padding: Sides::default(),
            border: Sides::default(),
            background: None,
            keep_with_next: false,
            keep_together: false,
            keep_on_spread: false,
            break_cost: Scalar::new(0.0),
            breakable: true,
            break_before: BreakBefore::Auto,
            min_height: Abs::zero(),
            align_content: AlignContent::Start,
            rules: None,
            overlay: false,
            squares: None,
            extend: Extend::None,
            grid_snap: GridSnap::Auto,
            grid_align: GridAlign::Below,
            backdrop: None,
            fit: None,
            in_body: false,
            frames: false,
        };
        let size = Size::new(Abs::pt(100.0), Abs::pt(20.0));
        assert_eq!(pill.radii(size, true, true), [10.0; 4]);
        // A slice continued from the page before has no top corners, and
        // one that goes on has no bottom ones. A broken block takes its
        // ratio of its width, fitted to the slice.
        let tall = Size::new(Abs::pt(100.0), Abs::pt(400.0));
        assert_eq!(pill.radii(tall, false, true), [0.0, 0.0, 50.0, 50.0]);
        assert_eq!(pill.radii(tall, true, false), [50.0, 50.0, 0.0, 0.0]);
        let short = Size::new(Abs::pt(100.0), Abs::pt(30.0));
        assert_eq!(pill.radii(short, true, false), [30.0, 30.0, 0.0, 0.0]);
    }

    #[test]
    fn padding_in_css_order() {
        let pt = |v: f64| Value::Length(Abs::pt(v));
        let arr = |v: &[f64]| Value::Array(v.iter().map(|&x| pt(x)).collect::<EcoVec<_>>());
        let p = padding(Some(&pt(2.0)));
        assert_eq!((p.top, p.left), (Abs::pt(2.0), Abs::pt(2.0)));
        let p = padding(Some(&arr(&[1.0, 2.0])));
        assert_eq!(
            (p.top, p.right, p.bottom, p.left),
            (Abs::pt(1.0), Abs::pt(2.0), Abs::pt(1.0), Abs::pt(2.0))
        );
        let p = padding(Some(&arr(&[1.0, 2.0, 3.0])));
        assert_eq!((p.bottom, p.left), (Abs::pt(3.0), Abs::pt(2.0)));
        let p = padding(Some(&arr(&[1.0, 2.0, 3.0, 4.0])));
        assert_eq!(p.left, Abs::pt(4.0));
        assert_eq!(padding(None), Sides::default());
    }

    #[test]
    fn borders_from_values() {
        let kw = |w: &str| Value::Keyword(Name::new(w).unwrap());
        let red = Color::rgb(255, 0, 0);
        let s = stroke(&Value::Array(EcoVec::from([
            Value::Length(Abs::pt(1.5)),
            kw("dashed"),
            Value::Color(red),
        ])))
        .unwrap();
        assert_eq!(s.thickness, Abs::pt(1.5));
        assert_eq!(s.paint, Paint::Solid(red));
        assert!(s.dash.is_some());
        let s = stroke(&Value::Length(Abs::pt(2.0))).unwrap();
        assert_eq!(s.paint, Paint::Solid(Color::BLACK));
        assert!(s.dash.is_none());
        assert_eq!(stroke(&kw("none")), None);
        assert_eq!(stroke(&Value::None), None);
        assert_eq!(stroke(&Value::Length(Abs::zero())), None);
    }
}
