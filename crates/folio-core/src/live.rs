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

use ecow::{EcoString, EcoVec};
use folio_component::{Location, Value as Style, Value as PlainValue};
use folio_syntax::Span;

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
/// is `samples`, at the last step on which the region is visible.
pub fn sample_pages(db: &dyn Db, build: Build<'_>, slide: &Slide) -> Vec<SamplePage> {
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
    slide.flat_step()?;
    if slide.steps <= 1 && slide.controls.is_empty() {
        return Some(None);
    }
    for step in (1..=slide.steps)
        .rev()
        .filter(|step| !slide.is_black(*step))
    {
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
        value.contents().into_iter().find_map(|content| {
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
        for content in value.contents() {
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
        for content in value.contents() {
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

/// The samples a deck of a build shows on pages of their own (SPEC
/// §10.6), each once, in order: those of its slides' regions whose
/// `live-static` is `samples`.
pub fn shown_samples(db: &dyn Db, build: Build<'_>) -> Vec<u32> {
    let Some(sequenced) = crate::pipeline::sequence(db, build).as_ref() else {
        return Vec::new();
    };
    let Some(slides) = &sequenced.slides else {
        return Vec::new();
    };
    let mut out: Vec<u32> = slides
        .slides
        .iter()
        .flat_map(|slide| sample_pages(db, build, slide))
        .map(|page| page.sample)
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// The [`Build::sample`] of the build the overflow check measures a live
/// region's renderings in: the defaults, with every rendering the check
/// made laid out as a space that takes no room. No other build lays them
/// out, so the steps, passes and previews of a deck pay nothing for them.
pub const CHECKS: u32 = u32::MAX;

/// The height `reserve` gives a live region of a style (SPEC §10.6), where
/// it gives one.
fn reserved_height(
    style: &crate::style::ComputedStyle,
    props: &crate::style::Properties,
) -> Option<folio_component::Abs> {
    match style.value(props, crate::style::builtin(props, "reserve"))? {
        Style::Array(sizes) => match sizes.as_slice() {
            [_, Style::Length(height)] => Some(*height),
            _ => None,
        },
        _ => None,
    }
}

/// How much of a block's height its padding and borders take.
fn vertical_inset(
    style: &crate::style::ComputedStyle,
    props: &crate::style::Properties,
) -> folio_component::Abs {
    let none = folio_component::Abs::zero();
    let span = Span::detached();
    let inset = crate::layout::BlockBox::of(style, props, span, none, none).inset();
    inset.top + inset.bottom
}

/// The least height of the content of a live region of a style, with which
/// its box is as tall as its `reserve` says, or as its own `min-height`
/// where that is more; `None` where `reserve` gives no height.
pub(crate) fn reserved_content(
    style: &crate::style::ComputedStyle,
    props: &crate::style::Properties,
) -> Option<folio_component::Abs> {
    let height = reserved_height(style, props)? - vertical_inset(style, props);
    let own = match style.value(props, crate::style::builtin(props, "min-height")) {
        Some(Style::Length(own)) => *own,
        _ => folio_component::Abs::zero(),
    };
    Some(height.max(own))
}

/// The code of the overflow check's diagnostics.
pub const OVERFLOW: &str = "live-overflow";

/// Checks that every rendering of a live region the overflow check made
/// fits the height `reserve` gives the region (SPEC §10.6), from the
/// heights layout measures them at in the build of [`CHECKS`] of `build`:
/// an error at the region with the values of its tallest rendering,
/// unless its `overflow` is `clip` or `shrink`, which accept it; and a
/// warning where the check covered only some combinations of its values.
pub fn check_overflow(db: &dyn Db, build: Build<'_>) {
    use crate::diag::{self, Diagnostic};
    use ecow::eco_format;
    let layout = build.base(db);
    let project = layout.project(db);
    // A document without live regions has nothing to check (#967).
    if let Some(uses) = crate::model::uses(
        db,
        project,
        layout.variant(db).clone(),
        layout.version(db).clone(),
    ) && !uses.builtin("live")
    {
        return;
    }
    let Some(doc) = document(
        db,
        project,
        layout.variant(db).clone(),
        layout.version(db).clone(),
    )
    .as_ref() else {
        return;
    };
    let mut regions: Vec<Region<'_>> = Vec::new();
    find_regions(&doc.root, &mut regions);
    if regions.is_empty() {
        return;
    }
    // Laid out at the page numbers the build of the defaults settles on,
    // which the renderings, taking no room, do not change.
    let settled = crate::pipeline::settle(db, layout).clone();
    let checks = layout.with_sample(db, CHECKS).pass_of(db, settled);
    let Some(pages) = crate::layout::pages(db, checks).as_ref() else {
        return;
    };
    let heights: HashMap<Location, folio_component::Abs> = pages
        .spaces
        .iter()
        .filter(|s| s.kind == crate::variants::select::SpaceKind::Measure)
        .map(|s| (s.location, s.height))
        .collect();
    let Some(styled) = crate::style::styles(db, layout.base(db)).as_ref() else {
        return;
    };
    let props = &styled.properties;
    let wanted: HashSet<Location> = regions.iter().map(|r| r.element.location).collect();
    let mut nodes = HashMap::new();
    styled_at(&styled.root, &wanted, &mut nodes);
    for region in regions {
        let element = region.element;
        let Some(node) = nodes.get(&element.location) else {
            continue;
        };
        // A region the variant does not show has nothing measured.
        if !region.checks.iter().any(|(l, _)| heights.contains_key(l)) {
            continue;
        }
        if element.field(crate::eval::PARTIAL).is_some() {
            diag::report(
                db,
                Diagnostic::warning(
                    element.span,
                    eco_format!(
                        "the overflow check of this live region is partial: its combinations \
                         of values are more than {}, so each value was checked with the other \
                         inputs at their extremes and defaults",
                        crate::eval::MAX_CHECKS
                    ),
                )
                .with_code(OVERFLOW),
            );
        }
        let Some(reserved) = reserved_height(&node.style, props) else {
            continue;
        };
        // Its padding and borders are part of its box.
        let inset = vertical_inset(&node.style, props);
        let accepted = matches!(
            node.style.value(props, crate::style::builtin(props, "overflow")),
            Some(Style::Keyword(k)) if matches!(k.as_str(), "clip" | "shrink")
        );
        if accepted {
            continue;
        }
        // The tallest rendering, the first of them on a tie.
        let tallest = region
            .checks
            .iter()
            .filter_map(|(location, values)| heights.get(location).map(|h| (*h, values)))
            .fold(
                None,
                |best: Option<(folio_component::Abs, &&crate::eval::Dict)>, next| match best {
                    Some(best) if best.0 >= next.0 => Some(best),
                    _ => Some(next),
                },
            );
        let Some((height, values)) = tallest else {
            continue;
        };
        let height = height + inset;
        if height <= reserved + folio_component::Abs::pt(0.01) {
            continue;
        }
        let with: Vec<String> = values
            .iter()
            .map(|(name, value)| format!("`{name}` = {}", crate::eval::ops::short_repr(value)))
            .collect();
        let at = if with.is_empty() {
            String::new()
        } else {
            format!("with {}, ", with.join(", "))
        };
        diag::report(
            db,
            Diagnostic::error(
                element.span,
                eco_format!(
                    "this live region does not fit its reserved box: {at}it is {} tall, but \
                     `reserve` gives it {}",
                    centimetres(height),
                    centimetres(reserved),
                ),
            )
            .with_hint(
                "raise `reserve`, narrow the inputs' ranges, or accept it with `overflow: \
                 clip` or `shrink`",
            )
            .with_code(OVERFLOW),
        );
    }
}

/// A live region and the renderings its overflow check measures, each
/// with the values it was made at.
struct Region<'e> {
    element: &'e Element,
    checks: Vec<(Location, &'e crate::eval::Dict)>,
}

fn find_regions<'e>(element: &'e Element, out: &mut Vec<Region<'e>>) {
    for (_, value) in element.fields.iter() {
        for content in value.contents() {
            for node in content.nodes() {
                let Node::Element(child) = node else {
                    continue;
                };
                if child.name.namespace.is_none() && child.name.name.as_str() == "live" {
                    let mut checks = Vec::new();
                    checks_in(child, &mut checks);
                    out.push(Region {
                        element: child,
                        checks,
                    });
                } else {
                    find_regions(child, out);
                }
            }
        }
    }
}

fn checks_in<'e>(element: &'e Element, out: &mut Vec<(Location, &'e crate::eval::Dict)>) {
    for (_, value) in element.fields.iter() {
        for content in value.contents() {
            for node in content.nodes() {
                let Node::Element(child) = node else {
                    continue;
                };
                if let Some(Value::Dict(values)) = child.field(crate::eval::CHECK)
                    && crate::eval::is_check(child)
                {
                    out.push((child.location, values));
                } else {
                    checks_in(child, out);
                }
            }
        }
    }
}

/// A length in centimetres, to a tenth: `7.5cm`.
fn centimetres(length: folio_component::Abs) -> String {
    let tenths = libm::round(length.to_pt() / 72.0 * 2.54 * 10.0) / 10.0;
    format!("{tenths}cm")
}

/// Whether the deck's resolution that the live runtime's world scoped to a
/// slide keeps ([`RegionScope`]) resolves all that the build's own content
/// holds: a region at new values may make instances the deck at the
/// defaults did not have, such as more list items or a reference, which the
/// whole deck then renders. `true` outside such a world.
#[salsa::tracked]
pub fn resolves_alone(db: &dyn Db, build: Build<'_>) -> bool {
    let build = build.base(db);
    let Some(scope) = build.project(db).live_scope(db) else {
        return true;
    };
    let Some(sequenced) = crate::pipeline::sequence(db, build).as_ref() else {
        return true;
    };
    let own = crate::resolve::resolve_tree(db, build, &sequenced.styled);
    scope.resolution.covers(&own)
}

/// Whether the project is the live runtime's world scoped to a slide
/// ([`RegionScope`]): what evaluation and the stages that only ask this
/// read, so that moving the scope from one slide to another evaluates
/// nothing again.
#[salsa::tracked]
pub fn scoped(db: &dyn Db, project: crate::db::Project) -> bool {
    project.live_scope(db).is_some()
}

/// What the live runtime's world freezes around the live regions of one
/// slide while it renders them at new values ([`crate::db::Project::live_scope`];
/// SPEC §10.6, "Update path"): the slide, whose top-level block the
/// document keeps alone, after the headings of the sections around it,
/// with its regions rendered at the runtime's values, and the resolution
/// of the deck as the build of the defaults made it, which Resolve gives
/// in place of its own. So the region's sub-pipeline
/// runs Style, Select, Sequence, Step styling and Layout over that slide
/// alone, with the counters, references and page numbers of the whole
/// deck, and costs the same whatever the deck's length.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct RegionScope {
    /// The `#slide` element (or the element a component declares a slide)
    /// whose regions render.
    pub slide: Location,
    /// That element in its source.
    pub span: Span,
    /// How many slides of the deck written at `span`, as a loop's, come
    /// before it.
    pub occurrence: usize,
    /// The resolution of the deck's build at the defaults.
    pub resolution: std::sync::Arc<crate::resolve::Resolution>,
}

impl RegionScope {
    /// The scope of the slide whose `#slide` element is at `slide`, written
    /// at `span` after `occurrence` slides of the deck written there, with
    /// the deck's `resolution`.
    pub fn new(
        slide: Location,
        span: Span,
        occurrence: usize,
        resolution: std::sync::Arc<crate::resolve::Resolution>,
    ) -> Self {
        Self {
            slide,
            span,
            occurrence,
            resolution,
        }
    }
}

/// The values the live runtime renders live regions at, in its own world
/// ([`crate::db::Project::live`]; SPEC §10.6, "Update path"): for each
/// region, by the span of its `#live` call, the values of the parameters
/// it does not read at their defaults, and the seed of its randomness. A
/// region that a loop or a function makes more than once renders each at
/// the same values; the runtime renders one region at a time and reads
/// only that one's box.
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub struct RuntimeValues {
    regions: Vec<(Span, RegionValues, u64)>,
}

/// The values of a region's parameters, by name.
type RegionValues = EcoVec<(EcoString, PlainValue)>;

impl RuntimeValues {
    /// No region at other values than its defaults.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the values a region renders at, by parameter, in place of
    /// those set before, and the seed of its randomness (SPEC §10.6),
    /// which the random functions of the scripting language are to read;
    /// a parameter left out takes its default.
    pub fn set(
        &mut self,
        region: Span,
        values: impl IntoIterator<Item = (EcoString, PlainValue)>,
        seed: u64,
    ) {
        let values: EcoVec<_> = values.into_iter().collect();
        match self.regions.iter_mut().find(|(span, ..)| *span == region) {
            Some(entry) => *entry = (region, values, seed),
            None => self.regions.push((region, values, seed)),
        }
    }

    /// The values a region renders at, by parameter.
    pub fn values(&self, region: Span) -> &[(EcoString, PlainValue)] {
        self.regions
            .iter()
            .find(|(span, ..)| *span == region)
            .map_or(&[], |(_, values, _)| values.as_slice())
    }

    /// The seed of a region's randomness; `None` for one the runtime has
    /// set nothing for.
    pub fn seed(&self, region: Span) -> Option<u64> {
        self.regions
            .iter()
            .find(|(span, ..)| *span == region)
            .map(|(.., seed)| *seed)
    }
}

/// Where a parameter of a live region reads its value at runtime.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum ParamSource {
    /// The input of that name in the innermost scope around the region
    /// that has one: the input element's instance.
    Input(Location),
    /// A value of another dynamic element that `bind:` names: the
    /// element's label and the value's name.
    Bound {
        /// The label of the element that publishes it.
        label: EcoString,
        /// Its name among that element's published values.
        value: EcoString,
    },
}

/// A parameter of a live region's function.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct RegionParam {
    /// Its name.
    pub name: EcoString,
    /// Where it reads its value; `None` for a name that is neither, which
    /// evaluation reports.
    pub source: Option<ParamSource>,
}

/// A live region that a build's variant shows on one of its slides, as
/// the live runtime renders it again when what it reads changes (SPEC
/// §10.6).
///
/// It is `#[non_exhaustive]`: [`runtime_regions`] makes it.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct RegionSite {
    /// The slide it stands on, counted from 0.
    pub slide: usize,
    /// Where its `#live` call is, by which [`RuntimeValues`] names it.
    pub span: Span,
    /// Which instance of the document tree it is.
    pub location: Location,
    /// Its label, from which its seed derives where it sets none.
    pub label: Option<EcoString>,
    /// Its `seed:`, an integer or a string.
    pub seed: Option<PlainValue>,
    /// The parameters of its function, in order.
    pub params: Vec<RegionParam>,
    /// The height `reserve` gives it, where it gives one.
    pub reserved: Option<folio_component::Abs>,
    /// Whether its `overflow` accepts a rendering taller than its box:
    /// `clip` or `shrink`.
    pub accepts_overflow: bool,
    /// Whether its `live-static` is `grid`: it shows its small multiples,
    /// which read no input, in its place.
    pub multiples: bool,
}

/// The live regions that a build's variant shows on its slides, in
/// document order, each with where its parameters read their values: the
/// input of that name in the innermost scope around it that has one (its
/// `#inputs`, then its `#slide`), else its `bind:` entry of that name, as
/// evaluation resolves them (SPEC §10.6). Empty for a build without
/// slides or live regions.
pub fn runtime_regions(db: &dyn Db, build: Build<'_>) -> Vec<RegionSite> {
    let project = build.project(db);
    if let Some(uses) = crate::model::uses(
        db,
        project,
        build.variant(db).clone(),
        build.version(db).clone(),
    ) && !uses.builtin("live")
    {
        return Vec::new();
    }
    let Some(host) = crate::db::component_host(db, project).as_ref() else {
        return Vec::new();
    };
    let Some(slides) = crate::pipeline::sequence(db, build)
        .as_ref()
        .and_then(|s| s.slides.clone())
    else {
        return Vec::new();
    };
    let Some(doc) = document(
        db,
        project,
        build.variant(db).clone(),
        build.version(db).clone(),
    )
    .as_ref() else {
        return Vec::new();
    };
    let Some(selected) = crate::pipeline::selected_root(db, build) else {
        return Vec::new();
    };
    let starts: HashMap<Location, usize> = slides
        .slides
        .iter()
        .enumerate()
        .map(|(i, slide)| (slide.start, i))
        .collect();
    let mut walk = RegionWalk {
        host,
        starts: &starts,
        scopes: Vec::new(),
        out: Vec::new(),
    };
    walk.element(&doc.root, None);
    if walk.out.is_empty() {
        return Vec::new();
    }
    // What the variant shows, styled.
    let mut shown = HashSet::new();
    shown_locations(selected, &mut shown);
    let styled = crate::style::styles(db, build.base(db)).as_ref();
    let wanted: HashSet<Location> = walk.out.iter().map(|r| r.location).collect();
    let mut nodes = HashMap::new();
    if let Some(styled) = styled {
        styled_at(&styled.root, &wanted, &mut nodes);
    }
    let mut out = walk.out;
    out.retain(|r| shown.contains(&r.location));
    if let Some(styled) = styled {
        let props = &styled.properties;
        for region in &mut out {
            let Some(node) = nodes.get(&region.location) else {
                continue;
            };
            region.reserved = reserved_height(&node.style, props);
            region.accepts_overflow = matches!(
                node.style.value(props, crate::style::builtin(props, "overflow")),
                Some(Style::Keyword(k)) if matches!(k.as_str(), "clip" | "shrink")
            );
            region.multiples = matches!(
                node.style.value(props, crate::style::builtin(props, "live-static")),
                Some(Style::Keyword(k)) if k.as_str() == "grid"
            );
        }
    }
    out
}

/// The locations of the elements in a tree.
fn shown_locations(element: &Element, out: &mut HashSet<Location>) {
    out.insert(element.location);
    for (_, value) in element.fields.iter() {
        for content in value.contents() {
            for node in content.nodes() {
                if let Node::Element(child) = node {
                    shown_locations(child, out);
                }
            }
        }
    }
}

/// A walk of the document tree for the live regions on its slides, with
/// the input scopes around each.
struct RegionWalk<'a> {
    host: &'a crate::component::ComponentHost,
    starts: &'a HashMap<Location, usize>,
    /// The scopes around the element walked, the innermost last: each
    /// one's inputs by name.
    scopes: Vec<Vec<(EcoString, Location)>>,
    out: Vec<RegionSite>,
}

impl RegionWalk<'_> {
    fn element(&mut self, element: &Element, slide: Option<usize>) {
        let own = self.starts.get(&element.location).copied();
        let slide = own.or(slide);
        let opens = own.is_some()
            || (slide.is_some() && crate::runtime::is_scope(self.host, element).is_some());
        if opens {
            let mut inputs = Vec::new();
            self.inputs(element, &mut inputs, true);
            self.scopes.push(inputs);
        }
        if let (Some(slide), Some(params)) = (slide, crate::eval::region_params(element)) {
            self.region(element, slide, params);
        } else {
            for (_, value) in element.fields.iter() {
                for content in value.contents() {
                    for node in content.nodes() {
                        if let Node::Element(child) = node {
                            self.element(child, slide);
                        }
                    }
                }
            }
        }
        if opens {
            self.scopes.pop();
        }
    }

    /// The inputs in an element, but in the scopes inside it.
    fn inputs(&self, element: &Element, out: &mut Vec<(EcoString, Location)>, top: bool) {
        if !top {
            if let Some(name) = self.input_name(element) {
                out.push((name, element.location));
                return;
            }
            if crate::runtime::is_scope(self.host, element).is_some() {
                return;
            }
        }
        for (_, value) in element.fields.iter() {
            for content in value.contents() {
                for node in content.nodes() {
                    if let Node::Element(child) = node {
                        self.inputs(child, out, false);
                    }
                }
            }
        }
    }

    /// The name of an input of a component; `None` for another element.
    fn input_name(&self, element: &Element) -> Option<EcoString> {
        let namespace = element.name.namespace.as_ref()?;
        let decl = self
            .host
            .components()
            .find(|c| &c.manifest.namespace() == namespace)?
            .runtime_decl(element.name.name.as_str())?;
        if !decl.input {
            return None;
        }
        match element.field("name") {
            Some(Value::Str(name)) => Some(name.clone()),
            _ => None,
        }
    }

    fn region(&mut self, element: &Element, slide: usize, params: Vec<EcoString>) {
        let bind = match element.field("bind") {
            Some(Value::Dict(dict)) => Some(dict),
            _ => None,
        };
        let params = params
            .into_iter()
            .map(|name| {
                let input = self.scopes.iter().rev().find_map(|scope| {
                    scope
                        .iter()
                        .find(|(n, _)| *n == name)
                        .map(|(_, location)| ParamSource::Input(*location))
                });
                let bound = || match bind?.get(&name)? {
                    Value::Dict(reference) => match (
                        reference.get(crate::eval::PUBLISHED),
                        reference.get("value"),
                    ) {
                        (Some(Value::Label(label)), Some(Value::Str(value))) => {
                            Some(ParamSource::Bound {
                                label: label.clone(),
                                value: value.clone(),
                            })
                        }
                        _ => None,
                    },
                    _ => None,
                };
                RegionParam {
                    source: input.or_else(bound),
                    name,
                }
            })
            .collect();
        let seed = match element.field("seed") {
            Some(Value::Int(n)) => Some(PlainValue::Int(*n)),
            Some(Value::Str(s)) => Some(PlainValue::Str(s.clone())),
            _ => None,
        };
        self.out.push(RegionSite {
            slide,
            span: element.span,
            location: element.location,
            label: element.label.clone(),
            seed,
            params,
            reserved: None,
            accepts_overflow: false,
            multiples: false,
        });
    }
}
