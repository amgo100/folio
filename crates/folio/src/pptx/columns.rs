//! Text boxes in columns that are as tall as their columns and grow with
//! their text (SPEC §13.2, D-1902-1).
//!
//! PowerPoint fills the first column of a text box to the box's foot before
//! it starts the next, so a box as tall as the slide's body keeps a short
//! set in its first column. In a box shorter than its text it shares the
//! text out over the columns, as evenly as it can. So a box a little too
//! short sets the columns layout does, and one a line too tall does not:
//! the heights here are PowerPoint's own, of the spacing its lines have, and
//! err on the short side.

use std::collections::HashMap;

use folio_component::Location;
use folio_ooxml::deck::{Anchor, Bullet, DeckSlide, Frame, Paragraph, TextBody};

use super::fit::INSET_Y;
use super::lines::percent_share;
use super::measured::Measured;
use super::seat::{TEXT_SLACK, across};

/// The steps' texts by their step and area, `None` for the body, with how
/// tall each one's columns are, in EMU: `None` where its box should stay as
/// tall as it is ([`tallest`]).
pub(super) type Heights = HashMap<(u32, Option<usize>), Option<i64>>;

/// Where the text of a slide's body (`None`) or of its `n`th area stands in
/// its box where it does not say itself.
pub(super) type Anchors<'a> = &'a dyn Fn(&DeckSlide, Option<usize>) -> Option<Anchor>;

/// How tall PowerPoint sets the tallest column of a text that layout set in
/// columns, in EMU. `None` where its box should stay as tall as it is:
/// where layout did not measure it, or sets something that is not text
/// (`laid`), such as a picture, among its columns.
pub(super) fn tallest(
    text: &TextBody,
    owners: &[Location],
    laid: &[Location],
    measured: Measured<'_>,
    scale: (f64, f64),
) -> Option<i64> {
    let count = text.columns?.count.max(1) as usize;
    if text.paragraphs.is_empty() || text.paragraphs.len() != owners.len() {
        return None;
    }
    // The boxes of its blocks, one in each column a block stands in.
    let mut pieces: Vec<Frame> = Vec::new();
    let mut on: Option<usize> = None;
    let mut columns: Vec<i64> = Vec::new();
    // The space above each piece and its height, in the order of the text.
    let mut run: Vec<(i64, i64)> = Vec::new();
    for (i, (paragraph, owner)) in text.paragraphs.iter().zip(owners).enumerate() {
        // A block's later paragraphs are in its boxes already.
        if owners[..i].contains(owner) {
            continue;
        }
        let boxes = measured.extents.get(owner)?;
        for (n, (page, frame)) in boxes.iter().enumerate() {
            if *on.get_or_insert(*page) != *page {
                return None;
            }
            let height = text_height(paragraph, *owner, *frame, measured, scale);
            let below = pieces
                .last()
                .is_some_and(|p| across(*p, *frame) && frame.y + TEXT_SLACK >= p.y + p.height);
            let space = paragraph.space_before.or(paragraph.own_space);
            let space = i64::from(space.filter(|_| n == 0).unwrap_or(0)) * 127;
            run.push((space, height));
            match columns.last_mut().filter(|_| below) {
                Some(column) => *column += space + height,
                None => columns.push(height),
            }
            pieces.push(*frame);
        }
    }
    let on = on?;
    let among = |f: &Frame| {
        pieces.iter().any(|p| across(*p, *f))
            && pieces.iter().any(|p| f.y < p.y + p.height)
            && pieces.iter().any(|p| p.y < f.y + f.height)
    };
    if measured
        .laid(owners, laid)
        .iter()
        .any(|(_, page, f)| *page == on && among(f))
    {
        return None;
    }
    // Sets one below the other are one text to PowerPoint, which shares it
    // out over the columns anew.
    match columns.len() > count {
        true => Some(shared(&run, count)),
        false => columns.into_iter().max(),
    }
}

/// The least height of `count` columns that hold the pieces of `run` in
/// order, each a space, left out at the top of a column, and a height.
fn shared(run: &[(i64, i64)], count: usize) -> i64 {
    let fits = |tall: i64| {
        let (mut columns, mut used) = (1, 0);
        for (i, (space, height)) in run.iter().enumerate() {
            if i > 0 && used + space + height > tall {
                (columns, used) = (columns + 1, *height);
            } else {
                used += height + if i > 0 { *space } else { 0 };
            }
        }
        columns <= count
    };
    let mut low = run.iter().map(|(_, height)| *height).max().unwrap_or(0);
    let mut high = run
        .iter()
        .map(|(space, height)| space + height)
        .sum::<i64>();
    while low < high {
        let middle = low + (high - low) / 2;
        match fits(middle) {
            true => high = middle,
            false => low = middle + 1,
        }
    }
    low
}

/// How tall PowerPoint sets a block's text in a box of layout's.
fn text_height(
    paragraph: &Paragraph,
    owner: Location,
    frame: Frame,
    measured: Measured<'_>,
    scale: (f64, f64),
) -> i64 {
    let tighter = measured.tighter(owner);
    let squeezed = (frame.height as f64 * scale.1 * tighter) as i64;
    let first = measured.extents.first_lines.get(&owner);
    let whole = measured.extents.get(&owner).and_then(|e| e.first());
    let (Some(first), Some((_, whole))) = (first, whole) else {
        return squeezed;
    };
    // A formula may make its line taller, by as much as layout says.
    if !paragraph.math.is_empty() || whole.height <= 0 {
        return squeezed;
    }
    // The lines of a later box, in proportion to the first's.
    let share = frame.height as f64 / whole.height as f64;
    let lines = (first.lines as f64 * share).round().max(1.0);
    let spaced = percent_share(measured.percent(owner));
    let line = match (paragraph.line_spacing, measured.singles.get(&owner)) {
        (Some(exact), _) => i64::from(exact) * 127,
        (None, Some(single)) => (*single as f64 * spaced).round() as i64,
        (None, None) => return squeezed,
    };
    if paragraph.line_spacing.is_some() {
        return lines as i64 * line;
    }
    // A line is as tall as its largest text. Layout does not say how many
    // lines hold text larger than the block's, so one is taken to: a box
    // too short does no harm.
    let runs = paragraph.runs.iter().filter(|r| !r.text.trim().is_empty());
    let sizes: Vec<Option<u32>> = runs.map(|r| r.style.size).collect();
    let largest = sizes.iter().flatten().max().copied();
    let tall = largest.map_or(line, |size| {
        (f64::from(size) * 127.0 * 1.2 * spaced).round() as i64
    });
    let line = match sizes.contains(&None) {
        true => line,
        false => line.min(tall),
    };
    lines as i64 * line + (tall - line).max(0)
}

/// Makes a text's box as tall as its columns, `height`, and has it grow
/// with them; `frame` is the one it has. It stays where its text is
/// anchored. One that would be no shorter, or whose text is shrunk to it,
/// stays as it is.
fn grow(
    text: &mut TextBody,
    frame: Frame,
    height: Option<i64>,
    anchor: Option<Anchor>,
) -> Option<Frame> {
    let height = height.map(|h| h + 2 * INSET_Y);
    let height = height.filter(|h| text.grows && text.shrink.is_none() && *h < frame.height);
    let Some(height) = height else {
        text.grows = false;
        return None;
    };
    Some(resized(frame, height, text.anchor.or(anchor)))
}

/// Gives the boxes [`grow_all`] sized the heights of the steps the slide
/// shows, where those are not all of its source's.
pub(super) fn settle(
    slide: &mut DeckSlide,
    areas: &[usize],
    heights: &Heights,
    steps: std::ops::RangeInclusive<u32>,
    anchors: Anchors<'_>,
) {
    let inherited = anchors(slide, None);
    let of_areas: Vec<_> = (0..slide.areas.len())
        .map(|n| anchors(slide, Some(n)))
        .collect();
    if let (Some(text), Some(frame)) = (&slide.body, &mut slide.body_frame)
        && let Some(height) = most(heights, None, &steps).filter(|_| text.grows)
    {
        *frame = resized(*frame, height + 2 * INSET_Y, text.anchor.or(inherited));
    }
    for ((text, area), inherited) in slide.areas.iter_mut().zip(areas).zip(of_areas) {
        if let Some(height) = most(heights, Some(*area), &steps).filter(|_| text.body.grows) {
            let anchor = text.body.anchor.or(inherited);
            text.frame = resized(text.frame, height + 2 * INSET_Y, anchor);
        }
    }
}

/// The height of the tallest columns of an area's text on `steps`.
fn most(
    heights: &Heights,
    area: Option<usize>,
    steps: &std::ops::RangeInclusive<u32>,
) -> Option<i64> {
    let of = heights
        .iter()
        .filter(|((step, of), _)| *of == area && steps.contains(step));
    // On none of them where one's box should stay tall.
    let of: Option<Vec<i64>> = of.map(|(_, height)| *height).collect();
    of?.into_iter().max()
}

/// `frame` at another height, where its text's anchor keeps it.
fn resized(frame: Frame, height: i64, anchor: Option<Anchor>) -> Frame {
    let spare = frame.height - height;
    let down = match anchor {
        Some(Anchor::Middle) => spare / 2,
        Some(Anchor::Bottom) => spare,
        Some(Anchor::Top) | None => 0,
    };
    Frame {
        y: frame.y + down,
        height,
        ..frame
    }
}

/// Makes the boxes of the texts in columns of a slide's steps as tall as
/// the tallest step's columns, so that a box all of them share does not
/// change between them.
pub(super) fn grow_all(
    slide: &mut DeckSlide,
    body: Frame,
    areas: &[usize],
    heights: &Heights,
    anchors: Anchors<'_>,
) {
    let most = |area| most(heights, area, &(0..=u32::MAX));
    let inherited = anchors(slide, None);
    let of_areas: Vec<_> = (0..slide.areas.len())
        .map(|n| anchors(slide, Some(n)))
        .collect();
    if let Some(text) = &mut slide.body {
        let frame = slide.body_frame.unwrap_or(body);
        if let Some(frame) = grow(text, frame, most(None), inherited) {
            slide.body_frame = Some(frame);
        }
    }
    for ((text, area), inherited) in slide.areas.iter_mut().zip(areas).zip(of_areas) {
        if let Some(frame) = grow(&mut text.body, text.frame, most(Some(*area)), inherited) {
            text.frame = frame;
            text.moved = true;
        }
    }
}

/// The space above each paragraph that starts a column on a step of a slide,
/// where layout keeps none: that of the text's other paragraphs of its
/// kind. PowerPoint drops it at the top of a column too, and an edit may
/// move the paragraph down one. Each step of the slide takes the same, so
/// that a paragraph does not change between them.
#[derive(Debug, Default)]
pub(super) struct Tops {
    /// The blocks that start a column on a step, with their kinds.
    tops: HashMap<Location, Kind>,
    /// The spaces above the others, by block and kind, as
    /// [`Paragraph::space_before`] and [`Paragraph::own_space`].
    others: Vec<(Location, Kind, Space)>,
}

/// A paragraph's `space_before` and `own_space`.
type Space = (Option<u32>, Option<u32>);

/// A paragraph's level, whether it has a bullet or number, and whether its
/// space is set for the slide rather than its own.
type Kind = (u8, bool, bool);

fn kind(paragraph: &Paragraph) -> Kind {
    let bullet = paragraph.bullet != Bullet::None;
    (paragraph.level, bullet, paragraph.space_before.is_some())
}

impl Tops {
    /// Reads a step's text.
    pub(super) fn add(&mut self, text: &TextBody, owners: &[Location], measured: Measured<'_>) {
        if text.paragraphs.len() != owners.len() {
            return;
        }
        let boxes = |i: usize| measured.extents.get(&owners[i]);
        for (i, paragraph) in text.paragraphs.iter().enumerate().skip(1) {
            if owners[..i].contains(&owners[i]) {
                continue;
            }
            let before = boxes(i - 1).and_then(|e| e.last());
            let top = before
                .zip(boxes(i).and_then(|e| e.first()))
                .is_some_and(|((p, a), (q, b))| p == q && b.y + TEXT_SLACK < a.y + a.height);
            if top {
                self.tops.insert(owners[i], kind(paragraph));
                continue;
            }
            // Not the room kept for what layout sets between the two
            // (D-1432-1), which is more than the block's own space.
            let (before, own) = (paragraph.space_before, paragraph.own_space);
            if before.is_none_or(|before| own.is_some_and(|own| before <= own)) {
                self.others
                    .push((owners[i], kind(paragraph), (before, own)));
            }
        }
    }

    /// Gives a step's paragraphs their spaces.
    pub(super) fn space(&self, text: &mut TextBody, owners: &[Location]) {
        if text.paragraphs.len() != owners.len() {
            return;
        }
        for (paragraph, owner) in text.paragraphs.iter_mut().zip(owners) {
            let Some(top) = self.tops.get(owner).filter(|top| **top == kind(paragraph)) else {
                continue;
            };
            let others = self.others.iter();
            let space = others
                .filter(|(at, kind, _)| kind == top && !self.tops.contains_key(at))
                .map(|(.., space)| *space)
                // Not what stands between two sets or lists.
                .min_by_key(|(before, own)| before.or(*own));
            if let Some((before, own)) = space {
                (paragraph.space_before, paragraph.own_space) = (before, own);
            }
        }
    }
}
