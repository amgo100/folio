//! A prototype column container (SPEC §3.3, §13.2): the component `cols`,
//! whose property `count` opens a column set on any element and whose
//! element `cols.set` holds blocks. Columns are as wide as the region
//! allows with `gap` between them; each takes the child flow where the one
//! before ended, as tall as the region; the set breaks where its last
//! column is full, and a set that ends in its region is balanced.
//! `per-column: true` sets its notes under each column, and the top and
//! foot of each column are float areas. It is what
//! multicol will be as a component, kept to the interface a component
//! sees (`folio-component`). The container tests of `folio` include this
//! file by its path, as a module of their own, so it imports only `std`,
//! `ecow`, `semver` and `folio_component`, which both crates have, and
//! nothing through `crate::`; the layout golden tests draw a document with
//! it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use ecow::EcoVec;
use folio_component::{
    Abs, Body, ChildFlow, Component, ComponentManifest, ComponentName, ContainerDecl,
    ContainerResult, ContainerState, ContentKind, Declarations, ElementKind, ElementSchema,
    FloatArea, FloatEdge, FlowPosition, Fragment, LayoutContainer, LayoutCx, Name, Point,
    PropertyDecl, PropertyType, Regions, Size, Target, Value,
};

/// The most columns a set has.
const MAX_COLUMNS: i64 = 16;

/// The gap between columns where `cols.gap` gives none.
const GAP: Abs = Abs::pt(12.0);

/// The component: register it in a world's registry to lay out columns.
/// [`Columns::new`] can make one whose container fails.
#[derive(Debug, Default)]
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
}

/// The column set container.
#[derive(Debug, Default)]
struct ColumnSet {
    broken: Arc<AtomicBool>,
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
            fill(
                cx,
                flow,
                at.clone(),
                (count, column, gap, width),
                height,
                regions.must_progress,
            )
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
    /// at the column's width (SPEC §3.3, §7.5). The core places them in the
    /// regions `flow_into` fills; the strips say which edges they take.
    fn float_areas(&self, flow: &ChildFlow, regions: &Regions) -> EcoVec<FloatArea> {
        let count = match flow.trigger {
            Value::Int(n) => n.clamp(1, MAX_COLUMNS),
            _ => 1,
        };
        let width = regions.size.width;
        let column = ((width - GAP * (count - 1) as f64) / count as f64).max(Abs::zero());
        let mut areas = EcoVec::new();
        for i in 0..count {
            let x = (column + GAP) * i as f64;
            areas.push(FloatArea::new(x, column, FloatEdge::Top));
            areas.push(FloatArea::new(x, column, FloatEdge::Bottom));
        }
        areas
    }
}

/// Fills `count` columns `column` wide and `gap` apart, in a region
/// `width` wide, each `height` tall, from `at`: the set's fragment and
/// where the flow continues, or `None` when not even the first column
/// takes anything.
fn fill(
    cx: &mut dyn LayoutCx,
    flow: &ChildFlow,
    mut at: Option<FlowPosition>,
    (count, column, gap, width): (i64, Abs, Abs, Abs),
    height: Abs,
    must: bool,
) -> Option<(Fragment, Option<FlowPosition>)> {
    let mut fragment = Fragment::new(Size::new(width, Abs::zero())).with_location(flow.location);
    let mut tallest = Abs::zero();
    for i in 0..count {
        let piece = cx.flow_into(flow, at.as_ref(), Size::new(column, height), must && i == 0);
        if piece.empty {
            if i == 0 {
                return None;
            }
            break;
        }
        if i == 0 {
            fragment.first_baseline = piece.fragment.first_baseline;
            fragment.last_baseline = piece.fragment.last_baseline;
        }
        tallest = tallest.max(piece.fragment.size.height);
        let x = (column + gap) * i as f64;
        fragment.push_fragment(Point::new(x, Abs::zero()), piece.fragment);
        at = piece.next;
        if at.is_none() {
            break;
        }
    }
    fragment.size.height = tallest;
    Some((fragment, at))
}
