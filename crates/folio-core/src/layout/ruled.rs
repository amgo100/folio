//! Content set on a block's ruled lines (SPEC §6.3, D-1327-1):
//! `rule-position: under-text`.
//!
//! Each line of the content takes a whole number of pitches
//! (`rule-spacing`), one unless it is taller, its text just above a rule at
//! its foot, so that a shown answer has the lines and the height of the
//! answer space it fills. The builder of the flow keeps how far down the
//! rules the content reaches ([`Ruled`]) and sets each paragraph and
//! display on them ([`OnRules`]) as it makes its leaf.

use std::sync::Arc;

use ecow::EcoVec;
use folio_component::{Abs, Size, Stroke};

use super::flow::BlockObject;
use super::master::{BlockBox, Rules};
use super::paragraph::{ParagraphLayout, SegmentMetrics};

/// How much of a pitch rounding may take, so that content as tall as a
/// whole number of pitches takes that many.
const FUZZ: f64 = 1e-6;

/// How far a line's descent stands clear of its rule, in ems, so that a
/// denominator does not touch it.
const CLEARANCE: f64 = 0.1;

/// How a paragraph or a display stands on its block's rules.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(super) struct OnRules {
    /// The distance between two rules.
    pitch: Abs,
    /// The rule at the foot of each line; `None` for blank lines.
    pub stroke: Option<Stroke>,
    /// How far below a rule, or the top of the block, it starts: less than
    /// a pitch, and zero but after padding or content that is not set on
    /// the rules.
    from: Abs,
    /// The text its lines are set as.
    strut: Strut,
}

/// The font a line stands on its rule by.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub(super) struct Strut {
    size: Abs,
    ascent: Abs,
    descent: Abs,
}

impl Strut {
    /// That of a paragraph, from its first segment, or of text `size` high
    /// without one.
    pub(super) fn of(segments: &[SegmentMetrics], size: Abs) -> Self {
        match segments.first() {
            Some(m) => Self {
                size: m.size,
                ascent: m.ascent - m.shift,
                descent: m.descent + m.shift,
            },
            None => Self {
                size,
                ascent: size * super::FALLBACK_ASCENT,
                descent: size * super::FALLBACK_DESCENT,
            },
        }
    }
}

impl OnRules {
    /// Where the baseline of a line that reaches `ascent` above it and
    /// `descent` below stands above its rule, and how tall the line is:
    /// from `from` below a rule to the first rule it is clear of.
    ///
    /// Lines of the paragraph's font stand at one height whatever they
    /// hold, and take one pitch where that is at least their font size,
    /// though the font's own ascent and descent may be taller.
    fn line(&self, from: Abs, ascent: Abs, descent: Abs) -> (Abs, Abs) {
        let below =
            self.strut.size * CLEARANCE + self.stroke.as_ref().map_or(Abs::zero(), |s| s.thickness);
        let foot = self.strut.descent.max(descent) + below;
        let slack = if self.strut.size <= self.pitch {
            (self.strut.ascent + self.strut.descent + below - self.pitch).max(Abs::zero())
        } else {
            Abs::zero()
        };
        let need = from + ascent + foot - slack;
        let lines = (need.to_pt() / self.pitch.to_pt() - FUZZ).ceil().max(1.0);
        (foot, self.pitch * lines - from)
    }

    /// The lines of `layout` on the rules, one after another without
    /// leading.
    pub(super) fn paragraph(&self, layout: &ParagraphLayout) -> Arc<ParagraphLayout> {
        let mut layout = layout.clone();
        let mut y = Abs::zero();
        let mut from = self.from;
        for line in layout.lines.make_mut() {
            let (foot, height) = self.line(from, line.ascent, line.descent);
            line.ascent = height - foot;
            line.descent = foot;
            line.baseline = y + line.ascent;
            y += height;
            from = Abs::zero();
        }
        layout.height = y;
        Arc::new(layout)
    }

    /// The display `object` on the rules: its last line stands as a line of
    /// text does, and it takes the lines it needs, with one rule at its
    /// foot.
    pub(super) fn display(&self, mut object: BlockObject) -> BlockObject {
        let height = object.size.height;
        let (first, last) = object.baselines.unwrap_or((height, height));
        let (foot, tall) = self.line(self.from, last, height - last);
        let down = tall - foot - last;
        if let Some(items) = &mut object.content {
            for (pos, _) in items.make_mut() {
                pos.y += down;
            }
        }
        object.size = Size::new(object.size.width, tall);
        object.baselines = object.baselines.map(|_| (first + down, last + down));
        object.rule = self.stroke.clone();
        object.on_rules = Some(self.clone());
        object
    }
}

/// The open block whose content is set on its ruled lines.
#[derive(Debug, Clone)]
pub(super) struct Ruled {
    /// Its box, as the flow opened it.
    pub block: Arc<BlockBox>,
    /// Its ruled lines.
    pub rules: Rules,
    /// How far below the top of its content each leaf in it ends, in order.
    pub ends: EcoVec<Abs>,
    /// How far below the top of its content the content set so far reaches,
    /// the padding and borders after its last leaf left out.
    pub height: Abs,
}

impl Ruled {
    /// One for `block`, with nothing set yet; `None` for a block without
    /// ruled lines under its text.
    pub(super) fn of(block: &Arc<BlockBox>) -> Option<Self> {
        let rules = block.rules.clone().filter(|r| r.under_text)?;
        Some(Self {
            block: block.clone(),
            rules,
            ends: EcoVec::new(),
            height: Abs::zero(),
        })
    }

    /// How many whole lines there are in `height`, and what is left of it.
    pub(super) fn lines(&self, height: Abs) -> (usize, Abs) {
        let pitch = self.rules.spacing;
        let lines = (height.to_pt() / pitch.to_pt() + FUZZ).floor().max(0.0);
        let rest = height - pitch * lines;
        let rest = if rest.to_pt() <= FUZZ * pitch.to_pt() {
            Abs::zero()
        } else {
            rest
        };
        (lines as usize, rest)
    }

    /// Notes a leaf set in it, which ends `end` below the top of its
    /// content.
    pub(super) fn leaf(&mut self, end: Abs) {
        self.height = end;
        self.ends.push(end);
    }

    /// Notes that its last leaf stands `by` lower than it was noted to.
    pub(super) fn lower(&mut self, by: Abs) {
        self.height += by;
        if let Some(end) = self.ends.make_mut().last_mut() {
            *end = self.height;
        }
    }

    /// Notes the leaves of `inner`, a block in it with rules of its own that
    /// has just ended.
    pub(super) fn take(&mut self, inner: &Self) {
        let top = self.height;
        self.ends.extend(inner.ends.iter().map(|end| top + *end));
        self.height += inner.height;
    }

    /// The rules for a paragraph or display that starts `at` below the top
    /// of the content.
    pub(super) fn at(&self, at: Abs, strut: Strut) -> OnRules {
        OnRules {
            pitch: self.rules.spacing,
            stroke: self.rules.stroke.clone(),
            from: self.lines(at).1,
            strut,
        }
    }

    /// The box of a block in it: without spaces, so that what it holds
    /// starts on the next line, and with its `min-height` a whole number of
    /// lines.
    pub(super) fn child(&self, block: &BlockBox) -> BlockBox {
        let (lines, rest) = self.lines(block.min_height);
        let lines = lines + usize::from(rest > Abs::zero());
        BlockBox {
            space_before: Abs::zero(),
            space_after: Abs::zero(),
            min_height: self.rules.spacing * lines as f64,
            ..block.clone()
        }
    }
}
