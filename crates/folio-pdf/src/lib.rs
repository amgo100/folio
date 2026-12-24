//! PDF output through `krilla` (SPEC §11.1): tagging, PDF/UA, PDF/A, font
//! subsetting, colour management and import of PDF figures.
//!
//! The Emit stage (SPEC §2.1) hands [`write()`] a build's pages as
//! fragments, the fonts their glyph runs name, the document's structure
//! and its metadata. The writer:
//!
//! - draws every glyph run in its font, which krilla embeds as a subset
//!   with a ToUnicode map, so text can be searched and copied (§2.5); a
//!   hyphen that a line break inserts has the actual text U+00AD, as ISO
//!   32000 asks, so a hyphenated word extracts whole, and a hyphen that a
//!   line repeats (Polish, at a break after an explicit hyphen) has none;
//! - tags the pages from the first version: the structure tree is built
//!   from the semantic tree ([`Tag`]), every glyph run is marked content of
//!   the element whose box holds it, and shapes, which are the backgrounds
//!   and borders of boxes, are artifacts (see the `tags` module);
//! - writes bookmarks from headings, nested as their sections are, and the
//!   title, subject and language as metadata;
//! - navigates ([`Navigation`]): a named destination for each label, at
//!   the first box of the element it names; a link annotation over the
//!   text of each reference to it, tagged as a `Link` structure element
//!   with the reference's text as its alternative description; and page
//!   labels, written for every page when some page's label differs from
//!   its plain number (1, 2, 3), which viewers show without labels;
//! - targets PDF/UA-1 on PDF 1.7. PDF/UA requires a title, so a document
//!   without one is written tagged but without claiming PDF/UA-1; that is
//!   no warning, as titles are optional. Where a document with a title
//!   cannot meet PDF/UA-1 (a heading without text, a character that maps
//!   to no Unicode value), the writer says why and writes the same tagged
//!   PDF without the claim.
//!
//! Before it writes, the writer checks the document ([`preflight()`]): it
//! walks the pages as it would draw them, without drawing, and finds what
//! it will warn about, including why a document with a title cannot claim
//! PDF/UA-1. So a build that only checks a document (`folio check`) gets
//! the writer's warnings without a file, and a document that cannot meet
//! PDF/UA-1 is written once, without the claim, rather than written under
//! the validator and again without it. Only a failure the check does not
//! foresee still costs the second writing.
//!
//! Every item it is given names where it came from (SPEC §6.4): a box,
//! image or object its element instance, a glyph its text node and
//! instance, a node of the structure (and so a bookmark or alternate
//! description) its instance, a destination or link its own, and the
//! metadata the nodes it was read from ([`Info::provenance`]). The leak
//! check reads that, and reads the written file back as a reader sees it
//! ([`extract_text`]).
//!
//! Like every writer it reads no clock, so the same input gives the same
//! bytes (SPEC §2.4): the PDF has no dates, and its IDs are hashes of its
//! content.

#![forbid(unsafe_code)]

mod extract;
mod image;
mod svg_fonts;
mod tags;

pub use extract::{Extracted, extract_text};
pub use svg_fonts::{SvgFonts, is_bitmap_or_svg_colour, svg_families};

use std::collections::{HashMap, HashSet};
use std::fmt::{self, Debug, Formatter};
use std::num::{NonZeroU32, NonZeroU64};
use std::ops::Range;
use std::sync::Arc;

use ecow::{EcoString, eco_format};
use folio_component::{
    Abs, Em, FillRule, FontId, Fragment, FragmentItem, GlyphRun, ImageBox, LineCap, LineJoin,
    Location, Paint, PathItem, Point, Shape, SourceRef,
};
use folio_fonts::Font;
use krilla::annotation::{Annotation, LinkAnnotation, Target};
use krilla::color::rgb;
use krilla::configure::{
    Accessibility, ConfigurationBuilder, PdfVersion, ValidationError, Validator,
};
use krilla::destination::{NamedDestination, XyzDestination};
use krilla::error::KrillaError;
use krilla::geom::{PathBuilder, Rect, Size, Transform};
use krilla::metadata::Metadata;
use krilla::num::NormalizedF32;
use krilla::page::PageSettings;
use krilla::paint::{self, Fill, Stroke, StrokeDash};
use krilla::surface::Surface;
use krilla::tagging::{ArtifactType, ContentTag, Identifier, SpanTag, TagId};
use krilla::text::{GlyphId, KrillaGlyph};
use krilla::{Data, SerializeSettings};

use self::tags::{InMath, MathRun, Tagger};

/// The accessibility standard a PDF is written for (SPEC §11.1): a document
/// that meets it claims it, and one that does not says why
/// ([`Preflight`]).
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Hash)]
pub enum Standard {
    /// PDF/UA-1 (ISO 14289-1), as PDF 1.7.
    #[default]
    Ua1,
    /// PDF/UA-2 (ISO 14289-2), as PDF 2.0, with formulas as MathML.
    Ua2,
}

impl Standard {
    /// Its name in messages.
    pub fn name(self) -> &'static str {
        match self {
            Self::Ua1 => "PDF/UA-1",
            Self::Ua2 => "PDF/UA-2",
        }
    }

    /// The version of PDF it is written in, and krilla's level of it.
    fn to_krilla(self) -> (PdfVersion, Accessibility) {
        match self {
            Self::Ua1 => (PdfVersion::Pdf17, Accessibility::UA1),
            Self::Ua2 => (PdfVersion::Pdf20, Accessibility::UA2),
        }
    }
}

/// What the PDF writer writes: a build's pages, in order, the fonts their
/// glyph runs name, the document's structure and its metadata.
pub struct Document<'a> {
    /// The pages: fragments whose size is the page's, holding everything
    /// on it. A page and the regions directly in it, such as its body, are
    /// not boxes of the structure; the groups in the regions are, as
    /// [`Tag`] says.
    pub pages: Vec<&'a Fragment>,
    /// The fonts that glyph runs name by [`FontId`].
    pub fonts: &'a dyn FontTable,
    /// The document's structure: the semantic tree whose boxes the
    /// fragments are.
    pub structure: &'a Tag,
    /// The document's metadata.
    pub info: Info,
    /// Its destinations, links and page labels.
    pub navigation: &'a Navigation,
    /// The fonts that text in its SVG images is set in.
    pub svg_fonts: &'a SvgFonts,
    /// The standard it is written for.
    pub standard: Standard,
}

impl Debug for Document<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("Document")
            .field("pages", &self.pages)
            .field("structure", &self.structure)
            .field("info", &self.info)
            .field("navigation", &self.navigation)
            .field("svg_fonts", &self.svg_fonts)
            .field("standard", &self.standard)
            .finish_non_exhaustive()
    }
}

/// The fonts of a build, by the ids that glyph runs name them by.
pub trait FontTable {
    /// The font with an id, or `None` when it cannot be loaded.
    fn font(&self, id: FontId) -> Option<Font>;
}

/// A document's metadata.
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub struct Info {
    /// The title, which PDF/UA requires and viewers show instead of the
    /// file name.
    pub title: Option<EcoString>,
    /// What the document is about.
    pub subject: Option<EcoString>,
    /// The language of its text, as a BCP 47 tag.
    pub lang: Option<EcoString>,
    /// Where the title and subject were read from (SPEC §6.4): the nodes
    /// of their text, each with the element instance it is in, for the
    /// leak check. The writer does not read it.
    pub provenance: Vec<Provenance>,
}

/// Where an item of output came from (SPEC §6.4): its source node and the
/// innermost element instance it is in.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub struct Provenance {
    /// The source node, such as a text node.
    pub source: SourceRef,
    /// The element instance it is in.
    pub location: Location,
}

/// How a reader moves through a document (SPEC §11.1): named destinations
/// for labels, links for references, and page labels.
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub struct Navigation {
    /// The named destinations, each at the first box of an element
    /// instance, in document order. A destination whose element has no box
    /// on the pages is left out, and so are the links to it.
    pub destinations: Vec<Destination>,
    /// The links, in document order.
    pub links: Vec<Link>,
    /// The label of each page, in order; or empty, as when every page is
    /// labelled with its plain number (1, 2, 3), for which the writer
    /// writes no labels, as viewers show those without them.
    pub page_labels: Vec<PageLabel>,
    /// The page transitions, each with the index of the page it plays on:
    /// the first page of each slide of a deck that has one (SPEC §10.4,
    /// §11.1), in page order.
    pub transitions: Vec<(usize, Transition)>,
    /// The bookmarks that name no heading on the pages, in document order:
    /// the deck sections of a deck whose headings are on no slide (SPEC
    /// §11.1, §11.3), each holding the bookmarks of the headings on its
    /// pages.
    pub groups: Vec<BookmarkGroup>,
}

/// A bookmark of the outline that names no heading on the pages (SPEC
/// §11.1), such as a deck section's (§11.3): it holds the bookmarks of the
/// headings on its pages, and points at the top of its first page.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct BookmarkGroup {
    /// The bookmark's text.
    pub title: EcoString,
    /// Its level in the outline, from 1 for a bookmark at the top. Each
    /// heading on its pages is that many levels deeper for each group
    /// that holds it.
    pub level: u16,
    /// The pages it holds, in order. A group that holds no page has no
    /// bookmark.
    pub pages: Range<usize>,
}

/// A page transition (SPEC §10.2, §10.4): what a viewer plays when it moves
/// to the first page of a slide, in full-screen or presentation mode. Most
/// viewers ignore it (§16.2), so nothing depends on it.
#[derive(Debug, Clone, Copy, Eq, PartialEq, Hash)]
pub struct Transition {
    /// How the page appears.
    pub effect: TransitionEffect,
    /// The side the effect comes from, for a wipe or a fly-in.
    pub from: Option<Side>,
    /// How long it takes, in seconds; viewers take one second without it.
    pub seconds: Option<folio_component::Scalar>,
}

/// The effects of a transition: those of `transition` (SPEC §10.2).
#[derive(Debug, Clone, Copy, Eq, PartialEq, Hash)]
pub enum TransitionEffect {
    /// The page replaces the last at once (`appear`).
    Appear,
    /// A cross-fade (`fade`).
    Fade,
    /// A line sweeps across the page (`wipe`).
    Wipe,
    /// The page slides in over the last (`fly-in`).
    FlyIn,
    /// The page grows from its centre (`zoom`).
    Zoom,
}

/// A side of the page that a transition comes from.
#[derive(Debug, Clone, Copy, Eq, PartialEq, Hash)]
pub enum Side {
    /// The left edge.
    Left,
    /// The right edge.
    Right,
    /// The top edge.
    Top,
    /// The bottom edge.
    Bottom,
}

impl Transition {
    /// The transition as krilla writes it: `appear` as PDF's `R`, `fade` as
    /// `Fade`, `wipe` as `Wipe`, `fly-in` as `Cover` and `zoom` as a `Box`
    /// that grows outward; a wipe or fly-in moves away from its side, from
    /// the left by default.
    fn to_krilla(self) -> krilla::page::PageTransition {
        use krilla::page::{PageTransition, TransitionDirection, TransitionStyle};
        let style = match self.effect {
            TransitionEffect::Appear => TransitionStyle::Replace,
            TransitionEffect::Fade => TransitionStyle::Fade,
            TransitionEffect::Wipe => TransitionStyle::Wipe,
            TransitionEffect::FlyIn => TransitionStyle::Cover,
            TransitionEffect::Zoom => TransitionStyle::Box,
        };
        let mut transition = PageTransition::new(style);
        transition.duration = self.seconds.map(|s| s.get() as f32);
        if matches!(
            self.effect,
            TransitionEffect::Wipe | TransitionEffect::FlyIn
        ) {
            transition.direction = Some(match self.from.unwrap_or(Side::Left) {
                Side::Left => TransitionDirection::LeftToRight,
                Side::Right => TransitionDirection::RightToLeft,
                Side::Top => TransitionDirection::TopToBottom,
                Side::Bottom => TransitionDirection::BottomToTop,
            });
        }
        if self.effect == TransitionEffect::Zoom {
            transition.outward = Some(true);
        }
        transition
    }
}

/// A named destination: the place a link goes to.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Destination {
    /// Its name, which other documents can link to as well: a label,
    /// without angle brackets (`fig:ball`).
    pub name: EcoString,
    /// The element instance at whose first box it is: the top left corner
    /// of the first group or object of it that the pages draw, or else of
    /// the first glyph run of its instance.
    pub location: Location,
}

/// A link: text whose glyphs come from one source, or from element
/// instances of its own, which goes to a named destination of the
/// document, or opens an address, when clicked.
///
/// A link with [`Link::instances`] is the glyphs of those instances (a
/// glyph of no instance being of the box around its run), wherever they
/// are drawn: a `link` element's text, formatting inside it included. A
/// glyph of one of them is the link's even where it names another link's
/// source, as a reference inside a link's text does, as links do not nest.
///
/// Any other link's glyphs name its source ([`folio_component::Glyph::source`]),
/// as those of a reference name the `ref` element's node. A source may make
/// several links, as a reference in a loop does: the writer gives each run
/// of glyphs of the source, one after another in the order drawn, the next
/// link of that source, and the last one to any after them. A run ends
/// where a glyph of another source follows, or where its glyphs have shown
/// as many bytes as the link's text has. A run may break across lines and
/// pages; it is one `Link` element, with an annotation for each line.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Link {
    /// The source of its glyphs.
    pub source: SourceRef,
    /// Where it goes; `None` for text that goes nowhere, such as a
    /// reference that does not resolve, which keeps the order of the
    /// source's links.
    pub target: Option<LinkTarget>,
    /// The text it shows (`Figure 3`): where a run of its source's glyphs
    /// ends, when they have shown as many bytes, counting a cluster once
    /// and a hyphen that line breaking adds not at all; and its alternative
    /// description, which PDF/UA requires, with plain spaces (or its
    /// destination's name, where it has no words).
    pub text: EcoString,
    /// The element instances whose glyphs are the link's, such as a `link`
    /// element and the instances inside it; empty for a link found by its
    /// source.
    pub instances: Vec<Location>,
}

/// Where a link goes.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub enum LinkTarget {
    /// A named destination of the document, by its name ([`Destination`]).
    Destination(EcoString),
    /// An address a viewer opens (a URI action), as written: `https://…`.
    /// Bytes that a URI does not hold as they are (spaces, non-ASCII
    /// letters) are percent-encoded when it is written.
    Uri(EcoString),
}

impl LinkTarget {
    /// The name of the destination it goes to, if it goes to one.
    pub fn destination(&self) -> Option<&EcoString> {
        match self {
            Self::Destination(name) => Some(name),
            Self::Uri(_) => None,
        }
    }
}

/// An address as a URI action holds it: printable ASCII as it is, and
/// every other byte percent-encoded, so that `ö` is `%C3%B6`.
fn uri_bytes(address: &str) -> String {
    let mut out = String::with_capacity(address.len());
    for byte in address.bytes() {
        if byte.is_ascii_graphic() {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// The label of a page, as a viewer shows it in its page box: a prefix and
/// a number (SPEC §10.1, §11.1).
///
/// Front matter is `i`, `ii` ([`PageNumbering::LowerRoman`]), the body
/// `1`, `2`; the step pages of a slide are `4a`, `4b`, … `4z`, `4aa`
/// (prefix `4`, [`PageNumbering::LowerAlpha`]), and its sample pages
/// `4-s1`, `4-s2` (prefix `4-s`, [`PageNumbering::Arabic`]).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct PageLabel {
    /// The text before the number.
    pub prefix: EcoString,
    /// How the number is written; `None` for a label that is its prefix
    /// alone.
    pub numbering: Option<PageNumbering>,
    /// The number, from 1; 0 writes no number.
    pub number: u32,
}

/// How a page label writes its number.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum PageNumbering {
    /// 1, 2, 3.
    Arabic,
    /// i, ii, iii.
    LowerRoman,
    /// I, II, III.
    UpperRoman,
    /// a, b, … z, aa, ab: letters counted as Beamer and spreadsheets count
    /// them, so that `aa` follows `z` (PDF's own letters would give `aa`,
    /// `bb`; the writer writes such labels as prefixes).
    LowerAlpha,
    /// A, B, … Z, AA, AB.
    UpperAlpha,
}

impl PageLabel {
    /// A page's plain number: `1`, `2`.
    pub fn arabic(number: u32) -> Self {
        Self {
            prefix: EcoString::new(),
            numbering: Some(PageNumbering::Arabic),
            number,
        }
    }

    /// The label as a viewer shows it.
    pub fn text(&self) -> EcoString {
        let mut text = self.prefix.clone();
        if let Some(numbering) = self.numbering
            && self.number > 0
        {
            text.push_str(&numbering.format(self.number));
        }
        text
    }

    /// The label as PDF writes it: a numbering style that PDF has, with the
    /// number as its start, or the whole label as the prefix.
    fn to_krilla(&self) -> krilla::page::PageLabel {
        use krilla::page::NumberingStyle as S;
        let style = match self.numbering {
            _ if self.number == 0 => None,
            Some(PageNumbering::Arabic) => Some(S::Arabic),
            Some(PageNumbering::LowerRoman) => Some(S::LowerRoman),
            Some(PageNumbering::UpperRoman) => Some(S::UpperRoman),
            // PDF's letters differ from Folio's after `z`.
            Some(PageNumbering::LowerAlpha) if self.number <= 26 => Some(S::LowerAlpha),
            Some(PageNumbering::UpperAlpha) if self.number <= 26 => Some(S::UpperAlpha),
            Some(PageNumbering::LowerAlpha | PageNumbering::UpperAlpha) | None => None,
        };
        let (prefix, offset) = match style {
            Some(style) => (
                self.prefix.clone(),
                NonZeroU32::new(self.number).map(|n| (style, n)),
            ),
            None => (self.text(), None),
        };
        let prefix = (!prefix.is_empty()).then(|| prefix.to_string());
        match offset {
            Some((style, number)) => {
                krilla::page::PageLabel::new(Some(style), prefix, Some(number))
            }
            None => krilla::page::PageLabel::new(None, prefix, None),
        }
    }
}

impl PageNumbering {
    /// A number, from 1, written this way.
    pub fn format(self, number: u32) -> EcoString {
        match self {
            Self::Arabic => eco(number.to_string()),
            Self::LowerRoman => roman(number).to_lowercase(),
            Self::UpperRoman => roman(number),
            Self::LowerAlpha => letters(number, b'a'),
            Self::UpperAlpha => letters(number, b'A'),
        }
    }
}

/// A number in Roman numerals, upper case; above 3999, as many `M`s as it
/// takes.
fn roman(mut number: u32) -> EcoString {
    const NUMERALS: [(u32, &str); 13] = [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    let mut text = EcoString::new();
    for (value, numeral) in NUMERALS {
        while number >= value {
            text.push_str(numeral);
            number -= value;
        }
    }
    text
}

/// A number, from 1, in letters from `first`: a … z, aa, ab, … zz, aaa.
fn letters(number: u32, first: u8) -> EcoString {
    let mut bytes = Vec::new();
    let mut n = number;
    while n > 0 {
        n -= 1;
        bytes.push(first + (n % 26) as u8);
        n /= 26;
    }
    bytes.reverse();
    String::from_utf8(bytes).map_or_else(|_| EcoString::new(), Into::into)
}

/// A node of the document's structure: an element, or a part of one,
/// whose boxes are fragments with its source.
///
/// Fragments name the node they are a box of by its source, and a source
/// may be shared by an element and its first child (a section and its
/// heading) or by an element and its parts. The writer tells them apart by
/// nesting and order: a fragment within a node's box is a box of one of the
/// node's children with its source, in document order; only a box at the
/// top of a page continues a child from an earlier page. A fragment that
/// matches no child belongs to the node around it.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Tag {
    /// What the node is.
    pub role: Role,
    /// The source its fragments name.
    pub source: SourceRef,
    /// Which instance of the source's element the node is, as its
    /// fragments name it ([`Fragment::location`]): the blocks that a loop
    /// or the calls of a closure make share a source and differ here.
    pub instance: u64,
    /// The node's text where the writer needs it whole: a heading's, for
    /// its structure element's title and its bookmark; a formula's
    /// source, for its alternate description; a list item's marker, as the
    /// text stage sets it at the start of its first paragraph (`1. `), for
    /// its `Lbl`: the first glyphs of the item's source that show its
    /// text.
    pub text: Option<EcoString>,
    /// The nodes it holds, in document order.
    pub children: Vec<Tag>,
    /// Whether its boxes on a page are a footnote's note, set at the
    /// page's foot (SPEC §7.8): the writer draws them after the rest of
    /// the page, so content order, which text extraction follows, reads
    /// the page's body before its notes. Its place in the structure, where
    /// its anchor is, does not change.
    pub foot: bool,
    /// Whether it is a note set in the margin (SPEC §7.6), which PDF 2.0
    /// does not count among the footnotes, though [`Self::foot`] draws it
    /// as one.
    pub margin: bool,
    /// Whether it is a float (SPEC §7.5), which the page builder may draw
    /// out of reading order: at the top of its anchor's page, above the
    /// text before it, at the top or foot of a later page, or on a page of
    /// floats. Its box is found by its location wherever it is drawn, and
    /// its place in the structure, in document order, does not change. So is
    /// a run-in heading (SPEC §7.2), drawn in the first lines of the
    /// paragraph it stands before, and a block in an area of its slide's
    /// layout (SPEC §11.3), drawn with the rest of its area.
    pub float: bool,
    /// Whether the node has no box of its own, as a row of a table and the
    /// cell around a block that stands for one (SPEC §7.4): the boxes of
    /// the nodes it holds are found through it.
    pub boxless: bool,
    /// A formula as MathML, which PDF/UA-2 holds as structure elements and
    /// as a file associated with the `Formula`, in place of its
    /// [`Self::text`], which readers would read instead.
    pub math: Option<Arc<folio_math::mathml::Element>>,
}

impl Tag {
    /// A node without text or children, of the element instance at
    /// `location`.
    pub fn new(role: Role, location: Location) -> Self {
        Self {
            role,
            source: location.source,
            instance: location.instance,
            text: None,
            children: Vec::new(),
            foot: false,
            margin: false,
            float: false,
            boxless: false,
            math: None,
        }
    }
}

/// What a node of the structure is, as PDF's standard structure types
/// know it.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum Role {
    /// The document (`Document`).
    Document,
    /// The document's title as it is shown (`Title`).
    Title,
    /// A heading and what follows it (`Sect`). The sections around a
    /// heading give its level.
    Section,
    /// A heading (`H1` to `H6`, by the sections it is in).
    Heading,
    /// A paragraph (`P`).
    Paragraph,
    /// A list (`L`).
    List(ListKind),
    /// An item of a list (`LI`). What it holds that is not a [`Role::Label`]
    /// is its body (`LBody`).
    ListItem,
    /// The label of a list item, such as a term (`Lbl`).
    Label,
    /// A caption (`Caption`).
    Caption,
    /// A note (`Note`).
    Note,
    /// A block of code (`Code`).
    Code,
    /// A formula, inline or a display (`Formula`), with its
    /// [`Tag::text`] as its alternate description, which PDF/UA-1 asks
    /// for (§7.7).
    Formula,
    /// An image (`Figure`), with its [`Tag::text`] as its alternate
    /// description, which PDF/UA-1 asks for (§7.3); one without cannot be
    /// in a document that claims PDF/UA-1.
    Figure,
    /// Anything else (`Div`): an element without a standard meaning, such
    /// as most components' elements.
    Group,
    /// A group with a caption, such as a figure's (`Sect`): PDF 2.0 has a
    /// caption first or last in an element of its own, which a `Div` is
    /// not. It gives headings no level.
    Captioned,
    /// A table (`Table`): a grid (SPEC §7.4), whose children are its rows.
    Table,
    /// A row of a table (`TR`), a node without a box ([`Tag::boxless`]).
    TableRow,
    /// A cell of a table's header rows (`TH`), with the rows and columns
    /// it spans.
    TableHeader(Span2),
    /// Any other cell of a table (`TD`), with the rows and columns it
    /// spans.
    TableCell(Span2),
}

/// The rows and columns a cell of a table spans, each at least one.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub struct Span2 {
    /// The rows.
    pub rows: u32,
    /// The columns.
    pub columns: u32,
}

/// How a list labels its items.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum ListKind {
    /// With bullets.
    Bulleted,
    /// With numbers.
    Numbered,
    /// With terms, as a description list.
    Terms,
}

/// A PDF, and what the writer could not do as asked.
#[derive(Debug, Clone)]
pub struct Written {
    /// The file.
    pub bytes: Vec<u8>,
    /// Whether the file claims its document's [`Standard`].
    pub pdf_ua: bool,
    /// Problems that did not stop the writer: content it left out, and why
    /// a document with a title does not claim PDF/UA-1.
    pub warnings: Vec<Warning>,
}

/// A problem the writer found.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Warning {
    /// The source of the content it concerns, or [`SourceRef::DETACHED`]
    /// for the whole document.
    pub source: SourceRef,
    /// What is wrong.
    pub message: EcoString,
    /// How to fix it, if the writer can tell.
    pub hint: Option<EcoString>,
}

/// An error that stopped the writer, such as a font that krilla cannot
/// subset.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Error {
    /// The source of the content it concerns, or [`SourceRef::DETACHED`].
    pub source: SourceRef,
    /// What went wrong.
    pub message: EcoString,
}

/// What the writer finds in a document before it writes it: whether the
/// file will claim PDF/UA-1, and the warnings writing it gives.
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub struct Preflight {
    /// Whether the file is expected to claim PDF/UA-1: the document has a
    /// title and the check found nothing that PDF/UA-1 does not allow.
    pub pdf_ua: bool,
    /// The problems writing the document gives: content the writer leaves
    /// out, and why a document with a title does not claim PDF/UA-1.
    pub warnings: Vec<Warning>,
    /// The warnings of the walk over the pages, without those of images and
    /// the reasons not to claim PDF/UA-1, for a writer that draws the
    /// images otherwise than the check expected.
    walked: Vec<Warning>,
    /// The images the walk met ([`Writer::met`]).
    met: Vec<Met>,
}

/// An image the check met: where its warning goes among the warnings of
/// the walk, the image, and its source.
type Met = (usize, folio_component::Image, SourceRef);

/// Checks a document as [`write()`] would write it, without writing it:
/// the warnings that writing gives, and whether the file can claim
/// PDF/UA-1.
///
/// The check walks the pages as the writer draws them, matching
/// fragments to the structure, loading fonts, and reading every glyph
/// the PDF will show, and finds what PDF/UA-1 does not allow there: a
/// heading with content but no text, a glyph that is the font's
/// `.notdef`, and a glyph whose text, where it is first shown, is no
/// character or one that PDF/UA-1 does not allow. It costs a small part
/// of writing, as it neither encodes nor subsets anything.
///
/// These are the reasons the content Folio writes today can fail PDF/UA-1.
/// A document the check expects to fail is written once, without the
/// validator, so a reason only the validator knows is not reported with
/// them; content that brings new reasons, such as figures without alt
/// text, must teach the check to find them. A reason the check misses in
/// a document it expects to pass is still found, by writing it under the
/// validator, and costs a second writing.
pub fn preflight(document: &Document<'_>) -> Preflight {
    preflight_with(document, &mut || {})
}

/// Checks a document as [`preflight()`] does, calling `check` before each
/// page it walks.
///
/// `check` may unwind, as a database query that its revision has
/// cancelled does (SPEC §2.3), to stop checking a document that an edit
/// has made stale.
pub fn preflight_with(document: &Document<'_>, check: &mut dyn FnMut()) -> Preflight {
    preflight_with_images(document, check, &mut |image, ua| {
        image_warning_message(image, ua, document.standard)
    })
}

/// The message of the warning that drawing an image gives, if any, in a
/// file written for `standard` that claims it (`ua`) or not: what
/// [`preflight()`] finds for each image. It depends only on these, so a
/// caller that checks a document again after an edit can keep it
/// ([`preflight_with_images`]).
pub fn image_warning_message(
    image: &folio_component::Image,
    ua: bool,
    standard: Standard,
) -> Option<EcoString> {
    // What drawing gives does not depend on the fonts of SVG text.
    let embed = (!ua).then_some(standard);
    image_message(&image::prepare(image, embed, &SvgFonts::none()))
}

/// Checks a document as [`preflight_with`] does, finding the warning of
/// each image through `prepare`, which gives what
/// [`image_warning_message`] gives: a caller that keeps those across
/// edits does no work proportional to the size of an image that has not
/// changed.
pub fn preflight_with_images(
    document: &Document<'_>,
    check: &mut dyn FnMut(),
    prepare: &mut dyn FnMut(&folio_component::Image, bool) -> Option<EcoString>,
) -> Preflight {
    // The tagger needs the ids of marked content, which only a surface
    // gives: they come from one page of a document that is never written.
    let settings = SerializeSettings {
        enable_tagging: true,
        compress_content_streams: false,
        ..SerializeSettings::default()
    };
    let mut scratch = krilla::Document::new_with(settings);
    let mut writer = Writer::new(document, true);
    {
        let size = Size::from_wh(1.0, 1.0).expect("a page of one point is valid");
        let mut kpage = scratch.start_page_with(PageSettings::new(size));
        let mut surface = kpage.surface();
        for (index, page) in document.pages.iter().enumerate() {
            check();
            writer.tagger.start_page(index);
            writer.page(&mut surface, page);
        }
        surface.finish();
        kpage.finish();
    }
    let Writer {
        tagger,
        warnings,
        names,
        dry,
        met,
        ..
    } = writer;
    if document.info.title.is_none() {
        return Preflight {
            pdf_ua: false,
            warnings: with_images(&warnings, &met, false, check, prepare),
            walked: warnings,
            met,
        };
    }
    let missing = tagger
        .finish(document.info.lang.as_deref(), &|_| None)
        .missing;
    let dry = dry.expect("the check walks dry");
    let mut errors = dry.notdef;
    errors.extend(dry.unmapped);
    if !missing.untitled.is_empty() {
        errors.push(ValidationError::MissingHeadingTitle);
    }
    if !missing.undescribed.is_empty() {
        errors.push(ValidationError::MissingAltText(None));
    }
    if document.standard == Standard::Ua2 && document.info.lang.is_none() {
        errors.push(ValidationError::NoDocumentLanguage);
    }
    let why = reasons(&errors, &missing, &names, document.standard);
    // Whether the file claims PDF/UA-1 does not depend on its images: a
    // figure that cannot be drawn is left out of the content, not the
    // structure. It decides how PDF figures are drawn (embedded, or
    // converted to vector paths), so their warnings are found after it.
    let pdf_ua = why.is_empty();
    let mut all = with_images(&warnings, &met, pdf_ua, check, prepare);
    all.extend(why);
    Preflight {
        pdf_ua,
        warnings: all,
        walked: warnings,
        met,
    }
}

/// The check's warnings with those of the images it met, each where the
/// image was met, as the writer gives them when the file claims PDF/UA-1
/// (`ua`) or not. An image's warning is given once, as the writer gives
/// it; the others are kept as they are. `prepare` gives an image's
/// message ([`image_warning_message`]); `check` is called before each
/// image is prepared, as preparing one can take long.
fn with_images(
    warnings: &[Warning],
    met: &[Met],
    ua: bool,
    check: &mut dyn FnMut(),
    prepare: &mut dyn FnMut(&folio_component::Image, bool) -> Option<EcoString>,
) -> Vec<Warning> {
    type Prepare<'p> = dyn FnMut(&folio_component::Image, bool) -> Option<EcoString> + 'p;
    fn image<'m>(
        out: &mut Vec<Warning>,
        prepared: &mut HashMap<&'m folio_component::Image, Option<EcoString>>,
        (_, image, source): &'m Met,
        ua: bool,
        check: &mut dyn FnMut(),
        prepare: &mut Prepare<'_>,
    ) {
        let message = match prepared.get(image) {
            Some(message) => message.clone(),
            None => {
                check();
                let message = prepare(image, ua);
                prepared.insert(image, message.clone());
                message
            }
        };
        if let Some(warning) = image_warning(*source, message) {
            push_new(out, warning);
        }
    }
    let mut prepared = HashMap::new();
    let mut out: Vec<Warning> = Vec::with_capacity(warnings.len() + met.len());
    let mut met = met.iter().peekable();
    for (index, warning) in warnings.iter().enumerate() {
        while let Some(found) = met.next_if(|(at, ..)| *at == index) {
            image(&mut out, &mut prepared, found, ua, check, prepare);
        }
        out.push(warning.clone());
    }
    for found in met {
        image(&mut out, &mut prepared, found, ua, check, prepare);
    }
    out
}

/// The message of the warning that drawing a prepared image gives, if any.
fn image_message(prepared: &image::Prepared) -> Option<EcoString> {
    match prepared {
        Ok((_, note)) => note.clone(),
        Err(message) => Some(eco(format!("{message}, so it is left out"))),
    }
}

/// The warning that drawing an image of `source` gives, with the message
/// [`image_message`] gave.
fn image_warning(source: SourceRef, message: Option<EcoString>) -> Option<Warning> {
    message.map(|message| Warning {
        source,
        message,
        hint: None,
    })
}

/// Adds a warning unless it is there already.
fn push_new(warnings: &mut Vec<Warning>, warning: Warning) {
    if !warnings.contains(&warning) {
        warnings.push(warning);
    }
}

/// Writes a document as a tagged PDF 1.7, conforming to PDF/UA-1 where
/// the document allows.
pub fn write(document: &Document<'_>) -> Result<Written, Error> {
    write_checked(document, &preflight(document))
}

/// Writes a document that [`preflight()`] has checked, with what the check
/// found: a document that the check expects to claim PDF/UA-1 is written
/// under the validator, and any other once, without the claim. `checked`
/// must be the check of this document.
///
/// The warnings of the result are those of `checked`, in their order,
/// followed by any that only writing found: the reasons not to claim
/// PDF/UA-1 that the check did not foresee, each once. A file that the
/// check expected to claim PDF/UA-1 and that is written again without the
/// claim draws its PDF figures otherwise, so the warnings of its images
/// are those of that writing, in place of the check's.
pub fn write_checked(document: &Document<'_>, checked: &Preflight) -> Result<Written, Error> {
    write_checked_with(document, checked, &mut || {})
}

/// Writes a document that [`preflight()`] has checked, as
/// [`write_checked`] does, calling `check` before each page it writes and
/// before it finishes the file.
///
/// `check` may unwind, as a database query that its revision has
/// cancelled does (SPEC §2.3), to stop writing a document that an edit has
/// made stale.
pub fn write_checked_with(
    document: &Document<'_>,
    checked: &Preflight,
    check: &mut dyn FnMut(),
) -> Result<Written, Error> {
    let mut warnings = checked.warnings.clone();
    // PDF/UA requires a title, which documents need not have: one without
    // is written tagged, without the claim and without a warning.
    if !checked.pdf_ua || document.info.title.is_none() {
        let rendered = render(document, false, check);
        let bytes = rendered.result.map_err(|e| failure(e, &rendered.names))?;
        return Ok(Written {
            bytes,
            pdf_ua: false,
            warnings,
        });
    }
    let first = render(document, true, check);
    let first_result = match first.result {
        // An element where PDF does not allow it, which the validator
        // does not check, fails PDF/UA-1 as the errors it finds do.
        Ok(_) if first.missing.unchecked() => Err(KrillaError::Validation(Vec::new())),
        other => other,
    };
    let (bytes, pdf_ua) = match first_result {
        Ok(bytes) => (bytes, true),
        Err(KrillaError::Validation(errors)) => {
            // A failure the check did not foresee: the document is written
            // again, without the claim, which draws PDF figures otherwise.
            let errors: Vec<_> = errors.into_iter().map(|(error, _)| error).collect();
            let why = reasons(&errors, &first.missing, &first.names, document.standard);
            warnings = with_images(
                &checked.walked,
                &checked.met,
                false,
                check,
                &mut |image, ua| image_warning_message(image, ua, document.standard),
            );
            for warning in why {
                if !warnings.contains(&warning) {
                    warnings.push(warning);
                }
            }
            let second = render(document, false, check);
            let bytes = second.result.map_err(|e| failure(e, &second.names))?;
            (bytes, false)
        }
        Err(other) => return Err(failure(other, &first.names)),
    };
    Ok(Written {
        bytes,
        pdf_ua,
        warnings,
    })
}

/// Why a document is not PDF/UA-1, from the validator's errors, each once,
/// and from what the tagger found. `missing` holds the sources of the
/// headings without text and the figures without descriptions, which the
/// validator does not name, and of the elements that stand where PDF does
/// not allow them, which it does not check.
fn reasons(
    errors: &[ValidationError],
    missing: &tags::Missing,
    names: &[(krilla::text::Font, EcoString)],
    standard: Standard,
) -> Vec<Warning> {
    let mut why = Vec::new();
    for error in errors {
        let found = match error {
            // krilla does not say which: the tagger does.
            ValidationError::MissingHeadingTitle if !missing.untitled.is_empty() => missing
                .untitled
                .iter()
                .map(|&source| untitled_heading(source, standard))
                .collect(),
            ValidationError::MissingAltText(_) if !missing.undescribed.is_empty() => missing
                .undescribed
                .iter()
                .map(|&source| undescribed_figure(source, standard))
                .collect(),
            _ => vec![not_ua(error, names, standard)],
        };
        for warning in found {
            if !why.contains(&warning) {
                why.push(warning);
            }
        }
    }
    // krilla's validator does not check that formulas are MathML, the
    // characters of descriptions nor where elements stand: the tagger does.
    for &source in &missing.unmathed {
        let warning = formula_without_mathml(source, standard);
        if !why.contains(&warning) {
            why.push(warning);
        }
    }
    for &(source, c) in &missing.private {
        let warning = private_description(source, c, standard);
        if !why.contains(&warning) {
            why.push(warning);
        }
    }
    for &source in &missing.misplaced {
        let warning = misplaced_element(source, standard);
        if !why.contains(&warning) {
            why.push(warning);
        }
    }
    why
}

/// What writing the document once gave.
struct Rendered {
    result: Result<Vec<u8>, KrillaError>,
    /// The PostScript names of the fonts krilla was given, for messages.
    names: Vec<(krilla::text::Font, EcoString)>,
    /// What PDF/UA-1 asks that the tag tree lacks.
    missing: tags::Missing,
    /// The warnings drawing gave, which the check's stand for; for tests
    /// that compare them.
    #[cfg(test)]
    warnings: Vec<Warning>,
}

/// Writes the document, under the PDF/UA-1 validator or none, calling
/// `check` before each page and before finishing the file.
fn render(document: &Document<'_>, ua: bool, check: &mut dyn FnMut()) -> Rendered {
    render_checked(document, ua, &mut |_, _| {}, check)
}

/// The headings of a document, for its outline: level, text, page and
/// top.
type Headings = [tags::Heading];

/// Writes the document, showing `inspect` the tag tree and the headings
/// before they are written.
#[cfg(test)]
fn render_with(
    document: &Document<'_>,
    ua: bool,
    inspect: &mut dyn FnMut(&krilla::tagging::TagTree, &Headings),
) -> Rendered {
    render_checked(document, ua, inspect, &mut || {})
}

/// Writes the document as [`render_with`] does, calling `check` before
/// each page and before finishing the file.
fn render_checked(
    document: &Document<'_>,
    ua: bool,
    inspect: &mut dyn FnMut(&krilla::tagging::TagTree, &Headings),
    check: &mut dyn FnMut(),
) -> Rendered {
    #[cfg(test)]
    RENDERS.with(|renders| renders.set(renders.get() + 1));
    let (version, level) = document.standard.to_krilla();
    let mut builder = ConfigurationBuilder::new().with_version(version);
    if ua {
        builder = builder.set_validator(Validator::Ua(level));
    }
    let configuration = builder
        .finish()
        .expect("each level is a valid configuration of its version");
    let settings = SerializeSettings {
        configuration,
        enable_tagging: true,
        // Unit tests read the content streams.
        compress_content_streams: !cfg!(test),
        ..SerializeSettings::default()
    };
    let mut pdf = krilla::Document::new_with(settings);
    let mut writer = Writer::new(document, false);
    writer.ua = ua;
    // A link is drawn before the element it leads to is known: until then
    // its destination names one by an id of its own.
    let own_id = |index: usize| TagId::from(format!("d{index}").into_bytes());
    if document.standard == Standard::Ua2 {
        for (i, destination) in document.navigation.destinations.iter().enumerate() {
            if let Some((_, place)) = writer.links.places.get_mut(&destination.name)
                && place.element().is_none()
            {
                *place = place.clone().with_element(Some(own_id(i)));
            }
        }
    }
    let labels = page_labels(document);
    let transitions: HashMap<usize, Transition> =
        document.navigation.transitions.iter().copied().collect();
    for (index, page) in document.pages.iter().enumerate() {
        check();
        let size = Size::from_wh(pt(page.size.width), pt(page.size.height))
            .or_else(|| Size::from_wh(1.0, 1.0))
            .expect("a page of one point is valid");
        let mut settings = PageSettings::new(size);
        if let Some(labels) = &labels {
            settings = settings.with_page_label(labels[index].to_krilla());
        }
        if let Some(transition) = transitions.get(&index) {
            settings = settings.with_transition(Some(transition.to_krilla()));
        }
        let mut kpage = pdf.start_page_with(settings);
        let mut surface = kpage.surface();
        writer.tagger.start_page(index);
        writer.page(&mut surface, page);
        surface.finish();
        // An annotation for each line of a link, as viewers that ignore
        // QuadPoints would make one over several lines active over the
        // whole rectangle around them.
        for (occurrence, areas) in writer.links.areas.drain(..) {
            let link = &document.navigation.links[writer.links.occurrences[occurrence]];
            for Area { rect: area, .. } in areas {
                let Some(annotation) = link_annotation(link, &writer.links.places, area) else {
                    continue;
                };
                let id = kpage.add_tagged_annotation(annotation);
                writer.tagger.annotation(occurrence, id);
            }
        }
        kpage.finish();
    }
    check();
    // The warnings are the check's, which walked the same pages.
    let Writer {
        tagger,
        names,
        links,
        #[cfg(test)]
        warnings,
        ..
    } = writer;
    let tags::Finished {
        tree,
        destinations,
        pages,
        headings,
        missing,
    } = tagger.finish(document.info.lang.as_deref(), &|name| {
        links.places.get(name).map(|&(page, _)| page)
    });
    for (i, destination) in document.navigation.destinations.iter().enumerate() {
        if let Some((_, place)) = links.places.get(&destination.name) {
            let mut place = place.clone();
            // A document without any content has no element to lead to.
            if !destinations.contains_key(&i) {
                place = place.with_element(None);
            }
            // The names are the labels, which are unique.
            let named = NamedDestination::new(destination.name.to_string(), place);
            let _ = pdf.register_named_destination(named);
        }
    }
    let tree = tree.with_aliases(
        destinations
            .into_iter()
            .map(|(i, element)| (own_id(i), element))
            .collect(),
    );
    inspect(&tree, &headings);
    pdf.set_tag_tree(tree);
    let outline = tags::outline(headings, &document.navigation.groups, &pages);
    pdf.set_outline(outline);
    pdf.set_metadata(metadata(&document.info));
    Rendered {
        result: pdf.finish(),
        names,
        missing,
        #[cfg(test)]
        warnings,
    }
}

/// The label of each page, or `None` when every page is labelled with its
/// plain number, which viewers show without labels.
fn page_labels(document: &Document<'_>) -> Option<Vec<PageLabel>> {
    let given = &document.navigation.page_labels;
    let labels: Vec<PageLabel> = (0..document.pages.len())
        .map(|i| {
            given
                .get(i)
                .cloned()
                .unwrap_or_else(|| PageLabel::arabic(page_number(i)))
        })
        .collect();
    let plain = labels
        .iter()
        .enumerate()
        .all(|(i, label)| *label == PageLabel::arabic(page_number(i)));
    (!plain).then_some(labels)
}

/// The plain number of the page at `index`.
fn page_number(index: usize) -> u32 {
    u32::try_from(index).map_or(u32::MAX, |i| i.saturating_add(1))
}

/// The annotation of a link over an area of a page, or `None` when it
/// goes nowhere.
fn link_annotation(link: &Link, places: &Places, area: Rect) -> Option<Annotation> {
    let (target, name) = match link.target.as_ref()? {
        LinkTarget::Destination(name) => {
            let (_, place) = places.get(name)?;
            let target = Target::Destination(krilla::destination::Destination::Named(
                NamedDestination::new(name.to_string(), place.clone()),
            ));
            (target, name)
        }
        LinkTarget::Uri(address) => (
            Target::Action(krilla::action::LinkAction::new(uri_bytes(address)).into()),
            address,
        ),
    };
    // PDF/UA-1 requires a description: the text with plain spaces, for
    // screen readers, or the label or address where the text has nothing to
    // read.
    let words: Vec<&str> = link
        .text
        .split(|c: char| c.is_whitespace() || c == '\u{FFFC}')
        .filter(|w| !w.is_empty())
        .collect();
    let alt = if words.is_empty() {
        name.to_string()
    } else {
        words.join(" ")
    };
    Some(Annotation::new_link(
        LinkAnnotation::new(area, target),
        Some(alt),
    ))
}

/// The document information and XMP metadata: no dates and no producer
/// version, so that they depend on the document alone.
fn metadata(info: &Info) -> Metadata {
    let mut metadata = Metadata::new().creator("Folio".into());
    if let Some(title) = &info.title {
        metadata = metadata.title(title.to_string());
    }
    if let Some(subject) = &info.subject {
        metadata = metadata.description(subject.to_string());
    }
    if let Some(lang) = &info.lang {
        metadata = metadata.language(lang.to_string());
    }
    metadata
}

#[cfg(test)]
thread_local! {
    /// How many times this thread has written a document, for tests.
    static RENDERS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Pages being drawn.
struct Writer<'a> {
    fonts: &'a dyn FontTable,
    /// The fonts of text in SVG images.
    svg_fonts: &'a SvgFonts,
    /// Each font krilla has been given, or `None` when it cannot be used.
    loaded: HashMap<FontId, Option<krilla::text::Font>>,
    /// The PostScript name of each font krilla has been given.
    names: Vec<(krilla::text::Font, EcoString)>,
    tagger: Tagger<'a>,
    warnings: Vec<Warning>,
    /// The source of the last glyph drawn.
    last: Option<(SourceRef, Range<u32>)>,
    /// The links of the document, as the pages draw them.
    links: Links<'a>,
    /// The ascender and descender of each font, in ems, for the areas of
    /// links.
    extents: HashMap<FontId, (f32, f32)>,
    /// For [`preflight()`], which walks the pages without drawing them:
    /// what PDF/UA-1 does not allow in the glyphs walked.
    dry: Option<Dry>,
    /// Whether the file claims PDF/UA-1, which does not allow PDF figures
    /// to be embedded as they are.
    ua: bool,
    /// The standard the file is written for.
    standard: Standard,
    /// Each image prepared, with the warning drawing it gives.
    images: HashMap<folio_component::Image, image::Prepared>,
    /// For [`preflight()`]: the images met, each with its source and where
    /// its warning would go among [`Writer::warnings`], prepared once the
    /// check knows whether the file claims PDF/UA-1, which decides how a
    /// PDF figure is drawn.
    met: Vec<Met>,
    /// The boxes of footnotes met on the page being drawn, each with where
    /// it is and its structure node, drawn after the rest of the page.
    deferred: Vec<(Fragment, Point, usize)>,
    /// Whether the deferred notes are being drawn, when nothing inside
    /// them is deferred again.
    in_feet: bool,
    /// How many boxes that are copies ([`Fragment::artifact`]) are being
    /// drawn: their content is an artifact, in no structure node.
    in_artifact: usize,
    /// The link of each glyph of each run of the page being drawn, by the
    /// run's drawing ([`RunAt`]), assigned in the order of the page's
    /// fragments before it is drawn, so that drawing footnotes last takes
    /// no link from the runs after their anchors.
    assigned: HashMap<RunAt, Vec<Option<usize>>>,
    /// The source of the last glyph that link assignment met.
    assigning: Option<(SourceRef, Range<u32>)>,
    /// The instance of the box being drawn, that of a glyph of no instance
    /// of its own.
    box_location: Location,
    /// The footnote whose box link assignment is in, if any.
    assigning_foot: Option<Location>,
    /// The footnote whose box is being drawn, if any.
    drawing_foot: Option<Location>,
    /// The link run of the box of a formula or an image in a link's text
    /// being drawn, whose glyphs are in the area of the box.
    link_box: Option<usize>,
    /// The baseline of the line the next box drawn stands on, as the text
    /// beside it gives it ([`line_baseline`]).
    box_baseline: Option<f32>,
}

/// The links of a document as the pages draw them: which link each run of
/// glyphs of a link's source is, and the areas of the links on the page
/// being drawn.
struct Links<'a> {
    /// Where each named destination is.
    places: Places,
    /// For each source of links, its links in order, by index into
    /// [`Navigation::links`], and how many runs of its glyphs have been
    /// drawn.
    sources: HashMap<SourceRef, (Vec<usize>, usize)>,
    /// The link of each element instance that a link is found by
    /// ([`Link::instances`]), by index into [`Navigation::links`].
    by_instance: HashMap<Location, usize>,
    /// The run of each link found by its instances, once its first glyph
    /// is drawn; `None` for one that goes nowhere.
    instance_runs: HashMap<usize, Option<usize>>,
    /// The link of each run of glyphs drawn that goes somewhere, by index
    /// into [`Navigation::links`]; a run's index here names it.
    occurrences: Vec<usize>,
    /// The source of the last glyph drawn, the run it is in if it goes
    /// somewhere, and how many bytes of its link's text the run has still
    /// to show.
    current: Option<(SourceRef, Option<usize>, usize)>,
    /// The areas of the runs on the page being drawn, in the order they
    /// start.
    areas: Vec<(usize, Vec<Area>)>,
    navigation: &'a Navigation,
}

impl<'a> Links<'a> {
    /// The links of a document, or none when `drawn` is false.
    fn new(document: &Document<'a>, drawn: bool) -> Self {
        let navigation = document.navigation;
        let mut sources: HashMap<SourceRef, (Vec<usize>, usize)> = HashMap::new();
        let mut by_instance = HashMap::new();
        for (i, link) in navigation.links.iter().enumerate() {
            if !drawn {
                break;
            }
            if !link.instances.is_empty() {
                // The outermost link of an instance takes it: it comes
                // first in document order.
                for &location in &link.instances {
                    if location != Location::DETACHED {
                        by_instance.entry(location).or_insert(i);
                    }
                }
            } else if !link.source.is_detached() {
                // Glyphs from no node are no link's.
                sources.entry(link.source).or_default().0.push(i);
            }
        }
        Self {
            places: if drawn {
                places(document)
            } else {
                HashMap::new()
            },
            sources,
            by_instance,
            instance_runs: HashMap::new(),
            occurrences: Vec::new(),
            current: None,
            areas: Vec::new(),
            navigation,
        }
    }

    /// Whether a link is found by element instance `location`.
    fn finds(&self, location: Location) -> bool {
        self.by_instance.contains_key(&location)
    }

    /// Whether the document has links that glyphs drawn can be.
    fn any(&self) -> bool {
        !self.sources.is_empty() || !self.by_instance.is_empty()
    }

    /// The run of the link a glyph of element instance `location` is in,
    /// if a link is found by that instance: `Some(None)` for one that goes
    /// nowhere. Every glyph of the link is in one run.
    fn instance(&mut self, location: Location) -> Option<Option<usize>> {
        let &link = self.by_instance.get(&location)?;
        if let Some(&run) = self.instance_runs.get(&link) {
            return Some(run);
        }
        let run = self.goes(link).then(|| {
            self.occurrences.push(link);
            self.occurrences.len() - 1
        });
        self.instance_runs.insert(link, run);
        Some(run)
    }

    /// Whether link `link` goes somewhere the document has.
    fn goes(&self, link: usize) -> bool {
        match &self.navigation.links[link].target {
            Some(LinkTarget::Destination(name)) => self.places.contains_key(name),
            Some(LinkTarget::Uri(_)) => true,
            None => false,
        }
    }

    /// The run of links a glyph of `source` drawn next is in. It shows
    /// `bytes` new bytes of its link's text: none for the second glyph of
    /// a cluster, or for a hyphen that a break inserts or a line repeats.
    /// A glyph is in the run of the glyph before if that has the same
    /// source and the run has not shown all its link's text, or if it
    /// shows no new bytes; else it starts a run of the source's next link.
    /// So two links of one source that meet, as references of a loop can
    /// at a line break, stay two. Glyphs are taken in the order drawn, so
    /// in right-to-left text a link of a loop hyphenated across lines can
    /// take the next link's destination. `None` if it goes nowhere.
    fn glyph(&mut self, source: SourceRef, bytes: usize) -> Option<usize> {
        if let Some((last, run, left)) = &mut self.current
            && *last == source
            && (*left > 0 || bytes == 0)
        {
            *left = left.saturating_sub(bytes);
            return *run;
        }
        if self.sources.is_empty() {
            return None;
        }
        let Some((links, drawn)) = self.sources.get_mut(&source) else {
            // Glyphs of a source of no link go nowhere until another
            // source's.
            self.current = Some((source, None, usize::MAX));
            return None;
        };
        let link = links[(*drawn).min(links.len() - 1)];
        *drawn += 1;
        // Objects show no glyphs. A link without text runs until a glyph
        // of another source.
        let shows = self.navigation.links[link]
            .text
            .chars()
            .filter(|&c| c != '\u{FFFC}')
            .map(char::len_utf8)
            .sum::<usize>();
        let text = match shows {
            0 => usize::MAX,
            n => n,
        };
        let run = self.goes(link).then(|| {
            self.occurrences.push(link);
            self.occurrences.len() - 1
        });
        self.current = Some((source, run, text.saturating_sub(bytes)));
        run
    }

    /// Adds an area of the page to run `run`, joined to the run's last
    /// area where it continues it on the same line, so that a link has an
    /// annotation for each line however many glyph runs draw it.
    fn area(&mut self, run: usize, area: Area) {
        let Some((_, areas)) = self.areas.iter_mut().find(|(r, _)| *r == run) else {
            self.areas.push((run, vec![area]));
            return;
        };
        areas.push(area);
        // The last area joins the one before it while they are of one
        // line, so that pieces drawn in any order make one.
        while areas.len() > 1 {
            let n = areas.len();
            let Some(joined) = areas[n - 2].join(&areas[n - 1]) else {
                break;
            };
            areas[n - 2] = joined;
            areas.pop();
        }
    }
}

/// The baseline, from the top of `fragment`, of the line its item `index`
/// (a box) stands on: of the glyph runs of `fragment` whose baselines
/// cross the box, as a formula's or an image's box is set in a line of
/// text, the baseline most of their width is on, which a raised footnote
/// marker beside the box is not. `None` where no text crosses it.
fn line_baseline(fragment: &Fragment, index: usize) -> Option<Abs> {
    let (at, item) = &fragment.items[index];
    let height = match item {
        FragmentItem::Group(group) => group.size.height,
        FragmentItem::Image(image) => image.size.height,
        _ => return None,
    };
    let mut widths: Vec<(Abs, f64)> = Vec::new();
    for (pos, item) in fragment.items.iter() {
        let FragmentItem::Text(run) = item else {
            continue;
        };
        if pos.y < at.y || at.y + height < pos.y {
            continue;
        }
        let width: f64 = run
            .glyphs
            .iter()
            .map(|g| g.x_advance.at(run.size).to_pt())
            .sum();
        match widths
            .iter_mut()
            .find(|(y, _)| (*y - pos.y).to_pt().abs() < 0.01)
        {
            Some((_, total)) => *total += width,
            None => widths.push((pos.y, width)),
        }
    }
    widths
        .into_iter()
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(y, _)| y)
}

/// An area of a link on a page, which an annotation covers.
#[derive(Copy, Clone)]
struct Area {
    rect: Rect,
    /// The baseline it stands on: a run's own, and for the box of a
    /// formula or an image, its line's ([`line_baseline`]), or else its
    /// bottom.
    baseline: f32,
    /// The size of its text; 0 for the box of a formula or an image.
    size: f32,
}

impl Area {
    /// The two areas joined, if they are side by side on one line: their
    /// baselines are within three quarters of an em, as text raised or
    /// lowered on one line is and lines a line apart are not, even beside
    /// a tall image, and they are no further apart, or into each other,
    /// than a quarter of an em, as letter-spacing after a formula or an
    /// image sets them. Two boxes take the lower one's height as their em.
    fn join(&self, other: &Self) -> Option<Self> {
        let (a, b) = (self.rect, other.rect);
        let size = self.size.max(other.size);
        let em = if size > 0.0 {
            size
        } else {
            a.height().min(b.height())
        };
        let gap = (b.left() - a.right()).max(a.left() - b.right());
        if (self.baseline - other.baseline).abs() > em * 0.75 || gap.abs() > (em / 4.0).max(0.5) {
            return None;
        }
        let rect = Rect::from_ltrb(
            a.left().min(b.left()),
            a.top().min(b.top()),
            a.right().max(b.right()),
            a.bottom().max(b.bottom()),
        )?;
        // Text gives the line's baseline, which a box only nears.
        let baseline = if self.size >= other.size {
            self.baseline
        } else {
            other.baseline
        };
        Some(Self {
            rect,
            baseline,
            size,
        })
    }
}

/// The page of each named destination, by its index, and its place there.
type Places = HashMap<EcoString, (usize, XyzDestination)>;

/// Where each named destination of a document is: the top left corner of
/// the first group or object of its element instance that the pages draw,
/// or else of the first glyph that names the instance.
///
/// In PDF/UA-2 a destination names a structure element too, which holds no
/// artifact: an instance that earlier steps of a slide show as copies is
/// where it is content, so that the page and the element agree.
fn places(document: &Document<'_>) -> Places {
    let destinations = &document.navigation.destinations;
    let mut places = HashMap::new();
    if destinations.is_empty() {
        return places;
    }
    let mut by_source: HashMap<SourceRef, Vec<usize>> = HashMap::new();
    // A destination from no node would be at the first box from none.
    for (i, destination) in destinations.iter().enumerate() {
        if !destination.location.source.is_detached() {
            by_source
                .entry(destination.location.source)
                .or_default()
                .push(i);
        }
    }
    let mut boxes: Vec<Option<(usize, Point)>> = vec![None; destinations.len()];
    let mut runs: Vec<Option<(usize, Point)>> = vec![None; destinations.len()];
    fn walk(
        fragment: &Fragment,
        pos: Point,
        copies: bool,
        find: &mut dyn FnMut(Location, bool, Point),
    ) {
        for (offset, item) in fragment.items.iter() {
            let at = pos + *offset;
            match item {
                FragmentItem::Group(group) if group.artifact && !copies => {}
                FragmentItem::Group(group) => {
                    find(group.location(), true, at);
                    walk(group, at, copies, find);
                }
                FragmentItem::Object(object) => find(object.location, true, at),
                FragmentItem::Image(image) => find(image.location, true, at),
                // The first glyph of each instance in the run.
                FragmentItem::Text(run) => {
                    let mut x = at.x;
                    let mut last = None;
                    for (i, glyph) in run.glyphs.iter().enumerate() {
                        let location = match run.instance(i) {
                            Location::DETACHED => fragment.location(),
                            instance => instance,
                        };
                        if last != Some(location) {
                            last = Some(location);
                            find(location, false, Point::new(x, at.y - run.size));
                        }
                        x += glyph.x_advance.at(run.size);
                    }
                }
                // Shapes, and kinds of item added to the interface later,
                // are the place of no instance.
                _ => {}
            }
        }
    }
    let mut found = vec![false; destinations.len()];
    let passes: &[bool] = match document.standard {
        Standard::Ua1 => &[true],
        // What only copies show is where they are.
        Standard::Ua2 => &[false, true],
    };
    for &copies in passes {
        for (index, page) in document.pages.iter().enumerate() {
            let mut find = |location: Location, boxed: bool, at: Point| {
                let Some(candidates) = by_source.get(&location.source) else {
                    return;
                };
                for &i in candidates {
                    let matches = destinations[i].location.instance == location.instance;
                    let slot = if boxed { &mut boxes[i] } else { &mut runs[i] };
                    if matches && !found[i] && slot.is_none() {
                        *slot = Some((index, at));
                    }
                }
            };
            walk(page, Point::zero(), copies, &mut find);
        }
        for (i, found) in found.iter_mut().enumerate() {
            *found = boxes[i].is_some() || runs[i].is_some();
        }
        if found.iter().all(|&found| found) {
            break;
        }
    }
    for (i, destination) in destinations.iter().enumerate() {
        if let Some((page, at)) = boxes[i].or(runs[i]) {
            let point = krilla::geom::Point::from_xy(pt(at.x), pt(at.y));
            places
                .entry(destination.name.clone())
                .or_insert_with(|| (page, XyzDestination::new(page, point)));
        }
    }
    places
}

/// What a walk without drawing finds in the glyphs that PDF/UA-1 does not
/// allow, as the validator would report it.
#[derive(Default)]
struct Dry {
    /// Whether to check the glyphs: only for a document with a title,
    /// which alone can claim PDF/UA-1.
    glyphs: bool,
    /// Whether text of a private use area is an error, as for PDF/UA-2.
    private: bool,
    /// Glyphs that are their font's `.notdef`, in the order drawn.
    notdef: Vec<ValidationError>,
    /// Glyphs whose text, where each is first shown, is not a valid
    /// mapping to Unicode, in that order.
    unmapped: Vec<ValidationError>,
    /// The glyphs shown so far, a set of glyph ids for each font as krilla
    /// knows it, which keeps one ToUnicode map for each: the first showing
    /// of a glyph gives its mapping. A document uses few fonts, so they
    /// are searched in order.
    mapped: Vec<(krilla::text::Font, Vec<u64>)>,
    /// The errors found, to report each once.
    seen: HashSet<ValidationError>,
}

impl Dry {
    /// Notes the glyphs of a run set in `font`, as the validator checks
    /// them: in the content stream, whether each is the `.notdef` glyph;
    /// in the ToUnicode map, which holds the text of a glyph's first
    /// showing, whether that is a character PDF/UA allows.
    fn run(&mut self, run: &GlyphRun, font: &krilla::text::Font, last_resort: bool) {
        let index = match self.mapped.iter().position(|(f, _)| f == font) {
            Some(index) => index,
            None => {
                let none = vec![0; usize::from(u16::MAX) / 64 + 1];
                self.mapped.push((font.clone(), none));
                self.mapped.len() - 1
            }
        };
        for g in run.glyphs.iter() {
            let text = run.text.get(usize_range(&g.range)).unwrap_or_default();
            let location = location(g.source.0);
            if g.id == 0 || last_resort {
                let error =
                    ValidationError::ContainsNotDefGlyph(font.clone(), location, text.into());
                if self.seen.insert(error.clone()) {
                    self.notdef.push(error);
                }
            }
            // The ToUnicode map has no entry for the `.notdef` glyph,
            // which is reported above.
            if g.id == 0 {
                continue;
            }
            let bits = &mut self.mapped[index].1;
            let (word, bit) = (usize::from(g.id) / 64, 1u64 << (g.id % 64));
            if bits[word] & bit != 0 {
                continue;
            }
            bits[word] |= bit;
            let gid = GlyphId::new(u32::from(g.id));
            // The validator names the last such character.
            let invalid = text
                .chars()
                .rev()
                .find(|&c| matches!(c as u32, 0x0 | 0xFEFF | 0xFFFE));
            let error = match invalid {
                Some(c) => ValidationError::InvalidCodepointMapping(font.clone(), gid, c, location),
                None if text.is_empty() => {
                    ValidationError::NoCodepointMapping(font.clone(), gid, location)
                }
                None if self.private
                    && let Some(c) = text.chars().rev().find(|&c| is_private(c)) =>
                {
                    ValidationError::UnicodePrivateArea(font.clone(), gid, c, location)
                }
                None => continue,
            };
            if self.seen.insert(error.clone()) {
                self.unmapped.push(error);
            }
        }
    }
}

/// Whether a character is of a private use area, which stands for nothing
/// that others know.
fn is_private(c: char) -> bool {
    matches!(c as u32, 0xE000..=0xF8FF | 0xF0000..=0xFFFFD | 0x10_0000..=0x10_FFFD)
}

impl<'a> Writer<'a> {
    /// A writer for a document, which draws, or for [`preflight()`] walks
    /// without drawing (`dry`).
    fn new(document: &Document<'a>, dry: bool) -> Self {
        Self {
            fonts: document.fonts,
            svg_fonts: document.svg_fonts,
            loaded: HashMap::new(),
            names: Vec::new(),
            tagger: Tagger::new(
                document.structure,
                (document.standard == Standard::Ua2)
                    .then_some(document.navigation.destinations.as_slice()),
            ),
            warnings: Vec::new(),
            last: None,
            // The check finds nothing in links: it leaves them out.
            links: Links::new(document, !dry),
            extents: HashMap::new(),
            dry: dry.then(|| Dry {
                glyphs: document.info.title.is_some(),
                private: document.standard == Standard::Ua2,
                ..Dry::default()
            }),
            ua: false,
            standard: document.standard,
            images: HashMap::new(),
            met: Vec::new(),
            deferred: Vec::new(),
            in_feet: false,
            in_artifact: 0,
            assigned: HashMap::new(),
            assigning: None,
            box_location: Location::DETACHED,
            assigning_foot: None,
            drawing_foot: None,
            link_box: None,
            box_baseline: None,
        }
    }
}

/// A piece of a glyph run drawn as one content item: glyphs of one link
/// or none, of one footnote's anchor or none, and of one list item's
/// marker or none.
struct Piece {
    range: Range<usize>,
    link: Option<usize>,
    anchor: Option<Location>,
    /// The list item whose marker the glyphs are, as a node of the tagger.
    marker: Option<usize>,
    /// The token of a formula's MathML that the glyphs are.
    token: Option<usize>,
}

/// A drawing of a glyph run: the run's address and where it is drawn. A
/// box that a page shares between two places (a cloned fragment shares its
/// items) draws the same run twice, at two places.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
struct RunAt {
    run: usize,
    x: u64,
    y: u64,
}

impl RunAt {
    fn new(run: &GlyphRun, at: Point) -> Self {
        Self {
            run: run as *const GlyphRun as usize,
            x: at.x.to_pt().to_bits(),
            y: at.y.to_pt().to_bits(),
        }
    }
}

/// Whether a run is a hyphen that a line repeats (Polish, after a break at
/// an explicit hyphen): one that shows the same bytes of its source as the
/// glyph drawn just before it, `last`. That is told only where the source
/// shows exactly the hyphen's bytes, as text written as it is does.
fn repeated_hyphen(run: &GlyphRun, last: Option<&(SourceRef, Range<u32>)>) -> bool {
    let hyphen = !run.glyphs.is_empty() && matches!(run.text.as_str(), "-" | "\u{2010}");
    let inserted = hyphen && run.glyphs.iter().all(|g| g.source.1.is_empty());
    hyphen
        && !inserted
        && last.is_some_and(|last| {
            run.glyphs
                .iter()
                .all(|g| &g.source == last && g.source.1.len() == run.text.len())
        })
}

/// The thickness of the frame drawn for an object whose content is not
/// laid out yet, inside its box.
const OBJECT_FRAME: Abs = Abs::pt(0.5);

impl Writer<'_> {
    /// Draws a page: its regions' content as boxes of the top of the
    /// structure.
    ///
    /// The boxes of footnotes are drawn last, after the body they are
    /// anchored in, so that content order reads each page's body whole
    /// and then its notes, as they are seen (SPEC §7.8, §11.1).
    fn page(&mut self, surface: &mut Surface<'_>, page: &Fragment) {
        self.assigned.clear();
        if self.links.any() {
            self.assign(page, Point::zero());
        }
        for (offset, item) in page.items.iter() {
            match item {
                // A region marked as an artifact is drawn as one whole: a
                // deck's step page whose content a later step shows again
                // (SPEC §10.4, #942), headers and footers (§7.1) and the
                // markers of moved margin notes (§7.6). It leaves the
                // tagger where it was, so the body that continues a node
                // from the page before still does.
                FragmentItem::Group(region) if region.artifact => {
                    self.in_artifact += 1;
                    self.fragment(surface, region, *offset, Tagger::TOP);
                    self.in_artifact -= 1;
                }
                FragmentItem::Group(region) => {
                    self.fragment(surface, region, *offset, Tagger::TOP);
                }
                other => self.item(surface, other, *offset, Tagger::TOP),
            }
        }
        // From the top of the footnote area down, as they are read; notes
        // at the same height keep the order the page holds them in.
        let mut deferred = std::mem::take(&mut self.deferred);
        deferred.sort_by(|a, b| a.1.y.to_pt().total_cmp(&b.1.y.to_pt()));
        self.in_feet = true;
        for (note, at, node) in deferred {
            self.tagger.start_note(node);
            self.drawing_foot = Some(note.location());
            self.fragment(surface, &note, at, node);
            self.drawing_foot = None;
            self.tagger.advance();
        }
        self.in_feet = false;
    }

    /// Assigns the glyphs of the runs in `fragment` to links, in the order
    /// of its items, as drawing them in that order would.
    ///
    /// A footnote's note leaves the run before it as the run before the
    /// next, as drawing it last does: a hyphen that the next line repeats
    /// is told as it is drawn, and a link broken around the note goes on.
    fn assign(&mut self, fragment: &Fragment, pos: Point) {
        for (offset, item) in fragment.items.iter() {
            let at = pos + *offset;
            match item {
                // A copy links nowhere (SPEC §7.4).
                FragmentItem::Group(group) if group.artifact => {}
                FragmentItem::Group(group) if self.tagger.is_foot_box(group.location()) => {
                    let before = (self.assigning.take(), self.links.current);
                    let foot = self.assigning_foot.replace(group.location());
                    self.assign(group, at);
                    self.assigning_foot = foot;
                    (self.assigning, self.links.current) = before;
                }
                FragmentItem::Group(group) => self.assign(group, at),
                FragmentItem::Text(run) => {
                    let repeated = repeated_hyphen(run, self.assigning.as_ref());
                    self.assigning = run.glyphs.last().map(|g| g.source.clone());
                    let links =
                        self.run_links(run, repeated, fragment.location(), self.assigning_foot);
                    self.assigned.insert(RunAt::new(run, at), links);
                }
                _ => {}
            }
        }
    }

    /// The link of each glyph of a run: that of its element instance
    /// ([`Links::instance`]), where a link is found by it, or else as
    /// [`Links::glyph`] gives them in order. `repeated` for a hyphen that a
    /// line repeats, whose bytes do not count; `outer` the instance of the
    /// box around the run; `foot` the footnote whose box holds the run, if
    /// any, whose glyphs drawn there a link around its anchor does not
    /// take: only the anchor's marker is in that link, and links inside
    /// the note are their own.
    fn run_links(
        &mut self,
        run: &GlyphRun,
        repeated: bool,
        outer: Location,
        foot: Option<Location>,
    ) -> Vec<Option<usize>> {
        let mut cluster = None;
        let mut instance = outer;
        let mut entries = run.instances.iter().peekable();
        run.glyphs
            .iter()
            .enumerate()
            .map(|(i, g)| {
                while let Some(&(_, location)) = entries.next_if(|(from, _)| *from as usize <= i) {
                    instance = match location {
                        Location::DETACHED => outer,
                        location => location,
                    };
                }
                // A cluster's bytes count once; an inserted or a repeated
                // hyphen's not at all.
                let new = cluster != Some(&g.range) && !g.source.1.is_empty() && !repeated;
                cluster = Some(&g.range);
                let bytes = if new { g.range.len() } else { 0 };
                // The glyph counts toward its source's links either way, so
                // that a reference inside a link's text leaves the next
                // reference of its source its own link.
                let by_source = self.links.glyph(g.source.0, bytes);
                if foot == Some(instance) {
                    return by_source;
                }
                self.links.instance(instance).unwrap_or(by_source)
            })
            .collect()
    }

    /// Draws a fragment's content with its top-left corner at `pos`, as
    /// content of the structure node `node`.
    fn fragment(
        &mut self,
        surface: &mut Surface<'_>,
        fragment: &Fragment,
        pos: Point,
        node: usize,
    ) {
        let outer = std::mem::replace(&mut self.box_location, fragment.location());
        for (i, (offset, item)) in fragment.items.iter().enumerate() {
            let linked = match item {
                FragmentItem::Group(group) => self.links.finds(group.location()),
                FragmentItem::Image(image) => self.links.finds(image.location),
                _ => false,
            };
            if linked {
                self.box_baseline = line_baseline(fragment, i).map(|y| pt(pos.y + y));
            }
            self.item(surface, item, pos + *offset, node);
        }
        self.box_location = outer;
    }

    /// Draws an item at `at` within a box of `node`.
    fn item(&mut self, surface: &mut Surface<'_>, item: &FragmentItem, at: Point, node: usize) {
        let baseline = self.box_baseline.take();
        if self.in_artifact == 0 {
            match item {
                FragmentItem::Image(image) => self.tagger.arrive(image.location, node, true),
                FragmentItem::Object(object) => self.tagger.arrive(object.location, node, true),
                _ => {}
            }
        }
        match item {
            // A copy, such as a table's header rows set again (SPEC §7.4),
            // is an artifact: in no structure node, so the structure holds
            // its content once (§11.1).
            FragmentItem::Group(group) if group.artifact || self.in_artifact > 0 => {
                self.in_artifact += 1;
                self.fragment(surface, group, at, node);
                self.in_artifact -= 1;
                self.tagger.advance();
            }
            FragmentItem::Group(group) => {
                let leading = self.tagger.leading();
                let child = self.tagger.enter(node, group.location(), at.y);
                self.tagger.arrive(group.location(), child, true);
                // A float's box in a region of the page, beside the
                // document's, is one placed out of the flow.
                if node == Tagger::TOP && child != node && self.tagger.is_float(child) {
                    self.tagger.set_moved(child);
                }
                // A note's box is drawn last whether or not its node was
                // found, so that content order never breaks a sentence.
                let foot = !self.in_feet
                    && if child != node {
                        // The note of a float is drawn in the body, as
                        // the page builder places it (D-80-4).
                        self.tagger.is_foot(child) && !self.tagger.in_moved_float(child)
                    } else {
                        self.tagger.is_foot_box(group.location())
                    };
                // The box of a formula or an image in a link's text is an
                // area of the link, whose glyphs inside it add none.
                let link = if !foot
                    && self.links.any()
                    && self.tagger.is_object(child)
                    && self.drawing_foot != Some(group.location())
                {
                    self.links.instance(group.location()).flatten()
                } else {
                    None
                };
                if let Some(link) = link
                    && self.link_box != Some(link)
                    && let Some(area) = Rect::from_xywh(
                        pt(at.x),
                        pt(at.y),
                        pt(group.size.width),
                        pt(group.size.height),
                    )
                {
                    self.links.area(
                        link,
                        Area {
                            rect: area,
                            baseline: baseline.unwrap_or(area.bottom()),
                            size: 0.0,
                        },
                    );
                }
                if foot {
                    self.deferred.push((group.clone(), at, child));
                } else {
                    let outer = match link {
                        Some(link) => self.link_box.replace(link),
                        None => self.link_box,
                    };
                    self.fragment(surface, group, at, child);
                    self.link_box = outer;
                    if let Some(link) = link {
                        self.tagger.link_object(child, link);
                    }
                }
                // A float drawn at the top of a page leaves the boxes after
                // it at the top of the page too, so that the content it
                // stands above continues from the page before (#791).
                // A float's parts, such as its caption, share its location
                // and are drawn inside its node: they advance as any box.
                if self.tagger.is_float_box(group.location()) && !self.tagger.is_float(node) {
                    self.tagger.set_leading(leading);
                } else {
                    self.tagger.advance();
                }
            }
            FragmentItem::Text(run) => self.text(surface, run, at, node),
            // A drawing's lines and fills are the content of its `Figure`
            // (SPEC §9.4), so that a drawing without text is tagged too.
            FragmentItem::Shape { shape, .. }
                if self.in_artifact == 0 && self.tagger.is_figure(node) =>
            {
                self.tagger.advance();
                let id = surface.start_tagged(ContentTag::Other);
                if self.dry.is_none() {
                    draw_shape(surface, shape, at);
                }
                surface.end_tagged();
                self.tagger.content(node, id, None, None, None);
            }
            // A line that is a token of a formula, such as an overline.
            FragmentItem::Shape { shape, source, .. }
                if self.in_artifact == 0
                    && let InMath::Token(token) = self.tagger.math(node, *source, None) =>
            {
                self.tagger.advance();
                let id = surface.start_tagged(ContentTag::Other);
                if self.dry.is_none() {
                    draw_shape(surface, shape, at);
                }
                surface.end_tagged();
                self.tagger.content(node, id, None, None, Some(token));
            }
            FragmentItem::Shape { .. } if self.dry.is_some() => {}
            FragmentItem::Shape { shape, .. } => {
                // Shapes are the backgrounds and borders of boxes.
                surface.start_tagged(ContentTag::Artifact(krilla::tagging::Artifact::with_kind(
                    ArtifactType::Layout,
                )));
                draw_shape(surface, shape, at);
                surface.end_tagged();
            }
            FragmentItem::Image(image) => {
                self.box_baseline = baseline;
                self.image(surface, image, at, node);
            }
            FragmentItem::Object(_) if self.dry.is_some() => {}
            FragmentItem::Object(object) => {
                // No stage lays out the content of an object yet: its box
                // is drawn as an empty frame, which is not content.
                let half = OBJECT_FRAME / 2.0;
                let inner = |side: Abs| (side - OBJECT_FRAME).max(Abs::zero());
                let path = folio_component::Path::rect(
                    inner(object.size.width),
                    inner(object.size.height),
                );
                let frame = Shape::stroked(
                    path,
                    folio_component::Stroke::solid(folio_component::Color::BLACK, OBJECT_FRAME),
                );
                surface.start_tagged(ContentTag::Artifact(krilla::tagging::Artifact::with_kind(
                    ArtifactType::Layout,
                )));
                draw_shape(surface, &frame, at + Point::new(half, half));
                surface.end_tagged();
            }
            // A kind of item this version does not draw.
            _ => {}
        }
    }

    /// Draws an image with its top-left corner at `at`, as content of the
    /// structure node `node`, its `Figure`. An image that cannot be drawn
    /// is left out, with a warning, which the check foresees once it knows
    /// how the file draws PDF figures ([`with_images`]).
    fn image(&mut self, surface: &mut Surface<'_>, image: &ImageBox, at: Point, node: usize) {
        let baseline = self.box_baseline.take();
        self.tagger.advance();
        let artifact = self.in_artifact > 0;
        let id = surface.start_tagged(if artifact {
            ContentTag::Artifact(krilla::tagging::Artifact::with_kind(ArtifactType::Layout))
        } else {
            ContentTag::Other
        });
        // The check notes the image, and prepares it once it knows whether
        // the file claims PDF/UA-1, so that it foresees the warning the
        // writer gives.
        if self.dry.is_some() {
            self.met.push((
                self.warnings.len(),
                image.image.clone(),
                image.location.source,
            ));
            surface.end_tagged();
            if !artifact {
                self.tagger.content(node, id, None, None, None);
            }
            return;
        }
        let embed = (!self.ua).then_some(self.standard);
        let prepared = self
            .images
            .entry(image.image.clone())
            .or_insert_with(|| image::prepare(&image.image, embed, self.svg_fonts))
            .clone();
        if let Ok((drawable, _)) = &prepared {
            // An image cropped, set inside its box or with rounded corners
            // is drawn whole where `object-fit` puts it, clipped by its box:
            // the same image object, not one re-encoded (SPEC §7.2, #1633).
            let clip = image.clips().then(|| image_clip(image, at)).flatten();
            if let Some(clip) = &clip {
                surface.push_clip_path(clip, &paint::FillRule::NonZero);
            }
            let (view, view_size) = (at + image.view, image.view_size);
            if let Some(size) = Size::from_wh(pt(view_size.width), pt(view_size.height)) {
                image::draw(surface, drawable, pt(view.x), pt(view.y), size);
            }
            if clip.is_some() {
                surface.pop();
            }
        }
        if let Some(warning) = image_warning(image.location.source, image_message(&prepared)) {
            push_new(&mut self.warnings, warning);
        }
        surface.end_tagged();
        if !artifact {
            // An image inside a link's text is part of the link.
            let link = if self.links.any() {
                self.links.instance(image.location).flatten()
            } else {
                None
            };
            if let Some(link) = link
                && self.link_box != Some(link)
                && let Some(area) = Rect::from_xywh(
                    pt(at.x),
                    pt(at.y),
                    pt(image.size.width),
                    pt(image.size.height),
                )
            {
                self.links.area(
                    link,
                    Area {
                        rect: area,
                        baseline: baseline.unwrap_or(area.bottom()),
                        size: 0.0,
                    },
                );
            }
            self.tagger.content(node, id, link, None, None);
        }
    }

    /// Draws a glyph run with its baseline starting at `at`, as content of
    /// the structure node `node`.
    fn text(&mut self, surface: &mut Surface<'_>, run: &GlyphRun, at: Point, node: usize) {
        // The mark of a continued footnote, the first text of the note's
        // part on the page, names the footnote itself. The box after it
        // still goes on from the page before (SPEC §7.8).
        let mark = self.in_artifact == 0
            && self.tagger.leading()
            && self.drawing_foot.is_some_and(|foot| {
                !run.glyphs.is_empty() && run.glyphs.iter().all(|g| g.source.0 == foot.source)
            });
        if mark {
            let text = self.tagger.start_mark(node);
            self.text_run(surface, run, at, node);
            self.tagger.end_mark(node, text);
        } else {
            self.tagger.advance();
            self.text_run(surface, run, at, node);
        }
    }

    /// Draws the glyphs of [`Self::text`].
    fn text_run(&mut self, surface: &mut Surface<'_>, run: &GlyphRun, at: Point, node: usize) {
        // Two hyphens at line ends are not text: the one a break inserts,
        // which names an empty range of its source, and the one a line
        // repeats (Polish, after a break at an explicit hyphen), which shows
        // the same bytes of its source as the glyph drawn just before it.
        // That is told only where the source shows exactly the hyphen's
        // bytes, as text written as it is does; a hyphen from a node that
        // maps as a whole is left as text. Their glyphs keep the text `-`,
        // so that the font's ToUnicode map stays one character per glyph,
        // and the span's actual text says what they are: U+00AD, as ISO
        // 32000 asks of hyphens that layout adds, and nothing. So a
        // hyphenated word extracts whole.
        let hyphen = !run.glyphs.is_empty() && matches!(run.text.as_str(), "-" | "\u{2010}");
        let inserted = hyphen && run.glyphs.iter().all(|g| g.source.1.is_empty());
        let repeated = repeated_hyphen(run, self.last.as_ref());
        self.last = run.glyphs.last().map(|g| g.source.clone());
        // The run is drawn in pieces, each of glyphs of one link or of
        // none, as the text of a link is content of its `Link` element, and
        // of one footnote's anchor or of none, as the marker of an anchor is
        // content of its `Reference`.
        // A list item's marker, the first glyphs that name the item's
        // source and show its marker's text ([`Tag::text`]), is content of
        // the item's `Lbl` (SPEC §11.1): each piece is also of one item's
        // marker or of none.
        let mut pieces: Vec<Piece> = Vec::with_capacity(1);
        // A copy's text links nowhere and is no anchor: it is an artifact.
        let linked = self.links.any() && self.in_artifact == 0;
        // The glyphs of an anchor's marker name the footnote's instance; a
        // note's own marker, drawn with the notes, is no anchor's.
        let anchored = self.in_artifact == 0
            && !self.in_feet
            && run
                .instances
                .iter()
                .any(|(_, location)| self.tagger.is_foot_box(*location));
        let items = if self.in_artifact == 0 {
            self.tagger.marked_items(node)
        } else {
            Vec::new()
        };
        if !linked && !anchored && items.is_empty() {
            // Without links or anchors, a run is one piece.
            if !run.glyphs.is_empty() {
                pieces.push(Piece {
                    range: 0..run.glyphs.len(),
                    link: None,
                    anchor: None,
                    marker: None,
                    token: None,
                });
            }
        } else {
            let links = if linked {
                // Assigned in the page's order before it was drawn.
                match self.assigned.get(&RunAt::new(run, at)) {
                    Some(links) => links.clone(),
                    None => self.run_links(run, repeated, self.box_location, self.drawing_foot),
                }
            } else {
                vec![None; run.glyphs.len()]
            };
            let mut instance = Location::DETACHED;
            let mut marker_before = None;
            let mut entries = run.instances.iter().peekable();
            for (i, (glyph, link)) in run.glyphs.iter().zip(links).enumerate() {
                while let Some((_, location)) = entries.next_if(|(from, _)| *from as usize <= i) {
                    instance = *location;
                }
                // A glyph of a cluster after the first is of the marker
                // when the first is; the first takes the cluster's text.
                let same_cluster = i > 0 && run.glyphs[i - 1].range == glyph.range;
                let marker = if same_cluster {
                    marker_before
                } else {
                    let text = run
                        .text
                        .get(glyph.range.start as usize..glyph.range.end as usize)
                        .unwrap_or_default();
                    items
                        .iter()
                        .find(|&&(source, _)| source == glyph.source.0)
                        .map(|&(_, item)| item)
                        .filter(|&item| self.tagger.take_marker(item, text))
                };
                marker_before = marker;
                let (link, anchor) = if marker.is_some() {
                    (None, None)
                } else {
                    let anchor = (anchored && self.tagger.anchor(node, glyph.source.0, instance))
                        .then_some(instance);
                    (link, anchor)
                };
                match pieces.last_mut() {
                    Some(last)
                        if last.link == link && last.anchor == anchor && last.marker == marker =>
                    {
                        last.range.end = i + 1;
                    }
                    _ => pieces.push(Piece {
                        range: i..i + 1,
                        link,
                        anchor,
                        marker,
                        token: None,
                    }),
                }
            }
        }
        // A run of a formula is of one node of it, which is one token of its
        // MathML, or shows its structure and is an artifact.
        let mut artifact = self.in_artifact > 0;
        if !artifact {
            let source = run.glyphs.first().map(|g| g.source.0);
            let source = source.unwrap_or(SourceRef::DETACHED);
            let piece = MathRun {
                source,
                text: run.text.clone(),
                part: run.glyphs.iter().all(|g| g.x_advance == Em::zero()),
                size: run.size,
                at,
            };
            match self.tagger.math(node, source, Some(piece)) {
                InMath::No => {}
                InMath::Token(token) => {
                    pieces
                        .iter_mut()
                        .for_each(|piece| piece.token = Some(token));
                }
                InMath::Structure => artifact = true,
            }
            if self.tagger.awaits() {
                if run.instances.is_empty() {
                    self.tagger.arrive(self.box_location, node, false);
                }
                for &(_, location) in run.instances.iter() {
                    let location = match location {
                        Location::DETACHED => self.box_location,
                        location => location,
                    };
                    self.tagger.arrive(location, node, false);
                }
            }
        }
        let Some(font) = self.font(run) else {
            return;
        };
        if let Some(dry) = &mut self.dry {
            // Only a document with a title can claim PDF/UA-1.
            if dry.glyphs {
                let last_resort = name(&font, &self.names) == "LastResort";
                dry.run(run, &font, last_resort);
            }
            if artifact {
                return;
            }
            for piece in pieces {
                let id = surface.start_tagged(ContentTag::Span(SpanTag::empty()));
                surface.end_tagged();
                self.piece_content(node, id, &piece);
            }
            return;
        }
        let size = pt(run.size);
        let actual = if inserted {
            Some("\u{AD}")
        } else if repeated {
            Some("")
        } else {
            None
        };
        let Paint::Solid(color) = &run.fill;
        surface.set_fill(Some(Fill {
            paint: rgb::Color::new(color.r, color.g, color.b).into(),
            opacity: NormalizedF32::new(f32::from(color.a) / 255.0).unwrap_or(NormalizedF32::ONE),
            rule: paint::FillRule::NonZero,
        }));
        surface.set_stroke(None);
        let (ascender, descender) = self.extents.get(&run.font).copied().unwrap_or((0.8, -0.2));
        let mut x = pt(at.x);
        for piece in pieces {
            let link = piece.link;
            let glyphs: Vec<KrillaGlyph> = run.glyphs[piece.range.clone()]
                .iter()
                .map(|g| {
                    KrillaGlyph::new(
                        GlyphId::new(u32::from(g.id)),
                        g.x_advance.get() as f32,
                        g.x_offset.get() as f32,
                        g.y_offset.get() as f32,
                        0.0,
                        usize_range(&g.range),
                        location(g.source.0),
                    )
                })
                .collect();
            let width: f32 = glyphs.iter().map(|g| g.x_advance * size).sum();
            let tag = if artifact {
                ContentTag::Artifact(krilla::tagging::Artifact::with_kind(ArtifactType::Layout))
            } else {
                ContentTag::Span(SpanTag::empty().with_actual_text(actual))
            };
            let id = surface.start_tagged(tag);
            surface.draw_glyphs(
                krilla::geom::Point::from_xy(x, pt(at.y)),
                &glyphs,
                font.clone(),
                &run.text,
                size,
                false,
            );
            surface.end_tagged();
            if artifact {
                x += width;
                continue;
            }
            self.piece_content(node, id, &piece);
            if let Some(link) = link
                && self.link_box != Some(link)
            {
                let top = pt(at.y) - ascender * size;
                let height = (ascender - descender) * size;
                if let Some(area) = Rect::from_xywh(x, top, width.max(0.0), height) {
                    self.links.area(
                        link,
                        Area {
                            rect: area,
                            baseline: pt(at.y),
                            size,
                        },
                    );
                }
            }
            x += width;
        }
    }

    /// Adds a piece of a glyph run, drawn as the content `id`, to the
    /// structure: to its list item's `Lbl` if it is the item's marker,
    /// else to `node`, in its link or its anchor's `Reference`.
    fn piece_content(&mut self, node: usize, id: Identifier, piece: &Piece) {
        match piece.marker {
            Some(item) => self.tagger.marker(item, id),
            None => self
                .tagger
                .content(node, id, piece.link, piece.anchor, piece.token),
        }
    }

    /// The font of a glyph run as krilla knows it, loaded once.
    fn font(&mut self, run: &GlyphRun) -> Option<krilla::text::Font> {
        let fonts = self.fonts;
        let warnings = &mut self.warnings;
        let names = &mut self.names;
        let extents = &mut self.extents;
        let source = run
            .glyphs
            .first()
            .map_or(SourceRef::DETACHED, |g| g.source.0);
        self.loaded
            .entry(run.font)
            .or_insert_with(|| {
                let Some(font) = fonts.font(run.font) else {
                    warnings.push(Warning {
                        source,
                        message: "this text's font cannot be loaded, so the PDF leaves it out"
                            .into(),
                        hint: None,
                    });
                    return None;
                };
                let metrics = font.metrics();
                let em = f32::from(metrics.units_per_em.max(1));
                extents.insert(
                    run.font,
                    (
                        f32::from(metrics.ascender) / em,
                        f32::from(metrics.descender) / em,
                    ),
                );
                // The font stage reports fonts that forbid embedding.
                if !font.info().embedding.allows_embedding() {
                    return None;
                }
                let data: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(font.data().clone());
                let loaded = krilla::text::Font::new(Data::from(data), font.index());
                match &loaded {
                    Some(loaded) => {
                        names.push((loaded.clone(), font.info().postscript_name.clone()))
                    }
                    None => warnings.push(Warning {
                        source,
                        message: eco(format!(
                            "the PDF writer cannot read the font `{}`, so it leaves out the \
                             text set in it",
                            font.info().postscript_name
                        )),
                        hint: None,
                    }),
                }
                loaded
            })
            .clone()
    }
}

/// The box of an image whose top-left corner is at `at`, its corners
/// rounded by its radii, as the path that clips it.
fn image_clip(image: &ImageBox, at: Point) -> Option<krilla::geom::Path> {
    let radii = image.radii.map(|r| r.to_pt());
    let outline =
        folio_draw::rounded_rect(image.size.width.to_pt(), image.size.height.to_pt(), radii);
    let (x, y) = (at.x.to_pt(), at.y.to_pt());
    let p = |v: folio_draw::Point| (v.x + x) as f32;
    let q = |v: folio_draw::Point| (v.y + y) as f32;
    let mut builder = PathBuilder::new();
    for el in outline.elements() {
        match *el {
            folio_draw::PathEl::MoveTo(a) => builder.move_to(p(a), q(a)),
            folio_draw::PathEl::LineTo(a) => builder.line_to(p(a), q(a)),
            folio_draw::PathEl::QuadTo(a, b) => builder.quad_to(p(a), q(a), p(b), q(b)),
            folio_draw::PathEl::CurveTo(a, b, c) => {
                builder.cubic_to(p(a), q(a), p(b), q(b), p(c), q(c))
            }
            folio_draw::PathEl::ClosePath => builder.close(),
        }
    }
    builder.finish()
}

/// Draws a shape whose path has its origin at `at`.
fn draw_shape(surface: &mut Surface<'_>, shape: &Shape, at: Point) {
    let mut builder = PathBuilder::new();
    for item in shape.path.0.iter() {
        match *item {
            PathItem::MoveTo(p) => builder.move_to(pt(p.x), pt(p.y)),
            PathItem::LineTo(p) => builder.line_to(pt(p.x), pt(p.y)),
            PathItem::CubicTo(a, b, p) => {
                builder.cubic_to(pt(a.x), pt(a.y), pt(b.x), pt(b.y), pt(p.x), pt(p.y));
            }
            PathItem::ClosePath => builder.close(),
        }
    }
    let Some(path) = builder.finish() else {
        return;
    };
    surface.push_transform(&Transform::from_translate(pt(at.x), pt(at.y)));
    surface.set_fill(shape.fill.as_ref().map(|fill| {
        let (paint, opacity) = paint(fill);
        Fill {
            paint,
            opacity,
            rule: match shape.fill_rule {
                FillRule::NonZero => paint::FillRule::NonZero,
                FillRule::EvenOdd => paint::FillRule::EvenOdd,
            },
        }
    }));
    surface.set_stroke(shape.stroke.as_ref().map(|stroke| {
        let (paint, opacity) = paint(&stroke.paint);
        Stroke {
            paint,
            width: pt(stroke.thickness),
            miter_limit: stroke.miter_limit.get() as f32,
            line_cap: match stroke.cap {
                LineCap::Butt => paint::LineCap::Butt,
                LineCap::Round => paint::LineCap::Round,
                LineCap::Square => paint::LineCap::Square,
            },
            line_join: match stroke.join {
                LineJoin::Miter => paint::LineJoin::Miter,
                LineJoin::Round => paint::LineJoin::Round,
                LineJoin::Bevel => paint::LineJoin::Bevel,
            },
            opacity,
            dash: stroke.dash.as_ref().map(|dash| StrokeDash {
                array: dash.array.iter().map(|&l| pt(l)).collect(),
                offset: pt(dash.phase),
            }),
        }
    }));
    surface.draw_path(&path);
    surface.pop();
}

/// A paint as krilla's, with its opacity.
fn paint(paint: &Paint) -> (paint::Paint, NormalizedF32) {
    let Paint::Solid(color) = paint;
    (
        rgb::Color::new(color.r, color.g, color.b).into(),
        NormalizedF32::new(f32::from(color.a) / 255.0).unwrap_or(NormalizedF32::ONE),
    )
}

/// A length in points, as krilla takes it.
fn pt(length: Abs) -> f32 {
    let value = length.to_pt() as f32;
    if value.is_finite() { value } else { 0.0 }
}

fn usize_range(range: &Range<u32>) -> Range<usize> {
    range.start as usize..range.end as usize
}

/// The location krilla reports problems at: a source node.
fn location(source: SourceRef) -> Option<NonZeroU64> {
    NonZeroU64::new(source.0)
}

/// The source a location stands for.
fn source(location: Option<NonZeroU64>) -> SourceRef {
    location.map_or(SourceRef::DETACHED, |l| SourceRef(l.get()))
}

fn eco(text: String) -> EcoString {
    text.into()
}

/// The PostScript name of a font krilla was given.
fn name(font: &krilla::text::Font, names: &[(krilla::text::Font, EcoString)]) -> EcoString {
    names
        .iter()
        .find(|(f, _)| f == font)
        .map_or_else(|| "?".into(), |(_, name)| name.clone())
}

/// The message that says why a PDF does not claim its standard.
fn unclaimed(standard: Standard, why: &str) -> EcoString {
    let name = standard.name();
    eco(format!("the PDF does not claim {name}, because {why}"))
}

/// The warning for a heading without text, which PDF/UA-1 does not allow.
fn untitled_heading(source: SourceRef, standard: Standard) -> Warning {
    Warning {
        source,
        message: unclaimed(standard, "this heading has no text"),
        hint: Some("write the heading's text, or remove the heading".into()),
    }
}

/// The warning for an element that stands where PDF does not allow it,
/// such as a paragraph in a table's row, which PDF/UA-1 does not allow.
fn misplaced_element(source: SourceRef, standard: Standard) -> Warning {
    Warning {
        source,
        message: unclaimed(
            standard,
            &format!(
                "Folio cannot tag this content where {} allows it",
                standard.name()
            ),
        ),
        hint: Some("the PDF is still tagged, as fully as Folio can tag it".into()),
    }
}

/// The warning for a formula without MathML, which PDF/UA-2 asks for: one
/// too large to have any.
fn formula_without_mathml(source: SourceRef, standard: Standard) -> Warning {
    Warning {
        source,
        message: unclaimed(standard, "this formula is too large to write as MathML"),
        hint: Some(eco_format!(
            "break it into formulas of at most {} parts",
            folio_math::mathml::MAX_ELEMENTS
        )),
    }
}

/// The warning for a description with a character of a private use area,
/// which PDF/UA-2 does not allow.
fn private_description(source: SourceRef, c: char, standard: Standard) -> Warning {
    Warning {
        source,
        message: unclaimed(
            standard,
            &format!(
                "its alt text has the character U+{:04X} of a private use area, which stands \
                 for nothing a reader knows",
                u32::from(c)
            ),
        ),
        hint: Some("write the character it stands for".into()),
    }
}

/// The warning for an image without a description, which PDF/UA-1 does
/// not allow.
fn undescribed_figure(source: SourceRef, standard: Standard) -> Warning {
    Warning {
        source,
        message: unclaimed(standard, "this image has no alt text"),
        hint: Some("describe what it shows with `alt: \"..\"`".into()),
    }
}

/// Why a document is not PDF/UA-1, as a warning.
fn not_ua(
    error: &ValidationError,
    names: &[(krilla::text::Font, EcoString)],
    standard: Standard,
) -> Warning {
    let warning = |source: SourceRef, what: &str, hint: Option<&str>| Warning {
        source,
        message: unclaimed(standard, what),
        hint: hint.map(EcoString::from),
    };
    match error {
        ValidationError::NoDocumentTitle => warning(
            SourceRef::DETACHED,
            "the document has no title",
            Some("give it one with `#doc(title: [..])`"),
        ),
        ValidationError::MissingHeadingTitle => warning(
            SourceRef::DETACHED,
            "a heading has no text",
            Some("write the heading's text, or remove the heading"),
        ),
        ValidationError::MissingAltText(location) => warning(
            source(*location),
            "an image has no alt text",
            Some("describe what it shows with `alt: \"..\"`"),
        ),
        ValidationError::ContainsNotDefGlyph(_, location, _) => warning(
            source(*location),
            "this text has a character its font has no glyph for",
            None,
        ),
        ValidationError::NoCodepointMapping(_, _, location) => warning(
            source(*location),
            "a glyph of this text stands for no character",
            None,
        ),
        ValidationError::InvalidCodepointMapping(_, _, c, location) => warning(
            source(*location),
            &format!(
                "this text has the character U+{:04X}, which PDF/UA does not allow",
                *c as u32
            ),
            Some("remove the character"),
        ),
        ValidationError::UnicodePrivateArea(_, _, c, location) => warning(
            source(*location),
            &format!(
                "this text has the character U+{:04X} of a private use area, which stands for \
                 nothing a reader knows",
                *c as u32
            ),
            Some("write the character it stands for"),
        ),
        ValidationError::NoDocumentLanguage => warning(
            SourceRef::DETACHED,
            "the document has no language",
            Some("give the project one with `lang` in `folio.toml`"),
        ),
        ValidationError::MissingStructureDestination => warning(
            SourceRef::DETACHED,
            "a link or a bookmark leads to no content",
            None,
        ),
        ValidationError::RestrictedLicense(font) => warning(
            SourceRef::DETACHED,
            &format!(
                "the licence of the font `{}` does not allow embedding it",
                name(font, names)
            ),
            None,
        ),
        other => warning(SourceRef::DETACHED, &format!("of {other:?}"), None),
    }
}

/// A krilla error that stopped the writer.
fn failure(error: KrillaError, names: &[(krilla::text::Font, EcoString)]) -> Error {
    match error {
        KrillaError::Font(font, message) => Error {
            source: SourceRef::DETACHED,
            message: eco(format!(
                "the PDF writer cannot embed the font `{}`: {message}",
                name(&font, names)
            )),
        },
        other => Error {
            source: SourceRef::DETACHED,
            message: eco(format!("the PDF writer failed: {other:?}")),
        },
    }
}

#[cfg(test)]
mod tests;

/// Tests of the check before writing: that it foresees what the
/// validator finds, so that a document is written once.
#[cfg(test)]
mod preflight_tests {
    use folio_component::{Color, Em, Glyph, Paint, Size};
    use folio_fonts::bundled;

    use super::*;

    static NO_SVG_FONTS: std::sync::LazyLock<SvgFonts> = std::sync::LazyLock::new(SvgFonts::none);

    /// Every id is the first bundled face.
    struct Fonts;

    impl FontTable for Fonts {
        fn font(&self, _: FontId) -> Option<Font> {
            bundled()[0].faces().ok()?.first().cloned()
        }
    }

    /// A glyph run from node `source`: each glyph an id and the bytes of
    /// `text` it shows.
    fn run(text: &str, source: u64, glyphs: &[(u16, Range<u32>)]) -> FragmentItem {
        FragmentItem::Text(GlyphRun {
            font: FontId(0),
            size: Abs::pt(10.0),
            fill: Paint::Solid(Color::BLACK),
            text: text.into(),
            glyphs: glyphs
                .iter()
                .map(|(id, range)| Glyph {
                    id: *id,
                    x_advance: Em::new(0.5),
                    x_offset: Em::new(0.0),
                    y_offset: Em::new(0.0),
                    range: range.clone(),
                    source: (SourceRef(source), range.clone()),
                })
                .collect(),
            instances: Default::default(),
        })
    }

    /// A glyph per character, its id the character's.
    fn plain(text: &str, source: u64) -> FragmentItem {
        let glyphs: Vec<_> = text
            .char_indices()
            .map(|(i, c)| (c as u16, i as u32..(i + c.len_utf8()) as u32))
            .collect();
        run(text, source, &glyphs)
    }

    /// The first instance of node `source`.
    fn at(source: u64) -> Location {
        Location {
            source: SourceRef(source),
            instance: 0,
        }
    }

    fn boxed(source: u64, items: Vec<FragmentItem>) -> FragmentItem {
        let mut fragment =
            Fragment::new(Size::new(Abs::pt(300.0), Abs::pt(100.0))).with_location(at(source));
        for (i, item) in items.into_iter().enumerate() {
            fragment.push(
                Point::new(Abs::zero(), Abs::pt(12.0 * i as f64 + 10.0)),
                item,
            );
        }
        FragmentItem::Group(fragment)
    }

    fn page(items: Vec<FragmentItem>) -> Fragment {
        let mut page =
            Fragment::new(Size::new(Abs::pt(400.0), Abs::pt(600.0))).with_location(at(1));
        page.push(Point::new(Abs::pt(50.0), Abs::pt(50.0)), boxed(1, items));
        page
    }

    /// Checks a document, a section with heading `heading` (node 2,
    /// without text when `None`) and a paragraph (node 3) holding `body`:
    /// that the check foresees whether it claims PDF/UA-1 (`ua`) and the
    /// warnings, in the validator's order, and that the document is then
    /// written once.
    fn check(ua: bool, heading: Option<&str>, body: FragmentItem) {
        let mut head = Tag::new(Role::Heading, at(2));
        head.text = heading.map(Into::into);
        let mut section = Tag::new(Role::Section, at(2));
        section.children = vec![head, Tag::new(Role::Paragraph, at(3))];
        let mut root = Tag::new(Role::Document, at(1));
        root.children = vec![section];
        let section = boxed(
            2,
            vec![
                boxed(2, vec![plain("\u{a0}Forces", 2)]),
                boxed(3, vec![body]),
            ],
        );
        foresees(ua, &root, section);
    }

    /// Checks a document of structure `root` whose node 1 holds `section`,
    /// as [`check`] does, and gives the warnings.
    fn foresees(ua: bool, root: &Tag, section: FragmentItem) -> Vec<Warning> {
        let pages = [page(vec![boxed(1, vec![section])])];
        let document = Document {
            pages: pages.iter().collect(),
            fonts: &Fonts,
            structure: root,
            info: Info {
                title: Some("Forces".into()),
                subject: None,
                lang: Some("en".into()),
                provenance: Vec::new(),
            },
            navigation: &Navigation::default(),
            svg_fonts: &NO_SVG_FONTS,
            standard: Standard::Ua1,
        };
        let checked = preflight(&document);
        // What the validator finds, as the writer found it before the
        // check: written under the validator, whatever the check found.
        let validated = write_checked(
            &document,
            &Preflight {
                pdf_ua: true,
                ..Preflight::default()
            },
        )
        .unwrap();
        assert_eq!(validated.pdf_ua, ua, "{:?}", validated.warnings);
        assert_eq!(checked.pdf_ua, ua, "{:?}", checked.warnings);
        assert_eq!(checked.warnings, validated.warnings);
        // Written after the check, the document is written once.
        RENDERS.with(|r| r.set(0));
        let written = write_checked(&document, &checked).unwrap();
        assert_eq!(RENDERS.with(|r| r.get()), 1);
        assert_eq!(written.pdf_ua, checked.pdf_ua);
        assert_eq!(written.warnings, checked.warnings);
        assert_eq!(written.bytes, validated.bytes);
        written.warnings
    }

    #[test]
    fn foresees_a_document_that_claims_pdf_ua_1() {
        check(true, Some("Forces"), plain("A ball falls.", 3));
    }

    #[test]
    fn foresees_a_heading_without_text() {
        check(false, None, plain("A ball falls.", 3));
    }

    /// A heading that holds only a formula shows content through the
    /// formula's node, not its own: without text, it is foreseen as
    /// untitled, at the heading (#319); with text, it is titled.
    #[test]
    fn foresees_a_heading_that_holds_only_a_formula() {
        for (ua, title) in [(false, None), (true, Some("E = m c^2"))] {
            let mut formula = Tag::new(Role::Formula, at(4));
            formula.text = Some("E = m c^2".into());
            let mut head = Tag::new(Role::Heading, at(2));
            head.text = title.map(Into::into);
            head.children = vec![formula];
            let mut section = Tag::new(Role::Section, at(5));
            section.children = vec![head, Tag::new(Role::Paragraph, at(3))];
            let mut root = Tag::new(Role::Document, at(1));
            root.children = vec![section];
            let section = boxed(
                5,
                vec![
                    boxed(2, vec![boxed(4, vec![plain("E=mc", 4)])]),
                    boxed(3, vec![plain("A ball falls.", 3)]),
                ],
            );
            let warnings = foresees(ua, &root, section);
            let sources: Vec<SourceRef> = warnings.iter().map(|w| w.source).collect();
            let expected = if ua { vec![] } else { vec![SourceRef(2)] };
            assert_eq!(sources, expected, "{warnings:?}");
        }
    }

    #[test]
    fn foresees_a_notdef_glyph() {
        check(
            false,
            Some("Forces"),
            run("ab", 3, &[(0, 0..1), (98, 1..2)]),
        );
    }

    /// The `.notdef` glyph is reported once, not again for its text,
    /// which the ToUnicode map does not hold.
    #[test]
    fn foresees_a_notdef_glyph_without_text() {
        let text = "a\u{feff}b";
        let glyphs = [(97, 0..1), (0, 1..4), (0, 4..4), (98, 4..5)];
        check(false, Some("Forces"), run(text, 3, &glyphs));
    }

    /// Reasons of every kind together, in the validator's order.
    #[test]
    fn foresees_several_reasons_in_order() {
        let text = "ab\u{feff}";
        let glyphs = [(0, 0..1), (120, 1..1), (98, 1..2), (300, 2..5)];
        check(false, None, run(text, 3, &glyphs));
    }

    #[test]
    fn foresees_a_glyph_without_text() {
        let glyphs = [(97, 0..1), (120, 1..1), (98, 1..2)];
        check(false, Some("Forces"), run("ab", 3, &glyphs));
    }

    #[test]
    fn foresees_a_character_pdf_ua_does_not_allow() {
        let text = "a\u{feff}b";
        check(
            false,
            Some("Forces"),
            run(text, 3, &[(97, 0..1), (300, 1..4), (98, 4..5)]),
        );
    }

    /// A glyph's mapping is the text it first shows, as in the ToUnicode
    /// map: a later showing with no text is no problem.
    #[test]
    fn maps_a_glyph_by_its_first_showing() {
        let glyphs = [(97, 0..1), (97, 1..1), (97, 1..2)];
        check(true, Some("Forces"), run("aa", 3, &glyphs));
    }
}
