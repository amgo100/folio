//! The floats of the body (SPEC §11.2): text boxes anchored where layout
//! places them ([`super::drawing`] notes them as the walk meets them), and
//! the breaks that clear blocks below `wrap` floats.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use folio_component::{Abs, Location, Point};
use folio_core::layout::{BesideLine, Pages};
use folio_ooxml::docx::drawing::{
    Anchored, Distance, Floated, PosAlign, Position, Relative, Wrap, WrapText,
};
use folio_ooxml::docx::{Block, Dotx, Inline, Paragraph, ParagraphFormat, ParagraphStyle};

use crate::office_shapes::emu;

use super::body::{InColumn, LOW, in_effect, is_mark, low, space_after};
use super::drawing::{self, Float, FloatKind, Floats, Place, Side};
use super::styles::{self, twips};
use super::{Cx, backdrop, tables};

/// Puts a paragraph of a break that clears anchored drawings before each
/// block layout clears below a `wrap` float (#1066), so Word sets the block
/// below the float too. Where layout sets the block on a `wrap` float's
/// page, below the float's top, it may have met the float. The paragraph
/// is a point high: its empty first line stands beside the float, and its
/// second, after the break, below it, where Word sets the block after it.
/// Where no float stands beside it, it adds two points. It keeps with the
/// block and takes the block's page break, so that it starts the page the
/// block starts. A paragraph of its own, not a break in the block's first
/// paragraph: a heading's list number, a display's `m:oMathPara` and a
/// table take none before them.
pub(super) fn clear_wraps(cx: &mut Cx<'_>, floats: &Floats, pages: &Pages, body: &mut Vec<Block>) {
    if floats.clearing.is_empty() {
        return;
    }
    let wraps: Vec<Location> = floats
        .list
        .iter()
        .filter(|f| matches!(f.kind, FloatKind::Wrap { .. }))
        .map(|f| f.location)
        .collect();
    if wraps.is_empty() {
        return;
    }
    let mut wanted: HashSet<Location> = wraps.iter().copied().collect();
    wanted.extend(floats.clearing.iter().map(|(_, l)| *l));
    let places = drawing::places(pages, &wanted);
    for (draft, location) in &floats.clearing {
        let Some(block) = places.get(location) else {
            continue;
        };
        let met = wraps
            .iter()
            .filter_map(|w| places.get(w))
            .any(|float| float.page == block.page && block.at.y >= float.at.y);
        if !met {
            continue;
        }
        let Some(&at) = cx.sections.block_of.get(*draft) else {
            continue;
        };
        let Some(first) = body.get_mut(at) else {
            continue;
        };
        let mut clear = low(false);
        clear.format.keep_next = Some(true);
        clear.content.push(Inline::ClearBreak);
        // The page break the block starts with, a table's paragraph of its
        // own for it included, is the paragraph's.
        if let Block::Paragraph(paragraph) = first
            && paragraph.format.page_break_before == Some(true)
        {
            paragraph.format.page_break_before = Some(false);
            clear.format.page_break_before = Some(true);
        }
        body.insert(at, Block::Paragraph(clear));
        // The draft's blocks start with it, and those of later drafts
        // move down one: a range of drafts before it ends before it.
        for (index, of) in cx.sections.block_of.iter_mut().enumerate().skip(*draft) {
            if index != *draft && *of >= at {
                *of += 1;
            }
        }
    }
}

/// A float anchored where layout places it.
struct Anchor {
    /// The blocks of the body it holds.
    blocks: Range<usize>,
    /// The block of the body whose paragraph anchors it, or, where it has
    /// a paragraph of its own, the block before which that paragraph
    /// stands.
    at: usize,
    own: Option<Own>,
    /// The space its paragraph keeps after it, where it is a rounded block's
    /// own, in twentieths of a point.
    after: u32,
    drawing: Anchored,
}

/// Why a float is anchored in a paragraph of its own.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
enum Own {
    /// It is on a page of floats, this one, which starts a page.
    Page(usize),
    /// No paragraph of the body can anchor it: the float whose blocks
    /// start at this one.
    Alone(usize),
}

/// How a float's text box stands on its page and in the text.
struct Standing {
    horizontal: Position,
    vertical: Position,
    wrap: Wrap,
    distance: Distance,
}

/// The line of its own paragraph a `wrap` float is level with (SPEC §7.7).
struct Level<'f> {
    line: &'f BesideLine,
    /// The block of the body that is the paragraph.
    block: usize,
    /// How far the float stands below the top of the line Word sets it from,
    /// and below that of the line it is level with; `None` where it stands
    /// at the paragraph's top.
    offset: Option<(Abs, Abs)>,
}

/// The draft that anchors a float.
struct Spot {
    /// The draft, one past the body's last for its end; `None` where no
    /// paragraph can anchor the float.
    draft: Option<usize>,
    /// The first draft after the float that can anchor it.
    after: Option<usize>,
    /// Whether the float is on a page of floats.
    alone: bool,
    /// Whether no paragraph starts on its page or after it, while its
    /// nearest stands on another page: it is anchored after the body.
    last: bool,
}

/// Anchors the floats Word gets as anchored text boxes (SPEC §11.2):
/// those that layout places out of the flow, and `wrap` floats. Each is
/// anchored at the paragraph after it, or, where that paragraph starts on
/// another page than the float is placed on, at the first paragraph that
/// starts on its page or after it, so that Word sets it on the page Folio
/// does where Word breaks pages as Folio does. A `wrap` float that layout
/// sets beside the paragraph it is written in or before is anchored in that
/// paragraph, at its start or, level with the line it is written in, at its
/// place in the text ([`drawing::line_mark`]), as far from that line as
/// layout sets it (D-1778-2). A float out of the flow
/// stands where layout sets it from the top-left corner of the margins, a
/// float on a page of floats at the top of a page of its own; a `wrap`
/// float stands against its side, the text beside it. The blocks of the body
/// each draft starts at ([`super::sections`]) are moved with the blocks.
pub(super) fn anchor_floats(
    cx: &mut Cx<'_>,
    floats: &Floats,
    pages: &Pages,
    styles: &[ParagraphStyle],
    template: Option<&Dotx>,
    body: &mut Vec<Block>,
) {
    if floats.list.is_empty() {
        return;
    }
    let anchoring = Anchoring::new(cx, floats, pages, styles, template, body);
    let anchors: Vec<Anchor> = (anchoring.chosen.iter())
        .map(|(float, place)| anchoring.anchor(float, place))
        .collect();
    // Where the body ends and its furniture starts: no page of floats passes
    // its page break on to a header or footer.
    let furniture = anchoring.block(anchoring.count);
    let moved = move_into_boxes(cx, &anchors, styles, furniture, body);
    for block in &mut cx.sections.block_of {
        *block = moved.get(*block).copied().unwrap_or(body.len());
    }
}

/// What anchoring the floats of a body reads of it and of layout's pages.
struct Anchoring<'f, 'a> {
    cx: &'f Cx<'a>,
    floats: &'f Floats,
    pages: &'f Pages,
    styles: &'f [ParagraphStyle],
    template: Option<&'f Dotx>,
    body: &'f [Block],
    /// How many drafts the body made: a float is never anchored in
    /// furniture, whose drafts are after them.
    count: usize,
    /// Where layout places the floats, and the column sets rounded blocks
    /// stand in.
    places: HashMap<Location, Place>,
    /// The floats out of the flow by [`drawing::out_of_flow`], where layout
    /// places them and they write something.
    chosen: Vec<(&'f Float, Place)>,
    /// The page each paragraph of the text stage starts on.
    starts: HashMap<usize, usize>,
    /// The first draft of each paragraph of the text stage, as written.
    draft_of: HashMap<usize, usize>,
    /// The entries of a table of contents, which Word writes again (#108).
    entries: HashSet<usize>,
    /// The top of the floats on each page of floats.
    tops: HashMap<usize, Abs>,
    /// Where each rounded block's boxes stand in the body: the first block
    /// its header's or its own drafts made ([`super::rounded`]).
    framed_at: HashMap<Location, usize>,
    /// The floats out of the flow, whose own distances Word keeps.
    outside: HashSet<Location>,
    /// Whether the margins mirror. Word swaps its outside and inside on
    /// every second page, whether they do or not; Folio's are the right and
    /// the left where they do not.
    mirrored: bool,
}

/// Whether a float is one of a rounded block's boxes.
fn is_rounded(float: &Float) -> bool {
    matches!(float.kind, FloatKind::Framed { .. } | FloatKind::Tab { .. })
}

/// Whether a block is the break that clears another below a `wrap` float
/// ([`clear_wraps`]).
fn is_clear(block: Option<&Block>) -> bool {
    matches!(block, Some(Block::Paragraph(p))
        if matches!(p.content.as_slice(), [Inline::ClearBreak]))
}

/// The instance a drawing shows.
fn whose(cx: &Cx<'_>, drawing: &Anchored) -> Location {
    cx.provenance[drawing.provenance.0 as usize].1
}

impl<'f, 'a> Anchoring<'f, 'a> {
    fn new(
        cx: &'f Cx<'a>,
        floats: &'f Floats,
        pages: &'f Pages,
        styles: &'f [ParagraphStyle],
        template: Option<&'f Dotx>,
        body: &'f [Block],
    ) -> Self {
        let drafts = cx.sections.block_of.len();
        let sets = floats.list.iter().filter_map(|f| match f.kind {
            FloatKind::Framed { column, .. } => column?.set.map(|(set, _)| set),
            _ => None,
        });
        let locations: HashSet<Location> = (floats.list.iter().map(|f| f.location))
            .chain(sets)
            .collect();
        let mut written: Vec<(usize, usize)> =
            floats.paragraphs.iter().map(|(d, p)| (*d, *p)).collect();
        written.sort_unstable();
        let mut draft_of: HashMap<usize, usize> = HashMap::new();
        for (draft, paragraph) in written {
            draft_of.entry(paragraph).or_insert(draft);
        }
        let mut anchoring = Self {
            cx,
            floats,
            pages,
            styles,
            template,
            body,
            count: floats.body.unwrap_or(drafts).min(drafts),
            places: drawing::places(pages, &locations),
            chosen: Vec::new(),
            starts: drawing::starts(pages),
            draft_of,
            entries: super::fields::entries(cx),
            tops: HashMap::new(),
            framed_at: HashMap::new(),
            outside: HashSet::new(),
            mirrored: super::notes::mirrored(cx),
        };
        anchoring.choose();
        anchoring
    }

    /// Chooses the floats to anchor, and notes where the pages of floats
    /// and the rounded blocks among them start.
    fn choose(&mut self) {
        for float in &self.floats.list {
            let Some(&place) = self.places.get(&float.location) else {
                continue;
            };
            let blocks = self.blocks_of(float.drafts.clone());
            if blocks.is_empty() {
                continue;
            }
            if self.is_page_of_floats(&place) {
                let top = self.tops.entry(place.page).or_insert(place.at.y);
                *top = (*top).min(place.at.y);
            }
            if is_rounded(float) {
                let clears = is_clear(self.body.get(blocks.start));
                let start = blocks.start + usize::from(clears);
                let at = self.framed_at.entry(float.location).or_insert(start);
                *at = (*at).min(start);
            } else {
                self.outside.insert(float.location);
            }
            self.chosen.push((float, place));
        }
    }

    /// The first block of the body that `draft` made.
    fn block(&self, draft: usize) -> usize {
        (self.cx.sections.block_of.get(draft).copied()).unwrap_or(self.body.len())
    }

    /// The blocks of the body that drafts `range` made.
    fn blocks_of(&self, range: Range<usize>) -> Range<usize> {
        let start = self.block(range.start);
        start..self.block(range.end).max(start)
    }

    /// Whether a float stands on a page of floats.
    fn is_page_of_floats(&self, place: &Place) -> bool {
        self.pages.pages[place.page].lines.is_empty()
    }

    /// Whether a draft is part of an anchored float.
    fn floated(&self, draft: usize) -> bool {
        (self.chosen.iter()).any(|(f, _)| f.drafts.contains(&draft))
    }

    /// Whether a draft can anchor a float: one that starts a paragraph of
    /// the body, not a table's cell.
    fn candidate(&self, draft: usize) -> bool {
        !self.floated(draft)
            && !self.blocks_of(draft..draft + 1).is_empty()
            && !self.entries.contains(&draft)
            && matches!(self.body.get(self.block(draft)), Some(Block::Paragraph(_)))
    }

    /// The page a draft starts on: its paragraph's, or, for one that no
    /// paragraph made (a display formula, a space, a table), that of the
    /// nearest after it that one made, else before it.
    fn page_of(&self, draft: usize) -> Option<usize> {
        let known = |d: usize| {
            (self.floats.paragraphs.get(&d))
                .filter(|_| !self.floated(d))
                .and_then(|p| self.starts.get(p))
                .copied()
        };
        (draft..self.count)
            .find_map(known)
            .or_else(|| (0..draft).rev().find_map(known))
    }

    /// How far below the top of one of its lines in Word the baseline of a
    /// paragraph is, whose line has that ascent and descent, and how tall
    /// the line is: by the template's own defaults, or else Folio's.
    fn word_line(&self, paragraph: &Paragraph, ascent: Abs, descent: Abs) -> (Abs, Abs) {
        // What says a line's height says it whole.
        let spacing = |f: &ParagraphFormat| {
            (f.line_exact.is_some() || f.line.is_some()).then_some((f.line_exact, f.line))
        };
        let defaults = (self.template.is_none()).then_some(&self.cx.defaults.paragraph);
        let (exact, least) = backdrop::in_word(paragraph, self.styles, self.template, spacing)
            .or_else(|| defaults.and_then(spacing))
            .unwrap_or_default();
        drawing::word_line((ascent, descent), exact, least)
    }

    /// Where a float is anchored, with its blocks in its text box.
    fn anchor(&self, float: &Float, place: &Place) -> Anchor {
        let level = self.level(float);
        let spot = self.spot(float, place);
        let mut blocks = self.blocks_of(float.drafts.clone());
        // The break that clears it below a `wrap` float stays in the body,
        // above its box ([`clear_wraps`]).
        let framed_at = self.framed_at.get(&float.location).copied();
        if framed_at == Some(blocks.start + 1) {
            blocks.start += 1;
        }
        let mut content = self.body[blocks.clone()].to_vec();
        let mut size = place.size;
        let standing = match float.kind {
            FloatKind::Framed {
                lacking,
                open,
                column,
            } => {
                let (before, after) = self.widened(place, lacking, open, column);
                size.width = place.size.width + before + after;
                let above = self.above_own(float);
                Standing {
                    wrap: Wrap::TopAndBottom,
                    distance: Distance {
                        top: above,
                        ..Distance::default()
                    },
                    ..in_flow(place, Point::new(-before, Abs::zero()), above)
                }
            }
            FloatKind::Tab { at, size: own } => {
                size = own;
                in_flow(place, at, self.above_own(float))
            }
            FloatKind::Placed => self.placed(float, place),
            FloatKind::Wrap {
                side,
                both,
                gap,
                line,
            } => {
                let level = level.as_ref();
                let lifted = self.space_wrapped(float, place, blocks.start, &mut content);
                let vertical = self.wrap_height(place, &spot, level, line, lifted);
                self.wrapped(side, both, gap, level, vertical)
            }
        };
        // A rounded block's boxes in their own paragraph where it stands.
        let rounded = framed_at.filter(|_| is_rounded(float));
        let (at, own) = match (rounded, &level) {
            (Some(start), _) => (start, Some(Own::Alone(start))),
            (None, Some(level)) => (level.block, None),
            (None, None) => (
                self.block(spot.draft.unwrap_or(float.drafts.start)),
                match spot.draft {
                    _ if spot.alone => Some(Own::Page(place.page)),
                    Some(_) if !spot.last => None,
                    _ => Some(Own::Alone(blocks.start)),
                },
            ),
        };
        Anchor {
            blocks,
            at,
            own,
            after: match float.kind {
                FloatKind::Framed { .. } => after_box(float.space.1),
                _ => 0,
            },
            drawing: Anchored {
                content: Floated::TextBox(content),
                width: emu(size.width),
                height: emu(size.height),
                horizontal: standing.horizontal,
                vertical: standing.vertical,
                wrap: standing.wrap,
                distance: standing.distance,
                name: float.name.clone(),
                alt: String::new(),
                // A rounded block's tab stands over its box.
                overlap: rounded.is_some(),
                look: float.look.clone().filter(|_| rounded.is_some()),
                provenance: float.provenance,
            },
        }
    }

    /// The line of its own paragraph a `wrap` float is level with.
    fn level(&self, float: &Float) -> Option<Level<'f>> {
        let line = (self.cx.render.beside(float.location))
            .filter(|_| matches!(float.kind, FloatKind::Wrap { .. }))?;
        let mark = self.marked(float);
        let draft = || self.draft_of.get(&line.paragraph).copied();
        let block = mark.or_else(|| {
            draft()
                .filter(|&d| self.candidate(d))
                .map(|d| self.block(d))
        })?;
        let Block::Paragraph(paragraph) = &self.body[block] else {
            return None;
        };
        // Tight lines that grow in Word are as high as their font.
        let of = self.cx.collected.paragraphs.get(line.paragraph);
        let (ascent, descent) = of.map_or((line.ascent, line.descent), |of| {
            let own = styles::line_height(self.cx.props, &of.style, self.cx.faces);
            own.whole((line.ascent, line.descent))
        });
        let (baseline, height) = self.word_line(paragraph, ascent, descent);
        // Word sets it from where the line that anchors it stands before the
        // text wraps around it, and leaves it there when that moves the line:
        // from its own line, or, where that anchors it, its paragraph's first.
        let lines = match mark {
            Some(_) => line.pushed,
            None => line.line,
        };
        let above = height * lines as f64;
        // Where the paragraph found no room beside its floats and moved below
        // them, Word moves its lines too: the float stands at the paragraph's
        // top.
        let below = line.below < -Abs::pt(1.0);
        Some(Level {
            line,
            block,
            offset: (!below).then(|| (above + baseline + line.top, baseline + line.top)),
        })
    }

    /// The block of the body with the mark of a float in its text.
    fn marked(&self, float: &Float) -> Option<usize> {
        let marks = |i: &Inline| {
            matches!(i, Inline::Anchored(a)
                if is_mark(a) && whose(self.cx, a) == float.location)
        };
        self.body
            .iter()
            .position(|block| matches!(block, Block::Paragraph(p) if p.content.iter().any(marks)))
    }

    /// The draft that anchors a float: the first that can after it, or else
    /// the last before it, where that starts on the float's page.
    fn spot(&self, float: &Float, place: &Place) -> Spot {
        let after = (float.drafts.end..self.count).find(|&d| self.candidate(d));
        let before = || (0..float.drafts.start).rev().find(|&d| self.candidate(d));
        let default = after.or_else(before);
        // A page of floats is a page of its own in Word too, which the floats'
        // paragraph starts before the first paragraph after it.
        let alone = self.is_page_of_floats(place);
        if !alone && default.and_then(|d| self.page_of(d)) == Some(place.page) {
            return Spot {
                draft: default,
                after,
                alone,
                last: false,
            };
        }
        let found = self.pages.pages[place.page..]
            .iter()
            .flat_map(|page| page.lines.iter())
            .filter(|line| line.line == 0)
            .filter_map(|line| self.draft_of.get(&line.paragraph).copied())
            .find(|&d| self.candidate(d));
        // Where its nearest paragraph goes on past the float's page, that
        // paragraph stays its anchor: Word sets the float where it starts, the
        // nearest it can.
        let nearest = default
            .and_then(|d| self.floats.paragraphs.get(&d))
            .copied();
        let text_after = self.pages.pages[place.page + 1..]
            .iter()
            .flat_map(|page| page.lines.iter())
            .any(|line| Some(line.paragraph) == nearest);
        let last = !alone && found.is_none() && default.is_some() && !text_after;
        Spot {
            draft: match alone || last {
                true => Some(found.unwrap_or(self.count)),
                false => found.or(default),
            },
            after,
            alone,
            last,
        }
    }

    /// How a float at the top or foot of the body or on a page of floats
    /// stands: where layout sets it, from the margins.
    fn placed(&self, float: &Float, place: &Place) -> Standing {
        let top = (self.tops.get(&place.page).copied()).unwrap_or(Abs::zero());
        Standing {
            horizontal: Position::Offset(Relative::Margin, emu(place.at.x)),
            vertical: Position::Offset(Relative::Margin, emu((place.at.y - top).max(Abs::zero()))),
            wrap: Wrap::TopAndBottom,
            distance: Distance {
                top: emu(float.space.0),
                bottom: emu(float.space.1),
                ..Distance::default()
            },
        }
    }

    /// Sets the spaces of a `wrap` float's text box, whose blocks start at
    /// `start` of the body, and returns how far above the float's top the
    /// box starts.
    fn space_wrapped(
        &self,
        float: &Float,
        place: &Place,
        start: usize,
        content: &mut [Block],
    ) -> Abs {
        if float.framed {
            let spaces = |paragraph: &Paragraph| {
                let read = |get: fn(&ParagraphFormat) -> Option<u32>| {
                    backdrop::in_word(paragraph, self.styles, self.template, get).unwrap_or(0)
                };
                (read(|f| f.space_before), read(|f| f.space_after))
            };
            drawing::unspace_framed(float, content, &spaces);
            return Abs::zero();
        }
        let line = |p: &Paragraph, ascent, descent| self.word_line(p, ascent, descent);
        drawing::space_box(
            self.cx,
            self.pages,
            self.floats,
            (float, place),
            start,
            content,
            &line,
        )
    }

    /// How a `wrap` float stands down the page whose text box starts `lifted`
    /// above it: at its `level`, at the paragraph that anchors it or its line
    /// (`line`), or, where that is not beside it, where layout sets it on the
    /// page.
    fn wrap_height(
        &self,
        place: &Place,
        spot: &Spot,
        level: Option<&Level<'_>>,
        line: bool,
        lifted: Abs,
    ) -> Position {
        match level {
            Some(Level {
                offset: Some((offset, _)),
                ..
            }) => Position::Offset(Relative::Line, emu(*offset - lifted)),
            Some(_) => Position::Offset(Relative::Paragraph, emu(-lifted)),
            None if self.moved(place, spot) => {
                Position::Offset(Relative::Margin, emu(place.at.y.max(Abs::zero()) - lifted))
            }
            None if line => Position::Offset(Relative::Line, emu(-lifted)),
            None => Position::Offset(Relative::Paragraph, emu(-lifted)),
        }
    }

    /// How a `wrap` float stands at `vertical`: against its `side`, `gap`
    /// from the text beside it, on `both` sides or one.
    fn wrapped(
        &self,
        side: Side,
        both: bool,
        gap: Abs,
        level: Option<&Level<'_>>,
        vertical: Position,
    ) -> Standing {
        let (align, text) = match side {
            Side::Inner if !self.mirrored => (PosAlign::Left, WrapText::Right),
            Side::Outer if !self.mirrored => (PosAlign::Right, WrapText::Left),
            Side::Left => (PosAlign::Left, WrapText::Right),
            Side::Right => (PosAlign::Right, WrapText::Left),
            Side::Inner => (PosAlign::Inside, WrapText::Largest),
            Side::Outer => (PosAlign::Outside, WrapText::Largest),
        };
        // The lines of its paragraph above it keep the gap too, not the text
        // above the paragraph.
        let above = level
            .filter(|level| level.offset.is_some_and(|(_, own)| own < Abs::zero()))
            .map_or(Abs::zero(), |level| {
                level.line.below.max(Abs::zero()).min(gap)
            });
        Standing {
            horizontal: Position::Align(Relative::Margin, align),
            vertical,
            wrap: Wrap::Square(if both { WrapText::Both } else { text }),
            distance: Distance {
                top: emu(above),
                bottom: emu(gap),
                left: emu(gap),
                right: emu(gap),
            },
        }
    }

    /// Whether a `wrap` float level with no line of its own does not stand
    /// beside the paragraph after it: that does not anchor it, or starts on
    /// another page or below it, beside the end of the paragraph before.
    fn moved(&self, place: &Place, spot: &Spot) -> bool {
        if spot.draft != spot.after || spot.draft.and_then(|d| self.page_of(d)) != Some(place.page)
        {
            return true;
        }
        // A block cleared below it has a paragraph level with it.
        (spot.draft)
            .filter(|&d| !is_clear(self.body.get(self.block(d))))
            .and_then(|d| self.floats.paragraphs.get(&d))
            .and_then(|p| self.cx.collected.paragraphs.get(*p))
            .and_then(|p| {
                drawing::places(self.pages, &HashSet::from([p.location])).remove(&p.location)
            })
            .is_some_and(|p| p.page == place.page && place.at.y < p.at.y - Abs::pt(1.0))
    }

    /// How much wider a rounded block's box at `place` is before and after
    /// it, by the width it is `lacking` for its one line: from the body
    /// beside it, or from the column it stands in.
    fn widened(
        &self,
        place: &Place,
        lacking: Abs,
        open: (bool, bool),
        column: Option<InColumn>,
    ) -> (Abs, Abs) {
        let stands = match column {
            Some(column) => column.laid(place.at.x, &self.places),
            None => {
                let body = &self.pages.pages[place.page].master.body;
                Some((body.size.width, place.at.x))
            }
        };
        stands.map_or((Abs::zero(), Abs::zero()), |(width, x)| {
            let (before, after) = tables::take_beside(
                twips(lacking),
                open,
                twips(x.max(Abs::zero())),
                twips((width - x - place.size.width).max(Abs::zero())),
            );
            (styles::points(before), styles::points(after))
        })
    }

    /// How far a rounded block's box is below its own paragraph's top, in
    /// EMU, where it stands in the flow, its tab in it ([`super::rounded`]):
    /// what follows it moves down as Word grows it, and it moves with what
    /// stands before it (#1727). The paragraph's one line goes below the
    /// box, whose distance above leaves it no room there: the distance is
    /// the offset, as one larger would move the text above the box.
    fn above_own(&self, float: &Float) -> i64 {
        let block = self.chosen.iter().find(|(f, _)| {
            f.location == float.location && matches!(f.kind, FloatKind::Framed { .. })
        });
        (self.framed_at.get(&float.location).zip(block)).map_or(0, |(&start, (block, _))| {
            // Its box and its tab share one place, their element's.
            let place = &self.places[&float.location];
            i64::from(self.above_box(block, place, start)) * TWIP
        })
    }

    /// The space above a rounded block's box, whose first block is `start`,
    /// in twentieths of a point: what its own space before has more than
    /// the block before keeps after it, the larger of the two between them,
    /// as Folio collapses them (#1727). Nothing at the top of a page, where
    /// Folio drops it.
    fn above_box(&self, float: &Float, place: &Place, start: usize) -> u32 {
        if place.at.y <= Abs::pt(0.01) {
            return 0;
        }
        let mut at = start;
        // Word's distance from what stands above, by which Folio's layout sets
        // the box: a table's space after it, that of the blocks around the box
        // and the room a baseline grid adds count in it.
        let page = &self.pages.pages[place.page];
        let mut laid = drawing::above(page, float.location, place, &self.outside);
        let before = loop {
            let Some(index) = at.checked_sub(1) else {
                break 0;
            };
            // Its own first block may be the break above it.
            let mut others = (self.chosen.iter()).filter(|(f, _)| f.location != float.location);
            let inside = others.find_map(|(f, _)| {
                let blocks = self.blocks_of(f.drafts.clone());
                blocks.contains(&index).then_some((f, blocks.start))
            });
            match inside {
                Some((f, _)) if matches!(f.kind, FloatKind::Framed { .. }) => {
                    // As its own paragraph keeps it.
                    break LOW + after_box(f.space.1);
                }
                // One that left the flow, before what stands before it.
                Some((_, first)) => {
                    at = first;
                    laid = None;
                }
                None => {
                    break match &self.body[index] {
                        Block::Paragraph(paragraph) => space_after(paragraph, self.styles),
                        Block::Table(_) => 0,
                    };
                }
            }
        };
        let gap = laid.unwrap_or(float.space.0).max(Abs::zero());
        twips(gap).saturating_sub(before)
    }
}

/// The space the paragraph of a rounded block's boxes keeps after them, less
/// the point it is high.
fn after_box(space: Abs) -> u32 {
    twips(space).saturating_sub(LOW)
}

/// How a box of a rounded block stands, `at` in the block's own box, which
/// layout sets at `place` and Word `above` its paragraph's top, in front of
/// the text.
fn in_flow(place: &Place, at: Point, above: i64) -> Standing {
    Standing {
        horizontal: Position::Offset(Relative::Margin, emu(place.at.x + at.x)),
        vertical: Position::Offset(Relative::Paragraph, above + emu(at.y)),
        wrap: Wrap::Front,
        distance: Distance::default(),
    }
}

/// Makes the body again, whose furniture starts at the block `furniture`,
/// with the floats' blocks in their text boxes, and returns where each
/// block, and the body's end, went.
fn move_into_boxes(
    cx: &Cx<'_>,
    anchors: &[Anchor],
    styles: &[ParagraphStyle],
    furniture: usize,
    body: &mut Vec<Block>,
) -> Vec<usize> {
    let breaks =
        |p: &Paragraph| in_effect(p, styles, |format| format.page_break_before) == Some(true);
    let old = std::mem::take(body);
    let mut moved = Vec::with_capacity(old.len() + 1);
    // A page break of a paragraph moved into a text box, where Word ignores it,
    // which the body's next block takes.
    let mut carried = false;
    for (index, block) in old.into_iter().map(Some).chain([None]).enumerate() {
        // After a page of floats, the text starts a page again; a carried break
        // goes to the first paragraph of floats' own, if any.
        let (own_page, took) = own_paragraphs(anchors, index, carried, body);
        let page = (own_page || (carried && !took)) && index < furniture;
        if took {
            carried = false;
        }
        let Some(block) = block else {
            moved.push(body.len());
            break;
        };
        if anchors.iter().any(|a| a.blocks.contains(&index)) {
            moved.push(body.len());
            // Only a float's first block can carry its block's page break: a
            // break inside the float is the float's own.
            if anchors.iter().any(|a| a.blocks.start == index) {
                carried |= starts_page(&block, &breaks);
            }
            continue;
        }
        carried = false;
        match block {
            Block::Paragraph(mut paragraph) => {
                moved.push(body.len());
                anchor_in(cx, anchors, index, &mut paragraph);
                if page {
                    paragraph.format.page_break_before = Some(true);
                }
                body.push(Block::Paragraph(paragraph));
            }
            table => {
                // Word joins two tables that nothing parts, as a float moved
                // out from between them did: a paragraph as low as Word sets
                // one parts them. One that starts a page is where the table's
                // blocks start.
                if page {
                    moved.push(body.len());
                }
                if matches!(body.last(), Some(Block::Table(_))) || page {
                    body.push(Block::Paragraph(low(page)));
                }
                if !page {
                    moved.push(body.len());
                }
                body.push(table);
            }
        }
    }
    moved
}

/// Anchors in the paragraph that was block `index` of the body the floats it
/// anchors: those with a mark in its text there, the others at its start.
fn anchor_in(cx: &Cx<'_>, anchors: &[Anchor], index: usize, paragraph: &mut Paragraph) {
    let mut anchored: Vec<&Anchor> = anchors
        .iter()
        .filter(|a| a.own.is_none() && a.at == index)
        .collect();
    paragraph.content.retain_mut(|inline| {
        let Inline::Anchored(mark) = inline else {
            return true;
        };
        if !is_mark(mark) {
            return true;
        }
        let own = (anchored.iter()).position(|a| whose(cx, &a.drawing) == whose(cx, mark));
        if let Some(own) = own {
            **mark = anchored.remove(own).drawing.clone();
        }
        own.is_some()
    });
    let anchored = (anchored.into_iter()).map(|a| Inline::Anchored(Box::new(a.drawing.clone())));
    paragraph.content.splice(0..0, anchored);
}

/// EMU of a twentieth of a point.
const TWIP: i64 = folio_ooxml::content::EMU_PER_PT / 20;

/// Writes the paragraphs of their own that anchor floats before block
/// `index`: one for the floats of each page of floats, on a new page, and
/// one for each other float with no paragraph to anchor it, the first of
/// them starting a page where a break is `carried`. Returns whether it
/// wrote a page of floats, and whether it wrote any paragraph.
fn own_paragraphs(
    anchors: &[Anchor],
    index: usize,
    carried: bool,
    body: &mut Vec<Block>,
) -> (bool, bool) {
    let mut done: Vec<Own> = Vec::new();
    // A page of floats here starts the page a carried break would.
    let paged = anchors
        .iter()
        .any(|a| a.at == index && matches!(a.own, Some(Own::Page(_))));
    for anchor in anchors.iter().filter(|a| a.at == index) {
        let Some(own) = anchor.own else { continue };
        if done.contains(&own) {
            continue;
        }
        done.push(own);
        let content = anchors
            .iter()
            .filter(|a| a.at == index && a.own == Some(own))
            .map(|a| Inline::Anchored(Box::new(a.drawing.clone())))
            .collect();
        let page = matches!(own, Own::Page(_)) || (carried && !paged && done.len() == 1);
        let mut paragraph = Paragraph {
            content,
            ..low(page)
        };
        let after = anchors
            .iter()
            .filter(|a| a.at == index && a.own == Some(own))
            .map(|a| a.after)
            .max();
        paragraph.format.space_after = after;
        body.push(Block::Paragraph(paragraph));
    }
    (
        done.iter().any(|own| matches!(own, Own::Page(_))),
        !done.is_empty(),
    )
}

/// Whether a block starts a page: a paragraph that does, or a table whose
/// first cell's first paragraph does. A table's own page break is a
/// paragraph before it (#997), a block of its own.
fn starts_page(block: &Block, breaks: &dyn Fn(&Paragraph) -> bool) -> bool {
    match block {
        Block::Paragraph(paragraph) => breaks(paragraph),
        Block::Table(table) => table
            .rows
            .first()
            .and_then(|row| row.cells.first())
            .and_then(|cell| cell.content.first())
            .is_some_and(|block| starts_page(block, breaks)),
    }
}
