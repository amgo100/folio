//! Content over the ruled lines of its answer space in Word (`display:
//! overlay`, SPEC §6.3, §11.2).
//!
//! Word has no lines that text lies over, so each line of the content is a
//! paragraph of its own, as many ruled lines high as it takes in Folio's
//! layout, with its rule below; the lines left empty follow it, as those
//! of a space without content. The file has the paper's lines, but the
//! words of a paragraph do not wrap from one to the next once they are
//! edited there: the export report says so. What is not text or a display,
//! such as a table, is written as elsewhere, and no rule is drawn behind
//! it.

use std::ops::Range;

use folio_component::{Abs, Location};
use folio_core::layout::{BreakBefore, Line, Overlaid, SpaceHeight};
use folio_core::style::Properties;
use folio_core::text::{CollectedParagraph, TextBlock, TextFlow};
use folio_ooxml::docx::{Border, Inline, ParagraphBorders, ParagraphFormat, Run};
use folio_ooxml::provenance::ProvenanceId;
use folio_ooxml::theme::Rgb;
use folio_syntax::Span;

use super::Cx;
use super::body::{Draft, Item, stroke_border, trim};
use super::grid::{Snap, SnapKind};
use super::styles::twips;

/// The greatest height Word gives a line exactly (1,584pt), in
/// twentieths of a point.
const MAX_LINE: u32 = 31_680;

/// How much of a line rounding may take.
const FUZZ: f64 = 1e-6;

/// How far a display or a table may reach below a line, in lines, without
/// taking the next, where nothing after it says which it stands on.
const REACH: f64 = 0.25;

/// The widest space between words, in ems, that a line may have shrunk.
const SPACE: f64 = 0.3;

/// The open block whose content is written over its ruled lines.
#[derive(Debug)]
pub(super) struct Over<'a> {
    space: &'a SpaceHeight,
    /// The height of a line.
    step: Abs,
    /// How many lines the space has.
    count: u32,
    rule: Option<Border>,
    /// Whether a page break may fall between its lines.
    breakable: bool,
    /// What of [`SpaceHeight::over`] is written.
    next: usize,
    /// How many lines the drafts so far take.
    taken: u32,
    /// How many of [`SpaceHeight::over`] have their rules below them.
    ruled: usize,
}

/// The lines a paragraph is written in.
pub(super) struct Pieces<'a> {
    lines: &'a [Line],
    /// The ruled lines each takes.
    rows: Vec<u32>,
    width: Abs,
    /// Whether they are written as one paragraph, with a rule below the
    /// last: a heading's, of which Word lists every paragraph.
    pub(super) whole: bool,
}

impl Pieces<'_> {
    /// Where each line but the first starts in the paragraph's text, and
    /// whether the line before it ends with a hyphen that is not in the
    /// text, and it starts with one.
    pub(super) fn starts(&self) -> impl Iterator<Item = (usize, bool, bool)> + '_ {
        let lines = if self.whole { &[][..] } else { self.lines };
        lines
            .windows(2)
            .map(|pair| (pair[1].range.start, pair[0].hyphen, pair[1].repeated_hyphen))
    }

    /// How much tighter each character of line `index`, whose text is
    /// `text` in `size`, is set in Word, in twentieths of a point, so that
    /// a line whose spaces Folio shrank fits its width.
    fn tightening(&self, index: usize, text: &str, size: Abs) -> Option<i32> {
        let line = &self.lines[index];
        let spaces = text.chars().filter(|c| *c == ' ').count() as f64;
        let natural = size * SPACE;
        let shrunk = (natural - line.space(natural)).max(Abs::zero()) * spaces;
        let excess = line.width + shrunk - self.width;
        let count = text.chars().count().max(1) as f64;
        let each = (excess.to_pt() * 20.0 / count - FUZZ).ceil();
        (each > 0.0).then_some(-(each.min(40.0) as i32))
    }
}

/// How many whole lines `step` apart there are in `height`.
fn whole(height: Abs, step: Abs) -> u32 {
    (height.to_pt() / step.to_pt() + FUZZ).floor().max(0.0) as u32
}

impl<'a> Cx<'a> {
    /// What layout says of the space `block`'s content lies over.
    pub(super) fn space_under(&self, block: &TextBlock) -> Option<&'a SpaceHeight> {
        let settled = folio_core::pipeline::settle(self.db, self.build).clone();
        let pass = self.build.pass_of(self.db, settled);
        let pages = folio_core::layout::pages(self.db, pass).as_ref()?;
        pages
            .spaces
            .iter()
            .find(|s| s.location == block.location && s.part == block.part)
    }

    /// Opens `block`, where its content lies over ruled lines, for
    /// [`Self::close_over`] to close. Returns whether it does.
    pub(super) fn open_over(&mut self, block: &TextBlock) -> bool {
        let boxed = super::body::block_box(self.props, block);
        let Some(rules) = boxed.rules.as_ref().filter(|_| boxed.overlay) else {
            return false;
        };
        // Its lines are broken for the document's own master.
        if !super::sections::on_own_width(self) {
            return false;
        }
        // One with nothing in it has the lines of its space alone.
        let Some(space) = self.space_under(block).filter(|s| !s.over.is_empty()) else {
            return false;
        };
        let breakable = rules.breakable || self.space_breakable(block);
        self.over.push(Over {
            space,
            step: rules.spacing,
            count: rules.count as u32,
            rule: rules.stroke.as_ref().map(stroke_border),
            breakable,
            next: 0,
            taken: 0,
            ruled: 0,
        });
        true
    }

    /// What layout sets over the open space for the paragraph at `span`
    /// whose text is `length` bytes long, or the display `display`.
    fn overlaid(
        &mut self,
        span: Span,
        length: usize,
        display: Option<Location>,
    ) -> Option<&'a Overlaid> {
        let over = self.over.last_mut()?;
        let space = over.space;
        let found = space.over[over.next..]
            .iter()
            .position(|o| match (&o.lines, display) {
                (Some(layout), None) => {
                    o.span == span && layout.lines.last().is_some_and(|l| l.range.end == length)
                }
                (None, Some(display)) => o.location == display,
                _ => false,
            })?;
        over.next += found + 1;
        space.over.get(over.next - 1)
    }

    /// The lines `paragraph` is written in over ruled lines, or `None` for
    /// one that lies over none, or whose lines do not stand one or more on
    /// each: one with `grid-snap: none`, or a finer grid.
    pub(super) fn pieces(&mut self, paragraph: &CollectedParagraph) -> Option<Pieces<'a>> {
        if self.note_style {
            return None;
        }
        let length = paragraph.paragraph.text.len();
        let laid = self.overlaid(paragraph.span, length, None)?;
        let layout = laid.lines.as_ref()?;
        let over = self.over.last_mut()?;
        let height = |l: &Line| l.ascent + l.descent;
        let mut foot = layout.lines.iter().map(height).fold(laid.end, |a, b| a - b);
        // What is above it, such as a table, may end between two lines: the
        // rest of that line is not its own.
        let above = foot.to_pt() / over.step.to_pt() - REACH;
        let first = layout
            .lines
            .first()
            .map_or(0, |l| whole(foot + height(l), over.step));
        let above = (above.ceil().max(0.0) as u32).min(first.saturating_sub(1));
        let mut taken = over.taken.max(above);
        let mut rows = Vec::with_capacity(layout.lines.len());
        for line in &layout.lines {
            foot += height(line);
            let below = whole(foot, over.step);
            rows.push(below.saturating_sub(taken));
            taken = taken.max(below);
        }
        if rows.contains(&0) {
            return None;
        }
        over.taken = taken;
        over.ruled += 1;
        Some(Pieces {
            whole: false,
            lines: &layout.lines,
            rows,
            width: laid.width,
        })
    }

    /// Writes `items`, the content of a paragraph in `style`, a paragraph
    /// for each of its lines, which [`Item::Line`]s divide; `size` is its
    /// font size.
    pub(super) fn write_lines(
        &mut self,
        pieces: &Pieces<'_>,
        style: &str,
        format: &ParagraphFormat,
        items: Vec<Item>,
        size: Abs,
        provenance: ProvenanceId,
    ) {
        let mut parts: Vec<(usize, Vec<Item>)> = vec![(0, Vec::new())];
        for item in items {
            match item {
                Item::Line(index) => parts.push((index, Vec::new())),
                item => parts.last_mut().expect("the first part").1.push(item),
            }
        }
        let ends: Vec<usize> = parts[1..]
            .iter()
            .map(|(index, _)| *index)
            .chain([pieces.lines.len()])
            .collect();
        let step = self.over.last().map_or(Abs::zero(), |over| over.step);
        for (i, ((from, mut items), to)) in parts.into_iter().zip(ends).enumerate() {
            trim(&mut items);
            let above: u32 = pieces.rows[..from].iter().sum();
            for item in &items {
                if let Item::Inline(Inline::Anchored(note)) = item {
                    self.notes
                        .tops
                        .insert(note.provenance, step * f64::from(above));
                }
            }
            let lines: Range<usize> = from..to;
            if lines.len() == 1 {
                let text: String = items
                    .iter()
                    .map(|item| match item {
                        Item::Styled { run, .. } => run.text.as_str(),
                        _ => "",
                    })
                    .collect();
                if let Some(tighter) = pieces.tightening(from, &text, size) {
                    for item in &mut items {
                        if let Item::Styled { run, .. } = item {
                            run.format.tracking = Some(tighter);
                        }
                    }
                }
            }
            let rows: u32 = pieces.rows[lines.clone()].iter().sum();
            let mut format = format.clone();
            if i > 0 {
                // Its label is its first line's. Its text starts after the
                // same hang, so that Word draws the rules of both alike.
                format.numbering = None;
                if format.hanging.is_some() {
                    let tab = Run::new("\t", provenance);
                    items.insert(0, Item::Inline(Inline::Run(tab)));
                }
                let breaks = |b: &&TextBlock| {
                    super::body::block_box(self.props, b).break_before != BreakBefore::Auto
                };
                if self.enclosing.iter().any(breaks) {
                    format.page_break_before = Some(false);
                }
            }
            self.push_over(style.to_owned(), format, items, rows, lines.len() as u32);
        }
    }

    /// Writes a draft over `rows` ruled lines, in which Word sets `lines`
    /// of text.
    fn push_over(
        &mut self,
        style: String,
        mut format: ParagraphFormat,
        items: Vec<Item>,
        rows: u32,
        lines: u32,
    ) {
        let Some(over) = self.over.last() else { return };
        let height = twips(over.step).saturating_mul(rows);
        let line = (height / lines.max(1)).clamp(20, MAX_LINE);
        // Word cuts off what does not fit a line of exact height: one with
        // a formula, which it sets a little taller than Folio may, or a
        // picture, which it sets on the baseline, grows.
        let tall = |item: &Item| match item {
            Item::Styled { math, .. } => math.is_some(),
            Item::Inline(inline) => matches!(
                inline,
                Inline::Math(_) | Inline::Picture(_) | Inline::Drawing(_)
            ),
            Item::Laid { .. } | Item::Native(_) | Item::Slide { .. } => true,
            _ => false,
        };
        match items.iter().any(tall) {
            true => format.line_at_least = Some(line),
            false => format.line_exact = Some(line),
        }
        format.border_bottom = over.rule;
        format.space_before = Some(0);
        format.space_after = Some(0);
        if !over.breakable {
            format.keep_next = Some(true);
        }
        super::grid::note(self, Snap::new(SnapKind::Part, height));
        self.drafts.push(Draft {
            style,
            format,
            items,
        });
    }

    /// Sets the drafts from `first` on, those of the display `location`,
    /// over the ruled lines it takes, where it lies over any.
    pub(super) fn display_over(&mut self, location: Location, first: usize) {
        if self.note_style || self.drafts.len() == first {
            return;
        }
        let Some(laid) = self.overlaid(Span::detached(), 0, Some(location)) else {
            return;
        };
        let Some(over) = self.over.last_mut() else {
            return;
        };
        over.ruled += 1;
        // What is above it and has no rules, such as a table, takes lines
        // too.
        if let Some(above) = over.next.checked_sub(2) {
            let end = over.space.over[above].end;
            let lines = (end.to_pt() / over.step.to_pt() - REACH).ceil().max(0.0);
            over.taken = over.taken.max(lines as u32);
        }
        // Up to the line the text after it stands on, or those left empty,
        // though it may reach a little below the one before.
        let line = |l: &Line| l.ascent + l.descent;
        let after = over.space.over.get(over.next).map(|next| {
            let lines = next.lines.as_ref()?;
            let below = lines.lines.iter().skip(1).map(line);
            Some(whole(below.fold(next.end, |a, b| a - b), over.step).saturating_sub(1))
        });
        let left = whole(over.space.height, over.step);
        let below = match after {
            Some(Some(before)) => before,
            None if left > 0 => over.count.saturating_sub(left),
            _ => (laid.end.to_pt() / over.step.to_pt() - REACH)
                .ceil()
                .max(0.0) as u32,
        };
        let rows = below.saturating_sub(over.taken).max(1);
        over.taken += rows;
        let drafts = self.drafts.split_off(first);
        // The formula's paragraphs share its lines; the rule is below the
        // last.
        let count = drafts.len() as u32;
        let height = twips(over.step).saturating_mul(rows) / count;
        for (i, draft) in drafts.into_iter().enumerate() {
            self.push_over(draft.style, draft.format, draft.items, rows, count);
            let last = i + 1 == count as usize;
            if let Some(draft) = self.drafts.last_mut().filter(|_| !last) {
                draft.format.border_bottom = None;
            }
            super::grid::renote(self, Snap::new(SnapKind::Part, height));
        }
    }

    /// Closes the block opened last, whose drafts are those from `start`
    /// on: the lines its content leaves empty follow it.
    pub(super) fn close_over(&mut self, block: &TextBlock, start: usize) {
        let Some(over) = self.over.pop() else { return };
        let left = whole(over.space.height, over.step);
        self.empty_lines(block, left, over.breakable);
        let written = self.body_drafts(start);
        if let Some(first) = self.drafts.get_mut(start)
            && first.format.space_before == Some(0)
        {
            // The block's own space above it.
            first.format.space_before = None;
        }
        if let Some(&last) = written.last() {
            let format = &mut self.drafts[last].format;
            format.keep_next = format.keep_next.filter(|_| over.breakable);
            // And below it, where no empty line has it.
            format.space_after = format.space_after.filter(|s| *s != 0);
            super::grid::end_parts(self, last);
        }
        let provenance = self.id(block.span, block.location);
        let element = block.element.to_string();
        if over.ruled < over.space.over.len() {
            self.omitted.push(folio_ooxml::docx::Omitted {
                property: "rule-lines".into(),
                element: element.clone(),
                at: Some(provenance),
            });
        }
        if over.ruled > 0 {
            self.fixed_lines.push((element, provenance));
        }
    }

    /// The drafts from `start` on, but for those of the notes anchored in
    /// them, which leave the body.
    pub(super) fn body_drafts(&self, start: usize) -> Vec<usize> {
        (start..self.drafts.len())
            .filter(|i| !self.notes.holds(*i))
            .collect()
    }
}

/// Appends a hyphen to the text that ends `items`, for a line that breaks
/// a word.
pub(super) fn hyphenate(items: &mut [Item]) {
    if let Some(Item::Styled { run, .. } | Item::Inline(Inline::Run(run))) =
        items.iter_mut().rfind(|i| {
            matches!(
                i,
                Item::Styled { math: None, .. } | Item::Inline(Inline::Run(_))
            )
        })
    {
        let text = run.text.trim_end_matches(['\u{ad}', ' ']).len();
        run.text.truncate(text);
        run.text.push('-');
    }
}

/// Has the space left below the drafts at `body`, the content over it,
/// follow the last of them in one frame, kept with them all where the space
/// is `whole`; there may be no `rest` of it. Returns whether they are
/// framed: Word frames no table.
pub(super) fn join(
    drafts: &mut [Draft],
    body: &[usize],
    whole: bool,
    rest: bool,
    borders: Option<ParagraphBorders>,
    shading: Option<Option<Rgb>>,
) -> bool {
    if let Some(&last) = body.last().filter(|_| rest) {
        drafts[last].format.space_after = Some(0);
    }
    let table = |d: &Draft| d.items.iter().any(|i| matches!(i, Item::Table(_)));
    if body.iter().any(|&i| table(&drafts[i])) {
        return false;
    }
    for &i in body {
        let draft = &mut drafts[i];
        if whole && (rest || Some(&i) != body.last()) {
            draft.format.keep_next = Some(true);
        }
        draft.format.borders = draft.format.borders.or(borders);
        draft.format.shading = draft.format.shading.or(shading);
    }
    true
}

/// The spaces that the box of `block` holds above its first line and below
/// its last, where its padding or borders keep them inside: Word sets the
/// first above the frame, and [`join`] drops the last.
pub(super) fn edge_spaces(props: &Properties, block: &TextBlock) -> Abs {
    let inset = super::body::block_box(props, block).inset();
    let edge = |start: bool| {
        let (mut space, mut at) = (Abs::zero(), block);
        while let Some(TextFlow::Block(child)) = match start {
            true => at.children.first(),
            false => at.children.last(),
        } {
            let boxed = super::body::block_box(props, child);
            let (own, inset) = match start {
                true => (boxed.space_before, boxed.inset().top),
                false => (boxed.space_after, boxed.inset().bottom),
            };
            space = space.max(own);
            if inset > Abs::zero() {
                break;
            }
            at = child;
        }
        space
    };
    let held = |inset: Abs, start: bool| match inset > Abs::zero() {
        true => edge(start),
        false => Abs::zero(),
    };
    held(inset.top, true) + held(inset.bottom, false)
}
