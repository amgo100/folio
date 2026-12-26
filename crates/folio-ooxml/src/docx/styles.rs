//! `styles.xml` (SPEC §11.2): the document's defaults (`docDefaults`), its
//! paragraph styles, and the formatting that runs, paragraphs and styles
//! share.
//!
//! A style is named by its id. The writer always writes `Normal` and the
//! default paragraph font; a built-in style ([`BuiltinStyle`]) that a
//! paragraph names but [`super::Docx::styles`] does not define is written
//! with Word's defaults for it, in the theme's fonts. A style is a
//! paragraph style or a character style ([`StyleKind`]), which a run names
//! through [`RunFormat::style`]. Grouping paragraphs and runs into styles
//! by their export names and computed styles is the caller's.

use crate::ns;
use crate::theme::{ColorSlot, Rgb};
use crate::xml::XmlWriter;

use super::tables::LineStyle;

/// A font a run is set in: a theme font, which a theme change in Word
/// restyles, or a family by name.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum FontRef {
    /// The theme's heading font.
    Major,
    /// The theme's body font.
    Minor,
    /// A family by name.
    Family(String),
}

/// A colour: one of the theme's slots, which a theme change in Word
/// restyles, written with its colour as Word expects, or a colour alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Color {
    /// A colour.
    Rgb(Rgb),
    /// A theme slot, and its colour.
    Scheme(ColorSlot, Rgb),
}

/// A run raised or lowered as Word's superscript or subscript.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VertAlign {
    /// Superscript.
    Superscript,
    /// Subscript.
    Subscript,
}

/// The formatting of text: each field `None` where it says nothing, so
/// that what is said can be merged and compared.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct RunFormat {
    /// The id of the character style the run is in, written first: what
    /// the rest says is direct formatting over it. Not formatting of its
    /// own, so a style's own `RunFormat` leaves it `None`.
    pub style: Option<String>,
    /// The font.
    pub font: Option<FontRef>,
    /// The size, in half-points (`22` is 11pt).
    pub size: Option<u32>,
    /// The colour.
    pub color: Option<Color>,
    /// Bold.
    pub bold: Option<bool>,
    /// Italic.
    pub italic: Option<bool>,
    /// Superscript or subscript.
    pub vert: Option<VertAlign>,
    /// The fill behind the text (`w:shd`): the background of the inline
    /// element's box it is in (SPEC §7.2).
    pub shading: Option<Rgb>,
    /// All capitals (`w:caps`): the text as written, shown in capitals.
    pub caps: Option<bool>,
    /// Space added after every character, in twentieths of a point
    /// (`w:spacing`): negative for text set tighter.
    pub tracking: Option<i32>,
    /// How far what the run holds is raised above the baseline, in
    /// half-points (`w:position`), or lowered where negative: a picture in
    /// its line (SPEC §7.1, D-965-4). Word lowers a picture by its own
    /// height at most.
    pub position: Option<i32>,
    /// The border around the text (`w:bdr`), with the space between it and
    /// the text in points: the border of the inline element's box it is
    /// in, or of a piece of page furniture (D-1331-1). Word draws one
    /// around consecutive runs that have the same.
    pub border: Option<FrameSide>,
}

impl RunFormat {
    /// Whether it says nothing.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// `self` where it says something, else `base`.
    pub fn or(&self, base: &Self) -> Self {
        Self {
            style: self.style.clone().or_else(|| base.style.clone()),
            font: self.font.clone().or_else(|| base.font.clone()),
            size: self.size.or(base.size),
            color: self.color.or(base.color),
            bold: self.bold.or(base.bold),
            italic: self.italic.or(base.italic),
            vert: self.vert.or(base.vert),
            shading: self.shading.or(base.shading),
            border: self.border.or(base.border),
            caps: self.caps.or(base.caps),
            tracking: self.tracking.or(base.tracking),
            position: self.position.or(base.position),
        }
    }

    /// What `self` and `other` say alike.
    pub(crate) fn common(&self, other: &Self) -> Self {
        fn alike<T: PartialEq + Clone>(one: &Option<T>, other: &Option<T>) -> Option<T> {
            one.clone().filter(|_| one == other)
        }
        Self {
            style: alike(&self.style, &other.style),
            font: alike(&self.font, &other.font),
            size: alike(&self.size, &other.size),
            color: alike(&self.color, &other.color),
            bold: alike(&self.bold, &other.bold),
            italic: alike(&self.italic, &other.italic),
            vert: alike(&self.vert, &other.vert),
            shading: alike(&self.shading, &other.shading),
            border: alike(&self.border, &other.border),
            caps: alike(&self.caps, &other.caps),
            tracking: alike(&self.tracking, &other.tracking),
            position: alike(&self.position, &other.position),
        }
    }

    /// What `self` says that differs from `base`, which is what text in
    /// `self`'s format says beyond a style of `base`'s. A bold or italic
    /// that `base` does not set is taken as off.
    pub fn beyond(&self, base: &Self) -> Self {
        fn differs<T: PartialEq + Clone>(mine: &Option<T>, base: &Option<T>) -> Option<T> {
            match (mine, base) {
                (Some(m), Some(b)) if m == b => None,
                _ => mine.clone(),
            }
        }
        let flag = |mine: Option<bool>, base: Option<bool>| {
            (mine.is_some() && mine.unwrap_or(false) != base.unwrap_or(false))
                .then_some(mine)
                .flatten()
        };
        Self {
            style: differs(&self.style, &base.style),
            font: differs(&self.font, &base.font),
            size: differs(&self.size, &base.size),
            color: differs(&self.color, &base.color),
            bold: flag(self.bold, base.bold),
            italic: flag(self.italic, base.italic),
            vert: differs(&self.vert, &base.vert),
            shading: differs(&self.shading, &base.shading),
            border: differs(&self.border, &base.border),
            caps: flag(self.caps, base.caps),
            tracking: differs(&self.tracking, &base.tracking),
            position: differs(&self.position, &base.position),
        }
    }

    /// The names of the properties it sets, as stylesheets write them, for
    /// the export report: the character style it names is none.
    pub fn properties(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.font.is_some() {
            out.push("font");
        }
        if self.size.is_some() {
            out.push("font-size");
        }
        if self.color.is_some() {
            out.push("color");
        }
        if self.bold.is_some() {
            out.push("font-weight");
        }
        if self.italic.is_some() {
            out.push("font-style");
        }
        if self.vert.is_some() {
            out.push("baseline-shift");
        }
        if self.border.is_some() {
            out.push("border");
        }
        if self.shading.is_some() {
            out.push("background");
        }
        if self.caps.is_some() {
            out.push("text-transform");
        }
        if self.tracking.is_some() {
            out.push("tracking");
        }
        if self.position.is_some() {
            out.push("align-point");
        }
        out
    }

    /// Writes `w:rPr` with what it says, and `language` where given;
    /// nothing when both are empty.
    pub(crate) fn write(&self, w: &mut XmlWriter, language: Option<&str>) {
        if self.is_empty() && language.is_none() {
            return;
        }
        w.start("w:rPr", &[]);
        // In the order of CT_RPr.
        if let Some(style) = &self.style {
            w.empty("w:rStyle", &[("w:val", style)]);
        }
        match &self.font {
            Some(FontRef::Major) => theme_fonts(w, "major"),
            Some(FontRef::Minor) => theme_fonts(w, "minor"),
            Some(FontRef::Family(family)) => w.empty(
                "w:rFonts",
                &[
                    ("w:ascii", family),
                    ("w:hAnsi", family),
                    ("w:eastAsia", family),
                    ("w:cs", family),
                ],
            ),
            None => {}
        }
        if let Some(bold) = self.bold {
            on_off(w, "w:b", bold);
            on_off(w, "w:bCs", bold);
        }
        if let Some(italic) = self.italic {
            on_off(w, "w:i", italic);
            on_off(w, "w:iCs", italic);
        }
        if let Some(caps) = self.caps {
            on_off(w, "w:caps", caps);
        }
        match self.color {
            Some(Color::Rgb(rgb)) => w.empty("w:color", &[("w:val", &rgb.hex())]),
            Some(Color::Scheme(slot, rgb)) => w.empty(
                "w:color",
                &[("w:val", &rgb.hex()), ("w:themeColor", theme_color(slot))],
            ),
            None => {}
        }
        if let Some(tracking) = self.tracking {
            w.empty("w:spacing", &[("w:val", &tracking.to_string())]);
        }
        if let Some(position) = self.position {
            w.empty("w:position", &[("w:val", &position.to_string())]);
        }
        if let Some(size) = self.size {
            let size = size.to_string();
            w.empty("w:sz", &[("w:val", &size)]);
            w.empty("w:szCs", &[("w:val", &size)]);
        }
        if let Some(side) = self.border {
            let width = side.border.width.clamp(2, 96).to_string();
            let space = side.space.min(31).to_string();
            w.empty(
                "w:bdr",
                &[
                    ("w:val", side.border.style.val()),
                    ("w:sz", &width),
                    ("w:space", &space),
                    ("w:color", &side.border.color.hex()),
                ],
            );
        }
        if let Some(fill) = self.shading {
            w.empty(
                "w:shd",
                &[
                    ("w:val", "clear"),
                    ("w:color", "auto"),
                    ("w:fill", &fill.hex()),
                ],
            );
        }
        match self.vert {
            Some(VertAlign::Superscript) => w.empty("w:vertAlign", &[("w:val", "superscript")]),
            Some(VertAlign::Subscript) => w.empty("w:vertAlign", &[("w:val", "subscript")]),
            None => {}
        }
        if let Some(language) = language {
            w.empty("w:lang", &[("w:val", language)]);
        }
        w.end("w:rPr");
    }
}

fn theme_fonts(w: &mut XmlWriter, slot: &str) {
    w.empty(
        "w:rFonts",
        &[
            ("w:asciiTheme", &format!("{slot}HAnsi")),
            ("w:hAnsiTheme", &format!("{slot}HAnsi")),
            ("w:eastAsiaTheme", &format!("{slot}EastAsia")),
            ("w:cstheme", &format!("{slot}Bidi")),
        ],
    );
}

fn on_off(w: &mut XmlWriter, name: &str, on: bool) {
    match on {
        true => w.empty(name, &[]),
        false => w.empty(name, &[("w:val", "0")]),
    }
}

/// A theme slot's name in WordprocessingML (`ST_ThemeColor`).
fn theme_color(slot: ColorSlot) -> &'static str {
    match slot {
        ColorSlot::Dark1 => "dark1",
        ColorSlot::Light1 => "light1",
        ColorSlot::Dark2 => "dark2",
        ColorSlot::Light2 => "light2",
        ColorSlot::Accent1 => "accent1",
        ColorSlot::Accent2 => "accent2",
        ColorSlot::Accent3 => "accent3",
        ColorSlot::Accent4 => "accent4",
        ColorSlot::Accent5 => "accent5",
        ColorSlot::Accent6 => "accent6",
        ColorSlot::Hyperlink => "hyperlink",
        ColorSlot::FollowedHyperlink => "followedHyperlink",
    }
}

/// How a paragraph's lines are aligned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Align {
    /// At the start of the line.
    Start,
    /// Centred.
    Center,
    /// At the end of the line.
    End,
    /// Justified.
    Justify,
}

/// A line drawn on a side of a paragraph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Border {
    /// Its width, in eighths of a point (2 to 96).
    pub width: u32,
    /// Its colour.
    pub color: Rgb,
    /// Its style.
    pub style: LineStyle,
}

/// A side of a paragraph's frame: its border and the space between it and
/// the text.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub struct FrameSide {
    /// The border.
    pub border: Border,
    /// The space between the border and the text, in points (0 to 31).
    pub space: u32,
}

/// A line below a paragraph, such as an answer line's (SPEC §6.3). Word
/// draws it between paragraphs that say the same of it too.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub struct Rule {
    /// The line.
    pub border: Border,
    /// The space between the text and the line, in points (0 to 31), which
    /// Word adds to the paragraph's height, whatever its line spacing says.
    pub space: u32,
    /// The space on both sides of the line between two paragraphs that say
    /// the same. Two that differ in it alone have each a line of its own,
    /// with [`Self::space`] above it and none below.
    pub between: u32,
}

impl Rule {
    /// A line right below the text.
    pub const fn new(border: Border) -> Self {
        Self {
            border,
            space: 0,
            between: 0,
        }
    }
}

/// The borders around a paragraph, side by side: Word draws one frame
/// around consecutive paragraphs that have the same (SPEC §5.3). A side
/// that is `None` has no border, so a frame with no sides says that a
/// paragraph has none, as a style based on a framed one does.
#[derive(Debug, Copy, Clone, Default, PartialEq, Eq, Hash)]
pub struct ParagraphBorders {
    /// Above.
    pub top: Option<FrameSide>,
    /// At the start.
    pub left: Option<FrameSide>,
    /// Below.
    pub bottom: Option<FrameSide>,
    /// At the end.
    pub right: Option<FrameSide>,
    /// Whether shapes behind the text draw the frame, whose sides then only
    /// say how far it stands from the text: they indent the paragraph and
    /// none is written.
    pub behind: bool,
    /// Whether such a frame's top is written after all, as a line its
    /// colour hides: Word keeps it at the top of a page, where it drops the
    /// space before a paragraph.
    pub held_top: bool,
    /// How far below the top edge of such a frame its first paragraph
    /// starts, below its space before, in twentieths of a point.
    pub below_top: u32,
    /// Whether its sides stand closer to the text than the paragraph's
    /// indents make room for ([`Self::in_cell`]).
    pub drawn_in: bool,
}

/// How much closer to the text the sides of a frame in a table's cell are
/// written, in points: Word draws them 1.5pt further out than their space
/// and width say, and a cell cuts off what is drawn past its edge (#1884).
const DRAWN_IN: u32 = 2;

impl ParagraphBorders {
    /// The same frame in a table's cell: its sides 2pt closer to
    /// the text, which stays where it is, so that Word draws them inside
    /// the cell. A frame that shapes draw, or without sides, is as it was.
    pub fn in_cell(self) -> Self {
        if self.behind || self.drawn_in || (self.left.is_none() && self.right.is_none()) {
            return self;
        }
        let most = self.most_space();
        let closer = |side: FrameSide| FrameSide {
            space: side.space.min(most).saturating_sub(DRAWN_IN),
            ..side
        };
        Self {
            left: self.left.map(closer),
            right: self.right.map(closer),
            drawn_in: true,
            ..self
        }
    }

    /// The most space between a side and the text, in points: what Word
    /// sets, or any where shapes draw the frame.
    pub fn most_space(&self) -> u32 {
        match self.behind {
            true => 1584,
            false => 31,
        }
    }

    /// How far a side stands out from the text, in twentieths of a point.
    fn side(&self, side: Option<FrameSide>) -> i32 {
        side.map_or(0, |s| {
            let width = s.border.width.clamp(2, 96);
            // Eighths of a point in twentieths, rounded.
            (s.space.min(self.most_space()) * 20 + (width * 5).div_ceil(2)) as i32
        })
    }

    /// Writes the top of a frame that shapes draw as the thinnest line,
    /// inside its border ([`Self::held_top`]), and returns how far below the
    /// frame's edge that is, in twentieths of a point; `None` where Word sets
    /// no line that far from the text.
    pub fn hold_top(&mut self) -> Option<u32> {
        let whole = self.side(self.top) as u32;
        let most = self.most_space();
        let top = self.top.as_mut().filter(|_| self.behind)?;
        // Half a point below the frame's own border, which it would hide.
        let above = (top.border.width.clamp(2, 96) * 5).div_ceil(2) + 10;
        let space = (whole.saturating_sub(above + 5) + 10) / 20;
        if space > most.min(31) {
            return None;
        }
        top.border.width = 2;
        top.border.style = LineStyle::Single;
        top.space = space;
        self.held_top = true;
        Some(above)
    }

    /// How far its sides stand out from the text above and below, as
    /// [`Self::inset`] says of the others.
    pub fn height(&self) -> (i32, i32) {
        (self.side(self.top), self.side(self.bottom))
    }

    /// How far its sides stand out from the text at the start and the
    /// end, in twentieths of a point: each side's space and width, as
    /// they are written ([`ParagraphFormat`]'s `w:pBdr`). A framed
    /// paragraph is indented by them, so that its frame stands inside the
    /// column as Folio's box does (#1100), and in a cell by what its sides
    /// are drawn in too ([`Self::in_cell`]).
    pub fn inset(&self) -> (i32, i32) {
        let across = |side: Option<FrameSide>| match side {
            Some(_) if self.drawn_in => self.side(side) + DRAWN_IN as i32 * 20,
            _ => self.side(side),
        };
        (across(self.left), across(self.right))
    }
}

/// The height of a paragraph's lines, as a style gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LineHeight {
    /// At least this high, in twentieths of a point: a line whose text or
    /// objects need more is as tall as they need, as Folio's lines are.
    /// Word sets what a line has beyond them above its text, and above a
    /// frame's first line outside the frame.
    AtLeast(u32),
    /// This many 240ths of the font's single spacing: Word sets what that
    /// has beyond the text below it, inside a frame.
    Multiple(u32),
    /// Exactly this high, in twentieths of a point, whatever stands on them:
    /// Word sets the baseline four fifths down, in every font, and cuts off
    /// what reaches out of the line.
    Exact(u32),
}

/// The tab stops of a header that reaches past the text, in twentieths of a
/// point from the start of the text (D-2051-2).
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct HeaderStops {
    /// A centred stop at its middle.
    pub center: Option<i32>,
    /// The stops of its style that it does not take.
    pub cleared: Vec<i32>,
}

/// The formatting of a paragraph: each field `None` (or `false`) where it
/// says nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct ParagraphFormat {
    /// Kept on the page of the next paragraph, or explicitly not, as a
    /// style based on one that keeps it says.
    pub keep_next: Option<bool>,
    /// Its lines kept on one page, or explicitly not.
    pub keep_lines: Option<bool>,
    /// Starts a page, or explicitly not, as a style based on one that
    /// starts a page says.
    pub page_break_before: Option<bool>,
    /// Space above, in twentieths of a point.
    pub space_before: Option<u32>,
    /// Space below, in twentieths of a point.
    pub space_after: Option<u32>,
    /// The height of every line, in twentieths of a point: exactly that
    /// high, as ruled answer lines are.
    pub line_exact: Option<u32>,
    /// The height of every line, unless it needs more.
    /// [`Self::line_exact`] wins where both are set.
    pub line: Option<LineHeight>,
    /// The indent from the start, in twentieths of a point. A frame's
    /// sides ([`Self::borders`]) indent the paragraph further when it is
    /// written, by their space and width, so that the frame stands inside
    /// the column as Folio's box does.
    pub indent_start: Option<i32>,
    /// The indent from the end, in twentieths of a point: a block that
    /// `width` makes narrower than its column (SPEC §7.2), its frame's
    /// side indenting it further as at the start.
    pub indent_end: Option<i32>,
    /// How far the first line hangs back from the indent, in twentieths of
    /// a point, as a list item's does to leave room for its label.
    pub hanging: Option<i32>,
    /// How much further in the first line starts than the others, or
    /// further out where negative, in twentieths of a point.
    /// [`Self::hanging`] wins where both are set.
    pub first_line: Option<i32>,
    /// A tab stop for a label that starts with a tab, in twentieths of a
    /// point from the start of the first line: Word measures a tab in a
    /// label from there, not from the margin as it does others (#1741,
    /// `tests/office`), so a frame's side does not move it.
    pub label_tab: Option<i32>,
    /// A tab stop for text that starts with a tab, in twentieths of a point
    /// from where [`Self::indent_start`] counts, a frame's side moving it
    /// as it moves the indent.
    pub text_tab: Option<i32>,
    /// Alignment.
    pub align: Option<Align>,
    /// A line below, such as an answer line's; a frame's bottom side,
    /// where it has one, is drawn instead.
    pub border_bottom: Option<Rule>,
    /// Its frame: borders on its sides, which a block's `border` and
    /// `padding` give.
    pub borders: Option<ParagraphBorders>,
    /// The frame of the style it is based on, where [`Self::borders`]
    /// changes it: only the sides that differ are written, so that
    /// restyling the others there reaches it.
    pub borders_base: Option<Box<ParagraphBorders>>,
    /// The fill behind it, which a block's `background` gives, or
    /// explicitly none.
    pub shading: Option<Option<Rgb>>,
    /// A right-aligned tab stop at this distance from the start, in
    /// twentieths of a point, for text set flush with the end of the line
    /// (a block trailer, SPEC §5.2).
    pub end_tab: Option<u32>,
    /// The tab stops beside [`ParagraphFormat::end_tab`] of a header that
    /// reaches past the text.
    pub header_stops: Option<Box<HeaderStops>>,
    /// Dot leaders before [`ParagraphFormat::end_tab`], as Word's
    /// contents entries have before their page numbers.
    pub end_tab_dots: bool,
    /// How far past the end of its lines, in twentieths of a point, text
    /// after the tab reaches that hangs in the margin (`trailer-position:
    /// margin`, SPEC §5.1): a negative right indent, which lets the tab
    /// stop at [`ParagraphFormat::end_tab`] stand there.
    pub overhang: Option<u32>,
    /// The outline level, from 0, that makes a heading show in Word's
    /// navigation pane; 9 is body text, which a style based on a heading's
    /// says.
    pub outline_level: Option<u8>,
    /// The list instance and level it is an item of (SPEC §11.2), which
    /// Word numbers.
    pub numbering: Option<super::numbering::NumRef>,
    /// Whether Word's automatic hyphenation, where the document turns it
    /// on, hyphenates it: off is `w:suppressAutoHyphens`.
    pub hyphenate: Option<bool>,
    /// Whether the space between it and a paragraph of the same style is
    /// left out (`w:contextualSpacing`), as between the items of a list.
    pub contextual: Option<bool>,
}

impl ParagraphFormat {
    /// Whether it says nothing.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The names of the properties it sets, as stylesheets write them, for
    /// the export report.
    pub fn properties(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        let flags = [
            (self.keep_next.is_some(), "keep-with-next"),
            (self.keep_lines.is_some(), "keep-together"),
            (self.page_break_before.is_some(), "break-before"),
            (self.space_before.is_some(), "space-before"),
            (self.space_after.is_some(), "space-after"),
            (self.line_exact.is_some() || self.line.is_some(), "leading"),
            (
                self.indent_start.is_some() || self.hanging.is_some(),
                "padding-start",
            ),
            (self.first_line.is_some(), "indent"),
            (self.indent_end.is_some(), "width"),
            (self.align.is_some(), "align"),
            (self.border_bottom.is_some(), "border-bottom"),
            (self.borders.is_some(), "border"),
            (self.shading.is_some(), "background"),
            (self.end_tab.is_some(), "align-end"),
            (self.overhang.is_some(), "trailer-position"),
            (self.numbering.is_some(), "numbering"),
            (self.hyphenate.is_some(), "hyphenate"),
            (self.contextual.is_some(), "space-after"),
        ];
        for (set, name) in flags {
            if set {
                out.push(name);
            }
        }
        out
    }

    /// Writes what it says, after `w:pStyle`, in the order of CT_PPr, into
    /// an open `w:pPr`.
    pub(crate) fn write_inner(&self, w: &mut XmlWriter) {
        if let Some(keep) = self.keep_next {
            on_off(w, "w:keepNext", keep);
        }
        if let Some(keep) = self.keep_lines {
            on_off(w, "w:keepLines", keep);
        }
        if let Some(start) = self.page_break_before {
            on_off(w, "w:pageBreakBefore", start);
        }
        if let Some(numbering) = self.numbering {
            numbering.write(w);
        }
        // The sides written: none of a frame that shapes draw.
        let written = |borders: &ParagraphBorders| match borders.behind {
            true => ParagraphBorders {
                top: borders.top.filter(|_| borders.held_top),
                ..ParagraphBorders::default()
            },
            false => *borders,
        };
        let unchanged = match (&self.borders, &self.borders_base) {
            (Some(borders), Some(base)) => written(borders) == written(base),
            _ => false,
        };
        if self.borders.is_some() && !unchanged || self.border_bottom.is_some() {
            let frame = self.borders.as_ref().map(written).unwrap_or_default();
            let rule = self.border_bottom;
            let bottom = frame.bottom.or(rule.map(|rule| FrameSide {
                border: rule.border,
                space: rule.space,
            }));
            // A frame says each side, a side without a border as none; a
            // rule alone says only its own.
            let framed = self.borders.is_some();
            let base = self.borders_base.as_deref().filter(|_| framed).map(written);
            w.start("w:pBdr", &[]);
            for (name, side, base) in [
                ("w:top", frame.top, base.map(|b| b.top)),
                ("w:left", frame.left, base.map(|b| b.left)),
                ("w:bottom", bottom, base.map(|b| b.bottom)),
                ("w:right", frame.right, base.map(|b| b.right)),
            ] {
                if base == Some(side) {
                    continue;
                }
                match side {
                    Some(side) => w.empty(
                        name,
                        &[
                            ("w:val", side.border.style.val()),
                            ("w:sz", &side.border.width.clamp(2, 96).to_string()),
                            ("w:space", &side.space.min(31).to_string()),
                            ("w:color", &side.border.color.hex()),
                        ],
                    ),
                    None if framed => w.empty(name, &[("w:val", "nil")]),
                    None => {}
                }
            }
            // A rule alone is drawn between paragraphs of the same rule
            // too: Word draws the borders of consecutive paragraphs that
            // have the same ones once around them all, so ruled lines
            // would otherwise show their last rule only.
            if let (false, Some(rule)) = (framed, rule) {
                w.empty(
                    "w:between",
                    &[
                        ("w:val", rule.border.style.val()),
                        ("w:sz", &rule.border.width.clamp(2, 96).to_string()),
                        ("w:space", &rule.between.min(31).to_string()),
                        ("w:color", &rule.border.color.hex()),
                    ],
                );
            }
            w.end("w:pBdr");
        }
        if let Some(fill) = self.shading {
            let fill = fill.map_or_else(|| "auto".to_owned(), |c| c.hex());
            w.empty(
                "w:shd",
                &[("w:val", "clear"), ("w:color", "auto"), ("w:fill", &fill)],
            );
        }
        if self.end_tab.is_some()
            || self.label_tab.is_some()
            || self.text_tab.is_some()
            || self.header_stops.is_some()
        {
            w.start("w:tabs", &[]);
            let stops = self.header_stops.as_deref();
            for at in stops.into_iter().flat_map(|stops| &stops.cleared) {
                w.empty("w:tab", &[("w:val", "clear"), ("w:pos", &at.to_string())]);
            }
            if let Some(at) = self.label_tab {
                w.empty("w:tab", &[("w:val", "left"), ("w:pos", &at.to_string())]);
            }
            if let Some(at) = self.text_tab {
                let at = at + self.borders.map_or(0, |b| b.inset().0);
                w.empty("w:tab", &[("w:val", "left"), ("w:pos", &at.to_string())]);
            }
            if let Some(at) = stops.and_then(|stops| stops.center) {
                w.empty("w:tab", &[("w:val", "center"), ("w:pos", &at.to_string())]);
            }
            if let Some(at) = self.end_tab {
                let at = at.to_string();
                let mut attrs = vec![("w:val", "right")];
                if self.end_tab_dots {
                    attrs.push(("w:leader", "dot"));
                }
                attrs.push(("w:pos", &at));
                w.empty("w:tab", &attrs);
            }
            w.end("w:tabs");
        }
        if let Some(hyphenate) = self.hyphenate {
            on_off(w, "w:suppressAutoHyphens", !hyphenate);
        }
        let line = match (self.line_exact, self.line) {
            (Some(line), _) => Some((line.to_string(), "exact")),
            (None, Some(LineHeight::AtLeast(line))) => Some((line.to_string(), "atLeast")),
            (None, Some(LineHeight::Multiple(line))) => Some((line.to_string(), "auto")),
            (None, Some(LineHeight::Exact(line))) => Some((line.to_string(), "exact")),
            (None, None) => None,
        };
        if self.space_before.is_some() || self.space_after.is_some() || line.is_some() {
            let before = self.space_before.map(|v| v.to_string());
            let after = self.space_after.map(|v| v.to_string());
            let mut attrs: Vec<(&str, &str)> = Vec::new();
            if let Some(before) = &before {
                attrs.push(("w:before", before));
            }
            if let Some(after) = &after {
                attrs.push(("w:after", after));
            }
            if let Some((line, rule)) = &line {
                attrs.push(("w:line", line));
                attrs.push(("w:lineRule", rule));
            }
            w.empty("w:spacing", &attrs);
        }
        // Word draws a frame's sides outside the indents, `space` and the
        // border's width from the text; Folio's box ends at the edge of
        // its column, its text inside the border and padding. A framed
        // paragraph is indented by each side's, so that its frame stands
        // where Folio's box does (#1100); one whose frame has no sides,
        // as a style based on a framed one says, by none.
        let (start, end) = match self.borders {
            Some(borders) => {
                let (left, right) = borders.inset();
                (
                    Some(self.indent_start.unwrap_or(0) + left),
                    Some(self.indent_end.unwrap_or(0) + right),
                )
            }
            None => (self.indent_start, self.indent_end),
        };
        let end = match self.overhang {
            Some(over) => Some(end.unwrap_or(0) - over.min(31_680) as i32),
            None => end,
        };
        // Word takes a first line further in and one that hangs as one
        // setting: the paragraph's stands in for its style's.
        let first = match (self.hanging, self.first_line) {
            (Some(hanging), _) => Some(("w:hanging", hanging.to_string())),
            (None, Some(first)) if first < 0 => Some(("w:hanging", (-first).to_string())),
            (None, first) => first.map(|v| ("w:firstLine", v.to_string())),
        };
        if start.is_some() || end.is_some() || first.is_some() {
            let left = start.map(|v| v.to_string());
            let right = end.map(|v| v.to_string());
            let mut attrs: Vec<(&str, &str)> = Vec::new();
            if let Some(left) = &left {
                attrs.push(("w:left", left));
            }
            if let Some(right) = &right {
                attrs.push(("w:right", right));
            }
            if let Some((name, first)) = &first {
                attrs.push((name, first));
            }
            w.empty("w:ind", &attrs);
        }
        if let Some(contextual) = self.contextual {
            on_off(w, "w:contextualSpacing", contextual);
        }
        if let Some(align) = self.align {
            let value = match align {
                Align::Start => "left",
                Align::Center => "center",
                Align::End => "right",
                Align::Justify => "both",
            };
            w.empty("w:jc", &[("w:val", value)]);
        }
        if let Some(level) = self.outline_level {
            w.empty("w:outlineLvl", &[("w:val", &level.min(9).to_string())]);
        }
    }
}

/// Word's built-in paragraph styles that a paragraph can name without
/// defining them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum BuiltinStyle {
    /// Body text (`Normal`).
    #[default]
    Normal,
    /// The document's title (`Title`), in the theme's heading font.
    Title,
    /// A heading of a level from 1 to 9 (`Heading1` … `Heading9`), in the
    /// theme's heading font.
    Heading(u8),
    /// The text of a footnote (`FootnoteText`).
    FootnoteText,
    /// An entry of a table of contents of a level from 1 to 9 (`TOC1` …
    /// `TOC9`), which a `TOC` field's entries take (SPEC §11.2).
    Toc(u8),
    /// An entry of a table of figures (`TableofFigures`), which the
    /// entries of a `TOC \c` field take.
    TableOfFigures,
}

impl BuiltinStyle {
    /// The style's id, which paragraphs name it by.
    pub fn id(self) -> String {
        match self {
            Self::Normal => "Normal".into(),
            Self::Title => "Title".into(),
            Self::Heading(level) => format!("Heading{}", level.clamp(1, 9)),
            Self::FootnoteText => "FootnoteText".into(),
            Self::Toc(level) => format!("TOC{}", level.clamp(1, 9)),
            Self::TableOfFigures => "TableofFigures".into(),
        }
    }

    /// The style's name, as Word knows it (`heading 1`), which Word
    /// localises and its navigation pane reads.
    pub fn name(self) -> String {
        match self {
            Self::Normal => "Normal".into(),
            Self::Title => "Title".into(),
            Self::Heading(level) => format!("heading {}", level.clamp(1, 9)),
            Self::FootnoteText => "footnote text".into(),
            Self::Toc(level) => format!("toc {}", level.clamp(1, 9)),
            Self::TableOfFigures => "table of figures".into(),
        }
    }

    /// The style's name as Word shows it in English (`Heading 1`), which
    /// the names of styles made from it start with (`Heading 1 2`).
    pub fn display_name(self) -> String {
        match self {
            Self::Normal => "Normal".into(),
            Self::Title => "Title".into(),
            Self::Heading(level) => format!("Heading {}", level.clamp(1, 9)),
            Self::FootnoteText => "Footnote Text".into(),
            Self::Toc(level) => format!("TOC {}", level.clamp(1, 9)),
            Self::TableOfFigures => "Table of Figures".into(),
        }
    }

    /// The built-in style an id names.
    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "Normal" => Some(Self::Normal),
            "Title" => Some(Self::Title),
            "FootnoteText" => Some(Self::FootnoteText),
            "TableofFigures" => Some(Self::TableOfFigures),
            _ => {
                let (make, level): (fn(u8) -> Self, &str) = match id.strip_prefix("Heading") {
                    Some(level) => (Self::Heading, level),
                    None => (Self::Toc, id.strip_prefix("TOC")?),
                };
                let level: u8 = level.parse().ok()?;
                (1..=9).contains(&level).then(|| make(level))
            }
        }
    }

    /// The style as Word defines it, in the theme's fonts.
    pub fn style(self) -> ParagraphStyle {
        let mut style = ParagraphStyle::new(&self.id(), &self.name());
        match self {
            Self::Normal => {}
            Self::Title => {
                style.run.font = Some(FontRef::Major);
                style.run.size = Some(56);
                style.paragraph.keep_next = Some(true);
            }
            Self::Heading(level) => {
                let level = level.clamp(1, 9);
                style.run.font = Some(FontRef::Major);
                style.run.size = Some(match level {
                    1 => 32,
                    2 => 26,
                    _ => 24,
                });
                style.paragraph.keep_next = Some(true);
                style.paragraph.outline_level = Some(level - 1);
            }
            Self::FootnoteText => style.run.size = Some(20),
            // Word's own: each level indented 11pt more than the one
            // above, 5pt after each entry.
            Self::Toc(level) => {
                let level = level.clamp(1, 9);
                style.paragraph.space_after = Some(100);
                if level > 1 {
                    style.paragraph.indent_start = Some(220 * i32::from(level - 1));
                }
            }
            Self::TableOfFigures => style.paragraph.space_after = Some(0),
        }
        style
    }
}

/// What a style styles.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum StyleKind {
    /// Paragraphs, which name it in `w:pStyle`.
    #[default]
    Paragraph,
    /// Runs, which name it in `w:rStyle`: it holds text formatting only.
    Character,
}

/// A paragraph style, or with [`StyleKind::Character`] a character style.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ParagraphStyle {
    /// Its id, which paragraphs or runs name it by: letters and digits.
    pub id: String,
    /// Its name, which Word shows.
    pub name: String,
    /// Whether it styles paragraphs or runs.
    pub kind: StyleKind,
    /// The style it is based on: `Normal` where `None` for a paragraph
    /// style, the default paragraph font for a character style.
    pub based_on: Option<String>,
    /// The id of the style it is linked to (`w:link`), which names it
    /// back: a paragraph style and a character style that Word keeps in
    /// one look, as its own `Heading 1` and `Heading 1 Char`.
    pub link: Option<String>,
    /// The id of the style of the paragraph after one of it (`w:next`),
    /// which Enter gives; `None` for the usual one ([`next_style`]).
    pub next: Option<String>,
    /// Its paragraph formatting; none for a character style.
    pub paragraph: ParagraphFormat,
    /// Its text formatting.
    pub run: RunFormat,
}

impl ParagraphStyle {
    /// A paragraph style based on `Normal` that formats nothing.
    pub fn new(id: &str, name: &str) -> Self {
        Self {
            id: id.to_owned(),
            name: name.to_owned(),
            kind: StyleKind::Paragraph,
            based_on: None,
            link: None,
            next: None,
            paragraph: ParagraphFormat::default(),
            run: RunFormat::default(),
        }
    }

    /// A character style based on the default paragraph font that formats
    /// nothing.
    pub fn character(id: &str, name: &str) -> Self {
        Self {
            kind: StyleKind::Character,
            ..Self::new(id, name)
        }
    }
}

/// A style id from a name: its ASCII letters and digits, as Word makes
/// ids (`Question 2` gives `Question2`), or `Style` where it has none.
pub fn style_id(name: &str) -> String {
    let id: String = name.chars().filter(char::is_ascii_alphanumeric).collect();
    match id.is_empty() {
        true => "Style".into(),
        false => id,
    }
}

/// The document's defaults (`docDefaults`): the formatting of text and
/// paragraphs that no style changes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Defaults {
    /// Text.
    pub run: RunFormat,
    /// Paragraphs.
    pub paragraph: ParagraphFormat,
}

impl Default for Defaults {
    /// The theme's body font at 11pt, with no space between paragraphs.
    fn default() -> Self {
        Self {
            run: RunFormat {
                font: Some(FontRef::Minor),
                size: Some(22),
                ..RunFormat::default()
            },
            paragraph: ParagraphFormat::default(),
        }
    }
}

/// Writes `styles.xml`: the defaults in the document's language, `Normal`
/// (as `styles` defines it, else as Word does), the default paragraph
/// font, the rest of `styles`, then the built-in styles that `used` names
/// but `styles` does not define; each style of a list's items, as
/// `listed` names them or their styles number them, its own next style
/// ([`next_style`]).
pub(crate) fn write(
    defaults: &Defaults,
    language: &str,
    styles: &[ParagraphStyle],
    used: &[String],
    listed: &[String],
    table_styles: &[super::tables::TableStyle],
) -> Vec<u8> {
    let mut w = XmlWriter::new();
    w.start("w:styles", &[("xmlns:w", ns::WORDML)]);
    w.start("w:docDefaults", &[]);
    w.start("w:rPrDefault", &[]);
    let mut run = defaults.run.clone();
    // Defaults hold no superscript.
    run.vert = None;
    // `w:rPr` must be there, with the language if nothing else.
    run.write(&mut w, Some(language));
    w.end("w:rPrDefault");
    w.start("w:pPrDefault", &[]);
    w.start("w:pPr", &[]);
    defaults.paragraph.write_inner(&mut w);
    w.end("w:pPr");
    w.end("w:pPrDefault");
    w.end("w:docDefaults");

    let defined: Vec<&str> = styles
        .iter()
        .filter(|s| s.kind == StyleKind::Paragraph)
        .map(|s| s.id.as_str())
        .collect();
    // `Normal` first, as `styles` defines it or as Word does.
    let is_normal = |s: &ParagraphStyle| s.id == "Normal" && s.kind == StyleKind::Paragraph;
    match styles.iter().find(|s| is_normal(s)) {
        Some(normal) => write_style(&mut w, normal, true),
        None => write_style(&mut w, &BuiltinStyle::Normal.style(), true),
    }
    w.start(
        "w:style",
        &[
            ("w:type", "character"),
            ("w:default", "1"),
            ("w:styleId", "DefaultParagraphFont"),
        ],
    );
    w.empty("w:name", &[("w:val", "Default Paragraph Font")]);
    w.empty("w:uiPriority", &[("w:val", "1")]);
    w.empty("w:semiHidden", &[]);
    w.empty("w:unhideWhenUsed", &[]);
    w.end("w:style");
    for style in styles.iter().filter(|s| !is_normal(s)) {
        write_style_next(
            &mut w,
            style,
            false,
            next_style(styles, style, listed),
            None,
        );
    }
    let mut written: Vec<String> = defined.iter().map(|s| (*s).to_owned()).collect();
    written.push("Normal".into());
    for id in used {
        if written.contains(id) {
            continue;
        }
        if let Some(builtin) = BuiltinStyle::from_id(id) {
            write_style(&mut w, &builtin.style(), false);
            written.push(id.clone());
        }
    }
    super::tables::write_styles(&mut w, table_styles);
    w.end("w:styles");
    w.finish()
}

/// The style Word gives the paragraph after one in `style` when Enter
/// ends it (`w:next`): the style itself where it or a style it is based
/// on numbers its paragraphs, or `listed` says a paragraph in it names a
/// list itself, so that Enter in a numbered item (a `Part`) gives the
/// next item, as Word keeps a paragraph's numbering when the style stays
/// (SPEC §11.2); else, and for a heading's level, `Normal`.
pub(crate) fn next_style<'a>(
    styles: &'a [ParagraphStyle],
    style: &'a ParagraphStyle,
    listed: &[String],
) -> &'a str {
    if style.kind != StyleKind::Paragraph {
        return "Normal";
    }
    if let Some(next) = &style.next {
        return next;
    }
    let mut numbered = listed.contains(&style.id);
    let mut at = style;
    for _ in 0..64 {
        // A heading's level; 9 is body text.
        if at.paragraph.outline_level.is_some_and(|level| level < 9) {
            return "Normal";
        }
        numbered |= at.paragraph.numbering.is_some();
        match at
            .based_on
            .as_deref()
            .and_then(|b| styles.iter().find(|s| s.id == b))
        {
            Some(base) => at = base,
            None => break,
        }
    }
    if numbered { &style.id } else { "Normal" }
}

/// Writes a style whose next style is `Normal`.
pub(crate) fn write_style(w: &mut XmlWriter, style: &ParagraphStyle, default: bool) {
    write_style_next(w, style, default, "Normal", None);
}

/// Writes a style whose next paragraph style is `next`. Its text formatting is `look`
/// where given, as a template writes it, else the style's own.
pub(crate) fn write_style_next(
    w: &mut XmlWriter,
    style: &ParagraphStyle,
    default: bool,
    next: &str,
    look: Option<&[super::dotx::RunProperty]>,
) {
    let character = style.kind == StyleKind::Character;
    let mut attrs = vec![("w:type", if character { "character" } else { "paragraph" })];
    if default && !character {
        attrs.push(("w:default", "1"));
    }
    attrs.push(("w:styleId", &style.id));
    w.start("w:style", &attrs);
    w.empty("w:name", &[("w:val", &style.name)]);
    if character {
        let based = style.based_on.as_deref().unwrap_or("DefaultParagraphFont");
        w.empty("w:basedOn", &[("w:val", based)]);
    } else if style.id != "Normal" {
        let based = style.based_on.as_deref().unwrap_or("Normal");
        w.empty("w:basedOn", &[("w:val", based)]);
        w.empty("w:next", &[("w:val", next)]);
    }
    if let Some(link) = &style.link {
        w.empty("w:link", &[("w:val", link)]);
    }
    // Word lists a linked pair once, by its paragraph style.
    if !character || style.link.is_none() {
        w.empty("w:qFormat", &[]);
    }
    if !character && !style.paragraph.is_empty() {
        w.start("w:pPr", &[]);
        style.paragraph.write_inner(w);
        w.end("w:pPr");
    }
    if let Some(look) = look {
        if !look.is_empty() {
            w.start("w:rPr", &[]);
            for property in look {
                property.write(w);
            }
            w.end("w:rPr");
        }
    } else {
        // A style names no character style of its own.
        let run = RunFormat {
            style: None,
            ..style.run.clone()
        };
        run.write(w, None);
    }
    w.end("w:style");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn beyond_keeps_what_differs() {
        let base = RunFormat {
            size: Some(22),
            bold: Some(true),
            ..RunFormat::default()
        };
        let run = RunFormat {
            size: Some(22),
            bold: Some(false),
            italic: Some(false),
            ..RunFormat::default()
        };
        let beyond = run.beyond(&base);
        assert_eq!(beyond.size, None);
        assert_eq!(beyond.bold, Some(false));
        // Off where the base does not set it says nothing.
        assert_eq!(beyond.italic, None);
    }

    #[test]
    fn lines_are_exact_or_at_least() {
        let write = |format: &ParagraphFormat| {
            let mut w = XmlWriter::new();
            format.write_inner(&mut w);
            let xml = String::from_utf8(w.finish()).unwrap();
            xml.split_once("?>\n")
                .map_or(xml.clone(), |(_, x)| x.to_owned())
        };
        let at_least = ParagraphFormat {
            line: Some(LineHeight::AtLeast(404)),
            ..ParagraphFormat::default()
        };
        assert_eq!(
            write(&at_least),
            r#"<w:spacing w:line="404" w:lineRule="atLeast"/>"#
        );
        // Exact lines, such as the baseline grid's, win.
        let exact = ParagraphFormat {
            line_exact: Some(480),
            ..at_least.clone()
        };
        assert_eq!(
            write(&exact),
            r#"<w:spacing w:line="480" w:lineRule="exact"/>"#
        );
        assert_eq!(at_least.properties(), ["leading"]);
        let multiple = ParagraphFormat {
            line: Some(LineHeight::Multiple(396)),
            ..ParagraphFormat::default()
        };
        assert_eq!(
            write(&multiple),
            r#"<w:spacing w:line="396" w:lineRule="auto"/>"#
        );
    }

    #[test]
    fn builtin_ids_round_trip() {
        for style in [
            BuiltinStyle::Normal,
            BuiltinStyle::Title,
            BuiltinStyle::Heading(3),
            BuiltinStyle::FootnoteText,
        ] {
            assert_eq!(BuiltinStyle::from_id(&style.id()), Some(style));
        }
        assert_eq!(BuiltinStyle::from_id("Heading0"), None);
        assert_eq!(style_id("Question 2"), "Question2");
        assert_eq!(style_id("—"), "Style");
    }

    #[test]
    fn writes_character_styles_and_keeps_said_off() {
        let mut variant = ParagraphStyle::new("Question2", "Question 2");
        variant.based_on = Some("Question".into());
        variant.paragraph.keep_next = Some(false);
        variant.paragraph.outline_level = Some(9);
        let mut key = ParagraphStyle::character("KeyTerm", "Key Term");
        key.run.bold = Some(true);
        key.run.style = Some("Ignored".into());
        let xml = String::from_utf8(write(
            &Defaults::default(),
            "en-GB",
            &[variant, key],
            &[],
            &[],
            &[],
        ))
        .unwrap();
        assert!(xml.contains(r#"<w:basedOn w:val="Question"/>"#), "{xml}");
        assert!(xml.contains(r#"<w:keepNext w:val="0"/>"#), "{xml}");
        assert!(xml.contains(r#"<w:outlineLvl w:val="9"/>"#), "{xml}");
        assert!(
            xml.contains(r#"<w:style w:type="character" w:styleId="KeyTerm"><w:name w:val="Key Term"/><w:basedOn w:val="DefaultParagraphFont"/><w:qFormat/><w:rPr><w:b/><w:bCs/></w:rPr></w:style>"#),
            "{xml}"
        );
        // A run names its character style first.
        let mut w = XmlWriter::new();
        RunFormat {
            style: Some("KeyTerm".into()),
            italic: Some(true),
            ..RunFormat::default()
        }
        .write(&mut w, None);
        let run = String::from_utf8(w.finish()).unwrap();
        assert!(
            run.contains(r#"<w:rPr><w:rStyle w:val="KeyTerm"/><w:i/>"#),
            "{run}"
        );
    }

    #[test]
    fn linked_styles_name_each_other() {
        let mut heading = BuiltinStyle::Heading(3).style();
        heading.link = Some("Heading3Char".into());
        let mut linked = ParagraphStyle::character("Heading3Char", "Heading 3 Char");
        linked.link = Some("Heading3".into());
        let styles = [heading, linked];
        let xml = write(&Defaults::default(), "en-GB", &styles, &[], &[], &[]);
        let xml = String::from_utf8(xml).unwrap();
        assert!(
            xml.contains(r#"<w:next w:val="Normal"/><w:link w:val="Heading3Char"/><w:qFormat/>"#),
            "{xml}"
        );
        assert!(
            xml.contains(
                r#"<w:basedOn w:val="DefaultParagraphFont"/><w:link w:val="Heading3"/></w:style>"#
            ),
            "{xml}"
        );
    }

    #[test]
    fn a_defined_normal_is_written_first_and_page_breaks_said_off() {
        let mut normal = ParagraphStyle::new("Normal", "Normal");
        normal.paragraph.space_after = Some(100);
        let mut chapter = ParagraphStyle::new("Chapter", "Chapter");
        chapter.paragraph.page_break_before = Some(true);
        let mut rest = ParagraphStyle::new("Chapter2", "Chapter 2");
        rest.based_on = Some("Chapter".into());
        rest.paragraph.page_break_before = Some(false);
        let xml = String::from_utf8(write(
            &Defaults::default(),
            "en-GB",
            &[chapter, normal, rest],
            &[],
            &[],
            &[],
        ))
        .unwrap();
        let first = xml.find("<w:style ").unwrap();
        assert!(
            xml[first..].starts_with(
                r#"<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:qFormat/><w:pPr><w:spacing w:after="100"/></w:pPr>"#
            ),
            "{xml}"
        );
        assert_eq!(xml.matches(r#"w:styleId="Normal""#).count(), 1, "{xml}");
        assert!(xml.contains("<w:pageBreakBefore/>"), "{xml}");
        assert!(xml.contains(r#"<w:pageBreakBefore w:val="0"/>"#), "{xml}");
    }

    #[test]
    fn a_list_s_styles_are_their_own_next_style() {
        let numbered = super::super::numbering::NumRef {
            instance: 1,
            level: 0,
        };
        let mut question = ParagraphStyle::new("Question", "Question");
        question.paragraph.numbering = Some(numbered);
        let mut variant = ParagraphStyle::new("Question2", "Question 2");
        variant.based_on = Some("Question".into());
        let part = ParagraphStyle::new("Part", "Part");
        let mut heading = ParagraphStyle::new("Heading1", "heading 1");
        heading.paragraph.outline_level = Some(0);
        heading.paragraph.numbering = Some(numbered);
        let plain = ParagraphStyle::new("Answer", "Answer");
        let styles = [question, variant, part, heading, plain];
        let listed = ["Part".to_owned(), "Heading1".to_owned()];
        let next: Vec<&str> = styles
            .iter()
            .map(|s| next_style(&styles, s, &listed))
            .collect();
        assert_eq!(next, ["Question", "Question2", "Part", "Normal", "Normal"]);
        let xml = String::from_utf8(write(
            &Defaults::default(),
            "en-GB",
            &styles,
            &[],
            &listed,
            &[],
        ))
        .unwrap();
        assert!(xml.contains(r#"<w:next w:val="Part"/>"#), "{xml}");
        assert!(xml.contains(r#"<w:next w:val="Question2"/>"#), "{xml}");
    }
}
