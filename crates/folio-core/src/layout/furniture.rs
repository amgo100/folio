//! Page furniture (SPEC §7.1): what a page prints apart from its flow. A
//! page's header is set in its top margin and its footer in its bottom
//! margin, each as wide as the body and centred in its margin's height,
//! and a page of the `blank` master prints its `content` in its body. The
//! `content` of each is text, `page-number()` (D-77-4) and `page-count()`
//! (D-1330-1), set with the page's number and the build's count of pages
//! (furniture that prints a count is set once every page is laid out), in the style of `page header`, `page footer` or the
//! page, as one paragraph that breaks into lines at the region's width.
//! Furniture is drawn as an artifact: it is not part of the document's
//! structure (§11.1).

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{Abs, Fragment, FragmentItem, Name, PageView, Point, Size, Value};

use super::flow::{Caches, Flow, Leaf, NoteWidths, Sizes};
use super::master::{BlockBox, Extend, PageMaster, Region};
use super::math::{LaidImage, Maths, drawn_alone};
use super::resolved::ResolvedDrawing;
use super::set::set_line;
use crate::component::ComponentHost;
use crate::db::Db;
use crate::diag;
use crate::fonts::Fonts;
use crate::pipeline::step_styled;
use crate::style::{
    ComputedStyle, FooterPiece, FurnitureParts, MasterStyle, Properties, TemplateDrawing,
    split_footer,
};
use crate::text::{FurnitureDrawingKey, Text, furniture_drawing_text};

/// Gives the text of furniture: a style, the part it is of (`None` for
/// the page) and the text, set in fonts and shaped.
pub(super) type Furnish<'a> = dyn Fn(&ComputedStyle, Option<&Name>, &str) -> Option<&'a Text> + 'a;

/// Calls a component's furniture function for a page: the core's own
/// call for a native component, and for a package a function of the
/// package that the evaluator runs (SPEC §3.4, #1562).
pub(super) type CallFurniture<'a> = dyn Fn(&folio_component::Registered, &str, &PageView) -> Option<crate::package::FurnitureRuns>
    + 'a;

/// Gives a drawing of furniture laid out (D-2058-1).
pub(super) type Draw<'a> = dyn Fn(&TemplateDrawing) -> Option<&'a LaidImage> + 'a;

/// A drawing in a page's header or footer laid out, `key` (D-2058-1), its
/// warnings reported. `None` when the document could not be styled.
#[salsa::tracked(returns(ref))]
pub(super) fn furniture_drawing<'db>(
    db: &'db dyn Db,
    key: FurnitureDrawingKey<'db>,
) -> Option<LaidImage> {
    let build = key.build(db);
    let text = furniture_drawing_text(db, key).as_ref()?;
    let props = &step_styled(db, build)?.properties;
    let fonts = crate::fonts::fonts(db, build.project(db));
    let (laid, problems) = drawn_alone(text, props, fonts, db.layout_cache())?;
    for problem in problems {
        diag::report(db, problem);
    }
    Some(laid)
}

/// A drawing of page furniture as an Office writer takes it (D-2058-1).
#[derive(Debug, Clone, Copy)]
pub struct DrawnFurniture<'db> {
    /// The drawing resolved, its labels naming the paragraphs of `text`.
    pub drawing: &'db ResolvedDrawing,
    /// The text of its labels.
    pub text: &'db Text,
    laid: &'db LaidImage,
}

impl DrawnFurniture<'_> {
    /// What it draws, in its own box, whose foot stands on its line's
    /// baseline.
    pub fn fragment(&self) -> Fragment {
        let metrics = &self.laid.metrics;
        let mut fragment =
            Fragment::new(Size::new(metrics.width, metrics.ascent + metrics.descent));
        fragment.artifact = true;
        for (pos, item) in &self.laid.items {
            fragment.push(Point::new(pos.x, pos.y + metrics.ascent), item.clone());
        }
        fragment
    }
}

/// A drawing of a build's page furniture ([`FurnitureParts::drawings`]) laid
/// out; `None` for one that draws nothing.
pub fn drawn_furniture<'db>(
    db: &'db dyn Db,
    build: crate::db::Build<'db>,
    drawing: &TemplateDrawing,
) -> Option<DrawnFurniture<'db>> {
    let key = FurnitureDrawingKey::new(db, build, std::sync::Arc::new(drawing.clone()));
    let laid = furniture_drawing(db, key).as_ref()?;
    if laid.items.is_empty() {
        return None;
    }
    Some(DrawnFurniture {
        drawing: laid.drawing.as_deref()?,
        text: furniture_drawing_text(db, key).as_ref()?,
        laid,
    })
}

/// What sets furniture on pages.
pub(super) struct Furnisher<'a, 'f> {
    pub furnish: &'a Furnish<'f>,
    /// Lays out its drawings; `None` where it prints none.
    pub draw: Option<&'a Draw<'f>>,
    pub props: &'a Properties,
    pub fonts: &'a Fonts,
    pub caches: Caches<'a>,
    /// The components in use, whose furniture functions `content` calls
    /// (SPEC §3.2).
    pub host: Option<&'a ComponentHost>,
    /// How a furniture function is called; the component's own call when
    /// `None`.
    pub call: Option<&'a CallFurniture<'f>>,
    /// The fields of the document's `#doc` call as plain text, by name,
    /// which `field(doc.<name>)` prints (D-1331-1).
    pub doc: &'a [(EcoString, EcoString)],
    /// The deck sections of a deck, which `section-number()` and
    /// `section-count()` read (#1638); `None` for a document.
    pub deck: Option<&'a DeckSections>,
}

/// The deck sections of a deck as its furniture reads them (#1638): the
/// titles of its outermost sections, and the section each slide is in.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub(crate) struct DeckSections {
    /// The titles of the deck's outermost sections, in order: the text of
    /// each heading, empty for one without text.
    pub(crate) titles: EcoVec<EcoString>,
    /// Each slide's `#slide` element, the number, from 1, of the
    /// outermost section it is in, `None` for a slide before the first,
    /// and its named fields (D-1638-1).
    pub(crate) slides: Vec<DeckSlide>,
    /// Each deck section's heading, with the number, from 1, of the
    /// outermost section it is in: what a page after it reads where no
    /// slide marks the page, as a component's declared slides do not.
    pub(crate) headings: Vec<(folio_component::Location, usize)>,
}

/// A slide as its furniture reads it (#1638).
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub(crate) struct DeckSlide {
    /// Its `#slide` element.
    pub(crate) start: folio_component::Location,
    /// The number, from 1, of the outermost deck section it is in.
    pub(crate) section: Option<usize>,
    /// Its named fields (D-1638-1).
    pub(crate) fields: EcoVec<(EcoString, Value)>,
}

impl DeckSections {
    /// The deck sections of `slides`, whose sections' headings read as
    /// `titles`, one per section, in order, and whose slides have the
    /// named fields `fields` by their `#slide` element.
    pub(crate) fn new(
        slides: &crate::pipeline::slides::Slides,
        titles: &[EcoString],
        fields: &dyn Fn(folio_component::Location) -> EcoVec<(EcoString, Value)>,
    ) -> Self {
        // The outermost sections: those of the deck's highest level.
        let outer = crate::pipeline::slides::outer_sections(&slides.sections);
        let all = &slides.sections;
        let titles = outer
            .iter()
            .map(|&i| titles.get(i).cloned().unwrap_or_default())
            .collect();
        let slides = slides
            .slides
            .iter()
            .enumerate()
            .map(|(index, slide)| {
                let section =
                    crate::pipeline::slides::outer_section(&slides.sections, &outer, index, slide);
                DeckSlide {
                    start: slide.start,
                    section,
                    fields: fields(slide.start),
                }
            })
            .collect();
        let headings = all
            .iter()
            .enumerate()
            .filter_map(|(index, section)| {
                let number = outer.iter().rposition(|&i| i <= index)? + 1;
                Some((section.heading, number))
            })
            .collect();
        Self {
            titles,
            slides,
            headings,
        }
    }

    /// `page` with its slide's section and fields: the slide of the last
    /// mark it carries that is a slide's, a `#slide`'s or a section-header
    /// slide's heading, else the section of the last deck section's
    /// heading it carries.
    fn view(&self, page: &PageView) -> PageView {
        let mut section = None;
        let mut fields = EcoVec::new();
        // The marks the page sets first, then those carried to it: of a
        // slide that goes on from the page before.
        let set = page.marks.iter().rev().filter(|m| m.here);
        let carried = page.marks.iter().rev().filter(|m| !m.here);
        for mark in set.chain(carried) {
            if let Some(slide) = self.slides.iter().find(|s| s.start == mark.location) {
                section = slide.section;
                fields = slide.fields.clone();
                break;
            }
            if let Some((_, number)) = self.headings.iter().find(|(h, _)| *h == mark.location) {
                section = Some(*number);
                break;
            }
        }
        page.clone()
            .with_sections(section, self.titles.clone())
            .with_slide(fields)
            .with_deck(!self.slides.is_empty())
    }
}

/// Furniture set on one line: its items from the top-left of the line's
/// box, how wide and tall the line is, the boxes of its pieces, its
/// segments where it draws, and how far down its baseline is.
type SetRow = (
    Vec<(Point, FragmentItem)>,
    Abs,
    Abs,
    EcoVec<PieceBox>,
    Vec<Segment>,
    Abs,
);

/// A part of a page's furniture as it is set (#1638): a header's or a
/// footer's line, or each of its items, which writers that place text
/// boxes of their own, as PowerPoint's slides take them, write one box
/// each.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct FurniturePart {
    /// The master's part: `header` or `footer`, or `page` for the body of
    /// a blank page.
    pub part: EcoString,
    /// Its top-left corner on the page.
    pub at: Point,
    /// What it shows, from its top-left corner.
    pub fragment: Fragment,
    /// Its text, run by run, each with the style it is set in: the part's,
    /// or a piece's (D-1331-1).
    pub runs: EcoVec<(EcoString, ComputedStyle)>,
    /// The boxes of the pieces it prints (D-1331-1), in its line's order.
    pub pieces: EcoVec<PieceBox>,
    /// The drawing of graphic primitives it is (D-2058-1), which has no
    /// text; `None` for text. A line that holds drawings is a part for each
    /// drawing, for each piece, without text where it draws, and for the
    /// text before, between and after them, without the spaces beside the
    /// drawings, in the order they are drawn.
    pub drawing: Option<TemplateDrawing>,
    /// How far below its top its text's baseline is, where the text is on
    /// one line; `None` for a drawing.
    pub baseline: Option<Abs>,
    /// Whether it shows the page's number and nothing else, which a
    /// writer may write as a field that keeps it up to date.
    pub number: bool,
    /// Whether it shows the page's number or the count of pages among
    /// other text, which a writer whose pages are numbered otherwise
    /// writes as Folio sets it.
    pub numbered: bool,
    /// The edge of the line its text is set against.
    pub align: PartAlign,
}

/// The box of a piece that a part of the furniture prints (D-1331-1).
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub struct PieceBox {
    /// Which of the part's runs is the piece's text.
    pub run: usize,
    /// Its top-left corner, from the part's.
    pub at: Point,
    /// Its size, its padding and borders in it.
    pub size: Size,
}

/// The edge of its line a part of the furniture is set against.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum PartAlign {
    /// The start.
    Start,
    /// The centre.
    Center,
    /// The end.
    End,
}

/// An item of a part's line as it is set: its items, from the line's
/// top-left, its height, and its left edge, width and whether it shows the
/// page's number alone.
type Placed = (
    Vec<(Point, FragmentItem)>,
    Abs,
    (Abs, Abs, (bool, bool, PartAlign), StyledRuns),
);

/// A part's box in its line, from the line's top-left: its left edge,
/// width and height, whether it shows the page's number alone, the range
/// of its items, and its runs with their styles, the boxes of its pieces
/// and its segments.
type PartBox = (
    Abs,
    Abs,
    Abs,
    (bool, bool, PartAlign),
    std::ops::Range<usize>,
    StyledRuns,
);

/// The runs of a line.
#[derive(Default)]
struct StyledRuns {
    /// Their text and styles.
    runs: EcoVec<(EcoString, ComputedStyle)>,
    /// The boxes of the pieces among them.
    pieces: EcoVec<PieceBox>,
    /// The segments of their line, where any draws.
    segments: Vec<Segment>,
    /// How far down their baseline is, where they are on one line.
    baseline: Option<Abs>,
}

/// A run set in its line: its text and drawings, each with its place, its
/// style, and its box where it is a piece.
struct PlacedRun {
    sets: Vec<(Point, Set)>,
    style: ComputedStyle,
    piece: Option<PieceBox>,
}

/// A drawing of a line of furniture, a piece in it, or the text beside its
/// drawings, from the top-left of the line's box (D-2058-1).
struct Segment {
    at: Point,
    size: Size,
    /// What it shows, from its top-left corner.
    items: Vec<(Point, FragmentItem)>,
    /// Its text, run by run, with the style of each; none for a drawing.
    runs: EcoVec<(EcoString, ComputedStyle)>,
    drawing: Option<TemplateDrawing>,
    /// Whether it is a piece, its first run in the piece's box: all its
    /// text, or none where it draws, which the segments after it then show.
    piece: bool,
}

impl Segment {
    /// The segments of a line of runs: the texts between two drawings or
    /// pieces are one.
    fn of(runs: &[PlacedRun]) -> Vec<Self> {
        let mut out: Vec<Self> = Vec::new();
        // Whether the text before goes on.
        let mut open = false;
        for run in runs {
            if let Some(piece) = run.piece {
                let mut segment = Self {
                    at: piece.at,
                    size: piece.size,
                    items: Vec::new(),
                    runs: EcoVec::from([(EcoString::new(), run.style.clone())]),
                    drawing: None,
                    piece: true,
                };
                open = false;
                if let [(at, set)] = &*run.sets
                    && let Source::Text(text) = &set.source
                {
                    let by = Point::new(at.x - piece.at.x, at.y - piece.at.y);
                    segment.items = shifted(&set.items, by);
                    segment.runs.make_mut()[0].0 = text.clone();
                    out.push(segment);
                    continue;
                }
                out.push(segment);
            }
            for (at, set) in &run.sets {
                let mut segment = Self {
                    at: *at,
                    size: Size::new(set.width, set.height),
                    items: set.items.clone(),
                    runs: EcoVec::new(),
                    drawing: None,
                    piece: false,
                };
                let text = match &set.source {
                    Source::Drawing(drawing) => {
                        segment.drawing = Some(drawing.clone());
                        open = false;
                        out.push(segment);
                        continue;
                    }
                    Source::Text(text) => (text.clone(), run.style.clone()),
                };
                match out.last_mut().filter(|_| open) {
                    Some(before) => before.add(segment, text),
                    None => {
                        segment.runs.push(text);
                        out.push(segment);
                    }
                }
                open = true;
            }
            open &= run.piece.is_none();
        }
        for segment in &mut out {
            segment.trim();
        }
        out.retain(|s| s.piece || s.drawing.is_some() || !s.runs.is_empty());
        out
    }

    /// Goes on with `next`, whose text is `text`, to its right.
    fn add(&mut self, next: Self, text: (EcoString, ComputedStyle)) {
        let top = self.at.y.min(next.at.y);
        let bottom = (self.at.y + self.size.height).max(next.at.y + next.size.height);
        self.items = shifted(&self.items, Point::new(Abs::zero(), self.at.y - top));
        let by = Point::new(next.at.x - self.at.x, next.at.y - top);
        self.items.extend(shifted(&next.items, by));
        self.at.y = top;
        self.size = Size::new(by.x + next.size.width, bottom - top);
        self.runs.push(text);
    }

    /// Leaves out the spaces at the ends of its text, which part it from a
    /// drawing: its place keeps it apart.
    fn trim(&mut self) {
        if self.piece || self.drawing.is_some() {
            return;
        }
        let space = |run: &folio_component::GlyphRun, glyph: &folio_component::Glyph| {
            run.text
                .get(glyph.range.start as usize..glyph.range.end as usize)
                .is_some_and(|text| text.chars().all(char::is_whitespace))
        };
        let wide = |run: &folio_component::GlyphRun,
                    glyphs: &mut dyn Iterator<Item = &folio_component::Glyph>| {
            glyphs
                .take_while(|glyph| space(run, glyph))
                .fold(Abs::zero(), |w, glyph| w + glyph.x_advance.at(run.size))
        };
        let texts = || {
            self.items.iter().filter_map(|(_, item)| match item {
                FragmentItem::Text(run) => Some(run),
                _ => None,
            })
        };
        let left = texts()
            .next()
            .map_or(Abs::zero(), |run| wide(run, &mut run.glyphs.iter()));
        let right = (texts().next_back())
            .map_or(Abs::zero(), |run| wide(run, &mut run.glyphs.iter().rev()));
        for (pos, _) in &mut self.items {
            pos.x -= left;
        }
        self.at.x += left;
        self.size.width = (self.size.width - left - right).max(Abs::zero());
        let mut runs: Vec<_> = self.runs.iter().cloned().collect();
        while let Some((text, _)) = runs.first_mut() {
            *text = text.trim_start().into();
            if !text.is_empty() {
                break;
            }
            runs.remove(0);
        }
        while let Some((text, _)) = runs.last_mut() {
            *text = text.trim_end().into();
            if !text.is_empty() {
                break;
            }
            runs.pop();
        }
        self.runs = runs.into();
    }
}

/// Items moved by `by`.
fn shifted(items: &[(Point, FragmentItem)], by: Point) -> Vec<(Point, FragmentItem)> {
    items
        .iter()
        .map(|(pos, item)| (Point::new(pos.x + by.x, pos.y + by.y), item.clone()))
        .collect()
}

/// Runs with the styles they are set in: `style`, or a piece's; `pieces`
/// are the boxes of those.
fn styled_runs(
    (runs, pieces, baseline): (&[Run], EcoVec<PieceBox>, Abs),
    style: &ComputedStyle,
    parts: &FurnitureParts,
    footer: bool,
    item: Option<usize>,
    segments: Vec<Segment>,
) -> StyledRuns {
    let set: EcoVec<_> = runs
        .iter()
        .map(|run| {
            let own = match &run.piece {
                Some(classes) => parts.piece(footer, item, classes).unwrap_or(style),
                None => style,
            };
            (run.text(), own.clone())
        })
        .collect();
    // Set as wide as it is, its text has more lines by forced breaks alone.
    let breaks = |c| {
        matches!(
            c,
            '\n' | '\r' | '\u{b}' | '\u{c}' | '\u{85}' | '\u{2028}' | '\u{2029}'
        )
    };
    let one = !set
        .iter()
        .any(|(text, _): &(EcoString, _)| text.contains(breaks));
    StyledRuns {
        runs: set,
        pieces,
        segments,
        baseline: one.then_some(baseline),
    }
}

/// The baseline of the text of `items`, where all of it is on one.
fn one_baseline(items: &[(Point, FragmentItem)]) -> Option<Abs> {
    let text = |(at, item): &(Point, FragmentItem)| match item {
        FragmentItem::Text(_) => Some(at.y),
        _ => None,
    };
    let mut lines = items.iter().filter_map(text);
    let first = lines.next()?;
    lines.all(|y| y == first).then_some(first)
}

/// The left and right edges of what items show, `None` for none.
fn extent(items: &[(Point, FragmentItem)]) -> Option<(Abs, Abs)> {
    let mut out: Option<(Abs, Abs)> = None;
    for (pos, item) in items {
        let width = match item {
            FragmentItem::Text(run) => run.width(),
            FragmentItem::Group(group) => group.size.width,
            _ => continue,
        };
        let (left, right) = out.get_or_insert((pos.x, pos.x + width));
        *left = (*left).min(pos.x);
        *right = (*right).max(pos.x + width);
    }
    out
}

/// The edge a part's `align` sets its line against.
fn align_of(style: &ComputedStyle, props: &Properties) -> PartAlign {
    match style.value(props, super::builtin(props, "align")) {
        Some(Value::Keyword(k)) if matches!(k.as_str(), "center" | "centre") => PartAlign::Center,
        Some(Value::Keyword(k)) if matches!(k.as_str(), "end" | "right") => PartAlign::End,
        _ => PartAlign::Start,
    }
}

/// Whether a part's `content` prints the page's number or the count of
/// pages (#1638).
fn numbered(style: &ComputedStyle, props: &Properties) -> bool {
    match style.value(props, super::builtin(props, "content")) {
        Some(Value::Array(items)) => items.iter().any(
            |item| matches!(item, Value::Call(name, _) if matches!(name.as_str(), "page-number" | "page-count")),
        ),
        Some(Value::Call(name, _)) => matches!(name.as_str(), "page-number" | "page-count"),
        _ => false,
    }
}

/// Whether a part's `content` is the page's number alone (#1638).
fn number_only(style: &ComputedStyle, props: &Properties) -> bool {
    let value = style.value(props, super::builtin(props, "content"));
    let pieces = match value {
        Some(Value::Array(items)) => items.as_slice(),
        Some(single) => std::slice::from_ref(single),
        None => return false,
    };
    matches!(pieces, [Value::Call(name, _)] if name.as_str() == "page-number")
}

/// A run of furniture: plain, or a piece of the classes `piece(..)` gives
/// it (D-1331-1).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Run {
    shown: Vec<Shown>,
    piece: Option<EcoString>,
}

/// What a run shows, one after another on its line.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Shown {
    /// Text.
    Text(EcoString),
    /// The drawings that start at a graphic primitive of its `content`, by
    /// its place among them (D-2058-1).
    Drawing(usize),
}

impl Run {
    /// Plain text.
    fn plain(text: EcoString) -> Self {
        Self {
            shown: vec![Shown::Text(text)],
            piece: None,
        }
    }

    /// Its text, without its drawings.
    fn text(&self) -> EcoString {
        self.shown
            .iter()
            .map(|shown| match shown {
                Shown::Text(text) => text.clone(),
                Shown::Drawing(_) => EcoString::new(),
            })
            .collect()
    }

    /// Whether it draws.
    fn draws(&self) -> bool {
        self.shown.iter().any(|s| matches!(s, Shown::Drawing(_)))
    }
}

/// A run of text, or a drawing, set on its line: its items from its left
/// edge and the top of its box, its width, its baseline and its height.
struct Set {
    items: Vec<(Point, FragmentItem)>,
    width: Abs,
    baseline: Abs,
    height: Abs,
    source: Source,
}

/// What a [`Set`] sets.
enum Source {
    /// Text, as it is written.
    Text(EcoString),
    /// A drawing.
    Drawing(TemplateDrawing),
}

impl Furnisher<'_, '_> {
    /// The furniture of the page `page` shows (its number counted from 1,
    /// and its running marks), of a master and its style, in a document of
    /// `count` pages (`None` where it is not known), as a group in the
    /// page's coordinates; `blank` for a page of the `blank` master that
    /// padding adds, whose body prints the page's `content`. `None` when
    /// the page prints nothing apart from its flow.
    pub(super) fn furniture(
        &self,
        page: &PageView,
        count: Option<&str>,
        master: &PageMaster,
        style: &MasterStyle,
        blank: bool,
    ) -> Option<(Fragment, EcoVec<FurniturePart>)> {
        // In a deck, the page knows the section its slide is in (#1638).
        let in_deck;
        let page = match self.deck {
            Some(deck) => {
                in_deck = deck.view(page);
                &in_deck
            }
            None => page,
        };
        let mut group = Fragment::new(master.size);
        let header = Name::new("header").expect("a name");
        let footer = Name::new("footer").expect("a name");
        let mut parts = EcoVec::new();
        for (part, part_style, region, items) in [
            (
                Some(&header),
                &style.header,
                Region::Header,
                &style.parts.header,
            ),
            (
                Some(&footer),
                &style.footer,
                Region::Footer,
                &style.parts.footer,
            ),
            (None, &style.page, Region::Body, &EcoVec::new()),
        ] {
            if region == Region::Body && !blank {
                continue;
            }
            let in_footer = region == Region::Footer;
            // Out over the margin column where its `extend` says so
            // (D-2051-1); a blank page's text keeps to the body.
            let rect = match region {
                Region::Body => master.region(region),
                // At one place on every slide (D-2227-2).
                Region::Footer if style.slide_footer.is_some() => {
                    crate::style::footer_box(master.size)
                }
                _ => master.furniture_region(region, Extend::of(part_style, self.props)),
            };
            let width = rect.size.width;
            // The items at the start, the centre and the end of the line
            // (D-1331-1), where any prints something; else the part's own
            // `content`.
            let own_items = match in_footer && style.slide_footer.is_some() {
                true => &EcoVec::new(),
                false => items,
            };
            let mut set_items: Vec<Placed> = own_items
                .iter()
                .enumerate()
                .map(|(i, item_style)| {
                    let drawn = |n| !style.parts.drawings(in_footer, Some(i), n).is_empty();
                    let runs = self.content(item_style, page, count, &drawn);
                    let none = (
                        Vec::new(),
                        Abs::zero(),
                        (
                            Abs::zero(),
                            Abs::zero(),
                            (false, false, PartAlign::Start),
                            StyledRuns::default(),
                        ),
                    );
                    let Some(runs) = runs else {
                        return none;
                    };
                    let Some((items, w, h, pieces, segments, baseline)) =
                        self.set_row(&runs, item_style, part, &style.parts, in_footer, Some(i))
                    else {
                        return none;
                    };
                    let x = match i {
                        0 => Abs::zero(),
                        1 => (width - w) / 2.0,
                        _ => width - w,
                    };
                    let items = items
                        .into_iter()
                        .map(|(pos, item)| (Point::new(pos.x + x, pos.y), item))
                        .collect();
                    let styled = styled_runs(
                        (&runs, pieces, baseline),
                        item_style,
                        &style.parts,
                        in_footer,
                        Some(i),
                        segments,
                    );
                    let align = match i {
                        0 => PartAlign::Start,
                        1 => PartAlign::Center,
                        _ => PartAlign::End,
                    };
                    let shows = (
                        number_only(item_style, self.props),
                        numbered(item_style, self.props),
                        align,
                    );
                    (items, h, (x, w, shows, styled))
                })
                .collect();
            if in_footer && style.slide_footer.is_some() {
                set_items = self.slide_footer(page, count, part, style, width);
            }
            // The items take the part's place where any has `content`
            // (D-1331-1), as the style stage warns, whatever this page
            // prints.
            let has_items = items.iter().any(|item| {
                !matches!(
                    item.value(self.props, super::builtin(self.props, "content")),
                    None | Some(Value::None)
                )
            });
            // Each part's box in the line, from the line's top-left: its
            // left edge, width and height, and whether it shows the page's
            // number alone, with the range of its items.
            let mut boxes: Vec<PartBox> = Vec::new();
            let (items, height) = if has_items {
                if set_items.iter().all(|(items, ..)| items.is_empty()) {
                    continue;
                }
                // Each item centred in the height of the tallest.
                let height = set_items
                    .iter()
                    .map(|(_, h, _)| *h)
                    .fold(Abs::zero(), Abs::max);
                let mut out = Vec::new();
                for (items, h, (x, w, number, mut styled)) in set_items {
                    if items.is_empty() {
                        continue;
                    }
                    let dy = (height - h) / 2.0;
                    for segment in &mut styled.segments {
                        segment.at.y += dy;
                    }
                    for piece in styled.pieces.make_mut() {
                        piece.at.y += dy;
                    }
                    styled.baseline = styled.baseline.map(|y| y + dy);
                    boxes.push((
                        x,
                        w,
                        height,
                        number,
                        out.len()..out.len() + items.len(),
                        styled,
                    ));
                    out.extend(
                        items
                            .into_iter()
                            .map(|(pos, item)| (Point::new(pos.x, pos.y + dy), item)),
                    );
                }
                (out, height)
            } else {
                // A blank page's body draws nothing (D-2058-1).
                let drawn = |n| {
                    region != Region::Body && !style.parts.drawings(in_footer, None, n).is_empty()
                };
                let Some(runs) = self.content(part_style, page, count, &drawn) else {
                    continue;
                };
                // A blank page's body prints its pieces as plain text:
                // pieces are styled in headers and footers alone.
                if region == Region::Body || runs.iter().all(|r| r.piece.is_none() && !r.draws()) {
                    let text: EcoString = runs.iter().map(Run::text).collect();
                    let Some(set) = (self.furnish)(part_style, part, &text) else {
                        continue;
                    };
                    let (items, height) = self.set(set, width);
                    // Its box: where its `align` set its text.
                    let (left, right) = extent(&items).unwrap_or((Abs::zero(), width));
                    boxes.push((
                        left,
                        right - left,
                        height,
                        (
                            number_only(part_style, self.props),
                            numbered(part_style, self.props),
                            align_of(part_style, self.props),
                        ),
                        0..items.len(),
                        StyledRuns {
                            runs: EcoVec::from([(text, part_style.clone())]),
                            baseline: one_baseline(&items),
                            ..StyledRuns::default()
                        },
                    ));
                    (items, height)
                } else {
                    let Some((items, w, h, pieces, segments, baseline)) =
                        self.set_row(&runs, part_style, part, &style.parts, in_footer, None)
                    else {
                        continue;
                    };
                    // Placed by the part's `align`.
                    let x = match part_style.value(self.props, super::builtin(self.props, "align"))
                    {
                        Some(Value::Keyword(k)) if matches!(k.as_str(), "center" | "centre") => {
                            (width - w) / 2.0
                        }
                        Some(Value::Keyword(k)) if matches!(k.as_str(), "end" | "right") => {
                            width - w
                        }
                        _ => Abs::zero(),
                    };
                    let items: Vec<_> = items
                        .into_iter()
                        .map(|(pos, item)| (Point::new(pos.x + x, pos.y), item))
                        .collect();
                    boxes.push((
                        x,
                        w,
                        h,
                        (
                            number_only(part_style, self.props),
                            numbered(part_style, self.props),
                            align_of(part_style, self.props),
                        ),
                        0..items.len(),
                        styled_runs(
                            (&runs, pieces, baseline),
                            part_style,
                            &style.parts,
                            in_footer,
                            None,
                            segments,
                        ),
                    ));
                    (items, h)
                }
            };
            if items.is_empty() {
                continue;
            }
            // Centred in the region's height (D-77-4), and kept on the page
            // where it is taller than its region.
            let y = (rect.origin.y + (rect.size.height - height) / 2.0)
                .min(master.size.height - height)
                .max(Abs::zero());
            let name = part.map_or_else(|| EcoString::from("page"), |p| p.as_str().into());
            for (x, w, h, (number, numbered, align), range, runs) in boxes {
                let draws = !runs.segments.is_empty();
                for (index, segment) in runs.segments.iter().enumerate() {
                    let mut own = Fragment::new(segment.size);
                    own.artifact = true;
                    for (pos, item) in &segment.items {
                        own.push(*pos, item.clone());
                    }
                    let text = segment.drawing.is_none();
                    parts.push(FurniturePart {
                        part: name.clone(),
                        at: Point::new(rect.origin.x + x + segment.at.x, y + segment.at.y),
                        fragment: own,
                        pieces: segment
                            .piece
                            .then_some(PieceBox {
                                run: 0,
                                at: Point::zero(),
                                size: segment.size,
                            })
                            .into_iter()
                            .collect(),
                        drawing: segment.drawing.clone(),
                        baseline: (runs.baseline.filter(|_| text)).map(|y| y - segment.at.y),
                        runs: segment.runs.clone(),
                        number: false,
                        numbered: numbered && text,
                        // Text grows away from the drawing beside it.
                        align: match index {
                            _ if index > 0 => PartAlign::Start,
                            _ if runs.segments.len() > 1 => PartAlign::End,
                            _ => align,
                        },
                    });
                }
                if draws {
                    continue;
                }
                // Its items, from its top-left corner.
                let mut own = Fragment::new(Size::new(w, h));
                own.artifact = true;
                for (pos, item) in items.get(range).into_iter().flatten() {
                    own.push(Point::new(pos.x - x, pos.y), item.clone());
                }
                parts.push(FurniturePart {
                    part: name.clone(),
                    at: Point::new(rect.origin.x + x, y),
                    fragment: own,
                    pieces: runs.pieces,
                    drawing: None,
                    baseline: runs.baseline,
                    runs: runs.runs,
                    number,
                    numbered: numbered && !number,
                    align,
                });
            }
            let mut fragment = Fragment::new(Size::new(width, height));
            for (pos, item) in items {
                fragment.push(pos, item);
            }
            group.push_fragment(Point::new(rect.origin.x, y), fragment);
        }
        group.artifact = true;
        (!parts.is_empty()).then_some((group, parts))
    }

    /// The runs of a `content` value for `page`: its strings, the page's
    /// number for each `page-number()`, the last number of the pages numbered
    /// as it is for each `page-count()` (D-881-1), the text of the running marks that `first-mark(..)`
    /// and `last-mark(..)` name (SPEC §7.8), the document's fields that
    /// `field(doc.<name>)` names and the pieces of `piece(..)` (D-1331-1),
    /// and what the furniture functions of the components in use give (§3.2).
    /// A graphic primitive is a drawing of its own where `drawn` says that one
    /// starts at it (D-2058-1). `None` for `none` and for text that prints
    /// nothing.
    fn content(
        &self,
        style: &ComputedStyle,
        page: &PageView,
        count: Option<&str>,
        drawn: &dyn Fn(usize) -> bool,
    ) -> Option<Vec<Run>> {
        let Self { props, doc, .. } = *self;
        let value = style.value(props, super::builtin(props, "content"))?;
        let pieces = match value {
            Value::Array(items) => items.as_slice(),
            single => std::slice::from_ref(single),
        };
        let mut runs: Vec<Run> = Vec::new();
        let mut out = EcoString::new();
        let flush = |out: &mut EcoString, runs: &mut Vec<Run>| {
            if !out.is_empty() {
                runs.push(Run::plain(std::mem::take(out)));
            }
        };
        for piece in pieces {
            match piece {
                Value::Str(text) => out.push_str(text),
                Value::Call(name, args) => match name.as_str() {
                    "page-number" => out.push_str(&page.label),
                    // In a deck (#1638): nothing on a page of no section, and
                    // in a document.
                    "section-number" => {
                        if let Some(section) = page.section {
                            out.push_str(&eco_format!("{section}"));
                        }
                    }
                    "section-count" => {
                        if !page.sections.is_empty() {
                            out.push_str(&eco_format!("{}", page.sections.len()));
                        }
                    }
                    // Where the pages are not all laid out (D-1330-1).
                    "page-count" => match count {
                        Some(count) => out.push_str(count),
                        None => out.push_str(crate::resolve::UNRESOLVED),
                    },
                    "field" => {
                        if let Some(text) = field_text(args, page, doc) {
                            out.push_str(&text);
                        }
                    }
                    "piece" => {
                        // Its text, or a field's (D-1638-1), and its drawings.
                        let held = match args.first() {
                            Some(Value::Array(items)) => items.as_slice(),
                            Some(single) => std::slice::from_ref(single),
                            None => &[],
                        };
                        let mut shown = Vec::new();
                        let mut text = EcoString::new();
                        for item in held {
                            match item {
                                Value::Str(own) => text.push_str(own),
                                Value::Call(name, inner) if name.as_str() == "field" => {
                                    text.push_str(
                                        &field_text(inner, page, doc).unwrap_or_default(),
                                    );
                                }
                                Value::Call(name, inner)
                                    if !folio_component::is_reserved_furniture(name.as_str()) =>
                                {
                                    // Its text alone, in this piece's look
                                    // (D-2127-1).
                                    let runs = self.called(name.as_str(), inner, page);
                                    for (n, (own, _)) in runs.into_iter().flatten().enumerate() {
                                        if n > 0 {
                                            text.push(' ');
                                        }
                                        text.push_str(&own);
                                    }
                                }
                                _ => {
                                    if drawing_place(item).is_some_and(drawn) {
                                        if !text.is_empty() {
                                            shown.push(Shown::Text(std::mem::take(&mut text)));
                                        }
                                        shown.extend(drawing_place(item).map(Shown::Drawing));
                                    }
                                }
                            }
                        }
                        if !text.is_empty() {
                            shown.push(Shown::Text(text));
                        }
                        flush(&mut out, &mut runs);
                        let classes = match args.get(1) {
                            Some(Value::Str(classes)) => classes.clone(),
                            _ => EcoString::new(),
                        };
                        let run = Run {
                            shown,
                            piece: Some(classes),
                        };
                        if run.draws() || !run.text().trim().is_empty() {
                            runs.push(run);
                        }
                    }
                    folio_component::DRAWING_FURNITURE => {
                        if let Some(n) = drawing_place(piece).filter(|&n| drawn(n)) {
                            flush(&mut out, &mut runs);
                            runs.push(Run {
                                shown: vec![Shown::Drawing(n)],
                                piece: None,
                            });
                        }
                    }
                    which @ ("first-mark" | "last-mark") => {
                        let Some(element) = args.first().and_then(mark_name) else {
                            continue;
                        };
                        let mark = if which == "first-mark" {
                            page.first_mark(&element)
                        } else {
                            page.last_mark(&element)
                        };
                        if let Some(mark) = mark {
                            out.push_str(&mark.text);
                        }
                    }
                    function => {
                        let text = self.called(function, args, page);
                        // Its text, and the pieces a package's prints
                        // (D-1638-1).
                        for (n, (text, piece)) in text.into_iter().flatten().enumerate() {
                            // Runs a function returns are parted by spaces.
                            if n > 0 {
                                out.push(' ');
                            }
                            match piece {
                                None => out.push_str(&text),
                                Some(classes) => {
                                    flush(&mut out, &mut runs);
                                    if !text.trim().is_empty() {
                                        runs.push(Run {
                                            shown: vec![Shown::Text(text)],
                                            piece: Some(classes),
                                        });
                                    }
                                }
                            }
                        }
                    }
                },
                _ => {}
            }
        }
        flush(&mut out, &mut runs);
        // A separator beside a function that printed nothing is dropped.
        if let Some(Run { shown, piece: None }) = runs.first_mut()
            && let Some(Shown::Text(text)) = shown.first_mut()
        {
            *text = text.trim_start().into();
        }
        if let Some(Run { shown, piece: None }) = runs.last_mut()
            && let Some(Shown::Text(text)) = shown.last_mut()
        {
            *text = text.trim_end().into();
        }
        runs.retain(|r| r.draws() || !r.text().is_empty());
        (!runs.is_empty()).then_some(runs)
    }

    /// What the furniture function `function` gives for `page`: that of the
    /// component a qualified call names in `args` (SPEC §3.2), or else of
    /// the first component in use that declares it.
    fn called(
        &self,
        function: &str,
        args: &[Value],
        page: &PageView,
    ) -> Option<crate::package::FurnitureRuns> {
        let namespace = crate::component::furniture_namespace(args);
        self.host
            .into_iter()
            .flat_map(ComponentHost::components)
            .filter(|c| namespace.is_none_or(|n| &c.manifest.namespace() == n))
            .find_map(|c| {
                c.declarations
                    .furniture
                    .iter()
                    .any(|f| f.name.as_str() == function)
                    .then(|| match self.call {
                        Some(call) => call(c, function, page),
                        None => c.furniture(function, page).map(|t| vec![(t, None)]),
                    })
                    .flatten()
            })
    }

    /// The items of the footer that slide master `style` gives its slides
    /// (SPEC §11.3, D-2227-2), in a line `width` wide: the text in the
    /// middle, broken into lines where it would reach the slide's number,
    /// and the number at the end.
    fn slide_footer(
        &self,
        page: &PageView,
        count: Option<&str>,
        part: Option<&Name>,
        style: &MasterStyle,
        width: Abs,
    ) -> Vec<Placed> {
        let [_, center, end] = style.parts.footer.as_slice() else {
            return Vec::new();
        };
        let content = super::builtin(self.props, "content");
        let pieces = match center.value(self.props, content) {
            Some(Value::Array(items)) => items.as_slice(),
            Some(single) => std::slice::from_ref(single),
            None => &[],
        };
        // What the slide has nothing for is no piece of its footer.
        let pieces = pieces.iter().filter_map(|piece| match piece {
            Value::Str(text) => Some(FooterPiece::Text(text.clone())),
            Value::Call(name, args) => match name.as_str() {
                "page-number" => Some(FooterPiece::Number(page.label.clone())),
                "section-number" => page
                    .section
                    .map(|section| FooterPiece::Text(eco_format!("{section}"))),
                "section-count" => (!page.sections.is_empty())
                    .then(|| FooterPiece::Text(eco_format!("{}", page.sections.len()))),
                "page-count" => Some(FooterPiece::Text(
                    count.unwrap_or(crate::resolve::UNRESOLVED).into(),
                )),
                "field" => field_text(args, page, self.doc)
                    .filter(|text| !text.is_empty())
                    .map(FooterPiece::Field),
                _ => None,
            },
            _ => None,
        });
        let (text, number) = split_footer(pieces.collect());
        let row = |text: &EcoString, item: usize, style_of: &ComputedStyle| {
            let runs = [Run::plain(text.clone())];
            self.set_row(&runs, style_of, part, &style.parts, true, Some(item))
        };
        let placed = |text: EcoString,
                      (items, height): (Vec<(Point, FragmentItem)>, Abs),
                      style: &ComputedStyle,
                      align,
                      at: Abs| {
            let (left, right) = extent(&items)?;
            let baseline = one_baseline(&items);
            let items = (items.into_iter())
                .map(|(pos, item)| (Point::new(pos.x + at, pos.y), item))
                .collect();
            let runs = StyledRuns {
                runs: EcoVec::from([(text, style.clone())]),
                baseline,
                ..StyledRuns::default()
            };
            let shows = (false, false, align);
            Some((items, height, (left + at, right - left, shows, runs)))
        };
        let mut out: Vec<Placed> = Vec::new();
        let mut room = width;
        if let Some((items, w, h, ..)) = row(&number, 2, end) {
            // As much room on the left keeps the text in the middle.
            let size = end.value(self.props, super::builtin(self.props, "font-size"));
            let gap = match size {
                Some(Value::Length(size)) => *size,
                _ => Abs::zero(),
            };
            room = (width - (w + gap) * 2.0).max(width / 4.0);
            out.extend(placed(number, (items, h), end, PartAlign::End, width - w));
        }
        if let Some((items, w, h, ..)) = row(&text, 1, center) {
            let (items, height, w) = match w > room {
                true => match (self.furnish)(center, part, &text) {
                    Some(set) => {
                        let (items, height) = self.set(set, room);
                        (items, height, room)
                    }
                    None => (items, h, w),
                },
                false => (items, h, w),
            };
            let at = (width - w) / 2.0;
            let shown = placed(text, (items, height), center, PartAlign::Center, at);
            out.splice(0..0, shown);
        }
        out
    }

    /// Runs of furniture set on one line, unbroken, on a shared baseline:
    /// plain runs in `style`, pieces in their own styles with their
    /// padding, borders and background (D-1331-1). The items from the
    /// top-left of the line's box, how wide and tall it is, and the boxes of
    /// the pieces; `None` where nothing prints.
    fn set_row(
        &self,
        runs: &[Run],
        style: &ComputedStyle,
        part: Option<&Name>,
        parts: &FurnitureParts,
        footer: bool,
        item: Option<usize>,
    ) -> Option<SetRow> {
        // Each run set alone, its text and drawings one after another, with
        // its place among them, its style and the box of a piece.
        let mut sets: Vec<(usize, Vec<Set>, &ComputedStyle, Option<BlockBox>)> = Vec::new();
        for (n, run) in runs.iter().enumerate() {
            let run_style = match &run.piece {
                Some(classes) => parts.piece(footer, item, classes).unwrap_or(style),
                None => style,
            };
            let mut shown = Vec::new();
            for part_of in &run.shown {
                match part_of {
                    Shown::Text(text) => shown.extend(self.set_text(text, run_style, part)),
                    Shown::Drawing(n) => {
                        let drawings = parts.drawings(footer, item, *n);
                        shown.extend(drawings.iter().filter_map(|d| self.set_drawing(d)));
                    }
                }
            }
            if shown.is_empty() {
                continue;
            }
            let width = shown.iter().fold(Abs::zero(), |w, set| w + set.width);
            let frame = run.piece.as_ref().map(|_| {
                BlockBox::of(
                    run_style,
                    self.props,
                    folio_syntax::Span::detached(),
                    Abs::zero(),
                    width,
                )
            });
            sets.push((n, shown, run_style, frame));
        }
        if sets.is_empty() {
            return None;
        }
        // How far `sets` reach above and below their shared baseline.
        let reach = |sets: &mut dyn Iterator<Item = &Set>| {
            sets.fold((Abs::zero(), Abs::zero()), |(above, below), set| {
                (
                    above.max(set.baseline),
                    below.max(set.height - set.baseline),
                )
            })
        };
        let (baseline, below) = reach(&mut sets.iter().flat_map(|(_, shown, ..)| shown));
        let mut out = Vec::new();
        let mut pieces = EcoVec::new();
        let mut placed = Vec::new();
        let mut x = Abs::zero();
        for (run, shown, style, frame) in sets {
            let mut piece = None;
            let mut end = Abs::zero();
            if let Some(frame) = &frame {
                let line = |s: &Option<folio_component::Stroke>| {
                    s.as_ref().map_or(Abs::zero(), |s| s.thickness)
                };
                let left = frame.padding.left + line(&frame.border.left);
                let right = frame.padding.right + line(&frame.border.right);
                let top = frame.padding.top + line(&frame.border.top);
                let bottom = frame.padding.bottom + line(&frame.border.bottom);
                let width = shown.iter().fold(Abs::zero(), |w, set| w + set.width);
                let (own, own_below) = reach(&mut shown.iter());
                // The box reaches above and below the line, as an inline
                // box's padding does: it takes no height.
                let size = Size::new(left + width + right, top + own + own_below + bottom);
                let mut boxed = Fragment::new(size);
                frame_box(&mut boxed, frame);
                let at = Point::new(x, baseline - own - top);
                let own = PieceBox { run, at, size };
                pieces.push(own);
                piece = Some(own);
                out.push((at, FragmentItem::Group(boxed)));
                x += left;
                end = right;
            }
            let mut own = PlacedRun {
                sets: Vec::with_capacity(shown.len()),
                style: style.clone(),
                piece,
            };
            for set in shown {
                let at = Point::new(x, baseline - set.baseline);
                out.extend(
                    (set.items.iter())
                        .map(|(pos, item)| (Point::new(pos.x + at.x, pos.y + at.y), item.clone())),
                );
                x += set.width;
                own.sets.push((at, set));
            }
            placed.push(own);
            x += end;
        }
        let segments = match runs.iter().any(Run::draws) {
            true => Segment::of(&placed),
            false => Vec::new(),
        };
        Some((out, x, baseline + below, pieces, segments, baseline))
    }

    /// Text of furniture in `style`, in the part `part` of the page, set on
    /// one line; `None` for text that shows nothing.
    fn set_text(&self, text: &str, style: &ComputedStyle, part: Option<&Name>) -> Option<Set> {
        let source = Source::Text(text.into());
        // Spaces at the run's ends, which a line would drop, are kept
        // as no-break spaces: they part it from the runs beside it.
        let trimmed = text.trim_matches(' ');
        let lead = text.len() - text.trim_start_matches(' ').len();
        let trail = text.len() - text.trim_end_matches(' ').len();
        let kept: EcoString = if trimmed.is_empty() {
            "\u{a0}".repeat(text.len()).into()
        } else {
            eco_format!(
                "{}{trimmed}{}",
                "\u{a0}".repeat(lead),
                "\u{a0}".repeat(trail)
            )
        };
        let text = (self.furnish)(style, part, &kept)?;
        let (items, height) = self.set(text, Abs::pt(1e5));
        // The line's extent, however its `align` placed it.
        let mut left = Abs::pt(1e9);
        let mut right = Abs::pt(-1e9);
        let mut baseline = None;
        for (pos, item) in &items {
            let w = match item {
                FragmentItem::Text(glyphs) => {
                    baseline.get_or_insert(pos.y);
                    glyphs.width()
                }
                FragmentItem::Group(group) => group.size.width,
                _ => Abs::zero(),
            };
            left = left.min(pos.x);
            right = right.max(pos.x + w);
        }
        if right < left {
            return None;
        }
        let items = items
            .into_iter()
            .map(|(pos, item)| (Point::new(pos.x - left, pos.y), item))
            .collect();
        Some(Set {
            items,
            width: right - left,
            baseline: baseline.unwrap_or(height),
            height,
            source,
        })
    }

    /// A drawing of furniture on its line, its lowest point on the baseline
    /// as in a line of text (D-2058-1); `None` for one that draws nothing.
    fn set_drawing(&self, drawing: &TemplateDrawing) -> Option<Set> {
        let laid = self.draw?(drawing)?;
        if laid.items.is_empty() {
            return None;
        }
        let metrics = &laid.metrics;
        Some(Set {
            items: laid
                .items
                .iter()
                .map(|(pos, item)| (Point::new(pos.x, pos.y + metrics.ascent), item.clone()))
                .collect(),
            width: metrics.width,
            baseline: metrics.ascent,
            height: metrics.ascent + metrics.descent,
            source: Source::Drawing(drawing.clone()),
        })
    }

    /// The items of furniture text set in lines `width` wide, from the
    /// top-left of its first line's box, and how tall its lines are.
    pub(super) fn set(&self, text: &Text, width: Abs) -> (Vec<(Point, FragmentItem)>, Abs) {
        let lines = super::lines_at(
            text,
            self.props,
            self.fonts,
            Maths::default(),
            self.caches.cache,
            self.caches.containers,
            width,
            super::flow::GridRegions::Blocks,
            &mut || {},
        )
        .lines;
        let flow = Flow::new(
            text,
            self.caches,
            &lines.paragraphs,
            &lines.slots,
            self.props,
            self.fonts,
            width,
            // Furniture is not broken across pages.
            Abs::pt(1e6),
            Sizes {
                inline: None,
                block: None,
                maths: &lines.maths,
            },
            &lines.grids,
            &[],
            EcoVec::new(),
            NoteWidths::default(),
            &mut || {},
        );
        let mut items = Vec::new();
        let mut y = Abs::zero();
        let mut first = true;
        for item in &flow.items {
            let Leaf::Paragraph(info) = &item.leaf else {
                continue;
            };
            for (l, line) in info.layout.lines.iter().enumerate() {
                if !first {
                    y += info.leading;
                }
                first = false;
                let baseline = y + line.ascent;
                set_line(info, l, baseline, &mut items);
                y = baseline + line.descent;
            }
        }
        (items, y)
    }
}

/// The text of `field(doc.<name>)` (D-1331-1) or `field(slide.<name>)`
/// (D-1638-1) on `page`, whose arguments are `args`: the document's
/// field, or the field of the slide the page shows, an array's items
/// joined by commas; `None` where it has none.
fn field_text(
    args: &[Value],
    page: &PageView,
    doc: &[(EcoString, EcoString)],
) -> Option<EcoString> {
    let Some(Value::Keyword(field)) = args.first() else {
        return None;
    };
    match args.get(1) {
        Some(Value::Keyword(of)) if of.as_str() == "slide" => {
            slide_text(page.slide_field(field.as_str())?)
        }
        _ => doc
            .iter()
            .find(|(n, _)| n == field.as_str())
            .map(|(_, text)| text.clone()),
    }
}

/// A slide's field as furniture prints it (D-1638-1).
pub(crate) fn slide_text(value: &Value) -> Option<EcoString> {
    Some(match value {
        Value::Str(text) => text.clone(),
        Value::Int(n) => eco_format!("{n}"),
        Value::Number(n) => eco_format!("{}", n.get()),
        Value::Bool(b) => eco_format!("{b}"),
        Value::Array(items) => {
            let parts: Vec<EcoString> = items.iter().filter_map(slide_text).collect();
            EcoString::from(parts.join(", "))
        }
        _ => return None,
    })
}

/// Draws a piece's background and borders around its box (D-1331-1).
fn frame_box(fragment: &mut Fragment, frame: &BlockBox) {
    use folio_component::{Path, Shape};
    let size = fragment.size;
    let source = folio_component::SourceRef::DETACHED;
    // Rounded corners as an inline box draws them (SPEC §7.2).
    if frame.radius.iter().any(|r| !r.is_zero()) {
        let b = super::inline::InlineBox {
            range: 0..0,
            span: folio_syntax::Span::detached(),
            background: frame.background.clone(),
            border: frame.border.clone(),
            padding: frame.padding.clone(),
            radius: frame.radius,
            clone: false,
        };
        let part = super::inline::LinePart {
            index: 0,
            range: 0..0,
            closed_start: true,
            closed_end: true,
            left: true,
            right: true,
            extent: Some((Abs::zero(), size.width)),
        };
        let mut out = Vec::new();
        super::inline::rounded(
            &b,
            &part,
            (size.width, size.height),
            Point::zero(),
            source,
            &mut out,
        );
        for (pos, item) in out {
            fragment.push(pos, item);
        }
        return;
    }
    if let Some(paint) = &frame.background {
        fragment.push(
            Point::zero(),
            FragmentItem::shape(
                Shape::filled(Path::rect(size.width, size.height), paint.clone()),
                source,
            ),
        );
    }
    let (w, h) = (size.width, size.height);
    let mut line = |stroke: &folio_component::Stroke, from: Point, to: Point| {
        let mut path = Path::new();
        path.move_to(from);
        path.line_to(to);
        fragment.push(
            Point::zero(),
            FragmentItem::shape(Shape::stroked(path, stroke.clone()), source),
        );
    };
    let half = |s: &folio_component::Stroke| s.thickness / 2.0;
    if let Some(s) = &frame.border.top {
        line(s, Point::new(Abs::zero(), half(s)), Point::new(w, half(s)));
    }
    if let Some(s) = &frame.border.bottom {
        line(
            s,
            Point::new(Abs::zero(), h - half(s)),
            Point::new(w, h - half(s)),
        );
    }
    if let Some(s) = &frame.border.left {
        line(s, Point::new(half(s), Abs::zero()), Point::new(half(s), h));
    }
    if let Some(s) = &frame.border.right {
        line(
            s,
            Point::new(w - half(s), Abs::zero()),
            Point::new(w - half(s), h),
        );
    }
}

/// Whether pages of `styled` print how many pages the build has: a
/// header, footer or `blank` page of one of its masters calls
/// `page-count()` in its `content` (D-1330-1).
pub(crate) fn counts_pages(styled: &crate::style::Styled) -> bool {
    let props = &styled.properties;
    let content = super::builtin(props, "content");
    let count =
        |value: &Value| matches!(value, Value::Call(name, _) if name.as_str() == "page-count");
    styled.masters.iter().any(|m| {
        [&m.header, &m.footer, &m.page]
            .into_iter()
            .chain(&m.parts.header)
            .chain(&m.parts.footer)
            .any(|style| {
                style
                    .value(props, content)
                    .is_some_and(|value| match value {
                        Value::Array(items) => items.iter().any(count),
                        single => count(single),
                    })
            })
    })
}

/// The place of the graphic primitive that an item of `content` stands for
/// among those of its declaration (D-2058-1); `None` for any other item.
pub(crate) fn drawing_place(item: &Value) -> Option<usize> {
    match item {
        Value::Call(name, args) if name.as_str() == folio_component::DRAWING_FURNITURE => {
            match args.first() {
                Some(Value::Int(n)) => usize::try_from(*n).ok(),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The element a mark function names: `section`, `heading` or a string
/// such as `"exam.question"`.
fn mark_name(value: &Value) -> Option<EcoString> {
    match value {
        Value::Keyword(name) => Some(name.as_str().into()),
        Value::Str(name) => Some(name.clone()),
        _ => None,
    }
}
