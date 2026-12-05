//! The body (SPEC §11.2): the text stage's blocks walked in order, each
//! paragraph a paragraph of runs in its style, and the boxes of Folio's
//! layout drawn as pictures once the walk knows which it needs.

use std::collections::HashSet;

use folio_component::{Abs, Location, Mapping, Value};
use folio_core::text::SpaceKind;
use folio_core::text::{CollectedParagraph, TableRole, TextBlock, TextFlow};
use folio_ooxml::docx::{
    Align, Block, Border, Inline, Paragraph, ParagraphFormat, Run, RunFormat, VertAlign,
};
use folio_ooxml::provenance::ProvenanceId;
use folio_ooxml::report::DirectReason;
use folio_ooxml::theme::Rgb;

use super::styles::{self, StyleSource, twips};
use super::{Cx, drawing};

/// What a paragraph holds before the pictures of layout's boxes are made.
#[derive(Debug, Clone)]
pub(super) enum Item {
    /// Content as it is written.
    Inline(Inline),
    /// The box of an instance as Folio lays it out, as a picture with its
    /// description; its description in italics where layout has no box.
    Laid {
        location: Location,
        alt: String,
        provenance: ProvenanceId,
        /// Whether the box is cut to what it draws across, as a display
        /// formula's block is, which spans the line.
        cropped: bool,
    },
    /// The space `hidden` or `answer-space` keeps without ruled lines:
    /// the height layout gives it.
    Space {
        location: Location,
        part: Option<folio_component::Name>,
    },
    /// Where a table stands, by its index in [`super::tables`]'s drafts:
    /// the drafts after it, to its end, are its cells'.
    Table(usize),
}

/// A paragraph before the pictures of layout's boxes are made.
#[derive(Debug, Clone)]
pub(super) struct Draft {
    pub(super) style: String,
    pub(super) format: ParagraphFormat,
    pub(super) items: Vec<Item>,
}

/// The greatest height Word gives a line exactly (1,584pt), in
/// twentieths of a point.
const MAX_LINE: u32 = 31_680;

/// The rule below an answer line: half a point, black, as layout draws
/// it by default.
const RULE: Border = Border {
    width: 4,
    color: Rgb(0, 0, 0),
};

impl<'a> Cx<'a> {
    /// Writes a block and what it holds.
    pub(super) fn block(&mut self, block: &'a TextBlock) {
        self.enclosing.push(block);
        self.block_inner(block);
        self.enclosing.pop();
    }

    fn block_inner(&mut self, block: &'a TextBlock) {
        let own = block.part.is_none();
        // The space `hidden` and `answer-space` keep (SPEC §6.3).
        if let Some(space) = self
            .spaces
            .get(&(block.location, block.part.clone()))
            .copied()
        {
            if space.kind != SpaceKind::Measure {
                self.space(block, space.kind);
            }
            return;
        }
        if own && let Some(TableRole::Grid { .. }) = &block.table {
            super::tables::grid(self, block);
            return;
        }
        // A component's own output for the instance, in place of its
        // content.
        if own && let Some(blocks) = self.exports.and_then(|e| e.get(&block.location)) {
            super::templates::export_blocks(self, blocks, block);
            return;
        }
        match self.mappings.and_then(|m| m.get(&block.location)) {
            Some(Mapping::Picture) if own => {
                let provenance = self.id(block.span, block.location);
                self.drafts.push(Draft {
                    style: "Normal".into(),
                    format: ParagraphFormat::default(),
                    items: vec![Item::Laid {
                        location: block.location,
                        alt: block.element.to_string(),
                        provenance,
                        cropped: false,
                    }],
                });
                return;
            }
            Some(Mapping::Placeholder) if own => {
                let provenance = self.id(block.span, block.location);
                self.drafts.push(Draft {
                    style: "Normal".into(),
                    format: ParagraphFormat::default(),
                    items: vec![Item::Inline(Inline::Run(Run::new(
                        &format!("[{}]", block.element),
                        provenance,
                    )))],
                });
                return;
            }
            _ => {}
        }
        // A float placed where it is anchored, or where it fits, is in the
        // flow in Word too; one placed elsewhere is not yet (#982).
        let placed = matches!(
            block.style.value(self.props, self.props.builtin("placement")),
            Some(Value::Keyword(k)) if matches!(k.as_str(), "top" | "bottom" | "page" | "wrap")
        );
        if own && block.float && placed {
            self.warn_once(
                "float",
                block.span,
                "Word gets floats placed at the top or foot of a page, on a page of their own or \
                 wrapped where they are anchored, until it gets anchored drawings",
            );
        }
        if own && super::notes::is_margin_note(block) {
            super::notes::warn_margin_note(self, block);
        }
        let item = own && super::numbering::is_item(block);
        if item {
            self.depth = self.depth.saturating_add(1);
        }
        for child in &block.children {
            match child {
                TextFlow::Paragraph(index) => {
                    let paragraph = &self.collected.paragraphs[*index];
                    self.paragraph(paragraph);
                }
                TextFlow::Block(child) => self.block(child),
            }
        }
        if item {
            self.depth = self.depth.saturating_sub(1);
        }
        // A display formula of the block: a picture of its box, centred.
        if own
            && let Some(math) = self
                .collected
                .maths
                .iter()
                .find(|m| m.display && m.location == block.location)
        {
            let provenance = self.id(math.span, math.location);
            let alt = math.formula.reading(&math.settings.number).to_string();
            self.drafts.push(Draft {
                style: "Normal".into(),
                format: ParagraphFormat {
                    align: Some(Align::Center),
                    ..ParagraphFormat::default()
                },
                items: vec![Item::Laid {
                    location: math.location,
                    alt,
                    provenance,
                    cropped: true,
                }],
            });
            self.report_direct("align", block, DirectReason::NoStyleEquivalent, provenance);
        }
    }

    /// The space a block keeps: ruled lines as paragraphs of their height
    /// with a rule below, or a space as tall as layout makes it.
    fn space(&mut self, block: &TextBlock, kind: SpaceKind) {
        let props = self.props;
        let value = |name: &str| block.style.value(props, props.builtin(name));
        let provenance = self.id(block.span, block.location);
        let lines = match (kind, value("rule-lines")) {
            (SpaceKind::Answer, Some(Value::Int(n))) if *n > 0 => (*n).min(1_000) as usize,
            _ => 0,
        };
        if lines > 0 {
            let spacing = match value("rule-spacing") {
                Some(Value::Length(spacing)) => (*spacing).max(Abs::pt(1.0)),
                _ => Abs::mm(8.0),
            };
            let rule = !matches!(value("rule-stroke"), Some(Value::None));
            for _ in 0..lines {
                self.drafts.push(Draft {
                    style: "Normal".into(),
                    format: ParagraphFormat {
                        line_exact: Some(twips(spacing).clamp(20, MAX_LINE)),
                        border_bottom: rule.then_some(RULE),
                        ..ParagraphFormat::default()
                    },
                    items: Vec::new(),
                });
            }
            self.report_direct(
                "rule-lines",
                block,
                DirectReason::NoStyleEquivalent,
                provenance,
            );
            return;
        }
        self.drafts.push(Draft {
            style: "Normal".into(),
            format: ParagraphFormat::default(),
            items: vec![Item::Space {
                location: block.location,
                part: block.part.clone(),
            }],
        });
        self.report_direct(
            "answer-height",
            block,
            DirectReason::NoStyleEquivalent,
            provenance,
        );
    }

    /// Notes direct formatting of a property on a block's element.
    pub(super) fn report_direct(
        &mut self,
        property: &str,
        block: &TextBlock,
        reason: DirectReason,
        at: ProvenanceId,
    ) {
        self.direct.push(folio_ooxml::docx::Direct {
            property: property.to_owned(),
            element: block.element.to_string(),
            reason,
            at,
        });
    }

    /// The style of the paragraphs written now: the nearest enclosing
    /// block's that gives one, else `Normal`.
    fn style_of(&mut self, paragraph: &CollectedParagraph) -> String {
        if self.note_style {
            let source = StyleSource::Builtin(folio_ooxml::docx::BuiltinStyle::FootnoteText);
            let (props, refs) = (self.props, &self.refs);
            let run = || styles::run_format(props, &paragraph.style, refs);
            return self
                .styles
                .id(&source, &self.defaults, run, ParagraphFormat::default);
        }
        let found = self.enclosing.iter().rev().find_map(|block| {
            styles::block_style(self.props, block, &self.headings).map(|s| (s, *block))
        });
        let Some((source, block)) = found else {
            return "Normal".into();
        };
        let (props, refs) = (self.props, &self.refs);
        let run = || styles::run_format(props, &paragraph.style, refs);
        let format = || styles::paragraph_format(props, &block.style);
        self.styles.id(&source, &self.defaults, run, format)
    }

    /// Writes a paragraph of the text stage, then the footnotes anchored
    /// in it.
    pub(super) fn paragraph(&mut self, paragraph: &'a CollectedParagraph) {
        let style = self.style_of(paragraph);
        let base = self.styles.run(&style, &self.defaults);
        let mut format = ParagraphFormat::default();
        if self.depth > 0 {
            format.indent_start = Some(super::numbering::indent(self.depth));
        }
        let items = self.runs(paragraph, &base, &mut format);
        let provenance = self.id(paragraph.span, paragraph.location);
        if let Some(block) = self.enclosing.last().copied() {
            if format.indent_start.is_some() {
                self.report_direct(
                    "padding-start",
                    block,
                    DirectReason::NoStyleEquivalent,
                    provenance,
                );
            }
            if format.end_tab.is_some() {
                self.report_direct(
                    "align-end",
                    block,
                    DirectReason::NoStyleEquivalent,
                    provenance,
                );
            }
        }
        if !items.is_empty() {
            self.drafts.push(Draft {
                style,
                format,
                items,
            });
        }
        super::notes::after_paragraph(self, paragraph);
    }

    /// The runs of a paragraph, formatted as they differ from `base`;
    /// images are pictures, inline formulas their reading.
    fn runs(
        &mut self,
        paragraph: &CollectedParagraph,
        base: &RunFormat,
        format: &mut ParagraphFormat,
    ) -> Vec<Item> {
        let text = paragraph.paragraph.text.as_str();
        let mut items: Vec<Item> = Vec::new();
        let mut seen_math: Vec<usize> = Vec::new();
        // Footnote anchors, raised.
        let anchors: Vec<std::ops::Range<usize>> =
            paragraph.notes.iter().map(|a| a.range.clone()).collect();
        for (segment, style) in paragraph
            .paragraph
            .segments
            .iter()
            .zip(paragraph.segments.iter())
        {
            let range = segment.range.clone();
            match &segment.kind {
                folio_text::SegmentKind::Object => {
                    for object in paragraph
                        .objects
                        .iter()
                        .filter(|o| o.at >= range.start && o.at < range.end)
                    {
                        if object.spacer.is_some() {
                            // The space a dynamic element keeps after what
                            // it shows: Word sets the text as it is.
                            continue;
                        }
                        if let Some(image) = &object.image {
                            let provenance = self.id(object.span, object.location);
                            let indent =
                                styles::points(format.indent_start.unwrap_or(0).max(0) as u32);
                            let line = (self.width - indent).max(Abs::zero());
                            match self.render.picture(image, line, provenance) {
                                Some(picture) => items.push(Item::Inline(Inline::Picture(picture))),
                                None => self.warn_once(
                                    "image-format",
                                    object.span,
                                    "an image cannot be converted for Word, so it is left out",
                                ),
                            }
                        } else if let Some(chunk) = object.math
                            && !seen_math.contains(&chunk.formula)
                        {
                            seen_math.push(chunk.formula);
                            self.inline_math(chunk.formula, &style.style, base, &mut items);
                        } else if let Some(drawing) = &object.drawing {
                            // A picture of the drawing as layout sets it
                            // (SPEC §9.4).
                            let provenance = self.id(object.span, object.location);
                            items.push(Item::Laid {
                                location: object.location,
                                alt: drawing.alt.as_deref().unwrap_or("").to_owned(),
                                provenance,
                                cropped: false,
                            });
                        }
                    }
                }
                folio_text::SegmentKind::Text { .. } => {
                    // The pieces of the segment by the source each is
                    // from, by footnote anchor and by the trailer.
                    let mut cuts: Vec<usize> = vec![range.start, range.end];
                    let inside = |at: usize| at > range.start && at < range.end;
                    for source in &paragraph.sources {
                        cuts.extend(
                            [source.range.start, source.range.end]
                                .into_iter()
                                .filter(|a| inside(*a)),
                        );
                    }
                    for anchor in &anchors {
                        cuts.extend(
                            [anchor.start, anchor.end]
                                .into_iter()
                                .filter(|a| inside(*a)),
                        );
                    }
                    if let Some(at) = paragraph.trailer.filter(|a| inside(*a)) {
                        cuts.push(at);
                    }
                    cuts.sort_unstable();
                    cuts.dedup();
                    for cut in cuts.windows(2) {
                        let (from, to) = (cut[0], cut[1]);
                        let mut piece: String = text[from..to]
                            .chars()
                            .filter(|c| *c != folio_text::OBJECT)
                            .map(|c| if c == '\u{2028}' { '\n' } else { c })
                            .collect();
                        // The trailer is set flush with the end of the
                        // line, after a tab to a stop there.
                        if paragraph.trailer == Some(from) {
                            let text = self.page.text_width();
                            let indent = format.indent_start.unwrap_or(0).max(0) as u32;
                            format.end_tab = Some(text.saturating_sub(indent).max(1));
                            piece = format!("\t{}", piece.trim_start());
                        }
                        if piece.is_empty() {
                            continue;
                        }
                        let source = paragraph
                            .sources
                            .iter()
                            .find(|s| s.range.start <= from && from < s.range.end);
                        let location = source
                            .map(|s| s.location)
                            .filter(|l| *l != Location::DETACHED)
                            .unwrap_or(paragraph.location);
                        let provenance = self.id(paragraph.span, location);
                        let mut run = styles::run_format(self.props, &style.style, &self.refs);
                        if anchors.iter().any(|a| a.start <= from && to <= a.end) {
                            run.vert = Some(VertAlign::Superscript);
                        }
                        self.push_run(&mut items, piece, styles::beyond(&run, base), provenance);
                    }
                }
            }
        }
        trim(&mut items);
        items
    }

    /// An inline formula: a quantity alone as its text (D-969-1), any
    /// other its reading in italics, with a warning once a build, until
    /// Word gets OMML (#109).
    fn inline_math(
        &mut self,
        formula: usize,
        style: &folio_core::style::ComputedStyle,
        base: &RunFormat,
        items: &mut Vec<Item>,
    ) {
        let math = &self.collected.maths[formula];
        let provenance = self.id(math.span, math.location);
        let run = styles::run_format(self.props, style, &self.refs);
        if let Some(quantity) = lone_quantity(&math.formula) {
            let set = run.or(base);
            let narrow = self.narrow_space(&set);
            for piece in quantity.plain_pieces(&math.settings.number) {
                let text = match narrow {
                    true => piece.text.to_string(),
                    false => piece.text.replace("\u{202F}", "\u{a0}").to_string(),
                };
                let mut run = run.clone();
                if piece.raised {
                    run.vert = Some(VertAlign::Superscript);
                }
                self.push_run(items, text, styles::beyond(&run, base), provenance);
            }
            return;
        }
        self.warn_once(
            "inline-math",
            math.span,
            "Word gets inline formulas as their reading until it gets editable equations",
        );
        let mut run = run;
        run.italic = Some(true);
        let reading = math.formula.reading(&math.settings.number).to_string();
        self.push_run(items, reading, styles::beyond(&run, base), provenance);
    }

    /// Whether the face Word sets text of `format` in has narrow no-break
    /// spaces: only a face the project pins decides, so that the output
    /// does not depend on the machine's fonts (SPEC §2.4).
    fn narrow_space(&self, format: &RunFormat) -> bool {
        let family = match &format.font {
            Some(folio_ooxml::docx::FontRef::Family(family)) => family.as_str(),
            Some(folio_ooxml::docx::FontRef::Major) => self.refs.major.as_str(),
            Some(folio_ooxml::docx::FontRef::Minor) => self.refs.minor.as_str(),
            None => return false,
        };
        if family.is_empty() {
            return false;
        }
        let variant = folio_fonts::FontVariant {
            weight: if format.bold == Some(true) { 700 } else { 400 },
            style: if format.italic == Some(true) {
                folio_fonts::FontStyle::Italic
            } else {
                folio_fonts::FontStyle::Normal
            },
            ..folio_fonts::FontVariant::NORMAL
        };
        self.faces
            .select(family, variant)
            .map(|i| &self.faces.faces()[i])
            .filter(|face| face.pin != folio_core::fonts::Pin::Unpinned)
            .and_then(|face| face.font())
            .is_some_and(|font| font.has_char('\u{202F}'))
    }

    /// Adds a run, joined to the last where it is formatted alike and
    /// from the same source; direct formatting goes in the export report.
    pub(super) fn push_run(
        &mut self,
        items: &mut Vec<Item>,
        text: String,
        format: RunFormat,
        provenance: ProvenanceId,
    ) {
        if !format.is_empty() {
            let element = self
                .enclosing
                .last()
                .map(|b| b.element.to_string())
                .unwrap_or_default();
            for property in format.properties() {
                self.direct.push(folio_ooxml::docx::Direct {
                    property: property.to_owned(),
                    element: element.clone(),
                    reason: DirectReason::NoStyleEquivalent,
                    at: provenance,
                });
            }
        }
        if let Some(Item::Inline(Inline::Run(last))) = items.last_mut()
            && last.format == format
            && last.provenance == provenance
        {
            last.text.push_str(&text);
            return;
        }
        items.push(Item::Inline(Inline::Run(Run {
            text,
            format,
            provenance,
        })));
    }
}

/// A paragraph does not start or end with spaces, and one that only
/// spaces are left of is no paragraph.
fn trim(items: &mut Vec<Item>) {
    let blank = |item: &Item| matches!(item, Item::Inline(Inline::Run(run)) if run.text.trim().is_empty() && !run.text.contains('\t'));
    if items.iter().all(blank) {
        items.clear();
        return;
    }
    while items.first().is_some_and(blank) {
        items.remove(0);
    }
    if let Some(Item::Inline(Inline::Run(first))) = items.first_mut() {
        let trimmed = first.text.trim_start_matches(' ').to_owned();
        first.text = trimmed;
    }
    while items.last().is_some_and(blank) {
        items.pop();
    }
    if let Some(Item::Inline(Inline::Run(last))) = items.last_mut() {
        let trimmed = last.text.trim_end_matches(' ').len();
        last.text.truncate(trimmed);
    }
}

/// The quantity a formula is, when it is one quantity alone and nothing
/// else (D-969-1).
fn lone_quantity(formula: &folio_math::Formula) -> Option<&folio_math::Quantity> {
    match formula.lines() {
        [line] if line.label.is_none() => match line.row.nodes() {
            [folio_math::Node::Quantity(quantity)] => Some(quantity),
            _ => None,
        },
        _ => None,
    }
}

/// Makes the body from the drafts: the boxes of layout the drafts name,
/// laid out once, as pictures, and the spaces as tall as layout makes
/// them, and tables of their cells' drafts. Returns the body, the table
/// styles and the boxes exported.
pub(super) fn finish(
    cx: &mut Cx<'_>,
) -> (
    Vec<Block>,
    Vec<folio_ooxml::docx::TableStyle>,
    Vec<folio_component::Fragment>,
) {
    let drafts = std::mem::take(&mut cx.drafts);
    let mut wanted = HashSet::new();
    let mut spaces = false;
    for item in drafts.iter().flat_map(|d| &d.items) {
        match item {
            Item::Laid { location, .. } => {
                wanted.insert(*location);
            }
            Item::Space { .. } => spaces = true,
            Item::Inline(_) | Item::Table(_) => {}
        }
    }
    let pages = match wanted.is_empty() && !spaces {
        true => None,
        false => {
            // The last layout pass of the page-number fixpoint, which lays
            // the build out for measurement and reports nothing (SPEC
            // §2.3).
            let settled = folio_core::pipeline::settle(cx.db, cx.build).clone();
            let pass = cx.build.pass_of(cx.db, settled);
            folio_core::layout::pages(cx.db, pass).as_ref()
        }
    };
    let boxes = pages
        .map(|p| drawing::boxes(p, &wanted))
        .unwrap_or_default();
    let mut made = Vec::with_capacity(drafts.len());
    for draft in drafts {
        let mut body = Vec::new();
        let mark = match draft.items.as_slice() {
            [Item::Table(k)] => Some(*k),
            _ => None,
        };
        let mut paragraph = Paragraph {
            format: draft.format,
            ..Paragraph::new(draft.style)
        };
        let mut empty_space = false;
        let only_space = draft.items.len() == 1;
        for item in draft.items {
            match item {
                Item::Inline(inline) => paragraph.content.push(inline),
                Item::Table(_) => {}
                Item::Laid {
                    location,
                    alt,
                    provenance,
                    cropped,
                } => {
                    let picture = boxes
                        .get(&location)
                        .map(|f| match cropped {
                            true => drawing::crop_width(f),
                            false => f.clone(),
                        })
                        .filter(|f| drawing::shown(f.size))
                        .and_then(|f| cx.render.export(&f, &alt, provenance));
                    match picture {
                        Some(picture) => paragraph.content.push(Inline::Picture(picture)),
                        None if !alt.is_empty() => paragraph.content.push(Inline::Run(Run {
                            text: alt,
                            format: RunFormat {
                                italic: Some(true),
                                ..RunFormat::default()
                            },
                            provenance,
                        })),
                        None => {}
                    }
                }
                Item::Space { location, part } => {
                    let height = pages
                        .and_then(|p| {
                            p.spaces
                                .iter()
                                .find(|s| s.location == location && s.part == part)
                        })
                        .map_or(Abs::zero(), |s| s.height);
                    // An empty paragraph of the space's height, in lines
                    // no taller than Word sets exactly.
                    // Not clamped as `twips` clamps, so that a tall space is
                    // split into lines.
                    let mut left = (height.to_pt() * 20.0)
                        .round()
                        .clamp(0.0, f64::from(u32::MAX)) as u32;
                    if left == 0 {
                        // No space: no paragraph either, where the space
                        // is all it holds.
                        empty_space = true;
                        continue;
                    }
                    while left > MAX_LINE {
                        let mut line = paragraph.clone();
                        line.format.line_exact = Some(MAX_LINE);
                        body.push(Block::Paragraph(line));
                        left -= MAX_LINE;
                    }
                    paragraph.format.line_exact = Some(left.max(20));
                }
            }
        }
        if !(empty_space && only_space) && mark.is_none() {
            body.push(Block::Paragraph(paragraph));
        }
        made.push((mark, body));
    }
    let (body, table_styles) = super::tables::assemble(cx, made);
    (body, table_styles, std::mem::take(&mut cx.render.exported))
}
