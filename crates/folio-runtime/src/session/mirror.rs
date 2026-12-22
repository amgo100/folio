//! The accessible mirror (SPEC §10.6, "Static targets and accessibility"):
//! what assistive technology is told of the dynamic elements of the slide
//! shown, from each element's signature and view.

use ecow::{EcoString, EcoVec};
use folio_component::{Name, Role, Value};

use super::Session;
use crate::runtime::ElementId;

/// A dynamic element of the slide shown, as the accessible mirror exposes
/// it: its role, its name, its value with its unit and range, and its
/// states. The viewer makes it an element of the page's accessibility
/// tree (a `role="slider"` with `aria-valuenow`, say), and announces the
/// updates of live regions politely (`aria-live="polite"`); a region is
/// the host's, not the session's, so it is not an item here.
///
/// It is `#[non_exhaustive]`: the session makes it ([`Session::mirror`]).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct MirrorItem {
    /// The element.
    pub element: ElementId,
    /// Its role: the one its signature declares, or the one its first
    /// published value's kind gives.
    pub role: Role,
    /// Its accessible name, from its placement ([`Placement::labelled`]);
    /// `None` for none.
    ///
    /// [`Placement::labelled`]: super::Placement::labelled
    pub label: Option<EcoString>,
    /// The name of the value it exposes: its first published value's.
    pub name: Option<Name>,
    /// That value now, as the element publishes it.
    pub value: Option<Value>,
    /// The words it shows, for an element whose text a function gives,
    /// which stand for its value.
    pub words: Option<EcoString>,
    /// Its unit, as `unit(..)` writes it (`deg`, `m s^-1`), which the
    /// viewer sets in the document's language with the value.
    pub unit: Option<EcoString>,
    /// The least and greatest values it takes, for a number or a duration.
    pub range: Option<(f64, f64)>,
    /// The options of a choice, in order.
    pub options: EcoVec<EcoString>,
    /// The states it is in, such as `focused`, `disabled` and `dragging`.
    pub states: EcoVec<Name>,
    /// Whether it has the focus.
    pub focused: bool,
}

impl MirrorItem {
    /// Whether it is in a state, such as `disabled`.
    pub fn is(&self, state: &str) -> bool {
        self.states.iter().any(|s| s.as_str() == state)
    }
}

impl Session {
    /// The accessible mirror of the slide shown (SPEC §10.6): every dynamic
    /// element on it that its step does not hide, in document order, the
    /// order Tab moves the focus in, with its role, name, value and states;
    /// nothing before the presentation starts. An element's value is its
    /// own, even where a hidden element's binders see its default, as a
    /// shown element is never hidden.
    pub fn mirror(&self) -> Vec<MirrorItem> {
        let Some((slide, _)) = self.current else {
            return Vec::new();
        };
        self.on_slide(slide)
            .into_iter()
            .filter(|&id| !self.is_hidden(id))
            .filter_map(|id| {
                let signature = self.runtime.signature(id)?;
                let view = self.runtime.view(id)?;
                let first = signature.values.first();
                let name = first.map(|v| v.name.clone());
                let value = name.as_ref().and_then(|n| view.get(n.as_str()).cloned());
                let options = match first.map(|v| &v.kind) {
                    Some(folio_component::ValueKind::Choice(options)) => options.clone(),
                    _ => EcoVec::new(),
                };
                Some(MirrorItem {
                    element: id,
                    role: signature.accessible_role(),
                    label: self.placements[&id].label.clone(),
                    name,
                    value,
                    words: view.words,
                    unit: first.and_then(|v| v.unit.clone()),
                    range: first.and_then(|v| v.range),
                    options,
                    states: view.states,
                    focused: self.focus == Some(id),
                })
            })
            .collect()
    }
}
