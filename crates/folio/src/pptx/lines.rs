//! How the lines of text stand in Folio's layout and in PowerPoint.

use std::borrow::Cow;
use std::collections::HashMap;

use ecow::EcoString;
use folio_component::{Abs, Location, Value};
use folio_core::layout::{LineHeightKind, TextLineBox};
use folio_core::style::Properties;
use folio_core::text::{CollectedParagraph, TextBlock, TextFlow};
use folio_ooxml::deck::{Shrink, TextBody};

use super::cx::Cx;
use super::extents::FirstLine;
use super::fit::line_share;
use super::{EMU_PER_PT, tall};
use crate::office_shapes::emu;

/// How the lines of each block stand in a layout pass's `lines` of `text`,
/// by the block's first paragraph.
pub(super) fn line_sets_of(
    cx: &Cx<'_>,
    (lines, text): (&folio_core::layout::Lines, &folio_core::text::Text),
    scale: (f64, f64),
    on_template: bool,
) -> HashMap<Location, LineSet> {
    let (props, collected) = (cx.props, cx.collected);
    // How each face shares PowerPoint's single spacing, read once.
    let drops = std::cell::RefCell::new(HashMap::<usize, Option<f64>>::new());
    let set = |(owner, (index, block)): (&Location, &(usize, &TextBlock))| {
        let length = |name: &str| match block.style.value(props, props.builtin(name)) {
            Some(Value::Length(l)) => *l,
            _ => Abs::zero(),
        };
        let laid = lines;
        let mut lines = Cow::Borrowed(&laid.paragraphs.get(*index)?.lines[..]);
        let size = length("font-size");
        let paragraph = text.paragraphs.get(*index)?;
        let mut input = folio_core::layout::input(paragraph, props, cx.render.exporter.fonts);
        input.objects = laid.maths.metrics(&paragraph.objects);
        // The marker that PowerPoint sets as a bullet or a number is
        // not on its line, but in the room beside the line.
        let starts = |m: &&EcoString| paragraph.shaped.paragraph.text.starts_with(m.as_str());
        let marker = cx
            .measuring
            .markers
            .get(owner)
            .filter(starts)
            .map_or(0, |m| m.len());
        let led = |range: &std::ops::Range<usize>| range.end <= marker;
        let more = without_marker(&mut lines, &paragraph.shaped, &input, led);
        let lines = &*lines;
        let of_style =
            folio_core::layout::text_line_box(cx.render.exporter.fonts, &paragraph.style, props);
        // Its text on the line, not raised, and no objects, which
        // have no face.
        let ranges = paragraph.shaped.paragraph.segments.iter();
        let segments = paragraph.segments.iter().zip(&input.segments);
        let mut texts: Vec<_> = ranges
            .zip(segments)
            .filter(|(_, (_, m))| m.shift == Abs::zero())
            .filter_map(|(t, (s, m))| {
                let drop = *drops.borrow_mut().entry(s.face?).or_insert_with(|| {
                    let font = cx.render.exporter.fonts.faces().get(s.face?)?.font()?;
                    let spacing = font.office_spacing();
                    (spacing > 0.0).then(|| 1.0 - font.office_descent() / spacing)
                });
                // A marker beside the line is as large as the text there.
                let share = match led(&t.range) && m.size > size {
                    true => size.to_pt() / m.size.to_pt(),
                    false => 1.0,
                };
                let own = m.size * share;
                // A `line-height` sets how far its line reaches,
                // whatever its font does.
                let (ascent, descent) = match &input.style.strut {
                    Some(strut) => strut.text(&input.style, own),
                    None => (m.ascent * share, m.descent * share),
                };
                Some((&t.range, TextLine::of(own, ascent, descent, drop)))
            })
            .collect();
        // A line is its text's, where its marker is no larger.
        texts.sort_by_key(|(range, _)| led(range));
        let texts = || texts.iter().copied();
        // The largest text on a line is what PowerPoint spaces it by.
        let on = |line: &folio_core::layout::Line| {
            texts()
                .filter(|(range, _)| range.start < line.content_end && range.end > line.range.start)
                .map(|(_, text)| text)
                .reduce(|a, b| if b.size > a.size { b } else { a })
        };
        let own = texts()
            .map(|(_, text)| text)
            .find(|t| t.size == size.to_pt());
        let mut set = LineSet::of(lines, on, own, size, of_style, scale)?;
        set.marker = more;
        // A template spaces its lines itself, and the percentage would
        // widen a line that holds a tall formula by more than
        // layout's leading: a block without a second line does not
        // need it.
        let mut wraps = false;
        let mut tall = false;
        for child in &block.children {
            let TextFlow::Paragraph(index) = child else {
                continue;
            };
            wraps |= laid.paragraphs.get(*index)?.lines.len() > 1;
            tall |= holds_tall(text.paragraphs.get(*index)?, &laid.maths, size);
        }
        if on_template || (tall && !wraps) {
            set.percent = SINGLE;
            set.single = true;
        }
        // Cambria Math sets the parts of a fraction further apart.
        let formulas = collected.paragraphs.get(*index)?.objects.iter();
        let mut formulas = formulas
            .filter_map(|o| collected.maths.get(o.math.as_ref()?.formula))
            .map(|math| &math.formula);
        if !on_template
            && tall
            && !wraps
            && texts().next().is_some()
            && formulas.any(folio_ooxml::omml::has_fraction)
        {
            let single = set.first.single(set.scale).1;
            let reach = FRACTION * set.first.size / set.scale;
            set.grown = (reach - set.raised - single).max(0.0);
        }
        if tall && wraps {
            let first = lines.first()?;
            let objects = collected.paragraphs.get(*index)?.objects.iter();
            let mut maths = objects
                .filter(|o| first.range.contains(&o.at))
                .filter_map(|o| collected.maths.get(o.math.as_ref()?.formula))
                .map(|math| &math.formula);
            let above = set.raised + set.first.single(set.scale).1;
            let reach = FRACTION * set.first.size / set.scale;
            set.grows = Some(match maths.any(folio_ooxml::omml::has_fraction) {
                true => (reach - above).max(0.0),
                false => 0.0,
            });
        }
        // One line of a formula alone, which has no face.
        let alone = collected.paragraphs.get(*index)?.objects.iter();
        let mut alone = alone.filter(|o| o.math.is_some()).peekable();
        if let [line] = lines
            && texts().next().is_none()
            && alone.peek().is_some()
            && let Some(font) =
                crate::office_shapes::text_font(props, &block.style, cx.render.exporter.fonts)
            && font.office_spacing() > 0.0
        {
            let drop = 1.0 - font.office_descent() / font.office_spacing();
            let text = TextLine::of(size, line.ascent, line.descent, Some(drop));
            let (single, drop) = text.single(set.scale);
            // The line is as tall as text (SPEC §8.2), which has its room
            // in PowerPoint's own spacing.
            let sizes = || input.objects.iter();
            let above = sizes().map(|m| m.ascent.to_pt()).fold(drop, f64::max);
            let below = (sizes().map(|m| m.descent.to_pt())).fold(single - drop, f64::max);
            let mut maths = alone.filter_map(|o| {
                let math = collected.maths.get(o.math.as_ref()?.formula)?;
                Some(&math.formula)
            });
            let fraction = match maths.any(folio_ooxml::omml::has_fraction) {
                true => FRACTION * text.size / set.scale,
                false => 0.0,
            };
            set.lone = Some((above.max(fraction), below));
        }
        // The lines of a block of several paragraphs are not known
        // by its first.
        let paragraphs = block.children.iter();
        let paragraphs = paragraphs.filter(|c| matches!(c, TextFlow::Paragraph(_)));
        if paragraphs.count() == 1 {
            set.pieces = folio_core::layout::pieces(&input);
        }
        let gutter = input.style.hang.map_or(0.0, |hang| hang.gutter.to_pt());
        set.gutter = gutter;
        set.slot = laid.slots.get(*index)?.width.to_pt();
        set.stretches = stretches(&collected.paragraphs.get(*index)?.paragraph.text, lines);
        // Of all its paragraphs, such as those around a list in it.
        let own = block.children.iter().filter_map(|child| match child {
            TextFlow::Paragraph(index) => Some(*index),
            TextFlow::Block(_) => None,
        });
        set.whole = Whole::most(own.filter_map(|i| {
            Whole::of(
                collected.paragraphs.get(i)?,
                &text.paragraphs.get(i)?.shaped.breaks,
                &laid.paragraphs.get(i)?.lines,
                laid.slots.get(i)?.width,
            )
        }));
        // An image on its first line leaves the text, whose line is
        // no taller for it, as it is for a formula.
        let first = lines.first()?.range.clone();
        let objects = collected.paragraphs.get(*index)?.objects.iter();
        let mut objects = objects.filter(|o| first.contains(&o.at)).peekable();
        if objects.peek().is_some() && objects.all(|o| o.image.is_some()) {
            set.raised = 0.0;
        }
        // Nor is its last line deeper for one that hangs below it.
        let last = lines.last()?.range.clone();
        let objects = collected.paragraphs.get(*index)?.objects.iter();
        let mut objects = objects.filter(|o| last.contains(&o.at)).peekable();
        if objects.peek().is_some() && objects.all(|o| o.image.is_some()) {
            set.lowered = 0.0;
        }
        let objects = &collected.paragraphs.get(*index)?.objects;
        set.set_heights(lines, on, |line| {
            let mut objects = objects.iter().filter(|o| line.range.contains(&o.at));
            objects.any(|o| o.image.is_none())
        });
        Some((*owner, set))
    };
    cx.matched.first_paragraphs.iter().filter_map(set).collect()
}

/// The leading of a block's lines, in EMU.
pub(super) fn leading_of(
    fonts: &folio_core::fonts::Fonts,
    props: &Properties,
    block: &TextBlock,
) -> i64 {
    let line = folio_core::layout::text_line_box(fonts, &block.style, props);
    emu(line.leading).max(0)
}

/// How far apart a block's lines are, in EMU: its `line-height`, or
/// PowerPoint's single spacing and its leading.
pub(super) fn pitch_of(
    fonts: &folio_core::fonts::Fonts,
    props: &Properties,
    block: &TextBlock,
) -> i64 {
    let line = folio_core::layout::text_line_box(fonts, &block.style, props);
    let size = match block.style.value(props, props.builtin("font-size")) {
        Some(Value::Length(size)) => *size,
        _ => Abs::zero(),
    };
    match line.set {
        Some(_) => emu(line.height()),
        None => emu(size * 1.2) + emu(line.leading).max(0),
    }
}

/// How the lines of a block's text are set, at any width.
#[derive(Debug, Clone)]
pub(super) struct LineSet {
    /// The baselines of its lines in layout, below the first, in points.
    pub baselines: Vec<f64>,
    /// The space between its lines, in points.
    pub leading: f64,
    /// What a `line-height` sets them apart by, if one does.
    pub set: Option<LineHeightKind>,
    /// From one line's baseline to the next's, in points, where no line is
    /// taller than its text: its height and `leading`.
    pub pitch: f64,
    /// Its line's ascent as a share of the line's height.
    pub ascent: f64,
    /// Its font size, in points.
    pub size: f64,
    /// How many times the size of layout's the slide is, down it.
    pub scale: f64,
    /// The text of its first line, and that of the lines after it.
    pub first: TextLine,
    pub rest: TextLine,
    /// The spacing its lines are given in PowerPoint for them to stand as
    /// far apart as in layout, in thousandths of a percent of its single
    /// spacing.
    pub percent: u32,
    /// Whether it has single spacing whatever its leading, for a tall formula
    /// in its one line or on a template.
    pub single: bool,
    /// How tall each of its lines is in PowerPoint at that spacing, in
    /// points of layout's page: by its largest text, and taller in the same
    /// proportion for a formula in it.
    pub heights: Vec<f64>,
    /// How far above its text's ascent its first line reaches, and below
    /// its text's descent its last, for a tall object in it, in points.
    pub raised: f64,
    pub lowered: f64,
    /// How far below its text's descent its first line reaches, in points.
    pub hangs: f64,
    /// How much further its first line reaches in layout above and below the
    /// baseline for a larger marker, in points: PowerPoint's bullets and
    /// numbers take no room in their line.
    pub marker: (f64, f64),
    /// How much higher than `raised` PowerPoint's first line reaches above its
    /// baseline for a fraction in it, in points.
    pub grown: f64,
    /// How far above and below its baseline PowerPoint's line reaches, in
    /// points, where it is a formula alone.
    pub lone: Option<(f64, f64)>,
    /// How much higher than its text its first line reaches in single spacing
    /// for a fraction in it, in points, where it is several lines and one of
    /// them holds a tall formula, which PowerPoint widens by the percentage as
    /// a whole.
    pub grows: Option<f64>,
    /// The widths of its lines, from one forced break to the next.
    pub stretches: Vec<Vec<f64>>,
    /// The words of its text, how wide its lines may be, and how much wider
    /// its first, for the markers that hang before it, in points. A slide's
    /// paragraphs have no indent of their own.
    pub pieces: Vec<folio_core::layout::Piece>,
    pub slot: f64,
    pub gutter: f64,
    /// How many more lines than layout's PowerPoint is thought to need,
    /// where its lines are set closer for them ([`Self::keep_height`]).
    pub more: usize,
    /// Its line that needs the most room to stay whole.
    pub whole: Option<Whole>,
}

/// A line of text that must not break where PowerPoint sets it wider, and
/// how wide the line may be in Folio's layout.
#[derive(Debug, Clone, Copy)]
pub(super) struct Whole {
    pub text: Abs,
    /// The room it needs beside it in PowerPoint.
    pub wants: Abs,
    pub slot: Abs,
}

impl Whole {
    /// The one of `lines` that lacks the most room.
    pub(super) fn most(lines: impl Iterator<Item = Self>) -> Option<Self> {
        let lacks = |w: &Self| w.text + w.wants - w.slot;
        lines.reduce(|a, b| if lacks(&b) > lacks(&a) { b } else { a })
    }

    /// The one of a paragraph's `lines` that needs the most room: of those
    /// that no width breaks in layout, and of the single words that stand
    /// alone on a line of text it wraps, whose other lines may break
    /// elsewhere. None for a paragraph with a trailer, which stands at the
    /// other side of its line.
    pub(super) fn of(
        paragraph: &CollectedParagraph,
        breaks: &[folio_text::Break],
        lines: &[folio_core::layout::Line],
        slot: Abs,
    ) -> Option<Self> {
        if paragraph.trailer.is_some() {
            return None;
        }
        let text = &paragraph.paragraph.text;
        let ends = |line: &folio_core::layout::Line| {
            line.range.end == text.len()
                || (text.get(..line.range.end)).is_some_and(|t| t.ends_with('\u{2028}'))
        };
        let mut starts = true;
        let mut hyphen = false;
        let mut whole: Option<Self> = None;
        for line in lines {
            let (alone, part) = (starts && ends(line), hyphen || line.hyphen);
            (starts, hyphen) = (ends(line), line.hyphen);
            let inside = |b: &folio_text::Break| {
                b.kind != folio_text::BreakKind::Hyphenate
                    && line.range.start < b.offset
                    && b.offset < line.content_end
            };
            let word = !part && line.range.start < line.content_end && !breaks.iter().any(inside);
            if !alone && !word {
                continue;
            }
            let formula = (paragraph.objects.iter())
                .any(|object| object.math.is_some() && line.range.contains(&object.at));
            let wants = match formula {
                true => crate::office_shapes::formula_wants(line.width),
                false => crate::office_shapes::line_wants(line.width),
            };
            if whole.is_none_or(|w| line.width + wants > w.text + w.wants) {
                whole = Some(Self {
                    text: line.width,
                    wants,
                    slot,
                });
            }
        }
        whole
    }
}

/// How tall a formula on a line may be, as a share of the font size, before
/// PowerPoint's line grows for it, whose fractions stand taller than layout's.
const TALL: f64 = 1.0;

/// How far above its baseline a line of single spacing reaches in PowerPoint
/// for a stacked fraction in it, as a share of the font size (measured,
/// `tests/office/README.md`).
const FRACTION: f64 = 1.1;

/// Whether a paragraph set at `size` holds a formula that PowerPoint's line
/// grows for, or is formulas alone, with no text to measure its line by. A
/// picture stands beside the text, not in its line.
fn holds_tall(
    paragraph: &folio_core::text::TextParagraph,
    maths: &folio_core::layout::Maths,
    size: Abs,
) -> bool {
    let alone = paragraph.segments.iter().all(|s| s.face.is_none());
    let sizes = maths.metrics(&paragraph.objects);
    paragraph.objects.iter().zip(&sizes).any(|(object, m)| {
        let high = (m.ascent + m.descent).to_pt() > TALL * size.to_pt();
        object.math.is_some() && (alone || high)
    })
}

/// Takes the segments of the marker, which `led` tells, out of the reach of
/// a paragraph's first line, and gives how much further it reached above and
/// below its baseline for them, in points.
fn without_marker(
    lines: &mut Cow<'_, [folio_core::layout::Line]>,
    shaped: &folio_text::Shaped,
    input: &folio_core::layout::ParagraphInput<'_>,
    led: impl Fn(&std::ops::Range<usize>) -> bool,
) -> (f64, f64) {
    let Some(first) = lines.first() else {
        return (0.0, 0.0);
    };
    let taller = |reach: (Abs, Abs), by: (Abs, Abs)| (reach.0.max(by.0), reach.1.max(by.1));
    let (mut marker, mut rest) = ((Abs::zero(), Abs::zero()), (Abs::zero(), Abs::zero()));
    for (segment, m) in shaped.paragraph.segments.iter().zip(&input.segments) {
        let on = segment.range.start < first.range.end && first.range.start < segment.range.end;
        if !on || matches!(segment.kind, folio_text::SegmentKind::Object) {
            continue;
        }
        let reach = match led(&segment.range) {
            true => &mut marker,
            false => &mut rest,
        };
        // Lines with a `line-height` reach as far as that says.
        let own = match &input.style.strut {
            Some(strut) => strut.segment(&input.style, m),
            None => (m.ascent, m.descent),
        };
        *reach = taller(*reach, own);
    }
    let offsets = folio_core::layout::object_offsets(shaped);
    for (at, object) in offsets.iter().zip(&input.objects) {
        if first.range.contains(at) {
            let own = (object.ascent, object.descent);
            let own = match &input.style.strut {
                Some(strut) => strut.object(&input.style, own),
                None => own,
            };
            rest = taller(rest, own);
        }
    }
    // Only where nothing else on the line reaches as far.
    let beyond = |marker: Abs, rest: Abs, line: Abs| match marker >= line && rest > Abs::zero() {
        true => (line - rest).max(Abs::zero()),
        false => Abs::zero(),
    };
    let more = (
        beyond(marker.0, rest.0, first.ascent),
        beyond(marker.1, rest.1, first.descent),
    );
    if more == (Abs::zero(), Abs::zero()) {
        return (0.0, 0.0);
    }
    let first = &mut lines.to_mut()[0];
    first.ascent -= more.0;
    first.descent -= more.1;
    (more.0.to_pt(), more.1.to_pt())
}

/// The widths of a paragraph's lines, in points, from one forced break to
/// the next.
pub(super) fn stretches(text: &str, lines: &[folio_core::layout::Line]) -> Vec<Vec<f64>> {
    let breaks = |line: &folio_core::layout::Line| {
        let ends = text.get(..line.range.end);
        ends.is_some_and(|t| t.ends_with('\u{2028}'))
    };
    lines
        .split_inclusive(breaks)
        .map(|lines| lines.iter().map(|line| line.width.to_pt()).collect())
        .collect()
}

/// A line of text alone, of one size, in points.
#[derive(Debug, Clone, Copy)]
pub(super) struct TextLine {
    /// The font size.
    pub size: f64,
    /// How far it reaches above its baseline and below it.
    pub ascent: f64,
    pub descent: f64,
    /// The share of PowerPoint's single spacing above its baseline.
    pub drop: f64,
}

impl TextLine {
    /// Text of a face that shares single spacing by `drop`, else by its
    /// ascent and descent.
    pub(super) fn of(size: Abs, ascent: Abs, descent: Abs, drop: Option<f64>) -> Self {
        let (ascent, descent) = (ascent.to_pt(), descent.to_pt());
        let height = ascent + descent;
        let own = if height > 0.0 { ascent / height } else { 0.0 };
        Self {
            size: size.to_pt(),
            ascent,
            descent,
            drop: drop.unwrap_or(own),
        }
    }

    pub(super) fn height(&self) -> f64 {
        self.ascent + self.descent
    }

    /// Its height in PowerPoint's own single spacing, 1.2 times the font's
    /// size, and how far below its top its baseline is there: the font's
    /// metrics share it, its line gap above the text as in Word
    /// ([`folio_fonts::Font::office_descent`]). In points of layout's page, on
    /// a slide `scale` times its size.
    pub(super) fn single(&self, scale: f64) -> (f64, f64) {
        let single = 1.2 * self.size / scale;
        (single, single * self.drop)
    }

    /// That height where the paragraph has `percent` of single spacing.
    pub(super) fn spaced(&self, scale: f64, percent: u32) -> f64 {
        self.single(scale).0 * percent_share(percent)
    }

    /// The share of a line, `tall` at `percent` of single spacing, below its
    /// baseline: a quarter, but lines closer than single ones are cut above
    /// their text and keep what single spacing has below it (measured,
    /// `tests/office/README.md`), with a formula that hangs `depth` below the
    /// text.
    fn below(&self, scale: f64, percent: u32, tall: f64, depth: f64) -> f64 {
        let quarter = tall * (1.0 - EXACT_DROP);
        let (single, drop) = self.single(scale);
        match percent <= SINGLE {
            true => (single - drop + depth).clamp(0.0, tall.max(0.0)),
            false => quarter,
        }
    }
}

/// The share of an exact line spacing above the baseline in PowerPoint, in
/// every font, and of a percentage of its single spacing (measured,
/// `tests/office/README.md`).
pub(super) const EXACT_DROP: f64 = 0.75;

/// PowerPoint's single spacing, in thousandths of a percent of it.
pub(super) const SINGLE: u32 = 100_000;

pub(super) fn percent_share(percent: u32) -> f64 {
    f64::from(percent) / f64::from(SINGLE)
}

/// The percentage that makes lines whose single spacing is `single` stand
/// `pitch` apart, to a tenth of a percent, a font's metrics halfway between two
/// alike at every size.
pub(super) fn percent_for(pitch: f64, single: f64) -> u32 {
    let percent = (pitch.max(0.0) / single * 1000.0 + 0.01).round() as u32 * 100;
    if percent > 0 { percent } else { SINGLE }
}

/// The widest of the spacings of a text's lines, of which shrinking takes
/// the smallest share: single spacing without any.
pub(super) fn most_percent(percents: impl Iterator<Item = u32>) -> u32 {
    percents.max().unwrap_or(SINGLE)
}

/// The widest of the spacings of a text's paragraphs.
pub(super) fn percent_of(text: &TextBody) -> u32 {
    let lines = text.paragraphs.iter();
    // Exact ones do not come closer.
    let lines = lines.filter(|p| p.line_spacing.is_none());
    most_percent(lines.map(|p| p.line_percent.unwrap_or(SINGLE)))
}

impl LineSet {
    /// The lines of a paragraph set at `size`, on a slide `scale` times the
    /// size of layout's: `on` gives the text of a line, where it has any,
    /// and `own` is the text at the paragraph's own size.
    pub(super) fn of(
        lines: &[folio_core::layout::Line],
        on: impl Fn(&folio_core::layout::Line) -> Option<TextLine>,
        own: Option<TextLine>,
        size: Abs,
        of_style: TextLineBox,
        scale: (f64, f64),
    ) -> Option<Self> {
        let leading = of_style.leading;
        let (line, last) = (lines.first()?, lines.last()?);
        let tall = (line.ascent + line.descent).to_pt();
        let pitch = tall + leading.to_pt();
        let plain = |text: &TextLine| text.height() > 0.0;
        let first = on(line)
            .or(own)
            .filter(plain)
            .unwrap_or_else(|| TextLine::of(size, line.ascent, line.descent, None));
        let ending = on(last).or(own).filter(plain).unwrap_or(first);
        let rest = own.filter(plain).unwrap_or(first);
        let percent = percent_for(rest.height() + leading.to_pt(), rest.single(scale.1).0);
        (pitch > 0.0 && tall > 0.0).then(|| Self {
            baselines: lines
                .iter()
                .map(|l| (l.baseline - line.baseline).to_pt())
                .collect(),
            leading: leading.to_pt(),
            set: of_style.set,
            pitch,
            ascent: line.ascent.to_pt() / tall,
            size: size.to_pt(),
            scale: scale.1,
            first,
            rest,
            percent,
            single: false,
            heights: Vec::new(),
            raised: (line.ascent.to_pt() - first.ascent).max(0.0),
            lowered: (last.descent.to_pt() - ending.descent).max(0.0),
            hangs: 0.0,
            marker: (0.0, 0.0),
            grown: 0.0,
            lone: None,
            grows: None,
            stretches: Vec::new(),
            pieces: Vec::new(),
            slot: 0.0,
            gutter: 0.0,
            more: 0,
            whole: None,
        })
    }

    /// The same lines where PowerPoint sets their text at `size`, in
    /// hundredths of a point, with the same leading, if it is not layout's.
    pub(super) fn resized(&self, size: Option<u32>) -> Self {
        let mut set = self.clone();
        let Some(size) = size.map(|size| f64::from(size) / 100.0) else {
            return set;
        };
        (set.first.size, set.rest.size) = (size, size);
        set.more = 0;
        if !self.single && self.first.size > 0.0 && self.rest.size > 0.0 {
            let times = size / self.rest.size;
            let pitch = match self.set {
                None => self.rest.height() * times + self.leading,
                // Of its own size, or as far apart at every size.
                Some(LineHeightKind::Number) => (self.rest.height() + self.leading) * times,
                Some(LineHeightKind::Length) => self.rest.height() + self.leading,
            };
            set.percent = percent_for(pitch, set.rest.single(set.scale).0);
            let wider = percent_share(set.percent) / percent_share(self.percent);
            for (i, height) in set.heights.iter_mut().enumerate() {
                let own = if i == 0 { self.first } else { self.rest };
                *height *= wider * size / own.size;
            }
        }
        set
    }

    /// Finds how tall PowerPoint sets each of the lines, of which `on` gives
    /// the largest text and `holds` whether a formula is on one: an image
    /// leaves the text, whose line is as much taller as layout's.
    fn set_heights(
        &mut self,
        lines: &[folio_core::layout::Line],
        on: impl Fn(&folio_core::layout::Line) -> Option<TextLine>,
        holds: impl Fn(&folio_core::layout::Line) -> bool,
    ) {
        let times = percent_share(self.percent);
        let height = |(i, line): (usize, &folio_core::layout::Line)| {
            let text = match i {
                0 => self.first,
                _ => on(line).filter(|t| t.height() > 0.0).unwrap_or(self.rest),
            };
            let above = match i {
                0 => self.raised + self.grown,
                _ => (line.ascent.to_pt() - text.ascent).max(0.0),
            };
            let below = match i + 1 == lines.len() {
                true => self.lowered,
                false => (line.descent.to_pt() - text.descent).max(0.0),
            };
            let times = if holds(line) { times } else { 1.0 };
            text.spaced(self.scale, self.percent) + (above + below) * times
        };
        self.heights = lines.iter().enumerate().map(height).collect();
        self.hangs = match lines {
            [first, _, ..] => (first.descent.to_pt() - self.first.descent).max(0.0),
            _ => self.lowered,
        };
    }

    /// How many lines PowerPoint breaks the text into at `font` times its
    /// size: each takes the words that fit it, none hyphenated or closer
    /// together than their spaces are.
    pub(super) fn breaks(&self, font: f64) -> usize {
        // Sums of widths carry rounding.
        const SLACK: f64 = 0.05;
        let mut lines = 0;
        let mut reached: Option<f64> = None;
        let mut gap = 0.0;
        for piece in &self.pieces {
            // PowerPoint does not scale text with its slide.
            let slot = match lines <= 1 {
                true => self.slot * self.scale + self.gutter,
                false => self.slot * self.scale,
            };
            let width = piece.width * font;
            reached = match reached {
                Some(at) if at + gap + width <= slot + SLACK => Some(at + gap + width),
                _ => {
                    lines += 1;
                    Some(width)
                }
            };
            gap = piece.gap * font;
            if piece.ends {
                reached = None;
            }
        }
        lines.max(1)
    }

    /// Sets the lines closer where PowerPoint breaks the text into more of
    /// them than layout does, for all of them to be as tall together, down
    /// to just above single spacing, whose lines have their baselines
    /// elsewhere.
    pub(super) fn keep_height(&mut self) {
        let (laid, own) = (self.heights.len(), self.breaks(1.0));
        // A line of its own is kept whole ([`Whole`]).
        if own <= laid || laid < 2 || self.percent <= SINGLE {
            return;
        }
        let share = laid as f64 / own as f64;
        let percent = (f64::from(self.percent) * share / 100.0).round() as u32 * 100;
        let percent = percent.max(SINGLE + 100);
        let share = f64::from(percent) / f64::from(self.percent);
        self.heights.iter_mut().for_each(|h| *h *= share);
        self.percent = percent;
        self.more = own - laid;
    }

    /// How tall the lines are together where PowerPoint shrinks the text, at
    /// layout's width, in points: the tallest of them, as many as the
    /// smaller words need.
    pub(super) fn shrunk_height(&self, shrunk: Shrink) -> f64 {
        let font = self.shrunk_font(shrunk);
        let count = self.breaks(font);
        let mut heights = self.heights.clone();
        heights.sort_by(|a, b| b.total_cmp(a));
        let more = count.saturating_sub(heights.len()) as f64;
        let more = more * self.rest.spaced(self.scale, self.percent);
        let lines = heights.iter().take(count).sum::<f64>() + more;
        lines * font * line_share(shrunk.line_reduction, self.percent)
    }

    /// The share of its size that PowerPoint sets the text at where it is
    /// shrunk: it rounds the size to whole points (measured,
    /// `tests/office/README.md`), a half up.
    pub(super) fn shrunk_font(&self, shrunk: Shrink) -> f64 {
        if shrunk.font_scale == 100_000 {
            return 1.0;
        }
        let size = self.size * f64::from(shrunk.font_scale) / 100_000.0;
        ((size + 0.501).floor() / self.size.max(1.0)).clamp(0.01, 1.0)
    }

    /// [`Self::blank`] where PowerPoint shrinks the text.
    pub(super) fn shrunk_blank(&self, shrunk: Shrink) -> i64 {
        let font = self.shrunk_font(shrunk);
        let Some(tall) = self.heights.first().filter(|_| self.percent != SINGLE) else {
            return (self.blank() as f64 * font) as i64;
        };
        let tall = tall * line_share(shrunk.line_reduction, self.percent);
        let percent = self.percent.saturating_sub(shrunk.line_reduction);
        let drop = (tall - self.first.below(self.scale, percent, tall, self.hangs)) * font;
        emu(Abs::pt(drop - (self.first.ascent + self.raised) * font)).max(0)
    }

    /// Sets the lines smaller, as PowerPoint shrinks text, `width` of
    /// layout's page wide, in EMU: gives how far below the first baseline
    /// the last is then, in EMU. Smaller text takes fewer lines, by their
    /// length, which PowerPoint may set a little wider.
    pub(super) fn shrink(&mut self, shrunk: Shrink, width: f64) -> i64 {
        let font = f64::from(shrunk.font_scale) / 100_000.0;
        let width = width / EMU_PER_PT;
        let count = |lines: &Vec<f64>| {
            let long = 1.05 * lines.iter().sum::<f64>() * font / width.max(1.0);
            ((long + 0.15).ceil().max(1.0) as usize).min(lines.len())
        };
        let lines: usize = self.stretches.iter().map(count).sum();
        self.baselines.truncate(lines.max(1));
        let share = tall::height_share(shrunk, self.percent);
        self.heights.truncate(lines.max(1));
        if self.more > 0 {
            self.more = self.breaks(font).saturating_sub(lines);
        }
        let sizes = self.baselines.iter_mut().chain(&mut self.heights);
        sizes.for_each(|size| *size *= share);
        for v in [
            &mut self.leading,
            &mut self.pitch,
            &mut self.size,
            &mut self.raised,
            &mut self.lowered,
            &mut self.hangs,
            &mut self.marker.0,
            &mut self.marker.1,
            &mut self.grown,
        ] {
            *v *= share;
        }
        for text in [&mut self.first, &mut self.rest] {
            text.size *= share;
            text.ascent *= share;
            text.descent *= share;
        }
        emu(Abs::pt(self.baselines.last().copied().unwrap_or(0.0)))
    }

    /// How many lines stand where `first` was measured: those of the
    /// paragraph down to its last baseline there, where they are as wide as
    /// layout first broke them, else as many as its runs seem to be on.
    pub(super) fn count(&self, first: &FirstLine) -> usize {
        let reach = first.reach as f64 / EMU_PER_PT;
        let last = self.baselines.iter().position(|b| (b - reach).abs() < 0.1);
        last.map_or(first.lines, |last| last + 1)
    }

    /// How far below the top of a line of its text in layout the top of
    /// PowerPoint's is, for both to have one baseline, in EMU of layout's
    /// page.
    pub(super) fn lower(&self) -> i64 {
        emu(Abs::pt(self.marker.0)) + self.start()
    }

    /// The same without the room of a larger marker, which is no part of
    /// its text.
    fn start(&self) -> i64 {
        match self.of_lines(1) {
            Some((drop, _)) => emu(Abs::pt(self.first.ascent + self.raised - drop)),
            None => {
                let drop = self.first.single(self.scale).1 + self.grown;
                emu(Abs::pt(self.first.ascent - drop))
            }
        }
    }

    /// Where its lines are given a percentage of PowerPoint's single spacing,
    /// how far below the top of its first the baseline is, and how tall
    /// `count` of them are together.
    pub(super) fn of_lines(&self, count: usize) -> Option<(f64, f64)> {
        let first = self.heights.first().filter(|_| self.percent != SINGLE)?;
        let rest = self.rest.spaced(self.scale, self.percent);
        let more = (count.saturating_sub(self.heights.len()) + self.more) as f64 * rest;
        let lines = self.heights.iter().take(count.max(1)).sum::<f64>();
        let below = self
            .first
            .below(self.scale, self.percent, *first, self.hangs);
        Some((first - below, lines + more))
    }

    /// How far above its text's ascent PowerPoint's first line starts, in EMU
    /// of layout's page: room that shows nothing and may overlap what stands
    /// above the text.
    pub(super) fn blank(&self) -> i64 {
        (-self.start()).max(0)
    }

    /// How far below the foot of its last line's text in layout the foot of
    /// PowerPoint's is, where both have one baseline, in EMU of layout's
    /// page.
    pub(super) fn deeper(&self) -> i64 {
        self.foot() - emu(Abs::pt(self.marker.1))
    }

    /// The same without the room of a larger marker, which moves the foot
    /// down in layout whichever line it is on.
    fn foot(&self) -> i64 {
        if self.more > 0
            && let Some((drop, lines)) = self.of_lines(self.heights.len())
        {
            let laid = self.baselines.last().copied().unwrap_or(0.0) + self.rest.descent;
            return emu(Abs::pt(lines - drop - laid - self.lowered));
        }
        if let Some(last) = self.heights.last().filter(|_| self.percent != SINGLE) {
            let text = match self.baselines.len() {
                0 | 1 => self.first,
                _ => self.rest,
            };
            let below = text.below(self.scale, self.percent, *last, self.lowered);
            return emu(Abs::pt(below - text.descent - self.lowered));
        }
        let last = match self.baselines.len() {
            0 | 1 => self.first,
            _ => self.rest,
        };
        let (single, drop) = last.single(self.scale);
        emu(Abs::pt(single - drop - last.descent))
    }

    /// How much less of its height its last line takes at the end of a text,
    /// in EMU of layout's page: spaced wider than single lines, it keeps below
    /// its baseline only what a single line has there (measured,
    /// `tests/office/README.md`).
    pub(super) fn cut(&self) -> i64 {
        let Some(last) = self.heights.last().filter(|_| self.percent > SINGLE) else {
            return 0;
        };
        let text = match self.baselines.len() {
            0 | 1 => self.first,
            _ => self.rest,
        };
        let (single, drop) = text.single(self.scale);
        let below = text.below(self.scale, self.percent, *last, self.lowered);
        emu(Abs::pt((below - (single - drop) - self.lowered).max(0.0)))
    }

    /// From one line's baseline to the next's, in points, where the last
    /// of `lines` is `reach` below the first: alike, as PowerPoint sets
    /// them, where a tall object in one spaces them unevenly in layout.
    pub(super) fn pitch(&self, reach: f64, lines: usize) -> f64 {
        match lines {
            0 | 1 => self.pitch,
            _ => reach / (lines - 1) as f64,
        }
    }

    /// A pitch as a slide's exact line spacing, in hundredths of a point.
    pub(super) fn spacing(&self, pitch: f64) -> u32 {
        (pitch * self.scale * 100.0).round() as u32
    }

    /// How far below its top PowerPoint sets the baseline of a line of this
    /// exact spacing, as a share of the spacing. It takes 1.2 times the
    /// font size for its own single spacing, which shares the line as the
    /// font does.
    pub(super) fn drop(&self, pitch: f64) -> f64 {
        match self.spacing(pitch) == (self.size * 120.0).round() as u32 {
            true => self.ascent,
            false => EXACT_DROP,
        }
    }
}
