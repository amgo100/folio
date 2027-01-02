//! The effects of a slide's step changes and its transition, as a view
//! plays them (SPEC §10.2, §11.4, #1302): each control with its kind, steps
//! and effects, the slide's transition, and which controls hold what each
//! item of each layout's display lists draws. `folio present`'s server and
//! `folio-node`'s `PresentSession` send them to their windows as JSON, and
//! `EffectPlayer` of `@folio/viewer` plays them in both (#2119).

use serde::Serialize;

use super::{Holders, LiveSlide};
use crate::{Effect, Effects};

/// A slide's effects, ready to send to a view: they say which controls hold
/// each item, and nothing of what the items show.
#[derive(Debug, Clone, Default, Serialize)]
pub struct SlideEffects {
    /// How the slide is entered: its `transition`.
    transition: Option<Named>,
    /// Its controls, in document order.
    controls: Vec<Control>,
    /// The chains of controls that `holders` names: indices in
    /// `controls`, nearest first.
    chains: Vec<Vec<u32>>,
    /// For each step, from the first, the index of its layout in `holders`.
    layouts: Vec<usize>,
    /// For each layout, each page and each item of its display list: the
    /// index of its chain, or, for a glyph run whose glyphs are held
    /// differently, the index of each glyph's. A page whose list is empty
    /// here has no controls.
    holders: Vec<Vec<Vec<Held>>>,
    /// Its black steps (`#blackout`, SPEC §10.1), as ranges: nothing plays
    /// as one comes or goes, and its embeds wait. Left out where it has
    /// none.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    black: Vec<(u32, Option<u32>)>,
}

/// A step control.
#[derive(Debug, Clone, Serialize)]
struct Control {
    /// `pause`, `paused`, `only`, `uncover`, `steps`, `alert` or `reveal`.
    kind: &'static str,
    /// Its steps: ranges from a first step to a last, `null` for an open
    /// range.
    steps: Vec<(u32, Option<u32>)>,
    /// How its element appears, leaves and is emphasised.
    entrance: Option<Named>,
    exit: Option<Named>,
    emphasis: Option<Named>,
}

/// An effect: its name, its arguments (keywords and strings as text,
/// others `null`), and how long it takes in milliseconds, where given.
#[derive(Debug, Clone, Serialize)]
struct Named {
    name: String,
    args: Vec<Option<String>>,
    ms: Option<u32>,
}

/// The holders of an item.
#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
enum Held {
    Item(u32),
    Glyphs(Vec<u32>),
}

impl SlideEffects {
    /// The effects of a slide laid out for the live target.
    pub fn of(slide: &LiveSlide) -> Self {
        let controls = slide
            .slide
            .controls
            .iter()
            .map(|control| Control {
                kind: control.kind.name(),
                steps: control.steps.ranges.iter().copied().collect(),
                entrance: named(control.effects.entrance.as_ref(), &control.effects),
                exit: named(control.effects.exit.as_ref(), &control.effects),
                emphasis: named(control.effects.emphasis.as_ref(), &control.effects),
            })
            .collect();
        Self {
            transition: named(slide.slide.transition.as_ref(), &Effects::default()),
            controls,
            chains: slide.chains.clone(),
            layouts: slide.steps.clone(),
            black: slide.slide.black.ranges.to_vec(),
            holders: slide
                .layouts
                .iter()
                .map(|layout| {
                    layout
                        .holders
                        .iter()
                        .map(|page| {
                            page.iter()
                                .map(|held| match held {
                                    Holders::Item(chain) => Held::Item(*chain),
                                    Holders::Glyphs(chains) => Held::Glyphs(chains.clone()),
                                })
                                .collect()
                        })
                        .collect()
                })
                .collect(),
        }
    }
}

/// An effect as the views take it, its duration its own or else the
/// element's `duration`.
fn named(effect: Option<&Effect>, effects: &Effects) -> Option<Named> {
    let effect = effect?;
    let ms = effect.duration.or(effects.duration).and_then(|s| {
        let ms = s.get() * 1000.0;
        // Up to an hour, as the PowerPoint writer takes it.
        ms.is_finite()
            .then(|| ms.round().clamp(0.0, 3_600_000.0) as u32)
    });
    Some(Named {
        name: effect.name.as_str().to_owned(),
        args: effect
            .args
            .iter()
            .map(|arg| match arg {
                folio_component::Value::Keyword(k) => Some(k.as_str().to_owned()),
                folio_component::Value::Str(s) => Some(s.as_str().to_owned()),
                _ => None,
            })
            .collect(),
        ms,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_effect_takes_its_element_s_duration_where_it_gives_none() {
        let fade = Effect::of(&folio_component::Value::Keyword(
            folio_component::Name::new("fade").unwrap(),
        ))
        .unwrap();
        let effects = Effects {
            duration: Some(folio_component::Scalar::new(0.25)),
            ..Effects::default()
        };
        let named = named(Some(&fade), &effects).unwrap();
        assert_eq!((named.name.as_str(), named.ms), ("fade", Some(250)));
        assert_eq!(
            super::named(Some(&fade), &Effects::default()).unwrap().ms,
            None
        );
    }
}
