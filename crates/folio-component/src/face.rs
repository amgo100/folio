//! Faces (SPEC §3.2, §10.5, D-1641-1): how a package draws a dynamic
//! element of another component, such as a timer, from its state and its
//! published values.
//!
//! A component whose dynamic element is shown as a drawing (the element of
//! a [`GeneratorDecl`](crate::GeneratorDecl) its fallback makes) draws it
//! with its own generator, and a stylesheet may choose another face for
//! it: `timer-face { face: house.ring(); }`. A package declares the face by
//! name ([`FaceDecl`]) with the function of its entry file that draws it,
//! which the core calls for each state the element passes through
//! ([`RuntimeBehaviour::schedule`](crate::RuntimeBehaviour::schedule))
//! when it lays the drawing out, and for each view in a live presentation.

use crate::names::Name;

/// A declaration of a face: the name a stylesheet's `face` calls it by.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct FaceDecl {
    /// The face's name, unqualified: stylesheets call it as `name()`.
    pub name: Name,
}

impl FaceDecl {
    /// A face named `name`.
    pub fn new(name: Name) -> Self {
        Self { name }
    }
}
