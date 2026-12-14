//! A prototype column container (SPEC §3.3, §13.2): the component `cols`,
//! whose property `count` opens a column set on any element and whose
//! element `cols.set` holds blocks. Columns are as wide as the region
//! allows with `gap` between them; each takes the child flow where the one
//! before ended, as tall as the region; the set breaks where its last
//! column is full, and a set that ends in its region is balanced.
//! `per-column: true` sets its notes under each column, and the top and
//! foot of each column are float areas. A block with `span: true` stops
//! the columns before it and is set across them, the set continuing
//! below it (D-1126-1). It is what
//! multicol will be as a component, kept to the interface a component
//! sees (`folio-component`). The container tests of `folio` include this
//! file by its path, as a module of their own, so it imports only `std`,
//! `ecow`, `semver` and `folio_component`, which both crates have, and
//! nothing through `crate::`; the layout golden tests draw a document with
//! it.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use ecow::EcoVec;
use folio_component::{
    Abs, Body, ChildFlow, Component, ComponentManifest, ComponentName, ContainerDecl,
    ContainerResult, ContainerState, ContentKind, Declarations, ElementKind, ElementSchema, Em,
    FloatArea, FloatEdge, FlowPiece, FlowPosition, Fragment, IntrinsicSizes, LayoutContainer,
    LayoutCx, Name, Point, PropertyDecl, PropertyType, Regions, Size, Target, Value,
};

/// The most columns a set has.
const MAX_COLUMNS: i64 = 16;

/// The gap between columns where `cols.gap` gives none.
const GAP: Abs = Abs::pt(12.0);

/// The component: register it in a world's registry to lay out columns.
/// [`Columns::new`] can make one whose container fails.
#[derive(Debug, Default, Clone)]
pub struct Columns {
    set: ColumnSet,
}

impl Columns {
    /// The component, whose container places nothing in any region when
    /// `broken`, as a faulty component might.
    pub fn new(broken: bool) -> Self {
        let columns = Self::default();
        columns.set.broken.store(broken, Ordering::SeqCst);
        columns
    }

    /// What each column break the container's layouts have made costs, and
    /// the height of the last line before it, in the order made, the trial
    /// layouts of its balancing included: a record for tests (D-1125-1).
    pub fn breaks(&self) -> Vec<(f64, Abs)> {
        self.set
            .breaks
            .lock()
            .map(|b| b.clone())
            .unwrap_or_default()
    }

    /// How many times the container has measured a set, for tests of its
    /// sizing in `auto` table tracks (#1122).
    pub fn measured(&self) -> usize {
        self.set.measured.load(Ordering::SeqCst)
    }
}

/// The column set container.
#[derive(Debug, Default, Clone)]
struct ColumnSet {
    broken: Arc<AtomicBool>,
    /// The costs of the column breaks made, for tests.
    breaks: Arc<Mutex<Vec<(f64, Abs)>>>,
    /// How many sets it has measured, for tests.
    measured: Arc<AtomicUsize>,
}

fn name(text: &str) -> Name {
    Name::new(text).expect("a valid name")
}

impl Component for Columns {
    fn manifest(&self) -> ComponentManifest {
        ComponentManifest::new(
            ComponentName::new("cols").expect("a valid component name"),
            semver::Version::new(0, 0, 0),
            [Target::Pdf],
        )
    }

    fn declarations(&self) -> Declarations {
        let mut set = ElementSchema::new(name("set"), ElementKind::Block);
        set.body = Body::Content(ContentKind::Blocks);
        let mut declarations = Declarations::new();
        declarations.elements = EcoVec::from([set]);
        declarations.properties = EcoVec::from([
            PropertyDecl::new(name("count"), PropertyType::Int, Value::Int(1)),
            PropertyDecl::new(name("gap"), PropertyType::Length, Value::Length(GAP)),
            PropertyDecl::new(name("per-column"), PropertyType::Bool, Value::Bool(false)),
            PropertyDecl::new(name("span"), PropertyType::Bool, Value::Bool(false)),
            // Read by no layout: a property whose initial value is
            // relative, which computes to a length on every block (#1204).
            PropertyDecl::new(
                name("indent"),
                PropertyType::Length,
                Value::Em(Em::new(1.0)),
            ),
        ]);
        declarations.containers =
            EcoVec::from([ContainerDecl::new(name("columns"), name("count"))]);
        declarations
    }

    fn layout_container(&self, name: &str) -> Option<&dyn LayoutContainer> {
        (name == "columns").then_some(&self.set as &dyn LayoutContainer)
    }
}

impl LayoutContainer for ColumnSet {
    /// As wide as its columns at the content's widths, with the gaps
    /// between them: the core measures the content as one column.
    fn measure(&self, flow: &ChildFlow, cx: &mut dyn LayoutCx) -> IntrinsicSizes {
        self.measured.fetch_add(1, Ordering::SeqCst);
        let count = match flow.trigger {
            Value::Int(n) => n.clamp(1, MAX_COLUMNS),
            _ => 1,
        };
        let gap = match cx.value(flow, "gap") {
            Some(Value::Length(gap)) => gap.max(Abs::zero()),
            _ => GAP,
        };
        let one = cx.measure(flow);
        let gaps = gap * (count - 1) as f64;
        IntrinsicSizes::new(one.min * count as f64 + gaps, one.max * count as f64 + gaps)
    }

    fn layout(
        &self,
        flow: &ChildFlow,
        regions: &Regions,
        resume: Option<&ContainerState>,
        cx: &mut dyn LayoutCx,
    ) -> ContainerResult {
        if self.broken.load(Ordering::SeqCst) {
            return ContainerResult::NoFit;
        }
        let count = match flow.trigger {
            Value::Int(n) => n.clamp(1, MAX_COLUMNS),
            _ => 1,
        };
        // Notes under each column, as `footnote-columns: per-column` asks.
        if matches!(cx.value(flow, "per-column"), Some(Value::Bool(true))) {
            cx.notes_in_regions();
        }
        let gap = match cx.value(flow, "gap") {
            Some(Value::Length(gap)) => gap.max(Abs::zero()),
            _ => GAP,
        };
        let width = regions.size.width;
        let column = ((width - gap * (count - 1) as f64) / count as f64).max(Abs::zero());
        let at = resume.and_then(|r| r.positions.first().cloned());
        let fill = |cx: &mut dyn LayoutCx, height: Abs| {
            let filled = fill(
                cx,
                flow,
                at.clone(),
                (count, column, gap, width),
                height,
                regions.must_progress,
            );
            if let (Some((_, _, costs)), Ok(mut breaks)) = (&filled, self.breaks.lock()) {
                breaks.extend(costs.iter().copied());
            }
            filled.map(|(fragment, next, _)| (fragment, next))
        };
        let Some((fragment, next)) = fill(cx, regions.size.height) else {
            return ContainerResult::NoFit;
        };
        if let Some(next) = next {
            return ContainerResult::Break {
                fragment,
                resume: ContainerState::new(EcoVec::from([next]), EcoVec::new()),
            };
        }
        // A set that ends in the region is balanced: its columns as short
        // as they can be while they still hold it all.
        let (mut low, mut high, mut best) = (Abs::zero(), fragment.size.height, fragment);
        while (high - low).to_pt() > 1.0 && count > 1 {
            let mid = (low + high) / 2.0;
            match fill(cx, mid) {
                Some((fragment, None)) => {
                    high = mid;
                    best = fragment;
                }
                _ => low = mid,
            }
        }
        ContainerResult::Done(best)
    }

    /// The top and foot of each column, where the floats of the set stand
    /// at the column's width (SPEC §3.3, §7.5), its columns `cols.gap`
    /// apart, as `layout` sets them. The core places them in the regions
    /// `flow_into` fills; the strips say which edges they take.
    fn float_areas(
        &self,
        flow: &ChildFlow,
        regions: &Regions,
        cx: &dyn LayoutCx,
    ) -> EcoVec<FloatArea> {
        let count = match flow.trigger {
            Value::Int(n) => n.clamp(1, MAX_COLUMNS),
            _ => 1,
        };
        let gap = match cx.value(flow, "gap") {
            Some(Value::Length(gap)) => gap.max(Abs::zero()),
            _ => GAP,
        };
        let width = regions.size.width;
        let column = ((width - gap * (count - 1) as f64) / count as f64).max(Abs::zero());
        let mut areas = EcoVec::new();
        for i in 0..count {
            let x = (column + gap) * i as f64;
            areas.push(FloatArea::new(x, column, FloatEdge::Top));
            areas.push(FloatArea::new(x, column, FloatEdge::Bottom));
        }
        areas
    }
}

/// The next block from `at` with `span: true`, by what the core tells of
/// the blocks ahead (D-1126-1).
fn next_span(
    cx: &mut dyn LayoutCx,
    flow: &ChildFlow,
    at: Option<&FlowPosition>,
) -> Option<FlowPosition> {
    let mut at = at.cloned();
    loop {
        let block = cx.peek(flow, at.as_ref())?;
        if block.value("span") == Some(&Value::Bool(true)) {
            return Some(block.start);
        }
        at = Some(block.end);
    }
}

/// Whether the flow continues at `at` (its start where `None`) at the
/// start of the block that starts at `start`, or inside it, where a region
/// broke it: positions are opaque, so the core says (D-1126-1).
fn at_block(
    cx: &mut dyn LayoutCx,
    flow: &ChildFlow,
    at: Option<&FlowPosition>,
    start: &FlowPosition,
) -> bool {
    cx.peek(flow, at).is_some_and(|b| b.start == *start)
}

/// Fills `count` columns `column` wide and `gap` apart, in a region
/// `width` wide, each `height` tall at most, from `at`, as segments: the
/// columns up to a block with `span: true`, that block across them, and
/// on below it. The set's fragment, where the flow continues, and the cost
/// and last line of each column break that leaves content for the next
/// column; `None` when not even the first column takes anything.
#[allow(clippy::type_complexity)]
fn fill(
    cx: &mut dyn LayoutCx,
    flow: &ChildFlow,
    mut at: Option<FlowPosition>,
    (count, column, gap, width): (i64, Abs, Abs, Abs),
    height: Abs,
    must: bool,
) -> Option<(Fragment, Option<FlowPosition>, Vec<(f64, Abs)>)> {
    let mut fragment = Fragment::new(Size::new(width, Abs::zero())).with_location(flow.location);
    let mut costs = Vec::new();
    let mut y = Abs::zero();
    let mut first = true;
    // Whether anything is placed in the region yet: the first piece of a
    // fresh one must take something.
    let mut any = false;
    loop {
        let span = next_span(cx, flow, at.as_ref());
        let mut tallest = Abs::zero();
        let mut at_span = span
            .as_ref()
            .is_some_and(|start| at_block(cx, flow, at.as_ref(), start));
        for i in 0..count {
            if at_span {
                break;
            }
            let size = Size::new(column, (height - y).max(Abs::zero()));
            let force = must && !any;
            let piece = match &span {
                Some(before) => cx.flow_into_before(flow, at.as_ref(), before, size, force),
                None => cx.flow_into(flow, at.as_ref(), size, force),
            };
            if piece.empty {
                break;
            }
            any = true;
            // The baselines of the set: its first column's, and below a
            // block that spans it, the next segment's first column's.
            if i == 0 {
                if first {
                    fragment.first_baseline = piece.fragment.first_baseline;
                }
                fragment.last_baseline = y + piece.fragment.last_baseline;
            }
            tallest = tallest.max(piece.fragment.size.height);
            let x = (column + gap) * i as f64;
            fragment.push_fragment(Point::new(x, y), piece.fragment);
            at = piece.next;
            // Where the flow has ended, no block follows.
            at_span = at.is_some()
                && span
                    .as_ref()
                    .is_some_and(|start| at_block(cx, flow, at.as_ref(), start));
            if at.is_some() && !at_span {
                costs.push((piece.cost, piece.last_line));
            }
            if at.is_none() || at_span {
                break;
            }
        }
        if !any && !at_span {
            return None;
        }
        y += tallest;
        first = false;
        if !at_span {
            break;
        }
        // The spanning block across the columns, then on below it.
        let size = Size::new(width, (height - y).max(Abs::zero()));
        let piece: FlowPiece = cx.flow_block(flow, at.as_ref(), size, must && !any);
        if piece.empty {
            if !any {
                return None;
            }
            break;
        }
        if !any {
            fragment.first_baseline = y + piece.fragment.first_baseline;
        }
        any = true;
        fragment.last_baseline = y + piece.fragment.last_baseline;
        let top = y;
        y += piece.fragment.size.height;
        fragment.push_fragment(Point::new(Abs::zero(), top), piece.fragment);
        at = piece.next;
        if at.is_none() {
            break;
        }
    }
    fragment.size.height = y;
    Some((fragment, at, costs))
}
