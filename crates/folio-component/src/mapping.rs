//! Target mappings (SPEC §3.2, §3.5): the targets a component maps its
//! elements to itself, and what an element becomes on any other target.
//!
//! PDF and the live target are laid out by the core, which sets every
//! element, a component's included, through its styles and templates. DOCX
//! and PPTX are written from the styled tree (SPEC §11), element by
//! element, so each of a component's elements needs a mapping there: the
//! component's own, or else the fallback chain of SPEC §3.5, which
//! [`resolve_mapping`] works out. A missing mapping never fails a build.

use ecow::EcoVec;

use crate::names::{Name, Target};

/// The targets written from the styled tree, element by element, rather
/// than laid out by the core (SPEC §11): those for which an element needs
/// a target mapping.
pub const MAPPED_TARGETS: &[Target] = &[Target::Docx, Target::Pptx];

/// What one of a component's elements becomes on a target the component
/// does not map it to: the generic mapping of SPEC §3.5 that it declares.
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum Fallback {
    /// The generic template export of SPEC §5.3: the element as its render
    /// template exports, by the template's Office class, or, for an element
    /// shown without a template, its content as text in the style its
    /// `export-name` names.
    #[default]
    Export,
    /// A picture of the element as Folio lays it out.
    Picture,
    /// Its content flattened to text, in the style its `export-name` names,
    /// whatever its template.
    Text,
}

/// The target mapping of one of a component's elements (SPEC §3.2): the
/// targets the component maps it to itself, and the generic mapping it
/// falls back to on the others. An element without a declaration is mapped
/// to the targets of the component's manifest and falls back to
/// [`Fallback::Export`].
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct MappingDecl {
    /// The element, by its name in the component's namespace.
    pub element: Name,
    /// The targets of [`MAPPED_TARGETS`] the component maps the element to
    /// itself. Another target is an error when the component is
    /// registered: the core lays the element out there.
    pub targets: EcoVec<Target>,
    /// What the element becomes on the other targets.
    pub fallback: Fallback,
}

impl MappingDecl {
    /// The mapping of an element: mapped by the component to `targets`,
    /// with the fallback [`Fallback::Export`] elsewhere.
    pub fn new(element: Name, targets: impl IntoIterator<Item = Target>) -> Self {
        Self {
            element,
            targets: targets.into_iter().collect(),
            fallback: Fallback::Export,
        }
    }

    /// The same mapping with another fallback.
    pub fn with_fallback(mut self, fallback: Fallback) -> Self {
        self.fallback = fallback;
        self
    }
}

/// How the template an element is shown with exports to Office (SPEC
/// §5.3): the row of the table there that it falls in, by the most
/// demanding primitive it uses.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash)]
#[non_exhaustive]
pub enum ExportClass {
    /// Block properties only: a paragraph style named by `export-name`, or
    /// in PowerPoint the master's text styles or a formatted shape.
    Block,
    /// A header row above the body: a one-cell table with a named table
    /// style, or grouped shapes.
    HeaderBody,
    /// A `grid` with several cells: a table with a named table style.
    Grid,
    /// Graphic primitives: a picture, or editable shapes with
    /// `export-as: native`.
    Graphic,
}

/// What a DOCX or PPTX writer emits for one instance of an element: the
/// step of the fallback chain (SPEC §3.5) that maps it.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum Mapping {
    /// The component's own mapping for the target.
    Component,
    /// The generic template export of SPEC §5.3, by its template's class.
    Template(ExportClass),
    /// A picture of the element as Folio lays it out.
    Picture,
    /// Its content as text, in the style its `export-name` names.
    Text,
    /// A placeholder that names the element, with a warning: nothing else
    /// in the chain can show it.
    Placeholder,
    /// Part of a drawing that a graphic generator draws (SPEC §3.2): the
    /// generator's element or one of its component's elements inside it,
    /// on a target the component does not map it to, exported as the
    /// drawing's picture, as `#draw`'s drawings are (D-948-1). It is not a
    /// fallback, and the component's `export` is not called for it.
    Drawing,
}

impl Mapping {
    /// Whether the mapping is one of the fallbacks rather than the
    /// component's own or a generated drawing's.
    pub fn is_fallback(self) -> bool {
        !matches!(self, Self::Component | Self::Drawing)
    }
}

/// What the fallback chain reads of one instance of an element.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct MappingFacts {
    /// The export class of the template the instance is shown with, if it
    /// is shown with one.
    pub template: Option<ExportClass>,
    /// Whether it holds content that can be flattened to text: a body,
    /// slot or content field that is not empty, or an aggregate's value.
    pub content: bool,
}

impl MappingFacts {
    /// The facts of an instance shown with a template of class `template`,
    /// if any, that holds content or not.
    pub fn new(template: Option<ExportClass>, content: bool) -> Self {
        Self { template, content }
    }
}

/// Resolves the fallback chain of SPEC §3.5 for one instance of an element
/// on `target`: the component's own mapping where it maps the element to
/// the target, else the element's generic mapping, else a placeholder.
///
/// `targets` are the targets the component maps the element to and
/// `fallback` its declared fallback ([`MappingDecl`]). The generic mapping
/// is [`Mapping::Template`] for an instance shown with a template, under
/// [`Fallback::Export`]; a picture where the element falls back to one;
/// and its text otherwise, which needs content to flatten: an instance
/// shown without a template that holds no content (a bodiless element
/// whose fields only its own mapping reads) gets a placeholder.
///
/// It is pure, so a writer may call it for each instance. On a target laid
/// out by the core (not one of [`MAPPED_TARGETS`]), every element is
/// [`Mapping::Component`]: the core's layout of it is its mapping.
pub fn resolve_mapping(
    target: Target,
    targets: &[Target],
    fallback: Fallback,
    facts: MappingFacts,
) -> Mapping {
    if !MAPPED_TARGETS.contains(&target) || targets.contains(&target) {
        return Mapping::Component;
    }
    match (fallback, facts.template) {
        (Fallback::Picture, _) => Mapping::Picture,
        (Fallback::Export, Some(class)) => Mapping::Template(class),
        (Fallback::Export | Fallback::Text, _) if facts.content => Mapping::Text,
        _ => Mapping::Placeholder,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLOCK: MappingFacts = MappingFacts {
        template: None,
        content: true,
    };

    #[test]
    fn the_component_maps_its_targets() {
        let mapping = resolve_mapping(Target::Pptx, &[Target::Pptx], Fallback::Export, BLOCK);
        assert_eq!(mapping, Mapping::Component);
    }

    #[test]
    fn the_core_lays_out_fixed_targets() {
        for target in [Target::Pdf, Target::Live] {
            assert_eq!(
                resolve_mapping(target, &[], Fallback::Text, MappingFacts::new(None, false)),
                Mapping::Component
            );
        }
    }

    #[test]
    fn the_chain_falls_back_in_order() {
        let templated = MappingFacts::new(Some(ExportClass::Grid), true);
        let empty = MappingFacts::new(None, false);
        let pptx =
            |fallback, facts| resolve_mapping(Target::Pptx, &[Target::Docx], fallback, facts);
        assert_eq!(
            pptx(Fallback::Export, templated),
            Mapping::Template(ExportClass::Grid)
        );
        assert_eq!(pptx(Fallback::Export, BLOCK), Mapping::Text);
        assert_eq!(pptx(Fallback::Text, templated), Mapping::Text);
        assert_eq!(pptx(Fallback::Picture, empty), Mapping::Picture);
        assert_eq!(pptx(Fallback::Export, empty), Mapping::Placeholder);
        assert_eq!(pptx(Fallback::Text, empty), Mapping::Placeholder);
    }
}
