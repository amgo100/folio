//! The document tree: the evaluated content with its structure (SPEC §4.2).

use std::collections::BTreeMap;
use std::fmt::Write;

use ecow::{EcoString, eco_format};
use folio_component::{
    BODY, Body, ContentKind, ElementKind, FieldType, Location, Name, QualifiedName,
};
use folio_syntax::Span;

use std::sync::Arc;

use super::listed::EntrySize;
use super::usage::Uses;
use super::{is_block, schema};
use crate::db::{Db, Project, source_file};
use crate::diag::{self, Diagnostic};
use crate::eval::{Content, Dict, Element, Node, Value, canonical_fields, evaluate};
use crate::locate::{Counted, Locator, Made, Origin};

/// The typed document tree of one variant (SPEC §2.1): what every stage
/// after evaluation reads.
///
/// Its root is a `doc` element, with the fields of the document's `#doc`
/// call and the rest of the document as its body. Every element is an
/// instance checked against its schema. Bodies and slots that hold blocks
/// hold only block elements and scoped rules: inline content between blocks
/// is grouped into `paragraph`s (a float written in a paragraph's text stays
/// in it as an anchor), consecutive list items into a `list`,
/// `enum` or `terms`, and each heading with the blocks after it, up to the
/// next heading of the same or a higher level, into a `section`. Inline
/// content has no spaces at its ends and no two spaces in a row. Every
/// element has its location ([`crate::locate`]), unique in the tree.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Document {
    /// The `doc` element.
    pub root: Element,
    /// What the tree uses ([`super::uses`]), found as it was located.
    pub uses: Arc<Uses>,
    /// What the entries of its lists with a body hold.
    pub(crate) entries: EntrySize,
}

impl Document {
    /// A tree on its own, such as the one a build selects.
    pub fn new(root: Element, uses: Arc<Uses>) -> Self {
        Self {
            root,
            uses,
            entries: EntrySize::default(),
        }
    }

    /// The tree as indented text, one block per line, for snapshot tests
    /// and debugging. Inline content is written as
    /// [`Content::repr`] writes it; content of blocks is written below its
    /// element, indented, after a line with its field's name unless it is
    /// the body.
    pub fn repr(&self) -> String {
        let mut out = String::new();
        write_element(&mut out, &self.root, 0);
        out
    }
}

/// The document tree of a variant (`None` for a project without variants)
/// and a version (`None` without versions, SPEC §6.4), or `None` when the
/// document could not be evaluated. Reports misplaced
/// `#doc` calls and labels used twice. References to labels that no
/// element has are reported by the Resolve stage, which knows what each
/// build shows ([`crate::resolve`]).
#[salsa::tracked(returns(ref))]
pub fn document(
    db: &dyn Db,
    project: Project,
    variant: Option<Name>,
    version: Option<Name>,
) -> Option<Document> {
    // In the live runtime's world scoped to a slide, that slide alone, its
    // regions at the runtime's values (SPEC §10.6, "Update path").
    if *crate::live::scoped(db, project) {
        return scoped_document(db, project, variant, version);
    }
    let content = evaluate(db, project, variant, version).as_ref()?;
    let entry = project.manifest(db).project.entry.v.clone();
    let span = source_file(db, project, entry)
        .map_or(Span::detached(), |file| file.source(db).root().span());
    let mut model = Model {
        db,
        project,
        top: false,
        unplaced: 0,
        slides: 0,
        lists: 0,
    };
    let mut root = model.root(content, span);
    let mut entries = EntrySize::default();
    if model.lists > 0 {
        entries = super::listed::expand(db, &mut root);
    }
    let mut uses = Uses::default();
    locate(
        db,
        project,
        &mut Locator::default(),
        &mut uses,
        &mut root,
        Origin::ROOT,
    );
    check_labels(db, &root);
    Some(Document {
        root,
        uses: Arc::new(uses),
        entries,
    })
}

/// The document tree of the live runtime's world scoped to a slide
/// ([`crate::live::RegionScope`]; SPEC §10.6, "Update path"): the slide's
/// top-level block alone, after the headings of the sections it stands in,
/// the scoped rules around it and the slide before it ([`scoped_content`]),
/// which the slide's pages follow as in the whole deck, with each live
/// region it holds rendered at the values the runtime gives it, by a call
/// of the region's function alone ([`crate::eval::live_body_at`]). The
/// evaluation of the document, which renders the regions at their
/// defaults, is left as it was, and the block is structured and located
/// on its own, as [`document`] locates a block whose instances no block
/// before it counted. `None` where the document cannot be evaluated or a
/// region's function fails at the values. Where the slide is not found at
/// the top level or in a block of it, a region cannot render alone, or the
/// slide is not located as the whole document locates it, the document
/// holds no slide, which tells the live runtime to render that slide's
/// regions in the whole document.
fn scoped_document(
    db: &dyn Db,
    project: Project,
    variant: Option<Name>,
    version: Option<Name>,
) -> Option<Document> {
    let scope = project.live_scope(db).as_ref()?;
    let Some(scoped) = scoped_content(db, project, variant.clone(), version.clone()) else {
        return without_slides(db, project, variant, version);
    };
    let mut nodes: Vec<Node> = scoped.nodes().to_vec();
    if let Some(values) = project.live(db) {
        let Some(Node::Element(block)) = nodes.last_mut() else {
            return None;
        };
        let mode = crate::eval::Mode::Variant(variant.clone(), version.clone());
        match render_regions(db, project, &mode, block, values, None) {
            Some(true) => {}
            Some(false) => return None,
            None => return without_slides(db, project, variant, version),
        }
    }
    let content: Content = nodes.into_iter().collect();
    let entry = project.manifest(db).project.entry.v.clone();
    let span = source_file(db, project, entry)
        .map_or(Span::detached(), |file| file.source(db).root().span());
    let mut model = Model {
        db,
        project,
        top: false,
        unplaced: 0,
        slides: 0,
        lists: 0,
    };
    let mut root = model.root(&content, span);
    // The slide alone does not hold the instances its lists show.
    if model.lists > 0 {
        return without_slides(db, project, variant, version);
    }
    let mut uses = Uses::default();
    locate(
        db,
        project,
        &mut Locator::default(),
        &mut uses,
        &mut root,
        Origin::ROOT,
    );
    // Content that an earlier block also made is numbered by the blocks
    // before it in the whole document, which are not here: the slide must
    // keep the location the whole document gives it.
    if !has_location(&root, scope.span, scope.slide) {
        return without_slides(db, project, variant, version);
    }
    Some(Document::new(root, Arc::new(uses)))
}

/// What the document of the live runtime's world scoped to a slide is made
/// from ([`scoped_document`]), from the evaluated content of the entry
/// file, which does not change with the runtime's values: the `#doc` call,
/// the top-level block that holds the slide, the `#slide` element or one
/// around it, last (of the slides written at its place, as a loop's, the
/// one after [`RegionScope::occurrence`] others), and before it the
/// document's top-level scoped rules, which apply wherever they stand, and
/// the headings of the sections it stands in and the last `#slide` before
/// it, in order. `None` where no top-level block holds the slide.
///
/// [`RegionScope::occurrence`]: crate::live::RegionScope::occurrence
#[salsa::tracked(returns(ref))]
fn scoped_content(
    db: &dyn Db,
    project: Project,
    variant: Option<Name>,
    version: Option<Name>,
) -> Option<Content> {
    let scope = project.live_scope(db).as_ref()?;
    let content = evaluate(db, project, variant, version).as_ref()?;
    // The open sections, outermost first: each heading's level, with the
    // heading and what is kept after it; the first, of level 0, the
    // document's own.
    let mut open: Vec<(i64, Vec<Node>)> = vec![(0, Vec::new())];
    // The last `#slide` before the slide, where it is kept: the section in
    // `open` and the index there. The slide is then not the document's
    // first, which starts its first page with the space before it, and
    // lays out as it does in the whole deck, after a page break.
    let mut before: Option<(usize, usize)> = None;
    let mut doc = None;
    // The scoped rules written at the top level apply to the whole
    // document, wherever they stand (`Blocks::rules`).
    let rules: Vec<Node> = content
        .nodes()
        .iter()
        .filter(|node| matches!(node, Node::Rule(_)))
        .cloned()
        .collect();
    // The slides written at the slide's place that come before it, as a
    // loop's iterations, still to pass.
    let mut earlier = scope.occurrence;
    for node in content.nodes() {
        let Node::Element(element) = node else {
            continue;
        };
        if is_doc(&element.name) {
            doc.get_or_insert_with(|| node.clone());
            continue;
        }
        let written = count_span(element, scope.span);
        if written > earlier {
            let mut out: Vec<Node> = doc.into_iter().collect();
            out.extend(rules);
            out.extend(open.into_iter().flat_map(|(_, nodes)| nodes));
            out.push(node.clone());
            return Some(out.into_iter().collect());
        }
        earlier -= written;
        if is_builtin_named(element, "slide") {
            keep_before(&mut open, &mut before, element);
            continue;
        }
        // A heading opens a section, and a written section closes those of
        // its level and deeper as one would.
        let level = if is_builtin_named(element, "heading") {
            match element.field("level") {
                Some(Value::Int(level)) => *level,
                _ => 1,
            }
        } else if is_section(element) {
            let around = open.last().map_or(0, |(l, _)| *l);
            match starts_with_heading(element).and_then(|h| h.field("level")) {
                Some(Value::Int(level)) => *level,
                _ => around + 1,
            }
        } else {
            // A block that holds slides, as a wrapper would, gives its last
            // slide as the one before.
            if let Some(slide) = last_slide(element) {
                keep_before(&mut open, &mut before, slide);
            }
            continue;
        };
        while open.len() > 1 && open.last().is_some_and(|(l, _)| *l >= level) {
            let (_, closed) = open.pop().expect("an open section");
            // The slide kept from a section that closes stands before
            // what comes after it in the section around.
            if let Some((section, index)) = before
                && section == open.len()
            {
                let parent = open.len() - 1;
                open[parent].1.push(closed[index].clone());
                before = Some((parent, open[parent].1.len() - 1));
            }
        }
        if !is_section(element) {
            open.push((level, vec![node.clone()]));
        } else if let Some(slide) = last_slide(element) {
            // A written section closes where it ends, so its last slide
            // stands in the section around it.
            keep_before(&mut open, &mut before, slide);
        }
    }
    None
}

/// Keeps `slide` as the last `#slide` before the slide of the scope, in the
/// innermost open section, in place of the one kept before.
fn keep_before(
    open: &mut [(i64, Vec<Node>)],
    before: &mut Option<(usize, usize)>,
    slide: &Element,
) {
    if let Some((section, index)) = before.take() {
        open[section].1.remove(index);
    }
    let section = open.len() - 1;
    open[section].1.push(Node::Element(slide.clone()));
    *before = Some((section, open[section].1.len() - 1));
}

/// The elements in `element`'s fields, in content and in arrays of
/// content, as evaluation finds the live regions in them.
fn children(element: &Element) -> Vec<&Element> {
    fn add<'e>(value: &'e Value, out: &mut Vec<&'e Element>) {
        match value {
            Value::Content(content) => {
                for node in content.nodes() {
                    if let Node::Element(child) = node {
                        out.push(child);
                    }
                }
            }
            Value::Array(items) => {
                for item in items.iter() {
                    add(item, out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for (_, value) in element.fields.iter() {
        add(value, &mut out);
    }
    out
}

/// The last `#slide` element inside `element`, in document order.
fn last_slide(element: &Element) -> Option<&Element> {
    let mut last = None;
    for child in children(element) {
        if is_builtin_named(child, "slide") {
            last = Some(child);
        } else if let Some(slide) = last_slide(child) {
            last = Some(slide);
        }
    }
    last
}

/// How many elements written at `span` `element` is or holds in its
/// content.
fn count_span(element: &Element, span: Span) -> usize {
    usize::from(element.span == span)
        + children(element)
            .into_iter()
            .map(|child| count_span(child, span))
            .sum::<usize>()
}

/// The document of the live runtime's world scoped to a slide that cannot
/// render there ([`scoped_document`]): the `#doc` call alone, which holds
/// no slide.
fn without_slides(
    db: &dyn Db,
    project: Project,
    variant: Option<Name>,
    version: Option<Name>,
) -> Option<Document> {
    let content = evaluate(db, project, variant, version).as_ref()?;
    let doc: Content = content
        .nodes()
        .iter()
        .filter(|node| matches!(node, Node::Element(e) if is_doc(&e.name)))
        .take(1)
        .cloned()
        .collect();
    let entry = project.manifest(db).project.entry.v.clone();
    let span = source_file(db, project, entry)
        .map_or(Span::detached(), |file| file.source(db).root().span());
    let mut model = Model {
        db,
        project,
        top: false,
        unplaced: 0,
        slides: 0,
        lists: 0,
    };
    let root = model.root(&doc, span);
    Some(Document::new(root, Arc::new(Uses::default())))
}

/// Whether `element` or an element inside it has span `span` and location
/// `location`.
fn has_location(element: &Element, span: Span, location: Location) -> bool {
    (element.span == span && element.location == location)
        || children(element)
            .into_iter()
            .any(|child| has_location(child, span, location))
}

/// Renders each live region in `element` at the values `values` gives it
/// ([`crate::eval::live_body_at`]), in place of its body at the defaults;
/// a region given none keeps that body. `origin` is the origin of the
/// `#slide` around `element`, in which evaluation renders its regions as
/// it makes the slide. `Some(false)` where a rendering fails, and `None`
/// where a region cannot render alone, as one outside a `#slide`.
fn render_regions(
    db: &dyn Db,
    project: Project,
    mode: &crate::eval::Mode,
    element: &mut Element,
    values: &crate::live::RuntimeValues,
    origin: Option<Origin>,
) -> Option<bool> {
    let origin = if is_builtin_named(element, "slide") {
        Some(element.origin)
    } else {
        origin
    };
    if element.name.namespace.is_none() && element.name.name.as_str() == "live" {
        let given = values.values(element.span);
        if given.is_empty() {
            return Some(true);
        }
        let file = crate::db::path_of(db, project, element.span)?;
        let body =
            crate::eval::live_body_at(db, project, file, mode.clone(), origin?, element, given)?;
        let Some(body) = body else {
            return Some(false);
        };
        element.fields.insert(BODY.into(), Value::Content(body));
        return Some(true);
    }
    let keys: Vec<EcoString> = element
        .fields
        .iter()
        .filter(|(_, value)| matches!(value, Value::Content(_) | Value::Array(_)))
        .map(|(key, _)| key.clone())
        .collect();
    let mut rendered = Some(true);
    for key in keys {
        element.fields.update(&key, false, |value| {
            rendered = render_value(db, project, mode, value, values, origin);
        });
        if rendered != Some(true) {
            break;
        }
    }
    rendered
}

/// [`render_regions`] for the elements in a field's value: its content,
/// or the content in an array.
fn render_value(
    db: &dyn Db,
    project: Project,
    mode: &crate::eval::Mode,
    value: &mut Value,
    values: &crate::live::RuntimeValues,
    origin: Option<Origin>,
) -> Option<bool> {
    match value {
        Value::Content(content)
            if content
                .nodes()
                .iter()
                .any(|n| matches!(n, Node::Element(_))) =>
        {
            for child in content.elements_mut() {
                let rendered = render_regions(db, project, mode, child, values, origin);
                if rendered != Some(true) {
                    return rendered;
                }
            }
            Some(true)
        }
        Value::Array(items) => {
            for i in 0..items.len() {
                let rendered = items.update(i, |item| {
                    render_value(db, project, mode, item, values, origin)
                });
                if rendered != Some(true) {
                    return rendered;
                }
            }
            Some(true)
        }
        _ => Some(true),
    }
}

struct Model<'a> {
    db: &'a dyn Db,
    project: Project,
    /// Whether the next [`Model::blocks`] makes the document's own blocks,
    /// whose elements are each structured by [`model_element`].
    top: bool,
    /// How many written sections without a heading wait to be placed by
    /// a `sections` pass that knows the section around them (SPEC §4.2).
    unplaced: usize,
    /// How many `#slide` elements stand around the element being
    /// structured, for the check that `#speaker` stands in one.
    slides: usize,
    /// How many lists with a body were structured, whose entries wait to
    /// be made ([`super::listed`]).
    lists: usize,
}

/// An element of evaluated content with its structure ([`Model::element`]),
/// for each element of the document's top-level content on its own: an
/// edit leaves most of them as they were, and their structure is found
/// again rather than made again (#647). The content of those evaluated as
/// items is then the very value it was ([`crate::eval::eval_item`]); that
/// of inline elements evaluated in place is equal but new, and is read
/// once to find it, which still costs less than structuring it again
/// (on the reference document, 227M instructions for a word edit's
/// preview against 232M with only block elements found so).
#[salsa::tracked(returns(ref))]
fn model_element(db: &dyn Db, project: Project, element: Element) -> Modelled {
    let mut model = Model {
        db,
        project,
        top: false,
        unplaced: 0,
        slides: 0,
        lists: 0,
    };
    let element = model.element(&element);
    Modelled {
        element,
        unplaced: model.unplaced,
        lists: model.lists,
    }
}

/// A top-level element with its structure ([`model_element`]), and how many
/// written sections without a heading in it wait for the document's
/// `sections` pass to place them.
#[derive(Debug, Clone, Eq, PartialEq)]
struct Modelled {
    element: Element,
    unplaced: usize,
    /// How many lists with a body it holds ([`super::listed`]).
    lists: usize,
}

/// A block of the document tree located on its own, from a fresh count
/// ([`locate`]), with what that counted. A block that an edit left as it
/// was is found again here as the same value, located as it was, which
/// the stages after the model can recognise by its allocation (#647).
#[derive(Debug, Clone, Eq, PartialEq)]
struct Located {
    element: Element,
    counted: Counted,
    uses: Uses,
}

/// Locates a block of the document or of a section, `element`, inside an
/// element whose content's origin is `outer`, from a fresh count.
///
/// It reads the project's sources first, for their durability, before
/// any call it makes: salsa reclaims the keys a query interns for its
/// calls, once stale, only when the query has read an input of low
/// durability by then (#956). `located` reads no other input, so without
/// it the keys of the blocks it locates in a section, which hold the
/// blocks, a plot's generated points among them, were kept after every
/// edit for as long as the world lived. The sources change only when a
/// file is added or removed, which locates every block again.
#[salsa::tracked(returns(ref))]
fn located(db: &dyn Db, project: Project, element: Element, outer: Origin) -> Located {
    let _ = project.sources(db);
    let mut locator = Locator::default();
    let mut uses = Uses::default();
    let mut element = element;
    locate(db, project, &mut locator, &mut uses, &mut element, outer);
    Located {
        element,
        counted: locator.counted(),
        uses,
    }
}

impl Model<'_> {
    /// Makes the `doc` element from the entry file's content.
    fn root(&mut self, content: &Content, span: Span) -> Element {
        let mut doc: Option<Element> = None;
        let mut rest = Content::new();
        for node in content.nodes() {
            match node {
                Node::Element(element) if is_doc(&element.name) => {
                    if let Some(first) = &doc {
                        diag::report(
                            self.db,
                            Diagnostic::error(element.span, "the document has `#doc` twice")
                                .with_related(first.span, "it is first set here")
                                .with_hint("one `#doc(..)` call sets the document's fields"),
                        );
                    } else if element.field(BODY).is_some() {
                        diag::report(
                            self.db,
                            Diagnostic::error(element.span, "`#doc` takes no body")
                                .with_hint("the document's content is what follows `#doc(..)`"),
                        );
                    }
                    doc.get_or_insert_with(|| element.clone());
                }
                _ => rest.extend(Content::node(node.clone())),
            }
        }
        let mut root = doc.unwrap_or_else(|| Element {
            name: doc_name(),
            kind: ElementKind::Block,
            fields: Dict::new(),
            label: None,
            span,
            location: Location::DETACHED,
            origin: Origin::ROOT,
        });
        root.fields.remove(BODY);
        self.top = true;
        let body = self.blocks(&rest);
        root.fields.insert(BODY.into(), Value::Content(body));
        if let Some(schema) = schema(self.db, self.project, &root.name) {
            root.fields = canonical_fields(schema, root.fields);
        }
        self.fields(root)
    }

    /// Gives an element's content its structure: the content of the body,
    /// the slots and the content fields. The root's body is done already.
    fn element(&mut self, element: &Element) -> Element {
        if is_doc(&element.name) {
            diag::report(
                self.db,
                Diagnostic::error(
                    element.span,
                    "`#doc` belongs at the top level of the document",
                )
                .with_hint("it sets the fields of the whole document"),
            );
        }
        // Speaker notes belong to a slide (SPEC §10.1, D-1014-4).
        if super::is_speaker(&element.name) && self.slides == 0 {
            diag::report(
                self.db,
                Diagnostic::error(element.span, "`#speaker` belongs in a `#slide`").with_hint(
                    "speaker notes are the notes of the slide they stand in; write \
                         `#speaker[..]` inside its `#slide[..]`",
                ),
            );
        }
        // A black screen is one of a slide's steps (SPEC §10.1).
        if super::is_blackout(&element.name) && self.slides == 0 {
            diag::report(
                self.db,
                Diagnostic::error(element.span, "`#blackout` belongs in a `#slide`").with_hint(
                    "for a black screen between two slides, write `#slide[#blackout]` there",
                ),
            );
        }
        // `#speaker("Ask why.")`: the text is where the steps go.
        if super::is_speaker(&element.name)
            && element.field(BODY).is_none()
            && let Some(Value::Str(on)) = element.field("on")
        {
            diag::report(
                self.db,
                Diagnostic::error(
                    element.span,
                    eco_format!("this `#speaker` holds no notes: `{on}` stands for its steps"),
                )
                .with_hint("write the notes in brackets: `#speaker[..]`, `#speaker(\"2\")[..]`"),
            );
        }
        let slide = is_builtin_named(element, "slide");
        self.slides += usize::from(slide);
        let element = self.structure(element);
        self.slides -= usize::from(slide);
        element
    }

    /// [`Model::element`] once its place is checked.
    fn structure(&mut self, element: &Element) -> Element {
        let mut element = element.clone();
        let Some(schema) = schema(self.db, self.project, &element.name) else {
            return element;
        };
        self.lists += usize::from(super::listed::is_listing(&element));
        match &schema.body {
            Body::None => {}
            Body::Content(kind) => {
                // A styled block holds blocks, though `styled` is inline
                // when it styles a span (SPEC §5.4), and so do content for
                // some variants (SPEC §6.2), an animation and a rendering of
                // a live region (SPEC §10.3, §10.6) where they are blocks.
                let variant = element.name.namespace.is_none()
                    && matches!(
                        element.name.name.as_str(),
                        "in-variant"
                            | "except-variant"
                            | "only"
                            | "uncover"
                            | "alert"
                            | "animate"
                            | "live-rendering"
                    );
                let kind = if is_block(element.kind)
                    && (crate::style::is_styled(&element.name) || variant)
                {
                    ContentKind::Blocks
                } else {
                    *kind
                };
                if let Some(Value::Content(body)) = element.fields.get(BODY) {
                    let body = self.content(body, kind);
                    element.fields.insert(BODY.into(), Value::Content(body));
                }
            }
            Body::Slots(slots) => {
                for slot in slots {
                    if let Some(Value::Content(body)) = element.fields.get(slot.name.as_str()) {
                        let body = self.content(body, slot.content);
                        element
                            .fields
                            .insert(slot.name.as_str().into(), Value::Content(body));
                    }
                }
            }
        }
        // A written section's level is the document model's, whatever the
        // call says (SPEC §4.2): taken from its heading, or set when it is
        // placed.
        if is_section(&element) && !is_made_section(&element) {
            if matches!(element.field("level"), Some(Value::Int(_))) {
                diag::report(
                    self.db,
                    Diagnostic::warning(
                        element.span,
                        "a written section's `level` is the document model's, and the one given \
                         here is ignored",
                    )
                    .with_hint(
                        "leave `level` out: a section takes the level of the heading it starts \
                         with, or the one below the section around it",
                    ),
                );
            }
            element.fields.insert("level".into(), Value::None);
            if starts_with_heading(&element).is_none() {
                self.unplaced += 1;
            }
        }
        if super::collected::is_collected(&element) {
            // A slide alone does not hold what it prints ([`scoped_document`]).
            self.lists += 1;
            super::collected::prepare(self.db, &mut element);
        }
        self.fields(element)
    }

    /// Gives the content fields of an element their structure: they hold
    /// inline content.
    fn fields(&mut self, mut element: Element) -> Element {
        let Some(schema) = schema(self.db, self.project, &element.name) else {
            return element;
        };
        for decl in &schema.fields {
            if let Some(value) = element.fields.get(decl.name.as_str()) {
                let value = self.value(&decl.ty, value);
                element.fields.insert(decl.name.as_str().into(), value);
            }
        }
        element
    }

    fn value(&mut self, ty: &FieldType, value: &Value) -> Value {
        match (ty, value) {
            (FieldType::Content, Value::Content(content)) => Value::Content(self.inline(content)),
            (FieldType::Array(item), Value::Array(items)) => {
                Value::Array(items.iter().map(|v| self.value(item, v)).collect())
            }
            (FieldType::Dict(item), Value::Dict(dict)) => {
                let mut out = Dict::new();
                for (key, v) in dict.iter() {
                    out.insert(key.clone(), self.value(item, v));
                }
                Value::Dict(out)
            }
            _ => value.clone(),
        }
    }

    fn content(&mut self, content: &Content, kind: ContentKind) -> Content {
        match kind {
            ContentKind::Inline => self.inline(content),
            ContentKind::Blocks => self.blocks(content),
        }
    }

    /// Inline content: spaces trimmed at the ends and collapsed between
    /// words, and the content of its elements structured.
    fn inline(&mut self, content: &Content) -> Content {
        let mut out: Vec<Node> = Vec::new();
        for node in content.nodes() {
            match node {
                Node::Space(_) if matches!(out.last(), None | Some(Node::Space(_))) => {}
                Node::Element(element) => {
                    let mut element = self.element(element);
                    // A written section in inline content, which no
                    // `sections` pass meets: one with a heading takes its
                    // level here; one without is placed with the paragraph
                    // around it.
                    if is_section(&element)
                        && !is_made_section(&element)
                        && starts_with_heading(&element).is_some()
                    {
                        let mut nested = Vec::new();
                        let (_, adopted) = adopt(element, 0, &mut nested);
                        self.report_nested(nested);
                        element = adopted;
                    }
                    out.push(Node::Element(element));
                }
                // Checked when the element was made; reached only by
                // content that no element holds.
                Node::Slot(slot) => self.misplaced(slot),
                other => out.push(other.clone()),
            }
        }
        while matches!(out.last(), Some(Node::Space(_))) {
            out.pop();
        }
        out.into_iter().collect()
    }

    /// Blocks: paragraphs, lists and sections made, and the content of
    /// every element structured.
    fn blocks(&mut self, content: &Content) -> Content {
        let top = std::mem::replace(&mut self.top, false);
        let mut blocks = Blocks {
            memo: top.then_some(self.db),
            ..Blocks::default()
        };
        for node in content.nodes() {
            match node {
                Node::Parbreak(_) => blocks.end_paragraph(),
                Node::Space(_) if blocks.run.is_empty() => {}
                Node::Rule(_) => blocks.rules.push(node.clone()),
                Node::Slot(slot) => self.misplaced(slot),
                Node::Element(element) => {
                    let element = if top {
                        let modelled = model_element(self.db, self.project, element.clone());
                        self.unplaced += modelled.unplaced;
                        self.lists += modelled.lists;
                        modelled.element.clone()
                    } else {
                        self.element(element)
                    };
                    // A float written in a paragraph's text stays there as
                    // its anchor (SPEC §7.5, §7.7).
                    let anchor = element.kind == ElementKind::Float && !blocks.run.is_empty();
                    if let Some(list) = list_of(&element.name) {
                        blocks.item(list, element);
                    } else if is_block(element.kind) && !anchor {
                        blocks.block(Node::Element(element));
                    } else {
                        blocks.inline(Node::Element(element));
                    }
                }
                other => blocks.inline(other.clone()),
            }
        }
        let mut nested = Vec::new();
        let content = blocks.finish(&mut nested, top, &mut self.unplaced);
        self.report_nested(nested);
        content
    }

    /// Warns at each heading inside a written section at its level or a
    /// higher one (SPEC §4.2).
    fn report_nested(&self, nested: Vec<Nested>) {
        for n in nested {
            diag::report(
                self.db,
                Diagnostic::warning(
                    n.span,
                    eco_format!(
                        "a heading of level {} inside a section of level {} starts a section \
                         that is nested in it, as the section ends only at its closing bracket",
                        n.level,
                        n.within
                    ),
                )
                .with_hint("give the heading a deeper level, or close the section before it"),
            );
        }
    }

    fn misplaced(&mut self, slot: &crate::eval::Slot) {
        diag::report(
            self.db,
            Diagnostic::error(
                slot.span,
                eco_format!(
                    "`#{}` fills a slot of `{}`, so it belongs directly in its body",
                    slot.name,
                    slot.parent
                ),
            ),
        );
    }
}

/// Blocks being built from a flow of content.
#[derive(Default)]
struct Blocks<'a> {
    /// For the document's own blocks, the database whose
    /// [`made_paragraph`] makes their paragraphs.
    memo: Option<&'a dyn Db>,
    /// The blocks so far, with sections not yet made.
    out: Vec<Node>,
    /// The scoped rules. They apply to the enclosing element, so they stay
    /// in its content, ahead of its blocks, rather than in a section.
    rules: Vec<Node>,
    /// The inline content of the paragraph being built.
    run: Vec<Node>,
    /// The list being built: its element name, items and span.
    list: Option<(&'static str, Vec<Node>, Span)>,
}

impl Blocks<'_> {
    fn inline(&mut self, node: Node) {
        self.end_list();
        if matches!(node, Node::Space(_)) && matches!(self.run.last(), Some(Node::Space(_))) {
            return;
        }
        self.run.push(node);
    }

    fn block(&mut self, node: Node) {
        self.end_paragraph();
        self.end_list();
        self.out.push(node);
    }

    /// Adds a list item, to the list being built if it is of the same kind:
    /// spaces and paragraph breaks between items do not end a list.
    fn item(&mut self, list: &'static str, item: Element) {
        self.end_paragraph();
        match &mut self.list {
            Some((name, items, _)) if *name == list => items.push(Node::Element(item)),
            _ => {
                self.end_list();
                let span = item.span;
                self.list = Some((list, vec![Node::Element(item)], span));
            }
        }
    }

    fn end_paragraph(&mut self) {
        while matches!(self.run.last(), Some(Node::Space(_))) {
            self.run.pop();
        }
        if self.run.is_empty() {
            return;
        }
        let run = std::mem::take(&mut self.run);
        let span = run.iter().find_map(Node::span).unwrap_or(Span::detached());
        let body: Content = run.into_iter().collect();
        let paragraph = match self.memo {
            Some(db) => made_paragraph(db, body, span).clone(),
            None => made("paragraph", [(BODY, Value::Content(body))], span),
        };
        self.out.push(Node::Element(paragraph));
    }

    fn end_list(&mut self) {
        if let Some((name, items, span)) = self.list.take() {
            self.out.push(Node::Element(made(
                name,
                [(BODY, Value::Content(items.into_iter().collect()))],
                span,
            )));
        }
    }

    /// The blocks, with their sections made; a heading inside a written
    /// section at its level or a higher one is added to `nested`. The
    /// written sections without a heading are placed where the section
    /// around them is known: in a section, or at the top of the document
    /// (`root`); `unplaced` counts those still waiting.
    fn finish(mut self, nested: &mut Vec<Nested>, root: bool, unplaced: &mut usize) -> Content {
        self.end_paragraph();
        self.end_list();
        let mut out = self.rules;
        out.extend(sections(self.out, nested, root, unplaced));
        out.into_iter().collect()
    }
}

/// A heading inside a written section (`#section[..]`) at the section's
/// level or a higher one, whose section nests in it anyway: its span, its
/// level and the written section's.
pub(super) struct Nested {
    span: Span,
    level: i64,
    within: i64,
}

/// The location a section the document model makes carries until it is
/// located: its kind of making in the bits a location keeps it in, so that
/// it is told from a written one (`#section[..]`) before and after it is
/// located, whatever Select later does to its heading (SPEC §4.2).
fn made_mark() -> Location {
    Location {
        source: folio_component::SourceRef::DETACHED,
        instance: (Made::Section as u64) << 62,
    }
}

/// Whether `element` is a section the document model made from a heading,
/// not one written with `#section[..]`.
pub(crate) fn is_made_section(element: &Element) -> bool {
    is_section(element) && element.location.instance >> 62 == Made::Section as u64
}

/// Whether `element` is a section, made from a heading or written.
fn is_section(element: &Element) -> bool {
    element.name.namespace.is_none() && element.name.name.as_str() == "section"
}

/// Whether a block of the text stage sets a running mark by default as a
/// section (SPEC §7.8): a section the model made from a heading, or a
/// written one that starts with one; a written section without a heading
/// sets none.
pub fn section_sets_mark(block: &crate::text::TextBlock) -> bool {
    block.location.instance >> 62 == Made::Section as u64
        || matches!(
            block.children.first(),
            Some(crate::text::TextFlow::Block(b)) if b.element.namespace.is_none()
                && b.element.name.as_str() == "heading"
        )
}

/// The heading a section's content starts with, if any: directly, or as
/// the start of the section the model made of it, which a written section
/// holds until it is placed.
fn starts_with_heading(element: &Element) -> Option<&Element> {
    let Some(Value::Content(content)) = element.field(BODY) else {
        return None;
    };
    match content
        .nodes()
        .iter()
        .find(|n| !matches!(n, Node::Rule(_)))?
    {
        Node::Element(h) if h.name.namespace.is_none() && h.name.name.as_str() == "heading" => {
            Some(h)
        }
        Node::Element(section) if is_made_section(section) => starts_with_heading(section),
        _ => None,
    }
}

/// Whether `element` is a written section without a heading at its start.
fn is_headless(element: &Element) -> bool {
    is_section(element) && !is_made_section(element) && starts_with_heading(element).is_none()
}

/// Whether `element` is a written section without a heading that no
/// `sections` pass has placed yet: it has no level.
fn is_unplaced(element: &Element) -> bool {
    is_headless(element) && !matches!(element.field("level"), Some(Value::Int(_)))
}

/// Places a written section without a heading at `level`, and then the
/// ones in it that wait for its level (SPEC §4.2): one directly in it, or
/// in a block of it that is no section, is one level deeper. `unplaced`
/// counts the written sections still waiting.
fn place_section(
    element: &mut Element,
    level: i64,
    nested: &mut Vec<Nested>,
    unplaced: &mut usize,
) {
    element.fields.insert("level".into(), Value::Int(level));
    *unplaced = unplaced.saturating_sub(1);
    place_within(element, level, nested, unplaced);
    check_nested(element, nested);
}

/// Whether `value` holds a written section waiting to be placed outside
/// any section in it: read only, so that a block holding none is not
/// copied on the way (#647).
fn waits(value: &Value) -> bool {
    match value {
        Value::Content(content) => content.nodes().iter().any(|node| match node {
            Node::Element(child) => {
                is_unplaced(child)
                    || (!is_section(child) && child.fields.iter().any(|(_, v)| waits(v)))
            }
            _ => false,
        }),
        Value::Array(items) => items.iter().any(waits),
        Value::Dict(dict) => dict.iter().any(|(_, v)| waits(v)),
        _ => false,
    }
}

/// Places the written sections waiting in the fields of `element`, which
/// stands in a section of `level` (0 at the top) and is not one itself.
fn place_within(element: &mut Element, level: i64, nested: &mut Vec<Nested>, unplaced: &mut usize) {
    if *unplaced == 0 {
        return;
    }
    let keys: Vec<EcoString> = element
        .fields
        .iter()
        .filter(|(_, value)| waits(value))
        .map(|(key, _)| key.clone())
        .collect();
    for key in keys {
        element.fields.update(&key, false, |value| {
            place_value(value, level, nested, unplaced);
        });
    }
}

/// [`place_within`] for one value that [`waits`].
fn place_value(value: &mut Value, level: i64, nested: &mut Vec<Nested>, unplaced: &mut usize) {
    match value {
        Value::Content(content) => {
            for child in content.elements_mut() {
                if is_unplaced(child) {
                    place_section(child, level + 1, nested, unplaced);
                } else if !is_section(child) {
                    place_within(child, level, nested, unplaced);
                }
            }
        }
        Value::Array(items) => {
            let waiting: Vec<usize> = items
                .iter()
                .enumerate()
                .filter(|(_, item)| waits(item))
                .map(|(index, _)| index)
                .collect();
            for index in waiting {
                items.update(index, |item| place_value(item, level, nested, unplaced));
            }
        }
        Value::Dict(dict) => {
            let waiting: Vec<EcoString> = dict
                .iter()
                .filter(|(_, item)| waits(item))
                .map(|(key, _)| key.clone())
                .collect();
            for key in waiting {
                dict.update(&key, false, |item| {
                    place_value(item, level, nested, unplaced);
                });
            }
        }
        _ => {}
    }
}

/// Adds to `nested` each section among the blocks of the written section
/// `element` whose heading is of its level or a higher one: one that a
/// heading of its level would have closed. A heading inside another
/// element of it stays in that element, as it would anywhere (SPEC §4.2).
fn check_nested(element: &Element, nested: &mut Vec<Nested>) {
    let (Some(Value::Int(level)), Some(Value::Content(content))) =
        (element.field("level"), element.field(BODY))
    else {
        return;
    };
    for node in content.nodes() {
        let Node::Element(child) = node else { continue };
        if !is_section(child) {
            continue;
        }
        if let (Some(heading), Some(Value::Int(inner))) =
            (starts_with_heading(child), child.field("level"))
            && inner <= level
        {
            nested.push(Nested {
                span: heading.span,
                level: *inner,
                within: *level,
            });
        }
    }
}

/// A section written as `#section[..]` whose content starts with a heading,
/// placed among sections whose innermost open one has level `around` (0 at
/// the top): it takes the level of that heading, and the blocks of that
/// heading's section are its own, so that `#section(class: "two-col")[=
/// Notes ..]` is the section of `= Notes`, ending at its closing bracket
/// (D-1176-1 = B). The sections inside it of its level or a higher one are
/// added to `nested`.
fn adopt(mut element: Element, around: i64, nested: &mut Vec<Nested>) -> (i64, Element) {
    let body: Vec<Node> = match element.field(BODY) {
        Some(Value::Content(content)) => content.nodes().to_vec(),
        _ => Vec::new(),
    };
    // Scoped rules stand ahead of the blocks (`Blocks::finish`).
    let rules = body
        .iter()
        .take_while(|n| matches!(n, Node::Rule(_)))
        .count();
    let opened = match body.get(rules) {
        Some(Node::Element(first)) if is_made_section(first) => {
            match (first.field("level"), first.field(BODY)) {
                (Some(Value::Int(level)), Some(Value::Content(c))) => {
                    Some((*level, c.nodes().to_vec()))
                }
                _ => None,
            }
        }
        _ => None,
    };
    let level = match opened {
        Some((level, heading_section)) => {
            let mut content: Vec<Node> = body[..rules].to_vec();
            content.extend(heading_section);
            content.extend(body[rules + 1..].iter().cloned());
            element
                .fields
                .insert(BODY.into(), Value::Content(content.into_iter().collect()));
            level
        }
        // A heading the model made no section of: its own level.
        None => match starts_with_heading(&element).and_then(|h| h.field("level")) {
            Some(Value::Int(level)) => *level,
            _ => around + 1,
        },
    };
    element.fields.insert("level".into(), Value::Int(level));
    check_nested(&element, nested);
    (level, element)
}

/// Opens a section at each heading, holding it and the blocks after it up
/// to the next heading of the same or a higher level.
fn sections(
    blocks: Vec<Node>,
    nested: &mut Vec<Nested>,
    root: bool,
    unplaced: &mut usize,
) -> Vec<Node> {
    let mut top = Vec::new();
    // The open sections, outermost first: level, content, span.
    let mut open: Vec<(i64, Vec<Node>, Span)> = Vec::new();
    let close = |open: &mut Vec<(i64, Vec<Node>, Span)>, top: &mut Vec<Node>| {
        let (level, content, span) = open.pop().expect("a section is open");
        let section = Node::Element(made(
            "section",
            [
                ("level", Value::Int(level)),
                (BODY, Value::Content(content.into_iter().collect())),
            ],
            span,
        ));
        match open.last_mut() {
            Some((_, parent, _)) => parent.push(section),
            None => top.push(section),
        }
    };
    for node in blocks {
        let around = open.last().map_or(0, |(l, _, _)| *l);
        // The level of the section around a block is known in a section,
        // or at the top of the document; elsewhere, the written sections
        // without a heading in it wait for the `sections` pass that places
        // the element around them (SPEC §4.2).
        let placeable = root || !open.is_empty();
        let node = match node {
            // A written section: it closes the open sections of its level
            // and deeper, as a heading of its level would, and stands in
            // the one around it, which goes on after its closing bracket.
            Node::Element(element) if is_section(&element) && !is_made_section(&element) => {
                let (level, element) = if starts_with_heading(&element).is_some() {
                    adopt(element, around, nested)
                } else if placeable {
                    let mut element = element;
                    place_section(&mut element, around + 1, nested, unplaced);
                    (around + 1, element)
                } else {
                    (around + 1, element)
                };
                while open.last().is_some_and(|(l, _, _)| *l >= level) {
                    close(&mut open, &mut top);
                }
                match open.last_mut() {
                    Some((_, content, _)) => content.push(Node::Element(element)),
                    None => top.push(Node::Element(element)),
                }
                continue;
            }
            Node::Element(mut element) if placeable && *unplaced > 0 => {
                place_within(&mut element, around, nested, unplaced);
                Node::Element(element)
            }
            node => node,
        };
        if let Node::Element(element) = &node
            && element.name.namespace.is_none()
            && element.name.name.as_str() == "heading"
        {
            let level = match element.field("level") {
                Some(Value::Int(level)) => *level,
                _ => 1,
            };
            while open.last().is_some_and(|(l, _, _)| *l >= level) {
                close(&mut open, &mut top);
            }
            let span = element.span;
            let mut node = node;
            // One waiting in the heading's own text is in its section.
            if *unplaced > 0
                && let Node::Element(heading) = &mut node
            {
                place_within(heading, level, nested, unplaced);
            }
            open.push((level, vec![node], span));
            continue;
        }
        match open.last_mut() {
            Some((_, content, _)) => content.push(node),
            None => top.push(node),
        }
    }
    while !open.is_empty() {
        close(&mut open, &mut top);
    }
    top
}

/// A paragraph of the document's own blocks, with `body` as its content and
/// `span` as its span: the same value for the same content after an edit.
/// Finding it reads its text, which evaluation makes anew, once; the value
/// found has its hash cached, so that the sections and queries that hold
/// it hash and compare it without reading the text again (#647).
#[salsa::tracked(returns(ref))]
fn made_paragraph(_db: &dyn Db, body: Content, span: Span) -> Element {
    made("paragraph", [(BODY, Value::Content(body))], span)
}

/// An element that the document model makes: `paragraph`, `section` and
/// the lists.
fn made<'f>(name: &str, fields: impl IntoIterator<Item = (&'f str, Value)>, span: Span) -> Element {
    let location = match name {
        "section" => made_mark(),
        _ => Location::DETACHED,
    };
    Element {
        name: QualifiedName::unqualified(Name::new(name).expect("built-in names are identifiers")),
        kind: ElementKind::Block,
        fields: fields.into_iter().map(|(k, v)| (k.into(), v)).collect(),
        label: None,
        span,
        location,
        origin: Origin::ROOT,
    }
}

/// Gives an element and every element in its content fields their
/// locations, in document order: an element before the elements of its
/// fields, and those in the order of the fields. `outer` is the origin of
/// the element around it ([`Origin::ROOT`] for the root). Records in `uses`
/// what the element and all it holds use ([`super::uses`]).
fn locate(
    db: &dyn Db,
    project: Project,
    locator: &mut Locator,
    uses: &mut Uses,
    element: &mut Element,
    outer: Origin,
) {
    uses.add_element(element);
    let made = made_by(element);
    let (own, inner) = origins(element, outer);
    element.location = locator.locate(element.span, made, own);
    // The blocks of the document and of its sections, made or written,
    // are each located on their own ([`located`]) and taken over where their instances count
    // as they would here; the others are located in place. A block whose
    // instances were counted before, as content inserted in two blocks
    // is, is located twice, on its own and in place: rare, and no dearer
    // than locating it twice.
    let blocks = is_section(element) || is_doc(&element.name);
    let keys: Vec<EcoString> = element
        .fields
        .iter()
        .filter(|(_, value)| matches!(value, Value::Content(_)))
        .map(|(key, _)| key.clone())
        .collect();
    for key in keys {
        element.fields.update(&key, false, |value| {
            if let Value::Content(content) = value
                && content
                    .nodes()
                    .iter()
                    .any(|n| matches!(n, Node::Element(_)))
            {
                for child in content.elements_mut() {
                    if blocks {
                        let block = located(db, project, child.clone(), inner);
                        if locator.adopt(&block.counted) {
                            child.clone_from(&block.element);
                            uses.extend(&block.uses);
                            continue;
                        }
                    }
                    locate(db, project, locator, uses, child, inner);
                }
            }
        });
    }
}

/// The origin of an element inside one whose origin is `outer`, and the
/// origin it gives the elements of its content.
///
/// An evaluated element nests its own origin in `outer`, and gives its
/// content the result. The model makes paragraphs, lists and sections
/// around evaluated content: such an element takes the origin of the first
/// element it holds, the heading of a section, so that one made from an
/// iteration's content is told apart from another iteration's, but passes
/// `outer` on, so that what it holds does not depend on which element
/// comes first.
pub(super) fn origins(element: &Element, outer: Origin) -> (Origin, Origin) {
    match made_by(element) {
        Made::Evaluated => {
            let origin = outer.nested(element.origin);
            (origin, origin)
        }
        _ => (outer.nested(first_origin(element)), outer),
    }
}

/// Calls `f` with every element of the tree under `root` and the origin
/// its location was built from, in document order.
pub(crate) fn visit_origins(root: &Element, f: &mut dyn FnMut(&Element, Origin)) {
    fn walk(element: &Element, outer: Origin, f: &mut dyn FnMut(&Element, Origin)) {
        let (own, inner) = origins(element, outer);
        f(element, own);
        for (_, value) in element.fields.iter() {
            if let Value::Content(content) = value {
                for node in content.nodes() {
                    if let Node::Element(child) = node {
                        walk(child, inner, f);
                    }
                }
            }
        }
    }
    walk(root, Origin::ROOT, f);
}

/// The origin of the first element in an element's body, as evaluation
/// recorded it, or the root's if it holds none.
fn first_origin(element: &Element) -> Origin {
    let Some(Value::Content(body)) = element.field(BODY) else {
        return Origin::ROOT;
    };
    body.nodes()
        .iter()
        .find_map(|node| match node {
            Node::Element(child) => Some(child.origin),
            _ => None,
        })
        .unwrap_or(Origin::ROOT)
}

/// Whether the document model made an element: a paragraph, a list or a
/// section.
pub(super) fn is_model_made(element: &Element) -> bool {
    made_by(element) != Made::Evaluated
}

/// What makes the elements of a name: the document model for its
/// paragraphs, lists and sections, else evaluation.
fn made_by(element: &Element) -> Made {
    let name = &element.name;
    if name.namespace.is_some() {
        return Made::Evaluated;
    }
    match name.name.as_str() {
        "paragraph" => Made::Paragraph,
        "list" | "enum" | "terms" => Made::List,
        // A written section is evaluated content (SPEC §4.2).
        "section" if is_made_section(element) => Made::Section,
        _ => Made::Evaluated,
    }
}

/// The list that holds an item of a built-in kind.
fn list_of(name: &QualifiedName) -> Option<&'static str> {
    if name.namespace.is_some() {
        return None;
    }
    match name.name.as_str() {
        "list-item" => Some("list"),
        "enum-item" => Some("enum"),
        "terms-item" => Some("terms"),
        _ => None,
    }
}

fn is_doc(name: &QualifiedName) -> bool {
    name.namespace.is_none() && name.name.as_str() == "doc"
}

fn doc_name() -> QualifiedName {
    QualifiedName::unqualified(Name::new("doc").expect("built-in names are identifiers"))
}

/// Reports labels that more than one element has: a reference to one could
/// not say which it means.
fn check_labels(db: &dyn Db, root: &Element) {
    struct Walk<'a> {
        db: &'a dyn Db,
        seen: BTreeMap<EcoString, Span>,
        /// Which shared lists and dictionaries hold content (#491).
        content: crate::lint::ContentFinder,
    }
    impl<'a> Walk<'a> {
        fn label(&mut self, label: &EcoString, span: Span) {
            if let Some(first) = self.seen.get(label) {
                diag::report(
                    self.db,
                    Diagnostic::error(span, eco_format!("label `<{label}>` is used twice"))
                        .with_related(*first, "it is first used here")
                        .with_hint("a label names one element, so references can find it"),
                );
            } else {
                self.seen.insert(label.clone(), span);
            }
        }
        fn element(&mut self, element: &Element) {
            if let Some(label) = &element.label {
                self.label(label, element.span);
            }
            for (key, value) in element.fields.iter() {
                // Style values hold no content a document shows (D-735-1).
                if !crate::lint::holds_style_values(element, key) {
                    self.value(value);
                }
            }
        }
        fn value(&mut self, value: &Value) {
            match value {
                Value::Content(content) => {
                    for node in content.nodes() {
                        if let Node::Element(element) = node {
                            self.element(element);
                        }
                    }
                }
                // Without content, a list or dictionary holds no label: it
                // is not walked, as its shared parts could take exponential
                // time.
                Value::Array(_) | Value::Dict(_) if !self.content.holds(value) => {}
                Value::Array(items) => items.iter().for_each(|v| self.value(v)),
                Value::Dict(dict) => dict.iter().for_each(|(_, v)| self.value(v)),
                // The labels of an equation's lines (SPEC §8.1).
                Value::Math(formula) => {
                    for label in formula.labels() {
                        self.label(&label.name, label.span);
                    }
                }
                _ => {}
            }
        }
    }
    let mut walk = Walk {
        db,
        seen: BTreeMap::new(),
        content: crate::lint::ContentFinder::default(),
    };
    walk.element(root);
}

/// Writes an element and the blocks it holds, indented by `depth`.
fn write_element(out: &mut String, element: &Element, depth: usize) {
    let indent = "  ".repeat(depth);
    write!(out, "{indent}{}", element.name).unwrap();
    let mut nested = Vec::new();
    let mut inline = Vec::new();
    for (key, value) in element.fields.iter() {
        match value {
            Value::Content(content) if is_blocks(content) => nested.push((key, content)),
            _ => inline.push((key, value)),
        }
    }
    if !inline.is_empty() {
        out.push('(');
        for (i, (key, value)) in inline.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            write!(out, "{key}: {}", value.repr()).unwrap();
        }
        out.push(')');
    }
    if let Some(label) = &element.label {
        write!(out, " <{label}>").unwrap();
    }
    out.push('\n');
    for (key, content) in nested {
        let mut depth = depth + 1;
        if key != BODY {
            writeln!(out, "{}{key}:", "  ".repeat(depth)).unwrap();
            depth += 1;
        }
        for node in content.nodes() {
            match node {
                Node::Element(element) => write_element(out, element, depth),
                _ => writeln!(out, "{}rule", "  ".repeat(depth)).unwrap(),
            }
        }
    }
}

/// Whether content is a non-empty sequence of blocks.
fn is_blocks(content: &Content) -> bool {
    !content.is_empty()
        && content.nodes().iter().all(|node| match node {
            Node::Element(element) => is_block(element.kind),
            Node::Rule(_) => true,
            _ => false,
        })
}

/// Whether an element is the built-in one of a name.
pub(crate) fn is_builtin_named(element: &Element, name: &str) -> bool {
    element.name.namespace.is_none() && element.name.name.as_str() == name
}
