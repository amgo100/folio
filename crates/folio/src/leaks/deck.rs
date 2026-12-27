//! The leak check of a PPTX build (#102).

use ecow::{EcoVec, eco_format};
use folio_component::{Location, SourceRef};
use folio_core::db::{Build, Db};
use folio_core::diag::Diagnostic;
use folio_core::span_map::{source_ref, span};
use folio_syntax::{DiagSpan, Span};

use crate::pipeline::emit;

use super::LEAK_UNSEARCHED;
use super::found::Found;
use super::hidden::Hidden;
use super::office::{exported_boxes, shown_pieces};
use super::search::{GAP, normalise, search_in};

/// The leak check of a PPTX build (#102): the provenance of every run,
/// picture and shape of its deck and of the boxes it draws as pictures,
/// and the text of the written file, read from the OOXML text model with
/// runs joined ([`folio_ooxml::extract::extract_text`]): its slides and
/// notes pages, its other parts, its SVG pictures and its alternate
/// descriptions.
pub(super) fn pptx_leaks(db: &dyn Db, build: Build<'_>) -> Option<EcoVec<Diagnostic>> {
    // The states its elements are in are those the deck shows.
    let hidden = Hidden::of(db, crate::pipeline::pptx_build(db, build))?;
    if hidden.is_empty() {
        return Some(EcoVec::new());
    }
    let variant = build.variant(db).clone();
    let mut found = Found::of(variant.as_ref().map(|v| v.as_str()), "PowerPoint file");
    let made = crate::pipeline::pptx_made(db, build).as_ref()?;
    let allow: Vec<String> = build
        .project(db)
        .manifest(db)
        .leaks
        .allow
        .iter()
        .map(|phrase| normalise(&phrase.v))
        .collect();
    found.files = Some((db, build.project(db)));
    let written = emit(db, build).as_ref();
    let searched = check_deck(&hidden, made, written.map(|b| &b[..]), &allow, &mut found);
    let why = match searched {
        None => Some("not searched for leaked text, as it could not be written or read"),
        Some(0) => None,
        Some(_) => Some("not all searched for leaked text, as parts of it could not be read"),
    };
    if let Some(why) = why {
        let at = folio_core::pipeline::step_styled(db, build)
            .map_or(DiagSpan::from(Span::detached()), |s| s.root.span.into());
        found.diagnostics.push(
            Diagnostic::warning(
                at,
                eco_format!("the PowerPoint file of {} was {why}", found.variant),
            )
            .with_code(LEAK_UNSEARCHED),
        );
    }
    Some(found.diagnostics)
}

/// Checks a deck and the file written from it (`written`, `None` where it
/// could not be written) for what `hidden` holds; `allow` as for
/// [`search`](super::search::search). How many of the file's text parts could not be read, or
/// `None` where its text was not searched at all.
pub(super) fn check_deck(
    hidden: &Hidden,
    made: &crate::pptx::Made,
    written: Option<&[u8]>,
    allow: &[String],
    found: &mut Found<'_>,
) -> Option<usize> {
    let instance = |location: Location| -> Option<Span> {
        (location != Location::DETACHED && hidden.locations.contains(&location))
            .then(|| span(location.source))
    };
    let node = |source: SourceRef| -> Option<Span> {
        (!source.is_detached() && hidden.sources.contains(&source)).then(|| span(source))
    };
    // What each run, picture and shape names: its paragraph's or its own
    // node and the innermost instance it is in.
    for (at, location) in &made.provenance {
        if let Some(leak) = instance(*location).or_else(|| node(source_ref(*at))) {
            found.provenance(leak, "the text, a picture or a shape of a slide");
        }
    }
    // The text the variant shows, piece by piece as the runs hold it.
    shown_pieces(
        hidden,
        &made.pieces,
        &instance,
        &node,
        "the text of a slide",
        found,
    );
    // The alternate descriptions of pictures, and the text that stands
    // for a picture that could not be drawn, of what the variant shows.
    let shown_id = |id: folio_ooxml::provenance::ProvenanceId| {
        made.provenance
            .get(id.0 as usize)
            .is_some_and(|(at, location)| {
                let source = source_ref(*at);
                instance(*location).is_none()
                    && !hidden.common.contains(&source)
                    && hidden.shown_sources.contains(&source)
            })
    };
    for slide in &made.deck.slides {
        let pictures = slide
            .pictures
            .iter()
            .map(|(p, _)| p)
            .chain(slide.shapes.iter().filter_map(|shape| match shape {
                folio_ooxml::deck::Shape::Picture { picture, .. } => Some(picture),
                // A display formula's picture, where `a14:m` is not read.
                folio_ooxml::deck::Shape::Math { fallback, .. } => match &**fallback {
                    folio_ooxml::deck::Shape::Picture { picture, .. } => Some(picture),
                    _ => None,
                },
                _ => None,
            }));
        for picture in pictures {
            if shown_id(picture.provenance) {
                found.drawn.push_str(&picture.alt);
                found.drawn.push(GAP);
            }
        }
        // Drawings written as shapes (SPEC §9.4): their descriptions and
        // their labels' text, of what the variant shows.
        for shape in slide.shapes.iter().chain(&slide.behind) {
            match shape {
                folio_ooxml::deck::Shape::Drawing { drawing, .. }
                | folio_ooxml::deck::Shape::Group {
                    backdrop: Some(drawing),
                    ..
                } => shown_drawing(drawing, &shown_id, true, found),
                _ => {}
            }
        }
        // The text boxes, a display formula's and its fallback's, and the
        // formulas of the title, the body, groups' panels and tables' cells.
        let mut bodies: Vec<(&folio_ooxml::deck::TextBody, bool)> = Vec::new();
        for shape in &slide.shapes {
            match shape {
                folio_ooxml::deck::Shape::Text { body, .. } => bodies.push((body, true)),
                folio_ooxml::deck::Shape::Math { body, fallback, .. } => {
                    bodies.push((body, true));
                    if let folio_ooxml::deck::Shape::Text { body, .. } = &**fallback {
                        bodies.push((body, true));
                    }
                }
                folio_ooxml::deck::Shape::Group { panels, .. } => {
                    bodies.extend(panels.iter().map(|p| (&p.body, false)));
                }
                folio_ooxml::deck::Shape::Callout { panel, .. } => {
                    bodies.push((&panel.body, false));
                }
                // A table's cells, whose formulas are Office Math as a text
                // box's are (#1068); their runs are pieces already.
                folio_ooxml::deck::Shape::Table { table, .. } => {
                    bodies.extend(table.rows.iter().flat_map(|(_, cells)| cells).filter_map(
                        |cell| match cell {
                            folio_ooxml::deck::TableCell::Cell { body, .. } => Some((body, false)),
                            _ => None,
                        },
                    ));
                }
                _ => {}
            }
        }
        bodies.extend(slide.title.iter().chain(&slide.body).map(|b| (b, false)));
        bodies.extend(slide.areas.iter().map(|a| (&a.body, false)));
        // Its own footer's words, which the stylesheet gives (#1638): not
        // the fields it reads, as a Word header's fields are not counted.
        // The slide's furniture boxes, whose runs hold the stylesheet's
        // words and fields' results alike, are not counted either.
        for piece in slide.footer.iter().flatten() {
            if let folio_ooxml::deck::FooterPiece::Text(text) = piece {
                found.drawn.push_str(text);
                found.drawn.push(GAP);
            }
        }
        for (body, runs) in bodies {
            for paragraph in &body.paragraphs {
                // The placeholders' and panels' runs are pieces already.
                for run in paragraph.runs.iter().filter(|_| runs) {
                    if shown_id(run.provenance) {
                        found.drawn.push_str(&run.text);
                        found.drawn.push(GAP);
                    }
                }
                // Formulas, as the text of their Office Math runs.
                for math in &paragraph.math {
                    if shown_id(math.math.provenance)
                        && let Some(text) = folio_ooxml::omml::text(&math.math)
                    {
                        found.drawn.push_str(&text);
                        found.drawn.push(GAP);
                    }
                }
            }
        }
    }
    // What the slide masters' backdrops say (SPEC §7.1), which the
    // stylesheets give, as they give a page's headers.
    let unhidden = |id: folio_ooxml::provenance::ProvenanceId| {
        made.provenance
            .get(id.0 as usize)
            .is_some_and(|(at, location)| {
                instance(*location).is_none()
                    && node(source_ref(*at)).is_none()
                    && !hidden.common.contains(&source_ref(*at))
            })
    };
    for backdrops in &made.deck.backdrops {
        for shape in backdrops
            .master
            .iter()
            .chain(backdrops.layouts.iter().flatten())
        {
            shown_drawing(&shape.drawing, &unhidden, false, found);
        }
    }
    // And the backdrops of slides that draw their own (#1638), and the
    // drawings of their headers and footers (D-2058-2).
    for shape in made
        .deck
        .slides
        .iter()
        .flat_map(|s| (s.backdrop.iter().flatten()).chain(&s.furniture_drawings))
    {
        shown_drawing(&shape.drawing, &unhidden, false, found);
    }
    // The boxes drawn as pictures, as a PDF's pages are checked.
    exported_boxes(hidden, &made.exported, &instance, &node, found);
    let extracted = written.and_then(folio_ooxml::extract::extract_text)?;
    search_in(hidden, &extracted.pages, &extracted.strings, allow, found);
    Some(extracted.unread)
}

/// Adds to [`Found::drawn`] the description and the labels' text of a
/// drawing written as shapes, where `shown` says the variant shows them:
/// its runs, and its formulas as their Office Math runs and, where the
/// file writes them as a slide's fallback (`readings`), their readings.
pub(super) fn shown_drawing(
    drawing: &folio_ooxml::shapes::Drawing,
    shown: &dyn Fn(folio_ooxml::provenance::ProvenanceId) -> bool,
    readings: bool,
    found: &mut Found<'_>,
) {
    use folio_ooxml::shapes::Piece;
    if shown(drawing.provenance) {
        found.drawn.push_str(&drawing.alt);
        found.drawn.push(GAP);
    }
    for label in drawing.labels() {
        for piece in &label.pieces {
            match piece {
                Piece::Run {
                    text, provenance, ..
                } if shown(*provenance) => found.drawn.push_str(text),
                Piece::Math { math, fallback, .. } if shown(math.provenance) => {
                    if let Some(text) = folio_ooxml::omml::text(math) {
                        found.drawn.push_str(&text);
                        found.drawn.push(GAP);
                    }
                    if readings {
                        found.drawn.push_str(fallback);
                    }
                }
                _ => {}
            }
            found.drawn.push(GAP);
        }
    }
}
