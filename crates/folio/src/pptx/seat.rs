//! Setting a slide's text where Folio's layout has it, beside content
//! placed around it.

use folio_component::Location;
use folio_core::layout::AlignContent;
use folio_ooxml::deck::{Bullet, Frame, TextBody};

use super::fit::{INSET_X, INSET_Y};
use super::lines::LineSet;
use super::measured::{Measured, rounded_space, space_points};

/// Where text stands in its shape, for the `align-content` of the slide,
/// block or cell it is the content of (D-1634-2).
pub(super) fn anchor(align: AlignContent) -> Option<folio_ooxml::deck::Anchor> {
    use folio_ooxml::deck::Anchor;
    match align {
        AlignContent::Start => None,
        AlignContent::Center => Some(Anchor::Middle),
        AlignContent::End => Some(Anchor::Bottom),
    }
}

/// Where a slide's body starts relative to where Folio's layout sets its
/// text ([`body_at_text`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Lift {
    /// Nothing is placed beside the text: the body keeps its frame.
    Nothing,
    /// The text starts where the placeholder does: the body keeps its
    /// frame, whose first line is where layout sets it.
    There,
    /// Where layout sets the text, in this frame.
    At(Frame),
}

impl Lift {
    /// The frame of a step's text whose lift this is, where a step of the
    /// slide is lifted to `lowest`: its own where every step has its own
    /// layout (`stepped`).
    pub(super) fn frame(self, stepped: bool, lowest: Frame) -> Option<Frame> {
        match (stepped, self) {
            (true, Self::At(own)) => Some(own),
            (true, Self::Nothing | Self::There) => None,
            _ => Some(lowest),
        }
    }
}

/// The lowest frame a step's text is lifted to, if one is.
pub(super) fn lowest(lifts: &[Lift]) -> Option<Frame> {
    let mut lowest: Option<Frame> = None;
    for lift in lifts {
        if let Lift::At(at) = lift
            && lowest.is_none_or(|l| at.y > l.y)
        {
            lowest = Some(*at);
        }
    }
    lowest
}

/// The least height, inside its insets, of the frame of a text that is set
/// where layout sets it with nothing above it: 8pt, a small line, in EMU.
const LEAST_ROOM: i64 = 101_600;

/// The height below which the frame of a text under a shape reaches past the
/// placeholder's foot to where layout ends the text, where that is lower: half
/// an inch.
const LOW_ROOM: i64 = 457_200;

/// A text of a step's slide, its body or an area's, and where layout sets
/// it and what is beside it.
pub(super) struct Seat<'a> {
    /// The block each of its paragraphs is the content of.
    pub owners: &'a [Location],
    /// What layout places beside it, not in a placeholder.
    pub laid: &'a [Location],
    /// All that leaves it.
    pub elsewhere: &'a [Location],
    /// Whether shapes stand on its lines, or behind them.
    pub lined: bool,
    /// Where its blocks start and end across the slide on any step.
    pub sides: Option<(i64, i64)>,
    /// Where it stands in its area.
    pub align: AlignContent,
    /// How far down layout moves it to align it, if it does, and whether
    /// PowerPoint's own anchor would not set it there on every step.
    pub moved: Option<(i64, bool)>,
    /// Whether text with nothing beside it stands where layout sets it too
    /// (D-1969-1), not where its placeholder starts, as on a template and
    /// beside a picture in its placeholder.
    pub alone: bool,
}

impl Seat<'_> {
    /// Anchors the text and gives its paragraphs the room of what layout
    /// sets between them; where it starts relative to `frame`.
    pub(super) fn set(
        &self,
        text: &mut TextBody,
        frame: Frame,
        measured: Measured<'_>,
        scale: (f64, f64),
    ) -> Lift {
        let owners = self.owners;
        // The paragraphs whose lines are set exactly where shapes stand on
        // them: not where a formula may make a line taller, which an exact
        // spacing would not let it be.
        let exact: Vec<bool> = text
            .paragraphs
            .iter()
            .map(|p| self.lined && p.math.is_empty())
            .collect();
        let measured = Measured {
            exact: &exact,
            // Where its blocks are not known, its lines keep PowerPoint's
            // spacing.
            natural: measured.natural || text.paragraphs.len() != owners.len(),
            ..measured
        };
        let lift = body_at_text(
            frame,
            owners,
            (self.laid, self.lined.then_some(self.sides)),
            measured,
            scale,
            // Text that PowerPoint's own anchor aligns keeps its placeholder.
            match self.moved {
                None => (0, self.alone),
                Some(moved) => moved,
            },
        );
        // Text in columns spans its column set, which PowerPoint divides.
        let stands = match lift {
            Lift::At(at) => Some(at),
            Lift::There => Some(frame),
            Lift::Nothing => None,
        };
        let lift = match (stands, text.columns) {
            (Some(at), Some(columns)) if self.lined => {
                let (left, width) = measured
                    .column_set(owners, columns, scale)
                    .map_or((at.x, at.width), |(left, width)| {
                        (left - INSET_X, width + 2 * INSET_X)
                    });
                let at = Frame {
                    x: left,
                    width,
                    ..at
                };
                match starts_alike(at, frame) {
                    true => Lift::There,
                    false => Lift::At(at),
                }
            }
            _ => lift,
        };
        // Text alone in its area stands in its placeholder as PowerPoint's
        // own anchor sets it, and follows edits; text beside what layout
        // places stands where layout sets it.
        if let Some((_, uneven)) = self.moved {
            text.anchor = match uneven {
                true => Some(folio_ooxml::deck::Anchor::Top),
                false => anchor(self.align),
            };
        }
        // The room of what layout sets between two of its paragraphs, such
        // as a display formula or a drawing, before the second (D-1432-1).
        if text.paragraphs.len() != owners.len() {
            return lift;
        }
        // Its lines as far apart as layout's (D-1960-1).
        for (paragraph, owner) in text.paragraphs.iter_mut().zip(owners) {
            paragraph.line_percent = measured.line_percent(*owner);
        }
        // The space layout keeps above each block, and none between the
        // paragraphs of one.
        if let Some(spaces) = measured.spaces {
            for (i, (paragraph, owner)) in text.paragraphs.iter_mut().zip(owners).enumerate() {
                paragraph.own_space = match owners[..i].contains(owner) {
                    // A trailer below its element, which keeps its own.
                    _ if paragraph.own_space.is_some() => paragraph
                        .own_space
                        .map(|space| (f64::from(space) * scale.1).round() as u32),
                    true => Some(0),
                    false => spaces.get(owner).map(|space| rounded_space(*space, scale)),
                };
            }
        }
        // Text in a box drawn behind it stands inside the box.
        if self.lined {
            let across = match lift {
                Lift::At(at) => at,
                _ => frame,
            };
            let (left, right) = (across.x + INSET_X, across.x + across.width - INSET_X);
            let x = |v: i64| (v as f64 * scale.0).round() as i64;
            let past = |inset: i64| if inset > TEXT_SLACK { inset } else { 0 };
            // The column a box is in, whose sides PowerPoint measures from.
            let columns = text.columns.map(|c| {
                let count = i64::from(c.count.max(1));
                let width = (right - left - c.space * (count - 1)) / count;
                (width, (width + c.space).max(1), count)
            });
            let column = |at: i64| match columns {
                Some((width, step, count)) => {
                    let n = ((at - left + TEXT_SLACK) / step).clamp(0, count - 1);
                    (left + n * step, left + n * step + width)
                }
                None => (left, right),
            };
            for (paragraph, owner) in text.paragraphs.iter_mut().zip(owners) {
                let Some(around) = measured.boxed_in.get(owner) else {
                    continue;
                };
                let Some((_, f)) = measured.extents.get(around).and_then(|e| e.first()) else {
                    continue;
                };
                let (left, right) = column(x(f.x));
                let end = match measured.fitted.contains(around) && paragraph.align.is_none() {
                    true => 0,
                    false => right - x(f.x + f.width),
                };
                paragraph.inset = (past(x(f.x) - left), past(end));
            }
        }
        for (paragraph, gap) in text
            .paragraphs
            .iter_mut()
            .zip(measured.gaps(owners, self.elsewhere))
        {
            if let Some((_, from, to, _)) = gap {
                paragraph.space_before = Some(space_points(to - from, scale));
            }
        }
        // Where shapes stand on the text's lines, its lines as far apart as
        // layout sets them, and each block's text as far below the one
        // before as takes them to layout's baselines.
        if self.lined {
            let spaces = block_spaces(owners, measured);
            for ((paragraph, space), owner) in text.paragraphs.iter_mut().zip(spaces).zip(owners) {
                // Without exact lines, the room of what stands between is
                // reckoned as on any slide, above.
                if let Some((space, on_lines)) = space
                    && (on_lines || paragraph.space_before.is_none())
                {
                    paragraph.space_before = Some(space_points(space, scale));
                }
                if paragraph.math.is_empty() {
                    paragraph.line_spacing = measured.line_spacing(*owner);
                }
            }
        }
        lift
    }
}

/// How far below the top of a block what is laid out there may start and
/// still open it, such as a figure's padding above its picture: 12pt, in
/// EMU.
pub(super) const OPENS: i64 = 152_400;

/// How far the top of the text may stand from the placeholder's and leave
/// the placeholder where its layout puts it: 1pt, in EMU.
pub(super) const TEXT_SLACK: i64 = 12_700;

/// The height of what is laid out within a stretch of a page, what overlaps
/// counted once.
pub(super) fn laid_within(
    laid: &[(Location, usize, Frame)],
    page: usize,
    from: i64,
    to: i64,
) -> i64 {
    let mut cuts: Vec<(i64, i64)> = laid
        .iter()
        .filter(|(_, p, _)| *p == page)
        .map(|(_, _, f)| (f.y.max(from), (f.y + f.height).min(to)))
        .filter(|(a, b)| b > a)
        .collect();
    cuts.sort_unstable();
    let mut height = 0;
    let mut reached = i64::MIN;
    for (a, b) in cuts {
        let a = a.max(reached);
        if b > a {
            height += b - a;
            reached = b;
        }
    }
    height
}

/// The left edge and the width of the text of a slide whose lines shapes stand
/// on, across the slide, where layout says.
type Sides = Option<(i64, i64)>;

/// Where a slide's body starts on a slide where content is placed where
/// Folio's layout puts it (D-92-2): at the top of its text there, so that
/// the text and what is placed beside it stand as on the PDF slide, and
/// never above the foot of the pictures, tables and drawings layout sets
/// above all its text, beside the body (D-907-1, D-1432-1). Its frame runs
/// from there to the placeholder's foot, however little that leaves, as the
/// text is fitted to it by `slide-overflow` (#2082). Text that layout sets on
/// a later page than what stands above it starts below that. `Nothing` where
/// no such content is on the slide; `There` where the text starts where the
/// placeholder does.
/// `laid` are the slide's free items, placed where layout puts them.
/// `sides` is there where shapes stand on the text's own lines, as inline
/// boxes do (SPEC §7.2), or behind them, which the text must then start
/// where layout starts it to meet: where layout sets the text across the
/// slide.
/// `moved` is how far down layout moved it on a slide whose content it aligns
/// (`align-content`), whose frame is then as tall as before the move, as far
/// as the slide's body can be, and `alone` whether text with nothing beside it
/// is placed too.
fn body_at_text(
    frame: Frame,
    owners: &[Location],
    (laid, sides): (&[Location], Option<Sides>),
    measured: Measured<'_>,
    scale: (f64, f64),
    (moved, alone): (i64, bool),
) -> Lift {
    let laid = measured.laid(owners, laid);
    let lined = sides.is_some();
    if laid.is_empty() && !lined && !alone {
        return Lift::Nothing;
    }
    // The top of the text, on the first page it is on: below what is laid
    // out at the top of its block, such as the picture of a figure whose
    // caption is the text.
    let Some((page, top, above, blank)) = measured.start(owners, &laid) else {
        return Lift::Nothing;
    };
    // Layout's positions on the slide, as `boxes` scales them.
    let x = |v: i64| (v as f64 * scale.0).round() as i64;
    let y = |v: i64| (v as f64 * scale.1).round() as i64;
    let above_text = laid.iter().filter(|(_, p, f)| {
        (*p < page || (*p == page && f.y + f.height <= top))
            && x(f.x) < frame.x + frame.width
            && x(f.x + f.width) > frame.x
    });
    // On a page after what stands above it, which PowerPoint's one slide
    // does not have.
    let later = above_text.clone().any(|(_, p, _)| *p < page);
    // What breaks across pages is drawn where it starts.
    let drawn = |(l, _, f): &(Location, usize, Frame)| match later {
        true => laid.iter().find(|(of, ..)| of == l).map_or(*f, |l| l.2),
        false => *f,
    };
    let foot = above_text.map(drawn).map(|f| y(f.y + f.height)).max();
    // Its first line is below half its leading, which PowerPoint leaves out
    // but where the lines have layout's spacing.
    let top = top + above;
    // The placeholder's text starts its inset below its top. What is above
    // the text in its line may overlap what stands above, its inset too.
    let over = if blank > 0 { y(blank) + INSET_Y } else { 0 };
    let at = match foot {
        Some(foot) if later => foot,
        Some(foot) => (foot - over).max(y(top) - INSET_Y),
        None => y(top) - INSET_Y,
    };
    // Where shapes stand on the text's lines, across the page too, as wide
    // as layout sets the text, its inset either side.
    let (left, width) = match sides.flatten() {
        Some((l, r)) => {
            // Text in a box as wide as it may run on, to the frame's end.
            let r = r.min((frame.x + frame.width - INSET_X).max(l));
            (l - INSET_X, r - l + 2 * INSET_X)
        }
        None => (frame.x, frame.width),
    };
    let end = frame.y + frame.height + moved;
    let stands = Frame {
        x: left,
        y: at,
        width,
        height: end - at,
    };
    if starts_alike(stands, frame) {
        return Lift::There;
    }
    let inside = stands.height - 2 * INSET_Y;
    if foot.is_none_or(|foot| foot <= frame.y) {
        return match inside > LEAST_ROOM {
            true => Lift::At(stands),
            // Too little room below where layout sets the text, though
            // nothing above it pushes it there: the placeholder's frame.
            false => Lift::Nothing,
        };
    }
    if inside > LOW_ROOM {
        return Lift::At(stands);
    }
    // Near the placeholder's foot, or past that of a template's, which may
    // end higher than layout's: down to where layout ends the text. A last line
    // that fits there keeps its size: PowerPoint counts the whole leading
    // above it, and `slide-fit-margin` takes less than an inset's height.
    let ends = owners
        .iter()
        .filter_map(|owner| measured.extents.get(owner))
        .flatten()
        .filter(|(p, _)| *p == page && !later)
        .map(|(_, f)| y(f.y + f.height + above.max(0)) + 2 * INSET_Y)
        .max();
    let height = ends.map_or(stands.height, |ends| stands.height.max(ends - at));
    Lift::At(Frame {
        height: height.max(2 * INSET_Y),
        ..stands
    })
}

/// For each body paragraph that starts a block after another on the same
/// page, how far below the end of the text before PowerPoint must start it
/// for its lines to stand where layout sets them ([`Measured::on_lines`]),
/// in EMU; `None` for the first and for a later paragraph of a block.
/// Where a paragraph's spacing is not `exact`, its box stands for it.
/// With each, whether both texts' lines are set exactly.
fn block_spaces(owners: &[Location], measured: Measured<'_>) -> Vec<Option<(i64, bool)>> {
    let on_lines = |i: usize| {
        let alone = owners.iter().filter(|o| **o == owners[i]).count() == 1;
        (alone && measured.is_exact(i))
            .then(|| measured.on_lines(owners[i]))
            .flatten()
    };
    let boxed = |i: usize| measured.extents.get(&owners[i]);
    // The half leading that PowerPoint leaves out above and below lines in
    // its own spacing.
    let half = |i: usize| match measured.is_exact(i) {
        true => 0,
        false => measured.leadings.get(&owners[i]).map_or(0, |l| l / 2),
    };
    // How much deeper than layout's its last line is there.
    let deeper = |i: usize| match measured.is_exact(i) {
        true => 0,
        false => (measured.line_sets.get(&owners[i])).map_or(0, LineSet::deeper),
    };
    (0..owners.len())
        .map(|i| {
            let before = i.checked_sub(1).filter(|b| owners[*b] != owners[i])?;
            let own = on_lines(i);
            let (page, top) = match own {
                Some((page, top, _)) => (page, top),
                None => {
                    let (page, f) = boxed(i)?.first()?;
                    let line = measured.on_first_line(owners[i]);
                    let line = line.filter(|(p, ..)| p == page);
                    // Above the box already, at the top of a one-column set.
                    let above = match measured.extents.unled.contains(&owners[i]) {
                        true => 0,
                        false => half(i),
                    };
                    (*page, line.map_or(f.y + above, |(_, top, _)| top))
                }
            };
            let above = on_lines(before).filter(|(p, ..)| *p == page);
            let foot = match above {
                Some((.., foot)) => foot,
                None => {
                    // Below the box already, at the foot of a set.
                    let below = match measured.extents.unled_below.contains(&owners[before]) {
                        true => 0,
                        false => half(before),
                    };
                    boxed(before)?
                        .iter()
                        .filter(|(p, _)| *p == page)
                        .map(|(_, f)| f.y + f.height - below + deeper(before))
                        .max()?
                }
            };
            Some(((top - foot).max(0), own.is_some() && above.is_some()))
        })
        .collect()
}

/// Sets the list items of a text whose lines shapes stand on where layout
/// sets them, its text starting `left` EMU from the slide's left: each
/// marker and what follows it where layout has them, and the lines after
/// under the one or the other, as the marker hangs or stands in the line,
/// rather than at the indents of the slide master's levels, which are
/// PowerPoint's own (#1728). `width` is how wide the text is inside its
/// box, whose columns, if it has them, PowerPoint indents items in.
pub(super) fn hang_items(
    text: &mut TextBody,
    owners: &[Location],
    (left, width): (i64, i64),
    measured: Measured<'_>,
    scale: (f64, f64),
) {
    if text.paragraphs.len() != owners.len() {
        return;
    }
    // From one column's left to the next's.
    let step = text.columns.map(|c| {
        let count = i64::from(c.count.max(1));
        (width - c.space * (count - 1)) / count + c.space
    });
    for (i, (paragraph, owner)) in text.paragraphs.iter_mut().zip(owners).enumerate() {
        let Some((_, frame)) = measured.extents.get(owner).and_then(|e| e.first()) else {
            continue;
        };
        let x = |v: i64| (v as f64 * scale.0).round() as i64 - left;
        // Where its column starts.
        let column = match step.filter(|step| *step > 0) {
            Some(step) => (x(frame.x).max(0) + TEXT_SLACK) / step * step,
            None => 0,
        };
        // From the box it stands in, whose side it is as far in from too.
        let inside = paragraph.inset.0.max(0);
        let x = |v: i64| x(v) - column - inside;
        let first = !owners[..i].contains(owner);
        let marker = measured.extents.first_lines.get(owner);
        let marker = marker.and_then(|line| line.marker).filter(|_| first);
        if let Some((start, after)) = marker {
            // The left side of a box that starts the words is the spacing
            // of a zero-width space before them.
            let side = paragraph.runs.first().filter(|r| r.text == "\u{200B}");
            let side = side.and_then(|r| r.style.spacing).unwrap_or(0);
            let after = x(after) - i64::from(side) * folio_ooxml::content::EMU_PER_PT / 100;
            let (start, after) = (x(start).max(0), after.max(0));
            let gutter = (after - start).max(0);
            paragraph.hang = Some(match paragraph.hang {
                Some(_) => (after, gutter),
                None => (start, -gutter),
            });
        } else if paragraph.level > 0
            && paragraph.bullet == Bullet::None
            && paragraph.hang.is_none()
        {
            // A later paragraph of an item, under its text.
            paragraph.hang = Some((x(frame.x).max(0), 0));
        }
    }
}

/// The stretch across the slide that the text of a text box takes: the
/// boxes of areas side by side reach into each other, their text does not.
pub(super) fn text_across(frame: Frame) -> Frame {
    Frame {
        x: frame.x + INSET_X,
        width: frame.width - 2 * INSET_X,
        ..frame
    }
}

/// Whether text starts at the same place in two frames and runs as wide.
fn starts_alike(a: Frame, b: Frame) -> bool {
    [(a.x, b.x), (a.y, b.y), (a.width, b.width)]
        .iter()
        .all(|(a, b)| (a - b).abs() <= TEXT_SLACK)
}

/// Whether two frames stand one above the other, not side by side.
pub(super) fn across(a: Frame, b: Frame) -> bool {
    a.x < b.x + b.width && b.x < a.x + a.width
}

/// The frame of a title that PowerPoint may not set at the top of it, a
/// template's or one its area's rule aligns, on a slide whose body
/// ([`body_at_text`]), or a shape layout sets below the title, starts above
/// the foot of the room of its title placeholder's text: the placeholder's
/// frame, its text's room ending where that starts, so that the title,
/// wherever in it, keeps clear of it as on the PDF slide, and starting higher
/// where it would be thinner than a line or than `least`. Only the inset below
/// its text reaches further, as the boxes of areas one below the other reach
/// into each other (#1903). `None` where the body starts below that room or
/// above the frame's top.
pub(super) fn title_above(title: Frame, body_top: i64, least: i64) -> Option<Frame> {
    // Never thinner than a line of a large title with its insets: a frame
    // that would be starts higher, as far as the slide's top.
    const THINNEST: i64 = 2 * INSET_Y + 304_800;
    let foot = body_top + INSET_Y;
    (body_top > title.y && foot < title.y + title.height).then(|| {
        let y = title.y.min(foot - least.max(THINNEST)).max(title.y.min(0));
        Frame {
            y,
            height: foot - y,
            ..title
        }
    })
}
