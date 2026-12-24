//! Built-in properties looked up by name, through a table made once
//! ([`builtin`]).

use std::cell::Cell;
use std::collections::HashMap;
use std::hash::BuildHasherDefault;
use std::sync::LazyLock;

use super::props::{PropId, Properties, Property};
use crate::hash::Fx;

/// The ids of the built-in properties by name, as every registry numbers
/// them.
static IDS: LazyLock<HashMap<String, PropId, BuildHasherDefault<Fx>>> = LazyLock::new(|| {
    Properties::new(None, std::iter::empty())
        .iter()
        .map(|(id, property)| (property.name.to_string(), id))
        .collect()
});

/// The id of a built-in property ([`Properties::builtin`]), from a table
/// made once. Every registry registers the built-in properties
/// first and in one order, so their ids are the same in all of them; an id
/// whose property in `props` has another name is looked up in `props`
/// instead. Layout, the text stage and font
/// selection look built-in properties up by name for every block, paragraph
/// and segment, some 500,000 times per edit of the reference document, and
/// a hash of the name costs less than the registry's search (#409).
pub(crate) fn builtin(props: &Properties, name: &str) -> PropId {
    // The callers name properties by string literals, so the address and
    // length of a name pick it out until another string takes its place:
    // the id found last for them is checked by the name it stands for, as
    // the table's is, and kept for the next call (#622). A name at a new
    // address, or another name at an old one, is looked up in the table.
    // At a thread's end, once the cache is gone, the table answers alone.
    let key = (name.as_ptr() as usize, name.len());
    let entry = RECENT
        .try_with(|recent| recent[slot(key)].get())
        .ok()
        .flatten();
    if let Some((address, len, id)) = entry
        && (address, len) == key
        && is_named(props.get(id), name)
    {
        return id;
    }
    // Every registry holds every built-in property, so `id` is in range.
    let id = match IDS.get(name) {
        Some(&id) if is_named(props.get(id), name) => id,
        _ => props.search_builtin(name),
    };
    let _ = RECENT.try_with(|recent| recent[slot(key)].set(Some((key.0, key.1, id))));
    id
}

/// The id of the built-in property `name`, in every registry: the
/// built-in properties come first in each and in one order
/// ([`Properties::new`]). Panics if there is none: for names the code
/// knows. [`builtin_id!`] calls it once per call site.
pub(crate) fn id_of(name: &str) -> PropId {
    // `Properties::new` pushes the built-in properties before any other,
    // in the order of their table; the tests `ids_kept_per_call_site_are_
    // every_registrys` and `builtin_ids_are_the_same_in_every_registry`
    // hold registries with more properties to it.
    *IDS.get(name).expect("a built-in property")
}

/// The id of a built-in property named by a string literal, found in the
/// table of [`builtin`] on a call site's first call and kept in a static
/// of its own for the next ones. The id is the same in every registry
/// ([`id_of`]), so no lookup or comparison of names is left on the hot
/// paths that name built-in properties for every node (#647).
macro_rules! builtin_id {
    ($name:literal) => {{
        static ID: ::std::sync::OnceLock<$crate::style::PropId> = ::std::sync::OnceLock::new();
        *ID.get_or_init(|| $crate::style::builtin_id_of($name))
    }};
}
pub(crate) use builtin_id;

/// How many names [`builtin`] remembers the ids of per thread.
const RECENT_SLOTS: usize = 64;

thread_local! {
    /// The id [`builtin`] last found for a name at an address, by the
    /// address and length of the name: a cache in front of its table.
    static RECENT: [Cell<Option<(usize, usize, PropId)>>; RECENT_SLOTS] =
        const { [const { Cell::new(None) }; RECENT_SLOTS] };
}

/// The slot of [`RECENT`] for a name at an address.
fn slot((address, len): (usize, usize)) -> usize {
    // String literals are laid out next to one another: their addresses
    // differ in the low bits, which a multiplication spreads.
    let mixed =
        ((address as u64) ^ (len as u64).rotate_left(17)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    (mixed >> (u64::BITS - RECENT_SLOTS.trailing_zeros())) as usize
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
            assert_eq!(props.search_builtin(name), id, "{name}");
        }
    }

    /// The id `builtin_id!` keeps for a literal, and `id_of` for any
    /// built-in name, is the one each registry gives the property, also
    /// in a registry with more than the built-in properties (#647).
    #[test]
    fn ids_kept_per_call_site_are_every_registrys() {
        let names = ["docx-custom", "pptx-custom"].map(|n| Name::new(n).expect("a name"));
        let registries = [
            Properties::new(None, std::iter::empty()),
            Properties::new(None, names),
        ];
        for props in &registries {
            for (id, property) in Properties::new(None, std::iter::empty()).iter() {
                let name = property.name.name.as_str();
                assert_eq!(id_of(name), id, "{name}");
                assert_eq!(id_of(name), props.search_builtin(name), "{name}");
            }
            for _ in 0..2 {
                assert_eq!(builtin_id!("display"), props.builtin("display"));
                assert_eq!(builtin_id!("font-size"), props.builtin("font-size"));
            }
        }
    }

    /// The cache in front of the table finds the id of each name however
    /// the name comes: as a literal, at the same address each time, or in a
    /// string made anew, whose address another name may have had before
    /// (#622). Every built-in name is looked up three times in turn, so
    /// that slots are filled, replaced and hit.
    #[test]
    fn the_cache_finds_every_name_wherever_it_is() {
        let props = Properties::new(None, std::iter::empty());
        let names: Vec<(PropId, String)> = props
            .iter()
            .map(|(id, property)| (id, property.name.name.as_str().to_string()))
            .collect();
        for round in 0..3 {
            for (id, name) in &names {
                // A string made anew each time, at whatever address.
                let fresh = name.clone();
                assert_eq!(builtin(&props, &fresh), *id, "{name}, round {round}");
                drop(fresh);
                // The same string again, at a stable address.
                assert_eq!(builtin(&props, name), *id, "{name}, round {round}");
            }
        }
        // Literals, as layout passes them.
        assert_eq!(builtin(&props, "padding"), props.builtin("padding"));
        assert_eq!(builtin(&props, "padding"), props.builtin("padding"));
        assert_eq!(builtin(&props, "font-size"), props.builtin("font-size"));
    }

    /// An entry of the cache whose address and length match a name but
    /// whose id stands for another name, as when a string takes the place
    /// of another of the same length, is not taken: the name it stands for
    /// is checked.
    #[test]
    fn the_cache_checks_the_name_an_id_stands_for() {
        let props = Properties::new(None, std::iter::empty());
        let name = String::from("padding");
        let wrong = props.builtin("font-size");
        let key = (name.as_ptr() as usize, name.len());
        RECENT.with(|recent| recent[slot(key)].set(Some((key.0, key.1, wrong))));
        assert_eq!(builtin(&props, &name), props.builtin("padding"));
        // The right id has taken the entry's place.
        assert_eq!(builtin(&props, &name), props.builtin("padding"));
    }
}
