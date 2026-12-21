//! The States extension point (SPEC §3.2, §3.5): the named states of a
//! component's elements, which stylesheets address as pseudo-classes
//! (`countdown:warning { color: $warn; }`).
//!
//! A state rule may set paint properties and `state-effect` only, so a
//! change of state repaints an element without laying anything out again;
//! the core reports a layout-affecting property in one as an error at its
//! declaration. A dynamic element's [`RuntimeSignature`] names the states
//! its view can be in (SPEC §10.5); they are the states declared here for
//! its element.
//!
//! [`RuntimeSignature`]: crate::RuntimeSignature

use ecow::EcoVec;

use crate::Name;

/// The names a state cannot take: the structural and step pseudo-classes
/// of the stylesheet language (SPEC §5.1), and `not`, which it reserves.
pub const RESERVED_STATES: &[&str] = &[
    "first", "last", "nth", "nth-col", "has", "step", "left", "right", "not",
];

/// The named states of one of a component's elements (SPEC §3.2), such as
/// a countdown's `running`, `warning` and `expired`. Each is a pseudo-class
/// of the element in stylesheets: `countdown:warning` selects a countdown
/// while it is in its warning state.
///
/// An element that a dynamic element's fallback holds, such as a timer's
/// arc, may have the dynamic element's states too: it is in them with it
/// (SPEC §10.5), so that `timer-arc:warning` styles the arc alone.
///
/// It is `#[non_exhaustive]`: build one with [`StateDecl::new`].
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct StateDecl {
    /// The element, one of the component's.
    pub element: Name,
    /// Its states, each named once, none with a name of
    /// [`RESERVED_STATES`].
    pub states: EcoVec<Name>,
}

impl StateDecl {
    /// The states of an element.
    pub fn new(element: Name, states: impl IntoIterator<Item = Name>) -> Self {
        Self {
            element,
            states: states.into_iter().collect(),
        }
    }

    /// Whether the element has a state.
    pub fn has(&self, state: &str) -> bool {
        self.states.iter().any(|s| s.as_str() == state)
    }
}
