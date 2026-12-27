//! The ruled lines of answer space (SPEC §6.3), and the content over them.

use std::sync::Arc;

use ecow::EcoVec;
use folio_component::{Abs, Location, Size};
use folio_syntax::Span;

use super::super::boundary::{Boundary, Constraint, Part};
use super::super::leaf::{Item, Leaf};
use super::super::objects::BlockObject;
use super::super::paragraph::ParagraphInfo;
use super::super::{Origin, UNBREAKABLE, WIDOW};
use super::{Builder, Event};
use crate::layout::master::{BlockBox, Extend, Rules};
use crate::layout::overlay::{Spare, Spares};
use crate::layout::page::{Overlaid, SpaceHeight};
use crate::text::{SpaceKind, TextBlock};

impl Builder<'_> {
    /// The ruled lines of a block (SPEC §6.3), after its content: a leaf
    /// per line, as tall as the spacing and as wide as the block's content,
    /// with its rule at its foot. A break between two of them costs
    /// [`UNBREAKABLE`] without `rule-breakable: true`, so that they stay on
    /// one page unless they fit on none; with it, a break that leaves fewer
    /// than two of them on either side costs [`WIDOW`], as a paragraph's
    /// lines do.
    pub(super) fn rules(&mut self, block: &TextBlock, boxed: &BlockBox, rules: &Rules) {
        let object = Arc::new(BlockObject {
            size: Size::new(boxed.content().1, rules.spacing),
            location: block.location,
            // Blank lines draw nothing.
            content: rules.stroke.is_none().then(EcoVec::new),
            baselines: None,
            display: None,
            in_row: (None, None),
            first: None,
            rule: rules.stroke.clone(),
            notes: EcoVec::new(),
            spare: None,
        });
        let count = rules.count;
        for line in 0..count {
            self.leaf(Leaf::Box(object.clone()), Origin::Empty);
            if line == 0 {
                continue;
            }
            let before = &mut self.items.last_mut().expect("a leaf was added").before;
            // A block around them that may not break already says so.
            let held = before
                .constraints
                .iter()
                .any(|c| matches!(c, Constraint::Unbreakable(_)));
            if held {
                continue;
            }
            if !rules.breakable {
                before.penalty += UNBREAKABLE;
                before
                    .constraints
                    .push(Constraint::UnbreakableRules(boxed.span));
                continue;
            }
            if line < 2 {
                before.penalty += WIDOW;
                before.constraints.push(Constraint::RulesOrphan(boxed.span));
            }
            if count - line < 2 {
                before.penalty += WIDOW;
                before.constraints.push(Constraint::RulesWidow(boxed.span));
            }
        }
    }

    /// How far below the top of the content of the open block over lines
    /// the next leaf starts: below its last leaf, the leading after that,
    /// and the padding and borders that ended and started since. `None`
    /// outside one.
    pub(super) fn reached(&self) -> Option<Abs> {
        let over = self.over.as_ref()?;
        let mut top = over.height;
        if !over.ends.is_empty()
            && let Some(Leaf::Paragraph(paragraph)) = &self.prev
        {
            top += paragraph.leading / 2.0;
        }
        for event in &self.pending {
            match event {
                Event::Open(b, _) if Arc::ptr_eq(b, &over.block) => top = Abs::zero(),
                Event::Open(b, _) => top += b.inset().top,
                Event::Close(b) => top += b.inset().bottom,
                Event::Parts(parts) => {
                    for part in parts {
                        if let Part::Lead(h) | Part::Solid(h) = part {
                            top += *h;
                        }
                    }
                }
                Event::Float(_) | Event::RunIn(_) => {}
            }
        }
        Some(top)
    }

    /// What sizes the blank lines below the items from `first` on, which
    /// take `height` of the ruled lines they lie over in this flow, where a
    /// page may set them on more or fewer: at the width of a layout
    /// container's regions or of a block's extent, or for the columns of a
    /// container among them.
    fn spares(&self, rules: &Rules, first: usize, height: Abs) -> Option<Spares> {
        let items = &self.items[first..];
        let widened = |item: &Item| item.stack.iter().any(|(b, _)| b.extend != Extend::None);
        let set = |item: &Item| matches!(item.leaf, Leaf::Container(_));
        if !self.columns && !items.iter().any(|item| widened(item) || set(item)) {
            return None;
        }
        let changes = |leaf: &Leaf| match leaf {
            Leaf::Paragraph(_) | Leaf::Container(_) => true,
            // A nested space's blank lines take up what changes in it.
            Leaf::Box(object) => object.display.is_some() || object.spare.is_some(),
            Leaf::Empty | Leaf::Band(_) => false,
        };
        let leaves = items.iter().rev().enumerate();
        let leaves = leaves.filter(|(_, item)| changes(&item.leaf));
        let leaves = leaves.map(|(back, item)| {
            let blocks = item.stack.iter().map(|(b, _)| b.clone()).collect();
            (back + 1, item.leaf.clone(), blocks)
        });
        Some(Spares::new(
            rules.spacing,
            rules.count,
            height,
            leaves.collect(),
        ))
    }

    /// Ends the content of `block`, which lies over its ruled lines (SPEC
    /// §6.3, D-1327-1) from item `first` on: the lines the content leaves
    /// empty, as many as `rule-lines` has more than it takes, which the
    /// block's box draws; and what a page break in it costs, which is what
    /// one costs between the same lines of the space alone
    /// ([`Self::rules`]).
    pub(super) fn rules_over(
        &mut self,
        block: &TextBlock,
        boxed: &BlockBox,
        rules: &Rules,
        first: usize,
    ) {
        let (Some(top), Some(over)) = (self.reached(), self.over.clone()) else {
            return;
        };
        let blank = |height: Abs| {
            Leaf::Box(Arc::new(BlockObject {
                size: Size::new(boxed.content().1, height),
                location: block.location,
                content: Some(EcoVec::new()),
                baselines: None,
                display: None,
                in_row: (None, None),
                first: None,
                rule: None,
                notes: EcoVec::new(),
                spare: None,
            }))
        };
        // Content that is not on the grid, or padding, may end between two
        // rules: the rest of its last line.
        let lying = self.items[first..]
            .iter()
            .zip(over.tops.iter().zip(&over.ends));
        let lying = lying.filter_map(|(item, (top, end))| match &item.leaf {
            Leaf::Paragraph(info) => Some(Overlaid {
                span: info.span,
                location: Location::DETACHED,
                lines: Some(info.layout.clone()),
                width: info.slot.width,
                top: *top,
                end: *end,
            }),
            Leaf::Box(object) if object.display.is_some() => Some(Overlaid {
                span: Span::detached(),
                location: object.location,
                lines: None,
                width: object.size.width,
                top: *top,
                end: *end,
            }),
            Leaf::Empty => None,
            _ => Some(Overlaid {
                span: Span::detached(),
                location: Location::DETACHED,
                lines: None,
                width: boxed.content().1,
                top: *top,
                end: *end,
            }),
        });
        // The lines of a layout container's content are broken again at the
        // width of its regions, so these are not the pages' (#1679).
        let lying = match self.columns {
            true => EcoVec::new(),
            false => lying.collect(),
        };
        let (mut taken, rest) = over.lines(top);
        let spares = self.spares(rules, first, top);
        if rest > Abs::zero() {
            if spares.is_none() {
                self.leaf(blank(rules.spacing - rest), Origin::Empty);
            }
            taken += 1;
        }
        self.cx.spaces.borrow_mut().push(SpaceHeight {
            location: block.location,
            part: block.part.clone(),
            kind: SpaceKind::Sized,
            height: (rules.spacing * rules.count as f64 - top).max(Abs::zero()),
            over: lying,
            in_row: (None, None),
            first: None,
        });
        // The first of them; a space in the content has its own.
        let blanks = self.items.len() - first;
        if let Some(spares) = spares {
            let of = Arc::new(spares);
            for index in 0..=rules.count {
                let of = of.clone();
                let spare = Spare { of, index };
                if let Leaf::Box(object) = blank(spare.height(top)) {
                    let object = Arc::new(BlockObject {
                        spare: Some(spare),
                        ..(*object).clone()
                    });
                    self.leaf(Leaf::Box(object), Origin::Empty);
                }
            }
        } else if taken < rules.count {
            let line = blank(rules.spacing);
            for _ in taken..rules.count {
                self.leaf(line.clone(), Origin::Empty);
            }
        } else if over.undrawn(taken) && rest == Abs::zero() {
            // The last leaf ends above the foot of its block, whose lines
            // this one draws.
            self.leaf(blank(Abs::zero()), Origin::Empty);
        }

        let Some(ends) = self.over.as_ref().map(|o| o.ends.clone()) else {
            return;
        };
        let total = taken.max(rules.count);
        // A block around them that may not break already says so.
        let held = |b: &Boundary| {
            b.constraints
                .iter()
                .any(|c| matches!(c, Constraint::Unbreakable(_)))
        };
        let cost = |b: &mut Boundary, cost: f64, constraint: Constraint| {
            b.penalty += cost;
            b.constraints.push(constraint);
        };
        // The lines above the item.
        let mut above = 0;
        for (i, (item, end)) in self.items[first..].iter_mut().zip(&ends).enumerate() {
            let below = total.saturating_sub(over.lines(*end).0);
            let whole = Constraint::UnbreakableRules(boxed.span);
            if i > 0 && !held(&item.before) {
                if !rules.breakable {
                    cost(&mut item.before, UNBREAKABLE, whole);
                } else {
                    if above < 2 {
                        let orphan = Constraint::RulesOrphan(boxed.span);
                        cost(&mut item.before, WIDOW, orphan);
                    }
                    // A blank line the page sizes is always as many from
                    // the last, wherever the content ends there.
                    let left = match &item.leaf {
                        Leaf::Box(object) => (object.spare.as_ref())
                            .filter(|spare| i >= blanks && spare.index > 0)
                            .map(|spare| rules.count + 1 - spare.index),
                        _ => None,
                    };
                    if left.unwrap_or(total - above) < 2 {
                        let widow = Constraint::RulesWidow(boxed.span);
                        cost(&mut item.before, WIDOW, widow);
                    }
                }
            }
            if !rules.breakable && !held(&item.inside) {
                cost(&mut item.inside, UNBREAKABLE, whole);
            }
            // Two lines of the block on either side of a break, not of
            // each of its paragraphs.
            if let Leaf::Paragraph(info) = &mut item.leaf {
                *info = self.cx.shared.paragraph(
                    ParagraphInfo {
                        orphans: 2usize.saturating_sub(above).max(1),
                        widows: 2usize.saturating_sub(below).max(1),
                        ..(**info).clone()
                    },
                    self.cx.now,
                );
            }
            above = total - below;
        }
    }
}
