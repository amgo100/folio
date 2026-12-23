//! The outline of a build for an editor's navigator (SPEC §12.4, #1568):
//! the document's sections, its slides and the elements a component
//! declares slides, such as the exam's questions, with the numbered
//! elements of that component inside them (a question's parts), as a
//! tree in document order. Each entry names its element among the laid-out
//! pages' [`Handles`], so that an editor goes to it, follows the caret
//! through it and drags it as it drags the block on the page
//! ([`crate::drag::drop_place`]).

use std::collections::HashMap;

use folio_component::{ElementKind, Location, Name, Target};
use folio_core::eval::{Element, Node, Value};
use folio_core::model::Document;
use serde::Serialize;

use crate::handles::Handles;
use crate::{Failed, World, stage};

/// What an outline entry stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum EntryKind {
    /// A section a heading starts.
    Section,
    /// A `#slide`.
    Slide,
    /// An element a component declares a slide, or a numbered element of
    /// that component inside one: a question, a part.
    Item,
}

/// An entry of the outline.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OutlineEntry {
    /// What it stands for.
    pub kind: EntryKind,
    /// The element, by its index among the pages' elements
    /// ([`Handles`]), which a drag and a drop name.
    pub element: usize,
    /// The element's name: `section`, `slide`, `exam.question`.
    pub name: String,
    /// Its depth in the outline, from 0.
    pub depth: usize,
    /// Its number as the build shows it, where it has one: `2.1`, `3`,
    /// `(b)`.
    pub number: Option<String>,
    /// Its title: a section's heading, a slide's first heading, or the
    /// first paragraph of an item, as it reads, cut to 80 characters.
    pub title: String,
    /// The element that holds it among the pages' elements, which a drop
    /// after the last of its children names.
    pub parent: Option<usize>,
    /// The element that follows it among its parent's children on the
    /// pages, which a drop just after it names; `None` where it is the
    /// last, and a drop after it names the parent. It need not be an
    /// entry: a paragraph after a question's last part is not one.
    pub next: Option<usize>,
    /// Where its first box is drawn; `None` where the pages draw no box
    /// of it.
    pub at: Option<At>,
}

/// Where an entry starts on the pages.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct At {
    /// The page, from 0.
    pub page: usize,
    /// The left of its first box, in points.
    pub x: f64,
    /// The top of its first box, in points.
    pub y: f64,
}

/// How many characters of a title an entry keeps.
const TITLE: usize = 80;

/// The outline of a build whose elements and pages `handles` holds, made
/// from `document`, the tree it was laid out from, of `version` where the
/// build is one of shuffled versions. Numbers come from the build's
/// resolution.
pub fn outline(
    world: &World,
    target: Target,
    variant: Option<&Name>,
    version: Option<&Name>,
    document: &Document,
    handles: &Handles,
) -> Result<Vec<OutlineEntry>, Failed> {
    let numbers: HashMap<Location, String> = stage(world, || {
        let db = world.db();
        let build = folio_core::db::Build::versioned(
            db,
            world.project(),
            target,
            variant.cloned(),
            version.cloned(),
        );
        folio_core::pipeline::resolution(db, build)
            .as_ref()
            .map(|resolution| {
                resolution
                    .numbers
                    .iter()
                    .filter(|n| n.target.line.is_none())
                    .filter_map(|n| Some((n.target.location, n.number.as_ref()?.to_string())))
                    .collect()
            })
            .unwrap_or_default()
    })?;
    stage(world, || {
        let db = world.db();
        let build = folio_core::db::Build::versioned(
            db,
            world.project(),
            target,
            variant.cloned(),
            version.cloned(),
        );
        // What the build shows: the locations of the tree after Select.
        let mut shown = HashMap::new();
        if let Some(root) = folio_core::pipeline::selected_root(db, build) {
            collect_locations(root, &mut shown);
        }
        let mut walk = Walk {
            handles,
            shown: &shown,
            numbers: &numbers,
            reading: &|at, content| folio_core::model::reading(db, build, at, content).to_string(),
            starts_slide: &|element| {
                folio_core::pipeline::slides::starts_slide(db, world.project(), &element.name)
            },
            out: Vec::new(),
        };
        walk.visit(&document.root, 0, Context::Body);
        walk.out
    })
}

/// Where the walk stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Context<'a> {
    /// In the body, outside slides.
    Body,
    /// In a slide, where sections are not listed.
    Slide,
    /// In an item of a component's namespace, whose numbered elements are
    /// listed.
    Item(&'a str),
}

struct Walk<'a> {
    handles: &'a Handles,
    /// The elements of the tree after Select, by location.
    shown: &'a HashMap<Location, &'a Element>,
    numbers: &'a HashMap<Location, String>,
    reading: &'a dyn Fn(&folio_core::style::TextPlace<'_>, &folio_core::eval::Content) -> String,
    starts_slide: &'a dyn Fn(&Element) -> bool,
    out: Vec<OutlineEntry>,
}

impl<'a> Walk<'a> {
    fn visit(&mut self, element: &'a Element, depth: usize, context: Context<'a>) {
        // What the build leaves out is not listed, nor anything in it.
        if !self.shown.contains_key(&element.location) {
            return;
        }
        let name = element.name.to_string();
        let namespace = element.name.namespace.as_ref().map(|n| n.as_str());
        let entry = if element.kind == ElementKind::Slide {
            Some((EntryKind::Slide, Context::Slide))
        } else if name == "section" && context == Context::Body && heading(element).is_some() {
            Some((EntryKind::Section, Context::Body))
        } else if (self.starts_slide)(element) {
            namespace.map(|ns| (EntryKind::Item, Context::Item(ns)))
        } else if let Context::Item(ns) = context
            && namespace == Some(ns)
            && self.numbers.contains_key(&element.location)
        {
            Some((EntryKind::Item, context))
        } else {
            None
        };
        let (depth, context) = match entry {
            Some((kind, inner)) => {
                if let Some(index) = self.handles.of_location(element.location) {
                    // Titles come only from what the build shows: the
                    // tree is the evaluated one, before Select leaves out
                    // what a variant does not show.
                    let visible = self.shown;
                    let shown = |e: &Element| visible.contains_key(&e.location);
                    let named = |name: &'static str| {
                        move |e: &Element| e.name.to_string() == name && shown(e)
                    };
                    let titled = match kind {
                        EntryKind::Section => heading(element).filter(|h| shown(h)),
                        EntryKind::Slide => first(element, &named("heading"))
                            .or_else(|| first(element, &named("paragraph"))),
                        EntryKind::Item => first(element, &named("paragraph")),
                    };
                    let number = match kind {
                        EntryKind::Section => heading(element)
                            .and_then(|h| self.numbers.get(&h.location))
                            .or_else(|| self.numbers.get(&element.location)),
                        _ => self.numbers.get(&element.location),
                    };
                    self.out.push(OutlineEntry {
                        kind,
                        element: index,
                        name,
                        depth,
                        number: number.cloned(),
                        // Read as Select left it, without what it leaves out inline.
                        title: titled
                            .and_then(|e| self.shown.get(&e.location))
                            .map(|e| self.title(e))
                            .unwrap_or_default(),
                        parent: self.handles.parent(index),
                        next: self.handles.parent(index).and_then(|parent| {
                            let siblings = self.handles.children(parent);
                            let at = siblings.iter().position(|&s| s == index)?;
                            siblings.get(at + 1).copied()
                        }),
                        at: first_box(self.handles, index),
                    });
                    (depth + 1, inner)
                } else {
                    (depth, context)
                }
            }
            None => (depth, context),
        };
        for child in children(element) {
            self.visit(child, depth, context);
        }
    }

    /// An element's text as it reads, white space collapsed, cut short.
    fn title(&self, element: &Element) -> String {
        let text: Vec<String> = element
            .fields
            .iter()
            .filter_map(|(name, value)| match value {
                Value::Content(content) => {
                    let at = folio_core::style::TextPlace::new(element.location, name);
                    Some((self.reading)(&at, content))
                }
                _ => None,
            })
            .collect();
        let text = text
            .join(" ")
            .replace('\u{FFFC}', "")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if text.chars().count() > TITLE {
            let cut: String = text.chars().take(TITLE - 1).collect();
            format!("{}…", cut.trim_end())
        } else {
            text
        }
    }
}

/// The elements an element's content fields hold directly.
/// An element and everything inside it, by location.
fn collect_locations<'e>(element: &'e Element, out: &mut HashMap<Location, &'e Element>) {
    out.insert(element.location, element);
    for child in children(element) {
        collect_locations(child, out);
    }
}

fn children(element: &Element) -> impl Iterator<Item = &Element> {
    element.fields.iter().flat_map(|(_, value)| match value {
        Value::Content(content) => content
            .nodes()
            .iter()
            .filter_map(|node| match node {
                Node::Element(child) => Some(child),
                _ => None,
            })
            .collect::<Vec<_>>(),
        _ => Vec::new(),
    })
}

/// A section's heading: the `heading` it holds first.
fn heading(element: &Element) -> Option<&Element> {
    children(element).find(|c| c.name.to_string() == "heading")
}

/// The first element inside one, in document order, that `wanted` takes.
fn first<'e>(element: &'e Element, wanted: &dyn Fn(&Element) -> bool) -> Option<&'e Element> {
    for child in children(element) {
        if wanted(child) {
            return Some(child);
        }
        if let Some(found) = first(child, wanted) {
            return Some(found);
        }
    }
    None
}

/// The page and top of an element's first box, or of the first box of
/// what it holds where it has none of its own (a section).
fn first_box(handles: &Handles, element: usize) -> Option<At> {
    if let Some((page, rect)) = handles.boxes(element).next() {
        return Some(At {
            page,
            x: rect.origin.x.to_pt(),
            y: rect.origin.y.to_pt(),
        });
    }
    handles
        .children(element)
        .iter()
        .find_map(|&child| first_box(handles, child))
}
