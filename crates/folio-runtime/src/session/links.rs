//! Linked values (D-2272-1): a value that an element publishes and the
//! input that sets its field in a live region, such as the angle a 3D
//! drawing is seen from and a slider, follow each other.

use std::collections::{BTreeSet, VecDeque};

use folio_component::{Event, Name, PublishedValue, Value, published_value};

use super::Session;
use crate::runtime::ElementId;

/// A published value linked with another element's, which it is in
/// proportion to: `scale` times that plus `offset`.
#[derive(Debug, Clone, PartialEq)]
pub struct Link {
    /// Its name among the element's published values.
    pub name: Name,
    /// The element it is linked with.
    pub source: ElementId,
    /// The name of that element's published value.
    pub value: Name,
    /// How much it changes as the source's value goes up by one; not 0.
    pub scale: f64,
    /// What it is where the source's value is 0.
    pub offset: f64,
}

impl Link {
    /// The element's own value for a value of the source.
    pub(super) fn own(&self, source: f64) -> f64 {
        source * self.scale + self.offset
    }

    /// What sets the element's own value for a value of the source.
    pub(super) fn to_own(&self, source: f64) -> Event {
        Event::Set {
            name: self.name.clone(),
            value: self.own(source),
        }
    }

    /// The source's value for one of the element's own: of those that mean
    /// the same where it comes round, one within the source's range, the
    /// nearest to `now`, or else the one closest to the range.
    fn to_source(
        &self,
        own: f64,
        period: Option<f64>,
        source: Option<&PublishedValue>,
        now: f64,
    ) -> f64 {
        let value = (own - self.offset) / self.scale;
        let Some(period) = period.map(|p| (p / self.scale).abs()) else {
            return value;
        };
        let near = |to: f64| value + period * ((to - value) / period).round();
        let Some((least, most)) = source.and_then(|s| s.range) else {
            return near(now);
        };
        // How far outside the range, with room for rounding at its ends.
        let outside = |v: &f64| (least - v).max(v - most).max(period * 1e-9);
        [near(now), near(least), near(most)]
            .into_iter()
            .flat_map(|v| [v, v - period, v + period])
            .min_by(|a, b| {
                let far = |v: &f64| (v - now).abs();
                (outside(a).total_cmp(&outside(b))).then(far(a).total_cmp(&far(b)))
            })
            .unwrap_or(value)
    }
}

/// A published value that is a number.
fn number(values: &[(Name, Value)], name: &Name) -> Option<f64> {
    match published_value(values, name.as_str())? {
        Value::Int(n) => Some(*n as f64),
        Value::Number(n) => Some(n.get()),
        _ => None,
    }
    .filter(|n| n.is_finite())
}

impl Session {
    /// Sets what is linked with the values of an element that differ from
    /// `before`, and what is linked with that in turn, each value once and
    /// none of the element's own, so that an input that goes to the nearest
    /// of its steps does not move back what it follows.
    pub(super) fn follow_links(
        &mut self,
        id: ElementId,
        before: &[(Name, Value)],
        queue: &mut VecDeque<(ElementId, Event)>,
    ) {
        if self.placements.values().all(|p| p.links.is_empty()) {
            return;
        }
        let first = id;
        let mut done = BTreeSet::new();
        let mut changed = VecDeque::from([(id, before.to_vec())]);
        while let Some((id, before)) = changed.pop_front() {
            for (target, events) in self.linked_sets(id, &before, first, &mut done) {
                let before = self.published.get(&target).cloned();
                let before = before.unwrap_or_else(|| self.defaults(target));
                self.deliver_sets(target, events, queue);
                changed.push_back((target, before.to_vec()));
            }
        }
    }

    /// Delivers what sets an element, and records what it publishes then.
    fn deliver_sets(
        &mut self,
        id: ElementId,
        events: Vec<Event>,
        queue: &mut VecDeque<(ElementId, Event)>,
    ) {
        for event in events {
            self.runtime.deliver(id, &event);
            self.note_running(id);
            self.log_delivery(id, event);
        }
        self.schedule(id);
        self.publish_seen(id, queue);
        self.published.insert(id, self.values(id));
    }

    /// Sets the linked values of an element that shows what its fields give
    /// ([`folio_component::View::as_given`]) from the sources as its region
    /// sees them now, as after a recompile, or a step that hides an input,
    /// which the region then shows at its default.
    pub(super) fn set_given(&mut self, id: ElementId, queue: &mut VecDeque<(ElementId, Event)>) {
        let links = &self.placements[&id].links;
        if links.is_empty() || !self.runtime.view(id).is_some_and(|view| view.as_given) {
            return;
        }
        let (own, signature) = (self.values(id), self.runtime.signature(id));
        let events: Vec<Event> = (links.iter())
            .filter_map(|link| {
                if !self.runtime.contains(link.source) {
                    return None;
                }
                let value = link.own(number(&self.seen_values(link.source), &link.value)?);
                let period = signature
                    .as_ref()
                    .and_then(|s| s.get(link.name.as_str())?.period);
                let off = value - number(&own, &link.name)?;
                let off = period.map_or(off, |p| off - p * (off / p).round());
                (off.abs() > 1e-9).then(|| Event::Set {
                    name: link.name.clone(),
                    value,
                })
            })
            .collect();
        if !events.is_empty() {
            self.deliver_sets(id, events, queue);
        }
    }

    /// What sets the values linked with those of `id` that differ from
    /// `before`, but for those in `done`, to which it adds them, and those of
    /// `first`, which began it.
    fn linked_sets(
        &self,
        id: ElementId,
        before: &[(Name, Value)],
        first: ElementId,
        done: &mut BTreeSet<(ElementId, Name)>,
    ) -> Vec<(ElementId, Vec<Event>)> {
        let values = self.values(id);
        let changed = |name: &Name| {
            let now = number(&values, name)?;
            (number(before, name) != Some(now)).then_some(now)
        };
        let mut out: Vec<(ElementId, Vec<Event>)> = Vec::new();
        // The elements it follows.
        let own = self.placements.get(&id).map(|p| p.links.clone());
        for link in own.iter().flatten() {
            let key = (link.source, link.value.clone());
            if link.source == first || done.contains(&key) {
                continue;
            }
            let Some(value) = changed(&link.name) else {
                continue;
            };
            let (Some(now), signature) = (
                number(&self.values(link.source), &link.value),
                self.runtime.signature(link.source),
            ) else {
                continue;
            };
            let period = self
                .runtime
                .signature(id)
                .and_then(|s| s.get(link.name.as_str())?.period);
            let source = signature.as_ref().and_then(|s| s.get(link.value.as_str()));
            let event = Event::Set {
                name: link.value.clone(),
                value: link.to_source(value, period, source, now),
            };
            done.insert(key);
            push(&mut out, link.source, event);
        }
        // Those that follow it, which a region shows at its default while
        // it is hidden.
        let hidden = self.is_hidden(id);
        for &target in self.order.iter().filter(|&&t| t != first && !hidden) {
            for link in self.placements[&target].links.iter() {
                let key = (target, link.name.clone());
                if link.source != id || done.contains(&key) {
                    continue;
                }
                if let Some(value) = changed(&link.value) {
                    done.insert(key);
                    push(&mut out, target, link.to_own(value));
                }
            }
        }
        out
    }
}

/// Adds an event to those of its element.
fn push(out: &mut Vec<(ElementId, Vec<Event>)>, id: ElementId, event: Event) {
    match out.iter_mut().find(|(to, _)| *to == id) {
        Some((_, events)) => events.push(event),
        None => out.push((id, vec![event])),
    }
}
