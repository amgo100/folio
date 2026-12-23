//! Blocks to be seen on one spread (`keep-on-spread`, SPEC §7.1): which
//! blocks ask for it, and which of them the pages set across two spreads.

use std::collections::HashMap;

use folio_component::{Location, Value};
use folio_syntax::Span;

use super::{Pages, visit};
use crate::style::{ComputedStyle, Properties};
use crate::text::{Text, TextBlock, TextFlow};

/// Whether pages of the style `page` come in spreads: those of a two-sided
/// document do (SPEC §7.1), and each page of a one-sided one stands alone.
pub(super) fn in_spreads(page: &ComputedStyle, props: &Properties) -> bool {
    matches!(keyword(page, props, "sides"), Some("two"))
}

/// The spread that page `page`, counted from zero, is on: the first page is
/// a right-hand page alone, and each left-hand page faces the one after it.
fn spread(page: usize) -> usize {
    page.div_ceil(2)
}

/// Whether page `page`, counted from zero, is the last of its spread.
pub(super) fn ends_spread(page: usize) -> bool {
    spread(page) != spread(page + 1)
}

/// Whether a block of `text` asks to be seen on one spread, one in content
/// that is hidden included, whose space breaks as the content would.
pub(super) fn any_kept(text: &Text, props: &Properties) -> bool {
    fn within(block: &TextBlock, props: &Properties) -> bool {
        kept(block, props) || blocks(block).any(|b| within(b, props))
    }
    let measured = text.spaces.iter().filter_map(|s| s.measure.as_ref());
    std::iter::once(&text.root)
        .chain(measured)
        .any(|block| within(block, props))
}

fn kept(block: &TextBlock, props: &Properties) -> bool {
    let id = crate::layout::builtin(props, "keep-on-spread");
    matches!(block.style.value(props, id), Some(Value::Bool(true)))
}

fn keyword<'a>(style: &'a ComputedStyle, props: &'a Properties, name: &str) -> Option<&'a str> {
    match style.value(props, crate::layout::builtin(props, name)) {
        Some(Value::Keyword(k)) => Some(k.as_str()),
        _ => None,
    }
}

fn blocks(block: &TextBlock) -> impl Iterator<Item = &TextBlock> {
    block.children.iter().filter_map(|child| match child {
        TextFlow::Block(block) => Some(block),
        TextFlow::Paragraph(_) => None,
    })
}

/// A block with `keep-on-spread` that the pages set across spreads.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub(super) struct Crossing {
    /// The block's element.
    pub span: Span,
    /// The first and the last page it is on, counted from zero.
    pub first: usize,
    pub last: usize,
    /// Whether it asks to start on a left-hand page already.
    pub starts_left: bool,
}

/// The blocks of `text` with `keep-on-spread` that `pages` sets across
/// spreads, in the order of the text. A block is on each page that shows
/// something of it: a figure in it that floats to another page counts.
pub(super) fn crossings(text: &Text, props: &Properties, pages: &Pages) -> Vec<Crossing> {
    let mut found = Found::default();
    found.collect(&text.root, props, &mut Vec::new());
    if found.blocks.is_empty() {
        return Vec::new();
    }
    for (number, page) in pages.pages.iter().enumerate() {
        for line in &page.lines {
            let holders = found.paragraphs.get(&line.paragraph);
            found
                .on
                .extend(holders.into_iter().flatten().map(|&b| (b, number)));
        }
        let (boxes, on) = (&found.boxes, &mut found.on);
        visit(&page.fragment, &mut |location| {
            let holders = boxes.get(&location);
            on.extend(holders.into_iter().flatten().map(|&b| (b, number)));
        });
    }
    // In the order of the pages: the first and the last of each block.
    let mut ranges: Vec<Option<(usize, usize)>> = vec![None; found.blocks.len()];
    for &(b, number) in &found.on {
        let (first, _) = ranges[b].unwrap_or((number, number));
        ranges[b] = Some((first, number));
    }
    let crossing = |(&(span, starts_left), range): (&(Span, bool), &Option<(usize, usize)>)| {
        let (first, last) = (*range)?;
        (spread(first) != spread(last)).then_some(Crossing {
            span,
            first,
            last,
            starts_left,
        })
    };
    found
        .blocks
        .iter()
        .zip(&ranges)
        .filter_map(crossing)
        .collect()
}

/// The blocks that ask to be seen on one spread, and what they hold.
#[derive(Default)]
struct Found {
    /// Each block's span, and whether it asks to start on a left-hand page.
    blocks: Vec<(Span, bool)>,
    /// The blocks each paragraph is in, by their indices.
    paragraphs: HashMap<usize, Vec<usize>>,
    /// The blocks the boxes of each element instance are in or are.
    boxes: HashMap<Location, Vec<usize>>,
    /// The blocks seen on each page, page by page.
    on: Vec<(usize, usize)>,
}

impl Found {
    /// Adds the blocks of `block`, which is inside the blocks `around`,
    /// each with the location it shares with the rest of its element where
    /// it is a part of one: a box of that location need not be the part's.
    fn collect(
        &mut self,
        block: &TextBlock,
        props: &Properties,
        around: &mut Vec<(usize, Option<Location>)>,
    ) {
        let own = kept(block, props);
        if own {
            let left = keyword(&block.style, props, "break-before") == Some("even-page");
            around.push((
                self.blocks.len(),
                block.part.is_some().then_some(block.location),
            ));
            self.blocks.push((block.span, left));
        }
        if !around.is_empty() {
            let holders = around
                .iter()
                .filter(|(_, shared)| *shared != Some(block.location))
                .map(|(b, _)| *b);
            let boxes = self.boxes.entry(block.location).or_default();
            for b in holders {
                if !boxes.contains(&b) {
                    boxes.push(b);
                }
            }
        }
        for child in &block.children {
            match child {
                TextFlow::Paragraph(p) => {
                    if !around.is_empty() {
                        let holders = around.iter().map(|(b, _)| *b).collect();
                        self.paragraphs.insert(*p, holders);
                    }
                }
                TextFlow::Block(child) => self.collect(child, props, around),
            }
        }
        if own {
            around.pop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_left_hand_page_faces_the_page_after_it() {
        // Pages 1 | 2 3 | 4 5, counted from zero.
        assert_eq!([0, 1, 2, 3, 4].map(spread), [0, 1, 1, 2, 2]);
        let ends = [true, false, true, false, true];
        assert_eq!([0, 1, 2, 3, 4].map(ends_spread), ends);
    }
}
