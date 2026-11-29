//! Built-in properties looked up by name, through a table made once
//! ([`builtin`]).

use std::collections::HashMap;
use std::hash::BuildHasherDefault;
use std::sync::LazyLock;

use super::props::{PropId, Properties, Property};
use crate::layout::Fx;

/// The id of a built-in property, as [`Properties::builtin`] finds it, from
/// a table made once. Every registry registers the built-in properties
/// first and in one order, so their ids are the same in all of them; an id
/// whose property in `props` has another name is looked up in `props`
/// instead. Layout, the text stage and font
/// selection look built-in properties up by name for every block, paragraph
/// and segment, some 500,000 times per edit of the reference document, and
/// a hash of the name costs less than the registry's search (#409).
pub(crate) fn builtin(props: &Properties, name: &str) -> PropId {
    type Ids = HashMap<String, PropId, BuildHasherDefault<Fx>>;
    static IDS: LazyLock<Ids> = LazyLock::new(|| {
        Properties::new(None, std::iter::empty())
            .iter()
            .map(|(id, property)| (property.name.to_string(), id))
            .collect()
    });
    // Every registry holds every built-in property, so `id` is in range.
    match IDS.get(name) {
        Some(&id) if is_named(props.get(id), name) => id,
        _ => props.builtin(name),
    }
}

/// Whether a property is the built-in one of a name.
fn is_named(property: &Property, name: &str) -> bool {
    property.name.namespace.is_none() && property.name.name.as_str() == name
}

#[cfg(test)]
mod tests {
    use folio_component::Name;

    use super::*;

    /// The table of [`builtin`] holds for a registry with more than the
    /// built-in properties: those come after them.
    #[test]
    fn builtin_ids_are_the_same_in_every_registry() {
        let names = ["docx-custom", "pptx-custom"].map(|n| Name::new(n).expect("a name"));
        let props = Properties::new(None, names);
        let plain = Properties::new(None, std::iter::empty());
        assert!(props.iter().count() > plain.iter().count());
        for (id, property) in plain.iter() {
            let name = property.name.name.as_str();
            assert_eq!(builtin(&props, name), id, "{name}");
            assert_eq!(props.builtin(name), id, "{name}");
        }
    }
}
