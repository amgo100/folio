//! The layout-container rules of the conformance suite (SPEC §3.3, §3.5):
//! each container a component declares is driven through regions of
//! several shapes by a stand-in for the core, a [`LayoutCx`] that lays out
//! a flow of lines, and what it returns is checked against the contract of
//! the interface:
//!
//! - **Progress**: on a region with [`Regions::must_progress`] it returns
//!   [`ContainerResult::Done`] or [`ContainerResult::Break`] having placed
//!   something, and a `Break` moves on from where it started.
//! - **Done**: it returns `Done` only where its flow has ended, so nothing
//!   is lost; where nothing fits in a region that need not take it, it
//!   returns [`ContainerResult::NoFit`].
//! - **State**: a [`ContainerState`] is equal to itself, hashes the same
//!   each time, holds only positions the core gave, and two layouts with
//!   the same input give the same result.
//! - **Locations**: the fragment it returns names the element instance of
//!   its [`ChildFlow`], and the parts the core laid out are placed
//!   unchanged ([`FlowPiece::fragment`]).
//! - **Termination**: it ends its flow in a bounded number of regions,
//!   with a bounded number of calls in each, on adversarial regions: none
//!   tall, one line tall, and regions whose first parts a float takes
//!   whole.

use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};

use ecow::{EcoString, EcoVec, eco_format};

use super::{Check, Report};
use crate::component::Component;
use crate::container::{
    ChildFlow, ContainerResult, ContainerState, FlowPiece, FlowPosition, IntrinsicSizes,
    LayoutContainer, LayoutCx, Regions,
};
use crate::fragment::{Fragment, FragmentItem};
use crate::geom::{Abs, Point, Size};
use crate::text::{Location, SourceRef};
use crate::value::{PropertyType, Value};

/// How many lines the stand-in's flow holds.
const LINES: u64 = 24;

/// How tall each line is.
const LINE: Abs = Abs::pt(10.0);

/// The most calls of the core's services one layout may make.
const MAX_CALLS: usize = 20_000;

/// The location of the element instance the checks lay out.
const ELEMENT: Location = Location {
    source: SourceRef::DETACHED,
    instance: 0x0e1e,
};

/// The location the stand-in names on the parts it lays out, by which the
/// checks find them in a container's fragment.
const PART: Location = Location {
    source: SourceRef::DETACHED,
    instance: 0xa127,
};

/// The trigger values to check each container with, by the type of the
/// property that opens it, where the suite was given none.
pub(super) fn default_triggers(ty: &PropertyType) -> Vec<Value> {
    match ty {
        PropertyType::Int | PropertyType::Number => vec![Value::Int(2), Value::Int(3)],
        PropertyType::Bool => vec![Value::Bool(true)],
        PropertyType::Length => vec![Value::Length(Abs::pt(60.0))],
        // Of several types, those of the first that gives any (`auto |
        // int` checks with numbers).
        PropertyType::AnyOf(types) => types
            .iter()
            .map(default_triggers)
            .find(|values| !values.is_empty())
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// A shape of region the checks drive a container through.
#[derive(Debug, Copy, Clone)]
enum Shape {
    /// A part of a page, then pages, five lines tall.
    Pages,
    /// Regions that hold nothing: the first not fresh, then fresh ones,
    /// where the container must take a line all the same.
    ZeroHeight,
    /// Fresh regions one line tall.
    OneLine,
    /// Fresh pages whose first three parts a float takes whole, the flow
    /// moving on by none of its lines.
    FloatColumn,
}

impl Shape {
    const ALL: [Self; 4] = [
        Self::Pages,
        Self::ZeroHeight,
        Self::OneLine,
        Self::FloatColumn,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Pages => "pages",
            Self::ZeroHeight => "regions of no height",
            Self::OneLine => "regions one line tall",
            Self::FloatColumn => "parts a float takes whole",
        }
    }

    /// The `i`th region: its height, and whether it is fresh.
    fn region(self, i: usize) -> (Abs, bool) {
        match self {
            Self::Pages if i == 0 => (LINE * 2.5, false),
            Self::Pages | Self::FloatColumn => (LINE * 5.5, true),
            Self::ZeroHeight => (Abs::zero(), i > 0),
            Self::OneLine => (LINE, true),
        }
    }

    /// How many parts floats take whole at the start.
    fn floats(self) -> usize {
        match self {
            Self::FloatColumn => 3,
            _ => 0,
        }
    }
}

/// The core's stand-in: a flow of [`LINES`] lines [`LINE`] tall, laid out
/// into the regions a container asks for. A position is the next line and
/// how many floats have been placed.
#[derive(Debug, Clone)]
struct Lines {
    /// The parts that floats still take whole.
    floats: usize,
    /// The calls made in the current layout.
    calls: usize,
    /// Whether a part reached the flow's end in the current layout.
    ended: bool,
    /// Every position given.
    given: HashSet<EcoVec<u64>>,
    /// The parts laid out, as their sizes and the address of their items.
    parts: Vec<(Size, usize)>,
    /// What went wrong in calls, which the checks report.
    problems: Vec<EcoString>,
}

impl Lines {
    fn new(floats: usize) -> Self {
        Self {
            floats,
            calls: 0,
            ended: false,
            given: HashSet::new(),
            parts: Vec::new(),
            problems: Vec::new(),
        }
    }

    fn position(&mut self, line: u64, floats: u64) -> FlowPosition {
        let code = EcoVec::from([line, floats]);
        self.given.insert(code.clone());
        FlowPosition::new(code)
    }

    fn decode(from: Option<&FlowPosition>) -> (u64, u64) {
        match from {
            Some(p) => (
                p.code.first().copied().unwrap_or(0),
                p.code.get(1).copied().unwrap_or(0),
            ),
            None => (0, 0),
        }
    }

    /// A part of the flow from `from` in a region of `size`, ending before
    /// line `until` at the latest.
    fn part(
        &mut self,
        from: Option<&FlowPosition>,
        size: Size,
        force: bool,
        until: u64,
    ) -> FlowPiece {
        self.calls += 1;
        let (start, floats) = Self::decode(from);
        let empty = |this: &mut Self| {
            let next = (start < LINES).then(|| this.position(start, floats));
            FlowPiece::new(
                Fragment::new(Size::new(size.width, Abs::zero())),
                next,
                true,
            )
        };
        if self.calls > MAX_CALLS {
            return empty(self);
        }
        if size.width < Abs::zero() || size.height < Abs::zero() || !size.width.to_pt().is_finite()
        {
            self.problems.push(eco_format!(
                "it asks for a region of {:.1}pt by {:.1}pt",
                size.width.to_pt(),
                size.height.to_pt()
            ));
        }
        if start >= LINES {
            self.ended = true;
            return FlowPiece::new(
                Fragment::new(Size::new(size.width, Abs::zero())),
                None,
                true,
            );
        }
        // A float that takes the whole part: the flow moves on by none of
        // its lines, but the position does.
        if self.floats > 0 && size.height > Abs::zero() {
            self.floats -= 1;
            let mut part = Fragment::new(size).with_location(PART);
            part.push_fragment(Point::default(), Fragment::new(size));
            self.parts.push((part.size, part.items.as_ptr() as usize));
            let next = self.position(start, floats + 1);
            return FlowPiece::new(part, Some(next), false);
        }
        let mut fits = (size.height.max(Abs::zero()).to_pt() / LINE.to_pt()).floor() as u64;
        if fits == 0 && force {
            fits = 1;
        }
        let end = (start + fits).min(LINES).min(until.max(start));
        if end == start {
            return empty(self);
        }
        let height = LINE * (end - start) as f64;
        let mut part = Fragment::new(Size::new(size.width, height)).with_location(PART);
        for i in 0..end - start {
            part.push_fragment(
                Point::new(Abs::zero(), LINE * i as f64),
                Fragment::new(Size::new(size.width, LINE)),
            );
        }
        part.last_baseline = height;
        self.parts.push((part.size, part.items.as_ptr() as usize));
        let next = if end < LINES {
            Some(self.position(end, floats))
        } else {
            self.ended = true;
            None
        };
        FlowPiece::new(part, next, false).with_break(0.0, LINE)
    }
}

impl LayoutCx for Lines {
    fn flow_into(
        &mut self,
        _flow: &ChildFlow,
        from: Option<&FlowPosition>,
        size: Size,
        force: bool,
    ) -> FlowPiece {
        self.part(from, size, force, LINES)
    }

    fn flow_into_before(
        &mut self,
        _flow: &ChildFlow,
        from: Option<&FlowPosition>,
        before: &FlowPosition,
        size: Size,
        force: bool,
    ) -> FlowPiece {
        let until = Self::decode(Some(before)).0;
        self.part(from, size, force, until)
    }

    fn measure(&mut self, _flow: &ChildFlow) -> IntrinsicSizes {
        IntrinsicSizes::new(Abs::pt(40.0), Abs::pt(200.0))
    }

    fn value(&self, _flow: &ChildFlow, property: &str) -> Option<Value> {
        (property == "font-size").then_some(Value::Length(Abs::pt(11.0)))
    }
}

/// Checks each container `component` declares, with the trigger values
/// `triggers` gives for it, or those [`default_triggers`] gives.
pub(super) fn check(
    component: &dyn Component,
    triggers: &dyn Fn(&str) -> Option<Vec<Value>>,
    report: &mut Report,
) {
    let declarations = component.declarations();
    for decl in &declarations.containers {
        let name = decl.name.as_str();
        let Some(container) = component.layout_container(name) else {
            report.fail(
                Check::Containers,
                None,
                eco_format!("it declares the container `{name}` but does not give it"),
            );
            continue;
        };
        let values = triggers(name).unwrap_or_else(|| {
            declarations
                .properties
                .iter()
                .find(|p| p.name == decl.trigger)
                .map(|p| default_triggers(&p.ty))
                .unwrap_or_default()
        });
        if values.is_empty() {
            report.fail(
                Check::Containers,
                None,
                eco_format!(
                    "the container `{name}` has no trigger value to check it with: give the \
                     suite some (`Suite::trigger`)"
                ),
            );
        }
        for value in values {
            for shape in Shape::ALL {
                drive(container, name, &value, shape, report);
            }
        }
    }
}

/// Drives `container`, opened by `trigger`, through regions of `shape`
/// until its flow ends, checking each layout.
fn drive(
    container: &dyn LayoutContainer,
    name: &str,
    trigger: &Value,
    shape: Shape,
    report: &mut Report,
) {
    let flow = ChildFlow::new(ELEMENT, trigger.clone(), 0);
    let at = |i: usize| {
        eco_format!(
            "`{name}` ({trigger:?}) on {}, region {}",
            shape.name(),
            i + 1
        )
    };
    let mut fail = |message: EcoString| report.fail(Check::Containers, None, message);
    let mut cx = Lines::new(shape.floats());
    let mut resume: Option<ContainerState> = None;
    // Enough regions for every line one at a time, and the floats.
    let max = LINES as usize * 3 + shape.floats() + 10;
    for i in 0..max {
        let (height, fresh) = shape.region(i);
        let regions = Regions::new(Size::new(Abs::pt(240.0), height), LINE * 5.5, fresh);
        // The same layout twice, from the same state of the stand-in,
        // gives the same result.
        let mut twin = cx.clone();
        cx.calls = 0;
        cx.ended = false;
        twin.calls = 0;
        twin.ended = false;
        let before = cx.given.clone();
        let result = container.layout(&flow, &regions, resume.as_ref(), &mut cx);
        let again = container.layout(&flow, &regions, resume.as_ref(), &mut twin);
        if result != again {
            fail(eco_format!(
                "{}: two layouts of the same region from the same state differ: a container \
                 must be pure",
                at(i)
            ));
        }
        for problem in std::mem::take(&mut cx.problems) {
            fail(eco_format!("{}: {problem}", at(i)));
        }
        if cx.calls > MAX_CALLS {
            fail(eco_format!(
                "{}: it calls the core more than {MAX_CALLS} times in one region",
                at(i)
            ));
            return;
        }
        let placed = |fragment: &Fragment, cx: &Lines| {
            let mut found = Vec::new();
            parts_in(fragment, &mut found);
            for (size, items) in &found {
                if !cx.parts.contains(&(*size, *items)) {
                    return Err(());
                }
            }
            Ok(!found.is_empty())
        };
        match &result {
            ContainerResult::NoFit => {
                if fresh {
                    fail(eco_format!(
                        "{}: it returns NoFit on a fresh region, which must take at least a \
                         line or block (`Regions::must_progress`)",
                        at(i)
                    ));
                    return;
                }
                continue;
            }
            ContainerResult::Done(fragment) | ContainerResult::Break { fragment, .. } => {
                if fragment.location() != ELEMENT {
                    fail(eco_format!(
                        "{}: its fragment names no instance, or another, where it must name \
                         its flow's (`Fragment::with_location`)",
                        at(i)
                    ));
                }
                match placed(fragment, &cx) {
                    Err(()) => fail(eco_format!(
                        "{}: it changes a part the core laid out, which it must place \
                         unchanged (`FlowPiece::fragment`)",
                        at(i)
                    )),
                    Ok(false) if fresh && resume_unread(&resume, LINES) => fail(eco_format!(
                        "{}: it places nothing in a fresh region (`Regions::must_progress`)",
                        at(i)
                    )),
                    Ok(_) => {}
                }
            }
        }
        match result {
            ContainerResult::Done(_) => {
                if !cx.ended {
                    fail(eco_format!(
                        "{}: it returns Done before its flow has ended, which loses the rest \
                         of the flow; where nothing fits in a region that need not take it, \
                         it returns NoFit",
                        at(i)
                    ));
                }
                return;
            }
            ContainerResult::Break { resume: next, .. } => {
                if hash(&next) != hash(&next.clone()) || next != next.clone() {
                    fail(eco_format!(
                        "{}: its state does not hash or compare stably",
                        at(i)
                    ));
                }
                let known = |p: &FlowPosition| {
                    cx.given.contains(&p.code)
                        || before.contains(&p.code)
                        || resume.as_ref().is_some_and(|r| r.positions.contains(p))
                };
                if let Some(p) = next.positions.iter().find(|p| !known(p)) {
                    fail(eco_format!(
                        "{}: its state holds a position the core did not give ({:?}): \
                         positions are the core's, and opaque",
                        at(i),
                        p.code
                    ));
                }
                if fresh && resume.as_ref() == Some(&next) {
                    fail(eco_format!(
                        "{}: it breaks a fresh region where it started, without moving on \
                         (`Regions::must_progress`)",
                        at(i)
                    ));
                    return;
                }
                resume = Some(next);
            }
            ContainerResult::NoFit => {}
        }
    }
    fail(eco_format!(
        "`{name}` ({trigger:?}) on {}: its flow of {LINES} lines does not end in {max} regions",
        shape.name()
    ));
}

/// Whether the flow continues from `resume` with lines left of `lines`:
/// a fresh region must then take something.
fn resume_unread(resume: &Option<ContainerState>, lines: u64) -> bool {
    match resume {
        None => true,
        Some(state) => state
            .positions
            .iter()
            .any(|p| p.code.first().copied().unwrap_or(0) < lines),
    }
}

/// The parts the stand-in laid out that `fragment` holds, as their sizes
/// and the addresses of their items.
fn parts_in(fragment: &Fragment, out: &mut Vec<(Size, usize)>) {
    for (_, item) in &fragment.items {
        if let FragmentItem::Group(group) = item {
            if group.location() == PART {
                out.push((group.size, group.items.as_ptr() as usize));
            } else {
                parts_in(group, out);
            }
        }
    }
}

fn hash(value: &impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::component::{ComponentManifest, Declarations};
    use crate::container::ContainerDecl;
    use crate::names::{ComponentName, Name, Target};
    use crate::property::PropertyDecl;

    /// How a test container breaks the contract.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Fault {
        /// None: it sets its flow in one column, region by region.
        None,
        /// It returns NoFit whatever the region.
        AlwaysNoFit,
        /// It returns Done after its first region.
        DoneEarly,
        /// Its fragment names no instance.
        NoLocation,
        /// It stretches the parts the core laid out.
        ChangesParts,
        /// It keeps a position of its own making.
        ForgesPositions,
        /// It answers differently each time.
        Impure,
        /// It lays its flow out from the start in every region.
        IgnoresResume,
        /// It calls the core without end in one region.
        Spins,
    }

    #[derive(Debug)]
    struct Test(Fault, AtomicUsize);

    impl Component for Test {
        fn manifest(&self) -> ComponentManifest {
            ComponentManifest::new(
                ComponentName::new("faulty").unwrap(),
                semver::Version::new(0, 0, 0),
                [Target::Pdf],
            )
        }

        fn declarations(&self) -> Declarations {
            let mut declarations = Declarations::new();
            declarations.properties = EcoVec::from([PropertyDecl::new(
                Name::new("on").unwrap(),
                PropertyType::Bool,
                Value::Bool(false),
            )]);
            declarations.containers = EcoVec::from([ContainerDecl::new(
                Name::new("flow").unwrap(),
                Name::new("on").unwrap(),
            )]);
            declarations
        }

        fn layout_container(&self, name: &str) -> Option<&dyn LayoutContainer> {
            (name == "flow").then_some(self as &dyn LayoutContainer)
        }
    }

    impl LayoutContainer for Test {
        fn layout(
            &self,
            flow: &ChildFlow,
            regions: &Regions,
            resume: Option<&ContainerState>,
            cx: &mut dyn LayoutCx,
        ) -> ContainerResult {
            let fault = self.0;
            if fault == Fault::AlwaysNoFit {
                return ContainerResult::NoFit;
            }
            if fault == Fault::Spins {
                for _ in 0..MAX_CALLS + 10 {
                    cx.flow_into(
                        flow,
                        None,
                        Size::new(regions.size.width, Abs::zero()),
                        false,
                    );
                }
                return ContainerResult::NoFit;
            }
            let from = match fault {
                Fault::IgnoresResume => None,
                _ => resume.and_then(|r| r.positions.first().cloned()),
            };
            let mut size = regions.size;
            if fault == Fault::Impure {
                size.width -= Abs::pt(self.1.fetch_add(1, Ordering::SeqCst) as f64);
            }
            let mut piece = cx.flow_into(flow, from.as_ref(), size, regions.must_progress);
            if piece.empty && !regions.must_progress {
                return ContainerResult::NoFit;
            }
            if fault == Fault::ChangesParts {
                piece.fragment.size.height += Abs::pt(1.0);
            }
            let mut fragment = Fragment::new(size);
            if fault != Fault::NoLocation {
                fragment = fragment.with_location(flow.location);
            }
            fragment.push_fragment(Point::default(), piece.fragment);
            let count = self.1.fetch_add(1, Ordering::SeqCst) as i64;
            match (fault, piece.next) {
                (Fault::DoneEarly, _) | (_, None) => ContainerResult::Done(fragment),
                (Fault::ForgesPositions, Some(_)) => ContainerResult::Break {
                    fragment,
                    resume: ContainerState::new(
                        EcoVec::from([FlowPosition::new(EcoVec::from([999]))]),
                        EcoVec::new(),
                    ),
                },
                (Fault::IgnoresResume, Some(next)) => ContainerResult::Break {
                    fragment,
                    // A new state each time, though it never moves on.
                    resume: ContainerState::new(EcoVec::from([next]), EcoVec::from([count])),
                },
                (_, Some(next)) => ContainerResult::Break {
                    fragment,
                    resume: ContainerState::new(EcoVec::from([next]), EcoVec::new()),
                },
            }
        }
    }

    /// The failures of the container check on a test container with
    /// `fault`.
    fn failures(fault: Fault) -> Vec<EcoString> {
        let mut report = Report::default();
        check(&Test(fault, AtomicUsize::new(0)), &|_| None, &mut report);
        report
            .of(Check::Containers)
            .map(|f| f.message.clone())
            .collect()
    }

    #[track_caller]
    fn fails(fault: Fault, needle: &str) {
        let found = failures(fault);
        assert!(
            found.iter().any(|m| m.contains(needle)),
            "{fault:?}: no failure says {needle:?}: {found:#?}"
        );
    }

    #[test]
    fn a_container_that_keeps_the_contract_passes() {
        assert_eq!(failures(Fault::None), Vec::<EcoString>::new());
    }

    #[test]
    fn a_container_that_breaks_a_rule_fails_with_a_message_that_names_it() {
        fails(Fault::AlwaysNoFit, "NoFit on a fresh region");
        fails(Fault::DoneEarly, "Done before its flow has ended");
        fails(Fault::NoLocation, "names no instance");
        fails(Fault::ChangesParts, "changes a part the core laid out");
        fails(Fault::ForgesPositions, "position the core did not give");
        fails(Fault::Impure, "a container must be pure");
        fails(Fault::IgnoresResume, "does not end in");
        fails(Fault::Spins, "calls the core more than");
    }
}
