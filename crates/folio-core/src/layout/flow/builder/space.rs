//! The space of hidden content and answers (SPEC §6.3), and the content over
//! it.

use std::collections::HashMap;
use std::sync::Arc;

use ecow::{EcoString, EcoVec};
use folio_component::{Abs, Location, Name, Value};

use super::super::Origin;
use super::super::band::row_baseline;
use super::super::blank::{Blanks, blank_notes, blanks_of, slices};
use super::super::boundary::Part;
use super::super::breaks::{asks, asks_after, breaks_at_start, column_at_start};
use super::super::heights::{extent, flow_height};
use super::measure::Bare;
use super::{Builder, Event};
use crate::layout::master::{BlockBox, BreakBefore, Sides, length, space_allowance, space_scale};
use crate::layout::page::SpaceHeight;
use crate::text::{SpaceKind, TableRole, TextBlock};

/// What a space that may break, without ruled lines, has besides the
/// content over it (`display: overlay`, SPEC §6.3).
pub(super) struct Rest {
    /// How tall the space is.
    pub(super) full: Abs,
    /// How tall its content is; `None` where it stands on lines, its own
    /// or an outer space's, so that its height is known once it is set.
    pub(super) content: Option<Abs>,
    /// How tall the slices of what it leaves empty are.
    pub(super) spacing: Abs,
    /// The room a page has for it.
    pub(super) room: Abs,
}

impl Builder<'_> {
    /// The box of a block whose content `hidden` or `space` left out
    /// (SPEC §6.3), which holds nothing, or `boxed` for any other block;
    /// and for a space, the blank leaves it holds (a hidden block's, or
    /// the slices of breakable answer space), or `None` for any other
    /// block. The content is measured in a discarded layout at the block's
    /// width.
    ///
    /// A hidden block draws nothing: no padding, border, background or
    /// ruled lines. Its spaces are those that would collapse through the
    /// content's edges, and it holds a blank leaf for each line and leaf of
    /// the content, as tall and as far apart, where a page break costs
    /// what it would there, so that it breaks where the content would. A
    /// hidden cell, which its band sets whole, is a box as tall as the
    /// content. Answer space keeps its box and its ruled lines; without
    /// them, its content box is `space-height` tall, or, for `auto`, as
    /// tall as the content's times `space-allowance`, both times
    /// `space-scale`, and at least its `min-height`.
    pub(super) fn space(
        &mut self,
        block: &TextBlock,
        boxed: Arc<BlockBox>,
    ) -> (Arc<BlockBox>, Option<Blanks>) {
        let Some(&index) = self.cx.space_at.get(&(block.location, block.part.clone())) else {
            return (boxed, None);
        };
        let space = &self.cx.text.spaces[index];
        // The content measured is the space's block as it would be shown.
        if space
            .measure
            .as_ref()
            .is_some_and(|m| std::ptr::eq(m, block))
        {
            return (boxed, None);
        }
        let mut sized = (*boxed).clone();
        let mut blanks = Blanks::default();
        let height = match space.kind {
            SpaceKind::Hidden => {
                sized.padding = Sides::default();
                sized.border = Sides::default();
                sized.background = None;
                sized.rules = None;
                sized.min_height = Abs::zero();
                // The content measured counts its own lines, and its blank
                // leaves cost what they found.
                sized.break_min_lines = 0;
                if let Some(measure) = &space.measure {
                    let flow = self.measure(measure, &boxed, Bare::Keeps);
                    // The page break the content's first block asks for is
                    // made before the space, as at the boundary where the
                    // content and its first block start (#849), and a cell
                    // asks its row for it (#593).
                    let first_break = breaks_at_start(&flow);
                    // So is the column break it asks for (SPEC §13.2).
                    if sized.break_before == BreakBefore::Auto
                        && first_break.is_none()
                        && column_at_start(&flow)
                    {
                        sized.break_before = BreakBefore::Column;
                    }
                    if !matches!(sized.break_before, BreakBefore::Named(_))
                        && let Some(parity) = first_break
                    {
                        let own = asks(&sized.break_before, None);
                        sized.break_before = match asks_after(own, parity) {
                            Some(true) => BreakBefore::OddPage,
                            Some(false) => BreakBefore::EvenPage,
                            None => BreakBefore::Page,
                        };
                    }
                    if matches!(measure.table, Some(TableRole::Cell(_))) {
                        // As its band sets it: the spaces at its ends
                        // dropped.
                        sized.min_height = flow_height(&flow);
                        let own = match boxed.min_height > Abs::zero() {
                            true => flow_height(&self.measure(measure, &boxed, Bare::MinHeight)),
                            false => sized.min_height,
                        };
                        blanks.cell = Some((own, row_baseline(&flow)));
                        for item in &flow.items {
                            blank_notes(&item.leaf, &mut blanks.notes);
                        }
                    } else {
                        let (before, _, after) = extent(&flow);
                        sized.space_before = before;
                        sized.space_after = after;
                        blanks = blanks_of(&flow, block.location);
                        if matches!(sized.break_before, BreakBefore::Named(_)) {
                            blanks.first_break = first_break;
                        }
                    }
                }
                // A hidden cell is set whole, as tall as the shown cell.
                sized.min_height.min(self.cx.height) + blanks.height()
            }
            // A rendering the overflow check of a live region measures
            // (SPEC §10.6): its height recorded, and no space taken.
            SpaceKind::Measure => {
                sized.padding = Sides::default();
                sized.border = Sides::default();
                sized.background = None;
                sized.rules = None;
                sized.min_height = Abs::zero();
                sized.space_before = Abs::zero();
                sized.space_after = Abs::zero();
                sized.break_before = BreakBefore::Auto;
                let height = space.measure.as_ref().map_or(Abs::zero(), |m| {
                    let (_, height, _) = extent(&self.measure(m, &boxed, Bare::MinHeight));
                    height
                });
                self.cx.spaces.borrow_mut().push(SpaceHeight {
                    location: block.location,
                    part: block.part.clone(),
                    kind: space.kind,
                    height,
                    over: EcoVec::new(),
                    in_row: (None, None),
                    first: None,
                });
                return (
                    self.cx.shared.block(Arc::new(sized), self.cx.now),
                    Some(blanks),
                );
            }
            SpaceKind::Sized if sized.rules.is_some() => {
                let breakable = matches!(
                    block.style.value(
                        self.cx.props,
                        crate::layout::builtin(self.cx.props, "space-breakable")
                    ),
                    Some(Value::Bool(true))
                );
                let rules = sized.rules.as_mut().expect("checked");
                rules.breakable |= breakable;
                let room = self.room(Some(&sized));
                let rules = sized.rules.as_ref().expect("checked");
                (rules.spacing * rules.count as f64).max(sized.min_height.min(room))
            }
            SpaceKind::Sized => {
                let value = |name: &str| {
                    block
                        .style
                        .value(self.cx.props, crate::layout::builtin(self.cx.props, name))
                };
                let height = self.space_height(block, &sized, space.measure.as_ref());
                let full = sized.min_height.max(height);
                if matches!(value("space-breakable"), Some(Value::Bool(true))) && full > Abs::zero()
                {
                    // Slices a page break may fall between, as between
                    // ruled lines with `rule-breakable: true`.
                    let spacing =
                        length(&block.style, self.cx.props, "rule-spacing").max(Abs::pt(1.0));
                    blanks = slices(full, Abs::zero(), spacing, self.room(Some(&sized)));
                    sized.min_height = Abs::zero();
                    blanks.height()
                } else {
                    sized.min_height = full;
                    full.min(self.room(Some(&sized)))
                }
            }
        };
        // Of the content's leaves, only the first and the last say so.
        let in_row = (
            blanks.leaves.first().and_then(|b| b.in_row.0),
            blanks.leaves.last().and_then(|b| b.in_row.1),
        );
        let first = match (&blanks.cell, blanks.leaves.first()) {
            (Some((_, first)), _) => *first,
            (None, blank) => blank.and_then(|b| b.first).map(|y| blanks.head_gap + y),
        };
        self.cx.spaces.borrow_mut().push(SpaceHeight {
            location: block.location,
            part: block.part.clone(),
            kind: space.kind,
            height,
            over: EcoVec::new(),
            in_row,
            first,
        });
        (
            self.cx.shared.block(Arc::new(sized), self.cx.now),
            Some(blanks),
        )
    }

    /// `parts`, without their spaces over the lines of a space, where what
    /// a block holds starts on the next line ([`Self::unspaced`]).
    fn without_spaces(&self, parts: &[Part]) -> Vec<Part> {
        let kept = |part: &&Part| self.over.is_none() || !matches!(part, Part::Space(_));
        parts.iter().filter(kept).cloned().collect()
    }

    /// The blank leaves of a hidden block (SPEC §6.3), each as wide as its
    /// content and drawn as nothing, with what lies between them and what
    /// a page break there costs.
    pub(super) fn blanks(&mut self, block: &TextBlock, boxed: &BlockBox, blanks: &Blanks) {
        if !blanks.head.is_empty() {
            let head = self.without_spaces(&blanks.head);
            self.pending.push(Event::Parts(head));
        }
        // The hidden block's box naming each master the content asks for,
        // made once each.
        let mut named: HashMap<EcoString, Arc<BlockBox>> = HashMap::new();
        for (i, blank) in blanks.leaves.iter().enumerate() {
            let leaf = blank.leaf(boxed.content().1, block.location);
            self.leaf(leaf, Origin::Empty);
            let item = self.items.last_mut().expect("a leaf was added");
            item.blank = Some(blank.item);
            item.blank_top = blank.top;
            item.closed = blank.closed;
            item.fewest = blank.fewest.clone();
            // The leaf asks for the master its content's leaf asks for: the
            // hidden block, innermost in its stack, names it (#854).
            if let Some(master) = &blank.master
                && item.master() != Some(master)
                && let Some((own, location)) = item.stack.last().cloned()
            {
                let renamed = named
                    .entry(master.clone())
                    .or_insert_with(|| {
                        Arc::new(BlockBox {
                            break_before: BreakBefore::Named(master.clone()),
                            ..(*own).clone()
                        })
                    })
                    .clone();
                let last = item.stack.len() - 1;
                item.stack.make_mut()[last] = (renamed, location);
            }
            if i == 0 {
                // A break that the content's first block asks for, which a
                // box naming a master cannot hold, falls before the first
                // leaf, the later parity winning, unless nothing comes
                // before it; at a cell's start its row reads it
                // ([`breaks_at_start`], #854).
                if let Some(parity) = blanks.first_break
                    && (self.items.len() > 1 || self.in_cell)
                {
                    let before = &mut self.items.last_mut().expect("a leaf was added").before;
                    before.forced = true;
                    before.parity = parity.or(before.parity);
                }
                // Such as below the content over the space it is left of.
                let before = &mut self.items.last_mut().expect("a leaf was added").before;
                before.penalty += blank.penalty;
                before.spreads += blank.spreads;
                before.soft += blank.soft;
                continue;
            }
            let before = &mut self.items.last_mut().expect("a leaf was added").before;
            if blank.solid != Abs::zero() {
                before.parts.push(Part::Solid(blank.solid));
            }
            before.parts.push(Part::Lead(blank.gap));
            before.penalty += blank.penalty;
            before.spreads += blank.spreads;
            before.soft += blank.soft;
            before.forced |= blank.forced;
            before.column |= blank.column;
            before.parity = before.parity.or(blank.parity);
            let by = blank.solid + blank.gap;
            if let Some(over) = &mut self.over {
                over.shift(1, by, true);
                if let Some(at) = self.items.last_mut().and_then(|i| i.over.as_mut()) {
                    at.shift(by, true);
                }
            }
        }
        if !blanks.foot.is_empty() {
            let foot = self.without_spaces(&blanks.foot);
            self.pending.push(Event::Parts(foot));
        }
    }

    /// The box of `block` whose content lies over its space (`display:
    /// overlay`, SPEC §6.3), or `boxed` for any other: as tall at least as
    /// the space alone would be, and as whole. With it, the slices of a
    /// space that may break, without ruled lines, that its content leaves
    /// empty below it.
    pub(super) fn overlaid(
        &self,
        block: &TextBlock,
        boxed: Arc<BlockBox>,
    ) -> (Arc<BlockBox>, Option<Rest>) {
        if !boxed.overlay {
            return (boxed, None);
        }
        let mut rest = None;
        let breakable = matches!(
            block.style.value(
                self.cx.props,
                crate::layout::builtin(self.cx.props, "space-breakable")
            ),
            Some(Value::Bool(true))
        );
        let mut sized = (*boxed).clone();
        match &mut sized.rules {
            Some(rules) => rules.breakable |= breakable,
            None => {
                let height = self.space_height(block, &sized, Some(block));
                let full = sized.min_height.max(height);
                let left = full - self.content_height(block, &sized);
                let least = match breakable {
                    true => left,
                    false => left - (full - self.room(Some(&sized))).max(Abs::zero()),
                };
                self.cx.spaces.borrow_mut().push(SpaceHeight {
                    location: block.location,
                    part: block.part.clone(),
                    kind: SpaceKind::Sized,
                    height: least.max(Abs::zero()),
                    over: EcoVec::new(),
                    in_row: (None, None),
                    first: None,
                });
                // Over the lines of an outer space, its content is set on
                // those, and so is what it leaves empty: a page may break
                // between any two of them (#1679).
                if breakable {
                    let spacing = match &self.over {
                        Some(outer) if sized.lines().is_none() => outer.step(),
                        _ => length(&block.style, self.cx.props, "rule-spacing"),
                    };
                    rest = Some(Rest {
                        full,
                        // On lines, as tall as it turns out.
                        content: match self.over.is_some() || sized.lines().is_some() {
                            true => None,
                            false => Some(self.content_height(block, &sized)),
                        },
                        spacing: spacing.max(Abs::pt(1.0)),
                        room: self.room(Some(&sized)),
                    });
                    sized.min_height = Abs::zero();
                } else {
                    sized.min_height = full;
                    sized.breakable &= breakable;
                }
            }
        }
        (self.cx.shared.block(Arc::new(sized), self.cx.now), rest)
    }

    /// How tall the content of `block`, whose box is `boxed`, is set on one
    /// page, without the spaces that collapse through the edges of its box.
    fn content_height(&self, block: &TextBlock, boxed: &BlockBox) -> Abs {
        let key = (
            block.location,
            block.part.clone(),
            [
                boxed.width,
                self.cx.height,
                self.open_insets() + self.held(None),
                boxed.beyond(self.beyond()),
            ],
        );
        if let Some(height) = self.cx.heights.borrow().get(&key) {
            return *height;
        }
        let inset = boxed.inset();
        let (_, height, _) = extent(&self.measure(block, boxed, Bare::MinHeight));
        let height = (height - inset.top - inset.bottom).max(Abs::zero());
        self.cx.heights.borrow_mut().insert(key, height);
        height
    }

    /// Drops the spaces after the content of the open block `boxed` that
    /// would collapse through its foot: what lies over a space is no taller
    /// than the space (SPEC §6.3).
    pub(super) fn strip_foot(&mut self, boxed: &BlockBox) {
        if boxed.inset().bottom > Abs::zero() {
            return;
        }
        for event in self.pending.iter_mut().rev() {
            // Those after a layout container or a hidden block that ends the
            // content, but for what padding or a border there holds.
            if let Event::Parts(parts) = event {
                for part in parts.iter_mut().rev() {
                    match part {
                        Part::Solid(h) if *h != Abs::zero() => break,
                        Part::Space(h) => *h = Abs::zero(),
                        _ => {}
                    }
                }
            }
            let Event::Close(block) = event else { break };
            let bottom = block.inset().bottom;
            *block = Arc::new(BlockBox {
                space_after: Abs::zero(),
                ..(**block).clone()
            });
            if bottom > Abs::zero() {
                break;
            }
        }
    }

    /// How tall the content box of `block`'s space without ruled lines is
    /// (SPEC §6.3): its `space-height`, or, for `auto`, as tall as
    /// `content`, the block as it would be shown, times `space-allowance`;
    /// both times `space-scale`.
    fn space_height(
        &self,
        block: &TextBlock,
        boxed: &BlockBox,
        content: Option<&TextBlock>,
    ) -> Abs {
        let value = |name: &str| {
            block
                .style
                .value(self.cx.props, crate::layout::builtin(self.cx.props, name))
        };
        let height = match value("space-height") {
            Some(Value::Length(height)) => *height,
            _ => {
                content.map_or(Abs::zero(), |m| self.content_height(m, boxed))
                    * space_allowance(&block.style, self.cx.props)
            }
        };
        height * space_scale(&block.style, self.cx.props)
    }
}

/// What the height of a block's content depends on within a build's flow:
/// its instance and part; and its width, the body's height and the padding
/// and borders around it.
pub(super) type ContentKey = (Location, Option<Name>, [Abs; 4]);
