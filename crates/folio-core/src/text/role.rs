//! What an element is to layout: its role, and whether content is inline.

use folio_component::{ElementKind, Name, QualifiedName, Value};

use crate::eval::{Content, Element, Node};
use crate::style::{ComputedStyle, Properties, StyledNode, builtin_id};

/// The node of an element's part `name`, if it has one.
pub(super) fn part_node<'a>(node: &'a StyledNode, name: &Name) -> Option<&'a StyledNode> {
    node.children
        .iter()
        .find(|child| matches!(&child.name, crate::style::NodeName::Part(n) if n == name))
}

/// Whether an element is the built-in element of a name.
pub(super) fn is_builtin(name: &QualifiedName, builtin: &str) -> bool {
    name.namespace.is_none() && name.name.as_str() == builtin
}

/// Whether content is inline: it has text, or an inline element or a note.
/// Content of blocks has neither: the document model groups inline content
/// between blocks into paragraphs.
pub(crate) fn is_inline(content: &Content) -> bool {
    content.nodes().iter().any(|node| match node {
        Node::Text { .. } | Node::Space(_) | Node::Linebreak(_) | Node::Quote { .. } => true,
        Node::Element(element) => matches!(element.kind, ElementKind::Inline | ElementKind::Note),
        _ => false,
    })
}

/// Where layout puts an element (SPEC §7.5): what its `placement` asks
/// for, or, where that is `auto`, what its declared kind says (§4.3).
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub(crate) enum LayoutRole {
    /// In the flow, or in a line, where it is written.
    Flow,
    /// Placed by the page builder, as a figure is.
    Float,
    /// In the margin column beside its anchor (SPEC §7.6).
    Margin,
}

/// The layout role of `element` styled `style`. Inline elements, slides,
/// footnotes and the parts lists and tables are made of stay what their
/// kind says.
pub(crate) fn layout_role(
    element: &Element,
    style: &ComputedStyle,
    props: &Properties,
) -> LayoutRole {
    let fixed = matches!(element.kind, ElementKind::Inline | ElementKind::Slide)
        || element.name.namespace.is_none()
            && matches!(
                element.name.name.as_str(),
                "footnote" | "doc" | "cell" | "list-item" | "enum-item" | "terms-item"
            );
    if fixed {
        return declared_role(element);
    }
    match style.value(props, builtin_id!("placement")) {
        Some(Value::Keyword(k)) => match k.as_str() {
            "here" => LayoutRole::Flow,
            "margin" => LayoutRole::Margin,
            _ => LayoutRole::Float,
        },
        _ => declared_role(element),
    }
}

/// The layout role the kind of `element` gives it: that of `placement:
/// auto`. A note other than the footnote is a margin note, so a sidenote,
/// a margin figure, or one a component or the project declares (#1334).
pub(crate) fn declared_role(element: &Element) -> LayoutRole {
    match element.kind {
        ElementKind::Float => LayoutRole::Float,
        ElementKind::Note if !is_builtin(&element.name, "footnote") => LayoutRole::Margin,
        _ => LayoutRole::Flow,
    }
}

/// Whether `element` is a margin note by its kind (SPEC §7.6): an element
/// of kind `note` other than the footnote, so a sidenote, a margin figure,
/// or one a component or the project declares (#1334), wherever its
/// `placement` puts it.
pub fn is_margin_note(element: &Element) -> bool {
    declared_role(element) == LayoutRole::Margin
}
