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

use folio_component::{Abs, ExportClass, Location, Mapping, Value};
use folio_core::layout::{BreakBefore, GridSnap, Line, SpaceHeight};
use folio_core::style::Properties;
use folio_core::text::{CollectedParagraph, TableRole, TextBlock, TextFlow, TextMath};
use folio_ooxml::docx::{Border, Inline, LineHeight, ParagraphBorders, ParagraphFormat, Rule, Run};
use folio_ooxml::provenance::ProvenanceId;
use folio_ooxml::theme::Rgb;
use folio_syntax::Span;

use super::Cx;
use super::body::{Draft, Item, above_rule, stroke_border, trim};
use super::grid::{Snap, SnapKind};
use super::styles::twips;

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
    block: &'a TextBlock,
    /// Where the lines that nothing stands on start and end.
    place: super::numbering::Place,
    /// How many blocks are open around what is directly in it.
    depth: usize,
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
    /// Whether what was written last over it, such as a table, has no
    /// rules: how many lines it takes only layout says.
    bare: bool,
    /// How many of [`SpaceHeight::over`] have their rules below them.
    ruled: usize,
    /// The space between its last line of text and one that says the same
    /// ([`Rule::between`]).
    between: u32,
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
    /// [`Self::close_over`] to close, its lines at `place`. Returns whether
    /// it does.
    pub(super) fn open_over(
        &mut self,
        block: &'a TextBlock,
        place: super::numbering::Place,
    ) -> bool {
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
            block,
            place,
            depth: self.enclosing.len(),
            bare: false,
            space,
            step: rules.spacing,
            count: rules.count as u32,
            rule: rules.stroke.as_ref().map(stroke_border),
            breakable,
            next: 0,
            taken: 0,
            ruled: 0,
            between: 0,
        });
        true
    }

    /// How far apart the lines are, in twips, that table `table` lies
    /// over; `None` in a cell of another table there whose rows are not
    /// whole lines, or in columns, where it is on no lines of the space.
    pub(super) fn over_step(&self, table: &TextBlock) -> Option<u32> {
        let over = self.over.last()?;
        let apart = |b: &&TextBlock| {
            b.location != table.location
                && (matches!(b.table, Some(TableRole::Grid { .. }))
                    && super::body::block_box(self.props, b).grid_snap != GridSnap::Rows
                    || super::sections::opens(self, b).is_some())
        };
        if self.enclosing.iter().skip(over.depth).any(apart) {
            return None;
        }
        Some(twips(over.step))
    }

    /// Which of what layout sets over the open space the paragraph at
    /// `span` whose text is `length` bytes long is, or the display
    /// `display`; none for what is in a cell of a table there.
    fn overlaid(&self, span: Span, length: usize, display: Option<Location>) -> Option<usize> {
        let over = self.over.last()?;
        let cell = |b: &&TextBlock| matches!(b.table, Some(TableRole::Grid { .. }));
        if self.enclosing.iter().skip(over.depth).any(cell) {
            return None;
        }
        over.space.over[over.next..]
            .iter()
            .position(|o| match (&o.lines, display) {
                (Some(layout), None) => {
                    o.span == span && layout.lines.last().is_some_and(|l| l.range.end == length)
                }
                (None, Some(display)) => o.location == display,
                _ => false,
            })
            .map(|found| over.next + found)
    }

    /// Has the lines above what is written next over the open space, down
    /// to line `above`, stand empty before it, such as those beside the
    /// padding of a block, but for those of what has no rules.
    fn gap(&mut self, above: u32) {
        let Some(over) = self.over.last_mut() else {
            return;
        };
        let lines = above.saturating_sub(over.taken);
        over.taken += lines;
        let (block, breakable, bare) = (over.block, over.breakable, over.bare);
        let lines_at = over.place;
        if bare || lines == 0 {
            return;
        }
        let first = self.drafts.len();
        // Not where a list on the lines below them does.
        let place = std::mem::replace(&mut self.place, lines_at);
        self.empty_lines(block, lines, breakable);
        self.place = place;
        for draft in &mut self.drafts[first..] {
            // The spaces of the blocks in the space are not in it.
            draft.format.space_before = Some(0);
            draft.format.space_after = Some(0);
            if !breakable {
                draft.format.keep_next = Some(true);
            }
        }
        if let Some(over) = self.over.last() {
            super::grid::renote(self, Snap::new(SnapKind::Part, twips(over.step)));
        }
    }

    /// Writes the lines left empty above the display `location`, which is
    /// written next.
    pub(super) fn display_gap(&mut self, location: Location) {
        if self.note_style {
            return;
        }
        let Some(index) = self.overlaid(Span::detached(), 0, Some(location)) else {
            return;
        };
        let Some(over) = self.over.last_mut() else {
            return;
        };
        over.bare |= index > over.next;
        let lines = |y: Abs| y.to_pt() / over.step.to_pt();
        let above = match index.checked_sub(1) {
            Some(above) => (lines(over.space.over[above].end) - REACH).ceil(),
            None => (lines(over.space.over[index].top) + FUZZ).floor(),
        };
        self.gap(above.max(0.0) as u32);
    }

    /// The lines `paragraph` is written in over ruled lines, or `None` for
    /// one that lies over none, or whose lines do not stand one or more on
    /// each: one with `grid-snap: none`, or a finer grid.
    pub(super) fn pieces(&mut self, paragraph: &CollectedParagraph) -> Option<Pieces<'a>> {
        if self.note_style {
            return None;
        }
        let length = paragraph.paragraph.text.len();
        let index = self.overlaid(paragraph.span, length, None)?;
        let over = self.over.last_mut()?;
        over.bare |= index > over.next;
        over.next = index + 1;
        let laid = over.space.over.get(index)?;
        let layout = laid.lines.as_ref()?;
        let foot = |l: &Line| laid.top + l.baseline + l.descent;
        // What is above it, such as a table, may end between two lines: the
        // rest of that line is not its own.
        let above = laid.top.to_pt() / over.step.to_pt() - REACH;
        let first = layout
            .lines
            .first()
            .map_or(0, |l| whole(foot(l), over.step));
        let above = (above.ceil().max(0.0) as u32).min(first.saturating_sub(1));
        let mut taken = over.taken.max(above);
        let mut rows = Vec::with_capacity(layout.lines.len());
        for line in &layout.lines {
            let below = whole(foot(line), over.step);
            rows.push(below.saturating_sub(taken));
            taken = taken.max(below);
        }
        if rows.contains(&0) {
            over.bare = true;
            return None;
        }
        self.gap(above);
        let over = self.over.last_mut()?;
        over.taken = taken;
        over.ruled += 1;
        over.bare = false;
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
            trim(&mut items, false);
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
                            // On top of what makes a horizontal space.
                            run.format.tracking = Some(run.format.tracking.unwrap_or(0) + tighter);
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
                format.label_tab = None;
                format.text_tab = None;
                format.first_line = format.first_line.map(|_| 0);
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
        let Some(over) = self.over.last_mut() else {
            return;
        };
        let height = twips(over.step).saturating_mul(rows);
        // Word sets a formula lower than Folio may, down to the rule: it
        // stands a point clear of it, which Word adds to the line (#1768).
        let formula = |item: &Item| match item {
            Item::Styled { math, .. } => math.is_some(),
            Item::Inline(inline) => matches!(inline, Inline::Math(_)),
            _ => false,
        };
        let space = u32::from(over.rule.is_some() && items.iter().any(formula));
        let line = above_rule(height.saturating_sub(space * 20), lines, over.rule);
        // Two such lines differ in the space between them, as Word would
        // add it below the rule too between two that say the same.
        let between = space.saturating_sub(over.between);
        // Word cuts off what does not fit a line of exact height: one with
        // a formula, which it sets a little taller than Folio may, or a
        // picture, which it sets on the baseline, grows.
        let tall = |item: &Item| match item {
            Item::Styled { math, .. } => math.is_some(),
            Item::Inline(inline) => matches!(
                inline,
                Inline::Math(_)
                    | Inline::Picture(_)
                    | Inline::FormattedPicture(..)
                    | Inline::Drawing(_)
            ),
            Item::Laid { .. } | Item::Native(_) | Item::Missing(..) | Item::Slide { .. } => true,
            _ => false,
        };
        match items.iter().any(tall) {
            true => format.line = Some(LineHeight::AtLeast(line)),
            false => format.line_exact = Some(line),
        }
        over.between = between;
        format.border_bottom = over.rule.map(|border| Rule {
            border,
            space,
            between,
        });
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
        let Some(index) = self.overlaid(Span::detached(), 0, Some(location)) else {
            return;
        };
        let Some(over) = self.over.last_mut() else {
            return;
        };
        over.next = index + 1;
        let laid = &over.space.over[index];
        over.ruled += 1;
        over.bare = false;
        // Up to the line the text after it stands on, or those left empty,
        // though it may reach a little below the one before.
        let after = over.space.over.get(over.next).map(|next| {
            let first = next.lines.as_ref()?.lines.first()?;
            let foot = next.top + first.baseline + first.descent;
            Some(whole(foot, over.step).saturating_sub(1))
        });
        let left = whole(over.space.height + over.step * REACH, over.step);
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
        let mut left = whole(over.space.height + over.step * REACH, over.step);
        // Those that a block in it leaves empty below the last of what it
        // holds are not among them.
        if let Some(last) = over.space.over.last()
            && over.next == over.space.over.len()
            && !over.bare
        {
            // A formula may reach a little below its last line, as where it
            // is written.
            let below = match last.lines.is_none() && last.location != Location::DETACHED {
                true => REACH,
                false => FUZZ,
            };
            let lines = (last.end.to_pt() / over.step.to_pt() - below)
                .ceil()
                .max(0.0) as u32;
            left += lines
                .max(over.count.saturating_sub(left))
                .saturating_sub(over.taken);
        }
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
/// follow the last of them in one frame; there may be no `rest` of it.
/// Returns whether they are framed: Word frames no table.
pub(super) fn join(
    drafts: &mut [Draft],
    body: &[usize],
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
        draft.format.borders = draft.format.borders.or(borders);
        draft.format.shading = draft.format.shading.or(shading);
    }
    true
}

impl Cx<'_> {
    /// Whether Word would draw the frame of `block`, an answer over a space
    /// without lines, in pieces: it joins the frames only of paragraphs
    /// with the same indents, draws that of a display formula as wide as the
    /// column, frames no table, and draws the top of one around text below
    /// the leading of its first line, off a grid behind it. Such a block is
    /// a one-cell table.
    pub(super) fn frames_apart(&self, block: &TextBlock) -> bool {
        let boxed = super::body::block_box(self.props, block);
        let framed = boxed.border != Default::default() || boxed.background.is_some();
        // A template that is written as a picture or as tables is.
        let text = matches!(
            self.mapping(&block.location),
            None | Some(Mapping::Text)
                | Some(Mapping::Template(
                    ExportClass::Block | ExportClass::HeaderBody | ExportClass::Grid
                ))
        ) && !super::templates::nested(block, block.span, false);
        boxed.overlay
            && boxed.rules.is_none()
            && framed
            && text
            && !self.note_style
            // A margin note that holds a table is no text box.
            && !self.enclosing.iter().any(|b| super::notes::is_margin_note(b))
            && super::templates::template_header(block).is_none_or(|h| h.children.is_empty())
            // Around text, Word draws a frame closer than the grid behind it,
            // but not around the room `align-content` leaves above it.
            && (self.indents(block)
                || self.backgrounds.contains(&block.location)
                    && !block.children.is_empty()
                    && self.room_around(block).is_none_or(|(above, _)| above == 0))
    }

    /// Makes the column as wide as the box layout gives `block` on the page
    /// where it starts, for the table that frames it, and returns how far
    /// from the start of the body it stands, in twentieths of a point; none
    /// where layout's box does not say.
    pub(super) fn frame_box(&mut self, block: &TextBlock) -> Option<u32> {
        let settled = folio_core::pipeline::settle(self.db, self.build).clone();
        let pass = self.build.pass_of(self.db, settled);
        let pages = folio_core::layout::pages(self.db, pass).as_ref()?;
        let wanted = std::iter::once(block.location).collect();
        let places = super::drawing::places(pages, &wanted);
        let place = places.get(&block.location)?;
        // Word's indents are from the sides of a cell or a column, which
        // layout's box does not tell: only a `width` narrows it there.
        let body = self.in_body(block);
        let width = block.style.value(self.props, self.props.builtin("width"));
        if !body && matches!(width, None | Some(Value::Auto)) {
            return None;
        }
        self.width = place.size.width.min(self.width).max(Abs::pt(1.0));
        Some(match body {
            true => twips(place.at.x),
            false => twips(self.place.edge().0),
        })
    }

    /// Whether anything in `block` is a table, indented or a display
    /// formula, `block` itself among them.
    fn indents(&self, block: &TextBlock) -> bool {
        let formula = |m: &TextMath| m.display && m.location == block.location;
        self.collected.maths.iter().any(formula)
            || block.children.iter().any(|child| match child {
                TextFlow::Paragraph(_) => false,
                TextFlow::Block(child) => {
                    let inset = super::body::block_box(self.props, child).inset();
                    child.table.is_some()
                        || inset.left > Abs::zero()
                        || inset.right > Abs::zero()
                        || super::numbering::is_item(self, child)
                        || self.indents(child)
                }
            })
    }
}

/// The space that the box of `block` holds below its last line, where its
/// padding or border keeps it inside, which [`join`] drops.
pub(super) fn edge_space(props: &Properties, block: &TextBlock) -> Abs {
    if super::body::block_box(props, block).inset().bottom <= Abs::zero() {
        return Abs::zero();
    }
    let (mut space, mut at) = (Abs::zero(), block);
    while let Some(TextFlow::Block(child)) = at.children.last() {
        let boxed = super::body::block_box(props, child);
        space = space.max(boxed.space_after);
        if boxed.inset().bottom > Abs::zero() {
            break;
        }
        at = child;
    }
    space
}
