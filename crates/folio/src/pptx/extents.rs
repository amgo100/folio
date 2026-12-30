//! Where Folio's layout has the boxes and lines of element instances.

use std::collections::{HashMap, HashSet};

use ecow::EcoString;
use folio_component::{Abs, Fragment, FragmentItem, Location, Value};
use folio_core::db::{Build, Db};
use folio_core::pipeline::slides::Slides;
use folio_core::style::Properties;
use folio_core::text::{Collected, CollectedParagraph, TextBlock, TextFlow};
use folio_ooxml::deck::Frame;

use super::boxed::Step;
use crate::office_shapes::emu;

/// What [`boxes`] needs to know of a build's elements to measure them.
pub(super) struct Marks<'a> {
    /// The items' markers.
    pub markers: &'a HashMap<Location, EcoString>,
    /// The elements whose box, or a part's, keeps the leading above its
    /// first line inside it wherever it stands: one that shows, or with
    /// room at its top.
    pub led: HashSet<Location>,
    /// The elements whose box, or a part's, keeps the leading below its last
    /// line inside it at the foot of a column set: one with padding or a
    /// border there.
    pub footed: HashSet<Location>,
    /// The elements that ask for columns.
    pub columned: HashSet<Location>,
}

impl Marks<'_> {
    /// Adds the elements of `block`.
    pub(super) fn add(&mut self, block: &TextBlock, props: &Properties) {
        let zero = Abs::zero();
        let boxed = folio_core::layout::BlockBox::of(&block.style, props, block.span, zero, zero);
        if boxed.shows() || boxed.padding.top > zero {
            self.led.insert(block.location);
        }
        if boxed.padding.bottom > zero || boxed.border.bottom.is_some() {
            self.footed.insert(block.location);
        }
        if crate::docx::columns_of(props, &block.style).is_some() {
            self.columned.insert(block.location);
        }
        for child in &block.children {
            if let TextFlow::Block(child) = child {
                self.add(child, props);
            }
        }
    }
}

/// The elements that stand in the margin (SPEC §7.6), and those they hold.
pub(super) fn margin_blocks(block: &TextBlock, inside: bool, out: &mut HashSet<Location>) {
    let inside = inside || block.margin;
    if inside {
        out.insert(block.location);
    }
    for child in &block.children {
        if let TextFlow::Block(child) = child {
            margin_blocks(child, inside, out);
        }
    }
}

/// Where layout puts boxes of element instances on the slides' pages:
/// each box's top-left corner on its page and its size, and the box.
pub(super) type Boxes = HashMap<Location, BoxOf>;

/// The first box of an element instance: its corner, its size and what it
/// holds.
pub(super) type BoxOf = (folio_component::Point, folio_component::Size, Fragment);

/// Every box of each element instance in [`Boxes`], with its page: an
/// instance broken across pages has one on each.
type Extent = Vec<(usize, Frame)>;

/// The extents of the element instances measured on a layout pass, and how
/// the first line of each stands in its first box.
#[derive(Debug, Default, Clone)]
pub(super) struct Extents {
    pub boxes: HashMap<Location, Extent>,
    pub first_lines: HashMap<Location, FirstLine>,
    /// How far below the top of its first box the first line of each block is
    /// that has no text in it, such as a formula alone.
    pub lone: HashMap<Location, i64>,
    /// The blocks whose first line starts a column set of one column, which
    /// layout keeps the leading above it outside of (SPEC §3.3).
    pub unled: HashSet<Location>,
    /// The blocks whose last line ends a column set, which layout keeps the
    /// leading below it outside of too (SPEC §3.3).
    pub unled_below: HashSet<Location>,
    /// The left and right edges of the column set of one column each block
    /// in one stands in, in EMU.
    pub single: HashMap<Location, (i64, i64)>,
}

impl std::ops::Deref for Extents {
    type Target = HashMap<Location, Extent>;

    fn deref(&self) -> &Self::Target {
        &self.boxes
    }
}

/// The first line of a block's text on its first page, in EMU of layout's
/// page.
#[derive(Debug, Clone, Copy)]
pub(super) struct FirstLine {
    /// Its page.
    pub page: usize,
    /// Its baseline, from the page's top.
    pub baseline: i64,
    /// How far below it the last baseline of its text on that page is.
    pub reach: i64,
    /// How many lines the text has there.
    pub lines: usize,
    /// Where its marker starts and where what follows the marker does,
    /// from the page's left, in an item whose marker PowerPoint sets.
    pub marker: Option<(i64, i64)>,
}

/// Where layout sets the pictures with points
/// of their own in their lines (SPEC §7.1), by their elements' locations.
pub(super) type Raised = HashMap<Location, folio_core::layout::PlacedPicture>;

/// Those of a build.
pub(super) fn raised(db: &dyn Db, build: Build<'_>) -> Raised {
    folio_core::layout::placed_pictures(db, build)
}

/// The baseline of the line that `item`, whose top is at `top`, is on,
/// where it is a picture in `raised`.
fn own_line(item: &FragmentItem, top: Abs, raised: &Raised) -> Option<Abs> {
    match item {
        FragmentItem::Image(image) => {
            let placed = raised.get(&image.location)?;
            // It may be a share of the width of its slide's area.
            let height = image.size.height;
            Some(top + height + placed.raise_at(height))
        }
        FragmentItem::Group(group) => {
            let placed = raised.get(&group.location())?;
            Some(top + group.size.height + placed.raise)
        }
        _ => None,
    }
}

/// The baselines of the lines of a fragment's own text, with the size of
/// the largest text on each, in points: a run is on the line of another
/// within half the size of the larger, as a raised or lowered one is.
fn text_lines(fragment: &Fragment) -> Vec<(f64, f64)> {
    let mut runs: Vec<(f64, f64)> = fragment
        .items
        .iter()
        .filter_map(|(at, item)| match item {
            FragmentItem::Text(run) => Some((at.y.to_pt(), run.size.to_pt())),
            _ => None,
        })
        .collect();
    // The largest first, whose baselines are their lines'.
    runs.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.total_cmp(&b.0)));
    let mut lines: Vec<(f64, f64)> = Vec::new();
    for (y, size) in runs {
        if !lines.iter().any(|(line, s)| (line - y).abs() < 0.5 * s) {
            lines.push((y, size));
        }
    }
    lines
}

/// How many lines a fragment's own text has ([`text_lines`]): an image or a
/// formula is on the line whose baseline its box holds, or, with a point of
/// its own, on the one layout sets it by. A line may hold only images and
/// formulas. A note, which layout sets past the block's foot, is on none.
fn line_count(fragment: &Fragment, raised: &Raised) -> usize {
    let mut objects: Vec<(f64, f64)> = Vec::new();
    for (at, item) in &fragment.items {
        let height = match item {
            FragmentItem::Image(image) => image.size.height,
            FragmentItem::Group(group) => group.size.height,
            _ => continue,
        };
        if at.y >= fragment.size.height {
            continue;
        }
        // As far as its line, which a raised or lowered one may not reach.
        let line = own_line(item, at.y, raised).unwrap_or(at.y);
        objects.push((at.y.min(line).to_pt(), (at.y + height).max(line).to_pt()));
    }
    let lines = text_lines(fragment);
    // An image stands on the baseline.
    let slack = 0.01;
    objects.retain(|(top, foot)| {
        !lines
            .iter()
            .any(|(line, _)| top - slack < *line && *line < foot + slack)
    });
    // Those of lines without text, which overlap where they share one.
    objects.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut alone = 0;
    let mut reached = f64::NEG_INFINITY;
    for (top, foot) in objects {
        if top >= reached - slack {
            alone += 1;
        }
        reached = reached.max(foot);
    }
    lines.len() + alone
}

/// The widths of the images sized by their lines, or by their natural
/// width, that layout sets beside words, by location: those words stand
/// beside them on the slide too (#1797). One that has its line to itself is
/// not among them, nor one on a slide that runs past its page, whose images
/// are made smaller above its text, nor one a step shows without something
/// else of its paragraph, which stands elsewhere there than where layout
/// sets it with all of it.
pub(super) fn widths_beside_words(
    db: &dyn Db,
    build: Build<'_>,
    collected: &Collected,
    slides: &Slides,
    parents: &HashMap<Location, Location>,
    marker: impl Fn(Location) -> Option<EcoString>,
) -> HashMap<Location, Abs> {
    // What each step leaves out, with all it holds.
    let absent: Vec<HashSet<Location>> = slides
        .slides
        .iter()
        .flat_map(|slide| (1..=slide.last_step()).map(|step| slide.state(step).absent))
        .filter(|absent| !absent.is_empty())
        .map(|absent| absent.into_iter().collect())
        .collect();
    let left_out = |absent: &HashSet<Location>, at: Location| {
        std::iter::successors(Some(at), |l| parents.get(l).copied())
            .take(parents.len() + 1)
            .any(|l| absent.contains(&l))
    };
    let whole = |paragraph: &CollectedParagraph, image: Location| {
        absent.iter().all(|absent| {
            let mut rest = (paragraph.sources.iter().map(|source| source.location))
                .chain(paragraph.objects.iter().map(|object| object.location));
            left_out(absent, image) || !rest.any(|at| left_out(absent, at))
        })
    };
    let images: HashSet<Location> = collected
        .paragraphs
        .iter()
        .filter(|paragraph| has_words(&paragraph.paragraph.text))
        .flat_map(|paragraph| paragraph.objects.iter().map(move |o| (paragraph, o)))
        .filter(|(paragraph, object)| {
            let image = object.image.as_ref();
            image.is_some_and(|image| !matches!(image.width, Value::Length(_)))
                && whole(paragraph, object.location)
        })
        .map(|(_, object)| object.location)
        .collect();
    let mut out = HashMap::new();
    if images.is_empty() {
        return out;
    }
    let settled = folio_core::pipeline::settle(db, build).clone();
    let Some(pages) = folio_core::layout::pages(db, build.pass_of(db, settled)).as_ref() else {
        return out;
    };
    let starts = folio_core::layout::slide_starts(pages, slides);
    for (i, page) in pages.pages.iter().enumerate() {
        // The pages a slide has to itself.
        let starts_here = starts.contains(&Some(i));
        let ends_here = i + 1 == pages.pages.len() || starts.contains(&Some(i + 1));
        if starts_here && ends_here {
            beside_words(&page.fragment, &images, &marker, &mut Vec::new(), &mut out);
        }
    }
    out
}

/// Whether a text holds words, and not only images and spaces.
pub(super) fn has_words(text: &str) -> bool {
    text.chars()
        .any(|c| c != folio_text::OBJECT && !c.is_whitespace())
}

/// Those of `images` in a fragment that stand beside words
/// ([`widths_beside_words`]), with their widths.
fn beside_words(
    fragment: &Fragment,
    images: &HashSet<Location>,
    marker: &impl Fn(Location) -> Option<EcoString>,
    around: &mut Vec<EcoString>,
    out: &mut HashMap<Location, Abs>,
) {
    // The markers its first line may take: its own and those of the items
    // it opens.
    let outer = around.len();
    around.extend(marker(fragment.location()));
    for (_, item) in &fragment.items {
        if let FragmentItem::Group(group) = item {
            beside_words(group, images, marker, around, out);
        }
    }
    let own: Vec<_> = fragment
        .items
        .iter()
        .filter_map(|(at, item)| {
            // Layout sets an image in a box of its own.
            let (location, size) = match item {
                FragmentItem::Image(image) => (image.location, image.size),
                FragmentItem::Group(group) => (group.location(), group.size),
                _ => return None,
            };
            let top = at.y.to_pt();
            let foot = top + size.height.to_pt();
            (images.contains(&location)).then_some((location, size.width, top, foot))
        })
        .collect();
    if own.is_empty() {
        around.truncate(outer);
        return;
    }
    // Not the markers of lists' items, which PowerPoint sets itself.
    let marks = |text: &str| {
        let mut rest = text;
        while let Some(after) = around.iter().find_map(|m| {
            let marker = Some(m.trim()).filter(|m| !m.is_empty())?;
            rest.strip_prefix(marker)
        }) {
            rest = after.trim_start();
        }
        rest.is_empty()
    };
    let words: Vec<(f64, f64)> = fragment
        .items
        .iter()
        .filter_map(|(at, item)| match item {
            FragmentItem::Text(run) => {
                let text = run.text.trim();
                (!marks(text)).then_some((at.y.to_pt(), run.size.to_pt()))
            }
            _ => None,
        })
        .collect();
    // An image stands on its line's baseline or, aligned to its text (SPEC
    // §7.2), a little above or below it, but beside the text's capitals.
    for (image, width, top, foot) in own {
        let beside = |(y, size): &(f64, f64)| top < *y && foot > y - 0.7 * size;
        if words.iter().any(beside) {
            out.insert(image, width);
        }
    }
    around.truncate(outer);
}

/// Where the first line of a fragment's own text starts, whose first
/// characters are `marker`, and where what follows the marker does: words,
/// a picture, a formula or a horizontal space, which starts a line as a
/// no-break space (SPEC §4.2) and is written in the text. `None` where its
/// text does not start with it.
fn after_marker(fragment: &Fragment, marker: &str, raised: &Raised) -> Option<(Abs, Abs)> {
    let line = fragment.first_baseline;
    let mut items: Vec<_> = fragment
        .items
        .iter()
        .filter(|(at, item)| match item {
            FragmentItem::Text(_) => at.y <= line + Abs::pt(0.01),
            FragmentItem::Image(_) | FragmentItem::Group(_) => match own_line(item, at.y, raised) {
                Some(own) => (own - line).to_pt().abs() < 0.01,
                None => at.y < line,
            },
            _ => false,
        })
        .collect();
    items.sort_by(|(a, _), (b, _)| a.x.to_pt().total_cmp(&b.x.to_pt()));
    let mut left = marker.trim_end();
    // The spaces that part it from the text, one where it names none.
    let mut parting = marker[left.len()..].chars().count().max(1);
    let mut start = None;
    let mut end = Abs::zero();
    for (at, item) in items {
        let FragmentItem::Text(run) = item else {
            match left.is_empty() {
                true => return Some((start?, at.x)),
                false => return None,
            }
        };
        start.get_or_insert(at.x);
        let mut x = at.x;
        for glyph in &run.glyphs {
            let text = run
                .text
                .get(glyph.range.start as usize..glyph.range.end as usize)?;
            if !left.is_empty() {
                left = left.strip_prefix(text)?;
            } else if !text.trim_start().is_empty() || (parting == 0 && text == "\u{a0}") {
                return Some((start?, x));
            } else {
                parting = parting.saturating_sub(1);
            }
            x += glyph.x_advance.at(run.size);
        }
        end = x;
    }
    // An item of a marker alone.
    left.is_empty().then_some((start?, end))
}

/// The boxes of the element instances in `wanted` on a build's pages, the
/// first of each (SPEC §11.3, D-92-2): the slides laid out as for PDF.
/// Also every box, with its page, of each instance in `measured`, and
/// where its own lines stand.
pub(super) fn boxes(
    pages: &folio_core::layout::Pages,
    wanted: &HashSet<Location>,
    measured: &HashSet<Location>,
    marks: &Marks<'_>,
    raised: &Raised,
    scale: (f64, f64),
) -> (Boxes, Extents) {
    let Marks {
        markers,
        led,
        footed,
        columned,
    } = marks;
    type On = Vec<(
        Location,
        usize,
        folio_component::Point,
        folio_component::Size,
    )>;
    struct Walk<'w> {
        wanted: &'w HashSet<Location>,
        measured: &'w HashSet<Location>,
        markers: &'w HashMap<Location, EcoString>,
        raised: &'w Raised,
        out: Boxes,
        on: On,
        first_lines: HashMap<Location, FirstLine>,
        lone: HashMap<Location, i64>,
        led: &'w HashSet<Location>,
        footed: &'w HashSet<Location>,
        columned: &'w HashSet<Location>,
        /// The innermost column set, where it is one of one column: its
        /// element, its corner and its width.
        set: Option<(Location, folio_component::Point, Abs)>,
        /// The element of the outermost set around that has its columns.
        columns: Option<Location>,
        /// Whether a box there keeps the leading at the set's top.
        kept: bool,
        /// The foot of the innermost column set, of one column or more.
        foot: Option<Abs>,
        /// Whether a box in it keeps the leading at its foot.
        kept_below: bool,
        unled: HashSet<Location>,
        unled_below: HashSet<Location>,
        single: HashMap<Location, (i64, i64)>,
    }
    impl Walk<'_> {
        fn walk(&mut self, fragment: &Fragment, origin: folio_component::Point, page: usize) {
            let location = fragment.location();
            let outer = (self.set, self.columns, self.kept);
            let below = (self.foot, self.kept_below);
            if fragment.one_column || self.columned.contains(&location) {
                self.foot = Some(origin.y + fragment.size.height);
                self.kept_below = false;
            } else {
                self.kept_below |= self.footed.contains(&location);
            }
            if fragment.one_column {
                self.set = Some((location, origin, fragment.size.width));
                self.columns = self.columns.filter(|of| *of != location);
                self.kept = false;
            } else {
                // A set in it that has its columns.
                if self.columned.contains(&location) {
                    let own = self.set.is_some_and(|(set, ..)| set == location);
                    if !own {
                        self.set = None;
                        self.columns.get_or_insert(location);
                    }
                }
                self.kept |= self.led.contains(&location);
            }
            if let Some((_, corner, width)) = self.set
                && self.columns.is_none()
                && self.measured.contains(&location)
            {
                let edges = (emu(corner.x), emu(corner.x + width));
                self.single.entry(location).or_insert(edges);
            }
            if self.wanted.contains(&location) {
                self.out
                    .entry(location)
                    .or_insert_with(|| (origin, fragment.size, fragment.clone()));
            }
            if self.measured.contains(&location) {
                self.on.push((location, page, origin, fragment.size));
            }
            // The box that holds its lines itself, such as a caption's in
            // its figure's.
            let text = |(_, item): &(_, FragmentItem)| matches!(item, FragmentItem::Text(_));
            if self.measured.contains(&location) && fragment.items.iter().any(text) {
                let starts = |(_, corner, _): (_, folio_component::Point, _)| {
                    (corner.y - origin.y).to_pt().abs() < 0.01
                };
                if self.set.is_some_and(starts)
                    && !self.kept
                    && !self.first_lines.contains_key(&location)
                {
                    self.unled.insert(location);
                }
                let foot = origin.y + fragment.size.height;
                let ends = |set: Abs| (set - foot).to_pt().abs() < 0.01;
                // By the last of its boxes, as one of them may end a column
                // that it goes on from.
                match self.foot.is_some_and(ends) && !self.kept_below {
                    true => self.unled_below.insert(location),
                    false => self.unled_below.remove(&location),
                };
                self.first_lines.entry(location).or_insert_with(|| {
                    let marker = self.markers.get(&location);
                    let marker =
                        marker.and_then(|marker| after_marker(fragment, marker, self.raised));
                    FirstLine {
                        page,
                        baseline: emu(origin.y + fragment.first_baseline),
                        reach: emu(fragment.last_baseline - fragment.first_baseline),
                        lines: line_count(fragment, self.raised),
                        marker: marker.map(|(a, b)| (emu(origin.x + a), emu(origin.x + b))),
                    }
                });
            }
            if self.measured.contains(&location) && fragment.first_baseline != Abs::zero() {
                let down = emu(fragment.first_baseline);
                self.lone.entry(location).or_insert(down);
            }
            for (at, item) in &fragment.items {
                match item {
                    FragmentItem::Group(group) => self.walk(group, origin + *at, page),
                    FragmentItem::Image(image) => {
                        if self.wanted.contains(&image.location) {
                            self.out.entry(image.location).or_insert_with(|| {
                                let mut boxed = Fragment::new(image.size);
                                boxed
                                    .items
                                    .push((folio_component::Point::zero(), item.clone()));
                                (origin + *at, image.size, boxed)
                            });
                        }
                        if self.measured.contains(&image.location) {
                            self.on
                                .push((image.location, page, origin + *at, image.size));
                        }
                    }
                    _ => {}
                }
            }
            (self.set, self.columns, self.kept) = outer;
            (self.foot, self.kept_below) = below;
        }
    }
    let mut walk = Walk {
        wanted,
        measured,
        markers,
        raised,
        out: HashMap::new(),
        on: Vec::new(),
        first_lines: HashMap::new(),
        lone: HashMap::new(),
        led,
        footed,
        columned,
        set: None,
        columns: None,
        kept: false,
        foot: None,
        kept_below: false,
        unled: HashSet::new(),
        unled_below: HashSet::new(),
        single: HashMap::new(),
    };
    for (i, page) in pages.pages.iter().enumerate() {
        walk.walk(&page.fragment, folio_component::Point::zero(), i);
    }
    let Walk {
        mut out,
        on,
        first_lines,
        lone,
        unled,
        unled_below,
        single,
        ..
    } = walk;
    // On a slide of another size than layout's, at the same place in
    // proportion.
    let scaled = |origin: folio_component::Point, size: folio_component::Size| {
        (
            folio_component::Point::new(origin.x * scale.0, origin.y * scale.1),
            folio_component::Size::new(size.width * scale.0, size.height * scale.1),
        )
    };
    if scale != (1.0, 1.0) {
        for (origin, size, _) in out.values_mut() {
            (*origin, *size) = scaled(*origin, *size);
        }
    }
    let mut extents = Extents {
        first_lines,
        lone,
        unled,
        unled_below,
        single,
        ..Extents::default()
    };
    // Text is measured at its own size, which PowerPoint does not scale.
    for (location, page, origin, size) in on {
        extents
            .boxes
            .entry(location)
            .or_default()
            .push((page, frame_of(origin, size)));
    }
    (out, extents)
}

/// Where the innermost fragment of `location` inside `fragment` stands
/// from `at`, and its size; `None` where none inside it is of it.
pub(super) fn innermost(
    fragment: &Fragment,
    location: Location,
    at: folio_component::Point,
) -> Option<(folio_component::Point, folio_component::Size)> {
    innermost_fragment(fragment, location, at).map(|(at, fragment)| (at, fragment.size))
}

/// The same, with the fragment itself.
pub(super) fn innermost_fragment(
    fragment: &Fragment,
    location: Location,
    at: folio_component::Point,
) -> Option<(folio_component::Point, &Fragment)> {
    let inner = fragment.items.iter().find_map(|(offset, item)| match item {
        FragmentItem::Group(group) => innermost_fragment(group, location, at + *offset),
        _ => None,
    });
    inner.or_else(|| (fragment.location() == location).then_some((at, fragment)))
}

pub(super) fn frame_of(origin: folio_component::Point, size: folio_component::Size) -> Frame {
    Frame {
        x: emu(origin.x),
        y: emu(origin.y),
        width: emu(size.width),
        height: emu(size.height),
    }
}

/// The box of the block that `path` ends at inside `fragment`, from its
/// origin: each step found inside the box of the one before, so that a
/// template part that shares its element's location is found in its cell,
/// and among the boxes of its location there by its number.
pub(super) fn nested_box(
    fragment: &Fragment,
    path: &[Step],
) -> Option<(folio_component::Point, folio_component::Size)> {
    fn find<'f>(
        fragment: &'f Fragment,
        location: Location,
        origin: folio_component::Point,
        out: &mut Vec<(folio_component::Point, &'f Fragment)>,
    ) {
        for (at, item) in &fragment.items {
            match item {
                FragmentItem::Group(group) if group.location() == location => {
                    out.push((origin + *at, group));
                }
                FragmentItem::Group(group) => find(group, location, origin + *at, out),
                _ => {}
            }
        }
    }
    let mut at = folio_component::Point::zero();
    let mut here = fragment;
    for (location, nth) in path {
        let mut boxes = Vec::new();
        find(here, *location, at, &mut boxes);
        (at, here) = *boxes.get(*nth).or(boxes.last())?;
    }
    Some((at, here.size))
}

/// The first box inside `fragment`, depth first, of the instance at
/// `location`, and where it is from the fragment's origin: the box of a
/// part of the element whose box `fragment` is.
pub(super) fn inner_box(
    fragment: &Fragment,
    location: Location,
    origin: folio_component::Point,
) -> Option<(folio_component::Point, folio_component::Size)> {
    fragment.items.iter().find_map(|(at, item)| match item {
        FragmentItem::Group(group) if group.location() == location => {
            Some((origin + *at, group.size))
        }
        FragmentItem::Group(group) => inner_box(group, location, origin + *at),
        _ => None,
    })
}
