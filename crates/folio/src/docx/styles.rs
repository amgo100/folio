//! The style mapping (SPEC §11.2): the paragraph and character styles a
//! document's text takes, the document's defaults, and the formatting
//! computed styles give.
//!
//! Paragraphs are grouped by their *source*, the export name of their
//! nearest block that has one (or Word's built-in heading, title or
//! footnote style, or `Normal` for a paragraph in no exported block,
//! D-988-1), and by the *signature* of their computed style: the text
//! formatting the style gives, and the paragraph formatting of the blocks
//! around the paragraph from the one that gives its source inwards (their
//! greatest spaces, their keeps, the innermost's alignment), with a page
//! break before the first paragraph of a block that starts a page. The
//! most common signature of a source is its main style, named as the
//! source is ("Question"); each other signature is a style "Question 2",
//! … based on the main one and recording only what differs from it. A
//! main style is based on the main style of the nearest exported ancestor
//! its instances have, else on `Normal`, and records only what differs
//! from that. `Normal` itself holds the most common signature of the
//! paragraphs of no export name, so that restyling it in Word restyles
//! plain text. Runs in an inline element with an export name are grouped
//! alike into character styles, whose signature is what the element
//! changes of the text around it.
//!
//! Formatting that comes from a content override (SPEC §5.4: an
//! `override` field, a `#styled` span or block, or a scoped rule) does not
//! make styles: its fields of a signature take the main style's, and the
//! text says the override as direct formatting. Whatever a run or a
//! paragraph says beyond its styles is direct formatting, which the export
//! report lists with why.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use ecow::EcoString;
use folio_component::{Abs, Location, Name, Value};
use folio_core::fonts::Fonts;
use folio_core::layout::InRow;
use folio_core::style::{ComputedStyle, Properties};
use folio_core::text::TextBlock;

use folio_ooxml::docx::tables::LineStyle;
use folio_ooxml::docx::{
    Align, Border, BuiltinStyle, Color, Defaults, FontRef, FrameSide, LineHeight, ParagraphBorders,
    ParagraphFormat, ParagraphStyle, RunFormat, VertAlign,
};
use folio_ooxml::report::DirectReason;
use folio_ooxml::theme::{ColorSlot, Rgb};
use folio_syntax::Span;

pub(super) mod plain;

/// Twentieths of a point.
pub(super) fn twips(abs: Abs) -> u32 {
    (abs.to_pt() * 20.0).round().clamp(0.0, 31_680.0) as u32
}

/// Points from twentieths of a point.
pub(super) fn points(twips: u32) -> Abs {
    Abs::pt(f64::from(twips) / 20.0)
}

/// What a paragraph's style comes from.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum StyleSource {
    /// Word's built-in style.
    Builtin(BuiltinStyle),
    /// An `export-name`.
    Named(String),
}

impl StyleSource {
    /// The name Word knows its style by.
    pub(super) fn name(&self) -> String {
        match self {
            Self::Builtin(style) => style.name(),
            Self::Named(name) => name.clone(),
        }
    }
}

/// The theme's fonts and mapped colours, which formatting refers to.
#[derive(Debug, Clone, Default)]
pub(super) struct ThemeRefs {
    /// The heading font's family.
    pub(super) major: String,
    /// The body font's family.
    pub(super) minor: String,
    /// The colour slots `@export theme` maps, with their colours.
    pub(super) colors: Vec<(ColorSlot, Rgb)>,
}

impl ThemeRefs {
    fn font(&self, family: &str) -> FontRef {
        if family == self.minor {
            FontRef::Minor
        } else if family == self.major {
            FontRef::Major
        } else {
            FontRef::Family(family.to_owned())
        }
    }

    fn color(&self, rgb: Rgb) -> Color {
        match self.colors.iter().find(|(_, c)| *c == rgb) {
            Some((slot, rgb)) => Color::Scheme(*slot, *rgb),
            None => Color::Rgb(rgb),
        }
    }
}

/// The first family of a computed style's `font`.
pub(super) fn family(props: &Properties, style: &ComputedStyle) -> Option<String> {
    match style.value(props, props.builtin("font"))? {
        Value::Array(families) => families.iter().find_map(|f| match f {
            Value::Str(s) => Some(s.to_string()),
            _ => None,
        }),
        Value::Str(s) => Some(s.to_string()),
        _ => None,
    }
}

/// The formatting a computed style gives text.
pub(super) fn run_format(
    props: &Properties,
    style: &ComputedStyle,
    theme: &ThemeRefs,
) -> RunFormat {
    let value = |name: &str| style.value(props, props.builtin(name));
    let size = match value("font-size") {
        Some(Value::Length(size)) => Some((size.to_pt() * 2.0).round().clamp(2.0, 3_276.0) as u32),
        _ => None,
    };
    let color = match value("color") {
        Some(Value::Color(c)) => Some(theme.color(Rgb(c.r, c.g, c.b))),
        _ => None,
    };
    let bold = match value("font-weight") {
        Some(Value::Int(weight)) => Some(*weight >= 600),
        Some(Value::Keyword(k)) => Some(k.as_str() == "bold"),
        _ => None,
    };
    let italic = match value("font-style") {
        Some(Value::Keyword(k)) => Some(matches!(k.as_str(), "italic" | "oblique")),
        _ => None,
    };
    let vert = match value("baseline-shift") {
        Some(Value::Length(shift)) if shift.to_pt() > 0.0 => Some(VertAlign::Superscript),
        Some(Value::Length(shift)) if shift.to_pt() < 0.0 => Some(VertAlign::Subscript),
        _ => None,
    };
    // Word shows capitals itself; small letters are written so
    // (D-1339-1).
    let caps = match value("text-transform") {
        Some(Value::Keyword(k)) => Some(k.as_str() == "uppercase"),
        _ => None,
    };
    RunFormat {
        style: None,
        font: family(props, style).map(|f| theme.font(&f)),
        size,
        color,
        bold,
        italic,
        vert,
        shading: None,
        border: None,
        caps,
        tracking: None,
        position: None,
    }
}

/// The run shading and run border that the box of an inline element of a
/// style gives its text in Word (SPEC §7.2, §11.2): its background, and
/// its border where it has one. A run has one border for all its sides,
/// the first side the box has.
pub(super) fn box_format(
    props: &Properties,
    style: &ComputedStyle,
) -> (Option<Rgb>, Option<FrameSide>) {
    let span = Span::detached();
    let block = folio_core::layout::BlockBox::for_office(style, props, span);
    let shading = block
        .background
        .as_ref()
        .map(|folio_component::Paint::Solid(c)| Rgb(c.r, c.g, c.b));
    let border = [
        &block.border.top,
        &block.border.left,
        &block.border.bottom,
        &block.border.right,
    ]
    .into_iter()
    .flatten()
    .next()
    .map(|stroke| FrameSide {
        // A run's border stays solid (D-1631-2).
        border: Border {
            style: LineStyle::Single,
            ..super::body::stroke_border(stroke)
        },
        space: 0,
    });
    (shading, border)
}

/// The paragraph formatting of a block's style: its space, alignment,
/// keeps and hyphenation ([`hyphenates`]).
pub(super) fn paragraph_format(props: &Properties, style: &ComputedStyle) -> ParagraphFormat {
    let value = |name: &str| style.value(props, props.builtin(name));
    let space = |name: &str| match value(name) {
        Some(Value::Length(space)) if space.to_pt() > 0.0 => Some(twips(*space)),
        _ => None,
    };
    let align = match value("align") {
        Some(Value::Keyword(k)) => match k.as_str() {
            "start" | "left" => Some(Align::Start),
            "center" => Some(Align::Center),
            "end" | "right" => Some(Align::End),
            "justify" => Some(Align::Justify),
            _ => None,
        },
        _ => None,
    };
    // Text set flush with the start and justified is Word's justified.
    let justified = matches!(value("justify"), Some(Value::Bool(true)));
    let align = match align {
        Some(Align::Start) | None if justified => Some(Align::Justify),
        align => align,
    };
    ParagraphFormat {
        keep_next: matches!(value("keep-with-next"), Some(Value::Bool(true))).then_some(true),
        keep_lines: matches!(value("keep-together"), Some(Value::Bool(true))).then_some(true),
        space_before: space("space-before"),
        space_after: space("space-after"),
        align,
        hyphenate: Some(hyphenates(props, style)),
        ..ParagraphFormat::default()
    }
}

/// How much further in than the others the first line of a paragraph in a
/// computed style starts (`indent`), in twentieths of a point (D-1773-1).
/// None where it starts with them.
pub(super) fn first_line(props: &Properties, style: &ComputedStyle) -> Option<i32> {
    match style.value(props, props.builtin("indent")) {
        Some(Value::Length(indent)) => {
            let twips = (indent.to_pt() * 20.0).round().clamp(-31_680.0, 31_680.0) as i32;
            Some(twips).filter(|t| *t != 0)
        }
        _ => None,
    }
}

/// The height of a line of text, in twentieths of a point.
#[derive(Debug, Clone, Copy)]
pub(super) struct TextLine {
    /// As Folio's layout sets it.
    height: u32,
    /// As high as its font reaches, without what its lines have beyond that.
    solid: u32,
    /// Whether its lines are that high whatever their font reaches, as a
    /// `line-height` sets them (#2052).
    exact: bool,
    /// How much its text is raised in it ([`Self::shaded`]).
    lifted: f64,
    /// As Word sets it at the single spacing of its face, where the
    /// project has the face.
    single: Option<f64>,
    /// How far it reaches above its baseline in Folio.
    ascent: f64,
    /// Half its leading, which Folio puts above and below it.
    half: f64,
    /// How far below the baseline Word's line reaches.
    descent: f64,
    /// How far something taller than its text reaches above and below the
    /// baseline ([`Self::holding`]).
    held: (f64, f64),
    /// The same of larger text in Word's lines ([`Self::beside`]).
    larger: (f64, f64),
}

impl TextLine {
    /// As high as Folio's without its `leading`, as a formula of one line
    /// on a line of its own is.
    pub(super) fn solid(self) -> u32 {
        self.solid
    }

    /// How far a line that reaches `ascent` above and `descent` below its
    /// baseline in Folio does in Word where it can grow: as far as its font
    /// at least, which a `line-height` can be less than.
    pub(super) fn whole(self, (ascent, descent): (Abs, Abs)) -> (Abs, Abs) {
        let below = self.descent / 20.0;
        let above = f64::from(self.solid) / 20.0 - below;
        (ascent.max(Abs::pt(above)), descent.max(Abs::pt(below)))
    }

    /// The lines of a paragraph of text alone: exactly as high as a
    /// `line-height` says, else at least as high as Folio's.
    pub(super) fn lines(self) -> LineHeight {
        match self.exact {
            true => LineHeight::Exact(self.height),
            false => self.at_least(),
        }
    }

    /// Half the leading of an exact line, which Folio drops at the top of a
    /// page.
    pub(super) fn dropped(self) -> Option<u32> {
        self.exact.then(|| self.half.round().max(0.0) as u32)
    }

    /// The same line for text that Word shades, whose letters reach `tails`
    /// below the baseline, and how much higher that text is raised in it, in
    /// half-points: Word shades each line over the tails of the one before,
    /// where they reach out of an exact line (measured, #2052).
    pub(super) fn shaded(self, tails: Abs) -> (Self, Option<i32>) {
        let below = f64::from(self.height) * (1.0 - EXACT_BASELINE);
        // Word shows a sixth of a point more (measured).
        let half_points = ((tails.to_pt() * 20.0 - below) / 10.0 - 0.3).ceil();
        if !self.exact || half_points < 1.0 {
            return (self, None);
        }
        let lifted = Self {
            lifted: half_points * 10.0,
            ..self
        };
        (lifted, Some(half_points as i32))
    }

    /// Whether its lines are of an exact height.
    pub(super) fn exact(self) -> bool {
        self.exact
    }

    /// The same line where a paragraph holds what an exact one would cut
    /// off: a formula, a picture or larger text.
    pub(super) fn growing(self) -> Self {
        Self {
            exact: false,
            ..self
        }
    }

    /// Lines at least as high as Folio's.
    pub(super) fn at_least(self) -> LineHeight {
        LineHeight::AtLeast(self.height)
    }

    /// Lines as high as Folio's as a multiple of single spacing, where they
    /// are higher than that: Word would cut off the top of lower ones.
    pub(super) fn multiple(self) -> Option<LineHeight> {
        if self.exact {
            return None;
        }
        let lines = (f64::from(self.height) / self.single? * 240.0).round();
        (lines > 240.0).then(|| LineHeight::Multiple(lines.min(f64::from(MAX_MULTIPLE)) as u32))
    }

    /// How far below its top Word sets the baseline of a paragraph's first
    /// line, in lines of `line`, in twentieths of a point (#1819): what a
    /// line has beyond its text is above it, or below it in a multiple of
    /// single spacing. That of an exact one is four fifths down it.
    pub(super) fn word_baseline(self, line: LineHeight) -> f64 {
        let single = self.single.unwrap_or(0.0);
        let descent = self.descent.max(self.held.1).max(self.larger.1);
        // Something taller than the text makes the line as tall as it needs.
        let own = (single - self.descent).max(self.held.0);
        let needs = own.max(self.larger.0) + descent;
        let height = match line {
            LineHeight::AtLeast(height) => needs.max(f64::from(height)),
            LineHeight::Multiple(_) => needs,
            LineHeight::Exact(height) => return f64::from(height) * EXACT_BASELINE,
        };
        height - descent
    }

    /// The same in Folio, for a line with half of its leading above it.
    pub(super) fn baseline(self) -> f64 {
        self.half + self.ascent.max(self.held.0)
    }

    /// The same line where Folio's holds something that reaches `ascent`
    /// above and `descent` below the baseline, such as a formula.
    pub(super) fn holding(self, ascent: Abs, descent: Abs) -> Self {
        let held = (ascent.to_pt() * 20.0, descent.to_pt() * 20.0);
        // Its text's own reach is no reason to grow.
        let taller = |held: f64, own: f64| if held > own + 1.0 { held } else { 0.0 };
        Self {
            held: (
                taller(held.0, self.ascent),
                taller(
                    held.1,
                    self.descent
                        .max(f64::from(self.height) - self.ascent - 2.0 * self.half),
                ),
            ),
            ..self
        }
    }

    /// The same line where it holds `text` too, which Word gives single
    /// spacing of its own where that is larger.
    pub(super) fn beside(mut self, text: Self) -> Self {
        if let Some(single) = text.single
            && single > self.single.unwrap_or(0.0)
        {
            self.larger.0 = self.larger.0.max(single - text.descent);
            self.larger.1 = self.larger.1.max(text.descent);
        }
        self
    }

    /// How much more room Folio's line than Word's has above and below its
    /// text for a `marker` of larger text that starts it (SPEC §4.5), in
    /// twentieths of a point. Word's line, at least as high as Folio's of
    /// the text alone, has some of it above the text already. It takes room
    /// below its baseline for a marker that is text in it, and none for the
    /// `label` of a list (measured, #2050).
    pub(super) fn marker_room(self, marker: Self, label: bool) -> (u32, u32) {
        let below = |line: Self| f64::from(line.height) - line.ascent - 2.0 * line.half;
        let single = |line: Self| line.single.unwrap_or(0.0) - line.descent;
        let height = f64::from(self.height);
        let deeper = match label {
            true => 0.0,
            false => (marker.descent - self.descent).max(0.0),
        };
        let plain = (height - self.descent).max(single(self));
        let word = (height - self.descent - deeper).max(single(self).max(single(marker)));
        let more = |by: f64| by.max(0.0).round() as u32;
        (
            more(marker.ascent - self.ascent - (word - plain)),
            more(below(marker) - below(self) - deeper),
        )
    }

    /// How much higher Folio's line is than Word's at single spacing, where
    /// it is a multiple of that; or for exact lines, twice as much as Word
    /// sets their text lower than Folio, which is half of it as above the
    /// lines of others.
    pub(super) fn extra(self) -> u32 {
        if self.exact {
            let lower = f64::from(self.height) * EXACT_BASELINE - self.lifted - self.baseline();
            return (2.0 * lower).round().max(0.0) as u32;
        }
        match (self.multiple(), self.single) {
            (Some(_), Some(single)) => (f64::from(self.height) - single).round() as u32,
            _ => 0,
        }
    }
}

/// How far down an exact line Word sets its baseline, as a share of it, in
/// every font (measured, #1728).
pub(super) const EXACT_BASELINE: f64 = 0.8;

/// The greatest multiple of single spacing Word takes, 132 lines, in 240ths
/// of a line.
const MAX_MULTIPLE: u32 = 31_680;

/// The height of a line of text in a computed style, as Folio's layout sets
/// it: the ascent and descent of the face its text is set in
/// (the first family of its `font` that the project has, in its weight
/// and style) at its size, moved by its `baseline-shift`, and its
/// `leading`, in twentieths of a point.
///
/// Folio puts `leading` between one line's descent and the next line's
/// ascent and half of it above a paragraph's first line and below its
/// last, so a paragraph of `n` lines of that text is `n` times this high
/// (SPEC §7.2). Word's lines are at least this high (`atLeast`) or, in a
/// frame, a multiple of single spacing as high as this, not exactly, so
/// that a formula or an image taller than the text makes its line taller, as
/// in Folio, instead of being clipped (SPEC §11.2). Those a `line-height`
/// sets are exactly that high in a paragraph of its own text
/// ([`TextLine::lines`]).
pub(super) fn line_height(props: &Properties, style: &ComputedStyle, fonts: &Fonts) -> TextLine {
    let value = |name: &str| style.value(props, props.builtin(name));
    let length = |name: &str| match value(name) {
        Some(Value::Length(abs)) => *abs,
        _ => Abs::zero(),
    };
    // As layout reads a face's metrics, and without one.
    let (ascent, descent, single, below) = crate::office_shapes::text_font(props, style, fonts)
        .map_or((0.8, 0.2, None, 0.2), |font| {
            let m = font.metrics();
            let single = Some(font.office_spacing()).filter(|s| *s > 0.0);
            let below = font.office_descent();
            (m.to_em(m.ascender), -m.to_em(m.descender), single, below)
        });
    let size = length("font-size");
    // Raised text makes its line reach higher, lowered text lower.
    let shift = length("baseline-shift");
    let ascent = (size * ascent + shift).max(Abs::zero());
    let descent = (size * descent - shift).max(Abs::zero());
    let leading = length("leading").max(Abs::zero());
    let half = leading.to_pt() / 2.0 * 20.0;
    let solid = twips(ascent + descent);
    let line = folio_core::layout::text_line_box(fonts, style, props);
    if line.set.is_some() {
        let twentieths = |length: Abs| length.to_pt() * 20.0;
        return TextLine {
            height: twips(line.height()).max(20),
            solid,
            exact: true,
            lifted: 0.0,
            single: (single.map(|s| twentieths(size) * s)).filter(|s| *s > 0.0),
            ascent: twentieths(line.ascent),
            half: twentieths(line.leading) / 2.0,
            descent: twentieths((size * below - shift).max(Abs::zero())),
            held: (0.0, 0.0),
            larger: (0.0, 0.0),
        };
    }
    TextLine {
        height: twips(ascent + descent + leading).max(20),
        solid,
        exact: false,
        lifted: 0.0,
        single: (single.map(|s| size.to_pt() * s * 20.0)).filter(|s| *s > 0.0),
        ascent: ascent.to_pt() * 20.0,
        half,
        descent: ((size * below - shift).max(Abs::zero())).to_pt() * 20.0,
        held: (0.0, 0.0),
        larger: (0.0, 0.0),
    }
}

/// The font size of text in a style.
pub(super) fn font_size(props: &Properties, style: &ComputedStyle) -> Abs {
    match style.value(props, props.builtin("font-size")) {
        Some(Value::Length(size)) => *size,
        _ => Abs::zero(),
    }
}

/// How far the letters of text in a style reach below its baseline.
pub(super) fn tails(props: &Properties, style: &ComputedStyle, fonts: &Fonts) -> Abs {
    let share =
        crate::office_shapes::text_font(props, style, fonts).map_or(0.25, |font| font.tails());
    font_size(props, style) * share
}

/// The space layout keeps between the lines of text in a style.
pub(super) fn leading(props: &Properties, style: &ComputedStyle, fonts: &Fonts) -> Abs {
    let line = folio_core::layout::text_line_box(fonts, style, props);
    line.leading.max(Abs::zero())
}

/// Whether text in a style hyphenates, as layout decides: as `hyphenate`
/// says, or for `auto` where `justify` is on (SPEC §7.2), whatever the
/// alignment.
pub(super) fn hyphenates(props: &Properties, style: &ComputedStyle) -> bool {
    let value = |name: &str| style.value(props, props.builtin(name));
    match value("hyphenate") {
        Some(Value::Bool(hyphenate)) => *hyphenate,
        _ => matches!(value("justify"), Some(Value::Bool(true))),
    }
}

/// The `export-name` of a block's style.
pub(super) fn export_name(props: &Properties, style: &ComputedStyle) -> Option<String> {
    match style.value(props, props.builtin("export-name"))? {
        Value::Str(name) if !name.trim().is_empty() => Some(name.trim().to_owned()),
        _ => None,
    }
}

/// The style a block gives the paragraphs in it, if any: its export
/// name's, or for a heading and the document's title, Word's built-in
/// one.
pub(super) fn block_style(
    props: &Properties,
    block: &TextBlock,
    headings: &HashMap<Location, u8>,
) -> Option<StyleSource> {
    if let Some(name) = export_name(props, &block.style) {
        // The name of a built-in style is that style, so that Word's
        // navigation pane and contents read it.
        return Some(match builtin_named(&name) {
            Some(builtin) => StyleSource::Builtin(builtin),
            None => StyleSource::Named(name),
        });
    }
    let builtin = match block.element.namespace {
        None => block.element.name.as_str(),
        Some(_) => return None,
    };
    match (builtin, block.part.as_ref().map(|p| p.as_str())) {
        ("heading", None) => Some(StyleSource::Builtin(BuiltinStyle::Heading(
            headings.get(&block.location).copied().unwrap_or(1),
        ))),
        ("doc", Some("title")) => Some(StyleSource::Builtin(BuiltinStyle::Title)),
        _ => None,
    }
}

/// The built-in style an export name names: `Normal`, `Title`,
/// `Heading 1` … `Heading 9`, `Footnote Text`, `TOC 1` … `TOC 9` and
/// `Table of Figures`, by their English names in any case.
pub(super) fn builtin_named(name: &str) -> Option<BuiltinStyle> {
    let builtins = [
        BuiltinStyle::Normal,
        BuiltinStyle::Title,
        BuiltinStyle::FootnoteText,
        BuiltinStyle::TableOfFigures,
    ]
    .into_iter()
    .chain((1..=9).map(BuiltinStyle::Heading))
    .chain((1..=9).map(BuiltinStyle::Toc));
    builtins.into_iter().find(|builtin| {
        name.eq_ignore_ascii_case(&builtin.name())
            || name.eq_ignore_ascii_case(&builtin.display_name())
    })
}

/// The fields of a signature, as bits: those a content override sets
/// are masked.
pub(super) type Mask = u32;

const FONT: Mask = 1;
const SIZE: Mask = 1 << 1;
const COLOR: Mask = 1 << 2;
const BOLD: Mask = 1 << 3;
const ITALIC: Mask = 1 << 4;
const SPACE_BEFORE: Mask = 1 << 5;
const SPACE_AFTER: Mask = 1 << 6;
const ALIGN: Mask = 1 << 7;
const KEEP_NEXT: Mask = 1 << 8;
const KEEP_LINES: Mask = 1 << 9;
const VERT: Mask = 1 << 10;
const BREAK: Mask = 1 << 11;
const FRAME: Mask = 1 << 12;
const SHADING: Mask = 1 << 13;
const HYPHENATE: Mask = 1 << 14;
const LEADING: Mask = 1 << 15;
const CAPS: Mask = 1 << 16;
const FIRST_LINE: Mask = 1 << 17;
const SIDES: Mask = 1 << 18;

/// The fields of a signature that a property sets.
pub(super) fn mask_of(property: &str) -> Mask {
    match property {
        // The face and size set the least height of a line too.
        "font" => FONT | LEADING,
        "font-size" => SIZE | LEADING,
        "color" => COLOR,
        "font-weight" => BOLD | LEADING,
        "font-style" => ITALIC | LEADING,
        "leading" | "line-height" => LEADING,
        "space-before" => SPACE_BEFORE,
        "space-after" => SPACE_AFTER,
        "align" => ALIGN,
        "indent" => FIRST_LINE,
        "justify" => ALIGN | HYPHENATE,
        "hyphenate" => HYPHENATE,
        "keep-with-next" => KEEP_NEXT,
        "keep-together" => KEEP_LINES,
        "baseline-shift" => VERT | LEADING,
        "break-before" => BREAK,
        "border" | "border-color" | "border-top" | "border-right" | "border-bottom"
        | "border-left" | "padding-top" | "padding-bottom" => FRAME,
        "padding" | "padding-right" | "padding-left" | "padding-start" | "padding-end" => {
            FRAME | SIDES
        }
        "background" => SHADING,
        "text-transform" => CAPS,
        _ => 0,
    }
}

/// `mask`, and the height of the lines where it names a frame's border,
/// padding or fill, which decides that height (D-1763-1).
pub(super) fn with_frame_lines(mask: Mask) -> Mask {
    match mask & (FRAME | SHADING) {
        0 => mask,
        _ => mask | LEADING,
    }
}

/// What a paragraph's computed style gives it: its text's formatting and
/// its own, each complete, so that a style based on another says every
/// field that differs, off and zero included.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct Signature {
    pub(super) run: RunFormat,
    pub(super) paragraph: ParagraphFormat,
    /// The indents from the start and the end that the padding around it
    /// gives it, in twentieths of a point (D-1752-1), a frame's sides aside.
    pub(super) sides: (i32, i32),
}

impl Signature {
    /// The signature of a computed style's text and paragraph formatting.
    pub(super) fn new(run: &RunFormat, paragraph: &ParagraphFormat, defaults: &Defaults) -> Self {
        Self {
            run: complete_run(run, defaults),
            paragraph: complete_paragraph(paragraph, defaults),
            sides: (
                paragraph.indent_start.unwrap_or(0),
                paragraph.indent_end.unwrap_or(0),
            ),
        }
    }

    /// The signature of the document's defaults, which `Normal` has.
    fn defaults(defaults: &Defaults) -> Self {
        Self::new(&RunFormat::default(), &ParagraphFormat::default(), defaults)
    }

    /// `self` with the fields `mask` names taken from `from`.
    fn masked(&self, mask: Mask, from: &Self) -> Self {
        let mut out = self.clone();
        out.run = masked_run(&self.run, mask, &from.run);
        let (p, f) = (&mut out.paragraph, &from.paragraph);
        if mask & SPACE_BEFORE != 0 {
            p.space_before = f.space_before;
        }
        if mask & SPACE_AFTER != 0 {
            p.space_after = f.space_after;
        }
        if mask & ALIGN != 0 {
            p.align = f.align;
        }
        if mask & FIRST_LINE != 0 {
            p.first_line = f.first_line;
        }
        if mask & SIDES != 0 {
            out.sides = from.sides;
        }
        if mask & KEEP_NEXT != 0 {
            p.keep_next = f.keep_next;
        }
        if mask & KEEP_LINES != 0 {
            p.keep_lines = f.keep_lines;
        }
        if mask & BREAK != 0 {
            p.page_break_before = f.page_break_before;
        }
        if mask & FRAME != 0 {
            p.borders = f.borders;
            p.indent_end = f.indent_end;
        }
        if mask & SHADING != 0 {
            p.shading = f.shading;
        }
        if mask & HYPHENATE != 0 {
            p.hyphenate = f.hyphenate;
        }
        if mask & LEADING != 0 {
            p.line = f.line;
        }
        out
    }

    /// `self` without the padding around it, as `Normal` has none.
    fn unpadded(&self) -> Self {
        Self {
            sides: (0, 0),
            ..self.clone()
        }
    }

    /// `main` with the spaces, page break and indents that `self`, of a line
    /// of an exact height, has from its place.
    fn placed_in(&self, main: &Self) -> Self {
        let mut out = main.clone();
        out.sides = self.sides;
        let (paragraph, placed) = (&mut out.paragraph, &self.paragraph);
        paragraph.space_before = Some(placed.space_before.unwrap_or(0));
        paragraph.space_after = Some(placed.space_after.unwrap_or(0));
        paragraph.keep_next = Some(false);
        paragraph.keep_lines = Some(false);
        paragraph.page_break_before = Some(placed.page_break_before == Some(true));
        paragraph.borders = Some(ParagraphBorders::default());
        paragraph.shading = Some(None);
        paragraph.indent_end = None;
        out
    }
}

/// `run` with the fields `mask` names taken from `from`.
fn masked_run(run: &RunFormat, mask: Mask, from: &RunFormat) -> RunFormat {
    let mut out = run.clone();
    if mask & FONT != 0 {
        out.font = from.font.clone();
    }
    if mask & SIZE != 0 {
        out.size = from.size;
    }
    if mask & COLOR != 0 {
        out.color = from.color;
    }
    if mask & BOLD != 0 {
        out.bold = from.bold;
    }
    if mask & ITALIC != 0 {
        out.italic = from.italic;
    }
    if mask & VERT != 0 {
        out.vert = from.vert;
    }
    if mask & SHADING != 0 {
        out.shading = from.shading;
    }
    if mask & FRAME != 0 {
        out.border = from.border;
    }
    if mask & CAPS != 0 {
        out.caps = from.caps;
    }
    out
}

/// Text formatting with every field the defaults leave said: black as
/// Word's automatic colour (`None`), and bold and italic on or off.
pub(super) fn complete_run(run: &RunFormat, defaults: &Defaults) -> RunFormat {
    let mut out = run.or(&defaults.run);
    out.style = None;
    if out.color == Some(Color::Rgb(Rgb(0, 0, 0))) {
        out.color = None;
    }
    out.bold = Some(out.bold.unwrap_or(false));
    out.italic = Some(out.italic.unwrap_or(false));
    out
}

/// A paragraph's style formatting with every field said: no space, the
/// default alignment, no keeps, no page break, no frame or fill. What
/// styles do not hold (indents, ruled lines, tabs) is left out.
fn complete_paragraph(paragraph: &ParagraphFormat, defaults: &Defaults) -> ParagraphFormat {
    ParagraphFormat {
        keep_next: Some(paragraph.keep_next.unwrap_or(false)),
        keep_lines: Some(paragraph.keep_lines.unwrap_or(false)),
        page_break_before: Some(paragraph.page_break_before.unwrap_or(false)),
        space_before: Some(paragraph.space_before.unwrap_or(0)),
        space_after: Some(paragraph.space_after.unwrap_or(0)),
        align: Some(
            paragraph
                .align
                .or(defaults.paragraph.align)
                .unwrap_or(Align::Start),
        ),
        first_line: Some(paragraph.first_line.unwrap_or(0)),
        outline_level: paragraph.outline_level,
        hyphenate: paragraph.hyphenate,
        line: paragraph.line.or(defaults.paragraph.line),
        borders: Some(paragraph.borders.unwrap_or_default()),
        shading: Some(paragraph.shading.flatten()),
        ..ParagraphFormat::default()
    }
}

/// What complete text formatting `mine` says that `base` does not: each
/// field that differs, black where `base` has a colour and `mine` has
/// Word's automatic one.
pub(super) fn run_diff(mine: &RunFormat, base: &RunFormat) -> RunFormat {
    fn differs<T: PartialEq + Clone>(mine: &Option<T>, base: &Option<T>) -> Option<T> {
        (mine != base).then(|| mine.clone()).flatten()
    }
    RunFormat {
        style: None,
        font: differs(&mine.font, &base.font),
        size: differs(&mine.size, &base.size),
        color: match (mine.color, base.color) {
            (None, Some(_)) => Some(Color::Rgb(Rgb(0, 0, 0))),
            (mine, base) => differs(&mine, &base),
        },
        bold: differs(
            &Some(mine.bold.unwrap_or(false)),
            &Some(base.bold.unwrap_or(false)),
        ),
        italic: differs(
            &Some(mine.italic.unwrap_or(false)),
            &Some(base.italic.unwrap_or(false)),
        ),
        vert: differs(&mine.vert, &base.vert),
        shading: differs(&mine.shading, &base.shading),
        border: differs(&mine.border, &base.border),
        caps: differs(
            &Some(mine.caps.unwrap_or(false)),
            &Some(base.caps.unwrap_or(false)),
        ),
        tracking: differs(&mine.tracking, &base.tracking),
        position: differs(&mine.position, &base.position),
    }
}

/// What a partial text formatting `mine` sets that `base` does not have:
/// a character style records what its element changes, and cannot unset
/// what a style it is based on sets.
fn partial_diff(mine: &RunFormat, base: &RunFormat) -> RunFormat {
    fn set<T: PartialEq + Clone>(mine: &Option<T>, base: &Option<T>) -> Option<T> {
        mine.as_ref().filter(|m| base.as_ref() != Some(*m)).cloned()
    }
    RunFormat {
        style: None,
        font: set(&mine.font, &base.font),
        size: set(&mine.size, &base.size),
        color: set(&mine.color, &base.color),
        bold: set(&mine.bold, &base.bold),
        italic: set(&mine.italic, &base.italic),
        vert: None,
        shading: set(&mine.shading, &base.shading),
        border: set(&mine.border, &base.border),
        caps: set(&mine.caps, &base.caps),
        tracking: set(&mine.tracking, &base.tracking),
        position: None,
    }
}

/// What complete paragraph formatting `mine` says that `base` does not:
/// each field that differs, body text where `base` has an outline level.
fn paragraph_diff(mine: &ParagraphFormat, base: &ParagraphFormat) -> ParagraphFormat {
    fn differs<T: PartialEq + Clone>(mine: &Option<T>, base: &Option<T>) -> Option<T> {
        (mine != base).then(|| mine.clone()).flatten()
    }
    let level = |p: &ParagraphFormat| p.outline_level.unwrap_or(9);
    ParagraphFormat {
        keep_next: differs(&mine.keep_next, &base.keep_next),
        keep_lines: differs(&mine.keep_lines, &base.keep_lines),
        page_break_before: differs(&mine.page_break_before, &base.page_break_before),
        space_before: differs(&mine.space_before, &base.space_before),
        space_after: differs(&mine.space_after, &base.space_after),
        align: differs(&mine.align, &base.align),
        first_line: differs(&mine.first_line, &base.first_line),
        outline_level: (level(mine) != level(base)).then_some(level(mine)),
        hyphenate: differs(&mine.hyphenate, &base.hyphenate),
        line: differs(&mine.line, &base.line),
        borders: differs(&mine.borders, &base.borders),
        // A style on a framed one says only the sides that differ, so that
        // restyling the others there reaches it.
        borders_base: (mine.borders != base.borders)
            .then_some(base.borders)
            .flatten()
            .filter(|b| *b != ParagraphBorders::default())
            .map(Box::new),
        shading: differs(&mine.shading, &base.shading),
        ..ParagraphFormat::default()
    }
}

/// The indents that `diff`, what `mine` says that `base` does not, says of
/// the padding around the paragraph (D-1752-1) and of a frame's shift. Word
/// writes a frame's sides with its indents, so a frame of its own says both
/// whole; one of its base's moves them by `inset`.
fn sides_diff(
    mine: &Signature,
    base: &Signature,
    inset: (i32, i32),
    diff: &ParagraphFormat,
) -> (Option<i32>, Option<i32>) {
    let end = |of: &Signature| of.sides.1 + of.paragraph.indent_end.unwrap_or(0);
    if diff.borders.is_some() {
        let said = |side: i32| Some(side).filter(|side| *side != 0);
        return (said(mine.sides.0), said(end(mine)));
    }
    (
        (mine.sides.0 != base.sides.0).then_some(mine.sides.0 + inset.0),
        (end(mine) != end(base)).then_some(end(mine) + inset.1),
    )
}

/// Character spacing of `points` as Word writes it, in twentieths of a
/// point, within the 1,584pt it takes either way.
pub(super) fn tracking(points: f64) -> i32 {
    (points * 20.0).round().clamp(-31_680.0, 31_680.0) as i32
}

/// The text formatting a run in a paragraph style of formatting `para`
/// and a character style of formatting `character` takes. Bold and
/// italic in a character style toggle the paragraph style's (ECMA-376
/// §17.7.3), so a run that says what it wants directly is right whether
/// Word toggles them or not.
fn in_styles(para: &RunFormat, character: Option<&RunFormat>) -> RunFormat {
    let Some(character) = character else {
        return para.clone();
    };
    let toggle = |p: Option<bool>, c: Option<bool>| Some(p.unwrap_or(false) ^ c.unwrap_or(false));
    RunFormat {
        style: None,
        font: character.font.clone().or_else(|| para.font.clone()),
        size: character.size.or(para.size),
        color: character.color.or(para.color),
        bold: toggle(para.bold, character.bold),
        italic: toggle(para.italic, character.italic),
        vert: character.vert.or(para.vert),
        shading: character.shading.or(para.shading),
        border: character.border.or(para.border),
        // `w:caps` toggles as bold does (ECMA-376 §17.7.3).
        caps: toggle(para.caps, character.caps),
        tracking: character.tracking.or(para.tracking),
        position: None,
    }
}

/// The properties a run's direct formatting sets, each with its field.
fn run_fields(run: &RunFormat) -> Vec<(&'static str, Mask)> {
    let mut out = Vec::new();
    for (set, name, mask) in [
        (run.font.is_some(), "font", FONT),
        (run.size.is_some(), "font-size", SIZE),
        (run.color.is_some(), "color", COLOR),
        (run.bold.is_some(), "font-weight", BOLD),
        (run.italic.is_some(), "font-style", ITALIC),
        (run.vert.is_some(), "baseline-shift", VERT),
        (run.shading.is_some(), "background", SHADING),
        (run.border.is_some(), "border", FRAME),
        (run.caps.is_some(), "text-transform", CAPS),
    ] {
        if set {
            out.push((name, mask));
        }
    }
    out
}

/// The properties a paragraph's direct formatting sets of what styles
/// hold, each with its field.
fn paragraph_fields(paragraph: &ParagraphFormat) -> Vec<(&'static str, Mask)> {
    let mut out = Vec::new();
    for (set, name, mask) in [
        (
            paragraph.space_before.is_some(),
            "space-before",
            SPACE_BEFORE,
        ),
        (paragraph.space_after.is_some(), "space-after", SPACE_AFTER),
        (paragraph.align.is_some(), "align", ALIGN),
        (paragraph.first_line.is_some(), "indent", FIRST_LINE),
        (paragraph.indent_start.is_some(), "padding-start", SIDES),
        (paragraph.indent_end.is_some(), "padding-end", SIDES),
        (paragraph.keep_next.is_some(), "keep-with-next", KEEP_NEXT),
        (paragraph.keep_lines.is_some(), "keep-together", KEEP_LINES),
        (paragraph.page_break_before.is_some(), "break-before", BREAK),
        (paragraph.borders.is_some(), "border", FRAME),
        (paragraph.shading.is_some(), "background", SHADING),
        (paragraph.line.is_some(), "leading", LEADING),
    ] {
        if set {
            out.push((name, mask));
        }
    }
    out
}

/// Why a property is formatted directly: a content override where it is
/// masked, else `otherwise`, except a raised or lowered run, which no
/// style says.
pub(super) fn reason(mask: Mask, field: Mask, otherwise: DirectReason) -> DirectReason {
    if mask & field != 0 {
        DirectReason::ContentOverride
    } else if field == VERT {
        DirectReason::NoStyleEquivalent
    } else {
        otherwise
    }
}

/// How a block starts a page (SPEC §7.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Starts {
    /// It does not.
    Nothing,
    /// `break-before: page`: on a new page, in Word a page break before
    /// its first paragraph.
    Page,
    /// `break-before: page(name)`: in a new section, which starts the page
    /// itself, where the master changes; consecutive blocks of one named
    /// master share their pages (SPEC §7.1, D-77-2), and so their section.
    Master,
    /// `odd-page` or `even-page`: in a new section, on such a page.
    Section,
}

/// What a block around a paragraph gives it of its spaces, keeps and page
/// break.
#[derive(Debug, Clone)]
struct Around {
    /// The block, by its instance and part.
    key: (Location, Option<Name>),
    space_before: u32,
    space_after: u32,
    /// Its border and padding above and below.
    inset: (u32, u32),
    keep_next: bool,
    keep_together: bool,
    starts: Starts,
}

/// How the spaces at the edges of a Word table cell meet what is around
/// them, as Folio's layout has them.
#[derive(Debug, Copy, Clone, Default, PartialEq, Eq)]
pub(super) enum CellEdges {
    /// They stay: outside tables, in a text box, and in the header of a
    /// template of a header and a body, where the element's padding
    /// stands between them and the box's edges.
    #[default]
    Kept,
    /// They are dropped, as layout drops the spaces at the top and foot of
    /// a grid's cell (SPEC §7.4).
    Dropped,
    /// The body of a template of a header and a body, after the header in
    /// the cell numbered here: the space before its first paragraph
    /// collapses with the space after the header's last, as the two meet
    /// in one block in Folio's layout, where Word, a cell's edge between
    /// them, would add them up.
    Body(usize),
}

/// The blocks around a paragraph of the body, outermost first, which the
/// paragraph formatting of its signature comes from once every paragraph
/// is known ([`Styles::make`]): Folio's spaces, keeps and page breaks are
/// a block's, and Word's a paragraph's.
#[derive(Debug, Clone)]
pub(super) struct Flow {
    blocks: Vec<Around>,
    /// The first of `blocks` whose spaces and keeps may reach the
    /// paragraph by its place in them: the first inside the innermost
    /// table cell, which those outside do not reach.
    from: usize,
    /// The Word table cell it is in, by the order cells are written (0
    /// outside tables).
    cell: usize,
    /// How the spaces at that cell's edges meet what is around them.
    edges: CellEdges,
    /// The one of `blocks` that gives the paragraph its style, whose
    /// spaces and keeps every paragraph in it takes; none for `Normal`.
    source: Option<usize>,
    /// The named master its page is of (`break-before: page(name)` on
    /// the innermost block that names one), which a section carries.
    master: Option<EcoString>,
    /// Whether it is in a note's text box, which starts no page and is on
    /// no master of its own.
    pub(super) boxed: bool,
    /// Whether the innermost block hyphenates its text, as layout does:
    /// as `hyphenate` says, or for `auto` where `justify` is on (SPEC
    /// §7.2), whatever its alignment. Not in a grid's cell whose lines end
    /// inside no word (D-1894-1).
    pub(super) hyphenate: bool,
    /// The frame it is written in, if any.
    frame: Option<Framed>,
    /// Whether it stands for the top of a frame that shapes draw, without
    /// one of its own ([`super::framing::strut`]); and whether that has no
    /// height, so that the space before what follows is above it.
    starts_frame: Option<bool>,
    /// How much higher its lines are than Word's at the single spacing of
    /// their font, in twentieths of a point: Folio sets half of it above a
    /// line's text and half below, Word all of it below in a frame and
    /// above elsewhere. None for lines of an exact height.
    extra: u32,
    /// What Folio leaves out above its first line at the top of a page,
    /// half its leading, where its lines are exact ones (#2052).
    dropped: Option<u32>,
    /// Its lines at least as high as Folio's, which one of text with a high
    /// line in a frame takes instead of a multiple ([`Styles::high`]).
    least: Option<LineHeight>,
    /// The lines its style gives text alone, where it holds something that
    /// an exact line would cut off (#2052).
    alone: Option<LineHeight>,
    /// What it holds, as far as Word and Folio space lines of it apart.
    lines: Lines,
    /// Whether it holds lines of text, exact ones too, not a formula or a
    /// picture alone.
    text: bool,
    /// For the table of a display that starts a list item, a display whose
    /// lines are not Word's to set, and the space of a hidden block that
    /// starts or ends with one, how that stands above and below another
    /// display (D-1981-1).
    display: (Option<Beside>, Option<Beside>),
    /// The room above and below its text that Folio's first line has for a
    /// larger marker and Word's has not ([`TextLine::marker_room`]).
    marker: (u32, u32),
    /// The story it is written in, by the cell and the float or note out of
    /// the flow: Word joins the frames of paragraphs that follow each other
    /// in one.
    story: Story,
}

/// What a paragraph is written in.
#[derive(Debug, Clone)]
pub(super) enum Within {
    /// The body's flow.
    Body(Box<Flow>),
    /// A footnote, which is out of it.
    Note(Option<InNote>),
}

/// A paragraph of a footnote among those of it.
#[derive(Debug, Clone)]
pub(super) struct InNote {
    /// The note, and the table's cell in it.
    pub(super) place: (Location, usize),
    /// The innermost block it is in.
    pub(super) block: (Location, Option<Name>),
    /// What its lines hold.
    pub(super) lines: Lines,
    /// How it stands above another display, where it is one.
    pub(super) under: Option<Beside>,
    /// Half of what a line of its text has beyond it, in twentieths of a
    /// point.
    pub(super) half: u32,
}

/// A cell, and a float or note out of the flow, that paragraphs are in.
pub(super) type Story = (usize, Option<Location>);

/// What the lines of a paragraph hold, for the spaces around them in Word
/// (D-1763-1, D-1780-1).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Lines {
    /// Text, whose lines are this high as a multiple of single spacing,
    /// where they are higher than that.
    Text(Option<LineHeight>),
    /// A display formula, or a line of one.
    Formula(FormulaLine),
    /// Pictures, or lines of an exact height.
    #[default]
    Other,
}

/// How much more room Word leaves above a display formula at single spacing
/// than Folio, as a share of its font size: measured in Word, whose formulas
/// are always in its own math font.
pub(super) const ABOVE_FORMULA: f64 = 0.3;

/// A paragraph of a display formula, at single spacing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct FormulaLine {
    /// How much lower Word sets it in its line than Folio, in twentieths of
    /// a point.
    above: u32,
    /// What Folio sets between the formula's lines, in twentieths of a
    /// point.
    leading: u32,
    /// The lines of the text around it.
    text: LineHeight,
    /// How much more room Word leaves above its first line, past `above`,
    /// and below that than Folio, in twentieths of a point, negative where
    /// it leaves less.
    more: (i32, i32),
    /// How it stands above and below another display (D-1981-1).
    in_row: Option<(Beside, Beside)>,
    /// The height of a line of Word's math font, in twentieths of a point.
    line: u32,
    /// How much of what a multiple below single spacing takes off its line it
    /// goes up by, in hundredths ([`folio_ooxml::omml::lift`]).
    raised: u32,
}

/// One side of a display that another one stands next to, in twentieths of
/// a point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Beside {
    /// What Folio sets there past what it reaches, but for spaces.
    lead: u32,
    /// The space that `auto` gives it there.
    space: u32,
    /// How much further than in Folio it reaches there in Word.
    past: i32,
}

impl Beside {
    /// The side `of` a display, which reaches `past` further in Word.
    fn new(of: InRow, past: i32) -> Self {
        Self {
            lead: twips(of.lead),
            space: twips(of.space),
            past,
        }
    }

    /// The space Word needs between this one, below a display, and `over`,
    /// above the next, where their blocks ask for `space`, for the two to
    /// stand as far apart as in Folio; what Word leaves more itself is taken
    /// off elsewhere where `whole`.
    fn apart(self, over: Self, space: u32, whole: bool) -> u32 {
        let apart = self.lead + over.lead + space.max(self.space).max(over.space);
        match whole {
            true => apart,
            false => apart.saturating_add_signed(-(self.past + over.past)),
        }
    }
}

/// How far Word's line of a display formula reaches above and below its
/// baseline at least, as shares of its font size: as the text of its math
/// font does (measured, #1941).
const FORMULA_REACH: (f64, f64) = (0.95, 0.222);

/// The same of several lines, which Word sets as one array (measured).
const ARRAY_REACH: (f64, f64) = (0.83, 0.0);

/// The same of several lines that nothing aligns: without a mark in it, the
/// first reaches less far (measured, #1973).
const UNALIGNED_REACH: (f64, f64) = (0.75, 0.0);

/// By how much of what a multiple below single spacing takes off the line of a
/// display formula of text's height Word sets the formula higher, in
/// hundredths (measured, #1993). The rest comes off below it.
const RAISED: u32 = 79;

/// The least multiple of single spacing a formula's line takes, in 240ths.
const LEAST_MULTIPLE: u32 = 12;

/// How far a display formula reaches.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Reach {
    /// Above its first baseline and below its last in Folio's layout.
    pub(super) above: Abs,
    pub(super) below: Abs,
    /// How much further in Word ([`folio_ooxml::omml::past`]).
    pub(super) past: (f64, f64),
    /// How it goes up in its line, where not as text does
    /// ([`folio_ooxml::omml::lift`]).
    pub(super) lift: Option<f64>,
    /// Whether Word sets its lines as one array.
    pub(super) array: bool,
    /// Whether they align.
    pub(super) aligned: bool,
    /// From its first baseline to its last in Folio's layout, with how many
    /// lines come after the first, where they are of text's height.
    pub(super) span: Option<(Abs, usize)>,
    /// What Folio sets above and below it beside another display.
    pub(super) in_row: (InRow, InRow),
    /// Whether it is in a table's cell, whose height follows from it.
    pub(super) in_cell: bool,
}

impl FormulaLine {
    /// One in a computed style, whose text has lines of `height`; its first
    /// line reaches as far above its baseline, and its last below, in
    /// Folio's layout as `reach` says, where that is known.
    pub(super) fn new(
        props: &Properties,
        style: &ComputedStyle,
        height: TextLine,
        reach: Option<Reach>,
    ) -> Self {
        let size = font_size(props, style);
        let above = above_formula(props, style);
        let signed = |length: Abs| (length.to_pt() * 20.0).round() as i32;
        let past = reach.map(|reach| {
            let least = match (reach.array, reach.aligned) {
                (true, true) => ARRAY_REACH,
                (true, false) => UNALIGNED_REACH,
                (false, _) => FORMULA_REACH,
            };
            // What Word's text needs, or as much further than Folio's as its
            // kind reaches.
            let past =
                |least: f64, past: f64, own: Abs| signed((size * least - own).max(size * past));
            let past = (
                past(least.0, reach.past.0, reach.above),
                past(least.1, reach.past.1, reach.below),
            );
            let line = size * (FORMULA_REACH.0 + FORMULA_REACH.1);
            let lines = reach
                .span
                .map_or(0, |(span, lines)| signed(line * lines as f64 - span));
            (past.0, past.1 + lines)
        });
        let more = match (past, reach) {
            (Some(past), Some(reach)) if reach.in_cell => (past.0 - above as i32, past.1),
            _ => (0, 0),
        };
        let in_row = reach.zip(past).map(|(reach, past)| {
            let (over, under) = reach.in_row;
            (Beside::new(over, past.0), Beside::new(under, past.1))
        });
        let leading = match style.value(props, props.builtin("leading")) {
            Some(Value::Length(leading)) => twips((*leading).max(Abs::zero())),
            _ => 0,
        };
        let lift = reach.and_then(|reach| reach.lift);
        Self {
            above,
            leading,
            text: height.at_least(),
            more,
            in_row,
            line: twips(size * (FORMULA_REACH.0 + FORMULA_REACH.1)),
            raised: lift.map_or(RAISED, |share| (share * 100.0).round() as u32),
        }
    }

    /// How much further above its baseline than in Folio its first line
    /// reaches in Word, in twentieths of a point.
    fn past(self) -> i32 {
        self.in_row.map_or(0, |(over, _)| over.past)
    }

    /// How it stands above another display.
    pub(super) fn under(self) -> Option<Beside> {
        self.in_row.map(|(_, under)| under)
    }

    /// The multiple of single spacing that sets it `up` higher, as far as one
    /// can, and what of the line that takes off comes off below it, in
    /// twentieths of a point.
    fn raise(self, up: u32) -> (LineHeight, u32) {
        if self.raised == 0 || up == 0 {
            return (LineHeight::Multiple(240), 0);
        }
        let line = f64::from(self.line.max(1));
        let raised = f64::from(self.raised) / 100.0;
        let off = f64::from(up) / raised;
        let multiple = (240.0 * (1.0 - off / line)).round();
        let multiple = (multiple.max(0.0) as u32).max(LEAST_MULTIPLE);
        let off = line * (1.0 - f64::from(multiple) / 240.0);
        let below = (off * (1.0 - raised)).round() as u32;
        (LineHeight::Multiple(multiple), below)
    }
}

/// How much more room Word leaves above a display formula in `style` than
/// Folio, in twentieths of a point ([`ABOVE_FORMULA`]).
pub(super) fn above_formula(props: &Properties, style: &ComputedStyle) -> u32 {
    twips(font_size(props, style) * ABOVE_FORMULA)
}

/// The least change of a space around a formula or of the room above a
/// cell's text, in twentieths of a point, that is worth a style of its own.
const LEAST_CHANGE: u32 = 10;

/// Where a noted paragraph, or table, stands, for the margins of the Word
/// table cell it is in ([`Styles::placed`]).
#[derive(Debug, Clone, Copy)]
pub(super) struct Placed {
    /// The story it is written in.
    pub(super) story: Story,
    /// Half of what its lines have beyond their text, where no frame of its
    /// own holds it.
    pub(super) half: u32,
    /// Whether it is a paragraph, which can have a space before it.
    pub(super) spaced: bool,
    /// How much more room Word leaves below it than Folio, where it is a
    /// formula and no frame of its own holds it.
    pub(super) past: u32,
    /// Whether its lines can be a multiple of single spacing
    /// ([`Styles::multiply`]).
    pub(super) multiple: bool,
    /// How much more room Word leaves above it than Folio, where it is one.
    pub(super) over: u32,
}

/// The frame a paragraph is written in: of its innermost framed block, as
/// Word paragraph borders and shading ([`super::templates::frame`]).
#[derive(Debug, Clone)]
pub(super) struct Framed {
    /// The block's place in [`Cx::enclosing`](super::Cx).
    pub(super) block: usize,
    pub(super) borders: ParagraphBorders,
    pub(super) fill: Option<Rgb>,
    /// Whether the block's padding or border keeps the spaces of what it
    /// holds inside it, at its top and at its foot (SPEC §7.1).
    pub(super) holds: (bool, bool),
    /// Whether it has a border of its own, not only hairlines that carry
    /// its fill over its padding.
    pub(super) bordered: bool,
    pub(super) span: Span,
    pub(super) location: Location,
    pub(super) element: String,
}

/// What a paragraph's frame takes besides its block's border and padding,
/// so that Word draws it as Folio does (#1740).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct FrameEdges {
    /// The space inside the frame above its first paragraph and below its
    /// last, in twentieths of a point, which each of its paragraphs says,
    /// as Word draws one frame only around paragraphs with the same.
    above: u32,
    below: u32,
    /// How much more stands at its top and how much less at its foot, in
    /// twentieths of a point: Word sets what a line has beyond its text
    /// below it, Folio half of it above (D-1763-1). Negative where Word
    /// sets the text of exact lines lower (#2052).
    raised: i32,
    lowered: i32,
    /// Whether it stands [`SHIFT`] further in from the end than the frame
    /// before it, which looks the same: Word would join the two.
    shifted: bool,
    /// Whether it is in a table's cell or a text box, past whose edge Word
    /// draws nothing ([`ParagraphBorders::in_cell`]).
    in_cell: bool,
    /// The piece of the frame this paragraph has, where a fill is drawn in
    /// pieces around display formulas ([`part_formulas`]).
    piece: Option<Piece>,
}

/// A piece of a fill in a cell, of its text or of its formulas that follow
/// each other: Word draws a frame of its own around each, and those meet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Piece {
    /// Whether it is of formulas, which has no sides: Word draws those of a
    /// formula past the text's, and shades one without 1.4 pt past the
    /// cell's text on each side (measured), as far as it draws those of the
    /// text's pieces.
    formula: bool,
    top: Edge,
    bottom: Edge,
}

/// An edge of a [`Piece`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Edge {
    /// The frame's, this many points closer to what it holds.
    Outer(i32),
    /// Against the next piece, with this many twentieths of a point of the
    /// fill between.
    Inner(u32),
}

impl Edge {
    /// The side of the piece there, `outer` that of the frame.
    fn side(self, outer: Option<FrameSide>, fill: Option<Rgb>, most: u32) -> Option<FrameSide> {
        match self {
            Self::Outer(closer) => outer.map(|side| FrameSide {
                space: side.space.saturating_add_signed(-closer).min(most),
                ..side
            }),
            Self::Inner(space) => super::templates::padding_side(fill, points(space), most),
        }
    }
}

/// How much room a side takes, in twentieths of a point.
fn room(side: Option<FrameSide>) -> u32 {
    side.map_or(0, |side| side.space * 20 + side.border.width * 5 / 2)
}

/// How much further in from the end a frame stands that follows one with
/// the same borders, in twentieths of a point: enough for Word to draw the
/// two apart, too little to see (#1740).
pub(super) const SHIFT: i32 = 1;

/// How much the spaces inside two frames of one element may differ to be
/// written as the same, in twentieths of a point.
const NEARLY: u32 = 20;

/// `side` with `extra` more space, in twentieths of a point, between it
/// and the text, and how much of that it does not take: past `most` points,
/// or all on a side with no border, where `fill` does not carry it
/// as a hairline of its own.
fn widened(
    side: Option<FrameSide>,
    fill: Option<Rgb>,
    extra: u32,
    most: u32,
) -> (Option<FrameSide>, u32) {
    if extra == 0 {
        return (side, 0);
    }
    match side {
        Some(side) => {
            let taken = extra.min(most.saturating_sub(side.space) * 20);
            let space = side.space + (taken + 10) / 20;
            (Some(FrameSide { space, ..side }), extra - taken)
        }
        None => {
            let taken = extra.min(most * 20);
            match super::templates::padding_side(fill, points(taken), most) {
                Some(side) => (Some(side), extra - taken),
                None => (None, extra),
            }
        }
    }
}

impl FrameEdges {
    /// The borders of a frame, `borders` around `fill`, with these edges.
    pub(super) fn around(&self, borders: ParagraphBorders, fill: Option<Rgb>) -> ParagraphBorders {
        let most = borders.most_space();
        let below = self.below.saturating_add_signed((-self.lowered).max(0));
        let bottom = widened(borders.bottom, fill, below, most).0;
        // Word shades a formula as far past the text as it draws a frame's
        // sides, so a fill in pieces keeps them there (#1941).
        let borders = match self.in_cell && self.piece.is_none() {
            true => borders.in_cell(),
            false => borders,
        };
        // What the text of an exact line stands lower comes off the space
        // above it first, then off the padding.
        let up = (-self.raised).max(0).unsigned_abs();
        let more = (self.above.saturating_add_signed(self.raised.max(0))).saturating_sub(up);
        let rest = up.saturating_sub(self.above);
        let top = widened(borders.top, fill, more, most).0;
        let top = top.map(|side| FrameSide {
            space: ((side.space * 20).saturating_sub(rest) + 10) / 20,
            ..side
        });
        let whole = ParagraphBorders {
            top,
            bottom: bottom.map(|side| FrameSide {
                space: side
                    .space
                    .saturating_sub(self.lowered.max(0).unsigned_abs() / 20),
                ..side
            }),
            ..borders
        };
        let Some(piece) = self.piece else {
            return whole;
        };
        ParagraphBorders {
            top: piece.top.side(whole.top, fill, most),
            bottom: piece.bottom.side(whole.bottom, fill, most),
            left: whole.left.filter(|_| !piece.formula),
            right: whole.right.filter(|_| !piece.formula),
            ..whole
        }
    }

    /// With `half` of what the lines of its first and of its last text have
    /// beyond the text moved from its foot to its top, as far as both sides
    /// of `frame` take it. Where a formula or a picture, which has none,
    /// stands at one of them, that side stays as it is; where Word sets that
    /// of the last above it, `half` of it is negative and stands below it.
    /// That of the first is negative where its line is an exact one, whose
    /// text Word sets that much lower in the frame.
    fn raise(&mut self, frame: &Framed, half: (i32, i32)) {
        let plain = Self {
            raised: 0,
            lowered: 0,
            ..*self
        };
        let around = plain.around(frame.borders, frame.fill);
        let Some(bottom) = around.bottom else {
            return;
        };
        if around.top.is_none() && frame.fill.is_none() {
            return;
        }
        let points = |half: u32| (half + 10) / 20;
        // A side that a fill alone makes stands as far as its padding.
        let most = frame.borders.most_space();
        let room = most.saturating_sub(around.top.map_or(0, |side| side.space));
        let top = points(half.0.max(0).unsigned_abs()).min(room);
        // As much as there is above the text.
        let given = around.top.map_or(0, |side| side.space * 20);
        let up = half.0.min(0).unsigned_abs().min(given);
        let raised = match half.0 < 0 {
            true => -(up as i32),
            false => top as i32 * 20,
        };
        if half.1 < 0 {
            let room = most.saturating_sub(bottom.space) * 20;
            // As far down as the first of exact lines, so that the two
            // round to a frame as high as Folio's.
            let foot = match half.0 < 0 {
                true => half.1.unsigned_abs().min(up),
                false => points(half.1.unsigned_abs()) * 20,
            };
            (self.raised, self.lowered) = (raised, -(foot.min(room) as i32));
            return;
        }
        let foot = points(half.1.unsigned_abs()).min(bottom.space);
        if half.0 < 0 {
            (self.raised, self.lowered) = (raised, foot as i32 * 20);
            return;
        }
        let (raised, lowered) = match (half.0, half.1) {
            (0, _) => (0, foot),
            (_, 0) => (top, 0),
            _ => (top.min(foot), top.min(foot)),
        };
        (self.raised, self.lowered) = (raised as i32 * 20, lowered as i32 * 20);
    }

    /// Gives a paragraph whose frame is formatted directly, as an exactly
    /// sized one's is, these edges.
    pub(super) fn direct(&self, format: &mut ParagraphFormat) {
        if format.borders.is_none() && format.shading.flatten().is_none() {
            return;
        }
        let fill = format.shading.flatten();
        let borders = self.around(format.borders.unwrap_or_default(), fill);
        if format.borders.is_some() || borders != ParagraphBorders::default() {
            format.borders = Some(borders);
        }
        if self.shifted {
            format.indent_end = Some(format.indent_end.unwrap_or(0) + SHIFT);
        }
    }

    /// Adds the shift to `end`, an indent of a paragraph's own.
    pub(super) fn shift(&self, end: &mut i32) {
        if self.shifted {
            *end += SHIFT;
        }
    }
}

/// A frame whose space inside is not all written, at its top (or, if not,
/// its foot): it stays outside the frame.
#[derive(Debug, Clone)]
pub(super) struct Unheld {
    pub(super) top: bool,
    pub(super) frame: Framed,
}

/// The frames around the noted paragraphs.
#[derive(Debug, Clone, Default)]
pub(super) struct Frames {
    /// The edges of each paragraph's.
    edges: Vec<FrameEdges>,
    /// What each paragraph's holds of the spaces around it.
    held: Vec<Held>,
    /// Those whose inner space stays outside them.
    pub(super) unheld: Vec<Unheld>,
    whole: Vec<Whole>,
    /// How much of the space before each paragraph goes, as it follows a
    /// display formula ([`beside_formulas`]).
    cut: Vec<u32>,
}

/// The space inside its frame that stands around one paragraph: above a
/// frame's first and below its last, in twentieths of a point.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Held {
    pub(super) above: u32,
    pub(super) below: u32,
    /// Whether it is the first of a frame that keeps the spaces of what it
    /// holds inside.
    pub(super) top: bool,
}

/// The indents from the start and the end at which a paragraph's frame would
/// stand, of its first line, in twentieths of a point.
#[derive(Debug, Clone, Copy)]
pub(super) enum Stands {
    Text(i32, i32),
    /// Of a display formula, its own indents, which Word does not heed.
    Formula(i32, i32),
}

/// A frame with the noted paragraphs in it, by their numbers.
#[derive(Debug, Clone)]
struct Whole {
    frame: Framed,
    paragraphs: Vec<usize>,
    /// Whether it is a fill drawn in pieces that meet ([`part_formulas`]).
    pieced: bool,
}

/// Whether the last of `enclosing`, blocks inside each other, is a term
/// whose `keep-with-next` Word is not told of (SPEC §7.2, D-1219-1): one
/// without a description, kept with nothing, and one in a table's cell
/// (`in_cell`), where Word would keep the whole row with the next.
pub(super) fn loose_term(enclosing: &[&TextBlock], in_cell: bool) -> bool {
    matches!(enclosing, [.., item, term]
        if term.is_term() && (in_cell || item.is_lone_term()))
}

/// The blocks around a paragraph of the body, `enclosing` outermost
/// first, of which the one at `source` gives its style (none for
/// `Normal`), in the Word table cell `cell` (0 outside tables) whose blocks
/// are those of `enclosing` from `from` on: a grid's cell, or the cell of a
/// template of a header and a body (SPEC §5.3), whose edges meet the
/// spaces there as `edges` says.
pub(super) fn flow(
    props: &Properties,
    enclosing: &[&TextBlock],
    source: Option<usize>,
    (from, cell, edges): (usize, usize, CellEdges),
    frame: Option<Framed>,
) -> Flow {
    let mut master = None;
    let blocks = enclosing
        .iter()
        .enumerate()
        .map(|(i, block)| {
            let format = paragraph_format(props, &block.style);
            let loose = loose_term(&enclosing[..=i], cell != 0);
            let starts = match block.style.value(props, props.builtin("break-before")) {
                Some(Value::Keyword(k)) if k.as_str() == "page" => Starts::Page,
                Some(Value::Keyword(k)) if matches!(k.as_str(), "odd-page" | "even-page") => {
                    Starts::Section
                }
                // As the sections take it: a master by its name.
                Some(Value::Call(name, args)) if name.as_str() == "page" => match args.first() {
                    Some(Value::Keyword(name)) => {
                        master = Some(EcoString::from(name.as_str()));
                        Starts::Master
                    }
                    _ => Starts::Nothing,
                },
                _ => Starts::Nothing,
            };
            let inset = super::body::block_box(props, block).inset();
            Around {
                key: (block.location, block.part.clone()),
                inset: (twips(inset.top), twips(inset.bottom)),
                space_before: format.space_before.unwrap_or(0),
                space_after: format.space_after.unwrap_or(0),
                keep_next: !loose && format.keep_next.unwrap_or(false),
                keep_together: format.keep_lines.unwrap_or(false),
                starts,
            }
        })
        .collect();
    let hyphenate = enclosing
        .last()
        .is_some_and(|block| hyphenates(props, &block.style));
    Flow {
        blocks,
        from: from.min(enclosing.len()),
        cell,
        edges,
        source,
        master,
        boxed: false,
        hyphenate,
        frame,
        starts_frame: None,
        extra: 0,
        dropped: None,
        least: None,
        alone: None,
        lines: Lines::Other,
        text: false,
        display: (None, None),
        marker: (0, 0),
        story: (cell, None),
    }
}

impl Flow {
    /// The story it is written in.
    pub(super) fn story(&self) -> Story {
        self.story
    }

    /// The same with lines of `lines`, `extra` higher than Word's at single
    /// spacing, which hold `text` or a formula or a picture alone.
    pub(super) fn with_lines(mut self, lines: Lines, text: bool, extra: u32) -> Self {
        self.lines = lines;
        self.text = text;
        self.extra = extra;
        self
    }

    /// The same with a larger marker that lacks `room` above and below its
    /// text.
    pub(super) fn with_marker(&mut self, room: (u32, u32)) {
        self.marker = room;
    }

    /// The same for a display as high as in Folio's layout, which stands so
    /// above and below another.
    pub(super) fn with_display(self, (over, under): (InRow, InRow)) -> Self {
        self.with_hidden((Some(over), Some(under)))
    }

    /// The same for the space of a hidden block, as high as in Folio's
    /// layout, with what the displays it starts and ends with take there.
    pub(super) fn with_hidden(mut self, (over, under): (Option<InRow>, Option<InRow>)) -> Self {
        let beside = |of: InRow| Beside::new(of, 0);
        self.display = (over.map(beside), under.map(beside));
        self
    }

    /// The same with `least` as its lines at least as high as Folio's.
    pub(super) fn with_least(mut self, least: Option<LineHeight>) -> Self {
        self.least = least;
        self
    }

    /// The same with `dropped` left out above its first line at the top of a
    /// page, where its lines are exact ones.
    pub(super) fn with_dropped(mut self, dropped: Option<u32>) -> Self {
        self.dropped = dropped;
        self
    }

    /// The same with `alone` as the exact lines of text alone in its style.
    pub(super) fn with_alone(mut self, alone: Option<LineHeight>) -> Self {
        self.alone = alone;
        self
    }

    /// The same at the top of a frame that shapes draw, which is `flat`
    /// where it has no border or padding there.
    pub(super) fn starting_frame(mut self, flat: bool) -> Self {
        self.starts_frame = Some(flat);
        self
    }

    /// The same in the float or note `block` out of the flow.
    pub(super) fn out_of_flow(mut self, block: Option<&TextBlock>) -> Self {
        self.story.1 = block.map(|b| b.location);
        self
    }
}

/// The paragraph formatting the blocks around each paragraph of the body
/// give it, in `signatures`. Every block gives its spaces by the
/// paragraph's place in it, as Folio's block model does (SPEC §7.1, §11.2):
/// the greatest space before of the blocks it is the first paragraph of
/// and after of those it is the last of, as Folio collapses them. The
/// block that gives its style is one of them, so a style's spaces are its
/// block's first and last paragraphs' and those inside it keep their own;
/// the blocks around it give none, nor do those outside the innermost
/// table cell. The block that gives the style gives each of its paragraphs
/// its keeps, as a style does; the blocks inside it (every block, for
/// `Normal`) give theirs by the paragraph's place: the lines kept together
/// in a block kept together, kept with the next paragraph inside it and at
/// the end of a block kept with the next. The alignment is the innermost
/// block's, as it is inherited. A page break goes before the first
/// paragraph of a block with `break-before: page`, except where a section
/// starts the page already: at the document's start, where the master
/// changes, or at a block that starts a section.
///
/// A table stands where its mark is: it is the first of the blocks it
/// starts, so it takes their page break (written before it, as Word may
/// not break before a paragraph in a table), and its spaces before and
/// after go on the paragraphs on either side of it in its cell or the
/// body, where Folio collapses them with theirs.
///
/// The spaces inside a frame that its block's padding or border keeps there
/// are the frame's ([`FrameEdges`]), which this returns for each paragraph,
/// with the frames that do not hold theirs and the paragraphs of each frame;
/// only the spaces outside it are the paragraph's.
fn flow_into(paragraphs: &[ParagraphUse], signatures: &mut [Signature]) -> Frames {
    let mut unheld = Vec::new();
    let mut held = vec![Held::default(); paragraphs.len()];
    // The blocks whose frame shapes draw: what leaves the flow from one is
    // not in its frame, so stands at none of its edges.
    let drawn: HashSet<_> = (paragraphs.iter().filter_map(|used| used.flow.as_ref()))
        .filter_map(|f| {
            let frame = f.frame.as_ref().filter(|frame| frame.borders.behind)?;
            f.blocks.get(frame.block).map(|b| &b.key)
        })
        .collect();
    // The first and last paragraph of each block.
    let mut ends: Ends<'_> = HashMap::new();
    for (i, used) in paragraphs.iter().enumerate() {
        if let Some(flow) = &used.flow {
            let out = flow.story.1.is_some();
            for block in flow
                .blocks
                .iter()
                .filter(|b| !out || !drawn.contains(&b.key))
            {
                ends.entry(&block.key)
                    .and_modify(|(_, last)| *last = i)
                    .or_insert((i, i));
            }
        }
    }
    let cells = cell_ends(paragraphs);
    let dropped = Dropped::of(paragraphs, &ends, &cells);
    let mut master: Option<&Option<EcoString>> = None;
    // Each table's spaces before and after, by its mark.
    let mut tables: Vec<(usize, u32, u32)> = Vec::new();
    // Whether each paragraph, or table, starts a page or a section.
    let mut starts = vec![false; paragraphs.len()];
    for (i, used) in paragraphs.iter().enumerate() {
        let Some(flow) = &used.flow else {
            continue;
        };
        let first = |b: &Around| ends[&b.key].0 == i;
        let last = |b: &Around| ends[&b.key].1 == i;
        let changed = !flow.boxed && master.is_none_or(|m| *m != flow.master);
        let begins = |starts| {
            let mut blocks = flow.blocks.iter();
            blocks.any(|b| first(b) && b.starts == starts)
        };
        let anew = changed || begins(Starts::Section);
        let section = anew || begins(Starts::Master);
        if !flow.boxed {
            master = Some(&flow.master);
        }
        // The blocks whose spaces reach it by its place: from its style's
        // block, inside the innermost cell.
        let spaced = flow.source.filter(|s| *s >= flow.from).unwrap_or(flow.from);
        let spacing: Vec<&Around> = flow.blocks.iter().skip(spaced).collect();
        // A table's from the blocks in its cell alone: a break before one
        // in a cell would be one paragraph inside the cell.
        let breaking = match used.table {
            true => flow.from,
            false => 0,
        };
        let page_break = !section
            && !flow.boxed
            && flow
                .blocks
                .iter()
                .skip(breaking)
                .any(|b| first(b) && b.starts == Starts::Page);
        // In a cell no page starts: Word ignores a break there.
        starts[i] = flow.cell == 0 && (anew || page_break);
        let before = spacing
            .iter()
            .filter(|b| first(b))
            .map(|b| b.space_before)
            .max()
            .unwrap_or(0);
        if used.table {
            // Its table's last paragraph is the last of its own block.
            let end = flow.blocks.last().map_or(i, |b| ends[&b.key].1);
            let after = spacing
                .iter()
                .filter(|b| ends[&b.key].1 == end)
                .map(|b| b.space_after)
                .max()
                .unwrap_or(0);
            tables.push((i, before, after));
            signatures[i].paragraph.page_break_before = Some(page_break);
            continue;
        }
        let source = flow.source.and_then(|s| flow.blocks.get(s));
        // The blocks inside the source and the innermost cell.
        let inside = flow.source.map_or(flow.from, |s| flow.from.max(s + 1));
        let placed: Vec<&Around> = flow.blocks.iter().skip(inside).collect();
        let paragraph = &mut signatures[i].paragraph;
        paragraph.space_before = Some(before);
        paragraph.space_after = Some(
            spacing
                .iter()
                .filter(|b| last(b))
                .map(|b| b.space_after)
                .max()
                .unwrap_or(0),
        );
        // At a frame's edge, the spaces inside it are the frame's.
        if let Some(frame) = &flow.frame {
            let (above, below) = inside_frame(flow, frame, i, &ends, &dropped);
            let most = frame.borders.most_space();
            held[i].top = frame.holds.0 && flow.blocks.get(frame.block).is_some_and(first);
            // The blocks from the innermost cell's first to the framed one.
            let around = flow.blocks.iter().take(frame.block + 1).skip(flow.from);
            if above > 0 {
                let (_, rest) = widened(frame.borders.top, frame.fill, above, most);
                let outside = around.clone().filter(|b| first(b)).map(|b| b.space_before);
                paragraph.space_before = Some(outside.max().unwrap_or(0).max(rest));
                if rest > 0 {
                    let frame = frame.clone();
                    unheld.push(Unheld { top: true, frame });
                }
            }
            if below > 0 {
                let (_, rest) = widened(frame.borders.bottom, frame.fill, below, most);
                let outside = around.filter(|b| last(b)).map(|b| b.space_after);
                paragraph.space_after = Some(outside.max().unwrap_or(0).max(rest));
                if rest > 0 {
                    let frame = frame.clone();
                    unheld.push(Unheld { top: false, frame });
                }
            }
        }
        paragraph.keep_lines =
            Some(source.is_some_and(|s| s.keep_together) || placed.iter().any(|b| b.keep_together));
        paragraph.keep_next = Some(
            source.is_some_and(|s| s.keep_next)
                || placed.iter().any(|b| match last(b) {
                    true => b.keep_next,
                    false => b.keep_together,
                }),
        );
        // Of any block, a grid's included, whose first paragraph it is.
        paragraph.page_break_before = Some(page_break);
    }
    // A table's spaces on the paragraphs beside it, in the same cell or
    // the body: not on another table's, nor across a cell's edge.
    let cell = |i: usize| paragraphs[i].flow.as_ref().map(|f| f.cell);
    // The last paragraph of the table before in the same cell, and the
    // space below it.
    let mut last: HashMap<Option<usize>, (usize, u32)> = HashMap::new();
    for (mark, before, after) in tables {
        let around = cell(mark);
        let end = paragraphs[mark]
            .flow
            .as_ref()
            .and_then(|f| f.blocks.last())
            .map_or(mark, |b| ends[&b.key].1);
        // The nearest paragraph of the flow, past footnotes' text, which
        // has none.
        let beside = |at: usize| {
            let used = &paragraphs[at];
            (!used.table && cell(at) == around).then_some(at)
        };
        let flowing = |at: &usize| paragraphs[*at].flow.is_some();
        // Two tables with nothing between them: the space is that of the
        // paragraph that parts them ([`Made::table_gap`]).
        let above = (0..mark).rev().find(flowing);
        signatures[mark].paragraph.space_before = last
            .insert(around, (end, after))
            .filter(|(end, _)| Some(*end) == above && !starts[mark])
            .map(|(_, below)| below.max(before));
        // Folio drops a space where a page starts: none goes on the
        // paragraph before a table that starts one, or after a table onto
        // a paragraph that does.
        if before > 0
            && !starts[mark]
            && let Some(at) = above.and_then(beside)
        {
            let space = &mut signatures[at].paragraph.space_after;
            *space = Some(space.unwrap_or(0).max(before));
        }
        if after > 0
            && let Some(at) = (end + 1..paragraphs.len())
                .find(flowing)
                .and_then(beside)
                .filter(|&at| !starts[at])
        {
            let space = &mut signatures[at].paragraph.space_before;
            *space = Some(space.unwrap_or(0).max(after));
        }
    }
    cell_edges(paragraphs, signatures, &cells, &dropped);
    for (used, signature) in paragraphs.iter().zip(signatures.iter_mut()) {
        if used.lowered > 0 {
            let space = &mut signature.paragraph.space_before;
            *space = Some(space.unwrap_or(0) + used.lowered);
        }
    }
    let neighbours = neighbours(paragraphs, &starts);
    let leading = share_leading(paragraphs, signatures, &neighbours);
    below_struts(paragraphs, signatures, &leading);
    beside_frames(paragraphs, signatures, &neighbours);
    beside_others(paragraphs, signatures, &neighbours);
    let moved = beside_high(paragraphs, signatures, &neighbours, &leading);
    let (mut cut, short) = beside_formulas(paragraphs, signatures, &neighbours, &leading);
    let (mut edges, mut runs) = frame_edges(paragraphs, &ends, &dropped, &leading);
    part_formulas(
        paragraphs,
        signatures,
        &mut runs,
        &mut edges,
        &neighbours,
        (&leading, &short, &mut cut),
    );
    for Whole {
        frame, paragraphs, ..
    } in &runs
    {
        // The spaces of its paragraphs hold what one that shapes draw does.
        if frame.borders.behind {
            continue;
        }
        let most = frame.borders.most_space();
        if let (Some(&first), Some(&last)) = (paragraphs.first(), paragraphs.last()) {
            let (above, below) = (edges[first].above, edges[last].below);
            held[first].above = above - widened(frame.borders.top, frame.fill, above, most).1;
            held[last].below = below - widened(frame.borders.bottom, frame.fill, below, most).1;
        }
    }
    for ((used, signature), edges) in paragraphs.iter().zip(&mut *signatures).zip(&edges) {
        // An exactly sized paragraph's frame is formatted directly.
        let Some(frame) =
            (used.flow.as_ref().and_then(|f| f.frame.as_ref())).filter(|_| !used.exact)
        else {
            continue;
        };
        let paragraph = &mut signature.paragraph;
        let borders = paragraph.borders.unwrap_or_default();
        paragraph.borders = Some(edges.around(borders, frame.fill));
        paragraph.indent_end = edges.shifted.then_some(SHIFT);
    }
    beside_shapes(
        paragraphs, signatures, &ends, &starts, &edges, &leading, &moved,
    );
    above_formulas(paragraphs, signatures, &neighbours);
    first_formulas(paragraphs, signatures, &neighbours, &starts);
    note_formulas(paragraphs, signatures);
    larger_markers(paragraphs, signatures, &neighbours);
    Frames {
        edges,
        held,
        unheld,
        whole: runs,
        cut,
    }
}

/// The first and last paragraph of each block, by its instance and part.
type Ends<'a> = HashMap<&'a (Location, Option<Name>), (usize, usize)>;

/// The first and last paragraph (or table) of each Word table cell, by its
/// number.
type CellEnds = HashMap<usize, (usize, usize)>;

fn cell_ends(paragraphs: &[ParagraphUse]) -> CellEnds {
    let mut ends = CellEnds::new();
    for (i, used) in paragraphs.iter().enumerate() {
        if let Some(flow) = used.flow.as_ref().filter(|f| f.cell != 0) {
            ends.entry(flow.cell)
                .and_modify(|(_, last)| *last = i)
                .or_insert((i, i));
        }
    }
    ends
}

/// The paragraphs, or tables, above whose first line and below whose last
/// layout drops the spaces, as it does at the top and foot of a grid's cell
/// ([`CellEdges::Dropped`]): also inside a template of a header and a body
/// that stands there, whose own cells are Word's alone (#1941).
#[derive(Debug, Default)]
struct Dropped {
    above: HashSet<usize>,
    below: HashSet<usize>,
}

impl Dropped {
    fn of(paragraphs: &[ParagraphUse], ends: &Ends<'_>, cells: &CellEnds) -> Self {
        let mut out = Self::default();
        for &(first, last) in cells.values() {
            let edges = paragraphs[first].flow.as_ref().map(|f| f.edges);
            if edges != Some(CellEdges::Dropped) {
                continue;
            }
            out.above.insert(first);
            out.below.insert(last);
            // A table's first paragraph follows its mark, where it may
            // start with another.
            let mut at = first;
            // One whose cells are all empty has none.
            let inside = |at: usize| {
                let block = (paragraphs[at].flow.as_ref()).and_then(|f| f.blocks.last());
                block.is_some_and(|block| at < ends[&block.key].1)
            };
            while paragraphs[at].table
                && inside(at)
                && let Some(next) = paragraphs.get(at + 1).and_then(|used| used.flow.as_ref())
                && next.story.0 != paragraphs[at].flow.as_ref().map_or(0, |f| f.story.0)
            {
                at += 1;
                out.above.insert(at);
            }
            // Its last paragraph is the last of its own block, in however
            // many tables.
            if paragraphs[last].table
                && let Some(block) = paragraphs[last].flow.as_ref().and_then(|f| f.blocks.last())
            {
                out.below.insert(ends[&block.key].1);
            }
        }
        out
    }
}

/// The spaces inside `frame` above and below the paragraph `i` in it: where
/// it is the framed block's first or last, the greatest of those of the
/// blocks inside it that it starts or ends, unless they collapse through
/// its edge. At the top and foot of a grid's cell there are none, as layout
/// drops them there inside a box too (#1891).
fn inside_frame(
    flow: &Flow,
    frame: &Framed,
    i: usize,
    ends: &Ends<'_>,
    dropped: &Dropped,
) -> (u32, u32) {
    let Some(block) = flow.blocks.get(frame.block) else {
        return (0, 0);
    };
    let (first, last) = ends[&block.key];
    let (starts_cell, ends_cell) = (dropped.above.contains(&i), dropped.below.contains(&i));
    let inside = || flow.blocks.iter().skip(frame.block + 1);
    let above = inside()
        .filter(|b| ends[&b.key].0 == i)
        .map(|b| b.space_before);
    let below = inside()
        .filter(|b| ends[&b.key].1 == i)
        .map(|b| b.space_after);
    (
        match frame.holds.0 && first == i && !starts_cell {
            true => above.max().unwrap_or(0),
            false => 0,
        },
        match frame.holds.1 && last == i && !ends_cell {
            true => below.max().unwrap_or(0),
            false => 0,
        },
    )
}

/// The edges of each paragraph's frame. Word draws one frame around
/// consecutive paragraphs that have the same borders and indents, so those
/// of one block say the same, and of two blocks' frames that would look the
/// same one after the other, the second is shifted (#1740). Also each frame
/// with its paragraphs.
fn frame_edges(
    paragraphs: &[ParagraphUse],
    ends: &Ends<'_>,
    dropped: &Dropped,
    leading: &[Leading],
) -> (Vec<FrameEdges>, Vec<Whole>) {
    /// Consecutive paragraphs in the frame of one block.
    struct Run<'a> {
        key: &'a (Location, Option<Name>),
        paragraphs: Vec<usize>,
        frame: &'a Framed,
        edges: FrameEdges,
        /// The run directly before it.
        after: Option<usize>,
    }
    let mut runs: Vec<Run<'_>> = Vec::new();
    // The run that ends each story so far, if a frame does.
    let mut open: HashMap<(usize, Option<Location>), Option<usize>> = HashMap::new();
    for (i, used) in paragraphs.iter().enumerate() {
        // A footnote's text is in no frame of the body's.
        let Some(flow) = &used.flow else {
            continue;
        };
        let last = open.entry(flow.story).or_default();
        let framed = (flow.frame.as_ref()).filter(|_| !used.table);
        let Some((frame, block)) = framed.and_then(|f| Some((f, flow.blocks.get(f.block)?))) else {
            *last = None;
            continue;
        };
        let at = match *last {
            Some(at) if *runs[at].key == block.key => at,
            after => {
                runs.push(Run {
                    key: &block.key,
                    paragraphs: Vec::new(),
                    frame,
                    edges: FrameEdges {
                        in_cell: flow.cell != 0,
                        ..FrameEdges::default()
                    },
                    after,
                });
                runs.len() - 1
            }
        };
        *last = Some(at);
        let (above, below) = inside_frame(flow, frame, i, ends, dropped);
        let run = &mut runs[at];
        run.paragraphs.push(i);
        run.edges.above = run.edges.above.max(above);
        run.edges.below = run.edges.below.max(below);
    }
    // Frames of the same elements that hold nearly the same take the space
    // most of them hold: a style that says a side for a point's difference
    // says its colour too, which restyling the main one no longer reaches.
    let mut alike: Vec<Vec<usize>> = Vec::new();
    for (i, run) in runs.iter().enumerate() {
        let same = |at: &Framed| at.element == run.frame.element && at.borders == run.frame.borders;
        match alike.iter_mut().find(|of| same(runs[of[0]].frame)) {
            Some(of) => of.push(i),
            None => alike.push(vec![i]),
        }
    }
    for of in alike {
        let usual = |space: fn(&FrameEdges) -> &u32| {
            most_common(of.iter().map(|&i| space(&runs[i].edges))).map_or(0, |v| *v)
        };
        let (above, below) = (usual(|e| &e.above), usual(|e| &e.below));
        for i in of {
            let edges = &mut runs[i].edges;
            if edges.above.abs_diff(above) <= NEARLY {
                edges.above = above;
            }
            if edges.below.abs_diff(below) <= NEARLY {
                edges.below = below;
            }
        }
    }
    for run in &mut runs {
        // Past kept space and ruled lines, which hold no text: what the
        // line before or after them has beyond its text is at the edge.
        let half = |at: usize| paragraphs[at].flow.as_ref().map_or(0, |f| f.extra / 2) as i32;
        let mut lines = (run.paragraphs.iter().copied()).filter(|&i| !paragraphs[i].exact);
        let first = lines.next();
        let last = lines.next_back().or(first);
        let above = first.map_or(0, |i| leading[i].at_top());
        let below = last.map_or(0, |i| (-leading[i].below).min(half(i)));
        run.edges.raise(run.frame, (above, below));
    }
    let mut out = vec![FrameEdges::default(); paragraphs.len()];
    for at in 0..runs.len() {
        // Word joins two with the same borders whatever their fills; one
        // with none is its fill alone.
        let look = |run: &Run<'_>| {
            let borders = run.edges.around(run.frame.borders, run.frame.fill);
            let bare = borders == ParagraphBorders::default();
            (borders, run.frame.fill.filter(|_| bare))
        };
        let run = &runs[at];
        let shifted = run
            .after
            .is_some_and(|b| look(&runs[b]) == look(run) && !runs[b].edges.shifted)
            // Word joins no shapes.
            && !run.frame.borders.behind;
        runs[at].edges.shifted = shifted;
        for &i in &runs[at].paragraphs {
            out[i] = runs[at].edges;
        }
    }
    let runs = runs
        .into_iter()
        .map(|run| Whole {
            frame: run.frame.clone(),
            paragraphs: run.paragraphs,
            pieced: false,
        })
        .collect();
    (out, runs)
}

/// The spaces between frames and the text beside them, in `signatures`, as
/// Folio's layout has them (D-1763-1): Word sets what a line of the text has
/// beyond the text itself above it, Folio half of it below, so that half
/// more stands before the first of the frames that follow each other, and
/// half less after the last. Of text whose lines are a multiple of single
/// spacing, as in a cell without room above it, Word sets that below, so
/// there it is the other way round. The text keeps its own space before.
fn beside_frames(
    paragraphs: &[ParagraphUse],
    signatures: &mut [Signature],
    neighbours: &[(usize, usize)],
) {
    let framed = |i: usize| {
        let used = &paragraphs[i];
        !used.table && used.flow.as_ref().is_some_and(|f| f.frame.is_some())
    };
    let half = |at: usize| match (&paragraphs[at].flow, paragraphs[at].table) {
        (Some(flow), false) => flow.extra / 2,
        _ => 0,
    };
    let starts_frame = |at: usize| {
        let flow = paragraphs[at].flow.as_ref();
        flow.is_some_and(|f| f.starts_frame.is_some())
    };
    for &(before, i) in neighbours {
        let after = signatures[before].paragraph.space_after.unwrap_or(0);
        let space = after.max(signatures[i].paragraph.space_before.unwrap_or(0));
        // Which side Word puts what the text's lines have beyond it on.
        let multiple = |at: usize| spaced_below(&signatures[at]);
        match (framed(before), framed(i) || starts_frame(i)) {
            (false, true) if half(before) > 0 => {
                let space = match multiple(before) {
                    true => space.saturating_sub(half(before)),
                    false => space + half(before),
                };
                set_space(signatures, (before, i), space);
            }
            (true, false) if half(i) > 0 => {
                signatures[before].paragraph.space_after = Some(match multiple(i) {
                    true => space + half(i),
                    false => after.min(space.saturating_sub(half(i))),
                });
            }
            _ => {}
        }
    }
}

/// Whether Word puts what a paragraph's lines have beyond their text below
/// it, as it does where they are a multiple of single spacing.
fn spaced_below(signature: &Signature) -> bool {
    matches!(signature.paragraph.line, Some(LineHeight::Multiple(_)))
}

/// Sets the space between two paragraphs that follow each other, which in
/// Word is the larger of the one after the first and the one before the
/// second, on as few of them as it takes.
fn set_space(signatures: &mut [Signature], (before, i): (usize, usize), space: u32) {
    let after = signatures[before].paragraph.space_after.unwrap_or(0);
    let own = signatures[i].paragraph.space_before.unwrap_or(0);
    if space > after.max(own) {
        signatures[i].paragraph.space_before = Some(space);
    } else {
        signatures[before].paragraph.space_after = Some(after.min(space));
        signatures[i].paragraph.space_before = Some(own.min(space));
    }
}

/// The paragraphs and tables that follow each other in a story, without a
/// page's start or another story's box between them, in document order.
fn neighbours(paragraphs: &[ParagraphUse], starts: &[bool]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    // The paragraph, or table, that ends each story so far.
    let mut ended: HashMap<(usize, Option<Location>), usize> = HashMap::new();
    for (i, used) in paragraphs.iter().enumerate() {
        let Some(flow) = &used.flow else {
            continue;
        };
        let Some(before) = ended.insert(flow.story, i).filter(|_| !starts[i]) else {
            continue;
        };
        if box_between(paragraphs, before, i) {
            continue;
        }
        out.push((before, i));
    }
    out
}

/// Sets the spaces between text and the pictures, tables and lines of an
/// exact height beside it in a cell whose margins make up for the side Word
/// sets what the text's lines have beyond it on (D-1780-1): those have
/// nothing beyond them, so the space makes up for it there.
fn beside_others(
    paragraphs: &[ParagraphUse],
    signatures: &mut [Signature],
    neighbours: &[(usize, usize)],
) {
    let flow = |at: usize| paragraphs[at].flow.as_ref();
    let half = |at: usize| match flow(at) {
        Some(flow) if paragraphs[at].shared && flow.frame.is_none() => flow.extra / 2,
        _ => 0,
    };
    let other = |at: usize| {
        paragraphs[at].table
            || flow(at).is_some_and(|f| f.lines == Lines::Other && f.frame.is_none())
    };
    for &(before, i) in neighbours {
        let (text, above) = match (half(before), half(i)) {
            (1.., _) if other(i) => (before, true),
            (_, 1..) if other(before) => (i, false),
            _ => continue,
        };
        let after = signatures[before].paragraph.space_after.unwrap_or(0);
        let own = signatures[i].paragraph.space_before.unwrap_or(0);
        // A table's spaces are on the paragraphs beside it.
        let space = match (paragraphs[before].table, paragraphs[i].table) {
            (true, _) => own,
            (_, true) => after,
            _ => after.max(own),
        };
        // Above another thing, the text's lines lack the half that Word sets
        // above them, or have all of it where Word sets it below; below one,
        // the other way round.
        let space = match above != spaced_below(&signatures[text]) {
            true => space + half(text),
            false => space.saturating_sub(half(text)),
        };
        match (paragraphs[before].table, paragraphs[i].table) {
            (true, _) => signatures[i].paragraph.space_before = Some(space),
            (_, true) => signatures[before].paragraph.space_after = Some(space),
            _ => set_space(signatures, (before, i), space),
        }
    }
}

/// Sets the spaces around display formulas (D-1780-1): Word puts what the
/// lines of the text beside one have beyond it on one side only, and leaves
/// more room above a formula than Folio. Returns how much of the space
/// before each paragraph goes where it follows a formula, and how much more
/// each space between a text and a formula has than Folio's, by the paragraph
/// below it, as it was too small to lose it all, or less, where text below a
/// formula would stand lower than Folio's lines.
fn beside_formulas(
    paragraphs: &[ParagraphUse],
    signatures: &mut [Signature],
    neighbours: &[(usize, usize)],
    leading: &[Leading],
) -> (Vec<u32>, Vec<i32>) {
    let mut cut = vec![0; paragraphs.len()];
    let mut short = vec![0i32; paragraphs.len()];
    let lines = |at: usize| match (&paragraphs[at].flow, paragraphs[at].table) {
        (Some(flow), false) => flow.lines,
        _ => Lines::Other,
    };
    let frame = |at: usize| {
        let frame = paragraphs[at].flow.as_ref()?.frame.as_ref()?;
        Some((frame.location, frame.block))
    };
    let block = |at: usize| Some(&paragraphs[at].flow.as_ref()?.blocks.last()?.key);
    let in_row = |at: usize| match lines(at) {
        Lines::Formula(line) => line
            .in_row
            .map_or((None, None), |(a, b)| (Some(a), Some(b))),
        _ => (paragraphs[at].flow.as_ref()).map_or((None, None), |flow| flow.display),
    };
    // How much less space each formula has above it than in Folio.
    let mut taken: HashMap<usize, u32> = HashMap::new();
    for &(before, i) in neighbours {
        let after = signatures[before].paragraph.space_after.unwrap_or(0);
        let space = after.max(signatures[i].paragraph.space_before.unwrap_or(0));
        // Across a frame's edge the frame takes the text's share.
        let within = frame(before) == frame(i);
        let row = (in_row(before).1.zip(in_row(i).0)).filter(|_| block(before) != block(i));
        let changed = match (lines(before), lines(i)) {
            // The lines of one formula, each a paragraph.
            (Lines::Formula(_), Lines::Formula(line)) if block(before) == block(i) => {
                if let Some(&less) = taken.get(&before) {
                    taken.insert(i, less);
                }
                line.leading.saturating_sub(line.above)
            }
            // One display after another (D-1981-1).
            _ if row.is_some() => {
                let Some((under, over)) = row else {
                    continue;
                };
                if !within || framed_between(paragraphs, before, i) {
                    continue;
                }
                if let Lines::Formula(line) = lines(i) {
                    taken.insert(i, line.above);
                }
                // In the pieces of a fill, the formula's takes it.
                let pieced = |at: usize| {
                    let frame = paragraphs[at].flow.as_ref().and_then(|f| f.frame.as_ref());
                    frame.is_some_and(|frame| pieces(&paragraphs[at], frame))
                };
                under.apart(over, space, pieced(i))
            }
            (Lines::Text(_), Lines::Formula(line)) if within => {
                let own = space.saturating_add_signed(leading[before].below.max(0));
                let less = line.above + leading[before].below.min(0).unsigned_abs();
                let changed = own.saturating_sub(less);
                short[i] = less.saturating_sub(own) as i32;
                taken.insert(i, space.saturating_sub(changed));
                changed
            }
            (Lines::Formula(_), Lines::Text(_)) if within => {
                let half = leading[i].above.unsigned_abs();
                match leading[i].above >= 0 {
                    true => {
                        let added = half.min(taken.get(&before).copied().unwrap_or(0));
                        short[i] = -((half - added) as i32);
                        space + added
                    }
                    false => {
                        cut[i] = half;
                        short[i] = half.saturating_sub(space) as i32;
                        space.saturating_sub(half)
                    }
                }
            }
            _ => continue,
        };
        if changed.abs_diff(space) < LEAST_CHANGE {
            continue;
        }
        // A table's space is on the paragraph beside it, or, between two, on
        // the one that parts them ([`Made::table_gap`]).
        if paragraphs[i].table && !paragraphs[before].table {
            signatures[before].paragraph.space_after = Some(changed);
            continue;
        }
        if paragraphs[before].table {
            signatures[i].paragraph.space_before = Some(changed);
            continue;
        }
        // More space is the formula's own, so that text keeps its style.
        match changed > space && matches!(lines(before), Lines::Formula(_)) {
            true => signatures[before].paragraph.space_after = Some(changed),
            false => set_space(signatures, (before, i), changed),
        }
    }
    (cut, short)
}

/// Has the space above a display formula stand below the paragraph before
/// it: Word sets a formula lower by what its own space before adds, and what
/// follows it where it should be (measured, #1981). A table before it, or
/// the edge of a frame between them, has no such space to take it.
fn above_formulas(
    paragraphs: &[ParagraphUse],
    signatures: &mut [Signature],
    neighbours: &[(usize, usize)],
) {
    let frame = |at: usize| {
        let frame = paragraphs[at].flow.as_ref()?.frame.as_ref()?;
        Some((frame.location, frame.block))
    };
    for &(before, i) in neighbours {
        let formula = (paragraphs[i].flow.as_ref())
            .is_some_and(|flow| matches!(flow.lines, Lines::Formula(_)));
        if !formula || paragraphs[before].table || frame(before) != frame(i) {
            continue;
        }
        let own = signatures[i].paragraph.space_before.unwrap_or(0);
        let after = signatures[before].paragraph.space_after.unwrap_or(0);
        if own > after {
            signatures[before].paragraph.space_after = Some(own);
            signatures[i].paragraph.space_before = Some(0);
        }
    }
}

/// Sets the display formulas that nothing stands above, at the start of a
/// table's cell or of a page that a break starts, or below a table, as high as Folio does
/// (#1993). Word's line of one reaches further above it than Folio's, which
/// the space above others makes up for: here its own space before does, and
/// past that a multiple of single spacing, whose line is lower
/// ([`folio_ooxml::omml::lift`]). A cell would cut off what such a line has no
/// room for, so there its top margin gives all of it ([`Placed::over`]), and
/// what that has no room for the formula stands low by (#2057). What either
/// takes below the formula goes to the space there. Word also sets a formula
/// lower by twice its space before, but at a page's top, and what follows it
/// by once, so a formula that keeps one, as below a table, has half of it.
///
/// One in a frame, or in a box out of the flow, keeps its place, as the box
/// is made to fit it.
fn first_formulas(
    paragraphs: &[ParagraphUse],
    signatures: &mut [Signature],
    neighbours: &[(usize, usize)],
    starts: &[bool],
) {
    let above: HashMap<usize, usize> = neighbours.iter().map(|&(at, i)| (i, at)).collect();
    let below: HashMap<usize, usize> = neighbours.iter().copied().collect();
    let first = paragraphs.iter().position(|used| used.flow.is_some());
    for (i, used) in paragraphs.iter().enumerate() {
        let Some(flow) = &used.flow else {
            continue;
        };
        let Lines::Formula(line) = flow.lines else {
            continue;
        };
        if used.table || flow.frame.is_some() || flow.boxed || flow.story.1.is_some() {
            continue;
        }
        let mut own = signatures[i].paragraph.space_before.unwrap_or(0) as i32;
        // The space below what stands above it, but a table, is part of its
        // own in Word, and all there is where that is no larger.
        let over = above.get(&i).filter(|&&at| !paragraphs[at].table);
        let held = over.map(|&at| signatures[at].paragraph.space_after.unwrap_or(0));
        if let Some(held) = held {
            own -= held as i32;
            if own <= 0 {
                continue;
            }
        }
        // The shapes behind it are set from all of the space above it.
        if used.anchors && own > 0 && (!starts[i] || Some(i) == first) {
            continue;
        }
        // Folio drops the space at the top of a page, but the first.
        let own = if starts[i] && Some(i) != first {
            0
        } else {
            own
        };
        // One below a box in a cell of its own is not first either.
        // Nothing below a table makes up for Word's line either.
        let leads = match above.get(&i) {
            _ if starts[i] => true,
            // [`beside_formulas`] took it off below one that ends with a
            // display.
            Some(&at) => {
                let table = paragraphs[at].flow.as_ref();
                let row =
                    table.is_some_and(|flow| flow.frame.is_none() && flow.display.1.is_some());
                held.is_none() && !(row && !framed_between(paragraphs, at, i))
            }
            None => flow.cell != 0 && !follows(paragraphs, i),
        };
        let past = line.past() - used.held as i32;
        let wanted = own - if leads { past } else { 0 };
        let wanted = match wanted.unsigned_abs() < LEAST_CHANGE {
            true => 0,
            false => wanted,
        };
        let mut more = 0;
        let before = match wanted {
            0.. if starts[i] => wanted,
            0.. => {
                more = wanted - wanted / 2;
                wanted / 2
            }
            // A cell cuts off what a lower line has no room for.
            _ if flow.cell != 0 => 0,
            _ => {
                let (multiple, below) = line.raise(wanted.unsigned_abs());
                signatures[i].paragraph.line = Some(multiple);
                more = below as i32;
                0
            }
        };
        let before = before.unsigned_abs() + held.unwrap_or(0);
        signatures[i].paragraph.space_before = Some(before);
        if more > 0 {
            let next = below.get(&i).filter(|&&at| !paragraphs[at].table);
            let next = next.and_then(|&at| signatures[at].paragraph.space_before);
            let after = &mut signatures[i].paragraph.space_after;
            *after = Some(after.unwrap_or(0).max(next.unwrap_or(0)) + more.unsigned_abs());
        }
    }
}

/// Adds the room that Folio's lines have for a marker larger than its text,
/// and Word's have not, to the spaces around its paragraph (D-2050-1): on top
/// of the larger of the two between it and what is beside it, which is the
/// one Word takes. A frame ends inside those spaces, so one that starts or
/// ends with such a paragraph leaves the room out there.
fn larger_markers(
    paragraphs: &[ParagraphUse],
    signatures: &mut [Signature],
    neighbours: &[(usize, usize)],
) {
    let above: HashMap<usize, usize> = neighbours.iter().map(|&(at, i)| (i, at)).collect();
    let below: HashMap<usize, usize> = neighbours.iter().copied().collect();
    let frame = |at: usize| {
        let frame = paragraphs[at].flow.as_ref()?.frame.as_ref()?;
        Some((frame.location, frame.block))
    };
    // Whether the space on the side of what is `beside` paragraph `i` is
    // inside its frame, if it has one.
    let inside = |i: usize, beside: Option<&usize>| {
        frame(i).is_none() || beside.is_some_and(|&at| frame(at) == frame(i))
    };
    let room = |i: usize| match &paragraphs[i].flow {
        Some(flow) if !paragraphs[i].table && !paragraphs[i].exact => {
            let (over, under) = flow.marker;
            (
                if inside(i, above.get(&i)) { over } else { 0 },
                if inside(i, below.get(&i)) { under } else { 0 },
            )
        }
        _ => (0, 0),
    };
    let after = |signatures: &[Signature], i: usize| match paragraphs[i].table {
        true => 0,
        false => signatures[i].paragraph.space_after.unwrap_or(0),
    };
    let before = |signatures: &[Signature], i: usize| match paragraphs[i].table {
        true => 0,
        false => signatures[i].paragraph.space_before.unwrap_or(0),
    };
    for i in 0..paragraphs.len() {
        let (over, under) = room(i);
        if over > 0 {
            let held = above.get(&i).map_or(0, |&at| after(signatures, at));
            let own = before(signatures, i).max(held);
            signatures[i].paragraph.space_before = Some(own + over);
        }
        if under > 0 {
            let next = below.get(&i).map_or(0, |&at| before(signatures, at));
            let own = after(signatures, i).max(next);
            signatures[i].paragraph.space_after = Some(own + under);
        }
    }
}

/// Whether anything of its story stands before paragraph `i`.
fn follows(paragraphs: &[ParagraphUse], i: usize) -> bool {
    let story = |used: &ParagraphUse| used.flow.as_ref().map(|f| f.story);
    let own = story(&paragraphs[i]);
    paragraphs[..i].iter().rev().any(|used| story(used) == own)
}

/// Sets the space above the display formulas of footnotes as Folio does
/// (#1993), whose text Word sets with all that its lines have beyond it above
/// it: between a text and a formula, half of that; between two displays, and
/// the lines of one, what Folio has. What Word's line reaches further than
/// Folio's comes off it, and past that the formula goes up in its line.
fn note_formulas(paragraphs: &[ParagraphUse], signatures: &mut [Signature]) {
    // What each note, and each cell in one, ends with so far.
    let mut ended: HashMap<(Location, usize), usize> = HashMap::new();
    for (i, used) in paragraphs.iter().enumerate() {
        let Some(own) = &used.noted else {
            // A space or a line of an answer, in some note.
            if used.flow.is_none() {
                ended.clear();
            }
            continue;
        };
        let before = ended.insert(own.place, i);
        let (Some(before), Lines::Formula(line)) = (before, own.lines) else {
            continue;
        };
        let Some(above) = &paragraphs[before].noted else {
            continue;
        };
        let space = match above.lines {
            Lines::Text(_) => above.half as i32 - line.past(),
            Lines::Formula(_) if above.block == own.block => {
                line.leading as i32 - line.above as i32
            }
            Lines::Formula(_) | Lines::Other => match above.under.zip(line.in_row) {
                Some((under, (over, _))) => {
                    under.apart(over, 0, true) as i32 - under.past - over.past
                }
                // Below a picture, it keeps the text's line.
                None => {
                    signatures[i].paragraph.line = Some(line.text);
                    continue;
                }
            },
        };
        // On the paragraph above, as in the body.
        let after = &mut signatures[before].paragraph.space_after;
        *after = Some(after.unwrap_or(0) + space.max(0).unsigned_abs());
        // Only the first line's kind is known, and what the others lack is
        // no more than a leading near none.
        if space <= -(LEAST_CHANGE as i32) && above.block != own.block {
            let (multiple, below) = line.raise(space.unsigned_abs());
            signatures[i].paragraph.line = Some(multiple);
            signatures[i].paragraph.space_after = Some(below);
        }
    }
}

/// Whether the padding or border of a block that ends or starts between
/// displays `before` and `i`, but for their own, stands between them.
fn framed_between(paragraphs: &[ParagraphUse], before: usize, i: usize) -> bool {
    let around = |at: usize| {
        let blocks = paragraphs[at].flow.as_ref().map(|f| &f.blocks[..]);
        blocks.and_then(|b| b.split_last()).map_or(&[][..], |b| b.1)
    };
    let (above, below) = (around(before), around(i));
    let shared = (above.iter().zip(below))
        .take_while(|(a, b)| a.key == b.key)
        .count();
    above[shared..].iter().any(|b| b.inset.1 != 0) || below[shared..].iter().any(|b| b.inset.0 != 0)
}

/// Whether `frame`, that of paragraph `used`, is a fill without a border in
/// a table's cell, whose display formulas Word shades wider than its text
/// ([`part_formulas`]).
fn pieces(used: &ParagraphUse, frame: &Framed) -> bool {
    let flow = used.flow.as_ref();
    !frame.bordered
        && !frame.borders.behind
        && frame.fill.is_some()
        && flow.is_some_and(|f| f.cell != 0)
}

/// Draws the fills in table cells that hold display formulas in pieces that
/// meet (D-1941-1). Word shades a formula on a line of its own past the text
/// above and below it by its frame's sides, whatever its indents (#1767), so
/// a formula's piece has none, and the spaces beside it, which Word leaves
/// white between two frames, are its own top and foot, hairlines in the
/// fill's colour as a fill's padding is. What Word leaves more above and
/// below a formula than Folio comes off the space below it, and what that
/// does not have off the next one's, at last off the fill's foot, so that it
/// is as high as Folio's. A fill with a border of its own keeps one frame,
/// which restyling its style reaches whole (D-1740-1).
fn part_formulas(
    paragraphs: &[ParagraphUse],
    signatures: &mut [Signature],
    runs: &mut [Whole],
    edges: &mut [FrameEdges],
    neighbours: &[(usize, usize)],
    (leading, short, cut): (&[Leading], &[i32], &mut [u32]),
) {
    let formula = |i: usize| match paragraphs[i].flow.as_ref().map(|f| f.lines) {
        Some(Lines::Formula(line)) => Some(line),
        _ => None,
    };
    for run in runs.iter_mut() {
        let of = &run.paragraphs;
        let (first, last) = (of[0], of[of.len() - 1]);
        if !pieces(&paragraphs[first], &run.frame) || !of.iter().any(|&i| formula(i).is_some()) {
            continue;
        }
        let (fill, most) = (run.frame.fill, run.frame.borders.most_space());
        let flow = paragraphs[first].flow.as_ref();
        let inset = flow
            .and_then(|f| f.blocks.get(run.frame.block))
            .map_or((0, 0), |b| b.inset);
        let whole = edges[first].around(run.frame.borders, fill);
        // How much higher Word's box is than Folio's down to here.
        let raised = match formula(first) {
            Some(_) => 0,
            None => leading[first].at_top(),
        };
        let lowered = match formula(last) {
            Some(_) => 0,
            None => leading[last].at_foot(),
        };
        let mut over = (room(whole.top) + room(whole.bottom)) as i32
            - (inset.0 + inset.1 + edges[first].above + edges[last].below) as i32
            - (raised - lowered);
        // As many whole points off a side as it has, or onto it as Word sets.
        let closer = |over: &mut i32, side: Option<FrameSide>| {
            let points = (*over as f64 / 20.0).round() as i32;
            let points = side.map_or(0, |side| {
                let space = side.space as i32;
                points.clamp(space - most as i32, space)
            });
            *over -= points * 20;
            points
        };
        // Word's room above a formula that starts the box, off its top.
        let mut top = Edge::Outer(0);
        if let Some(line) = formula(first) {
            let mut above = line.above as i32 + line.more.0;
            top = Edge::Outer(closer(&mut above, whole.top));
            over += above;
        }
        let mut pieces: Vec<(Vec<usize>, Piece)> = Vec::new();
        let mut meets = true;
        for &i in of {
            let is = formula(i);
            let Some((before, piece)) = pieces.last_mut() else {
                let bottom = Edge::Outer(0);
                let formula = is.is_some();
                pieces.push((
                    vec![i],
                    Piece {
                        formula,
                        top,
                        bottom,
                    },
                ));
                continue;
            };
            let at = before[before.len() - 1];
            let above = &signatures[at].paragraph;
            let own = signatures[i].paragraph.space_before.unwrap_or(0);
            let space = above.space_after.unwrap_or(0).max(own);
            // The formula starts or goes on; one line of it follows another
            // as it did.
            let same = |i: usize| paragraphs[i].flow.as_ref().and_then(|f| f.blocks.last());
            let goes_on = is.is_some()
                && formula(at).is_some()
                && same(at).map(|b| &b.key) == same(i).map(|b| &b.key);
            if goes_on {
                before.push(i);
                continue;
            }
            // What Word has too much so far comes off the space beside a
            // formula, as far as there is any.
            let mut wanted = space as i32;
            over += formula(at).map_or(0, |line| line.more.1);
            over += is.map_or(0, |line| line.more.0);
            over += match (is, formula(at)) {
                (Some(line), Some(_)) => line.above as i32,
                (None, None) => 0,
                _ => short[i],
            };
            if is.is_some() || formula(at).is_some() {
                let taken = over.min(wanted);
                wanted -= taken;
                over -= taken;
            }
            let wanted = wanted.max(0).unsigned_abs();
            if is.is_some() == piece.formula {
                if wanted != space {
                    set_space(signatures, (at, i), wanted);
                }
                before.push(i);
                continue;
            }
            // The formula's piece holds the space between the two, as far as
            // Word sets a side from it, and the text's what is more; past
            // that it stays white.
            let gap = Edge::Inner(wanted);
            let held = room(gap.side(None, fill, most));
            let more = Edge::Inner(match held >= most * 20 {
                true => wanted.saturating_sub(held),
                false => 0,
            });
            let held = held + room(more.side(None, fill, most));
            let rest = match held >= 2 * most * 20 {
                true => wanted.saturating_sub(held),
                false => 0,
            };
            meets &= rest == 0;
            signatures[at].paragraph.space_after = Some(rest);
            signatures[i].paragraph.space_before = Some(0);
            // Nor does a run-in heading there keep its own.
            cut[i] = u32::MAX;
            over += (held + rest) as i32 - wanted as i32;
            let formula = is.is_some();
            let (above, top) = match formula {
                true => (more, gap),
                false => (gap, more),
            };
            piece.bottom = above;
            let bottom = Edge::Outer(0);
            pieces.push((
                vec![i],
                Piece {
                    formula,
                    top,
                    bottom,
                },
            ));
        }
        if let Some(line) = formula(last) {
            over += line.more.1;
        }
        if let Some((_, piece)) = pieces.last_mut() {
            piece.bottom = Edge::Outer(closer(&mut over, whole.bottom));
        }
        for (of, piece) in pieces {
            for i in of {
                edges[i].piece = Some(piece);
            }
        }
        run.pieced = meets;
    }
    // Two fills one after the other whose pieces that touch look the same,
    // which Word would join, though the frames do not.
    let of: HashMap<usize, &Whole> = (runs.iter())
        .filter(|run| run.paragraphs.iter().any(|&i| edges[i].piece.is_some()))
        .flat_map(|run| run.paragraphs.iter().map(move |&i| (i, run)))
        .collect();
    for &(before, i) in neighbours {
        let (Some(first), Some(second)) = (of.get(&before), of.get(&i)) else {
            continue;
        };
        let look = |at: usize, run: &Whole| {
            (
                edges[at].around(run.frame.borders, run.frame.fill),
                edges[at].shifted,
            )
        };
        if frame_of(&paragraphs[before]) != frame_of(&paragraphs[i])
            && look(before, first) == look(i, second)
        {
            let shifted = !edges[i].shifted;
            for &at in &second.paragraphs {
                edges[at].shifted = shifted;
            }
        }
    }
}

/// How much more of what its lines have beyond their text Folio sets above
/// the first line of a paragraph of text and below its last than Word, in
/// twentieths of a point: negative where Word sets more there.
#[derive(Debug, Clone, Copy, Default)]
struct Leading {
    above: i32,
    below: i32,
    /// Whether its lines are exact ones: Word sets what others have above
    /// their text out of a frame they start, and exact lines whole in it.
    exact: bool,
}

impl Leading {
    /// How much more room Word leaves below it than Folio at the foot of a
    /// frame, which is less below an exact line.
    fn at_foot(self) -> i32 {
        match self.exact {
            true => -self.below,
            false => (-self.below).max(0),
        }
    }

    /// How much more Folio sets above it than Word at the top of a frame.
    fn at_top(self) -> i32 {
        match self.exact {
            true => self.above,
            false => self.above.max(0),
        }
    }
}

/// The [`Leading`] of each paragraph, with the lines of those in a frame that
/// have a high line in `signatures`. A multiple of single spacing, which text
/// in a frame has (D-1763-1), makes a line with a fraction or a picture
/// higher than Folio's, so such a paragraph keeps its lines at least as high
/// as Folio's, as in a cell (D-1780-1). A high line has nothing beyond what
/// it holds. Word sets what the first line of a frame has out of it, so one
/// that starts its frame with a line of text alone stays a multiple, and so
/// does one that ends Word's own frame with one. The borders of that stand as
/// far off a high line as off text, so that they are the main style's and
/// restyling it reaches them: a high line counts there as text half its
/// leading lower, which leaves the frame as high as Folio's.
fn share_leading(
    paragraphs: &[ParagraphUse],
    signatures: &mut [Signature],
    neighbours: &[(usize, usize)],
) -> Vec<Leading> {
    // The paragraphs below text or a formula in their frame.
    let led: HashSet<usize> = (neighbours.iter())
        .filter(|&&(before, i)| {
            let lines = paragraphs[before].flow.as_ref().map(|f| f.lines);
            frame_of(&paragraphs[before]) == frame_of(&paragraphs[i])
                && matches!(lines, Some(Lines::Text(_) | Lines::Formula(_)))
        })
        .map(|&(_, i)| i)
        .collect();
    // The paragraph each frame's foot is set by, past lines of an exact
    // height, as [`frame_edges`] takes it.
    let feet: HashMap<_, usize> = (paragraphs.iter().enumerate())
        .filter(|(_, used)| !used.table && !used.exact)
        .filter_map(|(i, used)| Some((frame_of(used)?, i)))
        .collect();
    let leading = |(i, used): (usize, &ParagraphUse)| {
        let Some(flow) = used.flow.as_ref().filter(|_| !used.table) else {
            return Leading::default();
        };
        let half = (flow.extra / 2) as i32;
        let high = used.high.filter(|_| flow.frame.is_some());
        let (first, last) = high.unwrap_or((false, false));
        let own = (flow.frame.as_ref()).is_some_and(|frame| !frame.borders.behind);
        let closes = own && frame_of(used).is_some_and(|frame| feet.get(&frame) == Some(&i));
        let lower = if own { half } else { 0 };
        if let Some(least) = flow.least.filter(|_| high.is_some())
            && (first || led.contains(&i))
            && (last || !closes)
        {
            signatures[i].paragraph.line = Some(least);
            return Leading {
                above: if first { lower } else { -half },
                below: if last { -lower } else { half },
                exact: false,
            };
        }
        match spaced_below(&signatures[i]) {
            true => Leading {
                above: half,
                below: if last { -2 * half - lower } else { -half },
                exact: false,
            },
            false => Leading {
                above: -half,
                below: half,
                exact: matches!(signatures[i].paragraph.line, Some(LineHeight::Exact(_))),
            },
        }
    };
    paragraphs.iter().enumerate().map(leading).collect()
}

/// The frame a paragraph is written in, by the block that has it.
fn frame_of(used: &ParagraphUse) -> Option<(Location, usize)> {
    let frame = used.flow.as_ref()?.frame.as_ref()?;
    Some((frame.location, frame.block))
}

/// Sets the spaces between the paragraphs of text of a frame of which one has
/// a high line or exact ones, in `signatures`: Word sets what the lines of the two have
/// beyond their text on other sides ([`share_leading`]). Returns by how much
/// the space before each paragraph changed.
fn beside_high(
    paragraphs: &[ParagraphUse],
    signatures: &mut [Signature],
    neighbours: &[(usize, usize)],
    leading: &[Leading],
) -> Vec<i32> {
    let mut moved = vec![0; paragraphs.len()];
    let text = |used: &ParagraphUse| {
        let lines = used.flow.as_ref().map(|f| f.lines);
        !used.table && matches!(lines, Some(Lines::Text(_)))
    };
    let high = |used: &ParagraphUse| used.high.is_some();
    for &(before, i) in neighbours {
        let (above, below) = (&paragraphs[before], &paragraphs[i]);
        let more = leading[before].below + leading[i].above;
        if more == 0
            || !(high(above) || high(below) || leading[before].exact || leading[i].exact)
            || !text(above)
            || !text(below)
            || frame_of(above).is_none()
            || frame_of(above) != frame_of(below)
        {
            continue;
        }
        let after = signatures[before].paragraph.space_after.unwrap_or(0);
        let space = after.max(signatures[i].paragraph.space_before.unwrap_or(0));
        let set = space.checked_add_signed(more).unwrap_or(0);
        moved[i] = set as i32 - space as i32;
        set_space(signatures, (before, i), set);
    }
    moved
}

/// Whether a box in a cell of its own, as a rounded one is, stands between
/// the paragraphs `before` and `after` of one story.
fn box_between(paragraphs: &[ParagraphUse], before: usize, after: usize) -> bool {
    let Some(flow) = &paragraphs[after].flow else {
        return false;
    };
    let between = |used: &ParagraphUse| {
        let box_in = |f: &Flow| f.story.0 != flow.story.0 && f.story.1 == flow.story.1;
        (used.flow.as_ref()).is_some_and(|f| f.boxed == flow.boxed && box_in(f))
    };
    !paragraphs[before].table && paragraphs[before + 1..after].iter().any(between)
}

/// The space before the paragraph after an empty one that stands for the top
/// of a frame that shapes draw ([`Flow::starting_frame`]), in `signatures`:
/// where that has no border or padding, it is above the frame, as it
/// collapses through its edge, and half the leading of a line of text stands
/// above the text, as a frame's border otherwise has it (D-1763-1).
fn below_struts(paragraphs: &[ParagraphUse], signatures: &mut [Signature], leading: &[Leading]) {
    let mut ended: HashMap<(usize, Option<Location>), usize> = HashMap::new();
    for (i, used) in paragraphs.iter().enumerate() {
        let Some(flow) = &used.flow else {
            continue;
        };
        let before = ended.insert(flow.story, i);
        let strut = before.and_then(|at| Some((at, paragraphs[at].flow.as_ref()?.starts_frame?)));
        let Some((strut, flat)) = strut else {
            continue;
        };
        // A table's space above is on the strut already.
        if used.table {
            let strut = &mut signatures[strut].paragraph;
            if let Some(space) = strut.space_after.filter(|_| flat) {
                strut.space_before = Some(strut.space_before.unwrap_or(0).max(space));
                strut.space_after = Some(0);
            }
            continue;
        }
        let mut space = signatures[i].paragraph.space_before.unwrap_or(0);
        if flat {
            let above = &mut signatures[strut].paragraph.space_before;
            *above = Some(above.unwrap_or(0).max(space));
            space = 0;
        }
        signatures[i].paragraph.space_before = Some(match flow.lines {
            Lines::Text(_) => space.saturating_add_signed(leading[i].at_top()),
            // Less what Word leaves above a formula itself (D-1780-1).
            Lines::Formula(line) => space.saturating_sub(line.above),
            Lines::Other => space,
        });
    }
}

/// The border and padding above and below what shapes behind the text frame
/// (D-1767-1), in `signatures`: Word draws no side there, so they are in
/// the spaces before its first paragraph and after its last, on top of the
/// space Word would set beside it, the greater of the two that meet there.
/// Above text, a line no one sees holds it instead, where Word sets one that
/// far off, as it drops the space before at the top of a page; above a
/// formula that line would stand out of the shapes, as its frame does. The
/// padding of the blocks inside, which Word's paragraphs do not have, is in
/// their spaces too, so that the text fills the shapes.
/// `starts` says which paragraphs start a page.
fn beside_shapes(
    paragraphs: &[ParagraphUse],
    signatures: &mut [Signature],
    ends: &Ends<'_>,
    starts: &[bool],
    edges: &[FrameEdges],
    leading: &[Leading],
    moved: &[i32],
) {
    let room = |i: usize| {
        let used = &paragraphs[i];
        let flow = used.flow.as_ref().filter(|_| !used.table);
        let frame = flow.and_then(|f| f.frame.as_ref().filter(|f| f.borders.behind));
        let block = flow
            .zip(frame)
            .and_then(|(f, frame)| f.blocks.get(frame.block));
        // A ruled line has no style's, and the first is taller by what is
        // above it.
        let borders = match used.exact {
            true => frame.map(|f| f.borders),
            false => signatures[i].paragraph.borders,
        };
        let (Some(block), Some(borders)) = (block, borders) else {
            return (0, 0);
        };
        let (first, last) = ends[&block.key];
        let (above, below) = borders.height();
        let above = if used.exact { 0 } else { above };
        let at = |edge: usize, height: i32| match edge == i {
            true => height.unsigned_abs(),
            false => 0,
        };
        (at(first, above), at(last, below))
    };
    let rooms: Vec<(u32, u32)> = (0..paragraphs.len()).map(room).collect();
    // The border and padding above and below each paragraph of the blocks it
    // starts and ends inside such a frame.
    let inner = |i: usize| {
        let flow = paragraphs[i].flow.as_ref().filter(|_| !paragraphs[i].table);
        let frame = flow.and_then(|f| f.frame.as_ref().filter(|f| f.borders.behind));
        let (Some(flow), Some(frame)) = (flow, frame) else {
            return (0, 0);
        };
        let inside = || flow.blocks.iter().skip(frame.block + 1);
        let above = inside().filter(|b| ends[&b.key].0 == i).map(|b| b.inset.0);
        let below = inside().filter(|b| ends[&b.key].1 == i).map(|b| b.inset.1);
        (above.sum::<u32>(), below.sum::<u32>())
    };
    let inner: Vec<(u32, u32)> = (0..paragraphs.len()).map(inner).collect();
    // The paragraph, or table, that ends each story so far.
    let mut ended: HashMap<(usize, Option<Location>), usize> = HashMap::new();
    for (i, used) in paragraphs.iter().enumerate() {
        let Some(flow) = &used.flow else {
            continue;
        };
        let before = (ended.insert(flow.story, i))
            .filter(|&before| !starts[i] && !box_between(paragraphs, before, i));
        let own = signatures[i].paragraph.space_before.unwrap_or(0);
        let (after, below) = before.map_or((0, 0), |at| {
            (
                signatures[at].paragraph.space_after.unwrap_or(0),
                rooms[at].1 + inner[at].1,
            )
        });
        let above = rooms[i].0;
        if above + inner[i].0 > 0 {
            let paragraph = &mut signatures[i].paragraph;
            let top = paragraph
                .borders
                .as_mut()
                .filter(|_| above > 0 && flow.text);
            let rest = top.and_then(|borders| borders.hold_top()).unwrap_or(above);
            if let Some(borders) = &mut paragraph.borders {
                borders.below_top = rest + inner[i].0;
            }
            paragraph.space_before = Some(own.max(after) + below + rest + inner[i].0);
        } else if let Some(before) = before.filter(|_| below > 0 && !used.table) {
            signatures[before].paragraph.space_after = Some(own.max(after));
        }
    }
    // Where ruled lines end the block, what stands above its first line of
    // text beyond layout's room there comes off below what the lines follow,
    // and what that lacks below the last of them.
    let mut rest: Vec<(usize, u32)> = Vec::new();
    for (i, used) in paragraphs.iter().enumerate() {
        let frame = (used.flow.as_ref()).and_then(|f| Some((f, f.frame.as_ref()?)));
        let Some((flow, frame)) = frame.filter(|(_, f)| f.borders.behind && used.exact) else {
            continue;
        };
        let Some(&(first, last)) = flow.blocks.get(frame.block).and_then(|b| ends.get(&b.key))
        else {
            continue;
        };
        let written = |at: &usize| {
            let used = &paragraphs[*at];
            !used.exact && (used.flow.as_ref()).is_some_and(|f| f.story == flow.story)
        };
        let Some(above) = (first..i).rfind(written).filter(|_| last == i) else {
            continue;
        };
        let strut = (paragraphs[first].flow.as_ref()).is_some_and(|f| f.starts_frame.is_some());
        let text = |at: &usize| {
            let used = &paragraphs[*at];
            !used.table && used.flow.as_ref().is_some_and(|f| f.text)
        };
        let raised = match strut {
            // As [`below_struts`] sets it.
            true => (first..i)
                .find(written)
                .filter(text)
                .map_or(0, |at| leading[at].at_top()),
            false => edges[above].raised,
        };
        // Lines higher than their text moved what follows them too.
        let between: i32 = (first + 1..i).filter(written).map(|at| moved[at]).sum();
        // As does a multiple of single spacing on a high line at a foot.
        let grown = |at: usize| {
            let high = paragraphs[at].high.is_some_and(|(_, last)| last);
            match high && spaced_below(&signatures[at]) {
                true => paragraphs[at].flow.as_ref().map_or(0, |f| f.extra as i32),
                false => 0,
            }
        };
        let grown: i32 = (first..i).filter(written).map(grown).sum();
        let raised = raised + between + grown;
        let after = signatures[above].paragraph.space_after.unwrap_or(0) as i32;
        signatures[above].paragraph.space_after = Some((after - raised).max(0).unsigned_abs());
        rest.push((i, (raised - after).max(0).unsigned_abs()));
    }
    let below = rooms.iter().zip(&inner).map(|(a, b)| a.1 + b.1);
    for (signature, below) in signatures.iter_mut().zip(below) {
        if below > 0 {
            let after = signature.paragraph.space_after.unwrap_or(0);
            signature.paragraph.space_after = Some(after + below);
        }
    }
    for (last, rest) in rest {
        let after = &mut signatures[last].paragraph.space_after;
        *after = after.map(|after| after.saturating_sub(rest));
    }
}

/// The spaces at the edges of Word table cells, in `signatures`, as
/// Folio's layout has them ([`CellEdges`]): none at the top and foot of a
/// grid's cell, and the space between a template's header and its body
/// the greater of the two that meet there, not their sum.
fn cell_edges(
    paragraphs: &[ParagraphUse],
    signatures: &mut [Signature],
    ends: &CellEnds,
    dropped: &Dropped,
) {
    // A table's spaces go on the paragraphs beside it in the cell, so one at
    // an edge has none to drop.
    for &at in dropped.above.iter().filter(|&&at| !paragraphs[at].table) {
        signatures[at].paragraph.space_before = Some(0);
    }
    for &at in dropped.below.iter().filter(|&&at| !paragraphs[at].table) {
        signatures[at].paragraph.space_after = Some(0);
    }
    let mut cells: Vec<(usize, usize)> = ends.values().copied().collect();
    cells.sort_unstable();
    for (first, _) in cells {
        let Some(CellEdges::Body(header)) = paragraphs[first].flow.as_ref().map(|f| f.edges) else {
            continue;
        };
        let Some(&(_, end)) = ends.get(&header) else {
            continue;
        };
        if paragraphs[first].table || paragraphs[end].table {
            continue;
        }
        let after = signatures[end].paragraph.space_after.unwrap_or(0);
        let space = &mut signatures[first].paragraph.space_before;
        let before = space.unwrap_or(0);
        *space = Some(before.max(after) - after);
    }
}

/// Whether each paragraph hyphenates, in `signatures`, where any does,
/// and whether any does (SPEC §7.2, §11.2): as its innermost block's
/// `hyphenate` says, or for `auto` where its `justify` is on (outside the
/// body's flow, as its own style says, else where it is justified). Where
/// none does,
/// Word's automatic hyphenation stays off and no paragraph says anything
/// of it. Ruled lines and kept space, which hold no text, say nothing.
fn hyphenation(paragraphs: &[ParagraphUse], signatures: &mut [Signature]) -> bool {
    let mut any = false;
    for (used, signature) in paragraphs.iter().zip(signatures.iter_mut()) {
        if used.table || used.exact {
            continue;
        }
        let paragraph = &mut signature.paragraph;
        let hyphenate = used
            .flow
            .as_ref()
            .map(|f| f.hyphenate)
            .or(paragraph.hyphenate)
            .unwrap_or(paragraph.align == Some(Align::Justify));
        paragraph.hyphenate = Some(hyphenate);
        any |= hyphenate;
    }
    if !any {
        for signature in signatures {
            signature.paragraph.hyphenate = None;
        }
    }
    any
}

/// A paragraph that takes a style of a source.
#[derive(Debug, Clone)]
struct ParagraphUse {
    source: StyleSource,
    signature: Signature,
    mask: Mask,
    /// The source of its nearest exported ancestor, other than its own.
    ancestor: Option<StyleSource>,
    /// For a paragraph of the body, the blocks around it, which give its
    /// signature its paragraph formatting.
    flow: Option<Flow>,
    /// For a paragraph of a footnote, its place in it.
    noted: Option<InNote>,
    /// Whether its lines are of an exact height, as a ruled line's and a
    /// kept space's are: its signature is its source's main one with only
    /// the spaces and page break its place gives, without keeps, and it
    /// does not count towards which signature is the main one.
    exact: bool,
    /// Whether it is no paragraph but the mark of a table, where the table
    /// stands: it takes no style, and the page break its place gives goes
    /// before the table ([`Made::starts_page`]).
    table: bool,
    /// The level of the Word list it is an item of, if it is one, which
    /// its style numbers where every paragraph of that style is an item of
    /// that level: among a named source's paragraphs that are not all
    /// items, the items of each level take a style of their own.
    numbered: Option<u8>,
    /// How much further down it stands than its place gives, as the first
    /// paragraph of a cell beside one with less room above its text, in
    /// twentieths of a point (D-1780-1).
    lowered: u32,
    /// How much of the room Word leaves above it, as a formula that starts a
    /// cell, the cell's top margin makes up for, in twentieths of a point
    /// (D-1993-1).
    held: u32,
    /// Whether an element's box or backdrop that shapes draw is anchored at
    /// it, by its space before ([`super::backdrop::settle`]).
    anchors: bool,
    /// Whether its first line and its last hold a formula or a picture that
    /// makes them higher than its text does, where one of its lines does.
    high: Option<(bool, bool)>,
    /// Whether it is in a cell whose margins make up for the side Word sets
    /// what its lines have beyond their text on (D-1780-1).
    shared: bool,
}

/// The character style a run takes, as [`Styles`] noted it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CharacterRef {
    /// That of the inline element it is in, by the index
    /// [`Styles::character`] gave.
    Inline(usize),
    /// The one that follows the style of a noted paragraph, by the
    /// paragraph's index ([`Styles::separator`]).
    Separator(usize),
}

/// An instance of an inline element with an export name.
#[derive(Debug, Clone)]
struct CharacterUse {
    name: String,
    /// What it changes of the text around it.
    signature: RunFormat,
    mask: Mask,
    /// The export name of its nearest exported inline ancestor, other
    /// than its own.
    ancestor: Option<String>,
}

/// The prefix of the provisional id a paragraph's draft takes until the
/// styles are made: no style id has it, as ids are letters and digits.
const PROVISIONAL: char = '\u{1}';

/// The index of the noted paragraph a provisional id stands for.
fn provisional(id: &str) -> Option<usize> {
    id.strip_prefix(PROVISIONAL)?.parse().ok()
}

/// The styles a document's text takes, gathered as the body is written and
/// made once every paragraph and run is known ([`Styles::make`]).
#[derive(Debug, Default)]
pub(super) struct Styles {
    paragraphs: Vec<ParagraphUse>,
    characters: Vec<CharacterUse>,
    character_at: HashMap<Location, usize>,
    /// The paragraphs whose run-in element has a separator after it, by
    /// index.
    separators: Vec<usize>,
    /// Whether the text [`Styles::make`] made styles for hyphenates
    /// anywhere, which turns Word's automatic hyphenation on.
    hyphenate: std::cell::Cell<bool>,
    /// Whether a list's items take a style of their own among paragraphs
    /// of their source that are not items, so that it can number them:
    /// not on a Word template, whose styles no list is linked to.
    items_apart: bool,
}

impl Styles {
    /// Styles that put list items apart as `items_apart` says.
    pub(super) fn new(items_apart: bool) -> Self {
        Self {
            items_apart,
            ..Self::default()
        }
    }

    /// Whether the text hyphenates anywhere, once the styles are made.
    pub(super) fn hyphenate(&self) -> bool {
        self.hyphenate.get()
    }

    /// Notes a paragraph of a source and signature, and returns the
    /// provisional id its draft takes.
    pub(super) fn paragraph(
        &mut self,
        source: StyleSource,
        signature: Signature,
        mask: Mask,
        ancestor: Option<StyleSource>,
    ) -> String {
        self.note(source, signature, mask, ancestor, None)
    }

    /// Notes a paragraph of `Normal` whose lines are of an exact height,
    /// as a ruled line's and a kept space's are, among the blocks `flow`
    /// gives, and returns the provisional id its draft takes: it is in
    /// `Normal`'s formatting without its keeps and with only the spaces and
    /// page break its place in the blocks gives, so that it is as tall as
    /// its lines.
    ///
    /// Its style indents it by `sides` ([`super::numbering::Place::sides`]).
    pub(super) fn exact_paragraph(
        &mut self,
        defaults: &Defaults,
        flow: Option<Flow>,
        sides: (i32, i32),
    ) -> String {
        let source = StyleSource::Builtin(BuiltinStyle::Normal);
        let signature = Signature {
            sides,
            ..Signature::defaults(defaults)
        };
        let id = self.note(source, signature, 0, None, flow);
        if let Some(last) = self.paragraphs.last_mut() {
            last.exact = true;
        }
        id
    }

    /// Notes where a table stands among the blocks `flow` gives, and
    /// returns the provisional id its mark's draft takes: the table takes
    /// the page break and spaces of the blocks it starts and ends.
    pub(super) fn table_mark(&mut self, defaults: &Defaults, flow: Option<Flow>) -> String {
        let source = StyleSource::Builtin(BuiltinStyle::Normal);
        let id = self.note(source, Signature::defaults(defaults), 0, None, flow);
        if let Some(last) = self.paragraphs.last_mut() {
            last.table = true;
        }
        id
    }

    /// Notes a paragraph of the body, whose signature takes its spaces,
    /// keeps and page break from the blocks around it once every
    /// paragraph is known, and returns the provisional id its draft takes.
    pub(super) fn body_paragraph(
        &mut self,
        source: StyleSource,
        signature: Signature,
        mask: Mask,
        ancestor: Option<StyleSource>,
        flow: Flow,
    ) -> String {
        self.note(source, signature, mask, ancestor, Some(flow))
    }

    /// Notes a paragraph of the text stage, written in what `within` says,
    /// and returns the provisional id its draft takes.
    pub(super) fn written(
        &mut self,
        source: StyleSource,
        signature: Signature,
        mask: Mask,
        ancestor: Option<StyleSource>,
        within: Within,
    ) -> String {
        match within {
            Within::Body(flow) => self.body_paragraph(source, signature, mask, ancestor, *flow),
            Within::Note(noted) => {
                let id = self.paragraph(source, signature, mask, ancestor);
                if let Some(last) = self.paragraphs.last_mut() {
                    last.noted = noted;
                }
                id
            }
        }
    }

    /// Whether the last paragraph noted is one of the footnote, and of the
    /// cell in it, at `place`.
    pub(super) fn goes_on(&self, place: (Location, usize)) -> bool {
        let last = self.paragraphs.last().and_then(|used| used.noted.as_ref());
        last.is_some_and(|last| last.place == place)
    }

    fn note(
        &mut self,
        source: StyleSource,
        signature: Signature,
        mask: Mask,
        ancestor: Option<StyleSource>,
        flow: Option<Flow>,
    ) -> String {
        let ancestor = ancestor.filter(|a| *a != source);
        self.paragraphs.push(ParagraphUse {
            source,
            signature,
            mask,
            ancestor,
            flow,
            noted: None,
            exact: false,
            table: false,
            numbered: None,
            lowered: 0,
            held: 0,
            anchors: false,
            high: None,
            shared: false,
        });
        format!("{PROVISIONAL}{}", self.paragraphs.len() - 1)
    }

    /// Where the paragraph or table of the body noted under the provisional
    /// id `id` stands.
    pub(super) fn placed(&self, id: &str) -> Option<Placed> {
        let used = self.paragraphs.get(provisional(id)?)?;
        let flow = used.flow.as_ref()?;
        let plain = !used.table && flow.frame.is_none();
        Some(Placed {
            story: flow.story,
            half: if plain { flow.extra / 2 } else { 0 },
            spaced: !used.table,
            multiple: matches!(flow.lines, Lines::Text(Some(_))),
            past: match flow.lines {
                Lines::Formula(line) if plain && line.more.1 >= LEAST_CHANGE as i32 => {
                    line.more.1.unsigned_abs()
                }
                _ => 0,
            },
            over: match flow.lines {
                Lines::Formula(line) if plain => line.past().max(0).unsigned_abs(),
                _ => 0,
            },
        })
    }

    /// Sets the lines of the paragraph noted under `id` as a multiple of
    /// single spacing, so that Word puts what they have beyond their text
    /// below it, not above.
    pub(super) fn multiply(&mut self, id: &str) {
        let Some(used) = provisional(id).and_then(|i| self.paragraphs.get_mut(i)) else {
            return;
        };
        if let Some(Lines::Text(Some(lines))) = used.flow.as_ref().map(|f| f.lines) {
            used.signature.paragraph.line = Some(lines);
        }
    }

    /// Notes that the margins of its cell make up for the side Word sets what
    /// the lines of the paragraph noted under `id` have beyond their text
    /// on.
    pub(super) fn share(&mut self, id: &str) {
        if let Some(used) = provisional(id).and_then(|i| self.paragraphs.get_mut(i)) {
            used.shared = true;
        }
    }

    /// Sets the paragraph noted under `id`, a cell's first, `by` further
    /// down.
    pub(super) fn lower(&mut self, id: &str, by: u32) {
        if let Some(used) = provisional(id).and_then(|i| self.paragraphs.get_mut(i)) {
            used.lowered = by;
        }
    }

    /// Notes that the top margin of its cell makes up for `by` of the room
    /// Word leaves above the formula noted under `id`.
    pub(super) fn hold(&mut self, id: &str, by: u32) {
        if let Some(used) = provisional(id).and_then(|i| self.paragraphs.get_mut(i)) {
            used.held = by;
        }
    }

    /// Notes that shapes behind an element are anchored at the paragraph
    /// noted under `id`.
    pub(super) fn anchor(&mut self, id: &str) {
        if let Some(used) = provisional(id).and_then(|i| self.paragraphs.get_mut(i)) {
            used.anchors = true;
        }
    }

    /// How high the lines of the paragraph noted under `id` are at least,
    /// where it is text in a frame whose lines are a multiple of single
    /// spacing, in twentieths of a point.
    pub(super) fn framed_line(&self, id: &str) -> Option<u32> {
        let used = self.paragraphs.get(provisional(id)?)?;
        let flow = used.flow.as_ref()?;
        match flow.least {
            Some(LineHeight::AtLeast(height)) if flow.frame.is_some() && flow.extra > 0 => {
                Some(height)
            }
            _ => None,
        }
    }

    /// What the lines of the paragraph noted under `id` have beyond their
    /// text, in twentieths of a point.
    pub(super) fn extra(&self, id: &str) -> u32 {
        let used = provisional(id).and_then(|i| self.paragraphs.get(i));
        used.and_then(|used| used.flow.as_ref())
            .map_or(0, |flow| flow.extra)
    }

    /// What Folio leaves out above the first line of the paragraph noted
    /// under `id` at the top of a page, in twentieths of a point, where its
    /// lines are exact ones.
    pub(super) fn dropped(&self, id: &str) -> Option<u32> {
        let used = self.paragraphs.get(provisional(id)?)?;
        used.flow.as_ref()?.dropped
    }

    /// Notes that a line of the paragraph noted under `id` is higher than its
    /// text, and whether its first and its last are.
    pub(super) fn high(&mut self, id: &str, ends: (bool, bool)) {
        if let Some(used) = provisional(id).and_then(|i| self.paragraphs.get_mut(i)) {
            used.high = Some(ends);
        }
    }

    /// The indents that the style of the paragraph whose draft has the style
    /// id `id` gives it, in twentieths of a point, its frame's sides aside.
    pub(super) fn sides(&self, id: &str) -> (i32, i32) {
        provisional(id)
            .and_then(|index| self.paragraphs.get(index))
            .map_or((0, 0), |used| used.signature.sides)
    }

    /// Notes that the paragraph noted last is an item of a Word list, at
    /// `level`.
    pub(super) fn numbered_last(&mut self, level: u8) {
        if let Some(last) = self.paragraphs.last_mut() {
            last.numbered = Some(level);
        }
    }

    /// Notes that a run is the separator after the run-in element whose
    /// noted paragraph has the provisional id `id`, and returns the
    /// character style it takes, which follows that paragraph's style, so
    /// that restyling the element in Word restyles the run (D-1738-1).
    pub(super) fn separator(&mut self, id: &str) -> Option<CharacterRef> {
        let index = provisional(id)?;
        if self.separators.last() != Some(&index) {
            self.separators.push(index);
        }
        Some(CharacterRef::Separator(index))
    }

    /// Notes the instance at `location` of an inline element with an
    /// export name, once, and returns its index.
    pub(super) fn character(
        &mut self,
        location: Location,
        name: &str,
        signature: RunFormat,
        mask: Mask,
        ancestor: Option<String>,
    ) -> CharacterRef {
        if let Some(&index) = self.character_at.get(&location) {
            return CharacterRef::Inline(index);
        }
        let index = self.characters.len();
        self.characters.push(CharacterUse {
            name: name.to_owned(),
            signature,
            mask,
            ancestor: ancestor.filter(|a| a != name),
        });
        self.character_at.insert(location, index);
        CharacterRef::Inline(index)
    }

    /// Notes a run of a character style that no element instance holds,
    /// such as a piece of page furniture (D-1331-1), and returns its
    /// index.
    pub(super) fn character_unplaced(&mut self, name: &str, signature: RunFormat) -> CharacterRef {
        let index = self.characters.len();
        self.characters.push(CharacterUse {
            name: name.to_owned(),
            signature,
            mask: 0,
            ancestor: None,
        });
        CharacterRef::Inline(index)
    }

    /// Makes the styles: per source, the main style and its variants, in
    /// the order sources are first used, their ids and names unique.
    pub(super) fn make(&self, defaults: &Defaults) -> Made {
        let mut names = Names::default();
        let mut signatures: Vec<Signature> = self
            .paragraphs
            .iter()
            .map(|p| p.signature.clone())
            .collect();
        let frames = flow_into(&self.paragraphs, &mut signatures);
        let hyphenate = hyphenation(&self.paragraphs, &mut signatures);
        self.hyphenate.set(hyphenate);

        // Paragraph styles.
        // Tables' marks take no style.
        let paragraph_sources = first_used(
            self.paragraphs
                .iter()
                .filter(|p| !p.table)
                .map(|p| &p.source),
        );
        let mut groups: Vec<ParagraphGroup> = Vec::new();
        let mut paragraph_group = vec![None; self.paragraphs.len()];
        for source in &paragraph_sources {
            self.group_paragraphs(
                source,
                defaults,
                &mut signatures,
                &mut groups,
                &mut paragraph_group,
            );
        }
        name_paragraph_groups(&mut groups, &mut names);
        // What each main style is based on: the main style of the nearest
        // exported ancestor its paragraphs have most.
        let based = nearest(
            // `Normal` is based on no style.
            paragraph_sources.iter().filter(|s| **s != NORMAL),
            (self.paragraphs.iter()).filter_map(|p| Some((&p.source, p.ancestor.as_ref()?))),
        );
        // The formatting of `Normal`: its paragraphs' main signature, else
        // the defaults', which `docDefaults` hold.
        let mut defaults_signature = Signature::defaults(defaults);
        // Word hyphenates what no style says otherwise.
        defaults_signature.paragraph.hyphenate = hyphenate.then_some(true);
        let normal =
            main_of(&groups, &NORMAL).map_or(&defaults_signature, |n| &groups[n].signature.0);
        let (mut styles, shifts) = paragraph_styles(&groups, &based, &defaults_signature, normal);

        // Character styles.
        let character_sources = first_used(self.characters.iter().map(|c| &c.name));
        let (mut characters, character_group) = self.group_characters(&character_sources);
        name_character_groups(&mut characters, &mut names);
        let based = nearest(
            character_sources.iter(),
            (self.characters.iter()).filter_map(|c| Some((&c.name, c.ancestor.as_ref()?))),
        );
        let bases: Vec<Option<usize>> = characters
            .iter()
            .map(|group| match group.main {
                true => (based.get(&group.source)).and_then(|s| main_of(&characters, s)),
                false => main_of(&characters, &group.source),
            })
            .collect();
        let looks = character_looks(&characters, &bases);
        for ((group, base), look) in characters.iter().zip(&bases).zip(&looks) {
            let mut style = ParagraphStyle::character(&group.id, &group.name);
            style.based_on = base.map(|b| characters[b].id.clone());
            style.run = look.recorded.clone();
            styles.push(style);
        }
        let separated = self
            .separators
            .iter()
            .filter_map(|&i| Some(groups[paragraph_group[i]?].id.as_str()));
        let separators = separator_styles(&mut styles, &mut names, separated);

        Made {
            styles,
            shifts,
            separators,
            paragraph_style: paragraph_group
                .iter()
                .map(|g| g.map(|g| (groups[g].id.clone(), groups[g].signature.0.clone())))
                .collect(),
            paragraph_signature: signatures,
            paragraph_mask: self.paragraphs.iter().map(|p| p.mask).collect(),
            frames,
            character_style: character_group
                .iter()
                .map(|&g| (characters[g].id.clone(), looks[g].effective.clone()))
                .collect(),
            normal: normal.clone(),
        }
    }

    /// Puts the paragraphs of `source` in groups of one signature each, in
    /// the order they are first used, after `groups`; `paragraph_group` takes
    /// each paragraph's. The signatures of those of an exact height become
    /// the main one with what their place gives.
    fn group_paragraphs(
        &self,
        source: &StyleSource,
        defaults: &Defaults,
        signatures: &mut [Signature],
        groups: &mut Vec<ParagraphGroup>,
        paragraph_group: &mut [Option<usize>],
    ) {
        let uses: Vec<usize> = (0..self.paragraphs.len())
            .filter(|&i| !self.paragraphs[i].table && self.paragraphs[i].source == *source)
            .collect();
        // Where only some of an export name's paragraphs are a list's
        // items, the items of each level do not share the main style,
        // so that their style can number them ([`super::numbering`]).
        // `Normal`'s many lists could not share one.
        let numbered = |i: usize| self.paragraphs[i].numbered;
        let mixed = self.items_apart
            && matches!(source, StyleSource::Named(_))
            && uses.iter().any(|&i| numbered(i).is_some())
            && !uses.iter().all(|&i| numbered(i).is_some());
        let item = |i: usize| numbered(i).filter(|_| mixed);
        let election = Election::new(&self.paragraphs, source, &uses, mixed, signatures);
        let (mut main, main_item) = election.main();
        // `Normal` is never framed: what is written in it as such
        // (pictures, rules, the paragraph after a table) would take
        // the frame, so framed paragraphs are its variants, and so are
        // those whose first line starts further in (D-1773-1) and those
        // with padding around them (D-1752-1).
        if *source == NORMAL {
            main.paragraph.borders = Some(ParagraphBorders::default());
            main.paragraph.shading = Some(None);
            main.paragraph.indent_end = None;
            main.paragraph.first_line = Some(0);
            main.sides = (0, 0);
            if let Some(LineHeight::Multiple(_)) = main.paragraph.line {
                main.paragraph.line = defaults.paragraph.line;
            }
        }
        let first = groups.len();
        // `Normal` holds what its paragraphs share where all of them have
        // padding around them too, so that restyling it reaches them.
        if *source == NORMAL && uses.iter().any(|&i| signatures[i].unpadded() == main) {
            let main = (main.clone(), main_item);
            group_of(groups, first, source, main.clone(), &main);
        }
        for &i in &uses {
            if self.paragraphs[i].exact {
                signatures[i] = signatures[i].placed_in(&main);
            }
            let signature = signatures[i].masked(self.paragraphs[i].mask, &main);
            paragraph_group[i] = Some(group_of(
                groups,
                first,
                source,
                (signature, item(i)),
                &(main.clone(), main_item),
            ));
        }
    }

    /// The groups of the inline elements of each of `sources`, by what they
    /// change of the text around them, and the group of each element.
    fn group_characters(&self, sources: &[String]) -> (Vec<CharacterGroup>, Vec<usize>) {
        let mut groups: Vec<CharacterGroup> = Vec::new();
        let mut of_use = vec![0; self.characters.len()];
        for name in sources {
            let uses: Vec<usize> = (0..self.characters.len())
                .filter(|&i| self.characters[i].name == *name)
                .collect();
            let main = most_common(
                uses.iter()
                    .filter(|&&i| self.characters[i].mask == 0)
                    .map(|&i| &self.characters[i].signature),
            )
            .unwrap_or(&self.characters[uses[0]].signature)
            .clone();
            let first = groups.len();
            for &i in &uses {
                let used = &self.characters[i];
                let signature = masked_run(&used.signature, used.mask, &main);
                of_use[i] = group_of(&mut groups, first, name, signature, &main);
            }
        }
        (groups, of_use)
    }
}

/// The source of `Normal`, which paragraphs without an `export-name` take.
const NORMAL: StyleSource = StyleSource::Builtin(BuiltinStyle::Normal);

/// The paragraphs of a source that vote together on its main signature
/// ([`Election`]).
#[derive(Debug, Clone, Copy)]
struct Voters {
    /// Whether they start a page.
    breaks: bool,
    /// Whether they are framed or filled.
    framed: bool,
    /// Whether the frame before them shifts them ([`FrameEdges`]).
    shifted: bool,
    /// Whether shapes draw their frame.
    behind: bool,
    /// Whether they are display formulas.
    formulas: bool,
}

/// How a source's main signature is found, which its main style gives and
/// its other paragraphs' styles are based on: the one most of them have,
/// of those most fit to be it.
struct Election<'a> {
    paragraphs: &'a [ParagraphUse],
    /// The source's paragraphs.
    uses: &'a [usize],
    /// Whether some of them are items of lists and others not, whose items
    /// have no vote.
    mixed: bool,
    /// Every paragraph's signature.
    signatures: &'a [Signature],
    /// The same as they vote: those of `Normal`, which has no padding
    /// around it, without theirs.
    ballots: Cow<'a, [Signature]>,
    /// Those as text alone has them: one whose lines are not exact for what
    /// it holds votes so, so that it is a variant of that (#2052).
    alone: Vec<Signature>,
}

impl<'a> Election<'a> {
    fn new(
        paragraphs: &'a [ParagraphUse],
        source: &StyleSource,
        uses: &'a [usize],
        mixed: bool,
        signatures: &'a [Signature],
    ) -> Self {
        let ballots: Cow<'a, [Signature]> = match *source == NORMAL {
            true => signatures.iter().map(Signature::unpadded).collect(),
            false => signatures.into(),
        };
        let alone = (ballots.iter().zip(paragraphs))
            .map(|(signature, used)| {
                let mut signature = signature.clone();
                if let Some(line) = used.flow.as_ref().and_then(|flow| flow.alone) {
                    signature.paragraph.line = Some(line);
                }
                signature
            })
            .collect();
        Self {
            paragraphs,
            uses,
            mixed,
            signatures,
            ballots,
            alone,
        }
    }

    /// The level of the list the paragraph `i` is an item of, among others
    /// that are none.
    fn item(&self, i: usize) -> Option<u8> {
        self.paragraphs[i].numbered.filter(|_| self.mixed)
    }

    /// The lines of the text around the paragraph `i`, a display formula.
    fn formula(&self, i: usize) -> Option<LineHeight> {
        let used = &self.paragraphs[i];
        let flow = used.flow.as_ref().map(|flow| flow.lines);
        match flow.or_else(|| used.noted.as_ref().map(|own| own.lines))? {
            Lines::Formula(line) => Some(line.text),
            _ => None,
        }
    }

    /// The main signature, and the level of the list its paragraph is an
    /// item of where the source has nothing else.
    ///
    /// A signature that starts a page is the main one only where no
    /// other is, so that a style based on the main one, and the
    /// pictures and formulas written in `Normal`, do not start one.
    /// Nor is a framed or filled one (a template's frame, SPEC
    /// §5.3) where another is not, so that the frame stays on its
    /// own paragraphs; nor a display formula's, whose lines are lower than
    /// text's.
    fn main(&self) -> (Signature, Option<u8>) {
        let either = |breaks: bool| {
            (self.voted(breaks, false, false).cloned())
                .or_else(|| self.voted(breaks, true, false).cloned())
                .or_else(|| self.like_formula(breaks, false))
                .or_else(|| self.like_formula(breaks, true))
        };
        either(false)
            .or_else(|| either(true))
            .map_or_else(|| self.first_used(), |main| (main, None))
    }

    /// The paragraphs `voters` says.
    fn voting(&self, voters: Voters) -> impl Iterator<Item = usize> {
        self.uses.iter().copied().filter(move |&i| {
            let used = &self.paragraphs[i];
            let paragraph = &self.ballots[i].paragraph;
            let starts = paragraph.page_break_before == Some(true);
            let frame = paragraph
                .borders
                .is_some_and(|b| b != ParagraphBorders::default())
                || paragraph.shading.flatten().is_some();
            used.mask == 0
                && !used.exact
                && self.formula(i).is_some() == voters.formulas
                && self.item(i).is_none()
                && starts == voters.breaks
                && frame == voters.framed
                && paragraph.indent_end.is_some() == voters.shifted
                && paragraph.borders.is_some_and(|b| b.behind) == voters.behind
        })
    }

    /// The signature most of the paragraphs that are so have: not of one
    /// shifted from the frame before it, where another is not
    /// ([`FrameEdges`]), nor of one whose frame shapes draw.
    fn voted(&self, breaks: bool, framed: bool, formulas: bool) -> Option<&Signature> {
        [(false, false), (true, false), (false, true)]
            .into_iter()
            .find_map(|(shifted, behind)| {
                let of = || {
                    self.voting(Voters {
                        breaks,
                        framed,
                        shifted,
                        behind,
                        formulas,
                    })
                };
                most_common(of().map(|i| &self.alone[i]))
                    .filter(|main| self.uses.iter().any(|&i| self.ballots[i] == **main))
                    .or_else(|| most_common(of().map(|i| &self.ballots[i])))
            })
    }

    /// Where overrides change all the text, its signature is that of the text
    /// as the formula beside it has what they change, but for the lines.
    fn like_formula(&self, breaks: bool, framed: bool) -> Option<Signature> {
        let main = self.voted(breaks, framed, true)?;
        let text = self.uses.iter().copied().find(|&i| {
            let starts = self.signatures[i].paragraph.page_break_before == Some(true);
            !self.paragraphs[i].exact
                && self.formula(i).is_none()
                && self.item(i).is_none()
                && starts == breaks
        });
        Some(text.map_or_else(
            || main.clone(),
            |i| {
                let mut like = main.clone();
                like.paragraph.line = self.uses.iter().find_map(|&i| self.formula(i));
                self.signatures[i].masked(self.paragraphs[i].mask, &like)
            },
        ))
    }

    /// The signature of the first used, not an item where another is, without
    /// the spaces, keeps and page break of a ruled line's place.
    fn first_used(&self) -> (Signature, Option<u8>) {
        let uses = || self.uses.iter().copied();
        let at = uses()
            .find(|&i| !self.paragraphs[i].exact && self.item(i).is_none())
            .or_else(|| uses().find(|&i| !self.paragraphs[i].exact))
            .unwrap_or(self.uses[0]);
        let mut main = self.signatures[at].clone();
        if self.paragraphs[at].exact {
            let paragraph = &mut main.paragraph;
            paragraph.space_before = Some(0);
            paragraph.space_after = Some(0);
            paragraph.page_break_before = Some(false);
            paragraph.keep_next = Some(false);
            paragraph.keep_lines = Some(false);
        }
        (main, self.item(at))
    }
}

/// Gives the groups of paragraphs their styles' ids and names.
fn name_paragraph_groups(groups: &mut [ParagraphGroup], names: &mut Names) {
    // Main styles first, so that export names keep their own names.
    for group in groups.iter_mut().filter(|g| g.main) {
        let (id, name) = match &group.source {
            StyleSource::Builtin(builtin) => (builtin.id(), builtin.name()),
            // A name another style has, in any case, is numbered.
            StyleSource::Named(name) if names.has_name(name) => names.numbered(name),
            StyleSource::Named(name) => {
                let id = names.id(&folio_ooxml::docx::styles::style_id(name));
                (id, name.clone())
            }
        };
        names.take(&id, &name);
        group.id = id;
        group.name = name;
    }
    for group in groups.iter_mut().filter(|g| !g.main) {
        let base = match &group.source {
            StyleSource::Builtin(builtin) => builtin.display_name(),
            StyleSource::Named(name) => name.clone(),
        };
        (group.id, group.name) = names.numbered(&base);
    }
}

/// Gives the groups of inline elements their styles' ids and names.
fn name_character_groups(groups: &mut [CharacterGroup], names: &mut Names) {
    for group in groups.iter_mut().filter(|g| g.main) {
        let id = names.id(&folio_ooxml::docx::styles::style_id(&group.source));
        let name = match names.has_name(&group.source) {
            true => names.numbered(&group.source).1,
            false => group.source.clone(),
        };
        names.take(&id, &name);
        group.id = id;
        group.name = name;
    }
    for group in groups.iter_mut().filter(|g| !g.main) {
        (group.id, group.name) = names.numbered(&group.source);
    }
}

/// The source the main style of each of `sources` is based on: the one its
/// uses have most of the `ancestors`, each a use's source and the source of
/// the nearest exported ancestor of that use, unless that would make a loop.
fn nearest<'a, T: Eq + std::hash::Hash>(
    sources: impl Iterator<Item = &'a T>,
    ancestors: impl Iterator<Item = (&'a T, &'a T)> + Clone,
) -> HashMap<&'a T, &'a T> {
    let mut based: HashMap<&T, &T> = HashMap::new();
    for source in sources {
        let own = (ancestors.clone())
            .filter(|(of, _)| *of == source)
            .map(|(_, ancestor)| ancestor);
        let Some(ancestor) = most_common(own) else {
            continue;
        };
        let looped = std::iter::successors(Some(ancestor), |up| based.get(up).copied())
            .any(|up| up == source);
        if !looped {
            based.insert(source, ancestor);
        }
    }
    based
}

/// The group of the main style of `source`.
fn main_of<S: PartialEq, G>(groups: &[Group<S, G>], source: &S) -> Option<usize> {
    groups.iter().position(|g| g.main && g.source == *source)
}

/// The paragraph styles of `groups`, each saying what differs from the style
/// it is based on, a main one's by `based`; and how much further in from the
/// end than its frame's side each style stands that does ([`FrameEdges`]), by
/// its id. `normal` is the signature of `Normal`, `defaults` the document's.
fn paragraph_styles(
    groups: &[ParagraphGroup],
    based: &HashMap<&StyleSource, &StyleSource>,
    defaults: &Signature,
    normal: &Signature,
) -> (Vec<ParagraphStyle>, HashMap<String, i32>) {
    let mut styles = Vec::new();
    let mut shifts = HashMap::new();
    for group in groups {
        let mut style = ParagraphStyle::new(&group.id, &group.name);
        let base = match group.main {
            true => (based.get(&group.source)).and_then(|s| main_of(groups, s)),
            // A shifted frame's on the same frame's where it stands, so
            // that restyling that restyles both.
            false => unshifted(groups, group).or_else(|| main_of(groups, &group.source)),
        };
        // A style based on no other is based on `Normal`, and `Normal`
        // on the defaults.
        let base_signature = match base {
            Some(b) => &groups[b].signature.0,
            None if group.main && group.source == NORMAL => defaults,
            None => normal,
        };
        style.based_on = base.map(|b| groups[b].id.clone());
        let signature = &group.signature.0;
        style.run = run_diff(&signature.run, &base_signature.run);
        // The runs say it ([`super::body::raise_text`]): LibreOffice
        // sets text that a style raises as a small superscript.
        style.run.position = None;
        style.run.vert = None;
        let mut paragraph = paragraph_diff(&signature.paragraph, &base_signature.paragraph);
        // A frame's sides indent its paragraph where they are written.
        let inset = signature.paragraph.borders.unwrap_or_default().inset();
        (paragraph.indent_start, paragraph.indent_end) =
            sides_diff(signature, base_signature, inset, &paragraph);
        style.paragraph = paragraph;
        if let Some(shift) = signature.paragraph.indent_end {
            shifts.insert(style.id.clone(), shift);
        }
        styles.push(style);
    }
    // `Normal` first, as Word lists it.
    if let Some(n) = main_of(groups, &NORMAL) {
        let style = styles.remove(n);
        styles.insert(0, style);
    }
    (styles, shifts)
}

/// The text formatting of a character style.
#[derive(Debug, Clone, Default)]
struct CharacterLook {
    /// What it records itself.
    recorded: RunFormat,
    /// What it gives with the styles it is based on.
    effective: RunFormat,
}

/// The look of the character style of each of `groups`, based on that of
/// the group `bases` has at its place.
fn character_looks(groups: &[CharacterGroup], bases: &[Option<usize>]) -> Vec<CharacterLook> {
    let mut looks: Vec<Option<CharacterLook>> = vec![None; groups.len()];
    for i in 0..groups.len() {
        // The style and its bases without a look yet, itself first.
        let mut chain = vec![i];
        let mut at = i;
        while let Some(base) = bases[at] {
            if looks[base].is_some() || chain.contains(&base) {
                break;
            }
            chain.push(base);
            at = base;
        }
        for &at in chain.iter().rev() {
            if looks[at].is_some() {
                continue;
            }
            let base = bases[at]
                .and_then(|b| looks[b].as_ref())
                .map(|look| look.effective.clone())
                .unwrap_or_default();
            let recorded = partial_diff(&groups[at].signature, &base);
            looks[at] = Some(CharacterLook {
                effective: recorded.or(&base),
                recorded,
            });
        }
    }
    looks.into_iter().map(Option::unwrap_or_default).collect()
}

/// Adds to `styles` a character style for the separator after a run-in
/// element of each of the paragraph styles `ids`; its id and the text
/// formatting it gives, by its paragraph style's id (D-1738-1).
///
/// It is based on a character style linked to the paragraph style, as
/// Word links its own `Heading 1 Char` to `Heading 1`, and says nothing
/// itself. Word keeps the linked pair in one look, so restyling the
/// paragraph style restyles the separator. The separator is not in the
/// linked style itself, as Word lists text in a heading's linked style in
/// a table of contents, as an entry of its own. A linked style says of
/// text what its paragraph style says itself, on the character style
/// linked to that one's base, below `Normal`, so that whatever restyles
/// the paragraph reaches it.
fn separator_styles<'a>(
    styles: &mut Vec<ParagraphStyle>,
    names: &mut Names,
    ids: impl Iterator<Item = &'a str>,
) -> HashMap<String, (String, RunFormat)> {
    let mut linked: HashMap<String, (String, RunFormat)> = HashMap::new();
    let mut separators: HashMap<String, (String, RunFormat)> = HashMap::new();
    for id in ids {
        if separators.contains_key(id) {
            continue;
        }
        // The style and its bases not linked yet, itself first.
        let mut chain: Vec<usize> = Vec::new();
        let mut next = Some(id);
        while let Some(id) = next.filter(|id| *id != "Normal" && !linked.contains_key(*id)) {
            let Some(at) = styles.iter().position(|s| s.id == id) else {
                break;
            };
            chain.push(at);
            next = styles[at].based_on.as_deref();
        }
        for at in chain.into_iter().rev() {
            let style = &styles[at];
            let (id, name) = names.derived(style, "Char");
            let base = style.based_on.as_ref().and_then(|b| linked.get(b));
            let mut own = ParagraphStyle::character(&id, &name);
            own.based_on = base.map(|(id, _)| id.clone());
            own.link = Some(style.id.clone());
            own.run = style.run.clone();
            let look = match base {
                Some((_, base)) => own.run.or(base),
                None => own.run.clone(),
            };
            linked.insert(style.id.clone(), (id.clone(), look));
            styles[at].link = Some(id);
            styles.push(own);
        }
        let Some((base, look)) = linked.get(id) else {
            continue;
        };
        let Some(style) = styles.iter().find(|s| s.id == id) else {
            continue;
        };
        let (separator, name) = names.derived(style, "Separator");
        let mut own = ParagraphStyle::character(&separator, &name);
        own.based_on = Some(base.clone());
        separators.insert(id.to_owned(), (separator, look.clone()));
        styles.push(own);
    }
    separators
}

/// A style of a source: its signature, and whether it is the main one.
#[derive(Debug)]
struct Group<S, G> {
    source: S,
    signature: G,
    main: bool,
    id: String,
    name: String,
}

/// A paragraph's group: its signature, and the level of the list it
/// is an item of, among paragraphs of its source that are not all
/// items.
type ParagraphGroup = Group<StyleSource, (Signature, Option<u8>)>;

/// An inline element's group: what it changes of the text around it.
type CharacterGroup = Group<String, RunFormat>;

/// The group of `group`'s source that differs from it only in standing
/// where the frame before it does not shift it ([`FrameEdges`]).
fn unshifted(groups: &[ParagraphGroup], group: &ParagraphGroup) -> Option<usize> {
    let (mut signature, item) = group.signature.clone();
    signature.paragraph.indent_end.take()?;
    let signature = (signature, item);
    groups
        .iter()
        .position(|g| g.source == group.source && g.signature == signature)
}

/// The group of a source's signature among its groups (from `first`),
/// made when it is the first of its signature.
fn group_of<S: Clone, G: Clone + PartialEq>(
    groups: &mut Vec<Group<S, G>>,
    first: usize,
    source: &S,
    signature: G,
    main: &G,
) -> usize {
    if let Some(found) = groups[first..]
        .iter()
        .position(|g| g.signature == signature)
    {
        return first + found;
    }
    // The main group comes first among its source's, whatever is used
    // first, so that its variants are numbered after it.
    let is_main = signature == *main;
    groups.push(Group {
        source: source.clone(),
        signature,
        main: is_main,
        id: String::new(),
        name: String::new(),
    });
    groups.len() - 1
}

/// The distinct items, in the order first met.
fn first_used<'a, T: Eq + std::hash::Hash + Clone + 'a>(
    items: impl Iterator<Item = &'a T>,
) -> Vec<T> {
    let mut seen = HashSet::new();
    items.filter(|i| seen.insert(*i)).cloned().collect()
}

/// The item met most often, the first met of those tied.
fn most_common<'a, T: Eq + 'a>(items: impl Iterator<Item = &'a T>) -> Option<&'a T> {
    let mut counts: Vec<(&T, usize)> = Vec::new();
    for item in items {
        match counts.iter_mut().find(|(i, _)| *i == item) {
            Some((_, n)) => *n += 1,
            None => counts.push((item, 1)),
        }
    }
    let mut best: Option<(&T, usize)> = None;
    for (item, n) in counts {
        if best.is_none_or(|(_, m)| n > m) {
            best = Some((item, n));
        }
    }
    best.map(|(item, _)| item)
}

/// The style ids and names taken, so that each style has its own: Word
/// compares names without regard to case.
#[derive(Debug)]
struct Names {
    ids: HashSet<String>,
    names: HashSet<String>,
}

impl Default for Names {
    fn default() -> Self {
        let mut names = Self {
            ids: HashSet::new(),
            names: HashSet::new(),
        };
        names.take("Normal", "Normal");
        names.take("DefaultParagraphFont", "Default Paragraph Font");
        names
    }
}

impl Names {
    fn take(&mut self, id: &str, name: &str) {
        self.ids.insert(id.to_owned());
        self.names.insert(name.to_lowercase());
    }

    fn has_name(&self, name: &str) -> bool {
        self.names.contains(&name.to_lowercase())
    }

    /// An id from `base` that no style has and no built-in style is,
    /// numbered where it would be.
    fn id(&self, base: &str) -> String {
        let taken = |id: &str| self.ids.contains(id) || BuiltinStyle::from_id(id).is_some();
        let mut id = base.to_owned();
        let mut n = 2;
        while taken(&id) {
            id = format!("{base}{n}");
            n += 1;
        }
        id
    }

    /// The id and name of a style made from `style`, named after it as
    /// Word shows it with `suffix` (`Heading 1 Char`), taken.
    fn derived(&mut self, style: &ParagraphStyle, suffix: &str) -> (String, String) {
        let shown = BuiltinStyle::from_id(&style.id)
            .map_or_else(|| style.name.clone(), BuiltinStyle::display_name);
        let name = format!("{shown} {suffix}");
        if self.has_name(&name) {
            return self.numbered(&name);
        }
        let id = self.id(&folio_ooxml::docx::styles::style_id(&name));
        self.take(&id, &name);
        (id, name)
    }

    /// The first name `base 2`, `base 3`, … whose name and id are free,
    /// taken.
    fn numbered(&mut self, base: &str) -> (String, String) {
        let mut n = 2;
        loop {
            let name = format!("{base} {n}");
            let id = folio_ooxml::docx::styles::style_id(&name);
            let free = !self.has_name(&name)
                && !self.ids.contains(&id)
                && BuiltinStyle::from_id(&id).is_none();
            if free {
                self.take(&id, &name);
                return (id, name);
            }
            n += 1;
        }
    }
}

/// The styles made, and the style each paragraph and run noted takes.
#[derive(Debug)]
pub(super) struct Made {
    /// The paragraph styles, then the character styles.
    pub(super) styles: Vec<ParagraphStyle>,
    /// How much further in from the end than its frame's side each style
    /// stands that does ([`FrameEdges`]), by its id.
    pub(super) shifts: HashMap<String, i32>,
    /// Each noted paragraph's style id, and the formatting the style
    /// gives; none for a table's mark.
    paragraph_style: Vec<Option<(String, Signature)>>,
    /// Each noted paragraph's own signature.
    paragraph_signature: Vec<Signature>,
    paragraph_mask: Vec<Mask>,
    pub(super) frames: Frames,
    /// Each noted inline element's character style id, and the text
    /// formatting the style gives over its paragraph's.
    character_style: Vec<(String, RunFormat)>,
    /// The id of the character style of the separator after a run-in
    /// element and the text formatting it gives, by the id of the
    /// element's paragraph style.
    separators: HashMap<String, (String, RunFormat)>,
    /// The formatting of `Normal`.
    normal: Signature,
}

impl Made {
    /// The style a draft's style id stands for, the text formatting it
    /// gives, and the paragraph formatting the paragraph says beyond it
    /// with the reasons, by property; an id that is no provisional one
    /// stands for itself.
    pub(super) fn paragraph(
        &self,
        id: &str,
    ) -> (
        String,
        Option<RunFormat>,
        ParagraphFormat,
        Vec<(&'static str, DirectReason)>,
    ) {
        let Some(index) = provisional(id) else {
            return (id.to_owned(), None, ParagraphFormat::default(), Vec::new());
        };
        let Some((style, signature)) = &self.paragraph_style[index] else {
            return (
                "Normal".into(),
                None,
                ParagraphFormat::default(),
                Vec::new(),
            );
        };
        let own = &self.paragraph_signature[index];
        let mask = self.paragraph_mask[index];
        let mut direct = paragraph_diff(&own.paragraph, &signature.paragraph);
        // [`super::templates::inset_direct_indents`] adds the style's frame
        // and shift.
        let shift = signature.paragraph.indent_end.unwrap_or(0);
        let inset = (0, -shift);
        (direct.indent_start, direct.indent_end) = sides_diff(own, signature, inset, &direct);
        direct.outline_level = None;
        let reasons = paragraph_fields(&direct)
            .into_iter()
            .map(|(name, field)| (name, reason(mask, field, DirectReason::NoStyleEquivalent)))
            .collect();
        (style.clone(), Some(signature.run.clone()), direct, reasons)
    }

    /// The complete paragraph formatting of the paragraph whose draft has
    /// the style id `id`: its style's with what it says beyond it.
    pub(super) fn own_paragraph(&self, id: &str) -> Option<&ParagraphFormat> {
        provisional(id)
            .and_then(|index| self.paragraph_signature.get(index))
            .map(|s| &s.paragraph)
    }

    /// How much of the space before the paragraph whose draft has the style
    /// id `id` goes, as it follows a display formula.
    pub(super) fn cut(&self, id: &str) -> u32 {
        provisional(id)
            .and_then(|index| self.frames.cut.get(index))
            .copied()
            .unwrap_or(0)
    }

    /// Whether Word sets what the lines of the paragraph whose draft has the
    /// style id `id` have beyond their text below it.
    pub(super) fn spaced_below(&self, id: &str) -> bool {
        provisional(id)
            .and_then(|index| self.paragraph_signature.get(index))
            .is_some_and(spaced_below)
    }

    /// The frames that Word draws in pieces that do not agree, given where
    /// the paragraph of each provisional id stands: Word joins paragraphs
    /// into one only where theirs do, and that of a display formula stands
    /// out of the others' (#1767). One that shapes draw is whole, and so is
    /// a fill whose pieces meet ([`part_formulas`]), unless what is around a
    /// formula inside it sets that further in, which Word does not heed.
    pub(super) fn in_pieces(&self, stands: &HashMap<&str, Stands>) -> Vec<&Framed> {
        (self.frames.whole.iter())
            .filter(|whole| !whole.frame.borders.behind)
            .filter(|whole| {
                let mut text = None;
                (whole.paragraphs.iter())
                    .filter_map(|i| stands.get(format!("{PROVISIONAL}{i}").as_str()))
                    .any(|stands| match *stands {
                        Stands::Formula(start, end) => {
                            !whole.pieced || start.max(end) > LEAST_CHANGE as i32
                        }
                        Stands::Text(start, end) => {
                            *text.get_or_insert((start, end)) != (start, end)
                        }
                    })
            })
            .map(|whole| &whole.frame)
            .collect()
    }

    /// The edges of the frame of the paragraph whose draft has the style id
    /// `id`, and what of them stands around it.
    pub(super) fn frame(&self, id: &str) -> (FrameEdges, Held) {
        id.strip_prefix(PROVISIONAL)
            .and_then(|n| n.parse::<usize>().ok())
            .and_then(|i| Some((*self.frames.edges.get(i)?, *self.frames.held.get(i)?)))
            .unwrap_or_default()
    }

    /// The space above a table that stands right below another, in
    /// twentieths of a point, by its mark's draft's style id.
    pub(super) fn table_gap(&self, id: &str) -> Option<u32> {
        let index = provisional(id)?;
        self.paragraph_style[index]
            .is_none()
            .then(|| self.paragraph_signature[index].paragraph.space_before)?
    }

    /// Whether the paragraph or table mark ([`Styles::table_mark`]) whose
    /// draft has the style id `id` starts a page.
    pub(super) fn starts_page(&self, id: &str) -> bool {
        provisional(id)
            .and_then(|index| self.paragraph_signature.get(index))
            .is_some_and(|s| s.paragraph.page_break_before == Some(true))
    }

    /// A run's direct formatting in its paragraph's style (text formatting
    /// `para`, `Normal`'s where `None`) and its inline element's
    /// character style: its character style's id and what its complete
    /// formatting `run` says beyond the styles, with the reason for each
    /// property.
    pub(super) fn run(
        &self,
        run: &RunFormat,
        para: Option<&RunFormat>,
        character: Option<CharacterRef>,
        mask: Mask,
        otherwise: DirectReason,
    ) -> (RunFormat, Vec<(&'static str, DirectReason)>) {
        let para = para.unwrap_or(&self.normal.run);
        // None after an element in `Normal`, which has none.
        let character = character.and_then(|c| match c {
            CharacterRef::Inline(index) => Some(&self.character_style[index]),
            CharacterRef::Separator(index) => {
                let (style, _) = self.paragraph_style[index].as_ref()?;
                self.separators.get(style)
            }
        });
        let expected = in_styles(para, character.map(|(_, f)| f));
        let mut direct = run_diff(run, &expected);
        let reasons = run_fields(&direct)
            .into_iter()
            .map(|(name, field)| (name, reason(mask, field, otherwise)))
            .collect();
        direct.style = character.map(|(id, _)| id.clone());
        (direct, reasons)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(name: &str) -> StyleSource {
        StyleSource::Named(name.to_owned())
    }

    fn sized(size: u32, defaults: &Defaults) -> Signature {
        let run = RunFormat {
            size: Some(size),
            ..RunFormat::default()
        };
        Signature::new(&run, &ParagraphFormat::default(), defaults)
    }

    #[test]
    fn the_most_common_signature_is_the_main_style() {
        let defaults = Defaults::default();
        let mut styles = Styles::default();
        let ids: Vec<String> = [24, 20, 20]
            .into_iter()
            .map(|size| styles.paragraph(named("Question"), sized(size, &defaults), 0, None))
            .collect();
        let made = styles.make(&defaults);
        let names: Vec<(&str, &str, Option<&str>)> = made
            .styles
            .iter()
            .map(|s| (s.id.as_str(), s.name.as_str(), s.based_on.as_deref()))
            .collect();
        // The first used is listed first, but the most common is the main.
        assert_eq!(
            names,
            [
                ("Question2", "Question 2", Some("Question")),
                ("Question", "Question", None),
            ]
        );
        assert_eq!(made.paragraph(&ids[0]).0, "Question2");
        assert_eq!(made.paragraph(&ids[1]).0, "Question");
        // The variant records only its size.
        assert_eq!(
            made.styles[0].run,
            RunFormat {
                size: Some(24),
                ..RunFormat::default()
            }
        );
        assert!(made.styles[0].paragraph.is_empty());
    }

    #[test]
    fn a_tie_goes_to_the_first_used_and_names_stay_unique() {
        let defaults = Defaults::default();
        let mut styles = Styles::default();
        // An export name that is a variant's name already.
        styles.paragraph(named("Question 2"), sized(30, &defaults), 0, None);
        styles.paragraph(named("Question"), sized(24, &defaults), 0, None);
        styles.paragraph(named("Question"), sized(20, &defaults), 0, None);
        let made = styles.make(&defaults);
        let names: Vec<&str> = made.styles.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["Question 2", "Question", "Question 3"]);
        assert_eq!(made.styles[2].based_on.as_deref(), Some("Question"));
    }

    #[test]
    fn names_differ_in_more_than_case() {
        let defaults = Defaults::default();
        let mut styles = Styles::default();
        styles.paragraph(named("Question"), sized(24, &defaults), 0, None);
        styles.paragraph(named("question"), sized(24, &defaults), 0, None);
        styles.paragraph(named("Normal"), sized(24, &defaults), 0, None);
        let made = styles.make(&defaults);
        let names: Vec<(&str, &str)> = made
            .styles
            .iter()
            .map(|s| (s.id.as_str(), s.name.as_str()))
            .collect();
        assert_eq!(
            names,
            [
                ("Question", "Question"),
                ("question2", "question 2"),
                ("Normal2", "Normal 2"),
            ]
        );
    }

    #[test]
    fn based_on_follows_ancestors_without_loops() {
        let defaults = Defaults::default();
        let mut styles = Styles::default();
        styles.paragraph(named("A"), sized(24, &defaults), 0, Some(named("B")));
        styles.paragraph(named("B"), sized(20, &defaults), 0, Some(named("A")));
        styles.paragraph(named("C"), sized(20, &defaults), 0, Some(named("B")));
        let made = styles.make(&defaults);
        let based: Vec<Option<&str>> = made.styles.iter().map(|s| s.based_on.as_deref()).collect();
        assert_eq!(based, [Some("B"), None, Some("B")]);
        // C has B's size, so records nothing of its own.
        assert!(made.styles[2].run.is_empty());
    }

    #[test]
    fn overridden_fields_take_the_main_style_and_stay_direct() {
        let defaults = Defaults::default();
        let mut styles = Styles::default();
        styles.paragraph(named("Q"), sized(24, &defaults), 0, None);
        let overridden = styles.paragraph(named("Q"), sized(30, &defaults), SIZE, None);
        let made = styles.make(&defaults);
        assert_eq!(made.styles.len(), 1);
        let (id, para, _, _) = made.paragraph(&overridden);
        assert_eq!(id, "Q");
        let run = complete_run(
            &RunFormat {
                size: Some(30),
                vert: Some(VertAlign::Superscript),
                ..RunFormat::default()
            },
            &defaults,
        );
        let (direct, reasons) = made.run(
            &run,
            para.as_ref(),
            None,
            SIZE,
            DirectReason::NoStyleEquivalent,
        );
        assert_eq!(direct.size, Some(30));
        assert_eq!(
            reasons,
            [
                ("font-size", DirectReason::ContentOverride),
                ("baseline-shift", DirectReason::NoStyleEquivalent),
            ]
        );
    }

    #[test]
    fn character_styles_record_what_their_element_changes() {
        let defaults = Defaults::default();
        let mut styles = Styles::default();
        let bold = RunFormat {
            bold: Some(true),
            ..RunFormat::default()
        };
        let key = styles.character(Location::DETACHED, "Key Term", bold.clone(), 0, None);
        let made = styles.make(&defaults);
        assert_eq!(made.styles.len(), 1);
        assert_eq!(
            made.styles[0].kind,
            folio_ooxml::docx::styles::StyleKind::Character
        );
        assert_eq!(made.styles[0].run, bold);
        // Bold text in it says nothing beyond the style.
        let run = complete_run(&bold, &defaults);
        let (direct, reasons) = made.run(&run, None, Some(key), 0, DirectReason::NoExportName);
        assert_eq!(direct.style.as_deref(), Some("KeyTerm"));
        assert!(reasons.is_empty());
        assert!(
            RunFormat {
                style: None,
                ..direct
            }
            .is_empty()
        );
    }
}
