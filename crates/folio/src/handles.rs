//! Handles of the elements on laid-out pages, and the marks an editor
//! draws over a page beside the caret (SPEC §12.4, "Page view"; #144):
//! the block the caret is in, outlined with its element's name and a grip
//! to drag it by, the blocks around it as a breadcrumb lists them, the
//! places a dragged block may be dropped, markers of local overrides and
//! the marks of diagnostics. Each comes as a [`folio_render::Mark`] of an
//! editor's overlay, which `folio_render::wire::encode_overlay` sends
//! beside the page's list; the caret and the selection come from
//! [`CaretMap::overlay`](crate::caret::CaretMap::overlay).
//!
//! [`Handles`] pairs the document tree's elements with the boxes the pages
//! draw for them, by location: a box of a block names the instance of the
//! element it is drawn for (`Fragment::instance`), and a block broken
//! across pages or columns has a box for each slice. The boxes of an
//! element's parts, such as a template's header, carry its location too;
//! of an element's boxes on a page, those another of them holds are left
//! out. Inline elements have
//! no boxes, so only blocks, floats, notes, images and other objects get
//! handles.
//!
//! ```
//! use folio::handles::Handles;
//! use folio::{Point, Target, World};
//!
//! let mut world = World::new(
//!     "[components]\nexam = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n",
//! )
//! .unwrap();
//! world
//!     .set_source("main.fol", "#question(marks: 2)[Find the speed.]\n")
//!     .unwrap();
//! let document = folio::document(&world, None).unwrap().unwrap();
//! let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
//! let fragments: Vec<_> = pages.pages.iter().map(|p| &p.fragment).collect();
//! let handles = Handles::new(&document, &fragments);
//!
//! // The question's box holds its paragraph's, the innermost block there.
//! let (page, rect) = handles.boxes_of_name("paragraph").next().unwrap();
//! let inside = Point::new(
//!     rect.origin.x + rect.size.width / 2.0,
//!     rect.origin.y + rect.size.height / 2.0,
//! );
//! let block = handles.block_at(page, inside).unwrap();
//! assert_eq!(handles.name(block), "paragraph");
//! let parent = handles.parent(block).unwrap();
//! assert_eq!(handles.name(parent), "exam.question");
//! ```

use std::collections::{HashMap, HashSet};

use ecow::EcoString;
use folio_component::{Abs, ElementKind, Fragment, FragmentItem, Location, Point, Rect, Size};
use folio_core::eval::{Element, Node, Value};
use folio_core::model::Document;
use folio_core::style::{Override, OverrideForm};
use folio_core::text::{Text, TextBlock, TextFlow};
use folio_render::{Handle, HandleKind, Mark};
use folio_syntax::Span;

use crate::Diagnostic;
use crate::diag::Files;
use crate::span_map::{Found, Index};

/// An element of the document tree, by its index in [`Handles`].
#[derive(Debug, Clone)]
struct Item {
    name: EcoString,
    location: Location,
    span: Span,
    label: Option<EcoString>,
    parent: Option<usize>,
    children: Vec<usize>,
    depth: usize,
    /// Whether it is of kind `float` (SPEC §7.5).
    float: bool,
    /// Whether it is of kind `note`: a footnote or a margin note.
    note: bool,
    /// Whether it is a margin note (SPEC §7.6): a sidenote, a margin
    /// figure, or a note a component or the project declares (#1614).
    margin_note: bool,
    /// Whether it is a margin note the build sets in the text.
    in_text: bool,
    /// The spans of the scoped rules written directly in its content.
    rules: Vec<Span>,
}

impl Item {
    /// Whether a component or the project declares it, whose name has its
    /// namespace.
    fn is_declared(&self) -> bool {
        self.name.contains('.')
    }
}

/// A box a page draws for an element.
#[derive(Debug, Copy, Clone)]
struct Placed {
    page: usize,
    rect: Rect,
    element: usize,
}

/// The elements of a document tree with the boxes laid-out pages draw for
/// them. It holds no reference to the document or the pages.
#[derive(Debug, Clone, Default)]
pub struct Handles {
    items: Vec<Item>,
    /// The boxes, in page order and on each page in painting order.
    boxes: Vec<Placed>,
    /// How wide the lines are that a picture's `width` is a part of, by its
    /// page and element.
    lines: HashMap<(usize, usize), Abs>,
}

impl Handles {
    /// The elements of `document` and their boxes on `pages`, which must
    /// have been laid out from it.
    pub fn new(document: &Document, pages: &[&Fragment]) -> Self {
        let mut handles = Self::default();
        handles.walk(&document.root, None, 0);
        let by_location: HashMap<Location, usize> = handles
            .items
            .iter()
            .enumerate()
            .map(|(i, item)| (item.location, i))
            .collect();
        for (page, fragment) in pages.iter().enumerate() {
            let mut found = Vec::new();
            let mut lines = Vec::new();
            located_boxes(fragment, Point::zero(), &mut found, &mut lines);
            for (location, line) in lines {
                if let Some(&element) = by_location.get(&location) {
                    handles.lines.entry((page, element)).or_insert(line);
                }
            }
            let placed: Vec<Placed> = found
                .into_iter()
                .filter_map(|(location, rect)| {
                    let element = *by_location.get(&location)?;
                    Some(Placed {
                        page,
                        rect,
                        element,
                    })
                })
                .collect();
            // The boxes of an element's parts carry its location too: an
            // element's box is one no other box of it on the page holds.
            for (i, b) in placed.iter().enumerate() {
                let inside = placed.iter().enumerate().any(|(j, o)| {
                    j != i
                        && o.element == b.element
                        && holds(o.rect, b.rect)
                        && (!holds(b.rect, o.rect) || j < i)
                });
                if !inside {
                    handles.boxes.push(*b);
                }
            }
        }
        handles
    }

    fn walk(&mut self, element: &Element, parent: Option<usize>, depth: usize) {
        let index = self.items.len();
        self.items.push(Item {
            name: element.name.to_string().into(),
            location: element.location,
            span: element.span,
            label: element.label.clone(),
            parent,
            children: Vec::new(),
            depth,
            float: element.kind == ElementKind::Float,
            note: element.kind == ElementKind::Note,
            margin_note: folio_core::text::is_margin_note(element),
            in_text: false,
            rules: Vec::new(),
        });
        if let Some(parent) = parent {
            self.items[parent].children.push(index);
        }
        for (_, value) in element.fields.iter() {
            if let Value::Content(content) = value {
                for node in content.nodes() {
                    match node {
                        Node::Element(child) => self.walk(child, Some(index), depth + 1),
                        Node::Rule(syntax) => self.items[index].rules.push(syntax.span()),
                        _ => {}
                    }
                }
            }
        }
    }

    /// How many elements the document has: an element's index is below it.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Whether the document has no elements; never, since it has a root.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// An element's name, qualified with its component's namespace
    /// (`exam.question`).
    pub fn name(&self, element: usize) -> &str {
        &self.items[element].name
    }

    /// An element's location: the instance its boxes and glyphs name.
    pub fn location(&self, element: usize) -> Location {
        self.items[element].location
    }

    /// The element around an element in the document tree, or `None` for
    /// the root, `doc`.
    pub fn parent(&self, element: usize) -> Option<usize> {
        self.items[element].parent
    }

    /// The elements around an element, innermost first, without the root.
    pub fn ancestors(&self, element: usize) -> Vec<usize> {
        let mut out = Vec::new();
        let mut at = self.items[element].parent;
        while let Some(i) = at {
            at = self.items[i].parent;
            if at.is_some() {
                out.push(i);
            }
        }
        out
    }

    /// The span of the node an element was made from: its call, its
    /// heading or item, or a paragraph's first node.
    pub fn span(&self, element: usize) -> Span {
        self.items[element].span
    }

    /// The elements an element holds, in document order.
    pub fn children(&self, element: usize) -> &[usize] {
        &self.items[element].children
    }

    /// The element of a location, if the document has one.
    pub fn of_location(&self, location: Location) -> Option<usize> {
        self.items.iter().position(|i| i.location == location)
    }

    /// The boxes of an element, `(page, rect)` in page order: one per
    /// slice of a block broken across pages or columns, none for an
    /// inline element.
    pub fn boxes(&self, element: usize) -> impl Iterator<Item = (usize, Rect)> + '_ {
        self.boxes
            .iter()
            .filter(move |b| b.element == element)
            .map(|b| (b.page, b.rect))
    }

    /// How wide the lines are that the `width` of the picture `element` is a
    /// part of on page `page` (SPEC §7.2): in a float beside text, those it
    /// would have in the body (§7.7, D-1866-2). `None` for an element that
    /// is no picture there.
    pub fn picture_line(&self, page: usize, element: usize) -> Option<Abs> {
        self.lines.get(&(page, element)).copied()
    }

    /// Whether an element is of kind `float` (SPEC §7.5): a figure, a
    /// table or a component's float, which a page view drags to the places
    /// `placement` names (`folio::float_drag`).
    pub fn is_float(&self, element: usize) -> bool {
        self.items[element].float
    }

    /// Whether an element is a margin note (SPEC §7.6): a sidenote, a
    /// margin figure, or an element of kind `note` a component or the
    /// project declares, which a page view anchors again by its handle
    /// (`folio::margin_note`, #1614).
    pub fn is_margin_note(&self, element: usize) -> bool {
        self.items[element].margin_note
    }

    /// The margin notes among the elements, in document order, without
    /// those the build sets in the text ([`Self::set_in_text`]): the
    /// elements whose handle drags them to another anchor (#1614).
    pub fn margin_notes(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.items.len()).filter(|&i| self.items[i].margin_note && !self.items[i].in_text)
    }

    /// Reads from the build's text which of the notes a component or the
    /// project declares its stylesheets set in the text rather than in the
    /// margin (`placement: here`, SPEC §7.5): blocks there, as an editor
    /// sees them. One placed as a float still hangs on its anchor, and a
    /// sidenote or margin figure is written in a line wherever it is set. Without it every note counts as set in the margin.
    pub fn set_in_text(&mut self, text: &Text) {
        fn walk(block: &TextBlock, out: &mut HashSet<Location>) {
            if block.note && !block.margin && !block.float && block.part.is_none() {
                out.insert(block.location);
            }
            for child in &block.children {
                if let TextFlow::Block(child) = child {
                    walk(child, out);
                }
            }
        }
        let mut found = HashSet::new();
        walk(&text.root, &mut found);
        text.notes.iter().for_each(|note| walk(note, &mut found));
        for item in &mut self.items {
            item.in_text = item.margin_note && item.is_declared() && found.contains(&item.location);
        }
    }

    /// Whether the document has notes a component or the project declares,
    /// which [`Self::set_in_text`] tells apart.
    pub fn has_declared_notes(&self) -> bool {
        self.items
            .iter()
            .any(|item| item.margin_note && item.is_declared())
    }

    /// The spans of the elements of kind `note`, footnotes and margin
    /// notes: the calls a note may not be anchored inside (#1614). Those
    /// the build sets in the text are left out ([`Self::set_in_text`]).
    pub fn note_spans(&self) -> HashSet<Span> {
        self.items
            .iter()
            .filter(|item| item.note && !item.in_text)
            .map(|item| item.span)
            .collect()
    }

    /// The boxes of the elements of a name, `(page, rect)` in page order.
    pub fn boxes_of_name<'a>(&'a self, name: &'a str) -> impl Iterator<Item = (usize, Rect)> + 'a {
        self.boxes
            .iter()
            .filter(move |b| self.items[b.element].name == name)
            .map(|b| (b.page, b.rect))
    }

    /// The innermost element whose box on page `page` holds `point`: the
    /// block a click or the caret is in. The root has no box.
    pub fn block_at(&self, page: usize, point: Point) -> Option<usize> {
        self.boxes
            .iter()
            .filter(|b| b.page == page && contains(b.rect, point))
            .max_by_key(|b| {
                let area = b.rect.size.width.to_pt() * b.rect.size.height.to_pt();
                // Deepest first; of two at one depth, the smaller.
                (
                    self.items[b.element].depth,
                    std::cmp::Reverse(area.to_bits()),
                )
            })
            .map(|b| b.element)
    }

    /// The handles of an element on page `page`, for the block the caret
    /// or a click is in: its outline with its name and the grip that drags
    /// it, on each of its boxes there, and a breadcrumb anchor on each box
    /// there of each element around it, innermost first. Breadcrumbs come
    /// first, so the block's own handle is painted over them.
    pub fn handles(&self, page: usize, element: usize) -> Vec<Mark> {
        let mut marks = Vec::new();
        for ancestor in self.ancestors(element) {
            marks.extend(self.marks_of(page, ancestor, HandleKind::Breadcrumb));
        }
        marks.extend(self.marks_of(page, element, HandleKind::Block));
        marks.extend(self.marks_of(page, element, HandleKind::Drag));
        marks
    }

    fn marks_of(&self, page: usize, element: usize, kind: HandleKind) -> Vec<Mark> {
        self.boxes(element)
            .filter(|(p, _)| *p == page)
            .map(|(_, rect)| self.mark(kind, rect, element))
            .collect()
    }

    fn mark(&self, kind: HandleKind, rect: Rect, element: usize) -> Mark {
        let item = &self.items[element];
        Mark::Handle(Handle {
            kind,
            rect: wire_rect(rect),
            span: folio_render::Span {
                source: item.location.source,
                instance: item.location.instance,
            },
            element: item.name.clone(),
        })
    }

    /// The places on page `page` where the element `dragged` may be
    /// dropped among the blocks around it: a line above each other block
    /// of its parent, as wide as that block, which names that block, and
    /// one below the parent's last block where the page shows it, which
    /// names the parent, where the block would become its last. The two places beside the block itself, where a
    /// drop would not move it, are left out.
    pub fn snap_targets(&self, page: usize, dragged: usize) -> Vec<Mark> {
        let Some(parent) = self.items[dragged].parent else {
            return Vec::new();
        };
        // The parent's blocks with a box on the page, with their first and
        // last box there.
        let blocks: Vec<(usize, Rect, Rect)> = self.items[parent]
            .children
            .iter()
            .filter_map(|&child| {
                let mut boxes = self.boxes(child).filter(|(p, _)| *p == page);
                let first = boxes.next()?.1;
                let last = boxes.last().map_or(first, |(_, r)| r);
                Some((child, first, last))
            })
            .collect();
        let mut marks = Vec::new();
        for (k, &(child, first, _)) in blocks.iter().enumerate() {
            let after_dragged = k > 0 && blocks[k - 1].0 == dragged;
            if child == dragged || after_dragged {
                continue;
            }
            // Midway between this block and the one before, when there is
            // one above it.
            let y = match k.checked_sub(1).map(|j| blocks[j].2) {
                Some(above) if bottom(above) <= first.origin.y => {
                    (bottom(above) + first.origin.y) / 2.0
                }
                _ => first.origin.y,
            };
            marks.push(self.snap(first.origin.x, y, first.size.width, child));
        }
        // The parent's own target goes below its last block, which a drop
        // there follows; below a page's last block when that is not the
        // parent's last, the next page's first target stands for it.
        let parents_last = self.items[parent]
            .children
            .iter()
            .rev()
            .find(|&&c| c != dragged);
        if let Some(&(last, _, rect)) = blocks.last()
            && last != dragged
            && parents_last == Some(&last)
        {
            marks.push(self.snap(rect.origin.x, bottom(rect), rect.size.width, parent));
        }
        marks
    }

    fn snap(&self, x: Abs, y: Abs, width: Abs, element: usize) -> Mark {
        let rect = Rect::new(Point::new(x, y), Size::new(width, Abs::zero()));
        self.mark(HandleKind::Snap, rect, element)
    }

    /// Markers of the local overrides (SPEC §5.4) that style elements with
    /// boxes on page `page`, one at each such box of each element an
    /// override styles: an override field, layout hint or `#styled` its
    /// own element, a scoped rule the element it is written in, and an id
    /// rule of the overrides stylesheet the elements with its label. The
    /// overrides are those a build reads ([`crate::overrides`]).
    pub fn override_marks(&self, page: usize, overrides: &[Override]) -> Vec<Mark> {
        let mut marks = Vec::new();
        for item in overrides {
            for (i, element) in self.items.iter().enumerate() {
                let styled = match item.form {
                    OverrideForm::IdRule => {
                        item.label.is_some() && element.label.as_ref() == item.label.as_ref()
                    }
                    OverrideForm::ScopedRule => element.rules.contains(&item.span),
                    OverrideForm::Hint | OverrideForm::Attribute | OverrideForm::Styled => {
                        element.span == item.span
                    }
                };
                if !styled {
                    continue;
                }
                for (p, rect) in self.boxes(i) {
                    if p == page {
                        marks.push(Mark::Override {
                            rect: wire_rect(rect),
                            span: folio_render::Span {
                                source: element.location.source,
                                instance: element.location.instance,
                            },
                        });
                    }
                }
            }
        }
        marks
    }
}

/// The marks of diagnostics on page `page`: a mark under each area of the
/// page that shows the place a diagnostic points at, as
/// [`span_map::find`](crate::span_map::find) finds them through `index`,
/// made from the same pages and `files`.
pub fn diagnostic_marks(
    files: &dyn Files,
    index: &Index,
    diagnostics: &[Diagnostic],
    page: usize,
) -> Vec<Mark> {
    let mut marks = Vec::new();
    for diagnostic in diagnostics {
        let Some(location) = crate::diag::locate(files, diagnostic.span) else {
            continue;
        };
        let severity = match diagnostic.severity {
            crate::Severity::Error => folio_render::Severity::Error,
            crate::Severity::Warning => folio_render::Severity::Warning,
        };
        marks.extend(
            index
                .find(&location.path, location.bytes)
                .into_iter()
                .filter(|found| found.page == page)
                .map(|Found { pos, size, .. }| Mark::Diagnostic {
                    rect: wire_rect(Rect::new(pos, size)),
                    severity,
                }),
        );
    }
    marks
}

fn bottom(rect: Rect) -> Abs {
    rect.origin.y + rect.size.height
}

/// Whether `outer` holds `inner` whole.
fn holds(outer: Rect, inner: Rect) -> bool {
    outer.origin.x <= inner.origin.x
        && outer.origin.y <= inner.origin.y
        && inner.origin.x + inner.size.width <= outer.origin.x + outer.size.width
        && bottom(inner) <= bottom(outer)
}

fn contains(rect: Rect, point: Point) -> bool {
    rect.origin.x <= point.x
        && point.x <= rect.origin.x + rect.size.width
        && rect.origin.y <= point.y
        && point.y <= bottom(rect)
}

fn wire_rect(rect: Rect) -> folio_render::Rect {
    let pt = |abs: Abs| abs.to_pt() as f32;
    folio_render::Rect {
        x: pt(rect.origin.x),
        y: pt(rect.origin.y),
        width: pt(rect.size.width),
        height: pt(rect.size.height),
    }
}

/// The boxes of a fragment that name an element instance, with where they
/// are on the page.
fn located_boxes(
    fragment: &Fragment,
    at: Point,
    out: &mut Vec<(Location, Rect)>,
    lines: &mut Vec<(Location, Abs)>,
) {
    for (pos, item) in &fragment.items {
        let origin = Point::new(at.x + pos.x, at.y + pos.y);
        let (location, size) = match item {
            FragmentItem::Group(group) => {
                let location = Location {
                    source: group.source,
                    instance: group.instance,
                };
                if !group.source.is_detached() {
                    out.push((location, Rect::new(origin, group.size)));
                }
                lines.extend(group.line.map(|line| (group.location(), line.of)));
                located_boxes(group, origin, out, lines);
                continue;
            }
            FragmentItem::Object(object) => (object.location, object.size),
            FragmentItem::Image(image) => (image.location, image.size),
            _ => continue,
        };
        if !location.source.is_detached() {
            out.push((location, Rect::new(origin, size)));
        }
    }
}
