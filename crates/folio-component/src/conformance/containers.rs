//! The layout-container rules of the conformance suite (SPEC §3.3, §3.5):
//! each container a component declares is driven through regions of
//! several shapes by a stand-in for the core, a [`LayoutCx`] that lays out
//! a flow of lines, and what it returns is checked against the contract of
//! the interface:
//!
//! - **Progress**: on a region with [`Regions::must_progress`] it returns
//!   [`ContainerResult::Done`] or [`ContainerResult::Break`] having placed
//!   something, and a `Break` moves on from where it started.
//! - **Done**: it returns `Done` only with the part that ends its flow, so
//!   nothing is lost; where nothing fits in a region that need not take
//!   it, it returns [`ContainerResult::NoFit`].
//! - **State**: two layouts with the same input give the same result, and
//!   a [`ContainerState`] holds only positions the core gave.
//! - **Locations**: the fragment it returns names the element instance of
//!   its [`ChildFlow`], and the parts the core laid out are placed
//!   unchanged ([`FlowPiece::fragment`]).
//! - **Regions**: it asks the core for regions of no negative or infinite
//!   width and no negative height.
//! - **Termination**: it ends its flow in a bounded number of regions,
//!   with a bounded number of calls in each, on adversarial regions: none
//!   tall, one line tall, and regions whose first parts a float takes
//!   whole.

use std::collections::{HashMap, HashSet};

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
        PropertyType::Keyword(words) => words
            .first()
            .map(|word| vec![Value::Keyword(word.clone())])
            .unwrap_or_default(),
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

    /// How many floats stand at the flow's start, each taking a part whole.
    fn floats(self) -> u64 {
        match self {
            Self::FloatColumn => 3,
            _ => 0,
        }
    }
}

/// The core's stand-in: a flow of [`LINES`] lines [`LINE`] tall, laid out
/// into the regions a container asks for. A position is the next line and
/// how many of the floats at the flow's start have been placed, so that a
/// part depends only on where it starts, as the core's do.
#[derive(Debug, Clone)]
struct Lines {
    /// How many floats stand at the flow's start.
    floats: u64,
    /// The calls made in the current layout.
    calls: usize,
    /// Every position given.
    given: HashSet<EcoVec<u64>>,
    /// The parts laid out, each with whether it ends the flow.
    parts: Vec<(Fragment, bool)>,
    /// What went wrong in calls, which the checks report.
    problems: Vec<EcoString>,
}

impl Lines {
    fn new(floats: u64) -> Self {
        Self {
            floats,
            calls: 0,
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
            let size = Size::new(size.width.max(Abs::zero()), Abs::zero());
            FlowPiece::new(Fragment::new(size), next, true)
        };
        if self.calls > MAX_CALLS {
            return empty(self);
        }
        let finite = |x: Abs| x.to_pt().is_finite();
        if size.width < Abs::zero() || size.height < Abs::zero() || !finite(size.width) {
            self.problems.push(eco_format!(
                "it asks the core for a region of {:.1}pt by {:.1}pt, where a region is no \
                 less than zero and finitely wide",
                size.width.to_pt(),
                size.height.to_pt()
            ));
            return empty(self);
        }
        if start >= LINES {
            return FlowPiece::new(
                Fragment::new(Size::new(size.width, Abs::zero())),
                None,
                true,
            );
        }
        let part = |this: &mut Self, height: Abs, lines: u64, next: Option<FlowPosition>| {
            let mut part = Fragment::new(Size::new(size.width, height)).with_location(PART);
            for i in 0..lines.max(1) {
                part.push_fragment(
                    Point::new(Abs::zero(), LINE * i as f64),
                    Fragment::new(Size::new(size.width, height.min(LINE))),
                );
            }
            part.last_baseline = height;
            // Parts of other lines differ, so that the checks tell them
            // apart: the lines a part holds, and the floats placed.
            let (line, floats) = Self::decode(next.as_ref());
            part.break_penalty_after = (start * 4096 + line * 8 + floats + 1) as i32;
            this.parts.push((part.clone(), next.is_none()));
            FlowPiece::new(part, next, false)
        };
        // A float at the flow's start takes the whole part: the flow moves
        // on by none of its lines, but the position does.
        if floats < self.floats && size.height > Abs::zero() && finite(size.height) {
            let next = self.position(start, floats + 1);
            return part(self, size.height, 0, Some(next));
        }
        let mut fits = (size.height.to_pt() / LINE.to_pt())
            .floor()
            .min(LINES as f64) as u64;
        if fits == 0 && force {
            fits = 1;
        }
        let end = start.saturating_add(fits).min(LINES).min(until.max(start));
        if end == start {
            return empty(self);
        }
        let next = (end < LINES).then(|| self.position(end, floats));
        part(self, LINE * (end - start) as f64, end - start, next).with_break(0.0, LINE)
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
/// `triggers` gives for it by name, or those [`default_triggers`] gives.
pub(super) fn check(
    component: &dyn Component,
    triggers: &HashMap<EcoString, Vec<Value>>,
    report: &mut Report,
) {
    let declarations = component.declarations();
    let mut fail = |message: EcoString| report.fail(Check::Containers, None, message);
    let mut named: Vec<&EcoString> = triggers.keys().collect();
    named.sort();
    for name in named {
        if !declarations
            .containers
            .iter()
            .any(|d| d.name.as_str() == name.as_str())
        {
            fail(eco_format!(
                "trigger values are given for `{name}`, which is no container the component \
                 declares"
            ));
        }
    }
    for decl in &declarations.containers {
        let name = decl.name.as_str();
        let Some(container) = component.layout_container(name) else {
            fail(eco_format!(
                "it declares the container `{name}` but does not give it"
            ));
            continue;
        };
        let property = declarations
            .properties
            .iter()
            .find(|p| p.name == decl.trigger);
        let values = match (triggers.get(name), property) {
            (Some(values), _) => values.clone(),
            (None, Some(property)) => default_triggers(&property.ty),
            (None, None) => {
                fail(eco_format!(
                    "the container `{name}` is opened by `{}`, which is no property the \
                     component declares",
                    decl.trigger
                ));
                continue;
            }
        };
        if values.is_empty() {
            fail(eco_format!(
                "the container `{name}` has no trigger value to check it with: give the \
                 check some (`Suite::trigger`, `check_containers_with`)"
            ));
        }
        for value in values {
            for shape in Shape::ALL {
                drive(container, name, &value, shape, &mut fail);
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
    fail: &mut dyn FnMut(EcoString),
) {
    let flow = ChildFlow::new(ELEMENT, trigger.clone(), 0);
    let at = |i: usize| {
        eco_format!(
            "`{name}` ({trigger:?}) on {}, region {}",
            shape.name(),
            i + 1
        )
    };
    let mut cx = Lines::new(shape.floats());
    let mut resume: Option<ContainerState> = None;
    // Enough regions for every line one at a time, and the floats.
    let max = LINES as usize * 3 + shape.floats() as usize + 10;
    for i in 0..max {
        let (height, fresh) = shape.region(i);
        let regions = Regions::new(Size::new(Abs::pt(240.0), height), LINE * 5.5, fresh);
        // The same layout twice, from the same state of the stand-in,
        // gives the same result.
        cx.calls = 0;
        let mut twin = cx.clone();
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
        let fragment = match &result {
            ContainerResult::NoFit if fresh => {
                fail(eco_format!(
                    "{}: it returns NoFit on a fresh region, which must take at least a line \
                     or block (`Regions::must_progress`)",
                    at(i)
                ));
                return;
            }
            ContainerResult::NoFit => continue,
            ContainerResult::Done(fragment) | ContainerResult::Break { fragment, .. } => fragment,
        };
        if fragment.location() != ELEMENT {
            fail(eco_format!(
                "{}: its fragment names no instance, or another, where it must name its \
                 flow's (`Fragment::with_location`)",
                at(i)
            ));
        }
        // The parts the core laid out, found in the fragment: each one the
        // core gave, unchanged.
        let mut found = Vec::new();
        parts_in(fragment, &mut found);
        let mut ends = false;
        for part in &found {
            match cx.parts.iter().find(|(given, _)| given == *part) {
                Some((_, end)) => ends |= end,
                None => fail(eco_format!(
                    "{}: it changes a part the core laid out, which it must place unchanged \
                     (`FlowPiece::fragment`)",
                    at(i)
                )),
            }
        }
        if fresh && found.is_empty() {
            fail(eco_format!(
                "{}: it places nothing in a fresh region (`Regions::must_progress`)",
                at(i)
            ));
        }
        match result {
            ContainerResult::Done(_) => {
                if !ends {
                    fail(eco_format!(
                        "{}: it returns Done without the part that ends its flow, which loses \
                         the rest of the flow; where nothing fits in a region that need not \
                         take it, it returns NoFit",
                        at(i)
                    ));
                }
                return;
            }
            ContainerResult::Break { resume: next, .. } => {
                if let Some(p) = next.positions.iter().find(|p| !cx.given.contains(&p.code)) {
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

/// The parts the stand-in laid out that `fragment` holds, looking inside
/// the fragments a container wraps them in.
fn parts_in<'f>(fragment: &'f Fragment, out: &mut Vec<&'f Fragment>) {
    for (_, item) in &fragment.items {
        if let FragmentItem::Group(group) = item {
            if group.location() == PART {
                out.push(group);
            } else {
                parts_in(group, out);
            }
        }
    }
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
        /// It places nothing in a fresh region, but keeps a new state.
        PlacesNothing,
        /// It places a part but keeps the state it started from.
        Stalls,
        /// It asks the core for a region of negative width.
        NegativeRegion,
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
            if fault == Fault::PlacesNothing {
                let empty = Size::new(regions.size.width, Abs::zero());
                let next = cx.flow_into(flow, None, empty, false).next;
                let count = self.1.fetch_add(1, Ordering::SeqCst) as i64;
                return ContainerResult::Break {
                    fragment: Fragment::new(regions.size).with_location(flow.location),
                    resume: ContainerState::new(next.into_iter().collect(), EcoVec::from([count])),
                };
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
            if fault == Fault::NegativeRegion {
                size.width = Abs::pt(-5.0);
            }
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
            let mut fragment = Fragment::new(regions.size);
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
                (Fault::Stalls, Some(next)) => ContainerResult::Break {
                    fragment,
                    resume: resume.cloned().unwrap_or_else(|| {
                        ContainerState::new(EcoVec::from([next]), EcoVec::new())
                    }),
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
        check(
            &Test(fault, AtomicUsize::new(0)),
            &HashMap::new(),
            &mut report,
        );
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
        fails(Fault::DoneEarly, "Done without the part that ends its flow");
        fails(Fault::NoLocation, "names no instance");
        fails(Fault::ChangesParts, "changes a part the core laid out");
        fails(Fault::ForgesPositions, "position the core did not give");
        fails(Fault::Impure, "a container must be pure");
        fails(Fault::IgnoresResume, "does not end in");
        fails(Fault::Spins, "calls the core more than");
        fails(Fault::PlacesNothing, "places nothing in a fresh region");
        fails(Fault::Stalls, "breaks a fresh region where it started");
        fails(
            Fault::NegativeRegion,
            "asks the core for a region of -5.0pt",
        );
    }

    /// Trigger values for a container the component does not declare are
    /// reported, and a keyword trigger checks with its first keyword.
    #[test]
    fn triggers_are_checked() {
        let mut report = Report::default();
        let triggers = HashMap::from([(EcoString::from("flwo"), vec![Value::Bool(true)])]);
        check(
            &Test(Fault::None, AtomicUsize::new(0)),
            &triggers,
            &mut report,
        );
        assert!(
            report
                .of(Check::Containers)
                .any(|f| f.message.contains("`flwo`, which is no container")),
            "{report:?}"
        );
        let words = PropertyType::Keyword(EcoVec::from([Name::new("grid").unwrap()]));
        assert_eq!(
            default_triggers(&words),
            vec![Value::Keyword(Name::new("grid").unwrap())]
        );
    }
}
