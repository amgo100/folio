//! The paragraph builder (SPEC §7.2): a shaped paragraph broken into lines
//! of given widths, each line placed and set.

use std::ops::Range;

use ecow::EcoVec;
use folio_component::{Abs, Ratio, Scalar};
use folio_text::{BreakKind, ItemKind, Paragraph, Segment, SegmentKind, Shaped};

use super::cut::{self, Clusters};
use super::linebreak::{self, Breakable, Candidate, Deadline, Measure, Params, Short, Totals};

/// What the paragraph builder reads of a paragraph's style.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub struct ParagraphStyle {
    /// The space between one line's descent and the next line's ascent.
    pub leading: Abs,
    /// What every line reaches above and below its baseline where
    /// `line-height` sets the lines' distance; without it, a line reaches
    /// as far as the fonts and objects on it do.
    pub strut: Option<LineStrut>,
    /// The indent of the first line, at its start.
    pub indent: Abs,
    /// Where lines that are not stretched to their full width sit.
    pub align: Align,
    /// Whether lines are stretched and shrunk to their full width.
    pub justify: bool,
    /// Whether punctuation and hyphens at the ends of lines hang into the
    /// margin.
    pub protrusion: bool,
    /// The paragraph's font size, which the stretch of ragged lines is
    /// measured in.
    pub font_size: Abs,
    /// Where text that hangs past the end of its line starts (a trailer
    /// with `trailer-position: margin`, SPEC §5.1): from this byte to the
    /// paragraph's end, the text takes no width and does not break.
    /// Right-to-left text hangs nothing, for now.
    pub hung_from: Option<usize>,
    /// The markers that hang before its first line (SPEC §4.5), whose
    /// gutter replaces the first line's indent.
    pub hang: Option<Hang>,
    /// Whether it is set a line longer than its best breaks set it, where
    /// its spaces stretch far enough for that ([`linebreak::break_looser`]):
    /// asked for by the layout of a container's region, never by a style
    /// (SPEC §13.2, D-1344-2).
    pub looser: bool,
    /// Where in its text its lines start, for the rest of a footnote's
    /// paragraph broken again on a page of another width: at the break that
    /// ended the page before (SPEC §7.8, D-1967-1). Asked for by the page
    /// builder, never by a style.
    pub from: Option<usize>,
}

/// What a line of a paragraph with a `line-height` reaches from its
/// baseline, whatever fonts its text falls back to (SPEC §7.2, D-2052-1):
/// with the paragraph's `leading`, its lines are `line-height` apart.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub struct LineStrut {
    /// How far above: the ascent of the paragraph's font, less its share of
    /// what lines closer than the font's height lack.
    pub ascent: Abs,
    /// How far below, as a positive length.
    pub descent: Abs,
    /// The ascent and descent of the font itself, which an object on the
    /// line may reach without making it taller.
    pub font: (Abs, Abs),
}

/// The least space between an object that makes its line taller and the
/// line beside it, in ems, where the lines have a `line-height`.
const OBJECT_CLEARANCE: f64 = 0.1;

impl LineStrut {
    /// The strut and the leading that set lines of a font reaching `font`
    /// above and below the baseline `height` apart. A greater height than
    /// the font's is leading, half of it on each side; a smaller one takes
    /// from the ascent and the descent in proportion, which leaves the
    /// letters inside down to about a line height of the font size.
    pub(super) fn of(height: Abs, font: (Abs, Abs)) -> (Self, Abs) {
        let own = font.0 + font.1;
        let share = if own > height {
            height.to_pt() / own.to_pt()
        } else {
            1.0
        };
        let strut = Self {
            ascent: font.0 * share,
            descent: font.1 * share,
            font,
        };
        (strut, (height - own).max(Abs::zero()))
    }

    /// How far text at `size` makes a line reach above and below its
    /// baseline: larger text takes a line as much taller, with what its lines
    /// have of leading beyond the paragraph's.
    pub fn text(&self, style: &ParagraphStyle, size: Abs) -> (Abs, Abs) {
        if size <= style.font_size {
            return (self.ascent, self.descent);
        }
        let scale = size.to_pt() / style.font_size.to_pt();
        let more = style.leading * ((scale - 1.0) / 2.0);
        (self.ascent * scale + more, self.descent * scale + more)
    }

    /// How far the text of a segment makes its line reach above and below
    /// its baseline, as far as the line's own at least.
    pub fn segment(&self, style: &ParagraphStyle, m: &SegmentMetrics) -> (Abs, Abs) {
        let (above, below) = if m.size > style.font_size {
            let (above, below) = self.text(style, m.size);
            (above + m.shift, below - m.shift)
        } else if m.shift != Abs::zero() {
            // Raised and lowered text counts by its capitals, so that
            // a note's marker does not move the lines apart.
            (m.cap_height + m.shift, -m.shift)
        } else {
            (self.ascent, self.descent)
        };
        (self.ascent.max(above), self.descent.max(below))
    }

    /// The same for an object that reaches `up` above and `down` below the
    /// baseline.
    pub fn object(&self, style: &ParagraphStyle, (up, down): (Abs, Abs)) -> (Abs, Abs) {
        let gap = (style.font_size * OBJECT_CLEARANCE - style.leading / 2.0).max(Abs::zero());
        let (mut ascent, mut descent) = (self.ascent, self.descent);
        if up > self.font.0 {
            ascent = ascent.max(up + gap);
        }
        if down > self.font.1 {
            descent = descent.max(down + gap);
        }
        (ascent, descent)
    }

    /// How far a line reaches above and below its baseline, whose text is
    /// that of `segments` in `range` and which holds objects reaching as
    /// far as `objects` say.
    fn extent(
        &self,
        style: &ParagraphStyle,
        segments: &[Segment],
        metrics: &[SegmentMetrics],
        range: Range<usize>,
        objects: impl Iterator<Item = (Abs, Abs)>,
    ) -> (Abs, Abs) {
        let (mut ascent, mut descent) = (self.ascent, self.descent);
        for (segment, m) in segments.iter().zip(metrics) {
            let overlaps = segment.range.start < range.end && range.start < segment.range.end;
            if !overlaps || matches!(segment.kind, SegmentKind::Object) {
                continue;
            }
            let (above, below) = self.segment(style, m);
            (ascent, descent) = (ascent.max(above), descent.max(below));
        }
        for object in objects {
            let (up, down) = self.object(style, object);
            (ascent, descent) = (ascent.max(up), descent.max(down));
        }
        (ascent, descent)
    }
}

/// Markers that hang in a gutter before a paragraph's first line (SPEC
/// §4.5, `marker-position: hanging`): the first line starts the gutter's
/// width before the paragraph's other lines, its text after the markers
/// starts where theirs does, or after the markers and the space that ends
/// them where they are wider than the gutter (D-1332-3).
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub struct Hang {
    /// Where the markers end in the paragraph's text, with the no-break
    /// space after them.
    pub end: usize,
    /// How wide the gutter is.
    pub gutter: Abs,
}

/// Where a line sits in its width.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum Align {
    /// At the start: the left in left-to-right text.
    Start,
    /// In the middle.
    Center,
    /// At the end.
    End,
}

/// What the paragraph builder reads of the style and face of a segment of
/// a paragraph.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub struct SegmentMetrics {
    /// The font size.
    pub size: Abs,
    /// The space added after every character.
    pub tracking: Abs,
    /// How far the face reaches above the baseline at this size.
    pub ascent: Abs,
    /// How far it reaches below the baseline, as a positive length.
    pub descent: Abs,
    /// How far its text is raised above the baseline (`baseline-shift`),
    /// or lowered where it is negative. `ascent` and `descent` include it.
    pub shift: Abs,
    /// How tall its face's capitals are at this size, which `align-point:
    /// top` is measured by (SPEC §7.1).
    pub cap_height: Abs,
    /// How tall its face's "x" is, which `align-point: center` is measured
    /// by.
    pub x_height: Abs,
    /// How wide the segment is set where it is a horizontal space (SPEC
    /// §4.2): one space character, without tracking, that no line
    /// stretches or shrinks.
    pub gap: Option<Abs>,
}

/// The size of an inline object (SPEC §7.2): content that is not text,
/// such as inline maths or an image, which a line holds like a glyph.
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Hash)]
pub struct ObjectMetrics {
    /// How wide it is.
    pub width: Abs,
    /// How far it reaches above its baseline.
    pub ascent: Abs,
    /// How far it reaches below its baseline, as a positive length.
    pub descent: Abs,
    /// How far its baseline is raised above the line's (negative lowers
    /// it).
    pub shift: Abs,
    /// Where the object and the next are chunks of one inline formula
    /// (SPEC §8.2): what breaking the line between them costs, and the
    /// space at the end of this chunk that a line ending there drops.
    /// Without it, a line breaks around the object as its text allows.
    pub after: Option<ObjectBreak>,
    /// Whether it binds to the text it touches, as a word does: a line
    /// breaks before or after it only at a space, or after a dash before
    /// it. Inline maths binds; an object without a size does not.
    pub binds: bool,
    /// Where a picture's own points are, where it has some or an
    /// `align-point`: what `shift` was set by ([`ObjectMetrics::placed`]),
    /// where its line has no text (`ObjectMetrics::beside`).
    pub place: Option<PicturePlace>,
}

/// A place in a picture along one of its sides: a share of the side and a
/// length, together.
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Hash)]
pub struct PicturePoint {
    /// The share of the side.
    pub share: Scalar,
    /// The length added to it.
    pub by: Abs,
}

impl PicturePoint {
    /// Where it is on a side as long as `side`.
    fn on(self, side: Abs) -> Abs {
        side * self.share.get() + self.by
    }
}

/// Where a picture's own points are in its box, whatever its size (SPEC
/// §7.1): what places it in its line.
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Hash)]
pub struct PicturePlace {
    /// Its centre, from its left edge, where it has one of its own.
    pub center: Option<PicturePoint>,
    /// Its own baseline, above its foot.
    pub baseline: PicturePoint,
    /// What its `align-point` makes level in a line of text, if not its own
    /// baseline with the line's: a point of it, above its foot, and the
    /// height of the line's text it is level with.
    pub beside_text: Option<(PicturePoint, TextLevel)>,
}

/// A height of a line's text that a point of a picture is level with (SPEC
/// §7.1).
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum TextLevel {
    /// The top of its capitals.
    Capitals,
    /// Half the height of its "x".
    Middle,
    /// Its baseline.
    Baseline,
}

/// A place where a line may break between two chunks of an inline formula.
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Hash)]
pub struct ObjectBreak {
    /// The cost of the break: TeX's `\relpenalty` after a relation,
    /// `\binoppenalty` after a binary operator.
    pub penalty: i32,
    /// The space at the end of the chunk before it.
    pub space: Abs,
}

impl ObjectMetrics {
    /// The metrics of a picture whose foot is on its baseline, raised or
    /// lowered so that the baseline `place` gives it is on its line's.
    pub fn placed(self, place: Option<PicturePlace>) -> Self {
        Self {
            shift: place.map_or(self.shift, |p| -p.baseline.on(self.ascent)),
            place,
            ..self
        }
    }

    /// The metrics in a line whose text has capitals and an "x" as tall as
    /// `heights`, or that has no text.
    pub(super) fn beside(self, heights: Option<(Abs, Abs)>) -> Self {
        let place = self.place.and_then(|p| p.beside_text);
        let (Some((point, level)), Some((cap_height, x_height))) = (place, heights) else {
            return self;
        };
        let level = match level {
            TextLevel::Capitals => cap_height,
            TextLevel::Middle => x_height / 2.0,
            TextLevel::Baseline => Abs::zero(),
        };
        Self {
            shift: level - point.on(self.ascent),
            ..self
        }
    }

    /// Whether the text of its line moves it.
    fn follows_text(&self) -> bool {
        self.place.is_some_and(|p| p.beside_text.is_some())
    }

    /// Its own centre from its left edge, where it has one.
    pub(super) fn center(&self) -> Option<Abs> {
        Some(self.place?.center?.on(self.width))
    }

    /// How far it reaches above and below the line's baseline.
    fn extent(&self) -> (Abs, Abs) {
        (self.ascent + self.shift, self.descent - self.shift)
    }
}

/// A paragraph to break: shaped, with the metrics of its segments and the
/// sizes of its inline objects. `segments` has one entry per segment of
/// the shaped paragraph.
#[derive(Debug, Clone)]
pub struct ParagraphInput<'a> {
    /// The shaped paragraph.
    pub shaped: &'a Shaped,
    /// Its style.
    pub style: ParagraphStyle,
    /// The metrics of each of its segments ([`Paragraph::segments`]).
    pub segments: EcoVec<SegmentMetrics>,
    /// The size of each inline object, in the order of the text
    /// ([`object_offsets`]). Objects past the end of the list have no
    /// size: they are as wide as nothing and add nothing to their line's
    /// height, as objects whose content is not laid out yet.
    pub objects: EcoVec<ObjectMetrics>,
    /// The boxes of its inline elements (SPEC §7.2), whose padding and
    /// borders at their start and end take up width in their lines.
    pub boxes: EcoVec<BoxMetrics>,
}

/// What the paragraph builder reads of an inline element's box (SPEC
/// §7.2): where it is in the text, and how wide its padding and border are
/// at its start and its end.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct BoxMetrics {
    /// The bytes of the text it holds, which start and end with what is
    /// not a space.
    pub range: Range<usize>,
    /// The width of its padding and border at its start: the left in text
    /// that runs left to right.
    pub start: Abs,
    /// The width at its end.
    pub end: Abs,
    /// Whether a line break inside it closes each part with these widths
    /// (`box-decoration-break: clone`), so that the line before the break
    /// ends with its end's and the line after starts with its start's.
    pub clone: bool,
}

/// The width and offset of a line, given per line index (SPEC §7.7): the
/// last slot of a list repeats for the lines past it.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub struct LineSlot {
    /// Where the line's space starts, from the left of the region.
    pub offset: Abs,
    /// How wide it is.
    pub width: Abs,
}

/// A paragraph broken into lines.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct ParagraphLayout {
    /// The lines, in order.
    pub lines: EcoVec<Line>,
    /// The height from the top of the first line to the bottom of the
    /// last.
    pub height: Abs,
    /// Whether the breaks are total fit's. `false` for a paragraph that
    /// was broken greedily because total fit took too long.
    pub optimal: bool,
}

/// A line of a paragraph.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Line {
    /// The bytes of the paragraph's text on the line, from the break before
    /// it to the break after it.
    pub range: Range<usize>,
    /// Where the line's content ends: before the spaces and the forced
    /// break at its end, which are not drawn.
    pub content_end: usize,
    /// Whether a hyphen is drawn at the line's end: it ends at a
    /// hyphenation point or soft hyphen.
    pub hyphen: bool,
    /// Whether a hyphen is drawn at the line's start: the previous line
    /// ends at an explicit hyphen that the language repeats (Polish).
    pub repeated_hyphen: bool,
    /// Where drawing starts, from the start of the line's slot: the left
    /// edge of the first character drawn, which hangs to the left of the
    /// slot where it protrudes.
    pub x: Abs,
    /// The width of the line as set: its content with the indent, hyphens
    /// and adjusted spaces.
    pub width: Abs,
    /// How far each interword space is stretched (positive, as a fraction
    /// of half its width) or shrunk (negative, as a fraction of a third of
    /// its width). See [`Line::space`].
    pub glue: Ratio,
    /// The baseline, from the top of the paragraph.
    pub baseline: Abs,
    /// How far the line reaches above its baseline.
    pub ascent: Abs,
    /// How far it reaches below its baseline.
    pub descent: Abs,
    /// How far the line is wider than its slot, or zero.
    pub overflow: Abs,
    /// Whether its spaces are stretched so far that the line looks loose
    /// (TeX's `\hbadness`): only in justified paragraphs.
    pub underfull: bool,
    /// How far from the middle of the slot the centre of a picture alone on
    /// the line is, where the slot has no room to move it there (SPEC
    /// §7.1), or zero.
    pub off_center: Abs,
    /// How tall the capitals and the "x" of its text are, where a picture
    /// on it stands by them (`ObjectMetrics::beside`).
    pub heights: Option<(Abs, Abs)>,
}

impl Line {
    /// The width of an interword space of a natural width on this line.
    pub fn space(&self, natural: Abs) -> Abs {
        let glue = self.glue.get();
        let adjust = if glue >= 0.0 {
            natural * (glue * STRETCH)
        } else {
            natural * (glue * SHRINK)
        };
        natural + adjust
    }
}

/// How far an interword space stretches, as a fraction of its width.
const STRETCH: f64 = 1.0 / 2.0;
/// How far it shrinks.
const SHRINK: f64 = 1.0 / 3.0;
/// How far the stretch of a ragged line reaches, in ems.
const RAGGED_STRETCH: f64 = 2.0;
/// How much wider than its slot a line may be before it counts as overfull
/// (TeX's `\hfuzz`).
const OVERFULL_FUZZ: f64 = 0.1;
/// The badness above which a justified line counts as underfull (TeX's
/// `\hbadness`).
const UNDERFULL_BADNESS: f64 = 1000.0;
/// The cost of breaking at a hyphenation point (`\hyphenpenalty`) or
/// after an explicit hyphen or dash (`\exhyphenpenalty`).
const HYPHEN_PENALTY: f64 = 50.0;

/// Breaks a paragraph into lines of the slots' widths and places them.
/// Total fit runs until `deadline`; past it, the paragraph is broken
/// greedily ([`ParagraphLayout::optimal`]). Line positions are relative to
/// the slots: add a line's slot offset to its `x`.
///
/// # Panics
///
/// When `slots` is empty, or the input has fewer segment metrics than the
/// paragraph has segments.
pub fn layout_paragraph(
    input: &ParagraphInput<'_>,
    slots: &[LineSlot],
    deadline: Option<Deadline<'_>>,
) -> ParagraphLayout {
    assert!(!slots.is_empty(), "a paragraph needs a line slot");
    assert!(
        input.segments.len() >= input.shaped.paragraph.segments.len(),
        "every segment of a paragraph needs its metrics"
    );
    let mut prepared = Prepared::new(input);
    if let Some(from) = input.style.from {
        prepared.start_at(from);
    }
    let params = Params {
        justify: input.style.justify,
        indent: input.style.indent.to_pt(),
        ragged_stretch: input.style.font_size.to_pt() * RAGGED_STRETCH,
        protrusion: input.style.protrusion,
    };
    let widths: Vec<f64> = slots.iter().map(|s| s.width.to_pt()).collect();
    if input.style.looser
        && let Some(ends) = linebreak::break_looser(&prepared.breakable, &widths, &params, deadline)
    {
        return prepared.set(input, &ends, &widths, &params, true);
    }
    let broken = linebreak::break_lines(&prepared.breakable, &widths, &params, deadline);
    prepared.set(input, &broken.ends, &widths, &params, broken.optimal)
}

/// A paragraph's widths without a width to break at (SPEC §7.4): what a
/// table's track sizing reads of the paragraphs in its cells.
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Hash)]
pub struct Measures {
    /// Its min-content width: the widest piece that no line break divides,
    /// the first with the indent. A break at a hyphenation point divides
    /// nothing here, unless it is a soft hyphen.
    pub min: Abs,
    /// Its max-content width: its widest line, broken only where it must
    /// be.
    pub max: Abs,
}

impl Measures {
    /// Makes both at least those of `other`.
    pub(super) fn grow(&mut self, other: Self) {
        self.min = self.min.max(other.min);
        self.max = self.max.max(other.max);
    }

    /// Both wider by `extra`.
    pub(super) fn with(self, extra: Abs) -> Self {
        Self {
            min: self.min + extra,
            max: self.max + extra,
        }
    }
}

/// A paragraph's min-content and max-content widths (SPEC §7.4). They do
/// not depend on a width, so the line-break cache memoises them with the
/// paragraph's content and style values.
pub fn measure_paragraph(input: &ParagraphInput<'_>) -> Measures {
    let prepared = Prepared::new(input);
    let breakable = &prepared.breakable;
    let params = Params {
        justify: false,
        indent: input.style.indent.to_pt(),
        ragged_stretch: 0.0,
        protrusion: false,
    };
    let text = input.shaped.text();
    let widths = [0.0];
    let (mut min, mut max) = (0.0f64, 0.0f64);
    let (mut piece, mut pieces) = (&breakable.start, 0);
    let (mut line, mut lines) = (&breakable.start, 0);
    for candidate in &breakable.candidates {
        let divides = match candidate.kind {
            BreakKind::Hyphenate => {
                let end = input.shaped.paragraph.before_anchors(candidate.offset);
                text[..end].ends_with('\u{ad}')
            }
            _ => true,
        };
        if divides {
            let m = breakable.measure(piece, candidate, pieces, &widths, &params);
            min = min.max(m.natural);
            piece = candidate;
            pieces += 1;
        }
        if candidate.kind == BreakKind::Mandatory {
            let m = breakable.measure(line, candidate, lines, &widths, &params);
            max = max.max(m.natural);
            line = candidate;
            lines += 1;
        }
    }
    let width = |w: f64| Abs::pt(if w.is_finite() { w.max(0.0) } else { 0.0 });
    Measures {
        min: width(min),
        max: width(max.max(min)),
    }
}

/// A piece of a paragraph that no line break divides, but where words are
/// hyphenated ([`pieces`]).
#[derive(Debug, Copy, Clone, PartialEq)]
pub struct Piece {
    /// How wide it is, in points.
    pub width: f64,
    /// How wide the space after it is, which a line that ends there drops.
    pub gap: f64,
    /// Whether the line must end after it.
    pub ends: bool,
}

/// The pieces of a paragraph in order, for an estimate of how another
/// program, which does not hyphenate, breaks it into lines. Hanging markers
/// are part of the first, as wide as their gutter.
pub fn pieces(input: &ParagraphInput<'_>) -> Vec<Piece> {
    let breakable = Prepared::new(input).breakable;
    let mut from = breakable.start.start.width;
    let breaks = breakable.candidates.iter();
    breaks
        .filter(|c| c.kind != BreakKind::Hyphenate)
        .map(|c| {
            let width = c.end.width - from;
            from = c.start.width;
            Piece {
                width,
                gap: c.start.width - c.end.width,
                ends: c.kind == BreakKind::Mandatory,
            }
        })
        .collect()
}

/// A paragraph prepared for breaking: its breakable form, and what setting
/// its lines needs.
struct Prepared {
    breakable: Breakable,
    /// The paragraph's direction: whether it runs right to left.
    rtl: bool,
}

impl Prepared {
    fn new(input: &ParagraphInput<'_>) -> Self {
        let shaped = input.shaped;
        let text = shaped.text();
        let segments = &shaped.paragraph.segments;
        let len = text.len();

        // The advance of every cluster, at the byte it starts at, and which
        // bytes those are.
        let mut advance = vec![0.0; len + 1];
        let mut starts = vec![false; len + 1];
        let offsets = object_offsets(shaped);
        for item in &shaped.items {
            let metrics = &input.segments[item.segment];
            match &item.kind {
                ItemKind::Glyphs {
                    glyphs,
                    units_per_em,
                } => {
                    let scale = metrics.size.to_pt() / f64::from(*units_per_em);
                    for glyph in glyphs {
                        advance[glyph.cluster as usize] += f64::from(glyph.x_advance) * scale;
                        starts[glyph.cluster as usize] = true;
                    }
                }
                ItemKind::Object => {
                    for (i, _) in text[item.range.clone()].char_indices() {
                        let at = item.range.start + i;
                        if let Some(m) = object_at(&offsets, &input.objects, at) {
                            advance[at] += m.width.to_pt();
                        }
                    }
                }
                ItemKind::Missing => {}
            }
        }
        // Tracking after every character but a forced break and an anchor
        // that draws nothing.
        for (segment, metrics) in segments.iter().zip(&input.segments) {
            let tracking = metrics.tracking.to_pt();
            if tracking == 0.0 || segment.is_hidden() {
                continue;
            }
            for (i, c) in text[segment.range.clone()].char_indices() {
                if c != '\u{2028}' {
                    advance[segment.range.start + i] += tracking;
                }
            }
        }
        // A horizontal space is as wide as it says, tracking or not.
        let mut gaps = vec![];
        for (s, metrics) in segments.iter().zip(&input.segments) {
            if let Some(gap) = metrics.gap
                && !s.range.is_empty()
            {
                advance[s.range.clone()].fill(0.0);
                advance[s.range.start] = gap.to_pt();
                gaps.push(s.range.start);
            }
        }
        // An inline element's box takes the width of its padding and
        // border with its first character and its last (SPEC §7.2).
        for b in &input.boxes {
            if b.range.is_empty() || b.range.end > len {
                continue;
            }
            advance[b.range.start] += b.start.to_pt();
            let last = text[..b.range.end]
                .char_indices()
                .next_back()
                .map_or(b.range.start, |(i, _)| i);
            advance[last.max(b.range.start)] += b.end.to_pt();
        }
        // Hanging markers fill their gutter: the space that ends them
        // reaches to its end, and no further where they are wider
        // (SPEC §4.5, D-1332-3).
        let hang = input
            .style
            .hang
            .filter(|h| h.end > 0 && h.end <= len && text.is_char_boundary(h.end));
        if let Some(h) = hang {
            let width: f64 = advance[..h.end].iter().sum();
            let last = text[..h.end]
                .char_indices()
                .next_back()
                .map_or(0, |(i, _)| i);
            advance[last] += (h.gutter.to_pt() - width).max(0.0);
        }
        let fixed = hang.map_or(0, |h| h.end);

        // Hung text takes no width in its line.
        let hung_from = input
            .style
            .hung_from
            .filter(|_| shaped.level.is_multiple_of(2));
        if let Some(from) = hung_from {
            advance[from.min(len)..].fill(0.0);
        }

        // Running totals, with interword spaces as glue.
        let mut totals = vec![Totals::default(); len + 1];
        let mut running = Totals::default();
        let mut chars = text.char_indices().peekable();
        for (i, slot) in totals.iter_mut().enumerate() {
            *slot = running;
            running.width += advance[i];
            if let Some(&(at, c)) = chars.peek()
                && at == i
            {
                chars.next();
                // The space after hanging markers neither stretches nor
                // shrinks.
                // Nor does a horizontal space.
                if is_interword(c) && i >= fixed && gaps.binary_search(&i).is_err() {
                    running.stretch += advance[i] * STRETCH;
                    running.shrink += advance[i] * SHRINK;
                }
            }
        }

        let char_width = |at: usize| -> f64 {
            let next = text[at..].chars().next().map_or(at, |c| at + c.len_utf8());
            totals[next].width - totals[at].width
        };
        let mut hyphens: Vec<Option<f64>> = vec![None; segments.len()];
        let mut hyphen_width = |offset: usize| -> f64 {
            // The hyphen is set in the segment of the character before it.
            let i = segments
                .partition_point(|s| s.range.end < offset)
                .min(segments.len() - 1);
            *hyphens[i].get_or_insert_with(|| {
                hyphen_advance(&segments[i], &input.segments[i]).unwrap_or(0.0)
            })
        };

        let first = text.chars().next();
        let start =
            Candidate::paragraph_start(first.map_or(0.0, |c| protrusion(c).0 * char_width(0)));
        let mut candidates = Vec::with_capacity(shaped.breaks.len());
        let mut cuts = Cuts::new(input);
        for b in &shaped.breaks {
            let offset = b.offset;
            let content_end = content_end(&shaped.paragraph, offset);
            // What a break inside a ligature gives the lines beside it.
            let ends = (!starts[content_end])
                .then(|| cuts.ending(content_end))
                .flatten();
            let begins = (!starts[offset]).then(|| cuts.starting(offset)).flatten();
            // Where the text before the break ends, before its anchors.
            let text_end = shaped.paragraph.before_anchors(offset);
            let before = text[..content_end].chars().next_back();
            let after_dash = before.is_some_and(is_dash);
            let (penalty, flagged) = match b.kind {
                BreakKind::Mandatory => (0.0, false),
                BreakKind::Hyphenate | BreakKind::RepeatHyphen => (HYPHEN_PENALTY, true),
                BreakKind::Normal if after_dash => (HYPHEN_PENALTY, true),
                BreakKind::Normal => (0.0, false),
            };
            let end_extra = if b.kind == BreakKind::Hyphenate {
                hyphen_width(text_end)
            } else {
                0.0
            };
            let start_extra = if b.kind == BreakKind::RepeatHyphen {
                // The explicit hyphen before the break, of any length.
                let hyphen = text[..text_end]
                    .chars()
                    .next_back()
                    .map_or(0, char::len_utf8);
                let at = text_end - hyphen;
                ends.map_or_else(|| char_width(at), |e| e.outer)
            } else {
                0.0
            };
            let protrude_end = if end_extra > 0.0 {
                protrusion('-').1 * end_extra
            } else {
                before.map_or(0.0, |c| {
                    let at = content_end - c.len_utf8();
                    protrusion(c).1 * ends.map_or_else(|| char_width(at), |e| e.outer)
                })
            };
            let protrude_start = if start_extra > 0.0 {
                protrusion('-').0 * start_extra
            } else {
                text[offset..].chars().next().map_or(0.0, |c| {
                    protrusion(c).0 * begins.map_or_else(|| char_width(offset), |b| b.outer)
                })
            };
            candidates.push(Candidate {
                offset,
                kind: b.kind,
                penalty,
                flagged,
                content_end,
                end: totals[content_end],
                start: totals[offset],
                end_extra: end_extra + ends.map_or(0.0, |e| e.extra),
                start_extra: start_extra + begins.map_or(0.0, |b| b.extra),
                protrude_end,
                protrude_start,
            });
        }

        // A ligature around too many breaks is not divided.
        if !cuts.whole.is_empty() {
            candidates.retain(|c: &Candidate| {
                let i = cuts.whole.partition_point(|w| w.end <= c.offset);
                c.kind == BreakKind::Mandatory
                    || cuts.whole.get(i).is_none_or(|w| c.offset <= w.start)
            });
        }

        // Hung text stays on the line it hangs from.
        if let Some(from) = hung_from {
            candidates.retain(|c| {
                c.offset < from
                    || c.offset >= len
                    || c.offset == from && c.kind == BreakKind::Mandatory
            });
        }

        // No line breaks before a horizontal space that is a no-break space,
        // even after a dash, where a no-break space alone allows it.
        if !gaps.is_empty() {
            candidates.retain(|c| {
                c.kind == BreakKind::Mandatory
                    || gaps.binary_search(&c.offset).is_err()
                    || !text[c.offset..].starts_with('\u{a0}')
                    || text[..shaped.paragraph.before_anchors(c.offset)].ends_with(' ')
            });
        }

        // An object that binds to the text it touches keeps it on its line.
        let len_obj = folio_text::OBJECT.len_utf8();
        candidates.retain(|c| {
            let o = c.offset;
            if c.kind != BreakKind::Normal || o >= len {
                return true;
            }
            // What stands before the break, past its anchors.
            let end = shaped.paragraph.before_anchors(o);
            let after_object = offsets
                .binary_search(&(end - len_obj.min(end)))
                .ok()
                .and_then(|i| input.objects.get(i))
                .is_some_and(|m| m.binds);
            let before_object = offsets
                .binary_search(&o)
                .ok()
                .and_then(|i| input.objects.get(i))
                .is_some_and(|m| m.binds);
            let prev = text[..end].chars().next_back();
            let next = text[o..].chars().next();
            let spaced_after = next.is_some_and(char::is_whitespace);
            let spaced_before = prev.is_some_and(|c| c.is_whitespace() || is_dash(c));
            !(after_object && !spaced_after || before_object && !spaced_before)
        });

        // Between the chunks of an inline formula a line breaks where math
        // layout allows, at its cost, and drops the space the chunk before
        // ends with (SPEC §8.2).
        for (i, &at) in offsets.iter().enumerate() {
            let Some(after) = input.objects.get(i).and_then(|m| m.after) else {
                continue;
            };
            let offset = at + folio_text::OBJECT.len_utf8();
            if offset >= len {
                continue;
            }
            let space = after.space.to_pt();
            let mut end = totals[offset];
            end.width -= space;
            let candidate = Candidate {
                offset,
                kind: BreakKind::Normal,
                penalty: f64::from(after.penalty),
                flagged: false,
                content_end: offset,
                end,
                start: totals[offset],
                end_extra: 0.0,
                start_extra: 0.0,
                protrude_end: 0.0,
                protrude_start: 0.0,
            };
            match candidates.binary_search_by_key(&offset, |c| c.offset) {
                Ok(i) => candidates[i] = candidate,
                Err(i) => candidates.insert(i, candidate),
            }
        }

        // A line break inside a box that closes each of its parts ends the
        // line before with the box's end and starts the line after with its
        // start (`box-decoration-break: clone`).
        for b in input.boxes.iter().filter(|b| b.clone) {
            let from = candidates.partition_point(|c| c.offset <= b.range.start);
            for c in candidates[from..]
                .iter_mut()
                .take_while(|c| c.offset < b.range.end)
            {
                c.end_extra += b.end.to_pt();
                c.start_extra += b.start.to_pt();
            }
        }

        let short = cuts.short(&candidates);
        Self {
            breakable: Breakable {
                start,
                candidates,
                short,
            },
            rtl: shaped.level % 2 == 1,
        }
    }

    /// Leaves out the text before byte `from`, a break of its lines: they
    /// start there as the line after that break does, with a hyphen it
    /// repeats.
    fn start_at(&mut self, from: usize) {
        let candidates = &mut self.breakable.candidates;
        let past = candidates.partition_point(|c| c.offset <= from);
        if let Some(start) = candidates.drain(..past).next_back() {
            self.breakable.start = start;
        }
    }

    /// Sets the lines that end at the candidates `ends`.
    fn set(
        &self,
        input: &ParagraphInput<'_>,
        ends: &[usize],
        widths: &[f64],
        params: &Params,
        optimal: bool,
    ) -> ParagraphLayout {
        let segments = &input.shaped.paragraph.segments;
        let offsets = object_offsets(input.shaped);
        let mut lines = EcoVec::with_capacity(ends.len());
        let mut start = &self.breakable.start;
        let mut y = Abs::zero();
        let mut prev_descent: Option<Abs> = None;
        for (index, &e) in ends.iter().enumerate() {
            let end = &self.breakable.candidates[e];
            let measure = self.breakable.measure(start, end, index, widths, params);
            let range = start.offset..end.offset;
            let content_end = end.content_end.max(start.offset);

            // Objects reach as far as they do from the line's baseline.
            let first = offsets.partition_point(|&at| at < start.offset);
            let past = offsets.partition_point(|&at| at < content_end);
            let on_line = first.min(input.objects.len())..past.min(input.objects.len());
            let objects = input.objects.get(on_line).unwrap_or_default();
            let heights = (objects.iter().any(ObjectMetrics::follows_text))
                .then(|| {
                    let text = &input.shaped.paragraph.text;
                    let range = start.offset..content_end;
                    let on = |raised| text_heights(text, segments, &input.segments, &range, raised);
                    // Raised or lowered text only where there is no other.
                    on(false).or_else(|| on(true))
                })
                .flatten();
            let reaches = objects.iter().map(|m| m.beside(heights).extent());
            let on_line = start.offset..content_end;
            let (ascent, descent) = match &input.style.strut {
                Some(strut) => {
                    strut.extent(&input.style, segments, &input.segments, on_line, reaches)
                }
                None => {
                    let text = extent(segments, &input.segments, on_line);
                    reaches.fold(text, |(ascent, descent), (up, down)| {
                        (ascent.max(up), descent.max(down))
                    })
                }
            };
            y = match prev_descent {
                Some(d) => y + d + input.style.leading + ascent,
                None => ascent,
            };
            prev_descent = Some(descent);

            let (fit, glue) = set_width(&measure, params.justify, end);
            let slot = Breakable::line_width(widths, index);
            let free = slot - fit;
            let (protrude_start, protrude_end) = if params.protrusion {
                (start.protrude_start, end.protrude_end)
            } else {
                (0.0, 0.0)
            };
            let filled = params.justify && end.kind != BreakKind::Mandatory;
            let align = if filled {
                Align::Start
            } else {
                input.style.align
            };
            // A picture alone on its line is centred by its own centre, as
            // far as the slot has room (SPEC §7.1, D-965-3). Text hung in
            // the margin takes no room beside it, nor do anchors.
            let paragraph = &input.shaped.paragraph;
            let shown = paragraph.after_anchors(start.offset);
            let shown_end = (input.style.hung_from)
                .filter(|_| !self.rtl)
                .map_or(content_end, |from| {
                    paragraph.before_anchors(content_end.min(from))
                });
            let own = (align == Align::Center && end.kind != BreakKind::Hyphenate)
                .then(|| offsets.binary_search(&shown).ok())
                .flatten()
                .filter(|_| shown_end == shown + folio_text::OBJECT.len_utf8())
                .and_then(|i| input.objects.get(i)?.center());
            // What stands before it on the line: the indent, and the start
            // of the boxes around it.
            let before = match (own, self.rtl) {
                (None, _) => 0.0,
                (Some(_), false) => {
                    let indent = if index == 0 { params.indent } else { 0.0 };
                    let boxes = (input.boxes.iter())
                        .filter(|b| b.range.start == shown)
                        .map(|b| b.start.to_pt());
                    indent + start.start_extra + boxes.sum::<f64>()
                }
                (Some(_), true) => {
                    let boxes = (input.boxes.iter())
                        .filter(|b| b.range.end == content_end)
                        .map(|b| b.end.to_pt());
                    end.end_extra + boxes.sum::<f64>()
                }
            };
            let mut off_center = 0.0;
            // The offset of the fitted line within its slot.
            let shift = match (align, self.rtl) {
                (Align::Start, false) | (Align::End, true) => 0.0,
                (Align::Center, _) => own.map_or(free / 2.0, |own| {
                    let wanted = slot / 2.0 - own.to_pt() - before;
                    let shift = wanted.clamp(free.min(0.0), free.max(0.0));
                    off_center = (shift - wanted).abs();
                    shift
                }),
                (Align::End, false) | (Align::Start, true) => free,
            };
            // Characters at the left edge hang out of it.
            let left_protrusion = if self.rtl {
                protrude_end
            } else {
                protrude_start
            };
            let overflow = measure.overflow();
            let ratio = measure.ratio();
            lines.push(Line {
                range,
                content_end,
                hyphen: end.kind == BreakKind::Hyphenate,
                repeated_hyphen: start.kind == BreakKind::RepeatHyphen,
                x: Abs::pt(shift - left_protrusion),
                width: Abs::pt(fit + protrude_start + protrude_end),
                glue: Ratio::new(glue),
                baseline: y,
                ascent,
                descent,
                overflow: Abs::pt(if overflow > OVERFULL_FUZZ {
                    overflow
                } else {
                    0.0
                }),
                underfull: filled && ratio > 0.0 && measure.badness() > UNDERFULL_BADNESS,
                heights,
                off_center: Abs::pt(if off_center > OVERFULL_FUZZ {
                    off_center
                } else {
                    0.0
                }),
            });
            start = end;
        }
        let height = y + prev_descent.unwrap_or_default();
        ParagraphLayout {
            lines,
            height,
            optimal,
        }
    }
}

/// The breaks of a paragraph that divide a ligature, whose lines are
/// measured as they are drawn: with the text beside the break shaped again
/// ([`super::cut`], D-2114-1).
struct Cuts<'a> {
    input: &'a ParagraphInput<'a>,
    /// The clusters of the item looked at last, by its index.
    item: Option<(usize, Option<Clusters<'a>>)>,
    /// The stretches that breaks divide, by their items, in order.
    stretches: Vec<(usize, Range<usize>)>,
    /// Those that no line may end in.
    whole: Vec<Range<usize>>,
}

/// What a line gains beside a break that divides a ligature.
#[derive(Debug, Copy, Clone)]
struct Cut {
    /// How much wider the glyphs there are than the paragraph's own whose
    /// clusters start on the line.
    extra: f64,
    /// How wide the line's outermost character there is, with its tracking.
    outer: f64,
}

impl<'a> Cuts<'a> {
    fn new(input: &'a ParagraphInput<'a>) -> Self {
        Self {
            input,
            item: None,
            stretches: Vec::new(),
            whole: Vec::new(),
        }
    }

    /// The clusters of item `index`.
    fn clusters(&mut self, index: usize) -> Option<&Clusters<'a>> {
        if self.item.as_ref().is_none_or(|(i, _)| *i != index) {
            let shaped = self.input.shaped;
            let clusters = shaped.items.get(index);
            self.item = Some((index, clusters.and_then(|i| Clusters::new(shaped, i))));
        }
        self.item.as_ref()?.1.as_ref()
    }

    /// The item that byte `at` divides a cluster of, with the stretch
    /// around it.
    fn divided(&mut self, at: usize) -> Option<(usize, Range<usize>)> {
        if self.whole.last().is_some_and(|w| w.contains(&at)) {
            return None;
        }
        let items = &self.input.shaped.items;
        let index = items.partition_point(|i| i.range.end <= at);
        let clusters = self.clusters(index)?;
        if !clusters.divides(at) {
            return None;
        }
        let found = (index, clusters.stretch(at));
        if !clusters.may_divide(&found.1) {
            self.whole.push(found.1);
            return None;
        }
        if self.stretches.last() != Some(&found) {
            self.stretches.push(found.clone());
        }
        Some(found)
    }

    /// The size of a font unit of item `index`, in points, and its tracking.
    fn units(&self, index: usize) -> (f64, f64) {
        let item = &self.input.shaped.items[index];
        let metrics = &self.input.segments[item.segment];
        let ItemKind::Glyphs { units_per_em, .. } = &item.kind else {
            return (0.0, 0.0);
        };
        let scale = metrics.size.to_pt() / f64::from(*units_per_em);
        (scale, metrics.tracking.to_pt())
    }

    /// What a line whose content ends at byte `at` gains, where that
    /// divides a cluster.
    fn ending(&mut self, at: usize) -> Option<Cut> {
        let (index, stretch) = self.divided(at)?;
        let (scale, tracking) = self.units(index);
        let clusters = self.clusters(index)?;
        let part = stretch.start..at;
        let glyphs = clusters.ending(part.clone());
        let own = clusters.advance(part);
        let last = glyphs.iter().map(|g| g.cluster).max();
        Some(Cut {
            extra: (cut::advance(&glyphs) - own) as f64 * scale,
            outer: cluster_advance(&glyphs, last) as f64 * scale + tracking,
        })
    }

    /// The same for a line that starts at byte `at`.
    fn starting(&mut self, at: usize) -> Option<Cut> {
        let (index, stretch) = self.divided(at)?;
        let (scale, tracking) = self.units(index);
        let clusters = self.clusters(index)?;
        let part = at..stretch.end;
        let glyphs = clusters.starting(part.clone());
        let own = clusters.advance(part);
        let first = glyphs.iter().map(|g| g.cluster).min();
        Some(Cut {
            extra: (cut::advance(&glyphs) - own) as f64 * scale,
            outer: cluster_advance(&glyphs, first) as f64 * scale + tracking,
        })
    }

    /// The lines that start and end at `candidates` in one stretch, one of
    /// them inside a cluster: shaped as a whole, they gain something else
    /// than their breaks say.
    fn short(&mut self, candidates: &[Candidate]) -> Vec<Short> {
        let mut out = Vec::new();
        for (index, stretch) in std::mem::take(&mut self.stretches) {
            let (scale, _) = self.units(index);
            let from = candidates.partition_point(|c| c.offset <= stretch.start);
            let to = candidates.partition_point(|c| c.offset < stretch.end);
            let Some(inside) = candidates.get(from..to).filter(|c| c.len() > 1) else {
                continue;
            };
            // What the breaks alone say of each candidate as an end and as
            // a start, in font units.
            let Some(clusters) = self.clusters(index) else {
                continue;
            };
            let said: Vec<(bool, i64, i64)> = inside
                .iter()
                .map(|c| {
                    let at = c.offset;
                    if !clusters.divides(at) {
                        return (false, 0, 0);
                    }
                    let gain = |glyphs: &[folio_text::Glyph], part| {
                        cut::advance(glyphs) - clusters.advance(part)
                    };
                    let (before, after) = (stretch.start..at, at..stretch.end);
                    (
                        true,
                        gain(&clusters.ending(before.clone()), before),
                        gain(&clusters.starting(after.clone()), after),
                    )
                })
                .collect();
            for (i, (start, a)) in inside.iter().zip(&said).enumerate() {
                for (end, b) in inside.iter().zip(&said).skip(i + 1) {
                    if !a.0 && !b.0 {
                        continue;
                    }
                    let line = start.offset..end.offset;
                    let whole = cut::advance(&clusters.alone(line.clone()));
                    let extra = whole - clusters.advance(line) - a.2 - b.1;
                    out.push(Short {
                        breaks: (start.offset, end.offset),
                        extra: extra as f64 * scale,
                    });
                }
            }
        }
        out
    }
}

/// The advance of the glyphs of one cluster, in font units.
fn cluster_advance(glyphs: &[folio_text::Glyph], cluster: Option<u32>) -> i64 {
    glyphs
        .iter()
        .filter(|g| Some(g.cluster) == cluster)
        .map(|g| i64::from(g.x_advance))
        .sum()
}

/// The width a line is set at, and the ratio its interword glue is
/// adjusted by: stretched to the full width in a justified paragraph,
/// except on a line that ends at a forced break or the paragraph's end;
/// shrunk where it is wider than its slot, but never past its shrink.
fn set_width(measure: &Measure, justify: bool, end: &Candidate) -> (f64, f64) {
    let ratio = measure.ratio();
    let glue = if !ratio.is_finite() {
        // Nothing can stretch, or an overfull line of nothing that shrinks.
        if ratio < 0.0 && measure.shrink > 0.0 {
            -1.0
        } else {
            0.0
        }
    } else if ratio < 0.0 {
        ratio.max(-1.0)
    } else if justify && end.kind != BreakKind::Mandatory {
        ratio
    } else {
        0.0
    };
    let fit = if glue >= 0.0 {
        let stretch = if measure.stretch.is_finite() {
            measure.stretch
        } else {
            0.0
        };
        measure.natural + glue * stretch
    } else {
        measure.natural + glue * measure.shrink
    };
    (fit, glue)
}

/// Where each object of a shaped paragraph is: the byte offsets of the
/// characters of its object segments, in the order of the text. The
/// objects of [`ParagraphInput::objects`] are in this order.
pub fn object_offsets(shaped: &Shaped) -> Vec<usize> {
    let text = shaped.text();
    shaped
        .paragraph
        .segments
        .iter()
        .filter(|s| matches!(s.kind, SegmentKind::Object))
        .flat_map(|s| {
            text[s.range.clone()]
                .char_indices()
                .map(move |(i, _)| s.range.start + i)
        })
        .collect()
}

/// The size of the object at byte `at`, if it has one.
fn object_at<'a>(
    offsets: &[usize],
    objects: &'a [ObjectMetrics],
    at: usize,
) -> Option<&'a ObjectMetrics> {
    objects.get(offsets.binary_search(&at).ok()?)
}

/// The ascent and descent of the text in a range: the largest of its
/// segments'. A line of objects alone has the largest of theirs, which are
/// those of text for a formula (D-2057-1), and an empty line has those of
/// the segment it starts in.
fn extent(segments: &[Segment], metrics: &[SegmentMetrics], range: Range<usize>) -> (Abs, Abs) {
    let tallest = |objects: bool| {
        segments
            .iter()
            .zip(metrics)
            .filter(|(s, _)| s.range.start < range.end && range.start < s.range.end)
            .filter(|(s, _)| matches!(s.kind, SegmentKind::Object) == objects)
            .map(|(_, m)| (m.ascent, m.descent))
            .reduce(|a, b| (a.0.max(b.0), a.1.max(b.1)))
    };
    tallest(false).or_else(|| tallest(true)).unwrap_or_else(|| {
        let i = segments
            .partition_point(|s| s.range.end <= range.start)
            .min(segments.len() - 1);
        (metrics[i].ascent, metrics[i].descent)
    })
}

/// How tall the capitals and the "x" of the text in a range are: those of
/// the tallest of its segments, of raised and lowered text where `raised`
/// and of the rest where not. `None` where it holds no such text, but only
/// objects, such as a picture, and spaces.
pub(super) fn text_heights(
    text: &str,
    segments: &[Segment],
    metrics: &[SegmentMetrics],
    range: &Range<usize>,
    raised: bool,
) -> Option<(Abs, Abs)> {
    let mut tallest: Option<&SegmentMetrics> = None;
    for (segment, m) in segments.iter().zip(metrics) {
        let part = segment.range.start.max(range.start)..segment.range.end.min(range.end);
        if !matches!(segment.kind, SegmentKind::Object)
            && text.get(part).is_some_and(|t| !t.trim().is_empty())
            && (m.shift != Abs::zero()) == raised
            && tallest.is_none_or(|t| m.ascent > t.ascent)
        {
            tallest = Some(m);
        }
    }
    tallest.map(|m| (m.cap_height, m.x_height))
}

/// Where the content of a line that ends at a break ends: before a forced
/// break, and the spaces and the anchors that draw nothing before the
/// break.
fn content_end(paragraph: &Paragraph, offset: usize) -> usize {
    let text = paragraph.text.as_str();
    let mut end = paragraph.before_anchors(offset);
    if let Some(stripped) = text[..end].strip_suffix('\u{2028}') {
        end = paragraph.before_anchors(stripped.len());
    }
    loop {
        let trimmed = text[..end]
            .trim_end_matches(|c: char| c.is_whitespace() && !is_fixed_space(c))
            .len();
        if trimmed == end {
            return end;
        }
        end = paragraph.before_anchors(trimmed);
        if end == trimmed {
            return end;
        }
    }
}

/// Whether a character is an interword space, which stretches and shrinks
/// in a justified line.
fn is_interword(c: char) -> bool {
    matches!(c, ' ' | '\u{A0}')
}

/// Whether a space keeps its place at a line's end: a no-break space, or a
/// forced break.
fn is_fixed_space(c: char) -> bool {
    matches!(c, '\u{A0}' | '\u{202F}' | '\u{2007}' | '\u{2028}')
}

/// Whether a character is a hyphen or dash, after which a break costs as
/// much as at a hyphenation point.
fn is_dash(c: char) -> bool {
    matches!(c, '-' | '\u{2010}' | '\u{2013}' | '\u{2014}')
}

/// How far a character hangs into the margin at the start and at the end
/// of a line, as fractions of its advance.
fn protrusion(c: char) -> (f64, f64) {
    match c {
        '.' | ',' => (0.0, 0.7),
        '-' | '\u{2010}' | '\u{AD}' => (0.0, 0.7),
        '\u{2013}' => (0.0, 0.5),
        '\u{2014}' => (0.0, 0.3),
        ':' | ';' => (0.0, 0.5),
        '!' | '?' => (0.0, 0.2),
        '\'' | '"' => (0.5, 0.5),
        '\u{2018}' | '\u{201C}' | '\u{201E}' | '\u{201A}' => (0.7, 0.7),
        '\u{2019}' | '\u{201D}' => (0.7, 0.7),
        '\u{00AB}' | '\u{00BB}' | '\u{2039}' | '\u{203A}' => (0.5, 0.5),
        '(' | '[' => (0.1, 0.0),
        ')' | ']' => (0.0, 0.1),
        _ => (0.0, 0.0),
    }
}

/// The advance of a hyphen in a segment's font and size, with tracking.
fn hyphen_advance(segment: &Segment, metrics: &SegmentMetrics) -> Option<f64> {
    let (glyphs, units_per_em) = hyphen_glyphs(segment, '-')?;
    let units: i64 = glyphs.iter().map(|g| i64::from(g.x_advance)).sum();
    Some(units as f64 * metrics.size.to_pt() / f64::from(units_per_em) + metrics.tracking.to_pt())
}

/// The glyphs of a hyphen `c` in a segment's font, features and language,
/// in font units of the units per em it returns with them. `None` for a
/// segment without a font.
pub(super) fn hyphen_glyphs(
    segment: &Segment,
    c: char,
) -> Option<(EcoVec<folio_text::Glyph>, u16)> {
    let SegmentKind::Text {
        font: Some(font),
        features,
        case,
    } = &segment.kind
    else {
        return None;
    };
    let hyphen = Paragraph {
        text: c.to_string().into(),
        segments: EcoVec::from([Segment {
            range: 0..c.len_utf8(),
            kind: SegmentKind::Text {
                font: Some(font.clone()),
                features: features.clone(),
                case: *case,
            },
            lang: segment.lang.clone(),
            hyphenate: false,
            anchor: false,
        }]),
    };
    let shaped = folio_text::shape(&hyphen);
    let item = shaped.items.first()?;
    let ItemKind::Glyphs {
        glyphs,
        units_per_em,
    } = &item.kind
    else {
        return None;
    };
    Some((glyphs.clone(), *units_per_em))
}
