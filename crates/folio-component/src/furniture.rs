//! Page furniture (SPEC §3.2, §7.8): functions a component gives for the
//! `content` of page headers and footers, and the view of a page they read.
//!
//! A component declares each function by name ([`FurnitureDecl`]) and
//! computes its text in
//! [`Component::furniture`](crate::Component::furniture). A stylesheet
//! calls it in a header's or footer's `content` without arguments, as it
//! calls `page-number()`: `page footer { content: turn-over(); }`. The
//! core gives the function a [`PageView`]: the page's number and side, and
//! the running marks (§7.8) set on it and carried into it.

use ecow::{EcoString, EcoVec, eco_format};

use crate::names::{Name, QualifiedName};
use crate::text::Location;

/// The names that the core's own `content` functions have, which a
/// component's furniture function may not take.
pub const RESERVED_FURNITURE: [&str; 3] = ["page-number", "first-mark", "last-mark"];

/// The name of the core's `content` function that prints how many pages a
/// document has (D-1330-1), which a component's furniture function may not
/// take either. It is kept apart from [`RESERVED_FURNITURE`] so that the
/// type of that list stays as interface version 1 published it.
pub const PAGE_COUNT_FURNITURE: &str = "page-count";

/// The names of the core's `content` functions that print the document's
/// fields and pieces in boxes (D-1331-1), which a component's furniture
/// function may not take either.
pub const FIELD_FURNITURE: [&str; 2] = ["field", "piece"];

/// The names of the core's `content` functions that print the number of
/// the deck section a slide is in and how many a deck has (#1638), which
/// a component's furniture function may not take either.
pub const SECTION_FURNITURE: [&str; 2] = ["section-number", "section-count"];

/// The name of the core's `content` function that prints a word in the
/// language of the text (D-2127-1), which a component's furniture function
/// may not take either.
pub const WORD_FURNITURE: &str = "word";

/// The name under which a `content` value holds a graphic primitive drawn
/// in a header or footer (D-2058-1): `furniture-drawing(n)`, the `n`th of
/// its declaration, counted from 0. Stylesheets write the primitive itself,
/// and a component's furniture function may not take the name.
pub const DRAWING_FURNITURE: &str = "furniture-drawing";

/// The graphic primitives (SPEC §9.1) that `content` may draw beside its
/// text (D-2058-1), whose names a component's furniture function may not
/// take either.
pub const GRAPHIC_FURNITURE: [&str; 6] = ["path", "shape", "arrow", "label", "axis", "group"];

/// Whether `name` is the name of one of the core's own `content`
/// functions ([`RESERVED_FURNITURE`], [`PAGE_COUNT_FURNITURE`],
/// [`FIELD_FURNITURE`], [`SECTION_FURNITURE`], [`WORD_FURNITURE`],
/// [`DRAWING_FURNITURE`] and [`GRAPHIC_FURNITURE`]).
pub fn is_reserved_furniture(name: &str) -> bool {
    RESERVED_FURNITURE.contains(&name)
        || name == PAGE_COUNT_FURNITURE
        || FIELD_FURNITURE.contains(&name)
        || SECTION_FURNITURE.contains(&name)
        || name == WORD_FURNITURE
        || name == DRAWING_FURNITURE
        || GRAPHIC_FURNITURE.contains(&name)
}

/// A declaration of a page-furniture function (SPEC §3.2): the name a
/// stylesheet calls it by in `content`.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct FurnitureDecl {
    /// The function's name, unqualified: stylesheets call it as
    /// `name()`. It is unique among the components in use; where two
    /// declare it, the first registered gives it.
    pub name: Name,
    /// Whether its text depends on the class of the page alone (D-1027-1):
    /// its side ([`PageView::left`]), whether it is the last
    /// ([`PageView::last`]), and what is the same on every page of the
    /// document, such as its language. An Office program, which breaks the
    /// pages itself, can then print it: a writer asks for the text of each
    /// class, on a [`PageView`] without marks.
    pub page_class: bool,
}

impl FurnitureDecl {
    /// A function named `name`.
    pub fn new(name: Name) -> Self {
        Self {
            name,
            page_class: false,
        }
    }

    /// The same function, whose text depends on the class of the page
    /// alone ([`Self::page_class`]) or not.
    pub fn with_page_class(mut self, page_class: bool) -> Self {
        self.page_class = page_class;
        self
    }
}

/// A running mark (SPEC §7.8): the text an element sets for headers and
/// footers to print, with the element it comes from.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct Mark {
    /// The element that set it, qualified for a component's element
    /// (`exam.question`) and unqualified for a built-in one (`heading`).
    pub element: QualifiedName,
    /// Its text: the text of the element's first paragraph, with its
    /// marker.
    pub text: EcoString,
    /// The element instance (SPEC §2.3).
    pub location: Location,
    /// Whether it is set on the page; else it is the last of its element
    /// set on a page before, carried into this one.
    pub here: bool,
    /// The element's number, as its counters' values joined by `.` (`3`,
    /// `2.1`), without its numbering pattern; `None` for an element
    /// without one.
    pub number: Option<EcoString>,
}

impl Mark {
    /// A mark of `element` with `text`.
    pub fn new(element: QualifiedName, text: EcoString, location: Location, here: bool) -> Self {
        Self {
            element,
            text,
            location,
            here,
            number: None,
        }
    }

    /// The same mark, of an element with `number`.
    pub fn with_number(mut self, number: Option<EcoString>) -> Self {
        self.number = number;
        self
    }

    /// Whether it is a mark of the element `name`: its qualified name
    /// (`exam.question`), or its name alone (`question`, `heading`).
    pub fn is_of(&self, name: &str) -> bool {
        let element = &self.element;
        element.name.as_str() == name
            || element.namespace.as_ref().is_some_and(|ns| {
                name.strip_prefix(ns.as_str())
                    .and_then(|r| r.strip_prefix('.'))
                    == Some(element.name.as_str())
            })
    }
}

/// What a furniture function sees of a page (SPEC §3.2, §7.8).
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct PageView {
    /// The page's place in the document, counted from 1.
    pub number: usize,
    /// The page's number as `page-number()` prints it (D-881-1): `4`, or
    /// `iv` where the page's `page-numbering` is `"i"`; empty for a page
    /// without a number. A function that prints a page's number prints this.
    pub label: EcoString,
    /// Whether it is a left-hand page: an even one.
    pub left: bool,
    /// The marks it reads: for each element, the last set before the page
    /// (carried in), then those set on it, in document order.
    pub marks: EcoVec<Mark>,
    /// Whether it is the last page with content: nothing of the flow and
    /// no note is left for a page after it.
    pub last: bool,
    /// The document's language, as a BCP 47 tag (`en-GB`, `pl`), for the
    /// words a function prints.
    pub lang: EcoString,
    /// The element instances that the page breaks: they start on it or
    /// before it and continue on the next page.
    pub open: EcoVec<Location>,
    /// In a deck, the number, counted from 1, of the deck section the
    /// page's slide is in, among the deck's outermost sections
    /// ([`Self::sections`]); `None` for a page of no section (#1638).
    pub section: Option<usize>,
    /// In a deck, the titles of its outermost sections, in order; empty
    /// for a document that is not a deck or a deck without sections.
    pub sections: EcoVec<EcoString>,
    /// In a deck, the named fields of the `#slide` the page shows
    /// (D-1638-1), by name: content as its plain text, text, numbers,
    /// booleans and arrays of them.
    pub slide: EcoVec<(EcoString, crate::Value)>,
    /// Whether the page is a slide's, in a deck: furniture that belongs on
    /// paper, such as a note to turn the page, prints nothing there.
    pub deck: bool,
}

impl PageView {
    /// A view of page `number` with `marks`.
    pub fn new(number: usize, left: bool, marks: EcoVec<Mark>) -> Self {
        Self {
            number,
            label: eco_format!("{number}"),
            left,
            marks,
            last: false,
            lang: EcoString::new(),
            open: EcoVec::new(),
            section: None,
            sections: EcoVec::new(),
            slide: EcoVec::new(),
            deck: false,
        }
    }

    /// The same view, of a page whose number is printed as `label`
    /// (D-881-1).
    pub fn with_label(mut self, label: impl Into<EcoString>) -> Self {
        self.label = label.into();
        self
    }

    /// The same view, of the last page with content or not.
    pub fn with_last(mut self, last: bool) -> Self {
        self.last = last;
        self
    }

    /// The same view, of a document in language `lang`.
    pub fn with_lang(mut self, lang: impl Into<EcoString>) -> Self {
        self.lang = lang.into();
        self
    }

    /// The same view, with the element instances the page breaks.
    pub fn with_open(mut self, open: EcoVec<Location>) -> Self {
        self.open = open;
        self
    }

    /// The same view, of a page in the deck section numbered `section`
    /// (from 1) of a deck whose outermost sections have the titles
    /// `sections` (#1638).
    pub fn with_sections(mut self, section: Option<usize>, sections: EcoVec<EcoString>) -> Self {
        self.section = section;
        self.sections = sections;
        self
    }

    /// The same view, of a page of a slide whose named fields are `slide`
    /// (D-1638-1).
    pub fn with_slide(mut self, slide: EcoVec<(EcoString, crate::Value)>) -> Self {
        self.slide = slide;
        self
    }

    /// The same view, of a slide's page in a deck or of a document's page.
    pub fn with_deck(mut self, deck: bool) -> Self {
        self.deck = deck;
        self
    }

    /// The named field `name` of the slide the page shows (D-1638-1).
    pub fn slide_field(&self, name: &str) -> Option<&crate::Value> {
        self.slide.iter().find(|(n, _)| n == name).map(|(_, v)| v)
    }

    /// Whether the page breaks the element instance of `mark`: it
    /// continues on the next page.
    pub fn continues(&self, mark: &Mark) -> bool {
        self.open.contains(&mark.location)
    }

    /// The first mark of element `name` set on the page, or the last set
    /// before it where none is (`first-mark(..)`).
    pub fn first_mark(&self, name: &str) -> Option<&Mark> {
        let mut of = self.marks.iter().filter(|m| m.is_of(name));
        let mut carried = None;
        for mark in of.by_ref() {
            if mark.here {
                return Some(mark);
            }
            carried = Some(mark);
        }
        carried
    }

    /// The last mark of element `name` set on the page, or the last set
    /// before it where none is (`last-mark(..)`).
    pub fn last_mark(&self, name: &str) -> Option<&Mark> {
        self.marks.iter().rev().find(|m| m.is_of(name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mark(element: &str, text: &str, here: bool) -> Mark {
        Mark::new(
            QualifiedName::new(element).unwrap(),
            text.into(),
            Location::DETACHED,
            here,
        )
    }

    #[test]
    fn first_and_last_marks() {
        let view = PageView::new(
            3,
            false,
            EcoVec::from([
                mark("heading", "1 Forces", false),
                mark("exam.question", "Question 2", false),
                mark("heading", "2 Energy", true),
                mark("heading", "3 Waves", true),
            ]),
        );
        assert_eq!(view.first_mark("heading").unwrap().text, "2 Energy");
        assert_eq!(view.last_mark("heading").unwrap().text, "3 Waves");
        assert_eq!(view.first_mark("question").unwrap().text, "Question 2");
        assert_eq!(view.last_mark("exam.question").unwrap().text, "Question 2");
        assert!(view.first_mark("section").is_none());
    }
}
