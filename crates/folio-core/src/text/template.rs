//! Collecting an element shown with a render template (SPEC §5.3), and
//! which instances its slots take.

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{BODY, Location, Name, QualifiedName, Value};
use folio_syntax::Span;

use crate::db::{FileKind, data_file, missing_source, report_read};
use crate::diag::Diagnostic;
use crate::eval::{self, Content, Element, Node};
use crate::image::load_image;
use crate::locate::StyledChildren;
use crate::style::{
    BlockKind, ComputedStyle, Expansion, Piece as TemplatePiece, StyledNode, TemplateBlock,
};
use crate::variants::select::SpaceKind;

use super::builder::Builder;
use super::role::{is_inline, part_node};
use super::types::{CellSpec, TableRole, TextBlock, TextFlow, TextImage, TextSource};
use super::{Anchored, Collector};

impl Collector<'_> {
    /// Collects an element shown with a render template (SPEC §5.3): its
    /// header, a block of the part [`HEADER_PART`], then its body, or its
    /// content where the template has no body, in its own block, which is
    /// open.
    pub(super) fn templated(
        &mut self,
        element: &Element,
        node: &StyledNode,
        expansion: &Expansion,
    ) {
        // The grids of this instance are counted from its first, so that
        // their locations do not depend on what comes before it.
        let grids = std::mem::replace(&mut self.template_grids, 0);
        let placed = std::mem::take(&mut self.placed);
        self.templated_content(element, node, expansion);
        self.template_grids = grids;
        self.placed = placed;
    }

    fn templated_content(&mut self, element: &Element, node: &StyledNode, expansion: &Expansion) {
        if let Some(header) = &expansion.header {
            self.template_block(element, node, &header.block());
        }
        match &expansion.body {
            Some(body) => {
                self.pieces(element, node, body, &node.style);
                // A part shown as a space that the template does not place
                // as blocks (it shows it only in a line, with `field`, or a
                // condition leaves it out) keeps its block after the body,
                // so that no answer space is lost and a hidden part takes
                // its room (SPEC §6.3).
                // In the order of the element's fields.
                let unplaced: Vec<Name> = if self.spaces.is_empty() {
                    Vec::new()
                } else {
                    element
                        .fields
                        .iter()
                        .filter_map(|(key, _)| Name::new(key))
                        .filter(|name| {
                            self.spaces
                                .contains_key(&(element.location, Some(name.clone())))
                        })
                        .filter(|name| !self.placed.contains(&(name.clone(), None)))
                        .collect()
                };
                for name in unplaced {
                    if let Some(eval::Value::Content(content)) = element.field(name.as_str())
                        && self.place(&name)
                    {
                        self.slot(element, node, &name, content);
                    }
                }
            }
            None => self.element_content(element, node),
        }
    }

    /// Collects the pieces of an expanded template into the innermost open
    /// block, whose style is `style`: runs of text, numbers, inline fields
    /// and images become paragraphs, and the other pieces blocks.
    fn pieces(
        &mut self,
        element: &Element,
        node: &StyledNode,
        pieces: &[TemplatePiece],
        style: &ComputedStyle,
    ) {
        let mut builder: Option<Builder> = None;
        let mut anchored = Vec::new();
        for piece in pieces {
            match piece {
                TemplatePiece::Text { text, style } => {
                    let b = builder.get_or_insert_with(|| self.builder());
                    b.push_part(text, style, element.span, TextSource::WHOLE, false);
                }
                TemplatePiece::Counter { style } => {
                    if let Some(number) = self.counter_text(element) {
                        let b = builder.get_or_insert_with(|| self.builder());
                        b.push_part(&number, style, element.span, TextSource::WHOLE, false);
                    }
                }
                TemplatePiece::Field { name, style } => {
                    let Some(eval::Value::Content(content)) = element.field(name.as_str()) else {
                        continue;
                    };
                    // A field in a line shows its content there; one whose
                    // content a space replaced shows nothing in the line,
                    // and its space stands where a `slot` places it, or
                    // after the body.
                    if content.is_empty()
                        && self
                            .spaces
                            .contains_key(&(element.location, Some(name.clone())))
                    {
                        continue;
                    }
                    if !self.place(name) || content.is_empty() {
                        continue;
                    }
                    let Some(part) = part_node(node, name) else {
                        continue;
                    };
                    let mut kids = StyledChildren::new(part);
                    if is_inline(content) {
                        let b = builder.get_or_insert_with(|| self.builder());
                        b.start_field();
                        self.inline(content, style, element.span, &mut kids, b, &mut anchored);
                    } else {
                        self.flush(builder.take(), style, element, &mut anchored);
                        self.slot(element, node, name, content);
                    }
                }
                TemplatePiece::Image {
                    path,
                    width,
                    alt,
                    style,
                    span,
                } => {
                    let image = self.template_image(path, width, alt, style, *span);
                    let b = builder.get_or_insert_with(|| self.builder());
                    b.object_with(style, element, element.location, None, image);
                    b.drawn = b.text.len();
                }
                TemplatePiece::Drawing(drawing) => {
                    let b = builder.get_or_insert_with(|| self.builder());
                    self.template_drawing(element, drawing, b);
                    b.drawn = b.text.len();
                }
                TemplatePiece::Slot {
                    name, only, except, ..
                } => {
                    // A slot is placed once, where it is first; a part of it
                    // that `slot(s, element)` takes is placed there too
                    // (D-478-1).
                    if !self.place_part(name, only.as_ref()) {
                        continue;
                    }
                    self.flush(builder.take(), style, element, &mut anchored);
                    if let Some(eval::Value::Content(content)) = element.field(name.as_str()) {
                        let host = if name.as_str() == BODY {
                            Some(node)
                        } else {
                            part_node(node, name)
                        };
                        match (only, host) {
                            // The instances of one element anywhere in the
                            // slot, each with its styled node.
                            (Some(only), Some(host)) => {
                                let mut found = Vec::new();
                                instances_in(content, host, only, &mut found);
                                // Taken from a part, they stand in a block of
                                // the part, as `slot(s)` sets its content.
                                let part = name.as_str() != BODY;
                                if part {
                                    self.open(&host.style, element, Some(name.clone()));
                                }
                                for (instance, styled) in found {
                                    self.element(&instance, styled);
                                }
                                if part {
                                    self.close();
                                }
                            }
                            (Some(_), None) => {}
                            (None, Some(host)) => {
                                let content = without(content, host, except)
                                    .unwrap_or_else(|| content.clone());
                                self.slot(element, node, name, &content);
                            }
                            (None, None) => self.slot(element, node, name, content),
                        }
                    }
                }
                TemplatePiece::Block(block) => {
                    self.flush(builder.take(), style, element, &mut anchored);
                    self.template_block(element, node, block);
                }
            }
        }
        self.flush(builder, style, element, &mut anchored);
    }

    /// Records that the current template places a content field, and
    /// whether it is the first time: a field placed twice is collected the
    /// first time only.
    fn place(&mut self, name: &Name) -> bool {
        self.place_part(name, None)
    }

    /// [`Self::place`], for the instances of one element in a field that
    /// `slot(s, element)` places (D-478-1).
    fn place_part(&mut self, name: &Name, only: Option<&QualifiedName>) -> bool {
        let key = (name.clone(), only.cloned());
        if self.placed.contains(&key) {
            return false;
        }
        self.placed.push(key);
        true
    }

    /// The number of an element as a template's `counter()` shows it: its
    /// formatted number, or its values as `1.1` would show them where it
    /// has no `numbering`. `None` for an element without a counter.
    pub(super) fn counter_text(&self, element: &Element) -> Option<EcoString> {
        self.resolution.counter_text(element.location)
    }

    /// Adds the pieces of an inline element's template to the paragraph
    /// it stands in: its header's, then its body's. A block a template
    /// makes in a line, such as a row, gives its text only.
    pub(super) fn inline_pieces<'a>(
        &mut self,
        element: &'a Element,
        node: &'a StyledNode,
        pieces: &[TemplatePiece],
        out: &mut Builder,
        anchored: &mut Vec<Anchored<'a>>,
    ) {
        for piece in pieces {
            match piece {
                TemplatePiece::Text { text, style } => {
                    out.push_part(text, style, element.span, TextSource::WHOLE, false);
                }
                TemplatePiece::Counter { style } => {
                    if let Some(number) = self.counter_text(element) {
                        out.push_part(&number, style, element.span, TextSource::WHOLE, false);
                    }
                }
                TemplatePiece::Field { name, style } => {
                    if !self.place(name) {
                        continue;
                    }
                    // Blocks cannot stand in a line: a content field of
                    // blocks is left out of an inline element's template.
                    if let (Some(eval::Value::Content(content)), Some(part)) =
                        (element.field(name.as_str()), part_node(node, name))
                        && is_inline(content)
                    {
                        let mut kids = StyledChildren::new(part);
                        out.start_field();
                        self.inline(content, style, element.span, &mut kids, out, anchored);
                    }
                }
                TemplatePiece::Slot {
                    name,
                    style,
                    only,
                    except,
                } => {
                    // An inline element's template has no `slot(s, element)`:
                    // compiling refuses it (D-478-1).
                    debug_assert!(only.is_none() && except.is_empty());
                    if only.is_some() || !self.place(name) {
                        continue;
                    }
                    let Some(eval::Value::Content(content)) = element.field(name.as_str()) else {
                        continue;
                    };
                    let kids_node = if name.as_str() == BODY {
                        Some(node)
                    } else {
                        part_node(node, name)
                    };
                    if let Some(kids_node) = kids_node
                        && is_inline(content)
                    {
                        let mut kids = StyledChildren::new(kids_node);
                        out.start_field();
                        self.inline(content, style, element.span, &mut kids, out, anchored);
                    }
                }
                TemplatePiece::Image {
                    path,
                    width,
                    alt,
                    style,
                    span,
                } => {
                    let image = self.template_image(path, width, alt, style, *span);
                    out.object_with(style, element, element.location, None, image);
                    out.drawn = out.text.len();
                }
                TemplatePiece::Drawing(drawing) => {
                    self.template_drawing(element, drawing, out);
                    out.drawn = out.text.len();
                }
                TemplatePiece::Block(block) => {
                    self.inline_pieces(element, node, &block.children, out, anchored);
                }
            }
        }
    }

    /// Finishes a paragraph of a template's pieces, if one was started,
    /// and collects the notes and floats anchored in it.
    fn flush<'a>(
        &mut self,
        builder: Option<Builder>,
        style: &ComputedStyle,
        element: &Element,
        anchored: &mut Vec<Anchored<'a>>,
    ) {
        let Some(builder) = builder else {
            return;
        };
        self.finish(builder, style, element);
        for (element, node, note) in std::mem::take(anchored) {
            match note {
                Some(index) => self.note(element, node, index),
                None => self.element(element, node),
            }
        }
    }

    /// Collects the body or a part of an element where a template places
    /// it: the body in the element's block, a part in a block of its own
    /// in the part's style.
    fn slot(&mut self, element: &Element, node: &StyledNode, name: &Name, content: &Content) {
        if name.as_str() == BODY {
            let mut kids = StyledChildren::new(node);
            self.body(content, &node.style, element, node, &mut kids);
            return;
        }
        let Some(part) = part_node(node, name) else {
            return;
        };
        let mut kids = StyledChildren::new(part);
        self.open(&part.style, element, Some(name.clone()));
        self.content(content, &part.style, element, &mut kids);
        self.close();
        // A part shown as answer space has its space where the template
        // places it (SPEC §6.3).
        if let Some(space) = self
            .spaces
            .get(&(element.location, Some(name.clone())))
            .copied()
        {
            self.space(space, element);
        }
    }

    /// Collects a block of a template: a row or grid as a grid of cells
    /// (SPEC §7.4), the others as blocks of their part.
    pub(super) fn template_block(
        &mut self,
        element: &Element,
        node: &StyledNode,
        block: &TemplateBlock,
    ) {
        // One whose space `hidden` or `space` keeps is found by a location
        // of its own; Select left it empty (SPEC §6.3, D-880-1).
        if let Some(space) = block.space {
            let location = space.location(element.location);
            self.template_block_at(element, node, block, location);
            // An emptied grid lays out no cells; the grid it measures does.
            if let Some(parent) = self.blocks.last_mut()
                && let Some(TextFlow::Block(kept)) = parent.children.make_mut().last_mut()
            {
                if matches!(kept.table, Some(TableRole::Grid { .. })) {
                    kept.table = None;
                }
                // A hidden block draws nothing, by `visibility` too.
                if space.kind == SpaceKind::Hidden {
                    kept.backdrop = None;
                }
            }
            let key = (location, Name::new(block.kind.part()));
            if let Some(space) = self.spaces.get(&key).copied() {
                self.space(space, element);
            }
            return;
        }
        // Layout lays a grid out by its location, so each grid of an
        // instance has one of its own, made from the instance's; so does
        // each cell, so that PDF's structure tells the cells' boxes apart
        // and tags each one's content in its own cell (SPEC §11.1).
        let location = if block.kind.is_grid() || matches!(block.kind, BlockKind::Cell) {
            self.template_grids += 1;
            Location {
                source: element.location.source,
                instance: element.location.instance
                    ^ 0x9e37_79b9_7f4a_7c15_u64.wrapping_mul(self.template_grids),
            }
        } else {
            element.location
        };
        self.template_block_at(element, node, block, location);
    }

    /// [`Self::template_block`], for the block at `location`.
    pub(super) fn template_block_at(
        &mut self,
        element: &Element,
        node: &StyledNode,
        block: &TemplateBlock,
        location: Location,
    ) {
        let table = match block.kind {
            BlockKind::Row | BlockKind::Grid => Some(TableRole::Grid {
                header_rows: 0,
                layout: false,
            }),
            BlockKind::Cell => Some(TableRole::Cell(CellSpec {
                colspan: 1,
                rowspan: 1,
                column: None,
                row: None,
            })),
            _ => None,
        };
        let backdrop = self.background_grid(element, &block.style);
        self.blocks.push(TextBlock {
            style: block.style.clone(),
            span: element.span,
            location,
            element: element.name.clone(),
            part: Name::new(block.kind.part()),
            children: EcoVec::new(),
            table,
            number: None,
            float: false,
            margin: false,
            note: false,
            template_header: block.kind == BlockKind::Header,
            backdrop,
            areas: None,
            run_in: None,
        });
        self.pieces(element, node, &block.children, &block.style);
        self.close();
    }

    /// The image a template's `image(..)` names, read; `None`, with an
    /// error at the primitive, for a file that is missing or not an image
    /// Folio reads.
    fn template_image(
        &mut self,
        path: &str,
        width: &Value,
        alt: &Option<EcoString>,
        style: &ComputedStyle,
        span: Span,
    ) -> Option<TextImage> {
        // Reported once per primitive, however many elements it shows in,
        // and only where Folio lays the build out.
        let report = |this: &mut Self, message: EcoString, error: bool| {
            if this.laid_out {
                let diagnostic = if error {
                    Diagnostic::error(span, message.clone())
                } else {
                    Diagnostic::warning(span, message.clone()).with_hint(
                        "convert the text to paths (outlines) in the program that made the image",
                    )
                };
                this.report_once(eco_format!("template-image:{span:?}:{message}"), diagnostic);
            }
        };
        let Some(project_path) = crate::project::ProjectPath::new(path) else {
            report(
                self,
                eco_format!("`{path}` is not a path in the project"),
                true,
            );
            return None;
        };
        // Recorded as an `image` element's file is, so that no build of the
        // same run writes over it.
        report_read(self.db, project_path.clone(), FileKind::Image);
        let Some(file) = data_file(self.db, self.project, project_path.clone()) else {
            // A file the host found but could not take, an output among
            // them: say why, as an `image` element does.
            if self.project.unreadable(self.db).contains_key(&project_path) {
                let (message, hint) = missing_source(self.db, self.project, &project_path);
                let mut diagnostic = Diagnostic::error(span, message.clone());
                if let Some(hint) = hint {
                    diagnostic = diagnostic.with_hint(hint);
                }
                self.report_once(eco_format!("template-image:{span:?}:{message}"), diagnostic);
                return None;
            }
            report(self, eco_format!("the image `{path}` does not exist"), true);
            return None;
        };
        match load_image(self.db, file) {
            Ok(loaded) => Some(TextImage {
                loaded: self.coloured(loaded, style),
                width: width.clone(),
                alt: alt.clone(),
                // A template's image fills its box, at its own shape.
                fit: std::array::from_fn(|_| Value::Auto),
                camera: false,
            }),
            Err(message) => {
                report(self, message.clone(), true);
                None
            }
        }
    }

    /// The paragraph of the markers waiting for one, beside a display: in
    /// no block, as a display's block holds no paragraphs, and the content
    /// of the innermost marker's element, in its style, whose number it is
    /// (SPEC §4.5, D-326-1). `None` when no marker waits.
    pub(super) fn lead(&mut self) -> Option<usize> {
        let owner = self.markers.last()?;
        let (style, span, location) = (owner.style.clone(), owner.span, owner.location);
        let builder = self.builder();
        let blocks = std::mem::take(&mut self.blocks);
        let index = self.pending.len();
        self.finish_as(builder, &style, span, location);
        self.blocks = blocks;
        (self.pending.len() > index).then_some(index)
    }
}

/// Whether the template an element is shown with places the instances of
/// `element` with `slot(s, element)` itself: those inside it are its.
pub(crate) fn takes(node: &StyledNode, element: &QualifiedName) -> bool {
    fn walk(pieces: &[TemplatePiece], element: &QualifiedName) -> bool {
        pieces.iter().any(|piece| match piece {
            TemplatePiece::Slot { only: Some(e), .. } => e == element,
            TemplatePiece::Block(block) => walk(&block.children, element),
            _ => false,
        })
    }
    node.template.as_ref().is_some_and(|t| {
        t.header.iter().any(|h| walk(&h.items, element))
            || t.body.as_ref().is_some_and(|b| walk(b, element))
    })
}

/// The instances of `only` anywhere in `content`, whose styled nodes are
/// the children of `host`, each with its styled node, in document order:
/// what `slot(s, element)` places (D-478-1). An instance's own content is
/// not searched further, nor that of an element whose own template places
/// the instances of `only` itself.
pub(super) fn instances_in<'a>(
    content: &'a Content,
    host: &'a StyledNode,
    only: &QualifiedName,
    out: &mut Vec<(Element, &'a StyledNode)>,
) {
    let mut kids = StyledChildren::new(host);
    for node in content.nodes() {
        let Node::Element(element) = node else {
            continue;
        };
        let Some(styled) = kids.element(element) else {
            continue;
        };
        if element.name == *only {
            out.push((element.clone(), styled));
            continue;
        }
        if takes(styled, only) {
            continue;
        }
        for (key, value) in element.fields.iter() {
            let eval::Value::Content(inner) = value else {
                continue;
            };
            let inner_host = if key.as_str() == BODY {
                Some(styled)
            } else {
                Name::new(key).and_then(|name| part_node(styled, &name))
            };
            if let Some(inner_host) = inner_host {
                instances_in(inner, inner_host, only, out);
            }
        }
    }
}

/// `content`, whose styled nodes are the children of `host`, without the
/// instances of the elements in `except` anywhere in it, which another
/// `slot(s, element)` of the template places (D-478-1): not those inside
/// an element whose own template places them. Elements that hold one are
/// copied with it left out; their locations stay, so their styled nodes
/// still pair with them. The spaces around what is left out collapse.
/// `None` when nothing is left out.
pub(super) fn without(
    content: &Content,
    host: &StyledNode,
    except: &[QualifiedName],
) -> Option<Content> {
    if except.is_empty() {
        return None;
    }
    let mut kids = StyledChildren::new(host);
    let mut changed = false;
    let mut out: Vec<Node> = Vec::with_capacity(content.len());
    for node in content.nodes() {
        let node = match node {
            Node::Element(e) if except.contains(&e.name) => {
                changed = true;
                continue;
            }
            Node::Element(e) => {
                let Some(styled) = kids.element(e) else {
                    out.push(node.clone());
                    continue;
                };
                let keep: Vec<QualifiedName> = except
                    .iter()
                    .filter(|x| !takes(styled, x))
                    .cloned()
                    .collect();
                let mut copy: Option<Element> = None;
                for (key, value) in e.fields.iter() {
                    let eval::Value::Content(inner) = value else {
                        continue;
                    };
                    let inner_host = if key.as_str() == BODY {
                        Some(styled)
                    } else {
                        Name::new(key).and_then(|name| part_node(styled, &name))
                    };
                    let Some(inner_host) = inner_host else {
                        continue;
                    };
                    if let Some(stripped) = without(inner, inner_host, &keep) {
                        copy.get_or_insert_with(|| e.clone())
                            .fields
                            .insert(key.clone(), eval::Value::Content(stripped));
                    }
                }
                match copy {
                    Some(copy) => {
                        changed = true;
                        Node::Element(copy)
                    }
                    None => node.clone(),
                }
            }
            other => other.clone(),
        };
        let space = matches!(node, Node::Space(_));
        if space && matches!(out.last(), None | Some(Node::Space(_))) {
            continue;
        }
        out.push(node);
    }
    if !changed {
        return None;
    }
    while matches!(out.last(), Some(Node::Space(_))) {
        out.pop();
    }
    Some(out.into_iter().collect())
}
