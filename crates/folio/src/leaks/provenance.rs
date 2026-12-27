//! The provenance of what a page draws: whether it came from content the
//! variant does not show, and what text it shows.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;

use ecow::EcoString;
use folio_component::{FragmentItem, Location, SourceRef};
use folio_core::eval::{Element, Value};
use folio_core::span_map::span;
use folio_pdf::{Document, Provenance, Tag};
use folio_syntax::Span;

use super::found::Found;
use super::hidden::Hidden;
use super::search::{GAP, fold};

/// Whether an element is a rendering that a live region's overflow check
/// measures, which no build draws (SPEC §10.6).
pub(super) fn is_check(element: &Element) -> bool {
    element.name.namespace.is_none()
        && element.name.name.as_str() == "live-rendering"
        && element.field("check").is_some()
}

/// Whether an element is the rendering of a live region's small
/// multiples (`live-static: grid`, SPEC §10.6).
pub(super) fn is_grid(element: &Element) -> bool {
    element.name.namespace.is_none()
        && element.name.name.as_str() == "live-rendering"
        && matches!(element.field("grid"), Some(Value::Bool(true)))
}

/// Checks the provenance of everything the PDF writer is given.
pub(super) fn provenance(hidden: &Hidden, document: &Document<'_>, found: &mut Found<'_>) {
    let instance = |location: Location| -> Option<Span> {
        (location != Location::DETACHED && hidden.locations.contains(&location))
            .then(|| span(location.source))
    };
    let node = |source: SourceRef| -> Option<Span> {
        (!source.is_detached() && hidden.sources.contains(&source)).then(|| span(source))
    };
    // What is drawn from the fields of an instance that a space or a
    // placeholder emptied (#564): the glyphs in its box, or of its
    // instance, that come from a node the variant does not show, as a
    // formula's do (a placeholder's text stands for the element, and a
    // marker set in its box for the item it numbers, both shown), its
    // images and its alternate description.
    let emptied = |location: Location| -> Option<Span> {
        (location != Location::DETACHED && hidden.emptied.contains(&location))
            .then(|| span(location.source))
    };
    let shown = |source: SourceRef| hidden.shown_sources.contains(&source);
    let follow = RefCell::new(Follow::default());
    let shows = |glyph: &folio_component::Glyph, text: &str| {
        shows(hidden, &mut follow.borrow_mut(), glyph, text)
    };
    let check = Check {
        shown: &shown,
        shows: &shows,
        instance: &instance,
        node: &node,
        emptied: &emptied,
    };
    for page in &document.pages {
        fragment(page, &check, None, false, found);
        // Pages are apart: no run of shown text crosses from one to the
        // next.
        found.drawn.push(GAP);
    }
    tag(document.structure, &check, found);
    for destination in &document.navigation.destinations {
        if let Some(at) = instance(destination.location) {
            found.provenance(at, "a named destination");
        } else if hidden.replaced.contains(&destination.location)
            || hidden.replaced_labels.contains(&destination.name)
        {
            found.provenance(
                span(destination.location.source),
                "the name of a named destination",
            );
        }
    }
    for link in &document.navigation.links {
        if let Some(at) = node(link.source) {
            found.provenance(at, "a link");
        } else if link
            .target
            .as_ref()
            .and_then(folio_pdf::LinkTarget::destination)
            .is_some_and(|name| hidden.replaced_labels.contains(name))
        {
            found.provenance(span(link.source), "the destination of a link");
        }
    }
    for Provenance { source, location } in &document.info.provenance {
        if let Some(at) = instance(*location).or_else(|| node(*source)) {
            found.provenance(at, "the document's metadata");
        }
    }
}

/// What [`provenance`] asks of each item: whether an instance, a source
/// node or an emptied instance is hidden, and where to report it.
pub(super) struct Check<'a> {
    pub(super) shown: &'a dyn Fn(SourceRef) -> bool,
    /// The text a glyph draws that the variant shows ([`shows`]).
    pub(super) shows: &'a dyn Fn(&folio_component::Glyph, &str) -> Option<EcoString>,
    pub(super) instance: &'a dyn Fn(Location) -> Option<Span>,
    pub(super) node: &'a dyn Fn(SourceRef) -> Option<Span>,
    pub(super) emptied: &'a dyn Fn(Location) -> Option<Span>,
}

/// Checks a fragment and what it holds; `inside` is the emptied instance
/// whose box holds it, if any, and `in_hidden` whether a hidden box holds
/// it.
pub(super) fn fragment(
    fragment: &folio_component::Fragment,
    check: &Check<'_>,
    inside: Option<Location>,
    in_hidden: bool,
    found: &mut Found<'_>,
) {
    let Check {
        shown,
        shows,
        instance,
        node,
        emptied,
    } = check;
    // A hidden box's text is not shown, whatever its glyphs name.
    let mut in_hidden = in_hidden;
    if let Some(at) = instance(fragment.location()) {
        found.provenance(at, "a box on a page");
        in_hidden = true;
    }
    let inside = emptied(fragment.location())
        .map(|_| fragment.location())
        .or(inside);
    // The baseline of the last run: the runs of one line, split by style
    // or font, join without a space, as a word may run across them.
    let mut baseline = None;
    for (at, item) in &fragment.items {
        match item {
            FragmentItem::Group(inner) => {
                self::fragment(inner, check, inside, in_hidden, found);
                // What follows a box starts a word of its own.
                baseline = None;
            }
            FragmentItem::Text(run) => {
                if baseline != Some(at.y) {
                    found.drawn.push(' ');
                }
                baseline = Some(at.y);
                let mut clusters: HashSet<&Range<u32>> = HashSet::new();
                for (i, glyph) in run.glyphs.iter().enumerate() {
                    // The glyphs of one cluster share its text, which counts
                    // once, as the PDF's text does, in whatever order they
                    // stand.
                    let repeated = !clusters.insert(&glyph.range);
                    let text = if repeated {
                        ""
                    } else {
                        run.text
                            .get(glyph.range.start as usize..glyph.range.end as usize)
                            .unwrap_or_default()
                    };
                    let at = instance(run.instance(i))
                        .or_else(|| node(glyph.source.0))
                        .or_else(|| {
                            let of = emptied(run.instance(i))
                                .map(|_| run.instance(i))
                                .or(inside)?;
                            let source = glyph.source.0;
                            (!source.is_detached() && !shown(source)).then(|| span(of.source))
                        });
                    let shown = match at {
                        Some(at) => {
                            found.provenance(at, "the text of a page");
                            None
                        }
                        None if !in_hidden
                            && inside.is_none()
                            && emptied(run.instance(i)).is_none() =>
                        {
                            shows(glyph, text)
                        }
                        None => None,
                    };
                    match shown {
                        Some(text) => found.drawn.push_str(&text),
                        // What is not shown splits the shown text around it.
                        None => found.drawn.push(GAP),
                    }
                }
            }
            FragmentItem::Shape { source, .. } => {
                // A formula's rules, as its glyphs.
                let at = node(*source).or_else(|| {
                    let of = inside?;
                    (!source.is_detached() && !shown(*source)).then(|| span(of.source))
                });
                if let Some(at) = at {
                    found.provenance(at, "a shape on a page");
                }
            }
            FragmentItem::Object(object) => {
                if let Some(at) = instance(object.location) {
                    found.provenance(at, "an object on a page");
                }
            }
            FragmentItem::Image(image) => {
                if let Some(at) = instance(image.location).or_else(|| emptied(image.location)) {
                    found.provenance(at, "an image");
                }
            }
            // A kind of item added to the interface later must be checked
            // here before any stage makes it: the check never passes what
            // it cannot see.
            _ => unreachable!("the leak check does not know this kind of item"),
        }
    }
}

pub(super) fn tag(tag: &Tag, check: &Check<'_>, found: &mut Found<'_>) {
    let location = Location {
        source: tag.source,
        instance: tag.instance,
    };
    let described = matches!(tag.role, folio_pdf::Role::Figure | folio_pdf::Role::Formula)
        && tag.text.is_some();
    if let Some(at) = (check.instance)(location) {
        let what = match tag.role {
            folio_pdf::Role::Heading => "a bookmark and a structure element",
            _ if described => "an alternate description",
            _ => "a structure element",
        };
        found.provenance(at, what);
    } else if described && let Some(at) = (check.emptied)(location) {
        found.provenance(at, "an alternate description");
    }
    for child in &tag.children {
        self::tag(child, check, found);
    }
}

/// The parts of the texts of a shown text node with several texts (a
/// loop's) that the bytes a glyph names hold, compared as [`fold`] gives
/// them, by node and bytes: worked out once for each, as the glyphs of the
/// loop's instances name the same.
pub(super) type Parts = HashMap<(SourceRef, Range<u32>), HashMap<String, Vec<usize>>>;

/// What [`shows`] follows from glyph to glyph: the parts of the nodes'
/// texts it has worked out, and the texts of the node the last glyph came
/// from that its glyphs so far match, so that an instance's glyphs follow
/// one text, and letters of different texts at the same places do not
/// make a text the variant never shows.
#[derive(Default)]
pub(super) struct Follow {
    parts: Parts,
    current: Option<(SourceRef, Vec<usize>)>,
}

/// The text a glyph draws that the variant shows, which the text search
/// counts as shown (SPEC §6.4), given that provenance traced it to nothing
/// hidden:
///
/// - for a glyph from a text node the variant shows, its text where it is
///   the bytes it names of one of that node's texts, or for a glyph that
///   runs across two nodes, the part of the first;
/// - for a glyph from another node the variant shows, such as the element
///   of a reference, a list item's marker or a template's words, its text,
///   which the variant generates;
/// - for any other glyph, none, unless it draws no letter or digit: a
///   space stands as a space, and a mark as nothing.
pub(super) fn shows(
    hidden: &Hidden,
    follow: &mut Follow,
    glyph: &folio_component::Glyph,
    text: &str,
) -> Option<EcoString> {
    // A space or a mark holds no letter or digit of anything hidden: a
    // space parts words, and a mark, as in `1(a)` or `Newton's`, does not.
    if !text.chars().any(char::is_alphanumeric) {
        let space = !text.is_empty() && text.chars().all(char::is_whitespace);
        return Some(if space { " " } else { "" }.into());
    }
    let (source, range) = &glyph.source;
    let current = follow.current.take();
    if source.is_detached() || hidden.common.contains(source) {
        return None;
    }
    let Some(texts) = hidden.shown_texts.get(source) else {
        return hidden.shown_sources.contains(source).then(|| text.into());
    };
    fn bytes<'a>(t: &'a str, range: &Range<u32>) -> Option<&'a str> {
        t.get(range.start as usize..range.end as usize)
    }
    // The part of a text that the glyph names, as [`fold`] gives it; a
    // range past the node's text stands for the whole node.
    let part = |t: &EcoString| fold(bytes(t, range).unwrap_or(t));
    // Most nodes have one text: compared directly, with nothing kept, and
    // first as bytes.
    if let [t] = texts.as_slice() {
        if bytes(t, range) == Some(text) {
            return Some(text.into());
        }
        let part = part(t);
        let drawn = fold(text);
        return if drawn == part {
            Some(text.into())
        } else {
            // A glyph that runs across two nodes, as a ligature, names the
            // part of the first; the rest is the next node's, which may be
            // hidden.
            (!part.is_empty() && drawn.starts_with(&part)).then(|| part.into())
        };
    }
    // A node with several texts, as a loop's: the texts whose part the
    // glyph draws, among those the instance's glyphs so far match. A glyph
    // that names the node's first bytes starts an instance.
    let parts = follow
        .parts
        .entry((*source, range.clone()))
        .or_insert_with(|| {
            let mut parts: HashMap<String, Vec<usize>> = HashMap::new();
            for (i, t) in texts.iter().enumerate() {
                parts.entry(part(t)).or_default().push(i);
            }
            parts
        });
    let drawn = fold(text);
    let (shown, matching): (EcoString, Vec<usize>) = match parts.get(&drawn) {
        Some(matching) => (text.into(), matching.clone()),
        None => {
            // A ligature into the next node: its longest part here.
            let mut first: Vec<(&String, &Vec<usize>)> = parts
                .iter()
                .filter(|(p, _)| !p.is_empty() && drawn.starts_with(p.as_str()))
                .collect();
            first.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then(a.0.cmp(b.0)));
            let (p, matching) = first.first()?;
            (p.as_str().into(), (*matching).clone())
        }
    };
    let matching: Vec<usize> = match current {
        Some((of, before)) if of == *source && range.start > 0 => matching
            .into_iter()
            .filter(|i| before.contains(i))
            .collect(),
        _ => matching,
    };
    if matching.is_empty() {
        return None;
    }
    follow.current = Some((*source, matching));
    Some(shown)
}
