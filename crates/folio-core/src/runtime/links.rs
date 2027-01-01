//! Which published values of a region's elements are in proportion to what
//! the region reads (D-2272-1), such as the angle a 3D drawing is seen from
//! to a slider's number: found from the renderings that the overflow check
//! makes of the region at the values of its inputs (SPEC §10.6), so that
//! nothing is evaluated for it.

use std::collections::HashMap;

use folio_component::{Location, Name, Value as PlainValue};

use super::sites::{LinkSite, Site, collect};
use crate::db::{Build, Db};
use crate::eval::{CHECK, Dict, Element, Node, Value};

/// Finds the links of the sites that stand in live regions.
pub(super) fn find(db: &dyn Db, build: Build<'_>, sites: &mut [Site]) {
    let linked = |site: &Site| site.region.is_some() && !site.linked.is_empty();
    if !sites.iter().any(linked) {
        return;
    }
    let document = crate::model::document(
        db,
        build.project(db),
        build.variant(db).clone(),
        build.version(db).clone(),
    );
    let Some(document) = document.as_ref() else {
        return;
    };
    let regions = crate::live::runtime_regions(db, build);
    for site in sites.iter_mut().filter(|site| linked(site)) {
        let region = regions.iter().find(|r| Some(r.location) == site.region);
        let Some(region) = region else { continue };
        let Some(element) = super::animate::element_at(&document.root, region.location) else {
            continue;
        };
        let renderings = renderings(element, &site.element);
        for name in &site.linked {
            let fields: Vec<(&Dict, f64)> = renderings
                .iter()
                .filter_map(|(values, element)| Some((*values, field(element, name)?)))
                .collect();
            // One that is not a number somewhere is in proportion to nothing.
            if fields.len() < renderings.len() {
                continue;
            }
            let link = region.params.iter().find_map(|param| {
                let points: Option<Vec<(f64, f64)>> = (fields.iter())
                    .map(|(values, y)| Some((number(values.get(&param.name)?)?, *y)))
                    .collect();
                let (scale, offset) = line(&points?)?;
                Some(LinkSite {
                    name: name.clone(),
                    source: param.source.clone()?,
                    scale,
                    offset,
                })
            });
            site.links.extend(link);
        }
    }
}

/// The renderings of a region that the overflow check makes, each with the
/// values it is at and what stands there in the place of `element`, an
/// element of the rendering at the defaults; none where one of them holds
/// other elements of its name.
fn renderings<'e>(region: &'e Element, element: &Element) -> Vec<(&'e Dict, &'e Element)> {
    let Some(Value::Content(body)) = region.field("body") else {
        return Vec::new();
    };
    // Where it stands among those of its name at the defaults, which come
    // before the samples.
    let mut before = Vec::new();
    let mut checks = Vec::new();
    for node in body.nodes() {
        let Node::Element(child) = node else { continue };
        match child.field(CHECK) {
            Some(Value::Dict(values)) if crate::eval::is_check(child) => {
                checks.push((values, named(child, element)));
            }
            _ => before.extend(named(child, element)),
        }
    }
    let at = |location: Location| before.iter().position(|e| e.location == location);
    let Some(place) = at(element.location) else {
        return Vec::new();
    };
    let count = checks.first().map_or(0, |(_, found)| found.len());
    if checks.iter().any(|(_, found)| found.len() != count) {
        return Vec::new();
    }
    (checks.into_iter())
        .filter_map(|(values, found)| Some((values, *found.get(place)?)))
        .collect()
}

/// The elements in a tree that have the name of `like`, in document order.
fn named<'e>(tree: &'e Element, like: &Element) -> Vec<&'e Element> {
    let mut out = Vec::new();
    collect(tree, None, &HashMap::new(), &mut |element, _| {
        if element.name == like.name {
            out.push(element);
        }
    });
    out
}

/// A field that is a number, or an angle, in degrees.
fn field(element: &Element, name: &Name) -> Option<f64> {
    match crate::eval::instance_view(element).field(name.as_str())? {
        PlainValue::Int(n) => Some(*n as f64),
        PlainValue::Number(n) => Some(n.get()),
        PlainValue::Angle(radians) => Some(radians.get().to_degrees()),
        _ => None,
    }
}

fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Int(n) => Some(*n as f64),
        Value::Float(x) => Some(x.get()),
        _ => None,
    }
}

/// The slope of the line through points and its height at 0, where they lie
/// on one that is not level.
fn line(points: &[(f64, f64)]) -> Option<(f64, f64)> {
    let least = points.iter().min_by(|a, b| a.0.total_cmp(&b.0))?;
    let most = points.iter().max_by(|a, b| a.0.total_cmp(&b.0))?;
    let scale = (most.1 - least.1) / (most.0 - least.0);
    if !scale.is_finite() || scale == 0.0 {
        return None;
    }
    // An angle turned into radians and back is off by its last digits.
    let scale = tidy(scale);
    let offset = tidy(least.1 - scale * least.0);
    let on = |&(x, y): &(f64, f64)| (x * scale + offset - y).abs() < 1e-6;
    points.iter().all(on).then_some((scale, offset))
}

/// A number without the error of its last digits.
fn tidy(value: f64) -> f64 {
    let round = (value * 1e9).round() / 1e9;
    if (round - value).abs() < 1e-12 * value.abs().max(1.0) {
        round
    } else {
        value
    }
}
