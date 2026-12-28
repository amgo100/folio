//! What the checks of PPTX and DOCX share: the text pieces of the file, and
//! the boxes it draws as pictures.

use std::cell::RefCell;

use folio_component::{Location, SourceRef};
use folio_core::span_map::{source_ref, span};
use folio_syntax::Span;

use super::deck::shown_drawing;
use super::found::Found;
use super::hidden::Hidden;
use super::provenance::{Check, Follow, fragment, shows};
use super::search::{GAP, fold};

/// Adds to [`Found::drawn`] the words a paragraph of a Word header or
/// footer shows, of what `shown` says the variant shows: its runs, the
/// labels of its drawings and the text of its text boxes (#1221), each
/// drawing parted from the text around it.
pub(super) fn furniture_words(
    paragraph: &folio_ooxml::docx::Paragraph,
    shown: &dyn Fn(folio_ooxml::provenance::ProvenanceId) -> bool,
    found: &mut Found<'_>,
) {
    use folio_ooxml::docx::fields::{NESTED_START, quoted_texts};
    use folio_ooxml::docx::{Block, Inline, RowMerge, drawing::Floated};
    fn blocks(
        of: &[Block],
        shown: &dyn Fn(folio_ooxml::provenance::ProvenanceId) -> bool,
        found: &mut Found<'_>,
    ) {
        for block in of {
            match block {
                Block::Paragraph(paragraph) => furniture_words(paragraph, shown, found),
                Block::Table(table) => {
                    let cells = table.rows.iter().flat_map(|row| &row.cells);
                    for cell in cells.filter(|c| c.merge != RowMerge::Continue) {
                        blocks(&cell.content, shown, found);
                    }
                }
            }
        }
    }
    for inline in &paragraph.content {
        if let Inline::Run(run) = inline
            && shown(run.provenance)
        {
            found.drawn.push_str(&run.text);
            continue;
        }
        found.drawn.push(GAP);
        match inline {
            // A field that chooses its text by the page (D-1027-1) shows
            // each on some page.
            Inline::Field(field)
                if field.instruction.contains(NESTED_START) && shown(field.provenance) =>
            {
                for text in quoted_texts(&field.instruction) {
                    found.drawn.push_str(&text);
                    found.drawn.push(GAP);
                }
            }
            Inline::Drawing(drawing) => shown_drawing(&drawing.drawing, shown, false, found),
            Inline::Anchored(anchored) => match &anchored.content {
                Floated::Drawing(drawing) => shown_drawing(&drawing.drawing, shown, false, found),
                Floated::TextBox(boxed) => blocks(boxed, shown, found),
                Floated::Picture(_) => {}
            },
            _ => {}
        }
        found.drawn.push(GAP);
    }
    found.drawn.push(GAP);
}

/// Checks the text pieces the runs of an Office file hold
/// ([`crate::pptx::Piece`]): a piece of a hidden node is a leak by
/// provenance, in `what`, and the text of the variant shows is added to
/// [`Found::drawn`]: a piece of a text node it shows, where it is that
/// node's text, and a piece of another node it shows, which is text it
/// generates (a reference, a marker, a template's words), standing among
/// the rest (#570).
pub(super) fn shown_pieces(
    hidden: &Hidden,
    pieces: &[crate::pptx::Piece],
    instance: &dyn Fn(Location) -> Option<Span>,
    node: &dyn Fn(SourceRef) -> Option<Span>,
    what: &'static str,
    found: &mut Found<'_>,
) {
    for piece in pieces {
        // A space or a mark holds no letter or digit of anything hidden,
        // as [`shows`] has it for a glyph.
        if !piece.text.chars().any(char::is_alphanumeric) {
            let space = piece.text.is_empty() || piece.text.chars().all(char::is_whitespace);
            if space {
                found.drawn.push(' ');
            }
            continue;
        }
        let source = source_ref(piece.source);
        if let Some(leak) = instance(piece.location).or_else(|| node(source)) {
            found.provenance(leak, what);
            found.drawn.push(GAP);
            continue;
        }
        let shown = !source.is_detached()
            && !hidden.common.contains(&source)
            && match hidden.shown_texts.get(&source) {
                // The bytes of one of the node's texts that the piece
                // names; where it names the node as a whole, the text of a
                // node with one text that holds it.
                Some(texts) => {
                    let drawn = fold(&piece.text);
                    texts.iter().any(|t| match t.get(piece.within.clone()) {
                        Some(part) if piece.exact => fold(part) == drawn,
                        Some(part) => fold(part).contains(&drawn),
                        None => fold(t).contains(&drawn),
                    })
                }
                None => hidden.shown_sources.contains(&source),
            };
        match shown {
            true => found.drawn.push_str(&piece.text),
            // What is not shown splits the shown text around it.
            false => found.drawn.push(GAP),
        }
    }
}

/// Checks the boxes of Folio's layout that an Office file draws as
/// pictures, as a PDF's pages are checked.
pub(super) fn exported_boxes(
    hidden: &Hidden,
    exported: &[folio_component::Fragment],
    instance: &dyn Fn(Location) -> Option<Span>,
    node: &dyn Fn(SourceRef) -> Option<Span>,
    found: &mut Found<'_>,
) {
    let shown = |source: SourceRef| hidden.shown_sources.contains(&source);
    let emptied = |location: Location| -> Option<Span> {
        (location != Location::DETACHED && hidden.emptied.contains(&location))
            .then(|| span(location.source))
    };
    let follow = RefCell::new(Follow::default());
    let shows = |glyph: &folio_component::Glyph, text: &str| {
        shows(hidden, &mut follow.borrow_mut(), glyph, text)
    };
    let check = Check {
        shown: &shown,
        shows: &shows,
        instance,
        node,
        emptied: &emptied,
    };
    for exported in exported {
        fragment(exported, &check, None, false, found);
        found.drawn.push(GAP);
    }
}

/// A formula's text as an Office file holds it: the text of its Office
/// Math runs (SPEC §8.3), or its reading where it is too large for them.
pub(super) fn formula_text(math: &folio_core::text::TextMath, display: bool) -> String {
    let omml = folio_ooxml::omml::Math {
        formula: math.formula.clone(),
        number: math.settings.number,
        vector: math.settings.vector,
        bold: math.settings.bold,
        line: None,
        display,
        // As the DOCX writer has it: the size does not change the text.
        enlarge: math
            .display_style()
            .then_some(folio_ooxml::omml::Enlarge::Word(20)),
        upright_text: false,
        paragraph: display,
        provenance: folio_ooxml::provenance::ProvenanceId(0),
    };
    folio_ooxml::omml::text(&omml)
        .unwrap_or_else(|| math.formula.reading(&math.settings.number).to_string())
}

/// A formula that is one quantity alone, which Office files get as its
/// text (D-969-1).
pub(super) fn lone_quantity(formula: &folio_math::Formula) -> Option<&folio_math::MathCall> {
    formula.lone_text_call()
}
