//! Text boxes in columns that are as tall as their columns and grow with
//! their text (SPEC §13.2, D-1902-1).
//!
//! PowerPoint fills the first column of a text box to the box's foot before
//! it starts the next, so a box as tall as the slide's body keeps a short
//! set in its first column. In a box shorter than its text it shares the
//! text out over the columns, as evenly as it can. So a box a little too
//! short sets the columns layout does, and one a line too tall does not:
//! the heights here are PowerPoint's own, of its single line spacing, and
//! err on the short side.

use super::*;

/// The steps' texts by their step and area, `None` for the body, with how
/// tall each one's columns are, in EMU.
pub(super) type Heights = HashMap<(u32, Option<usize>), i64>;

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
                .is_some_and(|p| frame.y + TEXT_SLACK >= p.y + p.height);
            match columns.last_mut().filter(|_| below) {
                Some(column) => {
                    let space = paragraph.space_before.or(paragraph.own_space);
                    let space = space.filter(|_| n == 0).unwrap_or(0);
                    *column += i64::from(space) * 127 + height;
                }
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
    // Sets one below the other are one text to PowerPoint.
    match columns.len() > count {
        true => Some(columns.iter().sum::<i64>() / count as i64),
        false => columns.into_iter().max(),
    }
}

/// How tall PowerPoint sets a block's text in a box of layout's.
fn text_height(
    paragraph: &Paragraph,
    owner: Location,
    frame: Frame,
    measured: Measured<'_>,
    scale: (f64, f64),
) -> i64 {
    let tighter = measured.tighter.get(&owner).copied().unwrap_or(1.0);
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
    let line = match (paragraph.line_spacing, measured.singles.get(&owner)) {
        (Some(exact), _) => i64::from(exact) * 127,
        (None, Some(single)) => *single,
        (None, None) => return squeezed,
    };
    lines as i64 * line
}

/// Makes a text's box as tall as its columns, `height`, and has it grow
/// with them; `frame` is the one it has. It stays where its text is
/// anchored. One that would be no shorter, or whose text is shrunk to it,
/// stays as it is.
fn grow(text: &mut TextBody, frame: Frame, height: Option<i64>) -> Option<Frame> {
    let height = height.map(|h| h + 2 * INSET_Y);
    let height = height.filter(|h| text.grows && text.shrink.is_none() && *h < frame.height);
    let Some(height) = height else {
        text.grows = false;
        return None;
    };
    Some(resized(text, frame, height))
}

/// Gives the boxes [`grow_all`] sized the heights of the steps the slide
/// shows, where those are not all of its source's.
pub(super) fn settle(
    slide: &mut DeckSlide,
    areas: &[usize],
    heights: &Heights,
    steps: std::ops::RangeInclusive<u32>,
) {
    if let (Some(text), Some(frame)) = (&slide.body, &mut slide.body_frame)
        && let Some(height) = most(heights, None, &steps).filter(|_| text.grows)
    {
        *frame = resized(text, *frame, height + 2 * INSET_Y);
    }
    for (text, area) in slide.areas.iter_mut().zip(areas) {
        if let Some(height) = most(heights, Some(*area), &steps).filter(|_| text.body.grows) {
            text.frame = resized(&text.body, text.frame, height + 2 * INSET_Y);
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
    of.map(|(_, height)| *height).max()
}

/// `frame` at another height, in the place its text's anchor gives it.
fn resized(text: &TextBody, frame: Frame, height: i64) -> Frame {
    let spare = frame.height - height;
    let down = match text.anchor {
        Some(folio_ooxml::deck::Anchor::Middle) => spare / 2,
        Some(folio_ooxml::deck::Anchor::Bottom) => spare,
        Some(folio_ooxml::deck::Anchor::Top) | None => 0,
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
pub(super) fn grow_all(slide: &mut DeckSlide, body: Frame, areas: &[usize], heights: &Heights) {
    let most = |area| most(heights, area, &(0..=u32::MAX));
    if let Some(text) = &mut slide.body {
        let frame = slide.body_frame.unwrap_or(body);
        if let Some(frame) = grow(text, frame, most(None)) {
            slide.body_frame = Some(frame);
        }
    }
    for (text, area) in slide.areas.iter_mut().zip(areas) {
        if let Some(frame) = grow(&mut text.body, text.frame, most(Some(*area))) {
            text.frame = frame;
            text.moved = true;
        }
    }
}

/// Gives the paragraphs that start a column in layout, which keeps no space
/// above them, the space the text's other paragraphs of their kind have:
/// PowerPoint drops it at the top of a column too, and an edit may move them
/// down one.
pub(super) fn space_tops(text: &mut TextBody, owners: &[Location], measured: Measured<'_>) {
    if text.paragraphs.len() != owners.len() {
        return;
    }
    let first = |i: usize| measured.extents.get(&owners[i]).and_then(|e| e.first());
    let last = |i: usize| measured.extents.get(&owners[i]).and_then(|e| e.last());
    let tops: Vec<bool> = (0..owners.len())
        .map(|i| {
            let before = i.checked_sub(1).and_then(last);
            before.zip(first(i)).is_none_or(|((p, a), (q, b))| {
                owners[i] != owners[i - 1] && (p != q || b.y + TEXT_SLACK < a.y + a.height)
            })
        })
        .collect();
    for i in 1..owners.len() {
        let space = |p: &Paragraph| p.space_before.or(p.own_space).unwrap_or(0);
        let kind = |p: &Paragraph| (p.level, p.bullet == Bullet::None);
        let donor = (1..owners.len())
            .filter(|j| !tops[*j] && kind(&text.paragraphs[*j]) == kind(&text.paragraphs[i]))
            // Not what stands between two sets or lists.
            .min_by_key(|j| space(&text.paragraphs[*j]));
        if let (true, Some(j)) = (tops[i], donor) {
            let from = &text.paragraphs[j];
            let (before, own) = (from.space_before, from.own_space);
            let to = &mut text.paragraphs[i];
            (to.space_before, to.own_space) = (before, own);
        }
    }
}
