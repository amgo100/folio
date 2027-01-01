//! Dynamic elements in a live presentation (SPEC §10.5, §10.6): the
//! elements of a deck that the live runtime runs, placed where the live
//! target lays them out, and the slides' pages painted for their views.
//!
//! [`Dynamics::new`] finds every dynamic element the variant shows on its
//! slides, lays out each slide that holds one, and places each element in
//! its reserved box, on the page of its slide where each step shows it
//! ([`folio_runtime::Standing`]), hidden on the steps that do not
//! ([`folio_runtime::Placement::hidden_on`]), named in the
//! accessible mirror by its label ([`folio_runtime::Placement::labelled`]),
//! with its start condition, `retrigger` and `bind:`. Each is numbered as
//! `Session::recompile` keeps state by: an input by its scope and name
//! ([`crate::inputs`]), any other element by its node's identity
//! ([`World::node_id`]). [`Dynamics::session`] makes the runtime's
//! [`Session`] of them, and [`Dynamics::paint`] a step's page as the
//! elements' views show it: their states by the stylesheet's state rules
//! and their text at their published values, set in their reserved boxes
//! without laying anything out.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use ecow::EcoString;
use folio_component::{Component, Fragment, Location, Name, Rect, Target, Value, View};
use folio_core::live::ParamSource;
use folio_runtime::{
    Behaviour, Binding, ElementId, Entry, Link, Placement, Retrigger, Session,
    Slide as RuntimeSlide, Standing, Start,
};

use super::LiveSlide;
use crate::{Failed, Page, World, stage};

/// A dynamic element of a deck, placed on its slide.
///
/// It is `#[non_exhaustive]`: [`Dynamics::new`] makes it.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Dynamic {
    /// Its number in the runtime.
    pub id: ElementId,
    /// Which instance of the document tree it is.
    pub location: Location,
    /// Where it stands, with its reserved box, start condition, bindings,
    /// the steps that hide it and its accessible name.
    pub placement: Placement,
    behaviour: Behaviour,
    site: folio_core::runtime::Site,
}

impl Dynamic {
    /// The element's behaviour.
    pub fn behaviour(&self) -> &Behaviour {
        &self.behaviour
    }

    /// The element's fields, as its behaviour reads them.
    pub fn fields(&self) -> &folio_component::Instance {
        &self.site.fields
    }

    /// Its label, by which `bind:` and `on(<label>)` name it.
    pub fn label(&self) -> Option<&EcoString> {
        self.site.element.label.as_ref()
    }

    /// Where the build has it.
    pub(super) fn site(&self) -> &folio_core::runtime::Site {
        &self.site
    }

    /// Whether it is a drawing in the live region at a location.
    pub(super) fn is_drawn_in(&self, region: Location) -> bool {
        self.site.region == Some(region) && self.site.is_drawn()
    }

    /// Whether a view publishes what the element publishes as it starts.
    pub(super) fn at_start(&self, view: &View) -> bool {
        let signature = self.behaviour.get().signature(&self.site.fields);
        let own = &signature.values;
        (view.values.iter())
            .all(|(name, value)| own.iter().any(|v| v.name == *name && v.default == *value))
    }

    /// What a window shows in its box in place of its drawing (SPEC §10.5,
    /// "Embeds"), as both hosts of a live deck send it to their windows:
    /// `{"kind": k, "radii": [..], "fields": {..}}`, the radii of the box's
    /// corners in points, clockwise from the top left. `None` for an element
    /// that is only drawn.
    pub fn embed(&self) -> Option<serde_json::Value> {
        let embed = self.behaviour.get().embed(&self.site.fields)?;
        Some(serde_json::json!({
            "kind": embed.kind.as_str(),
            "radii": self.site.radii(self.placement.rect.size),
            "fields": plain_values(&embed.fields),
        }))
    }

    /// The value of an input that a live region's parameter naming it
    /// reads (SPEC §10.6): its `value`, or a button's press count.
    pub(crate) fn read_value(&self) -> Option<Name> {
        let signature = self.behaviour.get().signature(&self.site.fields);
        let published = signature.get("value").or_else(|| signature.presses())?;
        Some(published.name.clone())
    }

    /// The press count the element publishes, if it publishes one, as a
    /// button does: a live region that reads it is seeded by it (SPEC
    /// §10.6).
    pub(crate) fn presses_value(&self) -> Option<Name> {
        let signature = self.behaviour.get().signature(&self.site.fields);
        Some(signature.presses()?.name.clone())
    }

    /// The element as the runtime's `Session::recompile` takes it.
    pub fn entry(&self) -> Entry {
        Entry::new(
            self.id,
            self.behaviour.clone(),
            self.site.fields.clone(),
            self.placement.clone(),
        )
    }
}

/// The dynamic elements of a deck for the live target, in document order.
#[derive(Debug, Clone, Default)]
pub struct Dynamics {
    variant: Option<Name>,
    /// How many steps each slide has.
    steps: Vec<u32>,
    elements: Vec<Dynamic>,
}

impl Dynamics {
    /// The dynamic elements of a variant of the world's document on its
    /// slides for the live target, each placed in its reserved box on the
    /// first step of its slide that shows it, as the live target lays the
    /// slide out (`slide`, which lays out every step of a slide, here
    /// [`super::slide`] or a presentation's laid-out slides). An element
    /// that no step of its slide shows, or whose slide cannot be laid out,
    /// is left out. Fails when an edit to the world cancels it, or a query
    /// panics in a long-lived world ([`Failed`]).
    pub fn new(
        world: &World,
        variant: Option<&Name>,
        mut slide: impl FnMut(usize) -> Result<Option<Arc<LiveSlide>>, Failed>,
    ) -> Result<Self, Failed> {
        let (steps, sites) = stage(world, || {
            let db = world.db();
            let build =
                folio_core::db::Build::new(db, world.project(), Target::Live, variant.cloned());
            let steps: Vec<u32> = folio_core::pipeline::sequence(db, build)
                .as_ref()
                .and_then(|s| s.slides.clone())
                .map(|slides| slides.slides.iter().map(|s| s.steps.max(1)).collect())
                .unwrap_or_default();
            (steps, folio_core::runtime::sites(db, build))
        })?;
        if sites.is_empty() {
            return Ok(Self {
                variant: variant.cloned(),
                steps,
                elements: Vec::new(),
            });
        }
        let inputs: HashMap<Location, u64> = crate::inputs(world, Target::Live, variant)?
            .into_iter()
            .map(|input| (input.site.location, input.key))
            .collect();
        let components = stage(world, || {
            folio_core::db::component_host(world.db(), world.project()).clone()
        })?;
        // The world the functions of packages are called in, where the deck
        // has dynamic elements of packages.
        let mut calls: Option<super::package::Calls> = None;
        let mut laid: HashMap<usize, Option<Arc<LiveSlide>>> = HashMap::new();
        let mut taken: HashSet<u64> = HashSet::new();
        let mut placed: Vec<(Dynamic, Option<EcoString>)> = Vec::new();
        for site in sites {
            let Some(component) = components.as_ref().and_then(|host| {
                host.components()
                    .find(|c| Some(&c.manifest.namespace()) == site.element.name.namespace.as_ref())
            }) else {
                continue;
            };
            let packaged = stage(world, || {
                folio_core::package::is_package(world.db(), world.project(), component)
            })?;
            let hosted: Arc<dyn Component> = if packaged {
                let calls = calls.get_or_insert_with(|| Arc::new(Mutex::new(world.detached())));
                super::package::ready(calls, &site.element.name, &site.fields)?;
                Arc::new(super::package::LivePackage::new(
                    component.component().clone(),
                    site.element.name.clone(),
                    calls.clone(),
                ))
            } else {
                component.component().clone()
            };
            let Some(behaviour) = Behaviour::new(hosted, site.element.name.name.clone()) else {
                continue;
            };
            let live = match laid.get(&site.slide) {
                Some(live) => live.clone(),
                None => {
                    let live = slide(site.slide)?;
                    laid.insert(site.slide, live.clone());
                    live
                }
            };
            let Some(live) = live else { continue };
            // The box on the first step that shows it, and the page it is
            // on and where on each; the steps that do not hide it.
            let location = site.element.location;
            let track = std::cell::Cell::new(None);
            let areas = areas(&live, |page| {
                let (rect, height) = folio_core::runtime::live_area(page, &site)?;
                track.set(track.get().or(Some(height)));
                Some(rect)
            });
            let hidden: Vec<u32> = areas
                .iter()
                .filter(|(_, pages)| pages.is_empty())
                .map(|&(step, _)| step)
                .collect();
            let Some((rect, standing)) = standing(areas) else {
                continue;
            };
            let id = match inputs.get(&location) {
                Some(&key) => key,
                None => node_number(world, site.element.span, location, &taken),
            };
            taken.insert(id);
            let mut placement = Placement::new(site.slide, rect)
                .hidden_on(hidden)
                .standing(standing)
                .track(track.get().unwrap_or_default());
            if let Some(label) = &site.accessible_name {
                placement = placement.labelled(label.clone());
            }
            if site.ignore_retrigger {
                placement = placement.retrigger(Retrigger::Ignore);
            }
            let on = match &site.start {
                Some(folio_core::runtime::StartSite::Step(n)) => {
                    placement = placement.start(Start::Step(*n));
                    None
                }
                Some(folio_core::runtime::StartSite::Click) => {
                    placement = placement.start(Start::Click);
                    None
                }
                Some(folio_core::runtime::StartSite::Manual) => {
                    placement = placement.start(Start::Manual);
                    None
                }
                Some(folio_core::runtime::StartSite::On(label)) => Some(label.clone()),
                _ => None,
            };
            placed.push((
                Dynamic {
                    id: ElementId(id),
                    location,
                    placement,
                    behaviour,
                    site,
                },
                on,
            ));
        }
        // Labels and bindings name other elements, by their labels.
        let labelled: HashMap<EcoString, ElementId> = placed
            .iter()
            .filter_map(|(d, _)| Some((d.site.element.label.clone()?, d.id)))
            .collect();
        let located: HashMap<Location, (ElementId, Name)> = placed
            .iter()
            .filter_map(|(d, _)| Some((d.location, (d.id, d.read_value()?))))
            .collect();
        // A label that names no placed element, such as one the variant
        // hides, never presses: the trigger watches an id no element has,
        // so it never fires (SPEC §10.5).
        let taken: HashSet<ElementId> = placed.iter().map(|(d, _)| d.id).collect();
        let nobody = (0..=u64::MAX)
            .rev()
            .map(ElementId)
            .find(|id| !taken.contains(id))
            .unwrap_or(ElementId(u64::MAX));
        let mut elements = Vec::with_capacity(placed.len());
        for (mut dynamic, on) in placed {
            if let Some(label) = on {
                let source = labelled.get(&label).copied().unwrap_or(nobody);
                dynamic.placement = dynamic.placement.start(Start::Label { source, label });
            }
            for bind in dynamic.site.bind.clone() {
                let (Some(&source), Some(name), Some(value)) = (
                    labelled.get(&bind.label),
                    Name::new(&bind.name),
                    Name::new(&bind.value),
                ) else {
                    continue;
                };
                dynamic.placement = dynamic.placement.bind(Binding::new(name, source, value));
            }
            for link in dynamic.site.links.clone() {
                let source = match &link.source {
                    ParamSource::Input(at) => located.get(at).cloned(),
                    ParamSource::Bound { label, value } => {
                        labelled.get(label).copied().zip(Name::new(value))
                    }
                    _ => None,
                };
                if let Some((source, value)) = source {
                    dynamic.placement = dynamic.placement.link(Link {
                        name: link.name,
                        source,
                        value,
                        scale: link.scale,
                        offset: link.offset,
                    });
                }
            }
            elements.push(dynamic);
        }
        Ok(Self {
            variant: variant.cloned(),
            steps,
            elements,
        })
    }

    /// The elements, in document order.
    pub fn elements(&self) -> &[Dynamic] {
        &self.elements
    }

    /// The element of a number.
    pub fn get(&self, id: ElementId) -> Option<&Dynamic> {
        self.elements.iter().find(|d| d.id == id)
    }

    /// The element that carries a label, as an `on(<label>)` start names
    /// it.
    pub fn labelled(&self, label: &str) -> Option<ElementId> {
        self.elements
            .iter()
            .find(|d| d.site.element.label.as_deref() == Some(label))
            .map(|d| d.id)
    }

    /// The elements on a slide, in document order.
    pub fn on_slide(&self, slide: usize) -> impl Iterator<Item = &Dynamic> {
        self.elements
            .iter()
            .filter(move |d| d.placement.slide == slide)
    }

    /// The slides as the runtime takes them: how many steps each has.
    pub fn slides(&self) -> Vec<RuntimeSlide> {
        self.steps.iter().map(|&n| RuntimeSlide::new(n)).collect()
    }

    /// A session of the deck's slides with every element added, in
    /// document order, not yet started. It records nothing, so that its
    /// memory does not grow however long the presentation runs.
    pub fn session(&self) -> Session {
        self.fill(Session::unrecorded(self.slides()))
    }

    /// The same session, recorded from the start, so that its log replays
    /// it ([`Session::log`], SPEC §10.5).
    pub fn recorded_session(&self) -> Session {
        self.fill(Session::new(self.slides()))
    }

    /// Adds every element to a session of the deck's slides.
    fn fill(&self, mut session: Session) -> Session {
        for dynamic in &self.elements {
            session.add(
                dynamic.id,
                dynamic.behaviour.clone(),
                dynamic.site.fields.clone(),
                dynamic.placement.clone(),
            );
        }
        session
    }

    /// The page of a step of a slide painted for the views of the elements
    /// on it that the step shows (SPEC §10.5): what the stylesheet's state
    /// rules make of their states, on the elements themselves and on any
    /// other, and each one's text at its published values in its reserved
    /// box ([`folio_core::runtime::paint`]). `view` gives an
    /// element's view; an element without one, or whose view publishes its
    /// defaults in no state, is drawn as laid out, but a slider with a view
    /// always has its track. `None` where nothing on
    /// the page changes. Fails when an edit to the world cancels it, or a
    /// query panics in a long-lived world ([`Failed`]).
    pub fn paint(
        &self,
        world: &World,
        page: &Page,
        slide: usize,
        step: u32,
        mut view: impl FnMut(ElementId) -> Option<View>,
    ) -> Result<Option<Page>, Failed> {
        let views: Vec<(&Dynamic, View)> = self
            .on_slide(slide)
            .filter(|d| !d.placement.is_hidden_on(step))
            .filter_map(|d| Some((d, view(d.id)?)))
            .collect();
        if views.is_empty() {
            return Ok(None);
        }
        stage(world, || {
            let db = world.db();
            let build =
                folio_core::db::Build::new(db, world.project(), Target::Live, self.variant.clone());
            let views: Vec<_> = views.iter().map(|(d, view)| (&d.site, view)).collect();
            let fragment = folio_core::runtime::paint(db, build, slide, step, page, &views);
            fragment.map(|fragment| Page {
                fragment,
                ..page.clone()
            })
        })
    }
}

/// The largest whole number that JavaScript's numbers hold exactly.
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

/// Plain values by name as JSON for a window: numbers, booleans, strings,
/// and durations in seconds; any other value is left out.
pub fn plain_values(values: &[(Name, Value)]) -> serde_json::Map<String, serde_json::Value> {
    values
        .iter()
        .filter_map(|(name, value)| {
            let json = match value {
                Value::Number(n) => serde_json::Value::from(n.get()),
                Value::Duration(s) => serde_json::Value::from(s.get()),
                // An integer JavaScript's numbers hold exactly, else as a
                // string, as element ids are.
                Value::Int(n) if n.unsigned_abs() <= MAX_SAFE_INTEGER => {
                    serde_json::Value::from(*n)
                }
                Value::Int(n) => serde_json::Value::from(n.to_string()),
                Value::Bool(b) => serde_json::Value::from(*b),
                Value::Str(s) => serde_json::Value::from(s.as_str()),
                _ => return None,
            };
            Some((name.to_string(), json))
        })
        .collect()
}

/// Where each step of a slide, counted from 1, shows something: each of its
/// pages where `area` finds its box, and the box; none for a step that shows
/// it nowhere.
pub(super) fn areas(
    live: &LiveSlide,
    area: impl Fn(&Fragment) -> Option<Rect>,
) -> Vec<(u32, Vec<(usize, Rect)>)> {
    (1..=live.step_count())
        .map(|step| {
            let pages = live.at(step).pages.iter().enumerate();
            let found = pages.filter_map(|(part, page)| Some((part, area(&page.fragment)?)));
            (step, found.collect())
        })
        .collect()
}

/// The box of what [`areas`] found, on the first step that shows it, and
/// where it stands on each; `None` where no step shows it.
pub(super) fn standing(areas: Vec<(u32, Vec<(usize, Rect)>)>) -> Option<(Rect, Standing)> {
    let &(_, first) = areas.iter().find_map(|(_, pages)| pages.first())?;
    let elsewhere = areas
        .into_iter()
        .filter(|(_, pages)| *pages != [(0, first)]);
    Some((first, Standing::new(elsewhere)))
}

/// The number of a dynamic element that is not an input: its node's
/// identity, mixed with which instance of the node it is where an earlier
/// element took that number, as a loop that makes one element twice does.
/// Its top bit is clear, so it is never an input's number.
pub(super) fn node_number(
    world: &World,
    span: folio_syntax::Span,
    location: Location,
    taken: &HashSet<u64>,
) -> u64 {
    let raw = match world.node_id(span) {
        Some(id) => id.into_raw().get(),
        None => span.into_raw().get(),
    } & !(1 << 63);
    if !taken.contains(&raw) {
        return raw;
    }
    // FNV-1a of the node and the instance (SPEC §2.4).
    let bytes = raw
        .to_le_bytes()
        .into_iter()
        .chain(location.instance.to_le_bytes());
    let mut hash = bytes.fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    }) & !(1 << 63);
    while taken.contains(&hash) {
        hash = hash.wrapping_add(1) & !(1 << 63);
    }
    hash
}
