//! Layout containers in the core (SPEC §3.3): which element instances open
//! a component's container, and the leaf of the flow that holds the child
//! flow a container lays out. The page builder lays the leaf out
//! (`page::container`).

use std::hash::{Hash, Hasher};
use std::sync::Arc;

use ecow::EcoVec;
use folio_component::{Abs, LayoutContainer, Location, Name, QualifiedName, Registered, Value};
use folio_syntax::Span;

use super::flow::Flow;
use crate::component::ComponentHost;
use crate::hash::Fx;
use crate::style::{ComputedStyle, PropId, Properties};

/// The layout containers of the components in use, each with the property
/// that opens it (SPEC §3.2).
#[derive(Default)]
pub(crate) struct Containers {
    list: Vec<Host>,
    /// The build's properties, which containers read values of.
    props: Option<Arc<Properties>>,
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
    pub(crate) fn new(host: Option<&ComponentHost>, props: &Arc<Properties>) -> Self {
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
        Self {
            list,
            props: Some(props.clone()),
        }
    }

    /// The container an element with `style` opens, with the computed
    /// value of its trigger: the first, in the order the components
    /// declare them, whose trigger is not at its initial value.
    pub(super) fn find(&self, style: &ComputedStyle, props: &Properties) -> Option<(usize, Value)> {
        self.list.iter().enumerate().find_map(|(i, host)| {
            let value = style.value(props, host.trigger)?;
            (*value != host.initial && *value != Value::None).then(|| (i, value.clone()))
        })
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
    /// property of container `index`'s component: to other than its initial
    /// value, and for an inherited property, other than its parent's, which
    /// it would take anyway. Such a block is one the container sees
    /// (#1197).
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
                    let inherited = property.inherited && Some(value) == parent.value(props, id);
                    Some(*value != property.initial && !inherited)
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
    /// A hash of the rest, for the page cache's lookups.
    pub hash: u64,
}

impl ContainerLeaf {
    /// The leaf, with its hash.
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
        let mut leaf = Self {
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
            hash: 0,
        };
        let mut hasher = Fx::default();
        leaf.hash(&mut hasher);
        leaf.hash = hasher.finish();
        leaf
    }
}
