//! Layout containers in the core (SPEC §3.3): which element instances open
//! a component's container, and the leaf of the flow that holds the child
//! flow a container lays out. The page builder lays the leaf out
//! (`page::container`).

use std::sync::Arc;

use ecow::{EcoString, EcoVec};
use folio_component::{
    Abs, ChildFlow, LayoutContainer, Location, Name, QualifiedName, Registered, Target, Value,
};
use folio_syntax::Span;

use super::flow::Flow;
use super::grid::MeasureCx;
use super::master::BreakBefore;
use crate::component::ComponentHost;
use crate::style::{ComputedStyle, PropId, Properties, Styled};

/// The layout containers of the components in use, each with the property
/// that opens it (SPEC §3.2).
#[derive(Default)]
pub(crate) struct Containers {
    list: Vec<Host>,
    /// The build's properties, which containers read values of.
    props: Option<Arc<Properties>>,
    /// The page masters whose page opens one for the body (#1120), the
    /// default's `None`, each with the container and the page's style.
    masters: Vec<(Option<EcoString>, usize, Value, ComputedStyle)>,
    /// Whether the build's layout only measures: for Word and PowerPoint,
    /// which set their own pages.
    measures_only: bool,
}

/// A container in use.
struct Host {
    /// The property that opens it.
    trigger: PropId,
    /// The property's initial value, where the container stays closed.
    initial: Value,
    /// Its component.
    component: Registered,
    /// Its name within the component.
    name: Name,
}

impl Containers {
    /// The containers the components in use declare whose trigger the
    /// build's properties know.
    pub(crate) fn new(host: Option<&ComponentHost>, styled: &Styled, target: Target) -> Self {
        let props = &styled.properties;
        let mut list = Vec::new();
        for component in host.into_iter().flat_map(ComponentHost::components) {
            let namespace = component.manifest.namespace();
            for decl in &component.declarations.containers {
                let name = QualifiedName::qualified(namespace.clone(), decl.trigger.clone());
                let Some(trigger) = props.find(&name) else {
                    continue;
                };
                list.push(Host {
                    trigger,
                    initial: props.get(trigger).initial.clone(),
                    component: component.clone(),
                    name: decl.name.clone(),
                });
            }
        }
        let mut containers = Self {
            list,
            props: Some(props.clone()),
            masters: Vec::new(),
            measures_only: matches!(target, Target::Docx | Target::Pptx),
        };
        // A later page's style, on the right, as the page builder reads it.
        let names = styled.masters.iter().filter_map(|m| m.name.as_ref());
        for name in std::iter::once(None).chain(names.map(Some)) {
            if containers.masters.iter().any(|(n, ..)| n.as_ref() == name) {
                continue;
            }
            let page = &styled
                .master(name.map(EcoString::as_str), false, false)
                .page;
            if let Some((index, trigger)) = containers.find(page, props) {
                let master = (name.cloned(), index, trigger, page.clone());
                containers.masters.push(master);
            }
        }
        containers
    }

    /// Whether a block that breaks as `before` starts the pages of a named
    /// master whose page opens a container, which the block's content is
    /// then laid out in (#1120).
    pub(super) fn opens_on(&self, before: &BreakBefore) -> bool {
        matches!(before, BreakBefore::Named(name) if self.on_master(Some(name)).is_some())
    }

    /// The container the page of master `name` opens for the body (`None`
    /// for the default master), with its trigger's value and the page's
    /// style (#1120).
    pub(super) fn on_master(
        &self,
        name: Option<&EcoString>,
    ) -> Option<(usize, &Value, &ComputedStyle)> {
        self.masters
            .iter()
            .find(|(n, ..)| n.as_ref() == name)
            .map(|(_, index, trigger, style)| (*index, trigger, style))
    }

    /// The width container `index`, opened by `trigger` on an element at
    /// `location` of `style`, sets its flow's blocks at in a content box
    /// `width` wide (`LayoutContainer::flow_width`), where that is
    /// narrower.
    pub(super) fn flow_width(
        &self,
        index: usize,
        trigger: &Value,
        location: Location,
        style: &ComputedStyle,
        width: Abs,
    ) -> Option<Abs> {
        let cx = MeasureCx::values(self, index, style);
        let flow = ChildFlow::new(location, trigger.clone(), 0);
        self.get(index)?
            .flow_width(&flow, width, &cx)
            .filter(|w| w.to_pt().is_finite() && *w >= Abs::zero() && *w < width)
    }

    /// The container an element with `style` opens, with the computed
    /// value of its trigger: the first, in the order the components
    /// declare them, whose trigger is not at its initial value.
    pub(super) fn find(&self, style: &ComputedStyle, props: &Properties) -> Option<(usize, Value)> {
        let size = font_size(style, props);
        self.list.iter().enumerate().find_map(|(i, host)| {
            let value = style.value(props, host.trigger)?;
            // An initial value in `em` computes to a length (#1204).
            (*value != initial_at(&host.initial, size) && *value != Value::None)
                .then(|| (i, value.clone()))
        })
    }

    /// Whether an element with `style` opens a container.
    pub(crate) fn opened_by(&self, style: &ComputedStyle, props: &Properties) -> bool {
        self.find(style, props).is_some()
    }

    /// Whether the build's layout only measures, for a target that sets
    /// its own pages.
    pub(super) fn measures_only(&self) -> bool {
        self.measures_only
    }

    /// How many containers the components in use declare.
    pub(super) fn len(&self) -> usize {
        self.list.len()
    }

    /// Container `index`, as its component gives it.
    pub(super) fn get(&self, index: usize) -> Option<&dyn LayoutContainer> {
        let host = self.list.get(index)?;
        host.component.layout_container(host.name.as_str())
    }

    /// Whether container `index` sets a block of `style` across its
    /// columns rather than in one, by the property its declaration names
    /// for that (`OfficeColumns::span`, SPEC §3.2), at the keyword `all`.
    pub(super) fn spans(&self, index: usize, style: &ComputedStyle) -> bool {
        let Some(host) = self.list.get(index) else {
            return false;
        };
        let span = host
            .component
            .declarations
            .containers
            .iter()
            .find(|d| d.name == host.name)
            .and_then(|d| d.office_columns.as_ref())
            .and_then(|c| c.span.clone());
        span.and_then(|name| self.value_of(index, style, name.as_str()))
            .is_some_and(|v| matches!(&v, Value::Keyword(k) if k.as_str() == "all"))
    }

    /// The qualified name of container `index`, for diagnostics.
    pub(super) fn name(&self, index: usize) -> String {
        self.list.get(index).map_or_else(String::new, |host| {
            format!("{}.{}", host.component.manifest.namespace(), host.name)
        })
    }

    /// The computed value of property `name` of the element of `leaf`: a
    /// property of the container's component unqualified, or a built-in
    /// one, or any qualified.
    pub(super) fn value(&self, leaf: &ContainerLeaf, name: &str) -> Option<Value> {
        self.value_of(leaf.index, &leaf.style, name)
    }

    /// The computed value of property `name` for a block of `style` that
    /// container `index` opens on, as [`Containers::value`] reads it.
    pub(super) fn value_of(
        &self,
        index: usize,
        style: &ComputedStyle,
        name: &str,
    ) -> Option<Value> {
        let props = self.props.as_deref()?;
        let namespace = self.list.get(index)?.component.manifest.namespace();
        let id = match QualifiedName::new(name)? {
            qualified @ QualifiedName {
                namespace: Some(_), ..
            } => props.find(&qualified)?,
            unqualified => props
                .find(&QualifiedName::qualified(
                    namespace,
                    unqualified.name.clone(),
                ))
                .or_else(|| props.find(&unqualified))?,
        };
        style.value(props, id).cloned()
    }

    /// Whether a block of `style`, inside a block of `parent`, sets a
    /// property of container `index`'s component: to other than the value
    /// it would take where nothing declares it, its parent's for an
    /// inherited property, and otherwise its initial value as computed in
    /// the block, an initial value in `em` at the block's font size, as the
    /// style stage computes it (#1204). Such a block is one the container
    /// sees (#1197).
    pub(super) fn sets_any(
        &self,
        index: usize,
        style: &ComputedStyle,
        parent: &ComputedStyle,
    ) -> bool {
        let (Some(props), Some(host)) = (self.props.as_deref(), self.list.get(index)) else {
            return false;
        };
        let namespace = host.component.manifest.namespace();
        let size = font_size(style, props);
        host.component.declarations.properties.iter().any(|decl| {
            props
                .find(&QualifiedName::qualified(
                    namespace.clone(),
                    decl.name.clone(),
                ))
                .and_then(|id| {
                    let value = style.value(props, id)?;
                    let property = props.get(id);
                    // An inherited property is set where it differs from the
                    // value it inherits; another, where it is not initial.
                    if property.inherited && Some(value) == parent.value(props, id) {
                        return Some(false);
                    }
                    Some(*value != initial_at(&property.initial, size))
                })
                .unwrap_or(false)
        })
    }

    /// The computed values, for a block of `style`, of the properties of
    /// container `index`'s component, by their unqualified names (SPEC
    /// §3.3, D-1126-1).
    pub(super) fn values(&self, index: usize, style: &ComputedStyle) -> EcoVec<(Name, Value)> {
        let (Some(props), Some(host)) = (self.props.as_deref(), self.list.get(index)) else {
            return EcoVec::new();
        };
        let namespace = host.component.manifest.namespace();
        host.component
            .declarations
            .properties
            .iter()
            .filter_map(|decl| {
                let id = props.find(&QualifiedName::qualified(
                    namespace.clone(),
                    decl.name.clone(),
                ))?;
                Some((decl.name.clone(), style.value(props, id)?.clone()))
            })
            .collect()
    }
}

/// The font size a block of `style` computes `em` lengths at, 11pt where it
/// has none, as the style stage takes it.
fn font_size(style: &ComputedStyle, props: &Properties) -> Abs {
    match style.value(props, super::builtin(props, "font-size")) {
        Some(Value::Length(size)) => *size,
        _ => Abs::pt(11.0),
    }
}

/// An initial value as the style stage computes it in a block of font size
/// `size`: its `em` lengths absolute (`style::computed`).
fn initial_at(value: &Value, size: Abs) -> Value {
    match value {
        Value::Em(em) => Value::Length(em.at(size)),
        Value::Array(items) => Value::Array(items.iter().map(|v| initial_at(v, size)).collect()),
        other => other.clone(),
    }
}

/// A leaf of the flow that a layout container lays out (SPEC §3.3): the
/// content of the element instance that opened it, as a flow of its own
/// whose outermost box is the element's content box. The element's own box
/// stays in the outer flow, around the leaf.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(super) struct ContainerLeaf {
    /// The container, as an index into the build's [`Containers`].
    pub index: usize,
    /// The computed value of the property that opened it.
    pub trigger: Value,
    /// The element instance.
    pub location: Location,
    /// The element.
    pub span: Span,
    /// The element's style, which [`LayoutCx::value`](folio_component::LayoutCx::value)
    /// reads.
    pub style: ComputedStyle,
    /// The blocks of the child flow a container sees, in order: its
    /// top-level blocks, looking through those that draw no box of their
    /// own, such as sections (#1197); each the leaf it starts at, its
    /// instance and its style, `None` for a paragraph in no such block,
    /// which [`LayoutCx::peek`](folio_component::LayoutCx::peek) reads
    /// (D-1126-1).
    pub blocks: Vec<(usize, Option<Location>, Option<ComputedStyle>)>,
    /// The child flow, built for a body `body` wide, its outermost box the
    /// element's content box.
    pub flow: Flow,
    /// Where the content box starts from the left of the body, and how wide
    /// it is, in a body `body` wide.
    pub x: Abs,
    pub width: Abs,
    /// The width of the body the child flow was built for.
    pub body: Abs,
    /// How tall the child flow is, unbroken, as one column.
    pub height: Abs,
    /// The lines of the space it lies over (`display: overlay`, SPEC §6.3).
    pub over: Option<super::overlay::SetOver>,
    /// Over such lines, how tall the container sets the whole of it in one
    /// region, which the lines left empty below it are counted by.
    pub alone: Option<Abs>,
    /// Whether its container is to keep to the width its flow was built
    /// for ([`LayoutCx::keeps_width`](folio_component::LayoutCx::keeps_width)).
    pub keeps_width: bool,
    /// Whether it stands in a note, whose lines the page reports at the width
    /// it sets them at (SPEC §7.8, D-1988-1).
    pub in_note: bool,
    /// Whether the build's layout only measures ([`Containers::measures_only`]),
    /// so that the core finds no ways to stretch the flow.
    pub measured: bool,
}

/// A block of a child flow as [`ContainerLeaf::blocks`] holds it.
type PeekedBlock = (usize, Option<Location>, Option<ComputedStyle>);

/// The part of a container's child flow that its layout read (#1195):
/// the leaves `lo..hi`, laid out, and the blocks that start among them;
/// with `end` the flow's end too, its length, its end boundary and the
/// floats anchored after its last leaf, `hi` being its length then; and
/// the blocks that start in `peek`, as the look-ahead tells of them
/// ([`LayoutCx::peek`](folio_component::LayoutCx::peek)): each block's
/// start, instance and style and its first leaf's boxes and kind, with
/// the flow's length where `len`, where a block ends at the flow's end. A
/// page of the container is the same while the leaf is the same in that
/// part ([`ContainerLeaf::same_within`]).
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub(super) struct ContainerRead {
    pub lo: usize,
    pub hi: usize,
    pub end: bool,
    pub peek: (usize, usize),
    pub len: bool,
}

impl ContainerRead {
    /// Nothing read yet.
    pub(super) const NONE: Self = Self {
        lo: usize::MAX,
        hi: 0,
        end: false,
        peek: (usize::MAX, 0),
        len: false,
    };

    /// With leaves `lo..hi` read too.
    pub(super) fn touch(&mut self, lo: usize, hi: usize) {
        if lo < hi {
            self.lo = self.lo.min(lo);
            self.hi = self.hi.max(hi);
        }
    }

    /// With the blocks that start in `lo..hi` peeked at too.
    pub(super) fn touch_peek(&mut self, lo: usize, hi: usize) {
        if lo < hi {
            self.peek = (self.peek.0.min(lo), self.peek.1.max(hi));
        }
    }

    /// With both reads.
    pub(super) fn merge(self, other: Self) -> Self {
        let mut out = self;
        out.touch(other.lo, other.hi);
        out.touch_peek(other.peek.0, other.peek.1);
        out.end |= other.end;
        out.len |= other.len;
        out
    }
}

impl ContainerLeaf {
    /// Whether `other`, the leaf at the same place of another flow, gives
    /// a container what this one gave it where its layout read `read`:
    /// the same container, trigger, element, style and widths, and the
    /// same child flow in that part (#1195).
    pub(super) fn same_within(&self, other: &Self, read: ContainerRead) -> bool {
        if self.index != other.index
            || self.trigger != other.trigger
            || self.location != other.location
            || self.span != other.span
            || self.x != other.x
            || self.width != other.width
            || self.body != other.body
            || self.style != other.style
            || self.over != other.over
            || self.keeps_width != other.keeps_width
            || self.measured != other.measured
        {
            return false;
        }
        let (a, b) = (&self.flow, &other.flow);
        if (read.end || read.len) && a.items.len() != b.items.len() {
            return false;
        }
        fn blocks(leaf: &ContainerLeaf, lo: usize, hi: usize) -> &[PeekedBlock] {
            let first = leaf.blocks.partition_point(|(start, ..)| *start < lo);
            let last = leaf.blocks.partition_point(|(start, ..)| *start < hi);
            &leaf.blocks[first..last.max(first)]
        }
        // The blocks peeked at: what the look-ahead tells of each, its
        // start, its values, whether its box lets a region break it (the
        // box found by its instance, which the container does not see)
        // and the kind of its first leaf.
        let (lo, hi) = read.peek;
        if lo < hi {
            let (x, y) = (blocks(self, lo, hi), blocks(other, lo, hi));
            let seen = |flow: &Flow, (start, location, _): &PeekedBlock| {
                let item = flow.items.get(*start)?;
                let boxed = match location {
                    Some(location) => item.stack.iter().find(|(_, l)| l == location),
                    None => item.stack.last(),
                }
                .map(|(b, _)| (b.breakable, b.keep_together));
                Some((boxed, std::mem::discriminant(&item.leaf)))
            };
            let same = x.len() == y.len()
                && x.iter()
                    .zip(y)
                    .all(|(p, q)| p.0 == q.0 && p.2 == q.2 && seen(a, p) == seen(b, q));
            if !same {
                return false;
            }
        }
        // The leaves laid out, whole: none, but for the end, where nothing
        // else was read.
        let lo = match (read.lo <= read.hi, read.end) {
            (true, _) => read.lo,
            (false, true) => a.items.len(),
            (false, false) => return true,
        };
        let hi = if read.end {
            if a.end != b.end || a.floats != b.floats || a.beside != b.beside {
                return false;
            }
            a.items.len()
        } else {
            read.hi
        };
        if lo >= hi {
            return true;
        }
        if hi > a.items.len() || hi > b.items.len() || a.items[lo..hi] != b.items[lo..hi] {
            return false;
        }
        blocks(self, lo, hi) == blocks(other, lo, hi)
    }

    /// The leaf.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        index: usize,
        trigger: Value,
        location: Location,
        span: Span,
        style: ComputedStyle,
        blocks: Vec<(usize, Option<Location>, Option<ComputedStyle>)>,
        flow: Flow,
        (x, width, body): (Abs, Abs, Abs),
        height: Abs,
    ) -> Self {
        Self {
            index,
            trigger,
            location,
            span,
            style,
            blocks,
            flow,
            x,
            width,
            body,
            height,
            over: None,
            alone: None,
            keeps_width: false,
            in_note: false,
            measured: false,
        }
    }
}
