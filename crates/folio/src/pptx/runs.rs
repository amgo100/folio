//! The runs of a paragraph.

use std::borrow::Cow;
use std::ops::Range;

use ecow::EcoString;
use folio_component::{Abs, ExportInline, Location, Value};
use folio_core::style::ComputedStyle;
use folio_core::text::{
    CollectedParagraph, SegmentStyle, TextBlock, TextDrawing, TextFlow, TextImage, TextMath,
    TextObject, TextSource,
};
use folio_ooxml::deck::{Color, DeckRun, InlineMath, MarkerLook, TextStyle};
use folio_ooxml::provenance::ProvenanceId;
use folio_syntax::Span;
use folio_text::{Case, SegmentKind};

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
            sign: None,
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
        // Where the text the step's unreached pauses hide starts, as the
        // text stage recorded the pauses' places (SPEC §10.1).
        let paused_from = self.paused_from(paragraph);
        let cut_from = self.cut_from(paragraph);
        let (highlights, insets) = self.inline_boxes(paragraph, paused_from, free);
        let mut writer = RunWriter {
            paragraph,
            base,
            fonts,
            paused_from,
            cut_from,
            size: run_style(self.props, &paragraph.style).size,
            highlights,
            insets,
            free,
            cx: self,
            runs: Vec::new(),
            seen_math: Vec::new(),
            barrier: 0,
        };
        let skip = after_marker(paragraph, marker);
        let segments = paragraph.paragraph.segments.iter();
        for (segment, style) in segments.zip(&paragraph.segments) {
            let range = segment.range.clone();
            match &segment.kind {
                SegmentKind::Object => {
                    let objects = paragraph.objects.iter();
                    for object in objects.filter(|o| range.contains(&o.at)) {
                        writer.object(object, style);
                    }
                }
                SegmentKind::Text { case, .. } => {
                    let range = range.start.max(skip)..range.end;
                    for cut in writer.cuts(&range).windows(2) {
                        writer.text(cut[0]..cut[1], style, *case, segment.lang.as_ref());
                    }
                }
            }
        }
        let mut runs = writer.runs;
        // The end of the paragraph.
        self.log.pieces.push(Piece {
            source: Span::detached(),
            location: Location::DETACHED,
            within: 0..0,
            exact: false,
            text: EcoString::new(),
        });
        trim(&mut runs, &mut self.walk.inline_math);
        runs
    }
}

/// Writes the runs of a paragraph ([`Cx::runs`]), from its start to its end.
struct RunWriter<'c, 'a, 'p> {
    cx: &'c mut Cx<'a>,
    paragraph: &'p CollectedParagraph,
    /// The style the runs are formatted as they differ from.
    base: &'p TextStyle,
    fonts: &'p ThemeFonts,
    /// Where the text the step's pauses hide starts, and the text it leaves
    /// out.
    paused_from: Option<usize>,
    cut_from: Option<usize>,
    /// The size of the paragraph's text.
    size: Option<u32>,
    /// The highlighted inline boxes, and the space their sides take.
    highlights: Vec<(Range<usize>, Color)>,
    insets: Vec<(usize, i32)>,
    /// Where images and drawings go.
    free: &'p mut Vec<Free>,
    runs: Vec<DeckRun>,
    /// The formulas written: each is written whole at its first chunk.
    seen_math: Vec<usize>,
    /// The runs before the last formula, which no run after it joins.
    barrier: usize,
}

impl<'p> RunWriter<'_, '_, 'p> {
    /// Adds a run of `text` in `style`.
    fn push(&mut self, text: String, style: &TextStyle, provenance: ProvenanceId) {
        let style = diff(style, self.base);
        self.push_written(text, style, provenance);
    }

    /// Adds a run of `text`, `style` already as it differs from the base.
    fn push_written(&mut self, text: String, style: TextStyle, provenance: ProvenanceId) {
        let run = DeckRun {
            text,
            style,
            provenance,
        };
        // Joined to none of the runs that a formula follows.
        if self.runs.len() > self.barrier {
            push_run(&mut self.runs, run);
        } else {
            self.runs.push(run);
        }
    }

    /// `style` with raised and lowered text in its paragraph's size, which
    /// PowerPoint's superscript and subscript set smaller themselves, as a
    /// unit's power is written (#1073).
    fn raise(&self, style: &mut TextStyle) {
        if style.baseline.is_some_and(|b| b != 0) && self.size.is_some() {
            style.size = self.size;
        }
    }

    /// The look of an object at `location` in text of `style`, on the step
    /// being written.
    fn object_style(&self, location: Location, style: &ComputedStyle, shown: Shown) -> TextStyle {
        let computed = self.cx.step_style(location, style);
        let mut style = self.fonts.refer(&run_style(self.cx.props, computed));
        shown.apply(&mut style);
        style
    }

    /// The look the text stage gave text of `style`, whatever step it is on.
    fn plain_style(&self, style: &ComputedStyle) -> TextStyle {
        self.fonts.refer(&run_style(self.cx.props, style))
    }

    /// The colour of the innermost highlighted box around `range`.
    fn highlight(&self, range: &Range<usize>) -> Option<Color> {
        let mut boxes = self.highlights.iter().rev();
        let around = boxes.find(|(lit, _)| lit.start <= range.start && range.end <= lit.end);
        around.map(|(_, color)| *color)
    }

    /// The space a box that starts at `at` takes there, where nothing of
    /// the paragraph is written before it.
    fn first_side(&self, at: usize) -> Option<i32> {
        let mut insets = self.insets.iter().filter(|_| self.runs.is_empty());
        insets.find(|(of, _)| *of == at).map(|(_, left)| *left)
    }

    /// Writes the left side of a box that starts the paragraph, as `spacing`
    /// after a zero-width space: no character stands before the box.
    fn side(&mut self, style: &TextStyle, spacing: i32, provenance: ProvenanceId) {
        let side = TextStyle {
            highlight: None,
            spacing: Some(spacing),
            ..style.clone()
        };
        self.runs.push(DeckRun {
            text: "\u{200B}".into(),
            style: diff(&side, self.base),
            provenance,
        });
    }

    /// Writes an object of the paragraph in text of `style`: a space, a
    /// picture, a formula or a drawing.
    fn object(&mut self, object: &'p TextObject, style: &'p SegmentStyle) {
        // A step shows an object or not; what it hides keeps its place, as a
        // shape left out does.
        let mut shown = self.cx.shown(object.location);
        if self.paused_from.is_some_and(|at| object.at >= at) && shown != Shown::Absent {
            shown = Shown::Hidden;
        }
        if self.cut_from.is_some_and(|at| object.at >= at) {
            shown = Shown::Absent;
        }
        let in_text = self.width_among_words(object);
        if self.cx.plain.is_some() && (object.spacer.is_some() || in_text.is_some()) {
            self.cx.plain_leaves_picture(object, shown);
            return;
        }
        let keeps_place = object.math.is_some() || in_text.is_some();
        if shown == Shown::Absent || (!keeps_place && shown == Shown::Hidden) {
            // What a step hides keeps its place, as on the steps that show
            // it.
            if shown == Shown::Hidden && object.image.is_some() {
                self.cx.gathered.away.push(object.location);
            }
            return;
        }
        if let Some(spacer) = object.spacer {
            self.spacer(object, spacer.width, spacer.height, style, shown);
        } else if let Some(image) = &object.image {
            if self.image(object, image, in_text, &shown)
                && let Some(width) = in_text
            {
                self.icon(object, width, style, shown);
            }
        } else if let Some(chunk) = object.math
            && !self.seen_math.contains(&chunk.formula)
        {
            self.seen_math.push(chunk.formula);
            self.formula(chunk.formula, style, shown);
        } else if let Some(drawing) = &object.drawing {
            self.drawing(object, drawing);
        }
    }

    /// The width in the line of a picture among words, which it keeps on the
    /// steps that hide it too (D-1642-3).
    fn width_among_words(&self, object: &TextObject) -> Option<Abs> {
        let cx = &*self.cx;
        let image = object.image.as_ref().filter(|_| {
            object.spacer.is_none() && !cx.matched.roomless.contains(&object.location)
        })?;
        let text = self.paragraph.paragraph.text.as_str();
        cx.in_text_width(text, object.location, image)
            // One too large for a line stands apart in an easy-to-edit file.
            .filter(|_| cx.plain.is_none() || cx.plain_small(object))
    }

    /// Writes the space a dynamic element keeps after what it shows (SPEC
    /// §10.5): a no-break space whose spacing makes up the width, at the
    /// box's height where that is taller than its text.
    fn spacer(
        &mut self,
        object: &TextObject,
        width: Abs,
        height: Abs,
        style: &SegmentStyle,
        shown: Shown,
    ) {
        let mut style = self.object_style(object.location, &style.style, shown);
        // The box stays on the line's baseline.
        style.baseline = None;
        let mut size = points(&style);
        let height = height.to_pt();
        if height > size {
            size = height;
            style.size = Some((height * 100.0).round() as u32);
        }
        style.spacing = Some(space_beyond(width, size));
        let provenance = self.cx.id(object.span, object.location);
        self.push("\u{a0}".into(), &style, provenance);
    }

    /// Places an image beside the text, and whether it is on the slide or
    /// keeps its place there. One already on the slide, in a placeholder or
    /// over a table's cell, only keeps its room.
    fn image(
        &mut self,
        object: &TextObject,
        image: &TextImage,
        in_text: Option<Abs>,
        shown: &Shown,
    ) -> bool {
        let drawn = self.cx.matched.drawn.contains(&object.location);
        let kind = if *shown == Shown::Hidden || drawn {
            None
        } else if object.placeholder.is_some() {
            let missing = self.cx.missing(object, self.fonts);
            missing.map(|missing| FreeKind::Native(Box::new(missing)))
        } else {
            let picture = self.cx.picture(object.span, object.location, image);
            picture.map(|picture| FreeKind::Picture(picture, Some(Box::new(image.clone()))))
        };
        let placed = drawn || kind.is_some();
        // The cell's text stands clear of it.
        if drawn && self.cx.walk.in_cell && in_text.is_none() {
            self.cx.gathered.away.push(object.location);
        }
        self.free.extend(kind.map(|kind| Free {
            location: object.location,
            kind,
        }));
        *shown == Shown::Hidden || placed
    }

    /// Keeps the width of a picture among words, such as an icon (SPEC §7.2,
    /// D-1642-3), which stands over the text where Folio's layout sets it, as
    /// a run cannot hold it: a no-break space, as a dynamic element's box is
    /// kept ([`Self::spacer`]).
    fn icon(&mut self, object: &TextObject, width: Abs, style: &SegmentStyle, shown: Shown) {
        self.cx.matched.in_text.insert(object.location);
        self.cx.matched.spacers += 1;
        let mut style = self.object_style(object.location, &style.style, shown);
        style.baseline = None;
        // In an inline box, as the box's text: its highlight behind the
        // icon, and its side's padding where the box ends at the icon.
        let range = object.at..object.at + folio_text::OBJECT.len_utf8();
        if let Some(color) = self.highlight(&range) {
            style.highlight = Some(color);
        }
        let ends = self.insets.iter().filter(|(at, _)| *at == range.end);
        let inset: i32 = ends.map(|(_, inset)| *inset).sum();
        let provenance = self.cx.id(object.span, object.location);
        if let Some(left) = self.first_side(range.start) {
            self.side(&style, left, provenance);
        }
        style.spacing = Some(space_beyond(width, points(&style)) + inset);
        self.push("\u{a0}".into(), &style, provenance);
        let render = &mut self.cx.render;
        if render.reported_boxes.insert((object.span, object.location)) {
            render
                .over_text
                .push((object.element.to_string(), provenance));
        }
    }

    /// Writes an inline formula: a quantity alone as text, another as Office
    /// Math, or where that cannot hold it as its reading.
    fn formula(&mut self, index: usize, style: &SegmentStyle, shown: Shown) {
        let math = &self.cx.collected.maths[index];
        let id = self.cx.id(math.span, math.location);
        if let Some(quantity) = lone_quantity(&math.formula) {
            self.quantity(math, quantity, style, shown, id);
            return;
        }
        let mut own = self.object_style(math.location, &style.style, shown);
        own.caps = own.caps.and(Some(false));
        let reading = math.formula.reading(&math.settings.number);
        self.cx.piece(math.span, math.location, &reading);
        if folio_ooxml::omml::fits(&math.formula) {
            // As Office Math, in the text's size and colour (SPEC §8.3).
            let bold = self.cx.math_bold(math);
            self.cx.walk.inline_math.push(InlineMath {
                at: self.runs.len(),
                math: folio_ooxml::omml::Math {
                    bold,
                    ..omml(math, None, false, id)
                },
                style: TextStyle {
                    size: own.over(self.base).size,
                    // Light in a bold placeholder.
                    bold: (!bold && self.base.bold == Some(true)).then_some(false),
                    color: own.color,
                    hidden: own.hidden,
                    ..TextStyle::default()
                },
                fallback: reading,
            });
            self.barrier = self.runs.len();
            return;
        }
        self.cx.warn_once(
            "math-too-large",
            math.span,
            "a formula too large for PowerPoint's equations is its reading".into(),
        );
        own.italic = Some(true);
        if self.cx.slide.step.is_some() {
            let mut plain = self.plain_style(&style.style);
            plain.italic = Some(true);
            self.cx
                .stepped(&own, &plain, self.base, &reading, math.span, self.fonts);
        }
        self.push(reading, &own, id);
    }

    /// Writes a quantity alone (`#qty`, `#num`, a control's value) as text,
    /// as it reads, upright and without a warning (D-969-1).
    fn quantity(
        &mut self,
        math: &TextMath,
        quantity: &folio_math::MathCall,
        style: &SegmentStyle,
        shown: Shown,
        id: ProvenanceId,
    ) {
        let (base, fonts) = (self.base, self.fonts);
        let mut plain = self.plain_style(&style.style);
        let mut style = self.object_style(math.location, &style.style, shown);
        self.raise(&mut style);
        // Set as written (D-1339-1): `mm` in capitals would be another unit.
        style.caps = style.caps.and(Some(false));
        // Bold by its `math-weight` in light text too (D-2056-1).
        if math.settings.bold {
            plain.bold = Some(true);
        }
        if self.cx.math_bold(math) {
            style.bold = Some(true);
        }
        let family = self.cx.written_family(&style, base, fonts);
        let number = &math.settings.number;
        let set = style.over(base);
        let pieces = (self.cx).quantity_pieces(quantity, number, family.as_deref(), &set);
        let text: String = pieces.iter().map(|(t, _)| t.as_str()).collect();
        if self.cx.slide.step.is_some() {
            self.cx
                .stepped(&style, &plain, base, &text, math.span, fonts);
        }
        self.cx.piece(math.span, math.location, &text);
        for (text, raised) in pieces {
            let mut style = style.clone();
            // A power raised from the baseline of the text around it.
            if raised {
                style.baseline = Some(style.baseline.unwrap_or(0) + SUPERSCRIPT);
            }
            self.push(text, &style, id);
        }
    }

    /// Places a drawing beside the text: a picture of it as layout sets it,
    /// or with `export-as: native` its shapes (SPEC §9.4).
    fn drawing(&mut self, object: &TextObject, drawing: &TextDrawing) {
        let provenance = self.cx.id(object.span, object.location);
        let alt = drawing.alt.as_deref().unwrap_or("").to_owned();
        // A step that changes it lays its slide out anew (#1269).
        self.cx.slide.changes |= self.cx.step_changes(drawing);
        let kind = match drawing.native {
            true => FreeKind::Native(Box::new(
                (self.cx).native(object, drawing, provenance, alt, self.fonts),
            )),
            false => FreeKind::Laid {
                alt,
                provenance,
                math: None,
            },
        };
        self.free.push(Free {
            location: object.location,
            kind,
        });
    }

    /// The character before `at` in the paragraph's text.
    fn before(&self, at: usize) -> usize {
        let text = &self.paragraph.paragraph.text[..at];
        text.char_indices().next_back().map_or(at, |(i, _)| i)
    }

    /// Where the text of `range` is cut into pieces, its ends included; none
    /// where it is empty.
    fn cuts(&self, range: &Range<usize>) -> Vec<usize> {
        if range.is_empty() {
            return Vec::new();
        }
        // By the source each is from: its instance, for provenance and for
        // what a step shows of it.
        let sources = self.paragraph.sources.iter();
        let sources = sources.flat_map(|s| [s.range.start, s.range.end]);
        // Where the pauses hide from, which no source need start at.
        let pauses = self.paused_from.into_iter().chain(self.cut_from);
        // And where highlighted boxes start and end, and the last character
        // before a box's side.
        let boxes = self.highlights.iter();
        let boxes = boxes.flat_map(|(lit, _)| [lit.start, lit.end]);
        let sides = self.insets.iter();
        let sides = sides.flat_map(|(at, _)| [self.before(*at), *at]);
        let mut cuts: Vec<usize> = sources
            .chain(pauses)
            .chain(boxes)
            .chain(sides)
            .filter(|at| range.start < *at && *at < range.end)
            .chain([range.start, range.end])
            .collect();
        cuts.sort_unstable();
        cuts.dedup();
        cuts
    }

    /// Writes a piece of the text, all of one source, in `style`.
    fn text(
        &mut self,
        range: Range<usize>,
        style: &SegmentStyle,
        case: Case,
        lang: Option<&folio_text::Lang>,
    ) {
        let paragraph = self.paragraph;
        // A line that ends at a horizontal space drops it (SPEC §4.2).
        let text = paragraph.paragraph.text.as_str();
        if crate::office_shapes::dropped_gap(text, range.clone(), style) {
            return;
        }
        // A hung trailer in a paragraph of its own starts with the gap that
        // keeps it off the text.
        let gap = paragraph.hung_from == Some(0) && range.start == 0;
        let piece = self.piece_text(&range, gap, case, lang);
        if piece.is_empty() && !gap {
            return;
        }
        let mut sources = paragraph.sources.iter();
        let source = sources.find(|s| s.range.contains(&range.start));
        // The innermost instance the text is in.
        let location = source
            .map(|s| s.location)
            .filter(|l| *l != Location::DETACHED)
            .unwrap_or(paragraph.location);
        let mut shown = self.cx.shown(location);
        if shown == Shown::Absent || self.cut_from.is_some_and(|at| range.start >= at) {
            return;
        }
        if self.paused_from.is_some_and(|at| range.start >= at) {
            shown = Shown::Hidden;
        }
        let id = self.cx.id(paragraph.span, location);
        // PowerPoint has no margin beside its text: a hung trailer stays in
        // the placeholder (D-1343-1).
        if paragraph.hung_from.is_some_and(|at| range.contains(&at)) {
            let element = self.element_at(location);
            let unsupported = &mut self.cx.render.unsupported;
            unsupported.push(("trailer-position", element, id));
        }
        if piece.is_empty() {
            return;
        }
        if case == Case::Lower {
            let element = self.element_at(location);
            self.cx.report.direct.push(folio_ooxml::docx::Direct {
                property: "text-transform".to_owned(),
                element,
                reason: folio_ooxml::report::DirectReason::FixedText,
                at: id,
            });
        }
        self.log(source, &range, location, &piece);
        self.text_run(piece, range, (location, source), style, shown, id);
    }

    /// The text of a piece as a run has it. PowerPoint sets capitals itself
    /// (`cap`), but has no small letters of its own: they are written so
    /// (D-1339-1), with the paragraph's text deciding where words end.
    fn piece_text(
        &self,
        range: &Range<usize>,
        gap: bool,
        case: Case,
        lang: Option<&folio_text::Lang>,
    ) -> String {
        let text = self.paragraph.paragraph.text.as_str();
        let written = match case {
            Case::Lower => Cow::Owned(folio_text::case::transform_range(
                text,
                range.clone(),
                case,
                lang,
            )),
            _ => Cow::Borrowed(&text[range.clone()]),
        };
        let piece: String = written
            .chars()
            .filter(|c| *c != folio_text::OBJECT)
            .map(|c| if c == '\u{2028}' { '\n' } else { c })
            .collect();
        match gap {
            true => piece.trim_start_matches('\u{2003}').to_owned(),
            false => piece,
        }
    }

    /// The name of the element at `location`, or of the block being written,
    /// for the export report.
    fn element_at(&self, location: Location) -> String {
        let element = self.cx.element_name(location);
        element
            .or_else(|| self.cx.walk.enclosing_names.last().cloned())
            .unwrap_or_default()
    }

    /// Notes a piece's text, with the bytes of its source it is, for the
    /// leak check.
    fn log(
        &mut self,
        source: Option<&TextSource>,
        range: &Range<usize>,
        location: Location,
        piece: &str,
    ) {
        let Some(source) = source else {
            self.cx.piece(Span::detached(), location, piece);
            return;
        };
        let exact = source.within.len() == source.range.len();
        let within = match exact {
            true => {
                let at = source.within.start + (range.start - source.range.start);
                at..at + range.len()
            }
            false => source.within.clone(),
        };
        self.cx.log.pieces.push(Piece {
            source: source.span,
            location,
            within,
            exact,
            text: piece.into(),
        });
    }

    /// Writes the run of a piece of text at `range`, from `source` in the
    /// instance at `location`.
    fn text_run(
        &mut self,
        piece: String,
        range: Range<usize>,
        (location, source): (Location, Option<&TextSource>),
        segment: &SegmentStyle,
        shown: Shown,
        id: ProvenanceId,
    ) {
        let now = self.cx.step_text(location, &segment.style);
        let mut style = self.fonts.refer(&now);
        shown.apply(&mut style);
        self.raise(&mut style);
        if self.cx.slide.step.is_some() {
            // As the text stage set it, where a step may set it otherwise.
            let plain = self.plain_style(&segment.style);
            let at = source.map_or(self.paragraph.span, |s| s.span);
            self.cx
                .stepped(&style, &plain, self.base, &piece, at, self.fonts);
        }
        if let Some(color) = self.highlight(&range) {
            style.highlight = Some(color);
        }
        if let Some(left) = self.first_side(range.start) {
            let spacing = style.spacing.unwrap_or(0) + left;
            self.side(&style, spacing, id);
        }
        // A horizontal space is one space, as wide as it is by its character
        // spacing (D-1345-4).
        let first = piece.chars().next();
        let faces = self.cx.doc.faces;
        let gap = crate::office_shapes::gap_spacing(segment, first, points(&style), faces);
        if let Some(gap) = gap {
            style.spacing = Some((gap * 100.0).round() as i32);
        }
        // A box's padding and border as the space after the character before
        // its side, so that the text after it stands where layout sets it, at
        // its shape's side.
        let sides = self.insets.iter().filter(|(at, _)| *at == range.end);
        let inset: i32 = sides
            .filter(|_| self.before(range.end) == range.start)
            .map(|(_, inset)| *inset)
            .sum();
        if inset != 0 {
            style.spacing = Some(style.spacing.unwrap_or(0) + inset);
        }
        let mut written = diff(&style, self.base);
        // It says its size, so that the look a template or the master gives
        // the text does not change it.
        if gap.is_some() {
            written.size = style.size;
        }
        self.push_written(piece, written, id);
    }
}

/// Where a paragraph's text starts after its list item's `marker` and the
/// space after that, however it is written.
fn after_marker(paragraph: &CollectedParagraph, marker: Option<&str>) -> usize {
    let text = paragraph.paragraph.text.as_str();
    let skip = match marker {
        Some(marker) if text.starts_with(marker) => marker.len(),
        Some(marker) if text.starts_with(marker.trim_end()) => marker.trim_end().len(),
        _ => 0,
    };
    if skip == 0 {
        return 0;
    }
    let blank = text[skip..].len() - text[skip..].trim_start().len();
    // A horizontal space that starts the item stays (SPEC §4.2).
    let segments = paragraph.paragraph.segments.iter();
    let gap = segments
        .zip(&paragraph.segments)
        .find(|(segment, style)| style.gap.is_some() && segment.range.start >= skip)
        .map_or(text.len(), |(segment, _)| segment.range.start);
    (skip + blank).min(gap)
}

/// The size of text in `style`, in points.
fn points(style: &TextStyle) -> f64 {
    style.size.map_or(18.0, |s| f64::from(s) / 100.0)
}

/// The spacing that makes a no-break space `width` wide in text of `size`
/// points: the space is about a quarter of an em wide in the faces
/// PowerPoint offers.
fn space_beyond(width: Abs, size: f64) -> i32 {
    let width = (width.to_pt() - size / 4.0).max(0.0);
    (width * 100.0).round() as i32
}

/// Trims the spaces at a paragraph's own start and end, not beside the
/// formulas that stand between its runs.
fn trim(runs: &mut Vec<DeckRun>, maths: &mut [InlineMath]) {
    // A no-break space stays: it keeps the room of a picture or a dynamic
    // element's box (D-1642-3).
    let blank = |c: char| c.is_whitespace() && c != '\u{a0}';
    // A paragraph that only spaces are left of, as where the `#only` it held
    // is not there, is no paragraph.
    if maths.is_empty() && runs.iter().all(|r| r.text.trim_matches(blank).is_empty()) {
        runs.clear();
    }
    // Nor does a paragraph start with one.
    while maths.first().is_none_or(|m| m.at > 0)
        && let Some(first) = runs.first_mut()
    {
        let trimmed = first.text.trim_start_matches(blank).to_owned();
        if !trimmed.is_empty() {
            first.text = trimmed;
            break;
        }
        runs.remove(0);
        for math in maths.iter_mut() {
            math.at -= 1;
        }
    }
    // A footnote anchor's marker, where a note is not shown, leaves trailing
    // spaces; PowerPoint's text needs no trailing space.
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
