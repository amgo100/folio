//! What the text stage gives: the blocks, paragraphs and objects of a
//! build, before and after shaping.

use std::ops::Range;
use std::sync::Arc;

use ecow::{EcoString, EcoVec};
use folio_component::{Abs, Location, Name, QualifiedName, Scalar, Value};
use folio_syntax::Span;
use folio_text::{Paragraph, Shaped};

use crate::image::LoadedImage;
use crate::pipeline::slides::SlideAreas;
use crate::style::ComputedStyle;
use crate::variants::select::SpaceKind;

use super::math::{MathChunk, TextMath};
use super::role::is_builtin;
use super::{TextBackdrop, TextDrawing};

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
    /// Whether it is a header that the element's render template sets (SPEC
    /// §5.3), which layout keeps with what follows it: a content field may
    /// be named `header` too.
    pub template_header: bool,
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
        /// Whether it only lays its cells out, as one written without rows
        /// or header rows does (SPEC §7.4): no table to Office (§11.5).
        /// Never so for a grid of a render template.
        layout: bool,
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
    /// Whether it stands for a camera's live picture (SPEC §13.10).
    pub camera: bool,
}

/// The style and face of a segment of a paragraph.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct SegmentStyle {
    /// The computed style of its text.
    pub style: ComputedStyle,
    /// Its face, as an index into [`Fonts::faces`](crate::fonts::Fonts::faces), or `None` for an object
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

    /// Whether this is the term of an item of a list of terms.
    pub fn is_term(&self) -> bool {
        is_builtin(&self.element, "terms-item")
            && self.part.as_ref().is_some_and(|p| p.as_str() == "term")
    }
}
