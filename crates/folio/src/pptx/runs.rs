//! The runs of a paragraph.

use std::borrow::Cow;

use ecow::EcoString;
use folio_component::{ExportInline, Location, Value};
use folio_core::style::ComputedStyle;
use folio_core::text::{CollectedParagraph, TextBlock, TextFlow};
use folio_ooxml::deck::{DeckRun, InlineMath, MarkerLook, TextStyle};
use folio_ooxml::provenance::ProvenanceId;
use folio_syntax::Span;

use super::Piece;
use super::cx::Cx;
use super::drawings::omml;
use super::notes::lone_quantity;
use super::place::{Free, FreeKind};
use super::steps::Shown;
use super::styles::{SUPERSCRIPT, ThemeFonts, diff, run_style};

impl<'a> Cx<'a> {
    /// The family a run in `style` is written in, where Folio knows it:
    /// the master's title font for a template's part set as the title, the
    /// template's own where the run names no font of its own on a
    /// template, else the run's font or the one it takes from `base`.
    pub(super) fn written_family(
        &self,
        style: &TextStyle,
        base: &TextStyle,
        fonts: &ThemeFonts,
    ) -> Option<String> {
        match &self.title.font {
            Some(family) => family.clone(),
            None if self.on_template && diff(style, base).font.is_none() => None,
            None => fonts.family(style.over(base).font.as_ref()),
        }
    }

    /// The space above paragraph `index` of `block`, in hundredths of a
    /// point, where it starts the trailer below its element's content
    /// (SPEC §5.1, D-2054-1), whose element's own space is another.
    pub(super) fn trailer_space(&self, block: &TextBlock, index: usize) -> Option<u32> {
        let trailer = (block.part.as_ref())
            .is_some_and(|part| part.as_str() == folio_core::style::TRAILER_PART);
        if !trailer
            || !matches!(block.children.first(), Some(TextFlow::Paragraph(i)) if *i == index)
        {
            return None;
        }
        let space = block
            .style
            .value(self.props, self.props.builtin("space-before"));
        Some(match space {
            Some(Value::Length(space)) => (space.to_pt() * 100.0).round().max(0.0) as u32,
            _ => 0,
        })
    }

    /// What the marker of a list item, set in `style`, has beyond `text`,
    /// the look of its paragraph's first run, on the step being written
    /// (SPEC §4.5, D-2050-1), as PowerPoint's bullet or number takes it.
    /// Its weight, slant and capitals are the text's there, and it has no
    /// tracking or shift, so where they differ, the export report says so.
    pub(super) fn marker_look(
        &mut self,
        item: &TextBlock,
        style: &ComputedStyle,
        text: Option<&TextStyle>,
        fonts: &ThemeFonts,
    ) -> MarkerLook {
        // Without a rule for it, it follows its text, as PowerPoint has it.
        if *style == item.style {
            return MarkerLook::default();
        }
        let own = run_style(self.props, self.step_style(item.location, &item.style));
        let own = fonts.refer(&own);
        let text = text.map_or_else(|| own.clone(), |text| text.over(&own));
        let marker = fonts.refer(&self.step_text(item.location, style));
        let set = |on: Option<bool>| on == Some(true);
        if set(marker.bold) != set(text.bold)
            || set(marker.italic) != set(text.italic)
            || set(marker.caps) != set(text.caps)
            || crate::docx::differ(
                self.props,
                style,
                &item.style,
                &["tracking", "features", "baseline-shift"],
            )
        {
            self.leaves_out("marker", item);
        }
        let size = match (marker.size, text.size) {
            (Some(own), Some(of)) if own != of && of > 0 => {
                Some(((u64::from(own) * 100 + u64::from(of) / 2) / u64::from(of)).min(400) as u32)
            }
            _ => None,
        };
        MarkerLook {
            color: marker.color.filter(|_| marker.color != text.color),
            size,
            font: marker.font.filter(|font| text.font.as_ref() != Some(font)),
        }
    }

    /// The runs of a paragraph, formatted as they differ from `base`;
    /// images go to `free` and inline formulas to
    /// [`Walk::inline_math`](super::cx::Walk::inline_math). A list item's
    /// marker, which PowerPoint sets itself, is left out.
    pub(super) fn runs(
        &mut self,
        paragraph: &CollectedParagraph,
        base: &TextStyle,
        fonts: &ThemeFonts,
        marker: Option<&str>,
        free: &mut Vec<Free>,
    ) -> Vec<DeckRun> {
        let text = paragraph.paragraph.text.as_str();
        let mut skip = match marker {
            Some(marker) if text.starts_with(marker) => marker.len(),
            Some(marker) if text.starts_with(marker.trim_end()) => marker.trim_end().len(),
            _ => 0,
        };
        // And the space after the marker, however it is written.
        if skip > 0 {
            let blank = text[skip..].len() - text[skip..].trim_start().len();
            // A horizontal space that starts the item stays (SPEC §4.2).
            let segments = paragraph.paragraph.segments.iter();
            let gap = segments
                .zip(&paragraph.segments)
                .find(|(segment, style)| style.gap.is_some() && segment.range.start >= skip)
                .map_or(text.len(), |(segment, _)| segment.range.start);
            skip = (skip + blank).min(gap);
        }
        // Where the text the step's unreached pauses hide starts, as the
        // text stage recorded the pauses' places (SPEC §10.1).
        let paused_from = self.paused_from(paragraph);
        let cut_from = self.cut_from(paragraph);
        // Raised and lowered text takes its paragraph's size, which
        // PowerPoint's superscript and subscript set smaller themselves,
        // as a unit's power is written (#1073).
        let paragraph_size = run_style(self.props, &paragraph.style).size;
        let raised_size = |style: &mut TextStyle| {
            if style.baseline.is_some_and(|b| b != 0) && paragraph_size.is_some() {
                style.size = paragraph_size;
            }
        };
        let (highlights, insets) = self.inline_boxes(paragraph, paused_from, free);
        let mut runs: Vec<DeckRun> = Vec::new();
        let mut seen_math: Vec<usize> = Vec::new();
        // The runs before the last formula, which no run after it joins.
        let mut barrier = 0usize;
        for (segment, style) in paragraph
            .paragraph
            .segments
            .iter()
            .zip(paragraph.segments.iter())
        {
            let range = segment.range.clone();
            let start = range.start.max(skip.min(range.end));
            if skip > range.start {
                skip = skip.max(range.start);
            }
            match &segment.kind {
                folio_text::SegmentKind::Object => {
                    for object in paragraph
                        .objects
                        .iter()
                        .filter(|o| o.at >= range.start && o.at < range.end)
                    {
                        // A step shows an object or not; what it hides
                        // keeps its place, as a shape left out does.
                        let mut shown = self.shown(object.location);
                        if paused_from.is_some_and(|at| object.at >= at) && shown != Shown::Absent {
                            shown = Shown::Hidden;
                        }
                        if cut_from.is_some_and(|at| object.at >= at) {
                            shown = Shown::Absent;
                        }
                        // A picture among words keeps its width in the line
                        // on the steps that hide it too (D-1642-3).
                        let in_text = object
                            .image
                            .as_ref()
                            .filter(|_| object.spacer.is_none())
                            .filter(|_| !self.matched.roomless.contains(&object.location))
                            .and_then(|image| self.in_text_width(text, object.location, image))
                            // One too large for a line stands apart in an
                            // easy-to-edit file.
                            .filter(|_| self.plain.is_none() || self.plain_small(object));
                        if self.plain.is_some() && (object.spacer.is_some() || in_text.is_some()) {
                            self.plain_leaves_picture(object, shown);
                            continue;
                        }
                        if shown == Shown::Absent
                            || (object.math.is_none()
                                && in_text.is_none()
                                && shown == Shown::Hidden)
                        {
                            // What a step hides keeps its place, as on the
                            // steps that show it.
                            if shown == Shown::Hidden && object.image.is_some() {
                                self.gathered.away.push(object.location);
                            }
                            continue;
                        }
                        if let Some(spacer) = object.spacer {
                            // The space a dynamic element keeps after what
                            // it shows (SPEC §10.5): a no-break space whose
                            // spacing makes up the width, at the box's
                            // height where that is taller than its text.
                            let computed = self.step_style(object.location, &style.style);
                            let mut style = fonts.refer(&run_style(self.props, computed));
                            shown.apply(&mut style);
                            // The box stays on the line's baseline.
                            style.baseline = None;
                            let mut size = style.size.map_or(18.0, |s| f64::from(s) / 100.0);
                            let height = spacer.height.to_pt();
                            if height > size {
                                size = height;
                                style.size = Some((height * 100.0).round() as u32);
                            }
                            // A no-break space is about a quarter of an em
                            // wide in the faces PowerPoint offers.
                            let width = (spacer.width.to_pt() - size / 4.0).max(0.0);
                            style.spacing = Some((width * 100.0).round() as i32);
                            push_run_after(
                                &mut runs,
                                DeckRun {
                                    text: "\u{a0}".into(),
                                    style: diff(&style, base),
                                    provenance: self.id(object.span, object.location),
                                },
                                barrier,
                            );
                        } else if let Some(image) = &object.image {
                            // One already on the slide, in a placeholder or
                            // over a table's cell, only keeps its room.
                            let drawn = self.matched.drawn.contains(&object.location);
                            let kind = if shown == Shown::Hidden || drawn {
                                None
                            } else if object.placeholder.is_some() {
                                self.missing(object, fonts)
                                    .map(|missing| FreeKind::Native(Box::new(missing)))
                            } else {
                                self.picture(object.span, object.location, image)
                                    .map(|picture| {
                                        FreeKind::Picture(picture, Some(Box::new(image.clone())))
                                    })
                            };
                            let placed = drawn || kind.is_some();
                            // The cell's text stands clear of it.
                            if drawn && self.walk.in_cell && in_text.is_none() {
                                self.gathered.away.push(object.location);
                            }
                            free.extend(kind.map(|kind| Free {
                                location: object.location,
                                kind,
                            }));
                            if shown == Shown::Hidden || placed {
                                // A picture among words, such as an icon
                                // (SPEC §7.2, D-1642-3), stands over the text
                                // where Folio's layout sets it, as a run
                                // cannot hold it: a no-break space keeps its
                                // width in the line, as a dynamic element's
                                // box is kept above.
                                if let Some(width) = in_text {
                                    self.matched.in_text.insert(object.location);
                                    self.matched.spacers += 1;
                                    let computed = self.step_style(object.location, &style.style);
                                    let mut style = fonts.refer(&run_style(self.props, computed));
                                    shown.apply(&mut style);
                                    style.baseline = None;
                                    let size = style.size.map_or(18.0, |s| f64::from(s) / 100.0);
                                    let width = (width.to_pt() - size / 4.0).max(0.0);
                                    let mut spacing = (width * 100.0).round() as i32;
                                    // In an inline box, as the box's text: its
                                    // highlight behind the icon, and its side's
                                    // padding where the box ends at the icon.
                                    let (from, to) =
                                        (object.at, object.at + folio_text::OBJECT.len_utf8());
                                    if let Some((_, color)) = highlights
                                        .iter()
                                        .rev()
                                        .find(|(lit, _)| lit.start <= from && to <= lit.end)
                                    {
                                        style.highlight = Some(*color);
                                    }
                                    spacing += insets
                                        .iter()
                                        .filter(|(at, _)| *at == to)
                                        .map(|(_, inset)| *inset)
                                        .sum::<i32>();
                                    // A box that starts the paragraph at the
                                    // icon: a zero-width space takes its side.
                                    if runs.is_empty()
                                        && let Some((_, left)) =
                                            insets.iter().find(|(at, _)| *at == from)
                                    {
                                        let mut side = style.clone();
                                        side.highlight = None;
                                        side.spacing = Some(*left);
                                        runs.push(DeckRun {
                                            text: "\u{200B}".into(),
                                            style: diff(&side, base),
                                            provenance: self.id(object.span, object.location),
                                        });
                                    }
                                    style.spacing = Some(spacing);
                                    push_run_after(
                                        &mut runs,
                                        DeckRun {
                                            text: "\u{a0}".into(),
                                            style: diff(&style, base),
                                            provenance: self.id(object.span, object.location),
                                        },
                                        barrier,
                                    );
                                    if self
                                        .render
                                        .reported_boxes
                                        .insert((object.span, object.location))
                                    {
                                        let provenance = self.id(object.span, object.location);
                                        self.render
                                            .over_text
                                            .push((object.element.to_string(), provenance));
                                    }
                                }
                            }
                        } else if let Some(chunk) = object.math
                            && !seen_math.contains(&chunk.formula)
                        {
                            seen_math.push(chunk.formula);
                            let math = &self.collected.maths[chunk.formula];
                            let id = self.id(math.span, math.location);
                            // A quantity alone (`#qty`, `#num`, a control's
                            // value) is text, as it reads, upright and
                            // without a warning (D-969-1).
                            if let Some(quantity) = lone_quantity(&math.formula) {
                                let mut plain = fonts.refer(&run_style(self.props, &style.style));
                                let computed = self.step_style(math.location, &style.style);
                                let mut style = fonts.refer(&run_style(self.props, computed));
                                shown.apply(&mut style);
                                raised_size(&mut style);
                                // Set as written (D-1339-1): `mm` in
                                // capitals would be another unit.
                                style.caps = style.caps.and(Some(false));
                                // Bold by its `math-weight` in light text
                                // too (D-2056-1).
                                if math.settings.bold {
                                    plain.bold = Some(true);
                                }
                                if self.math_bold(math) {
                                    style.bold = Some(true);
                                }
                                let set = style.over(base);
                                let family = self.written_family(&style, base, fonts);
                                let pieces = self.quantity_pieces(
                                    quantity,
                                    &math.settings.number,
                                    family.as_deref(),
                                    &set,
                                );
                                let text: String = pieces.iter().map(|(t, _)| t.as_str()).collect();
                                if self.slide.step.is_some() {
                                    self.stepped(&style, &plain, base, &text, math.span, fonts);
                                }
                                self.piece(math.span, math.location, &text);
                                for (text, raised) in pieces {
                                    let mut style = style.clone();
                                    // A power raised from the baseline of
                                    // the text around it.
                                    if raised {
                                        style.baseline =
                                            Some(style.baseline.unwrap_or(0) + SUPERSCRIPT);
                                    }
                                    push_run_after(
                                        &mut runs,
                                        DeckRun {
                                            text,
                                            style: diff(&style, base),
                                            provenance: id,
                                        },
                                        barrier,
                                    );
                                }
                                continue;
                            }
                            let style_of = &style.style;
                            let computed = self.step_style(math.location, &style.style);
                            let mut style = fonts.refer(&run_style(self.props, computed));
                            shown.apply(&mut style);
                            style.caps = style.caps.and(Some(false));
                            let reading = math.formula.reading(&math.settings.number);
                            self.piece(math.span, math.location, &reading);
                            if folio_ooxml::omml::fits(&math.formula) {
                                // As Office Math, in the text's size and
                                // colour (SPEC §8.3).
                                let set = style.over(base);
                                let bold = self.math_bold(math);
                                self.walk.inline_math.push(InlineMath {
                                    at: runs.len(),
                                    math: folio_ooxml::omml::Math {
                                        bold,
                                        ..omml(math, None, false, id)
                                    },
                                    style: TextStyle {
                                        size: set.size,
                                        // Light in a bold placeholder.
                                        bold: (!bold && base.bold == Some(true)).then_some(false),
                                        color: style.color,
                                        hidden: style.hidden,
                                        ..TextStyle::default()
                                    },
                                    fallback: reading,
                                });
                                barrier = runs.len();
                                continue;
                            }
                            self.warn_once(
                                "math-too-large",
                                math.span,
                                "a formula too large for PowerPoint's equations is its reading"
                                    .into(),
                            );
                            style.italic = Some(true);
                            if self.slide.step.is_some() {
                                let mut plain = fonts.refer(&run_style(self.props, style_of));
                                plain.italic = Some(true);
                                self.stepped(&style, &plain, base, &reading, math.span, fonts);
                            }
                            push_run_after(
                                &mut runs,
                                DeckRun {
                                    text: reading,
                                    style: diff(&style, base),
                                    provenance: id,
                                },
                                barrier,
                            );
                        } else if let Some(drawing) = &object.drawing {
                            // A picture of the drawing as layout sets it,
                            // or with `export-as: native` its shapes
                            // (SPEC §9.4).
                            let provenance = self.id(object.span, object.location);
                            let alt = drawing.alt.as_deref().unwrap_or("").to_owned();
                            // A step that changes it lays its slide out
                            // anew (#1269).
                            self.slide.changes |= self.step_changes(drawing);
                            let kind = match drawing.native {
                                true => FreeKind::Native(Box::new(
                                    self.native(object, drawing, provenance, alt, fonts),
                                )),
                                false => FreeKind::Laid {
                                    alt,
                                    provenance,
                                    math: None,
                                },
                            };
                            free.push(Free {
                                location: object.location,
                                kind,
                            });
                        }
                    }
                }
                folio_text::SegmentKind::Text { case, .. } => {
                    if start >= range.end {
                        continue;
                    }
                    // The pieces of the segment by the source each is from:
                    // its instance, for provenance and for what a step
                    // shows of it.
                    let mut cuts: Vec<usize> = vec![start, range.end];
                    for source in &paragraph.sources {
                        for at in [source.range.start, source.range.end] {
                            if at > start && at < range.end {
                                cuts.push(at);
                            }
                        }
                    }
                    // And where the pauses hide from, which no source need
                    // start at.
                    for at in paused_from.into_iter().chain(cut_from) {
                        if at > start && at < range.end {
                            cuts.push(at);
                        }
                    }
                    // And where highlighted boxes start and end, and the
                    // last character before a box's side.
                    let before =
                        |at: usize| text[..at].char_indices().next_back().map_or(at, |(i, _)| i);
                    for at in highlights
                        .iter()
                        .flat_map(|(lit, _)| [lit.start, lit.end])
                        .chain(insets.iter().flat_map(|(at, _)| [before(*at), *at]))
                    {
                        if at > start && at < range.end {
                            cuts.push(at);
                        }
                    }
                    cuts.sort_unstable();
                    cuts.dedup();
                    for cut in cuts.windows(2) {
                        let (from, to) = (cut[0], cut[1]);
                        // A line that ends at a horizontal space drops it
                        // (SPEC §4.2).
                        if crate::office_shapes::dropped_gap(text, from..to, style) {
                            continue;
                        }
                        // PowerPoint sets capitals itself (`cap`), but has
                        // no small letters of its own: they are written so
                        // (D-1339-1), with
                        // the paragraph's text deciding where words end.
                        let lowered = *case == folio_text::Case::Lower;
                        let written = if lowered {
                            Cow::Owned(folio_text::case::transform_range(
                                text,
                                from..to,
                                *case,
                                segment.lang.as_ref(),
                            ))
                        } else {
                            Cow::Borrowed(&text[from..to])
                        };
                        let piece: String = written
                            .chars()
                            .filter(|c| *c != folio_text::OBJECT)
                            .map(|c| if c == '\u{2028}' { '\n' } else { c })
                            .collect();
                        // A hung trailer in a paragraph of its own starts
                        // with the gap that keeps it off the text.
                        let gap = paragraph.hung_from == Some(0) && from == 0;
                        let piece = match gap {
                            true => piece.trim_start_matches('\u{2003}').to_owned(),
                            false => piece,
                        };
                        if piece.is_empty() && !gap {
                            continue;
                        }
                        let source = paragraph
                            .sources
                            .iter()
                            .find(|s| s.range.start <= from && from < s.range.end);
                        // The innermost instance the text is in.
                        let location = source
                            .map(|s| s.location)
                            .filter(|l| *l != Location::DETACHED)
                            .unwrap_or(paragraph.location);
                        let mut shown = self.shown(location);
                        if shown == Shown::Absent || cut_from.is_some_and(|at| from >= at) {
                            continue;
                        }
                        if paused_from.is_some_and(|at| from >= at) {
                            shown = Shown::Hidden;
                        }
                        let id = self.id(paragraph.span, location);
                        // PowerPoint has no margin beside its text: a hung
                        // trailer stays in the placeholder (D-1343-1).
                        if paragraph.hung_from.is_some_and(|at| from <= at && at < to) {
                            let element = self
                                .element_name(location)
                                .or_else(|| self.walk.enclosing_names.last().cloned())
                                .unwrap_or_default();
                            self.render
                                .unsupported
                                .push(("trailer-position", element, id));
                        }
                        if piece.is_empty() {
                            continue;
                        }
                        if lowered {
                            let element = self
                                .element_name(location)
                                .or_else(|| self.walk.enclosing_names.last().cloned())
                                .unwrap_or_default();
                            self.report.direct.push(folio_ooxml::docx::Direct {
                                property: "text-transform".to_owned(),
                                element,
                                reason: folio_ooxml::report::DirectReason::FixedText,
                                at: id,
                            });
                        }
                        if let Some(source) = source {
                            let exact = source.within.len() == source.range.len();
                            let within = match exact {
                                true => {
                                    let at = source.within.start + (from - source.range.start);
                                    at..at + (to - from)
                                }
                                false => source.within.clone(),
                            };
                            self.log.pieces.push(Piece {
                                source: source.span,
                                location,
                                within,
                                exact,
                                text: piece.as_str().into(),
                            });
                        } else {
                            self.piece(Span::detached(), location, &piece);
                        }
                        // As the text stage set it, where a step may
                        // set it otherwise.
                        let plain = self
                            .slide
                            .step
                            .is_some()
                            .then(|| fonts.refer(&run_style(self.props, &style.style)));
                        let now = self.step_text(location, &style.style);
                        let segment_style = style;
                        let mut style = fonts.refer(&now);
                        shown.apply(&mut style);
                        raised_size(&mut style);
                        if let Some(plain) = plain {
                            let at = source.map_or(paragraph.span, |s| s.span);
                            self.stepped(&style, &plain, base, &piece, at, fonts);
                        }
                        // The innermost highlighted box around the text.
                        if let Some((_, color)) = highlights
                            .iter()
                            .rev()
                            .find(|(lit, _)| lit.start <= from && to <= lit.end)
                        {
                            style.highlight = Some(*color);
                        }
                        // A box's padding and border as the space after
                        // the character before its side, so that the text
                        // after it stands where layout sets it, at its
                        // shape's side.
                        let inset: i32 = insets
                            .iter()
                            .filter(|(at, _)| *at == to && before(to) == from)
                            .map(|(_, inset)| *inset)
                            .sum();
                        // A box that starts the paragraph's text has no
                        // character before it: a zero-width space takes
                        // its left side.
                        if runs.is_empty()
                            && let Some((_, left)) = insets.iter().find(|(at, _)| *at == from)
                        {
                            let mut side = style.clone();
                            side.highlight = None;
                            side.spacing = Some(side.spacing.unwrap_or(0) + left);
                            runs.push(DeckRun {
                                text: "\u{200B}".into(),
                                style: diff(&side, base),
                                provenance: id,
                            });
                        }
                        // A horizontal space is one space, as wide as it is
                        // by its character spacing (D-1345-4).
                        let size = style.size.map_or(18.0, |s| f64::from(s) / 100.0);
                        let spacing = crate::office_shapes::gap_spacing(
                            segment_style,
                            piece.chars().next(),
                            size,
                            self.doc.faces,
                        );
                        if let Some(spacing) = spacing {
                            style.spacing = Some((spacing * 100.0).round() as i32);
                        }
                        if inset != 0 {
                            style.spacing = Some(style.spacing.unwrap_or(0) + inset);
                        }
                        let mut written = diff(&style, base);
                        // It says its size, so that the look a template or
                        // the master gives the text does not change it.
                        if spacing.is_some() {
                            written.size = style.size;
                        }
                        push_run_after(
                            &mut runs,
                            DeckRun {
                                text: piece,
                                style: written,
                                provenance: id,
                            },
                            barrier,
                        );
                    }
                }
            }
        }
        self.log.pieces.push(Piece {
            source: Span::detached(),
            location: Location::DETACHED,
            within: 0..0,
            exact: false,
            text: EcoString::new(),
        });
        // The formulas of the paragraph, which stand between its runs: the
        // runs are trimmed only at the paragraph's own start and end.
        let maths = &mut self.walk.inline_math;
        // A paragraph that only spaces are left of, as where the `#only`
        // it held is not there, is no paragraph.
        let blank = |c: char| c.is_whitespace() && c != '\u{a0}';
        if maths.is_empty() && runs.iter().all(|r| r.text.trim_matches(blank).is_empty()) {
            runs.clear();
        }
        // Nor does a paragraph start with one.
        while maths.first().is_none_or(|m| m.at > 0)
            && let Some(first) = runs.first_mut()
        {
            // A no-break space stays: it keeps the room of a picture or a
            // dynamic element's box (D-1642-3).
            let trimmed = first.text.trim_start_matches(blank).to_owned();
            if trimmed.is_empty() {
                runs.remove(0);
                for math in maths.iter_mut() {
                    math.at -= 1;
                }
            } else {
                first.text = trimmed;
                break;
            }
        }
        // A footnote anchor's marker, where a note is not shown, leaves
        // trailing spaces; PowerPoint's text needs no trailing space.
        while maths.last().is_none_or(|m| m.at < runs.len())
            && let Some(last) = runs.last_mut()
        {
            let trimmed = last.text.trim_end_matches(blank).len();
            last.text.truncate(trimmed);
            if !last.text.is_empty() {
                break;
            }
            runs.pop();
        }
        runs
    }
}

/// The runs of a component's inline output, in `style`: strong text bold,
/// emphasised text italic.
pub(super) fn export_runs(
    inlines: &[ExportInline],
    style: &TextStyle,
    id: ProvenanceId,
    out: &mut Vec<DeckRun>,
) {
    for inline in inlines {
        match inline {
            ExportInline::Text(text) => push_run(
                out,
                DeckRun {
                    text: text.to_string(),
                    style: style.clone(),
                    provenance: id,
                },
            ),
            ExportInline::Strong(inner) => {
                let style = TextStyle {
                    bold: Some(true),
                    ..style.clone()
                };
                export_runs(inner, &style, id, out);
            }
            ExportInline::Emph(inner) => {
                let style = TextStyle {
                    italic: Some(true),
                    ..style.clone()
                };
                export_runs(inner, &style, id, out);
            }
            ExportInline::LineBreak => push_run(
                out,
                DeckRun {
                    text: "\n".to_owned(),
                    style: style.clone(),
                    provenance: id,
                },
            ),
            _ => {}
        }
    }
}

/// Adds a run to a paragraph's runs, as [`push_run`] does, but joined to
/// none of the first `barrier`, which a formula follows.
fn push_run_after(runs: &mut Vec<DeckRun>, run: DeckRun, barrier: usize) {
    if runs.len() > barrier {
        push_run(runs, run);
    } else {
        runs.push(run);
    }
}

/// Adds a run, joining it to the last where they are formatted alike.
fn push_run(runs: &mut Vec<DeckRun>, run: DeckRun) {
    if let Some(last) = runs.last_mut()
        && last.style == run.style
        && last.provenance == run.provenance
    {
        last.text.push_str(&run.text);
        return;
    }
    runs.push(run);
}

/// Replaces the no-break space that ends a paragraph's hanging markers,
/// the last in its first `end` bytes, with a tab (SPEC §4.5).
pub(super) fn tab_after_marker(runs: &mut [DeckRun], end: usize) {
    let mut seen = 0;
    let mut last = None;
    for (i, run) in runs.iter().enumerate() {
        for (at, c) in run.text.char_indices() {
            if seen + at >= end {
                break;
            }
            if c == folio_core::resolve::NBSP {
                last = Some((i, at));
            }
        }
        seen += run.text.len();
        if seen >= end {
            break;
        }
    }
    if let Some((i, at)) = last {
        runs[i]
            .text
            .replace_range(at..at + folio_core::resolve::NBSP.len_utf8(), "\t");
    }
}
