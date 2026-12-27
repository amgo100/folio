//! The text stage (SPEC §7.2): a build's paragraphs, itemised, shaped and
//! with their break opportunities, by `folio-text`.
//!
//! - **Paragraphs**: every run of inline content in the styled document is
//!   one paragraph: the body of a `paragraph` or `heading`, and inline
//!   content fields such as a caption. Its text joins the text of the inline
//!   elements in it (`emph`, `strong`, `raw`, a component's inline
//!   elements), each in its own style. A space is U+0020, a forced line
//!   break U+2028, and an element without text (inline math, an image, a
//!   note's or float's anchor) the object character, which layout sizes.
//!   The blocks of notes and floats anchored in a paragraph are paragraphs
//!   of their own.
//! - **Footnotes** (SPEC §7.8): a footnote's anchor is its marker, set in
//!   the footnote's style where it stands ([`TextParagraph::notes`]), and
//!   its blocks are a flow of their own ([`Text::notes`]), which the page
//!   builder places at the foot of the anchor's page. Their paragraphs are
//!   paragraphs of the build like any other, after the paragraph they are
//!   anchored in.
//! - **Spaces** (SPEC §6.3): the block of an element or part whose content
//!   `hidden` or `space` left out holds nothing. The content it
//!   measures, as Select kept it, is collected as a footnote's blocks are,
//!   into a tree of its own in no block of the document
//!   ([`Text::spaces`]): its paragraphs and formulas are the build's, so
//!   they are shaped, broken and laid out like any other, but no writer
//!   reaches them.
//! - **Generated text** (SPEC §4.5): a reference is the text the Resolve
//!   stage gave it (`Figure 2`), and an element's marker (its number, a
//!   list item's bullet, a figure's word and number) starts its first
//!   paragraph, or its caption, in the element's style
//!   ([`crate::resolve`]). Both stand for the whole node in the span map.
//! - **Render templates** (SPEC §5.3): an element the Style stage gave a
//!   template is collected from its expansion: its header, a block of the
//!   part `header`, then its body in the element's own block. Text,
//!   numbers and inline fields run into paragraphs; slots are the blocks
//!   of their parts; rows and grids are grids of cells, rules and spaces
//!   empty blocks that layout draws with their borders and heights. The
//!   element's marker is not set: the template places its number with
//!   `counter()`.
//! - **Quotation marks**: a quote in markup becomes its language's mark,
//!   opening or closing by the characters around it ([`Lang::quotes`]).
//! - **Fonts**: each run of one style is set in its `font` chain, split by
//!   fallback ([`Fonts::resolve`]); the font stage checks the segments this
//!   gives ([`crate::fonts::check_fonts`]), so every character set.
//! - **Language and hyphenation**: `lang` (or the manifest's language when
//!   it is `auto`) chooses glyph forms, hyphenation patterns and line-end
//!   rules; `hyphenate: auto` hyphenates justified paragraphs.
//!
//! The stage is two queries: [`collect_text`] collects the paragraphs and
//! sets them in fonts, for every target, and [`text()`] shapes them, for
//! the targets that are laid out. Shaping is memoised per paragraph in the
//! database's [`Cache`]: the query hands every paragraph of the build to
//! it, the new ones are shaped in parallel with `rayon` (on the query's
//! own thread when the shaping pool has one thread, as with
//! `RAYON_NUM_THREADS=1`), and an edit re-shapes only the paragraphs it
//! changed. The queries themselves are
//! memoised like any other.

use crate::style::builtin_id;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{
    Abs, BODY, ElementKind, Location, Mapping, Name, QualifiedName, Scalar, Target, Value,
};
use folio_syntax::Span;
use folio_text::{Feature, Lang, OBJECT, Paragraph, Segment, SegmentKind, Shaped, TextFont};

use crate::db::{Build, Db, FileKind, Project, data_file, missing_source, report_read};
use crate::diag::{self, Diagnostic};
use crate::eval::{self, Content, Element, Node};
use crate::fonts::{BOLD, Fonts, Request, fonts};
use crate::image::{LoadedImage, load_image};
use crate::locate::StyledChildren;
use crate::pipeline::slides::SlideAreas;
use crate::pipeline::steps::ControlKind;
use crate::pipeline::{resolution, step_styled};
use crate::resolve::{Resolution, UNRESOLVED};
use crate::style::{
    BlockKind, Child, ComputedStyle, Expansion, Piece as TemplatePiece, Properties, StyledNode,
    TemplateBlock, content_elements, styled_children,
};
use crate::variants::select::{Measure, Space};

pub use crate::variants::select::SpaceKind;

pub use folio_text::Cache;

mod draw;
pub(crate) use self::draw::{GENERATED_WIDTH_CM, look, primitive_kind};
mod page_backdrop;

pub(crate) use self::page_backdrop::{PageBackdropKey, text_page_backdrop};
pub use self::page_backdrop::{TextPageBackdrop, TextPageBackdropItem, TextPageBackdropLabel};

pub use self::draw::{
    BackdropItem, DrawItem, DrawKind, DrawLabel, DrawLegend, DrawPoint, HeadSpec, LabelAt,
    LegendCorner, LegendSlot, LineFraction, Look, TextBackdrop, TextDrawing,
};

/// The shaped paragraphs of a build, in document order: an element's body
/// and content fields in the order they were given, and the blocks of a
/// note or float after the paragraph it is anchored in.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Text {
    /// The paragraphs.
    pub paragraphs: EcoVec<TextParagraph>,
    /// The blocks that hold them: the `doc` element, with a block for
    /// every element whose content the paragraphs are or are in, and for
    /// every part of one (a content field other than the body). Layout
    /// draws their boxes and keeps their constraints (SPEC §7.1).
    pub root: TextBlock,
    /// The formulas, inline and display, in document order: what math
    /// layout sets (SPEC §8.2).
    pub maths: EcoVec<TextMath>,
    /// The footnotes, each the block of its `footnote` element, in the
    /// order of their anchors (SPEC §7.8). They are in no block of
    /// [`Text::root`]: the page builder places them at the foot of a page.
    pub notes: EcoVec<TextBlock>,
    /// For each footnote, the paragraph of the mark that starts the part of
    /// it that runs onto the next page (*(cont.)*), in the style and
    /// language of its first paragraph; `None` for a note without
    /// paragraphs. It is in no block either.
    pub continued: EcoVec<Option<usize>>,
    /// The blocks whose content `hidden` or `space` left out, each
    /// with the content it measures (SPEC §6.3), in the order their blocks
    /// close: a space inside content that another measures, or a part's,
    /// comes before its element's.
    pub spaces: EcoVec<TextSpace>,
    /// The locations of the blocks whose `width` sizes the picture they
    /// show, not their box: an image's, a drawing's, a component's
    /// generated drawing's and a slide's (SPEC §7.2, §9.4, §10.4). Layout
    /// sizes the boxes of every other block by `width` (D-1632-1).
    pub pictures: EcoVec<Location>,
}

/// A block whose content `hidden` or `space` left out (SPEC §6.3):
/// an element's block, or a part's, which holds nothing, and which layout
/// sizes. The content it measures is collected as the variant would show
/// it, with paragraphs and formulas of the build's text, but it is in no
/// block of [`Text::root`]: layout measures it in a discarded layout and
/// draws none of it, so it never reaches the output (SPEC §6.4).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct TextSpace {
    /// The element instance of the block.
    pub location: Location,
    /// For a part's block, the part.
    pub part: Option<Name>,
    /// What keeps its space.
    pub kind: SpaceKind,
    /// The block the content would be, which layout measures; `None` where
    /// the space's height does not depend on the content.
    pub measure: Option<TextBlock>,
}

/// The anchor of a footnote in a paragraph: its marker, or an object
/// character where it has none.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct TextAnchor {
    /// The bytes of the paragraph's text that the anchor is.
    pub range: Range<usize>,
    /// The footnote, as an index into [`Text::notes`].
    pub note: usize,
}

/// A formula of a build, as math layout reads it: an inline formula, which
/// stands in its paragraph as the objects of its chunks
/// ([`TextObject::math`]), or a display, the content of its element's
/// block.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct TextMath {
    /// The formula.
    pub formula: folio_math::Formula,
    /// What its `math` element's computed style gives it: the font size,
    /// paint and leading it is set with. Only these, rather than the whole
    /// style, so that comparing a build's formulas across an edit is
    /// cheap.
    pub settings: MathSettings,
    /// The element.
    pub span: Span,
    /// The element instance.
    pub location: Location,
    /// Whether it is a display.
    pub display: bool,
    /// For a display that starts an element with a marker and no paragraph
    /// before it, such as a list item that holds only an equation: the
    /// paragraph of the markers, as an index into [`Text::paragraphs`],
    /// which is in no block. Layout sets it beside the display, at its
    /// first line (SPEC §4.5, D-326-1).
    pub lead: Option<usize>,
}

impl TextMath {
    /// Whether it is an inline formula that its style or its LaTeX sets in
    /// display style (SPEC §8.2, D-1333-1).
    pub fn display_style(&self) -> bool {
        !self.display && (self.settings.display_style || self.formula.display_style())
    }
}

/// What a formula is set with, from its element's style.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct MathSettings {
    /// The font size: `font-size`.
    pub size: Abs,
    /// The paint of its glyphs and rules: `color`.
    pub fill: folio_component::Paint,
    /// The space between its lines: `leading`.
    pub leading: Abs,
    /// The families it may be set in, in order: `math-font`.
    pub families: EcoVec<EcoString>,
    /// How its vectors are set: the `math-style` of its part `vector`.
    pub vector: folio_math::layout::VectorStyle,
    /// How the numbers of its quantities are written: by its language and
    /// `decimal-marker`.
    pub number: folio_math::NumberFormat,
    /// Whether it is set in display style where it is inline:
    /// `math-display`.
    pub display_style: bool,
    /// Whether it is set in bold (SPEC §8.2, D-2056-1): by `math-weight`
    /// and the weight of its text.
    pub bold: bool,
    /// The language of its text, as a BCP 47 tag: what its speech is
    /// said in (`folio_math::speech`, #164).
    pub lang: EcoString,
}

/// Whether `math-weight` sets `formula` bold or light, or `None` where it has
/// the weight of its text (SPEC §8.2, D-2056-1): `auto`, or `regular` on a
/// quantity alone, which is text.
pub fn math_weight(
    formula: &folio_math::Formula,
    style: &ComputedStyle,
    props: &Properties,
) -> Option<bool> {
    match style.value(props, crate::style::builtin(props, "math-weight")) {
        Some(Value::Keyword(k)) if k.as_str() == "bold" => Some(true),
        Some(Value::Keyword(k)) if k.as_str() == "regular" => {
            formula.lone_text_call().is_none().then_some(false)
        }
        _ => None,
    }
}

/// What `formula` is set with, from the computed style of its element.
/// `vector` is the style of its part `vector`, where its formula has
/// vectors, and `lang` the language of its text.
pub(crate) fn math_settings(
    formula: &folio_math::Formula,
    style: &ComputedStyle,
    vector: Option<&ComputedStyle>,
    lang: &Lang,
    props: &Properties,
) -> MathSettings {
    use folio_component::{Abs, Color, Paint};
    use folio_math::layout::VectorStyle;

    fn value<'a>(style: &'a ComputedStyle, props: &'a Properties, name: &str) -> Option<&'a Value> {
        style.value(props, crate::style::builtin(props, name))
    }
    fn length(style: &ComputedStyle, props: &Properties, name: &str) -> Abs {
        match value(style, props, name) {
            Some(Value::Length(abs)) => *abs,
            _ => Abs::zero(),
        }
    }
    let value = |style: &'_ ComputedStyle, name: &str| value(style, props, name).cloned();
    let fill = match value(style, "color") {
        Some(Value::Color(color)) => Paint::Solid(color),
        _ => Paint::Solid(Color::BLACK),
    };
    let families = match value(style, "math-font") {
        Some(Value::Array(list)) => list
            .iter()
            .filter_map(|v| match v {
                Value::Str(s) => Some(s.clone()),
                _ => None,
            })
            .collect(),
        Some(Value::Str(s)) => EcoVec::from([s]),
        _ => EcoVec::new(),
    };
    let vector = match vector.and_then(|v| value(v, "math-style")) {
        Some(Value::Keyword(k)) if k.as_str() == "bold-italic" => VectorStyle::BoldItalic,
        Some(Value::Keyword(k)) if k.as_str() == "arrow" => VectorStyle::Arrow,
        _ => VectorStyle::BoldUpright,
    };
    MathSettings {
        size: length(style, props, "font-size"),
        fill,
        leading: length(style, props, "leading"),
        families,
        vector,
        number: crate::locale::number_format(lang, value(style, "decimal-marker").as_ref()),
        display_style: matches!(
            value(style, "math-display"),
            Some(Value::Keyword(k)) if k.as_str() == "display"
        ),
        bold: math_weight(formula, style, props)
            .unwrap_or_else(|| Request::of(style, props).variant.weight >= BOLD),
        lang: lang.as_str().into(),
    }
}

/// The part of an inline formula an object character stands for.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub struct MathChunk {
    /// The formula, as an index into [`Text::maths`].
    pub formula: usize,
    /// Which of its chunks, between which a line may break
    /// ([`folio_math::layout::inline_chunks`]).
    pub chunk: usize,
}

/// A block of the document and what it holds, in document order: the
/// paragraphs of its content, and its child blocks. The blocks of a note
/// or float anchored in a paragraph follow that paragraph.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct TextBlock {
    /// The computed style of the element or part: its block properties
    /// (`space-before`, `padding`, `border`, `keep-with-next`, ...) are
    /// the block's.
    pub style: ComputedStyle,
    /// The element, or the element whose part the block is.
    pub span: Span,
    /// The location of that element: which instance of it the block is.
    /// The blocks of its parts share it, and [`Self::part`] tells them
    /// apart.
    pub location: Location,
    /// The name of that element: what the block is, for the writers that
    /// tag output by meaning, such as PDF's structure tree (SPEC §11.1).
    pub element: QualifiedName,
    /// For a part, the content field it holds; `None` for the element's own
    /// block.
    pub part: Option<Name>,
    /// What it holds, in order.
    pub children: EcoVec<TextFlow>,
    /// What the element's own block is in a table (SPEC §7.4): a grid or
    /// a cell, with the fields layout reads; `None` for any other block
    /// and for parts.
    pub table: Option<TableRole>,
    /// The element's number, as its counters' values joined by `.` (`3`,
    /// `2.1`), without its numbering pattern; `None` for an element without
    /// a number and for parts. Its running mark carries it (SPEC §7.8).
    pub number: Option<EcoString>,
    /// Whether it is the block of an element of kind `float` (SPEC §7.5),
    /// which layout places by its `placement`; `false` for parts.
    pub float: bool,
    /// Whether it is the block of a margin note (SPEC §7.6): a sidenote, a
    /// margin figure, or an element of kind `note` a component or the
    /// project declares, which layout sets in the margin column; `false`
    /// for parts (#1334).
    pub margin: bool,
    /// Whether it is the block of an element of kind `note`, wherever its
    /// `placement` sets it: a note to the tagger (SPEC §7.6); `false` for
    /// a footnote and for parts.
    pub note: bool,
    /// What the element's template draws behind its block (SPEC §5.3);
    /// `None` for an element without a backdrop, for one a variant shows
    /// as a space and for parts.
    pub backdrop: Option<Arc<TextBackdrop>>,
    /// For the element's own block of a slide, the areas of its layout that
    /// hold its blocks ([`Slide::areas`](crate::pipeline::slides::Slide),
    /// SPEC §11.3, D-1640-1), each of which layout sets in its area.
    pub areas: Option<Arc<SlideAreas>>,
    /// For an element set at the start of the paragraph that follows it
    /// (`display: run-in`, SPEC §7.2), where its text stands: its block
    /// holds no paragraph of its own. `None` for any other block.
    pub run_in: Option<Box<RunInText>>,
}

/// Where the text of a run-in element stands (SPEC §7.2).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct RunInText {
    /// The paragraph it starts, as an index into [`Text::paragraphs`].
    pub paragraph: usize,
    /// The bytes of the paragraph's text that are the element's: its
    /// marker and its content, without the separator after them.
    pub range: Range<usize>,
}

/// The part of a paragraph that a run-in element takes (SPEC §7.2).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct TextRunIn {
    /// The bytes of the paragraph's text it takes, its separator among
    /// them.
    pub range: Range<usize>,
    /// Where its separator starts, the end of its own text.
    pub separator: usize,
    /// The element instance.
    pub location: Location,
}

/// What a block is in a table (SPEC §7.4).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub enum TableRole {
    /// A `grid`, whose blocks are its cells.
    Grid {
        /// How many of its first rows are header rows, which are set again
        /// at the top of every page that continues it.
        header_rows: usize,
    },
    /// A `cell` of a grid.
    Cell(CellSpec),
}

/// Where a cell stands in its grid and how far it spans, as its fields
/// give them: spans of at least one track, and positions counted from 1.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub struct CellSpec {
    /// The columns it spans.
    pub colspan: usize,
    /// The rows it spans.
    pub rowspan: usize,
    /// Its first column, from 1, where it is placed explicitly.
    pub column: Option<usize>,
    /// Its first row, from 1, where it is placed explicitly.
    pub row: Option<usize>,
}

/// The most tracks a span or position of a cell counts: more is taken as
/// this many, with a warning, so that a mistyped number cannot make a
/// grid of millions of tracks.
pub const MAX_TRACKS: usize = 1000;

/// What a block holds.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[expect(
    clippy::large_enum_variant,
    reason = "nearly every entry of a flow is read in order, and boxing blocks costs an allocation each"
)]
pub enum TextFlow {
    /// A paragraph, as an index into [`Text::paragraphs`].
    Paragraph(usize),
    /// A child block.
    Block(TextBlock),
}

/// One paragraph of a build, shaped.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct TextParagraph {
    /// The paragraph shaped, shared with every build and revision that has
    /// an equal paragraph.
    pub shaped: Arc<Shaped>,
    /// The style of the element (or the part of one) whose content the
    /// paragraph is: its paragraph properties (`leading`, `indent`,
    /// `align`, `justify`) are the paragraph's.
    pub style: ComputedStyle,
    /// The element whose content the paragraph is.
    pub span: Span,
    /// The location of that element. The paragraphs of its body and of its
    /// parts share it.
    pub location: Location,
    /// For each segment of the paragraph ([`Paragraph::segments`]), the
    /// style its text is set in and its face.
    pub segments: EcoVec<SegmentStyle>,
    /// Where the paragraph's text came from: ranges of it that are the text
    /// of a source node, in order. Objects are in no range.
    pub sources: EcoVec<TextSource>,
    /// The element each object character of the text stands for, in the
    /// order of the text.
    pub objects: EcoVec<TextObject>,
    /// The anchors of the footnotes in the paragraph, in the order of the
    /// text.
    pub notes: EcoVec<TextAnchor>,
    /// Where the block trailer it ends with starts in its text (SPEC §5.1,
    /// §5.2): an `align-end` trailer, which the line it is on sets flush
    /// with the end of the line's slot.
    pub trailer: Option<usize>,
    /// Where the `#pause`s written in it stand in its text, in order.
    pub pauses: EcoVec<usize>,
    /// Where text that hangs past the end of its line starts: the gap
    /// before a trailer with `trailer-position: margin` (D-1343-1).
    pub hung_from: Option<usize>,
    /// The boxes of the inline elements in it that draw one (SPEC §7.2):
    /// a background, a border or padding around their text, outer boxes
    /// before the boxes inside them.
    pub boxes: EcoVec<TextBox>,
    /// The run-in elements it starts with (`display: run-in`, SPEC §7.2),
    /// in order: at the start of its text, but for the markers of the
    /// elements around it.
    pub run_ins: EcoVec<TextRunIn>,
    /// The markers it starts with that hang before its text (SPEC §4.5,
    /// `marker-position: hanging`), or `None` where it starts with none
    /// or they are set inside its first line.
    pub hang: Option<crate::layout::Hang>,
}

/// The box of an inline element (SPEC §7.2): the bytes of its paragraph's
/// text that it holds, which layout frames with the element's background,
/// borders and padding, split where its lines break.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct TextBox {
    /// The bytes of the paragraph's text the box holds, without the spaces
    /// at its ends, which stay outside it.
    pub range: Range<usize>,
    /// The element's node: the shapes the box draws come from it, for the
    /// span map and the leak check (SPEC §6.4).
    pub span: Span,
    /// The element instance.
    pub location: Location,
    /// The element's name, which an Office file's shape of the box takes.
    pub element: QualifiedName,
    /// The element's computed style, which its background, borders,
    /// padding and `box-decoration-break` are read from.
    pub style: ComputedStyle,
}

/// An object character of a paragraph's text (SPEC §7.2): content that is
/// not text, which layout sizes, such as inline maths, an image, a
/// reference, or the anchor of a note or float.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct TextObject {
    /// Where the character is in the paragraph's text.
    pub at: usize,
    /// The element it stands for.
    pub element: QualifiedName,
    /// The element's node.
    pub span: Span,
    /// The element instance.
    pub location: Location,
    /// For a chunk of an inline formula, which.
    pub math: Option<MathChunk>,
    /// For an image, the image, which layout sizes.
    pub image: Option<TextImage>,
    /// For a drawing, the drawing, which layout lays out (SPEC §9).
    pub drawing: Option<Arc<TextDrawing>>,
    /// For the space a dynamic element keeps beside what it shows, the
    /// size of that space (SPEC §10.5).
    pub spacer: Option<Spacer>,
    /// For a slide of a handout, the picture of the slide that layout
    /// sizes (SPEC §10.4).
    pub slide: Option<TextSlide>,
    /// For an image whose file does not exist, the box drawn in its place
    /// (SPEC §7.2, #1341): `image` is then a blank one that sizes it.
    pub placeholder: Option<TextPlaceholder>,
}

/// The box that stands for an image whose file does not exist (SPEC §7.2,
/// #1341).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct TextPlaceholder {
    /// The paragraph of its text, by index into the build's: in no block,
    /// as a drawing's label is.
    pub paragraph: usize,
    /// The style of its box: the image's part `placeholder`.
    pub style: ComputedStyle,
}

/// A slide of a handout as an object of a paragraph (SPEC §10.4): a
/// picture of the slide at its last step, as the deck of the handout lays
/// it out ([`crate::db::Build::deck`]), with what its element asks of its
/// size and description.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct TextSlide {
    /// The computed `width` of its `#slide` element: `auto`, the width of
    /// its paragraph's lines, a length, or a ratio or number of that width.
    pub width: Value,
    /// Its description (SPEC §11.1): the text of its first heading, or
    /// *Slide n*.
    pub alt: EcoString,
}

/// The space a dynamic element keeps after what it shows on a static
/// target, so that its box is the one `reserve` gives it (SPEC §10.5): it
/// makes up the width its content does not fill and reaches the box's
/// height above the baseline. It binds to the content before it and shows
/// nothing.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub struct Spacer {
    /// The width it makes up.
    pub width: Abs,
    /// How far it reaches above the baseline: the box's height, or zero.
    pub height: Abs,
}

/// An image as an object of a paragraph: the image read, and what its
/// element asks of its size and description.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct TextImage {
    /// The image and its natural size.
    pub loaded: LoadedImage,
    /// The computed `width` of its element: `auto`, a length, or a ratio
    /// or number of the width of its paragraph's lines (SPEC §7.2).
    pub width: Value,
    /// Its `alt` text, the description PDF/UA-1 asks for (SPEC §11.1).
    pub alt: Option<EcoString>,
    /// The computed `aspect-ratio`, `object-fit`, `object-position` and
    /// `border-radius` of its element, which crop, place and clip the
    /// image in its box (SPEC §7.2, #1633).
    pub fit: [Value; 4],
}

/// The style and face of a segment of a paragraph.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct SegmentStyle {
    /// The computed style of its text.
    pub style: ComputedStyle,
    /// Its face, as an index into [`Fonts::faces`], or `None` for an object
    /// or text that no font of its chain has.
    pub face: Option<usize>,
    /// How wide it is set, for the one space character of a horizontal
    /// space (`#h(18pt)`, SPEC §4.2), which no line stretches; `None` for
    /// text and objects, which are as wide as they are.
    pub gap: Option<Abs>,
}

/// A range of a paragraph's text that is the text of a source node.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct TextSource {
    /// The byte range in the paragraph's text.
    pub range: Range<usize>,
    /// The node: a text node of markup, a space, a quotation mark, a
    /// `raw` element, or the expression a string came from.
    pub span: Span,
    /// The bytes of the node's text that the range is. As long as `range`
    /// where the paragraph has the node's text as it is; else, as for the
    /// line breaks of `raw`, the bytes the range stands for as a whole, or
    /// [`TextSource::WHOLE`] for text that the node gave in no way the span
    /// map can follow.
    pub within: Range<usize>,
    /// The innermost element instance the text is in, for provenance (SPEC
    /// §6.4), or [`Location::DETACHED`] for text of the paragraph's own
    /// element ([`TextParagraph::location`]).
    pub location: Location,
}

impl TextSource {
    /// The bytes of a node's text that stand for the whole node: they run
    /// past the end of any text, so the span map resolves them to all of
    /// it ([`crate::span_map::text_range`]).
    pub const WHOLE: Range<usize> = 0..usize::MAX;

    /// The bytes of the node's text that the part `part` of the
    /// paragraph's text shows, where `part` starts in this range: the same
    /// part of the node's text, cut at the end of the range, or all of
    /// [`Self::within`] where the paragraph does not have the node's text
    /// as it is.
    pub fn within(&self, part: Range<usize>) -> Range<usize> {
        if self.range.len() != self.within.len() {
            return self.within.clone();
        }
        let start = part.start.clamp(self.range.start, self.range.end);
        let end = part.end.clamp(start, self.range.end);
        let base = self.within.start;
        base + (start - self.range.start)..base + (end - self.range.start)
    }
}

/// Whether Folio's own layout sets a target's lines.
fn lays_out(target: Target) -> bool {
    matches!(target, Target::Pdf | Target::Live)
}

/// The paragraphs of a build, shaped, or `None` when the document could not
/// be styled: those of [`collect_text`], each shaped.
#[salsa::tracked(returns(ref))]
pub fn text(db: &dyn Db, build: Build<'_>) -> Option<Text> {
    let collected = collect_text(db, build).as_ref()?;
    let inputs: Vec<Paragraph> = collected
        .paragraphs
        .iter()
        .map(|p| p.paragraph.clone())
        .collect();
    // An edit stops the query between paragraphs (SPEC §2.3).
    let shaped = db
        .text_cache()
        .shape_all_checked(&inputs, &mut || db.unwind_if_revision_cancelled());
    let paragraphs = collected
        .paragraphs
        .iter()
        .zip(shaped)
        .map(|(p, shaped)| TextParagraph {
            hung_from: p.hung_from.filter(|&from| hangs(&shaped, from)),
            shaped,
            style: p.style.clone(),
            span: p.span,
            location: p.location,
            segments: p.segments.clone(),
            sources: p.sources.clone(),
            objects: p.objects.clone(),
            notes: p.notes.clone(),
            trailer: p.trailer,
            pauses: p.pauses.iter().map(|(at, _)| *at).collect(),
            boxes: p.boxes.clone(),
            run_ins: p.run_ins.clone(),
            hang: p.hang,
        })
        .collect();
    Some(Text {
        paragraphs,
        root: collected.root.clone(),
        maths: collected.maths.clone(),
        notes: collected.notes.clone(),
        continued: collected.continued.clone(),
        spaces: collected.spaces.clone(),
        pictures: collected.pictures.clone(),
    })
}

/// Whether text that starts at `from` can hang past the end of its line
/// (`trailer-position: margin`): only after text that runs left to right,
/// since the line's order puts it before a right-to-left end.
pub(crate) fn hangs(shaped: &Shaped, from: usize) -> bool {
    let before = shaped.items.partition_point(|item| item.range.start < from);
    let level = match before.checked_sub(1).and_then(|i| shaped.items.get(i)) {
        Some(item) => item.level.max(shaped.level),
        None => shaped.level,
    };
    shaped.level.is_multiple_of(2) && level.is_multiple_of(2)
}

/// The paragraphs of a build before shaping, with the blocks that hold them.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Collected {
    /// The paragraphs, in the order of [`Text::paragraphs`].
    pub paragraphs: EcoVec<CollectedParagraph>,
    /// The blocks that hold them, as [`Text::root`].
    pub root: TextBlock,
    /// The formulas, as [`Text::maths`].
    pub maths: EcoVec<TextMath>,
    /// The footnotes, as [`Text::notes`].
    pub notes: EcoVec<TextBlock>,
    /// The marks of continued footnotes, as [`Text::continued`].
    pub continued: EcoVec<Option<usize>>,
    /// The spaces, as [`Text::spaces`].
    pub spaces: EcoVec<TextSpace>,
    /// The blocks sized as pictures, as [`Text::pictures`].
    pub pictures: EcoVec<Location>,
    /// The points of the pictures in the paragraphs that have some, by the
    /// location of their objects (SPEC §7.1): only layout reads them.
    pub points: EcoVec<(Location, PicturePoints)>,
}

/// Which point of a picture in a line is level with the line, and its own
/// points (SPEC §7.1, D-965-2, D-965-3).
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub struct PicturePoints {
    /// Its own centre: for a drawing, in its coordinates; for an image,
    /// shares of its width from the left and of its height from the top.
    pub center: Option<(Scalar, Scalar)>,
    /// Its own baseline, a height given as `center`'s is.
    pub baseline: Option<Scalar>,
    /// Its `align-point`.
    pub align: PictureAlign,
}

/// The `align-point` of a picture in a line (SPEC §7.1).
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum PictureAlign {
    /// Its own baseline, or else its foot, on the baseline.
    Baseline,
    /// Its top at the top of the text's capitals.
    Top,
    /// Its centre half the height of an "x" above the baseline.
    Center,
    /// Its foot on the baseline.
    Bottom,
}

/// A paragraph of a build, split into segments set in their fonts, before
/// shaping. Its fields are those of [`TextParagraph`].
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct CollectedParagraph {
    /// Its text and segments, as shaping takes them.
    pub paragraph: Paragraph,
    /// As [`TextParagraph::style`].
    pub style: ComputedStyle,
    /// As [`TextParagraph::span`].
    pub span: Span,
    /// As [`TextParagraph::location`].
    pub location: Location,
    /// As [`TextParagraph::segments`].
    pub segments: EcoVec<SegmentStyle>,
    /// As [`TextParagraph::sources`].
    pub sources: EcoVec<TextSource>,
    /// As [`TextParagraph::objects`].
    pub objects: EcoVec<TextObject>,
    /// As [`TextParagraph::notes`].
    pub notes: EcoVec<TextAnchor>,
    /// As [`TextParagraph::trailer`].
    pub trailer: Option<usize>,
    /// As [`TextParagraph::hung_from`].
    pub hung_from: Option<usize>,
    /// As [`TextParagraph::boxes`].
    pub boxes: EcoVec<TextBox>,
    /// As [`TextParagraph::run_ins`].
    pub run_ins: EcoVec<TextRunIn>,
    /// As [`TextParagraph::hang`].
    pub hang: Option<crate::layout::Hang>,
    /// Where each `#pause` in it stands in its text, with the pause's
    /// instance (SPEC §10.1): a pause shows nothing, so the targets that
    /// show steps by hiding the text after it (PPTX's split slides) find
    /// its place here.
    pub pauses: EcoVec<(usize, Location)>,
}

/// The paragraphs of a build, collected from the styled tree and set in
/// fonts by fallback but not shaped, or `None` when the document could not
/// be styled. Every build checks the fonts of their segments
/// ([`crate::fonts::check_fonts`]); the targets that are laid out shape
/// them ([`text()`]). For those targets, reports `features` that are not
/// OpenType feature settings, `lang` values that are not language tags,
/// and `hyphenate: true` for a language without hyphenation patterns:
/// what shaping and breaking read, which DOCX and PPTX leave to Word and
/// PowerPoint; and elements that layout does not draw yet.
#[salsa::tracked(returns(ref))]
pub fn collect_text(db: &dyn Db, build: Build<'_>) -> Option<Collected> {
    let styled = step_styled(db, build)?;
    let resolution = resolution(db, build)?;
    let root = crate::pipeline::selected_root(db, build)?;
    let spaces = crate::pipeline::select(db, build.base(db))
        .as_ref()
        .map(|selected| {
            selected
                .spaces
                .iter()
                .map(|space| ((space.location, space.part.clone()), space))
                .collect()
        })
        .unwrap_or_default();
    db.font_runs().tick();
    let mut collector = collector(db, build, styled, resolution, spaces);
    collector.element(root, &styled.root);

    let root = collector.root.take().expect("the root is a block");
    Some(Collected {
        paragraphs: collector.pending.into_iter().collect(),
        root,
        maths: collector.maths.into_iter().collect(),
        notes: collector
            .notes
            .into_iter()
            .map(|note| note.expect("every footnote is collected"))
            .collect(),
        continued: collector.continued.into_iter().collect(),
        spaces: collector.measured.into_iter().collect(),
        pictures: collector.pictures.into_iter().collect(),
        points: collector.points.into_iter().collect(),
    })
}

/// A collector of the paragraphs of a build, from its first paragraph.
fn collector<'a>(
    db: &'a dyn Db,
    build: Build<'a>,
    styled: &'a crate::style::Styled,
    resolution: &'a Resolution,
    spaces: HashMap<(Location, Option<Name>), &'a Space>,
) -> Collector<'a> {
    let project = build.project(db);
    let fonts = fonts(db, project);
    let default_lang =
        Lang::new(project.manifest(db).project.lang.v.as_str()).unwrap_or_else(Lang::english);
    Collector {
        db,
        build,
        width_reported: &styled.width_reported,
        project,
        props: &styled.properties,
        fonts,
        cache: db.text_cache(),
        default_lang,
        chains: crate::hash::FastMap::default(),
        settings: HashMap::new(),
        reported: HashSet::new(),
        laid_out: lays_out(build.target(db)),
        handout: !build.deck(db) && crate::pipeline::slides::is_handout(styled),
        areas: crate::pipeline::sequence(db, build)
            .as_ref()
            .and_then(|sequenced| sequenced.slides.as_ref())
            .into_iter()
            .flat_map(|slides| &slides.slides)
            .filter_map(|slide| Some((slide.start, slide.areas.clone()?)))
            .collect(),
        handout_slides: 0,
        pending: Vec::new(),
        apart: HashSet::new(),
        trailers_set: Vec::new(),
        blocks: Vec::new(),
        root: None,
        owner: Span::detached(),
        resolution,
        markers: Vec::new(),
        maths: Vec::new(),
        notes: Vec::new(),
        in_note: false,
        noting: None,
        staying: None,
        left_out_note: false,
        continued: Vec::new(),
        template_grids: 0,
        placed: Vec::new(),
        spaces,
        measuring: None,
        measured: Vec::new(),
        pictures: Vec::new(),
        points: Vec::new(),
        drawn_from: draw::DrawnFrom::default(),
        run_ins: Vec::new(),
        trailer_measured: None,
        animations: &styled.frames,
        states: None,
        in_state: false,
    }
}

/// Text a page prints apart from the flow (SPEC §7.1): what the `content`
/// of a page's header or footer, or of a `blank` page, gives for one page,
/// in a build, with the style of its part (`header`, `footer`) or of the
/// page (`None`).
#[salsa::interned(debug)]
pub(crate) struct FurnitureKey<'db> {
    #[returns(copy)]
    build: Build<'db>,
    #[returns(ref)]
    style: ComputedStyle,
    #[returns(ref)]
    part: Option<Name>,
    #[returns(ref)]
    text: EcoString,
}

/// The text of a page's header, footer or blank page, `key`: one paragraph
/// in a block of its style, set in fonts by fallback and shaped, standing
/// for the document's root, which the page builder sets on each page with
/// that page's number. `None` when the document could not be styled.
#[salsa::tracked(returns(ref))]
pub(crate) fn furniture_text<'db>(db: &'db dyn Db, key: FurnitureKey<'db>) -> Option<Text> {
    let build = key.build(db);
    let styled = step_styled(db, build)?;
    let resolution = resolution(db, build)?;
    let root = crate::pipeline::selected_root(db, build)?;
    let style = key.style(db);
    let mut collector = collector(db, build, styled, resolution, HashMap::new());
    collector.open(style, root, key.part(db).clone());
    let mut builder = Builder::default();
    builder.push_part(key.text(db), style, root.span, TextSource::WHOLE, false);
    collector.finish_as(builder, style, root.span, root.location);
    collector.close();
    collected_alone(db, collector)
}

/// The text of a collector that collected one block apart from the flow,
/// shaped.
fn collected_alone(db: &dyn Db, mut collector: Collector<'_>) -> Option<Text> {
    let block = collector.root.take()?;
    let inputs: Vec<Paragraph> = collector
        .pending
        .iter()
        .map(|p| p.paragraph.clone())
        .collect();
    let shaped = db.text_cache().shape_all_checked(&inputs, &mut || {});
    let paragraphs = collector
        .pending
        .into_iter()
        .zip(shaped)
        .map(|(p, shaped)| TextParagraph {
            hung_from: p.hung_from.filter(|&from| hangs(&shaped, from)),
            shaped,
            style: p.style,
            span: p.span,
            location: p.location,
            segments: p.segments,
            sources: p.sources,
            objects: p.objects,
            notes: p.notes,
            trailer: p.trailer,
            pauses: p.pauses.iter().map(|(at, _)| *at).collect(),
            boxes: p.boxes,
            run_ins: p.run_ins,
            hang: p.hang,
        })
        .collect();
    Some(Text {
        paragraphs,
        root: block,
        maths: EcoVec::new(),
        notes: EcoVec::new(),
        continued: EcoVec::new(),
        spaces: EcoVec::new(),
        pictures: EcoVec::new(),
    })
}

/// A drawing of page furniture (D-2058-1) in a build, with the part of the
/// page it is in.
#[salsa::interned(debug)]
pub(crate) struct FurnitureDrawingKey<'db> {
    #[returns(copy)]
    pub(crate) build: Build<'db>,
    #[returns(ref)]
    drawing: Arc<crate::style::TemplateDrawing>,
}

/// The text of a drawing in a page's header or footer, `key` (D-2058-1): a
/// paragraph that holds the drawing alone, after the paragraphs of its
/// labels, as [`furniture_text`] gives a line of text. `None` when the
/// document could not be styled.
#[salsa::tracked(returns(ref))]
pub(crate) fn furniture_drawing_text<'db>(
    db: &'db dyn Db,
    key: FurnitureDrawingKey<'db>,
) -> Option<Text> {
    let build = key.build(db);
    let styled = step_styled(db, build)?;
    let resolution = resolution(db, build)?;
    let root = crate::pipeline::selected_root(db, build)?;
    let drawing = key.drawing(db);
    let mut collector = collector(db, build, styled, resolution, HashMap::new());
    collector.open(&drawing.style, root, None);
    let mut builder = Builder::default();
    collector.template_drawing(root, drawing, &mut builder);
    collector.finish_as(builder, &drawing.style, root.span, root.location);
    collector.close();
    let text = collected_alone(db, collector)?;
    crate::fonts::check_label(db, build, &styled.properties, &text, drawing.span);
    Some(text)
}

/// What shaping and breaking read of a style.
#[derive(Clone)]
struct Settings {
    lang: Lang,
    hyphenate: bool,
    features: EcoVec<Feature>,
    /// The case letters are set in (`text-transform`, D-1339-1).
    case: folio_text::Case,
}

struct Collector<'a> {
    db: &'a dyn Db,
    /// The sampled states of animations that the tree does not hold
    /// ([`crate::style::Styled::frames`], SPEC §10.3).
    animations: &'a EcoVec<crate::style::AnimationStates>,
    /// The other states of the animation being collected, as drawings,
    /// which the drawing of its shown state, at the location given, shares
    /// its box with (SPEC §10.3).
    states: Option<draw::ShownStates>,
    /// Whether the drawing being collected is a sampled state of an
    /// animation, which Select has not seen (SPEC §10.3): what it would
    /// leave out, content for other variants and `display: none`, is left
    /// out as it is collected.
    in_state: bool,
    /// The build, for the text a link shows ([`crate::model::link_text`]).
    build: Build<'a>,
    /// The elements whose `width` the style stage warned of
    /// ([`crate::style::Styled::width_reported`]).
    width_reported: &'a std::collections::BTreeSet<QualifiedName>,
    project: Project,
    props: &'a Properties,
    fonts: &'a Fonts,
    cache: &'a Cache,
    default_lang: Lang,
    /// The faces of each font request's chain.
    chains: crate::hash::FastMap<Request, EcoVec<usize>>,
    /// The settings of each style.
    settings: HashMap<ComputedStyle, Settings>,
    /// Values already reported, so each is reported once per build.
    reported: HashSet<EcoString>,
    /// Whether Folio lays the build out: only then are values that shaping
    /// and breaking cannot use, and elements it does not draw, reported.
    laid_out: bool,
    /// Whether the build is a handout (SPEC §10.4): its slides are
    /// pictures, each a paragraph of its own.
    handout: bool,
    /// The areas of the slides whose layouts' areas hold their blocks, by
    /// the slides' elements ([`TextBlock::areas`]).
    areas: HashMap<Location, Arc<SlideAreas>>,
    /// The slides of a handout collected so far.
    handout_slides: usize,
    pending: Vec<CollectedParagraph>,
    /// The paragraphs in `pending` that [`Self::detached`] collected: of a
    /// drawing's labels and of the boxes of missing images.
    apart: HashSet<usize>,
    /// The element instances whose block trailer is set (SPEC §5.1).
    trailers_set: Vec<Location>,
    /// The blocks being collected, innermost last.
    blocks: Vec<TextBlock>,
    /// The root block, once it is done.
    root: Option<TextBlock>,
    /// The innermost element being collected that the document model did
    /// not make: the source of text that records no node of its own.
    owner: Span,
    /// What the Resolve stage generated.
    resolution: &'a Resolution,
    /// The markers waiting for the next paragraph, outermost first.
    markers: Vec<Pending>,
    /// The formulas, in document order.
    maths: Vec<TextMath>,
    /// The footnotes, each `None` from its anchor until its blocks are
    /// collected, after the paragraph it is anchored in.
    notes: Vec<Option<TextBlock>>,
    /// Whether it collects a footnote's blocks.
    in_note: bool,
    /// The note whose blocks are collected next, which is set in the margin
    /// or at the foot, not anchored again.
    noting: Option<Location>,
    /// The block placed in the margin from inside a note that is collected
    /// next, as a block of that note.
    staying: Option<Location>,
    /// Whether the inline content just set ended at a footnote Resolve left
    /// out, after a space or at the start of the text, so that a space
    /// right after it is dropped.
    left_out_note: bool,
    /// The paragraph of each footnote's continuation mark, as
    /// [`Text::continued`].
    continued: Vec<Option<usize>>,
    /// The content fields the template of the innermost templated element
    /// being collected has placed: each is collected where it is first
    /// placed only, so that no element instance is collected twice; with
    /// the element a `slot(s, element)` took from it (D-478-1).
    placed: Vec<(Name, Option<QualifiedName>)>,
    /// How many grids the template of the innermost templated element
    /// being collected has made, which tells their locations apart.
    template_grids: u64,
    /// The spaces Select made, by element instance and part.
    spaces: HashMap<(Location, Option<Name>), &'a Space>,
    /// The element whose content is being collected for measuring, which
    /// is not its own space there.
    measuring: Option<Location>,
    /// The spaces collected, as [`Text::spaces`].
    measured: Vec<TextSpace>,
    /// The blocks sized as pictures, as [`Text::pictures`].
    pictures: Vec<Location>,
    /// As [`Collected::points`].
    points: Vec<(Location, PicturePoints)>,
    /// While a generated drawing is collected: the instance's children it
    /// visits, by span, and the primitives drawn from one of them, which
    /// take its style where they stand outside it (SPEC §3.2, #1255).
    drawn_from: draw::DrawnFrom,
    /// The run-in elements whose blocks are collected, waiting for the
    /// paragraph that follows them, whose text they start (SPEC §7.2).
    run_ins: Vec<(Element, StyledNode)>,
    /// The trailer below the table or display just measured
    /// ([`Self::trailer_after`]).
    trailer_measured: Option<TextBlock>,
}

/// The block of a trailer set below its element's content
/// (`trailer-position: below`, SPEC §5.1).
fn trailer_below(trailer: &Expansion) -> Option<&TemplateBlock> {
    match trailer.body.as_deref() {
        Some([TemplatePiece::Block(block)]) if block.kind == BlockKind::Trailer => Some(block),
        _ => None,
    }
}

/// What a trailer shows of its pieces: text and numbers, with the blocks
/// that hold them. Content, slots and images are not set in a trailer.
fn trailer_shown(pieces: &[TemplatePiece]) -> EcoVec<TemplatePiece> {
    let shown = pieces.iter().filter_map(|piece| match piece {
        TemplatePiece::Text { .. } | TemplatePiece::Counter { .. } => Some(piece.clone()),
        TemplatePiece::Block(block) => Some(TemplatePiece::Block(TemplateBlock {
            children: trailer_shown(&block.children),
            ..block.clone()
        })),
        _ => None,
    });
    shown.collect()
}

/// An element anchored in a paragraph whose content is blocks, and for a
/// footnote, its index in [`Text::notes`].
type Anchored<'a> = (&'a Element, &'a StyledNode, Option<usize>);

/// A marker waiting for the paragraph it starts.
struct Pending {
    text: EcoString,
    /// The style of the element or part it starts, which places it.
    style: ComputedStyle,
    /// The style its text is set in ([`StyledNode::marker_style`]).
    look: ComputedStyle,
    span: Span,
    /// The instance of the element whose marker it is.
    location: Location,
}

/// A paragraph's text as it is collected.
#[derive(Default)]
struct Builder {
    text: String,
    /// Ranges of one style and kind, in order, covering the text.
    pieces: Vec<Piece>,
    sources: Vec<TextSource>,
    /// The elements its object characters stand for.
    objects: Vec<TextObject>,
    /// The anchors of its footnotes.
    anchors: Vec<TextAnchor>,
    /// Where each `#pause` stands in its text.
    pauses: Vec<(usize, Location)>,
    /// The pauses, by index into `pauses`, written while a quotation mark
    /// waited for its form: they move past it when it is written.
    quoted_pauses: Vec<usize>,
    /// A quotation mark whose form waits for the character after it.
    quote: Option<Quote>,
    /// Where the paragraph's own text starts, after the run-in elements
    /// before it, or a field after what its template drew: a quotation
    /// mark there opens (SPEC §7.2).
    fresh: usize,
    /// Where the text ended after what a render template drew last: a
    /// quotation mark that starts a field placed there opens (SPEC §7.2).
    drawn: usize,
    /// Where the paragraph's own text starts, after its markers and run-in
    /// elements: a horizontal space there starts the paragraph (SPEC §4.2).
    starts: usize,
    /// The innermost inline element instance that text appended now is
    /// in, or [`Location::DETACHED`] for the paragraph's own element.
    within: Location,
    /// Where the text of each inline element being collected starts, the
    /// innermost last.
    open: Vec<usize>,
    /// The boxes of the inline elements that draw one, in the order they
    /// close.
    boxes: Vec<TextBox>,
    /// The markers it starts with, where they hang (SPEC §4.5).
    hang: Option<crate::layout::Hang>,
}

/// A quotation mark of markup, in a style and its language.
struct Quote {
    double: bool,
    style: ComputedStyle,
    lang: Lang,
    span: Span,
}

struct Piece {
    range: Range<usize>,
    style: ComputedStyle,
    kind: PieceKind,
    /// Where to report a problem with the piece's style.
    span: Span,
}

/// What a piece holds.
#[derive(Copy, Clone, Eq, PartialEq)]
enum PieceKind {
    /// Text.
    Text,
    /// The marker of a note: text that a line does not break before.
    Marker,
    /// The object character of an element or image.
    Object,
    /// The object character of an anchor that draws nothing, such as an
    /// unmarked note's or a float's (SPEC §7.2, D-1833-1).
    Anchor,
    /// The object characters of the chunks of an inline formula, as an
    /// index into [`Text::maths`]: they are one piece and one object
    /// segment, which runs left to right as a unit in right-to-left text
    /// ([`SegmentKind::Object`], #287).
    Formula(usize),
    /// The space character of a horizontal space of this width (SPEC
    /// §4.2), a segment of its own.
    Gap(Abs),
}

impl PieceKind {
    /// Whether it is text, which has a font.
    fn is_text(self) -> bool {
        matches!(self, Self::Text | Self::Marker | Self::Gap(_))
    }
}

impl Collector<'_> {
    /// Opens a block of a style: the box of an element, or of its part
    /// `part`.
    fn open(&mut self, style: &ComputedStyle, element: &Element, part: Option<Name>) {
        let table = if part.is_none() {
            self.table_role(element)
        } else {
            None
        };
        let number = if part.is_none() {
            self.resolution
                .number(crate::resolve::Target::element(element.location))
                .map(|number| {
                    number
                        .values
                        .iter()
                        .map(|v| v.to_string())
                        .collect::<Vec<_>>()
                        .join(".")
                        .into()
                })
        } else {
            None
        };
        let role = self.role(element, style);
        let float = part.is_none()
            && (role == LayoutRole::Float
                || (element.kind == ElementKind::Float && role != LayoutRole::Margin));
        if float {
            self.float_hints(element, style);
        }
        let areas = match part {
            None => self.areas.get(&element.location).cloned(),
            Some(_) => None,
        };
        let stays = part.is_none() && self.staying.take_if(|at| *at == element.location).is_some();
        let margin = part.is_none() && role == LayoutRole::Margin && !stays;
        let note = part.is_none() && declared_role(element) == LayoutRole::Margin;
        let backdrop = self.background_grid(element, style);
        self.blocks.push(TextBlock {
            style: style.clone(),
            span: element.span,
            location: element.location,
            element: element.name.clone(),
            table,
            part,
            children: EcoVec::new(),
            number,
            float,
            margin,
            note,
            areas,
            backdrop,
            run_in: None,
        });
    }

    /// What an element's block is in a table, with its fields checked: a
    /// span or position below 1, or above [`MAX_TRACKS`], is a warning, and
    /// taken as the nearest it may be.
    fn table_role(&mut self, element: &Element) -> Option<TableRole> {
        let mut int = |field: &str, min: i64| -> Option<usize> {
            let eval::Value::Int(n) = element.field(field)? else {
                return None;
            };
            let max = MAX_TRACKS as i64;
            if *n < min || *n > max {
                self.report_once(
                    eco_format!("table-field:{:?}:{field}", element.location),
                    Diagnostic::warning(
                        element.span,
                        eco_format!(
                            "`{field}` of `{}` is {n}; it is taken as {}",
                            element.name,
                            (*n).clamp(min, max)
                        ),
                    )
                    .with_hint(eco_format!("it counts from {min} to {max}")),
                );
            }
            usize::try_from((*n).clamp(min, max)).ok()
        };
        if is_builtin(&element.name, "grid") {
            return Some(TableRole::Grid {
                header_rows: int("header-rows", 0).unwrap_or(0),
            });
        }
        if is_builtin(&element.name, "cell") {
            return Some(TableRole::Cell(CellSpec {
                colspan: int("colspan", 1).unwrap_or(1),
                rowspan: int("rowspan", 1).unwrap_or(1),
                column: int("column", 1),
                row: int("row", 1),
            }));
        }
        None
    }

    /// Closes the innermost block and adds it to its parent.
    fn close(&mut self) {
        let block = self.blocks.pop().expect("a block is open");
        match self.blocks.last_mut() {
            Some(parent) => parent.children.push(TextFlow::Block(block)),
            None => self.root = Some(block),
        }
    }

    /// Collects the paragraphs of an element and its descendants, in a
    /// block of the element's.
    fn element(&mut self, element: &Element, node: &StyledNode) {
        if self.anchors_only(element, node) {
            return;
        }
        let noting = self.noting.take();
        if noting != Some(element.location)
            && self.measuring != Some(element.location)
            && self.role(element, &node.style) == LayoutRole::Margin
        {
            self.margin_block(element, node);
            return;
        }
        // A dynamic block whose `fallback` a stylesheet sets shows that in
        // place of its own, as an inline element does (SPEC §10.5).
        let instead = match crate::runtime::static_fallback(
            self.db,
            self.build,
            element,
            node.style.value(self.props, builtin_id!("fallback")),
        ) {
            crate::runtime::Shown::Own => None,
            crate::runtime::Shown::Nothing => return,
            crate::runtime::Shown::Text(text) => Some(text),
        };
        // A slide's block is as large as its master makes it, and the
        // block of an element sized as a picture as wide as its parent's
        // content: `width` sizes the picture (SPEC §7.2, §10.4). Any other
        // block's box is sized by `width` (D-1632-1).
        let sized = self.sized_by_width(&element.name);
        let slide = element.kind == ElementKind::Slide;
        if slide && !sized && !(self.handout || self.build.deck(self.db)) {
            self.check_width(element, &node.style);
        }
        if (sized || slide)
            && node
                .style
                .value(self.props, builtin_id!("width"))
                .is_some_and(|w| *w != Value::Auto)
        {
            self.pictures.push(element.location);
        }
        let space = match self.measuring {
            Some(location) if location == element.location => None,
            _ => self.spaces.get(&(element.location, None)).copied(),
        };
        self.open(&node.style, element, None);
        // An emptied grid lays out no cells; the grid it measures does.
        if space.is_some()
            && let Some(block) = self.blocks.last_mut()
            && matches!(block.table, Some(TableRole::Grid { .. }))
        {
            block.table = None;
        }
        let owner = self.own(element);
        if let Some(text) = instead {
            if space.is_none() {
                let mut builder = self.builder();
                builder.push_part(&text, &node.style, element.span, TextSource::WHOLE, false);
                self.finish(builder, &node.style, element);
            }
            self.owner = owner;
            self.close();
            if let Some(space) = space {
                self.space(space, element);
            }
            return;
        }
        if let Some(expansion) = &node.template {
            // A block a variant shows as a space draws no backdrop (SPEC
            // §5.3, §6.3).
            if let Some(backdrop) = &expansion.backdrop
                && space.is_none()
            {
                self.backdrop(element, &node.style, backdrop);
            }
            self.templated(element, node, expansion);
            self.trailer_unplaced(element, node);
            self.owner = owner;
            self.close();
            return;
        }
        // A marker that no paragraph of the element takes is dropped with
        // it. A space has no paragraph to take one.
        let markers = self.markers.len();
        if let Some(marker) = self.resolution.marker(element.location)
            && marker.part.is_none()
            && space.is_none()
        {
            self.markers.push(Pending {
                text: marker.text.clone(),
                style: node.style.clone(),
                look: node.marker_style().clone(),
                span: element.span,
                location: element.location,
            });
        }
        self.element_content(element, node);
        // The block of a table or a display holds nothing beside it, so a
        // trailer below one follows its block.
        let table = (self.blocks.last())
            .is_some_and(|block| matches!(block.table, Some(TableRole::Grid { .. })));
        let after = (table || is_builtin(&element.name, "math"))
            && (node.trailer.as_deref()).is_some_and(|trailer| trailer_below(trailer).is_some());
        if !after {
            self.trailer_unplaced(element, node);
        }
        if self.markers.len() > markers {
            // No paragraph or display of the element took its marker.
            self.report_once(
                eco_format!("marker-not-set:{:?}", element.location),
                Diagnostic::warning(
                    element.span,
                    "this element's marker is not set, as it holds no text or display to \
                     start",
                )
                .with_hint("start it with text, or hide the marker with `marker: none`"),
            );
        }
        self.markers.truncate(markers);
        self.owner = owner;
        self.close();
        if after {
            self.trailer_after(element, node);
        }
        if let Some(space) = space {
            self.space(space, element);
            if let Some(trailer) = self.trailer_measured.take() {
                self.trailer_space(space, trailer);
            }
        }
    }

    /// Where `element`, styled `style`, is put.
    fn role(&self, element: &Element, style: &ComputedStyle) -> LayoutRole {
        layout_role(element, style, self.props)
    }

    /// Whether the innermost blocks open are in a table cell.
    fn in_table_cell(&self) -> bool {
        self.blocks
            .iter()
            .any(|b| matches!(b.table, Some(TableRole::Cell(_))))
    }

    /// Whether a block open is a float that may leave the flow. One set over
    /// its space (`display: overlay`), or inside such a block, stands where
    /// it is written (SPEC §6.3).
    fn in_float(&self) -> bool {
        let (placement, display) = (builtin_id!("placement"), builtin_id!("display"));
        let overlaid = |b: &TextBlock| {
            matches!(
                b.style.value(self.props, display),
                Some(Value::Keyword(k)) if k.as_str() == "overlay"
            )
        };
        let mut outside = self.blocks.iter().take_while(|b| !overlaid(b));
        outside.any(|b| {
            b.float
                && !matches!(
                    b.style.value(self.props, placement),
                    Some(Value::Keyword(k)) if k.as_str() == "here"
                )
        })
    }

    /// Collects a block that stands in the margin beside the flow it is
    /// written in (`placement: margin`, SPEC §7.6): a block of its parent,
    /// which layout takes out of the flow as it does a float. Inside a note
    /// it is a block of the note, which stands in the margin or at the foot
    /// already. In a table cell or a float no margin column sets it.
    fn margin_block(&mut self, element: &Element, node: &StyledNode) {
        let declared = declared_role(element) == LayoutRole::Margin;
        if self.in_note {
            if declared {
                self.note_in_note(element, true);
            } else {
                self.noting = Some(element.location);
                self.staying = Some(element.location);
                self.element(element, node);
            }
            return;
        }
        let within = match (self.in_table_cell(), self.in_float()) {
            (true, _) => Some("a table cell"),
            (_, true) if !declared => Some("a float"),
            _ => None,
        };
        if let Some(within) = within {
            // In every target: its content is in none.
            if !self
                .reported
                .insert(eco_format!("margin-within:{:?}", element.location))
            {
                return;
            }
            diag::report(
                self.db,
                Diagnostic::error(
                    element.span,
                    eco_format!(
                        "this `{}` is placed in the margin from inside {within}, where no margin \
                         column sets it",
                        element.name
                    ),
                )
                .with_hint("move it out into the text, or set it there with `placement: here`"),
            );
            return;
        }
        let in_note = std::mem::replace(&mut self.in_note, true);
        let markers = std::mem::take(&mut self.markers);
        self.noting = Some(element.location);
        self.element(element, node);
        self.markers = markers;
        self.in_note = in_note;
    }

    /// Collects a paragraph the document model made of nothing but notes
    /// and blocks that show nothing in its line: what stands between two
    /// blocks, such as a margin note on its own, stands beside the flow or
    /// in it as a block, and leaves no empty line. `false`, with nothing
    /// collected, for any other element, and for a note whose number its
    /// anchor shows.
    fn anchors_only(&mut self, element: &Element, node: &StyledNode) -> bool {
        if self.in_note
            || !is_builtin(&element.name, "paragraph")
            || node.template.is_some()
            || !self.markers.is_empty()
            || self.resolution.marker(element.location).is_some()
            || self.spaces.contains_key(&(element.location, None))
            || self.in_table_cell()
            || self.in_float()
        {
            return false;
        }
        let Some(eval::Value::Content(body)) = element.field(BODY) else {
            return false;
        };
        let mut kids = StyledChildren::new(node);
        let mut found = Vec::new();
        for child in body.nodes() {
            match child {
                Node::Space(_) => {}
                Node::Element(child)
                    if child.kind != ElementKind::Inline
                        && !is_builtin(&child.name, "footnote") =>
                {
                    let Some(styled) = kids.element(child) else {
                        return false;
                    };
                    let marked = self
                        .resolution
                        .marker(child.location)
                        .is_some_and(|m| m.part.is_none() && !m.text.is_empty());
                    if self.resolution.is_left_out(child.location)
                        || (marked
                            && child.kind == ElementKind::Note
                            && self.role(child, &styled.style) == LayoutRole::Margin)
                    {
                        return false;
                    }
                    found.push((child, styled));
                }
                _ => return false,
            }
        }
        if found.is_empty() {
            return false;
        }
        for (child, styled) in found {
            self.element(child, styled);
        }
        true
    }

    /// Warns of a note inside a note, which is not placed: a margin note
    /// (`margin`) or a footnote.
    fn note_in_note(&mut self, element: &Element, margin: bool) {
        // A margin note, a declared one too, names itself (#1334).
        let (message, hint) = match margin {
            false => (
                "a footnote inside a footnote is not placed, so the output shows only its marker",
                "write its text into the outer footnote",
            ),
            true => (
                "a margin note inside a note is not placed, so the output shows only its marker",
                "write its text into the outer note",
            ),
        };
        self.report_once(
            "footnote-in-footnote".into(),
            Diagnostic::warning(element.span, message).with_hint(hint),
        );
    }

    /// Records a space of `element` (SPEC §6.3), with the block of the
    /// content it measures, collected into a tree of its own, in no block
    /// of the document's, as a footnote's blocks are; markers waiting for
    /// a paragraph do not reach it.
    fn space(&mut self, space: &Space, element: &Element) {
        let measure = space.measure.as_ref().and_then(|measure| {
            let blocks = std::mem::take(&mut self.blocks);
            let root = self.root.take();
            let markers = std::mem::take(&mut self.markers);
            match measure {
                Measure::Element(shown, node) => {
                    let measuring = self.measuring.replace(element.location);
                    self.element(shown, node);
                    self.measuring = measuring;
                }
                Measure::Part(content, node) => {
                    let mut kids = StyledChildren::new(node);
                    self.open(&node.style, element, space.part.clone());
                    let owner = self.own(element);
                    // The part's marker starts it, as where it is shown.
                    if let Some(marker) = self.resolution.marker(element.location)
                        && marker.part == space.part
                    {
                        self.markers.push(Pending {
                            text: marker.text.clone(),
                            style: node.style.clone(),
                            look: node.marker_style().clone(),
                            span: element.span,
                            location: element.location,
                        });
                    }
                    self.content(content, &node.style, element, &mut kids);
                    self.markers.clear();
                    self.owner = owner;
                    self.close();
                }
                // As the template places it where it is shown (D-880-1).
                Measure::Node(measured) => {
                    let placed = std::mem::take(&mut self.placed);
                    let owner = self.own(element);
                    self.template_block_at(
                        &measured.element,
                        &measured.node,
                        &measured.block,
                        space.location,
                    );
                    self.owner = owner;
                    self.placed = placed;
                }
            }
            let measured = self.root.take();
            self.root = root;
            self.blocks = blocks;
            self.markers = markers;
            measured
        });
        self.measured.push(TextSpace {
            location: space.location,
            part: space.part.clone(),
            kind: space.kind,
            measure,
        });
    }

    /// Collects an element shown with a render template (SPEC §5.3): its
    /// header, a block of the part [`HEADER_PART`], then its body, or its
    /// content where the template has no body, in its own block, which is
    /// open.
    fn templated(&mut self, element: &Element, node: &StyledNode, expansion: &Expansion) {
        // The grids of this instance are counted from its first, so that
        // their locations do not depend on what comes before it.
        let grids = std::mem::replace(&mut self.template_grids, 0);
        let placed = std::mem::take(&mut self.placed);
        self.templated_content(element, node, expansion);
        self.template_grids = grids;
        self.placed = placed;
    }

    fn templated_content(&mut self, element: &Element, node: &StyledNode, expansion: &Expansion) {
        if let Some(header) = &expansion.header {
            self.template_block(element, node, &header.block());
        }
        match &expansion.body {
            Some(body) => {
                self.pieces(element, node, body, &node.style);
                // A part shown as a space that the template does not place
                // as blocks (it shows it only in a line, with `field`, or a
                // condition leaves it out) keeps its block after the body,
                // so that no answer space is lost and a hidden part takes
                // its room (SPEC §6.3).
                // In the order of the element's fields.
                let unplaced: Vec<Name> = if self.spaces.is_empty() {
                    Vec::new()
                } else {
                    element
                        .fields
                        .iter()
                        .filter_map(|(key, _)| Name::new(key))
                        .filter(|name| {
                            self.spaces
                                .contains_key(&(element.location, Some(name.clone())))
                        })
                        .filter(|name| !self.placed.contains(&(name.clone(), None)))
                        .collect()
                };
                for name in unplaced {
                    if let Some(eval::Value::Content(content)) = element.field(name.as_str())
                        && self.place(&name)
                    {
                        self.slot(element, node, &name, content);
                    }
                }
            }
            None => self.element_content(element, node),
        }
    }

    /// Collects the pieces of an expanded template into the innermost open
    /// block, whose style is `style`: runs of text, numbers, inline fields
    /// and images become paragraphs, and the other pieces blocks.
    fn pieces(
        &mut self,
        element: &Element,
        node: &StyledNode,
        pieces: &[TemplatePiece],
        style: &ComputedStyle,
    ) {
        let mut builder: Option<Builder> = None;
        let mut anchored = Vec::new();
        for piece in pieces {
            match piece {
                TemplatePiece::Text { text, style } => {
                    let b = builder.get_or_insert_with(|| self.builder());
                    b.push_part(text, style, element.span, TextSource::WHOLE, false);
                }
                TemplatePiece::Counter { style } => {
                    if let Some(number) = self.counter_text(element) {
                        let b = builder.get_or_insert_with(|| self.builder());
                        b.push_part(&number, style, element.span, TextSource::WHOLE, false);
                    }
                }
                TemplatePiece::Field { name, style } => {
                    let Some(eval::Value::Content(content)) = element.field(name.as_str()) else {
                        continue;
                    };
                    // A field in a line shows its content there; one whose
                    // content a space replaced shows nothing in the line,
                    // and its space stands where a `slot` places it, or
                    // after the body.
                    if content.is_empty()
                        && self
                            .spaces
                            .contains_key(&(element.location, Some(name.clone())))
                    {
                        continue;
                    }
                    if !self.place(name) || content.is_empty() {
                        continue;
                    }
                    let Some(part) = part_node(node, name) else {
                        continue;
                    };
                    let mut kids = StyledChildren::new(part);
                    if is_inline(content) {
                        let b = builder.get_or_insert_with(|| self.builder());
                        b.start_field();
                        self.inline(content, style, element.span, &mut kids, b, &mut anchored);
                    } else {
                        self.flush(builder.take(), style, element, &mut anchored);
                        self.slot(element, node, name, content);
                    }
                }
                TemplatePiece::Image {
                    path,
                    width,
                    alt,
                    style,
                    span,
                } => {
                    let image = self.template_image(path, width, alt, style, *span);
                    let b = builder.get_or_insert_with(|| self.builder());
                    b.object_with(style, element, element.location, None, image);
                    b.drawn = b.text.len();
                }
                TemplatePiece::Drawing(drawing) => {
                    let b = builder.get_or_insert_with(|| self.builder());
                    self.template_drawing(element, drawing, b);
                    b.drawn = b.text.len();
                }
                TemplatePiece::Slot {
                    name, only, except, ..
                } => {
                    // A slot is placed once, where it is first; a part of it
                    // that `slot(s, element)` takes is placed there too
                    // (D-478-1).
                    if !self.place_part(name, only.as_ref()) {
                        continue;
                    }
                    self.flush(builder.take(), style, element, &mut anchored);
                    if let Some(eval::Value::Content(content)) = element.field(name.as_str()) {
                        let host = if name.as_str() == BODY {
                            Some(node)
                        } else {
                            part_node(node, name)
                        };
                        match (only, host) {
                            // The instances of one element anywhere in the
                            // slot, each with its styled node.
                            (Some(only), Some(host)) => {
                                let mut found = Vec::new();
                                instances_in(content, host, only, &mut found);
                                // Taken from a part, they stand in a block of
                                // the part, as `slot(s)` sets its content.
                                let part = name.as_str() != BODY;
                                if part {
                                    self.open(&host.style, element, Some(name.clone()));
                                }
                                for (instance, styled) in found {
                                    self.element(&instance, styled);
                                }
                                if part {
                                    self.close();
                                }
                            }
                            (Some(_), None) => {}
                            (None, Some(host)) => {
                                let content = without(content, host, except)
                                    .unwrap_or_else(|| content.clone());
                                self.slot(element, node, name, &content);
                            }
                            (None, None) => self.slot(element, node, name, content),
                        }
                    }
                }
                TemplatePiece::Block(block) => {
                    self.flush(builder.take(), style, element, &mut anchored);
                    self.template_block(element, node, block);
                }
            }
        }
        self.flush(builder, style, element, &mut anchored);
    }

    /// Records that the current template places a content field, and
    /// whether it is the first time: a field placed twice is collected the
    /// first time only.
    fn place(&mut self, name: &Name) -> bool {
        self.place_part(name, None)
    }

    /// [`Self::place`], for the instances of one element in a field that
    /// `slot(s, element)` places (D-478-1).
    fn place_part(&mut self, name: &Name, only: Option<&QualifiedName>) -> bool {
        let key = (name.clone(), only.cloned());
        if self.placed.contains(&key) {
            return false;
        }
        self.placed.push(key);
        true
    }

    /// The number of an element as a template's `counter()` shows it: its
    /// formatted number, or its values as `1.1` would show them where it
    /// has no `numbering`. `None` for an element without a counter.
    fn counter_text(&self, element: &Element) -> Option<EcoString> {
        self.resolution.counter_text(element.location)
    }

    /// Adds the pieces of an inline element's template to the paragraph
    /// it stands in: its header's, then its body's. A block a template
    /// makes in a line, such as a row, gives its text only.
    fn inline_pieces<'a>(
        &mut self,
        element: &'a Element,
        node: &'a StyledNode,
        pieces: &[TemplatePiece],
        out: &mut Builder,
        anchored: &mut Vec<Anchored<'a>>,
    ) {
        for piece in pieces {
            match piece {
                TemplatePiece::Text { text, style } => {
                    out.push_part(text, style, element.span, TextSource::WHOLE, false);
                }
                TemplatePiece::Counter { style } => {
                    if let Some(number) = self.counter_text(element) {
                        out.push_part(&number, style, element.span, TextSource::WHOLE, false);
                    }
                }
                TemplatePiece::Field { name, style } => {
                    if !self.place(name) {
                        continue;
                    }
                    // Blocks cannot stand in a line: a content field of
                    // blocks is left out of an inline element's template.
                    if let (Some(eval::Value::Content(content)), Some(part)) =
                        (element.field(name.as_str()), part_node(node, name))
                        && is_inline(content)
                    {
                        let mut kids = StyledChildren::new(part);
                        out.start_field();
                        self.inline(content, style, element.span, &mut kids, out, anchored);
                    }
                }
                TemplatePiece::Slot {
                    name,
                    style,
                    only,
                    except,
                } => {
                    // An inline element's template has no `slot(s, element)`:
                    // compiling refuses it (D-478-1).
                    debug_assert!(only.is_none() && except.is_empty());
                    if only.is_some() || !self.place(name) {
                        continue;
                    }
                    let Some(eval::Value::Content(content)) = element.field(name.as_str()) else {
                        continue;
                    };
                    let kids_node = if name.as_str() == BODY {
                        Some(node)
                    } else {
                        part_node(node, name)
                    };
                    if let Some(kids_node) = kids_node
                        && is_inline(content)
                    {
                        let mut kids = StyledChildren::new(kids_node);
                        out.start_field();
                        self.inline(content, style, element.span, &mut kids, out, anchored);
                    }
                }
                TemplatePiece::Image {
                    path,
                    width,
                    alt,
                    style,
                    span,
                } => {
                    let image = self.template_image(path, width, alt, style, *span);
                    out.object_with(style, element, element.location, None, image);
                    out.drawn = out.text.len();
                }
                TemplatePiece::Drawing(drawing) => {
                    self.template_drawing(element, drawing, out);
                    out.drawn = out.text.len();
                }
                TemplatePiece::Block(block) => {
                    self.inline_pieces(element, node, &block.children, out, anchored);
                }
            }
        }
    }

    /// Finishes a paragraph of a template's pieces, if one was started,
    /// and collects the notes and floats anchored in it.
    fn flush<'a>(
        &mut self,
        builder: Option<Builder>,
        style: &ComputedStyle,
        element: &Element,
        anchored: &mut Vec<Anchored<'a>>,
    ) {
        let Some(builder) = builder else {
            return;
        };
        self.finish(builder, style, element);
        for (element, node, note) in std::mem::take(anchored) {
            match note {
                Some(index) => self.note(element, node, index),
                None => self.element(element, node),
            }
        }
    }

    /// Collects the body or a part of an element where a template places
    /// it: the body in the element's block, a part in a block of its own
    /// in the part's style.
    fn slot(&mut self, element: &Element, node: &StyledNode, name: &Name, content: &Content) {
        if name.as_str() == BODY {
            let mut kids = StyledChildren::new(node);
            self.body(content, &node.style, element, node, &mut kids);
            return;
        }
        let Some(part) = part_node(node, name) else {
            return;
        };
        let mut kids = StyledChildren::new(part);
        self.open(&part.style, element, Some(name.clone()));
        self.content(content, &part.style, element, &mut kids);
        self.close();
        // A part shown as answer space has its space where the template
        // places it (SPEC §6.3).
        if let Some(space) = self
            .spaces
            .get(&(element.location, Some(name.clone())))
            .copied()
        {
            self.space(space, element);
        }
    }

    /// Collects a block of a template: a row or grid as a grid of cells
    /// (SPEC §7.4), the others as blocks of their part.
    fn template_block(&mut self, element: &Element, node: &StyledNode, block: &TemplateBlock) {
        // One whose space `hidden` or `space` keeps is found by a location
        // of its own; Select left it empty (SPEC §6.3, D-880-1).
        if let Some(space) = block.space {
            let location = space.location(element.location);
            self.template_block_at(element, node, block, location);
            // An emptied grid lays out no cells; the grid it measures does.
            if let Some(parent) = self.blocks.last_mut()
                && let Some(TextFlow::Block(kept)) = parent.children.make_mut().last_mut()
            {
                if matches!(kept.table, Some(TableRole::Grid { .. })) {
                    kept.table = None;
                }
                // A hidden block draws nothing, by `visibility` too.
                if space.kind == SpaceKind::Hidden {
                    kept.backdrop = None;
                }
            }
            let key = (location, Name::new(block.kind.part()));
            if let Some(space) = self.spaces.get(&key).copied() {
                self.space(space, element);
            }
            return;
        }
        // Layout lays a grid out by its location, so each grid of an
        // instance has one of its own, made from the instance's; so does
        // each cell, so that PDF's structure tells the cells' boxes apart
        // and tags each one's content in its own cell (SPEC §11.1).
        let location = if block.kind.is_grid() || matches!(block.kind, BlockKind::Cell) {
            self.template_grids += 1;
            Location {
                source: element.location.source,
                instance: element.location.instance
                    ^ 0x9e37_79b9_7f4a_7c15_u64.wrapping_mul(self.template_grids),
            }
        } else {
            element.location
        };
        self.template_block_at(element, node, block, location);
    }

    /// [`Self::template_block`], for the block at `location`.
    fn template_block_at(
        &mut self,
        element: &Element,
        node: &StyledNode,
        block: &TemplateBlock,
        location: Location,
    ) {
        let table = match block.kind {
            BlockKind::Row | BlockKind::Grid => Some(TableRole::Grid { header_rows: 0 }),
            BlockKind::Cell => Some(TableRole::Cell(CellSpec {
                colspan: 1,
                rowspan: 1,
                column: None,
                row: None,
            })),
            _ => None,
        };
        let backdrop = self.background_grid(element, &block.style);
        self.blocks.push(TextBlock {
            style: block.style.clone(),
            span: element.span,
            location,
            element: element.name.clone(),
            part: Name::new(block.kind.part()),
            children: EcoVec::new(),
            table,
            number: None,
            float: false,
            margin: false,
            note: false,
            backdrop,
            areas: None,
            run_in: None,
        });
        self.pieces(element, node, &block.children, &block.style);
        self.close();
    }

    /// The image a template's `image(..)` names, read; `None`, with an
    /// error at the primitive, for a file that is missing or not an image
    /// Folio reads.
    fn template_image(
        &mut self,
        path: &str,
        width: &Value,
        alt: &Option<EcoString>,
        style: &ComputedStyle,
        span: Span,
    ) -> Option<TextImage> {
        // Reported once per primitive, however many elements it shows in,
        // and only where Folio lays the build out.
        let report = |this: &mut Self, message: EcoString, error: bool| {
            if this.laid_out {
                let diagnostic = if error {
                    Diagnostic::error(span, message.clone())
                } else {
                    Diagnostic::warning(span, message.clone()).with_hint(
                        "convert the text to paths (outlines) in the program that made the image",
                    )
                };
                this.report_once(eco_format!("template-image:{span:?}:{message}"), diagnostic);
            }
        };
        let Some(project_path) = crate::project::ProjectPath::new(path) else {
            report(
                self,
                eco_format!("`{path}` is not a path in the project"),
                true,
            );
            return None;
        };
        // Recorded as an `image` element's file is, so that no build of the
        // same run writes over it.
        report_read(self.db, project_path.clone(), FileKind::Image);
        let Some(file) = data_file(self.db, self.project, project_path.clone()) else {
            // A file the host found but could not take, an output among
            // them: say why, as an `image` element does.
            if self.project.unreadable(self.db).contains_key(&project_path) {
                let (message, hint) = missing_source(self.db, self.project, &project_path);
                let mut diagnostic = Diagnostic::error(span, message.clone());
                if let Some(hint) = hint {
                    diagnostic = diagnostic.with_hint(hint);
                }
                self.report_once(eco_format!("template-image:{span:?}:{message}"), diagnostic);
                return None;
            }
            report(self, eco_format!("the image `{path}` does not exist"), true);
            return None;
        };
        match load_image(self.db, file) {
            Ok(loaded) => Some(TextImage {
                loaded: self.coloured(loaded, style),
                width: width.clone(),
                alt: alt.clone(),
                // A template's image fills its box, at its own shape.
                fit: std::array::from_fn(|_| Value::Auto),
            }),
            Err(message) => {
                report(self, message.clone(), true);
                None
            }
        }
    }

    /// The paragraph of the markers waiting for one, beside a display: in
    /// no block, as a display's block holds no paragraphs, and the content
    /// of the innermost marker's element, in its style, whose number it is
    /// (SPEC §4.5, D-326-1). `None` when no marker waits.
    fn lead(&mut self) -> Option<usize> {
        let owner = self.markers.last()?;
        let (style, span, location) = (owner.style.clone(), owner.span, owner.location);
        let builder = self.builder();
        let blocks = std::mem::take(&mut self.blocks);
        let index = self.pending.len();
        self.finish_as(builder, &style, span, location);
        self.blocks = blocks;
        (self.pending.len() > index).then_some(index)
    }

    /// Makes an element the owner of text without a node of its own,
    /// unless the document model made it (a paragraph, list or section,
    /// whose span is that of its first node or heading), and returns the
    /// previous owner.
    fn own(&mut self, element: &Element) -> Span {
        let previous = self.owner;
        let made = ["paragraph", "list", "enum", "terms"]
            .iter()
            .any(|name| is_builtin(&element.name, name))
            || crate::model::is_made_section(element);
        if !made && !element.span.is_detached() {
            self.owner = element.span;
        }
        previous
    }

    fn element_content(&mut self, element: &Element, node: &StyledNode) {
        // A slide of a handout is a picture of the slide, in a paragraph
        // of its own (SPEC §10.4); what it holds is on the picture only.
        if self.handout && element.kind == ElementKind::Slide {
            self.handout_slide(element, node);
            return;
        }
        // An animation with frames shares one box among its states (SPEC
        // §10.3).
        if is_builtin(&element.name, "animate") {
            self.states = self.animation_states(element, node);
        }
        // A drawing is one object, in a paragraph of its own (SPEC §9);
        // its primitives are drawn by it alone.
        if is_builtin(&element.name, "draw") || self.is_generated(&element.name) {
            self.drawing(element, node);
            return;
        }
        if eval::is_graphic_primitive(&element.name) {
            self.stray_primitive(element);
            return;
        }
        // A code block is a paragraph whose lines end in forced breaks.
        if let Some(text) = raw_text(element) {
            let mut builder = self.builder();
            builder.raw(text, &node.style, element.span);
            self.finish(builder, &node.style, element);
            return;
        }
        // An element with no content to set, such as a component's block
        // without fields of content: layout draws its box, and nothing in
        // it. A misplaced `#doc` is reported by the document model.
        if !is_builtin(&element.name, "doc")
            && !element
                .fields
                .iter()
                .any(|(_, value)| matches!(value, eval::Value::Content(_)))
        {
            // A display is laid out by math layout, as its block's
            // content; images are reported as such. The markers waiting
            // for a paragraph go beside it.
            if let Some(index) = self.formula(element, node, true) {
                self.maths[index].lead = self.lead();
                return;
            }
            // An outline or figure list (SPEC §4.5): a paragraph for each
            // entry Resolve listed, in the list's style.
            if is_builtin(&element.name, "outline") || is_builtin(&element.name, "list-of") {
                self.entries(element, node);
                return;
            }
            // A component's block of reference text, such as a
            // bibliography (SPEC §3.2, D-1586-1): a paragraph for each entry
            // Resolve set.
            if let Some(entries) = self.resolution.reference_list(element) {
                for entry in entries {
                    let mut builder = self.builder();
                    builder.push_part(entry, &node.style, element.span, TextSource::WHOLE, false);
                    self.finish(builder, &node.style, element);
                }
                return;
            }
            // An image where blocks stand is a paragraph of its own.
            if is_image(&element.name) {
                let mut builder = self.builder();
                self.image_object(&node.style, element, node, &mut builder);
                self.finish(builder, &node.style, element);
                return;
            }
            if is_builtin(&element.name, "math") {
                self.not_laid_out(element);
                return;
            }
            // The place of what is collected, in an entry that nothing is
            // printed in, which a space may measure (SPEC §6.2).
            if crate::model::collected::is_slot(element) {
                return;
            }
            // An empty grid or cell is laid out as such (SPEC §7.4).
            if is_builtin(&element.name, "grid") || is_builtin(&element.name, "cell") {
                return;
            }
            self.report_once(
                eco_format!("not-laid-out:{}", element.name),
                Diagnostic::warning(
                    element.span,
                    eco_format!(
                        "`{}` is not laid out yet, so the output shows at most its box",
                        element.name
                    ),
                )
                .with_hint("this version of Folio checks it but does not draw what it holds"),
            );
            return;
        }
        // The body and the parts, in the order of the element's fields, as
        // they are written. Each element and part finds its styled node by
        // location or name, so a node that a later stage dropped or added
        // shifts no other (`crate::locate`).
        let parts = element
            .fields
            .iter()
            .any(|(key, value)| key != BODY && matches!(value, eval::Value::Content(_)));
        let kids = if parts {
            styled_children(element, node)
        } else {
            Vec::new()
        };
        for (key, value) in element.fields.iter() {
            let eval::Value::Content(content) = value else {
                continue;
            };
            if key == BODY {
                let mut body_kids = StyledChildren::new(node);
                self.body(content, &node.style, element, node, &mut body_kids);
            } else if let Some(field) = Name::new(key)
                && let Some(part_node) = kids.iter().find_map(|(child, node)| match child {
                    Child::Part(name, _) if *name == key.as_str() => Some(*node),
                    _ => None,
                })
            {
                let mut part_kids = StyledChildren::new(part_node);
                self.open(&part_node.style, element, Some(field.clone()));
                let markers = self.markers.len();
                // An element shown with a template has no marker (SPEC
                // §5.3): the template places its number.
                if let Some(marker) = self.resolution.marker(element.location)
                    && marker.part.as_ref() == Some(&field)
                    && node.template.is_none()
                {
                    self.markers.push(Pending {
                        text: marker.text.clone(),
                        style: part_node.style.clone(),
                        look: part_node.marker_style().clone(),
                        span: element.span,
                        location: element.location,
                    });
                }
                self.content(content, &part_node.style, element, &mut part_kids);
                self.markers.truncate(markers);
                self.close();
                if let Some(space) = self.spaces.get(&(element.location, Some(field))).copied() {
                    self.space(space, element);
                }
            }
        }
    }

    /// Collects the body of `element`, as [`Self::content`] does, and sets
    /// the element's block trailer (SPEC §5.1, §5.2) at the end of the
    /// body's host paragraph: the last of the paragraphs it starts with,
    /// before its first block that is not a paragraph. A body that starts
    /// with such a block takes the trailer in a paragraph of its own at
    /// its start; one whose first paragraphs set no text, at its end.
    fn body<'a>(
        &mut self,
        content: &'a Content,
        style: &ComputedStyle,
        element: &Element,
        node: &StyledNode,
        kids: &mut StyledChildren<'a>,
    ) {
        let Some(trailer) = node.trailer.clone() else {
            self.content(content, style, element, kids);
            return;
        };
        // One below the content is set once the element's block holds all
        // the rest ([`Self::trailer_unplaced`]).
        if self.trailers_set.contains(&element.location) || trailer_below(&trailer).is_some() {
            self.content(content, style, element, kids);
            return;
        }
        self.trailers_set.push(element.location);
        let new_paragraph = |this: &Self, from: usize| {
            this.blocks.last().and_then(|b| {
                b.children[from.min(b.children.len())..]
                    .iter()
                    .find_map(|child| match child {
                        TextFlow::Paragraph(i) => Some(*i),
                        TextFlow::Block(_) => None,
                    })
            })
        };
        let host = if is_inline(content) {
            let at = self.blocks.last().map_or(0, |b| b.children.len());
            self.content(content, style, element, kids);
            new_paragraph(self, at)
        } else {
            let elements: Vec<(&Element, &StyledNode)> = content_elements(content)
                .filter_map(|element| Some((element, kids.element(element)?)))
                .collect();
            let runs_in: Vec<bool> = (0..elements.len())
                .map(|i| self.runs_in(&elements, i))
                .collect();
            // A body that starts with another block takes the trailer in a
            // paragraph of its own before it, collected first so that
            // paragraphs keep document order.
            if elements
                .iter()
                .zip(&runs_in)
                .find(|(_, runs_in)| !**runs_in)
                .is_some_and(|((first, _), _)| !is_builtin(&first.name, "paragraph"))
            {
                self.set_trailer(None, element, node, &trailer);
                self.content(content, style, element, kids);
                return;
            }
            let mut host = None;
            let mut leading = true;
            for ((child, child_node), runs_in) in elements.into_iter().zip(runs_in) {
                if runs_in {
                    self.run_in(child, child_node);
                    continue;
                }
                let before = self.blocks.last().map_or(0, |b| b.children.len());
                self.element(child, child_node);
                if !leading {
                    continue;
                }
                if !is_builtin(&child.name, "paragraph") {
                    leading = false;
                    continue;
                }
                // The paragraph element's block, and the paragraph in it.
                let found = self
                    .blocks
                    .last()
                    .and_then(|b| b.children.get(before))
                    .and_then(|child| match child {
                        TextFlow::Block(block) => {
                            block.children.iter().rev().find_map(|c| match c {
                                TextFlow::Paragraph(i) => Some(*i),
                                TextFlow::Block(_) => None,
                            })
                        }
                        TextFlow::Paragraph(i) => Some(*i),
                    });
                if found.is_some() {
                    host = found;
                }
            }
            host
        };
        self.set_trailer(host, element, node, &trailer);
    }

    /// Sets the trailer of an element that no body placed, at the end of
    /// its block: one below its content (`trailer-position: below`,
    /// D-2054-1), as a block; and a bodiless element's, or that of one whose
    /// template places no body, in a paragraph of its own.
    fn trailer_unplaced(&mut self, element: &Element, node: &StyledNode) {
        let Some(trailer) = node.trailer.clone() else {
            return;
        };
        if self.trailers_set.contains(&element.location) {
            return;
        }
        self.trailers_set.push(element.location);
        if let Some(block) = trailer_below(&trailer) {
            let block = TemplateBlock {
                children: trailer_shown(&block.children),
                ..block.clone()
            };
            if self.shows_text(element, &block.children) {
                // A marker no text took starts the content, not its end.
                let markers = std::mem::take(&mut self.markers);
                self.template_block(element, node, &block);
                self.markers = markers;
            }
            return;
        }
        self.set_trailer(None, element, node, &trailer);
    }

    /// Sets the trailer below a table or a display, whose block is closed,
    /// as a block after it. Below one that layout moves out of the text it
    /// would stay behind, so it is left out with a warning; and below one
    /// that is only measured, it is measured on its own
    /// ([`Self::trailer_space`]).
    fn trailer_after(&mut self, element: &Element, node: &StyledNode) {
        if self.measuring == Some(element.location) && self.blocks.is_empty() {
            let content = self.root.take();
            self.trailer_unplaced(element, node);
            self.trailer_measured = self.root.take();
            self.root = content;
            return;
        }
        let role = self.role(element, &node.style);
        let moved = matches!(role, LayoutRole::Float | LayoutRole::Margin)
            && !(self.in_table_cell() || self.in_float());
        if moved || self.blocks.is_empty() {
            self.report_once(
                eco_format!("trailer-moved:{:?}", element.location),
                Diagnostic::warning(
                    element.span,
                    eco_format!(
                        "the trailer below this `{}` is not set, as the `{}` is placed out of \
                         the text",
                        element.name,
                        element.name
                    ),
                )
                .with_hint("put it in a `figure`, and place the figure and set its trailer"),
            );
            return;
        }
        self.trailer_unplaced(element, node);
    }

    /// Keeps the space of the trailer below a table or a display that the
    /// variant shows as `space`, measured in `trailer`: an empty block
    /// after its element's, as the trailer stands where it is shown.
    fn trailer_space(&mut self, space: &Space, trailer: TextBlock) {
        let block = TextBlock {
            children: EcoVec::new(),
            ..trailer.clone()
        };
        match self.blocks.last_mut() {
            Some(parent) => parent.children.push(TextFlow::Block(block)),
            // Only a whole document is in no block, and it is no table.
            None => return,
        }
        self.measured.push(TextSpace {
            location: trailer.location,
            part: trailer.part.clone(),
            kind: match space.kind {
                // Its lines are its element's, not its own.
                SpaceKind::Sized => SpaceKind::Hidden,
                kind => kind,
            },
            measure: Some(trailer),
        });
    }

    /// Whether pieces of a trailer of `element` show text.
    fn shows_text(&self, element: &Element, pieces: &[TemplatePiece]) -> bool {
        pieces.iter().any(|piece| match piece {
            TemplatePiece::Text { text, .. } => !text.trim().is_empty(),
            TemplatePiece::Counter { .. } => self.counter_text(element).is_some(),
            TemplatePiece::Block(block) => self.shows_text(element, &block.children),
            _ => false,
        })
    }

    /// Sets an expanded trailer at the end of paragraph `host`, after a gap
    /// of an em space after which a line may break, so that the trailer
    /// stands at the end of the paragraph's last line where it fits, and
    /// on a line of its own where it does not; its spaces do not break.
    /// Without a host, it is a paragraph of its own in the innermost open
    /// block, where the block now ends.
    fn set_trailer(
        &mut self,
        host: Option<usize>,
        element: &Element,
        node: &StyledNode,
        trailer: &Expansion,
    ) {
        let Some(pieces) = &trailer.body else {
            return;
        };
        // An `align-end` trailer is set flush with the end of its line.
        let (flush, pieces): (bool, &[TemplatePiece]) = match pieces.as_slice() {
            [TemplatePiece::Block(block)] if block.kind == BlockKind::Box => {
                let align = block.style.value(self.props, builtin_id!("align"));
                let end = matches!(align, Some(Value::Keyword(k)) if matches!(k.as_str(), "end" | "right"));
                (end, block.children.as_slice())
            }
            other => (false, other),
        };
        let hung = matches!(
            node.style.value(self.props, builtin_id!("trailer-position")),
            Some(Value::Keyword(k)) if k.as_str() == "margin"
        );
        let flush = flush || hung;
        let mut builder = Builder {
            within: element.location,
            ..Builder::default()
        };
        let mut first_style = None;
        self.trailer_text(element, pieces, &mut builder, &mut first_style);
        if builder.text.trim().is_empty() {
            return;
        }
        let gap_style = first_style.unwrap_or_else(|| node.style.clone());
        // The trailer's text is its element's, in its host paragraph.
        let mut full = Builder {
            within: element.location,
            ..Builder::default()
        };
        full.push_part(
            "\u{2003}",
            &gap_style,
            element.span,
            TextSource::WHOLE,
            false,
        );
        let start = full.text.len();
        for piece in &builder.pieces {
            let text = builder.text[piece.range.clone()].to_owned();
            full.push_part(&text, &piece.style, piece.span, TextSource::WHOLE, false);
        }
        let Some(host) = host.filter(|&h| h < self.pending.len()) else {
            // A paragraph of its own, flush with the end of its line, or
            // past it after the gap.
            let before = self.pending.len();
            let (mut own, at) = if hung {
                let pauses = builder.pauses.iter();
                full.pauses
                    .extend(pauses.map(|(at, pause)| (start + at, *pause)));
                (full, start)
            } else {
                (builder, 0)
            };
            own.within = Location::DETACHED;
            self.finish_as(own, &node.style, element.span, element.location);
            if let Some(paragraph) = self.pending.get_mut(before) {
                paragraph.trailer = flush.then_some(at);
                paragraph.hung_from = hung.then_some(0);
            }
            return;
        };
        let (segments, styles) = self.segments_of(&full);
        let paragraph = &mut self.pending[host];
        let base = paragraph.paragraph.text.len();
        let mut text: EcoString = paragraph.paragraph.text.clone();
        text.push_str(&full.text);
        let mut all = paragraph.paragraph.segments.clone();
        all.extend(segments.into_iter().map(|mut s| {
            s.range = s.range.start + base..s.range.end + base;
            s
        }));
        paragraph.paragraph = Paragraph {
            text,
            segments: all,
        };
        paragraph.segments.extend(styles);
        paragraph
            .sources
            .extend(full.sources.into_iter().map(|mut source| {
                source.range = source.range.start + base..source.range.end + base;
                source
            }));
        // The trailer's pieces cover its text in order, from `start`.
        paragraph.pauses.extend(
            builder
                .pauses
                .iter()
                .map(|(at, pause)| (base + start + at, *pause)),
        );
        // A paragraph that ends with two trailers sets the first flush,
        // and the second after it; one after a hung one hangs with it.
        paragraph.trailer = paragraph.trailer.or(flush.then_some(base + start));
        paragraph.hung_from = paragraph.hung_from.or(hung.then_some(base));
    }

    /// The text of a trailer's pieces, with spaces that do not break, into
    /// `builder`; the style of its first piece into `first`.
    fn trailer_text(
        &mut self,
        element: &Element,
        pieces: &[TemplatePiece],
        builder: &mut Builder,
        first: &mut Option<ComputedStyle>,
    ) {
        for piece in pieces {
            let (text, style) = match piece {
                TemplatePiece::Text { text, style } => (text.clone(), style),
                TemplatePiece::Counter { style } => match self.counter_text(element) {
                    Some(number) => (number, style),
                    None => continue,
                },
                TemplatePiece::Block(block) => {
                    self.trailer_text(element, &block.children, builder, first);
                    continue;
                }
                // Content, slots and images are not set in a trailer.
                _ => continue,
            };
            first.get_or_insert_with(|| style.clone());
            let text = text.replace(" ", "\u{a0}");
            builder.push_part(&text, style, element.span, TextSource::WHOLE, false);
        }
    }

    /// Collects the paragraphs of content, the content of `owner`: one
    /// paragraph if it is inline, else those of its blocks. `kids` finds
    /// the styled node of each element of the content.
    fn content<'a>(
        &mut self,
        content: &'a Content,
        style: &ComputedStyle,
        owner: &Element,
        kids: &mut StyledChildren<'a>,
    ) {
        if !is_inline(content) {
            let elements: Vec<(&Element, &StyledNode)> = content_elements(content)
                .filter_map(|element| Some((element, kids.element(element)?)))
                .collect();
            for (i, (element, node)) in elements.iter().enumerate() {
                if self.runs_in(&elements, i) {
                    self.run_in(element, node);
                } else {
                    self.element(element, node);
                }
            }
            return;
        }
        // A paragraph that only pauses shows nothing for them to start.
        let run_ins = match only_pauses(owner) {
            true => Vec::new(),
            false => std::mem::take(&mut self.run_ins),
        };
        let mut builder = self.builder();
        let mut ahead = Vec::new();
        let taken: EcoVec<TextRunIn> = run_ins
            .iter()
            .filter_map(|(element, node)| self.run_in_text(element, node, &mut builder, &mut ahead))
            .collect();
        let mut anchored = Vec::new();
        self.inline(
            content,
            style,
            owner.span,
            kids,
            &mut builder,
            &mut anchored,
        );
        let index = self.pending.len();
        self.finish(builder, style, owner);
        self.set_run_ins(index, taken);
        for (element, node, note) in ahead.into_iter().chain(anchored) {
            match note {
                Some(index) => self.note(element, node, index),
                None => self.element(element, node),
            }
        }
    }

    /// Whether element `i` of the blocks `elements` is set at the start of
    /// the paragraph that follows it (`display: run-in`, SPEC §7.2,
    /// D-1643-1): it holds one paragraph's text, and what follows it, past
    /// other run-in elements, is a paragraph. Warns of one that is not,
    /// which is set as a block.
    fn runs_in(&mut self, elements: &[(&Element, &StyledNode)], i: usize) -> bool {
        let (element, node) = elements[i];
        if !self.asks_run_in(node) {
            return false;
        }
        // The first element after it that shows something and does not run
        // in itself.
        let next = elements[i + 1..].iter().find(|(e, n)| {
            let joins = || self.asks_run_in(n) && self.no_run_in(e, n).is_none();
            !(only_pauses(e) || joins() && self.share_steps(element, e))
        });
        let hint = if let Some(hint) = self.no_run_in(element, node) {
            hint
        } else if next.is_some_and(|(e, n)| {
            is_builtin(&e.name, "paragraph")
                && n.template.is_none()
                && self.one_line(e, n)
                && layout_role(e, &n.style, self.props) == LayoutRole::Flow
        }) {
            // A slide's title or picture is taken out of its text (SPEC
            // §11.3).
            let taken = next.is_some_and(|(_, n)| {
                !matches!(
                    n.style.value(self.props, builtin_id!("slide-role")),
                    None | Some(Value::None | Value::Auto)
                )
            });
            if taken && self.on_slide() {
                "the paragraph after it has a `slide-role`"
            } else if next.is_none_or(|(e, _)| self.share_steps(element, e)) {
                return true;
            } else {
                "the paragraph after it appears on other steps of the slide than it does"
            }
        } else {
            "write the paragraph it starts right after it, or leave out `display: run-in` for it"
        };
        if self
            .reported
            .insert(eco_format!("run-in:{:?}", element.location))
        {
            diag::report(
                self.db,
                Diagnostic::warning(
                    element.span,
                    "this element cannot run in to a paragraph, so it is set as a block of its own",
                )
                .with_hint(hint),
            );
        }
        false
    }

    /// Why an element cannot run in to any paragraph, whatever follows it:
    /// what would have no place in a line.
    fn no_run_in(&self, element: &Element, node: &StyledNode) -> Option<&'static str> {
        let fields = element.fields.iter();
        let mut content = fields.filter(|(key, v)| {
            *key != BODY && matches!(v, eval::Value::Content(_)) && node.template.is_none()
        });
        if !self.one_line(element, node) || content.next().is_some() {
            return Some(
                "only a heading or another block whose content is text in one paragraph can run in",
            );
        }
        if layout_role(element, &node.style, self.props) != LayoutRole::Flow {
            return Some("its `placement` takes it out of the text");
        }
        if node.trailer.is_some() {
            return Some("it has a `trailer`, which stands at the end of a block");
        }
        if let Some(expansion) = &node.template {
            if expansion.backdrop.is_some() {
                return Some("its template draws a backdrop, which stands behind a block");
            }
            let header = expansion.header.iter().flat_map(|h| h.items.iter());
            let body = expansion.body.iter().flatten();
            if !header.chain(body).all(|piece| in_line(piece, element)) {
                return Some("its template places blocks, which cannot stand in a line");
            }
        }
        if matches!(
            crate::layout::BlockBox::of(
                &node.style,
                self.props,
                element.span,
                Abs::zero(),
                Abs::zero()
            )
            .break_before,
            crate::layout::BreakBefore::Named(_)
        ) {
            return Some("only a block starts the pages of a named master");
        }
        // What its component writes for Word or PowerPoint itself, or a
        // picture of it, stands in the element's place.
        if let Some(mappings) = crate::mapping::target_mappings(self.db, self.build)
            && let Some(Mapping::Component | Mapping::Picture | Mapping::Placeholder) =
                mappings.get(&element.location)
        {
            return Some(
                "its component writes it for this target itself, or it is a picture there",
            );
        }
        // A slide's title goes to the title's place, not to a paragraph
        // (SPEC §11.3).
        let title = matches!(
            node.style.value(self.props, builtin_id!("slide-role")),
            Some(Value::Keyword(k)) if k.as_str() == "title"
        );
        if title && self.on_slide() {
            return Some("it is its slide's title (`slide-role: title`)");
        }
        None
    }

    /// The build's slides, if it is a deck.
    fn slides(&self) -> Option<&crate::pipeline::slides::Slides> {
        crate::pipeline::sequence(self.db, self.build)
            .as_ref()?
            .slides
            .as_deref()
    }

    /// Whether what is collected now is on a slide: a `#slide`, or an
    /// element its component makes one (SPEC §11.3).
    fn on_slide(&self) -> bool {
        self.slides().is_some_and(|slides| {
            let mut starts = slides.slides.iter().map(|slide| slide.start);
            starts.any(|start| self.blocks.iter().any(|b| b.location == start))
        })
    }

    /// Whether the steps of a slide show `a` and `b`, siblings, alike
    /// (SPEC §10.1), so that one paragraph can hold both.
    fn share_steps(&self, a: &Element, b: &Element) -> bool {
        let Some(slides) = self.slides().filter(|_| self.on_slide()) else {
            return true;
        };
        let of = |element: &Element| -> Vec<_> {
            let controls = slides.slides.iter().flat_map(|slide| &slide.controls);
            controls
                .filter(|control| {
                    control.location == element.location
                        && !matches!(control.kind, ControlKind::Alert | ControlKind::Pause)
                })
                .map(|control| &control.steps)
                .collect()
        };
        of(a) == of(b)
    }

    /// Whether a style says `display: run-in`.
    fn asks_run_in(&self, node: &StyledNode) -> bool {
        matches!(
            node.style.value(self.props, builtin_id!("display")),
            Some(Value::Keyword(k)) if k.as_str() == "run-in"
        )
    }

    /// Whether an element is a block whose body is one paragraph's text, or
    /// whose template sets no block and shows none of the body, as where a
    /// placeholder replaces it in its line.
    fn one_line(&self, element: &Element, node: &StyledNode) -> bool {
        let of_template = |expansion: &Expansion| {
            let header = expansion.header.iter().flat_map(|h| h.items.iter());
            let body = expansion.body.iter().flatten();
            expansion.body.is_some()
                && header.chain(body).all(|piece| {
                    !matches!(piece, TemplatePiece::Block(_) | TemplatePiece::Slot { .. })
                })
        };
        element.kind == ElementKind::Block
            && !is_builtin(&element.name, "raw")
            && !self.is_generated(&element.name)
            && !self.spaces.keys().any(|(at, _)| *at == element.location)
            && (matches!(element.field(BODY), Some(eval::Value::Content(c)) if is_inline(c))
                || node.template.as_deref().is_some_and(of_template))
    }

    /// Collects the block of a run-in element, which holds nothing: its
    /// text waits for the paragraph after it ([`Self::run_in_text`]).
    fn run_in(&mut self, element: &Element, node: &StyledNode) {
        self.open(&node.style, element, None);
        self.close();
        self.run_ins.push((element.clone(), node.clone()));
    }

    /// Adds the text of a run-in element to the paragraph it starts (SPEC
    /// §7.2): its marker, its content in its own style, and its separator.
    /// `None` for one that shows nothing.
    fn run_in_text<'a>(
        &mut self,
        element: &'a Element,
        node: &'a StyledNode,
        out: &mut Builder,
        anchored: &mut Vec<Anchored<'a>>,
    ) -> Option<TextRunIn> {
        let style = &node.style;
        let owner = self.own(element);
        let outer = std::mem::replace(&mut out.within, element.location);
        let start = out.text.len();
        // An element shown with a template has no marker (SPEC §5.3).
        if node.template.is_none()
            && let Some(marker) = self.resolution.marker(element.location)
            && marker.part.is_none()
        {
            let look = node.marker_style();
            out.push_part(&marker.text, look, element.span, TextSource::WHOLE, false);
        }
        let mut shown = false;
        if let Some(expansion) = &node.template {
            let placed = std::mem::take(&mut self.placed);
            if let Some(header) = &expansion.header {
                self.inline_pieces(element, node, &header.items, out, anchored);
            }
            if let Some(body) = &expansion.body {
                self.inline_pieces(element, node, body, out, anchored);
                shown = true;
            }
            self.placed = placed;
        }
        if !shown && let Some(eval::Value::Content(content)) = element.field(BODY) {
            let mut kids = StyledChildren::new(node);
            self.inline(content, style, element.span, &mut kids, out, anchored);
        }
        // A closing quotation mark takes its form here, not from the
        // separator.
        out.flush_quote(None);
        // Not into the separator of the one before it.
        if out.shown().len() > start {
            out.trim_space();
        }
        let separator = out.text.len();
        let taken = (separator > start).then(|| {
            if crate::layout::paints_box(style, self.props) {
                out.boxes.push(TextBox {
                    range: start..separator,
                    span: element.span,
                    location: element.location,
                    element: element.name.clone(),
                    style: style.clone(),
                });
            }
            if let Some(Value::Str(text)) = style.value(self.props, builtin_id!("run-in-separator"))
            {
                out.push_part(text, style, element.span, TextSource::WHOLE, false);
            }
            TextRunIn {
                range: start..out.text.len(),
                separator,
                location: element.location,
            }
        });
        out.fresh = out.text.len();
        out.starts = out.fresh;
        out.within = outer;
        self.owner = owner;
        taken
    }

    /// Records the run-in elements that paragraph `index` starts with, in
    /// it and in their blocks, the last that the open blocks hold.
    fn set_run_ins(&mut self, index: usize, taken: EcoVec<TextRunIn>) {
        if taken.is_empty() || index >= self.pending.len() {
            return;
        }
        for run_in in &taken {
            let block = self.blocks.iter_mut().rev().find_map(|block| {
                let children = block.children.make_mut();
                children.iter_mut().rev().find_map(|child| match child {
                    TextFlow::Block(b) if b.location == run_in.location => Some(b),
                    _ => None,
                })
            });
            if let Some(block) = block {
                block.run_in = Some(Box::new(RunInText {
                    paragraph: index,
                    range: run_in.range.start..run_in.separator,
                }));
            }
        }
        self.pending[index].run_ins = taken;
    }

    /// Collects the blocks of footnote `index` into a tree of their own,
    /// whose root is the footnote's block (SPEC §7.8). The block, and the
    /// marker before the note, take the note's style, which inherits from
    /// the document rather than from the anchor, but for the anchor's
    /// `lang`, and its `font` in another language
    /// ([`StyledNode::note_style`]).
    fn note(&mut self, element: &Element, node: &StyledNode, index: usize) {
        let restyled;
        let node = match node.note_style() {
            Some(note) => {
                // The note's own marker, last, stands for the anchor's.
                let mut children = node.children.clone();
                children.extend(note.children.iter().cloned());
                restyled = StyledNode {
                    style: note.style.clone(),
                    children,
                    ..node.clone()
                };
                &restyled
            }
            None => node,
        };
        let blocks = std::mem::take(&mut self.blocks);
        let root = self.root.take();
        let markers = std::mem::take(&mut self.markers);
        let in_note = std::mem::replace(&mut self.in_note, true);
        self.noting = Some(element.location);
        self.element(element, node);
        self.in_note = in_note;
        let note = self.root.take();
        let mark = note
            .as_ref()
            .and_then(|note| self.continuation(note, element));
        self.continued[index] = mark;
        self.root = root;
        self.blocks = blocks;
        self.markers = markers;
        self.notes[index] = note;
    }

    /// The paragraph of the mark that starts the part of a footnote that
    /// runs onto the next page: the word `continued` in the language and
    /// style of the note's first paragraph (SPEC §7.8). Called with no
    /// block open, so that the paragraph is in none.
    fn continuation(&mut self, note: &TextBlock, element: &Element) -> Option<usize> {
        fn first(block: &TextBlock) -> Option<usize> {
            block.children.iter().find_map(|child| match child {
                TextFlow::Paragraph(i) => Some(*i),
                TextFlow::Block(b) => first(b),
            })
        }
        let style = self.pending.get(first(note)?)?.style.clone();
        let lang = self.settings(&style, element.span).lang;
        let word = crate::locale::word(&lang, "continued")?;
        let mut builder = Builder::default();
        builder.push_part(word.text, &style, element.span, TextSource::WHOLE, false);
        let index = self.pending.len();
        self.finish(builder, &style, element);
        (self.pending.len() > index).then_some(index)
    }

    /// Adds inline content to a paragraph. Elements anchored in it whose
    /// content is blocks (notes, floats) go to `anchored`, a footnote with
    /// its index in [`Text::notes`].
    fn inline<'a>(
        &mut self,
        content: &'a Content,
        style: &ComputedStyle,
        span: Span,
        kids: &mut StyledChildren<'a>,
        out: &mut Builder,
        anchored: &mut Vec<Anchored<'a>>,
    ) {
        for node in content.nodes() {
            let after_left_out = std::mem::take(&mut self.left_out_note);
            match node {
                // Text that records no node, such as a string joined to
                // content, stands for the whole element that holds it.
                Node::Text { text, span: own } if own.is_detached() => {
                    out.push_part(text, style, self.owner, TextSource::WHOLE, false);
                }
                Node::Text { text, span: own } => out.push(text, style, *own),
                // A space next to a forced line break would start or end a
                // line, so it is dropped; one next to a horizontal space
                // is that space (SPEC §4.2, D-1345-2). Spaces on both sides
                // of what draws nothing, such as a note's unmarked anchor,
                // are one (SPEC §7.2, D-1833-1).
                Node::Space(own) | Node::Parbreak(own) => {
                    let shown = out.shown();
                    let doubled = after_left_out && (shown.is_empty() || shown.ends_with(' '))
                        || out.ends_unseen() && out.ends_in_own_space();
                    if !shown.ends_with('\u{2028}') && !doubled && !out.ends_in_gap() {
                        out.push_implied(" ", style, own.or(span));
                    }
                }
                Node::Linebreak(own) => {
                    out.trim_space();
                    out.push_implied("\u{2028}", style, own.or(span));
                }
                Node::Quote { double, span: own } => {
                    let lang = self.settings(style, span).lang;
                    out.quote(Quote {
                        double: *double,
                        style: style.clone(),
                        lang,
                        span: own.or(span),
                    });
                }
                Node::Element(element) => {
                    // An element a later stage dropped has no node, and
                    // shows nothing.
                    let Some(node) = kids.element(element) else {
                        continue;
                    };
                    self.inline_element(element, node, out, anchored);
                }
                Node::Slot(_) | Node::Rule(_) => {}
            }
        }
    }

    /// Collects an inline element: its text comes from its instance.
    fn inline_element<'a>(
        &mut self,
        element: &'a Element,
        node: &'a StyledNode,
        out: &mut Builder,
        anchored: &mut Vec<Anchored<'a>>,
    ) {
        // A node without a location, such as generated text, is in the
        // instance around it.
        let within = if node.location == Location::DETACHED {
            out.within
        } else {
            node.location
        };
        let outer = std::mem::replace(&mut out.within, within);
        // An inline animation holds no drawing, so its states cannot share
        // a drawing's box, which is warned of (SPEC §10.3).
        if is_builtin(&element.name, "animate") {
            self.animation_states(element, node);
        }
        let reserved = self.check_reserve(element, node);
        // A quotation mark waiting before the element is written by its
        // first text, at its start, but is not what it shows.
        let quoted = out.quote.is_some();
        out.open.push(out.text.len());
        self.inline_instance(element, node, out, anchored);
        let start = out.open.pop().unwrap_or(out.text.len());
        let start = match out.text[start..].chars().next() {
            Some(mark) if quoted => start + mark.len_utf8(),
            _ => start,
        };
        // An element with a background, a border or padding draws its box
        // around its text (SPEC §7.2).
        if crate::layout::draws_box(&node.style, self.props) {
            out.boxes.push(TextBox {
                range: start..out.text.len(),
                span: element.span,
                location: within,
                element: element.name.clone(),
                style: node.style.clone(),
            });
        }
        // A dynamic element keeps the box `reserve` gives it, which what it
        // shows may not fill (SPEC §10.5).
        if let Some(reserved) = reserved {
            self.keep_box(element, node, out, start, &reserved);
        }
        out.within = outer;
    }

    fn inline_instance<'a>(
        &mut self,
        element: &'a Element,
        node: &'a StyledNode,
        out: &mut Builder,
        anchored: &mut Vec<Anchored<'a>>,
    ) {
        let style = &node.style;
        if !self.sized_by_width(&element.name) {
            self.check_width(element, style);
        }
        // A dynamic element whose `fallback` a stylesheet sets shows that
        // in place of its own (SPEC §10.5).
        match crate::runtime::static_fallback(
            self.db,
            self.build,
            element,
            style.value(self.props, builtin_id!("fallback")),
        ) {
            crate::runtime::Shown::Own => {}
            crate::runtime::Shown::Nothing => return,
            crate::runtime::Shown::Text(text) => {
                out.push_part(&text, style, element.span, TextSource::WHOLE, false);
                return;
            }
        }
        if element.kind == ElementKind::Inline
            && node.template.as_ref().is_some_and(|t| t.backdrop.is_some())
            && self.reported.insert("backdrop-inline".into())
        {
            // A backdrop draws behind a block's box (SPEC §5.3); an inline
            // element has none.
            diag::report(
                self.db,
                Diagnostic::warning(
                    element.span,
                    "an inline element has no box to draw a backdrop behind, so its template's \
                     backdrop is left out",
                )
                .with_hint("give the backdrop to the template of a block element"),
            );
        }
        if element.kind == ElementKind::Inline
            && let Some(expansion) = &node.template
            && expansion.body.is_some()
        {
            let owner = self.own(element);
            let placed = std::mem::take(&mut self.placed);
            if let Some(header) = &expansion.header {
                self.inline_pieces(element, node, &header.items, out, anchored);
            }
            if let Some(body) = &expansion.body {
                self.inline_pieces(element, node, body, out, anchored);
            }
            self.placed = placed;
            self.owner = owner;
            return;
        }
        let role = self.role(element, style);
        // A block placed in the margin from inside a note, a cell or a
        // float is collected, or refused, as a block there.
        let page_note = is_builtin(&element.name, "footnote")
            || role == LayoutRole::Margin
                && (element.kind == ElementKind::Note
                    || !(self.in_note || self.in_table_cell() || self.in_float()));
        match element.kind {
            ElementKind::Inline => {}
            // A footnote: its marker here, its blocks at the foot of the
            // page.
            // A footnote Resolve left out has no marker, note or number
            // (SPEC §7.8, D-350-1); the space after it goes, so that the
            // spaces around it make one.
            _ if page_note && self.resolution.is_left_out(element.location) => {
                self.left_out_note = out.text.is_empty() || out.text.ends_with(' ');
                return;
            }
            // A sidenote is anchored as a footnote is: layout sets it in
            // the margin column, or at the page's foot where the page has
            // none wide enough (SPEC §7.6).
            _ if page_note => {
                if self.in_note {
                    self.note_in_note(element, role == LayoutRole::Margin);
                }
                let index = self.notes.len();
                self.notes.push(None);
                self.continued.push(None);
                let marker = self
                    .resolution
                    .marker(element.location)
                    .filter(|m| m.part.is_none())
                    .map(|m| m.text.trim_end_matches(crate::resolve::NBSP))
                    .filter(|text| !text.is_empty());
                // A quotation mark before the anchor is not part of it.
                out.flush_quote(Some(
                    marker.and_then(|t| t.chars().next()).unwrap_or(OBJECT),
                ));
                let start = out.text.len();
                match marker {
                    Some(text) => out.marker(text, node.marker_style(), element.span),
                    None => out.anchor(style, element, node.location),
                }
                out.anchors.push(TextAnchor {
                    range: start..out.text.len(),
                    note: index,
                });
                anchored.push((element, node, Some(index)));
                return;
            }
            // A note or float anchored here: its content is blocks.
            _ => {
                out.anchor(style, element, node.location);
                anchored.push((element, node, None));
                return;
            }
        }
        if let Some(text) = raw_text(element) {
            out.raw(text, style, element.span);
            return;
        }
        // A total shows the sum Resolve gave it (SPEC §4.5), and a
        // component's aggregate its value (D-72-1).
        let value = match self.resolution.query(element.location).map(|q| &q.result) {
            Some(crate::resolve::QueryResult::Total(text)) => Some(text.as_str()),
            _ => None,
        };
        // What an entry of a list shows of its instance (D-1328-1).
        if is_builtin(&element.name, crate::model::listed::LIST_VALUE) {
            let result = self.resolution.query(element.location);
            if let Some(crate::resolve::QueryResult::Value(pieces)) = result.map(|q| &q.result) {
                let pieces = pieces.clone();
                self.title_pieces(&pieces, element, node, out);
            }
            return;
        }
        let aggregate = || {
            element.name.namespace.as_ref().is_some_and(|namespace| {
                crate::db::component_host(self.db, self.project)
                    .as_ref()
                    .and_then(|host| {
                        host.components()
                            .find(|c| &c.manifest.namespace() == namespace)
                    })
                    .is_some_and(|c| c.aggregate_decl(element.name.name.as_str()).is_some())
            })
        };
        if value.is_some() || is_builtin(&element.name, "total") || aggregate() {
            let text = value.unwrap_or(UNRESOLVED);
            out.push_part(text, style, element.span, TextSource::WHOLE, false);
            return;
        }
        // A number a script shows, in the format of its text's language
        // (SPEC §4.4, D-575-2).
        if let Some(number) = eval::script_number(element) {
            let lang = self.settings(style, element.span).lang;
            let marker = style.value(self.props, builtin_id!("decimal-marker"));
            let format = crate::locale::number_format(&lang, marker);
            let text = crate::locale::number_text(&number, &format);
            out.push_part(&text, style, element.span, TextSource::WHOLE, false);
            return;
        }
        // A date a script shows, in the long form of its text's language
        // (SPEC §4.4, #716).
        if let Some(date) = eval::script_date(element) {
            let lang = self.settings(style, element.span).lang;
            let text = crate::locale::date_form(date, &lang, "long").expect("the long form exists");
            out.push_part(&text, style, element.span, TextSource::WHOLE, false);
            return;
        }
        // A horizontal space (SPEC §4.2): a space as wide as it says.
        if is_builtin(&element.name, eval::HSPACE) {
            self.gap(element, style, out);
            return;
        }
        // A reference shows the text Resolve gave it.
        if is_builtin(&element.name, "ref") {
            let text = self
                .resolution
                .reference(element.location)
                .map_or(UNRESOLVED, |r| r.text.as_str());
            out.push_part(text, style, element.span, TextSource::WHOLE, false);
            return;
        }
        // A component's inline reference text, such as a citation, shows
        // the text Resolve set (SPEC §3.2, D-1586-1).
        if let Some(text) = self.resolution.reference_text(element) {
            out.push_part(text, style, element.span, TextSource::WHOLE, false);
            return;
        }
        // A link without text shows its address; one with text sets it as
        // any inline element's body. The PDF writer finds a link's glyphs
        // by its instance and those inside it (SPEC §11.1).
        if is_builtin(&element.name, "link")
            && !matches!(element.field(BODY), Some(eval::Value::Content(body)) if !body.is_empty())
            && let Some(text) = crate::model::link_text(self.db, self.build, element)
        {
            out.push(&text, style, element.span);
            return;
        }
        if let Some(eval::Value::Content(body)) = element.field(BODY) {
            let mut body_kids = StyledChildren::new(node);
            let owner = self.own(element);
            self.inline(body, style, element.span, &mut body_kids, out, anchored);
            self.owner = owner;
            return;
        }
        // Inline math: an object for each of its chunks, between which a
        // line may break, which math layout sizes.
        if let Some(formula) = self.formula(element, node, false) {
            let chunks = folio_math::layout::inline_chunks(&self.maths[formula].formula);
            for chunk in 0..chunks {
                out.object_with(
                    style,
                    element,
                    node.location,
                    Some(MathChunk { formula, chunk }),
                    None,
                );
            }
            return;
        }
        // An image: an object layout will size.
        if is_image(&element.name) {
            self.image_object(style, element, node, out);
            return;
        }
        // A pause shows nothing: it marks where its slide's next step
        // starts (SPEC §10.1), which the paragraph records.
        if is_builtin(&element.name, "pause") {
            // A quotation mark written before the pause and still waiting
            // for its form stands before it once it is written.
            if out.quote.is_some() {
                out.quoted_pauses.push(out.pauses.len());
            }
            out.pauses.push((out.text.len(), node.location));
            return;
        }
        self.not_laid_out(element);
        out.anchor(style, element, node.location);
    }

    /// Collects a horizontal space (`#h(18pt)`, SPEC §4.2): one space
    /// character, which a line may break at and drops at its end as it does
    /// a word space, set as wide as the element says. One that is not
    /// `breakable`, or that starts a line its author started, is a no-break
    /// space, which stays.
    fn gap(&mut self, element: &Element, style: &ComputedStyle, out: &mut Builder) {
        let Some(eval::Value::Length(amount)) = element.field("amount") else {
            return;
        };
        let font = match style.value(self.props, builtin_id!("font-size")) {
            Some(Value::Length(size)) => *size,
            _ => Abs::pt(11.0),
        };
        let sizes = crate::style::Sizes {
            font,
            root: style.root_size(),
        };
        let declared = crate::style::Declared::Value(eval::Value::Length(*amount));
        let width = match crate::style::compute_sized(&declared, sizes) {
            Ok(Value::Length(width)) if width >= Abs::zero() => width,
            result => {
                let message = match result {
                    Err(message) => message,
                    _ => "this horizontal space is negative at the font size of its text, so it \
                          has no width"
                        .into(),
                };
                let key = eco_format!("h:{:?}", element.span);
                self.report_once(key, Diagnostic::warning(element.span, message));
                Abs::zero()
            }
        };
        let breakable = !matches!(element.field("breakable"), Some(eval::Value::Bool(false)));
        out.gap(width, breakable, style, element.span);
    }

    /// The entries of an outline or figure list (SPEC §4.5), each a
    /// paragraph in the list's style: its marker, its title and its page.
    /// A formula in a title is laid out by math layout as inline formulas
    /// are, an object for each of its chunks, in the list's style (rules
    /// that select the `math` element where it stands do not reach it),
    /// and belongs to the list, as it is set there; its objects name the
    /// formula's source.
    fn entries(&mut self, element: &Element, node: &StyledNode) {
        let Some(crate::resolve::QueryResult::List(entries)) = self
            .resolution
            .query(element.location)
            .map(|q| q.result.clone())
        else {
            return;
        };
        let style = &node.style;
        for entry in &entries {
            let mut builder = self.builder();
            let part = |builder: &mut Builder, text: &str| {
                builder.push_part(text, style, element.span, TextSource::WHOLE, false);
            };
            part(&mut builder, entry.marker.as_deref().unwrap_or(""));
            self.title_pieces(&entry.title, element, node, &mut builder);
            part(&mut builder, &eco_format!(", {}", entry.page));
            self.finish(builder, style, element);
        }
    }

    /// Adds the text and formulas that a query took from another element,
    /// in the style of the query's.
    fn title_pieces(
        &mut self,
        pieces: &[crate::resolve::TitlePiece],
        element: &Element,
        node: &StyledNode,
        out: &mut Builder,
    ) {
        let style = &node.style;
        for piece in pieces {
            match piece {
                crate::resolve::TitlePiece::Text(text) => {
                    out.push_part(text, style, element.span, TextSource::WHOLE, false);
                }
                crate::resolve::TitlePiece::Formula { math, .. } => {
                    if let Some(formula) = self.formula(math, node, false) {
                        let chunks =
                            folio_math::layout::inline_chunks(&self.maths[formula].formula);
                        for chunk in 0..chunks {
                            out.object_with(
                                style,
                                math,
                                node.location,
                                Some(MathChunk { formula, chunk }),
                                None,
                            );
                        }
                    }
                }
            }
        }
    }

    /// A slide of a handout (SPEC §10.4): a paragraph that holds its
    /// picture, described by the text of its first heading.
    fn handout_slide(&mut self, element: &Element, node: &StyledNode) {
        self.handout_slides += 1;
        // The slide in the deck of the handout, which numbers it and says
        // what its last step, which the picture shows, leaves out.
        let deck =
            crate::pipeline::sequence(self.db, self.build.base(self.db).deck_of_handout(self.db))
                .as_ref()
                .and_then(|sequenced| sequenced.slides.clone());
        let found = deck.as_ref().and_then(|deck| {
            let index = deck
                .slides
                .iter()
                .position(|slide| slide.start == element.location)?;
            Some((index, &deck.slides[index]))
        });
        let number = found.map_or(self.handout_slides, |(index, _)| index + 1);
        let unseen: HashSet<Location> = found
            .map(|(_, slide)| {
                let state = slide.state(slide.steps);
                state.absent.into_iter().chain(state.hidden).collect()
            })
            .unwrap_or_default();
        let languages = crate::style::languages(self.db, self.build);
        let alt = first_heading(element, &unseen, languages)
            .map(|title| title.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|title| !title.is_empty())
            .map_or_else(|| eco_format!("Slide {number}"), EcoString::from);
        let slide = TextSlide {
            width: node
                .style
                .value(self.props, builtin_id!("width"))
                .cloned()
                .unwrap_or(Value::Auto),
            alt,
        };
        // PowerPoint does not show a handout's slides: a deck's slides are
        // its own (SPEC §10.4).
        if self.build.target(self.db) == Target::Pptx {
            self.report_once(
                EcoString::from("handout-pptx"),
                Diagnostic::warning(
                    element.span,
                    "a PowerPoint file does not show the slides of a handout, so it leaves them out",
                )
                .with_hint(
                    "build the handout as a PDF or a Word document, or the deck as a PowerPoint \
                     file",
                ),
            );
        }
        let mut builder = self.builder();
        builder.slide_object(&node.style, element, node.location, slide);
        self.finish(builder, &node.style, element);
    }

    /// Appends the object of an `image` or `icon` element: its image, or
    /// the box that stands for one whose file does not exist (SPEC §7.2,
    /// #1341), which a stylesheet that hides it leaves out.
    fn image_object(
        &mut self,
        style: &ComputedStyle,
        element: &Element,
        node: &StyledNode,
        out: &mut Builder,
    ) {
        self.picture_points(element, node);
        let missing = element.field(eval::MISSING).is_some();
        let Some(part) = node.part(crate::style::PLACEHOLDER_PART).filter(|part| {
            let display = part.style.value(self.props, builtin_id!("display"));
            missing && element.field("path").is_some() && !matches!(display, Some(Value::None))
        }) else {
            let image = self.image(element, node);
            out.object_with(style, element, node.location, None, image);
            return;
        };
        let aspect = part
            .style
            .value(self.props, builtin_id!("aspect-ratio"))
            .and_then(crate::layout::aspect_ratio)
            .unwrap_or(BLANK_ASPECT);
        let image = self.text_image(&blank_image(aspect), element, node);
        let placeholder = self.placeholder(element, part);
        out.object_with(style, element, node.location, None, Some(image));
        if let Some(object) = out.objects.last_mut() {
            object.placeholder = placeholder;
        }
    }

    /// The box that stands for an image whose file does not exist, in the
    /// style of the image's part `part`: its text is the image's `alt`, or
    /// its path where it has none.
    fn placeholder(&mut self, element: &Element, part: &StyledNode) -> Option<TextPlaceholder> {
        let given = |field: &str| match element.field(field) {
            Some(eval::Value::Str(text)) if !text.trim().is_empty() => Some(text.clone()),
            _ => None,
        };
        let text = given("alt").or_else(|| given("path"))?;
        let mut builder = Builder::default();
        builder.push_part(&text, &part.style, element.span, TextSource::WHOLE, false);
        let paragraph = self.detached(&part.style, element, None, |this| {
            this.finish_as(builder, &part.style, element.span, part.location);
        })?;
        Some(TextPlaceholder {
            paragraph,
            style: part.style.clone(),
        })
    }

    /// The image of an `image` element, read, with the `width` and `alt`
    /// it asks for; `None`, with an error at the element, for a file that
    /// is not an image Folio reads. Evaluation checked that the file
    /// exists.
    fn image(&mut self, element: &Element, node: &StyledNode) -> Option<TextImage> {
        let Some(eval::Value::Str(path)) = element.field("path") else {
            return None;
        };
        let path = crate::project::ProjectPath::new(path.as_str())?;
        let file = data_file(self.db, self.project, path)?;
        match load_image(self.db, file) {
            Ok(loaded) => Some(self.text_image(loaded, element, node)),
            Err(message) => {
                if self.laid_out {
                    diag::report(self.db, Diagnostic::error(element.span, message.clone()));
                }
                None
            }
        }
    }

    /// Records the points of the picture `element`, an image, an icon or a
    /// drawing, where it has some or an `align-point` (SPEC §7.1).
    fn picture_points(&mut self, element: &Element, node: &StyledNode) {
        let number = |value: &eval::Value| match value {
            eval::Value::Int(n) => Some(Scalar::new(*n as f64)),
            eval::Value::Float(n) => Some(*n),
            eval::Value::Ratio(r) => Some(Scalar::new(r.get())),
            _ => None,
        };
        let field = |own: &str, drawn: &str| element.field(own).or_else(|| element.field(drawn));
        let generated = self.is_generated(&element.name);
        let named = |own: &'static str| if generated { "" } else { own };
        let center = match field(named("center"), eval::DRAWN_CENTER) {
            Some(eval::Value::Array(xy)) => match xy.as_slice() {
                [x, y] => number(x).zip(number(y)),
                _ => None,
            },
            _ => None,
        };
        let baseline = field(named("baseline"), eval::DRAWN_BASELINE).and_then(number);
        // The `align-point` of a picture that is a margin note is the note's
        // (SPEC §7.6), and that of a drawing with text wrapped around it the
        // float's (§7.7): only an image can be in a line.
        let image = !generated && element.field("path").is_some();
        let own = match node.style.value(self.props, builtin_id!("placement")) {
            Some(Value::Keyword(k)) => k.as_str() != "margin" && (image || k.as_str() != "wrap"),
            _ => true,
        };
        let asked = node.style.value(self.props, builtin_id!("align-point"));
        let asked = asked.filter(|_| own);
        let align = match asked {
            Some(Value::Keyword(k)) => match k.as_str() {
                "top" => PictureAlign::Top,
                "center" => PictureAlign::Center,
                "bottom" => PictureAlign::Bottom,
                _ => PictureAlign::Baseline,
            },
            Some(Value::Call(_, args)) => {
                if self.laid_out
                    && let [Value::Keyword(part)] = args.as_slice()
                {
                    self.report_once(
                        eco_format!("align-point:{:?}", element.span),
                        Diagnostic::warning(
                            element.span,
                            eco_format!(
                                "a picture has no part `{part}`, which its `align-point` names, \
                                 so it stands by its baseline"
                            ),
                        )
                        .with_code(crate::layout::codes::ALIGN_POINT)
                        .with_hint("give the picture a `baseline`, or set another `align-point`"),
                    );
                }
                PictureAlign::Baseline
            }
            _ => PictureAlign::Baseline,
        };
        if center.is_some() || baseline.is_some() || align != PictureAlign::Baseline {
            let points = PicturePoints {
                center,
                baseline,
                align,
            };
            self.points.push((node.location, points));
        }
    }

    /// An image read, as an object of its paragraph: with its element's
    /// `width` and `alt`.
    fn text_image(&self, loaded: &LoadedImage, element: &Element, node: &StyledNode) -> TextImage {
        let width = node
            .style
            .value(self.props, builtin_id!("width"))
            .cloned()
            .unwrap_or(Value::Auto);
        // A `height` above zero sizes an image whose `width` does not,
        // keeping its shape: an icon is `1em` high (SPEC §7.2, #1642). A
        // drawing takes no other `height` either.
        let width = match (&width, node.style.value(self.props, builtin_id!("height"))) {
            (Value::Auto, Some(Value::Length(height)))
                if *height > Abs::zero() && loaded.size.height > Abs::zero() =>
            {
                Value::Length(loaded.size.width * (height.to_pt() / loaded.size.height.to_pt()))
            }
            _ => width,
        };
        TextImage {
            loaded: self.coloured(loaded, &node.style),
            width,
            alt: match element.field("alt") {
                Some(eval::Value::Str(alt)) => Some(alt.clone()),
                _ => None,
            },
            fit: [
                builtin_id!("aspect-ratio"),
                builtin_id!("object-fit"),
                builtin_id!("object-position"),
                builtin_id!("border-radius"),
            ]
            .map(|id| {
                node.style
                    .value(self.props, id)
                    .cloned()
                    .unwrap_or(Value::Auto)
            }),
        }
    }

    /// An image read, in the colour of its text where it is an SVG drawing
    /// that paints in `currentColor` (SPEC §7.2, #1642): the `color` its
    /// style computes, as glyphs take it, so that it follows variants,
    /// steps and parts as text does.
    fn coloured(&self, loaded: &LoadedImage, style: &ComputedStyle) -> LoadedImage {
        if !loaded.current_color {
            return loaded.clone();
        }
        let Some(Value::Color(color)) = style.value(self.props, builtin_id!("color")) else {
            return loaded.clone();
        };
        match crate::image::recolour(&loaded.image, *color) {
            Some(image) => LoadedImage {
                image,
                ..loaded.clone()
            },
            None => loaded.clone(),
        }
    }

    /// Records the formula of a `math` element, and returns its index in
    /// [`Text::maths`]; `None` for an element that is no formula.
    fn formula(&mut self, element: &Element, node: &StyledNode, display: bool) -> Option<usize> {
        if !is_builtin(&element.name, "math") {
            return None;
        }
        let Some(eval::Value::Math(formula)) = element.field("tree") else {
            return None;
        };
        let lang = self.settings(&node.style, element.span).lang;
        let settings = math_settings(
            formula,
            &node.style,
            node.vector_style().map(|v| &v.style),
            &lang,
            self.props,
        );
        self.maths.push(TextMath {
            formula: formula.clone(),
            settings,
            span: element.span,
            location: node.location,
            display,
            lead: None,
        });
        self.check_display_style();
        Some(self.maths.len() - 1)
    }

    /// Warns, once per DOCX or PPTX build, of an inline formula in display
    /// style with limits below and above a sum: Word and PowerPoint set
    /// them beside it in a line (D-1333-3).
    fn check_display_style(&mut self) {
        let Some(math) = self.maths.last() else {
            return;
        };
        if self.laid_out || !math.display_style() || !math.formula.stacks_limits() {
            return;
        }
        let span = math.span;
        if self.reported.insert("math-display".into()) {
            diag::report(
                self.db,
                Diagnostic::warning(
                    span,
                    "Word and PowerPoint set the limits of a sum or product in a line beside its \
                     sign, so this formula and any others like it have them there",
                )
                .with_hint(
                    "write a display formula, `$ .. $`, where they must stand above and below",
                ),
            );
        }
    }

    /// Warns, once per build and element, that layout does not draw an
    /// element yet, so the output leaves it out (SPEC §7.9): the boxes of
    /// content that no stage lays out (#214).
    fn not_laid_out(&mut self, element: &Element) {
        let name = &element.name;
        let message = eco_format!("`{name}` is not laid out yet, so the output leaves it out");
        self.report_once(
            eco_format!("not-laid-out:{name}"),
            Diagnostic::warning(element.span, message)
                .with_hint("this version of Folio checks it but does not draw it"),
        );
    }

    /// Checks a dynamic element's renderings at the extremes of its
    /// published values against the box `reserve` gives it (SPEC §10.5),
    /// each set alone in the element's style, and returns that box:
    /// `reserve: auto` takes the largest rendering, which they all fit.
    /// `None` for an element that is not dynamic, or whose renderings
    /// cannot be set.
    fn check_reserve(
        &mut self,
        element: &Element,
        node: &StyledNode,
    ) -> Option<crate::runtime::Reserved> {
        let style = &node.style;
        // A fast path: only a component's element with a runtime behaviour
        // is dynamic.
        if element.name.namespace.is_none()
            || !crate::runtime::is_dynamic(self.db, self.project, element)
        {
            return None;
        }
        let reserve = style.value(self.props, builtin_id!("reserve"));
        // Numbers in the language of their text, as `qty` sets them; words
        // in the document's, as evaluation lowers them.
        let lang = self.settings(style, element.span).lang;
        let format = crate::locale::number_format(
            &lang,
            style.value(self.props, builtin_id!("decimal-marker")),
        );
        let language = self.project.manifest(self.db).project.lang.v.language();
        let props = self.props;
        let keyword = |property: &str| crate::variants::select::keyword_of(style, props, property);
        let mut texts =
            crate::runtime::renderings(self.db, self.build, element, &language, &format, &keyword)?;
        if texts.is_empty() {
            return None;
        }
        let string = match reserve {
            Some(Value::Str(s)) => {
                texts.push(s.clone());
                true
            }
            _ => false,
        };
        let measured = self.set_alone(element, node, &texts)?;
        let widths = self.widths(&measured);
        let shown = texts.len() - usize::from(string);
        self.check_fonts(element, &texts, &measured[..shown]);
        // The widest rendering, the first of them on a tie.
        let widest = (0..shown).fold(0, |best, i| if widths[i] > widths[best] { i } else { best });
        // `auto`: the box of the largest rendering, which every one fits.
        if matches!(reserve, None | Some(Value::Auto)) {
            return Some(crate::runtime::Reserved {
                width: Some(widths[widest]),
                height: None,
            });
        }
        let reserved =
            crate::runtime::Reserved::of(reserve, string.then(|| widths[texts.len() - 1]))?;
        let size = match style.value(self.props, builtin_id!("font-size")) {
            Some(Value::Length(size)) => *size,
            _ => Abs::pt(11.0),
        };
        let overflow = style.value(self.props, builtin_id!("overflow"));
        if let Some(diagnostic) = crate::runtime::overflow(
            element,
            &reserved,
            &texts[widest],
            widths[widest],
            size,
            overflow,
        ) && self
            .reported
            .insert(eco_format!("reserve:{:?}", element.span))
        {
            diag::report(self.db, diagnostic);
        }
        Some(reserved)
    }

    /// Appends the space a dynamic element keeps after what it shows, the
    /// text from `start` of `out`, so that its box is `reserved` (SPEC
    /// §10.5): the width the shown text does not fill, measured in the
    /// styles it is set in, and the box's height above the baseline. A
    /// width that is a share of the body's, which the text stage does not
    /// know, keeps no width. Nothing where the shown text fills the box.
    fn keep_box(
        &mut self,
        element: &Element,
        node: &StyledNode,
        out: &mut Builder,
        start: usize,
        reserved: &crate::runtime::Reserved,
    ) {
        // An element that shows nothing keeps no box.
        if out.text.len() <= start {
            return;
        }
        // What it shows, measured where it is only text: the width of an
        // object in it (a formula, an image) is not known here, so then no
        // width is kept.
        let shown = self.measure_shown(element, node, out, start);
        let width = match (reserved.width, shown) {
            (Some(w), Some(shown)) => (w - shown).max(Abs::zero()),
            _ => Abs::zero(),
        };
        let size = match node.style.value(self.props, builtin_id!("font-size")) {
            Some(Value::Length(size)) => *size,
            _ => Abs::pt(11.0),
        };
        let height = reserved.height.filter(|h| *h > size).unwrap_or(Abs::zero());
        if width <= Abs::zero() && height <= Abs::zero() {
            return;
        }
        // A quotation mark the shown text ends with takes its form as at the
        // end of text, not from the space after it.
        out.flush_quote(None);
        let at = out.text.len();
        out.text.push(OBJECT);
        out.objects.push(TextObject {
            at,
            element: element.name.clone(),
            span: element.span,
            location: node.location,
            math: None,
            image: None,
            drawing: None,
            spacer: Some(Spacer { width, height }),
            slide: None,
            placeholder: None,
        });
        out.extend(
            at..out.text.len(),
            &node.style,
            PieceKind::Object,
            element.span,
        );
    }

    /// The width of the text of `out` from `start`, set in the styles of
    /// its pieces: what a dynamic element shows, on one line. `None` where
    /// it holds an object, whose width the text stage does not know.
    fn measure_shown(
        &mut self,
        element: &Element,
        node: &StyledNode,
        out: &Builder,
        start: usize,
    ) -> Option<Abs> {
        if out
            .pieces
            .iter()
            .any(|p| p.range.end > start && !p.kind.is_text())
        {
            return None;
        }
        let before = self.pending.len();
        let markers = std::mem::take(&mut self.markers);
        self.open(&node.style, element, None);
        let mut builder = Builder::default();
        for piece in &out.pieces {
            let from = piece.range.start.max(start);
            if from >= piece.range.end {
                continue;
            }
            if let PieceKind::Gap(width) = piece.kind {
                builder.gap(width, false, &piece.style, piece.span);
                continue;
            }
            builder.push_part(
                &out.text[from..piece.range.end],
                &piece.style,
                piece.span,
                TextSource::WHOLE,
                false,
            );
        }
        self.finish_as(builder, &node.style, element.span, node.location);
        self.blocks.pop();
        self.markers = markers;
        let measured: Vec<CollectedParagraph> = self.pending.drain(before..).collect();
        Some(
            self.widths(&measured)
                .into_iter()
                .next()
                .unwrap_or(Abs::zero()),
        )
    }

    /// Warns where a package's element shows a later text that a live
    /// presentation cannot put in the place of the first (SPEC §10.5): the
    /// characters that change are set in the font the first text has there,
    /// so a character that font lacks would leave the text as it was.
    fn check_fonts(
        &mut self,
        element: &Element,
        texts: &[EcoString],
        measured: &[CollectedParagraph],
    ) {
        if eval::dynamic::tried_texts(self.db, self.project, element).is_none() {
            return;
        }
        let Some((first, later)) = measured.split_first() else {
            return;
        };
        let first = char_fonts(&first.paragraph);
        let Some(at) = later
            .iter()
            .position(|p| !one_font_changes(&first, &char_fonts(&p.paragraph)))
        else {
            return;
        };
        if self
            .reported
            .insert(eco_format!("live-font:{:?}", element.span))
        {
            diag::report(
                self.db,
                Diagnostic::warning(
                    element.span,
                    eco_format!(
                        "`{}` shows `{}` later, which needs another font than `{}`, so a live \
                         presentation cannot show it",
                        element.name,
                        texts[at + 1],
                        texts[0],
                    ),
                )
                .with_code(crate::runtime::CODE)
                .with_hint("give the element a `font` that has the characters of all its texts"),
            );
        }
    }

    /// `texts`, each collected as a paragraph in the style of `node` that
    /// joins no block; `None` where one gives no paragraph.
    fn set_alone(
        &mut self,
        element: &Element,
        node: &StyledNode,
        texts: &[EcoString],
    ) -> Option<Vec<CollectedParagraph>> {
        let style = &node.style;
        let before = self.pending.len();
        let markers = std::mem::take(&mut self.markers);
        for text in texts {
            self.open(style, element, None);
            let mut builder = Builder::default();
            builder.push_part(text, style, element.span, TextSource::WHOLE, false);
            self.finish_as(builder, style, element.span, node.location);
            self.blocks.pop();
        }
        self.markers = markers;
        let measured: Vec<CollectedParagraph> = self.pending.drain(before..).collect();
        (measured.len() == texts.len()).then_some(measured)
    }

    /// The width of each paragraph of `measured`, shaped: the sum of its
    /// glyphs' advances at their sizes.
    fn widths(&self, measured: &[CollectedParagraph]) -> Vec<Abs> {
        let inputs: Vec<Paragraph> = measured.iter().map(|p| p.paragraph.clone()).collect();
        let shaped = self.db.text_cache().shape_all_checked(&inputs, &mut || {});
        measured
            .iter()
            .zip(shaped)
            .map(|(paragraph, shaped)| {
                let mut width = 0.0;
                for item in &shaped.items {
                    let folio_text::ItemKind::Glyphs {
                        glyphs,
                        units_per_em,
                    } = &item.kind
                    else {
                        continue;
                    };
                    let size = paragraph
                        .segments
                        .get(item.segment)
                        .and_then(
                            |s| match s.style.value(self.props, builtin_id!("font-size")) {
                                Some(Value::Length(size)) => Some(size.to_pt()),
                                _ => None,
                            },
                        )
                        .unwrap_or(11.0);
                    if let Some(gap) = paragraph.segments.get(item.segment).and_then(|s| s.gap) {
                        width += gap.to_pt();
                        continue;
                    }
                    let units: i64 = glyphs.iter().map(|g| i64::from(g.x_advance)).sum();
                    width += units as f64 * size / f64::from(*units_per_em);
                }
                Abs::pt(width)
            })
            .collect()
    }

    /// Warns, once per build and element, that an inline element other
    /// than an image or a drawing, or the slide of a deck, has a `width`,
    /// which sizes neither (SPEC §7.2, §7.9). The style stage warns at a declaration in a rule whose subject names the
    /// element; this warns of the widths of elements it did not name, such
    /// as an element's own hint or a class rule's, which the style stage
    /// cannot judge. An element it named is not reported here again, even
    /// where its width comes from another rule.
    fn check_width(&mut self, element: &Element, style: &ComputedStyle) {
        let width = style.value(self.props, builtin_id!("width"));
        if width.is_none_or(|w| *w == Value::Auto) {
            return;
        }
        // Every target: no writer reads it either.
        let name = &element.name;
        if self.reported.insert(eco_format!("width:{name}"))
            && !self.width_reported.contains(&element.name)
        {
            diag::report(
                self.db,
                Diagnostic::warning(
                    element.span,
                    eco_format!("`width` does not size `{name}`, so it has no effect"),
                )
                .with_hint(
                    "`width` sizes blocks, images, drawings and the slides of a handout; inline \
                     content is as wide as its text and a deck's slide as its master",
                ),
            );
        }
    }

    /// A new paragraph, which starts with the markers waiting for one.
    /// Where the innermost marker's element hangs its marker
    /// (`marker-position: hanging`), they all hang in its gutter.
    fn builder(&mut self) -> Builder {
        let mut builder = Builder::default();
        let gutter = self
            .markers
            .last()
            .and_then(|m| crate::layout::hanging(&m.style, self.props));
        for marker in self.markers.drain(..) {
            builder.push_part(
                &marker.text,
                &marker.look,
                marker.span,
                TextSource::WHOLE,
                false,
            );
        }
        builder.starts = builder.text.len();
        if let Some(gutter) = gutter
            && !builder.text.is_empty()
        {
            builder.hang = Some(crate::layout::Hang {
                end: builder.text.len(),
                gutter,
            });
        }
        builder
    }

    /// Turns a collected paragraph into segments, with fonts by fallback.
    /// `style` is that of the element whose content it is, `owner`.
    fn finish(&mut self, builder: Builder, style: &ComputedStyle, owner: &Element) {
        self.finish_as(builder, style, owner.span, owner.location);
    }

    /// As [`Self::finish`], for the content of the element instance at
    /// `location`, written at `span`.
    fn finish_as(
        &mut self,
        mut builder: Builder,
        style: &ComputedStyle,
        span: Span,
        location: Location,
    ) {
        // An edit stops the walk between paragraphs (SPEC §2.3, #261).
        self.db.unwind_if_revision_cancelled();
        // A paragraph that ends at a footnote left out after a space ends
        // without the space.
        if std::mem::take(&mut self.left_out_note) {
            builder.trim_space();
        }
        builder.flush_quote(None);
        if builder.text.is_empty() {
            return;
        }
        let (segments, styles) = self.segments_of(&builder);
        let boxes = builder.boxes();
        let index = self.pending.len();
        if let Some(block) = self.blocks.last_mut() {
            block.children.push(TextFlow::Paragraph(index));
        }
        self.pending.push(CollectedParagraph {
            paragraph: Paragraph {
                text: builder.text.as_str().into(),
                segments,
            },
            style: style.clone(),
            span,
            location,
            segments: styles,
            sources: builder.sources.into_iter().collect(),
            objects: builder.objects.into_iter().collect(),
            notes: builder.anchors.into_iter().collect(),
            trailer: None,
            hung_from: None,
            pauses: builder.pauses.into_iter().collect(),
            boxes,
            run_ins: EcoVec::new(),
            hang: builder.hang,
        });
    }

    /// The segments of a collected paragraph's text, with fonts by
    /// fallback, and the style and face of each.
    fn segments_of(&mut self, builder: &Builder) -> (EcoVec<Segment>, EcoVec<SegmentStyle>) {
        let text = builder.text.as_str();
        let mut segments = EcoVec::new();
        let mut styles = EcoVec::new();
        for piece in &builder.pieces {
            let settings = self.settings(&piece.style, piece.span);
            let lang = Some(settings.lang.clone());
            let gap = match piece.kind {
                PieceKind::Gap(width) => Some(width),
                _ => None,
            };
            let anchor = matches!(piece.kind, PieceKind::Anchor | PieceKind::Marker);
            if !piece.kind.is_text() {
                segments.push(Segment {
                    range: piece.range.clone(),
                    kind: SegmentKind::Object,
                    lang,
                    hyphenate: settings.hyphenate,
                    anchor,
                });
                styles.push(SegmentStyle {
                    style: piece.style.clone(),
                    face: None,
                    gap: None,
                });
                continue;
            }
            let chain = self.chain(&piece.style);
            let runs =
                self.fonts
                    .resolve_cached(self.db.font_runs(), &chain, &text[piece.range.clone()]);
            for run in runs {
                let range = piece.range.start + run.range.start..piece.range.start + run.range.end;
                let font = run.face.and_then(|face| self.text_font(face));
                segments.push(Segment {
                    range,
                    kind: SegmentKind::Text {
                        font,
                        features: settings.features.clone(),
                        case: settings.case,
                    },
                    lang: lang.clone(),
                    hyphenate: settings.hyphenate,
                    anchor,
                });
                styles.push(SegmentStyle {
                    style: piece.style.clone(),
                    face: run.face,
                    gap,
                });
            }
        }
        (segments, styles)
    }

    /// The shaping handle of a face.
    fn text_font(&self, face: usize) -> Option<TextFont> {
        let font = self.fonts.faces()[face].font()?;
        self.cache.font(font.data(), font.index())
    }

    /// The faces of a style's `font` chain.
    fn chain(&mut self, style: &ComputedStyle) -> EcoVec<usize> {
        let request = Request::of(style, self.props);
        let fonts = self.fonts;
        self.chains
            .entry(request)
            .or_insert_with_key(|request| {
                request
                    .families
                    .iter()
                    .filter_map(|family| fonts.select(family, request.variant))
                    .collect()
            })
            .clone()
    }

    /// What shaping and breaking read of a style, reporting values they
    /// cannot use at `span`.
    fn settings(&mut self, style: &ComputedStyle, span: Span) -> Settings {
        if let Some(settings) = self.settings.get(style) {
            return settings.clone();
        }
        let value = |name: &str| style.value(self.props, crate::style::builtin(self.props, name));
        let lang = match value("lang") {
            Some(Value::Str(tag)) => match Lang::new(tag) {
                Some(lang) => lang,
                None => {
                    self.report_once(
                        eco_format!("lang:{tag}"),
                        Diagnostic::warning(span, eco_format!("`{tag}` is not a language tag"))
                            .with_hint("write a BCP 47 tag, such as `en`, `pl` or `en-GB`"),
                    );
                    self.default_lang.clone()
                }
            },
            _ => self.default_lang.clone(),
        };
        let justify = matches!(value("justify"), Some(Value::Bool(true)));
        let hyphenate = match value("hyphenate") {
            Some(Value::Bool(b)) => {
                if *b && lang.hyphenation().is_none() {
                    self.report_once(
                        eco_format!("hyphenate:{}", lang.primary()),
                        Diagnostic::warning(
                            span,
                            eco_format!(
                                "there are no hyphenation patterns for the language `{lang}`"
                            ),
                        )
                        .with_hint("the text is not hyphenated; set `hyphenate: false` to say so"),
                    );
                }
                *b
            }
            _ => justify,
        };
        let mut features = EcoVec::new();
        if let Some(Value::Array(items)) = value("features") {
            for item in items {
                let Value::Str(text) = item else { continue };
                match Feature::parse(text) {
                    Some(feature) => features.push(feature),
                    None => self.report_once(
                        eco_format!("feature:{text}"),
                        Diagnostic::warning(
                            span,
                            eco_format!("`{text}` is not an OpenType feature setting"),
                        )
                        .with_hint(
                            "write a tag of up to four characters, such as `smcp`, `-liga` or `ss01=2`",
                        ),
                    ),
                }
            }
        }
        let case = case_of(value("text-transform"));
        let settings = Settings {
            lang,
            hyphenate,
            features,
            case,
        };
        self.settings.insert(style.clone(), settings.clone());
        settings
    }

    /// Warns at a float that sets a component's property that does nothing
    /// on a float, which the core places rather than a component's layout
    /// container (SPEC §3.3, §7.5), with the hint the component declares
    /// (`PropertyDecl::float_hint`), such as `column-span: all` on a figure
    /// (D-1127-1 = C); once per build and property.
    fn float_hints(&mut self, element: &Element, style: &ComputedStyle) {
        let Some(host) = crate::db::component_host(self.db, self.project).as_ref() else {
            return;
        };
        let props = self.props;
        let mut found = Vec::new();
        for component in host.components() {
            let namespace = component.manifest.namespace();
            for decl in &component.declarations.properties {
                let Some(hint) = &decl.float_hint else {
                    continue;
                };
                let name = QualifiedName::qualified(namespace.clone(), decl.name.clone());
                let Some(id) = props.find(&name) else {
                    continue;
                };
                let value = style.value(props, id);
                if value.is_some_and(|v| *v != decl.initial) {
                    found.push((name, hint.clone()));
                }
            }
        }
        // On every target, as the writers of each leave the property out.
        for (name, hint) in found {
            if !self.reported.insert(eco_format!("float-hint:{name}")) {
                continue;
            }
            diag::report(
                self.db,
                Diagnostic::warning(
                    element.span,
                    eco_format!(
                        "`{}` does nothing on a float, which is placed out of the flow",
                        name.name
                    ),
                )
                .with_hint(hint),
            );
        }
    }

    fn report_once(&mut self, key: EcoString, diagnostic: Diagnostic) {
        if self.laid_out && self.reported.insert(key) {
            diag::report(self.db, diagnostic);
        }
    }
}

impl Builder {
    /// Appends text in a style; `span` is the node it is the text of.
    fn push(&mut self, text: &str, style: &ComputedStyle, span: Span) {
        self.push_part(text, style, span, 0..text.len(), false);
    }

    /// Appends a space or line break that markup implies, the text of node
    /// `span`. Problems with its style are reported at the text around it,
    /// not at the whitespace.
    fn push_implied(&mut self, text: &str, style: &ComputedStyle, span: Span) {
        self.push_part(text, style, span, 0..text.len(), true);
    }

    /// Appends text in a style that is the bytes `within` of the text of
    /// node `span` (see [`TextSource::within`]); `implied` as for
    /// [`Self::push_implied`].
    fn push_part(
        &mut self,
        text: &str,
        style: &ComputedStyle,
        span: Span,
        within: Range<usize>,
        implied: bool,
    ) {
        if text.is_empty() {
            return;
        }
        self.flush_quote(text.chars().next());
        let start = self.text.len();
        self.text.push_str(text);
        let end = self.text.len();
        if !span.is_detached() {
            self.sources.push(TextSource {
                range: start..end,
                span,
                within,
                location: self.within,
            });
        }
        let report = if implied { Span::detached() } else { span };
        self.extend(start..end, style, PieceKind::Text, report);
    }

    /// Appends the marker of a note, `text`, which stands for the whole
    /// element at `span`. A line does not break before it, but at a space.
    fn marker(&mut self, text: &str, style: &ComputedStyle, span: Span) {
        let start = self.text.len();
        self.text.push_str(text);
        let end = self.text.len();
        if !span.is_detached() {
            self.sources.push(TextSource {
                range: start..end,
                span,
                within: TextSource::WHOLE,
                location: self.within,
            });
        }
        self.extend(start..end, style, PieceKind::Marker, span);
    }

    /// The text without the anchors that draw nothing at its end.
    fn shown(&self) -> &str {
        let anchors = self.pieces.iter().rev();
        let end = anchors
            .take_while(|p| p.kind == PieceKind::Anchor)
            .last()
            .map_or(self.text.len(), |p| p.range.start);
        &self.text[..end]
    }

    /// Whether a space would follow another of the element that text
    /// appended now is in, past the anchors that draw nothing, or start the
    /// paragraph. A space inside an element that has closed is that
    /// element's, which a slide's step may leave out.
    fn ends_in_own_space(&self) -> bool {
        let end = self.shown().len();
        end <= self.starts
            || self.shown().ends_with(' ')
                && matches!(
                    self.sources.last(),
                    Some(s) if s.range.end == end && s.location == self.within
                )
    }

    /// Whether what was collected last draws nothing: an unmarked anchor,
    /// or a `#pause`.
    fn ends_unseen(&self) -> bool {
        self.quote.is_none()
            && (matches!(self.pieces.last(), Some(p) if p.kind == PieceKind::Anchor)
                || matches!(self.pauses.last(), Some((at, _)) if *at == self.text.len()))
    }

    /// Appends the text of a `raw` element, `text`, with its line breaks as
    /// forced ones. Each line is the same part of the element's text, and
    /// each break stands for the newline it replaces.
    fn raw(&mut self, text: &str, style: &ComputedStyle, span: Span) {
        let mut at = 0;
        for (i, line) in text.split('\n').enumerate() {
            if i > 0 {
                self.push_part("\u{2028}", style, span, at - 1..at, false);
            }
            self.push_part(line, style, span, at..at + line.len(), false);
            at += line.len() + 1;
        }
    }

    /// The boxes of the paragraph: each without the spaces, and the
    /// anchors that draw nothing, at its ends,
    /// within the text as it ends, and none that holds nothing; outer
    /// boxes before those inside them, in the order of the text.
    fn boxes(&mut self) -> EcoVec<TextBox> {
        let text = self.text.as_str();
        // The bytes of `range` that show something, from its first to its
        // last.
        let pieces = &self.pieces;
        let seen = |range: Range<usize>| {
            let mut seen = range.start..range.start;
            let first = pieces.partition_point(|p| p.range.end <= range.start);
            for piece in pieces[first..]
                .iter()
                .take_while(|p| p.range.start < range.end)
                .filter(|p| p.kind != PieceKind::Anchor)
            {
                let from = piece.range.start.max(range.start);
                let part = text.get(from..piece.range.end.min(range.end))?;
                let start = from + part.len() - part.trim_start().len();
                let end = from + part.trim_end().len();
                if start < end {
                    seen = if seen.is_empty() { start } else { seen.start }..end;
                }
            }
            (!seen.is_empty()).then_some(seen)
        };
        // An element's box is pushed as it closes, after those inside it:
        // reversed, an outer box comes first of boxes that hold the same
        // text, which the stable sort keeps.
        let mut boxes: Vec<TextBox> = std::mem::take(&mut self.boxes)
            .into_iter()
            .rev()
            .filter_map(|mut b| {
                let end = b.range.end.min(text.len());
                let start = b.range.start.min(end);
                b.range = seen(start..end)?;
                Some(b)
            })
            .collect();
        boxes.sort_by(|a, b| {
            a.range
                .start
                .cmp(&b.range.start)
                .then(b.range.end.cmp(&a.range.end))
        });
        boxes.into_iter().collect()
    }

    /// Appends a horizontal space of a width (SPEC §4.2), of the element at
    /// `span`, in place of a space that markup gave before it.
    fn gap(&mut self, width: Abs, breakable: bool, style: &ComputedStyle, span: Span) {
        // A space that starts a line was put there on purpose, so no line
        // breaks after it, and the markers or run-in elements before it
        // keep the space they end with.
        let mut starts = self.quote.is_none() && self.shown().len() <= self.starts;
        if !starts {
            while self.shown().len() > self.starts && self.trim_space() {}
            starts = self.quote.is_none() && self.shown().ends_with('\u{2028}');
        }
        let space = if breakable && !starts { ' ' } else { '\u{a0}' };
        self.flush_quote(Some(space));
        let start = self.text.len();
        self.text.push(space);
        let end = self.text.len();
        if !span.is_detached() {
            self.sources.push(TextSource {
                range: start..end,
                span,
                within: TextSource::WHOLE,
                location: self.within,
            });
        }
        self.extend(start..end, style, PieceKind::Gap(width), span);
        // Another after it starts the line with it.
        if starts {
            self.starts = end;
        }
    }

    /// Whether the text ends in a horizontal space.
    fn ends_in_gap(&self) -> bool {
        self.quote.is_none()
            && matches!(
                self.pieces.iter().rev().find(|p| p.kind != PieceKind::Anchor),
                Some(p) if matches!(p.kind, PieceKind::Gap(_))
            )
    }

    /// Removes a space that ends the text, but for the anchors that draw
    /// nothing after it, which markup's spaces give. A horizontal space
    /// stays. Whether there was one.
    fn trim_space(&mut self) -> bool {
        let shown = self.shown();
        if self.quote.is_some() || !shown.ends_with(' ') || self.ends_in_gap() {
            return false;
        }
        let end = shown.len() - 1;
        self.text.remove(end);
        // What stands after the space, or holds it, moves with the text.
        let moved = |at: usize| if at > end { at - 1 } else { at };
        let moved_range = |range: &mut Range<usize>| {
            *range = moved(range.start)..moved(range.end);
        };
        for held in &mut self.boxes {
            moved_range(&mut held.range);
        }
        for at in (self.pauses.iter_mut().map(|(at, _)| at))
            .chain(&mut self.open)
            .chain(self.objects.iter_mut().rev().map(|o| &mut o.at))
        {
            *at = moved(*at);
        }
        for anchor in self.anchors.iter_mut().rev() {
            moved_range(&mut anchor.range);
        }
        let first = self.pieces.partition_point(|p| p.range.end <= end);
        for piece in &mut self.pieces[first..] {
            moved_range(&mut piece.range);
        }
        if self.pieces.get(first).is_some_and(|p| p.range.is_empty()) {
            self.pieces.remove(first);
        }
        if let Some(last) = self.sources.last_mut()
            && last.range.end > end
        {
            if last.range.len() == last.within.len() {
                last.within.end -= 1;
            }
            last.range.end = end;
            if last.range.is_empty() {
                self.sources.pop();
            }
        }
        true
    }

    /// Appends the anchor of `element`, an object that draws nothing, in a
    /// style, standing for its instance `location`.
    fn anchor(&mut self, style: &ComputedStyle, element: &Element, location: Location) {
        self.object_with(style, element, location, None, None);
        if let Some(last) = self.pieces.last_mut() {
            last.kind = PieceKind::Anchor;
        }
    }

    /// An object character for an element, for a chunk of its formula, or
    /// for its image.
    fn object_with(
        &mut self,
        style: &ComputedStyle,
        element: &Element,
        location: Location,
        math: Option<MathChunk>,
        image: Option<TextImage>,
    ) {
        self.flush_quote(Some(OBJECT));
        let start = self.text.len();
        self.text.push(OBJECT);
        self.objects.push(TextObject {
            at: start,
            element: element.name.clone(),
            span: element.span,
            location,
            math,
            image,
            drawing: None,
            spacer: None,
            slide: None,
            placeholder: None,
        });
        let kind = math.map_or(PieceKind::Object, |m| PieceKind::Formula(m.formula));
        self.extend(start..self.text.len(), style, kind, element.span);
    }

    /// Appends the picture of a slide of a handout (SPEC §10.4).
    fn slide_object(
        &mut self,
        style: &ComputedStyle,
        element: &Element,
        location: Location,
        slide: TextSlide,
    ) {
        self.object_with(style, element, location, None, None);
        if let Some(object) = self.objects.last_mut() {
            object.slide = Some(slide);
        }
    }

    /// Appends a range of text or an object character to the pieces: the
    /// last piece grows when it is text and this is text of the same
    /// style, or both are chunks of one formula.
    fn extend(&mut self, range: Range<usize>, style: &ComputedStyle, kind: PieceKind, span: Span) {
        if let Some(last) = self.pieces.last_mut()
            && matches!(kind, PieceKind::Text | PieceKind::Formula(_))
            && last.kind == kind
            && last.range.end == range.start
            && (last.style.ptr_eq(style) || last.style == *style)
        {
            last.range.end = range.end;
            if last.span.is_detached() {
                last.span = span;
            }
            return;
        }
        self.pieces.push(Piece {
            range,
            style: style.clone(),
            kind,
            span,
        });
    }

    /// Starts a field that a render template places: straight after what the
    /// template drew, a quotation mark is at the start of the field's text.
    /// One that waits for its form stands between the two.
    fn start_field(&mut self) {
        if self.quote.is_none() && self.drawn == self.text.len() {
            self.fresh = self.drawn;
        }
    }

    /// Adds a quotation mark, whose form waits for the character after it.
    fn quote(&mut self, quote: Quote) {
        let mark = if quote.double { '"' } else { '\'' };
        self.flush_quote(Some(mark));
        self.quote = Some(quote);
    }

    /// Writes the pending quotation mark in its language's form, given the
    /// character after it.
    fn flush_quote(&mut self, after: Option<char>) {
        let Some(quote) = self.quote.take() else {
            return;
        };
        let before = match self.shown().len() <= self.fresh {
            true => None,
            false => self.shown().chars().next_back(),
        };
        let mark = quote.lang.quotes().mark(quote.double, before, after);
        let mut buf = [0; 4];
        self.push(mark.encode_utf8(&mut buf), &quote.style, quote.span);
        for index in std::mem::take(&mut self.quoted_pauses) {
            if let Some((at, _)) = self.pauses.get_mut(index) {
                *at += mark.len_utf8();
            }
        }
    }
}

/// The node of an element's part `name`, if it has one.
fn part_node<'a>(node: &'a StyledNode, name: &Name) -> Option<&'a StyledNode> {
    node.children
        .iter()
        .find(|child| matches!(&child.name, crate::style::NodeName::Part(n) if n == name))
}

/// The text of a `raw` element without the line breaks it ends with.
fn raw_text(element: &Element) -> Option<&str> {
    if !is_builtin(&element.name, "raw") {
        return None;
    }
    let Some(eval::Value::Str(text)) = element.field("text") else {
        return None;
    };
    Some(text.trim_end_matches('\n'))
}

/// The width over the height of a box that stands for an image whose file
/// does not exist, where no style gives one: a photograph's.
const BLANK_ASPECT: f64 = 1.5;

/// The natural width of such a box, as nothing tells the image's: about
/// what a figure takes of a page, narrowed to its lines as an image is.
const BLANK_WIDTH: Abs = Abs::cm(12.0);

/// A blank image of a shape, which sizes the box that stands for an image
/// whose file does not exist (SPEC §7.2, #1341). It is never drawn.
fn blank_image(aspect: f64) -> LoadedImage {
    let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\"/>";
    LoadedImage {
        image: folio_component::Image::new(
            Arc::from(svg.as_bytes()),
            folio_component::ImageFormat::Svg,
        ),
        size: folio_component::Size::new(BLANK_WIDTH, BLANK_WIDTH / aspect),
        text: false,
        current_color: false,
    }
}

/// Whether an element shows an image file: an `image`, or an `icon`
/// (SPEC §7.2, #1642).
fn is_image(name: &QualifiedName) -> bool {
    is_builtin(name, "image") || is_builtin(name, "icon")
}

/// Whether an element is the built-in element of a name.
impl TextBlock {
    /// Whether this is an item of a list of terms that shows no
    /// description, as it has none or its variant leaves it out: its term
    /// is kept with nothing by its own `keep-with-next`, as what follows it
    /// is another item (SPEC §7.2, D-1219-1).
    pub fn is_lone_term(&self) -> bool {
        is_builtin(&self.element, "terms-item")
            && self.part.is_none()
            && matches!(self.children.last(), Some(TextFlow::Block(b))
                if b.location == self.location && b.is_term())
    }

    /// Whether the last thing this element shows is the header of its render
    /// template, which layout then keeps with nothing (SPEC §5.3,
    /// D-2027-3): how many blocks deep it is.
    pub fn lone_header(&self) -> Option<usize> {
        if self.part.is_some() {
            return None;
        }
        let mut depth = 0;
        let mut block = self;
        while let Some(TextFlow::Block(last)) = block.children.last() {
            depth += 1;
            let part = last
                .part
                .as_ref()
                .filter(|_| last.location == self.location)?;
            if part.as_str() == crate::style::HEADER_PART {
                return Some(depth);
            }
            block = last;
        }
        None
    }

    /// Whether this is the term of an item of a list of terms.
    pub fn is_term(&self) -> bool {
        is_builtin(&self.element, "terms-item")
            && self.part.as_ref().is_some_and(|p| p.as_str() == "term")
    }
}

fn is_builtin(name: &QualifiedName, builtin: &str) -> bool {
    name.namespace.is_none() && name.name.as_str() == builtin
}

/// Whether content is inline: it has text, or an inline element or a note.
/// Content of blocks has neither: the document model groups inline content
/// between blocks into paragraphs.
pub(crate) fn is_inline(content: &Content) -> bool {
    content.nodes().iter().any(|node| match node {
        Node::Text { .. } | Node::Space(_) | Node::Linebreak(_) | Node::Quote { .. } => true,
        Node::Element(element) => matches!(element.kind, ElementKind::Inline | ElementKind::Note),
        _ => false,
    })
}

/// Whether `element` is a paragraph that holds pauses and nothing else
/// (`#pause` on a line of its own, SPEC §10.1), which shows nothing.
fn only_pauses(element: &Element) -> bool {
    let Some(eval::Value::Content(content)) = element.field(BODY) else {
        return false;
    };
    let mut pauses = false;
    is_builtin(&element.name, "paragraph")
        && content.nodes().iter().all(|node| match node {
            Node::Space(_) => true,
            Node::Element(e) if is_builtin(&e.name, "pause") => {
                pauses = true;
                true
            }
            _ => false,
        })
        && pauses
}

/// Whether what a template's piece places stands in a line of text, as the
/// template of a run-in `element` places it (SPEC §7.2).
fn in_line(piece: &TemplatePiece, element: &Element) -> bool {
    let inline = |name: &Name| match element.field(name.as_str()) {
        Some(eval::Value::Content(content)) => is_inline(content),
        _ => true,
    };
    match piece {
        TemplatePiece::Text { .. }
        | TemplatePiece::Counter { .. }
        | TemplatePiece::Image { .. }
        | TemplatePiece::Drawing(_) => true,
        TemplatePiece::Field { name, .. } => inline(name),
        TemplatePiece::Slot {
            name, only, except, ..
        } => only.is_none() && except.is_empty() && inline(name),
        TemplatePiece::Block(_) => false,
    }
}

/// Where layout puts an element (SPEC §7.5): what its `placement` asks
/// for, or, where that is `auto`, what its declared kind says (§4.3).
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub(crate) enum LayoutRole {
    /// In the flow, or in a line, where it is written.
    Flow,
    /// Placed by the page builder, as a figure is.
    Float,
    /// In the margin column beside its anchor (SPEC §7.6).
    Margin,
}

/// The layout role of `element` styled `style`. Inline elements, slides,
/// footnotes and the parts lists and tables are made of stay what their
/// kind says.
pub(crate) fn layout_role(
    element: &Element,
    style: &ComputedStyle,
    props: &Properties,
) -> LayoutRole {
    let fixed = matches!(element.kind, ElementKind::Inline | ElementKind::Slide)
        || element.name.namespace.is_none()
            && matches!(
                element.name.name.as_str(),
                "footnote" | "doc" | "cell" | "list-item" | "enum-item" | "terms-item"
            );
    if fixed {
        return declared_role(element);
    }
    match style.value(props, builtin_id!("placement")) {
        Some(Value::Keyword(k)) => match k.as_str() {
            "here" => LayoutRole::Flow,
            "margin" => LayoutRole::Margin,
            _ => LayoutRole::Float,
        },
        _ => declared_role(element),
    }
}

/// The layout role the kind of `element` gives it: that of `placement:
/// auto`. A note other than the footnote is a margin note, so a sidenote,
/// a margin figure, or one a component or the project declares (#1334).
pub(crate) fn declared_role(element: &Element) -> LayoutRole {
    match element.kind {
        ElementKind::Float => LayoutRole::Float,
        ElementKind::Note if !is_builtin(&element.name, "footnote") => LayoutRole::Margin,
        _ => LayoutRole::Flow,
    }
}

/// Whether `element` is a margin note by its kind (SPEC §7.6): an element
/// of kind `note` other than the footnote, so a sidenote, a margin figure,
/// or one a component or the project declares (#1334), wherever its
/// `placement` puts it.
pub fn is_margin_note(element: &Element) -> bool {
    declared_role(element) == LayoutRole::Margin
}

/// Whether the template an element is shown with places the instances of
/// `element` with `slot(s, element)` itself: those inside it are its.
pub(crate) fn takes(node: &StyledNode, element: &QualifiedName) -> bool {
    fn walk(pieces: &[TemplatePiece], element: &QualifiedName) -> bool {
        pieces.iter().any(|piece| match piece {
            TemplatePiece::Slot { only: Some(e), .. } => e == element,
            TemplatePiece::Block(block) => walk(&block.children, element),
            _ => false,
        })
    }
    node.template.as_ref().is_some_and(|t| {
        t.header.iter().any(|h| walk(&h.items, element))
            || t.body.as_ref().is_some_and(|b| walk(b, element))
    })
}

/// The instances of `only` anywhere in `content`, whose styled nodes are
/// the children of `host`, each with its styled node, in document order:
/// what `slot(s, element)` places (D-478-1). An instance's own content is
/// not searched further, nor that of an element whose own template places
/// the instances of `only` itself.
fn instances_in<'a>(
    content: &'a Content,
    host: &'a StyledNode,
    only: &QualifiedName,
    out: &mut Vec<(Element, &'a StyledNode)>,
) {
    let mut kids = StyledChildren::new(host);
    for node in content.nodes() {
        let Node::Element(element) = node else {
            continue;
        };
        let Some(styled) = kids.element(element) else {
            continue;
        };
        if element.name == *only {
            out.push((element.clone(), styled));
            continue;
        }
        if takes(styled, only) {
            continue;
        }
        for (key, value) in element.fields.iter() {
            let eval::Value::Content(inner) = value else {
                continue;
            };
            let inner_host = if key.as_str() == BODY {
                Some(styled)
            } else {
                Name::new(key).and_then(|name| part_node(styled, &name))
            };
            if let Some(inner_host) = inner_host {
                instances_in(inner, inner_host, only, out);
            }
        }
    }
}

/// `content`, whose styled nodes are the children of `host`, without the
/// instances of the elements in `except` anywhere in it, which another
/// `slot(s, element)` of the template places (D-478-1): not those inside
/// an element whose own template places them. Elements that hold one are
/// copied with it left out; their locations stay, so their styled nodes
/// still pair with them. The spaces around what is left out collapse.
/// `None` when nothing is left out.
fn without(content: &Content, host: &StyledNode, except: &[QualifiedName]) -> Option<Content> {
    if except.is_empty() {
        return None;
    }
    let mut kids = StyledChildren::new(host);
    let mut changed = false;
    let mut out: Vec<Node> = Vec::with_capacity(content.len());
    for node in content.nodes() {
        let node = match node {
            Node::Element(e) if except.contains(&e.name) => {
                changed = true;
                continue;
            }
            Node::Element(e) => {
                let Some(styled) = kids.element(e) else {
                    out.push(node.clone());
                    continue;
                };
                let keep: Vec<QualifiedName> = except
                    .iter()
                    .filter(|x| !takes(styled, x))
                    .cloned()
                    .collect();
                let mut copy: Option<Element> = None;
                for (key, value) in e.fields.iter() {
                    let eval::Value::Content(inner) = value else {
                        continue;
                    };
                    let inner_host = if key.as_str() == BODY {
                        Some(styled)
                    } else {
                        Name::new(key).and_then(|name| part_node(styled, &name))
                    };
                    let Some(inner_host) = inner_host else {
                        continue;
                    };
                    if let Some(stripped) = without(inner, inner_host, &keep) {
                        copy.get_or_insert_with(|| e.clone())
                            .fields
                            .insert(key.clone(), eval::Value::Content(stripped));
                    }
                }
                match copy {
                    Some(copy) => {
                        changed = true;
                        Node::Element(copy)
                    }
                    None => node.clone(),
                }
            }
            other => other.clone(),
        };
        let space = matches!(node, Node::Space(_));
        if space && matches!(out.last(), None | Some(Node::Space(_))) {
            continue;
        }
        out.push(node);
    }
    if !changed {
        return None;
    }
    while matches!(out.last(), Some(Node::Space(_))) {
        out.pop();
    }
    Some(out.into_iter().collect())
}

/// The plain text of the first heading a slide holds, as the description
/// of its picture in a handout (SPEC §10.4), without what its picture does
/// not show: the elements at `unseen` and all they hold, notes and speaker
/// notes; `None` where it holds no such heading.
fn first_heading(
    element: &Element,
    unseen: &HashSet<Location>,
    languages: &crate::style::Languages,
) -> Option<EcoString> {
    fn skipped(element: &Element, unseen: &HashSet<Location>) -> bool {
        unseen.contains(&element.location)
            || element.kind == ElementKind::Note
            || is_builtin(&element.name, "speaker")
    }
    fn find(
        content: &Content,
        unseen: &HashSet<Location>,
        languages: &crate::style::Languages,
    ) -> Option<EcoString> {
        for node in content.nodes() {
            let Node::Element(element) = node else {
                continue;
            };
            if skipped(element, unseen) {
                continue;
            }
            if is_builtin(&element.name, "heading") {
                let Some(eval::Value::Content(body)) = element.field(BODY) else {
                    return Some(EcoString::new());
                };
                let at = crate::style::TextPlace::new(element.location, BODY);
                let skipped = |element: &Element| skipped(element, unseen);
                return Some(body.shown_text_without(languages, &at, &skipped));
            }
            for (_, value) in element.fields.iter() {
                if let eval::Value::Content(body) = value
                    && let Some(found) = find(body, unseen, languages)
                {
                    return Some(found);
                }
            }
        }
        None
    }
    element.fields.iter().find_map(|(_, value)| match value {
        eval::Value::Content(body) => find(body, unseen, languages),
        _ => None,
    })
}

/// The case a computed `text-transform` sets letters in (D-1339-1).
pub(crate) fn case_of(value: Option<&Value>) -> folio_text::Case {
    match value {
        Some(Value::Keyword(k)) if k.as_str() == "uppercase" => folio_text::Case::Upper,
        Some(Value::Keyword(k)) if k.as_str() == "lowercase" => folio_text::Case::Lower,
        _ => folio_text::Case::AsWritten,
    }
}

/// The characters of a paragraph but its spaces, each with the font it is
/// set in.
fn char_fonts(paragraph: &Paragraph) -> Vec<(char, Option<&TextFont>)> {
    paragraph
        .segments
        .iter()
        .filter_map(|segment| match &segment.kind {
            SegmentKind::Text { font, .. } => {
                Some((paragraph.text.get(segment.range.clone())?, font.as_ref()))
            }
            _ => None,
        })
        .flat_map(|(text, font)| text.chars().map(move |c| (c, font)))
        .filter(|(c, _)| !c.is_whitespace())
        .collect()
}

/// Whether what changes from `old` to `new` is set in one font in both.
fn one_font_changes(old: &[(char, Option<&TextFont>)], new: &[(char, Option<&TextFont>)]) -> bool {
    let same = |(a, b): &(&_, &_)| a == b;
    let prefix = old.iter().zip(new).take_while(same).count();
    let room = old.len().min(new.len()) - prefix;
    let (old_rest, new_rest) = (&old[prefix..], &new[prefix..]);
    let suffix = (old_rest.iter().rev().zip(new_rest.iter().rev()))
        .take(room)
        .take_while(same)
        .count();
    let changed = &old[prefix..old.len() - suffix];
    // What is only inserted takes the font of the character beside it.
    let beside = match changed {
        [] => old[..prefix].last().or(old.get(prefix)),
        _ => None,
    };
    let mut fonts = (changed.iter().chain(beside))
        .chain(&new[prefix..new.len() - suffix])
        .map(|(_, font)| font);
    let first = fonts.next();
    fonts.all(|font| Some(font) == first)
}
