//! Drawings in the body (SPEC §9.4, §11.2): pictures in the line, as
//! `w:drawing` with `wp:inline`, and anchored drawings (`wp:anchor`), as
//! floats and wrap floats are written: a picture, or a text box of
//! paragraphs, positioned relative to the margin, the paragraph or the
//! line, with the text wrapped above and below it or beside it.
//!
//! [`write_anchor`] writes the anchor around any graphic, so that other
//! writers can anchor their own drawings.

use crate::content::Picture;
use crate::media::{Media, write_blip};
use crate::ns;
use crate::opc::{Error, Package, PartId, RelId};
use crate::provenance::{Emitted, ProvenanceId, ProvenanceLog};
use crate::shapes;
use crate::xml::XmlWriter;

use super::body::{Block, Inline, Paragraph, write_paragraph_props, write_run};
use super::fields::write_field;
use super::styles::LineHeight;

/// The namespace of Word 2010's shapes (`wps:`), which text boxes are.
pub(crate) const WORD_SHAPE: &str =
    "http://schemas.microsoft.com/office/word/2010/wordprocessingShape";
/// The namespace of markup compatibility (`mc:`).
pub(crate) const COMPATIBILITY: &str =
    "http://schemas.openxmlformats.org/markup-compatibility/2006";

/// A drawing anchored at a paragraph: placed where its position says,
/// with the text wrapped around it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Anchored {
    /// What it shows.
    pub content: Floated,
    /// Its width in EMU.
    pub width: i64,
    /// Its height in EMU. A text box grows to fit its text.
    pub height: i64,
    /// Where it stands across the page.
    pub horizontal: Position,
    /// Where it stands down the page.
    pub vertical: Position,
    /// How the text wraps around it.
    pub wrap: Wrap,
    /// The distance it keeps from the text on each side.
    pub distance: Distance,
    /// The drawing's name (`docPr`'s `name`), such as its element's.
    pub name: String,
    /// Its description (`docPr`'s `descr`); a picture's is its own.
    pub alt: String,
    /// Whether Word may let it overlap other drawings where it stands
    /// (`allowOverlap`). Where not, Word moves it off the drawings it
    /// meets, sideways as well as down, wherever its position would set
    /// it: margin notes, which Folio has already set clear of each other
    /// and must stay in the margin, allow it (#1064, D-1101-1).
    pub overlap: bool,
    /// The frame of a text box ([`Floated::TextBox`]): its fill, outline,
    /// corners and inner margins; `None` for one without them. Other
    /// drawings have none.
    pub look: Option<Box<BoxLook>>,
    /// Where it comes from (SPEC §6.4).
    pub provenance: ProvenanceId,
}

/// The frame of a text box that draws one (#1630): a block's background,
/// border and rounded corners, with its border and padding as the box's
/// inner margins, so that the box grows with its text as Word sets it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BoxLook {
    /// Its fill.
    pub fill: Option<shapes::Rgba>,
    /// Its outline, drawn inside the box's edges as Folio draws a border.
    pub line: Option<shapes::Line>,
    /// The radius of each corner in EMU: top-left, top-right,
    /// bottom-right, bottom-left, fitted to the box as Folio's layout sets
    /// it.
    pub radii: [i64; 4],
    /// Its inner margins in EMU: left, top, right, bottom.
    pub insets: [i64; 4],
}

/// What an anchored drawing shows.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Floated {
    /// A picture, at the drawing's size.
    Picture(Picture),
    /// A text box of blocks, without a border, fill or inner margins
    /// unless its drawing's [`Anchored::look`] gives them, which grows to
    /// fit them. Its paragraphs hold no anchored drawings.
    TextBox(Vec<Block>),
    /// A drawing as editable shapes (SPEC §9.4), its picture the fallback
    /// of applications that do not read Word's groups.
    Drawing(Box<InlineDrawing>),
}

/// A drawing in the line as editable shapes (SPEC §9.4): a Word group
/// of its primitives and labels (`wpg:wgp`), and its picture for
/// applications that do not read Word 2010's shapes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct InlineDrawing {
    /// The drawing, which [`shapes::coverage`] accepts.
    pub drawing: shapes::Drawing,
    /// Its picture, at its size.
    pub fallback: Picture,
    /// How far it is raised in its line ([`super::RunFormat::position`]).
    pub position: Option<i32>,
}

impl InlineDrawing {
    /// How much taller than Folio's Word has the drawing, in EMU, as its
    /// labels need room past its edge (`shapes::word_reach`).
    pub fn word_room(&self) -> i64 {
        let [_, above, _, below] = shapes::word_reach(&self.drawing);
        above + below
    }

    /// The format of its run, which stands `below` lower in its line, in
    /// EMU: by what it reaches below its foot.
    fn format(&self, below: i64) -> super::RunFormat {
        // In half-points.
        let lower = i32::try_from((below + 3175) / 6350).unwrap_or(0);
        let position = self.position.unwrap_or(0) - lower;
        super::RunFormat {
            position: (self.position.is_some() || position != 0).then_some(position),
            ..super::RunFormat::default()
        }
    }
}

/// A position along one axis of the page.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum Position {
    /// An offset in EMU from the start (left, top) of what it is relative
    /// to.
    Offset(Relative, i64),
    /// Aligned within what it is relative to.
    Align(Relative, PosAlign),
}

/// What a position is relative to (`relativeFrom`).
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum Relative {
    /// The page's margins: the area the body's text is set in.
    Margin,
    /// The page's edges.
    Page,
    /// The paragraph that anchors it (down the page only).
    Paragraph,
    /// The line that anchors it (down the page only).
    Line,
    /// The column it stands in, or the table cell (across the page only).
    Column,
    /// The margin on the inside of the page Word sets it on: the left
    /// margin of a right-hand page and the right margin of a left-hand
    /// one, where margins mirror (across the page only).
    InsideMargin,
    /// The margin on the outside of the page Word sets it on: the right
    /// margin of a right-hand page and the left margin of a left-hand
    /// one, where margins mirror (across the page only).
    OutsideMargin,
}

impl Relative {
    fn as_str(self) -> &'static str {
        match self {
            Relative::Margin => "margin",
            Relative::Page => "page",
            Relative::Paragraph => "paragraph",
            Relative::Line => "line",
            Relative::Column => "column",
            Relative::InsideMargin => "insideMargin",
            Relative::OutsideMargin => "outsideMargin",
        }
    }
}

/// An alignment within what a position is relative to (`wp:align`).
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum PosAlign {
    /// The left side (across the page).
    Left,
    /// The right side (across the page).
    Right,
    /// The centre.
    Center,
    /// The inside: the left of a right-hand page and the right of a
    /// left-hand one, where margins mirror (across the page).
    Inside,
    /// The outside (across the page).
    Outside,
    /// The top (down the page).
    Top,
    /// The bottom (down the page).
    Bottom,
}

impl PosAlign {
    fn as_str(self) -> &'static str {
        match self {
            PosAlign::Left => "left",
            PosAlign::Right => "right",
            PosAlign::Center => "center",
            PosAlign::Inside => "inside",
            PosAlign::Outside => "outside",
            PosAlign::Top => "top",
            PosAlign::Bottom => "bottom",
        }
    }
}

/// How text wraps around an anchored drawing.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum Wrap {
    /// None: it stands in the line as a letter does (`wp:inline`), wherever
    /// its position would set it.
    Inline,
    /// Above and below it, none beside it (`wp:wrapTopAndBottom`).
    TopAndBottom,
    /// Beside its box (`wp:wrapSquare`), on the sides given.
    Square(WrapText),
    /// Behind the text, which takes no notice of it (`wp:wrapNone` with
    /// `behindDoc`): a block's backdrop (SPEC §5.3).
    Behind,
    /// In front of the text, which takes no notice of it (`wp:wrapNone`):
    /// a rounded block's tab over the top of its text box (#1630).
    Front,
}

/// The sides text takes beside a drawing wrapped square (`wrapText`).
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum WrapText {
    /// Both sides.
    Both,
    /// The left side only.
    Left,
    /// The right side only.
    Right,
    /// The wider side.
    Largest,
}

impl WrapText {
    fn as_str(self) -> &'static str {
        match self {
            WrapText::Both => "bothSides",
            WrapText::Left => "left",
            WrapText::Right => "right",
            WrapText::Largest => "largest",
        }
    }
}

/// The distances an anchored drawing keeps from the text, in EMU.
#[derive(Debug, Copy, Clone, Default, PartialEq, Eq, Hash)]
pub struct Distance {
    /// Above it.
    pub top: i64,
    /// Below it.
    pub bottom: i64,
    /// On its left.
    pub left: i64,
    /// On its right.
    pub right: i64,
}

/// The frame of an anchored drawing: everything [`write_anchor`] writes
/// but the graphic.
#[derive(Debug, Clone, Copy)]
pub struct Frame<'a> {
    /// Its width in EMU.
    pub width: i64,
    /// Its height in EMU.
    pub height: i64,
    /// Where it stands across the page.
    pub horizontal: Position,
    /// Where it stands down the page.
    pub vertical: Position,
    /// How the text wraps around it.
    pub wrap: Wrap,
    /// The distance it keeps from the text.
    pub distance: Distance,
    /// Its name.
    pub name: &'a str,
    /// Its description.
    pub alt: &'a str,
    /// Whether Word may let it overlap other drawings (`allowOverlap`).
    pub overlap: bool,
    /// The relationship of the address that a click on it opens.
    pub link: Option<&'a RelId>,
}

impl Anchored {
    /// Its frame.
    pub fn frame(&self) -> Frame<'_> {
        Frame {
            width: self.width,
            height: self.height,
            horizontal: self.horizontal,
            vertical: self.vertical,
            wrap: self.wrap,
            distance: self.distance,
            name: &self.name,
            alt: &self.alt,
            overlap: self.overlap,
            link: None,
        }
    }
}

/// Writes `wp:anchor` with the frame, its `docPr` numbered `id` (from 1,
/// in document order, shared with inline pictures) and its graphic
/// (`a:graphic`) written by `graphic`. The caller writes the `w:drawing`
/// around it.
pub fn write_anchor(
    w: &mut XmlWriter,
    frame: &Frame<'_>,
    id: u32,
    graphic: impl FnOnce(&mut XmlWriter),
) {
    let dist = |d: i64| d.max(0).to_string();
    let (top, bottom, left, right) = (
        dist(frame.distance.top),
        dist(frame.distance.bottom),
        dist(frame.distance.left),
        dist(frame.distance.right),
    );
    let cx = frame.width.max(0).to_string();
    let cy = frame.height.max(0).to_string();
    if frame.wrap == Wrap::Inline {
        let sides = [
            ("distT", "0"),
            ("distB", "0"),
            ("distL", "0"),
            ("distR", "0"),
        ];
        w.start("wp:inline", &sides);
        w.empty("wp:extent", &[("cx", &cx), ("cy", &cy)]);
        write_doc_props(w, (id, frame.name, frame.alt), frame.link);
        w.empty("wp:cNvGraphicFramePr", &[]);
        graphic(w);
        w.end("wp:inline");
        return;
    }
    // Later drawings stand above earlier ones, as Word numbers them.
    let height = (251_658_240u32.saturating_add(id)).to_string();
    w.start(
        "wp:anchor",
        &[
            ("distT", &top),
            ("distB", &bottom),
            ("distL", &left),
            ("distR", &right),
            ("simplePos", "0"),
            ("relativeHeight", &height),
            (
                "behindDoc",
                if frame.wrap == Wrap::Behind { "1" } else { "0" },
            ),
            ("locked", "0"),
            ("layoutInCell", "1"),
            ("allowOverlap", if frame.overlap { "1" } else { "0" }),
        ],
    );
    w.empty("wp:simplePos", &[("x", "0"), ("y", "0")]);
    write_position(w, "wp:positionH", frame.horizontal);
    write_position(w, "wp:positionV", frame.vertical);
    w.empty("wp:extent", &[("cx", &cx), ("cy", &cy)]);
    w.empty(
        "wp:effectExtent",
        &[("l", "0"), ("t", "0"), ("r", "0"), ("b", "0")],
    );
    match frame.wrap {
        Wrap::Inline | Wrap::TopAndBottom => w.empty("wp:wrapTopAndBottom", &[]),
        Wrap::Square(text) => w.empty("wp:wrapSquare", &[("wrapText", text.as_str())]),
        Wrap::Behind | Wrap::Front => w.empty("wp:wrapNone", &[]),
    }
    write_doc_props(w, (id, frame.name, frame.alt), frame.link);
    w.empty("wp:cNvGraphicFramePr", &[]);
    graphic(w);
    w.end("wp:anchor");
}

/// Writes a drawing's `wp:docPr`: its number, name and description, and the
/// relationship of the address that a click on it opens.
fn write_doc_props(w: &mut XmlWriter, (id, name, alt): (u32, &str, &str), link: Option<&RelId>) {
    let id = id.to_string();
    let named = [("id", id.as_str()), ("name", name), ("descr", alt)];
    match link {
        Some(link) => {
            w.start("wp:docPr", &named);
            w.empty("a:hlinkClick", &[("r:id", link.as_str())]);
            w.end("wp:docPr");
        }
        None => w.empty("wp:docPr", &named),
    }
}

fn write_position(w: &mut XmlWriter, name: &str, position: Position) {
    let (relative, value) = match position {
        Position::Offset(relative, offset) => (relative, Err(offset)),
        Position::Align(relative, align) => (relative, Ok(align)),
    };
    w.start(name, &[("relativeFrom", relative.as_str())]);
    match value {
        Ok(align) => w.text_element("wp:align", &[], align.as_str()),
        Err(offset) => w.text_element("wp:posOffset", &[], &offset.to_string()),
    }
    w.end(name);
}

/// Writes an inline picture: `w:drawing` with `wp:inline`, its `docPr`
/// numbered `id` (from 1, in document order), its image named by `blip`.
pub(crate) fn write_inline_picture(
    w: &mut XmlWriter,
    picture: &Picture,
    format: Option<&crate::docx::RunFormat>,
    (id, link): (u32, Option<&RelId>),
    blip: impl FnOnce(&mut XmlWriter),
) {
    w.start("w:r", &[]);
    if let Some(format) = format {
        format.write(w, None);
    }
    write_inline_picture_drawing(w, picture, (id, link), blip);
    w.end("w:r");
}

/// Writes an inline picture's `w:drawing`, without the run around it.
fn write_inline_picture_drawing(
    w: &mut XmlWriter,
    picture: &Picture,
    (id, link): (u32, Option<&RelId>),
    blip: impl FnOnce(&mut XmlWriter),
) {
    let name = format!("Picture {id}");
    let cx = picture.width.max(0).to_string();
    let cy = picture.height.max(0).to_string();
    w.start("w:drawing", &[]);
    w.start(
        "wp:inline",
        &[
            ("distT", "0"),
            ("distB", "0"),
            ("distL", "0"),
            ("distR", "0"),
        ],
    );
    w.empty("wp:extent", &[("cx", &cx), ("cy", &cy)]);
    w.empty(
        "wp:effectExtent",
        &[("l", "0"), ("t", "0"), ("r", "0"), ("b", "0")],
    );
    write_doc_props(w, (id, &name, &picture.alt), link);
    w.start("wp:cNvGraphicFramePr", &[]);
    w.empty("a:graphicFrameLocks", &[("noChangeAspect", "1")]);
    w.end("wp:cNvGraphicFramePr");
    write_picture_graphic(w, picture, &id.to_string(), &name, blip);
    w.end("wp:inline");
    w.end("w:drawing");
}

/// Writes a picture's `a:graphic`: `pic:pic` at the picture's size, its
/// image named by `blip`.
pub fn write_picture_graphic(
    w: &mut XmlWriter,
    picture: &Picture,
    id: &str,
    name: &str,
    blip: impl FnOnce(&mut XmlWriter),
) {
    let cx = picture.width.max(0).to_string();
    let cy = picture.height.max(0).to_string();
    w.start("a:graphic", &[]);
    w.start("a:graphicData", &[("uri", ns::PICTURE)]);
    w.start("pic:pic", &[]);
    w.start("pic:nvPicPr", &[]);
    w.empty(
        "pic:cNvPr",
        &[("id", id), ("name", name), ("descr", &picture.alt)],
    );
    w.empty("pic:cNvPicPr", &[]);
    w.end("pic:nvPicPr");
    w.start("pic:blipFill", &[]);
    blip(w);
    crate::content::write_src_rect(w, picture.clip.as_ref());
    w.start("a:stretch", &[]);
    w.empty("a:fillRect", &[]);
    w.end("a:stretch");
    w.end("pic:blipFill");
    w.start("pic:spPr", &[]);
    w.start("a:xfrm", &[]);
    w.empty("a:off", &[("x", "0"), ("y", "0")]);
    w.empty("a:ext", &[("cx", &cx), ("cy", &cy)]);
    w.end("a:xfrm");
    crate::content::write_picture_geometry(
        w,
        picture.width.max(0),
        picture.height.max(0),
        picture.clip.as_ref(),
    );
    w.end("pic:spPr");
    w.end("pic:pic");
    w.end("a:graphicData");
    w.end("a:graphic");
}

/// Writes a text box's `a:graphic`: a Word shape (`wps:wsp`) `width` by
/// `height` EMU that grows to fit its content, written by `content` inside
/// `w:txbxContent`. It has no fill, outline or inner margins unless `look`
/// gives it a frame: filled, outlined inside its edges, its corners
/// rounded, and its text inset by the frame's margins.
pub fn write_framed_text_box_graphic(
    w: &mut XmlWriter,
    width: i64,
    height: i64,
    look: Option<&BoxLook>,
    content: impl FnOnce(&mut XmlWriter),
) {
    let cx = width.max(0).to_string();
    let cy = height.max(0).to_string();
    w.start("a:graphic", &[]);
    w.start("a:graphicData", &[("uri", WORD_SHAPE)]);
    w.start("wps:wsp", &[]);
    w.empty("wps:cNvSpPr", &[("txBox", "1")]);
    w.start("wps:spPr", &[]);
    w.start("a:xfrm", &[]);
    w.empty("a:off", &[("x", "0"), ("y", "0")]);
    w.empty("a:ext", &[("cx", &cx), ("cy", &cy)]);
    w.end("a:xfrm");
    match look {
        Some(look) => {
            let inset = look.line.as_ref().map_or(0, |l| l.width.max(0) / 2);
            shapes::write_text_box_geometry(w, width, height, look.radii, inset);
            shapes::write_fill(w, look.fill);
            match &look.line {
                Some(line) => shapes::write_plain_line(w, line),
                None => shapes::write_no_line(w),
            }
        }
        None => {
            w.start("a:prstGeom", &[("prst", "rect")]);
            w.empty("a:avLst", &[]);
            w.end("a:prstGeom");
            w.empty("a:noFill", &[]);
            shapes::write_no_line(w);
        }
    }
    w.end("wps:spPr");
    w.start("wps:txbx", &[]);
    w.start("w:txbxContent", &[]);
    content(w);
    w.end("w:txbxContent");
    w.end("wps:txbx");
    let [l, t, r, b] = look.map_or([0; 4], |look| look.insets.map(|v| v.max(0)));
    let (l, t, r, b) = (l.to_string(), t.to_string(), r.to_string(), b.to_string());
    w.start(
        "wps:bodyPr",
        &[
            ("rot", "0"),
            ("vert", "horz"),
            ("wrap", "square"),
            ("lIns", &l),
            ("tIns", &t),
            ("rIns", &r),
            ("bIns", &b),
            ("anchor", "t"),
            ("anchorCtr", "0"),
        ],
    );
    w.empty("a:spAutoFit", &[]);
    w.end("wps:bodyPr");
    w.end("wps:wsp");
    w.end("a:graphicData");
    w.end("a:graphic");
}

/// What writing a drawing adds to the package: its images, the
/// provenance log, and the numbers of drawings.
pub(crate) struct Parts<'a> {
    pub pkg: &'a mut Package,
    /// The part the drawing is in.
    pub part: PartId,
    /// The part's name, for the provenance log.
    pub part_name: &'a str,
    pub media: &'a mut Media,
    pub log: &'a mut ProvenanceLog,
    /// The paragraph of the part the drawing is anchored in.
    pub paragraph: u32,
    /// The last drawing's number.
    pub drawing_id: &'a mut u32,
}

impl Parts<'_> {
    fn next_id(&mut self) -> u32 {
        *self.drawing_id += 1;
        *self.drawing_id
    }

    /// Relates the part to the address that a click on a picture opens.
    fn link(&mut self, picture: &Picture) -> Option<RelId> {
        let address = picture.link.as_ref()?;
        Some(
            self.pkg
                .relate_external(self.part, crate::opc::rel_type::HYPERLINK, address),
        )
    }

    /// Writes an inline picture and logs it.
    pub(crate) fn inline_picture(
        &mut self,
        w: &mut XmlWriter,
        picture: &Picture,
        format: Option<&crate::docx::RunFormat>,
    ) -> Result<(), Error> {
        let id = self.next_id();
        let ids = self
            .media
            .add(self.pkg, &picture.image)?
            .relate(self.pkg, self.part);
        let link = self.link(picture);
        write_inline_picture(w, picture, format, (id, link.as_ref()), |w| {
            write_blip(w, &ids);
        });
        self.picture_logged(picture);
        Ok(())
    }

    /// Writes a drawing in the line as a Word group, its picture the
    /// fallback, and logs its shapes, labels and picture.
    pub(crate) fn inline_drawing(
        &mut self,
        w: &mut XmlWriter,
        drawing: &InlineDrawing,
    ) -> Result<(), Error> {
        let id = self.next_id();
        let ids = self
            .media
            .add(self.pkg, &drawing.fallback.image)?
            .relate(self.pkg, self.part);
        let link = self.link(&drawing.fallback);
        let shapes = &drawing.drawing;
        // Taller where Word needs room above or below; a line is as wide as
        // the drawing.
        let [_, top, _, bottom] = shapes::word_reach(shapes);
        let (cx, cy) = (
            shapes.width.max(0).to_string(),
            (shapes.height.max(0) + top + bottom).to_string(),
        );
        w.start("w:r", &[]);
        drawing.format(bottom).write(w, None);
        w.start("mc:AlternateContent", &[]);
        w.start(
            "mc:Choice",
            &[("xmlns:wpg", shapes::WORD_GROUP), ("Requires", "wpg")],
        );
        w.start("w:drawing", &[]);
        w.start(
            "wp:inline",
            &[
                ("distT", "0"),
                ("distB", "0"),
                ("distL", "0"),
                ("distR", "0"),
            ],
        );
        w.empty("wp:extent", &[("cx", &cx), ("cy", &cy)]);
        w.empty(
            "wp:effectExtent",
            &[("l", "0"), ("t", "0"), ("r", "0"), ("b", "0")],
        );
        write_doc_props(w, (id, &shapes.name, &shapes.alt), link.as_ref());
        w.empty("wp:cNvGraphicFramePr", &[]);
        shapes::write_word_graphic(
            w,
            shapes,
            [0, top, 0, bottom],
            &mut WordHost { parts: self },
        );
        w.end("wp:inline");
        w.end("w:drawing");
        w.end("mc:Choice");
        w.start("mc:Fallback", &[]);
        write_inline_picture_drawing(w, &drawing.fallback, (id, link.as_ref()), |w| {
            write_blip(w, &ids);
        });
        w.end("mc:Fallback");
        w.end("mc:AlternateContent");
        w.end("w:r");
        self.picture_logged(&drawing.fallback);
        Ok(())
    }

    /// Logs a run of text of the paragraph being written.
    pub(crate) fn run_logged(&mut self, text: String, provenance: ProvenanceId) {
        self.log.record(
            self.part_name,
            self.paragraph,
            Emitted::Run(text),
            provenance,
        );
    }

    fn picture_logged(&mut self, picture: &Picture) {
        self.log.record(
            self.part_name,
            self.paragraph,
            Emitted::Picture {
                alt: picture.alt.clone(),
            },
            picture.provenance,
        );
    }
}

/// Writes an anchored drawing as a run: a picture as `w:drawing`, a text
/// box inside `mc:AlternateContent` as Word writes its shapes, for readers
/// that know them. The provenance of what it holds is logged under the
/// paragraph that anchors it.
pub(crate) fn write_anchored(
    w: &mut XmlWriter,
    anchored: &Anchored,
    parts: &mut Parts<'_>,
) -> Result<(), Error> {
    let id = parts.next_id();
    let frame = anchored.frame();
    match &anchored.content {
        Floated::Picture(picture) => {
            let ids = parts
                .media
                .add(parts.pkg, &picture.image)?
                .relate(parts.pkg, parts.part);
            w.start("w:r", &[]);
            w.start("w:drawing", &[]);
            let name = id.to_string();
            let link = parts.link(picture);
            let frame = Frame {
                link: link.as_ref(),
                ..frame
            };
            write_anchor(w, &frame, id, |w| {
                write_picture_graphic(w, picture, &name, frame.name, |w| write_blip(w, &ids))
            });
            w.end("w:drawing");
            w.end("w:r");
            parts.picture_logged(picture);
        }
        Floated::Drawing(drawing) => {
            let ids = parts
                .media
                .add(parts.pkg, &drawing.fallback.image)?
                .relate(parts.pkg, parts.part);
            w.start("w:r", &[]);
            w.start("mc:AlternateContent", &[]);
            // A label alone is a text box and no group, which LibreOffice
            // sets in the page's corner in a header.
            // One centred in its box is not alone, as its box is written
            // wider than it (`shapes::label_box`).
            let alone = matches!(
                drawing.drawing.items.as_slice(),
                [shapes::Item::Label(label)]
                    if label.wraps || label.align == shapes::TextAlign::Start
            );
            match alone {
                true => w.start("mc:Choice", &[("Requires", "wps")]),
                false => w.start(
                    "mc:Choice",
                    &[("xmlns:wpg", shapes::WORD_GROUP), ("Requires", "wpg")],
                ),
            }
            w.start("w:drawing", &[]);
            // Where it is placed from a side, it reaches past its place as
            // far as Word needs room.
            let link = parts.link(&drawing.fallback);
            let frame = Frame {
                link: link.as_ref(),
                ..frame
            };
            let mut placed = frame;
            let mut reach = shapes::word_reach(&drawing.drawing);
            if let Position::Offset(_, at) = &mut placed.horizontal {
                *at -= reach[0];
                placed.width += reach[0] + reach[2];
            } else {
                (reach[0], reach[2]) = (0, 0);
            }
            if let Position::Offset(_, at) = &mut placed.vertical {
                *at -= reach[1];
                placed.height += reach[1] + reach[3];
            } else {
                (reach[1], reach[3]) = (0, 0);
            }
            // The text around it stays where it is.
            let distance = &mut placed.distance;
            distance.left = (distance.left - reach[0]).max(0);
            distance.top = (distance.top - reach[1]).max(0);
            distance.right = (distance.right - reach[2]).max(0);
            distance.bottom = (distance.bottom - reach[3]).max(0);
            write_anchor(w, &placed, id, |w| {
                let mut host = WordHost { parts };
                match alone {
                    true => shapes::write_word_shape(w, &drawing.drawing, &mut host),
                    false => shapes::write_word_graphic(w, &drawing.drawing, reach, &mut host),
                }
            });
            w.end("w:drawing");
            w.end("mc:Choice");
            w.start("mc:Fallback", &[]);
            w.start("w:drawing", &[]);
            let name = id.to_string();
            write_anchor(w, &frame, id, |w| {
                write_picture_graphic(w, &drawing.fallback, &name, frame.name, |w| {
                    write_blip(w, &ids)
                })
            });
            w.end("w:drawing");
            w.end("mc:Fallback");
            w.end("mc:AlternateContent");
            w.end("w:r");
            parts.picture_logged(&drawing.fallback);
        }
        Floated::TextBox(blocks) => {
            let mut written = Ok(());
            w.start("w:r", &[]);
            w.start("mc:AlternateContent", &[]);
            w.start("mc:Choice", &[("Requires", "wps")]);
            w.start("w:drawing", &[]);
            write_anchor(w, &frame, id, |w| {
                let look = anchored.look.as_deref();
                write_framed_text_box_graphic(w, anchored.width, anchored.height, look, |w| {
                    for block in blocks {
                        if written.is_ok() {
                            written = write_boxed_block(w, block, parts);
                        }
                    }
                    // A text box ends with a paragraph, as every story does:
                    // after a table, one as low as Word sets one.
                    if written.is_ok() && !matches!(blocks.last(), Some(Block::Paragraph(_))) {
                        let mut last = Paragraph::default();
                        last.format.page_break_before = Some(false);
                        last.format.keep_next = Some(false);
                        last.format.keep_lines = Some(false);
                        last.format.line_exact = Some(20);
                        last.format.space_before = Some(0);
                        last.format.space_after = Some(0);
                        written = write_boxed_paragraph(w, &last, parts);
                    }
                })
            });
            written?;
            w.end("w:drawing");
            w.end("mc:Choice");
            w.end("mc:AlternateContent");
            w.end("w:r");
        }
    }
    Ok(())
}

/// Writes a block of a text box: a paragraph, or a table and the blocks
/// of its cells.
fn write_boxed_block(w: &mut XmlWriter, block: &Block, parts: &mut Parts<'_>) -> Result<(), Error> {
    match block {
        Block::Paragraph(paragraph) => write_boxed_paragraph(w, paragraph, parts),
        Block::Table(table) => table.write(w, &mut |w, block| write_boxed_block(w, block, parts)),
    }
}

/// Writes a paragraph of a text box: its runs, fields and inline
/// pictures. An anchored drawing in it is left out, since Word anchors
/// none in a text box.
fn write_boxed_paragraph(
    w: &mut XmlWriter,
    paragraph: &Paragraph,
    parts: &mut Parts<'_>,
) -> Result<(), Error> {
    w.start("w:p", &[]);
    write_paragraph_props(w, paragraph);
    let alone = super::body::alone_on_lines(&paragraph.content);
    for (at, inline) in paragraph.content.iter().enumerate() {
        match inline {
            Inline::Run(run) => {
                write_run(w, &run.text, &run.format);
                parts.run_logged(run.text.clone(), run.provenance);
            }
            Inline::Field(field) => {
                write_field(w, &field.instruction, &field.result, &field.format);
                parts.run_logged(field.result.clone(), field.provenance);
            }
            Inline::Mark(mark) => super::fields::write_mark(w, mark),
            Inline::Picture(picture) => parts.inline_picture(w, picture, None)?,
            Inline::FormattedPicture(picture, format) => {
                parts.inline_picture(w, picture, Some(format))?
            }
            // Word nests no text box in another, and a drawing's labels
            // are text boxes: in a text box, a drawing is its picture.
            Inline::Drawing(drawing) => {
                parts.inline_picture(w, &drawing.fallback, Some(&drawing.format(0)))?
            }
            // Word takes no footnote in a text box: the mark is its text.
            Inline::Note(mark) => {
                write_run(w, &mark.text, &mark.format);
                parts.run_logged(mark.text.clone(), mark.provenance);
            }
            Inline::Math(math) => {
                if alone.contains(&at) {
                    super::body::write_beside(w, math);
                }
                if let Some(text) = super::body::write_math(w, math) {
                    parts.run_logged(text, math.provenance);
                }
            }
            Inline::PositionTab(tab) => tab.write(w),
            Inline::ClearBreak => super::body::write_clear_break(w),
            Inline::Anchored(_) => {}
        }
    }
    w.end("w:p");
    Ok(())
}

/// What a Word group of shapes asks of its part: ids, the provenance log,
/// and its labels written as text boxes' paragraphs.
struct WordHost<'p, 'a> {
    parts: &'p mut Parts<'a>,
}

impl shapes::Host for WordHost<'_, '_> {
    fn next_id(&mut self) -> u32 {
        self.parts.next_id()
    }

    fn shape(&mut self, name: &str, provenance: ProvenanceId) {
        self.parts.log.record(
            self.parts.part_name,
            self.parts.paragraph,
            Emitted::Shape {
                name: name.to_owned(),
            },
            provenance,
        );
    }

    fn label(
        &mut self,
        w: &mut XmlWriter,
        label: &shapes::Label,
        _fallback: bool,
        align: shapes::TextAlign,
    ) {
        let mut paragraph = label_paragraph(label);
        // Lines as tall as their text, which its box holds: at the
        // document's own line height, which may be taller, Word would not
        // show them.
        let line = if label.wraps { label.line / 635 } else { 0 };
        let line = u32::try_from(line).unwrap_or(0).max(20);
        paragraph.format.line = Some(LineHeight::AtLeast(line));
        paragraph.format.align = match align {
            // Of a text on several lines, said: the document's own style may
            // justify them.
            shapes::TextAlign::Start => label.wraps.then_some(super::styles::Align::Start),
            shapes::TextAlign::Center => Some(super::styles::Align::Center),
            shapes::TextAlign::End => Some(super::styles::Align::End),
        };
        // Its line exactly as tall as puts its baseline where Folio has it,
        // so that neither the document's taller line nor a font Word sets
        // lower moves it. A label that is not centred itself is a shape's
        // own text, which Word centres in the shape.
        let own = align == shapes::TextAlign::Center && label.align != align;
        let line = match own {
            true => label.word_line(),
            false => label.room(shapes::Flavour::Word).map(|room| room.line),
        };
        paragraph.format.line_exact = line
            .and_then(|line| u32::try_from(line).ok())
            .filter(|line| *line > 0);
        // A label's paragraph holds runs and formulas only, which cannot
        // fail to write.
        let _ = write_boxed_paragraph(w, &paragraph, self.parts);
    }
}

/// A label's text as a paragraph of a text box: its runs and formulas in
/// their looks, without space around it.
fn label_paragraph(label: &shapes::Label) -> Paragraph {
    use super::body::{MathRun, Run};
    use super::styles::{Color, FontRef, RunFormat, VertAlign};
    let mut paragraph = Paragraph::default();
    paragraph.format.space_before = Some(0);
    paragraph.format.space_after = Some(0);
    // As tall as its text, not as the document's lines, below whose foot a
    // smaller label would stand.
    paragraph.format.line = Some(LineHeight::AtLeast(20));
    let format = |look: &shapes::Look, font: bool| RunFormat {
        font: font.then(|| FontRef::Family(look.font.clone())),
        // In half-points.
        size: Some(look.size.div_ceil(50)),
        color: Some(Color::Rgb(look.color)),
        bold: font.then_some(look.bold),
        italic: font.then_some(look.italic),
        caps: (font && look.caps).then_some(true),
        // To twentieths of a point.
        tracking: (font && look.spacing != 0)
            .then_some((f64::from(look.spacing) / 5.0).round() as i32),
        vert: match look.baseline {
            0 => None,
            1.. => Some(VertAlign::Superscript),
            _ => Some(VertAlign::Subscript),
        },
        ..RunFormat::default()
    };
    for piece in &label.pieces {
        paragraph.content.push(match piece {
            shapes::Piece::Run {
                text,
                look,
                provenance,
            } => Inline::Run(Run {
                text: text.clone(),
                format: format(look, true),
                provenance: *provenance,
            }),
            shapes::Piece::Math { math, look, .. } => Inline::Math(MathRun {
                format: format(look, false),
                ..MathRun::new(math.clone())
            }),
        });
    }
    paragraph
}
