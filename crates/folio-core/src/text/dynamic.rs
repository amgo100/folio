//! Dynamic elements in a line: the space they keep for what they show
//! later, and the fonts it needs (SPEC §10.5).

use ecow::{EcoString, eco_format};
use folio_component::{Abs, Value};
use folio_text::{OBJECT, Paragraph, SegmentKind, TextFont};

use crate::diag::{self, Diagnostic};
use crate::eval::{self, Element};
use crate::style::StyledNode;
use crate::style::builtin_id;

use super::Collector;
use super::builder::{Builder, PieceKind};
use super::types::{CollectedParagraph, Spacer, TextObject, TextSource};

impl Collector<'_> {
    /// Checks a dynamic element's renderings at the extremes of its
    /// published values against the box `reserve` gives it (SPEC §10.5),
    /// each set alone in the element's style, and returns that box:
    /// `reserve: auto` takes the largest rendering, which they all fit.
    /// `None` for an element that is not dynamic, or whose renderings
    /// cannot be set.
    pub(super) fn check_reserve(
        &mut self,
        element: &Element,
        node: &StyledNode,
    ) -> Option<crate::runtime::Reserved> {
        let style = &node.style;
        // A fast path: only a component's element with a runtime behaviour
        // is dynamic.
        if element.name.namespace.is_none()
            || !crate::runtime::is_dynamic(self.db, self.project, element)
        {
            return None;
        }
        let reserve = style.value(self.props, builtin_id!("reserve"));
        // Numbers in the language of their text, as `qty` sets them; words
        // in the document's, as evaluation lowers them.
        let lang = self.settings(style, element.span).lang;
        let format = crate::locale::number_format(
            &lang,
            style.value(self.props, builtin_id!("decimal-marker")),
        );
        let language = self.project.manifest(self.db).project.lang.v.language();
        let props = self.props;
        let keyword = |property: &str| crate::variants::select::keyword_of(style, props, property);
        let mut texts =
            crate::runtime::renderings(self.db, self.build, element, &language, &format, &keyword)?;
        if texts.is_empty() {
            return None;
        }
        let string = match reserve {
            Some(Value::Str(s)) => {
                texts.push(s.clone());
                true
            }
            _ => false,
        };
        let measured = self.set_alone(element, node, &texts)?;
        let widths = self.widths(&measured);
        let shown = texts.len() - usize::from(string);
        self.check_fonts(element, &texts, &measured[..shown]);
        // The widest rendering, the first of them on a tie.
        let widest = (0..shown).fold(0, |best, i| if widths[i] > widths[best] { i } else { best });
        // `auto`: the box of the largest rendering, which every one fits.
        if matches!(reserve, None | Some(Value::Auto)) {
            return Some(crate::runtime::Reserved {
                width: Some(widths[widest]),
                height: None,
            });
        }
        let reserved =
            crate::runtime::Reserved::of(reserve, string.then(|| widths[texts.len() - 1]))?;
        let size = match style.value(self.props, builtin_id!("font-size")) {
            Some(Value::Length(size)) => *size,
            _ => Abs::pt(11.0),
        };
        let overflow = style.value(self.props, builtin_id!("overflow"));
        if let Some(diagnostic) = crate::runtime::overflow(
            element,
            &reserved,
            &texts[widest],
            widths[widest],
            size,
            overflow,
        ) && self
            .reported
            .insert(eco_format!("reserve:{:?}", element.span))
        {
            diag::report(self.db, diagnostic);
        }
        Some(reserved)
    }

    /// Appends the space a dynamic element keeps after what it shows, the
    /// text from `start` of `out`, so that its box is `reserved` (SPEC
    /// §10.5): the width the shown text does not fill, measured in the
    /// styles it is set in, and the box's height above the baseline. A
    /// width that is a share of the body's, which the text stage does not
    /// know, keeps no width. Nothing where the shown text fills the box.
    pub(super) fn keep_box(
        &mut self,
        element: &Element,
        node: &StyledNode,
        out: &mut Builder,
        start: usize,
        reserved: &crate::runtime::Reserved,
    ) {
        // An element that shows nothing keeps no box.
        if out.text.len() <= start {
            return;
        }
        // What it shows, measured where it is only text: the width of an
        // object in it (a formula, an image) is not known here, so then no
        // width is kept.
        let shown = self.measure_shown(element, node, out, start);
        let width = match (reserved.width, shown) {
            (Some(w), Some(shown)) => (w - shown).max(Abs::zero()),
            _ => Abs::zero(),
        };
        let size = match node.style.value(self.props, builtin_id!("font-size")) {
            Some(Value::Length(size)) => *size,
            _ => Abs::pt(11.0),
        };
        let height = reserved.height.filter(|h| *h > size).unwrap_or(Abs::zero());
        if width <= Abs::zero() && height <= Abs::zero() {
            return;
        }
        // A quotation mark the shown text ends with takes its form as at the
        // end of text, not from the space after it.
        out.flush_quote(None);
        let at = out.text.len();
        out.text.push(OBJECT);
        out.objects.push(TextObject {
            at,
            element: element.name.clone(),
            span: element.span,
            location: node.location,
            math: None,
            image: None,
            drawing: None,
            spacer: Some(Spacer { width, height }),
            slide: None,
            placeholder: None,
        });
        out.extend(
            at..out.text.len(),
            &node.style,
            PieceKind::Object,
            element.span,
        );
    }

    /// The width of the text of `out` from `start`, set in the styles of
    /// its pieces: what a dynamic element shows, on one line. `None` where
    /// it holds an object, whose width the text stage does not know.
    fn measure_shown(
        &mut self,
        element: &Element,
        node: &StyledNode,
        out: &Builder,
        start: usize,
    ) -> Option<Abs> {
        if out
            .pieces
            .iter()
            .any(|p| p.range.end > start && !p.kind.is_text())
        {
            return None;
        }
        let before = self.pending.len();
        let markers = std::mem::take(&mut self.markers);
        self.open(&node.style, element, None);
        let mut builder = Builder::default();
        for piece in &out.pieces {
            let from = piece.range.start.max(start);
            if from >= piece.range.end {
                continue;
            }
            if let PieceKind::Gap(width) = piece.kind {
                builder.gap(width, false, &piece.style, piece.span);
                continue;
            }
            builder.push_part(
                &out.text[from..piece.range.end],
                &piece.style,
                piece.span,
                TextSource::WHOLE,
                false,
            );
        }
        self.finish_as(builder, &node.style, element.span, node.location);
        self.blocks.pop();
        self.markers = markers;
        let measured: Vec<CollectedParagraph> = self.pending.drain(before..).collect();
        Some(
            self.widths(&measured)
                .into_iter()
                .next()
                .unwrap_or(Abs::zero()),
        )
    }

    /// Warns where a package's element shows a later text that a live
    /// presentation cannot put in the place of the first (SPEC §10.5): the
    /// characters that change are set in the font the first text has there,
    /// so a character that font lacks would leave the text as it was.
    fn check_fonts(
        &mut self,
        element: &Element,
        texts: &[EcoString],
        measured: &[CollectedParagraph],
    ) {
        if eval::dynamic::tried_texts(self.db, self.project, element).is_none() {
            return;
        }
        let Some((first, later)) = measured.split_first() else {
            return;
        };
        let first = char_fonts(&first.paragraph);
        let Some(at) = later
            .iter()
            .position(|p| !one_font_changes(&first, &char_fonts(&p.paragraph)))
        else {
            return;
        };
        if self
            .reported
            .insert(eco_format!("live-font:{:?}", element.span))
        {
            diag::report(
                self.db,
                Diagnostic::warning(
                    element.span,
                    eco_format!(
                        "`{}` shows `{}` later, which needs another font than `{}`, so a live \
                         presentation cannot show it",
                        element.name,
                        texts[at + 1],
                        texts[0],
                    ),
                )
                .with_code(crate::runtime::CODE)
                .with_hint("give the element a `font` that has the characters of all its texts"),
            );
        }
    }

    /// `texts`, each collected as a paragraph in the style of `node` that
    /// joins no block; `None` where one gives no paragraph.
    fn set_alone(
        &mut self,
        element: &Element,
        node: &StyledNode,
        texts: &[EcoString],
    ) -> Option<Vec<CollectedParagraph>> {
        let style = &node.style;
        let before = self.pending.len();
        let markers = std::mem::take(&mut self.markers);
        for text in texts {
            self.open(style, element, None);
            let mut builder = Builder::default();
            builder.push_part(text, style, element.span, TextSource::WHOLE, false);
            self.finish_as(builder, style, element.span, node.location);
            self.blocks.pop();
        }
        self.markers = markers;
        let measured: Vec<CollectedParagraph> = self.pending.drain(before..).collect();
        (measured.len() == texts.len()).then_some(measured)
    }

    /// The width of each paragraph of `measured`, shaped: the sum of its
    /// glyphs' advances at their sizes.
    fn widths(&self, measured: &[CollectedParagraph]) -> Vec<Abs> {
        let inputs: Vec<Paragraph> = measured.iter().map(|p| p.paragraph.clone()).collect();
        let shaped = self.db.text_cache().shape_all_checked(&inputs, &mut || {});
        measured
            .iter()
            .zip(shaped)
            .map(|(paragraph, shaped)| {
                let mut width = 0.0;
                for item in &shaped.items {
                    let folio_text::ItemKind::Glyphs {
                        glyphs,
                        units_per_em,
                    } = &item.kind
                    else {
                        continue;
                    };
                    let size = paragraph
                        .segments
                        .get(item.segment)
                        .and_then(
                            |s| match s.style.value(self.props, builtin_id!("font-size")) {
                                Some(Value::Length(size)) => Some(size.to_pt()),
                                _ => None,
                            },
                        )
                        .unwrap_or(11.0);
                    if let Some(gap) = paragraph.segments.get(item.segment).and_then(|s| s.gap) {
                        width += gap.to_pt();
                        continue;
                    }
                    let units: i64 = glyphs.iter().map(|g| i64::from(g.x_advance)).sum();
                    width += units as f64 * size / f64::from(*units_per_em);
                }
                Abs::pt(width)
            })
            .collect()
    }
}

/// The characters of a paragraph but its spaces, each with the font it is
/// set in.
pub(super) fn char_fonts(paragraph: &Paragraph) -> Vec<(char, Option<&TextFont>)> {
    paragraph
        .segments
        .iter()
        .filter_map(|segment| match &segment.kind {
            SegmentKind::Text { font, .. } => {
                Some((paragraph.text.get(segment.range.clone())?, font.as_ref()))
            }
            _ => None,
        })
        .flat_map(|(text, font)| text.chars().map(move |c| (c, font)))
        .filter(|(c, _)| !c.is_whitespace())
        .collect()
}

/// Whether what changes from `old` to `new` is set in one font in both.
pub(super) fn one_font_changes(
    old: &[(char, Option<&TextFont>)],
    new: &[(char, Option<&TextFont>)],
) -> bool {
    let same = |(a, b): &(&_, &_)| a == b;
    let prefix = old.iter().zip(new).take_while(same).count();
    let room = old.len().min(new.len()) - prefix;
    let (old_rest, new_rest) = (&old[prefix..], &new[prefix..]);
    let suffix = (old_rest.iter().rev().zip(new_rest.iter().rev()))
        .take(room)
        .take_while(same)
        .count();
    let changed = &old[prefix..old.len() - suffix];
    // What is only inserted takes the font of the character beside it.
    let beside = match changed {
        [] => old[..prefix].last().or(old.get(prefix)),
        _ => None,
    };
    let mut fonts = (changed.iter().chain(beside))
        .chain(&new[prefix..new.len() - suffix])
        .map(|(_, font)| font);
    let first = fonts.next();
    fonts.all(|font| Some(font) == first)
}
