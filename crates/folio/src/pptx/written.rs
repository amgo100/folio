//! The text a deck's slides hold, by the family and style PowerPoint sets
//! it in, for the faces embedded (SPEC §2.5, #1897). It is read from the
//! finished slides, since they hold text the text stage sets otherwise or
//! not at all: a quantity written as its text (D-969-1), the reading of a
//! formula too large for Office Math, and speaker notes.

use std::collections::{BTreeMap, BTreeSet};

use folio_component::Location;
use folio_ooxml::deck::{
    Bullet, Deck, DeckSlide, FontRef, Master, Shape, TableCell, TextBody, TextStyle,
};
use folio_ooxml::provenance::ProvenanceId;
use folio_syntax::Span;

use super::styles::ThemeFonts;
use crate::docx::embed::{Extra, extra, labels};

/// The text of the slides of `deck`, one entry for each family and style,
/// with the first place it comes from in `provenance`. Text in a font of a
/// template's own, which Folio does not know, is left out. The masters'
/// and layouts' text and the slides' furniture are not here: the deck
/// collects them where it makes them.
pub(super) fn written(
    deck: &Deck,
    fonts: &ThemeFonts,
    provenance: &[(Span, Location)],
) -> Vec<Extra> {
    let mut out = Written {
        fonts,
        provenance,
        on_template: deck.template.is_some(),
        looks: BTreeMap::new(),
    };
    for slide in &deck.slides {
        let master = match slide.master {
            0 => &deck.master,
            k => deck.others.get(k - 1).unwrap_or(&deck.master),
        };
        out.slide(slide, master);
    }
    out.looks
        .into_iter()
        .map(|((family, bold, italic), (chars, span))| Extra {
            family,
            bold,
            italic,
            text: chars.into_iter().collect(),
            span,
        })
        .collect()
}

/// A family, bold and italic.
type Style = (String, bool, bool);

struct Written<'a> {
    fonts: &'a ThemeFonts,
    provenance: &'a [(Span, Location)],
    on_template: bool,
    /// The characters in each style, and the first place.
    looks: BTreeMap<Style, (BTreeSet<char>, Option<Span>)>,
}

impl Written<'_> {
    fn slide(&mut self, slide: &DeckSlide, master: &Master) {
        // What a run takes where it says nothing: its placeholder's style
        // on the master, a template's being unknown, or in a shape of its
        // own the theme's body font.
        let placeholder = |style: &TextStyle, slot: FontRef| match self.on_template {
            true => TextStyle::default(),
            false => TextStyle {
                font: Some(style.font.clone().unwrap_or(slot)),
                ..style.clone()
            },
        };
        let title = placeholder(&master.title_on(slide.layout), FontRef::Major);
        let body = placeholder(&master.body, FontRef::Minor);
        let own = TextStyle {
            font: Some(FontRef::Minor),
            ..TextStyle::default()
        };
        if let Some(text) = &slide.title {
            self.body(text, &title);
        }
        for text in slide.body.iter().chain(slide.areas.iter().map(|a| &a.body)) {
            self.body(text, &body);
        }
        if let Some(text) = &slide.notes {
            self.body(text, &own);
        }
        for shape in slide.behind.iter().chain(&slide.shapes) {
            self.shape(shape, &body, &own);
        }
    }

    /// The text of a shape, `body` being the style of the master's body
    /// text and `own` that of a text box.
    fn shape(&mut self, shape: &Shape, body: &TextStyle, own: &TextStyle) {
        match shape {
            // The fallback of a formula is for applications that do not
            // read Office Math, not PowerPoint.
            Shape::Text { body: text, .. } | Shape::Math { body: text, .. } => {
                self.body(text, own);
            }
            Shape::Table { table, .. } => {
                let cells = table.rows.iter().flat_map(|(_, cells)| cells);
                for cell in cells {
                    if let TableCell::Cell { body: text, .. } = cell {
                        self.body(text, own);
                    }
                }
            }
            Shape::Group {
                panels,
                backdrop,
                ruled,
                ..
            } => {
                for panel in panels {
                    self.body(&panel.body, if panel.master_text { body } else { own });
                }
                let ruled = ruled.as_ref().map(|(_, drawing)| drawing);
                for drawing in backdrop.iter().chain(ruled) {
                    self.drawing(drawing);
                }
            }
            Shape::Callout { panel, .. } => self.body(&panel.body, own),
            Shape::Drawing { drawing, .. } => self.drawing(drawing),
            Shape::Picture { .. } | Shape::Lone { .. } => {}
        }
    }

    fn body(&mut self, text: &TextBody, base: &TextStyle) {
        for paragraph in &text.paragraphs {
            for (at, run) in paragraph.runs.iter().enumerate() {
                let style = run.style.over(base);
                let Some(family) = self.fonts.family(style.font.as_ref()) else {
                    continue;
                };
                let mut own = extra(
                    &family,
                    style.bold == Some(true),
                    style.italic == Some(true),
                    &run.text,
                );
                // PowerPoint numbers the paragraph itself, in the look of
                // its first run, whose own characters its face may lack.
                if at == 0 && matches!(paragraph.bullet, Bullet::Number(_)) {
                    own.text.push('.');
                }
                // A bullet or number in a font of its own, in the weight
                // and slant of the first run (D-2050-1).
                if at == 0
                    && let Some(font) = &paragraph.marker.font
                    && let Some(family) = self.fonts.family(Some(font))
                {
                    let text = match paragraph.bullet {
                        Bullet::None => String::new(),
                        Bullet::Inherit => "\u{2022}".to_owned(),
                        Bullet::Number(n) => format!("{n}."),
                    };
                    self.add(extra(&family, own.bold, own.italic, &text), run.provenance);
                }
                self.add(own, run.provenance);
            }
        }
    }

    fn drawing(&mut self, drawing: &folio_ooxml::shapes::Drawing) {
        let mut found = Vec::new();
        labels(&drawing.items, &mut found);
        for label in found {
            self.add(label, drawing.provenance);
        }
    }

    fn add(&mut self, text: Extra, at: ProvenanceId) {
        let span = self.provenance.get(at.0 as usize).map(|(span, _)| *span);
        let (chars, first) = self
            .looks
            .entry((text.family, text.bold, text.italic))
            .or_default();
        // Spaces, line breaks and tabs need no face.
        chars.extend(text.text.chars().filter(|c| !c.is_whitespace()));
        if first.is_none() {
            *first = span.filter(|span| !span.is_detached());
        }
    }
}
