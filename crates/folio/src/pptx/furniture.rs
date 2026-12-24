//! Page furniture on PowerPoint's slides (SPEC §7.8, §11.3, #1638): each
//! slide's header and footer, as Folio sets them on the slide's page, as
//! text boxes of the slide's own, named after their part
//! (`Folio: header`), in front of everything else and never animated. A
//! part that shows the slide's number alone is PowerPoint's slide-number
//! field.

use std::ops::Range;

use folio_component::{Abs, FragmentItem, Point};
use folio_core::layout::{FurniturePart, Pages, PartAlign};
use folio_core::pipeline::slides::Slides;
use folio_core::style::TemplateDrawing;
use folio_ooxml::deck::{
    Align, BackdropShape, DeckRun, DeckSlide, Frame, FurnitureBox, Paragraph, TextBody,
};
use folio_ooxml::provenance::ProvenanceId;

use super::{Cx, ThemeFonts, emu, run_style};
use crate::docx::embed::Extra;

/// Gives each slide of `fitted` the furniture of its source slide's first
/// page in `pages`: `groups` holds the slides each source slide made, by
/// its index in `slides`, and `scale` is from Folio's slide to
/// PowerPoint's. Returns the furniture's text in its fonts, for the faces
/// embedded.
pub(super) fn apply(
    cx: &mut Cx<'_>,
    pages: &Pages,
    slides: &Slides,
    fitted: &mut [DeckSlide],
    groups: &[(usize, Range<usize>, usize)],
    scale: (f64, f64),
    fonts: &ThemeFonts,
) -> Vec<Extra> {
    if pages.pages.iter().all(|page| page.furniture.is_empty()) {
        return Vec::new();
    }
    let starts = folio_core::layout::slide_starts(pages, slides);
    let mut text = Vec::new();
    let mut reported = Vec::new();
    for (group, range, _) in groups {
        let Some(page) = starts
            .get(*group)
            .copied()
            .flatten()
            .and_then(|p| pages.pages.get(p))
        else {
            continue;
        };
        let mut boxes = Vec::new();
        let mut drawings = Vec::new();
        for part in &page.furniture {
            // What names the text: the first glyph's node and instance.
            let (span, location) = first_glyph(&part.fragment).unwrap_or((
                folio_syntax::Span::detached(),
                folio_component::Location::DETACHED,
            ));
            let provenance = cx.id(span, location);
            // A piece's box, its padding, border and background, is not
            // drawn: its text is (D-1331-1).
            if part.pieces && !reported.contains(&("piece", part.part.clone())) {
                reported.push(("piece", part.part.clone()));
                cx.render
                    .unsupported
                    .push(("piece", format!("page {}", part.part), provenance));
            }
            if let Some(drawing) = &part.drawing {
                match shapes(cx, part, drawing, scale, &mut text) {
                    Ok(shown) => drawings.extend(shown),
                    Err(at) if !reported.contains(&("drawing", part.part.clone())) => {
                        reported.push(("drawing", part.part.clone()));
                        let element = format!("page {}", part.part);
                        cx.render.unsupported.push(("drawing", element, at));
                    }
                    Err(_) => {}
                }
                continue;
            }
            // A page's number or count among other text is Folio's, as its
            // pages number the slide, not PowerPoint's own.
            if part.numbered && !reported.contains(&("page-number", part.part.clone())) {
                reported.push(("page-number", part.part.clone()));
                cx.render.unsupported.push((
                    "page-number",
                    format!("page {}", part.part),
                    provenance,
                ));
            }
            let runs: Vec<DeckRun> = part
                .runs
                .iter()
                .filter(|(run, _)| !run.is_empty())
                .map(|(run, style)| {
                    let own = run_style(cx.props, style);
                    let family = fonts
                        .family(own.font.as_ref())
                        .unwrap_or_else(|| fonts.minor.clone());
                    text.push(Extra {
                        family,
                        bold: own.bold.unwrap_or(false),
                        italic: own.italic.unwrap_or(false),
                        text: run.to_string(),
                        span: Some(span),
                    });
                    DeckRun {
                        text: run.to_string(),
                        style: fonts.refer(&own),
                        provenance,
                    }
                })
                .collect();
            if runs.is_empty() {
                continue;
            }
            let scaled = |abs: Abs, by: f64| (emu(abs) as f64 * by).round() as i64;
            boxes.push(FurnitureBox {
                name: format!("Folio: {}", part.part),
                frame: Frame {
                    x: scaled(part.at.x, scale.0),
                    y: scaled(part.at.y, scale.1),
                    width: scaled(part.fragment.size.width, scale.0).max(1),
                    height: scaled(part.fragment.size.height, scale.1).max(1),
                },
                body: TextBody {
                    paragraphs: vec![{
                        let mut paragraph = Paragraph::new(runs);
                        // Set against the edge Folio sets it against, so
                        // that it grows from there in another font.
                        paragraph.align = match part.align {
                            PartAlign::Start => None,
                            PartAlign::Center => Some(Align::Center),
                            PartAlign::End => Some(Align::End),
                        };
                        paragraph
                    }],
                    shrink: None,
                    columns: None,
                    grows: false,
                    // Centred in its box by the box's own body properties.
                    anchor: None,
                },
                number: part.number,
            });
        }
        for slide in fitted.get_mut(range.clone()).into_iter().flatten() {
            slide.furniture = boxes.clone();
            slide.furniture_drawings = drawings.clone();
        }
    }
    text
}

/// A drawing of page furniture as shapes where Folio draws it on the slide
/// (D-2058-1), decoration without a description; `None` for one that draws nothing,
/// and an error where shapes cannot show it.
fn shapes(
    cx: &mut Cx<'_>,
    part: &FurniturePart,
    drawing: &TemplateDrawing,
    scale: (f64, f64),
    text: &mut Vec<Extra>,
) -> Result<Option<BackdropShape>, ProvenanceId> {
    let (db, build) = (cx.db, cx.render.build);
    let Some(drawn) = folio_core::layout::drawn_furniture(db, build, drawing) else {
        return Ok(None);
    };
    let Some(first) = drawn.drawing.items.first() else {
        return Ok(None);
    };
    let provenance = cx.id(first.provenance.span, first.provenance.location);
    let fonts = folio_core::fonts::fonts(db, build.project(db));
    let props = cx.props;
    let size = part.fragment.size;
    let made = crate::office_shapes::drawing(
        drawn.drawing,
        size,
        Point::new(Abs::zero(), size.height),
        &format!("Folio: {} drawing", part.part),
        provenance,
        &mut crate::office_shapes::Names {
            id: &mut |span, location| cx.id(span, location),
            label: &mut |label| {
                let paragraph = drawn.text.paragraphs.get(label.paragraph)?;
                Some(crate::office_backdrops::runs(
                    std::slice::from_ref(paragraph),
                    props,
                    fonts,
                    provenance,
                ))
            },
        },
    );
    if folio_ooxml::shapes::coverage(&made).is_err() {
        return Err(provenance);
    }
    // Its labels' text in its fonts, for the faces embedded.
    for piece in made.labels().iter().flat_map(|label| &label.pieces) {
        if let folio_ooxml::shapes::Piece::Run {
            text: own, look, ..
        } = piece
        {
            text.push(Extra {
                family: look.font.clone(),
                bold: look.bold,
                italic: look.italic,
                text: own.clone(),
                span: Some(first.provenance.span),
            });
        }
    }
    let scaled = |abs: Abs, by: f64| (emu(abs) as f64 * by).round() as i64;
    Ok(Some(BackdropShape {
        frame: Frame {
            x: scaled(part.at.x, scale.0),
            y: scaled(part.at.y, scale.1),
            width: scaled(size.width, scale.0),
            height: scaled(size.height, scale.1),
        },
        drawing: made,
    }))
}

/// The source node and instance of the first glyph a fragment shows.
fn first_glyph(
    fragment: &folio_component::Fragment,
) -> Option<(folio_syntax::Span, folio_component::Location)> {
    for (_, item) in &fragment.items {
        match item {
            FragmentItem::Text(run) => {
                let glyph = run.glyphs.first()?;
                return Some((folio_core::span_map::span(glyph.source.0), run.instance(0)));
            }
            FragmentItem::Group(group) => {
                if let Some(found) = first_glyph(group) {
                    return Some(found);
                }
            }
            _ => {}
        }
    }
    None
}
