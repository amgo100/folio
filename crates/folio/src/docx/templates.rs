//! Render templates and components' own output (SPEC §5.3, §11.2, §3.5):
//! the output a component gives for the instances it maps to DOCX itself,
//! and the generic export of the templates others are shown with.
//!
//! The generic export goes by the template's Office class (§5.3's table),
//! as the target mappings record it, and by the pieces its expansion
//! makes, as the text stage collects them:
//!
//! - **Block properties only**: the element's text in the style its
//!   `export-name` names (a variant of `Normal` without one), with the
//!   borders, padding and background of its innermost framed block, its
//!   own or a part's such as a `box`, as the style's frame and fill
//!   ([`frame`]).
//! - **A header and a body**: a one-cell table, the header its first row
//!   (not a repeated header row, as layout sets it once) and the rest the
//!   row below, framed as the element's box is: its borders the table's,
//!   its padding the cell margins and its background the cells' fill, in
//!   a table style named by its `export-name`, each cell's own margins
//!   keeping the padding above the header and below the body only, and
//!   the space between them the greater of the two that meet there, as in
//!   Folio's layout (#1241); the header's own borders, background and
//!   padding are its cell's, formatted directly, and its paragraphs are
//!   kept with the next, so that Word keeps the header row on the page of
//!   the body's first line ([`super::tables::framed`]). A header that
//!   hiding emptied is none.
//! - **A `grid` or `row`**: a table, as a `grid` element's (SPEC §7.4),
//!   wherever the template places it; a `rule` a paragraph with a rule
//!   below it.
//! - **`badge`, `strong`, `emph`, `field` and `counter`**: runs in the
//!   formatting their style gives, as any inline text's.
//! - **Graphic primitives**, and layouts nested in another's cell, which
//!   Word's tables could only approximate: a picture of the element as
//!   Folio lays it out (SVG with a PNG fallback), its slices across pages
//!   one below the other, described by its `alt`, else its text, and
//!   followed by the footnotes anchored in it. Nested layouts warn with `mapping-fallback`.
//!
//! An instance a component maps to DOCX itself but gives no output for is
//! written as its declared fallback would write it (SPEC §3.5,
//! [`fallbacks`]): its component sets it through its styles, such as the
//! exam's `@target docx` rules, and its template exports by its class.

use std::collections::{HashMap, HashSet};

use ecow::EcoString;
use folio_component::{
    Abs, ExportBlock, ExportClass, ExportInline, Location, Mapping, Name, QualifiedName, Value,
};
use folio_core::diag::{self, Diagnostic};
use folio_core::layout::BlockBox;
use folio_core::style::OfficeClass;
use folio_core::text::{TableRole, TextBlock, TextFlow, TextImage};
use folio_ooxml::docx::{
    Border, FrameSide, Inline, ParagraphBorders, ParagraphFormat, Run, RunFormat,
};
use folio_ooxml::provenance::ProvenanceId;
use folio_ooxml::theme::Rgb;
use folio_syntax::Span;

use super::Cx;
use super::body::{Draft, Item};
use super::styles::{Framed, twips};

/// What the export of templates keeps track of while a document is
/// written.
#[derive(Debug, Default)]
pub(super) struct State {
    /// The `alt` of each element instance that has one, read from the
    /// document tree when the first picture is described.
    alts: Option<HashMap<Location, EcoString>>,
    /// The elements whose fallback to a picture has been reported.
    warned: HashSet<QualifiedName>,
    /// The elements whose dashed frame has been reported.
    dashed: HashSet<QualifiedName>,
    /// The blocks whose frame or fill does not go round all they hold,
    /// which the export report lists once each ([`frame`]).
    unframed: HashSet<(Location, Option<Name>)>,
    /// The elements whose square corners in Word have been reported
    /// ([`super::rounded`]).
    pub(super) rounded: HashSet<QualifiedName>,
}

/// The paragraph style a component's output without text of its own, such
/// as a picture, takes in `owner`, as the text stage's paragraphs take
/// theirs (the style mapping's choice).
fn paragraph_style(cx: &mut Cx<'_>, owner: &TextBlock) -> String {
    cx.paragraph_style(&owner.style)
}

/// Writes a component's output for an instance, in place of its content.
pub(super) fn export_blocks<'a>(cx: &mut Cx<'a>, blocks: &[ExportBlock], owner: &'a TextBlock) {
    for block in blocks {
        match block {
            ExportBlock::Paragraph(inlines) => {
                let provenance = cx.id(owner.span, owner.location);
                let mut items = Vec::new();
                inline_items(cx, inlines, &RunFormat::default(), provenance, &mut items);
                // A paragraph that shows nothing is not written, as the
                // text stage writes none.
                if items.is_empty() {
                    continue;
                }
                let style = cx.text_style(&owner.style);
                cx.drafts.push(Draft {
                    style,
                    format: ParagraphFormat::default(),
                    items,
                });
            }
            ExportBlock::List { numbered, items } => {
                for (n, item) in items.iter().enumerate() {
                    let marker = match numbered {
                        true => format!("{}.\t", n + 1),
                        false => "•\t".to_owned(),
                    };
                    let first = cx.drafts.len();
                    let place = cx.place;
                    cx.place.deeper();
                    let indent = cx.place.indent(false).unwrap_or(0);
                    export_blocks(cx, item, owner);
                    cx.place = place;
                    // A nested list's items keep their own, deeper indent.
                    for draft in &mut cx.drafts[first..] {
                        draft.format.indent_start.get_or_insert(indent);
                    }
                    let provenance = cx.id(owner.span, owner.location);
                    // An item that shows nothing keeps its marker.
                    if cx.drafts.len() == first {
                        let style = cx.text_style(&owner.style);
                        cx.drafts.push(Draft {
                            style,
                            format: ParagraphFormat {
                                indent_start: Some(indent),
                                ..ParagraphFormat::default()
                            },
                            items: Vec::new(),
                        });
                    }
                    if let Some(draft) = cx.drafts.get_mut(first) {
                        draft
                            .items
                            .insert(0, Item::Inline(Inline::Run(Run::new(&marker, provenance))));
                    }
                }
            }
            ExportBlock::Table { rows, .. } => {
                cx.warn_once(
                    "table",
                    owner.span,
                    "Word gets a table's cells as paragraphs, row by row, until it gets tables",
                );
                for cell in rows.iter().flatten() {
                    export_blocks(cx, cell, owner);
                }
            }
            ExportBlock::Image { image, alt } => {
                // Read and checked as a document's own image is.
                let Ok(loaded) = folio_core::image::read_image(image.bytes().clone()) else {
                    cx.warn_once(
                        "export-image",
                        owner.span,
                        "an image a component gives for Word cannot be read, so it is left out",
                    );
                    continue;
                };
                let image = TextImage {
                    loaded,
                    width: Value::Auto,
                    alt: Some(alt.clone()),
                    fit: std::array::from_fn(|_| Value::Auto),
                };
                let provenance = cx.id(owner.span, owner.location);
                let line = cx.width;
                if let Some(picture) = cx.render.picture(&image, line, provenance) {
                    let style = paragraph_style(cx, owner);
                    cx.drafts.push(Draft {
                        style,
                        format: ParagraphFormat::default(),
                        items: vec![Item::Inline(Inline::Picture(picture))],
                    });
                }
            }
            ExportBlock::Part(name) => {
                let own = name.as_str() == folio_component::BODY;
                for child in &owner.children {
                    match child {
                        TextFlow::Block(part)
                            if part.part.as_ref() == Some(name) || (own && part.part.is_none()) =>
                        {
                            cx.block(part);
                        }
                        TextFlow::Paragraph(index) if own => {
                            cx.text(*index);
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
}

/// The runs of a component's inline output.
fn inline_items(
    cx: &mut Cx<'_>,
    inlines: &[ExportInline],
    format: &RunFormat,
    provenance: ProvenanceId,
    items: &mut Vec<Item>,
) {
    for inline in inlines {
        match inline {
            ExportInline::Text(text) if !text.is_empty() => {
                cx.push_run(items, text.to_string(), format.clone(), provenance);
            }
            ExportInline::Strong(inner) => {
                let format = RunFormat {
                    bold: Some(true),
                    ..format.clone()
                };
                inline_items(cx, inner, &format, provenance, items);
            }
            ExportInline::Emph(inner) => {
                let format = RunFormat {
                    italic: Some(true),
                    ..format.clone()
                };
                inline_items(cx, inner, &format, provenance, items);
            }
            ExportInline::LineBreak => {
                cx.push_run(items, "\n".into(), format.clone(), provenance);
            }
            _ => {}
        }
    }
}

/// Writes an element's own block by the generic export of the template it
/// is shown with, where that export is not its text: a picture for
/// graphic primitives and nested layouts, a one-cell table for a header
/// and a body. Returns whether it wrote the block; the caller writes it as
/// any other block otherwise, its template's grids and rules through
/// [`part`].
pub(super) fn export<'a>(cx: &mut Cx<'a>, block: &'a TextBlock) -> Option<Exported> {
    let class = match cx.mapping(&block.location) {
        Some(Mapping::Template(class)) => Some(class),
        // An element the core defines, which has no mapping: its
        // template's pieces tell how it exports.
        None => None,
        Some(_) => return None,
    };
    if class == Some(ExportClass::Graphic) {
        // The table's own export of graphic primitives (SPEC §5.3), not a
        // fallback: the export report says its text is in the picture.
        let provenance = cx.id(block.span, block.location);
        cx.omitted.push(folio_ooxml::docx::Omitted {
            property: "template".into(),
            element: block.element.to_string(),
            at: Some(provenance),
        });
        picture(cx, block);
        return Some(Exported::Picture);
    }
    if nested(block, block.span, false) {
        if cx.templates.warned.insert(block.element.clone()) {
            diag::report(
                cx.db,
                Diagnostic::warning(
                    block.span,
                    EcoString::from(format!(
                        "`{}` is exported to DOCX as a picture: its render template nests a \
                         layout in another's cell, which the generic export does not write as \
                         tables",
                        block.element
                    )),
                )
                .with_code("mapping-fallback")
                .with_hint(
                    "a template whose rows and grids do not nest exports as tables (SPEC §5.3); \
                     this is said once for the instances of the element",
                ),
            );
        }
        let provenance = cx.id(block.span, block.location);
        cx.omitted.push(folio_ooxml::docx::Omitted {
            property: "template".into(),
            element: block.element.to_string(),
            at: Some(provenance),
        });
        picture(cx, block);
        return Some(Exported::Picture);
    }
    // Only a template of a header and a body has a header to frame: in
    // others, a part of that name is a content field the template places.
    // A header that hiding emptied is none.
    if class == Some(ExportClass::Grid) {
        // A table's look is its grid's: the element's own frame and fill
        // around it are not written.
        let boxed = BlockBox::for_office(&block.style, cx.props, block.span);
        let sides = [
            &boxed.border.top,
            &boxed.border.left,
            &boxed.border.bottom,
            &boxed.border.right,
        ];
        let provenance = cx.id(block.span, block.location);
        for (property, lost) in [
            ("border", sides.iter().any(|s| s.is_some())),
            ("background", boxed.background.is_some()),
        ] {
            if lost {
                cx.omitted.push(folio_ooxml::docx::Omitted {
                    property: property.into(),
                    element: block.element.to_string(),
                    at: Some(provenance),
                });
            }
        }
    }
    if class != Some(ExportClass::HeaderBody) {
        return None;
    }
    let header = template_header(block).filter(|h| !h.children.is_empty())?;
    // A rounded element in text boxes of its own: its header in its tab's
    // box, the rest in its own ([`super::rounded`]).
    if cx.framing.contains(&block.location) {
        cx.block(header);
        cx.framed_mid.insert(block.location, cx.drafts.len());
        body(cx, block);
        return Some(Exported::Table);
    }
    // A float in a table's cell stays in the flow.
    cx.render.floats.open += 1;
    super::tables::framed(cx, block, Some(header));
    cx.render.floats.open -= 1;
    Some(Exported::Table)
}

/// How [`export`] wrote an element's block.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub(super) enum Exported {
    /// As a picture of it, which shows all it holds.
    Picture,
    /// As a one-cell table of what its template places.
    Table,
}

/// The frame and fill of the paragraphs written now, as an element shown
/// without a template and a template of block properties only export them
/// (SPEC §5.3, §11.2): the borders, padding and background of the
/// innermost block around them that has a border or a background and is
/// the block of such an element or of a part its template makes (such as a
/// `box`), which go into the paragraphs' style. Word draws one frame
/// around consecutive paragraphs that have the same, and none around
/// another: the blocks around that one, and those around a table, are in
/// the export report as left out there (#1732).
///
/// Returns that frame, for the paragraphs' [`super::styles::Flow`].
pub(super) fn frame(cx: &mut Cx<'_>, format: &mut ParagraphFormat) -> Option<Framed> {
    frame_of(cx, Some(format), None)
}

/// Notes that what is written now, such as an answer space's lines, takes
/// no frame or fill of the blocks around it but `drawn`, whose own it is
/// written in, for the export report.
pub(super) fn unframed(cx: &mut Cx<'_>, drawn: Option<&TextBlock>) {
    let _ = frame_of(cx, None, drawn);
}

/// The frame `borders` and `fill` of `block`, the one at `at` in
/// [`Cx::enclosing`]; none where it has neither.
pub(super) fn framed(
    cx: &Cx<'_>,
    at: usize,
    borders: ParagraphBorders,
    fill: Option<Rgb>,
) -> Option<Framed> {
    if borders == ParagraphBorders::default() && fill.is_none() {
        return None;
    }
    let block = *cx.enclosing.get(at)?;
    let inset = super::body::block_box(cx.props, block).inset();
    Some(Framed {
        block: at,
        borders,
        fill,
        holds: (inset.top > Abs::zero(), inset.bottom > Abs::zero()),
        span: block.span,
        location: block.location,
        element: block.element.to_string(),
    })
}

/// [`frame`], or [`unframed`] without a `format`.
fn frame_of(
    cx: &mut Cx<'_>,
    mut format: Option<&mut ParagraphFormat>,
    drawn: Option<&TextBlock>,
) -> Option<Framed> {
    let mut found = None;
    let props = cx.props;
    let mut dashed = None;
    let mut lost = Vec::new();
    // What is out of the flow is out of the frames around its anchor.
    let floor = cx.frame_floor.min(cx.enclosing.len());
    for (i, block) in cx.enclosing.iter().enumerate().skip(floor).rev() {
        // A run-in element's box is an inline element's.
        if block.run_in.is_some() || drawn.is_some_and(|d| std::ptr::eq(d, *block)) {
            continue;
        }
        // A table's cell, and an element exported as a table or a
        // picture, stand on their own: no frame around them reaches in.
        if block.table.is_some() {
            format = None;
            continue;
        }
        if block.part.is_none() && !framed_as_block(cx, block) {
            format = None;
            continue;
        }
        // A rule is drawn, not a frame.
        if block.part.as_ref().is_some_and(|p| p.as_str() == "rule") {
            continue;
        }
        // The element the block is, or whose part it is.
        let Some(element) = cx.enclosing[..=i]
            .iter()
            .rev()
            .find(|b| b.part.is_none() && b.span == block.span)
        else {
            continue;
        };
        // A rounded element in a text box of its own, which draws its
        // frame and fill, or in a table with them drawn behind it
        // ([`super::rounded`]).
        // A part inside a cell of an element written as a table of its
        // header and body, such as a header row's `box(..)`, draws its own
        // frame and fill there (#1689), rounded element or not; the
        // header's are its cell's.
        let in_cell = block.part.is_some()
            && !std::ptr::eq(*block, *element)
            && !is_header(block, element.span)
            && matches!(
                cx.mapping(&element.location),
                Some(Mapping::Template(ExportClass::HeaderBody))
            );
        if !in_cell
            && (cx.framing.contains(&element.location) || cx.behind.contains(&element.location))
        {
            format = None;
            continue;
        }
        // A `box` beside the grids and slots of a template that is more
        // than one block frames its own paragraphs, as an exam question's
        // total stands over a rule (D-1343-1).
        let own_box = matches!(cx.mapping(&element.location), Some(Mapping::Template(_)))
            && block.part.as_ref().is_some_and(|p| p.as_str() == "box");
        if !framed_as_block(cx, element) && !in_cell && !own_box {
            continue;
        }
        let boxed = BlockBox::for_office(&block.style, props, block.span);
        let side = |stroke: &Option<folio_component::Stroke>, padding: Abs| {
            stroke.as_ref().map(|stroke| {
                let folio_component::Paint::Solid(color) = &stroke.paint;
                FrameSide {
                    border: Border {
                        width: (stroke.thickness.to_pt() * 8.0).round().clamp(2.0, 96.0) as u32,
                        color: Rgb(color.r, color.g, color.b),
                    },
                    space: padding.to_pt().round().clamp(0.0, 31.0) as u32,
                }
            })
        };
        let fill = boxed.background.as_ref().map(|paint| {
            let folio_component::Paint::Solid(color) = paint;
            Rgb(color.r, color.g, color.b)
        });
        // Word shades a paragraph only as far as its borders, so a filled
        // box's padding on a side without a border is a hairline in the
        // fill's colour, as far from the text less its own width, that
        // the fill reaches, as Folio draws the box: not a strip as tall as
        // the text (#1074).
        // A backdrop of rectangles along the box's edges is its borders
        // ([`super::backdrop::edges`]), each as far from the text as the
        // rectangle's inner side.
        let edges = match block.part {
            None => super::backdrop::edges(cx, block).unwrap_or_default(),
            Some(_) => Default::default(),
        };
        let edge = |edge: super::backdrop::Edge, padding: Abs| {
            edge.map(|(thickness, color)| FrameSide {
                border: Border {
                    width: (thickness.to_pt() * 8.0).round() as u32,
                    color,
                },
                space: (padding - thickness).to_pt().round().clamp(0.0, 31.0) as u32,
            })
        };
        let padded = |stroke: &Option<folio_component::Stroke>, padding: Abs, e| {
            side(stroke, padding)
                .or_else(|| edge(e, padding))
                .or_else(|| padding_side(fill, padding))
        };
        let [top, left, bottom, right] = edges;
        // Drawn by shapes behind the text ([`super::framing`]): its sides
        // only hold the text off, whatever their padding, border or not.
        let behind = block.part.is_none() && cx.drawn.contains(&block.location);
        let padded = |stroke: &Option<folio_component::Stroke>, padding: Abs, e| match behind {
            true => super::framing::side(stroke, padding, fill),
            false => padded(stroke, padding, e),
        };
        let borders = ParagraphBorders {
            top: padded(&boxed.border.top, boxed.padding.top, top),
            left: padded(&boxed.border.left, boxed.padding.left, left),
            bottom: padded(&boxed.border.bottom, boxed.padding.bottom, bottom),
            right: padded(&boxed.border.right, boxed.padding.right, right),
            behind,
            held_top: false,
            below_top: 0,
        };
        if borders == ParagraphBorders::default() && fill.is_none() {
            continue;
        }
        // Its shapes stand behind all it holds, a table too.
        if behind && format.is_none() {
            continue;
        }
        // An element whose backdrop Word anchors has its background at
        // the back of the backdrop's group, which Word would draw below
        // shading; its padding's hairlines keep the frame's geometry.
        let anchored = block.part.is_none() && cx.backgrounds.contains(&block.location);
        let Some(format) = format.take() else {
            let bordered = boxed.border != Default::default() || edges.iter().any(|e| e.is_some());
            lost.push((*block, bordered, fill.is_some() && !anchored));
            continue;
        };
        // A paragraph's border is a solid line.
        let sides = [
            &boxed.border.top,
            &boxed.border.left,
            &boxed.border.bottom,
            &boxed.border.right,
        ];
        if !behind
            && sides
                .iter()
                .any(|s| s.as_ref().is_some_and(|s| s.dash.is_some()))
        {
            dashed = Some((element.element.clone(), block.element.to_string()));
        }
        if borders != ParagraphBorders::default() {
            format.borders = Some(borders);
        }
        if fill.is_some() && !anchored {
            format.shading = Some(fill);
        }
        found = framed(cx, i, borders, fill.filter(|_| !anchored));
    }
    for (block, border, background) in lost {
        if !(cx.templates.unframed).insert((block.location, block.part.clone())) {
            continue;
        }
        let at = cx.id(block.span, block.location);
        for (property, lost) in [("border", border), ("background", background)] {
            if lost {
                cx.omitted.push(folio_ooxml::docx::Omitted {
                    property: property.into(),
                    element: block.element.to_string(),
                    at: Some(at),
                });
            }
        }
    }
    // Once an element.
    if let Some((name, element)) = dashed
        && cx.templates.dashed.insert(name)
    {
        cx.omitted.push(folio_ooxml::docx::Omitted {
            property: "border-style".into(),
            element,
            at: None,
        });
    }
    found
}

/// Indents every paragraph whose own start indent (a list's, a nested
/// item's) stands in for its framed style's by that style's frame too:
/// Word takes a paragraph's `w:left` for its style's, so the style's
/// inset by its frame ([`folio_ooxml::docx::ParagraphBorders::inset`])
/// would be lost and the frame stand out of Folio's box (#1100).
pub(super) fn inset_direct_indents(docx: &mut folio_ooxml::docx::Docx) {
    let styles: HashMap<&str, &folio_ooxml::docx::ParagraphStyle> =
        docx.styles.iter().map(|s| (s.id.as_str(), s)).collect();
    // The frame a style has, its own or the nearest base's.
    fn frame(
        styles: &HashMap<&str, &folio_ooxml::docx::ParagraphStyle>,
        id: &str,
    ) -> Option<ParagraphBorders> {
        let mut id = id;
        for _ in 0..styles.len() {
            let style = styles.get(id)?;
            if let Some(borders) = style.paragraph.borders {
                return Some(borders);
            }
            id = style.based_on.as_deref()?;
        }
        None
    }
    // How much further in from the end than its frame's side a style
    // stands, beside a frame it would join (#1740).
    fn shift(
        styles: &HashMap<&str, &folio_ooxml::docx::ParagraphStyle>,
        id: &str,
        right: i32,
    ) -> i32 {
        let mut id = id;
        for _ in 0..styles.len() {
            let Some(style) = styles.get(id) else {
                return 0;
            };
            match (style.paragraph.borders, style.paragraph.indent_end) {
                (Some(_), end) => return end.unwrap_or(0),
                (None, Some(end)) => return end - right,
                (None, None) => {}
            }
            let Some(base) = style.based_on.as_deref() else {
                return 0;
            };
            id = base;
        }
        0
    }
    let mut each = |paragraph: &mut folio_ooxml::docx::Paragraph, _| {
        if paragraph.format.borders.is_some() {
            return;
        }
        let Some(borders) = frame(&styles, &paragraph.style) else {
            return;
        };
        let (left, right) = borders.inset();
        if let Some(indent) = &mut paragraph.format.indent_start {
            *indent += left;
        }
        // A fitted block's indent from the end (D-1632-1).
        if let Some(indent) = &mut paragraph.format.indent_end {
            *indent += right + shift(&styles, &paragraph.style, right);
        }
    };
    folio_ooxml::docx::paragraphs_mut(&mut docx.body, &mut each);
    for note in &mut docx.footnotes {
        folio_ooxml::docx::paragraphs_mut(&mut note.blocks, &mut each);
    }
}

/// The thinnest border Word draws, in eighths of a point.
const HAIRLINE: u32 = 2;

/// The side of a frame filled with `fill` that has `padding` but no
/// border: Word shades a paragraph only as far as its borders, so the
/// padding is a hairline in the fill's colour, as far from the text less
/// its own width, which the fill reaches, as Folio draws the box (#1074,
/// #1085). None without a fill, or for padding under three quarters of
/// a point, whose space would round to none.
pub(super) fn padding_side(fill: Option<Rgb>, padding: Abs) -> Option<FrameSide> {
    let color = fill?;
    let space = (padding.to_pt() - f64::from(HAIRLINE) / 8.0).round();
    (space >= 1.0).then(|| FrameSide {
        border: Border {
            width: HAIRLINE,
            color,
        },
        space: space.min(31.0) as u32,
    })
}

/// Whether an element's frame is written whole as Word borders: as a
/// one-cell table's, for a template of a header and a body
/// ([`super::tables::framed`]), or as its paragraphs' ([`frame`]), for one
/// of block properties only whose blocks inside frame or fill none of
/// their own, as Word frames a paragraph by its innermost frame alone.
pub(super) fn bordered(cx: &Cx<'_>, element: &TextBlock) -> bool {
    fn framed_inside(cx: &Cx<'_>, block: &TextBlock) -> bool {
        block.children.iter().any(|child| match child {
            TextFlow::Block(inner) => {
                let boxed = BlockBox::for_office(&inner.style, cx.props, inner.span);
                let sides = &boxed.border;
                boxed.background.is_some()
                    || sides.top.is_some()
                    || sides.left.is_some()
                    || sides.bottom.is_some()
                    || sides.right.is_some()
                    || framed_inside(cx, inner)
            }
            TextFlow::Paragraph(_) => false,
        })
    }
    match cx.mapping(&element.location) {
        Some(Mapping::Template(ExportClass::HeaderBody))
            if template_header(element).is_some_and(|h| !h.children.is_empty()) =>
        {
            !nested(element, element.span, false)
        }
        _ => framed_as_block(cx, element) && !framed_inside(cx, element),
    }
}

/// Whether an element is exported as a table: of a template's header and
/// body, or of its grid.
pub(super) fn in_table(cx: &Cx<'_>, element: &TextBlock) -> bool {
    element.part.is_none()
        && match cx.mapping(&element.location) {
            Some(Mapping::Template(ExportClass::Grid)) => true,
            Some(Mapping::Template(ExportClass::HeaderBody)) => !framed_as_block(cx, element),
            _ => false,
        }
}

/// Whether an element's own block is exported as its text, framed and
/// filled as its box is: one shown without a template, one whose template
/// is of block properties only, or one of a header and a body whose header
/// hiding emptied, which is no table ([`export`]).
pub(super) fn framed_as_block(cx: &Cx<'_>, element: &TextBlock) -> bool {
    match cx.mapping(&element.location) {
        None | Some(Mapping::Text | Mapping::Component | Mapping::Template(ExportClass::Block)) => {
            true
        }
        Some(Mapping::Template(ExportClass::HeaderBody)) => {
            template_header(element).is_none_or(|h| h.children.is_empty())
        }
        _ => false,
    }
}

/// The header a template of a header and a body made for an element: the
/// first of its parts named `header`, as the template's header is set
/// before its body; a content field of that name it places comes after.
pub(super) fn template_header(element: &TextBlock) -> Option<&TextBlock> {
    element.children.iter().find_map(|child| match child {
        TextFlow::Block(part) if is_header(part, element.span) => Some(part),
        _ => None,
    })
}

/// Whether a block is the header part a template made for the element
/// made by `span`. The pieces a template makes carry its element's span,
/// and its layouts and their cells locations of their own.
fn is_header(block: &TextBlock, span: Span) -> bool {
    block.span == span
        && block
            .part
            .as_ref()
            .is_some_and(|p| p.as_str() == folio_core::style::HEADER_PART)
}

/// Writes the content of an element shown with a template of a header and
/// a body as the body row of its table: what it holds but its header.
pub(super) fn body<'a>(cx: &mut Cx<'a>, block: &'a TextBlock) {
    let header = template_header(block);
    for child in &block.children {
        match child {
            TextFlow::Block(part) if header.is_some_and(|h| std::ptr::eq(h, part)) => {}
            TextFlow::Block(part) => cx.block(part),
            TextFlow::Paragraph(index) => {
                cx.render.floats.next = Some(cx.run_ins.laid(*index).0);
                cx.text(*index);
                cx.render.floats.next = None;
            }
        }
    }
}

/// Whether a template's layout (a `row` or `grid`) of the element made
/// by `span` stands in a cell of another of its layouts, below `block`.
pub(super) fn nested(block: &TextBlock, span: Span, inside: bool) -> bool {
    block.children.iter().any(|child| match child {
        TextFlow::Block(part) if part.span == span && part.part.is_some() => {
            let layout = matches!(part.table, Some(TableRole::Grid { .. }));
            (layout && inside) || nested(part, span, inside || layout)
        }
        _ => false,
    })
}

/// Writes a part a template made that Word has an equivalent of: a `row`
/// or `grid` as a table, and a `rule` as an empty paragraph with a rule
/// below it. Returns whether it wrote the part.
pub(super) fn part<'a>(cx: &mut Cx<'a>, block: &'a TextBlock) -> bool {
    let Some(name) = &block.part else {
        return false;
    };
    // An element exported as its text has its template's pieces as
    // paragraphs. The element is the nearest enclosing block of its span
    // that is no part.
    let element = cx
        .enclosing
        .iter()
        .rev()
        .find(|b| b.part.is_none() && b.span == block.span);
    if let Some(element) = element
        && let Some(mapping) = cx.mapping(&element.location)
        && !matches!(mapping, Mapping::Template(_))
    {
        return false;
    }
    if let Some(TableRole::Grid { .. }) = block.table {
        // A float in a table's cell stays in the flow.
        cx.render.floats.open += 1;
        super::tables::grid(cx, block);
        cx.render.floats.open -= 1;
        return true;
    }
    if name.as_str() == "rule" && block.children.is_empty() {
        rule(cx, block);
        return true;
    }
    false
}

/// The greatest height Word gives a line exactly (1,584pt), in twentieths
/// of a point.
const MAX_LINE: u32 = 31_680;

/// A template's `rule`: an empty paragraph one rule high with the rule
/// below it, spaced as the rule is.
fn rule(cx: &mut Cx<'_>, block: &TextBlock) {
    let props = cx.props;
    let boxed = BlockBox::for_office(&block.style, props, block.span);
    let Some(stroke) = [&boxed.border.top, &boxed.border.bottom]
        .into_iter()
        .find_map(|s| s.as_ref())
    else {
        return;
    };
    let folio_component::Paint::Solid(color) = &stroke.paint;
    let border = Border {
        width: (stroke.thickness.to_pt() * 8.0).round().clamp(2.0, 96.0) as u32,
        color: Rgb(color.r, color.g, color.b),
    };
    let space = |abs: Abs| Some(twips(abs.max(Abs::zero())));
    let provenance = cx.id(block.span, block.location);
    // A paragraph's border is a solid line.
    if stroke.dash.is_some() {
        cx.omitted.push(folio_ooxml::docx::Omitted {
            property: "border-style".into(),
            element: format!("{} rule", block.element),
            at: Some(provenance),
        });
    }
    let mut format = ParagraphFormat {
        space_before: space(boxed.space_before),
        space_after: space(boxed.space_after),
        line_exact: Some(twips(stroke.thickness).clamp(20, MAX_LINE)),
        border_bottom: Some(folio_ooxml::docx::Rule::new(border)),
        ..ParagraphFormat::default()
    };
    // In a framed element, the frame's sides and fill go on past the
    // rule, which is the bottom of its paragraph.
    // Only a frame without a top or bottom: Word draws a frame of
    // paragraphs whose borders differ as several, each closed.
    frame(cx, &mut format);
    match &mut format.borders {
        // Shapes behind it draw the frame.
        Some(borders) if borders.behind => {}
        Some(borders) if borders.top.is_none() && borders.bottom.is_none() => {
            borders.bottom = Some(FrameSide { border, space: 1 });
        }
        Some(_) => {
            format.borders = None;
            format.shading = None;
        }
        None => {}
    }
    cx.drafts.push(Draft {
        style: "Normal".into(),
        format,
        items: Vec::new(),
    });
    cx.report_direct(
        "rule",
        block,
        folio_ooxml::report::DirectReason::NoStyleEquivalent,
        provenance,
    );
}

/// Writes an element as a picture of its box as Folio lays it out (SPEC
/// §5.3, §3.5), its slices on pages that follow one another one below the
/// other, as the body's pictures of layout's boxes are made
/// ([`super::drawing::boxes`]), described by [`alt`]; its description in
/// italics where layout has no box for it. The footnotes anchored in it
/// follow, as they stand outside its box.
pub(super) fn picture<'a>(cx: &mut Cx<'a>, block: &'a TextBlock) {
    let provenance = cx.id(block.span, block.location);
    let alt = alt(cx, block);
    let style = paragraph_style(cx, block);
    cx.drafts.push(Draft {
        style,
        format: ParagraphFormat::default(),
        items: vec![Item::Laid {
            location: block.location,
            alt,
            provenance,
            cropped: false,
        }],
    });
    notes(cx, block);
}

/// Writes the footnotes anchored in the paragraphs of a block, and the
/// blocks it holds that stand in the margin (SPEC §7.6), which a picture of
/// the block leaves out.
pub(super) fn notes<'a>(cx: &mut Cx<'a>, block: &'a TextBlock) {
    for child in &block.children {
        match child {
            TextFlow::Paragraph(index) => {
                let paragraph = &cx.collected.paragraphs[*index];
                super::notes::after_paragraph(cx, paragraph);
            }
            TextFlow::Block(child) => {
                // Beside the picture, which stands before it.
                if !super::notes::beside(cx, child, true) {
                    notes(cx, child);
                }
            }
        }
    }
}

/// The description of a picture of an element: its `alt`, else the text
/// it shows, else its name.
pub(super) fn alt(cx: &mut Cx<'_>, block: &TextBlock) -> String {
    let alts = cx.templates.alts.get_or_insert_with(|| {
        let mut out = HashMap::new();
        if let Some(root) = folio_core::pipeline::selected_root(cx.db, cx.build) {
            collect_alts(root, &mut out);
        }
        out
    });
    if let Some(alt) = alts.get(&block.location) {
        return alt.to_string();
    }
    let mut text = String::new();
    block_text(cx, block, &mut text);
    match text.is_empty() {
        true => block.element.to_string(),
        false => text,
    }
}

/// The text of the paragraphs in a block, its words separated by single
/// spaces, without the characters that stand for objects.
fn block_text(cx: &Cx<'_>, block: &TextBlock, out: &mut String) {
    for child in &block.children {
        match child {
            TextFlow::Paragraph(index) => {
                let text = cx.collected.paragraphs[*index].paragraph.text.as_str();
                for word in text.split(|c: char| c.is_whitespace() || c == '\u{FFFC}') {
                    if !word.is_empty() {
                        if !out.is_empty() {
                            out.push(' ');
                        }
                        out.push_str(word);
                    }
                }
            }
            TextFlow::Block(child) => block_text(cx, child, out),
        }
    }
}

/// Records the `alt` of `element` and of the elements in its content.
fn collect_alts(element: &folio_core::eval::Element, out: &mut HashMap<Location, EcoString>) {
    if let Some(folio_core::eval::Value::Str(alt)) = element.fields.get("alt")
        && !alt.trim().is_empty()
    {
        out.insert(element.location, alt.clone());
    }
    for (_, value) in element.fields.iter() {
        collect_value(value, out);
    }
}

fn collect_value(value: &folio_core::eval::Value, out: &mut HashMap<Location, EcoString>) {
    use folio_core::eval::{Node, Value};
    match value {
        Value::Content(content) => {
            for node in content.nodes() {
                match node {
                    Node::Element(element) => collect_alts(element, out),
                    Node::Slot(slot) => {
                        collect_value(&Value::Content(slot.body.clone()), out);
                    }
                    _ => {}
                }
            }
        }
        Value::Array(items) => {
            for item in items.iter() {
                collect_value(item, out);
            }
        }
        _ => {}
    }
}

/// The mappings by which the instances a component maps to DOCX itself
/// without output of its own ([`Component::export`] gave none) are
/// written: their declared fallback (SPEC §3.5), as
/// [`folio_component::resolve_mapping`] works it out for an instance that
/// holds content (an empty one writes nothing as its text), by the class
/// of the template it is shown with, as `folio_core::mapping` classes
/// templates. The
/// component sets such an instance through its styles; no fallback is
/// reported, as it is the component's own mapping.
///
/// [`Component::export`]: folio_component::Component::export
pub(super) fn fallbacks(
    db: &dyn folio_core::db::Db,
    build: folio_core::db::Build<'_>,
    mappings: Option<&folio_core::mapping::TargetMappings>,
    exports: Option<&folio_core::mapping::ComponentExports>,
) -> HashMap<Location, Mapping> {
    let mut out = HashMap::new();
    let Some(mappings) = mappings else {
        return out;
    };
    let own: HashSet<Location> = mappings
        .instances()
        .iter()
        .filter(|(location, mapping)| {
            *mapping == Mapping::Component && exports.is_none_or(|e| e.get(location).is_none())
        })
        .map(|(location, _)| *location)
        .collect();
    if own.is_empty() {
        return out;
    }
    let (Some(styled), Some(host)) = (
        folio_core::pipeline::step_styled(db, build),
        folio_core::db::component_host(db, build.project(db)).as_ref(),
    ) else {
        return out;
    };
    let mut stack = vec![&styled.root];
    while let Some(node) = stack.pop() {
        stack.extend(node.children.iter());
        if !own.contains(&node.location) {
            continue;
        }
        let folio_core::style::NodeName::Element(name) = &node.name else {
            continue;
        };
        let Some(component) = name
            .namespace
            .as_ref()
            .and_then(|ns| host.components().find(|c| c.manifest.namespace() == *ns))
        else {
            continue;
        };
        let (_, fallback) = component.mapping(name.name.as_str());
        let class = node.template.as_ref().map(|t| match t.office {
            OfficeClass::Block => ExportClass::Block,
            OfficeClass::HeaderBody => ExportClass::HeaderBody,
            OfficeClass::Grid => ExportClass::Grid,
            OfficeClass::Graphic => ExportClass::Graphic,
        });
        let mapping = folio_component::resolve_mapping(
            folio_component::Target::Docx,
            &[],
            fallback,
            folio_component::MappingFacts::new(class, true),
        );
        out.insert(node.location, mapping);
    }
    out
}
