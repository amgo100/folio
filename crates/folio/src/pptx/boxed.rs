//! Boxes inside a shape's text (SPEC §5.3, #1689, #2061): what a template's
//! `box(..)`, `stack(..)` or row, or an element in it, draws behind its own
//! text in the header or the body of a grouped element, or in a cell of a
//! template's grid. PowerPoint has no box around part of a text, so each is
//! a shape where layout sets it, and the text is divided into the pieces
//! that stand in them, between them and below them, each a text box.

use folio_ooxml::deck::Panel;

use super::*;

/// A block on the way from an element or a cell down to one inside it: its
/// location, and how many boxes of that location stand before it in the
/// block around it, as the parts of an element share its location.
pub(super) type Step = (Location, usize);

/// Tells the blocks of a text apart while it is written: a block's
/// address, as the nodes of a template can share location and part.
pub(super) type BlockId = usize;

/// What tells `block` apart from the others of its text.
pub(super) fn block_id(block: &TextBlock) -> BlockId {
    std::ptr::from_ref(block).addr()
}

/// Where a block starts or ends in a text.
#[derive(Debug, Copy, Clone)]
pub(super) enum Mark {
    Start(BlockId),
    End(BlockId),
}

/// A block inside a text that stands by itself there: one that draws a box
/// or, with a bare look, keeps the space of one while it is hidden, pads its
/// text, or is a row, whose cells are texts of their own.
#[derive(Debug, Clone)]
pub(super) struct InnerBox {
    /// The way down to the block from the text's own ([`nested_box`]).
    pub(super) path: Vec<Step>,
    pub(super) look: Look,
    pub(super) block: BlockId,
    /// Whether the text is divided for it, not only where it is for others.
    pub(super) divides: bool,
}

/// How far apart two places are at most that rounding parts, in EMU: a tenth
/// of a point.
const EMU_ROUNDING: i64 = 1_270;

/// Leaves no boxes where a text has only rows, which need none apart.
pub(super) fn divided(inner: &mut Vec<InnerBox>) {
    if !inner.iter().any(|inner| inner.divides) {
        inner.clear();
    }
}

/// The boxes of a text that layout has a place for, and where.
pub(super) struct Laid(Vec<(InnerBox, Frame)>);

impl Laid {
    /// Those of `inner` that `found` has a frame for.
    pub(super) fn new(inner: Vec<InnerBox>, found: impl Fn(&[Step]) -> Option<Frame>) -> Self {
        let found = |inner: InnerBox| found(&inner.path).map(|at| (inner, at));
        Self(inner.into_iter().filter_map(found).collect())
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The panels of the boxes, without their text.
    pub(super) fn boxes(&self, lines: &mut Vec<folio_ooxml::deck::Line>) -> Vec<Panel> {
        let drawn = self.0.iter().filter(|(inner, _)| inner.look.draws());
        drawn
            .map(|(inner, at)| inner.look.panel(*at, None, TextBody::default(), lines))
            .collect()
    }

    /// The panels of a text's `pieces`: the text of a box inside the box's
    /// padding, that below a box from the box's foot, and what stands in
    /// none in the text's `own` frame and look; each from where its first
    /// line stands on layout's baseline, where that is known.
    pub(super) fn texts(
        &self,
        pieces: Vec<TextPiece>,
        own: &(Frame, Look),
        lines: &mut Vec<folio_ooxml::deck::Line>,
    ) -> Vec<Panel> {
        let mut out = Vec::new();
        for mut piece in pieces {
            if piece.text.paragraphs.is_empty() {
                continue;
            }
            let (mut at, mut look) = match piece.inside.and_then(|i| self.0.get(i)) {
                Some((inner, at)) => (*at, inner.look.bare()),
                None => (own.0, own.1.bare()),
            };
            // The marker of an item that the box starts hangs out of the box,
            // so its text starts that much before it.
            let past = |p: &Paragraph| p.hang.map(|(start, gutter)| gutter - start);
            let hangs = piece.text.paragraphs.iter().filter_map(past).max();
            let hangs = hangs.filter(|by| *by > 0 && piece.inside.is_some());
            if let Some(by) = hangs {
                (at.x, at.width) = (at.x - by, at.width + by);
                for paragraph in &mut piece.text.paragraphs {
                    paragraph.inset.0 += by;
                }
            }
            let below = piece.below.and_then(|i| self.0.get(i));
            // Where nothing says where its first line is, it starts as layout
            // starts a text: at the box's foot, or inside the padding. What
            // says it is higher than its box allows means a text before it,
            // of the same element.
            let start = below.map_or(at.y + look.padding[1], |(_, at)| at.y + at.height);
            let start = start + piece.lift.1;
            let least = below.map_or(at.y + piece.lift.0, |_| start);
            let known = (piece.top).filter(|top| *top >= least - EMU_ROUNDING);
            let top = known.unwrap_or(start);
            let top = Some(top).filter(|top| *top < at.y + at.height);
            // A line that just fits its box takes the room it lacks in
            // PowerPoint from the padding, and past that from beside the
            // box, on the side it does not stand at (D-1890-1).
            if piece.lacks > 0
                && let Some(open) = grid::open_sides(&piece.text)
            {
                let sides = (look.padding[0], look.padding[2]);
                let (sides, rest) = grid::give(piece.lacks, open, sides);
                (look.padding[0], look.padding[2]) = sides;
                at.width += rest;
                at.x -= match open {
                    (true, true) => rest / 2,
                    (true, false) => rest,
                    _ => 0,
                };
            }
            out.push(look.panel(at, top.map(|top| top - at.y), piece.text, lines));
        }
        out
    }

    /// The panels of a text with boxes in it: its own box, of `look` at
    /// `frame`, the boxes, then its text and its cells', each cell's where
    /// `found` has it. The text starts below `foot` where that is given,
    /// the foot of the header above it.
    pub(super) fn panels(
        &self,
        look: &Look,
        frame: Frame,
        foot: Option<i64>,
        (text, cells): (BoxedText, Vec<RowCell>),
        found: impl Fn(&[Step]) -> Option<Frame>,
        lines: &mut Vec<folio_ooxml::deck::Line>,
    ) -> Vec<Panel> {
        let own = look.panel(frame, None, TextBody::default(), lines);
        let shows = own.fill.is_some() || own.outline.is_some();
        let mut panels: Vec<Panel> = shows.then_some(own).into_iter().collect();
        panels.extend(self.boxes(lines));
        let own = (frame, look.bare());
        let number = |block| self.number(block);
        let mut pieces = text.pieces(number);
        if let Some(first) = pieces.first_mut().filter(|p| p.inside.is_none()) {
            first.top = first.top.or(foot.map(|foot| foot + first.lift.1));
        }
        panels.extend(self.texts(pieces, &own, lines));
        // Each cell's text in the cell; where layout has no box for the
        // cell, in the whole.
        for cell in cells {
            let own = match found(&cell.path) {
                Some(at) => (at, Look::default()),
                None => own.clone(),
            };
            panels.extend(self.texts(cell.text.pieces(number), &own, lines));
        }
        panels
    }

    /// The number of a block's box, if it has a place.
    pub(super) fn number(&self, block: BlockId) -> Option<usize> {
        self.0.iter().position(|(inner, _)| inner.block == block)
    }
}

/// A text with boxes in it.
#[derive(Default)]
pub(super) struct BoxedText {
    pub(super) body: TextBody,
    /// Where its blocks start and end, in order, each with how many
    /// paragraphs stand before it.
    pub(super) marks: Vec<(usize, Mark)>,
    /// The block each of its paragraphs is the content of.
    pub(super) owners: Vec<Location>,
    /// Where each paragraph starts down the slide for its first line to
    /// stand on layout's baseline, and how much room its lines lack in
    /// PowerPoint to stay whole, once layout is known ([`Self::settle`]).
    pub(super) tops: Vec<Option<i64>>,
    pub(super) lacks: Vec<i64>,
    /// How far below where layout starts its line each paragraph starts in
    /// PowerPoint for that, where the line's own place is not known: at the
    /// top of a page, and elsewhere ([`Measured::lift`]).
    pub(super) lifts: Vec<(i64, i64)>,
}

/// A piece of a [`BoxedText`].
pub(super) struct TextPiece {
    pub(super) text: TextBody,
    /// The innermost box it stands in, by its number.
    pub(super) inside: Option<usize>,
    /// The box in there that it stands below.
    pub(super) below: Option<usize>,
    /// Where it starts down the slide, and the room its lines lack.
    pub(super) top: Option<i64>,
    pub(super) lacks: i64,
    pub(super) lift: (i64, i64),
}

/// A cell of a row in a text, which is a text of its own.
pub(super) struct RowCell {
    pub(super) block: BlockId,
    /// The way down to it, as a box's.
    pub(super) path: Vec<Step>,
    pub(super) text: BoxedText,
    /// How many paragraphs of the text stand before its row.
    pub(super) before: usize,
}

impl BoxedText {
    /// The blocks that hold its text and that of the `cells` of its rows.
    pub(super) fn all_owners<'t>(
        &'t self,
        cells: &'t [RowCell],
    ) -> impl Iterator<Item = Location> + 't {
        let cells = cells.iter().flat_map(|cell| &cell.text.owners);
        self.owners.iter().chain(cells).copied()
    }

    /// Finds where its first `until` paragraphs start, after those it has:
    /// layout says where the first line of a block stands, which the parts
    /// of a template can share, so only the first text of a block has its
    /// place (`seen`). On `page`, where that is given.
    fn settle_to(
        &mut self,
        until: usize,
        measured: Measured<'_>,
        page: Option<usize>,
        scale: (f64, f64),
        seen: &mut HashSet<Location>,
    ) {
        if self.owners.len() != self.body.paragraphs.len() {
            return;
        }
        for i in self.tops.len()..until.min(self.owners.len()) {
            let owner = self.owners[i];
            let line = measured.on_first_line(owner);
            let line = line.filter(|(at, ..)| page.is_none_or(|page| *at == page));
            let top = line.map(|(_, top, _)| (top as f64 * scale.1).round() as i64);
            self.tops.push(top.filter(|_| seen.insert(owner)));
            let lift = measured.lift(owner).unwrap_or((0, 0));
            let scaled = |lift: i64| (lift as f64 * scale.1).round() as i64;
            self.lifts.push((scaled(lift.0), scaled(lift.1)));
            let whole = measured.whole(&[owner]);
            // PowerPoint does not scale text with its slide.
            let lacks = whole.map(|w| emu(w.text + w.wants) - emu(w.slot * scale.0));
            self.lacks.push(lacks.unwrap_or(0));
            let paragraph = &mut self.body.paragraphs[i];
            paragraph.line_percent = measured.line_percent(owner).filter(|p| *p != SINGLE);
        }
        // The space layout keeps between them.
        let spaces = natural_spaces(
            &self.owners,
            &[],
            measured.extents,
            measured.leadings,
            measured.line_sets,
        );
        for (i, paragraph) in self.body.paragraphs.iter_mut().enumerate() {
            let owner = self.owners[i];
            if let Some((_, space)) = spaces.iter().find(|(l, _)| *l == owner)
                && !self.owners[..i].contains(&owner)
                && *space > 0
            {
                paragraph.own_space = Some(rounded_space(*space, scale));
            }
        }
    }

    /// Finds where its paragraphs and those of the `cells` of its rows
    /// start, in the order they are written ([`Self::settle_to`]).
    pub(super) fn settle(
        &mut self,
        cells: &mut [RowCell],
        measured: Measured<'_>,
        page: Option<usize>,
        scale: (f64, f64),
        seen: &mut HashSet<Location>,
    ) {
        for cell in cells {
            self.settle_to(cell.before, measured, page, scale, seen);
            (cell.text).settle_to(usize::MAX, measured, page, scale, seen);
        }
        self.settle_to(usize::MAX, measured, page, scale, seen);
    }

    /// The text in the pieces that the boxes in it divide it into; `boxed`
    /// gives the number of a block's box, if it has one.
    pub(super) fn pieces(self, boxed: impl Fn(BlockId) -> Option<usize>) -> Vec<TextPiece> {
        let (tops, lacks, lifts) = (self.tops, self.lacks, self.lifts);
        let piece = |mut text: TextBody, from: usize, inside, below| {
            let most = lacks.iter().skip(from).take(text.paragraphs.len());
            // Its first line stands where the piece starts.
            if let Some(first) = text.paragraphs.first_mut() {
                first.own_space = None;
            }
            TextPiece {
                inside,
                below,
                top: tops.get(from).copied().flatten(),
                lacks: most.copied().max().unwrap_or(0),
                lift: lifts.get(from).copied().unwrap_or((0, 0)),
                text,
            }
        };
        let mut text = self.body;
        let mut pieces = Vec::new();
        let mut around = Vec::new();
        let mut below = None;
        let mut before = 0;
        for (at, mark) in self.marks {
            let (Mark::Start(block) | Mark::End(block)) = mark;
            let Some(number) = boxed(block) else {
                continue;
            };
            let rest =
                (text.paragraphs).split_off(at.saturating_sub(before).min(text.paragraphs.len()));
            let rest = TextBody {
                paragraphs: rest,
                ..text.clone()
            };
            let own = std::mem::replace(&mut text, rest);
            pieces.push(piece(own, before, around.last().copied(), below));
            before = at;
            below = match mark {
                Mark::Start(_) => {
                    around.push(number);
                    None
                }
                Mark::End(_) => {
                    around.pop();
                    Some(number)
                }
            };
        }
        pieces.push(piece(text, before, None, below));
        if pieces.len() > 1 {
            pieces.retain(|piece| !piece.text.paragraphs.is_empty());
        }
        pieces
    }
}
