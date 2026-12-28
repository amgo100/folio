//! Formulas and drawings: Office Math, native shapes, and the box of a
//! missing image.

use std::collections::{HashMap, HashSet};

use ecow::EcoString;
use folio_component::Location;
use folio_core::text::{TextBlock, TextFlow};
use folio_ooxml::deck::{Color, DeckRun, Frame, InlineMath, Paragraph, TextBody, TextStyle};
use folio_ooxml::provenance::ProvenanceId;
use folio_ooxml::theme::Rgb;
use folio_syntax::Span;

use super::cx::Cx;
use super::place::Native;
use super::steps::Shown;
use super::styles::{ThemeFonts, run_style};

impl<'a> Cx<'a> {
    /// The paragraphs of a display formula as Office Math (SPEC §8.3), in
    /// the colour of `style` and the formula's size: one, centred, or a
    /// numbered one centred at a tab with its number flush right after
    /// another, and a line numbered on its own a paragraph of its own.
    /// The tabs are placed once the text box's width is known
    /// ([`math_tabs`]).
    pub(super) fn display_math(
        &self,
        math: &folio_core::text::TextMath,
        style: &TextStyle,
        provenance: ProvenanceId,
    ) -> TextBody {
        let reading = math.formula.reading(&math.settings.number);
        let size = (math.settings.size.to_pt() * 100.0)
            .round()
            .clamp(100.0, 400_000.0) as u32;
        let style = TextStyle {
            size: Some(size),
            color: style.color,
            ..TextStyle::default()
        };
        let bold = self.math_bold(math);
        let number = |line: Option<u32>| {
            let target = folio_core::resolve::Target {
                location: math.location,
                line,
            };
            self.doc.resolution.number(target)?.number.clone()
        };
        let inline = |line: Option<usize>, paragraph: bool| InlineMath {
            at: 0,
            math: folio_ooxml::omml::Math {
                paragraph,
                bold,
                ..omml(math, line, true, provenance)
            },
            style: style.clone(),
            fallback: reading.clone(),
        };
        let numbered = |line: Option<usize>, text: &str| {
            let tab = |text: String| DeckRun {
                text,
                style: style.clone(),
                provenance,
            };
            Paragraph {
                runs: vec![tab("\t".into()), tab(format!("\t{text}"))],
                math: vec![InlineMath {
                    at: 1,
                    ..inline(line, false)
                }],
                tabs: vec![
                    (0, folio_ooxml::deck::Align::Center),
                    (0, folio_ooxml::deck::Align::End),
                ],
                ..Paragraph::new(Vec::new())
            }
        };
        let centred = |line: Option<usize>, paragraph: bool| Paragraph {
            math: vec![inline(line, paragraph)],
            align: Some(folio_ooxml::deck::Align::Center),
            ..Paragraph::new(Vec::new())
        };
        let lines: Vec<Option<EcoString>> = (0..math.formula.lines().len())
            .map(|i| number(u32::try_from(i).ok()))
            .collect();
        let paragraphs = if lines.iter().any(Option::is_some) {
            lines
                .iter()
                .enumerate()
                .map(|(i, text)| match text {
                    Some(text) => numbered(Some(i), text),
                    None => centred(Some(i), true),
                })
                .collect()
        } else if let Some(text) = number(None) {
            vec![numbered(None, &text)]
        } else {
            vec![centred(None, true)]
        };
        TextBody {
            paragraphs,
            // PowerPoint keeps room inside a text box and above a formula,
            // which would set it below its laid-out box; in the middle of
            // the box, as much of that room is above it as below (#1756).
            anchor: Some(folio_ooxml::deck::Anchor::Middle),
            ..TextBody::default()
        }
    }

    /// A drawing with `export-as: native`: the provenance of its
    /// primitives and its labels' text, which layout places.
    pub(super) fn native(
        &mut self,
        object: &folio_core::text::TextObject,
        drawing: &folio_core::text::TextDrawing,
        id: ProvenanceId,
        alt: String,
        fonts: &ThemeFonts,
    ) -> Native {
        let mut ids = HashMap::new();
        let mut paragraphs = Vec::new();
        let unshown = self.unshown(drawing);
        for item in &drawing.items {
            let key = (item.span, item.location);
            ids.insert(key, self.id(item.span, item.location));
            paragraphs.extend(item.label.as_ref().map(|l| l.paragraph));
            if let folio_core::text::DrawKind::Axis { ticks, .. } = &item.kind {
                paragraphs.extend(ticks.iter().filter_map(|(_, p)| *p));
            }
        }
        let labels = paragraphs
            .into_iter()
            .map(|p| (p, self.label_pieces(p, fonts)))
            .collect();
        Native {
            name: object.element.name.to_string(),
            alt,
            id,
            ids,
            labels,
            unshown,
            missing: None,
            share: 1.0,
        }
    }

    /// The box that stands for an object's image, where its file does not
    /// exist.
    pub(super) fn missing(
        &mut self,
        object: &folio_core::text::TextObject,
        fonts: &ThemeFonts,
    ) -> Option<Native> {
        let (image, placeholder) = (object.image.as_ref()?, object.placeholder.as_ref()?);
        let id = self.id(object.span, object.location);
        // A step restyles the image and not its part: its words keep their
        // own look, as on the PDF's step page.
        let step = self.slide.step.take();
        let pieces = self
            .label_pieces(placeholder.paragraph, fonts)
            .unwrap_or_default();
        self.slide.step = step;
        let text = folio_core::layout::BoxText::new(
            self.render.exporter.db,
            self.render.exporter.build,
            self.props,
            placeholder.paragraph,
        );
        let missing = crate::missing::Missing::new(
            self.props,
            image,
            &placeholder.style,
            object.span,
            (pieces, text),
            id,
        );
        Some(Native {
            name: object.element.name.to_string(),
            alt: missing.alt.clone(),
            id,
            ids: HashMap::new(),
            labels: HashMap::new(),
            unshown: HashSet::new(),
            missing: Some(missing),
            share: 1.0,
        })
    }

    /// The primitives of a drawing, by node and instance, that the step
    /// being written emphasises or restyles, itself or through what holds
    /// it (SPEC §10.2, §10.4).
    fn restyled_items(&self, drawing: &folio_core::text::TextDrawing) -> HashSet<(Span, Location)> {
        let Some(step) = &self.slide.step else {
            return HashSet::new();
        };
        if step.restyled.is_empty() && step.alerted.is_empty() {
            return HashSet::new();
        }
        drawing
            .items
            .iter()
            .filter(|item| {
                let mut at = Some(item.location);
                for _ in 0..=self.parents.len() {
                    let Some(here) = at else { break };
                    if step.restyled.contains_key(&here) || step.alerted.contains_key(&here) {
                        return true;
                    }
                    at = self.parents.get(&here).copied();
                }
                false
            })
            .map(|item| (item.span, item.location))
            .collect()
    }

    /// Whether the step being written changes a drawing.
    pub(super) fn step_changes(&self, drawing: &folio_core::text::TextDrawing) -> bool {
        self.slide.step.is_some()
            && (!self.unshown(drawing).is_empty()
                || !self.restyled_items(drawing).is_empty()
                || self.label_changes(drawing))
    }

    /// Whether the step being written restyles, emphasises, leaves out or
    /// hides a block, or one inside it, or text in them.
    pub(super) fn step_changes_block(&self, block: &TextBlock) -> bool {
        let Some(step) = &self.slide.step else {
            return false;
        };
        let changed = |location: Location| {
            step.restyled.contains_key(&location)
                || !matches!(self.shown(location), Shown::Visible(None))
        };
        changed(block.location)
            || block.children.iter().any(|child| match child {
                TextFlow::Block(child) => self.step_changes_block(child),
                TextFlow::Paragraph(index) => self
                    .collected
                    .paragraphs
                    .get(*index)
                    .is_some_and(|p| p.sources.iter().any(|s| changed(s.location))),
            })
    }

    /// Whether the step being written leaves out or hides some of a
    /// drawing's labels' text, a formula or image in it included.
    fn label_changes(&self, drawing: &folio_core::text::TextDrawing) -> bool {
        let unshown = |location: Location| {
            location != Location::DETACHED && !matches!(self.shown(location), Shown::Visible(_))
        };
        drawing
            .items
            .iter()
            .flat_map(|item| {
                let ticks = match &item.kind {
                    folio_core::text::DrawKind::Axis { ticks, .. } => {
                        ticks.iter().filter_map(|(_, p)| *p).collect()
                    }
                    _ => Vec::new(),
                };
                item.label.iter().map(|l| l.paragraph).chain(ticks)
            })
            .filter_map(|p| self.collected.paragraphs.get(p))
            .any(|paragraph| {
                paragraph.sources.iter().any(|s| unshown(s.location))
                    || paragraph.objects.iter().any(|o| unshown(o.location))
            })
    }

    /// The primitives of a drawing, by node and instance, that the step
    /// being written leaves out or hides (SPEC §10.4), as its PDF step page
    /// leaves them out.
    fn unshown(&self, drawing: &folio_core::text::TextDrawing) -> HashSet<(Span, Location)> {
        let hidden = |location: Location| !matches!(self.shown(location), Shown::Visible(_));
        let items = drawing
            .items
            .iter()
            .filter(|item| hidden(item.location))
            .map(|item| (item.span, item.location));
        // And the frame of a legend the step does not show, which layout
        // draws as a primitive of the legend's group.
        let legends = drawing
            .items
            .iter()
            .filter_map(|item| item.legend.as_ref())
            .filter(|slot| hidden(slot.legend.location))
            .map(|slot| (slot.legend.span, slot.legend.location));
        items.chain(legends).collect()
    }

    /// A label's paragraph as the shapes writer's runs and formulas, each
    /// in its look; `None` for one that holds what a text box cannot, such
    /// as an image.
    pub(super) fn label_pieces(
        &mut self,
        index: usize,
        fonts: &ThemeFonts,
    ) -> Option<Vec<folio_ooxml::shapes::Piece>> {
        use folio_ooxml::shapes::{Look, Piece};
        let paragraph = self.collected.paragraphs.get(index)?;
        // A picture, shown or hidden on this step, keeps the label a
        // picture too, with no room kept for it in text (D-1642-3).
        if paragraph.objects.iter().any(|o| o.image.is_some()) {
            return None;
        }
        let full = run_style(self.props, &paragraph.style);
        let mut placed = Vec::new();
        // The formulas the paragraph that holds the drawing has collected
        // so far stay its own.
        let outer = std::mem::take(&mut self.walk.inline_math);
        let runs = self.runs(paragraph, &TextStyle::default(), fonts, None, &mut placed);
        let math = std::mem::replace(&mut self.walk.inline_math, outer);
        if !placed.is_empty() {
            return None;
        }
        let look = |style: &TextStyle| {
            let font = style.font.as_ref().or(full.font.as_ref());
            Look {
                font: fonts.family(font).unwrap_or_else(|| fonts.minor.clone()),
                size: style.size.or(full.size).unwrap_or(1800),
                color: match style.color.or(full.color) {
                    Some(Color::Rgb(rgb)) => rgb,
                    _ => Rgb(0, 0, 0),
                },
                bold: style.bold.or(full.bold).unwrap_or(false),
                italic: style.italic.or(full.italic).unwrap_or(false),
                caps: style.caps.or(full.caps).unwrap_or(false),
                baseline: style.baseline.or(full.baseline).unwrap_or(0),
                spacing: style.spacing.unwrap_or(0),
                hidden: style.hidden,
            }
        };
        let mut pieces = Vec::new();
        let mut formulas = math.into_iter().peekable();
        // What the step hides keeps its place in the label's box and shows
        // nothing (SPEC §10.4), as body text a step hides does (#1262).
        for (i, run) in runs.iter().enumerate() {
            while let Some(m) = formulas.next_if(|m| m.at <= i) {
                pieces.push(Piece::Math {
                    look: look(&m.style),
                    math: m.math,
                    fallback: m.fallback,
                });
            }
            pieces.push(Piece::Run {
                text: run.text.clone(),
                look: look(&run.style),
                provenance: run.provenance,
            });
        }
        for m in formulas {
            pieces.push(Piece::Math {
                look: look(&m.style),
                math: m.math,
                fallback: m.fallback,
            });
        }
        Some(pieces)
    }
}

/// A display formula's paragraphs with their tabs placed: the middle and
/// the end of a text box's frame, inside its insets.
pub(super) fn math_tabs(mut body: TextBody, frame: Frame) -> TextBody {
    // A text box's left and right insets: 0.1in each.
    let inner = (frame.width - 2 * 91_440).max(0);
    for paragraph in &mut body.paragraphs {
        if paragraph.tabs.len() == 2 {
            paragraph.tabs[0].0 = inner / 2;
            paragraph.tabs[1].0 = inner;
        }
    }
    body
}

/// A formula of the build as Office Math: only its line `line`, or all of
/// it, set as a display or in the line.
pub(super) fn omml(
    math: &folio_core::text::TextMath,
    line: Option<usize>,
    display: bool,
    provenance: ProvenanceId,
) -> folio_ooxml::omml::Math {
    folio_ooxml::omml::Math {
        formula: math.formula.clone(),
        number: math.settings.number,
        vector: math.settings.vector,
        bold: math.settings.bold,
        line,
        display,
        // An inline formula in display style (SPEC §8.3, D-1333-3).
        enlarge: math
            .display_style()
            .then_some(folio_ooxml::omml::Enlarge::PowerPoint),
        upright_text: true,
        paragraph: false,
        provenance,
    }
}
