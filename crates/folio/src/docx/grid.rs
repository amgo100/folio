//! The baseline grid in Word (SPEC §7.3, §11.2).
//!
//! Word does not snap lines back to a grid once a block has moved them
//! off it, and its document grid does not move lines of exact spacing, so
//! the grid is carried by the lines' heights and by padding:
//!
//! - A paragraph whose lines snap to the grid (`grid-snap: lines`, the
//!   initial value for a paragraph's lines) has lines of exact spacing,
//!   each a whole number of grid lines, as many as its tallest line
//!   needs, and its space before grows so that its first line starts on
//!   the grid, as its first baseline stands on the next grid line in
//!   Folio's layout.
//! - Any other block (`grid-snap: block`, `none` or a ratio, display
//!   formulas, pictures, ruled lines and the space `hidden` and
//!   `space` keep) is padded to a whole number of grid lines, the
//!   excess placed before or after it as `grid-snap-align` says. Its lines
//!   are of exact spacing too, as tall as Folio's layout sets them (a
//!   ratio's on its finer grid), so that Word's block is as tall as
//!   Folio's: Folio's line count for each paragraph, from the last layout
//!   pass, sets its height.
//!
//! A table's cells do not snap, as in Folio's layout, but the rows of one
//! with `grid-snap: rows` are at least as tall as layout makes them, whole
//! grid lines (`w:trHeight`; [`row_step`]), and a paragraph
//! after a table is taken to start on the grid, as is one whose height is
//! not known (a component's text). Floats, notes and furniture are out of
//! the body's flow. Each section with a grid records its pitch as its
//! document grid's (`w:docGrid`), without Word's snapping.

use std::collections::HashMap;

use folio_component::{Abs, Location};
use folio_core::layout::{BlockBox, GridAlign, GridSnap, Lines};
use folio_ooxml::docx::{Inline, Paragraph, ParagraphFormat};

use super::Cx;
use super::styles::twips;

/// The greatest height Word gives a line exactly (1,584pt), in
/// twentieths of a point.
const MAX_LINE: u32 = 31_680;

/// EMU in a twentieth of a point.
const EMU_PER_TWIP: i64 = 635;

/// What the walk of the body records for the grid.
#[derive(Debug, Default)]
pub(super) struct Grid<'a> {
    /// From the draft at each index on, the step of the grid of the master
    /// its blocks are on, in twentieths of a point; `None` without one.
    steps: Vec<(usize, Option<u32>)>,
    /// How the drafts that say so meet the grid, by index.
    snaps: HashMap<usize, Snap>,
    /// The lines of the last layout pass in bodies of each width, read when
    /// first needed ([`lines`]).
    lines: Vec<(Abs, Option<&'a Lines>)>,
    /// The drafts that start a page: where a section starts.
    starts: Vec<usize>,
}

/// How a draft meets the grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Snap {
    pub(super) kind: SnapKind,
    /// How tall Word sets what it holds, without its spaces, in twentieths
    /// of a point.
    pub(super) content: u32,
    /// For a paragraph of a display formula in Office Math, the formula's
    /// instance and how many paragraphs it takes: its height is that of
    /// its box in Folio's layout, shared between them.
    pub(super) display: Option<(Location, u32)>,
    /// For a paragraph of text, how many lines it has and how tall the
    /// tallest is in Folio's layout, in twentieths of a point.
    pub(super) lines: Option<(u32, u32)>,
}

impl Snap {
    /// A draft of `content` that meets the grid as `kind` says.
    pub(super) fn new(kind: SnapKind, content: u32) -> Self {
        Self {
            kind,
            content,
            display: None,
            lines: None,
        }
    }

    /// Makes the exact lines of `paragraph` tall enough for the drawings it
    /// holds, which are taller in Word than Folio's where a label needs
    /// room past their edge (#1900): whole grid lines of `step` where its
    /// lines are. Returns whether it did.
    fn make_room(&mut self, paragraph: &mut Paragraph, step: u32) -> bool {
        let room = |inline: &Inline| match inline {
            Inline::Drawing(drawing) => drawing.word_room().max(0) / EMU_PER_TWIP,
            _ => 0,
        };
        let room = paragraph.content.iter().map(room).max().unwrap_or(0);
        let (Some((n, tallest)), Some(line)) = (self.lines, paragraph.format.line_exact) else {
            return false;
        };
        let needed = tallest.saturating_add(u32::try_from(room).unwrap_or(MAX_LINE));
        let needed = match self.kind {
            SnapKind::Lines => needed.div_ceil(step).saturating_mul(step),
            _ => needed,
        }
        .min(MAX_LINE);
        if room == 0 || needed <= line {
            return false;
        }
        paragraph.format.line_exact = Some(needed);
        self.content = self
            .content
            .saturating_add((needed - line).saturating_mul(n));
        true
    }
}

/// How a draft's block meets the grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SnapKind {
    /// Its lines are whole grid lines: its first line starts on the grid.
    Lines,
    /// As a whole: it is padded to whole grid lines, the excess placed as
    /// `grid-snap-align` says.
    Block(GridAlign),
    /// A part of a block that the block's last draft pads: a ruled line
    /// before the last.
    Part,
}

impl Grid<'_> {
    /// The step of the grid of the draft at `index`, in twentieths of a
    /// point.
    fn step(&self, index: usize) -> Option<u32> {
        self.steps
            .iter()
            .rev()
            .find(|(from, _)| *from <= index)
            .and_then(|(_, step)| *step)
    }

    /// The display formulas in Office Math whose boxes the grid needs.
    pub(super) fn displays(&self) -> impl Iterator<Item = Location> + '_ {
        self.snaps
            .values()
            .filter_map(|s| s.display.map(|(l, _)| l))
    }

    /// The display formula the draft at `index` holds a paragraph of, and
    /// how many paragraphs it takes.
    pub(super) fn display(&self, index: usize) -> Option<(Location, u32)> {
        self.snaps.get(&index)?.display
    }

    /// Whether a section starts on a new page after the draft `last` and
    /// at or before the draft at `index`: at it, or at a draft between them
    /// that wrote no paragraph (a space of no height, a table).
    pub(super) fn starts_section(&self, last: Option<usize>, index: usize) -> bool {
        self.starts
            .iter()
            .any(|&s| s <= index && last.is_none_or(|l| s > l))
    }
}

/// Notes the grid of the master the blocks written from now on are on,
/// whose step is `step`.
///
/// Where a page starts is the sections' to say ([`starts`]).
pub(super) fn master(cx: &mut Cx<'_>, step: Option<Abs>) {
    let from = cx.drafts.len();
    let step = step.map(|s| twips(s).clamp(20, MAX_LINE));
    cx.grid.steps.push((from, step));
}

/// Notes the drafts at which sections start, each on a new page.
pub(super) fn starts(cx: &mut Cx<'_>, starts: Vec<usize>) {
    cx.grid.starts = starts;
}

/// Whether the blocks written now are on a page with a grid, in the
/// body's flow: not in a table's cell, whose lines do not snap.
pub(super) fn gridded(cx: &Cx<'_>) -> bool {
    cx.grid.step(cx.drafts.len()).is_some() && cx.cell.1 == 0
}

/// The step of the grid, in twentieths of a point, that the rows of a
/// table written now with `grid-snap: rows` are whole lines of: in the
/// body's flow on a page with a grid, as Folio's layout snaps them, not in
/// a cell, a note or a float.
pub(super) fn row_step(cx: &Cx<'_>) -> Option<u32> {
    (gridded(cx) && !cx.note_style && !in_float(cx))
        .then(|| cx.grid.step(cx.drafts.len()))
        .flatten()
}

/// Notes how the draft written next meets the grid.
pub(super) fn note(cx: &mut Cx<'_>, snap: Snap) {
    if gridded(cx) {
        cx.grid.snaps.insert(cx.drafts.len(), snap);
    }
}

/// Notes how the draft written last meets the grid.
pub(super) fn renote(cx: &mut Cx<'_>, snap: Snap) {
    if let Some(last) = cx.drafts.len().checked_sub(1)
        && gridded(cx)
    {
        cx.grid.snaps.insert(last, snap);
    }
}

/// Has the draft `last` end the block that those before it are parts of.
pub(super) fn end_parts(cx: &mut Cx<'_>, last: usize) {
    if let Some(snap) = cx.grid.snaps.get_mut(&last)
        && snap.kind == SnapKind::Part
    {
        snap.kind = SnapKind::Block(GridAlign::Below);
    }
}

/// Has the draft `last`, where it ends a block that is padded as a whole,
/// be `by` taller: by the frame that Word draws around the block.
pub(super) fn grow(cx: &mut Cx<'_>, last: usize, by: u32) {
    if let Some(snap) = cx.grid.snaps.get_mut(&last)
        && matches!(snap.kind, SnapKind::Block(_))
    {
        snap.content += by;
    }
}

/// The lines of the build's paragraphs, and its grids, as the last layout
/// pass of the page-number fixpoint sets them, which lays the build out for
/// measurement and reports nothing (SPEC §2.3): in the body of the master
/// the blocks written now are on (D-1943-1).
pub(super) fn lines<'a>(cx: &mut Cx<'a>) -> Option<&'a Lines> {
    lines_of(cx, cx.drafts.len())
}

/// [`lines`] in the body of the master the draft at `index` is on.
pub(super) fn lines_of<'a>(cx: &mut Cx<'a>, index: usize) -> Option<&'a Lines> {
    let width = super::sections::body_at(cx, index);
    if let Some((_, lines)) = cx.grid.lines.iter().find(|(w, _)| *w == width) {
        return *lines;
    }
    let settled = folio_core::pipeline::settle(cx.db, cx.build).clone();
    let pass = cx.build.pass_of(cx.db, settled);
    let lines = folio_core::layout::lines_in(cx.db, pass, width);
    cx.grid.lines.push((width, lines));
    lines
}

/// Gives the paragraph of the text stage at `index`, written next in
/// `format`, the exact lines that carry the grid, and notes how it meets
/// the grid: by the `grid-snap` of its innermost block, its lines as many
/// as Folio's layout breaks it into. Returns whether it did.
pub(super) fn paragraph(cx: &mut Cx<'_>, index: usize, format: &mut ParagraphFormat) -> bool {
    if !gridded(cx) {
        return false;
    }
    let Some(step) = cx.grid.step(cx.drafts.len()) else {
        return false;
    };
    let Some(layout) = lines(cx).and_then(|l| l.paragraphs.get(index)) else {
        return false;
    };
    let n = layout.lines.len() as u32;
    if n == 0 {
        return false;
    }
    let (mode, align) = match cx.enclosing.last() {
        Some(block) => {
            let boxed = BlockBox::for_office(&block.style, cx.props, block.span);
            (boxed.grid_snap, boxed.grid_align)
        }
        None => (GridSnap::Auto, GridAlign::Below),
    };
    let tallest = layout
        .lines
        .iter()
        .map(|line| twips(line.ascent + line.descent))
        .max()
        .unwrap_or(0);
    // Each line as many grid lines, of `pitch`, as the tallest needs.
    let whole = |pitch: u32| {
        let pitch = pitch.max(20);
        (tallest.div_ceil(pitch).max(1) * pitch).min(MAX_LINE)
    };
    // Lines as Folio's layout sets them, none shorter than the tallest,
    // which Word would clip.
    let laid = exact(layout.height, n).max(tallest.min(MAX_LINE));
    let (line, kind) = match mode {
        // A footnote's paragraph, which Word sets in the body until it
        // gets footnotes, is a block of the body's flow there; a float's,
        // which Folio does not snap, keeps its lines, so that its text
        // box is as tall as Folio's box and, where it stays in the flow,
        // is padded as a block.
        _ if cx.note_style || cx.render.floats.open > 0 || in_float(cx) => {
            (laid, SnapKind::Block(GridAlign::Below))
        }
        GridSnap::Auto | GridSnap::Lines | GridSnap::Rows => (whole(step), SnapKind::Lines),
        GridSnap::Fraction(fraction) => {
            let pitch = (f64::from(step) * fraction.get()).round() as u32;
            (whole(pitch), SnapKind::Block(align))
        }
        GridSnap::Block | GridSnap::None => (laid, SnapKind::Block(align)),
    };
    format.line_exact = Some(line);
    let snap = Snap {
        lines: Some((n, tallest)),
        ..Snap::new(kind, line.saturating_mul(n))
    };
    cx.grid.snaps.insert(cx.drafts.len(), snap);
    true
}

/// Whether the paragraph written now is a float's, out of the flow or in
/// it, which Folio's layout does not snap to the grid: a float whose
/// placement makes it one (`auto`, `top`, `bottom`, `page`, `wrap`), not a
/// figure placed `here` or a margin note. Whether Word gets it out of the
/// flow ([`super::drawing::out_of_flow`]) does not change how its lines
/// stand.
fn in_float(cx: &Cx<'_>) -> bool {
    cx.enclosing
        .iter()
        .any(|b| super::drawing::float_kind(cx, b).is_some())
}

/// The exact height of each of `n` lines that are `height` tall together.
fn exact(height: Abs, n: u32) -> u32 {
    (twips(height) / n.max(1)).clamp(20, MAX_LINE)
}

/// Pads the paragraphs of the body to the grid as [`super::body::finish`]
/// makes them, in order. Word, as Folio, sets the larger of a paragraph's
/// space after and the next one's space before between them (Word's
/// paragraph spacing without HTML auto spacing), and drops the space
/// before a paragraph at the top of a page.
#[derive(Debug, Default)]
pub(super) struct Padder {
    /// How far below a grid line the last paragraph's lines ended, in
    /// twentieths of a point.
    bottom: u32,
    /// The last paragraph's space after.
    after: u32,
    /// The draft of the last paragraph padded.
    last: Option<usize>,
}

impl Padder {
    /// Pads `paragraph`, made from the draft at `index`, whose style gives
    /// it the complete formatting `own`, to the grid of its page, if it has
    /// one; `extra` is the height of the kept space it holds, or of its
    /// share of a display formula, which only layout knows, and `above`
    /// and `below` the spaces of its text that its frame holds. Returns
    /// whether its spaces or lines changed.
    pub(super) fn pad(
        &mut self,
        grid: &Grid<'_>,
        index: usize,
        paragraph: &mut Paragraph,
        own: Option<&ParagraphFormat>,
        extra: u32,
        (above, below): (u32, u32),
    ) -> bool {
        let last = self.last.replace(index);
        let Some(step) = grid.step(index) else {
            *self = Self {
                last: Some(index),
                ..Self::default()
            };
            return false;
        };
        let value = |field: fn(&ParagraphFormat) -> Option<u32>| {
            field(&paragraph.format)
                .or_else(|| own.and_then(field))
                .unwrap_or(0)
        };
        let starts = paragraph.format.page_break_before == Some(true)
            || own.is_some_and(|o| o.page_break_before == Some(true))
            || grid.starts_section(last, index);
        if starts {
            *self = Self {
                last: Some(index),
                ..Self::default()
            };
        }
        let before = value(|f| f.space_before);
        let after = value(|f| f.space_after);
        let mut changed = false;
        let snap = match grid.snaps.get(&index) {
            // A display formula's paragraph: its line exactly as tall as
            // whole grid lines that hold its share of the formula's box.
            // One of several lines, whose own heights layout does not
            // give, or one without a box, is Word's to set: taken to end on
            // the grid.
            Some(snap) if snap.display.is_some_and(|(_, n)| n > 1 || extra == 0) => {
                *self = Self {
                    bottom: 0,
                    after,
                    last: Some(index),
                };
                return false;
            }
            Some(snap) if snap.display.is_some() => {
                let line = whole_lines(extra, step);
                paragraph.format.line_exact = Some(line);
                changed = true;
                Snap::new(snap.kind, line)
            }
            Some(snap) => {
                let mut snap = Snap {
                    content: snap.content + extra,
                    ..*snap
                };
                changed |= snap.make_room(paragraph, step);
                snap
            }
            None => match pictures(paragraph) {
                // A paragraph of pictures, such as a display formula's:
                // its line exactly as tall as whole grid lines that hold
                // them with room below for the line's descent.
                Some(height) => {
                    let line = whole_lines(height, step);
                    paragraph.format.line_exact = Some(line);
                    changed = true;
                    Snap::new(SnapKind::Block(GridAlign::Below), line)
                }
                // Not known: taken to end on the grid.
                None => {
                    *self = Self {
                        bottom: 0,
                        after,
                        last: Some(index),
                    };
                    return false;
                }
            },
        };
        let rest = |at: u32| (step - at % step) % step;
        // The space between the last paragraph's lines and these, as it
        // stands: none at the top of a page.
        let gap = match starts {
            true => 0,
            false => self.after.max(before),
        };
        // A space before that makes the gap `gap` grown by `by`.
        let grown = |by: u32| match by {
            0 => before,
            by => gap + by,
        };
        // What stands above its lines, in its frame.
        self.bottom += above;
        let (new_before, mut new_after) = (before, after);
        let new_before = match snap.kind {
            // The first line on the grid.
            SnapKind::Lines => {
                let before = grown(rest(self.bottom + gap));
                self.bottom = 0;
                before
            }
            SnapKind::Block(GridAlign::Below) | SnapKind::Part => {
                self.bottom = (self.bottom + gap + snap.content) % step;
                new_before
            }
            SnapKind::Block(align) => {
                let excess = rest(self.bottom + gap + snap.content);
                let above = match align {
                    GridAlign::Centre => excess / 2,
                    _ => excess,
                };
                self.bottom = (self.bottom + gap + above + snap.content) % step;
                grown(above)
            }
        };
        // What stands below them there.
        self.bottom = (self.bottom + below) % step;
        // A block's excess below it, as its space after, which carries
        // the grid to whatever follows.
        if matches!(snap.kind, SnapKind::Block(_)) {
            new_after = after + rest(self.bottom + after);
        }
        self.after = new_after;
        if new_before != before {
            paragraph.format.space_before = Some(new_before);
            changed = true;
        }
        if new_after != after {
            paragraph.format.space_after = Some(new_after);
            changed = true;
        }
        changed
    }

    /// Notes a table, after which the next paragraph is taken to start on
    /// the grid.
    pub(super) fn table(&mut self) {
        self.bottom = 0;
        self.after = 0;
    }
}

/// The exact height, in whole grid lines of `step`, of a line that holds
/// something `height` tall with room below it for the line's descent.
fn whole_lines(height: u32, step: u32) -> u32 {
    let room = step / 4;
    ((height + room).div_ceil(step).max(1) * step).min(MAX_LINE)
}

/// How far the pictures a paragraph holds reach from the highest top to the
/// lowest foot, those off the line by their own points included, in
/// twentieths of a point; `None` for one that holds anything else.
fn pictures(paragraph: &Paragraph) -> Option<u32> {
    if paragraph.content.is_empty() || paragraph.format.line_exact.is_some() {
        return None;
    }
    let (mut above, mut below) = (0, 0);
    for inline in &paragraph.content {
        let mut room = 0;
        let (picture, raise) = match inline {
            Inline::Picture(picture) => (picture, 0),
            // In half-points.
            Inline::FormattedPicture(picture, format) => {
                (picture, 10 * i64::from(format.position.unwrap_or(0)))
            }
            // Shapes, as tall as the picture that is their fallback, and
            // what their labels need past its edges.
            Inline::Drawing(shapes) => {
                room = shapes.word_room().max(0);
                (
                    &shapes.fallback,
                    10 * i64::from(shapes.position.unwrap_or(0)),
                )
            }
            // A bookmark around them (#108).
            Inline::Mark(_) => continue,
            _ => return None,
        };
        above = above.max((picture.height.max(0) + room) / EMU_PER_TWIP + raise);
        below = below.max(-raise);
    }
    Some(u32::try_from(above + below).unwrap_or(MAX_LINE))
}

#[cfg(test)]
mod tests {
    use folio_ooxml::content::Picture;
    use folio_ooxml::docx::drawing::InlineDrawing;
    use folio_ooxml::media::Image;
    use folio_ooxml::provenance::ProvenanceId;
    use folio_ooxml::shapes::{Drawing, Item, Label, Look, Piece, TextAlign};
    use folio_ooxml::theme::Rgb;

    use super::*;

    #[test]
    fn shapes_alone_are_as_tall_as_word_has_them() {
        // An 11pt label whose box ends at its baseline, at the foot of a
        // drawing of 100pt: Word needs 3.3pt more (#1900).
        let look = Look {
            font: "Source Serif 4".into(),
            size: 1100,
            color: Rgb(0, 0, 0),
            bold: false,
            italic: false,
            caps: false,
            baseline: 0,
            spacing: 0,
            hidden: false,
        };
        let label = Label {
            stands: folio_ooxml::shapes::Stands::Beside,
            name: "label".into(),
            at: (0, 1_143_000),
            width: 300_000,
            height: 127_000,
            pieces: vec![Piece::Run {
                text: "gyp".into(),
                look,
                provenance: ProvenanceId(0),
            }],
            wraps: false,
            align: TextAlign::Start,
            turns: 0,
            baseline: 127_000,
            line: 0,
            provenance: ProvenanceId(0),
        };
        let drawing = InlineDrawing {
            drawing: Drawing {
                width: 1_270_000,
                height: 1_270_000,
                name: "draw".into(),
                alt: String::new(),
                items: vec![Item::Label(label)],
                provenance: ProvenanceId(0),
            },
            fallback: Picture {
                image: Image::Png(Vec::new()),
                width: 1_270_000,
                height: 1_270_000,
                alt: String::new(),
                provenance: ProvenanceId(0),
                clip: None,
                link: None,
            },
            position: None,
        };
        let paragraph = Paragraph {
            content: vec![Inline::Drawing(Box::new(drawing))],
            ..Paragraph::default()
        };
        assert_eq!(pictures(&paragraph), Some(2066));
    }
}
