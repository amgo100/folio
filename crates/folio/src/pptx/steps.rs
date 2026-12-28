//! What a step of a slide shows, hides and restyles (SPEC §10.1).

use std::collections::{HashMap, HashSet};

use ecow::{EcoString, eco_format};
use folio_component::{Location, Value};
use folio_core::pipeline::slides::Slide;
use folio_core::pipeline::steps::{Effect, part_path};
use folio_core::style::ComputedStyle;
use folio_core::text::CollectedParagraph;
use folio_ooxml::deck::{Color, TextStyle};
use folio_ooxml::theme::Rgb;
use folio_syntax::Span;

use super::cx::Cx;
use super::styles::{ThemeFonts, run_style};

/// What a step shows of an element or a piece of text (SPEC §10.1).
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Shown {
    /// Shown, emphasised by an `#alert` with its effect where it has one.
    Visible(Option<Effect>),
    /// Its space kept, shown on a later step (`#uncover`, after a `#pause`,
    /// `steps:`, `reveal`).
    Hidden,
    /// Not there on this step (`#only`).
    Absent,
}

impl Shown {
    /// Formats text as the step shows it: hidden text keeps its space and
    /// shows nothing; an alert's `emphasis-effect` colours or bolds it.
    pub(super) fn apply(&self, style: &mut TextStyle) {
        match self {
            Self::Hidden => style.hidden = true,
            Self::Visible(Some(effect)) => match effect.name.as_str() {
                "color" => {
                    if let Some(Value::Color(c)) = effect.args.first() {
                        style.color = Some(Color::Rgb(Rgb(c.r, c.g, c.b)));
                    }
                }
                "bold" => style.bold = Some(true),
                _ => {}
            },
            Self::Visible(None) | Self::Absent => {}
        }
    }
}

/// What one step of a slide leaves out, hides, emphasises and restyles.
pub(super) struct StepView {
    pub absent: HashSet<Location>,
    pub hidden: HashSet<Location>,
    /// The elements it emphasises, with their `emphasis-effect`.
    pub alerted: HashMap<Location, Option<Effect>>,
    /// The pauses it has not reached: the text after each in its paragraph
    /// is hidden.
    pub pauses: Vec<Location>,
    /// The elements its `:step` rules restyle, with their style on it.
    pub restyled: HashMap<Location, ComputedStyle>,
    /// The parts of elements they restyle, by element and place below it,
    /// with their style on it.
    pub parts: HashMap<(Location, EcoString), ComputedStyle>,
    /// The pauses after which nothing is there at all, not even space.
    pub cut: Vec<Location>,
    /// Its number, from 1.
    pub number: u32,
    /// Whether it is a moment after the slide's steps ([`Slide::moments`]).
    pub moment: bool,
}

/// The styles of elements' markers and trailers by element, each with its
/// place below it.
pub(super) type PartStyles = HashMap<Location, Vec<(EcoString, ComputedStyle)>>;

/// Adds the markers and trailers of `node`, which stands at `above` below
/// its element, and of all it holds, where they have a look of their own.
fn part_styles(node: &folio_core::style::StyledNode, above: &str, out: &mut PartStyles) {
    use folio_core::style::{MARKER_PART, Piece, TRAILER_PART, TemplateBlock};
    let path = part_path(node, above).unwrap_or_default();
    let marker = node.marker_style();
    if *marker != node.style {
        let place = match path.as_str() {
            "" => MARKER_PART.into(),
            part => eco_format!("{part}/{MARKER_PART}"),
        };
        let parts = out.entry(node.location).or_default();
        parts.push((place, marker.clone()));
    }
    let trailer = (node.trailer.as_ref()).and_then(|trailer| trailer.body.as_ref()?.first());
    if let Some(Piece::Block(TemplateBlock { style, .. }) | Piece::Text { style, .. }) = trailer
        && *style != node.style
    {
        let parts = out.entry(node.location).or_default();
        parts.push((TRAILER_PART.into(), style.clone()));
    }
    for child in &node.children {
        part_styles(child, &path, out);
    }
}

/// The place in a paragraph of the first of `pauses` in it.
fn after_pauses(paragraph: &CollectedParagraph, pauses: &[Location]) -> Option<usize> {
    let own = paragraph.pauses.iter();
    let own = own.filter(|(_, pause)| pauses.contains(pause));
    own.map(|(at, _)| *at).min()
}

impl StepView {
    pub(super) fn new(
        slide: &Slide,
        step: u32,
        styles: Option<&folio_core::pipeline::steps::StepStyle>,
    ) -> Self {
        let state = slide.state(step);
        let alerted = slide
            .controls
            .iter()
            .filter(|c| state.alerted.contains(&c.location))
            .map(|c| (c.location, c.effects.emphasis.clone()))
            .collect();
        let pauses = slide
            .controls
            .iter()
            .filter(|c| state.pauses.contains(&c.location))
            .map(|c| c.location)
            .collect();
        Self {
            absent: state.absent.into_iter().collect(),
            hidden: state.hidden.into_iter().collect(),
            alerted,
            pauses,
            restyled: styles
                .map(|s| s.restyled.iter().cloned().collect())
                .unwrap_or_default(),
            parts: styles
                .map(|s| {
                    let parts = s.parts.iter().cloned();
                    parts.map(|(at, path, style)| ((at, path), style)).collect()
                })
                .unwrap_or_default(),
            cut: Vec::new(),
            number: step,
            moment: step > slide.last_step(),
        }
    }
}

impl<'a> Cx<'a> {
    /// The style of the element at `location` on the step being written:
    /// its style on it where a `:step` rule restyles it or what it
    /// inherits (SPEC §10.4), else `style`, as the text stage set it.
    pub(super) fn step_style<'s>(
        &'s self,
        location: Location,
        style: &'s ComputedStyle,
    ) -> &'s ComputedStyle {
        self.slide
            .step
            .as_ref()
            .and_then(|step| step.restyled.get(&location))
            .unwrap_or(style)
    }

    /// Whether a formula is bold on the step being written (SPEC §8.2,
    /// D-2056-1): by its style there, in which a bold alert has its weight.
    pub(super) fn math_bold(&self, math: &folio_core::text::TextMath) -> bool {
        let restyled =
            (self.slide.step.as_ref()).and_then(|step| step.restyled.get(&math.location));
        restyled.map_or(math.settings.bold, |style| {
            folio_core::text::math_weight(&math.formula, style, self.props)
                .unwrap_or_else(|| run_style(self.props, style).bold == Some(true))
        })
    }

    /// The marker or trailer of the element at `location` whose text is in
    /// `style`, by its place below the element: `None` for its other text,
    /// and where they have the look of its element.
    fn part_of(&self, location: Location, style: &ComputedStyle) -> Option<EcoString> {
        let parts = self.doc.part_styles.get_or_init(|| {
            let mut out = HashMap::new();
            part_styles(self.doc.styled_root, "", &mut out);
            out
        });
        let mut parts = parts.get(&location)?.iter();
        let (path, _) = parts.find(|(_, part)| part == style)?;
        Some(path.clone())
    }

    /// How text of `location` in `style` is set on the step being written.
    /// At a moment, text of a part of its template keeps the part's own
    /// style, in the colour the element's states give where it has the
    /// element's.
    pub(super) fn step_text(&self, location: Location, style: &ComputedStyle) -> TextStyle {
        if let Some(step) = &self.slide.step
            && let Some(path) = self.part_of(location, style)
        {
            // A part's style is its own: the step's where a rule restyles
            // the part or what it inherits.
            let part = step.parts.get(&(location, path));
            return run_style(self.props, part.unwrap_or(style));
        }
        let now = run_style(self.props, self.step_style(location, style));
        let moment = self.slide.step.as_ref().is_some_and(|step| step.moment);
        let Some(block) = self.blocks.get(&location).filter(|_| moment) else {
            return now;
        };
        if block.style == *style {
            return now;
        }
        let mut own = run_style(self.props, style);
        if own.color == run_style(self.props, &block.style).color {
            own.color = now.color;
        }
        own
    }

    /// Notes a run of `text` that a step sets in `style` where the text
    /// stage set it in `plain`, which needs a face the text stage did not
    /// set it in: another family, or bold or italic where it was not
    /// ([`super::Made::stepped`]). Runs of the same family, weight and style
    /// share one entry.
    pub(super) fn stepped(
        &mut self,
        style: &TextStyle,
        plain: &TextStyle,
        base: &TextStyle,
        text: &str,
        at: Span,
        fonts: &ThemeFonts,
    ) {
        let bold = style.over(base).bold == Some(true);
        let italic = style.over(base).italic == Some(true);
        // A title part's run is written in the master's title font,
        // whatever font a step gives it.
        let font = self.title.font.is_none() && style.font != plain.font;
        if !font
            && bold == (plain.over(base).bold == Some(true))
            && italic == (plain.over(base).italic == Some(true))
        {
            return;
        }
        let Some(family) = self.written_family(style, base, fonts) else {
            return;
        };
        let met = |e: &crate::docx::embed::Extra| {
            e.family == family && e.bold == bold && e.italic == italic
        };
        if !self.log.stepped.iter().any(met) {
            self.log.stepped.push(crate::docx::embed::Extra {
                family,
                bold,
                italic,
                text: text.to_owned(),
                span: Some(at),
            });
        }
    }

    /// What the step being written shows of the element at `location`:
    /// everything, without a step. Text after a pause in its paragraph is
    /// hidden by its place ([`Self::paused_from`]).
    pub(super) fn shown(&self, location: Location) -> Shown {
        let Some(step) = &self.slide.step else {
            return Shown::Visible(None);
        };
        let mut alert = None;
        let mut at = Some(location);
        let mut hidden = self.walk.hiding > 0;
        // Up the tree: an element is not there, or hidden, with what holds
        // it; the nearest alert emphasises it.
        // A tree, so the walk ends at the root; bounded all the same.
        for _ in 0..=self.parents.len() {
            let Some(here) = at else { break };
            if step.absent.contains(&here) {
                return Shown::Absent;
            }
            hidden |= step.hidden.contains(&here);
            if alert.is_none()
                && let Some(effect) = step.alerted.get(&here)
            {
                alert = Some(effect.clone());
            }
            at = self.parents.get(&here).copied();
        }
        if hidden {
            Shown::Hidden
        } else {
            Shown::Visible(alert.flatten())
        }
    }

    /// Where in a paragraph's text the step being written starts hiding
    /// what follows a pause it has not reached (SPEC §10.1): the place the
    /// text stage recorded for the first such pause in the paragraph.
    pub(super) fn paused_from(&self, paragraph: &CollectedParagraph) -> Option<usize> {
        after_pauses(paragraph, &self.slide.step.as_ref()?.pauses)
    }

    /// Where what follows a pause is not there, not even its space
    /// ([`StepView::cut`]).
    pub(super) fn cut_from(&self, paragraph: &CollectedParagraph) -> Option<usize> {
        after_pauses(paragraph, &self.slide.step.as_ref()?.cut)
    }
}
