//! The slide-element extension point (SPEC §3.2, §11.3, D-1314-1): the
//! elements of a component whose instances start a slide in a deck build.
//!
//! Slides are explicit (D-1014-1): a slide is a `#slide[..]`, and nothing
//! else is, with one exception. A component may declare that an element of
//! its own is a slide when its document is built as a deck, so that one
//! source makes a paper and a deck of it: the exam component declares its
//! `question`, and a mark scheme built to PowerPoint is a deck with a slide
//! per question. Each instance of a declared element that stands outside
//! every slide is then a slide of its own, with what it holds, as a
//! `#slide` around it would be; in a build that makes no deck, such as the
//! paper's PDF, it is the block it always is. The core decides which
//! builds make decks (`presentation`, SPEC §11.3).

use crate::Name;

/// One of a component's elements whose instances start a slide in a deck
/// build (SPEC §3.2, D-1314-1): the exam component's `question`. The
/// element is a block of the component's own.
///
/// It is `#[non_exhaustive]`: build one with [`SlideDecl::new`].
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct SlideDecl {
    /// The element, one of the component's blocks.
    pub element: Name,
}

impl SlideDecl {
    /// The declaration that an element's instances start slides.
    pub fn new(element: Name) -> Self {
        Self { element }
    }
}
