//! The body (SPEC §11.2): the text stage's blocks walked in order, each
//! paragraph a paragraph of runs in its style, and the boxes of Folio's
//! layout drawn as pictures once the walk knows which it needs.

use std::collections::HashSet;

use folio_component::{Abs, Location, Mapping, Value};
use folio_core::style::ComputedStyle;
use folio_core::text::SpaceKind;
use folio_core::text::{CollectedParagraph, TableRole, TextBlock, TextFlow};
use folio_ooxml::docx::{
    Align, Block, Border, Inline, Paragraph, ParagraphFormat, Run, RunFormat, VertAlign,
};
use folio_ooxml::provenance::ProvenanceId;
use folio_ooxml::report::DirectReason;
use folio_ooxml::theme::Rgb;

use super::styles::{self, Mask, Signature, StyleSource, twips};
use super::{Cx, drawing};

/// What a paragraph holds before the pictures of layout's boxes are made.
#[derive(Debug, Clone)]
pub(super) enum Item {
    /// Content as it is written.
    Inline(Inline),
    /// A run of text in its paragraph's style, whose direct formatting
    /// is known once the styles are made ([`styles::Styles::make`]).
    Styled {
        /// The run, its format the text's complete formatting.
        run: Run,
        /// The inline element whose character style it takes, as
        /// [`styles::Styles::character`] noted it.
        character: Option<usize>,
        /// The fields content overrides set.
        mask: Mask,
        /// Why the rest of its direct formatting is direct.
        otherwise: DirectReason,
        /// The element its formatting is reported at.
        element: String,
    },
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
    /// The style's id, or the provisional id of a noted paragraph
    /// ([`styles::Styles::paragraph`]).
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
        let entered = super::sections::enter(self, block);
        self.enclosing.push(block);
        self.block_inner(block);
        self.enclosing.pop();
        super::sections::leave(self, block, entered);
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
        // A render template's grids, rows and rules (SPEC §5.3).
        if !own && super::templates::part(self, block) {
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
                super::templates::picture(self, block);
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
        // The generic export of a render template (SPEC §5.3), where it is
        // not the element's text.
        if own && super::templates::export(self, block) {
            return;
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
                let style = self.styles.exact_paragraph(&self.defaults);
                self.drafts.push(Draft {
                    style,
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
        let style = self.styles.exact_paragraph(&self.defaults);
        self.drafts.push(Draft {
            style,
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

    /// The style of the paragraphs written now: the source of the nearest
    /// enclosing block that gives one, else `Normal` (D-988-1), with the
    /// paragraph's signature, the source of the nearest exported block
    /// around that one and, in the body, the blocks around it; and the
    /// fields content overrides around it set.
    fn style_of(&mut self, paragraph: &CollectedParagraph) -> (Option<Noted>, Mask) {
        self.style_for(&paragraph.style)
    }

    /// The style of a paragraph of text in the computed style `style`,
    /// written now, as [`Self::style_of`] gives a paragraph's.
    fn style_for(&mut self, style: &ComputedStyle) -> (Option<Noted>, Mask) {
        let mask = self
            .enclosing
            .iter()
            .filter_map(|b| self.masks.get(&b.location))
            .fold(0, |m, f| m | f);
        let (props, refs) = (self.props, &self.refs);
        let run = styles::run_format(props, style, refs);
        if self.note_style {
            let source = StyleSource::Builtin(folio_ooxml::docx::BuiltinStyle::FootnoteText);
            let signature = Signature::new(&run, &ParagraphFormat::default(), &self.defaults);
            return (Some((source, signature, None, None)), mask);
        }
        let found = self
            .enclosing
            .iter()
            .enumerate()
            .rev()
            .find_map(|(i, block)| {
                styles::block_style(props, block, &self.headings).map(|s| (s, *block, i))
            });
        // Alignment is inherited: the innermost block's is the paragraph's.
        let mut format = ParagraphFormat {
            align: self
                .enclosing
                .last()
                .and_then(|b| styles::paragraph_format(props, &b.style).align),
            ..ParagraphFormat::default()
        };
        // The frame and fill of a template of block properties only
        // (SPEC §5.3).
        super::templates::frame(self, &mut format);
        let Some((source, block, at)) = found else {
            let flow = styles::flow(props, &self.enclosing, None);
            let normal = StyleSource::Builtin(folio_ooxml::docx::BuiltinStyle::Normal);
            let signature = Signature::new(&run, &format, &self.defaults);
            return (Some((normal, signature, None, Some(flow))), mask);
        };
        let ancestor = self.enclosing[..at].iter().rev().find_map(|outer| {
            styles::block_style(props, outer, &self.headings).filter(|s| *s != source)
        });
        // A heading is a level of the outline whatever its style is named,
        // so that Word's navigation pane and contents read it.
        let heading = block.part.is_none()
            && block.element.namespace.is_none()
            && block.element.name.as_str() == "heading";
        match &source {
            StyleSource::Builtin(folio_ooxml::docx::BuiltinStyle::Heading(level)) => {
                format.outline_level = Some((*level).clamp(1, 9) - 1);
            }
            _ if heading => {
                let level = self.headings.get(&block.location).copied().unwrap_or(1);
                format.outline_level = Some(level.clamp(1, 9) - 1);
            }
            _ => {}
        }
        let signature = Signature::new(&run, &format, &self.defaults);
        let flow = styles::flow(props, &self.enclosing, Some(at));
        (Some((source, signature, ancestor, Some(flow))), mask)
    }

    /// Notes a paragraph that is written in the style `style_for` gave,
    /// and returns the id its draft takes.
    fn note_paragraph(&mut self, noted: Option<Noted>, mask: Mask) -> String {
        match noted {
            Some((source, signature, ancestor, Some(flow))) => self
                .styles
                .body_paragraph(source, signature, mask, ancestor, flow),
            Some((source, signature, ancestor, None)) => {
                self.styles.paragraph(source, signature, mask, ancestor)
            }
            None => "Normal".into(),
        }
    }

    /// The id of the style a paragraph written now in text of the computed
    /// style `style` takes, as a paragraph of the text stage would: for
    /// content that is not the text stage's, such as a component's output
    /// or a picture of an element (#983).
    pub(super) fn paragraph_style(&mut self, style: &ComputedStyle) -> String {
        let (noted, mask) = self.style_for(style);
        self.note_paragraph(noted, mask)
    }

    /// Writes a paragraph of the text stage, then the footnotes anchored
    /// in it.
    pub(super) fn paragraph(&mut self, paragraph: &'a CollectedParagraph) {
        let (noted, mask) = self.style_of(paragraph);
        let mut format = ParagraphFormat::default();
        if self.depth > 0 {
            format.indent_start = Some(super::numbering::indent(self.depth));
        }
        let context = RunContext {
            paragraph,
            mask,
            exported: noted.is_some(),
        };
        let items = self.runs(&context, &mut format);
        // Only a paragraph that is written counts towards its styles.
        let style = match items.is_empty() {
            false => self.note_paragraph(noted, mask),
            true => "Normal".into(),
        };
        let provenance = self.id(paragraph.span, paragraph.location);
        // Only what is written is reported.
        if !items.is_empty()
            && let Some(block) = self.enclosing.last().copied()
        {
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

    /// The runs of a paragraph, each with its complete formatting, which
    /// the styles made later turn into direct formatting; images are
    /// pictures, inline formulas their reading.
    fn runs(&mut self, context: &RunContext<'_>, format: &mut ParagraphFormat) -> Vec<Item> {
        let paragraph = context.paragraph;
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
                            self.inline_math(chunk.formula, &style.style, context, &mut items);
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
                            // In a table's cell, the cell's width.
                            let text = self.page.text_width().min(twips(self.width));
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
                        self.styled_run(&mut items, piece, &run, location, context, provenance);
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
        style: &ComputedStyle,
        context: &RunContext<'_>,
        items: &mut Vec<Item>,
    ) {
        let math = &self.collected.maths[formula];
        let provenance = self.id(math.span, math.location);
        let location = math.location;
        let run = styles::run_format(self.props, style, &self.refs);
        if let Some(quantity) = lone_quantity(&math.formula) {
            let set = styles::complete_run(&run, &self.defaults);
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
                self.styled_run(items, text, &run, location, context, provenance);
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
        self.styled_run(items, reading, &run, location, context, provenance);
    }

    /// Adds a run of a paragraph's text with its formatting `run`, in the
    /// character style of its innermost inline element with an export
    /// name, if any, noted with what that element changes of the text
    /// around it; joined to the last where they are alike.
    fn styled_run(
        &mut self,
        items: &mut Vec<Item>,
        text: String,
        run: &RunFormat,
        location: Location,
        context: &RunContext<'_>,
        provenance: ProvenanceId,
    ) {
        let paragraph = context.paragraph;
        let full = styles::complete_run(run, &self.defaults);
        // The inline elements the text is in, innermost first, up to the
        // paragraph or a block around it.
        let is_block = |at: Location| {
            at == paragraph.location || self.enclosing.iter().any(|b| b.location == at)
        };
        let mut chain: Vec<Location> = Vec::new();
        let mut at = match location {
            Location::DETACHED => paragraph.location,
            at => at,
        };
        while !is_block(at) && chain.len() < 256 {
            let Some(node) = self.inline.get(&at) else {
                break;
            };
            chain.push(at);
            match node.parent {
                Some(parent) => at = parent,
                None => break,
            }
        }
        let mask = chain
            .iter()
            .filter_map(|l| self.masks.get(l))
            .fold(context.mask, |m, f| m | f);
        let exported_at = chain.iter().position(|l| self.inline[l].export.is_some());
        let character = exported_at.map(|i| {
            let node = &self.inline[&chain[i]];
            let outer = node
                .parent
                .and_then(|p| self.inline.get(&p))
                .map_or(&paragraph.style, |n| &n.style);
            let own = styles::complete_run(
                &styles::run_format(self.props, &node.style, &self.refs),
                &self.defaults,
            );
            let around = styles::complete_run(
                &styles::run_format(self.props, outer, &self.refs),
                &self.defaults,
            );
            let mut signature = styles::run_diff(&own, &around);
            signature.vert = None;
            let ancestor = chain[i + 1..]
                .iter()
                .find_map(|l| self.inline[l].export.clone());
            let name = node.export.clone().unwrap_or_default();
            let own_mask = self.masks.get(&chain[i]).copied().unwrap_or(0);
            self.styles
                .character(chain[i], &name, signature, own_mask, ancestor)
        });
        // Elements without an export name between the text and its style.
        let unexported = match exported_at {
            Some(i) => i > 0,
            None => !chain.is_empty(),
        };
        let otherwise = match !context.exported || unexported {
            true => DirectReason::NoExportName,
            false => DirectReason::NoStyleEquivalent,
        };
        let element = chain
            .first()
            .map(|l| self.inline[l].name.clone())
            .or_else(|| self.enclosing.last().map(|b| b.element.to_string()))
            .unwrap_or_default();
        if let Some(Item::Styled {
            run: last,
            character: c,
            mask: m,
            otherwise: o,
            element: e,
        }) = items.last_mut()
            && last.format == full
            && last.provenance == provenance
            && *c == character
            && *m == mask
            && *o == otherwise
            && *e == element
        {
            last.text.push_str(&text);
            return;
        }
        items.push(Item::Styled {
            run: Run {
                text,
                format: full,
                provenance,
            },
            character,
            mask,
            otherwise,
            element,
        });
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
    let blank = |item: &Item| matches!(item, Item::Inline(Inline::Run(run)) | Item::Styled { run, .. } if run.text.trim().is_empty() && !run.text.contains('\t'));
    if items.iter().all(blank) {
        items.clear();
        return;
    }
    while items.first().is_some_and(blank) {
        items.remove(0);
    }
    if let Some(Item::Inline(Inline::Run(first)) | Item::Styled { run: first, .. }) =
        items.first_mut()
    {
        let trimmed = first.text.trim_start_matches(' ').to_owned();
        first.text = trimmed;
    }
    while items.last().is_some_and(blank) {
        items.pop();
    }
    if let Some(Item::Inline(Inline::Run(last)) | Item::Styled { run: last, .. }) = items.last_mut()
    {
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
/// them, and tables of their cells' drafts; the styles made, and each
/// paragraph and run in them with what it says beyond them, reported.
/// Returns the body, the boxes exported, the styles and the table styles.
pub(super) fn finish(
    cx: &mut Cx<'_>,
) -> (
    Vec<Block>,
    Vec<folio_component::Fragment>,
    Vec<folio_ooxml::docx::ParagraphStyle>,
    Vec<folio_ooxml::docx::TableStyle>,
) {
    let drafts = std::mem::take(&mut cx.drafts);
    let made = cx.styles.make(&cx.defaults);
    let mut wanted = HashSet::new();
    let mut spaces = false;
    for item in drafts.iter().flat_map(|d| &d.items) {
        match item {
            Item::Laid { location, .. } => {
                wanted.insert(*location);
            }
            Item::Space { .. } => spaces = true,
            Item::Inline(_) | Item::Styled { .. } | Item::Table(_) => {}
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
    let mut blocks = Vec::with_capacity(drafts.len());
    for draft in drafts {
        let mut body = Vec::new();
        let mark = match draft.items.as_slice() {
            [Item::Table(k)] => Some(*k),
            _ => None,
        };
        let (style, para_run, direct, reasons) = made.paragraph(&draft.style);
        let mut format = draft.format;
        merge_paragraph(&mut format, &direct);
        if let Some((element, at)) = draft.items.iter().find_map(|item| match item {
            Item::Styled { element, run, .. } => Some((element.clone(), run.provenance)),
            _ => None,
        }) {
            for (property, reason) in reasons {
                cx.direct.push(folio_ooxml::docx::Direct {
                    property: property.to_owned(),
                    element: element.clone(),
                    reason,
                    at,
                });
            }
        }
        let mut paragraph = Paragraph {
            format,
            ..Paragraph::new(style)
        };
        let mut empty_space = false;
        let only_space = draft.items.len() == 1;
        for item in draft.items {
            match item {
                Item::Inline(inline) => paragraph.content.push(inline),
                Item::Table(_) => {}
                Item::Styled {
                    run,
                    character,
                    mask,
                    otherwise,
                    element,
                } => {
                    let (format, reasons) =
                        made.run(&run.format, para_run.as_ref(), character, mask, otherwise);
                    for (property, reason) in reasons {
                        cx.direct.push(folio_ooxml::docx::Direct {
                            property: property.to_owned(),
                            element: element.clone(),
                            reason,
                            at: run.provenance,
                        });
                    }
                    match paragraph.content.last_mut() {
                        Some(Inline::Run(last))
                            if last.format == format && last.provenance == run.provenance =>
                        {
                            last.text.push_str(&run.text);
                        }
                        _ => paragraph.content.push(Inline::Run(Run { format, ..run })),
                    }
                }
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
                        // A line of the space alone: what the paragraph
                        // holds besides is on its last line.
                        let mut line = paragraph.clone();
                        line.content.clear();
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
        blocks.push((mark, body));
    }
    let (body, table_styles) = super::tables::assemble(cx, blocks, &made.styles);
    (
        body,
        std::mem::take(&mut cx.render.exported),
        made.styles,
        table_styles,
    )
}

/// A paragraph's style source, signature, nearest exported ancestor's
/// source and, in the body, the blocks around it, before it is noted.
type Noted = (
    StyleSource,
    Signature,
    Option<StyleSource>,
    Option<styles::Flow>,
);

/// What a paragraph's own text is in: the paragraph, the fields content
/// overrides around it set, and whether its style is of an export name
/// or a built-in one.
pub(super) struct RunContext<'p> {
    paragraph: &'p CollectedParagraph,
    mask: Mask,
    exported: bool,
}

/// Adds to a paragraph's direct formatting what its style lacks, where
/// the paragraph says nothing of its own.
fn merge_paragraph(format: &mut ParagraphFormat, direct: &ParagraphFormat) {
    format.keep_next = format.keep_next.or(direct.keep_next);
    format.keep_lines = format.keep_lines.or(direct.keep_lines);
    format.page_break_before = format.page_break_before.or(direct.page_break_before);
    format.space_before = format.space_before.or(direct.space_before);
    format.space_after = format.space_after.or(direct.space_after);
    format.align = format.align.or(direct.align);
    format.borders = format.borders.or(direct.borders);
    format.shading = format.shading.or(direct.shading);
}
