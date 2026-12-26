//! Setting lines (SPEC §7.2): a line of a broken paragraph as glyph runs,
//! in visual order, with its interword spaces stretched or shrunk as the
//! paragraph builder decided, tracking, and the hyphens its breaks add.

use std::ops::Range;

use ecow::{EcoString, EcoVec};
use folio_component::{
    Abs, Em, FontId, Fragment, FragmentItem, Glyph, GlyphRun, Location, ObjectBox, Paint, Point,
    Size,
};
use folio_text::{Item, ItemKind, SegmentKind, Shaped};

use super::cut::Clusters;
use super::flow::{ParagraphInfo, em, glyphs};
use super::inline::{self, LinePart};
use crate::text::{TextRunIn, TextSource};

/// Sets line `index` of a paragraph with its baseline at `baseline`, adding
/// its glyph runs to `out`. Positions are from the top-left of the body.
pub(super) fn set_line(
    info: &ParagraphInfo,
    index: usize,
    baseline: Abs,
    out: &mut Vec<(Point, FragmentItem)>,
) {
    let shaped = &info.shaped;
    let text = shaped.text();
    let line = &info.layout.lines[index];
    let rtl = shaped.level % 2 == 1;
    let slot = info.line_slot(index);
    let mut pen = slot.offset + line.x;
    // Hanging markers start the gutter's width before the text, which
    // starts at the gutter's end, or after them where they are wider
    // (SPEC §4.5).
    let mut hang = info
        .style
        .hang
        .filter(|_| index == 0 && !rtl)
        .map(|h| (h.end, pen + info.indent + h.gutter));
    if index == 0 && !rtl {
        pen += info.indent;
    }
    // The boxes of inline elements are drawn behind the line's text.
    let first_item = out.len();
    let mut frame = Frame {
        parts: inline::line_parts(&info.boxes, line.range.start..line.content_end),
        info,
        pending: None,
    };
    let mut runs = Runs {
        text,
        baseline,
        out,
        current: None,
        run_ins: &info.run_ins,
        run_in: None,
        placed: Vec::new(),
    };
    // A block trailer on the line is set flush with the end of the slot
    // (SPEC §5.1, §5.2): what the line leaves of its slot comes before it.
    // One that hangs in the margin stands past the paragraph's whole width,
    // also where the line is narrower beside a float (§7.7).
    let end = match info.style.hung_from {
        Some(_) => info.slot.offset + info.slot.width - slot.offset,
        None => slot.width,
    };
    let mut trailer = info
        .trailer
        .filter(|&at| !rtl && line.range.contains(&at) && at < line.content_end)
        .map(|at| (at, (end - line.x - line.width).max(Abs::zero())));

    // A hyphen at the left: the repeated one of a left-to-right line, or
    // the inserted one of a right-to-left line.
    let segments = &shaped.paragraph.segments;
    let segment_at = |offset: usize| {
        segments
            .partition_point(|s| s.range.end < offset)
            .min(segments.len().saturating_sub(1))
    };
    // The explicit hyphen a line repeats, which shows the hyphen that ends
    // the line before, and the one a break inserts, which shows no text.
    let start_hyphen = if line.repeated_hyphen {
        let end = shaped.paragraph.before_anchors(line.range.start);
        text[..end]
            .chars()
            .next_back()
            .map(|c| (end - c.len_utf8()..end, c))
    } else {
        None
    };
    let end_hyphen = line
        .hyphen
        .then_some((line.content_end..line.content_end, '-'));
    let (left, right) = if rtl {
        (end_hyphen, start_hyphen)
    } else {
        (start_hyphen, end_hyphen)
    };
    if let Some((shows, c)) = left {
        pen = runs.hyphen(info, segment_at(shows.end), shows, c, pen);
    }

    for (piece, level) in shaped.visual_runs(line.range.clone()) {
        let range = piece.start..piece.end.min(line.content_end);
        if range.is_empty() {
            continue;
        }
        // A trailer that starts with this piece shifts it, whatever the
        // piece draws, after the boxes that end before it.
        if trailer.is_some_and(|(at, _)| range.start >= at) {
            pen = frame.settle(&mut runs, None, pen);
        }
        if let Some((at, shift)) = trailer
            && range.start >= at
        {
            runs.flush();
            pen += shift;
            trailer = None;
        }
        let i = shaped
            .items
            .partition_point(|it| it.range.end <= range.start);
        let Some(item) = shaped.items.get(i) else {
            continue;
        };
        let Some((item_glyphs, units_per_em)) = glyphs(&item.kind) else {
            // Objects without a size are as wide as nothing, and missing
            // text is drawn as nothing.
            if matches!(item.kind, ItemKind::Object) && !info.objects.is_empty() {
                // An anchor that draws nothing has no tracking either.
                let tracking = info
                    .segments
                    .get(item.segment)
                    .filter(|_| !segments[item.segment].is_hidden())
                    .map_or(Abs::zero(), |paint| paint.tracking);
                let mut at: Vec<usize> = text[range.clone()]
                    .char_indices()
                    .map(|(i, _)| range.start + i)
                    .collect();
                if level % 2 == 1 {
                    at.reverse();
                }
                let rtl_run = level % 2 == 1;
                for at in at {
                    let chars = at..at + text[at..].chars().next().map_or(0, char::len_utf8);
                    pen = frame.settle(&mut runs, Some(&chars), pen);
                    runs.enter(chars.start);
                    pen = past_markers(&mut hang, &mut runs, at, pen);
                    pen = frame.open(&mut runs, &chars, rtl_run, pen);
                    let from = pen;
                    pen = runs.object(info, line.heights, at, tracking, pen);
                    frame.covered(&chars, from, pen);
                    frame.pending = Some((chars, rtl_run));
                }
            }
            continue;
        };
        let Some(paint) = info.segments.get(item.segment) else {
            continue;
        };
        let Some(face) = paint.face else {
            continue;
        };
        let size = paint.size;
        let rtl_run = level % 2 == 1;
        let mut last_cluster = None;
        for placed in line_glyphs(shaped, item, item_glyphs, units_per_em, range) {
            let Placed {
                glyph: g,
                cluster,
                end,
                units_per_em,
            } = placed;
            let chars = cluster..end.min(text.len());
            pen = frame.settle(&mut runs, Some(&chars), pen);
            runs.enter(chars.start);
            pen = past_markers(&mut hang, &mut runs, cluster, pen);
            if let Some((at, shift)) = trailer
                && cluster >= at
            {
                // A run of its own, which starts where the trailer does.
                runs.flush();
                pen += shift;
                trailer = None;
            }
            let mut advance = em(g.x_advance, units_per_em).at(size);
            if last_cluster != Some(cluster) {
                last_cluster = Some(cluster);
                if let Some(gap) = paint.gap {
                    advance = gap;
                }
                let chars = &text[cluster..end.min(text.len())];
                let tracked = chars.chars().filter(|&c| c != '\u{2028}').count();
                let natural = advance + paint.tracking;
                if paint.gap.is_none() {
                    advance += paint.tracking * tracked as f64;
                }
                // The space after hanging markers is not stretched: the
                // text after it starts at the gutter's end.
                // Nor is a horizontal space, which is as wide as it says.
                if matches!(chars, " " | "\u{A0}")
                    && paint.gap.is_none()
                    && hang.is_none_or(|(end, _)| cluster >= end)
                {
                    advance += line.space(natural) - natural;
                }
            }
            let glyph = Glyph {
                id: u16::try_from(g.id).unwrap_or(0),
                x_advance: per_em(advance, size),
                x_offset: em(g.x_offset, units_per_em),
                y_offset: em(g.y_offset, units_per_em),
                range: 0..0,
                source: info.source(cluster..end.min(text.len())),
            };
            let instance = instance(&info.sources, cluster..end.min(text.len()));
            pen = frame.open(&mut runs, &chars, rtl_run, pen);
            let from = pen;
            pen = runs.push(
                Key {
                    face,
                    size,
                    fill: paint.fill.clone(),
                    shift: paint.shift,
                    item: i,
                },
                pen,
                (glyph, cluster..end, instance),
            );
            frame.covered(&chars, from, pen);
            frame.pending = Some((chars, rtl_run));
        }
    }

    // A hyphen at the right is drawn inside the boxes its line's last
    // character is in, before their right sides.
    if let Some((shows, c)) = right {
        let from = pen;
        pen = runs.hyphen(info, segment_at(shows.end), shows, c, pen);
        let last = text[..line.content_end]
            .char_indices()
            .next_back()
            .map_or(line.content_end, |(i, _)| i);
        frame.covered(&(last..line.content_end), from, pen);
    }
    frame.settle(&mut runs, None, pen);
    runs.flush();
    let placed = runs.placed;
    let reach = |range: Range<usize>| {
        let mut up = Abs::zero();
        let mut down = Abs::zero();
        // Text reaches as far as its fonts, raised or lowered with it.
        for (s, m) in segments.iter().zip(&info.metrics) {
            if s.range.start < range.end
                && s.range.end > range.start
                && !matches!(s.kind, SegmentKind::Object)
            {
                up = up.max(m.ascent);
                down = down.max(m.descent);
            }
        }
        // An object, such as a formula or an image, as far as it does.
        for object in info.objects.iter().filter(|o| range.contains(&o.at)) {
            if let Some(m) = object.metrics.map(|m| m.beside(line.heights)) {
                up = up.max(m.ascent + m.shift);
                down = down.max(m.descent - m.shift);
            }
        }
        (up, down)
    };
    if placed.iter().any(Option::is_some) {
        let items = out.split_off(first_item);
        out.extend(run_in_groups(info, items, &placed, &reach, baseline));
    }
    if frame.parts.iter().any(|p| p.extent.is_some()) {
        let drawn = inline::draw(&info.boxes, &frame.parts, &reach, baseline);
        out.splice(first_item..first_item, drawn);
    }
}

/// The items of a line, `items`, with those of each run-in element (SPEC
/// §7.2), which `placed` tells for each, in a box of the element's own
/// where its first stands: it reaches across what the element sets on the
/// line, and as far above and below the baseline as its text does.
fn run_in_groups(
    info: &ParagraphInfo,
    items: Vec<(Point, FragmentItem)>,
    placed: &[Option<usize>],
    reach: &dyn Fn(Range<usize>) -> (Abs, Abs),
    baseline: Abs,
) -> Vec<(Point, FragmentItem)> {
    let width = |item: &FragmentItem| match item {
        FragmentItem::Text(run) => run.width(),
        FragmentItem::Group(group) => group.size.width,
        FragmentItem::Object(object) => object.size.width,
        _ => Abs::zero(),
    };
    let mut out = Vec::with_capacity(items.len());
    for (i, (pos, item)) in items.iter().enumerate() {
        let Some(index) = placed.get(i).copied().flatten() else {
            out.push((*pos, item.clone()));
            continue;
        };
        // Each element's items make one box, at the first of them.
        if placed[..i].contains(&Some(index)) {
            continue;
        }
        let run_in = &info.run_ins[index];
        let own = || {
            items
                .iter()
                .zip(placed)
                .filter(|(_, p)| **p == Some(index))
                .map(|(item, _)| item)
        };
        let (left, right) = own().fold((pos.x, pos.x), |(lo, hi), (at, item)| {
            (lo.min(at.x), hi.max(at.x + width(item)))
        });
        let (up, down) = reach(run_in.range.clone());
        let origin = Point::new(left, baseline - up);
        let mut group =
            Fragment::new(Size::new(right - left, up + down)).with_location(run_in.location);
        for (at, item) in own() {
            group.push(Point::new(at.x - origin.x, at.y - origin.y), item.clone());
        }
        out.push((origin, FragmentItem::Group(group)));
    }
    out
}

/// The pen at the character at `at`: past the end of hanging markers, at
/// least where the text after them starts (SPEC §4.5), in a run of its
/// own.
fn past_markers(hang: &mut Option<(usize, Abs)>, runs: &mut Runs<'_>, at: usize, pen: Abs) -> Abs {
    match *hang {
        Some((end, to)) if at >= end => {
            *hang = None;
            runs.flush();
            pen.max(to)
        }
        _ => pen,
    }
}

/// The parts of the boxes of inline elements that a line holds, as the
/// line is set (SPEC §7.2): the padding and borders of the sides they close
/// move the pen, and how far each reaches across the line is kept for
/// drawing it.
struct Frame<'a> {
    parts: Vec<LinePart>,
    info: &'a ParagraphInfo,
    /// The bytes of the text the last character or cluster set shows, and
    /// whether it was in a run that goes right to left: the right sides of
    /// the boxes it ends are added once the cluster's glyphs are all set.
    pending: Option<(Range<usize>, bool)>,
}

impl Frame<'_> {
    /// Adds the padding and borders of the left sides that the cluster
    /// `chars` in a run that goes right to left where `rtl` starts, and
    /// returns the pen after them: the sides of the boxes whose part on
    /// the line starts there, or, right to left, ends there.
    fn open(&mut self, runs: &mut Runs<'_>, chars: &Range<usize>, rtl: bool, pen: Abs) -> Abs {
        let mut pen = pen;
        for part in &mut self.parts {
            let at_edge = if rtl {
                part.closed_end && chars.start < part.range.end && part.range.end <= chars.end
            } else {
                part.closed_start && chars.start <= part.range.start && part.range.start < chars.end
            };
            if !at_edge || part.left {
                continue;
            }
            let (left, _) = self.info.boxes[part.index].inset();
            runs.flush();
            part.take(pen, pen + left);
            part.left = true;
            pen += left;
        }
        pen
    }

    /// Widens the parts that hold the cluster `chars`, set from `from` to
    /// `to`.
    fn covered(&mut self, chars: &Range<usize>, from: Abs, to: Abs) {
        for part in &mut self.parts {
            if part.range.start < chars.end.max(chars.start + 1) && chars.start < part.range.end {
                part.take(from, to);
            }
        }
    }

    /// Adds the right sides of the boxes the last cluster set ends, unless
    /// `next` is that cluster still, and returns the pen after them.
    fn settle(&mut self, runs: &mut Runs<'_>, next: Option<&Range<usize>>, pen: Abs) -> Abs {
        let Some((chars, rtl)) = self.pending.take() else {
            return pen;
        };
        if next.is_some_and(|n| n.start == chars.start) {
            self.pending = Some((chars, rtl));
            return pen;
        }
        let mut pen = pen;
        for part in self.parts.iter_mut().rev() {
            let at_edge = if rtl {
                part.closed_start && chars.start <= part.range.start && part.range.start < chars.end
            } else {
                part.closed_end && chars.start < part.range.end && part.range.end <= chars.end
            };
            if !at_edge || part.right {
                continue;
            }
            let (_, right) = self.info.boxes[part.index].inset();
            runs.flush();
            part.take(pen, pen + right);
            part.right = true;
            pen += right;
        }
        pen
    }
}

/// A glyph of a line, in visual order, with the bytes of the paragraph's
/// text it shows.
#[derive(Debug, Eq, PartialEq)]
struct Placed {
    glyph: folio_text::Glyph,
    /// Where its cluster starts in the paragraph's text.
    cluster: usize,
    /// Where its cluster ends.
    end: usize,
    /// The units per em its advances and offsets are in.
    units_per_em: u16,
}

/// The glyphs of the part `range` of an item that a line holds, in visual
/// order. Where the line's edge divides a cluster of the item (a ligature
/// broken at a hyphenation point), the text beside it is shaped again
/// ([`super::cut`]), so that each line draws exactly its own characters, as
/// wide as the paragraph builder measured them.
fn line_glyphs(
    shaped: &Shaped,
    item: &Item,
    glyphs: &[folio_text::Glyph],
    units_per_em: u16,
    range: Range<usize>,
) -> Vec<Placed> {
    // An item's clusters go one way, up or, right to left, down.
    let clusters = Clusters::new(shaped, item);
    let whole = match clusters {
        Some(_) => ordered_glyphs(item, glyphs, units_per_em, &range),
        None => unordered_glyphs(item, glyphs, units_per_em, &range),
    };
    if let Some(placed) = whole {
        return placed;
    }
    let place = |glyphs: Vec<folio_text::Glyph>, range: &Range<usize>| {
        let part = Item {
            range: range.clone(),
            segment: item.segment,
            script: item.script,
            level: item.level,
            kind: ItemKind::Missing,
        };
        unordered_glyphs(&part, &glyphs, units_per_em, range).unwrap_or_default()
    };
    let Some(clusters) = clusters else {
        return place(
            shaped.shape_part(item, range.clone(), range.clone()),
            &range,
        );
    };
    let Some(parts) = clusters.parts(range.clone()) else {
        return place(clusters.alone(range.clone()), &range);
    };
    let start = place(clusters.starting(parts.start.clone()), &parts.start);
    let middle = ordered_glyphs(item, glyphs, units_per_em, &parts.middle).unwrap_or_default();
    let end = place(clusters.ending(parts.end.clone()), &parts.end);
    let mut out = [start, middle, end];
    if item.is_rtl() {
        out.reverse();
    }
    out.into_iter().flatten().collect()
}

/// The glyphs of the part `range` of an item, as [`line_glyphs`] gives
/// them, or `None` where an edge of the range cuts through a cluster.
fn unordered_glyphs(
    item: &Item,
    glyphs: &[folio_text::Glyph],
    units_per_em: u16,
    range: &Range<usize>,
) -> Option<Vec<Placed>> {
    let mut clusters: Vec<u32> = glyphs.iter().map(|g| g.cluster).collect();
    clusters.sort_unstable();
    clusters.dedup();
    let starts = |at: usize| {
        at <= item.range.start
            || at >= item.range.end
            || u32::try_from(at).is_ok_and(|at| clusters.binary_search(&at).is_ok())
    };
    if !starts(range.start) || !starts(range.end) {
        return None;
    }
    let end_of = |c: u32| {
        let next = clusters.partition_point(|&x| x <= c);
        clusters.get(next).map_or(item.range.end, |&n| n as usize)
    };
    let placed = glyphs
        .iter()
        .filter(|g| range.contains(&(g.cluster as usize)))
        .map(|g| Placed {
            glyph: *g,
            cluster: g.cluster as usize,
            end: end_of(g.cluster),
            units_per_em,
        })
        .collect();
    Some(placed)
}

/// [`unordered_glyphs`] where the item's clusters are in order: the glyphs
/// of the range stand together, found without going through those of the
/// paragraph's other lines.
fn ordered_glyphs(
    item: &Item,
    glyphs: &[folio_text::Glyph],
    units_per_em: u16,
    range: &Range<usize>,
) -> Option<Vec<Placed>> {
    let at = |g: &folio_text::Glyph| g.cluster as usize;
    let rtl = item.is_rtl();
    // How many glyphs stand before those from byte `from` of the text on,
    // or, right to left, how many show the text from there on.
    let split = |from: usize| match rtl {
        false => glyphs.partition_point(|g| at(g) < from),
        true => glyphs.partition_point(|g| at(g) >= from),
    };
    let starts = |from: usize| {
        let i = split(from);
        let first = if rtl { i.checked_sub(1) } else { Some(i) };
        from <= item.range.start
            || from >= item.range.end
            || first
                .and_then(|i| glyphs.get(i))
                .is_some_and(|g| at(g) == from)
    };
    if !starts(range.start) || !starts(range.end) {
        return None;
    }
    let (from, to) = match rtl {
        false => (split(range.start), split(range.end)),
        true => (split(range.end), split(range.start)),
    };
    let place = |glyph: &folio_text::Glyph, end: usize| Placed {
        glyph: *glyph,
        cluster: at(glyph),
        end,
        units_per_em,
    };
    let part = &glyphs[from..to];
    let mut out = Vec::with_capacity(part.len());
    if rtl {
        // A cluster ends where the one set before it starts.
        let mut before = from.checked_sub(1).map(|i| at(&glyphs[i]));
        let mut end = before.unwrap_or(item.range.end);
        for glyph in part {
            if before != Some(at(glyph)) {
                end = before.unwrap_or(item.range.end);
                before = Some(at(glyph));
            }
            out.push(place(glyph, end));
        }
    } else {
        // Backwards, so that a cluster ends where the one after it starts.
        let mut after = glyphs.get(to).map(at);
        let mut end = after.unwrap_or(item.range.end);
        for glyph in part.iter().rev() {
            if after != Some(at(glyph)) {
                end = after.unwrap_or(item.range.end);
                after = Some(at(glyph));
            }
            out.push(place(glyph, end));
        }
        out.reverse();
    }
    Some(out)
}

/// A length at a font size as ems.
fn per_em(length: Abs, size: Abs) -> Em {
    if size.to_pt() > 0.0 {
        Em::new(length.to_pt() / size.to_pt())
    } else {
        Em::new(0.0)
    }
}

/// What glyphs of one run share.
#[derive(Clone, PartialEq)]
struct Key {
    face: u32,
    size: Abs,
    fill: Paint,
    /// How far the run is raised above the baseline.
    shift: Abs,
    /// The item of the paragraph, so a run's text is one range of it.
    item: usize,
}

/// A run being collected.
struct Current {
    key: Key,
    /// Where the run starts.
    x: Abs,
    /// The glyphs, the bytes of the paragraph's text each shows, and the
    /// element instance each comes from.
    glyphs: Vec<(Glyph, Range<usize>, Location)>,
}

/// Glyphs collected into runs.
struct Runs<'a> {
    text: &'a str,
    baseline: Abs,
    out: &'a mut Vec<(Point, FragmentItem)>,
    current: Option<Current>,
    /// The run-in elements the paragraph starts with (SPEC §7.2).
    run_ins: &'a [TextRunIn],
    /// The one of them that what is set now is in.
    run_in: Option<usize>,
    /// The one each item added to `out` is in; empty in a paragraph that
    /// starts with none.
    placed: Vec<Option<usize>>,
}

impl Runs<'_> {
    /// Notes that what is set next shows the text from byte `at` on, which
    /// may be in another run-in element than what was set last: its glyphs
    /// are then a run of their own.
    fn enter(&mut self, at: usize) {
        if self.run_ins.is_empty() {
            return;
        }
        let run_in = self.run_ins.iter().position(|r| r.range.contains(&at));
        if run_in != self.run_in {
            self.flush();
            self.run_in = run_in;
        }
    }

    /// Adds an item of the line.
    fn add(&mut self, at: Point, item: FragmentItem) {
        if !self.run_ins.is_empty() {
            self.placed.push(self.run_in);
        }
        self.out.push((at, item));
    }

    /// Adds a glyph at `pen`, showing the bytes `range` of the paragraph's
    /// text, from the element instance `instance` (as [`instance`] gives
    /// it), and returns the pen after it.
    fn push(&mut self, key: Key, pen: Abs, glyph: (Glyph, Range<usize>, Location)) -> Abs {
        if self.current.as_ref().is_some_and(|c| c.key != key) {
            self.flush();
        }
        let size = key.size;
        let advance = glyph.0.x_advance.at(size);
        let current = self.current.get_or_insert_with(|| Current {
            key,
            x: pen,
            glyphs: Vec::new(),
        });
        current.glyphs.push(glyph);
        pen + advance
    }

    /// Ends the current run.
    fn flush(&mut self) {
        let Some(current) = self.current.take() else {
            return;
        };
        let lo = current
            .glyphs
            .iter()
            .map(|(_, r, _)| r.start)
            .min()
            .unwrap_or(0);
        let hi = current
            .glyphs
            .iter()
            .map(|(_, r, _)| r.end)
            .max()
            .unwrap_or(lo);
        let text: EcoString = self.text.get(lo..hi).unwrap_or_default().into();
        let mut instances = EcoVec::new();
        let mut last = Location::DETACHED;
        let glyphs: EcoVec<Glyph> = current
            .glyphs
            .into_iter()
            .enumerate()
            .map(|(i, (mut glyph, range, instance))| {
                if instance != last {
                    instances.push((offset(i), instance));
                    last = instance;
                }
                glyph.range = offset(range.start - lo)..offset(range.end - lo);
                glyph
            })
            .collect();
        self.add(
            Point::new(current.x, self.baseline - current.key.shift),
            FragmentItem::Text(GlyphRun {
                font: FontId(current.key.face),
                size: current.key.size,
                fill: current.key.fill,
                text,
                glyphs,
                instances,
            }),
        );
    }

    /// Places the object whose character is at byte `at` of the
    /// paragraph's text at `pen`, if it has a size, and returns the pen
    /// after it and its tracking. Called only for paragraphs with sized
    /// objects, which list every object. `heights` are its line's
    /// ([`super::paragraph::Line::heights`]).
    fn object(
        &mut self,
        info: &ParagraphInfo,
        heights: Option<(Abs, Abs)>,
        at: usize,
        tracking: Abs,
        pen: Abs,
    ) -> Abs {
        let Ok(i) = info.objects.binary_search_by_key(&at, |o| o.at) else {
            return pen;
        };
        let object = &info.objects[i];
        // An object without a size takes no space but its tracking, as the
        // paragraph builder measured it.
        let Some(m) = object.metrics.map(|m| m.beside(heights)) else {
            return pen + tracking;
        };
        self.flush();
        let top = self.baseline - m.shift - m.ascent;
        // A chunk of a formula draws its glyphs and rules, in a box of the
        // formula's element, which the PDF writer tags it by; a template's
        // drawing is an artifact.
        if let Some(items) = &object.content {
            let mut chunk = Fragment::new(Size::new(m.width, m.ascent + m.descent))
                .with_location(object.location);
            chunk.artifact = object.decorative;
            chunk.line = object.line;
            chunk.items = items
                .iter()
                .map(|(pos, item)| (Point::new(pos.x, m.ascent + pos.y), item.clone()))
                .collect();
            self.add(Point::new(pen, top), FragmentItem::Group(chunk));
            return pen + m.width + tracking;
        }
        self.add(
            Point::new(pen, top),
            FragmentItem::Object(ObjectBox::new(
                Size::new(m.width, m.ascent + m.descent),
                m.ascent,
                object.location,
            )),
        );
        pen + m.width + tracking
    }

    /// Sets a hyphen `c` of segment `segment` at `pen`, showing the bytes
    /// `shows` of the paragraph's text, as a run of its own, and returns
    /// the pen after it.
    fn hyphen(
        &mut self,
        info: &ParagraphInfo,
        segment: usize,
        shows: Range<usize>,
        c: char,
        pen: Abs,
    ) -> Abs {
        self.flush();
        let Some(paint) = info.segments.get(segment) else {
            return pen;
        };
        let Some(face) = paint.face else {
            return pen;
        };
        let Some((_, hyphen, units_per_em)) = paint.hyphens.iter().find(|h| h.0 == c) else {
            return pen;
        };
        let len = u32::try_from(c.len_utf8()).unwrap_or(1);
        // A hyphen a break inserts shows no text of its own: it is where
        // the character before it is.
        let shown = if shows.is_empty() {
            shows.start.saturating_sub(1)
        } else {
            shows.start
        };
        let from = instance(&info.sources, shows.clone());
        let source = info.source(shows);
        let size = paint.size;
        let count = hyphen.len();
        let glyphs: EcoVec<Glyph> = hyphen
            .iter()
            .enumerate()
            .map(|(i, g)| {
                let mut advance = em(g.x_advance, *units_per_em).at(size);
                if i + 1 == count {
                    advance += paint.tracking;
                }
                Glyph {
                    id: u16::try_from(g.id).unwrap_or(0),
                    x_advance: per_em(advance, size),
                    x_offset: em(g.x_offset, *units_per_em),
                    y_offset: em(g.y_offset, *units_per_em),
                    range: 0..len,
                    source: source.clone(),
                }
            })
            .collect();
        let run = GlyphRun {
            font: FontId(face),
            size,
            fill: paint.fill.clone(),
            text: c.to_string().into(),
            glyphs,
            instances: if from == Location::DETACHED {
                EcoVec::new()
            } else {
                EcoVec::from([(0, from)])
            },
        };
        let width = run.width();
        self.enter(shown);
        self.add(
            Point::new(pen, self.baseline - paint.shift),
            FragmentItem::Text(run),
        );
        pen + width
    }
}

/// The element instance that the glyph showing the bytes `range` of a
/// paragraph's text comes from, found as [`ParagraphInfo::source`] finds
/// its node: [`Location::DETACHED`] for the paragraph's own element.
fn instance(sources: &[TextSource], range: Range<usize>) -> Location {
    let probe = if range.is_empty() {
        range.start.saturating_sub(1)
    } else {
        range.start
    };
    let i = sources.partition_point(|s| s.range.end <= probe);
    match sources.get(i) {
        Some(source) if source.range.start <= probe => source.location,
        _ => Location::DETACHED,
    }
}

fn offset(at: usize) -> u32 {
    u32::try_from(at).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordered_glyphs_are_those_found_by_sorting() {
        // Clusters of one to three bytes, some of several glyphs.
        let clusters = [4, 5, 5, 6, 9, 10, 10, 10, 12];
        for level in [0, 1] {
            let mut glyphs: Vec<folio_text::Glyph> = clusters
                .iter()
                .zip(0..)
                .map(|(&cluster, id)| folio_text::Glyph {
                    id,
                    x_advance: 500,
                    x_offset: 0,
                    y_offset: 0,
                    cluster,
                    safe_to_break: true,
                })
                .collect();
            if level == 1 {
                glyphs.reverse();
            }
            let item = Item {
                range: 4..13,
                segment: 0,
                script: folio_text::Script::Latin,
                level,
                kind: ItemKind::Missing,
            };
            for start in 4..=13 {
                for end in start..=13 {
                    let range = start..end;
                    assert_eq!(
                        ordered_glyphs(&item, &glyphs, 1000, &range),
                        unordered_glyphs(&item, &glyphs, 1000, &range),
                        "{range:?} at level {level}"
                    );
                }
            }
        }
    }

    /// Every line of words with ligatures divided at soft hyphens, and in
    /// Hebrew, where those divide nothing, at zero-width spaces, draws
    /// glyphs as wide as the paragraph builder measured, right to left too,
    /// in a font whose advances are known (`caret-font.py`).
    #[test]
    fn divided_ligatures_are_as_wide_as_measured() {
        let data = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../folio/tests/fonts/FolioCarets.ttf"
        ))
        .unwrap();
        let font = folio_text::TextFont::new(std::sync::Arc::new(data), 0).unwrap();
        for (word, rtl) in [
            ("\u{5d0}\u{5dc}\u{200b}\u{5de}", true),
            ("\u{5d0}\u{200b}\u{5dc}\u{200b}\u{5de}", true),
            ("of\u{ad}fi", false),
            ("of\u{ad}f\u{ad}io", false),
            ("f\u{ad}lof\u{ad}i", false),
        ] {
            let text: EcoString = [word; 12].join(" ").into();
            let shaped = folio_text::shape(&folio_text::Paragraph {
                segments: EcoVec::from([folio_text::Segment {
                    range: 0..text.len(),
                    kind: SegmentKind::Text {
                        font: Some(font.clone()),
                        features: EcoVec::new(),
                        case: folio_text::Case::AsWritten,
                    },
                    lang: None,
                    hyphenate: false,
                    anchor: false,
                }]),
                text,
            });
            assert_eq!(shaped.level == 1, rtl);
            let mut cuts = 0;
            for width in 4..60 {
                cuts += check_lines(&shaped, f64::from(width));
            }
            assert!(cuts > 10, "{word:?}: {cuts}");
        }
    }

    /// Checks the lines of a paragraph of one item at a width, and returns
    /// how many of them divide a cluster.
    fn check_lines(shaped: &Shaped, width: f64) -> usize {
        use crate::layout::paragraph::{
            Align, LineSlot, ParagraphInput, ParagraphStyle, SegmentMetrics, hyphen_glyphs,
            layout_paragraph,
        };
        let metrics = SegmentMetrics {
            size: Abs::pt(10.0),
            tracking: Abs::pt(0.5),
            ascent: Abs::pt(8.0),
            descent: Abs::pt(2.0),
            shift: Abs::zero(),
            cap_height: Abs::pt(7.0),
            x_height: Abs::pt(5.0),
            gap: None,
        };
        let input = ParagraphInput {
            shaped,
            style: ParagraphStyle {
                leading: Abs::pt(2.0),
                strut: None,
                indent: Abs::zero(),
                align: Align::Start,
                justify: false,
                protrusion: false,
                font_size: Abs::pt(10.0),
                hung_from: None,
                hang: None,
                looser: false,
                from: None,
            },
            segments: EcoVec::from([metrics]),
            objects: EcoVec::new(),
            boxes: EcoVec::new(),
        };
        let slot = LineSlot {
            offset: Abs::zero(),
            width: Abs::pt(width),
        };
        let item = &shaped.items[0];
        let ItemKind::Glyphs {
            glyphs,
            units_per_em,
        } = &item.kind
        else {
            panic!("the text has a font");
        };
        assert_eq!(item.range, 0..shaped.text().len());
        let (hyphen, _) = hyphen_glyphs(&shaped.paragraph.segments[0], '-').unwrap();
        let hyphen: i32 = hyphen.iter().map(|g| g.x_advance).sum();
        let mut cuts = 0;
        for line in &layout_paragraph(&input, &[slot], None).lines {
            let range = line.range.start..line.content_end;
            let placed = line_glyphs(shaped, item, glyphs, *units_per_em, range.clone());
            let units: i32 = placed.iter().map(|p| p.glyph.x_advance).sum();
            let shown = &shaped.text()[range.clone()];
            let hyphens = usize::from(line.hyphen);
            let drawn = f64::from(units + hyphen * i32::from(line.hyphen)) / 100.0
                + 0.5 * (shown.chars().count() + hyphens) as f64;
            assert!(
                (line.width.to_pt() - drawn).abs() < 1e-9,
                "{shown:?} is measured {} and drawn {drawn}",
                line.width.to_pt()
            );
            // The glyphs show the line's text, each byte once, in the
            // order it is read.
            let mut shows: Vec<_> = placed.iter().map(|p| p.cluster..p.end).collect();
            if item.is_rtl() {
                shows.reverse();
            }
            shows.dedup();
            assert_eq!(shows.first().map(|r| r.start), Some(range.start));
            assert_eq!(shows.last().map(|r| r.end), Some(range.end));
            assert!(
                shows.windows(2).all(|w| w[0].end == w[1].start),
                "{shows:?}"
            );
            cuts += [range.start, range.end]
                .iter()
                .filter(|&&at| at < item.range.end)
                .filter(|&&at| glyphs.iter().all(|g| g.cluster as usize != at))
                .count();
        }
        cuts
    }
}
