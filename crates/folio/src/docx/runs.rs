//! The runs of a paragraph (SPEC §11.2): its text cut where its source,
//! notes, boxes, comments and lines change, each piece with its complete
//! formatting, and the objects in it as pictures, shapes and Office Math.

use std::borrow::Cow;
use std::iter::Peekable;
use std::ops::Range;

use folio_component::{Abs, Location};
use folio_core::style::ComputedStyle;
use folio_core::text::{
    CollectedParagraph, MathChunk, SegmentStyle, TextImage, TextObject, TextSlide,
};
use folio_ooxml::docx::{Inline, ParagraphFormat, Run, RunFormat, VertAlign};
use folio_ooxml::provenance::ProvenanceId;
use folio_ooxml::report::DirectReason;
use folio_text::{Case, Segment, SegmentKind};

use super::body::{Item, lone_quantity, omml};
use super::styles::{self, Mask, twips};
use super::{Cx, drawing};

/// What a paragraph's own text is in: the paragraph, the fields content
/// overrides around it set, and whether its style is of an export name
/// or a built-in one.
pub(super) struct RunContext<'p> {
    pub(super) paragraph: &'p CollectedParagraph,
    pub(super) mask: Mask,
    pub(super) exported: bool,
    /// What the paragraph's start becomes ([`super::numbering::start`]).
    pub(super) start: &'p super::numbering::Start,
    /// The lines it is written in, over ruled lines ([`super::overlay`]).
    pub(super) pieces: Option<&'p super::overlay::Pieces<'p>>,
}

/// Where a line of a paragraph written line by line starts.
struct LineStart {
    /// The line, from 0.
    line: usize,
    /// Where it starts in the paragraph's text.
    at: usize,
    /// Whether the line before it ends with a hyphen that is not in the
    /// text.
    hyphen: bool,
    /// Whether it starts with a hyphen that is not in the text.
    repeats: bool,
}

/// The runs of a paragraph as they are written, from its start to its end.
struct Written {
    items: Vec<Item>,
    /// The inline formulas written: each is written whole at its first
    /// chunk.
    formulas: Vec<usize>,
    /// Where its lines start, of a paragraph written line by line, that
    /// are still to come.
    starts: Peekable<std::vec::IntoIter<LineStart>>,
    /// Whether the next text starts its line with a hyphen.
    repeated: bool,
}

impl Written {
    /// Nothing written yet of the paragraph of `context`.
    fn new(context: &RunContext<'_>) -> Self {
        let starts: Vec<LineStart> = (context.pieces.into_iter())
            .flat_map(|p| p.starts())
            .zip(1..)
            .map(|((at, hyphen, repeats), line)| LineStart {
                line,
                at,
                hyphen,
                repeats,
            })
            .collect();
        Self {
            items: Vec::new(),
            formulas: Vec::new(),
            starts: starts.into_iter().peekable(),
            repeated: false,
        }
    }

    /// Starts the lines that start up to `at` in the text. Returns whether
    /// the last of them starts with a hyphen; `None` where none starts.
    fn start_lines(&mut self, at: usize) -> Option<bool> {
        let mut repeats = None;
        while let Some(start) = self.starts.next_if(|start| start.at <= at) {
            if start.hyphen {
                super::overlay::hyphenate(&mut self.items);
            }
            self.items.push(Item::Line(start.line));
            repeats = Some(start.repeats);
        }
        repeats
    }
}

impl Cx<'_> {
    /// The runs of a paragraph, each with its complete formatting, which
    /// the styles made later turn into direct formatting; images are
    /// pictures, inline formulas Office Math.
    pub(super) fn runs(
        &mut self,
        context: &RunContext<'_>,
        format: &mut ParagraphFormat,
    ) -> Vec<Item> {
        let paragraph = context.paragraph;
        let mut written = Written::new(context);
        for (segment, style) in (paragraph.paragraph.segments.iter()).zip(&paragraph.segments) {
            match &segment.kind {
                SegmentKind::Object => {
                    let objects = paragraph.objects.iter();
                    for object in objects.filter(|o| segment.range.contains(&o.at)) {
                        self.object_items(context, object, style, format, &mut written);
                    }
                }
                SegmentKind::Text { case, .. } => {
                    self.text_items(context, segment, *case, style, format, &mut written);
                }
            }
        }
        let mut items = written.items;
        // The separator of a run-in element starts what goes on after it, and
        // may be all there is.
        if !self.run_ins.separates() {
            trim(&mut items, self.run_ins.continues);
        }
        items
    }

    /// Writes an object of a paragraph: a note's anchor, a picture, a
    /// formula, a drawing, or the mark of a float.
    fn object_items(
        &mut self,
        context: &RunContext<'_>,
        object: &TextObject,
        style: &SegmentStyle,
        format: &ParagraphFormat,
        written: &mut Written,
    ) {
        let paragraph = context.paragraph;
        written.start_lines(object.at);
        // A note's anchor without a marker (#110).
        if let Some(anchor) = paragraph.notes.iter().find(|a| a.range.start == object.at) {
            super::notes::at_anchor(self, paragraph, anchor, object.at, &mut written.items);
            return;
        }
        if object.spacer.is_some() {
            // The space a dynamic element keeps after what it shows: Word sets
            // the text as it is.
            return;
        }
        if let Some(missing) = self.missing(object) {
            let missing = Item::Missing(object.location, Box::new(missing));
            written.items.push(missing);
        } else if let Some(image) = &object.image {
            let picture = self.image_picture(paragraph, object, image, format);
            written.items.extend(picture.map(Item::Inline));
        } else if let Some(slide) = &object.slide {
            let slide = self.slide_picture(object, slide);
            written.items.push(slide);
        } else if let Some(chunk) = object.math
            && !written.formulas.contains(&chunk.formula)
        {
            self.whole_formula(context, object, chunk, &style.style, written);
        } else if let Some(drawing) = &object.drawing {
            // A picture of the drawing as layout sets it, or with `export-as:
            // native` its shapes (SPEC §9.4).
            let provenance = self.id(object.span, object.location);
            let alt = drawing.alt.as_deref().unwrap_or("").to_owned();
            // A native drawing in a text box is its picture, which
            // [`super::body::finish`] decides: only there is it known which
            // floats layout places out of the flow (#1242).
            written.items.push(match drawing.native {
                true => Item::Native(Box::new(self.native(object, drawing, provenance, alt))),
                false => Item::Laid {
                    location: object.location,
                    alt,
                    provenance,
                    cropped: false,
                },
            });
        } else if object.math.is_none() {
            // A `wrap` float level with the line it is written in (SPEC §7.7,
            // D-1778-2).
            let mark = drawing::line_mark(self, object.location, object.span);
            written.items.extend(mark.map(Item::Inline));
        }
    }

    /// The picture of an image in a paragraph of formatting `format`, or
    /// nothing, with a warning once a build, where it cannot be converted.
    fn image_picture(
        &mut self,
        paragraph: &CollectedParagraph,
        object: &TextObject,
        image: &TextImage,
        format: &ParagraphFormat,
    ) -> Option<Inline> {
        let provenance = self.id(object.span, object.location);
        let (start, end) = self.place.sides(false);
        let indent = format.indent_start.unwrap_or(start) + end;
        let indent = styles::points(indent.max(0) as u32);
        let line = (self.width - indent).max(Abs::zero());
        let first = styles::first_line(self.props, &paragraph.style)
            .filter(|_| paragraph.hang.is_none())
            .and_then(|first| u32::try_from(first).ok())
            .map_or(Abs::zero(), styles::points);
        // In an inline box, the box's shading and border behind the picture
        // too, as an icon on a tag has them (SPEC §7.2, #1642).
        let mut boxed = RunFormat::default();
        let at = object.at..object.at + folio_text::OBJECT.len_utf8();
        self.inline_boxes(paragraph, at, &mut boxed);
        let Some(mut picture) = self.render.picture(image, line, first, provenance) else {
            self.warn_once(
                "image-format",
                object.span,
                "an image cannot be converted for Word, so it is left out",
            );
            return None;
        };
        picture.link = self.render.pages.get(&object.location).cloned();
        // A picture `contain` makes smaller than its box: Word keeps no room
        // around it (#1633).
        let size = folio_core::layout::image_size(image, line, first);
        let clip = crate::office_shapes::picture_clip(image, size);
        // How far its foot is above its box's.
        let above = (clip.offset).map_or(Abs::zero(), |at| size.height - at.y - clip.size.height);
        if clip.offset.is_some() {
            self.report_fitted(provenance);
        }
        drawing::resize(self, object.location, size, line);
        boxed.position =
            drawing::position(self, object.location, picture.height, above, provenance);
        Some(match boxed != RunFormat::default() {
            true => Inline::FormattedPicture(picture, boxed),
            false => Inline::Picture(picture),
        })
    }

    /// The picture of a handout's slide, or its description, with a warning
    /// once a build, where layout has no box for it.
    fn slide_picture(&mut self, object: &TextObject, slide: &TextSlide) -> Item {
        let provenance = self.id(object.span, object.location);
        let laid = folio_core::layout::handout_slides(self.db, self.build)
            .as_ref()
            .is_some_and(|p| p.get(object.location).is_some());
        if laid {
            return Item::Slide {
                location: object.location,
                alt: slide.alt.to_string(),
                provenance,
            };
        }
        self.warn_once(
            "handout-slide",
            object.span,
            "this slide could not be laid out for the handout, so its \
             description stands in its place",
        );
        Item::Inline(Inline::Run(Run {
            text: slide.alt.to_string(),
            format: RunFormat {
                italic: Some(true),
                ..RunFormat::default()
            },
            provenance,
        }))
    }

    /// Writes the inline formula whose first chunk `object` is whole, though
    /// it may take several lines, in the comments on it or inside it.
    fn whole_formula(
        &mut self,
        context: &RunContext<'_>,
        object: &TextObject,
        chunk: MathChunk,
        style: &ComputedStyle,
        written: &mut Written,
    ) {
        written.formulas.push(chunk.formula);
        let last = (context.paragraph.objects.iter())
            .rfind(|o| o.math.is_some_and(|m| m.formula == chunk.formula))
            .map_or(object.at, |o| o.at);
        while written.starts.next_if(|start| start.at <= last).is_some() {}
        let covering = self.comments.covering_node(object.span);
        let provenance = self.id(object.span, object.location);
        self.start_comments(&covering, provenance, &mut written.items);
        self.inline_math(chunk.formula, object.at, style, context, &mut written.items);
        self.end_comments(&covering, &mut written.items);
    }

    /// Writes a segment of a paragraph's text, whose letters are set in
    /// `case`, piece by piece ([`Self::cuts`]).
    fn text_items(
        &mut self,
        context: &RunContext<'_>,
        segment: &Segment,
        case: Case,
        style: &SegmentStyle,
        format: &mut ParagraphFormat,
        written: &mut Written,
    ) {
        let text = context.paragraph.paragraph.text.as_str();
        let start = context.start;
        for cut in self.cuts(context, &segment.range).windows(2) {
            let (from, to) = (cut[0], cut[1]);
            // A line that ends at a horizontal space drops it (SPEC §4.2).
            if crate::office_shapes::dropped_gap(text, from..to, style) {
                continue;
            }
            if let Some(repeats) = written.start_lines(from) {
                written.repeated = repeats;
            }
            if to <= start.skip {
                continue;
            }
            if let Some((field, inlines)) = &start.field
                && from >= field.start
                && to <= field.end
            {
                if from == field.start {
                    let inlines = inlines.iter().cloned().map(Item::Inline);
                    written.items.extend(inlines);
                }
                continue;
            }
            // Word sets capitals itself (`w:caps`), but has no small letters of
            // its own: they are written so (D-1339-1), with the paragraph's
            // text deciding where words end.
            let lowered = case == Case::Lower;
            let shown = if lowered {
                let lang = segment.lang.as_ref();
                Cow::Owned(folio_text::case::transform_range(
                    text,
                    from..to,
                    case,
                    lang,
                ))
            } else {
                Cow::Borrowed(&text[from..to])
            };
            let mut piece = self.piece_text(context, from..to, &shown, format);
            if piece.is_empty() {
                continue;
            }
            if std::mem::take(&mut written.repeated) {
                piece.insert(0, '-');
            }
            self.text_run(context, from..to, piece, lowered, style, &mut written.items);
        }
    }

    /// Where the text of a segment at `range` is cut into pieces, its ends
    /// among them: by the source each piece is from, by footnote anchor, by
    /// the trailer and by the lines.
    fn cuts(&self, context: &RunContext<'_>, range: &Range<usize>) -> Vec<usize> {
        let paragraph = context.paragraph;
        let text = paragraph.paragraph.text.as_str();
        let mut cuts: Vec<usize> = Vec::new();
        for source in &paragraph.sources {
            cuts.extend([source.range.start, source.range.end]);
        }
        for anchor in &paragraph.notes {
            cuts.extend([anchor.range.start, anchor.range.end]);
        }
        cuts.extend(paragraph.trailer);
        // Where a run-in element's separator ends.
        cuts.push(self.run_ins.separator);
        // Where inline boxes start and end (SPEC §7.2).
        for inline in &paragraph.boxes {
            cuts.extend([inline.range.start, inline.range.end]);
        }
        // Where comments' anchors start and end (SPEC §12.5).
        for source in &paragraph.sources {
            self.comments.cuts(source, text, &mut cuts);
        }
        // The marker Word draws, and the number a field shows.
        cuts.push(context.start.skip);
        if let Some((field, _)) = &context.start.field {
            cuts.extend([field.start, field.end]);
        }
        let pieces = context.pieces.into_iter();
        cuts.extend(pieces.flat_map(|p| p.starts().map(|(at, ..)| at)));
        cuts.retain(|at| *at > range.start && *at < range.end);
        cuts.extend([range.start, range.end]);
        cuts.sort_unstable();
        cuts.dedup();
        cuts
    }

    /// The text Word gets for the piece of a paragraph's text at `range`,
    /// which is `shown`. A trailer sets its tab stop in `format`.
    fn piece_text(
        &self,
        context: &RunContext<'_>,
        range: Range<usize>,
        shown: &str,
        format: &mut ParagraphFormat,
    ) -> String {
        let trailer = context.paragraph.trailer;
        let mut piece: String = shown
            .chars()
            .filter(|c| *c != folio_text::OBJECT)
            .map(|c| if c == '\u{2028}' { '\n' } else { c })
            .collect();
        // The trailer is set flush with the end of the line, after a tab to a
        // stop there.
        if trailer == Some(range.start) {
            // In a table's cell, the cell's width. Word measures tab stops from
            // the margin, whatever the paragraph's indent.
            let column = twips(self.width + self.place.beside());
            let text = self.page.text_width().min(column);
            let padded = u32::try_from(self.place.sides(true).1).unwrap_or(0);
            let text = text.saturating_sub(padded);
            format.end_tab = Some(text.max(1));
            piece = format!("\t{}", piece.trim_start());
        }
        // The em space before a trailer (SPEC §5.1) is the tab's in Word: a run
        // of a space-only text, a tab and the trailer does not survive Word's
        // own Save As (#1059).
        if trailer == Some(range.end)
            && let Some(before) = piece.strip_suffix('\u{2003}')
        {
            piece = before.to_owned();
        }
        // The line's end is its paragraph's.
        if context.pieces.is_some_and(|p| !p.whole) {
            piece.retain(|c| c != '\n');
        }
        piece
    }

    /// Writes the piece of a paragraph's text at `range`, `piece` in Word,
    /// as a run in its look and in its comments, or as the mark of the note
    /// it anchors. `lowered` where its letters were made small.
    fn text_run(
        &mut self,
        context: &RunContext<'_>,
        range: Range<usize>,
        mut piece: String,
        lowered: bool,
        style: &SegmentStyle,
        items: &mut Vec<Item>,
    ) {
        let paragraph = context.paragraph;
        let source = (paragraph.sources.iter())
            .find(|s| s.range.start <= range.start && range.start < s.range.end);
        let location = source
            .map(|s| s.location)
            .filter(|l| *l != Location::DETACHED)
            .unwrap_or(paragraph.location);
        let provenance = self.id(paragraph.span, location);
        if lowered {
            self.report_lowered(location, provenance);
        }
        let mut run = styles::run_format(self.props, &style.style, &self.refs);
        self.inline_boxes(paragraph, range.clone(), &mut run);
        self.set_gap(style, &mut run, &mut piece);
        // A note's anchor: Word's mark, or raised text (#110).
        if let Some(anchor) = (paragraph.notes.iter())
            .find(|a| a.range.start <= range.start && range.end <= a.range.end)
        {
            if super::notes::at_anchor(self, paragraph, anchor, range.start, items) {
                return;
            }
            run.vert = Some(VertAlign::Superscript);
        }
        // The comments the run shows the text of; a blank run, which a
        // paragraph of blanks drops, none.
        let covering = match piece.trim().is_empty() {
            true => Vec::new(),
            false => source
                .map(|s| self.comments.covering(s, range.clone()))
                .unwrap_or_default(),
        };
        self.start_comments(&covering, provenance, items);
        let styled = items.len();
        self.styled_run(items, piece, &run, location, context, provenance);
        // In the look of the run-in element it separates from the text
        // (D-1738-1).
        if let Some((id, overridden)) = self.run_ins.separator_of(range.start)
            && let Some(Item::Styled {
                character, mask, ..
            }) = items.get_mut(styled)
        {
            *character = self.styles.separator(id);
            *mask |= overridden;
        }
        self.end_comments(&covering, items);
    }

    /// Reports text at `location` written in small letters, as Word has none
    /// of its own.
    fn report_lowered(&mut self, location: Location, at: ProvenanceId) {
        let element = (self.inline.get(&location))
            .map(|n| n.name.clone())
            .or_else(|| self.enclosing.last().map(|b| b.element.to_string()))
            .unwrap_or_default();
        self.direct.push(folio_ooxml::docx::Direct {
            property: "text-transform".to_owned(),
            element,
            reason: DirectReason::FixedText,
            at,
        });
    }

    /// Makes a horizontal space as wide as it is: one space, by its
    /// character spacing (D-1345-4), or in an easy-to-edit document as many
    /// spaces.
    fn set_gap(&self, style: &SegmentStyle, run: &mut RunFormat, piece: &mut String) {
        let size = f64::from(run.size.unwrap_or(22)) / 2.0;
        match style.gap.filter(|_| self.plain.is_some()) {
            Some(gap) => {
                let count = (gap.to_pt() / (size * 0.25)).round().clamp(1.0, 200.0);
                *piece = piece.repeat(count as usize);
            }
            None => {
                let space = piece.chars().next();
                run.tracking = crate::office_shapes::gap_spacing(style, space, size, self.faces)
                    .map(styles::tracking);
            }
        }
    }

    /// Writes the marks where the comments `covering` what is written next
    /// start.
    fn start_comments(
        &mut self,
        covering: &[usize],
        provenance: ProvenanceId,
        items: &mut Vec<Item>,
    ) {
        for &comment in covering {
            let marks = self.comments.start(comment, provenance);
            items.extend(marks.into_iter().map(Item::Inline));
        }
    }

    /// Writes the marks where the comments `covering` what was written last
    /// end.
    fn end_comments(&self, covering: &[usize], items: &mut Vec<Item>) {
        for &comment in covering {
            let marks = self.comments.end(comment);
            items.extend(marks.into_iter().map(Item::Inline));
        }
    }

    /// The fill and border of the inline boxes around a run's text (SPEC
    /// §7.2) as Word's run shading and run border, the innermost box's
    /// where boxes nest. A run has no padding and one border for all its
    /// sides, so a box's padding, its rounded corners, and a border whose
    /// sides differ or are dashed, are left out and reported once per box
    /// (D-1631-2).
    fn inline_boxes(
        &mut self,
        paragraph: &CollectedParagraph,
        range: Range<usize>,
        run: &mut RunFormat,
    ) {
        // Outer boxes come first, so the innermost one's look stays.
        for inline in paragraph
            .boxes
            .iter()
            .filter(|b| b.range.start <= range.start && range.end <= b.range.end)
        {
            let (shading, border) = styles::box_format(self.props, &inline.style);
            if shading.is_some() {
                run.shading = shading;
            }
            if border.is_some() {
                run.border = border;
            }
            if !self.reported_boxes.insert((inline.span, inline.location)) {
                continue;
            }
            let laid =
                folio_core::layout::BlockBox::for_office(&inline.style, self.props, inline.span);
            let padding = laid.padding;
            let padded = [padding.top, padding.right, padding.bottom, padding.left]
                .into_iter()
                .any(|p| p > Abs::zero());
            let sides = [
                &laid.border.top,
                &laid.border.right,
                &laid.border.bottom,
                &laid.border.left,
            ];
            let uneven = sides.iter().any(|s| *s != sides[0])
                || sides
                    .iter()
                    .filter_map(|s| s.as_ref())
                    .any(|s| s.dash.is_some());
            let element = self
                .inline
                .get(&inline.location)
                .map(|n| n.name.clone())
                .unwrap_or_default();
            let at = self.id(inline.span, inline.location);
            let round = laid.radius.iter().any(|r| !r.is_zero());
            for (dropped, property) in [
                (padded, "padding"),
                (uneven, "border"),
                (round, "border-radius"),
            ] {
                if dropped {
                    self.omitted.push(folio_ooxml::docx::Omitted {
                        property: property.into(),
                        element: element.clone(),
                        at: Some(at),
                    });
                }
            }
        }
    }

    /// An inline formula: a quantity alone as its text (D-969-1), any
    /// other as Office Math (SPEC §8.3), or its reading in italics, with a
    /// warning once a build, where it is too large for Word's equations.
    fn inline_math(
        &mut self,
        formula: usize,
        at: usize,
        style: &ComputedStyle,
        context: &RunContext<'_>,
        items: &mut Vec<Item>,
    ) {
        let math = &self.collected.maths[formula];
        let provenance = self.id(math.span, math.location);
        let location = math.location;
        let mut run = styles::run_format(self.props, style, &self.refs);
        // Formulas and quantities are set as written (D-1339-1): `mm` in
        // capitals would be another unit.
        run.caps = run.caps.and(Some(false));
        // The boxes around it: its runs, of a quantity's text or of
        // Office Math, take their shading and border as text does (SPEC
        // §7.2, D-1631-2).
        self.inline_boxes(context.paragraph, at..at + 1, &mut run);
        if let Some(quantity) = lone_quantity(&math.formula) {
            // Bold by its `math-weight` in light text too (D-2056-1).
            if math.settings.bold {
                run.bold = Some(true);
            }
            let set = styles::complete_run(&run, &self.defaults);
            let narrow = self.narrow_space(&set);
            for piece in quantity
                .plain_pieces(&math.settings.number)
                .unwrap_or_default()
            {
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
        if folio_ooxml::omml::fits(&math.formula) {
            // In the format of the text around it, as its runs are, but
            // for a weight of its own (D-2056-1).
            let set = styles::complete_run(&run, &self.defaults);
            if (set.bold == Some(true)) != math.settings.bold {
                run.bold = Some(math.settings.bold);
            }
            let omml = Box::new(omml(math, None, false, provenance));
            self.styled(
                items,
                String::new(),
                Some(omml),
                &run,
                location,
                context,
                provenance,
            );
            return;
        }
        self.warn_once(
            "math-too-large",
            math.span,
            "a formula too large for Word's equations is its reading",
        );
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
        self.styled(items, text, None, run, location, context, provenance);
    }

    /// Adds a run of text, or a formula in its place, as
    /// [`Self::styled_run`] does.
    #[allow(clippy::too_many_arguments)]
    fn styled(
        &mut self,
        items: &mut Vec<Item>,
        text: String,
        math: Option<Box<folio_ooxml::omml::Math>>,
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
        // A formula names no character style: a Word template remaps the
        // styles of text runs only, so it takes the style's look directly.
        let character = exported_at.filter(|_| math.is_none()).map(|i| {
            let node = &self.inline[&chain[i]];
            let outer = node
                .parent
                .and_then(|p| self.inline.get(&p))
                .map_or(&paragraph.style, |n| &n.style);
            // An inline element's box is its own, and its text's run
            // shading and border (SPEC §7.2): the style holds them, as it
            // holds the box of an inline element around it.
            let boxed = |style: &ComputedStyle| {
                let mut run = styles::run_format(self.props, style, &self.refs);
                if folio_core::layout::draws_box(style, self.props) {
                    (run.shading, run.border) = styles::box_format(self.props, style);
                }
                run
            };
            let own = styles::complete_run(&boxed(&node.style), &self.defaults);
            let outer_run = match node.parent.and_then(|p| self.inline.get(&p)) {
                Some(parent) => boxed(&parent.style),
                None => styles::run_format(self.props, outer, &self.refs),
            };
            let around = styles::complete_run(&outer_run, &self.defaults);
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
        let otherwise =
            match (!context.exported || unexported) && !(math.is_some() && exported_at.is_some()) {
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
            math: None,
            character: c,
            mask: m,
            otherwise: o,
            element: e,
        }) = items.last_mut()
            && math.is_none()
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
            math,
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
/// spaces are left of is no paragraph. One that `continues` the line of a
/// run-in element starts with the element's separator.
pub(super) fn trim(items: &mut Vec<Item>, continues: bool) {
    // A horizontal space that no line breaks at stays, as one that starts
    // its line is there on purpose (SPEC §4.2).
    let kept = |run: &Run| run.format.tracking.is_some() && run.text.contains('\u{a0}');
    let blank = |item: &Item| matches!(item, Item::Inline(Inline::Run(run)) | Item::Styled { run, math: None, .. } if run.text.trim().is_empty() && !run.text.contains('\t') && !kept(run));
    // A comment's marks hold no text: what is at the edges is looked for
    // past them (SPEC §12.5).
    let mark = |item: &Item| {
        matches!(
            item,
            Item::Inline(Inline::Mark(
                folio_ooxml::docx::Mark::CommentStart { .. }
                    | folio_ooxml::docx::Mark::CommentEnd { .. }
            ))
        )
    };
    if items.iter().all(|i| blank(i) || mark(i)) {
        if !continues {
            items.clear();
        }
        return;
    }
    if !continues {
        loop {
            let first = items.iter().position(|i| !mark(i));
            match first {
                Some(at) if blank(&items[at]) => {
                    items.remove(at);
                }
                _ => break,
            }
        }
        if let Some(Item::Inline(Inline::Run(first)) | Item::Styled { run: first, .. }) =
            items.iter_mut().find(|i| !mark(i))
        {
            let trimmed = first.text.trim_start_matches(' ').to_owned();
            first.text = trimmed;
        }
    }
    loop {
        let last = items.iter().rposition(|i| !mark(i));
        match last {
            Some(at) if blank(&items[at]) => {
                items.remove(at);
            }
            _ => break,
        }
    }
    if let Some(Item::Inline(Inline::Run(last)) | Item::Styled { run: last, .. }) =
        items.iter_mut().rev().find(|i| !mark(i))
    {
        let trimmed = last.text.trim_end_matches(' ').len();
        last.text.truncate(trimmed);
    }
}
