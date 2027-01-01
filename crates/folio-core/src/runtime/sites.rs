//! Dynamic elements in a live presentation (SPEC §10.5, §10.6): where
//! each stands in a build of slides, and its slide's pages painted for what
//! its view publishes.
//!
//! [`sites`] lists the dynamic elements a build's variant shows on its
//! slides, in document order, with what the runtime needs to run them:
//! the element's fields, its start condition, `retrigger` and `bind:`, and
//! its accessible name. [`paint`] repaints a laid-out page for an
//! element's view: its states by the stylesheet's state rules
//! ([`crate::style::repaint`]), and its text, what
//! `RuntimeBehaviour::text` gives at the view's values, set in place of
//! the text it shows at its defaults, in the font and size of that text.
//! Neither lays anything out: a dynamic element occupies the box layout
//! reserved for it (§10.5, "No reflow"), so a view changes what is drawn
//! in that box only. What a graphic generator drew of the element, such as
//! a timer's ring, its generator draws again for the view, with its
//! primitives and its labels' text as they are then, in the units layout
//! gave the drawing.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use ecow::{EcoString, EcoVec};
use folio_component::{
    Abs, ElementKind, Fragment, FragmentItem, Glyph, GlyphRun, Instance, Location, Name, Point,
    Rect, RuntimeBehaviour, Size, View,
};
use folio_text::{Lang, Paragraph, Segment, SegmentKind};

use super::track::{self, Track};
use super::{Seen, plain_pieces};
use crate::db::{Build, Db, component_host};
use crate::eval::{Element, Node, Value};
use crate::layout::Page;
use crate::style::{ComputedStyle, StyledNode};

/// A start condition as a dynamic element writes it (SPEC §10.3).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum StartSite {
    /// `on-step(n)`.
    Step(u32),
    /// `on-click`.
    Click,
    /// `on(<label>)`: the label of the element whose presses start it.
    On(EcoString),
    /// `manual`.
    Manual,
}

/// A value that a dynamic element binds with `bind:`: the name it binds
/// it by, the label of the element that publishes it and the value's
/// name.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct BindSite {
    /// The name the element binds it by.
    pub name: EcoString,
    /// The label of the element that publishes it.
    pub label: EcoString,
    /// Its name among that element's published values.
    pub value: EcoString,
}

/// A value a dynamic element publishes that is linked with one its live
/// region reads (D-2272-1): `scale` times that plus `offset`.
#[derive(Debug, Clone, PartialEq)]
pub struct LinkSite {
    /// Its name, which is that of the field that gives it.
    pub name: Name,
    /// What the region reads.
    pub source: crate::live::ParamSource,
    /// How much it changes as the source goes up by one.
    pub scale: f64,
    /// What it is where the source is 0.
    pub offset: f64,
}

/// A dynamic element that a build's variant shows on one of its slides.
///
/// It is `#[non_exhaustive]`: [`sites`] makes it.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Site {
    /// The slide it stands on, counted from 0.
    pub slide: usize,
    /// The element.
    pub element: Element,
    /// Its fields as its behaviour reads them.
    pub fields: Instance,
    /// The element and the elements it holds, such as the formula of a
    /// quantity it shows: whose glyphs on a page are the element's.
    pub held: EcoVec<Location>,
    /// The blocks of its own component that its fallback made, such as a
    /// timer's panel.
    parts: EcoVec<Location>,
    /// The live region it stands in, if any (SPEC §10.6).
    pub region: Option<Location>,
    /// Whether it is an input (SPEC §10.6).
    pub input: bool,
    /// The names of its published values that are linked with what sets
    /// them ([`folio_component::PublishedValue::linked`]).
    pub(super) linked: EcoVec<Name>,
    /// Its start condition: its `start:` field, or `on-click` where its
    /// schema has that field and it leaves it out.
    pub start: Option<StartSite>,
    /// The steps that start conditions in its other fields name, such as
    /// those on which a 3D drawing turns to a view (`nested_starts`).
    pub steps: EcoVec<u32>,
    /// Whether a repeated trigger is ignored (`retrigger: ignore`).
    pub ignore_retrigger: bool,
    /// The values it binds with `bind:`, and the press counts of the
    /// elements that start conditions in its other fields name, each by the
    /// names that lead there (`nested_starts`).
    pub bind: EcoVec<BindSite>,
    /// The values it publishes that are linked with what its live region
    /// reads.
    pub links: EcoVec<LinkSite>,
    /// Its name in the accessible mirror (SPEC §10.6): the plain text of
    /// its `label` field, or else its `name` or its `alt`.
    pub accessible_name: Option<EcoString>,
    /// What a component draws of it, itself or an element its fallback
    /// made: each as written in the document, with what its generator was
    /// given, which a view draws again.
    pub(super) drawings: EcoVec<(Element, crate::style::GeneratedDrawing)>,
    /// The pictures it holds, whose boxes are the element's as well.
    pictures: EcoVec<Location>,
    /// The corners of the first of them.
    corners: [crate::layout::Radius; 4],
    /// The track a live presentation draws for it, where it is a slider.
    pub(super) track: Option<Track>,
}

impl Site {
    /// Whether a component draws it, so that a view draws it again.
    pub fn is_drawn(&self) -> bool {
        !self.drawings.is_empty()
    }

    /// The radii of the corners of its box, of a size, in points, clockwise
    /// from the top left: those of the picture it shows, which a window
    /// gives what it shows in its place (SPEC §10.5, "Embeds").
    pub fn radii(&self, size: Size) -> [f64; 4] {
        let side = size.width.min(size.height).max(Abs::zero());
        let radii = self.corners.map(|corner| corner.resolve(side).to_pt());
        folio_draw::fit_radii(size.width.to_pt(), size.height.to_pt(), radii)
    }
}

/// The pictures that a node holds, with the style each is drawn in.
fn pictures_in<'a>(node: &'a StyledNode, out: &mut Vec<&'a StyledNode>) {
    if let crate::style::NodeName::Element(name) = &node.name
        && name.namespace.is_none()
        && name.name.as_str() == "image"
    {
        out.push(node);
    }
    for child in &node.children {
        pictures_in(child, out);
    }
}

/// The dynamic elements that a build's variant shows on its slides, in
/// document order (SPEC §10.5): what a live presentation runs. An element
/// outside every slide, which the build reports where it must stand on
/// one, is left out. Empty for a build without slides, or that could not
/// be styled.
pub fn sites(db: &dyn Db, build: Build<'_>) -> Vec<Site> {
    let project = build.project(db);
    let Some(host) = component_host(db, project).as_ref() else {
        return Vec::new();
    };
    let Some(sequenced) = crate::pipeline::sequence(db, build) else {
        return Vec::new();
    };
    let Some(slides) = sequenced.slides.as_ref() else {
        return Vec::new();
    };
    let Some(root) = crate::pipeline::selected_root(db, build) else {
        return Vec::new();
    };
    let styled = crate::pipeline::step_styled(db, build);
    let slide_of = slide_of(slides);
    let drawn = crate::style::generated_drawings(db, build);
    let written = if drawn.is_empty() {
        None
    } else {
        crate::model::document(
            db,
            project,
            build.variant(db).clone(),
            build.version(db).clone(),
        )
        .as_ref()
    };
    let mut out = Vec::new();
    collect(root, None, &slide_of, &mut |element, slide| {
        let Some(namespace) = element.name.namespace.as_ref() else {
            return;
        };
        let Some(component) = host
            .components()
            .find(|c| &c.manifest.namespace() == namespace)
        else {
            return;
        };
        let Some(decl) = component.runtime_decl(element.name.name.as_str()) else {
            return;
        };
        let Some(behaviour) = component.runtime(element.name.name.as_str()) else {
            return;
        };
        let Some(slide) = slide else {
            return;
        };
        let fields = crate::eval::instance_view(element);
        if !behaviour.runs(&fields) {
            return;
        }
        let mut held = EcoVec::new();
        let mut corners = Default::default();
        let mut pictures = EcoVec::new();
        let found = styled.and_then(|s| Some((s, find_styled(&s.root, element.location)?)));
        if let Some((styled, node)) = found {
            holds(node, &mut held);
            let mut found = Vec::new();
            pictures_in(node, &mut found);
            if let Some(first) = found.first() {
                let id = crate::style::builtin_id!("border-radius");
                corners = crate::layout::radii(first.style.value(&styled.properties, id));
            }
            pictures.extend(found.iter().map(|picture| picture.location));
        } else {
            held.push(element.location);
        }
        let mut bind = element.field("bind").map(bind_sites).unwrap_or_default();
        let mut steps = EcoVec::new();
        nested_starts(element, &mut |path, start| match start {
            StartSite::On(label) => bind.push(BindSite {
                name: path.into(),
                label,
                value: "presses".into(),
            }),
            StartSite::Step(step) => steps.push(step),
            _ => {}
        });
        out.push(Site {
            slide,
            pictures,
            corners,
            drawings: drawn
                .iter()
                .filter(|site| held.contains(&site.location))
                .filter_map(|site| {
                    let written = super::animate::element_at(&written?.root, site.location)?;
                    // Of its own component: another's drawing, such as a
                    // plot in its caption, does not follow its view.
                    (written.name.namespace == element.name.namespace)
                        .then(|| (written.clone(), site.clone()))
                })
                .collect(),
            parts: {
                let mut parts = EcoVec::new();
                parts_of(element, namespace, &mut parts);
                parts
            },
            element: element.clone(),
            track: decl
                .input
                .then(|| Track::of(&behaviour.signature(&fields)))
                .flatten(),
            linked: (behaviour.signature(&fields).values.iter())
                .filter(|value| value.linked)
                .map(|value| value.name.clone())
                .collect(),
            fields,
            held,
            region: None,
            input: decl.input,
            // A start condition is a value of the field `start`; an element
            // whose schema has one and that leaves it out starts on a click
            // on it, as an `#animate` without one does (SPEC §10.3).
            start: match element.field("start") {
                Some(value) if !matches!(value, Value::None) => start_site(value),
                _ => component
                    .element(element.name.name.as_str())
                    .is_some_and(|schema| schema.fields.iter().any(|f| f.name.as_str() == "start"))
                    .then_some(StartSite::Click),
            },
            ignore_retrigger: matches!(
                element.field("retrigger"),
                Some(Value::Str(s)) if s.as_str() == "ignore"
            ),
            bind,
            links: EcoVec::new(),
            steps,
            accessible_name: accessible_name(db, build, element),
        });
    });
    if !out.is_empty() {
        collect(root, None, &slide_of, &mut |region, _| {
            if region.name.namespace.is_some() || region.name.name.as_str() != "live" {
                return;
            }
            collect(region, None, &slide_of, &mut |element, _| {
                let mut sites = out.iter_mut();
                if let Some(site) = sites.find(|s| s.element.location == element.location) {
                    site.region = Some(region.location);
                }
            });
        });
        super::links::find(db, build, &mut out);
    }
    out
}

/// A picture that a document's own file shows for an element with an embed
/// (SPEC §10.5, "Embeds"), which Office's writers make more of.
#[derive(Debug, Clone, PartialEq)]
pub struct EmbedPicture {
    /// The picture, an `image` that the element's fallback made.
    pub picture: Location,
    /// What a live window shows in its place.
    pub embed: folio_component::Embed,
    /// What starts the element, as [`Site::start`].
    pub start: Option<StartSite>,
    /// The address of the link the picture is in, if any.
    pub page: Option<EcoString>,
}

/// The pictures of a build's elements with embeds, in document order, of
/// a document of any kind.
pub fn embed_pictures(db: &dyn Db, build: Build<'_>) -> Vec<EmbedPicture> {
    let Some(host) = component_host(db, build.project(db)).as_ref() else {
        return Vec::new();
    };
    let Some(root) = crate::pipeline::selected_root(db, build) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    collect(root, None, &HashMap::new(), &mut |element, _| {
        let Some(namespace) = element.name.namespace.as_ref() else {
            return;
        };
        let name = element.name.name.as_str();
        let mut components = host.components();
        let component = components.find(|c| &c.manifest.namespace() == namespace);
        let Some(behaviour) = component.and_then(|c| c.runtime(name)) else {
            return;
        };
        let Some(embed) = behaviour.embed(&crate::eval::instance_view(element)) else {
            return;
        };
        let mut page = None;
        let mut picture = None;
        collect(element, None, &HashMap::new(), &mut |held, _| {
            if held.name.namespace.is_some() || picture.is_some() {
                return;
            }
            match (held.name.name.as_str(), held.field("dest")) {
                ("link", Some(Value::Str(address))) => page = Some(address.clone()),
                ("image", _) => picture = Some(held.location),
                _ => {}
            }
        });
        if let Some(picture) = picture {
            out.push(EmbedPicture {
                picture,
                embed,
                start: match element.field("start") {
                    Some(value) if !matches!(value, Value::None) => start_site(value),
                    _ => Some(StartSite::Click),
                },
                page,
            });
        }
    });
    out
}

/// The blocks of the component `namespace` that an element's body holds, one
/// in another too.
fn parts_of(element: &Element, namespace: &Name, out: &mut EcoVec<Location>) {
    let Some(Value::Content(body)) = element.field(folio_component::BODY) else {
        return;
    };
    for child in crate::style::content_elements(body) {
        if child.kind == ElementKind::Block && child.name.namespace.as_ref() == Some(namespace) {
            out.push(child.location);
        }
        parts_of(child, namespace, out);
    }
}

/// The slide of each `#slide` element and of each top-level block of a
/// slide that a heading or a `slide-break` starts, counted from 0.
pub(super) fn slide_of(slides: &crate::pipeline::slides::Slides) -> HashMap<Location, usize> {
    let mut slide_of: HashMap<Location, usize> = HashMap::new();
    for (i, slide) in slides.slides.iter().enumerate() {
        slide_of.insert(slide.start, i);
        for block in &slide.blocks {
            slide_of.entry(*block).or_insert(i);
        }
    }
    slide_of
}

/// The locations of an element node and of the elements it holds.
fn holds(node: &StyledNode, out: &mut EcoVec<Location>) {
    if matches!(node.name, crate::style::NodeName::Element(_)) && !out.contains(&node.location) {
        out.push(node.location);
    }
    for child in &node.children {
        holds(child, out);
    }
}

/// Calls `f` on every element of a tree with the slide it stands on.
pub(super) fn collect<'e>(
    element: &'e Element,
    slide: Option<usize>,
    slide_of: &HashMap<Location, usize>,
    f: &mut impl FnMut(&'e Element, Option<usize>),
) {
    let slide = slide_of.get(&element.location).copied().or(slide);
    f(element, slide);
    let mut seen = Seen::new();
    for (_, value) in element.fields.iter() {
        for content in value.contents_unseen(&mut seen) {
            for node in content.nodes() {
                if let Node::Element(child) = node {
                    collect(child, slide, slide_of, f);
                }
            }
        }
    }
}

/// A start condition's value, as `crate::eval` writes it.
pub(super) fn start_site(value: &Value) -> Option<StartSite> {
    let Value::Dict(dict) = value else {
        return None;
    };
    let Some(Value::Str(trigger)) = dict.get(crate::eval::TRIGGER) else {
        return None;
    };
    match trigger.as_str() {
        "on-step" => match dict.get("step") {
            Some(Value::Int(n)) => u32::try_from(*n).ok().map(StartSite::Step),
            _ => None,
        },
        "on-click" => Some(StartSite::Click),
        "manual" => Some(StartSite::Manual),
        "on" => match dict.get("target") {
            Some(Value::Label(label)) => Some(StartSite::On(label.clone())),
            _ => None,
        },
        _ => None,
    }
}

/// Calls `f` on every start condition inside the dictionaries that an
/// element of a component holds in its own fields (D-2269-1), such as
/// `views: (side: (start: on-step(2)))` of a 3D drawing, with the names that
/// lead to it joined by hyphens (`views-side-start`). The fields `start` and
/// `bind` are the core's. An array holds none: it may be a long list of data.
pub(crate) fn nested_starts(element: &Element, f: &mut impl FnMut(&str, StartSite)) {
    fn inner(path: &str, value: &Value, f: &mut impl FnMut(&str, StartSite)) {
        let Value::Dict(dict) = value else {
            return;
        };
        if let Some(start) = start_site(value) {
            f(path, start);
            return;
        }
        for (key, value) in dict.iter() {
            if matches!(value, Value::Dict(_)) {
                inner(&format!("{path}-{key}"), value, f);
            }
        }
    }
    if element.name.namespace.is_none() {
        return;
    }
    for (key, value) in element.fields.iter() {
        if !matches!(key.as_str(), "start" | "bind") {
            inner(key, value, f);
        }
    }
}

/// The published values a `bind:` dictionary names.
fn bind_sites(value: &Value) -> EcoVec<BindSite> {
    let Value::Dict(dict) = value else {
        return EcoVec::new();
    };
    dict.iter()
        .filter_map(|(name, value)| {
            let Value::Dict(reference) = value else {
                return None;
            };
            match (
                reference.get(crate::eval::PUBLISHED),
                reference.get("value"),
            ) {
                (Some(Value::Label(label)), Some(Value::Str(value))) => Some(BindSite {
                    name: name.clone(),
                    label: label.clone(),
                    value: value.clone(),
                }),
                _ => None,
            }
        })
        .collect()
}

/// The plain text of an element's `label` field, its `name` or its `alt`.
fn accessible_name(db: &dyn Db, build: Build<'_>, element: &Element) -> Option<EcoString> {
    let read = |field: &str, content: &crate::eval::Content| {
        let at = crate::style::TextPlace::new(element.location, field);
        content.shown_text(crate::style::languages(db, build), &at)
    };
    let text = |field: &str| match element.field(field)? {
        Value::Content(content) => Some(read(field, content)),
        Value::Str(s) => Some(s.clone()),
        // A package's dynamic element holds it in a part of its own.
        Value::Array(_) => crate::eval::dynamic::moved(element, field).map(|c| read(field, c)),
        _ => None,
    };
    text("label")
        .or_else(|| text("name"))
        .or_else(|| text("alt"))
        .map(|s| s.trim().into())
        .filter(|s: &EcoString| !s.is_empty())
}

/// The box that what a dynamic element shows takes on a laid-out
/// fragment, such as a slide's page, in its coordinates: the union of its
/// glyphs, each from its baseline up a font size and down a quarter of
/// one, and of the space it keeps after them (SPEC §10.5), which is its
/// reserved box. A block that draws no background or border of its own
/// takes the boxes of the parts its fallback made instead, such as a
/// timer's panel, since its own is as wide as its column. `None` where the
/// fragment shows none of it, as on a step that leaves it out or hides it.
pub fn area(fragment: &Fragment, site: &Site) -> Option<Rect> {
    let held: HashSet<Location> = site.held.iter().copied().collect();
    let mut area = Areas::default();
    area_in(
        fragment,
        site,
        &held,
        Location::DETACHED,
        Point::default(),
        &mut area,
    );
    area.shown.or(area.column)
}

/// The boxes of a dynamic element on a fragment ([`area`]).
#[derive(Default)]
struct Areas {
    /// Of what it shows.
    shown: Option<Rect>,
    /// Of a block that draws nothing of its own.
    column: Option<Rect>,
}

fn area_in(
    fragment: &Fragment,
    site: &Site,
    held: &HashSet<Location>,
    around: Location,
    offset: Point,
    area: &mut Areas,
) {
    let location = site.element.location;
    let block = site.element.kind == ElementKind::Block;
    let around = match fragment.location() {
        Location::DETACHED => around,
        own => own,
    };
    for (pos, item) in fragment.items.iter() {
        let at = Point::new(offset.x + pos.x, offset.y + pos.y);
        match item {
            FragmentItem::Group(inner) => {
                // The space the element keeps after what it shows is a
                // group of its own; a group of what it holds, such as a
                // paragraph made around it, is as wide as its line.
                let rect = Rect::new(at, inner.size);
                let draws = || {
                    let mut items = inner.items.iter();
                    items.any(|(_, item)| matches!(item, FragmentItem::Shape { .. }))
                };
                if inner.location() == location {
                    if block && !draws() {
                        grow(&mut area.column, rect);
                    } else {
                        grow(&mut area.shown, rect);
                    }
                } else if site.parts.contains(&inner.location())
                    // What stands for a picture whose file is missing.
                    || site.pictures.contains(&inner.location())
                {
                    grow(&mut area.shown, rect);
                }
                area_in(inner, site, held, around, at, area);
            }
            FragmentItem::Object(object) if object.location == location => {
                grow(&mut area.shown, Rect::new(at, object.size));
            }
            FragmentItem::Image(image) if site.pictures.contains(&image.location) => {
                grow(&mut area.shown, Rect::new(at, image.size));
            }
            FragmentItem::Text(run) => {
                if let Some(glyphs) = own_glyphs(run, held, around) {
                    let x = advance(run, 0..glyphs.start);
                    let width = advance(run, glyphs);
                    grow(
                        &mut area.shown,
                        Rect::new(
                            Point::new(at.x + x, at.y - run.size),
                            Size::new(width, run.size * 1.25),
                        ),
                    );
                }
            }
            _ => {}
        }
    }
}

fn grow(area: &mut Option<Rect>, rect: Rect) {
    *area = Some(match *area {
        None => rect,
        Some(old) => {
            let x0 = old.origin.x.min(rect.origin.x);
            let y0 = old.origin.y.min(rect.origin.y);
            let x1 = (old.origin.x + old.size.width).max(rect.origin.x + rect.size.width);
            let y1 = (old.origin.y + old.size.height).max(rect.origin.y + rect.size.height);
            Rect::new(Point::new(x0, y0), Size::new(x1 - x0, y1 - y0))
        }
    });
}

/// The glyphs of a run that come from the element, as one
/// range: from the first to the last of them, a glyph of no instance of
/// its own coming from `around`, the instance of the box around the run.
pub(super) fn own_glyphs(
    run: &GlyphRun,
    held: &HashSet<Location>,
    around: Location,
) -> Option<Range<usize>> {
    let own = |i: &usize| held.contains(&glyph_location(run, *i, around));
    let first = (0..run.glyphs.len()).find(own)?;
    let last = (0..run.glyphs.len()).rev().find(own)?;
    Some(first..last + 1)
}

/// The width of some of a run's glyphs.
pub(super) fn advance(run: &GlyphRun, glyphs: Range<usize>) -> Abs {
    run.glyphs[glyphs]
        .iter()
        .fold(Abs::zero(), |w, g| w + g.x_advance.at(run.size))
}

/// A laid-out page of a slide at a step, painted for the
/// views of the dynamic elements on it (SPEC §10.5): what the rules on the
/// views' states change, of the elements themselves and of any other
/// ([`crate::style::repaint`], D-1712-1), and each element's text at
/// its view's values set in place of the text it shows at its defaults, in
/// the font, size and paint of that text, from where that text starts. It
/// lays nothing out: a value's text that its reserved box was measured for
/// fits the box. `step` is the step of slide `slide` (counted from 0) the
/// fragment shows, whose `:step` rules hold under those of the states (from 1). Where an element
/// shows other text than its defaults' (a stylesheet's `fallback`), or that
/// text is set in more than one run, its text is left as laid out. A slider
/// gets its track, with the thumb where its value stands (D-2027-1). What a
/// generator drew of an element is drawn again for its view first, and a
/// drawing of another element that the rules restyle with the look they
/// give its primitives. What `visibility: hidden` hides in the states is
/// left out last, and what they show is there: the page's `whole` holds it
/// ([`Page::whole`]). `None` where nothing changes.
pub fn paint(
    db: &dyn Db,
    build: Build<'_>,
    slide: usize,
    step: u32,
    page: &Page,
    views: &[(&Site, &View)],
) -> Option<Fragment> {
    let stepped = build.base(db).with_step(db, step.max(1));
    let fragment = page.whole.as_ref().unwrap_or(&page.fragment);
    let mut out: Option<Fragment> = None;
    // The states, by the stylesheet's state rules.
    let styled = state_styles_of(db, build, step, views);
    // What generators drew of the elements, drawn again for their views.
    let mut again = HashSet::new();
    // What is drawn again is drawn whole, so without what the step hides once
    // more.
    let hides = std::cell::OnceCell::new();
    let left = |location, items| {
        let hides = hides.get_or_init(|| crate::layout::StepHides::of(db, build, slide, step));
        match hides {
            Some(hides) => hides.leave_out(location, items),
            None => items,
        }
    };
    for (site, view) in views {
        for (written, generated) in &site.drawings {
            again.insert(generated.location);
            if let Some(drawn) = drawn_for(db, stepped, written, generated, view, &styled, false)
                && let Some(drawn) = super::animate::replace(
                    out.as_ref().unwrap_or(fragment),
                    generated.location,
                    &left(generated.location, drawn.items()),
                )
            {
                out = Some(drawn);
            }
        }
    }
    for (location, items) in relooked(db, stepped, &styled, &again) {
        let items = left(location, items);
        let base = out.as_ref().unwrap_or(fragment);
        if let Some(drawn) = super::animate::replace(base, location, &items) {
            out = Some(drawn);
        }
    }
    for (group, style) in &styled {
        let base = out.as_ref().unwrap_or(fragment);
        let repainted = crate::style::repaint(base, group, Some(style));
        if repainted.fragment != *base {
            out = Some(repainted.fragment);
        }
    }
    for (site, view) in views {
        // The text of one with drawings is their labels.
        if !site.drawings.is_empty() {
            continue;
        }
        // The text at the view's values.
        if let Some((old, new, case, lang)) = texts(db, build, site, view)
            && old != new
        {
            let base = out.as_ref().unwrap_or(fragment);
            let fonts = crate::fonts::fonts(db, build.project(db));
            let shape = |run: &GlyphRun, text: &str| {
                let font = run_font(db, fonts, run)?;
                Some(shape(&font, text, &EcoVec::new(), case, &lang))
            };
            let held: HashSet<Location> = site.held.iter().copied().collect();
            let location = site.element.location;
            if let Some(changed) = retext(base, &held, location, &old, &new, &shape) {
                out = Some(changed);
            }
        }
    }
    // The tracks of sliders, in the colours of their captions now.
    for (site, view) in views {
        let base = out.as_ref().unwrap_or(fragment);
        if let Some(drawn) = track::draw(fragment, base, site, view) {
            out = Some(drawn);
        }
    }
    // What the states hide and show.
    let tree = crate::pipeline::step_styled(db, stepped)?;
    let visibility = crate::style::builtin_id!("visibility");
    let changes = styled
        .iter()
        .flat_map(|(_, style)| &style.restyled)
        .any(|(_, style)| crate::style::is_invisible(style, &tree.properties, visibility));
    if page.whole.is_none() && !changes {
        return out;
    }
    let restyled: HashMap<Location, &ComputedStyle> = styled
        .iter()
        .flat_map(|(_, style)| &style.restyled)
        .map(|(location, style)| (*location, style))
        .collect();
    let hidden = crate::style::invisible(&tree.properties, &tree.root, &restyled);
    let shown = crate::layout::without(out.as_ref().unwrap_or(fragment), &hidden);
    (shown != page.fragment).then_some(shown)
}

/// A group of elements that state rules match, with its style while some of
/// them apply.
pub(super) type StyledGroup<'db> = (&'db crate::style::StateGroup, &'db crate::style::StateStyle);

/// The states of dynamic elements in their views, by location.
fn in_states<'v>(views: &[(&Site, &'v View)]) -> HashMap<Location, &'v [Name]> {
    views
        .iter()
        .map(|(site, view)| (site.element.location, view.states.as_slice()))
        .collect()
}

/// The groups of elements that the rules on some views' states restyle, at a
/// step of their slide.
pub(super) fn state_styles_of<'db>(
    db: &'db dyn Db,
    build: Build<'db>,
    step: u32,
    views: &[(&Site, &View)],
) -> Vec<StyledGroup<'db>> {
    let Some(matched) = crate::style::state_styles(db, build).as_ref() else {
        return Vec::new();
    };
    let stepped = build.base(db).with_step(db, step.max(1));
    let states = in_states(views);
    matched
        .groups
        .iter()
        .filter_map(|group| {
            let active = group.active(&states);
            if active.is_empty() {
                return None;
            }
            let style = crate::style::state_style(db, stepped, group.root, active);
            Some((group, style.as_ref()?))
        })
        .collect()
}

/// The style some groups' states give an element, if they change it: an
/// element is in one group.
pub(super) fn style_in<'a>(
    styled: &[StyledGroup<'a>],
    location: Location,
) -> Option<&'a ComputedStyle> {
    styled.iter().find_map(|(_, style)| style.style(location))
}

/// The groups of a dynamic element and of what it holds with what the rules
/// on its own states make of them in a view, at a step of its slide. What
/// its states change elsewhere is left out, as are the states of any other
/// element.
pub(super) fn state_style_of<'db>(
    db: &'db dyn Db,
    build: Build<'db>,
    step: u32,
    site: &Site,
    view: &View,
) -> Vec<StyledGroup<'db>> {
    let Some(matched) = crate::style::state_styles(db, build).as_ref() else {
        return Vec::new();
    };
    let stepped = build.base(db).with_step(db, step.max(1));
    let states = in_states(&[(site, view)]);
    matched
        .groups
        .iter()
        .filter_map(|group| {
            let active = group.only(&group.active(&states), &site.held);
            if active.is_empty() {
                return None;
            }
            let style = crate::style::state_style(db, stepped, group.root, active);
            Some((group, style.as_ref()?))
        })
        .collect()
}

/// The drawings whose primitives the states restyle, but for those in `but`, each by its location with what it then draws, from the
/// start of its baseline. A drawing that a continuous animation moves is
/// left to it (SPEC §10.3).
fn relooked(
    db: &dyn Db,
    build: Build<'_>,
    styled_groups: &[StyledGroup<'_>],
    but: &HashSet<Location>,
) -> Vec<(Location, EcoVec<(Point, FragmentItem)>)> {
    if styled_groups.is_empty() {
        return Vec::new();
    }
    let (Some(collected), Some(styled)) = (
        crate::text::collect_text(db, build).as_ref(),
        crate::pipeline::step_styled(db, build),
    ) else {
        return Vec::new();
    };
    let objects = collected.paragraphs.iter().flat_map(|p| p.objects.iter());
    objects
        .filter(|o| !but.contains(&o.location))
        .filter_map(|object| {
            let drawing = object.drawing.as_deref()?;
            let mut looks = HashMap::new();
            for (i, item) in drawing.items.iter().enumerate() {
                if let Some(style) = style_in(styled_groups, item.location) {
                    let look = crate::text::look(&styled.properties, style, item.nth, &mut |_| {});
                    if look != item.look {
                        looks.insert(i, look);
                    }
                }
            }
            // A template's drawing has the location of the element it draws,
            // whose style is not its primitives'.
            if looks.is_empty() || drawing.decorative || !drawing.states.is_empty() {
                return None;
            }
            let resolved = crate::layout::placed_drawing(db, build, object.location)?;
            let items = crate::layout::relook(drawing, resolved, &looks);
            Some((object.location, items))
        })
        .collect()
}

/// A dynamic element's drawing, drawn for a view ([`drawn_for`]).
pub(super) struct DrawnAgain {
    /// The drawing, with the paragraphs of its labels those of the build
    /// it was drawn in.
    pub drawing: crate::layout::resolved::ResolvedDrawing,
    /// Where its origin stands from that of the drawing as laid out.
    pub shift: Point,
    /// The text of each label that differs from the text laid out, by its
    /// paragraph.
    pub texts: HashMap<usize, EcoString>,
}

impl DrawnAgain {
    /// What it draws, from the origin of the drawing as laid out.
    fn items(self) -> EcoVec<(Point, FragmentItem)> {
        let up = Point::new(Abs::zero(), self.drawing.size.height);
        crate::layout::drawing_items(&self.drawing)
            .into_iter()
            .map(|(at, item)| {
                let at = at + self.shift;
                (Point::new(at.x - up.x, at.y - up.y), item)
            })
            .collect()
    }
}

/// The font a run is set in.
fn run_font(
    db: &dyn Db,
    fonts: &crate::fonts::Fonts,
    run: &GlyphRun,
) -> Option<folio_text::TextFont> {
    let face = fonts.faces().get(usize::try_from(run.font.0).ok()?)?;
    let font = face.font()?;
    db.text_cache().font(font.data(), font.index())
}

/// What a generated drawing of a dynamic element draws for a view (SPEC
/// §10.5), from the start of its baseline, in `build`, that of its slide's
/// step: its generator called with the
/// view, each primitive where it then stands, shown in the view's states
/// only and in its style in them (`style`), and each label that is text
/// alone ([`label_text`]) with its text then, in the font, size and paint
/// of the text layout set. `None` where
/// the build's layout has no such drawing, or the generator draws other
/// primitives than those laid out: it is then left as laid out. `kept`
/// says to memoise what the generator draws, for a view that a build
/// always shows, not one that a clock passes once.
pub(super) fn drawn_for(
    db: &dyn Db,
    build: Build<'_>,
    written: &Element,
    generated: &crate::style::GeneratedDrawing,
    view: &View,
    states: &[StyledGroup<'_>],
    kept: bool,
) -> Option<DrawnAgain> {
    let project = build.project(db);
    let collected = crate::text::collect_text(db, build).as_ref()?;
    let drawing = collected
        .paragraphs
        .iter()
        .flat_map(|p| p.objects.iter())
        .find(|o| o.location == generated.location)
        .and_then(|o| o.drawing.as_deref())?;
    let resolved = crate::layout::placed_drawing(db, build, generated.location)?;
    let mode = Some((build.variant(db).clone(), build.version(db).clone()));
    let body = match kept {
        true => {
            let (file, inputs) = (generated.file.clone(), generated.inputs.clone());
            let key = crate::eval::DrawKey::new(db, project, file, written.clone(), inputs, mode);
            let view = (view.states.clone(), view.values.clone(), view.kept.clone());
            crate::eval::state_drawing(db, key, view).clone()?
        }
        false => crate::eval::drawing_at_once(
            db,
            project,
            generated.file.clone(),
            mode,
            written,
            &generated.inputs,
            Some(view),
            None,
        )?,
    };
    let mut now: HashMap<Location, &Element> = HashMap::new();
    for element in crate::style::content_elements(&body) {
        collect(element, None, &HashMap::new(), &mut |element, _| {
            now.insert(element.location, element);
        });
    }
    let same = drawing.items.iter().all(|item| {
        now.get(&item.location)
            .is_some_and(|e| e.name == item.element)
    });
    if !same {
        return None;
    }
    let fonts = crate::fonts::fonts(db, project);
    let styled = crate::pipeline::step_styled(db, build)?;
    let props = &styled.properties;
    let mut labels = HashMap::new();
    let mut texts = HashMap::new();
    for item in &drawing.items {
        let Some(label) = &item.label else {
            continue;
        };
        let Some(Value::Content(text)) = now[&item.location].field(folio_component::BODY) else {
            continue;
        };
        let paragraph = &collected.paragraphs.get(label.paragraph)?.paragraph;
        let set = resolved
            .labels
            .iter()
            .find(|l| l.paragraph == label.paragraph)?;
        let shape = |run: &GlyphRun, text: &str| {
            let font = run_font(db, fonts, run)?;
            let segment = paragraph.segments.iter().find_map(|s| match &s.kind {
                SegmentKind::Text { features, case, .. } => Some((features, *case, &s.lang)),
                _ => None,
            })?;
            let lang = segment.2.clone().unwrap_or_else(Lang::english);
            Some(shape(&font, text, segment.0, segment.1, &lang))
        };
        let (_, format) = language(db, project, props, find_styled(&styled.root, item.location));
        if let Some(text) = label_text(text, &format)
            && let Some(changed) = relabelled(set, &paragraph.text, &text, &shape)
        {
            labels.insert(label.paragraph, changed);
            texts.insert(label.paragraph, text);
        }
    }
    let (drawing, shift) = crate::layout::resolve_again(
        drawing,
        resolved,
        &mut |item| {
            let element = now[&item.location];
            if let Some(kind) = crate::text::primitive_kind(element) {
                item.kind = kind;
            }
            item.place(crate::text::Placing::of(element));
            if let Some(style) = style_in(states, item.location) {
                item.look = crate::text::look(props, style, item.nth, &mut |_| {});
            }
        },
        &labels,
    );
    Some(DrawnAgain {
        drawing,
        shift,
        texts,
    })
}

/// The text of a label that is text alone: what it writes and the numbers
/// a script shows in it, in the number format of its text. `None` for a
/// label that holds anything else, which stays as laid out: an element may
/// be content for other variants or one a stylesheet hides, which only the
/// build's own stages leave out (SPEC §6.4), and a quotation mark is set
/// by its neighbours.
fn label_text(body: &crate::eval::Content, format: &folio_math::NumberFormat) -> Option<EcoString> {
    let mut out = EcoString::new();
    for node in body.nodes() {
        match node {
            Node::Text { text, .. } => out.push_str(text),
            Node::Space(_) => out.push(' '),
            Node::Element(element) => {
                out.push_str(&crate::locale::number_text(
                    &crate::eval::script_number(element)?,
                    format,
                ));
            }
            _ => return None,
        }
    }
    Some(out.trim().into())
}

/// A laid-out label with `new` in place of its text `old` ([`retext`]), its
/// box as much wider as its text; `None` where the text is the same or
/// cannot be set anew.
fn relabelled(
    label: &crate::layout::resolved::ResolvedLabel,
    old: &str,
    new: &str,
    shape: &Shaper<'_>,
) -> Option<crate::layout::ChangedLabel> {
    if old == new {
        return None;
    }
    // The runs of the label, each with the box around it and its end.
    fn runs(
        fragment: &Fragment,
        around: Location,
        x: Abs,
        f: &mut impl FnMut(&GlyphRun, Location, Abs),
    ) {
        let around = match fragment.location() {
            Location::DETACHED => around,
            own => own,
        };
        for (at, item) in fragment.items.iter() {
            match item {
                FragmentItem::Group(inner) => runs(inner, around, x + at.x, f),
                FragmentItem::Text(run) => f(run, around, x + at.x + run.width()),
                _ => {}
            }
        }
    }
    let mut fragment = Fragment::new(label.size);
    for (at, item) in &label.items {
        fragment.push(*at, item.clone());
    }
    let mut held = HashSet::new();
    let mut first = None;
    runs(
        &fragment,
        Location::DETACHED,
        Abs::zero(),
        &mut |run, around, _| {
            for i in 0..run.glyphs.len() {
                let location = glyph_location(run, i, around);
                first.get_or_insert(location);
                held.insert(location);
            }
        },
    );
    let location = first?;
    let end = |fragment: &Fragment| {
        let mut end = Abs::zero();
        runs(
            fragment,
            Location::DETACHED,
            Abs::zero(),
            &mut |_, _, at| end = end.max(at),
        );
        end
    };
    let changed = retext(&fragment, &held, location, old, new, shape)?;
    let wider = end(&changed) - end(&fragment);
    Some((
        Size::new(label.size.width + wider, label.size.height),
        changed.items,
    ))
}

/// The text an element shows at its defaults and at a view's values, as
/// the text stage sets it: words in the document's language, numbers in
/// the number format of the element's text, with the case its letters
/// are set in and their language. `None` for an element whose text does
/// not depend on its values.
fn texts(
    db: &dyn Db,
    build: Build<'_>,
    site: &Site,
    view: &View,
) -> Option<(EcoString, EcoString, folio_text::Case, Lang)> {
    let project = build.project(db);
    let host = component_host(db, project).as_ref()?;
    let element = &site.element;
    let behaviour: &dyn RuntimeBehaviour = host
        .components()
        .find(|c| Some(&c.manifest.namespace()) == element.name.namespace.as_ref())?
        .runtime(element.name.name.as_str())?;
    let words = project.manifest(db).project.lang.v.language();
    // The number format of the element's text, from its computed style.
    let styled = crate::pipeline::step_styled(db, build)?;
    let props = &styled.properties;
    let node = find_styled(&styled.root, element.location);
    let value = |name: &str| {
        node.and_then(|node| node.style.value(props, crate::style::builtin(props, name)))
    };
    let (lang, format) = language(db, project, props, node);
    if let Some((old, new)) = crate::eval::dynamic::text_in(db, project, element, view) {
        return Some((
            old,
            new,
            crate::text::case_of(value("text-transform")),
            lang,
        ));
    }
    let defaults = View::defaults(&behaviour.signature(&site.fields));
    let old = behaviour.text(&site.fields, &defaults.values)?;
    let new = behaviour.text(&site.fields, &view.values)?;
    let keyword = |property: &str| {
        node.and_then(|node| crate::variants::select::keyword_of(&node.style, props, property))
    };
    Some((
        plain_pieces(&old, element, &words, &format, &keyword, db, build),
        plain_pieces(&new, element, &words, &format, &keyword, db, build),
        crate::text::case_of(value("text-transform")),
        lang,
    ))
}

/// The language of a styled node's text, the project's where the node has
/// none, and the number format of that text.
fn language(
    db: &dyn Db,
    project: crate::db::Project,
    props: &crate::style::Properties,
    node: Option<&StyledNode>,
) -> (Lang, folio_math::NumberFormat) {
    let value =
        |name: &str| node.and_then(|n| n.style.value(props, crate::style::builtin(props, name)));
    let lang = match value("lang") {
        Some(folio_component::Value::Str(tag)) => Lang::new(tag),
        _ => None,
    };
    let lang = lang
        .or_else(|| Lang::new(project.manifest(db).project.lang.v.as_str()))
        .unwrap_or_else(Lang::english);
    let format = crate::locale::number_format(&lang, value("decimal-marker"));
    (lang, format)
}

/// The styled node of the element at `location`.
fn find_styled(node: &StyledNode, location: Location) -> Option<&StyledNode> {
    if node.location == location && matches!(node.name, crate::style::NodeName::Element(_)) {
        return Some(node);
    }
    node.children
        .iter()
        .find_map(|child| find_styled(child, location))
}

/// Shapes a text, left to right, in one font and in the case its letters
/// are set in (D-1339-1): its glyphs in font units, with the size of the
/// font's em square.
fn shape(
    font: &folio_text::TextFont,
    text: &str,
    features: &EcoVec<folio_text::Feature>,
    case: folio_text::Case,
    lang: &Lang,
) -> (Vec<folio_text::Glyph>, u16) {
    let paragraph = Paragraph {
        text: text.into(),
        segments: EcoVec::from([Segment {
            range: 0..text.len(),
            kind: SegmentKind::Text {
                font: Some(font.clone()),
                features: features.clone(),
                case,
            },
            // The language decides only the case mappings here.
            lang: (case != folio_text::Case::AsWritten).then(|| lang.clone()),
            hyphenate: false,
            anchor: false,
        }]),
    };
    let shaped = folio_text::shape(&paragraph);
    let mut glyphs = Vec::new();
    for item in &shaped.items {
        if let folio_text::ItemKind::Glyphs { glyphs: g, .. } = &item.kind {
            glyphs.extend(g.iter().copied());
        }
    }
    (glyphs, font.units_per_em())
}

/// Shapes a text in the font of a run ([`shape`]).
type Shaper<'a> = dyn Fn(&GlyphRun, &str) -> Option<(Vec<folio_text::Glyph>, u16)> + 'a;

/// A glyph of the element's text on a fragment: the path to its run
/// (the index of each item, through the groups that hold it), the glyph's
/// index in the run, and the characters it shows.
struct Shown {
    path: Vec<usize>,
    glyph: usize,
    chars: Vec<char>,
}

/// The glyphs of the element at `location` on a fragment, in the order of
/// its items, each run's in its order: what the element shows.
fn shown(
    fragment: &Fragment,
    held: &HashSet<Location>,
    around: Location,
    path: &mut Vec<usize>,
    out: &mut Vec<Shown>,
) {
    let around = match fragment.location() {
        Location::DETACHED => around,
        own => own,
    };
    for (i, (_, item)) in fragment.items.iter().enumerate() {
        path.push(i);
        match item {
            FragmentItem::Group(inner) => shown(inner, held, around, path, out),
            FragmentItem::Text(run) => {
                for (g, glyph) in run.glyphs.iter().enumerate() {
                    if !held.contains(&glyph_location(run, g, around)) {
                        continue;
                    }
                    let range = glyph.range.start as usize..glyph.range.end as usize;
                    out.push(Shown {
                        path: path.clone(),
                        glyph: g,
                        chars: run.text.get(range).unwrap_or_default().chars().collect(),
                    });
                }
            }
            _ => {}
        }
        path.pop();
    }
}

/// The element a run's glyph comes from, inside the box of `around`.
fn glyph_location(run: &GlyphRun, i: usize, around: Location) -> Location {
    match run.instance(i) {
        Location::DETACHED => around,
        location => location,
    }
}

/// A character as it is compared between a text and the glyphs that show
/// it: spaces dropped (a unit's thin spaces are gaps, not glyphs), and
/// superscript digits and signs as the digits and signs that a raised run
/// shows.
fn normal(c: char) -> Option<char> {
    if c.is_whitespace() {
        return None;
    }
    Some(match c {
        '⁰' => '0',
        '¹' => '1',
        '²' => '2',
        '³' => '3',
        '⁴' => '4',
        '⁵' => '5',
        '⁶' => '6',
        '⁷' => '7',
        '⁸' => '8',
        '⁹' => '9',
        '⁻' | '-' => '−',
        '⁺' => '+',
        c => c,
    })
}

/// The fragment with the part of the element's text `old` that `new`
/// changes set anew: the characters between what the two share at their
/// start and at their end, in the font, size and paint of the run that
/// shows them, from where they start, and the element's glyphs after them
/// moved by the difference in width. The element's text must end with
/// `old`, as the text stage set it, and the changed characters must stand
/// in one run. `None` where they do not, or the run's font has no glyph
/// for a new character.
fn retext(
    fragment: &Fragment,
    held: &HashSet<Location>,
    location: Location,
    old: &str,
    new: &str,
    shape: &Shaper<'_>,
) -> Option<Fragment> {
    let old: Vec<char> = old.chars().collect();
    let new: Vec<char> = new.chars().collect();
    // What the two share at their start and at their end.
    let mut prefix = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let room = old.len().min(new.len()) - prefix;
    let mut suffix = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take(room)
        .take_while(|(a, b)| a == b)
        .count();
    if prefix == old.len() && prefix == new.len() {
        return None;
    }
    // A change that only inserts takes a character beside it along, so
    // that it is anchored in a run, and one that starts or ends with a
    // space the character past it: what is set anew starts and ends with
    // characters that glyphs show.
    let seen = |c: Option<&char>| c.is_some_and(|&c| normal(c).is_some());
    loop {
        let changed = &old[prefix..old.len() - suffix];
        let back = prefix > 0;
        let on = suffix > 0;
        if changed.is_empty() {
            let before = back && (seen(old.get(prefix - 1)) || !on);
            if before {
                prefix -= 1;
            } else {
                suffix = suffix.checked_sub(1)?;
            }
        } else if back && !seen(changed.first()) {
            prefix -= 1;
        } else if on && !seen(changed.last()) {
            suffix -= 1;
        } else {
            break;
        }
    }
    let changed_old = &old[prefix..old.len() - suffix];
    let changed_new: String = new[prefix..new.len() - suffix].iter().collect();

    // The element's characters as its glyphs show them, each with its
    // glyph, compared in their normal form.
    let mut glyphs = Vec::new();
    shown(
        fragment,
        held,
        Location::DETACHED,
        &mut Vec::new(),
        &mut glyphs,
    );
    let mut page: Vec<(char, usize)> = Vec::new();
    for (g, glyph) in glyphs.iter().enumerate() {
        page.extend(glyph.chars.iter().filter_map(|&c| Some((normal(c)?, g))));
    }
    let norm = |chars: &[char]| chars.iter().filter_map(|&c| normal(c)).collect::<Vec<_>>();
    let whole = norm(&old);
    let start = page.len().checked_sub(whole.len())?;
    if page[start..]
        .iter()
        .map(|(c, _)| *c)
        .ne(whole.iter().copied())
    {
        return None;
    }
    let from = start + norm(&old[..prefix]).len();
    let count = norm(changed_old).len();
    if count == 0 {
        return None;
    }
    let first = page[from].1;
    let last = page[from + count - 1].1;
    // The changed glyphs stand in one run, one after another.
    let path = &glyphs[first].path;
    if glyphs[first..=last].iter().any(|g| &g.path != path) {
        return None;
    }
    let (g0, g1) = (glyphs[first].glyph, glyphs[last].glyph);
    if g1 < g0 || g1 - g0 != last - first {
        return None;
    }
    let FragmentItem::Text(run) = &item(fragment, path)?.1 else {
        return None;
    };
    let (set, units) = shape(run, &changed_new)?;
    if units == 0 || set.iter().any(|g| g.id == 0) {
        return None;
    }
    let em = |value: i32| folio_component::Em::new(f64::from(value) / f64::from(units));
    let len = u32::try_from(changed_new.len()).unwrap_or(u32::MAX);
    let source = run.glyphs[g0].source.clone();
    let set = GlyphRun {
        font: run.font,
        size: run.size,
        fill: run.fill.clone(),
        text: changed_new.as_str().into(),
        glyphs: set
            .iter()
            .map(|g| Glyph {
                id: u16::try_from(g.id).unwrap_or(0),
                x_advance: em(g.x_advance),
                x_offset: em(g.x_offset),
                y_offset: em(g.y_offset),
                range: g.cluster..next_cluster(&set, g.cluster, len),
                source: source.clone(),
            })
            .collect(),
        instances: EcoVec::from([(0, location)]),
    };
    let delta = set.width() - advance(run, g0..g1 + 1);

    let mut out = fragment.clone();
    // The element's glyphs in later runs move by the difference.
    let mut moved: Vec<&Vec<usize>> = glyphs[last + 1..]
        .iter()
        .map(|g| &g.path)
        .filter(|p| *p != path)
        .collect();
    moved.dedup();
    for later in moved {
        let (pos, _) = item_mut(&mut out, later)?;
        pos.x += delta;
    }
    // The run itself: the glyphs before, the new ones, and those after,
    // moved.
    let (pos, _) = item(fragment, path)?.clone();
    let mut pieces = Vec::new();
    if g0 > 0 {
        pieces.push((pos, FragmentItem::Text(slice(run, 0..g0))));
    }
    pieces.push((
        Point::new(pos.x + advance(run, 0..g0), pos.y),
        FragmentItem::Text(set),
    ));
    // Of those after, only the element's own move: the text around it
    // keeps its place, as in the element's later runs (no reflow).
    let own_end = glyphs[last..]
        .iter()
        .filter(|g| &g.path == path)
        .map(|g| g.glyph + 1)
        .max()
        .unwrap_or(g1 + 1);
    if g1 + 1 < own_end {
        pieces.push((
            Point::new(pos.x + advance(run, 0..g1 + 1) + delta, pos.y),
            FragmentItem::Text(slice(run, g1 + 1..own_end)),
        ));
    }
    if own_end < run.glyphs.len() {
        pieces.push((
            Point::new(pos.x + advance(run, 0..own_end), pos.y),
            FragmentItem::Text(slice(run, own_end..run.glyphs.len())),
        ));
    }
    let (&index, parent) = path.split_last()?;
    let items = &mut items_mut(&mut out, parent)?.items;
    let mut replaced: Vec<(Point, FragmentItem)> = items.iter().cloned().collect();
    replaced.splice(index..=index, pieces);
    *items = replaced.into_iter().collect();
    Some(out)
}

/// The item at a path of item indices through groups.
fn item<'f>(fragment: &'f Fragment, path: &[usize]) -> Option<&'f (Point, FragmentItem)> {
    let (&last, groups) = path.split_last()?;
    let mut at = fragment;
    for &i in groups {
        match &at.items.get(i)?.1 {
            FragmentItem::Group(inner) => at = inner,
            _ => return None,
        }
    }
    at.items.get(last)
}

/// The fragment at a path of group indices.
fn items_mut<'f>(fragment: &'f mut Fragment, path: &[usize]) -> Option<&'f mut Fragment> {
    let mut at = fragment;
    for &i in path {
        match &mut at.items.make_mut().get_mut(i)?.1 {
            FragmentItem::Group(inner) => at = inner,
            _ => return None,
        }
    }
    Some(at)
}

/// The item at a path of item indices through groups, to change.
fn item_mut<'f>(
    fragment: &'f mut Fragment,
    path: &[usize],
) -> Option<&'f mut (Point, FragmentItem)> {
    let (&last, groups) = path.split_last()?;
    items_mut(fragment, groups)?.items.make_mut().get_mut(last)
}

/// The byte where the cluster after `cluster` starts, or the text's end.
fn next_cluster(glyphs: &[folio_text::Glyph], cluster: u32, end: u32) -> u32 {
    glyphs
        .iter()
        .map(|g| g.cluster)
        .filter(|&c| c > cluster)
        .min()
        .unwrap_or(end)
}

/// Glyphs `range` of a run as a run of their own, with the text they show
/// and their instances.
fn slice(run: &GlyphRun, range: Range<usize>) -> GlyphRun {
    let glyphs = &run.glyphs[range.clone()];
    let lo = glyphs.iter().map(|g| g.range.start).min().unwrap_or(0);
    let hi = glyphs.iter().map(|g| g.range.end).max().unwrap_or(lo);
    let mut instances = EcoVec::new();
    let mut last = None;
    for (i, _) in glyphs.iter().enumerate() {
        let location = run.instance(range.start + i);
        if last != Some(location) {
            instances.push((u32::try_from(i).unwrap_or(u32::MAX), location));
            last = Some(location);
        }
    }
    GlyphRun {
        font: run.font,
        size: run.size,
        fill: run.fill.clone(),
        text: run
            .text
            .get(lo as usize..hi as usize)
            .unwrap_or_default()
            .into(),
        glyphs: glyphs
            .iter()
            .map(|g| {
                let mut g = g.clone();
                g.range = g.range.start - lo..g.range.end - lo;
                g
            })
            .collect(),
        instances,
    }
}
