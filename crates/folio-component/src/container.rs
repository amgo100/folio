//! Layout containers (SPEC §3.3): the extension point through which a
//! component lays out a child flow into regions, breaking it across pages,
//! as a column set does.
//!
//! A component declares each container with the property that opens it
//! ([`ContainerDecl`]) and gives the container itself through
//! [`Component::layout_container`](crate::Component::layout_container).
//! Where an element's computed value of that property is not the
//! property's initial value, the core lays the element's content out as a
//! [`ChildFlow`] and hands it to the container with the regions it may
//! fill. The container lays the flow out by calling back into the core
//! through [`LayoutCx`], and returns the fragment for the region with,
//! when the flow continues, a [`ContainerState`] to resume from in the
//! next. The state is part of the layout part of the flow state (§2.3),
//! so it holds positions and small data only.
//!
//! # Stability
//!
//! This interface is frozen for interface version 1
//! ([`INTERFACE_VERSION`](crate::INTERFACE_VERSION), `folio-component =
//! "1"`, SPEC §3.5). Within it, changes are additive only, and a container
//! written against version 1 keeps building and laying out the same:
//!
//! - A new method of [`LayoutContainer`] or [`LayoutCx`] comes with a
//!   default. Of [`LayoutCx`], only `flow_into`, `measure` and `value` are
//!   required, and the core is the only implementor outside tests.
//! - Every type of this module is `#[non_exhaustive]` and built with
//!   constructors, so a new field or variant comes with them.
//!   [`ContainerResult::Break`] is the exception: containers build it with
//!   its two fields, so it gains none, and anything more comes as a new
//!   variant.
//! - What the core gives a container in version 1 it keeps giving:
//!   [`Regions::exclusions`] stays empty and the core reads only the edges
//!   of [`FloatArea`]s. A later version that fills the one or places floats
//!   by the strips' places does so for a container that asks, through a
//!   method with a default.
//! - [`Value`] and the drawing types a container puts in fragments belong
//!   to the whole component interface (SPEC §3.2): match a [`Value`] with a
//!   wildcard arm.
//!
//! # Example
//!
//! A container that sets its child flow in two columns side by side, each
//! as wide as half the region less a gap, and breaks where the second is
//! full. Each call of [`LayoutCx::flow_into`] takes a size of its own, so
//! columns of unequal widths need nothing more than other sizes.
//!
//! ```
//! use folio_component::{
//!     Abs, ChildFlow, ContainerResult, ContainerState, Fragment, LayoutContainer, LayoutCx,
//!     Point, Regions, Size, Value,
//! };
//!
//! struct TwoColumns;
//!
//! impl LayoutContainer for TwoColumns {
//!     fn layout(
//!         &self,
//!         flow: &ChildFlow,
//!         regions: &Regions,
//!         resume: Option<&ContainerState>,
//!         cx: &mut dyn LayoutCx,
//!     ) -> ContainerResult {
//!         // The gap from the element's own property, as a component reads
//!         // its properties: unqualified.
//!         let gap = match cx.value(flow, "gap") {
//!             Some(Value::Length(gap)) => gap.max(Abs::zero()),
//!             _ => Abs::pt(12.0),
//!         };
//!         let column = ((regions.size.width - gap) / 2.0).max(Abs::zero());
//!         let size = Size::new(column, regions.size.height);
//!         let mut at = resume.and_then(|state| state.positions.first().cloned());
//!         let mut fragment = Fragment::new(Size::new(regions.size.width, Abs::zero()))
//!             .with_location(flow.location);
//!         for i in 0..2 {
//!             // A fresh region must take something: the first column then
//!             // takes at least the flow's first line or block.
//!             let force = regions.must_progress && i == 0;
//!             let piece = cx.flow_into(flow, at.as_ref(), size, force);
//!             if piece.empty {
//!                 // Nothing fits in a region that need not take it: the
//!                 // core moves the container to the next.
//!                 if fragment.items.is_empty() {
//!                     return ContainerResult::NoFit;
//!                 }
//!                 break;
//!             }
//!             fragment.size.height = fragment.size.height.max(piece.fragment.size.height);
//!             fragment.push_fragment(Point::new((column + gap) * i as f64, Abs::zero()), piece.fragment);
//!             at = piece.next;
//!             if at.is_none() {
//!                 return ContainerResult::Done(fragment);
//!             }
//!         }
//!         match at {
//!             Some(next) => ContainerResult::Break {
//!                 fragment,
//!                 resume: ContainerState::new([next].into_iter().collect(), Default::default()),
//!             },
//!             None => ContainerResult::Done(fragment),
//!         }
//!     }
//! }
//! #
//! # // A stand-in for the core: a flow of five lines 10pt tall.
//! # use folio_component::{FlowPiece, FlowPosition, IntrinsicSizes, Location};
//! # struct Lines;
//! # impl LayoutCx for Lines {
//! #     fn flow_into(&mut self, _: &ChildFlow, from: Option<&FlowPosition>, size: Size, _: bool) -> FlowPiece {
//! #         let start = from.map_or(0, |p| p.code[0]);
//! #         let fits = (size.height.to_pt() / 10.0) as u64;
//! #         let end = (start + fits).min(5);
//! #         let height = Abs::pt(10.0 * (end - start) as f64);
//! #         let mut part = Fragment::new(Size::new(size.width, height));
//! #         if end > start { part.push_fragment(Point::default(), Fragment::new(Size::new(size.width, height))); }
//! #         let next = (end < 5).then(|| FlowPosition::new([end].into_iter().collect()));
//! #         FlowPiece::new(part, next, end == start)
//! #     }
//! #     fn measure(&mut self, _: &ChildFlow) -> IntrinsicSizes { IntrinsicSizes::default() }
//! #     fn value(&self, _: &ChildFlow, _: &str) -> Option<Value> { None }
//! # }
//! # let flow = ChildFlow::new(Location::DETACHED, Value::Int(2), 0);
//! # let regions = Regions::new(Size::new(Abs::pt(212.0), Abs::pt(20.0)), Abs::pt(100.0), true);
//! # let first = TwoColumns.layout(&flow, &regions, None, &mut Lines);
//! # let ContainerResult::Break { resume, .. } = first else { panic!("{first:?}") };
//! # let next = TwoColumns.layout(&flow, &regions, Some(&resume), &mut Lines);
//! # assert!(matches!(next, ContainerResult::Done(_)), "{next:?}");
//! ```

use ecow::EcoVec;

use crate::fragment::Fragment;
use crate::geom::{Abs, Size};
use crate::names::Name;
use crate::text::Location;
use crate::value::Value;

/// A layout container: the layout of a child flow into regions (SPEC §3.3).
///
/// A container is pure: what it returns depends only on what it is given
/// and on what [`LayoutCx`] answers, so that the core can memoise its
/// pages (SPEC §3.5).
pub trait LayoutContainer: Send + Sync {
    /// The minimum and maximum widths of the container's content, for its
    /// use inside `auto` table tracks (SPEC §7.4). A container that keeps
    /// the default takes the widths of its child flow laid out as one
    /// column.
    fn measure(&self, flow: &ChildFlow, cx: &mut dyn LayoutCx) -> IntrinsicSizes {
        cx.measure(flow)
    }

    /// Lays out `flow` into `regions`, from the start of the flow or from
    /// where the container broke it in the region before (`resume`).
    fn layout(
        &self,
        flow: &ChildFlow,
        regions: &Regions,
        resume: Option<&ContainerState>,
        cx: &mut dyn LayoutCx,
    ) -> ContainerResult;

    /// The float areas the container offers in the region of `regions`,
    /// beside the top and foot of the page's body (SPEC §3.3, §7.5), such
    /// as the top and foot of each column of a column set. `cx` answers
    /// [`LayoutCx::value`], so that the areas can stand where the
    /// container's own properties put its columns; nothing is laid out
    /// here. In this version the core reads the edges the areas stand at:
    /// a float of the child flow with `float-area: container` stands at the
    /// top or foot of the region [`LayoutCx::flow_into`] fills where it is
    /// anchored, where an area stands at that edge, at that region's width,
    /// and the region is that much shorter for the flow. The default offers
    /// none, so the child flow's floats go to the page's float areas
    /// (D-1121-1).
    fn float_areas(
        &self,
        flow: &ChildFlow,
        regions: &Regions,
        cx: &dyn LayoutCx,
    ) -> EcoVec<FloatArea> {
        let _ = (flow, regions, cx);
        EcoVec::new()
    }

    /// The width the container sets the blocks of `flow` at in a region
    /// `width` wide, where it sets them all at one width, such as the
    /// columns of a column set. The core breaks the flow's paragraphs at it
    /// when it builds the flow, before any region is laid out, so that the
    /// lines it counts there are those the regions take, as the empty
    /// lines of an answer's space below its content are (SPEC §6.3,
    /// #1679), and sizes the flow's tables at it (SPEC §7.4, D-1955-1),
    /// which are as wide as `width` otherwise. `cx` answers [`LayoutCx::value`] only. The default, `None`,
    /// breaks them at `width`; a width that is not narrower than `width`
    /// is read as `None`. Added under interface version 1.
    fn flow_width(&self, flow: &ChildFlow, width: Abs, cx: &dyn LayoutCx) -> Option<Abs> {
        let _ = (flow, width, cx);
        None
    }
}

/// A float area a layout container offers (SPEC §3.3, §7.5): a strip at
/// the top or foot of its region, from `x` and `width` wide, from the left
/// of the region, within it. In version 1 the core reads only its edge
/// and sets a float at the width of the region [`LayoutCx::flow_into`]
/// fills; give the strip's true place all the same.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct FloatArea {
    /// Where the strip starts, from the left of the region.
    pub x: Abs,
    /// How wide it is.
    pub width: Abs,
    /// Whether it stands at the region's top or foot.
    pub edge: FloatEdge,
}

impl FloatArea {
    /// A strip `width` wide from `x`, at `edge` of the region.
    pub fn new(x: Abs, width: Abs, edge: FloatEdge) -> Self {
        Self { x, width, edge }
    }
}

/// The edge of a region a [`FloatArea`] stands at.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum FloatEdge {
    /// The top of the region.
    Top,
    /// The foot of the region.
    Bottom,
}

/// A declaration of a layout container (SPEC §3.2): its name, and the
/// component's property whose value opens it on an element. The container
/// opens where an element's computed value of the property is not the
/// property's initial value, as `columns: 2` opens a column set.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct ContainerDecl {
    /// The container's name, unique within the component.
    pub name: Name,
    /// The name of the component's property that opens it.
    pub trigger: Name,
    /// How the Word and PowerPoint writers set what it lays out, where it
    /// is a set of columns they can write natively (SPEC §3.2, §11):
    /// `None` for a container they write as one column.
    pub office_columns: Option<OfficeColumns>,
}

impl ContainerDecl {
    /// A container named `name`, opened by the component's property
    /// `trigger`, which the Office writers write as one column.
    pub fn new(name: Name, trigger: Name) -> Self {
        Self {
            name,
            trigger,
            office_columns: None,
        }
    }

    /// The container, which the Office writers write as the columns that
    /// `columns` names (SPEC §11.2, §11.3).
    pub fn with_office_columns(mut self, columns: OfficeColumns) -> Self {
        self.office_columns = Some(columns);
        self
    }
}

/// How the Word and PowerPoint writers set a container's content as
/// columns of their own (SPEC §3.2, §11.2, §11.3): Word as a section's
/// columns (`w:cols`), PowerPoint as a text body's (`numCol`, `spcCol`).
/// Each field names one of the component's properties, whose computed
/// value on the element the writers read; the core names no component's
/// properties itself (#1558).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct OfficeColumns {
    /// The property that gives the number of columns, an integer: fewer
    /// than two is one column.
    pub count: Name,
    /// The property that gives the space between two columns, a length;
    /// any other value, or none named, is the element's font size.
    pub gap: Option<Name>,
    /// The property that draws a rule between columns where it is not
    /// `none`.
    pub rule: Option<Name>,
    /// The property whose keyword `all` makes a block inside the columns
    /// span them, as one column across their width.
    pub span: Option<Name>,
    /// The property and its keyword (`auto` also matching the value `auto`)
    /// that fill the columns in order, each to its foot, rather than
    /// evenly.
    pub in_order: Option<(Name, Name)>,
    /// Values the writers cannot express, each a property and its keyword
    /// (`auto` also matching the value `auto`): an element that takes one
    /// is listed in the export report.
    pub unexpressed: EcoVec<(Name, Name)>,
}

impl OfficeColumns {
    /// Columns counted by the property `count`, with no gap, rule or
    /// spanning property, and nothing the writers cannot express.
    pub fn new(count: Name) -> Self {
        Self {
            count,
            gap: None,
            rule: None,
            span: None,
            in_order: None,
            unexpressed: EcoVec::new(),
        }
    }

    /// The columns with the space between them given by `gap`.
    pub fn with_gap(mut self, gap: Name) -> Self {
        self.gap = Some(gap);
        self
    }

    /// The columns with a rule between them where `rule` is not `none`.
    pub fn with_rule(mut self, rule: Name) -> Self {
        self.rule = Some(rule);
        self
    }

    /// The columns, which a block spans where its `span` is `all`.
    pub fn with_span(mut self, span: Name) -> Self {
        self.span = Some(span);
        self
    }

    /// The columns, filled in order where `property` is `keyword`, and
    /// evenly otherwise.
    pub fn with_in_order(mut self, property: Name, keyword: Name) -> Self {
        self.in_order = Some((property, keyword));
        self
    }

    /// The columns, with `keyword` of `property` listed in the export
    /// report as what the writers cannot express.
    pub fn with_unexpressed(mut self, property: Name, keyword: Name) -> Self {
        self.unexpressed.push((property, keyword));
        self
    }

    /// Every property the mapping names.
    pub fn properties(&self) -> impl Iterator<Item = &Name> {
        std::iter::once(&self.count)
            .chain(&self.gap)
            .chain(&self.rule)
            .chain(&self.span)
            .chain(self.in_order.iter().map(|(p, _)| p))
            .chain(self.unexpressed.iter().map(|(p, _)| p))
    }
}

/// The flow a container lays out: the content of the element instance it
/// was opened on, which the core holds and lays out on the container's
/// behalf through [`LayoutCx`].
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct ChildFlow {
    /// The element instance the container lays out (SPEC §2.3). The
    /// container names it on every box it returns for the instance, with
    /// [`Fragment::with_location`].
    pub location: Location,
    /// The computed value of the property that opened the container.
    pub trigger: Value,
    /// Which flow of the build this is, for the core: a container passes
    /// it back unchanged.
    pub id: u64,
}

impl ChildFlow {
    /// The child flow `id` of the instance at `location`, opened by the
    /// trigger value `trigger`. The core makes child flows; a container
    /// makes one only in its tests.
    pub fn new(location: Location, trigger: Value, id: u64) -> Self {
        Self {
            location,
            trigger,
            id,
        }
    }
}

/// The regions a container may fill (SPEC §3.3): the first, where the
/// container starts, and the height of a fresh region after it, which the
/// core gives when the container breaks.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Regions {
    /// The size of the region the container starts in: its width, and the
    /// height left in it below the content before the container.
    pub size: Size,
    /// The height of a fresh region of the same width, such as the body of
    /// the next page.
    pub full: Abs,
    /// The parts of the region that content must keep out of, from its
    /// top-left corner: always empty in version 1, as the core places a
    /// container's floats inside the regions [`LayoutCx::flow_into`] fills
    /// (SPEC §3.3, §7.5). A later version gives exclusions only to a
    /// container that asks for them.
    pub exclusions: EcoVec<crate::geom::Rect>,
    /// The distance between the lines of the baseline grid, when the region
    /// has one (SPEC §7.3). The core sets the child flow's lines on it in
    /// every region of this width that [`LayoutCx::flow_into`] fills, so
    /// regions side by side, such as columns, keep their baselines level
    /// with each other and with the page's body.
    pub baseline_grid: Option<Abs>,
    /// Where the first line of the baseline grid stands below the region's
    /// top: from zero up to the grid's step, and zero without a grid.
    pub grid_offset: Abs,
    /// Whether the region is fresh and empty, so that the container must
    /// place at least a line or a block in it, overflowing it if need be,
    /// rather than return [`ContainerResult::NoFit`].
    pub must_progress: bool,
}

impl Regions {
    /// A first region of `size`, and fresh regions `full` high after it,
    /// without exclusions or a baseline grid.
    pub fn new(size: Size, full: Abs, must_progress: bool) -> Self {
        Self {
            size,
            full,
            exclusions: EcoVec::new(),
            baseline_grid: None,
            grid_offset: Abs::zero(),
            must_progress,
        }
    }

    /// The regions with a baseline grid of `step`, whose first line stands
    /// `offset` below the region's top (SPEC §7.3).
    pub fn with_grid(mut self, step: Abs, offset: Abs) -> Self {
        self.baseline_grid = Some(step);
        self.grid_offset = offset;
        self
    }
}

/// The minimum and maximum widths of content.
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct IntrinsicSizes {
    /// The narrowest width the content can take without overflowing: its
    /// widest unbreakable part.
    pub min: Abs,
    /// The width the content takes when nothing breaks it.
    pub max: Abs,
}

impl IntrinsicSizes {
    /// Widths from `min` to `max`.
    pub fn new(min: Abs, max: Abs) -> Self {
        Self { min, max }
    }
}

/// What a container's layout of a region gives.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum ContainerResult {
    /// The flow ends in the region: the fragment holds the rest of it.
    Done(Fragment),
    /// The flow continues in the next region, from `resume`. Containers
    /// build it with its two fields, so it gains no field within version 1
    /// (see the module's Stability).
    Break {
        /// What the container places in this region.
        fragment: Fragment,
        /// Where it continues.
        resume: ContainerState,
    },
    /// Nothing fits in the region: the core moves the container to the
    /// next one, as it does an unbreakable block. On a region with
    /// [`Regions::must_progress`] this is a conformance failure, which the
    /// core recovers from with a diagnostic (SPEC §3.3).
    NoFit,
}

/// Where a container continues in the next region (SPEC §3.3). It is
/// `Eq`, hashes stably and holds positions and small data only, never
/// fragments: it is part of the layout part of the flow state (§2.3), so
/// two layouts that reach equal states break the rest alike.
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct ContainerState {
    /// Positions in the child flow, such as where each column continues.
    pub positions: EcoVec<FlowPosition>,
    /// Small data of the container's own.
    pub data: EcoVec<i64>,
}

impl ContainerState {
    /// A state of positions and data.
    pub fn new(positions: EcoVec<FlowPosition>, data: EcoVec<i64>) -> Self {
        Self { positions, data }
    }
}

/// A position in a child flow, as the core gives it ([`FlowPiece::next`]):
/// opaque to a container, which keeps it in its state and passes it back.
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct FlowPosition {
    /// The core's encoding of the position.
    pub code: EcoVec<u64>,
}

impl FlowPosition {
    /// A position of the core's encoding.
    pub fn new(code: EcoVec<u64>) -> Self {
        Self { code }
    }
}

/// A way to make a part of a child flow taller, as the core gives it
/// ([`LayoutCx::stretches`]), which a container passes back
/// ([`LayoutCx::flow_stretched`]).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct FlowStretch {
    /// The core's encoding of the way, opaque to a container.
    pub code: EcoVec<u64>,
    /// How wide the space between two blocks is that it widens, or `None`
    /// where it sets a paragraph a line longer: a container that asks for
    /// the ways of several parts of a flow ranks them by it.
    pub space: Option<Abs>,
}

impl FlowStretch {
    /// A way of the core's encoding, which widens a space `space` wide or
    /// sets a paragraph longer.
    pub fn new(code: EcoVec<u64>, space: Option<Abs>) -> Self {
        Self { code, space }
    }
}

/// A part of a child flow laid out into a region ([`LayoutCx::flow_into`]).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct FlowPiece {
    /// The part, as a box as wide as the region and as tall as its
    /// content, or as the region where notes stand at its foot, with its
    /// baselines. A region that continues the flow drops the spaces and
    /// leading before its first leaf, as a page's top does, and the core
    /// sets those of the flow's start that collapse with the spaces before
    /// the container outside its regions, so parts side by side start
    /// level. The notes anchored in it, where the region has a footnote
    /// area, are set at its foot, each drawn inside the box of the
    /// paragraph that anchors it, as a page's are. Place it unchanged, as a
    /// group of the container's fragment ([`Fragment::push_fragment`]),
    /// its size and items as they are: the core finds the part by them, for
    /// its lines, baselines, floats and notes. To decorate or clip it, wrap
    /// it in a fragment of its own.
    pub fragment: Fragment,
    /// Where the flow continues, or `None` where it ends in the region.
    pub next: Option<FlowPosition>,
    /// Whether the part placed nothing: the region could take not even the
    /// flow's first line or block.
    pub empty: bool,
    /// What the break that ends the part costs, from the page builder's
    /// penalties (widows, orphans, broken keeps, a heading at the region's
    /// foot); zero where the flow ends in the region or a break is forced
    /// there (SPEC §3.3, D-1125-1).
    pub cost: f64,
    /// The height of the part's last line of text, from its ascent to its
    /// descent; zero where it holds none.
    pub last_line: Abs,
    /// The leading of that line's paragraph, the space between two of its
    /// lines, which may not be the container's own; `None` where the part
    /// holds no text or the context does not tell. Added under interface
    /// version 1.
    pub last_leading: Option<Abs>,
    /// How tall the notes at the region's foot are, with the separator above
    /// them; zero without any. Added under interface version 1.
    pub notes: Abs,
    /// Whether notes at the region's foot ([`LayoutCx::notes_in_regions`])
    /// did not fit there, so that the rest of one waits at [`Self::next`]
    /// for the region after it, or one overflows it: a taller region holds
    /// more of them. Added under interface version 1.
    pub notes_left: bool,
}

impl FlowPiece {
    /// A part of `fragment` that continues at `next`, its break costing
    /// nothing.
    pub fn new(fragment: Fragment, next: Option<FlowPosition>, empty: bool) -> Self {
        Self {
            fragment,
            next,
            empty,
            cost: 0.0,
            last_line: Abs::zero(),
            last_leading: None,
            notes: Abs::zero(),
            notes_left: false,
        }
    }

    /// The part, whose break costs `cost` and whose last line is
    /// `last_line` tall.
    pub fn with_break(mut self, cost: f64, last_line: Abs) -> Self {
        self.cost = cost;
        self.last_line = last_line;
        self
    }

    /// The part, whose last line stands in a paragraph of `leading`.
    pub fn with_leading(mut self, leading: Option<Abs>) -> Self {
        self.last_leading = leading;
        self
    }

    /// The part, with notes `height` tall at its foot, which did not all
    /// fit where `left`.
    pub fn with_notes(mut self, height: Abs, left: bool) -> Self {
        self.notes = height;
        self.notes_left = left;
        self
    }
}

/// A block of a child flow, as [`LayoutCx::peek`] gives it: one of its
/// top-level blocks, or of those inside a block that draws no box of its
/// own, such as a section (SPEC §3.3, D-1126-1, #1197).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct BlockPeek {
    /// Where it starts: a position to stop a region before
    /// ([`LayoutCx::flow_into_before`]) or to lay it out from
    /// ([`LayoutCx::flow_block`]).
    pub start: FlowPosition,
    /// Where the flow continues after it, from which to peek at the block
    /// after it.
    pub end: FlowPosition,
    /// The computed values of the container's component's properties for
    /// it, by their unqualified names, such as `column-span`.
    pub values: EcoVec<(Name, Value)>,
    /// Whether its box lets a region break it: a paragraph may break
    /// in a region narrow enough to give it more than one line, or short
    /// enough, as its `widows` and `orphans` allow.
    pub breakable: bool,
    /// Whether the position peeked from stands at the block's start, rather
    /// than inside it: positions are opaque, and two of the same place may
    /// differ in what they carry, such as floats waiting for a region.
    pub here: bool,
}

impl BlockPeek {
    /// A block from `start` to `end` with `values`, breakable or not, that
    /// the position peeked from is inside.
    pub fn new(
        start: FlowPosition,
        end: FlowPosition,
        values: EcoVec<(Name, Value)>,
        breakable: bool,
    ) -> Self {
        Self {
            start,
            end,
            values,
            breakable,
            here: false,
        }
    }

    /// The block, the position peeked from standing at its start or not.
    pub fn with_here(mut self, here: bool) -> Self {
        self.here = here;
        self
    }

    /// The computed value of the container's component's property `name`
    /// for the block.
    pub fn value(&self, name: &str) -> Option<&Value> {
        self.values
            .iter()
            .find(|(n, _)| n.as_str() == name)
            .map(|(_, v)| v)
    }
}

/// The core's services to a layout container (SPEC §3.3): it lays out the
/// container's child flow with its own paragraph and block builders, so a
/// container arranges what the core breaks.
pub trait LayoutCx {
    /// Lays out `flow` from `from` (its start when `None`) into a region of
    /// `size`, breaking it where the core breaks a page: its lines, keeps,
    /// widows and orphans. The footnotes anchored in it go to the foot of
    /// the page, where the core negotiates their space with the container
    /// (SPEC §3.3, §7.8), unless [`LayoutCx::notes_in_regions`] asked for
    /// them at the foot of each region. With `force`, the region takes at
    /// least the flow's first line or block, overflowing it if need be.
    /// Each call takes a size of its own, and the core breaks the flow's
    /// paragraphs again at that width, so columns of unequal widths, or a
    /// region narrower than the last, need nothing more (SPEC §3.3).
    fn flow_into(
        &mut self,
        flow: &ChildFlow,
        from: Option<&FlowPosition>,
        size: Size,
        force: bool,
    ) -> FlowPiece;

    /// Sets the footnotes anchored in the regions [`LayoutCx::flow_into`]
    /// fills from now on at the foot of each region, below a separator,
    /// rather than at the foot of the page: a column's notes under the
    /// column, as `footnote-columns: per-column` asks (SPEC §13.2). What
    /// does not fit in a region goes on in the one that continues where it
    /// ended ([`FlowPiece::next`]), which is `Some` while the rest of a note
    /// waits, even at the flow's end; [`LayoutCx::peek`] gives what waits
    /// before a block, or after the last, as a block of its own, with no
    /// values (D-2017-1). A context that sets notes only at the page's foot
    /// ignores it.
    fn notes_in_regions(&mut self) {}

    /// As [`LayoutCx::flow_into`], but the region ends before `before`, a
    /// position [`LayoutCx::peek`] gave, even where what follows would fit:
    /// a column ends before a block that spans the columns (SPEC §3.3,
    /// D-1126-1). A region that starts at `before` places nothing. A
    /// context without look-ahead lays the region out as `flow_into` does.
    fn flow_into_before(
        &mut self,
        flow: &ChildFlow,
        from: Option<&FlowPosition>,
        before: &FlowPosition,
        size: Size,
        force: bool,
    ) -> FlowPiece {
        let _ = before;
        self.flow_into(flow, from, size, force)
    }

    /// The ways the core finds to make the part of `flow` from `from` to
    /// `to` (its end when `None`), in regions `width` wide, `by` taller, a line of its text, the best
    /// first: `by` more space between two of its blocks, where a region may
    /// break at no cost and has a space already, the widest space first,
    /// and then a paragraph set a line longer than its best breaks, where
    /// its spaces need not stretch beyond what line breaking takes. A
    /// container lays the part out with one by
    /// [`LayoutCx::flow_stretched`]: nothing is laid out here, and a way may
    /// turn out to change nothing, as a space at a region's top does. A
    /// column set makes columns that end a line apart level so (SPEC §13.2,
    /// D-1344-2). None are found where the layout only measures for Word or
    /// PowerPoint, which balance columns themselves. The default finds none.
    /// Added under interface version 1.
    fn stretches(
        &mut self,
        flow: &ChildFlow,
        from: Option<&FlowPosition>,
        to: Option<&FlowPosition>,
        width: Abs,
        by: Abs,
    ) -> EcoVec<FlowStretch> {
        let _ = (flow, from, to, width, by);
        EcoVec::new()
    }

    /// As [`LayoutCx::flow_into`], or [`LayoutCx::flow_into_before`] where
    /// `before` is given, of the flow stretched by `stretch`, one of
    /// [`LayoutCx::stretches`]. Every region of the stretched part is laid
    /// out with it: a position inside it is one of the stretched flow, so a
    /// container keeps none in its state. Added under interface version 1.
    fn flow_stretched(
        &mut self,
        flow: &ChildFlow,
        from: Option<&FlowPosition>,
        before: Option<&FlowPosition>,
        stretch: &FlowStretch,
        size: Size,
        force: bool,
    ) -> FlowPiece {
        let _ = stretch;
        match before {
            Some(before) => self.flow_into_before(flow, from, before, size, force),
            None => self.flow_into(flow, from, size, force),
        }
    }

    /// Lays out exactly one block of `flow`, as [`LayoutCx::peek`] sees it,
    /// into a region of
    /// `size`: the one that starts at `from`, or the rest of the one `from`
    /// is inside, broken where it is breakable and too tall, as
    /// [`LayoutCx::flow_into`] breaks a region; a block that spans the
    /// columns, set across them (SPEC §3.3, D-1126-1).
    fn flow_block(
        &mut self,
        flow: &ChildFlow,
        from: Option<&FlowPosition>,
        size: Size,
        force: bool,
    ) -> FlowPiece {
        self.flow_into(flow, from, size, force)
    }

    /// The block of `flow` that `from` stands at the start of or inside: a
    /// top-level block, or one inside a block that draws no box of its own,
    /// sets none of the container's component's properties and holds blocks
    /// (#1197) (the first where `None`), or `None` where the flow has ended
    /// (SPEC §3.3, D-1126-1); its `end` peeks at the next.
    fn peek(&mut self, flow: &ChildFlow, from: Option<&FlowPosition>) -> Option<BlockPeek> {
        let _ = (flow, from);
        None
    }

    /// Whether the container is to set the flow in regions of the width
    /// [`LayoutContainer::flow_width`] gave, and its lines as they come:
    /// where the core has counted lines at that width, for text over
    /// answer lines (SPEC §6.3). The default is `false`. Added under
    /// interface version 1.
    fn keeps_width(&self) -> bool {
        false
    }

    /// The minimum and maximum widths of `flow`'s content.
    fn measure(&mut self, flow: &ChildFlow) -> IntrinsicSizes;

    /// The computed value of a property of the container's element, by its
    /// name: a property of the container's component unqualified
    /// (`column-gap`), or a built-in one (`font-size`).
    fn value(&self, flow: &ChildFlow, property: &str) -> Option<Value>;
}
