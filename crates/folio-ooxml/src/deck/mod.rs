//! The PPTX writer of SPEC §11.3: a presentation on one slide master or
//! several, each with typed placeholders in named layouts, slides whose text goes into those
//! placeholders, speaker notes, pictures and tables.
//!
//! PowerPoint has no named paragraph or character styles: only text in
//! placeholders follows the master's text styles, and colours and fonts
//! everywhere follow the theme. So the master carries the text styles of
//! its `title` and `body` placeholders ([`Master`]), the layouts place
//! those placeholders ([`Layout`]), and a slide's title and body are
//! written into them with only the formatting that differs from the
//! master's ([`DeckRun`]). Other content is written as shapes with the
//! theme's colours and fonts where it uses them ([`Color::Scheme`],
//! [`FontRef`]).
//!
//! Every part's bytes depend only on the [`Deck`], so the same deck gives
//! the same file (SPEC §2.4).

use crate::archive::ZipOptions;
use crate::media::{Image, Media, write_blip};
pub use crate::omml::Math;
use crate::opc::{Error, Package, PartId, RelId, content_type, rel_type};
use crate::provenance::{Emitted, ProvenanceId, ProvenanceLog};
use crate::report::ExportReport;
use crate::theme::{ColorSlot, FontSlot, Rgb, Theme};
use crate::xml::XmlWriter;
use crate::{Written, ns};
use std::collections::BTreeMap;

pub mod effects;
pub mod flipbook;
pub mod interactive;
pub mod motion;
pub mod plan;
pub mod timeline;
pub mod transition;
pub mod video;

pub use crate::pptx::Frame;

/// A colour: one of the theme's slots, which a theme change in PowerPoint
/// restyles, or a fixed sRGB colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Color {
    /// A slot of the theme.
    Scheme(ColorSlot),
    /// A fixed colour.
    Rgb(Rgb),
}

/// A font: one of the theme's two, which a theme change restyles, or a
/// family by name.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum FontRef {
    /// The theme's heading font.
    Major,
    /// The theme's body font.
    Minor,
    /// A family by name.
    Family(String),
}

/// The text style of a placeholder of the master, or the formatting a run
/// gives itself: `None` where it says nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct TextStyle {
    /// The font.
    pub font: Option<FontRef>,
    /// The size, in hundredths of a point (`3200` for 32pt).
    pub size: Option<u32>,
    /// The colour.
    pub color: Option<Color>,
    /// Bold.
    pub bold: Option<bool>,
    /// Italic.
    pub italic: Option<bool>,
    /// Hidden: the text keeps its space but shows nothing (`a:noFill`), as
    /// a step that has not uncovered it yet (SPEC §10.4).
    pub hidden: bool,
    /// The space added after each character, in hundredths of a point
    /// (`spc`): what makes up the width of a dynamic element's reserved
    /// box (SPEC §10.5).
    pub spacing: Option<i32>,
    /// How far the text is raised, in thousandths of a percent of its size
    /// (`baseline`): `30000` for a superscript, as a unit's power is set.
    pub baseline: Option<i32>,
    /// The colour behind the text (`a:highlight`): an inline element's
    /// background (SPEC §7.2).
    pub highlight: Option<Color>,
    /// All capitals (`cap="all"`): the text as written, shown in
    /// capitals.
    pub caps: Option<bool>,
}

impl TextStyle {
    /// This style where it says something, else `base`.
    pub fn over(&self, base: &Self) -> Self {
        Self {
            font: self.font.clone().or_else(|| base.font.clone()),
            size: self.size.or(base.size),
            color: self.color.or(base.color),
            bold: self.bold.or(base.bold),
            italic: self.italic.or(base.italic),
            hidden: self.hidden || base.hidden,
            spacing: self.spacing.or(base.spacing),
            baseline: self.baseline.or(base.baseline),
            highlight: self.highlight.or(base.highlight),
            caps: self.caps.or(base.caps),
        }
    }
}

/// The slide master: its name, background and the text styles of its
/// placeholders.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Master {
    /// Its name, which PowerPoint shows in the slide master view.
    pub name: String,
    /// The slides' background; `None` for the theme's light background.
    pub background: Option<Color>,
    /// The style of titles.
    pub title: TextStyle,
    /// The alignment of titles; `None` for the start.
    pub title_align: Option<Align>,
    /// What the titles of its copies of the layouts have beyond that, a
    /// layout once at most.
    pub layout_titles: Vec<LayoutTitle>,
    /// The style of the body placeholder's text, and of other text.
    pub body: TextStyle,
    /// The space before each paragraph of its body text, in hundredths of a
    /// point, where it has one ([`Paragraph::own_space`]).
    pub space_before: Option<u32>,
    /// The distance between the lines of its body text, in thousandths of a
    /// percent of PowerPoint's single spacing, where it is another
    /// ([`Paragraph::line_percent`]).
    pub line_percent: Option<u32>,
    /// The distance between the lines of its titles, likewise.
    pub title_line_percent: Option<u32>,
    /// The bullets of its body text's levels, from the first, where they are
    /// not [`BULLET`] ([`MarkerLook::sign`]).
    pub bullets: Vec<Option<String>>,
    /// Which placeholders its copies of the layouts have higher than the
    /// layouts say.
    pub raises: Vec<Raise>,
}

/// What the title placeholder of a master's copy of a layout has beyond the
/// master's title style (`a:lstStyle`, D-1996-1).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LayoutTitle {
    /// The layout, as an index into [`Deck::layouts`]; 0 in a deck without
    /// any.
    pub layout: usize,
    /// What differs from the master's style.
    pub style: TextStyle,
    /// Its alignment, where another than the master's.
    pub align: Option<Align>,
    /// The distance between its lines, where another than the master's
    /// ([`Master::title_line_percent`]).
    pub line_percent: Option<u32>,
}

/// How much higher than a layout says a master's copy of it has the top of a
/// placeholder's box, whose foot stays where it is: what sets the first line
/// of a text at the top of its box where the caller wants it (D-1969-1).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Raise {
    /// The layout, as an index into [`Deck::layouts`]; 0 in a deck without
    /// any.
    pub layout: usize,
    /// What the placeholder holds.
    pub kind: PlaceholderKind,
    /// How much, in EMU; lower where negative.
    pub by: i64,
}

impl Master {
    /// The style a title takes on a slide of the `layout`th layout where it
    /// says nothing itself: the master's, with what the layout's title has
    /// beyond it.
    pub fn title_on(&self, layout: usize) -> TextStyle {
        let base = base_style(&self.title, FontRef::Major);
        match self.layout_title(layout) {
            Some(own) => own.style.over(&base),
            None => base,
        }
    }

    /// What the title of its copy of the `layout`th layout has of its own.
    fn layout_title(&self, layout: usize) -> Option<&LayoutTitle> {
        self.layout_titles.iter().find(|own| own.layout == layout)
    }

    /// The box of the `layout`th layout's placeholder of `kind`, which the
    /// layout puts at `frame`.
    pub fn text_box(&self, kind: &PlaceholderKind, layout: usize, frame: Frame) -> Frame {
        let mut raises = self.raises.iter();
        let raise = raises.find(|r| r.layout == layout && r.kind == *kind);
        let by = raise.map_or(0, |r| r.by);
        Frame {
            y: frame.y - by,
            height: frame.height + by,
            ..frame
        }
    }
}

impl Default for Master {
    /// The master PowerPoint starts a presentation with: titles of 44pt
    /// in the heading font, body text of 28pt in the body font, in the
    /// theme's text colour.
    fn default() -> Self {
        Self {
            name: "Office Theme".to_owned(),
            background: None,
            title: TextStyle {
                font: Some(FontRef::Major),
                size: Some(4400),
                ..TextStyle::default()
            },
            title_align: None,
            layout_titles: Vec::new(),
            body: TextStyle {
                font: Some(FontRef::Minor),
                size: Some(2800),
                ..TextStyle::default()
            },
            space_before: None,
            raises: Vec::new(),
            line_percent: None,
            title_line_percent: None,
            bullets: Vec::new(),
        }
    }
}

/// What a placeholder of a layout is for.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PlaceholderKind {
    /// The slide's title.
    Title,
    /// The slide's body: its text, or a table or picture PowerPoint places
    /// in it.
    Body,
    /// A picture.
    Picture,
    /// A table.
    Table,
    /// Another area of the layout, by its name, which holds text as the
    /// body does.
    Other(String),
}

/// A placeholder of a layout: what it is for, and where.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LayoutPlaceholder {
    /// What it holds.
    pub kind: PlaceholderKind,
    /// Where it is on the slide.
    pub frame: Frame,
    /// Where its text stands in it; `None` as in the master's.
    pub anchor: Option<Anchor>,
    /// How its text is aligned; `None` as in the master's.
    pub align: Option<Align>,
    /// The outline of the picture that fills it, which PowerPoint gives the
    /// picture again when its slide is reset; `None` a rectangle.
    pub shape: Option<crate::content::PictureShape>,
}

/// A slide layout: a name, matched by name when a slide asks for it, and
/// its placeholders.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Layout {
    /// Its name.
    pub name: String,
    /// Its placeholders, in the order of the stylesheet. Of each kind but
    /// [`PlaceholderKind::Other`] the first is the one slides fill.
    pub placeholders: Vec<LayoutPlaceholder>,
}

impl Layout {
    /// The placeholder the writer gives this layout for the area `name`
    /// ([`PlaceholderKind::Other`]), the last of the name, and its frame.
    pub fn area(&self, name: &str) -> Option<(AreaPlaceholder, Frame)> {
        self.placeholders
            .iter()
            .filter_map(|p| match &p.kind {
                PlaceholderKind::Other(other) => Some((other, p.frame)),
                _ => None,
            })
            .zip(OTHER_IDX..)
            .filter(|((other, _), _)| *other == name)
            .last()
            .map(|((_, frame), idx)| {
                let kind = "body".to_owned();
                (AreaPlaceholder { kind, idx }, frame)
            })
    }

    /// The frame of the first placeholder of a kind.
    pub fn frame(&self, kind: &PlaceholderKind) -> Option<Frame> {
        self.placeholders
            .iter()
            .find(|p| &p.kind == kind)
            .map(|p| p.frame)
    }
}

/// A run of text in one format.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DeckRun {
    /// The text. A line feed is a line break; a tab stays a tab.
    pub text: String,
    /// The formatting it gives itself, beyond its placeholder's or text
    /// box's.
    pub style: TextStyle,
    /// Where the text comes from (SPEC §6.4).
    pub provenance: ProvenanceId,
}

/// How a paragraph is marked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Bullet {
    /// No marker: a paragraph of prose.
    None,
    /// The master's bullet for the paragraph's level: an item of a list.
    Inherit,
    /// Arabic numbers with a full stop, starting at a number: an item of
    /// a numbered list.
    Number(u32),
}

/// What the marker of a paragraph has beyond the look of its first run,
/// which PowerPoint gives it (SPEC §4.5, D-2050-1). A marker has no weight
/// or slant of its own there.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct MarkerLook {
    /// Its colour (`a:buClr`).
    pub color: Option<Color>,
    /// Its size, in percent of the text's (`a:buSzPct`), from 25 to 400.
    pub size: Option<u32>,
    /// Its font (`a:buFont`).
    pub font: Option<FontRef>,
    /// The character of a list item's bullet (`a:buChar`), where it is not
    /// its level's on the master ([`Master::bullets`]), or in a text box
    /// not [`BULLET`].
    pub sign: Option<String>,
}

/// The bullet of a list whose items say no other.
pub const BULLET: &str = "\u{2022}";

impl MarkerLook {
    /// Writes its colour, unless a `hidden` one stands in its place, and
    /// its size and font, `usual` where it has none of its own.
    fn write(&self, w: &mut XmlWriter, hidden: bool, usual: Option<&str>) {
        if let Some(color) = self.color
            && !hidden
        {
            w.start("a:buClr", &[]);
            write_color(w, color);
            w.end("a:buClr");
        }
        if let Some(size) = self.size {
            let size = (size.clamp(25, 400) * 1000).to_string();
            w.empty("a:buSzPct", &[("val", &size)]);
        }
        let font = match &self.font {
            Some(FontRef::Major) => Some("+mj-lt"),
            Some(FontRef::Minor) => Some("+mn-lt"),
            Some(FontRef::Family(family)) => Some(family.as_str()),
            None => usual,
        };
        if let Some(font) = font {
            w.empty("a:buFont", &[("typeface", font)]);
        }
    }
}

/// A paragraph's alignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Align {
    /// To the start (left).
    Start,
    /// Centred.
    Center,
    /// To the end (right).
    End,
    /// Justified.
    Justify,
}

impl Align {
    /// The value of a paragraph's `algn` attribute.
    fn attr(self) -> &'static str {
        match self {
            Align::Start => "l",
            Align::Center => "ctr",
            Align::End => "r",
            Align::Justify => "just",
        }
    }
}

/// A paragraph.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Paragraph {
    /// Its runs.
    pub runs: Vec<DeckRun>,
    /// Its outline level, from 0: the depth of a list item.
    pub level: u8,
    /// Its marker.
    pub bullet: Bullet,
    /// The look of its marker, where it has one of its own.
    pub marker: MarkerLook,
    /// Its alignment, where it sets one.
    pub align: Option<Align>,
    /// Whether its marker is hidden, its space kept, as its runs are when
    /// a step has not uncovered it (SPEC §10.4).
    pub hidden: bool,
    /// Its formulas, as Office Math in `a14:m` (SPEC §8.3), each before
    /// the run at its index, in order.
    pub math: Vec<InlineMath>,
    /// Its tab stops, from the start of its shape's text, in EMU, in
    /// order.
    pub tabs: Vec<(i64, Align)>,
    /// The space before it, in hundredths of a point (`a:spcBef`), where
    /// it sets one over its placeholder's: the room a shape placed between
    /// it and the paragraph before takes (SPEC §11.3).
    pub space_before: Option<u32>,
    /// The space its block keeps above it, in hundredths of a point, where
    /// Folio's layout has it below other text: written as `a:spcBef` where
    /// [`Self::space_before`] sets none. Its placeholder's master may hold
    /// it instead ([`Master::space_before`]).
    pub own_space: Option<u32>,
    /// How far in from the sides of its shape's text it stands, in EMU, at
    /// its start and its end, over its level's indent: the padding of a box
    /// drawn behind it (SPEC §11.3).
    pub inset: (i64, i64),
    /// The distance between its lines' baselines, exactly, in hundredths
    /// of a point (`a:lnSpc`), where it sets one: as Folio's layout sets
    /// them, where shapes stand on its lines (SPEC §7.2).
    pub line_spacing: Option<u32>,
    /// The distance between its lines, in thousandths of a percent of
    /// PowerPoint's single spacing (`a:lnSpc` with `a:spcPct`), which
    /// follows the size of its text: written where [`Self::line_spacing`]
    /// sets none. Its placeholder's master may hold it instead
    /// ([`Master::line_percent`], [`Master::title_line_percent`]).
    pub line_percent: Option<u32>,
    /// Where its lines start and how far its first line hangs back from
    /// there, in EMU, as `marL` and a negative `indent`, where its marker
    /// hangs in a gutter (SPEC §4.5) rather than at its level's indent.
    /// Less than nothing sets the text of the first line further in, a
    /// positive `indent`: its marker then stands where the lines after
    /// start, as PowerPoint sets a bullet no further in than they do.
    pub hang: Option<(i64, i64)>,
    /// The [`Self::hang`] its level has in the body placeholder's own
    /// style ([`level_hang`]): in a placeholder, a hang that is the same is
    /// left to the master, whose change then reaches it.
    pub level_hang: Option<(i64, i64)>,
}

/// Where the text of a list's `level`, from 0, starts in body text of
/// `size` hundredths of a point, and the gutter before it that holds the
/// marker, in EMU: as Folio's base stylesheet sets lists (SPEC §5.1), each
/// a gutter as wide as the list is indented, an em and a half.
pub fn level_hang(level: u8, size: u32) -> (i64, i64) {
    let gutter = i64::from(size) * crate::content::EMU_PER_PT * 3 / 200;
    (gutter * 2 * (i64::from(level) + 1), gutter)
}

impl Paragraph {
    /// A paragraph of prose of runs.
    pub fn new(runs: Vec<DeckRun>) -> Self {
        Self {
            runs,
            level: 0,
            bullet: Bullet::None,
            marker: MarkerLook::default(),
            align: None,
            hidden: false,
            math: Vec::new(),
            tabs: Vec::new(),
            space_before: None,
            own_space: None,
            inset: (0, 0),
            line_spacing: None,
            line_percent: None,
            hang: None,
            level_hang: None,
        }
    }
}

/// A formula in a paragraph, as Office Math inside `a14:m` (SPEC §8.3),
/// which PowerPoint 2010 and later edit. Its shape is written twice in
/// `mc:AlternateContent`: with the formula for PowerPoint, and with its
/// fallback text for applications that do not read `a14:m`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct InlineMath {
    /// The run of the paragraph it stands before; the paragraph's run
    /// count for after them all.
    pub at: usize,
    /// The formula.
    pub math: Math,
    /// The formatting of its runs: their size and colour, `None` for the
    /// placeholder's, which a formula in a table's cell does not take. Their
    /// font is Cambria Math.
    pub style: TextStyle,
    /// The text that stands for it where `a14:m` is not read: its
    /// reading, in italics.
    pub fallback: String,
}

impl TextBody {
    /// Whether a paragraph holds a formula, so that its shape is written
    /// with a fallback.
    pub fn has_math(&self) -> bool {
        self.paragraphs.iter().any(|p| !p.math.is_empty())
    }
}

/// The text of a placeholder, text box, cell or speaker notes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct TextBody {
    /// Its paragraphs.
    pub paragraphs: Vec<Paragraph>,
    /// How much smaller PowerPoint sets it to fit its shape (`normAutofit`
    /// with a scale, SPEC §11.3): `None` sets it at its size.
    pub shrink: Option<Shrink>,
    /// The columns PowerPoint sets it in (`numCol`, SPEC §13.2): `None`
    /// for one.
    pub columns: Option<TextColumns>,
    /// Whether its shape grows and shrinks with it as it is edited
    /// (`spAutoFit`, D-1902-1), where nothing shrinks it to its shape.
    pub grows: bool,
    /// Where it stands in a shape or cell taller than it (`align-content`,
    /// SPEC §7.2): `None` where its placeholder or table style sets it, at
    /// the top.
    pub anchor: Option<Anchor>,
}

/// Where text stands in a shape or cell taller than it (`anchor`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Anchor {
    /// At the top, whatever its placeholder's layout says.
    Top,
    /// In the middle.
    Middle,
    /// At the foot.
    Bottom,
}

impl Anchor {
    /// The value of an `anchor` attribute.
    pub(crate) fn read(value: &str) -> Option<Self> {
        Some(match value {
            "t" => Anchor::Top,
            "ctr" => Anchor::Middle,
            "b" => Anchor::Bottom,
            _ => return None,
        })
    }

    /// Its attribute on `a:bodyPr` and `a:tcPr`.
    fn attr(anchor: Option<Anchor>) -> Option<(&'static str, &'static str)> {
        Some(match anchor? {
            Anchor::Top => ("anchor", "t"),
            Anchor::Middle => ("anchor", "ctr"),
            Anchor::Bottom => ("anchor", "b"),
        })
    }
}

/// The columns of a text body: equal columns with a gap between each
/// two, which PowerPoint fills in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TextColumns {
    /// How many: 2 to 16, PowerPoint's greatest.
    pub count: u32,
    /// The gap between two columns, in EMU (`spcCol`).
    pub space: i64,
}

impl TextColumns {
    /// Its attributes on `a:bodyPr`.
    fn attrs(columns: Option<TextColumns>) -> Vec<(&'static str, String)> {
        match columns {
            Some(c) => vec![
                ("numCol", c.count.clamp(2, 16).to_string()),
                ("spcCol", c.space.clamp(0, 50_800_000).to_string()),
            ],
            None => Vec::new(),
        }
    }
}

/// Text set smaller to fit its shape, as PowerPoint's "shrink text on
/// overflow" records it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Shrink {
    /// The size of the text, in thousandths of a percent of its own
    /// (`92500` for 92.5%): `fontScale`.
    pub font_scale: u32,
    /// How much less space between lines, in thousandths of a percent
    /// (`10000` for 10%): `lnSpcReduction`.
    pub line_reduction: u32,
}

/// Writes how a text and its shape fit each other: `a:spAutoFit` where the
/// shape grows with the text, else `a:normAutofit`, where PowerPoint shrinks
/// the text on overflow, at the scale given or, without one, as it measures.
fn write_autofit(w: &mut XmlWriter, body: &TextBody) {
    match body.shrink {
        Some(shrink) => {
            // DrawingML's percentages: font scale 1% to 100%, reduction
            // 0% to 20%.
            let scale = shrink.font_scale.clamp(1_000, 100_000).to_string();
            let reduction = shrink.line_reduction.min(20_000).to_string();
            let mut attrs = vec![("fontScale", scale.as_str())];
            if shrink.line_reduction > 0 {
                attrs.push(("lnSpcReduction", reduction.as_str()));
            }
            w.empty("a:normAutofit", &attrs);
        }
        None if body.grows => w.empty("a:spAutoFit", &[]),
        None => w.empty("a:normAutofit", &[]),
    }
}

impl TextBody {
    /// Whether it has no paragraph.
    pub fn is_empty(&self) -> bool {
        self.paragraphs.is_empty()
    }
}

/// A picture: an image, its size and its description.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DeckPicture {
    /// The image.
    pub image: Image,
    /// Its natural width, in EMU, which sets its shape.
    pub width: i64,
    /// Its natural height, in EMU.
    pub height: i64,
    /// The alternative text.
    pub alt: String,
    /// Where it comes from (SPEC §6.4).
    pub provenance: ProvenanceId,
    /// How it is cropped and its corners rounded, if it is (#1633).
    pub clip: Option<crate::content::PictureClip>,
    /// Whether PowerPoint shows its live camera (Cameo) in the picture's
    /// place, and the picture until it is on (SPEC §13.10). Only a slide's
    /// first is one, and it fills no placeholder.
    pub camera: bool,
}

/// A cell of a table.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TableCell {
    /// A cell that starts here, spanning columns and rows.
    Cell {
        /// Its text.
        body: TextBody,
        /// The columns it spans, at least 1.
        colspan: u32,
        /// The rows it spans, at least 1.
        rowspan: u32,
        /// How far below its top its text starts, in EMU (`marT`), where
        /// not as far as PowerPoint's own inset.
        top: Option<i64>,
        /// How far above its bottom its text ends at the lowest, in EMU
        /// (`marB`), likewise.
        bottom: Option<i64>,
        /// How far in from its left edge its text starts, in EMU (`marL`),
        /// likewise.
        left: Option<i64>,
        /// How far in from its right edge its text ends, in EMU (`marR`),
        /// likewise.
        right: Option<i64>,
        /// Its fill, where not the table style's.
        fill: Option<Color>,
    },
    /// A place covered by a cell that starts to its left or above.
    Covered {
        /// Covered by a cell to its left, in the same row.
        horizontal: bool,
        /// Covered by a cell above.
        vertical: bool,
    },
}

/// A table, in one of PowerPoint's table styles.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Table {
    /// The width of each column, in EMU.
    pub columns: Vec<i64>,
    /// The rows: their heights, in EMU, and as many cells as columns.
    pub rows: Vec<(i64, Vec<TableCell>)>,
    /// Whether its first row is a header row, which the table style marks.
    pub header: bool,
    /// Whether it has thin lines above, below and under its header row, by
    /// PowerPoint's table style [`LINES_STYLE`] without its bands (SPEC §11.5,
    /// D-2228-4), and not PowerPoint's default style.
    pub ruled: bool,
}

impl Table {
    /// Whether a cell holds a formula, so that the table is written with
    /// a fallback.
    pub fn has_math(&self) -> bool {
        self.rows
            .iter()
            .flat_map(|(_, cells)| cells)
            .any(|cell| match cell {
                TableCell::Cell { body, .. } => body.has_math(),
                _ => false,
            })
    }
}

/// A shape of a slide outside its placeholders.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Shape {
    /// A display formula (SPEC §8.3): a text box of Office Math in
    /// `a14:m`, and for applications that do not read it, another shape
    /// in its place, a picture of the formula as Folio sets it.
    Math {
        /// Where.
        frame: Frame,
        /// Its paragraphs, holding the formula.
        body: TextBody,
        /// What stands in its place where `a14:m` is not read.
        fallback: Box<Shape>,
    },
    /// A text box.
    Text {
        /// Where.
        frame: Frame,
        /// Its text, formatted directly ([`TextStyle`] of each run).
        body: TextBody,
    },
    /// A picture, at a frame it fills.
    Picture {
        /// Where.
        frame: Frame,
        /// The picture.
        picture: DeckPicture,
    },
    /// A table.
    Table {
        /// Where.
        frame: Frame,
        /// The table.
        table: Table,
    },
    /// A drawing as editable shapes (SPEC §9.4): a group of its
    /// primitives and labels, at a frame, which [`crate::shapes::coverage`]
    /// accepts.
    Drawing {
        /// Where.
        frame: Frame,
        /// The drawing.
        drawing: Box<crate::shapes::Drawing>,
    },
    /// A shape of a drawing on its own, in no group, so that PowerPoint
    /// plays effects on its line (SPEC §10.5): its geometry in the slide's
    /// coordinates.
    Lone {
        /// Its box.
        frame: Frame,
        /// The shape. Heads and tails on its line are left out.
        shape: Box<crate::shapes::Shape>,
    },
    /// One shape with its fill, outline and text, as tall as its text where
    /// that `grows`: an element's box as PowerPoint draws one itself
    /// (SPEC §11.5).
    Callout {
        /// Where, its panel's frame.
        frame: Frame,
        /// What it is, which names it in PowerPoint's selection pane.
        name: String,
        /// The shape.
        panel: Box<Panel>,
        /// The bars along its edges, borders on some of its sides: shapes
        /// of their own, in a group with it (SPEC §11.5, D-2228-3).
        bars: Vec<Bar>,
    },
    /// Shapes grouped as one, as an element shown with a template of a
    /// header and a body exports (SPEC §5.3): its panels back to front,
    /// then the lines of their borders.
    Group {
        /// Where, the frame of everything in it.
        frame: Frame,
        /// What it is, which names it in PowerPoint's selection pane.
        name: String,
        /// Its boxes of text.
        panels: Vec<Panel>,
        /// The lines of borders that are not a panel's whole outline.
        lines: Vec<Line>,
        /// The element's backdrop (SPEC §5.3), behind its panels, at the
        /// group's frame; [`crate::shapes::coverage`] accepts it.
        backdrop: Option<Box<crate::shapes::Drawing>>,
        /// The ruled lines of the answer space in it (SPEC §6.3), at the
        /// group's frame, and how many of its panels, from the first, they
        /// stand in front of; [`crate::shapes::coverage`] accepts them.
        ruled: Option<(usize, Box<crate::shapes::Drawing>)>,
    },
}

/// The text of a named area of a slide's layout (SPEC §11.3, D-1640-1),
/// in the layout's placeholder of the area.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AreaText {
    /// The area's name.
    pub name: String,
    /// The placeholder it fills; `None` where the layout has none, and the
    /// text is in a text box.
    pub placeholder: Option<AreaPlaceholder>,
    /// Where: the placeholder's frame, or its own.
    pub frame: Frame,
    /// Whether the frame is its own rather than the placeholder's.
    pub moved: bool,
    /// Its text, formatted as it differs from the master's body.
    pub body: TextBody,
}

/// A placeholder of a layout that the text of an area fills.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AreaPlaceholder {
    /// Its type, `obj` for one without.
    pub kind: String,
    /// Its index.
    pub idx: u32,
}

/// A rectangle of a group with its fill, outline and text.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Panel {
    /// Where, on the slide.
    pub frame: Frame,
    /// Its fill; none is transparent.
    pub fill: Option<Color>,
    /// Its outline, on all four sides.
    pub outline: Option<Outline>,
    /// The radii of its corners in EMU (`border-radius`, SPEC §7.2):
    /// top-left, top-right, bottom-right, bottom-left; all zero for a
    /// rectangle.
    pub radii: [i64; 4],
    /// The space between its edges and its text, in EMU: left, top,
    /// right, bottom.
    pub insets: [i64; 4],
    /// Its text, formatted directly unless `master_text`.
    pub body: TextBody,
    /// Whether its text is in the body styles of the slide's master, its
    /// runs carrying only what differs, as a grid's cell's is (SPEC
    /// §11.3): a text box takes nothing from the master's body style, so
    /// its own list styles repeat it.
    pub master_text: bool,
}

/// A bar along an edge of a box: a filled rectangle without a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Bar {
    /// Where, on the slide.
    pub frame: Frame,
    /// Its colour.
    pub fill: Color,
}

/// A grid written as shapes, for the export report (SPEC §11.3, #1639).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct GridShapes {
    /// Its provenance.
    pub at: ProvenanceId,
    /// The element in a cell that a PowerPoint table cannot hold; `None`
    /// where its stylesheet asks for shapes.
    pub holds: Option<String>,
    /// Whether its cells are shapes of their own, not one group, because a
    /// step changes what it holds.
    pub ungrouped: bool,
}

/// A line's colour, width and dashes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Outline {
    /// Its colour.
    pub color: Color,
    /// Its width, in EMU.
    pub width: i64,
    /// Its dashes, or `None` for a solid line.
    pub dash: Option<LineDash>,
}

/// One of PowerPoint's dash patterns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LineDash {
    /// Dashes (`dash`).
    Dash,
    /// Dots (`sysDot`).
    Dot,
}

/// A line of a group, from one point of the slide to another: straight,
/// or along a path where its border follows rounded corners.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Line {
    /// Where it starts, in EMU.
    pub from: (i64, i64),
    /// Where it ends.
    pub to: (i64, i64),
    /// How it is drawn.
    pub outline: Outline,
    /// The path it follows in EMU on the slide, from `from` to `to`, where
    /// it is not straight: a border's side round the rounded corners
    /// beside it (`border-radius`, SPEC §7.2), written as an open custom
    /// geometry. Empty for a straight line.
    pub path: Vec<crate::shapes::Segment>,
}

/// A slide.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DeckSlide {
    /// Its layout, as an index into [`Deck::layouts`].
    pub layout: usize,
    /// The text of its title placeholder, if any.
    pub title: Option<TextBody>,
    /// The text of its body placeholder, if any. A slide whose layout has
    /// no body placeholder shows it in a text box where the body would be.
    pub body: Option<TextBody>,
    /// Where its body is on this slide, where not where its layout puts it:
    /// below a picture above the text (D-907-1). The text stays in the
    /// placeholder, which restyles from the master.
    pub body_frame: Option<Frame>,
    /// Where its title is on this slide, where not where its layout puts
    /// it: above a body that starts higher than its layout's (SPEC §11.3).
    pub title_frame: Option<Frame>,
    /// The text of its layout's other areas (SPEC §11.3, D-1640-1), above
    /// its body.
    pub areas: Vec<AreaText>,
    /// Its pictures that go in picture placeholders, in order, each with
    /// the area it is fitted in: its placeholder's, or less where something
    /// stands with it there. Those its layout has no placeholder for are
    /// placed as shapes that fill the frame.
    pub pictures: Vec<(DeckPicture, Frame)>,
    /// Its other shapes, back to front, above the placeholders.
    pub shapes: Vec<Shape>,
    /// Those of [`Self::shapes`] that fill a placeholder of its layout, by
    /// their place there: a picture or a table, and which placeholder of
    /// its kind, counted from 0 (SPEC §11.5). [`Self::pictures`] fills the
    /// first picture placeholders, so a slide has one or the other.
    pub fills: Vec<(usize, u32)>,
    /// Shapes behind its placeholders, back to front: the backdrops of
    /// elements whose text is in a placeholder (SPEC §5.3, §11.3).
    pub behind: Vec<Shape>,
    /// Its speaker notes.
    pub notes: Option<TextBody>,
    /// Its click build sequence: the entrances and exits of its steps
    /// that PowerPoint plays on it (SPEC §10.4).
    pub animation: effects::Animation,
    /// Its own background, over the master's (SPEC §11.3): `None` for the
    /// master's.
    pub background: Option<Color>,
    /// Its slide master: 0 for [`Deck::master`], `k` for the `k`th of
    /// [`Deck::others`]. A deck on a template has the template's alone.
    pub master: usize,
    /// What PowerPoint plays as it moves onto the slide (SPEC §10.2,
    /// §11.3): `None` for no transition.
    pub transition: Option<transition::Transition>,
    /// The motion paths of its continuous animations (SPEC §10.3), which
    /// play in its build sequence beside its clicks' effects.
    pub motions: Vec<motion::Motion>,
    /// The flipbooks of its continuous animations' sampled frames (SPEC
    /// §10.3), which play in its build sequence after its motions.
    pub flipbooks: Vec<flipbook::Flipbook>,
    /// The timelines of its dynamic elements (SPEC §10.5), which play in its build
    /// sequence after its flipbooks.
    pub timelines: Vec<timeline::Timeline>,
    /// What clicks on its dynamic elements play (SPEC §10.5), each apart from
    /// its build sequence.
    pub interactive: Vec<interactive::Interactive>,
    /// The online videos that pictures of it play (SPEC §13.10).
    pub videos: Vec<video::Video>,
    /// How long it stays before PowerPoint moves on to the next slide by
    /// itself, in milliseconds (`advTm`), or `None` for a click: a split
    /// slide of a flipbook's frame (SPEC §10.3).
    pub advance: Option<u32>,
    /// Its own footer, where the footer reads the slide (D-1638-1,
    /// D-1638-2): its fields or deck section, which differ from slide to
    /// slide; `None` writes the deck's [`Deck::footer`].
    pub footer: Option<Vec<FooterPiece>>,
    /// Its page furniture as Folio sets it on the slide (SPEC §7.8, #1638):
    /// text boxes of their own, in front of everything else and never
    /// animated, present from the slide's first click.
    pub furniture: Vec<FurnitureBox>,
    /// The drawings of its page furniture (D-2058-1), in front of its text
    /// and never animated.
    pub furniture_drawings: Vec<BackdropShape>,
    /// Its own backdrop (SPEC §7.1, #1638), where it is not the backdrop its
    /// master or layout draws, as a slide in a deck section draws its
    /// progress: drawn behind everything, with the master's and layout's
    /// shapes hidden (`showMasterSp="0"`). `None` shows theirs.
    pub backdrop: Option<Vec<BackdropShape>>,
    /// Whether it is a black screen ([`Self::black`]).
    pub black: bool,
}

/// A text box of a slide's furniture (#1638): a header's or footer's line,
/// or one of its items, where Folio sets it, with no insets, so that its
/// text stands where it does in PDF.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FurnitureBox {
    /// Its name in PowerPoint's selection pane, such as `Folio: header`.
    pub name: String,
    /// Where.
    pub frame: Frame,
    /// Its text, formatted directly.
    pub body: TextBody,
    /// Whether it shows the slide's number alone: written as PowerPoint's
    /// slide-number field, which it keeps up to date, its runs' first
    /// style taken for it.
    pub number: bool,
    /// The box it draws, a piece's (D-2061-2), which gives its place and
    /// its insets; `None` for text alone.
    pub boxed: Option<Box<Panel>>,
}

impl DeckSlide {
    /// Whether it has a live camera ([`DeckPicture::camera`]).
    pub fn has_camera(&self) -> bool {
        let placed = self.shapes.iter().filter_map(|shape| match shape {
            Shape::Picture { picture, .. } => Some(picture),
            _ => None,
        });
        let pictures = self.pictures.iter().map(|(picture, _)| picture);
        pictures.chain(placed).any(|picture| picture.camera)
    }

    /// An empty slide of a layout.
    pub fn new(layout: usize) -> Self {
        Self {
            layout,
            title: None,
            body: None,
            body_frame: None,
            title_frame: None,
            areas: Vec::new(),
            pictures: Vec::new(),
            shapes: Vec::new(),
            fills: Vec::new(),
            behind: Vec::new(),
            notes: None,
            animation: effects::Animation::default(),
            background: None,
            master: 0,
            transition: None,
            motions: Vec::new(),
            flipbooks: Vec::new(),
            timelines: Vec::new(),
            interactive: Vec::new(),
            videos: Vec::new(),
            advance: None,
            footer: None,
            furniture: Vec::new(),
            furniture_drawings: Vec::new(),
            backdrop: None,
            black: false,
        }
    }

    /// A slide that shows nothing but black, whatever its layout and the
    /// slide master `master` draw (SPEC §11.3).
    pub fn black(layout: usize, master: usize) -> Self {
        Self {
            master,
            background: Some(Color::Rgb(Rgb(0, 0, 0))),
            footer: Some(Vec::new()),
            backdrop: Some(Vec::new()),
            black: true,
            ..Self::new(layout)
        }
    }

    /// Calls `f` on the provenance of everything the slide writes: its
    /// runs, formulas, pictures and shapes, its notes included.
    pub fn provenances_mut(&mut self, f: &mut dyn FnMut(&mut ProvenanceId)) {
        fn body(text: &mut TextBody, f: &mut dyn FnMut(&mut ProvenanceId)) {
            for paragraph in &mut text.paragraphs {
                for run in &mut paragraph.runs {
                    f(&mut run.provenance);
                }
                for math in &mut paragraph.math {
                    f(&mut math.math.provenance);
                }
            }
        }
        fn shape(item: &mut Shape, f: &mut dyn FnMut(&mut ProvenanceId)) {
            match item {
                Shape::Text { body: text, .. } => body(text, f),
                Shape::Picture { picture, .. } => f(&mut picture.provenance),
                Shape::Table { table, .. } => {
                    for (_, cells) in &mut table.rows {
                        for cell in cells {
                            if let TableCell::Cell { body: text, .. } = cell {
                                body(text, f);
                            }
                        }
                    }
                }
                Shape::Group {
                    panels,
                    backdrop,
                    ruled,
                    ..
                } => {
                    for panel in panels {
                        body(&mut panel.body, f);
                    }
                    let ruled = ruled.iter_mut().map(|(_, drawing)| drawing);
                    for drawing in backdrop.iter_mut().chain(ruled) {
                        drawing.provenances_mut(f);
                    }
                }
                Shape::Callout { panel, .. } => body(&mut panel.body, f),
                Shape::Drawing { drawing, .. } => drawing.provenances_mut(f),
                Shape::Lone { shape, .. } => shape.provenances_mut(f),
                Shape::Math {
                    body: text,
                    fallback,
                    ..
                } => {
                    body(text, f);
                    shape(fallback, f);
                }
            }
        }
        for text in [&mut self.title, &mut self.body, &mut self.notes]
            .into_iter()
            .flatten()
        {
            body(text, f);
        }
        for area in &mut self.areas {
            body(&mut area.body, f);
        }
        for (picture, _) in &mut self.pictures {
            f(&mut picture.provenance);
        }
        for item in self.shapes.iter_mut().chain(&mut self.behind) {
            shape(item, f);
        }
        for furniture in &mut self.furniture {
            body(&mut furniture.body, f);
        }
        for shape in (self.backdrop.iter_mut().flatten()).chain(&mut self.furniture_drawings) {
            shape.drawing.provenances_mut(f);
        }
    }
}

/// A presentation.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Deck {
    /// The theme.
    pub theme: Theme,
    /// The language of the text, as a BCP 47 tag (`en-GB`).
    pub language: String,
    /// The slide size in EMU, (width, height).
    pub size: (i64, i64),
    /// The slide master.
    pub master: Master,
    /// The layouts, in the order the master lists them. A deck without a
    /// layout gets one, "Title and Content", with [`Deck::frames`].
    pub layouts: Vec<Layout>,
    /// Where the title and the body of a deck without a layout are on each
    /// master's slides, in the order of the masters; PowerPoint's own
    /// frames where it holds none for a master.
    pub frames: Vec<[Frame; 2]>,
    /// The slides.
    pub slides: Vec<DeckSlide>,
    /// The title and subject of the core properties (`docProps/core.xml`),
    /// from the document's own metadata; none writes no such part. No
    /// date is written (SPEC §2.4).
    pub metadata: Metadata,
    /// The footer the master gives every slide, in order (SPEC §11.3):
    /// its text in the footer placeholder and its slide number in the
    /// slide-number placeholder of each slide, the master and layouts
    /// having both; empty writes none.
    pub footer: Vec<FooterPiece>,
    /// A template whose master, layouts, theme and images the deck is
    /// written on (SPEC §11.3, `pptx-template`), in place of a master of
    /// its own: [`Deck::layouts`] then stand for the template's, in its
    /// order, and the slides' placeholders take the template layouts'
    /// types and indices. `None` writes the deck's own master.
    pub template: Option<std::sync::Arc<crate::template::Template>>,
    /// The families the text uses, with the faces embedded for them
    /// (SPEC §2.5; [`crate::fonts`]).
    pub fonts: Vec<crate::fonts::OfficeFont>,
    /// The drawings written as pictures where shapes were asked for, for
    /// the export report.
    pub pictures: Vec<crate::shapes::Fallback>,
    /// The inline boxes drawn as shapes where Folio's layout sets them
    /// (SPEC §7.2, §11.3), by element, for the export report.
    pub placed: Vec<(String, ProvenanceId)>,
    /// The pictures placed over a slide's text where Folio's layout sets
    /// them, such as icons (SPEC §7.2, D-1642-3), by element, for the
    /// export report.
    pub over_text: Vec<(String, ProvenanceId)>,
    /// What PowerPoint cannot express, left out: the property, its
    /// element and where, for the export report.
    pub unsupported: Vec<(String, String, ProvenanceId)>,
    /// What the slides format directly, or hold as fixed text, for the
    /// export report.
    pub direct: Vec<crate::docx::Direct>,
    /// The grids written as shapes, for the export report.
    pub grids: Vec<GridShapes>,
    /// The sections of the slides, in order (SPEC §11.3): PowerPoint's
    /// sections, which its slide sorter and outline show. Each holds the
    /// slides from its first up to the next section's first. Slides before
    /// the first section go in an unnamed section of their own. A section
    /// that holds no slides is not written (#1430), and a deck whose
    /// sections hold none, or that has none, writes no section list.
    pub sections: Vec<Section>,
    /// The deck's other slide masters (SPEC §11.3, #1321), after
    /// [`Deck::master`], each written with a copy of [`Deck::layouts`] and
    /// a theme of its own, as PowerPoint writes a presentation of several
    /// masters. A slide names its master by [`DeckSlide::master`]. A
    /// template's deck writes none.
    pub others: Vec<Master>,
    /// The graphics each master draws on its slides (SPEC §7.1, §11.3), in
    /// the order of the masters; none where it holds none for a master. A
    /// template's deck writes none.
    pub backdrops: Vec<MasterBackdrops>,
    /// Whether the deck is written to be edited (SPEC §11.5): the first
    /// level of its own master's body text is plain, a paragraph's, and
    /// lists start at the second; and its layouts hold a picture in a
    /// content placeholder, which PowerPoint fits it in, not in a picture's,
    /// which it fills, cutting the picture's sides off when a slide is
    /// reset; and the files of its pictures say they are larger than a slide
    /// ([`Media::larger_than`]), as PowerPoint then makes none larger than
    /// its file says. A template's deck follows the template.
    pub editable: bool,
}

/// The graphics a slide master draws on every slide, behind its
/// placeholders.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct MasterBackdrops {
    /// Those on the master itself.
    pub master: Vec<BackdropShape>,
    /// Those on each of its layouts, in the order of [`Deck::layouts`],
    /// where the layouts differ.
    pub layouts: Vec<Vec<BackdropShape>>,
}

/// A drawing on a master or layout, written as a named group of shapes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BackdropShape {
    /// The shapes, in a box of the drawing's size.
    pub drawing: crate::shapes::Drawing,
    /// Where the box is on the slide.
    pub frame: Frame,
}

/// A section of a deck's slides (PowerPoint's `p14:section`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Section {
    /// Its name.
    pub name: String,
    /// The index in [`Deck::slides`] of its first slide: the section holds
    /// the slides from there up to the next section's first. It holds
    /// none where the next section starts at the same slide.
    pub first: usize,
}

/// A piece of the master's footer.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum FooterPiece {
    /// Text.
    Text(String),
    /// Text the document gives, such as its title: never divided at a
    /// separator inside it, nor kept with the slide number (#1067).
    Field(String),
    /// How many slides the deck has (`page-count()`, D-1330-1), as text:
    /// PowerPoint has no field for it, so it does not follow slides added
    /// in PowerPoint, which the export report says.
    Count(String),
    /// The slide's number, as PowerPoint's field, which it keeps up to
    /// date. Its slide-number placeholder holds one: a footer's later
    /// numbers are left out.
    SlideNumber,
}

/// The document's metadata, as Office's core properties hold it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Metadata {
    /// The title (`dc:title`).
    pub title: Option<String>,
    /// The subject (`dc:subject`).
    pub subject: Option<String>,
}

impl Metadata {
    /// Adds the core properties to a document's or a deck's package, where
    /// there are any.
    pub(crate) fn write(&self, pkg: &mut Package) -> Result<(), Error> {
        if self.title.is_some() || self.subject.is_some() {
            let core = pkg.add_part(
                "/docProps/core.xml",
                content_type::CORE_PROPERTIES,
                self.core_xml(),
            )?;
            pkg.relate_package(rel_type::CORE_PROPERTIES, core);
        }
        Ok(())
    }

    /// The core properties: the title and subject, and no date.
    fn core_xml(&self) -> Vec<u8> {
        let mut w = XmlWriter::new();
        w.start(
            "cp:coreProperties",
            &[
                (
                    "xmlns:cp",
                    "http://schemas.openxmlformats.org/package/2006/metadata/core-properties",
                ),
                ("xmlns:dc", "http://purl.org/dc/elements/1.1/"),
            ],
        );
        if let Some(title) = &self.title {
            w.text_element("dc:title", &[], title);
        }
        if let Some(subject) = &self.subject {
            w.text_element("dc:subject", &[], subject);
        }
        w.end("cp:coreProperties");
        w.finish()
    }
}

impl Default for Deck {
    /// An empty 16:9 deck (13.333 by 7.5 inches) on PowerPoint's master.
    fn default() -> Self {
        Self {
            theme: Theme::default(),
            language: "en-GB".to_owned(),
            size: (12_192_000, 6_858_000),
            master: Master::default(),
            layouts: Vec::new(),
            frames: Vec::new(),
            slides: Vec::new(),
            metadata: Metadata::default(),
            footer: Vec::new(),
            template: None,
            fonts: Vec::new(),
            pictures: Vec::new(),
            placed: Vec::new(),
            over_text: Vec::new(),
            unsupported: Vec::new(),
            direct: Vec::new(),
            grids: Vec::new(),
            sections: Vec::new(),
            others: Vec::new(),
            backdrops: Vec::new(),
            editable: false,
        }
    }
}

/// The id of PowerPoint's default table style, "Medium Style 2 - Accent
/// 1", which it gives a table it inserts.
pub const TABLE_STYLE: &str = "{5C22544A-7EE6-4342-B048-85BDC9FD1C3A}";

/// The id of PowerPoint's own table style *Light Style 1*: a line above and
/// one below the table and one below its header row, whose letters are bold,
/// and grey bands where a table asks for them. PowerPoint's pictures of slides
/// ignore a style that only the file defines.
pub const LINES_STYLE: &str = "{9D7B26C5-4107-4FEC-AEDC-1716B250A1EF}";

/// The spTree's own group shape, which every slide, layout and master
/// starts with.
const GROUP: &str = concat!(
    r#"<p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr>"#,
    r#"<p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/>"#,
    r#"<a:chOff x="0" y="0"/><a:chExt cx="0" cy="0"/></a:xfrm></p:grpSpPr>"#,
);

/// The id of the slide master: PresentationML numbers masters and layouts
/// from 2^31, slides from 256.
const MASTER_ID: u32 = 2_147_483_648;

/// The placeholder index of the body; others count from [`OTHER_IDX`].
const BODY_IDX: u32 = 1;
const OTHER_IDX: u32 = 10;
/// The index of the footer placeholder: below the layouts' named areas
/// ([`OTHER_IDX`] up) and pictures, so that it is no other placeholder's.
const FOOTER_IDX: u32 = 9;
/// The index of the slide-number placeholder, below the footer's.
const SLIDE_NUMBER_IDX: u32 = 8;

/// The footer's pieces as its two placeholders show them (SPEC §11.3,
/// #1067): the slide-number placeholder the first number with the literal
/// text beside it, up to the nearest separator or field on each side
/// (`Slide 3 of 20`), and the footer placeholder the rest, less the
/// literal separators and spaces at the edges where the number stood, the
/// text on its two sides joined by the separator that stood before it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct FooterSplit {
    /// The footer placeholder's text; empty for none.
    text: String,
    /// The text before and after the slide number in its placeholder, or
    /// `None` where the footer shows no number.
    number: Option<(String, String)>,
}

/// The characters that set a footer's slide number off from its other
/// text anywhere: a middle dot, bullets, a bar and dashes.
fn footer_separator(c: char) -> bool {
    matches!(
        c,
        '\u{b7}' | '\u{2022}' | '\u{2219}' | '\u{2027}' | '|' | '\u{2013}' | '\u{2014}'
    )
}

/// Whether a character at the edge of a footer's literal text, where the
/// number stood, is left out: a space or a separator, a hyphen and a
/// slash included.
fn footer_edge(c: char) -> bool {
    c.is_whitespace() || footer_separator(c) || matches!(c, '-' | '/')
}

/// The separators of a footer's literal text, with their byte offsets: a
/// [`footer_separator`] anywhere, and a hyphen or a slash with a space or
/// the text's edge on both sides (`Waves - 3`, not `3-4` or `3/20`).
fn footer_separators(text: &str) -> Vec<(usize, char)> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let spaced = |i: usize| {
        i.checked_sub(1).is_none_or(|j| chars[j].1.is_whitespace())
            && chars.get(i + 1).is_none_or(|(_, c)| c.is_whitespace())
    };
    chars
        .iter()
        .enumerate()
        .filter(|&(i, &(_, c))| footer_separator(c) || (matches!(c, '-' | '/') && spaced(i)))
        .map(|(_, &at)| at)
        .collect()
}

impl FooterSplit {
    fn new(footer: &[FooterPiece]) -> Self {
        let Some(at) = footer
            .iter()
            .position(|p| matches!(p, FooterPiece::SlideNumber))
        else {
            return Self {
                text: pieces_text(footer),
                number: None,
            };
        };
        // The text on each side of the number, piece by piece, with
        // whether a piece is a field's; later numbers are left out.
        let segments = |pieces: &[FooterPiece]| -> Vec<(String, bool)> {
            pieces
                .iter()
                .filter_map(|p| match p {
                    FooterPiece::Text(text) | FooterPiece::Count(text) => {
                        Some((text.clone(), false))
                    }
                    FooterPiece::Field(text) => Some((text.clone(), true)),
                    FooterPiece::SlideNumber => None,
                })
                .collect()
        };
        let mut before = segments(&footer[..at]);
        let mut after = segments(&footer[at + 1..]);
        after.reverse();
        let mut separator = None;
        // The literal text before the number back to the last separator
        // or field, and after it up to the first.
        let mut label_before = String::new();
        while let Some((text, false)) = before.last_mut() {
            match footer_separators(text).last() {
                Some(&(i, c)) => {
                    separator = Some(c);
                    label_before.insert_str(0, &text[i..]);
                    text.truncate(i);
                    break;
                }
                None => {
                    label_before.insert_str(0, text);
                    before.pop();
                }
            }
        }
        let mut label_after = String::new();
        while let Some((text, false)) = after.last_mut() {
            match footer_separators(text).first() {
                Some(&(i, c)) => {
                    separator = separator.or(Some(c));
                    label_after.push_str(&text[..i]);
                    text.replace_range(..i, "");
                    break;
                }
                None => {
                    label_after.push_str(text);
                    after.pop();
                }
            }
        }
        // The literal spaces and separators where the number stood; a
        // field's text is never trimmed.
        while let Some((text, false)) = before.last_mut() {
            let kept = text.trim_end_matches(footer_edge).len();
            text.truncate(kept);
            match text.is_empty() {
                true => drop(before.pop()),
                false => break,
            }
        }
        while let Some((text, false)) = after.last_mut() {
            let cut = text.len() - text.trim_start_matches(footer_edge).len();
            text.replace_range(..cut, "");
            match text.is_empty() {
                true => drop(after.pop()),
                false => break,
            }
        }
        let rest_before: String = before.into_iter().map(|(t, _)| t).collect();
        let rest_after: String = after.into_iter().rev().map(|(t, _)| t).collect();
        let text = match (rest_before.is_empty(), rest_after.is_empty()) {
            (false, false) => {
                let separator = separator.map_or_else(String::new, |c| format!(" {c}"));
                format!("{rest_before}{separator} {rest_after}")
            }
            _ => rest_before + &rest_after,
        };
        Self {
            text,
            number: Some((
                label_before.trim_start_matches(footer_edge).to_owned(),
                label_after.trim_end_matches(footer_edge).to_owned(),
            )),
        }
    }

    /// Whether the slide number has words beside it.
    fn labelled(&self) -> bool {
        self.number
            .as_ref()
            .is_some_and(|(before, after)| !before.is_empty() || !after.is_empty())
    }
}

/// The text of a footer's pieces, its slide numbers left out.
fn pieces_text(pieces: &[FooterPiece]) -> String {
    pieces
        .iter()
        .filter_map(|p| match p {
            FooterPiece::Text(text) | FooterPiece::Field(text) | FooterPiece::Count(text) => {
                Some(text.as_str())
            }
            FooterPiece::SlideNumber => None,
        })
        .collect()
}

/// Where one of the footer's placeholders is written (SPEC §11.3).
#[derive(Debug, Clone, Copy)]
enum FooterOn {
    /// The master, which places and styles it, its text in this colour
    /// ([`footer_color`]).
    Master(Color),
    /// A layout, which holds what the master's holds (#1099).
    Layout,
    /// A slide, of this number.
    Slide(usize),
}

/// The footer's two placeholders (SPEC §11.3).
#[derive(Debug, Clone, Copy)]
enum FooterPlace {
    /// The footer's text (`ftr`).
    Text,
    /// The slide's number (`sldNum`).
    Number,
}
/// The id of the slide-number field: fixed, so that the file is the same
/// on every run (SPEC §2.4).
const SLIDE_NUMBER_FIELD: &str = "{B6F15528-21DE-4FAA-801E-634DDDAF4B2B}";

/// The URI of the presentation extension that holds its section list.
const SECTION_LIST_EXT: &str = "{521415D9-36F7-43E2-AB2F-B90AF26B5E84}";

/// The namespace of PowerPoint 2010's extensions, such as sections.
const P14: &str = "http://schemas.microsoft.com/office/powerpoint/2010/main";

/// The id of section `index` of a deck, named `name` and starting at slide
/// `first`: a GUID of a hash of the three, written as PowerPoint writes
/// its own (`{XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX}`), never random.
fn section_id(index: usize, name: &str, first: usize) -> String {
    // FNV-1a over the section's place and name, twice with different
    // offsets for 128 bits.
    let hash = |offset: u64| {
        let mut h = offset;
        let bytes = (index as u64)
            .to_le_bytes()
            .into_iter()
            .chain((first as u64).to_le_bytes())
            .chain(name.bytes());
        for byte in bytes {
            h ^= u64::from(byte);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        h
    };
    let (a, b) = (hash(0xcbf2_9ce4_8422_2325), hash(0x6c62_272e_07bb_0142));
    format!(
        "{{{:08X}-{:04X}-{:04X}-{:04X}-{:012X}}}",
        a >> 32,
        (a >> 16) & 0xffff,
        a & 0xffff,
        b >> 48,
        b & 0xffff_ffff_ffff
    )
}

/// The notes page: 7.5 by 10 inches, as PowerPoint makes it.
const NOTES_SIZE: (i64, i64) = (6_858_000, 9_144_000);

fn start_part(w: &mut XmlWriter, name: &str, extra: &[(&str, &str)]) {
    let mut attrs = vec![
        ("xmlns:a", ns::DRAWINGML),
        ("xmlns:r", rel_type::NAMESPACE),
        ("xmlns:p", ns::PRESENTATIONML),
    ];
    attrs.extend_from_slice(extra);
    w.start(name, &attrs);
}

/// A side of the slide, clamped to the 1in to 56in PresentationML allows.
fn slide_side(emu: i64) -> String {
    emu.clamp(914_400, 51_206_400).to_string()
}

fn write_xfrm(w: &mut XmlWriter, name: &str, frame: Frame) {
    w.start(name, &[]);
    w.empty(
        "a:off",
        &[("x", &frame.x.to_string()), ("y", &frame.y.to_string())],
    );
    w.empty(
        "a:ext",
        &[
            ("cx", &frame.width.max(0).to_string()),
            ("cy", &frame.height.max(0).to_string()),
        ],
    );
    w.end(name);
}

/// The place, geometry, fill and outline of a panel's shape.
fn write_panel_props(w: &mut XmlWriter, panel: &Panel) {
    write_xfrm(w, "a:xfrm", panel.frame);
    // Its text where Folio's layout sets it, inset by its margins alone: a
    // preset `roundRect` would inset it by its corners too.
    crate::shapes::write_text_box_geometry(
        w,
        panel.frame.width,
        panel.frame.height,
        panel.radii,
        0,
    );
    write_panel_paint(w, panel);
}

/// A panel's fill and outline.
fn write_panel_paint(w: &mut XmlWriter, panel: &Panel) {
    match panel.fill {
        Some(color) => write_fill(w, color),
        None => w.empty("a:noFill", &[]),
    }
    match panel.outline {
        Some(outline) => write_outline(w, outline),
        None => {
            w.start("a:ln", &[]);
            w.empty("a:noFill", &[]);
            w.end("a:ln");
        }
    }
}

/// Starts a group of shapes, whose child coordinates are the slide's.
fn start_group(w: &mut XmlWriter, id: u32, name: &str, frame: Frame) {
    w.start("p:grpSp", &[]);
    w.start("p:nvGrpSpPr", &[]);
    w.empty("p:cNvPr", &[("id", &id.to_string()), ("name", name)]);
    w.empty("p:cNvGrpSpPr", &[]);
    w.empty("p:nvPr", &[]);
    w.end("p:nvGrpSpPr");
    w.start("p:grpSpPr", &[]);
    w.start("a:xfrm", &[]);
    let (x, y) = (frame.x.to_string(), frame.y.to_string());
    let (width, height) = (frame.width.to_string(), frame.height.to_string());
    w.empty("a:off", &[("x", &x), ("y", &y)]);
    w.empty("a:ext", &[("cx", &width), ("cy", &height)]);
    w.empty("a:chOff", &[("x", &x), ("y", &y)]);
    w.empty("a:chExt", &[("cx", &width), ("cy", &height)]);
    w.end("a:xfrm");
    w.end("p:grpSpPr");
}

/// Writes a bar of the box `name`.
fn write_bar(w: &mut XmlWriter, id: u32, name: &str, bar: Bar) {
    w.start("p:sp", &[]);
    w.start("p:nvSpPr", &[]);
    let name = format!("{name} bar");
    w.empty("p:cNvPr", &[("id", &id.to_string()), ("name", &name)]);
    w.empty("p:cNvSpPr", &[]);
    w.empty("p:nvPr", &[]);
    w.end("p:nvSpPr");
    w.start("p:spPr", &[]);
    write_xfrm(w, "a:xfrm", bar.frame);
    write_rect(w);
    write_fill(w, bar.fill);
    w.start("a:ln", &[]);
    w.empty("a:noFill", &[]);
    w.end("a:ln");
    w.end("p:spPr");
    w.end("p:sp");
}

fn write_rect(w: &mut XmlWriter) {
    w.start("a:prstGeom", &[("prst", "rect")]);
    w.empty("a:avLst", &[]);
    w.end("a:prstGeom");
}

fn write_color(w: &mut XmlWriter, color: Color) {
    match color {
        Color::Scheme(slot) => w.empty("a:schemeClr", &[("val", slot.reference())]),
        Color::Rgb(rgb) => w.empty("a:srgbClr", &[("val", &rgb.hex())]),
    }
}

/// A shape's outline (`a:ln`): a solid line of a colour and width.
fn write_outline(w: &mut XmlWriter, outline: Outline) {
    w.start("a:ln", &[("w", &outline.width.max(0).to_string())]);
    write_fill(w, outline.color);
    if let Some(dash) = outline.dash {
        let val = match dash {
            LineDash::Dash => "dash",
            LineDash::Dot => "sysDot",
        };
        w.empty("a:prstDash", &[("val", val)]);
    }
    w.end("a:ln");
}

fn write_fill(w: &mut XmlWriter, color: Color) {
    w.start("a:solidFill", &[]);
    write_color(w, color);
    w.end("a:solidFill");
}

/// The typefaces of a font, as `a:latin`, `a:ea` and `a:cs`.
fn write_fonts(w: &mut XmlWriter, font: &FontRef) {
    let (latin, ea, cs) = match font {
        FontRef::Major => ("+mj-lt", "+mj-ea", "+mj-cs"),
        FontRef::Minor => ("+mn-lt", "+mn-ea", "+mn-cs"),
        FontRef::Family(family) => {
            w.empty("a:latin", &[("typeface", family)]);
            w.empty("a:ea", &[("typeface", family)]);
            w.empty("a:cs", &[("typeface", family)]);
            return;
        }
    };
    w.empty("a:latin", &[("typeface", latin)]);
    w.empty("a:ea", &[("typeface", ea)]);
    w.empty("a:cs", &[("typeface", cs)]);
}

/// The attributes and children of a run's properties (`a:rPr`,
/// `a:defRPr`, `a:endParaRPr`).
fn write_run_props(w: &mut XmlWriter, name: &str, lang: Option<&str>, style: &TextStyle) {
    let size = style.size.map(|s| s.clamp(100, 400_000).to_string());
    let mut attrs: Vec<(&str, &str)> = Vec::new();
    if let Some(lang) = lang {
        attrs.push(("lang", lang));
    }
    if let Some(size) = &size {
        attrs.push(("sz", size));
    }
    if let Some(bold) = style.bold {
        attrs.push(("b", if bold { "1" } else { "0" }));
    }
    if let Some(italic) = style.italic {
        attrs.push(("i", if italic { "1" } else { "0" }));
    }
    // DrawingML's character spacing runs from -400,000 to 400,000.
    let spacing = style
        .spacing
        .map(|s| s.clamp(-400_000, 400_000).to_string());
    if let Some(spacing) = &spacing {
        attrs.push(("spc", spacing));
    }
    let baseline = style.baseline.map(|b| b.to_string());
    if let Some(baseline) = &baseline {
        attrs.push(("baseline", baseline));
    }
    if let Some(caps) = style.caps {
        attrs.push(("cap", if caps { "all" } else { "none" }));
    }
    if style.color.is_none() && style.font.is_none() && !style.hidden && style.highlight.is_none() {
        w.empty(name, &attrs);
        return;
    }
    w.start(name, &attrs);
    if style.hidden {
        w.empty("a:noFill", &[]);
    } else if let Some(color) = style.color {
        write_fill(w, color);
    }
    // Hidden text shows no highlight either.
    if let Some(color) = style.highlight.filter(|_| !style.hidden) {
        w.start("a:highlight", &[]);
        write_color(w, color);
        w.end("a:highlight");
    }
    if let Some(font) = &style.font {
        write_fonts(w, font);
    }
    w.end(name);
}

/// Where emitted runs are logged: the part and the paragraph count of it.
struct Log<'a> {
    log: &'a mut ProvenanceLog,
    part: String,
    paragraph: u32,
}

impl Log<'_> {
    fn run(&mut self, run: &DeckRun) {
        self.log.record(
            &self.part,
            self.paragraph,
            Emitted::Run(run.text.clone()),
            run.provenance,
        );
    }

    fn shape(&mut self, name: &str, provenance: ProvenanceId) {
        self.log.record(
            &self.part,
            self.paragraph,
            Emitted::Shape {
                name: name.to_owned(),
            },
            provenance,
        );
    }

    fn picture(&mut self, picture: &DeckPicture) {
        self.log.record(
            &self.part,
            self.paragraph,
            Emitted::Picture {
                alt: picture.alt.clone(),
            },
            picture.provenance,
        );
        // A picture counts as a paragraph of its own, so it is never joined
        // to the text of another shape.
        self.paragraph += 1;
    }
}

/// What a [`Shape::Group`] holds, for its writer.
struct GroupShapes<'a> {
    panels: &'a [Panel],
    lines: &'a [Line],
    backdrop: Option<&'a crate::shapes::Drawing>,
    ruled: Option<(usize, &'a crate::shapes::Drawing)>,
}

/// How many ids a shape takes beside its own: a group's panels and lines
/// and the shapes of its backdrop and its ruled lines, a drawing's shapes.
fn shape_ids(shape: &Shape) -> usize {
    match shape {
        Shape::Group {
            panels,
            lines,
            backdrop,
            ruled,
            ..
        } => {
            let ruled = ruled.iter().map(|(_, drawing)| drawing);
            let drawings = backdrop.iter().chain(ruled);
            let drawn = drawings.map(|d| crate::shapes::id_count(d) + 1);
            panels.len() + lines.len() + drawn.sum::<usize>()
        }
        Shape::Drawing { drawing, .. } => crate::shapes::id_count(drawing),
        // In a group with its bars, whose id is the shape's.
        Shape::Callout { bars, .. } if !bars.is_empty() => bars.len() + 1,
        _ => 0,
    }
}

/// What a slide's group of shapes asks of its slide: the ids its shapes
/// take, the provenance log, and its labels written as text bodies.
struct DeckHost<'a, 'l> {
    language: &'a str,
    ids: std::slice::Iter<'a, u32>,
    log: &'a mut Log<'l>,
}

impl crate::shapes::Host for DeckHost<'_, '_> {
    fn next_id(&mut self) -> u32 {
        // The caller numbers every shape of the drawing in advance
        // ([`crate::shapes::id_count`]).
        self.ids.next().copied().unwrap_or(u32::MAX)
    }

    fn shape(&mut self, name: &str, provenance: ProvenanceId) {
        self.log.shape(name, provenance);
    }

    fn label(
        &mut self,
        w: &mut XmlWriter,
        label: &crate::shapes::Label,
        fallback: bool,
        align: crate::shapes::TextAlign,
    ) {
        use crate::shapes::{Flavour, TextAlign};
        let mut body = label_body(label);
        // Its line exactly as tall as puts its baseline where Folio has it,
        // where PowerPoint's own spacing sets a formula lower. Text in the
        // middle of its shape, which is not centred itself, is the shape's
        // own, and stands where PowerPoint centres it.
        let own = align == TextAlign::Center && label.align != align;
        if !own && let Some(room) = label.room(Flavour::Slide) {
            for paragraph in &mut body.paragraphs {
                paragraph.line_spacing = u32::try_from(room.line).ok();
            }
        }
        let align = match align {
            TextAlign::Start => None,
            TextAlign::Center => Some(Align::Center),
            TextAlign::End => Some(Align::End),
        };
        // Hundredths of a point, 127 EMU each.
        let line = u32::try_from(label.line / 127).ok();
        let line = line.filter(|line| label.wraps && *line > 0);
        for paragraph in &mut body.paragraphs {
            paragraph.align = align.or(paragraph.align);
            paragraph.line_spacing = line.or(paragraph.line_spacing);
        }
        write_paragraphs(w, &body, self.language, self.log, true, fallback);
    }
}

/// A label's text as a text body: one paragraph of its runs and formulas,
/// each in its look.
fn label_body(label: &crate::shapes::Label) -> TextBody {
    use crate::shapes::Piece;
    let style = |look: &crate::shapes::Look, font: bool| TextStyle {
        font: font.then(|| FontRef::Family(look.font.clone())),
        size: Some(look.size),
        color: Some(Color::Rgb(look.color)),
        bold: font.then_some(look.bold),
        italic: font.then_some(look.italic),
        caps: (font && look.caps).then_some(true),
        baseline: (look.baseline != 0).then_some(look.baseline),
        spacing: (font && look.spacing != 0).then_some(look.spacing),
        hidden: look.hidden,
        ..TextStyle::default()
    };
    let mut paragraph = Paragraph::new(Vec::new());
    for piece in &label.pieces {
        match piece {
            Piece::Run {
                text,
                look,
                provenance,
            } => paragraph.runs.push(DeckRun {
                text: text.clone(),
                style: style(look, true),
                provenance: *provenance,
            }),
            Piece::Math {
                math,
                look,
                fallback,
            } => paragraph.math.push(InlineMath {
                at: paragraph.runs.len(),
                math: math.clone(),
                style: style(look, false),
                fallback: fallback.clone(),
            }),
        }
    }
    TextBody {
        paragraphs: vec![paragraph],
        ..TextBody::default()
    }
}

/// Writes the paragraphs of a text body (`a:p`), at least one.
/// `own` says that no master text style marks the paragraphs (a text box,
/// a table cell, notes): their bullets and numbers are written in full.
fn write_paragraphs(
    w: &mut XmlWriter,
    body: &TextBody,
    language: &str,
    log: &mut Log<'_>,
    own: bool,
    fallback: bool,
) {
    let empty = [Paragraph::new(Vec::new())];
    let paragraphs: &[Paragraph] = if body.paragraphs.is_empty() {
        &empty
    } else {
        &body.paragraphs
    };
    for paragraph in paragraphs {
        w.start("a:p", &[]);
        write_paragraph_props(w, paragraph, own);
        // PowerPoint sets a formula alone in its paragraph as a display,
        // larger and without the space above the paragraph; text beside it,
        // which shows nothing, keeps it inline as layout sets it.
        let inline = paragraph.math.iter().any(|m| !m.math.display);
        if inline && !fallback && paragraph.runs.iter().all(|r| r.text.is_empty()) {
            let run = DeckRun {
                text: "\u{200B}".into(),
                style: paragraph.math[0].style.clone(),
                provenance: paragraph.math[0].math.provenance,
            };
            write_run(w, &run, language);
        }
        let mut maths = paragraph.math.iter().peekable();
        for (i, run) in paragraph.runs.iter().enumerate() {
            while let Some(math) = maths.next_if(|m| m.at <= i) {
                write_math(w, math, language, log, fallback);
            }
            write_run(w, run, language);
            log.run(run);
        }
        for math in maths {
            write_math(w, math, language, log, fallback);
        }
        // The paragraph's end takes its last run's formatting, but not a
        // raise: text typed after a unit's power is not raised.
        let end = paragraph
            .runs
            .last()
            .map(|r| TextStyle {
                baseline: None,
                ..r.style.clone()
            })
            .unwrap_or_default();
        write_run_props(w, "a:endParaRPr", Some(language), &end);
        w.end("a:p");
        log.paragraph += 1;
    }
}

/// The namespace of Office 2010's drawing extensions (`a14:`), which
/// holds `a14:m`.
const A14: &str = "http://schemas.microsoft.com/office/drawing/2010/main";

/// The markup-compatibility namespace (`mc:`).
const COMPATIBILITY: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";

/// The font PowerPoint sets equations in.
const MATH_FONT: &str = "Cambria Math";

/// Writes a formula of a paragraph: as Office Math in `a14:m`, or, in a
/// shape's fallback, as its fallback text.
fn write_math(
    w: &mut XmlWriter,
    math: &InlineMath,
    language: &str,
    log: &mut Log<'_>,
    fallback: bool,
) {
    if fallback {
        let run = DeckRun {
            text: math.fallback.clone(),
            style: TextStyle {
                italic: Some(true),
                bold: match math.math.bold {
                    true => Some(true),
                    false => math.style.bold,
                },
                ..math.style.clone()
            },
            provenance: math.math.provenance,
        };
        write_run(w, &run, language);
        log.run(&run);
        return;
    }
    w.start("a14:m", &[("xmlns:a14", A14)]);
    let text = crate::omml::write(w, &math.math, &|w, look| {
        let style = TextStyle {
            size: math.style.size.map(|size| look.size.of(size)),
            italic: Some(look.italic),
            // Bold text around it makes no symbol bold: its own weight does.
            bold: match look.bold {
                true => Some(true),
                false => math.style.bold.filter(|bold| !bold),
            },
            font: Some(FontRef::Family(MATH_FONT.into())),
            ..math.style.clone()
        };
        write_run_props(w, "a:rPr", Some(language), &style);
    });
    w.end("a14:m");
    if let Some(text) = text {
        log.run(&DeckRun {
            text,
            style: TextStyle::default(),
            provenance: math.math.provenance,
        });
    }
}

/// Writes a shape that holds formulas twice, in `mc:AlternateContent`
/// (SPEC §8.3): for applications that read `a14:m` (PowerPoint 2010 and
/// later) with them, and for the others with what stands in their place.
/// `shape` writes the shape, given whether it writes the fallback.
fn write_alternate(w: &mut XmlWriter, shape: &mut dyn FnMut(&mut XmlWriter, bool)) {
    w.start("mc:AlternateContent", &[("xmlns:mc", COMPATIBILITY)]);
    w.start("mc:Choice", &[("xmlns:a14", A14), ("Requires", "a14")]);
    shape(w, false);
    w.end("mc:Choice");
    w.start("mc:Fallback", &[]);
    shape(w, true);
    w.end("mc:Fallback");
    w.end("mc:AlternateContent");
}

/// Writes a paragraph's tab stops (`a:tabLst`).
fn write_tabs(w: &mut XmlWriter, paragraph: &Paragraph) {
    if paragraph.tabs.is_empty() {
        return;
    }
    w.start("a:tabLst", &[]);
    for (at, align) in &paragraph.tabs {
        let align = match align {
            Align::Start | Align::Justify => "l",
            Align::Center => "ctr",
            Align::End => "r",
        };
        w.empty(
            "a:tab",
            &[("pos", &at.max(&0).to_string()), ("algn", align)],
        );
    }
    w.end("a:tabLst");
}

fn write_paragraph_props(w: &mut XmlWriter, paragraph: &Paragraph, own: bool) {
    let level = paragraph.level.min(8).to_string();
    let mut attrs: Vec<(&str, &str)> = Vec::new();
    if paragraph.level > 0 {
        attrs.push(("lvl", &level));
    }
    if let Some(align) = paragraph.align {
        attrs.push(("algn", align.attr()));
    }
    // Outside a placeholder, a marked paragraph hangs its marker at its
    // level's indent, as the master's body style does.
    let (from, to) = (paragraph.inset.0.max(0), paragraph.inset.1.max(0));
    let margin = (i64::from(paragraph.level.min(8)) * 457_200 + 342_900 + from).to_string();
    // In a placeholder, what stands in a box is as far in from its level's
    // indent on the master ([`write_levels`]).
    let level_start = paragraph.level_hang.map_or_else(
        || level_hang(paragraph.level.min(8), 1800).0,
        |(start, _)| start,
    );
    let inside = (level_start + from).to_string();
    let right = to.to_string();
    // A hanging marker hangs its gutter back from where the text starts,
    // and one in the line stands where the lines after it do, in a
    // placeholder too. Only a paragraph PowerPoint marks takes its level's: one whose marker
    // is text is written as prose, which the master's hang does not reach.
    let of_master = !own && paragraph.bullet != Bullet::None;
    let near =
        |(a, b): (i64, i64), (c, d): (i64, i64)| (a - c).abs() <= 100 && (b - d).abs() <= 100;
    let hang = paragraph
        .hang
        .map(|(start, gutter)| (start.max(0) + from, gutter))
        .filter(|hang| !of_master || !paragraph.level_hang.is_some_and(|level| near(*hang, level)))
        .map(|(start, gutter)| (start.to_string(), (-gutter).to_string()));
    if let Some((start, indent)) = &hang {
        attrs.push(("marL", start));
        attrs.push(("indent", indent));
    } else if own && paragraph.bullet != Bullet::None {
        attrs.push(("marL", &margin));
        attrs.push(("indent", "-342900"));
    } else if from > 0 && paragraph.hang.is_none() && paragraph.bullet != Bullet::None {
        attrs.push(("marL", &inside));
    }
    if to > 0 {
        attrs.push(("marR", &right));
    }
    let above = paragraph.space_before.or(paragraph.own_space);
    // The line spacing and the space before it come first in its
    // properties.
    let space = |w: &mut XmlWriter| {
        if let Some(spacing) = paragraph.line_spacing {
            w.start("a:lnSpc", &[]);
            w.empty("a:spcPts", &[("val", &spacing.min(158_400).to_string())]);
            w.end("a:lnSpc");
        } else if let Some(percent) = paragraph.line_percent {
            write_line_percent(w, percent);
        }
        if let Some(space) = above {
            w.start("a:spcBef", &[]);
            w.empty("a:spcPts", &[("val", &space.min(158_400).to_string())]);
            w.end("a:spcBef");
        }
    };
    // A hidden marker keeps its place in a colour no one sees.
    let hide = |w: &mut XmlWriter| {
        space(w);
        if paragraph.hidden {
            w.start("a:buClr", &[]);
            w.start("a:srgbClr", &[("val", "000000")]);
            w.empty("a:alpha", &[("val", "0")]);
            w.end("a:srgbClr");
            w.end("a:buClr");
        }
    };
    match paragraph.bullet {
        Bullet::Inherit if own => {
            w.start("a:pPr", &attrs);
            hide(w);
            paragraph.marker.write(w, paragraph.hidden, Some("Arial"));
            let sign = paragraph.marker.sign.as_deref().unwrap_or(BULLET);
            w.empty("a:buChar", &[("char", sign)]);
            write_tabs(w, paragraph);
            w.end("a:pPr");
        }
        Bullet::Inherit if paragraph.hidden || paragraph.marker != MarkerLook::default() => {
            w.start("a:pPr", &attrs);
            hide(w);
            paragraph.marker.write(w, paragraph.hidden, None);
            if let Some(sign) = &paragraph.marker.sign {
                w.empty("a:buChar", &[("char", sign)]);
            }
            write_tabs(w, paragraph);
            w.end("a:pPr");
        }
        Bullet::Inherit
            if !paragraph.tabs.is_empty()
                || above.is_some()
                || paragraph.line_spacing.is_some()
                || paragraph.line_percent.is_some() =>
        {
            w.start("a:pPr", &attrs);
            space(w);
            write_tabs(w, paragraph);
            w.end("a:pPr");
        }
        Bullet::Inherit => {
            if !attrs.is_empty() {
                w.empty("a:pPr", &attrs);
            }
        }
        Bullet::None => {
            // Prose at the margin; a later paragraph of an item under its
            // text, at its level's margin, unmarked.
            let level = if own { &margin } else { &inside };
            let start = from.to_string();
            if hang.is_none() {
                if paragraph.level == 0 {
                    attrs.push(("marL", &start));
                } else if own || from > 0 {
                    attrs.push(("marL", level));
                }
                attrs.push(("indent", "0"));
            }
            w.start("a:pPr", &attrs);
            space(w);
            w.empty("a:buNone", &[]);
            write_tabs(w, paragraph);
            w.end("a:pPr");
        }
        Bullet::Number(start) => {
            let start = start.max(1).to_string();
            w.start("a:pPr", &attrs);
            hide(w);
            paragraph.marker.write(w, paragraph.hidden, None);
            let mut num = vec![("type", "arabicPeriod")];
            if start != "1" {
                num.push(("startAt", &start));
            }
            w.empty("a:buAutoNum", &num);
            write_tabs(w, paragraph);
            w.end("a:pPr");
        }
    }
}

fn write_run(w: &mut XmlWriter, run: &DeckRun, language: &str) {
    // Tabs stay in the text; line feeds are breaks.
    let mut first = true;
    for line in run.text.split('\n') {
        if !first {
            w.start("a:br", &[]);
            write_run_props(w, "a:rPr", Some(language), &run.style);
            w.end("a:br");
        }
        first = false;
        if line.is_empty() && run.text.contains('\n') {
            continue;
        }
        w.start("a:r", &[]);
        write_run_props(w, "a:rPr", Some(language), &run.style);
        w.text_element("a:t", &[], line);
        w.end("a:r");
    }
}

/// The distance between a paragraph's lines, in thousandths of a percent of
/// PowerPoint's single spacing, of which PowerPoint takes 0% to 13,200%.
fn write_line_percent(w: &mut XmlWriter, percent: u32) {
    w.start("a:lnSpc", &[]);
    w.empty("a:spcPct", &[("val", &percent.min(13_200_000).to_string())]);
    w.end("a:lnSpc");
}

/// The levels of a list of text styles: DrawingML's nine.
const LEVELS: u8 = 9;

/// The text style a list of levels (`a:lvl1pPr` … `a:lvl9pPr`) gives, for
/// the master's text styles: every level, as PowerPoint writes them, so
/// that a paragraph at any level takes its size and colour from the
/// master rather than PowerPoint's defaults. `lists` is the first level
/// that has bullets, where any has, and `signs` the levels' own ones.
fn write_levels(
    w: &mut XmlWriter,
    style: &TextStyle,
    (lines, space): (Option<u32>, Option<u32>),
    (lists, signs): (Option<u8>, &[Option<String>]),
    align: Option<Align>,
) {
    let align = align.unwrap_or(Align::Start).attr();
    for level in 1..=LEVELS {
        let name = format!("a:lvl{level}pPr");
        let bullets = lists.is_some_and(|first| level >= first);
        let depth = level.saturating_sub(lists.unwrap_or(1));
        let (start, gutter) = level_hang(depth, style.size.unwrap_or(1800));
        let (margin, indent) = (start.to_string(), (-gutter).to_string());
        let mut attrs: Vec<(&str, &str)> = vec![("algn", align)];
        if bullets {
            attrs.push(("marL", &margin));
            attrs.push(("indent", &indent));
        } else {
            attrs.push(("marL", "0"));
            attrs.push(("indent", "0"));
        }
        w.start(&name, &attrs);
        if let Some(percent) = lines {
            write_line_percent(w, percent);
        }
        if let Some(space) = space {
            w.start("a:spcBef", &[]);
            w.empty("a:spcPts", &[("val", &space.min(158_400).to_string())]);
            w.end("a:spcBef");
        }
        if bullets {
            w.empty("a:buFont", &[("typeface", "Arial")]);
            let own = signs.get(usize::from(level - 1));
            let sign = own.and_then(|own| own.as_deref()).unwrap_or(BULLET);
            w.empty("a:buChar", &[("char", sign)]);
        } else {
            w.empty("a:buNone", &[]);
        }
        // Every level in the same size, as Folio sets nested lists, so
        // runs that say no size of their own look as they do in PDF.
        write_run_props(w, "a:defRPr", None, style);
        w.end(&name);
    }
}

/// The colour of a master's footer (SPEC §11.3): its body text's, which
/// the master sets to read on its background, or the theme's dark text
/// colour where it sets none, as [`base_style`] gives it. Without it
/// PowerPoint sets the footer in the theme's dark text colour whatever
/// the background, so a dark master's footer would not read.
fn footer_color(master: &Master) -> Color {
    master.body.color.unwrap_or(Color::Scheme(ColorSlot::Dark1))
}

/// The base text style of the master's placeholders: PowerPoint's own,
/// in the theme's text colour, which [`Master`]'s styles override.
fn base_style(style: &TextStyle, font: FontRef) -> TextStyle {
    TextStyle {
        font: Some(style.font.clone().unwrap_or(font)),
        size: Some(style.size.unwrap_or(1800)),
        color: Some(style.color.unwrap_or(Color::Scheme(ColorSlot::Dark1))),
        bold: style.bold,
        italic: style.italic,
        hidden: style.hidden,
        spacing: style.spacing,
        baseline: style.baseline,
        highlight: style.highlight,
        // Capitals only where asked for: PowerPoint's own are none.
        caps: style.caps.filter(|c| *c),
    }
}

impl Deck {
    /// The layouts the deck writes under its `master`th master: its own, or
    /// "Title and Content" with the master's frames.
    fn written_layouts(&self, master: usize) -> Vec<Layout> {
        if !self.layouts.is_empty() {
            return self.layouts.clone();
        }
        let [title, body] = self.frames.get(master).copied().unwrap_or_else(|| {
            [PlaceholderKind::Title, PlaceholderKind::Body].map(|kind| self.default_frame(&kind))
        });
        vec![Layout {
            name: "Title and Content".to_owned(),
            placeholders: vec![
                LayoutPlaceholder {
                    shape: None,
                    anchor: None,
                    align: None,
                    kind: PlaceholderKind::Title,
                    frame: title,
                },
                LayoutPlaceholder {
                    shape: None,
                    anchor: None,
                    align: None,
                    kind: PlaceholderKind::Body,
                    frame: body,
                },
            ],
        }]
    }

    /// Where a placeholder is when no layout places it: PowerPoint's
    /// frames, as fractions of the slide.
    pub fn default_frame(&self, kind: &PlaceholderKind) -> Frame {
        let (w, h) = self.size;
        let fraction = |x: i64, y: i64, cx: i64, cy: i64| Frame {
            x: w * x / 1000,
            y: h * y / 1000,
            width: w * cx / 1000,
            height: h * cy / 1000,
        };
        match kind {
            PlaceholderKind::Title => fraction(69, 53, 862, 194),
            _ => fraction(69, 267, 862, 635),
        }
    }

    /// The frame of the master's placeholder of a kind: that of the first
    /// layout that has one, else the default.
    fn master_frame(&self, layouts: &[Layout], kind: &PlaceholderKind) -> Frame {
        layouts
            .iter()
            .find_map(|l| l.frame(kind))
            .unwrap_or_else(|| self.default_frame(kind))
    }

    /// Writes the presentation.
    pub fn write(&self, options: &ZipOptions) -> Result<Written, Error> {
        let layouts = self.written_layouts(0);
        let mut pkg = Package::new();
        let presentation = pkg.add_part(
            "/ppt/presentation.xml",
            content_type::PPTX_PRESENTATION,
            Vec::new(),
        )?;
        pkg.relate_package(rel_type::OFFICE_DOCUMENT, presentation);
        self.metadata.write(&mut pkg)?;
        let mut log = ProvenanceLog::new();
        let (master_rels, theme, layout_parts) = match &self.template {
            Some(template) => {
                let (rel, theme, layouts) = write_template(&mut pkg, presentation, template)?;
                (vec![(rel, template.master_id)], theme, vec![layouts])
            }
            None => {
                // Each master, its layouts and its theme, in order: the
                // first master's theme is `theme1.xml`, and the notes
                // master's `theme2.xml`.
                let mut master_rels = Vec::new();
                let mut all_layouts = Vec::new();
                let mut first_theme = None;
                let mut layout_number = 0;
                for (m, master_style) in self.masters().enumerate() {
                    let layouts = self.written_layouts(m);
                    let master = pkg.add_part(
                        &format!("/ppt/slideMasters/slideMaster{}.xml", m + 1),
                        content_type::PPTX_SLIDE_MASTER,
                        Vec::new(),
                    )?;
                    let mut layout_parts = Vec::new();
                    let mut layout_rels = Vec::new();
                    for (l, layout) in layouts.iter().enumerate() {
                        layout_number += 1;
                        let name = format!("/ppt/slideLayouts/slideLayout{layout_number}.xml");
                        let backdrops = self.backdrops.get(m).and_then(|f| f.layouts.get(l));
                        let mut log = Log {
                            log: &mut log,
                            part: name.clone(),
                            paragraph: 0,
                        };
                        let part = pkg.add_part(
                            &name,
                            content_type::PPTX_SLIDE_LAYOUT,
                            self.layout_xml(
                                (master_style, l),
                                layout,
                                backdrops.map_or(&[], Vec::as_slice),
                                &mut log,
                            ),
                        )?;
                        layout_rels.push(pkg.relate(master, rel_type::SLIDE_LAYOUT, part));
                        pkg.relate(part, rel_type::SLIDE_MASTER, master);
                        layout_parts.push(part);
                    }
                    let theme_name = match m {
                        0 => "/ppt/theme/theme1.xml".to_owned(),
                        m => format!("/ppt/theme/theme{}.xml", m + 2),
                    };
                    // PowerPoint calls a master by its theme's name (#2024).
                    let mut own = self.theme.clone();
                    if m > 0 {
                        own.name.clone_from(&master_style.name);
                    }
                    let theme = pkg.add_part(&theme_name, content_type::THEME, own.to_xml())?;
                    first_theme.get_or_insert(theme);
                    let id = self.master_id(m, layouts.len());
                    master_rels
                        .push((pkg.relate(presentation, rel_type::SLIDE_MASTER, master), id));
                    pkg.relate(master, rel_type::THEME, theme);
                    let mut log = Log {
                        log: &mut log,
                        part: format!("/ppt/slideMasters/slideMaster{}.xml", m + 1),
                        paragraph: 0,
                    };
                    pkg.set_data(
                        master,
                        self.master_xml(m, master_style, &layouts, &layout_rels, id, &mut log),
                    );
                    all_layouts.push(layout_parts);
                }
                let theme = first_theme.expect("a deck has a master");
                (master_rels, theme, all_layouts)
            }
        };
        if layout_parts[0].is_empty() {
            return Err(Error::Template("ppt/slideLayouts".into()));
        }
        let layout_count = layout_parts[0].len().min(layouts.len()).max(1);

        let has_notes = self
            .slides
            .iter()
            .any(|s| s.notes.as_ref().is_some_and(|n| !n.is_empty()));
        let notes_master = if has_notes {
            let part = pkg.add_part(
                "/ppt/notesMasters/notesMaster1.xml",
                content_type::PPTX_NOTES_MASTER,
                self.notes_master_xml(),
            )?;
            // A master's theme of its own, as PowerPoint writes it.
            let notes_theme = pkg.add_part(
                "/ppt/theme/theme2.xml",
                content_type::THEME,
                self.theme.to_xml(),
            )?;
            pkg.relate(part, rel_type::THEME, notes_theme);
            Some((part, pkg.relate(presentation, rel_type::NOTES_MASTER, part)))
        } else {
            None
        };

        let mut media = Media::new("/ppt/media");
        if self.editable && self.template.is_none() {
            media = media.larger_than(self.size);
        }
        let mut report = ExportReport::new();
        if self
            .footer
            .iter()
            .any(|p| matches!(p, FooterPiece::Count(_)))
        {
            report.direct(
                "page-count",
                "footer",
                crate::report::DirectReason::FixedText,
                None,
            );
        }
        for direct in &self.direct {
            report.direct(
                &direct.property,
                &direct.element,
                direct.reason,
                Some(direct.at),
            );
        }
        for grid in &self.grids {
            report.grid(grid.holds.as_deref(), grid.ungrouped, grid.at);
        }
        for fallback in &self.pictures {
            report.picture(
                &fallback.element,
                &fallback.uncovered.reason,
                Some(fallback.uncovered.provenance),
            );
        }
        for (element, at) in &self.over_text {
            report.over_text(element, Some(*at));
        }
        for (element, at) in &self.placed {
            report.placed(element, Some(*at));
        }
        for (property, element, at) in &self.unsupported {
            report.unsupported(property, element, Some(*at));
        }
        let mut slide_rels = Vec::new();
        for (i, slide) in self.slides.iter().enumerate() {
            let name = format!("/ppt/slides/slide{}.xml", i + 1);
            let part = pkg.add_part(&name, content_type::PPTX_SLIDE, Vec::new())?;
            let index = slide.layout.min(layout_count - 1);
            let master = self.master_index(slide);
            pkg.relate(part, rel_type::SLIDE_LAYOUT, layout_parts[master][index]);
            let mut cx = SlideCx {
                pkg: &mut pkg,
                part,
                master: self.master_of(slide),
                media: &mut media,
                camera: false,
                log: Log {
                    log: &mut log,
                    part: name.clone(),
                    paragraph: 0,
                },
            };
            let xml = self.slide_xml(slide, i + 1, &layouts[index], index, &mut cx)?;
            pkg.set_data(part, xml);
            slide_rels.push(pkg.relate(presentation, rel_type::SLIDE, part));
            if let (Some((notes_master, _)), Some(notes)) = (&notes_master, &slide.notes)
                && !notes.is_empty()
            {
                let notes_name = format!("/ppt/notesSlides/notesSlide{}.xml", i + 1);
                let mut notes_log = Log {
                    log: &mut log,
                    part: notes_name.clone(),
                    paragraph: 0,
                };
                let xml = self.notes_xml(notes, &mut notes_log);
                let notes_part = pkg.add_part(&notes_name, content_type::PPTX_NOTES_SLIDE, xml)?;
                pkg.relate(notes_part, rel_type::NOTES_MASTER, *notes_master);
                pkg.relate(notes_part, rel_type::SLIDE, part);
                pkg.relate(part, rel_type::NOTES_SLIDE, notes_part);
            }
        }
        pkg.relate(presentation, rel_type::THEME, theme);
        let table_styles = pkg.add_part(
            "/ppt/tableStyles.xml",
            content_type::PPTX_TABLE_STYLES,
            table_styles_xml(self.has_ruled_table()),
        )?;
        pkg.relate(presentation, rel_type::TABLE_STYLES, table_styles);

        let notes_rel = notes_master.map(|(_, rel)| rel);
        let font_rels = crate::fonts::add_pptx(&mut pkg, presentation, &self.fonts)?;
        pkg.set_data(
            presentation,
            self.presentation_xml(&master_rels, notes_rel.as_ref(), &slide_rels, &font_rels),
        );
        crate::fonts::report(&self.fonts, &mut report);

        for font in [
            self.theme.font(FontSlot::Minor),
            self.theme.font(FontSlot::Major),
        ] {
            report.font(font, false);
        }
        Ok(Written {
            bytes: pkg.write(options)?,
            provenance: log,
            report,
        })
    }

    /// Whether a table of the deck has the lines of [`LINES_STYLE`].
    fn has_ruled_table(&self) -> bool {
        let shapes = (self.slides.iter()).flat_map(|s| s.behind.iter().chain(&s.shapes));
        shapes
            .into_iter()
            .any(|shape| matches!(shape, Shape::Table { table, .. } if table.ruled))
    }

    fn presentation_xml(
        &self,
        masters: &[(RelId, u32)],
        notes: Option<&RelId>,
        slides: &[RelId],
        fonts: &[Vec<(crate::fonts::FaceSlot, RelId)>],
    ) -> Vec<u8> {
        let mut w = XmlWriter::new();
        let embed: &[(&str, &str)] = if fonts.is_empty() {
            &[("saveSubsetFonts", "1")]
        } else {
            // Without `saveSubsetFonts`, which asks PowerPoint to keep only
            // the characters used when it saves (D-2006-1).
            &[("embedTrueTypeFonts", "1")]
        };
        start_part(&mut w, "p:presentation", embed);
        w.start("p:sldMasterIdLst", &[]);
        for (rel, id) in masters {
            w.empty(
                "p:sldMasterId",
                &[("id", &id.to_string()), ("r:id", rel.as_str())],
            );
        }
        w.end("p:sldMasterIdLst");
        if let Some(notes) = notes {
            w.start("p:notesMasterIdLst", &[]);
            w.empty("p:notesMasterId", &[("r:id", notes.as_str())]);
            w.end("p:notesMasterIdLst");
        }
        if !slides.is_empty() {
            w.start("p:sldIdLst", &[]);
            for (i, rel) in slides.iter().enumerate() {
                w.empty(
                    "p:sldId",
                    &[("id", &(256 + i).to_string()), ("r:id", rel.as_str())],
                );
            }
            w.end("p:sldIdLst");
        }
        w.empty(
            "p:sldSz",
            &[
                ("cx", &slide_side(self.size.0)),
                ("cy", &slide_side(self.size.1)),
            ],
        );
        w.empty(
            "p:notesSz",
            &[
                ("cx", &NOTES_SIZE.0.to_string()),
                ("cy", &NOTES_SIZE.1.to_string()),
            ],
        );
        crate::fonts::pptx_list(&mut w, &self.fonts, fonts);
        self.write_sections(&mut w, slides.len());
        w.end("p:presentation");
        w.finish()
    }

    /// The section list (`p14:sectionLst`, in the presentation's
    /// extensions) of a deck of `count` slides, each slide in the section
    /// whose range holds it, and none that holds no slides; no list for a
    /// deck without sections, or whose sections hold no slides. Each id is
    /// a GUID made from the section's name and place, so the same deck is
    /// written the same way (SPEC §2.4).
    fn write_sections(&self, w: &mut XmlWriter, count: usize) {
        // The sections as written: an unnamed one before the first where
        // slides precede it, each first clamped to the slides there are.
        let mut sections: Vec<(&str, usize)> = Vec::with_capacity(self.sections.len() + 1);
        sections.push(("", 0));
        let mut from = 0;
        for section in &self.sections {
            // A section before an earlier one's first starts there.
            from = section.first.min(count).max(from);
            sections.push((&section.name, from));
        }
        // A section that holds no slides is none (#1430): PowerPoint would
        // keep it empty, as a heading after a deck's last slide would make
        // it. One section left is the unnamed opening one, holding every
        // slide, or none at all, and a deck of it writes no list.
        let ends: Vec<usize> = sections
            .iter()
            .skip(1)
            .map(|&(_, first)| first)
            .chain([count])
            .collect();
        let sections: Vec<(&str, usize)> = sections
            .into_iter()
            .zip(ends)
            .filter(|&((_, first), end)| first < end)
            .map(|(section, _)| section)
            .collect();
        if matches!(sections.as_slice(), [] | [("", _)]) {
            return;
        }
        w.start("p:extLst", &[]);
        w.start("p:ext", &[("uri", SECTION_LIST_EXT)]);
        w.start("p14:sectionLst", &[("xmlns:p14", P14)]);
        for (i, (name, first)) in sections.iter().enumerate() {
            let end = sections.get(i + 1).map_or(count, |(_, next)| *next);
            w.start(
                "p14:section",
                &[("name", name), ("id", &section_id(i, name, *first))],
            );
            w.start("p14:sldIdLst", &[]);
            for slide in *first..end {
                w.empty("p14:sldId", &[("id", &(256 + slide).to_string())]);
            }
            w.end("p14:sldIdLst");
            w.end("p14:section");
        }
        w.end("p14:sectionLst");
        w.end("p:ext");
        w.end("p:extLst");
    }

    /// The deck's slide masters, in order: [`Deck::master`], then
    /// [`Deck::others`].
    fn masters(&self) -> impl Iterator<Item = &Master> {
        std::iter::once(&self.master).chain(&self.others)
    }

    /// The slide master of a slide: [`Deck::master`] on a template, and
    /// the last master where it names one past the deck's, as
    /// [`Deck::master_index`] relates it.
    fn master_of(&self, slide: &DeckSlide) -> &Master {
        match self.master_index(slide) {
            0 => &self.master,
            k => &self.others[k - 1],
        }
    }

    /// The index of a slide's master among the masters the deck writes: 0
    /// on a template, and the last where it names one past them.
    fn master_index(&self, slide: &DeckSlide) -> usize {
        if self.template.is_some() {
            0
        } else {
            slide.master.min(self.others.len())
        }
    }

    /// The id of the `m`th master in the presentation's list, from which
    /// the ids of its layouts count on: ids that masters and layouts share,
    /// from 2^31, as PowerPoint gives them.
    fn master_id(&self, m: usize, layouts: usize) -> u32 {
        MASTER_ID + (m * (layouts + 1)) as u32
    }

    /// The background of a master.
    fn write_background(&self, w: &mut XmlWriter, master: &Master) {
        w.start("p:bg", &[]);
        match master.background {
            Some(color) => {
                w.start("p:bgPr", &[]);
                write_fill(w, color);
                w.empty("a:effectLst", &[]);
                w.end("p:bgPr");
            }
            None => {
                w.start("p:bgRef", &[("idx", "1001")]);
                w.empty("a:schemeClr", &[("val", "bg1")]);
                w.end("p:bgRef");
            }
        }
        w.end("p:bg");
    }

    /// Writes the graphics of a master or layout, behind its placeholders,
    /// their ids counting from `id`.
    fn write_backdrops(
        &self,
        w: &mut XmlWriter,
        backdrops: &[BackdropShape],
        mut id: u32,
        log: &mut Log<'_>,
    ) {
        for BackdropShape { drawing, frame } in backdrops {
            let count = crate::shapes::id_count(drawing) as u32;
            let ids: Vec<u32> = (id + 1..=id + count).collect();
            let placed = crate::shapes::Placed {
                x: frame.x,
                y: frame.y,
                width: frame.width,
                height: frame.height,
            };
            let mut host = DeckHost {
                language: &self.language,
                ids: ids.iter(),
                log,
            };
            crate::shapes::write_slide_group(w, drawing, placed, id, &mut host, false);
            id += count + 1;
        }
    }

    /// The part of the `m`th master.
    fn master_xml(
        &self,
        m: usize,
        master: &Master,
        layouts: &[Layout],
        layout_rels: &[RelId],
        id: u32,
        log: &mut Log<'_>,
    ) -> Vec<u8> {
        let mut w = XmlWriter::new();
        start_part(&mut w, "p:sldMaster", &[]);
        w.start("p:cSld", &[("name", &master.name)]);
        self.write_background(&mut w, master);
        w.start("p:spTree", &[]);
        w.raw(GROUP);
        if let Some(backdrops) = self.backdrops.get(m) {
            // After the ids of the placeholders below.
            self.write_backdrops(&mut w, &backdrops.master, 6, log);
        }
        // Each as on the first layout that has one.
        let [title, body] = [PlaceholderKind::Title, PlaceholderKind::Body].map(|kind| {
            let on = layouts.iter().position(|l| l.frame(&kind).is_some());
            let frame = self.master_frame(layouts, &kind);
            on.map_or(frame, |layout| master.text_box(&kind, layout, frame))
        });
        write_placeholder_shape(
            &mut w,
            2,
            "Title Placeholder 1",
            &[("type", "title")],
            Some((title, None)),
            PlaceholderText::Prompt {
                anchor: "t",
                lines: &["Click to edit Master title style"],
                language: &self.language,
            },
        );
        write_placeholder_shape(
            &mut w,
            3,
            "Text Placeholder 2",
            &[("type", "body"), ("idx", "1")],
            Some((body, None)),
            PlaceholderText::Prompt {
                anchor: "t",
                lines: &BODY_PROMPT,
                language: &self.language,
            },
        );
        // The footer's placeholders, which every layout has too, so that
        // PowerPoint's *Header & Footer* shows each and can turn it on and
        // off (#1067).
        if !self.footer.is_empty() {
            let split = FooterSplit::new(&self.footer);
            let color = footer_color(master);
            let on = FooterOn::Master(color);
            self.write_footer(&mut w, 4, &split, FooterPlace::Text, on);
            self.write_footer(&mut w, 5, &split, FooterPlace::Number, on);
        }
        w.end("p:spTree");
        w.end("p:cSld");
        write_color_map(&mut w);
        w.start("p:sldLayoutIdLst", &[]);
        for (i, rel) in layout_rels.iter().enumerate() {
            w.empty(
                "p:sldLayoutId",
                &[
                    ("id", &(id + 1 + i as u32).to_string()),
                    ("r:id", rel.as_str()),
                ],
            );
        }
        w.end("p:sldLayoutIdLst");
        w.start("p:txStyles", &[]);
        w.start("p:titleStyle", &[]);
        write_levels(
            &mut w,
            &base_style(&master.title, FontRef::Major),
            (master.title_line_percent, None),
            (None, &[]),
            master.title_align,
        );
        w.end("p:titleStyle");
        w.start("p:bodyStyle", &[]);
        write_levels(
            &mut w,
            &base_style(&master.body, FontRef::Minor),
            (master.line_percent, master.space_before),
            (Some(if self.editable { 2 } else { 1 }), &master.bullets),
            None,
        );
        w.end("p:bodyStyle");
        w.start("p:otherStyle", &[]);
        let other = TextStyle {
            size: Some(1800),
            ..base_style(&TextStyle::default(), FontRef::Minor)
        };
        write_levels(&mut w, &other, (None, None), (None, &[]), None);
        w.end("p:otherStyle");
        w.end("p:txStyles");
        w.end("p:sldMaster");
        w.finish()
    }

    fn layout_xml(
        &self,
        (master, index): (&Master, usize),
        layout: &Layout,
        backdrops: &[BackdropShape],
        log: &mut Log<'_>,
    ) -> Vec<u8> {
        let has = |kind: &PlaceholderKind| layout.placeholders.iter().any(|p| &p.kind == kind);
        let kind = match (has(&PlaceholderKind::Title), has(&PlaceholderKind::Body)) {
            (true, true) if layout.placeholders.len() == 2 => "obj",
            (true, false) if layout.placeholders.len() == 1 => "titleOnly",
            _ if layout.placeholders.is_empty() => "blank",
            _ => "cust",
        };
        let mut w = XmlWriter::new();
        start_part(&mut w, "p:sldLayout", &[("type", kind), ("preserve", "1")]);
        w.start("p:cSld", &[("name", &layout.name)]);
        w.start("p:spTree", &[]);
        w.raw(GROUP);
        // After the ids of the placeholders and footers below.
        self.write_backdrops(&mut w, backdrops, layout.placeholders.len() as u32 + 4, log);
        let mut counts = PlaceholderCounts::default();
        for (i, placeholder) in layout.placeholders.iter().enumerate() {
            let id = i as u32 + 2;
            let (ph, name) = placeholder_attrs(&placeholder.kind, &mut counts, self.editable);
            let attrs: Vec<(&str, &str)> = ph.iter().map(|(k, v)| (*k, v.as_str())).collect();
            let aligned = placeholder.align.map(|align| LayoutTitle {
                layout: index,
                align: Some(align),
                style: TextStyle::default(),
                line_percent: None,
            });
            let look = match placeholder.kind {
                PlaceholderKind::Title => master.layout_title(index),
                _ => aligned.as_ref(),
            };
            write_placeholder_shape(
                &mut w,
                id,
                &name,
                &attrs,
                Some((
                    master.text_box(&placeholder.kind, index, placeholder.frame),
                    placeholder.shape,
                )),
                PlaceholderText::Empty(&self.language, placeholder.anchor, look),
            );
        }
        // The footer's placeholders, as the master's (#1067), with its
        // text and field, which PowerPoint copies onto the slides when
        // *Header & Footer* turns them on again (#1099).
        if !self.footer.is_empty() {
            let id = layout.placeholders.len() as u32 + 2;
            let split = FooterSplit::new(&self.footer);
            self.write_footer(&mut w, id, &split, FooterPlace::Text, FooterOn::Layout);
            self.write_footer(
                &mut w,
                id + 1,
                &split,
                FooterPlace::Number,
                FooterOn::Layout,
            );
        }
        w.end("p:spTree");
        w.end("p:cSld");
        w.start("p:clrMapOvr", &[]);
        w.empty("a:masterClrMapping", &[]);
        w.end("p:clrMapOvr");
        w.end("p:sldLayout");
        w.finish()
    }

    fn notes_master_xml(&self) -> Vec<u8> {
        let (w_, h) = NOTES_SIZE;
        let mut w = XmlWriter::new();
        start_part(&mut w, "p:notesMaster", &[]);
        w.start("p:cSld", &[]);
        w.start("p:bg", &[]);
        w.start("p:bgRef", &[("idx", "1001")]);
        w.empty("a:schemeClr", &[("val", "bg1")]);
        w.end("p:bgRef");
        w.end("p:bg");
        w.start("p:spTree", &[]);
        w.raw(GROUP);
        write_placeholder_shape(
            &mut w,
            2,
            "Slide Image Placeholder 1",
            &[("type", "sldImg"), ("idx", "2")],
            Some((
                Frame {
                    x: w_ / 8,
                    y: h / 12,
                    width: w_ * 3 / 4,
                    height: h / 3,
                },
                None,
            )),
            PlaceholderText::None,
        );
        write_placeholder_shape(
            &mut w,
            3,
            "Notes Placeholder 2",
            &[("type", "body"), ("idx", "3")],
            Some((
                Frame {
                    x: w_ / 10,
                    y: h * 11 / 24,
                    width: w_ * 4 / 5,
                    height: h * 11 / 24,
                },
                None,
            )),
            PlaceholderText::Prompt {
                anchor: "t",
                lines: &["Click to edit Master text styles"],
                language: &self.language,
            },
        );
        w.end("p:spTree");
        w.end("p:cSld");
        write_color_map(&mut w);
        w.start("p:notesStyle", &[]);
        let notes = TextStyle {
            size: Some(1200),
            ..base_style(&TextStyle::default(), FontRef::Minor)
        };
        write_levels(&mut w, &notes, (None, None), (None, &[]), None);
        w.end("p:notesStyle");
        w.end("p:notesMaster");
        w.finish()
    }

    fn notes_xml(&self, notes: &TextBody, log: &mut Log<'_>) -> Vec<u8> {
        let mut w = XmlWriter::new();
        start_part(&mut w, "p:notes", &[]);
        w.start("p:cSld", &[]);
        w.start("p:spTree", &[]);
        w.raw(GROUP);
        write_placeholder_shape(
            &mut w,
            2,
            "Slide Image Placeholder 1",
            &[("type", "sldImg")],
            None,
            PlaceholderText::None,
        );
        start_placeholder(
            &mut w,
            3,
            "Notes Placeholder 2",
            &[("type", "body"), ("idx", "1")],
        );
        w.empty("p:spPr", &[]);
        w.start("p:txBody", &[]);
        w.empty("a:bodyPr", &[]);
        w.empty("a:lstStyle", &[]);
        write_paragraphs(&mut w, notes, &self.language, log, true, true);
        w.end("p:txBody");
        w.end("p:sp");
        w.end("p:spTree");
        w.end("p:cSld");
        w.start("p:clrMapOvr", &[]);
        w.empty("a:masterClrMapping", &[]);
        w.end("p:clrMapOvr");
        w.end("p:notes");
        w.finish()
    }

    fn slide_xml(
        &self,
        slide: &DeckSlide,
        number: usize,
        layout: &Layout,
        layout_index: usize,
        cx: &mut SlideCx<'_>,
    ) -> Result<Vec<u8>, Error> {
        // On a template, placeholders as its layout types and numbers them.
        let ph = |kind: &PlaceholderKind, nth: usize| {
            self.template
                .as_ref()
                .and_then(|t| Some((t, t.layouts.get(layout_index)?)))
                .and_then(|(t, l)| template_ph(t, l, kind, nth))
        };
        let mut w = XmlWriter::new();
        let hides: &[(&str, &str)] = match slide.backdrop {
            Some(_) => &[("showMasterSp", "0")],
            None => &[],
        };
        start_part(&mut w, "p:sld", hides);
        w.start("p:cSld", &[]);
        // Its own background, which PowerPoint shows over the master's.
        if let Some(color) = slide.background {
            w.start("p:bg", &[]);
            w.start("p:bgPr", &[]);
            write_fill(&mut w, color);
            w.empty("a:effectLst", &[]);
            w.end("p:bgPr");
            w.end("p:bg");
        }
        w.start("p:spTree", &[]);
        w.raw(GROUP);
        let mut id = 2u32;
        let mut next_id = || {
            id += 1;
            id - 1
        };
        // Its own backdrop, behind all, never animated (#1638).
        if let Some(backdrops) = &slide.backdrop {
            let first = next_id();
            for shape in backdrops {
                for _ in 0..crate::shapes::id_count(&shape.drawing) {
                    next_id();
                }
            }
            // One more for each shape but the last, as `write_backdrops` counts.
            for _ in 1..backdrops.len() {
                next_id();
            }
            self.write_backdrops(&mut w, backdrops, first, &mut cx.log);
        }
        // The id and kind of each shape an effect may play on (SPEC §10.4).
        let mut animated: Vec<(effects::Target, u32, effects::Built)> = Vec::new();
        // Backdrops behind the placeholders that hold their text.
        for (n, shape) in slide.behind.iter().enumerate() {
            let shape_id = next_id();
            animated.push((
                effects::Target::Behind(n),
                shape_id,
                effects::Built::of(shape),
            ));
            let ids: Vec<u32> = (0..shape_ids(shape)).map(|_| next_id()).collect();
            self.write_shape(&mut w, shape_id, &ids, shape, cx)?;
        }
        if let Some(title) = &slide.title {
            if layout.frame(&PlaceholderKind::Title).is_some() {
                let shape_id = next_id();
                animated.push((effects::Target::Title, shape_id, effects::Built::Text));
                let attrs = ph(&PlaceholderKind::Title, 0)
                    .unwrap_or_else(|| vec![("type", "title".into())]);
                let attrs: Vec<(&str, &str)> =
                    attrs.iter().map(|(k, v)| (*k, v.as_str())).collect();
                self.alternate(&mut w, title.has_math(), &mut |w, fallback| {
                    start_placeholder(w, shape_id, "Title", &attrs);
                    match slide.title_frame {
                        Some(frame) => {
                            w.start("p:spPr", &[]);
                            write_xfrm(w, "a:xfrm", frame);
                            w.end("p:spPr");
                        }
                        None => w.empty("p:spPr", &[]),
                    }
                    self.write_text_body(w, title, cx, false, fallback);
                    w.end("p:sp");
                });
            } else {
                let frame = slide
                    .title_frame
                    .unwrap_or_else(|| self.default_frame(&PlaceholderKind::Title));
                let shape_id = next_id();
                animated.push((effects::Target::Title, shape_id, effects::Built::Text));
                let mut title = title.clone();
                for paragraph in &mut title.paragraphs {
                    for run in &mut paragraph.runs {
                        run.style = run
                            .style
                            .over(&base_style(&self.master_of(slide).title, FontRef::Major));
                    }
                }
                self.alternate(&mut w, title.has_math(), &mut |w, fallback| {
                    self.write_text_box(w, shape_id, frame, &title, cx, fallback);
                });
            }
        }
        if let Some(body) = &slide.body {
            if layout.frame(&PlaceholderKind::Body).is_some() {
                let shape_id = next_id();
                animated.push((effects::Target::Body, shape_id, effects::Built::Text));
                let attrs = ph(&PlaceholderKind::Body, 0)
                    .unwrap_or_else(|| vec![("idx", BODY_IDX.to_string())]);
                let attrs: Vec<(&str, &str)> =
                    attrs.iter().map(|(k, v)| (*k, v.as_str())).collect();
                self.alternate(&mut w, body.has_math(), &mut |w, fallback| {
                    start_placeholder(w, shape_id, "Content", &attrs);
                    match slide.body_frame {
                        Some(frame) => {
                            w.start("p:spPr", &[]);
                            write_xfrm(w, "a:xfrm", frame);
                            w.end("p:spPr");
                        }
                        None => w.empty("p:spPr", &[]),
                    }
                    self.write_text_body(w, body, cx, true, fallback);
                    w.end("p:sp");
                });
            } else {
                let frame = slide
                    .body_frame
                    .unwrap_or_else(|| self.default_frame(&PlaceholderKind::Body));
                let shape_id = next_id();
                animated.push((effects::Target::Body, shape_id, effects::Built::Text));
                let mut body = body.clone();
                for paragraph in &mut body.paragraphs {
                    for run in &mut paragraph.runs {
                        run.style = run
                            .style
                            .over(&base_style(&self.master_of(slide).body, FontRef::Minor));
                    }
                }
                self.alternate(&mut w, body.has_math(), &mut |w, fallback| {
                    self.write_text_box(w, shape_id, frame, &body, cx, fallback);
                });
            }
        }
        // The text of the layout's other areas.
        for (n, area) in slide.areas.iter().enumerate() {
            let shape_id = next_id();
            animated.push((effects::Target::Area(n), shape_id, effects::Built::Text));
            self.write_area(&mut w, shape_id, area, slide, cx);
        }
        // Pictures fill the layout's picture placeholders in order, at a
        // frame that keeps their shape inside the area the caller gives;
        // the rest are shapes at the caller's frames.
        let mut picture_places = layout
            .placeholders
            .iter()
            .filter(|p| p.kind == PlaceholderKind::Picture)
            .enumerate()
            .map(|(i, _)| i as u32);
        let video = |target: effects::Target| {
            let video = slide.videos.iter().find(|v| v.target == target);
            video.map(|v| v.address.as_str())
        };
        for (n, (picture, frame)) in slide.pictures.iter().enumerate() {
            let video = video(effects::Target::Picture(n));
            let shape_id = next_id();
            animated.push((
                effects::Target::Picture(n),
                shape_id,
                effects::Built::Picture,
            ));
            match picture_places.next() {
                Some(i) => {
                    let idx = ph(&PlaceholderKind::Picture, i as usize)
                        .and_then(|a| a.into_iter().find(|(k, _)| *k == "idx").map(|(_, v)| v))
                        .unwrap_or_else(|| picture_idx(i).to_string());
                    let frame = fit(picture, *frame);
                    self.write_picture(&mut w, shape_id, frame, picture, (Some(&idx), video), cx)?;
                }
                None => {
                    self.write_picture(&mut w, shape_id, *frame, picture, (None, video), cx)?;
                }
            }
        }
        for (n, shape) in slide.shapes.iter().enumerate() {
            let shape_id = next_id();
            animated.push((
                effects::Target::Shape(n),
                shape_id,
                effects::Built::of(shape),
            ));
            let ids: Vec<u32> = (0..shape_ids(shape)).map(|_| next_id()).collect();
            let fills = slide.fills.iter().find(|(at, _)| *at == n);
            let video = video(effects::Target::Shape(n));
            match (shape, fills) {
                (Shape::Picture { frame, picture }, None) => {
                    self.write_picture(&mut w, shape_id, *frame, picture, (None, video), cx)?;
                }
                (Shape::Picture { frame, picture }, Some(&(_, nth))) => {
                    let idx = ph(&PlaceholderKind::Picture, nth as usize)
                        .and_then(|a| a.into_iter().find(|(k, _)| *k == "idx").map(|(_, v)| v))
                        .unwrap_or_else(|| picture_idx(nth).to_string());
                    self.write_picture(&mut w, shape_id, *frame, picture, (Some(&idx), video), cx)?;
                }
                (Shape::Table { frame, table }, Some(&(_, nth))) => {
                    self.alternate(&mut w, table.has_math(), &mut |w, fallback| {
                        let idx = Some(table_idx(nth));
                        self.write_table(w, shape_id, *frame, table, idx, cx, fallback)
                    });
                }
                _ => self.write_shape(&mut w, shape_id, &ids, shape, cx)?,
            }
        }
        // The footer's text and the slide's number, each in its
        // placeholder where the footer shows it (#1067).
        let split = FooterSplit::new(slide.footer.as_deref().unwrap_or(&self.footer));
        if !split.text.is_empty() {
            let shape_id = next_id();
            self.write_footer(
                &mut w,
                shape_id,
                &split,
                FooterPlace::Text,
                FooterOn::Slide(number),
            );
        }
        if split.number.is_some() {
            let shape_id = next_id();
            self.write_footer(
                &mut w,
                shape_id,
                &split,
                FooterPlace::Number,
                FooterOn::Slide(number),
            );
        }
        // Its furniture, in front of all, never animated (#1638).
        for furniture in &slide.furniture {
            let shape_id = next_id();
            self.write_furniture(&mut w, shape_id, furniture, number, cx);
        }
        for shape in &slide.furniture_drawings {
            // Its own id, then those of the shapes in it.
            let shape_id = next_id();
            for _ in 0..crate::shapes::id_count(&shape.drawing) {
                next_id();
            }
            self.write_backdrops(&mut w, std::slice::from_ref(shape), shape_id, &mut cx.log);
        }
        w.end("p:spTree");
        w.end("p:cSld");
        w.start("p:clrMapOvr", &[]);
        w.empty("a:masterClrMapping", &[]);
        w.end("p:clrMapOvr");
        transition::write(&mut w, slide.transition.as_ref(), slide.advance);
        let animated_by = (
            &slide.motions[..],
            &slide.flipbooks[..],
            &slide.timelines[..],
            &slide.interactive[..],
            &slide.videos[..],
        );
        effects::write_timing(&mut w, &slide.animation, animated_by, &|target| {
            animated
                .iter()
                .find(|(t, ..)| *t == target)
                .map(|&(_, id, built)| (id, built))
        });
        w.end("p:sld");
        Ok(w.finish())
    }

    /// One of the footer's placeholders (SPEC §11.3), the footer's text
    /// or the slide's number: on the master, at the foot of the slide in
    /// small text, the text centred and the number at the right; on a
    /// layout, the master's text and the field with nothing else of its
    /// own, as PowerPoint copies a layout's placeholder onto the slides
    /// when *Header & Footer* turns it on (#1099); on a slide, its text,
    /// or its number as a field PowerPoint keeps up to date, the rest from
    /// the master. So that *Header & Footer* shows each as on, and turns
    /// it off, the slide number has a placeholder of its own (#1067).
    fn write_footer(
        &self,
        w: &mut XmlWriter,
        id: u32,
        split: &FooterSplit,
        place: FooterPlace,
        on: FooterOn,
    ) {
        let number = match on {
            FooterOn::Slide(number) => Some(number),
            FooterOn::Master(_) | FooterOn::Layout => None,
        };
        let (kind, idx, name, align) = match place {
            FooterPlace::Text => ("ftr", FOOTER_IDX, "Footer Placeholder", "ctr"),
            FooterPlace::Number => ("sldNum", SLIDE_NUMBER_IDX, "Slide Number Placeholder", "r"),
        };
        let idx = idx.to_string();
        let ph: &[(&str, &str)] = &[("type", kind), ("sz", "quarter"), ("idx", &idx)];
        start_placeholder(w, id, &format!("{name} {id}"), ph);
        match on {
            FooterOn::Slide(_) | FooterOn::Layout => w.empty("p:spPr", &[]),
            FooterOn::Master(_) => {
                let (width, height) = self.size;
                // The number at the right, a sixth of the slide wide or a
                // quarter with words beside it, and the text centred
                // between it and as much room on the left, so that neither
                // covers the other when PowerPoint turns the number on.
                let number_width = match split.labelled() {
                    true => width / 4,
                    false => width / 6,
                };
                let (x, frame_width) = match place {
                    FooterPlace::Text => (
                        width / 20 + number_width,
                        width - 2 * (width / 20 + number_width),
                    ),
                    FooterPlace::Number => (width - width / 20 - number_width, number_width),
                };
                let frame = Frame {
                    x,
                    y: height - height * 3 / 40,
                    width: frame_width,
                    height: height / 20,
                };
                w.start("p:spPr", &[]);
                write_xfrm(w, "a:xfrm", frame);
                write_rect(w);
                w.end("p:spPr");
            }
        }
        w.start("p:txBody", &[]);
        // A layout's and a slide's footer take their anchor, size and
        // alignment from the master's.
        match on {
            FooterOn::Slide(_) | FooterOn::Layout => {
                w.empty("a:bodyPr", &[]);
                w.empty("a:lstStyle", &[]);
            }
            FooterOn::Master(color) => {
                w.empty("a:bodyPr", &[("anchor", "ctr")]);
                w.start("a:lstStyle", &[]);
                w.start("a:lvl1pPr", &[("algn", align)]);
                w.start("a:defRPr", &[("sz", "1200")]);
                write_fill(w, color);
                w.end("a:defRPr");
                w.end("a:lvl1pPr");
                w.end("a:lstStyle");
            }
        }
        w.start("a:p", &[]);
        let props = |w: &mut XmlWriter| w.empty("a:rPr", &[("lang", &self.language)]);
        let run = |w: &mut XmlWriter, text: &str| {
            if !text.is_empty() {
                w.start("a:r", &[]);
                props(w);
                w.text_element("a:t", &[], text);
                w.end("a:r");
            }
        };
        match place {
            FooterPlace::Text if split.text.is_empty() => {
                w.empty("a:endParaRPr", &[("lang", &self.language)]);
            }
            FooterPlace::Text => run(w, &split.text),
            FooterPlace::Number => {
                let (before, after) = split.number.as_ref().map_or(("", ""), |(b, a)| (b, a));
                run(w, before);
                w.start("a:fld", &[("id", SLIDE_NUMBER_FIELD), ("type", "slidenum")]);
                props(w);
                let shown =
                    number.map_or_else(|| "\u{2039}#\u{203a}".to_owned(), |n| n.to_string());
                w.text_element("a:t", &[], &shown);
                w.end("a:fld");
                run(w, after);
            }
        }
        w.end("a:p");
        w.end("p:txBody");
        w.end("p:sp");
    }

    /// A text box of a slide's furniture (#1638), on slide `number`: its
    /// text at its frame's top-left, unwrapped, with no insets.
    fn write_furniture(
        &self,
        w: &mut XmlWriter,
        id: u32,
        furniture: &FurnitureBox,
        number: usize,
        cx: &mut SlideCx<'_>,
    ) {
        w.start("p:sp", &[]);
        w.start("p:nvSpPr", &[]);
        w.empty(
            "p:cNvPr",
            &[("id", &id.to_string()), ("name", &furniture.name)],
        );
        w.empty("p:cNvSpPr", &[("txBox", "1")]);
        w.empty("p:nvPr", &[]);
        w.end("p:nvSpPr");
        w.start("p:spPr", &[]);
        match &furniture.boxed {
            Some(panel) => write_panel_props(w, panel),
            None => {
                write_xfrm(w, "a:xfrm", furniture.frame);
                write_rect(w);
                w.empty("a:noFill", &[]);
            }
        }
        w.end("p:spPr");
        w.start("p:txBody", &[]);
        let insets = furniture.boxed.as_ref().map_or([0; 4], |p| p.insets);
        let [l, t, r, b] = insets.map(|i| i.max(0).to_string());
        w.empty(
            "a:bodyPr",
            &[
                ("wrap", "none"),
                ("lIns", &l),
                ("tIns", &t),
                ("rIns", &r),
                ("bIns", &b),
                ("rtlCol", "0"),
                ("anchor", "ctr"),
            ],
        );
        w.empty("a:lstStyle", &[]);
        match furniture.number {
            true => {
                let paragraph = furniture.body.paragraphs.first();
                let style = paragraph
                    .and_then(|p| p.runs.first())
                    .map(|r| r.style.clone())
                    .unwrap_or_default();
                w.start("a:p", &[]);
                if let Some(paragraph) = paragraph {
                    write_paragraph_props(w, paragraph, true);
                }
                w.start("a:fld", &[("id", SLIDE_NUMBER_FIELD), ("type", "slidenum")]);
                write_run_props(w, "a:rPr", Some(&self.language), &style);
                w.text_element("a:t", &[], &number.to_string());
                w.end("a:fld");
                write_run_props(w, "a:endParaRPr", Some(&self.language), &style);
                w.end("a:p");
                for run in paragraph.into_iter().flat_map(|p| &p.runs) {
                    cx.log.run(run);
                }
                cx.log.paragraph += 1;
            }
            false => write_paragraphs(w, &furniture.body, &self.language, &mut cx.log, true, false),
        }
        w.end("p:txBody");
        w.end("p:sp");
    }

    /// Writes a shape with `shape`, twice in `mc:AlternateContent` where
    /// it holds formulas (`math`), else once.
    fn alternate(
        &self,
        w: &mut XmlWriter,
        math: bool,
        shape: &mut dyn FnMut(&mut XmlWriter, bool),
    ) {
        match math {
            true => write_alternate(w, shape),
            false => shape(w, false),
        }
    }

    /// Writes the text of an area of a slide's layout: in its placeholder,
    /// or, without one, in a text box that looks as the master's body.
    fn write_area(
        &self,
        w: &mut XmlWriter,
        id: u32,
        area: &AreaText,
        slide: &DeckSlide,
        cx: &mut SlideCx<'_>,
    ) {
        let Some(placeholder) = &area.placeholder else {
            let mut body = area.body.clone();
            let base = base_style(&self.master_of(slide).body, FontRef::Minor);
            for run in body.paragraphs.iter_mut().flat_map(|p| &mut p.runs) {
                run.style = run.style.over(&base);
            }
            self.alternate(w, body.has_math(), &mut |w, fallback| {
                self.write_text_box(w, id, area.frame, &body, cx, fallback);
            });
            return;
        };
        let idx = placeholder.idx.to_string();
        let mut attrs = Vec::new();
        if placeholder.kind != "obj" {
            attrs.push(("type", placeholder.kind.as_str()));
        }
        if placeholder.idx != 0 {
            attrs.push(("idx", idx.as_str()));
        }
        self.alternate(w, area.body.has_math(), &mut |w, fallback| {
            start_placeholder(w, id, &area.name, &attrs);
            if area.moved {
                w.start("p:spPr", &[]);
                write_xfrm(w, "a:xfrm", area.frame);
                w.end("p:spPr");
            } else {
                w.empty("p:spPr", &[]);
            }
            self.write_text_body(w, &area.body, cx, true, fallback);
            w.end("p:sp");
        });
    }

    /// Writes a shape outside the placeholders, with the id `id` and, for
    /// a group, the ids `ids` of what it holds.
    fn write_shape(
        &self,
        w: &mut XmlWriter,
        id: u32,
        ids: &[u32],
        shape: &Shape,
        cx: &mut SlideCx<'_>,
    ) -> Result<(), Error> {
        match shape {
            Shape::Text { frame, body } => {
                self.alternate(w, body.has_math(), &mut |w, fallback| {
                    self.write_text_box(w, id, *frame, body, cx, fallback)
                });
            }
            Shape::Picture { frame, picture } => {
                self.write_picture(w, id, *frame, picture, (None, None), cx)?
            }
            // A table with a formula in a cell is written twice, as text
            // boxes are: its formulas Office Math, then their readings
            // (#1068).
            Shape::Table { frame, table } => {
                self.alternate(w, table.has_math(), &mut |w, fallback| {
                    self.write_table(w, id, *frame, table, None, cx, fallback)
                });
            }
            Shape::Group {
                frame,
                name,
                panels,
                lines,
                backdrop,
                ruled,
            } => {
                let math = panels.iter().any(|p| p.body.has_math())
                    || backdrop.as_deref().is_some_and(crate::shapes::has_math);
                self.alternate(w, math, &mut |w, fallback| {
                    let group = GroupShapes {
                        panels,
                        lines,
                        backdrop: backdrop.as_deref(),
                        ruled: ruled.as_ref().map(|(at, drawing)| (*at, &**drawing)),
                    };
                    self.write_group(w, id, ids, *frame, name, group, cx, fallback);
                });
            }
            Shape::Callout {
                frame,
                name,
                panel,
                bars,
            } => {
                self.alternate(w, panel.body.has_math(), &mut |w, fallback| {
                    let Some((&own, ids)) = ids.split_first().filter(|_| !bars.is_empty()) else {
                        self.write_callout(w, id, name, panel, cx, fallback);
                        return;
                    };
                    start_group(w, id, name, *frame);
                    self.write_callout(w, own, &format!("{name} text"), panel, cx, fallback);
                    for (bar, id) in bars.iter().zip(ids) {
                        write_bar(w, *id, name, *bar);
                    }
                    w.end("p:grpSp");
                });
            }
            Shape::Drawing { frame, drawing } => {
                let placed = crate::shapes::Placed {
                    x: frame.x,
                    y: frame.y,
                    width: frame.width,
                    height: frame.height,
                };
                self.alternate(w, crate::shapes::has_math(drawing), &mut |w, fallback| {
                    let mut host = DeckHost {
                        language: &self.language,
                        ids: ids.iter(),
                        log: &mut cx.log,
                    };
                    crate::shapes::write_slide_group(w, drawing, placed, id, &mut host, fallback);
                });
            }
            Shape::Lone { shape, .. } => {
                let mut host = DeckHost {
                    language: &self.language,
                    ids: std::slice::from_ref(&id).iter(),
                    log: &mut cx.log,
                };
                crate::shapes::write_slide_shape(w, shape, &mut host);
            }
            Shape::Math {
                frame,
                body,
                fallback,
            } => {
                let mut result = Ok(());
                write_alternate(w, &mut |w, is_fallback| match is_fallback {
                    false => self.write_text_box(w, id, *frame, body, cx, false),
                    true => {
                        let shape: &Shape = fallback;
                        if let Shape::Math { .. } = shape {
                            return;
                        }
                        if let Err(error) = self.write_shape(w, id, ids, shape, cx) {
                            result = Err(error);
                        }
                    }
                });
                result?;
            }
        }
        Ok(())
    }

    /// A placeholder's text body: its runs carry only their own formatting.
    fn write_text_body(
        &self,
        w: &mut XmlWriter,
        body: &TextBody,
        cx: &mut SlideCx<'_>,
        autofit: bool,
        fallback: bool,
    ) {
        w.start("p:txBody", &[]);
        let columns = TextColumns::attrs(body.columns);
        let mut attrs: Vec<(&str, &str)> = columns.iter().map(|(k, v)| (*k, v.as_str())).collect();
        attrs.extend(Anchor::attr(body.anchor));
        if autofit {
            w.start("a:bodyPr", &attrs);
            write_autofit(w, body);
            w.end("a:bodyPr");
        } else {
            w.empty("a:bodyPr", &attrs);
        }
        w.empty("a:lstStyle", &[]);
        write_paragraphs(w, body, &self.language, &mut cx.log, false, fallback);
        w.end("p:txBody");
    }

    fn write_text_box(
        &self,
        w: &mut XmlWriter,
        id: u32,
        frame: Frame,
        body: &TextBody,
        cx: &mut SlideCx<'_>,
        fallback: bool,
    ) {
        w.start("p:sp", &[]);
        w.start("p:nvSpPr", &[]);
        w.empty(
            "p:cNvPr",
            &[
                ("id", &id.to_string()),
                ("name", &format!("TextBox {}", id - 1)),
            ],
        );
        w.empty("p:cNvSpPr", &[("txBox", "1")]);
        w.empty("p:nvPr", &[]);
        w.end("p:nvSpPr");
        w.start("p:spPr", &[]);
        write_xfrm(w, "a:xfrm", frame);
        write_rect(w);
        w.empty("a:noFill", &[]);
        w.end("p:spPr");
        w.start("p:txBody", &[]);
        let columns = TextColumns::attrs(body.columns);
        let mut attrs = vec![("wrap", "square")];
        attrs.extend(columns.iter().map(|(k, v)| (*k, v.as_str())));
        attrs.push(("rtlCol", "0"));
        attrs.extend(Anchor::attr(body.anchor));
        w.start("a:bodyPr", &attrs);
        write_autofit(w, body);
        w.end("a:bodyPr");
        w.empty("a:lstStyle", &[]);
        write_paragraphs(w, body, &self.language, &mut cx.log, true, fallback);
        w.end("p:txBody");
        w.end("p:sp");
    }

    /// A box as one shape: a rectangle, or a rounded one, whose text
    /// PowerPoint insets by its corners too.
    fn write_callout(
        &self,
        w: &mut XmlWriter,
        id: u32,
        name: &str,
        panel: &Panel,
        cx: &mut SlideCx<'_>,
        fallback: bool,
    ) {
        w.start("p:sp", &[]);
        w.start("p:nvSpPr", &[]);
        w.empty("p:cNvPr", &[("id", &id.to_string()), ("name", name)]);
        w.empty("p:cNvSpPr", &[]);
        w.empty("p:nvPr", &[]);
        w.end("p:nvSpPr");
        w.start("p:spPr", &[]);
        let radius = panel.radii[0];
        let side = panel.frame.width.min(panel.frame.height).max(1);
        if radius > 0 && panel.radii.iter().all(|r| *r == radius) {
            // PowerPoint's own rounded rectangle, whose corner a handle
            // changes.
            write_xfrm(w, "a:xfrm", panel.frame);
            w.start("a:prstGeom", &[("prst", "roundRect")]);
            w.start("a:avLst", &[]);
            let share = (radius.saturating_mul(100_000) / side).min(50_000);
            let share = format!("val {share}");
            w.empty("a:gd", &[("name", "adj"), ("fmla", &share)]);
            w.end("a:avLst");
            w.end("a:prstGeom");
            write_panel_paint(w, panel);
        } else {
            write_panel_props(w, panel);
        }
        w.end("p:spPr");
        w.start("p:txBody", &[]);
        let [l, t, r, b] = panel.insets.map(|i| i.max(0).to_string());
        let attrs = [
            ("wrap", "square"),
            ("lIns", l.as_str()),
            ("tIns", &t),
            ("rIns", &r),
            ("bIns", &b),
            ("rtlCol", "0"),
        ];
        w.start("a:bodyPr", &attrs);
        write_autofit(w, &panel.body);
        w.end("a:bodyPr");
        w.empty("a:lstStyle", &[]);
        write_paragraphs(w, &panel.body, &self.language, &mut cx.log, true, fallback);
        w.end("p:txBody");
        w.end("p:sp");
    }

    /// A group of panels and lines, whose child coordinates are the
    /// slide's, with the element's backdrop behind them and its ruled lines
    /// between them.
    #[allow(clippy::too_many_arguments)]
    fn write_group(
        &self,
        w: &mut XmlWriter,
        id: u32,
        ids: &[u32],
        frame: Frame,
        name: &str,
        group: GroupShapes<'_>,
        cx: &mut SlideCx<'_>,
        fallback: bool,
    ) {
        let GroupShapes {
            panels,
            lines,
            backdrop,
            ruled,
        } = group;
        start_group(w, id, name, frame);
        // The backdrop first, behind the panels, in ids of its own.
        let split = |ids: &'_ [u32], drawing: Option<&crate::shapes::Drawing>| {
            let taken = drawing.map_or(0, |d| crate::shapes::id_count(d) + 1);
            taken.min(ids.len())
        };
        let (own, ids) = ids.split_at(split(ids, backdrop));
        let (ruled_ids, ids) = ids.split_at(split(ids, ruled.map(|(_, d)| d)));
        let draw = |w: &mut XmlWriter,
                    drawing: &crate::shapes::Drawing,
                    own: &[u32],
                    cx: &mut SlideCx<'_>| {
            let Some((&group_id, rest)) = own.split_first() else {
                return;
            };
            let placed = crate::shapes::Placed {
                x: frame.x,
                y: frame.y,
                width: frame.width,
                height: frame.height,
            };
            let mut host = DeckHost {
                language: &self.language,
                ids: rest.iter(),
                log: &mut cx.log,
            };
            crate::shapes::write_slide_group(w, drawing, placed, group_id, &mut host, fallback);
        };
        if let Some(drawing) = backdrop {
            draw(w, drawing, own, cx);
        }
        // The ruled lines before the first panel in front of them.
        let ruled = ruled.map(|(at, drawing)| (at.min(panels.len()), drawing));
        let mut ids = ids.iter();
        for (n, panel) in panels.iter().enumerate() {
            if let Some((_, drawing)) = ruled.filter(|(at, _)| *at == n) {
                draw(w, drawing, ruled_ids, cx);
            }
            let id = ids.next().copied().unwrap_or(id);
            w.start("p:sp", &[]);
            w.start("p:nvSpPr", &[]);
            w.empty(
                "p:cNvPr",
                &[
                    ("id", &id.to_string()),
                    ("name", &format!("TextBox {}", id - 1)),
                ],
            );
            w.empty("p:cNvSpPr", &[("txBox", "1")]);
            w.empty("p:nvPr", &[]);
            w.end("p:nvSpPr");
            w.start("p:spPr", &[]);
            write_panel_props(w, panel);
            w.end("p:spPr");
            w.start("p:txBody", &[]);
            // Text may start above its box, by what its first line has above
            // it.
            let [l, _, r, b] = panel.insets.map(|i| i.max(0).to_string());
            let t = panel.insets[1].to_string();
            let columns = TextColumns::attrs(panel.body.columns);
            let mut attrs = vec![
                ("wrap", "square"),
                ("lIns", l.as_str()),
                ("tIns", &t),
                ("rIns", &r),
                ("bIns", &b),
            ];
            attrs.extend(columns.iter().map(|(k, v)| (*k, v.as_str())));
            attrs.push(("rtlCol", "0"));
            attrs.extend(Anchor::attr(panel.body.anchor));
            w.start("a:bodyPr", &attrs);
            w.empty("a:noAutofit", &[]);
            w.end("a:bodyPr");
            let own = !panel.master_text;
            if own {
                w.empty("a:lstStyle", &[]);
            } else {
                w.start("a:lstStyle", &[]);
                write_levels(
                    w,
                    &base_style(&cx.master.body, FontRef::Minor),
                    (None, None),
                    (Some(1), &[]),
                    None,
                );
                w.end("a:lstStyle");
            }
            write_paragraphs(w, &panel.body, &self.language, &mut cx.log, own, fallback);
            w.end("p:txBody");
            w.end("p:sp");
        }
        if let Some((_, drawing)) = ruled.filter(|(at, _)| *at == panels.len()) {
            draw(w, drawing, ruled_ids, cx);
        }
        for line in lines {
            let id = ids.next().copied().unwrap_or(id);
            if !line.path.is_empty() {
                // A border's side round rounded corners: an open path
                // that draws its line and fills nothing.
                w.start("p:sp", &[]);
                w.start("p:nvSpPr", &[]);
                w.empty(
                    "p:cNvPr",
                    &[
                        ("id", &id.to_string()),
                        ("name", &format!("Freeform {}", id - 1)),
                    ],
                );
                w.empty("p:cNvSpPr", &[]);
                w.empty("p:nvPr", &[]);
                w.end("p:nvSpPr");
                w.start("p:spPr", &[]);
                crate::shapes::write_open_path(w, &line.path);
                w.empty("a:noFill", &[]);
                write_outline(w, line.outline);
                w.end("p:spPr");
                w.end("p:sp");
                continue;
            }
            // A line's frame runs from its top left to its bottom right;
            // a line along the other diagonal flips it.
            let (x0, y0) = (line.from.0.min(line.to.0), line.from.1.min(line.to.1));
            let flip = (line.to.0 < line.from.0) != (line.to.1 < line.from.1);
            let frame = Frame {
                x: x0,
                y: y0,
                width: (line.to.0 - line.from.0).abs(),
                height: (line.to.1 - line.from.1).abs(),
            };
            w.start("p:cxnSp", &[]);
            w.start("p:nvCxnSpPr", &[]);
            w.empty(
                "p:cNvPr",
                &[
                    ("id", &id.to_string()),
                    ("name", &format!("Line {}", id - 1)),
                ],
            );
            w.empty("p:cNvCxnSpPr", &[]);
            w.empty("p:nvPr", &[]);
            w.end("p:nvCxnSpPr");
            w.start("p:spPr", &[]);
            match flip {
                false => write_xfrm(w, "a:xfrm", frame),
                true => {
                    w.start("a:xfrm", &[("flipV", "1")]);
                    w.empty("a:off", &[("x", &x0.to_string()), ("y", &y0.to_string())]);
                    w.empty(
                        "a:ext",
                        &[
                            ("cx", &frame.width.to_string()),
                            ("cy", &frame.height.to_string()),
                        ],
                    );
                    w.end("a:xfrm");
                }
            }
            w.start("a:prstGeom", &[("prst", "line")]);
            w.empty("a:avLst", &[]);
            w.end("a:prstGeom");
            write_outline(w, line.outline);
            w.end("p:spPr");
            w.end("p:cxnSp");
        }
        w.end("p:grpSp");
    }

    /// A picture, in the layout's placeholder of the index `placeholder`,
    /// if any, which plays the video at the address `video`, if any.
    fn write_picture(
        &self,
        w: &mut XmlWriter,
        id: u32,
        frame: Frame,
        picture: &DeckPicture,
        (placeholder, video): (Option<&str>, Option<&str>),
        cx: &mut SlideCx<'_>,
    ) -> Result<(), Error> {
        let parts = cx.media.add(cx.pkg, &picture.image)?;
        let ids = parts.relate(cx.pkg, cx.part);
        let camera = picture.camera && !std::mem::replace(&mut cx.camera, true);
        let placeholder = placeholder.filter(|_| !camera);
        let kind = if camera { "Camera" } else { "Picture" };
        w.start("p:pic", &[]);
        w.start("p:nvPicPr", &[]);
        let kind = if video.is_some() {
            "Online Media"
        } else {
            kind
        };
        let (id, name) = (id.to_string(), format!("{kind} {}", id - 1));
        let named = [
            ("id", id.as_str()),
            ("name", name.as_str()),
            ("descr", picture.alt.as_str()),
        ];
        match video {
            Some(_) => {
                w.start("p:cNvPr", &named);
                // A click on it plays it.
                w.empty(
                    "a:hlinkClick",
                    &[("r:id", ""), ("action", "ppaction://media")],
                );
                w.end("p:cNvPr");
            }
            None => w.empty("p:cNvPr", &named),
        }
        w.start("p:cNvPicPr", &[]);
        let locks = [("noGrp", "1"), ("noRot", "1"), ("noChangeAspect", "1")];
        match video {
            Some(_) => w.empty("a:picLocks", &locks),
            None => w.empty("a:picLocks", &[locks[0], locks[2]]),
        }
        if camera {
            // As PowerPoint writes its own.
            w.start("a:extLst", &[]);
            w.start("a:ext", &[("uri", LIVE_FEED_EXT)]);
            w.empty("alf:liveFeedProps", &[("xmlns:alf", ns::LIVE_FEED)]);
            w.end("a:ext");
            w.end("a:extLst");
        }
        w.end("p:cNvPicPr");
        let video = video.map(|address| cx.pkg.relate_external(cx.part, rel_type::VIDEO, address));
        let play = |w: &mut XmlWriter| {
            if let Some(video) = &video {
                w.empty("a:videoFile", &[("r:link", video.as_str())]);
            }
        };
        match placeholder {
            Some(idx) => {
                w.start("p:nvPr", &[]);
                // On its own layouts one of content, on a template's a
                // picture's ([`Deck::editable`]).
                let content = self.editable && self.template.is_none();
                let attrs = [("type", "pic"), ("idx", idx)];
                w.empty("p:ph", &attrs[usize::from(content)..]);
                play(w);
                w.end("p:nvPr");
            }
            None if video.is_some() => {
                w.start("p:nvPr", &[]);
                play(w);
                w.end("p:nvPr");
            }
            None => w.empty("p:nvPr", &[]),
        }
        w.end("p:nvPicPr");
        w.start("p:blipFill", &[]);
        write_blip(w, &ids);
        // PowerPoint would cut the live picture as the one in its place.
        let cut = picture.clip.as_ref().filter(|_| !camera);
        crate::content::write_src_rect(w, cut);
        w.start("a:stretch", &[]);
        w.empty("a:fillRect", &[]);
        w.end("a:stretch");
        w.end("p:blipFill");
        w.start("p:spPr", &[]);
        write_xfrm(w, "a:xfrm", frame);
        // Its radii resolved for the frame it is written at.
        crate::content::write_picture_geometry(w, frame.width, frame.height, picture.clip.as_ref());
        w.end("p:spPr");
        w.end("p:pic");
        cx.log.picture(picture);
        Ok(())
    }

    /// A table, in the layout's table placeholder of the index
    /// `placeholder`, if any.
    #[allow(clippy::too_many_arguments)]
    fn write_table(
        &self,
        w: &mut XmlWriter,
        id: u32,
        frame: Frame,
        table: &Table,
        placeholder: Option<u32>,
        cx: &mut SlideCx<'_>,
        fallback: bool,
    ) {
        w.start("p:graphicFrame", &[]);
        w.start("p:nvGraphicFramePr", &[]);
        w.empty(
            "p:cNvPr",
            &[
                ("id", &id.to_string()),
                ("name", &format!("Table {}", id - 1)),
            ],
        );
        w.start("p:cNvGraphicFramePr", &[]);
        w.empty("a:graphicFrameLocks", &[("noGrp", "1")]);
        w.end("p:cNvGraphicFramePr");
        match placeholder {
            Some(idx) => {
                w.start("p:nvPr", &[]);
                w.empty("p:ph", &[("type", "tbl"), ("idx", &idx.to_string())]);
                w.end("p:nvPr");
            }
            None => w.empty("p:nvPr", &[]),
        }
        w.end("p:nvGraphicFramePr");
        write_xfrm(w, "p:xfrm", frame);
        w.start("a:graphic", &[]);
        w.start(
            "a:graphicData",
            &[(
                "uri",
                "http://schemas.openxmlformats.org/drawingml/2006/table",
            )],
        );
        w.start("a:tbl", &[]);
        let header = if table.header { "1" } else { "0" };
        let (style, bands) = match table.ruled {
            true => (LINES_STYLE, "0"),
            false => (TABLE_STYLE, "1"),
        };
        w.start("a:tblPr", &[("firstRow", header), ("bandRow", bands)]);
        w.text_element("a:tableStyleId", &[], style);
        w.end("a:tblPr");
        w.start("a:tblGrid", &[]);
        for width in &table.columns {
            w.empty("a:gridCol", &[("w", &width.max(&0).to_string())]);
        }
        w.end("a:tblGrid");
        let empty = TextBody::default();
        for (height, cells) in &table.rows {
            w.start("a:tr", &[("h", &height.max(&0).to_string())]);
            for i in 0..table.columns.len() {
                let cell = cells.get(i).cloned().unwrap_or(TableCell::Cell {
                    body: empty.clone(),
                    colspan: 1,
                    rowspan: 1,
                    top: None,
                    bottom: None,
                    left: None,
                    right: None,
                    fill: None,
                });
                let (body, attrs) = match &cell {
                    TableCell::Cell {
                        body,
                        colspan,
                        rowspan,
                        ..
                    } => {
                        let mut attrs = Vec::new();
                        if *colspan > 1 {
                            attrs.push(("gridSpan", colspan.to_string()));
                        }
                        if *rowspan > 1 {
                            attrs.push(("rowSpan", rowspan.to_string()));
                        }
                        (body, attrs)
                    }
                    TableCell::Covered {
                        horizontal,
                        vertical,
                    } => {
                        let mut attrs = Vec::new();
                        if *horizontal {
                            attrs.push(("hMerge", "1".to_owned()));
                        }
                        if *vertical {
                            attrs.push(("vMerge", "1".to_owned()));
                        }
                        (&empty, attrs)
                    }
                };
                let attrs: Vec<(&str, &str)> =
                    attrs.iter().map(|(k, v)| (*k, v.as_str())).collect();
                w.start("a:tc", &attrs);
                w.start("a:txBody", &[]);
                w.empty("a:bodyPr", &[]);
                w.empty("a:lstStyle", &[]);
                write_paragraphs(w, body, &self.language, &mut cx.log, true, fallback);
                w.end("a:txBody");
                let margins = match &cell {
                    TableCell::Cell {
                        top,
                        bottom,
                        left,
                        right,
                        ..
                    } => [
                        ("marL", *left),
                        ("marR", *right),
                        ("marT", *top),
                        ("marB", *bottom),
                    ],
                    TableCell::Covered { .. } => [("", None); 4],
                };
                let margins: Vec<(&str, String)> = margins
                    .into_iter()
                    .filter_map(|(name, by)| Some((name, by?.max(0).to_string())))
                    .collect();
                let attrs: Vec<_> = (margins.iter().map(|(name, by)| (*name, by.as_str())))
                    .chain(Anchor::attr(body.anchor))
                    .collect();
                match &cell {
                    TableCell::Cell {
                        fill: Some(fill), ..
                    } => {
                        w.start("a:tcPr", &attrs);
                        write_fill(w, *fill);
                        w.end("a:tcPr");
                    }
                    _ => w.empty("a:tcPr", &attrs),
                }
                w.end("a:tc");
            }
            w.end("a:tr");
        }
        w.end("a:tbl");
        w.end("a:graphicData");
        w.end("a:graphic");
        w.end("p:graphicFrame");
    }
}

/// What a slide's shapes are written into.
struct SlideCx<'a> {
    pkg: &'a mut Package,
    part: PartId,
    /// The slide's master.
    master: &'a Master,
    media: &'a mut Media,
    /// Whether the slide has its live camera.
    camera: bool,
    log: Log<'a>,
}

/// The extension that makes a picture PowerPoint's live camera.
const LIVE_FEED_EXT: &str = "{51228E76-BA90-4043-B771-695A4F85340A}";

/// Whether two steps of a slide have the same layout in PowerPoint's sense
/// (SPEC §10.4): every box present in both, by its key, has the same
/// position and size. Boxes present in one step only may appear or leave
/// as native effects; a box that moves or is resized cannot, so the steps
/// split into slides. Pure: the step planner ([`plan::plan`]) decides
/// with it.
pub fn same_layout<K: Eq + std::hash::Hash>(
    a: &std::collections::HashMap<K, Frame>,
    b: &std::collections::HashMap<K, Frame>,
) -> bool {
    a.iter()
        .all(|(key, frame)| b.get(key).is_none_or(|other| other == frame))
}

/// The largest frame of a picture's shape that fits in an area, centred.
pub fn fit(picture: &DeckPicture, area: Frame) -> Frame {
    if picture.width <= 0 || picture.height <= 0 || area.width <= 0 || area.height <= 0 {
        return area;
    }
    // Compare the shapes in i128, so no product overflows.
    let (pw, ph) = (i128::from(picture.width), i128::from(picture.height));
    let (aw, ah) = (i128::from(area.width), i128::from(area.height));
    let (width, height) = if pw * ah > ph * aw {
        (aw, ph * aw / pw)
    } else {
        (pw * ah / ph, ah)
    };
    let (width, height) = (width as i64, height as i64);
    Frame {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    }
}

/// How many placeholders of each kind a layout has had so far.
#[derive(Debug, Default)]
struct PlaceholderCounts {
    others: u32,
    pictures: u32,
    tables: u32,
}

/// The index of a layout's `n`th picture placeholder.
fn picture_idx(n: u32) -> u32 {
    OTHER_IDX + 100 + n
}

/// The index of a layout's `n`th table placeholder.
fn table_idx(n: u32) -> u32 {
    OTHER_IDX + 200 + n
}

/// The `p:ph` attributes and shape name of a layout's placeholder.
fn placeholder_attrs(
    kind: &PlaceholderKind,
    counts: &mut PlaceholderCounts,
    editable: bool,
) -> (Vec<(&'static str, String)>, String) {
    match kind {
        PlaceholderKind::Title => (vec![("type", "title".to_owned())], "Title 1".to_owned()),
        PlaceholderKind::Body => (
            vec![("idx", BODY_IDX.to_string())],
            "Content Placeholder 2".to_owned(),
        ),
        PlaceholderKind::Picture => {
            let idx = picture_idx(counts.pictures);
            counts.pictures += 1;
            if editable {
                let attrs = vec![("idx", idx.to_string())];
                return (attrs, format!("Content Placeholder {idx}"));
            }
            (
                vec![("type", "pic".to_owned()), ("idx", idx.to_string())],
                format!("Picture Placeholder {idx}"),
            )
        }
        PlaceholderKind::Table => {
            let idx = table_idx(counts.tables);
            counts.tables += 1;
            (
                vec![("type", "tbl".to_owned()), ("idx", idx.to_string())],
                format!("Table Placeholder {idx}"),
            )
        }
        PlaceholderKind::Other(name) => {
            let idx = OTHER_IDX + counts.others;
            counts.others += 1;
            (
                vec![("type", "body".to_owned()), ("idx", idx.to_string())],
                format!("{name} {idx}"),
            )
        }
    }
}

/// The `p:ph` attributes of a slide's placeholder of a kind on a
/// template's layout, by its type and index (SPEC §11.3): the title the
/// layout's `title` or `ctrTitle`, the body its `body` or untyped
/// placeholder of the lowest index, the `nth` picture its `nth` `pic`.
/// `None` where the layout has none of the kind.
fn template_ph(
    template: &crate::template::Template,
    layout: &crate::template::TemplateLayout,
    kind: &PlaceholderKind,
    nth: usize,
) -> Option<Vec<(&'static str, String)>> {
    // Those with a frame, as the deck's layouts hold them, so that text
    // is fitted to the frame of the placeholder it goes in.
    let phs = || {
        layout
            .placeholders
            .iter()
            .filter(|p| template.frame(p).is_some())
    };
    let attrs = |ph: &crate::template::TemplatePlaceholder| {
        let mut out = Vec::new();
        if ph.kind != "obj" {
            out.push(("type", ph.kind.clone()));
        }
        if ph.idx != 0 {
            out.push(("idx", ph.idx.to_string()));
        }
        out
    };
    match kind {
        PlaceholderKind::Title => phs()
            .filter(|p| matches!(p.kind.as_str(), "title" | "ctrTitle"))
            .min_by_key(|p| p.idx)
            .map(attrs),
        PlaceholderKind::Body => phs()
            .filter(|p| matches!(p.kind.as_str(), "body" | "obj"))
            .min_by_key(|p| p.idx)
            .map(attrs),
        PlaceholderKind::Picture => template.pictures(layout).get(nth).copied().map(attrs),
        PlaceholderKind::Table | PlaceholderKind::Other(_) => None,
    }
}

/// Writes a template's master, layouts, theme and images into a package
/// (SPEC §11.3), each under a name of the package's own and with the
/// relationship ids its markup names, and relates the presentation to the
/// master. Gives the relationship, the master's theme and the layouts in
/// the template's order. A template whose parts name a part the writer
/// does not copy, such as an embedded object, is an error.
fn write_template(
    pkg: &mut Package,
    presentation: PartId,
    template: &crate::template::Template,
) -> Result<(RelId, PartId, Vec<PartId>), Error> {
    use crate::template::TemplatePart;
    if let Some(name) = template.unsupported.first() {
        return Err(Error::Template(name.clone()));
    }
    // Names of the package's own, in a fixed order: the master, its
    // layouts in order, then the other parts by their names.
    let mut names: BTreeMap<&str, (String, &'static str)> = BTreeMap::new();
    names.insert(
        &template.master.name,
        (
            "/ppt/slideMasters/slideMaster1.xml".into(),
            content_type::PPTX_SLIDE_MASTER,
        ),
    );
    for (i, layout) in template.layouts.iter().enumerate() {
        names.insert(
            &layout.part.name,
            (
                format!("/ppt/slideLayouts/slideLayout{}.xml", i + 1),
                content_type::PPTX_SLIDE_LAYOUT,
            ),
        );
    }
    let mut themes = 0;
    let mut images = 0;
    for (name, part) in &template.others {
        let ext = crate::media::media_ext(name, &part.bytes);
        let named = if name.contains("/theme/") || ext == "xml" {
            themes += 1;
            // The notes master's theme is `theme2.xml`.
            match themes {
                1 => "/ppt/theme/theme1.xml".to_owned(),
                n => format!("/ppt/theme/template{n}.xml"),
            }
        } else {
            images += 1;
            format!("/ppt/media/template{images}.{ext}")
        };
        let kind = match ext.as_str() {
            "xml" => content_type::THEME,
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "gif" => "image/gif",
            "svg" => "image/svg+xml",
            "emf" => "image/x-emf",
            "wmf" => "image/x-wmf",
            "tif" | "tiff" => "image/tiff",
            "bmp" => "image/bmp",
            _ => "application/octet-stream",
        };
        names.insert(name, (named, kind));
    }
    let parts: Vec<&TemplatePart> = std::iter::once(&template.master)
        .chain(template.layouts.iter().map(|l| &l.part))
        .chain(template.others.values())
        .collect();
    let mut ids: BTreeMap<&str, PartId> = BTreeMap::new();
    for part in &parts {
        let (name, kind) = &names[part.name.as_str()];
        ids.insert(&part.name, pkg.add_part(name, kind, part.bytes.clone())?);
    }
    for part in &parts {
        let source = ids[part.name.as_str()];
        for rel in &part.rels {
            if rel.external {
                pkg.relate_external_with_id(source, &rel.kind, &rel.target, &rel.id);
            } else if let Some(&target) = ids.get(rel.target.as_str()) {
                pkg.relate_with_id(source, &rel.kind, target, &rel.id);
            }
        }
    }
    let master = ids[template.master.name.as_str()];
    let theme = template
        .master
        .rels
        .iter()
        .find(|r| r.kind.ends_with("/theme"))
        .and_then(|r| ids.get(r.target.as_str()).copied())
        .ok_or_else(|| Error::Template(format!("{} (its theme)", template.master.name)))?;
    let layouts = template
        .layouts
        .iter()
        .map(|l| ids[l.part.name.as_str()])
        .collect();
    let master_rel = pkg.relate(presentation, rel_type::SLIDE_MASTER, master);
    Ok((master_rel, theme, layouts))
}

/// Opens a placeholder shape (`p:sp`) up to its `p:nvSpPr`.
fn start_placeholder(w: &mut XmlWriter, id: u32, name: &str, ph: &[(&str, &str)]) {
    w.start("p:sp", &[]);
    w.start("p:nvSpPr", &[]);
    w.empty("p:cNvPr", &[("id", &id.to_string()), ("name", name)]);
    w.start("p:cNvSpPr", &[]);
    w.empty("a:spLocks", &[("noGrp", "1")]);
    w.end("p:cNvSpPr");
    w.start("p:nvPr", &[]);
    w.empty("p:ph", ph);
    w.end("p:nvPr");
    w.end("p:nvSpPr");
}

/// The text of a master's or layout's placeholder shape.
enum PlaceholderText<'a> {
    /// No text body: a placeholder that holds no text, such as a notes
    /// page's slide image.
    None,
    /// An empty text body, in the language given, that adds nothing to
    /// what the placeholder inherits: a layout's placeholders, as
    /// PowerPoint writes them. Without one, PowerPoint sets a slide's text
    /// in its own defaults rather than the master's text styles (#1058).
    /// A title's may have a style of its own.
    Empty(&'a str, Option<Anchor>, Option<&'a LayoutTitle>),
    /// The prompt PowerPoint shows in an empty placeholder of a master,
    /// one paragraph per level from the first, with the text's anchor
    /// (`ctr`, `t`) and language. A body's prompt names each level of the
    /// master's body style, so that its levels are there to edit.
    Prompt {
        anchor: &'a str,
        lines: &'a [&'a str],
        language: &'a str,
    },
}

/// The prompts of a master's body placeholder, a line per level of its
/// text styles, as PowerPoint's own masters have them.
const BODY_PROMPT: [&str; 5] = [
    "Click to edit Master text styles",
    "Second level",
    "Third level",
    "Fourth level",
    "Fifth level",
];

/// A placeholder shape of a master or layout: its frame and its text.
fn write_placeholder_shape(
    w: &mut XmlWriter,
    id: u32,
    name: &str,
    ph: &[(&str, &str)],
    place: Option<(Frame, Option<crate::content::PictureShape>)>,
    text: PlaceholderText<'_>,
) {
    start_placeholder(w, id, name, ph);
    match place {
        Some((frame, shape)) => {
            w.start("p:spPr", &[]);
            write_xfrm(w, "a:xfrm", frame);
            crate::content::write_picture_shape(w, shape);
            w.end("p:spPr");
        }
        None => w.empty("p:spPr", &[]),
    }
    match text {
        PlaceholderText::None => {}
        PlaceholderText::Empty(language, anchor, title) => {
            w.start("p:txBody", &[]);
            let anchor: Vec<_> = Anchor::attr(anchor).into_iter().collect();
            w.empty("a:bodyPr", &anchor);
            match title {
                Some(title) => {
                    let align: Vec<_> = (title.align.iter())
                        .map(|align| ("algn", align.attr()))
                        .collect();
                    w.start("a:lstStyle", &[]);
                    // A nested list in a title has paragraphs of deeper levels.
                    for level in 1..=LEVELS {
                        let name = format!("a:lvl{level}pPr");
                        w.start(&name, &align);
                        if let Some(percent) = title.line_percent {
                            write_line_percent(w, percent);
                        }
                        write_run_props(w, "a:defRPr", None, &title.style);
                        w.end(&name);
                    }
                    w.end("a:lstStyle");
                }
                None => w.empty("a:lstStyle", &[]),
            }
            w.start("a:p", &[]);
            w.empty("a:endParaRPr", &[("lang", language)]);
            w.end("a:p");
            w.end("p:txBody");
        }
        PlaceholderText::Prompt {
            anchor,
            lines,
            language,
        } => {
            w.start("p:txBody", &[]);
            w.start("a:bodyPr", &[("vert", "horz"), ("anchor", anchor)]);
            w.empty("a:normAutofit", &[]);
            w.end("a:bodyPr");
            w.empty("a:lstStyle", &[]);
            for (level, line) in lines.iter().enumerate() {
                w.start("a:p", &[]);
                if level > 0 {
                    w.empty("a:pPr", &[("lvl", &level.to_string())]);
                }
                w.start("a:r", &[]);
                w.empty("a:rPr", &[("lang", language)]);
                w.text_element("a:t", &[], line);
                w.end("a:r");
                w.end("a:p");
            }
            w.end("p:txBody");
        }
    }
    w.end("p:sp");
}

/// The colour map that ties the theme's slots to text and background.
fn write_color_map(w: &mut XmlWriter) {
    w.empty(
        "p:clrMap",
        &[
            ("bg1", "lt1"),
            ("tx1", "dk1"),
            ("bg2", "lt2"),
            ("tx2", "dk2"),
            ("accent1", "accent1"),
            ("accent2", "accent2"),
            ("accent3", "accent3"),
            ("accent4", "accent4"),
            ("accent5", "accent5"),
            ("accent6", "accent6"),
            ("hlink", "hlink"),
            ("folHlink", "folHlink"),
        ],
    );
}

/// The width of the lines of [`LINES_STYLE`], in EMU: 1pt.
const STYLE_LINE: i64 = 12_700;

/// A side of a table style's cells: a line, or none.
fn write_table_line(w: &mut XmlWriter, side: &str, width: Option<i64>) {
    let side = format!("a:{side}");
    w.start(&side, &[]);
    match width {
        Some(width) => write_outline(
            w,
            Outline {
                color: Color::Scheme(ColorSlot::Dark1),
                width,
                dash: None,
            },
        ),
        None => {
            w.start("a:ln", &[]);
            w.empty("a:noFill", &[]);
            w.end("a:ln");
        }
    }
    w.end(&side);
}

/// The table styles part, with PowerPoint's default as the default: that of
/// `ruled` tables where the deck has one, else none of its own.
fn table_styles_xml(ruled: bool) -> Vec<u8> {
    let mut w = XmlWriter::new();
    let attrs = [("xmlns:a", ns::DRAWINGML), ("def", TABLE_STYLE)];
    if !ruled {
        w.empty("a:tblStyleLst", &attrs);
        return w.finish();
    }
    w.start("a:tblStyleLst", &attrs);
    let names = [("styleId", LINES_STYLE), ("styleName", "Light Style 1")];
    w.start("a:tblStyle", &names);
    w.start("a:wholeTbl", &[]);
    w.start("a:tcTxStyle", &[]);
    w.start("a:fontRef", &[("idx", "minor")]);
    w.empty("a:scrgbClr", &[("r", "0"), ("g", "0"), ("b", "0")]);
    w.end("a:fontRef");
    write_color(&mut w, Color::Scheme(ColorSlot::Dark1));
    w.end("a:tcTxStyle");
    w.start("a:tcStyle", &[]);
    w.start("a:tcBdr", &[]);
    let none = ["left", "right", "top", "bottom", "insideH", "insideV"];
    for side in none {
        let width = matches!(side, "top" | "bottom").then_some(STYLE_LINE);
        write_table_line(&mut w, side, width);
    }
    w.end("a:tcBdr");
    w.start("a:fill", &[]);
    w.empty("a:noFill", &[]);
    w.end("a:fill");
    w.end("a:tcStyle");
    w.end("a:wholeTbl");
    w.start("a:band1H", &[]);
    w.start("a:tcStyle", &[]);
    w.empty("a:tcBdr", &[]);
    w.start("a:fill", &[]);
    w.start("a:solidFill", &[]);
    w.start("a:schemeClr", &[("val", ColorSlot::Dark1.reference())]);
    w.empty("a:alpha", &[("val", "20000")]);
    w.end("a:schemeClr");
    w.end("a:solidFill");
    w.end("a:fill");
    w.end("a:tcStyle");
    w.end("a:band1H");
    w.start("a:firstRow", &[]);
    w.empty("a:tcTxStyle", &[("b", "on")]);
    w.start("a:tcStyle", &[]);
    w.start("a:tcBdr", &[]);
    write_table_line(&mut w, "bottom", Some(STYLE_LINE));
    w.end("a:tcBdr");
    w.end("a:tcStyle");
    w.end("a:firstRow");
    w.end("a:tblStyle");
    w.end("a:tblStyleLst");
    w.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layouts_compare_by_shared_boxes() {
        use std::collections::HashMap;
        let at = |x| Frame {
            x,
            y: 0,
            width: 10,
            height: 10,
        };
        let one: HashMap<&str, Frame> = [("title", at(0)), ("figure", at(20))].into();
        // A box that appears or leaves keeps the layout.
        let two: HashMap<&str, Frame> = [("title", at(0))].into();
        assert!(same_layout(&one, &two));
        assert!(same_layout(&two, &one));
        // A box that moves does not.
        let three: HashMap<&str, Frame> = [("title", at(0)), ("figure", at(30))].into();
        assert!(!same_layout(&one, &three));
    }

    #[test]
    fn fits_pictures() {
        let picture = DeckPicture {
            image: Image::Png(Vec::new()),
            width: 200,
            height: 100,
            alt: String::new(),
            provenance: ProvenanceId(0),
            clip: None,
            camera: false,
        };
        let area = Frame {
            x: 0,
            y: 0,
            width: 100,
            height: 100,
        };
        assert_eq!(
            fit(&picture, area),
            Frame {
                x: 0,
                y: 25,
                width: 100,
                height: 50
            }
        );
    }
}
