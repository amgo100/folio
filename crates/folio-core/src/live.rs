//! Live regions on static targets (SPEC §10.6): which samples a deck shows
//! on pages of their own, after each slide's last step.
//!
//! Evaluation renders each region at its defaults and at its samples
//! (`crate::eval`'s `live` module), numbering a slide's samples across its
//! regions in document order. A build of one sample ([`Build::sample`])
//! shows that sample's renderings, and the defaults elsewhere; the deck
//! takes from it the slide as it is at the last step on which the
//! sample's region is visible. `live-static` on a region chooses whether
//! its samples have pages: `samples`, the initial value, does; `default`
//! shows the defaults alone.

use std::collections::{HashMap, HashSet};

use folio_component::{Location, Value as Style};

use crate::db::{Build, Db};
use crate::eval::{Element, Node, Value};
use crate::model::document;
use crate::pipeline::slides::Slide;
use crate::style::{NodeName, StyledNode};

/// A sample page of a slide: the sample it shows, and the step of the
/// slide it shows it at (`None` for a slide without steps).
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub struct SamplePage {
    /// The sample, numbered from 1 across the slide's regions.
    pub sample: u32,
    /// The step the page shows the slide at.
    pub step: Option<u32>,
}

/// The sample pages of `slide`, in the order of their samples, in a build
/// of the defaults `build`: one per sample of a region whose `live-static`
/// is `samples`, at the last step on which the region is visible. None
/// for a slide that no `#slide` makes, which holds no live region.
pub fn sample_pages(db: &dyn Db, build: Build<'_>, slide: &Slide) -> Vec<SamplePage> {
    if !slide.element {
        return Vec::new();
    }
    let project = build.project(db);
    let Some(doc) = document(
        db,
        project,
        build.variant(db).clone(),
        build.version(db).clone(),
    )
    .as_ref() else {
        return Vec::new();
    };
    let Some(element) = find(&doc.root, slide.start) else {
        return Vec::new();
    };
    // Each region of the slide, with its samples.
    let mut regions: Vec<(Location, Vec<u32>)> = Vec::new();
    regions_in(element, &mut regions);
    if regions.is_empty() {
        return Vec::new();
    }
    let Some(styled) = crate::pipeline::step_styled(db, build) else {
        return Vec::new();
    };
    let props = &styled.properties;
    let live_static = crate::style::builtin(props, "live-static");
    let mut nodes: HashMap<Location, &StyledNode> = HashMap::new();
    let wanted: HashSet<Location> = regions.iter().map(|(l, _)| *l).collect();
    styled_at(&styled.root, &wanted, &mut nodes);
    let mut out = Vec::new();
    for (location, samples) in regions {
        // A region the variant leaves out has no styled node.
        let Some(node) = nodes.get(&location) else {
            continue;
        };
        if matches!(
            node.style.value(props, live_static),
            Some(Style::Keyword(k)) if k.as_str() != "samples"
        ) {
            continue;
        }
        let Some(step) = last_visible(db, build, slide, location) else {
            continue;
        };
        out.extend(
            samples
                .into_iter()
                .map(|sample| SamplePage { sample, step }),
        );
    }
    out.sort_by_key(|page| page.sample);
    out
}

/// The last step on which the region at `location` is visible: `Some(None)`
/// for a slide without steps, `None` where no step shows it.
fn last_visible(
    db: &dyn Db,
    build: Build<'_>,
    slide: &Slide,
    location: Location,
) -> Option<Option<u32>> {
    if slide.steps <= 1 && slide.controls.is_empty() {
        return Some(None);
    }
    for step in (1..=slide.steps).rev() {
        let stepped = build.base(db).with_step(db, step);
        let Some(tree) = crate::pipeline::step_styled(db, stepped) else {
            continue;
        };
        let mut found = HashMap::new();
        styled_at(&tree.root, &HashSet::from([location]), &mut found);
        if found.is_empty() {
            continue;
        }
        if !crate::pipeline::steps::hidden(slide, step, &tree.root).contains(&location) {
            return Some(Some(step));
        }
    }
    None
}

/// The element at `location` in a document tree.
fn find(element: &Element, location: Location) -> Option<&Element> {
    if element.location == location {
        return Some(element);
    }
    element.fields.iter().find_map(|(_, value)| {
        contents(value).into_iter().find_map(|content| {
            content.nodes().iter().find_map(|node| match node {
                Node::Element(child) => find(child, location),
                _ => None,
            })
        })
    })
}

/// The live regions in an element, with the numbers of their samples.
fn regions_in(element: &Element, out: &mut Vec<(Location, Vec<u32>)>) {
    for (_, value) in element.fields.iter() {
        for content in contents(value) {
            for node in content.nodes() {
                let Node::Element(child) = node else {
                    continue;
                };
                if child.name.namespace.is_none() && child.name.name.as_str() == "live" {
                    let mut samples = Vec::new();
                    renderings_in(child, &mut samples);
                    samples.sort_unstable();
                    samples.dedup();
                    if !samples.is_empty() {
                        out.push((child.location, samples));
                    }
                } else {
                    regions_in(child, out);
                }
            }
        }
    }
}

/// The numbers of the samples rendered in a region: its renderings are
/// in its body, in the paragraphs of an inline one.
fn renderings_in(element: &Element, out: &mut Vec<u32>) {
    for (_, value) in element.fields.iter() {
        for content in contents(value) {
            for node in content.nodes() {
                let Node::Element(child) = node else {
                    continue;
                };
                if child.name.namespace.is_none()
                    && child.name.name.as_str() == crate::eval::RENDERING
                {
                    if let Some(Value::Int(n)) = child.field("sample")
                        && *n > 0
                    {
                        out.push(u32::try_from(*n).unwrap_or(u32::MAX));
                    }
                } else {
                    renderings_in(child, out);
                }
            }
        }
    }
}

/// The styled nodes at the locations `wanted`.
fn styled_at<'s>(
    node: &'s StyledNode,
    wanted: &HashSet<Location>,
    out: &mut HashMap<Location, &'s StyledNode>,
) {
    if matches!(node.name, NodeName::Element(_)) && wanted.contains(&node.location) {
        out.insert(node.location, node);
    }
    for child in &node.children {
        styled_at(child, wanted, out);
    }
}

fn contents(value: &Value) -> Vec<&crate::eval::Content> {
    match value {
        Value::Content(content) => vec![content],
        Value::Array(items) => items.iter().flat_map(contents).collect(),
        _ => Vec::new(),
    }
}
