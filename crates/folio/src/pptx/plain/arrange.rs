//! Stacking what a slide holds in its regions (SPEC §11.5). Nothing here is
//! measured by Folio's layout: a text's height is estimated from its length,
//! for PowerPoint sets it, and grows or shrinks it as it is edited.

use folio_ooxml::shapes::Segment;

use super::*;

/// The gap between two things on a slide: 0.1in.
pub(super) const GAP: i64 = 91_440;
/// How small a picture is made for the text beside it.
const LEAST_PICTURE: f64 = 0.4;
/// How much of the body's height the notes at a slide's foot take at most.
const MOST_NOTES: f64 = 0.4;
/// The heights of placeholders are rounded to these shares of a region, so
/// that slides arranged alike share a layout.
const STEPS: i64 = 8;

/// What a region holds, in order.
pub(super) enum Node {
    /// Paragraphs, by their places among the slide's, and what of a figure's
    /// caption they are.
    Text(Vec<usize>, Captions),
    /// A shape.
    Object(Key),
    /// Columns side by side, each with its share of the width.
    Row(Vec<(f64, Vec<Node>)>),
}

/// What a shape is to a layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Sort {
    Picture,
    Table,
    /// In no placeholder.
    Other,
}

pub(super) enum What {
    Text {
        texts: Vec<usize>,
        shrink: Option<Shrink>,
        columns: Option<folio_ooxml::deck::TextColumns>,
    },
    Object(Key, Sort),
}

impl What {
    /// Whether it is the object of a key.
    pub(super) fn is(&self, key: &Key) -> bool {
        matches!(self, Self::Object(own, _) if own == key)
    }
}

/// A place on a slide with what stands in it.
pub(super) struct Slot {
    pub frame: Frame,
    /// Its placeholder.
    pub kind: Option<PlaceholderKind>,
    pub what: What,
    /// Whether a picture fills it, however small it is itself.
    pub fills: bool,
    /// Whether it is a box as tall as others beside it, which keeps its
    /// height as its text is edited.
    pub level: bool,
}

/// One slide.
#[derive(Default)]
pub(super) struct Page {
    pub slots: Vec<Slot>,
}

pub(super) struct Arranged {
    pub pages: Vec<Page>,
    /// Whether the text does not fit a slide that may not be shrunk.
    pub error: bool,
}

/// Arranges a slide; `size` is the slide's and its body text's, `fitting`
/// what it does where it is too full.
pub(super) fn pages(
    walked: &Walked,
    (size, body_size): ((i64, i64), Option<u32>),
    fitting: Fitting,
) -> Arranged {
    let mut stacker = Stacker {
        walked,
        body_size: body_size.unwrap_or(1_800),
        fitting,
        kinds: HashSet::new(),
        error: false,
    };
    // The notes stand below everything, their figures with the text.
    let mut figures = Vec::new();
    let mut notes = Vec::new();
    for node in &walked.foot {
        match node {
            Node::Text(texts, _) => notes.extend(texts.iter().copied()),
            node => figures.push(node),
        }
    }
    let body = (walked.regions.iter()).position(|r| r.kind == PlaceholderKind::Body);
    let whole = default_body(size);
    let foot = body.map_or(whole, |n| walked.regions[n].frame);
    let bottom = (walked.regions.iter()).map(|r| r.frame.y + r.frame.height);
    let bottom = bottom.max().unwrap_or(whole.y + whole.height);
    let tall = match notes.is_empty() {
        true => 0,
        false => {
            let need = stacker.text(&notes, foot.width).max(1);
            // Whole tenths of an inch, for slides to share a layout.
            let whole = (need as u64).div_ceil(GAP as u64) as i64 * GAP;
            whole.min((foot.height as f64 * MOST_NOTES) as i64 / GAP * GAP)
        }
    };
    let limit = match tall {
        0 => bottom,
        tall => bottom - tall - GAP,
    };

    let mut pages: Vec<Page> = Vec::new();
    let mut place = |at: usize, slots: Vec<Slot>| {
        while pages.len() <= at {
            pages.push(Page::default());
        }
        pages[at].slots.extend(slots);
    };
    let named = walked.regions.iter().map(|r| r.kind.clone());
    let regions: Vec<PlaceholderKind> = named
        .filter(|kind| matches!(kind, PlaceholderKind::Other(_)))
        .collect();
    for (n, region) in walked.regions.iter().enumerate() {
        let mut frame = region.frame;
        frame.height = frame.height.min(limit - frame.y).max(GAP);
        let mut nodes: Vec<&Node> = region.nodes.iter().collect();
        if body == Some(n) {
            nodes.append(&mut figures);
        }
        // Its own placeholder is free for it, no other region's.
        stacker.kinds.extend(regions.iter().cloned());
        stacker.kinds.remove(&region.kind);
        for (at, mut slots) in stacker
            .region(region, &nodes, frame)
            .into_iter()
            .enumerate()
        {
            for slot in &mut slots {
                if let What::Text { columns, .. } = &mut slot.what {
                    *columns = region.columns;
                }
            }
            place(at, slots);
        }
    }
    if !figures.is_empty() {
        let mut frame = whole;
        frame.height = frame.height.min(limit - frame.y).max(GAP);
        let region = Region {
            kind: PlaceholderKind::Body,
            frame,
            nodes: Vec::new(),
            columns: None,
        };
        for (at, slots) in (stacker.region(&region, &figures, frame).into_iter()).enumerate() {
            place(at, slots);
        }
    }
    if !notes.is_empty() {
        let frame = Frame {
            y: bottom - tall,
            height: tall,
            ..foot
        };
        let shrink = stacker.shrink(&notes, frame);
        // An area may have the name too.
        stacker.kinds.extend(regions);
        let kind = stacker.kind("Notes", false);
        place(
            0,
            vec![Slot {
                frame,
                kind: Some(kind),
                what: What::Text {
                    texts: notes,
                    shrink,
                    columns: None,
                },
                fills: false,
                level: false,
            }],
        );
    }
    if pages.is_empty() {
        pages.push(Page::default());
    }
    Arranged {
        pages,
        error: stacker.error,
    }
}

/// The `n`th placeholder of a name.
fn numbered(name: &str, n: usize) -> PlaceholderKind {
    PlaceholderKind::Other(match n {
        1 => name.to_owned(),
        n => format!("{name} {n}"),
    })
}

struct Stacker<'w> {
    walked: &'w Walked,
    /// In hundredths of a point.
    body_size: u32,
    fitting: Fitting,
    /// The text placeholders taken on the page.
    kinds: HashSet<PlaceholderKind>,
    error: bool,
}

impl Stacker<'_> {
    /// The slots of a region, for each of the slides it takes.
    fn region(&mut self, region: &Region, nodes: &[&Node], frame: Frame) -> Vec<Vec<Slot>> {
        let picture = region.kind == PlaceholderKind::Picture;
        let room = |frame: Frame| (frame.height as f64 * (1.0 - self.fitting.margin)) as i64;
        if picture {
            // Its picture fills it, above the caption, whose text starts at
            // the picture's edge.
            let frame = Frame {
                x: frame.x - INSET_X,
                width: frame.width + 2 * INSET_X,
                ..frame
            };
            let mut slots = Vec::new();
            self.stack(nodes, frame, &region.kind, &mut slots);
            self.even(&mut slots);
            return vec![slots];
        }
        let need = self.total(nodes, frame.width, LEAST_PICTURE);
        let splits = need > room(frame) && {
            let heights: Vec<i64> = nodes
                .iter()
                .map(|node| self.need(node, frame.width, LEAST_PICTURE))
                .collect();
            // Tables and boxes don't shrink, so the text has their share to
            // give up too.
            let share = share(nodes, &heights, room(frame));
            let shrinks = self.fitting.shrinks_to(share, SINGLE).is_some();
            self.error |= !shrinks && matches!(self.fitting.overflow, Overflow::Error);
            !shrinks && !matches!(self.fitting.overflow, Overflow::Error)
        };
        let parts = match splits {
            true => self.split(nodes, frame.width, room(frame)),
            false => Vec::new(),
        };
        if parts.len() < 2 {
            let mut slots = Vec::new();
            self.stack(nodes, frame, &region.kind, &mut slots);
            self.even(&mut slots);
            return vec![slots];
        }
        let taken = self.kinds.clone();
        let mut every = taken.clone();
        let mut out = Vec::new();
        for part in &parts {
            // Each is a slide of its own.
            self.kinds.clone_from(&taken);
            let part: Vec<&Node> = part.iter().map(Part::node).collect();
            let mut slots = Vec::new();
            self.stack(&part, frame, &region.kind, &mut slots);
            self.even(&mut slots);
            every.extend(self.kinds.drain());
            out.push(slots);
        }
        self.kinds = every;
        out
    }

    /// Shrinks the texts of a region alike, by what the fullest one needs.
    fn even(&self, slots: &mut [Slot]) {
        let texts = |slot: &Slot| match &slot.what {
            What::Text { texts, .. } => Some((texts.clone(), slot.frame)),
            What::Object(..) => None,
        };
        let own: Vec<(Vec<usize>, Frame)> = slots.iter().filter_map(texts).collect();
        let ratios = own.iter().filter_map(|(texts, at)| self.ratio(texts, *at));
        let Some(ratio) = ratios.min_by(f64::total_cmp) else {
            return;
        };
        // Lines further apart lose the least of their height.
        let percent = own.iter().map(|(texts, _)| self.percent(texts)).max();
        let least = shrinking(ratio, percent.unwrap_or(SINGLE));
        if least == WHOLE {
            return;
        }
        for slot in slots {
            if let What::Text { shrink, .. } = &mut slot.what {
                *shrink = Some(least);
            }
        }
    }

    /// What of a region's nodes goes on each of several slides.
    fn split<'n>(&self, nodes: &[&'n Node], width: i64, room: i64) -> Vec<Vec<Part<'n>>> {
        let mut out: Vec<Vec<Part<'n>>> = vec![Vec::new()];
        let mut used = 0;
        // What stays together: a paragraph, or an object with its caption.
        let mut units: Vec<Vec<Part<'n>>> = Vec::new();
        let object = |node: &Node| !matches!(node, Node::Text(..));
        let mut above = false;
        for (at, node) in nodes.iter().enumerate() {
            let joins = above;
            above = false;
            match node {
                Node::Text(_, Captions::Below) if at > 0 && object(nodes[at - 1]) => {
                    units
                        .last_mut()
                        .into_iter()
                        .for_each(|u| u.push(Part::Whole(node)));
                }
                Node::Text(_, Captions::Above | Captions::Below)
                    if nodes.get(at + 1).is_some_and(|n| object(n)) =>
                {
                    units.push(vec![Part::Whole(node)]);
                    above = true;
                }
                Node::Text(texts, caption) => units.extend(
                    (texts.iter()).map(|n| vec![Part::Own(Node::Text(vec![*n], *caption))]),
                ),
                node => match units.last_mut().filter(|_| joins) {
                    Some(unit) => unit.push(Part::Whole(node)),
                    None => units.push(vec![Part::Whole(node)]),
                },
            }
        }
        for unit in units {
            let own: Vec<&Node> = unit.iter().map(Part::node).collect();
            // A picture may be made smaller to stay with the text above it.
            let least = self.total(&own, width, LEAST_PICTURE);
            // Paragraphs in a row share a placeholder.
            let shares = match (out.last().and_then(|page| page.last()), unit.first()) {
                (Some(Part::Own(Node::Text(_, own))), Some(Part::Own(Node::Text(_, next)))) => {
                    own == next
                }
                _ => false,
            };
            let gap = if used > 0 && !shares { GAP } else { 0 };
            let free = room - used - gap;
            let free = match used > 0 && least > free {
                true => {
                    out.push(Vec::new());
                    used = 0;
                    room
                }
                false => free,
            };
            let need = self.total(&own, width, 1.0).min(free);
            // The space between parts of a unit is in what it needs.
            used += need;
            for (n, part) in unit.into_iter().enumerate() {
                let Some(page) = out.last_mut() else {
                    continue;
                };
                match (page.last_mut(), part) {
                    (
                        Some(Part::Own(Node::Text(texts, own))),
                        Part::Own(Node::Text(more, caption)),
                    ) if *own == caption => texts.extend(more),
                    (last, part) => {
                        used += if last.is_some() && n == 0 { GAP } else { 0 };
                        page.push(part);
                    }
                }
            }
        }
        out
    }

    /// Stacks nodes in a frame, its text in placeholders from `kind` on.
    fn stack(
        &mut self,
        nodes: &[&Node],
        frame: Frame,
        kind: &PlaceholderKind,
        out: &mut Vec<Slot>,
    ) {
        let gaps = GAP * (nodes.len() as i64 - 1).max(0);
        let room = (frame.height as f64 * (1.0 - self.fitting.margin)) as i64;
        let steps = 0..=((1.0 - LEAST_PICTURE) * 20.0) as u32;
        let scales = steps.map(|n| 1.0 - f64::from(n) / 20.0);
        let pictures = scales
            .into_iter()
            .find(|s| self.total(nodes, frame.width, *s) <= room);
        let scale = pictures.unwrap_or(LEAST_PICTURE);
        let mut heights: Vec<i64> = nodes
            .iter()
            .map(|node| self.need(node, frame.width, scale))
            .collect();
        if pictures.is_none() {
            // The text gives way, all of it alike, but not the space around
            // it in its placeholders.
            let share = share(nodes, &heights, room).max(0.25);
            for (node, height) in nodes.iter().zip(&mut heights) {
                if let Some(around) = around_text(node) {
                    *height = around + ((*height - around) as f64 * share) as i64;
                }
            }
        }
        // To steps of the region, where there is room for them.
        let step = (frame.height / STEPS).max(1);
        let round = |h: i64| (h + step - 1) / step * step;
        let last = heights.len().saturating_sub(1);
        // What stands in no placeholder keeps its own.
        let walked = self.walked;
        let placed = |node: &Node| match node {
            Node::Object(key) => walked.objects.get(key).map(sort) != Some(Sort::Other),
            _ => true,
        };
        let rounded = |n: usize, h: i64| if placed(nodes[n]) { round(h) } else { h };
        let above = heights[..last].iter().enumerate();
        let above = above.map(|(n, h)| rounded(n, *h)).sum::<i64>() + gaps;
        if heights.last().is_some_and(|h| above + h <= frame.height) {
            for (n, height) in heights[..last].iter_mut().enumerate() {
                *height = rounded(n, *height);
            }
        }
        let mut filling = None;
        if *kind == PlaceholderKind::Picture {
            // The picture takes what its caption leaves.
            let is_picture = |node: &&Node| {
                matches!(node, Node::Object(key)
                    if walked.objects.get(key).map(sort) == Some(Sort::Picture))
            };
            filling = (nodes.iter().position(is_picture))
                .or_else(|| nodes.iter().position(|n| !matches!(n, Node::Text(..))));
        }
        if let Some(at) = filling {
            for (n, height) in heights.iter_mut().enumerate() {
                *height = if n == at { 0 } else { round(*height) };
            }
            heights[at] = (frame.height - gaps - heights.iter().sum::<i64>()).max(step);
        }
        let mut y = frame.y;
        for (n, (node, height)) in nodes.iter().zip(heights).enumerate() {
            let height = match n == last {
                true => (frame.y + frame.height - y).max(height.min(step)),
                false => height,
            };
            let at = Frame { y, height, ..frame };
            y += height + GAP;
            match node {
                Node::Text(texts, caption) => {
                    let shrink = self.shrink(texts, at);
                    let name = match (caption, kind) {
                        (Captions::Above | Captions::Below, _) | (_, PlaceholderKind::Picture) => {
                            "Caption"
                        }
                        (_, PlaceholderKind::Other(name)) => name,
                        _ => "Text",
                    };
                    let kind = self.kind(
                        name,
                        matches!(kind, PlaceholderKind::Body) && *caption == Captions::Nothing,
                    );
                    out.push(Slot {
                        frame: at,
                        kind: Some(kind),
                        what: What::Text {
                            texts: texts.clone(),
                            shrink,
                            columns: None,
                        },
                        fills: false,
                        level: false,
                    });
                }
                Node::Object(key) => {
                    let object = self.walked.objects.get(key);
                    let sort = object.map_or(Sort::Other, sort);
                    let own = match sort {
                        Sort::Other => height.min(self.need(node, at.width, scale)),
                        _ => height,
                    };
                    // It starts where the text does, not its placeholder.
                    let beside = object.map_or(0, beside_text);
                    out.push(Slot {
                        frame: Frame {
                            x: at.x + beside,
                            width: (at.width - 2 * beside).max(1),
                            height: own,
                            ..at
                        },
                        kind: match sort {
                            Sort::Picture => Some(PlaceholderKind::Picture),
                            Sort::Table => Some(PlaceholderKind::Table),
                            Sort::Other => None,
                        },
                        what: What::Object(*key, sort),
                        fills: filling == Some(n),
                        level: false,
                    });
                }
                Node::Row(columns) => {
                    let tallest = self.need(node, at.width, scale).min(at.height);
                    let mut boxes = Vec::new();
                    for (at, column) in across(columns, at) {
                        let nodes: Vec<&Node> = column.iter().collect();
                        if nodes.is_empty() {
                            continue;
                        }
                        let first = out.len();
                        self.stack(&nodes, at, kind, out);
                        if let ([Node::Object(key)], [slot]) = (column, &mut out[first..])
                            && let Some(Object::Callout(callout)) = walked.objects.get(key)
                            && callout.level
                        {
                            slot.frame.height = slot.frame.height.max(tallest);
                            boxes.push(first);
                        }
                    }
                    if boxes.len() > 1 {
                        for own in boxes {
                            out[own].level = true;
                        }
                    }
                }
            }
        }
    }

    /// What share of its height a text has at `at`, where it needs more.
    fn ratio(&self, texts: &[usize], at: Frame) -> Option<f64> {
        let need = self.text(texts, at.width);
        let inside = |h: i64| (h - 2 * INSET_Y).max(1) as f64;
        (need > at.height).then(|| inside(at.height) / inside(need))
    }

    /// How paragraphs shrink to fit a placeholder at `at`.
    fn shrink(&self, texts: &[usize], at: Frame) -> Option<Shrink> {
        let ratio = self.ratio(texts, at)?;
        Some(shrinking(ratio, self.percent(texts))).filter(|s| *s != WHOLE)
    }

    /// The next text placeholder of a name; `body` where it may be the
    /// slide's body.
    fn kind(&mut self, name: &str, body: bool) -> PlaceholderKind {
        if body && self.kinds.insert(PlaceholderKind::Body) {
            return PlaceholderKind::Body;
        }
        // The text beside the body is a second one.
        let from = if name == "Text" { 2 } else { 1 };
        let mut n = from;
        while self.kinds.contains(&numbered(name, n)) {
            n += 1;
        }
        let kind = numbered(name, n);
        self.kinds.insert(kind.clone());
        kind
    }

    /// The height of nodes one below another, their pictures at `scale`.
    fn total(&self, nodes: &[&Node], width: i64, scale: f64) -> i64 {
        let own: i64 = nodes.iter().map(|n| self.need(n, width, scale)).sum();
        own + GAP * (nodes.len() as i64 - 1).max(0)
    }

    /// The height a node needs in a width, its pictures at `scale`.
    fn need(&self, node: &Node, width: i64, scale: f64) -> i64 {
        match node {
            Node::Text(texts, _) => self.text(texts, width),
            Node::Row(columns) => {
                let whole = Frame {
                    x: 0,
                    y: 0,
                    width,
                    height: 0,
                };
                across(columns, whole)
                    .into_iter()
                    .map(|(at, nodes)| {
                        let nodes: Vec<&Node> = nodes.iter().collect();
                        self.total(&nodes, at.width, scale)
                    })
                    .max()
                    .unwrap_or(0)
            }
            Node::Object(key) => match self.walked.objects.get(key) {
                Some(Object::Callout(callout)) => {
                    let width = width - 2 * INSET_X;
                    let [left, top, right, bottom] = callout.look.padding;
                    let body = &callout.body.paragraphs;
                    let inner = width - left - right;
                    let cut = body.last().map_or(0, |last| self.cut(last, callout.below));
                    top + bottom + self.lines(&mut body.iter(), inner) - cut
                }
                Some(Object::Together(_, around)) => around.height,
                Some(Object::Table(table)) => {
                    let shared = table.shared(table.width(width - 2 * INSET_X));
                    table.heights(&shared).iter().sum()
                }
                Some(Object::Shape(shape, _)) => {
                    let width = width - 2 * INSET_X;
                    let own = native::frame_of(shape);
                    let fits = (width as f64 / own.width.max(1) as f64).min(1.0);
                    (own.height as f64 * fits.min(scale)) as i64
                }
                None => 0,
            },
        }
    }

    /// The height of a placeholder of paragraphs.
    fn text(&self, texts: &[usize], width: i64) -> i64 {
        let mut own = texts.iter().filter_map(|n| self.walked.texts.get(*n));
        let mut own = own.by_ref().map(|(p, _)| p);
        self.lines(&mut own, width - 2 * INSET_X) + 2 * INSET_Y
    }

    fn percent(&self, texts: &[usize]) -> u32 {
        let own = texts.iter().filter_map(|n| self.walked.texts.get(*n));
        most_percent(own.map(|(p, _)| p.line_percent.unwrap_or(SINGLE)))
    }

    /// How much less than a whole one the last line of a box's text takes,
    /// where lines are spaced wider than single ones: PowerPoint keeps only
    /// what single spacing has below the baseline there, the share `below`
    /// (measured, `tests/office/README.md`).
    fn cut(&self, last: &Paragraph, below: f64) -> i64 {
        let percent = f64::from(last.line_percent.unwrap_or(SINGLE)) / 100_000.0;
        if percent <= 1.0 {
            return 0;
        }
        let single = 1.2 * self.size(last);
        let cut = single * (percent * (1.0 - EXACT_DROP) - below);
        (cut.max(0.0) * EMU_PER_PT) as i64
    }

    /// The size of a paragraph's largest text, in points.
    fn size(&self, paragraph: &Paragraph) -> f64 {
        let sizes = paragraph.runs.iter().map(|r| r.style.size);
        let sizes = sizes.chain(paragraph.math.iter().map(|m| m.style.size));
        let size = sizes.map(|s| s.unwrap_or(self.body_size)).max();
        f64::from(size.unwrap_or(self.body_size)) / 100.0
    }

    /// About how tall PowerPoint sets paragraphs in a width.
    fn lines(&self, paragraphs: &mut dyn Iterator<Item = &Paragraph>, width: i64) -> i64 {
        let mut out = 0.0;
        for (n, paragraph) in paragraphs.enumerate() {
            let size = self.size(paragraph);
            let words = paragraph.runs.iter().map(|r| r.text.as_str());
            let words: String = words.collect();
            let alone = words.trim().is_empty() && !paragraph.math.is_empty();
            let room = (width as f64 / EMU_PER_PT / (size * 0.5)).max(1.0);
            // A list's indent.
            let level = match paragraph.bullet {
                Bullet::None => f64::from(paragraph.level),
                _ => f64::from(paragraph.level) + 1.0,
            };
            let room = (room - 3.0 * level).max(4.0);
            let mut count: f64 = words
                .split('\n')
                .map(|line| (line.chars().count() as f64 / room).ceil().max(1.0))
                .sum();
            match alone {
                // Fractions, roots and sums are taller than words.
                true => count = 2.2,
                false => count += (8.0 * paragraph.math.len() as f64 / room).floor(),
            }
            let percent = f64::from(paragraph.line_percent.unwrap_or(SINGLE)) / 100_000.0;
            out += count * size * 1.2 * percent;
            if n > 0 {
                out += f64::from(paragraph.own_space.unwrap_or(0)) / 100.0;
            }
        }
        (out * EMU_PER_PT) as i64
    }
}

/// A node of a slide that a region is split into.
enum Part<'n> {
    Whole(&'n Node),
    Own(Node),
}

impl Part<'_> {
    fn node(&self) -> &Node {
        match self {
            Self::Whole(node) => node,
            Self::Own(node) => node,
        }
    }
}

/// The space around a node's text that no smaller text gives up; `None` for
/// a shape.
fn around_text(node: &Node) -> Option<i64> {
    match node {
        Node::Object(_) => None,
        Node::Text(..) => Some(2 * INSET_Y),
        Node::Row(_) => Some(0),
    }
}

/// What share of its height the text of nodes of `heights` can have for
/// them to fit in `room`; 0 or less where the rest fills it.
fn share(nodes: &[&Node], heights: &[i64], room: i64) -> f64 {
    let gaps = GAP * (nodes.len() as i64 - 1).max(0);
    let texts = nodes.iter().zip(heights);
    let text: i64 = texts
        .filter_map(|(node, height)| around_text(node).map(|around| height - around))
        .sum();
    let rest = heights.iter().sum::<i64>() - text;
    (room - gaps - rest) as f64 / text.max(1) as f64
}

/// How far in from the frame of a text beside it an object stands at each
/// side: by the margin PowerPoint keeps in a text's box, so that its edges
/// are the text's. A grid placed as shapes has the places layout gives it.
fn beside_text(object: &Object) -> i64 {
    match object {
        Object::Together(..) => 0,
        Object::Callout(_) | Object::Shape(..) | Object::Table(_) => INSET_X,
    }
}

/// The frames of columns side by side, for text. They touch, so that what
/// the columns hold stands two margins apart, text and boxes alike.
fn across(columns: &[(f64, Vec<Node>)], frame: Frame) -> Vec<(Frame, &[Node])> {
    let margins = 2 * INSET_X;
    let room = frame.width - margins * columns.len() as i64;
    let whole: f64 = columns.iter().map(|(w, _)| w).sum();
    // Columns that share the width alike do so to the last bit.
    let even =
        (columns.iter()).all(|(w, _)| (w * columns.len() as f64 - whole).abs() < 0.01 * whole);
    let mut x = frame.x;
    let mut out = Vec::new();
    for (share, nodes) in columns {
        let share = match even {
            true => 1.0 / columns.len() as f64,
            false => share / whole.max(f64::MIN_POSITIVE),
        };
        // Else to whole tenths of an inch, for slides to share a layout.
        let step = if even { 1 } else { GAP };
        let width = (room as f64 * share / step as f64).round() as i64;
        let width = (width * step + margins).clamp(1, (frame.x + frame.width - x).max(1));
        out.push((Frame { x, width, ..frame }, nodes.as_slice()));
        x += width;
    }
    out
}

/// What an object is to a layout.
fn sort(object: &Object) -> Sort {
    match object {
        Object::Shape(Shape::Picture { .. }, _) => Sort::Picture,
        Object::Table(_) => Sort::Table,
        _ => Sort::Other,
    }
}

/// Where an object stands in its slot: in proportion, at its top, and across
/// it as the text around it is aligned.
pub(super) fn object_frame(object: &Object, slot: &Slot) -> Frame {
    let at = slot.frame;
    let (own, align) = match object {
        Object::Callout(_) => return at,
        Object::Together(_, own) => {
            // As layout has it where the slot is only narrower by the gap
            // beside it and its rounding, as a line of its text may just fit
            // its cell; else as wide as there is room for, and in its place
            // across the slide.
            if own.width > at.width && own.width - at.width <= 2 * GAP {
                let least = at.x - (own.width - at.width);
                let (width, height) = (own.width, own.height);
                let x = own.x.clamp(least, at.x);
                return Frame {
                    x,
                    width,
                    height,
                    ..at
                };
            }
            let width = own.width.min(at.width);
            return Frame {
                x: own.x.clamp(at.x, at.x + at.width - width),
                width,
                height: own.height,
                ..at
            };
        }
        Object::Shape(shape, align) => (native::frame_of(shape), *align),
        Object::Table(table) => {
            // PowerPoint sets a table's height.
            let width = table.width(at.width);
            let height = table.heights(&table.shared(width)).iter().sum();
            let own = Frame {
                width,
                height,
                ..at
            };
            (own, table.align)
        }
    };
    let across = at.width as f64 / own.width.max(1) as f64;
    let down = at.height as f64 / own.height.max(1) as f64;
    let (width, height) = match sort(object) {
        Sort::Table => (own.width, own.height),
        _ => {
            let most = if slot.fills { f64::INFINITY } else { 1.0 };
            let scale = across.min(down).min(most);
            let scaled = |v: i64| (v as f64 * scale).round() as i64;
            (scaled(own.width), scaled(own.height))
        }
    };
    let y = match slot.fills {
        true => at.y + (at.height - height) / 2,
        false => at.y,
    };
    let free = at.width - width;
    let x = match (object, align) {
        // Boxes of a grid, some of them not there yet, keep their places.
        (Object::Shape(Shape::Group { .. }, _), _) => own.x.clamp(at.x, at.x + free.max(0)),
        _ if slot.fills => at.x + free / 2,
        (_, Align::Center) => at.x + free / 2,
        (_, Align::End) => at.x + free,
        _ => at.x,
    };
    Frame {
        x,
        y,
        width,
        height,
    }
}

/// The shapes of a grid that keep their places by each other, in the
/// `frame` where the arrangement has all of them, `sized`.
pub(super) fn together(
    shapes: &[(Location, Shape)],
    sized: &Object,
    frame: Frame,
) -> Vec<(Location, Shape)> {
    let Object::Together(_, own) = sized else {
        return shapes.to_vec();
    };
    let across = frame.width as f64 / own.width.max(1) as f64;
    let scaled = |v: i64| (v as f64 * across).round() as i64;
    let moved = |(at, shape): &(Location, Shape)| {
        let was = native::frame_of(shape);
        // Text keeps its height, and a picture its shape.
        let height = match shape {
            Shape::Picture { .. } | Shape::Drawing { .. } => scaled(was.height),
            _ => was.height,
        };
        let to = Frame {
            x: frame.x + scaled(was.x - own.x),
            y: frame.y + was.y - own.y,
            width: scaled(was.width),
            height,
        };
        (*at, resized(shape, to))
    };
    shapes.iter().map(moved).collect()
}

/// The shape of an object at a frame, whose table's columns are those of the
/// object `sized`, which has all its steps; a box that is `level` with others
/// beside it keeps its height.
pub(super) fn shape(object: &Object, sized: &Object, frame: Frame, level: bool) -> Shape {
    let shape = match object {
        Object::Callout(callout) => {
            let Callout {
                name, look, body, ..
            } = callout;
            let mut body = math_tabs(body.clone(), frame);
            body.grows = !level;
            let outline = look.outline_all_round();
            let bars = match outline {
                Some(_) => Vec::new(),
                None => bars(look, frame),
            };
            let mut radii = look.radii(frame).map(emu_pt);
            if !bars.is_empty() {
                // A bar is straight: the corners at its ends are square.
                let [top, right, bottom, left] = look.borders.map(|b| b.is_some());
                let ends = [top || left, top || right, bottom || right, bottom || left];
                for (radius, end) in radii.iter_mut().zip(ends) {
                    *radius = if end { 0 } else { *radius };
                }
            }
            return Shape::Callout {
                frame,
                name: name.clone(),
                panel: Box::new(folio_ooxml::deck::Panel {
                    frame,
                    fill: look.fill,
                    outline,
                    radii,
                    insets: look.padding,
                    body,
                    master_text: false,
                }),
                bars,
            };
        }
        Object::Table(own) => {
            let sized = match sized {
                Object::Table(sized) => sized,
                _ => own,
            };
            let shared = sized.shared(frame.width);
            let mut shape = own.shape.clone();
            if let Shape::Table { table, .. } = &mut shape {
                for (row, height) in table.rows.iter_mut().zip(sized.heights(&shared)) {
                    row.0 = height;
                }
                tables::smaller(table, shared.scale);
                table.columns = shared.columns;
            }
            native::set_frame(&mut shape, frame);
            return shape;
        }
        Object::Shape(shape, _) => shape,
        // Written by `together`.
        Object::Together(shapes, _) => &shapes[0].1,
    };
    resized(shape, frame)
}

/// The borders of a box that are not alike all round it, each a bar along its
/// edge, inside the box as layout draws them (D-2228-3).
fn bars(look: &Look, frame: Frame) -> Vec<Bar> {
    let sides = look.borders.iter().enumerate();
    sides
        .filter_map(|(side, border)| {
            let border = border.as_ref()?;
            let width = border.width.clamp(1, frame.width.max(1));
            let height = border.width.clamp(1, frame.height.max(1));
            let at = match side {
                0 => Frame { height, ..frame },
                1 => Frame {
                    x: frame.x + frame.width - width,
                    width,
                    ..frame
                },
                2 => Frame {
                    y: frame.y + frame.height - height,
                    height,
                    ..frame
                },
                _ => Frame { width, ..frame },
            };
            Some(Bar {
                frame: at,
                fill: border.color,
            })
        })
        .collect()
}

/// A shape at a frame, with what it holds.
fn resized(shape: &Shape, frame: Frame) -> Shape {
    let own = native::frame_of(shape);
    let mut shape = shape.clone();
    let by = |to: i64, from: i64| to as f64 / from.max(1) as f64;
    let (across, down) = (by(frame.width, own.width), by(frame.height, own.height));
    let scaled = |v: i64| (v as f64 * across).round() as i64;
    let lower = |v: i64| (v as f64 * down).round() as i64;
    match &mut shape {
        Shape::Table { table, .. } => {
            for column in &mut table.columns {
                *column = scaled(*column).max(1);
            }
            looser(&mut table.columns);
        }
        Shape::Group { panels, lines, .. } => {
            let (x, y) = (
                |v: i64| frame.x + scaled(v - own.x),
                |v: i64| frame.y + lower(v - own.y),
            );
            for panel in panels {
                panel.frame = Frame {
                    x: x(panel.frame.x),
                    y: y(panel.frame.y),
                    width: scaled(panel.frame.width),
                    height: lower(panel.frame.height),
                };
            }
            for line in lines {
                line.from = (x(line.from.0), y(line.from.1));
                line.to = (x(line.to.0), y(line.to.1));
                let to = |p: &mut folio_ooxml::shapes::Pt| *p = (x(p.0), y(p.1));
                for segment in &mut line.path {
                    match segment {
                        Segment::Move(p) | Segment::Line(p) => to(p),
                        Segment::Cubic(a, b, c) => [a, b, c].into_iter().for_each(to),
                        Segment::Close => {}
                    }
                }
            }
        }
        Shape::Math { fallback, .. } => native::set_frame(fallback, frame),
        _ => {}
    }
    native::set_frame(&mut shape, frame);
    shape
}

/// Gives each column of a table a little more room than Folio's lines take,
/// for PowerPoint sets the words of a narrow one wider, from the widest one
/// where that has it to spare.
fn looser(columns: &mut [i64]) {
    let Some((widest, most)) = (columns.iter().copied().enumerate()).max_by_key(|(_, w)| *w) else {
        return;
    };
    let narrow = |w: i64| w < most * 3 / 4;
    let count = columns.iter().filter(|w| narrow(**w)).count() as i64;
    if most - count * GAP < most * 3 / 4 {
        return;
    }
    for column in columns.iter_mut().filter(|w| narrow(**w)) {
        *column += GAP;
    }
    columns[widest] -= count * GAP;
}
