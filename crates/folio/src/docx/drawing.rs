//! Pictures (SPEC §9.4, §11.2): images in the line, and the boxes of
//! Folio's layout drawn as pictures (drawings, display formulas, and an
//! element whose mapping falls back to a picture), each an SVG drawing
//! with a PNG fallback; and floats (SPEC §7.5, §7.7): where layout placed
//! each, so that it is anchored there as a text box of its paragraphs.

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};

use folio_component::{
    Abs, Fragment, FragmentItem, ImageBox, ImageFormat, Location, Orientation, Point, Size,
};
use folio_core::db::{Build, Db};
use folio_core::text::TextImage;

use crate::pptx::vector;
use folio_ooxml::content::{EMU_PER_PT, Picture};
use folio_ooxml::media::Image;
use folio_ooxml::provenance::ProvenanceId;

/// EMU of a length in points.
fn emu(pt: f64) -> i64 {
    (pt * EMU_PER_PT as f64).round() as i64
}

/// What exports boxes and images as pictures, in the build's fonts.
pub(super) struct Render<'a> {
    pub(super) db: &'a dyn Db,
    pub(super) build: Build<'a>,
    fonts: &'a folio_core::fonts::Fonts,
    faces: Vec<OnceCell<Option<folio_fonts::Font>>>,
    svg: OnceCell<Option<std::sync::Arc<folio_render::fontdb::Database>>>,
    outlines: folio_render::Outlines,
    /// The boxes exported as pictures, in order, for the leak check
    /// (SPEC §6.4).
    pub(super) exported: Vec<Fragment>,
    /// The floats of the body.
    pub(super) floats: Floats,
    /// Whether layout sets each float of the build out of the flow, `None`
    /// for one it places nowhere, as [`out_of_flow`] finds it in one walk.
    placed_out: std::cell::RefCell<HashMap<Location, Option<bool>>>,
    /// The lines of their own paragraphs the build's `wrap` floats are level
    /// with ([`Render::beside`]).
    beside: OnceCell<HashMap<Location, folio_core::layout::BesideLine>>,
    /// The answer spaces (SPEC §6.3), each by its first draft, the first
    /// draft of the Word table cell or text box it is in (0 for the body)
    /// and its provenance, which the text before it in that cell keeps
    /// with (#1072).
    pub(super) answers: Vec<(usize, usize, ProvenanceId)>,
    /// The first draft of each Word table cell or text box being written,
    /// outermost first.
    pub(super) cells: Vec<usize>,
    /// The drafts of the spaces `hidden` keeps, which stand between text
    /// and its answer space without parting them.
    pub(super) hidden: HashSet<usize>,
}

impl<'a> Render<'a> {
    pub(super) fn new(db: &'a dyn Db, build: Build<'a>) -> Self {
        let fonts = folio_core::fonts::fonts(db, build.project(db));
        db.layout_cache().exporting();
        Self {
            db,
            build,
            fonts,
            faces: (0..fonts.faces().len()).map(|_| OnceCell::new()).collect(),
            svg: OnceCell::new(),
            outlines: folio_render::Outlines::default(),
            exported: Vec::new(),
            floats: Floats::default(),
            placed_out: Default::default(),
            beside: OnceCell::new(),
            answers: Vec::new(),
            cells: Vec::new(),
            hidden: HashSet::new(),
        }
    }

    /// The line of its own paragraph that layout sets the `wrap` float
    /// `location` level with (SPEC §7.7), where it stands beside one.
    pub(super) fn beside(&self, location: Location) -> Option<&folio_core::layout::BesideLine> {
        let lines = self.beside.get_or_init(|| {
            let settled = folio_core::pipeline::settle(self.db, self.build).clone();
            let pass = self.build.pass_of(self.db, settled);
            let pages = folio_core::layout::pages(self.db, pass).as_ref();
            pages
                .iter()
                .flat_map(|pages| pages.pages.iter())
                .flat_map(|page| page.beside.iter())
                .map(|line| (line.location, line.clone()))
                .collect()
        });
        lines.get(&location)
    }

    /// A box as an SVG drawing with a PNG fallback, and its description,
    /// through the world's export cache ([`crate::pptx::export_box`]).
    pub(super) fn svg_of(&mut self, fragment: &Fragment, alt: Option<&str>) -> Option<Image> {
        // The outlines cache leaves `self` while the fonts are borrowed.
        let mut outlines = std::mem::take(&mut self.outlines);
        let this = &*self;
        let image = crate::pptx::export_box(
            this.db,
            fragment,
            alt,
            &RenderFonts(this),
            &|id| this.face(id).cloned(),
            &mut outlines,
        );
        self.outlines = outlines;
        image
    }

    /// The face of a font id, read the first time it is asked for: the
    /// face exports draw and are keyed by.
    fn face(&self, id: folio_component::FontId) -> Option<&folio_fonts::Font> {
        let index = usize::try_from(id.0).ok()?;
        self.faces
            .get(index)?
            .get_or_init(|| self.fonts.faces().get(index)?.font())
            .as_ref()
    }

    /// A box of Folio's layout as a picture of its size, with its
    /// description.
    pub(super) fn export(
        &mut self,
        fragment: &Fragment,
        alt: &str,
        provenance: ProvenanceId,
    ) -> Option<Picture> {
        let image = self.svg_of(fragment, Some(alt))?;
        self.exported.push(fragment.clone());
        // The drawing scales to the picture's size.
        let size = capped(fragment.size);
        Some(Picture {
            image,
            width: emu(size.width.to_pt()),
            height: emu(size.height.to_pt()),
            alt: alt.to_owned(),
            provenance,
            clip: None,
        })
    }

    /// An image as a picture at the size layout gives it in lines `line`
    /// wide: PNG and upright JPEG as they are, any other (WebP, GIF, SVG,
    /// PDF, a JPEG to turn) as an SVG drawing with a PNG fallback, its SVG
    /// text in the project's fonts as in PDF. `indent` is how much further
    /// in than the others the first line starts. `None` where it cannot be
    /// converted.
    pub(super) fn picture(
        &mut self,
        image: &TextImage,
        line: Abs,
        indent: Abs,
        provenance: ProvenanceId,
    ) -> Option<Picture> {
        let loaded = &image.loaded;
        let bytes = loaded.image.bytes().to_vec();
        let upright = loaded.image.orientation() == Orientation::Normal;
        let crate::office_shapes::OfficePicture { size, clip, .. } =
            crate::office_shapes::picture_clip(image, image_size(image, line, indent));
        // A cropped image is stored whole, at its own shape, which the crop
        // reads in proportions of.
        let whole = match &clip {
            Some(clip) if clip.crop != [0; 4] => folio_core::layout::image_view(image, size).1,
            _ => size,
        };
        let stored = match loaded.image.format() {
            ImageFormat::Png => Image::Png(bytes),
            ImageFormat::Jpeg if upright => Image::Jpeg(bytes),
            _ => {
                let mut fragment = Fragment::new(whole);
                fragment.items.push((
                    Point::zero(),
                    FragmentItem::Image(ImageBox::new(
                        whole,
                        loaded.image.clone(),
                        Location::DETACHED,
                    )),
                ));
                let exported = self.svg_of(&fragment, None)?;
                vector(exported, &loaded.image)
            }
        };
        Some(Picture {
            image: stored,
            width: emu(size.width.to_pt()),
            height: emu(size.height.to_pt()),
            alt: image.alt.as_deref().unwrap_or("").to_owned(),
            provenance,
            clip,
        })
    }
}

/// The largest side Word gives a picture: 22 inches, its largest page.
const MAX_SIDE: f64 = 1_584.0;

/// A size narrowed to at most [`MAX_SIDE`] on each side, its proportions
/// kept.
fn capped(size: Size) -> Size {
    let (width, height) = (size.width.to_pt(), size.height.to_pt());
    let scale = [width, height]
        .into_iter()
        .filter(|side| *side > MAX_SIDE)
        .map(|side| MAX_SIDE / side)
        .fold(1.0, f64::min);
    Size::new(size.width * scale, size.height * scale)
}

/// The size of an image's box in lines `line` wide, the first of which
/// starts `indent` further in, as layout sizes it
/// (`folio_core::layout::image_size`, its `aspect-ratio` included). A side
/// longer than Word's largest page narrows both in proportion.
fn image_size(image: &TextImage, line: Abs, indent: Abs) -> Size {
    let line = line.max(Abs::zero());
    capped(folio_core::layout::image_size(image, line, indent))
}

/// The fonts of a [`Render`], as `folio-render` reads them.
struct RenderFonts<'r, 'a>(&'r Render<'a>);

impl folio_render::Fonts for RenderFonts<'_, '_> {
    fn font(&self, id: folio_component::FontId) -> Option<folio_render::FontBytes<'_>> {
        let font = self.0.face(id)?;
        Some(folio_render::FontBytes {
            data: font.data(),
            index: font.index(),
        })
    }

    fn svg_fonts(&self) -> Option<std::sync::Arc<folio_render::fontdb::Database>> {
        self.0
            .svg
            .get_or_init(|| {
                let fonts = crate::pipeline::build_svg_fonts(self.0.db, self.0.build);
                (!fonts.is_empty()).then(|| fonts.database())
            })
            .clone()
    }
}

/// The box of each wanted location in a build's pages, as a fragment of
/// its own size: the innermost fragment of the first page that shows it,
/// such as a display formula's own box rather than its block's, or an
/// image's box. A box that layout cuts at page breaks is its slices on
/// the pages that follow one another, one below the other. What layout
/// repeats as an artifact, such as a table's header rows, is not a slice.
pub(super) fn boxes(
    pages: &folio_core::layout::Pages,
    wanted: &HashSet<Location>,
) -> HashMap<Location, Fragment> {
    /// The innermost box of each location on one page, with its depth.
    type Found = HashMap<Location, (usize, Fragment)>;
    fn walk(fragment: &Fragment, depth: usize, wanted: &HashSet<Location>, out: &mut Found) {
        if fragment.artifact {
            return;
        }
        let found = |out: &mut Found, location: Location, make: &dyn Fn() -> Fragment| {
            if !wanted.contains(&location) {
                return;
            }
            match out.get(&location) {
                // One no deeper does not replace it.
                Some((d, _)) if *d >= depth => {}
                _ => {
                    out.insert(location, (depth, make()));
                }
            }
        };
        found(out, fragment.location(), &|| fragment.clone());
        for (_, item) in &fragment.items {
            match item {
                FragmentItem::Group(group) => walk(group, depth + 1, wanted, out),
                FragmentItem::Image(image) => found(out, image.location, &|| {
                    let mut boxed = Fragment::new(image.size);
                    boxed.items.push((Point::zero(), item.clone()));
                    boxed
                }),
                _ => {}
            }
        }
    }
    // The slices of each location so far, and the page of the last.
    let mut slices: HashMap<Location, (usize, Vec<Fragment>)> = HashMap::new();
    for (page, laid) in pages.pages.iter().enumerate() {
        let mut found = Found::new();
        walk(&laid.fragment, 0, wanted, &mut found);
        for (location, (_, fragment)) in found {
            match slices.get_mut(&location) {
                None => {
                    slices.insert(location, (page, vec![fragment]));
                }
                // The box goes on from the page before.
                Some((last, cut)) if *last + 1 == page => {
                    *last = page;
                    cut.push(fragment);
                }
                Some(_) => {}
            }
        }
    }
    slices
        .into_iter()
        .map(|(location, (_, cut))| (location, stacked(cut)))
        .collect()
}

/// The slices of a box, one below the other, as one box as wide as the
/// widest.
fn stacked(mut slices: Vec<Fragment>) -> Fragment {
    if slices.len() == 1 {
        return slices.pop().unwrap_or_else(|| Fragment::new(Size::zero()));
    }
    let width = slices
        .iter()
        .map(|s| s.size.width)
        .fold(Abs::zero(), Abs::max);
    let mut y = Abs::zero();
    let mut items = Vec::with_capacity(slices.len());
    for slice in slices {
        let height = slice.size.height;
        items.push((Point::new(Abs::zero(), y), slice));
        y += height;
    }
    let mut whole = Fragment::new(Size::new(width, y));
    for (at, slice) in items {
        whole.items.push((at, FragmentItem::Group(slice)));
    }
    whole
}

/// A fragment cut to the width its items span, from the start of the
/// first to the end of the last: a display formula without the rest of
/// its line.
pub(super) fn crop_width(fragment: &Fragment) -> Fragment {
    let mut span: Option<(f64, f64)> = None;
    for (at, item) in &fragment.items {
        let width = match item {
            FragmentItem::Group(group) => group.size.width,
            FragmentItem::Text(run) => run.width(),
            FragmentItem::Object(object) => object.size.width,
            FragmentItem::Image(image) => image.size.width,
            // A shape's extent is its path's; its origin is taken.
            _ => Abs::zero(),
        };
        let (from, to) = (at.x.to_pt(), at.x.to_pt() + width.to_pt());
        span = Some(match span {
            Some((a, b)) => (a.min(from), b.max(to)),
            None => (from, to),
        });
    }
    let Some((from, to)) = span else {
        return fragment.clone();
    };
    let from = from.max(0.0);
    let to = to.min(fragment.size.width.to_pt()).max(from);
    let mut cropped = Fragment::new(Size::new(Abs::pt(to - from), fragment.size.height));
    for (at, item) in &fragment.items {
        cropped
            .items
            .push((Point::new(at.x - Abs::pt(from), at.y), item.clone()));
    }
    cropped
}

/// A size that is not empty, for a picture Word can show.
pub(super) fn shown(size: Size) -> bool {
    size.width.to_pt() > 0.0 && size.height.to_pt() > 0.0
}

/// The floats of the body (SPEC §7.5, §7.7, §11.2), as the walk meets
/// them: each the range of drafts its blocks made, which become the
/// paragraphs of a text box anchored at a paragraph of the page where
/// Folio's layout places it.
#[derive(Debug, Default)]
pub(super) struct Floats {
    /// The floats met, in order; none inside another.
    pub(super) list: Vec<Float>,
    /// How many floats are being walked: a float inside one is part of
    /// its content.
    pub(super) open: usize,
    /// The paragraph of the text stage the walk is about to write.
    pub(super) next: Option<usize>,
    /// The paragraph of the text stage each draft of the body's own
    /// paragraphs was made from, by draft.
    pub(super) paragraphs: HashMap<usize, usize>,
    /// The paragraph of the text stage each draft of a float's paragraphs
    /// was made from, by draft.
    pub(super) inside: HashMap<usize, usize>,
    /// How many drafts the body made, once its walk is done: those after
    /// it are its headers' and footers'.
    pub(super) body: Option<usize>,
    /// The tables, by the draft that marks each, with their grids'
    /// instances, that stand in a block kept together (`keep-together`)
    /// before more of it, such as a figure's table before its caption:
    /// Word keeps them with what follows (#1065).
    pub(super) kept: HashMap<usize, Location>,
    /// The blocks layout clears below a `wrap` float that meets them
    /// (SPEC §7.7: headings, code, displays and tables without
    /// `wrap-clear: none`), each by the first draft it writes, in order
    /// (#1066).
    pub(super) clearing: Vec<(usize, Location)>,
}

/// A float the walk met.
#[derive(Debug, Clone)]
pub(super) struct Float {
    pub(super) location: Location,
    pub(super) provenance: ProvenanceId,
    /// Its element's name, the drawing's name.
    pub(super) name: String,
    /// The drafts its blocks made.
    pub(super) drafts: std::ops::Range<usize>,
    pub(super) kind: FloatKind,
    /// The space before and after its block, which the text keeps from it.
    pub(super) space: (Abs, Abs),
    /// Whether it or a block in it has a border, a background or padding
    /// ([`has_frame`]).
    pub(super) framed: bool,
    /// The frame of its text box, for a rounded block's (#1630).
    pub(super) look: Option<Box<folio_ooxml::docx::drawing::BoxLook>>,
}

/// How a float stands on its page.
#[derive(Debug, Copy, Clone, PartialEq)]
pub(super) enum FloatKind {
    /// Out of the flow: at the top or foot of the body, or on a page of
    /// floats (SPEC §7.5).
    Placed,
    /// Beside the text, against a side of the body (SPEC §7.7).
    Wrap {
        side: Side,
        /// Whether text takes both sides (`wrap-sides: both`).
        both: bool,
        /// The gap between it and the text (`wrap-gap`).
        gap: Abs,
        /// Whether it stands level with its anchor's line rather than
        /// with the top of its paragraph (`wrap-align: anchor-line`).
        line: bool,
    },
    /// A rounded block in the flow, in a text box of its own where it
    /// stands, with the text above and below it ([`super::rounded`]).
    /// `lacking` is the width it wants beyond layout's for its one line of
    /// text, to be taken from beside it on the start and end sides `open`, in
    /// the `column` the block stands in, if any.
    Framed {
        lacking: Abs,
        open: (bool, bool),
        column: Option<super::body::InColumn>,
    },
    /// The header of a rounded block, in a text box in front of the
    /// block's at `at` in it, `size` large ([`super::rounded`]).
    Tab { at: Point, size: Size },
}

/// How a float stands, where `block` is one that can leave the flow: a
/// float whose placement makes it one (`auto`, `top`, `bottom`, `page`,
/// `wrap`), not a figure placed `here` or in the margin, nor a margin note.
/// Whether Word gets it out of the flow is [`out_of_flow`]'s to say.
pub(super) fn float_kind(
    cx: &super::Cx<'_>,
    block: &folio_core::text::TextBlock,
) -> Option<FloatKind> {
    if !block.float || super::notes::is_margin_note(block) {
        return None;
    }
    // Content over a space, and what is in it, stays where it is written
    // (`display: overlay`, SPEC §6.3).
    let overlaid = |b: &folio_core::text::TextBlock| {
        matches!(
            b.style.value(cx.props, cx.props.builtin("display")),
            Some(folio_component::Value::Keyword(k)) if k.as_str() == "overlay"
        )
    };
    // Where `block` encloses what is written, those around it alone.
    let mut around = cx
        .enclosing
        .iter()
        .take_while(|b| !std::ptr::eq(**b, block));
    if overlaid(block) || around.any(|b| overlaid(b)) {
        return None;
    }
    FloatKind::of(cx.props, &block.style)
}

/// How a block is written out of the flow, as a text box anchored where
/// layout places it, or `None` where it is written in the flow (#1265):
/// the one rule the walk ([`super::body`]), the anchoring of floats, the
/// placing of notes, the plans of margin notes and the backdrops share.
/// A float ([`float_kind`]) leaves the flow where layout places it beside
/// the text (`wrap`) or out of the flow: at the top or foot of the body,
/// or on a page of floats. A float placed `here` or in the margin, a
/// margin note, a float that layout sets where it stands (`auto` on a page
/// with room for it) and one layout gives no place are written in the
/// flow, so what they hold is written as the body's own is: their notes
/// and backdrops too (#1242). Where it stands (in another float, a note or
/// a table's cell) is the caller's to judge.
pub(super) fn out_of_flow(
    cx: &super::Cx<'_>,
    block: &folio_core::text::TextBlock,
) -> Option<FloatKind> {
    let kind = float_kind(cx, block)?;
    let render = &cx.render;
    // Where layout places each float of the build, found in one walk of
    // the pages the first time one is asked for.
    if render.placed_out.borrow().is_empty() {
        let mut floats = HashSet::new();
        fn collect(block: &folio_core::text::TextBlock, out: &mut HashSet<Location>) {
            if block.float {
                out.insert(block.location);
            }
            for child in &block.children {
                if let folio_core::text::TextFlow::Block(child) = child {
                    collect(child, out);
                }
            }
        }
        collect(&cx.collected.root, &mut floats);
        // The last layout pass of the page-number fixpoint, which lays the
        // build out for measurement (SPEC §2.3).
        let settled = folio_core::pipeline::settle(render.db, render.build).clone();
        let pass = render.build.pass_of(render.db, settled);
        let found = folio_core::layout::pages(render.db, pass)
            .as_ref()
            .map(|pages| places(pages, &floats))
            .unwrap_or_default();
        let mut placed = render.placed_out.borrow_mut();
        for location in floats {
            placed.insert(location, found.get(&location).map(|p| p.out));
        }
    }
    let out = match render
        .placed_out
        .borrow()
        .get(&block.location)
        .copied()
        .flatten()
    {
        // Laid out nowhere: in the flow, as `finish` leaves it.
        None => false,
        Some(out) => kind != FloatKind::Placed || out,
    };
    out.then_some(kind)
}

/// The place in its paragraph's text of the `wrap` float `location`, level
/// with the line it is written in, which [`super::body`] fills with its text
/// box: an anchored drawing without a size.
pub(super) fn line_mark(
    cx: &mut super::Cx<'_>,
    location: Location,
    span: folio_syntax::Span,
) -> Option<folio_ooxml::docx::Inline> {
    use folio_ooxml::docx::drawing::{Anchored, Distance, Floated, Position, Relative, Wrap};
    let line = cx.render.beside(location)?.line;
    // An easy-to-edit document anchors each where it is written.
    if cx.render.floats.open > 0 || cx.note_style || (line == 0 && cx.plain.is_none()) {
        return None;
    }
    let provenance = cx.id(span, location);
    Some(folio_ooxml::docx::Inline::Anchored(Box::new(Anchored {
        content: Floated::TextBox(Vec::new()),
        width: 0,
        height: 0,
        horizontal: Position::Offset(Relative::Margin, 0),
        vertical: Position::Offset(Relative::Line, 0),
        wrap: Wrap::TopAndBottom,
        distance: Distance::default(),
        name: String::new(),
        alt: String::new(),
        overlap: false,
        look: None,
        provenance,
    })))
}

/// How far below the top of a line of a paragraph of Word's of `format`
/// the line's baseline is, and how tall the line is, where layout sets it
/// with that ascent and descent: Word sets what a line has beyond its text above it, and
/// the baseline of an exact line four fifths down it (#1728).
pub(super) fn word_line(
    (ascent, descent): (Abs, Abs),
    exact: Option<u32>,
    height: Option<folio_ooxml::docx::LineHeight>,
) -> (Abs, Abs) {
    use super::styles::points;
    use folio_ooxml::docx::LineHeight;
    let text = ascent + descent;
    match (exact, height) {
        (Some(exact), _) | (None, Some(LineHeight::Exact(exact))) => {
            (points(exact) * super::styles::EXACT_BASELINE, points(exact))
        }
        (None, Some(LineHeight::AtLeast(least))) => {
            let height = points(least).max(text);
            (height - descent, height)
        }
        (None, Some(LineHeight::Multiple(n))) => (ascent, text * (f64::from(n) / 240.0)),
        (None, None) => (ascent, text),
    }
}

/// Whether `block` or a block in it has a border, a background or padding,
/// which Word draws around its paragraphs or keeps in their spaces.
pub(super) fn has_frame(
    props: &folio_core::style::Properties,
    block: &folio_core::text::TextBlock,
) -> bool {
    use folio_core::text::TextFlow;
    let boxed = folio_core::layout::BlockBox::for_office(&block.style, props, block.span);
    let sides = [&boxed.border.top, &boxed.border.bottom];
    boxed.background.is_some()
        || sides.iter().any(|side| side.is_some())
        || boxed.padding.top + boxed.padding.bottom > Abs::zero()
        || block.children.iter().any(|child| match child {
            TextFlow::Block(inner) => has_frame(props, inner),
            _ => false,
        })
}

/// Where a paragraph of a float's text box stands in Word: its first line's
/// top and its last line's foot below the top of the float.
type Stands = (Abs, Abs);

/// Spaces the paragraphs of `blocks`, those of `float` in its text box, so
/// that each stands in Word where layout sets it in the float at `place`
/// (D-1778-2). Layout drops the spaces at a float's top and foot, and sets
/// half a line's leading above its text and half below; Word keeps those
/// spaces in a text box, sets the leading above the text, and makes a line
/// that holds only a picture as tall as the picture. `block_of` names the
/// block of the body each draft starts at, `start` that of the float's
/// first, and `line` how far the baseline is below the top of a line of a
/// paragraph in Word with that ascent and descent, and the line's height.
/// Returns how far above the float's top the text box starts, where its
/// first line has more above its text in Word than in layout.
///
/// A box with more than its pictures and one paragraph of text loses the
/// spaces at its ends alone. One with a frame loses only the float's own
/// ([`unspace_framed`]).
pub(super) fn space_box(
    cx: &super::Cx<'_>,
    pages: &folio_core::layout::Pages,
    floats: &Floats,
    (float, place): (&Float, &Place),
    start: usize,
    blocks: &mut [folio_ooxml::docx::Block],
    line: &dyn Fn(&folio_ooxml::docx::Paragraph, Abs, Abs) -> (Abs, Abs),
) -> Abs {
    use folio_ooxml::docx::Block;
    let space = |block: Option<&mut Block>, before: Option<Abs>, after: Option<Abs>| {
        if let Some(Block::Paragraph(paragraph)) = block {
            let twips = |abs: Abs| super::styles::twips(abs.max(Abs::zero()));
            if let Some(before) = before {
                paragraph.format.space_before = Some(twips(before));
            }
            if let Some(after) = after {
                paragraph.format.space_after = Some(twips(after));
            }
        }
    };
    let Some(stands) = stands(cx, pages, floats, (float, place), start, blocks, line) else {
        space(blocks.first_mut(), Some(Abs::zero()), None);
        space(blocks.last_mut(), None, Some(Abs::zero()));
        return Abs::zero();
    };
    let mut foot = Abs::zero();
    for (at, (top, _)) in stands.iter().enumerate() {
        match at.checked_sub(1) {
            None => space(blocks.first_mut(), Some(*top), None),
            Some(before) => {
                space(blocks.get_mut(before), None, Some(*top - foot));
                space(blocks.get_mut(at), Some(Abs::zero()), None);
            }
        }
        foot = stands[at].1;
    }
    space(blocks.last_mut(), None, Some(place.size.height - foot));
    (stands.first()).map_or(Abs::zero(), |(top, _)| (-*top).max(Abs::zero()))
}

/// Takes the space around `float` from the first and last of `blocks`, its
/// paragraphs in its text box, and leaves the rest of their spaces, which can
/// hold the padding of its frame. `spaces` reads a paragraph's spaces before
/// and after as Word will have them, in twentieths of a point.
pub(super) fn unspace_framed(
    float: &Float,
    blocks: &mut [folio_ooxml::docx::Block],
    spaces: &dyn Fn(&folio_ooxml::docx::Paragraph) -> (u32, u32),
) {
    use folio_ooxml::docx::Block;
    let twips = super::styles::twips;
    if let Some(Block::Paragraph(first)) = blocks.first_mut() {
        let left = spaces(first).0.saturating_sub(twips(float.space.0));
        first.format.space_before = Some(left);
    }
    if let Some(Block::Paragraph(last)) = blocks.last_mut() {
        let left = spaces(last).1.saturating_sub(twips(float.space.1));
        last.format.space_after = Some(left);
    }
}

/// Where each of `blocks` stands, for [`space_box`]: `None` where layout
/// does not tell.
fn stands(
    cx: &super::Cx<'_>,
    pages: &folio_core::layout::Pages,
    floats: &Floats,
    (float, place): (&Float, &Place),
    start: usize,
    blocks: &[folio_ooxml::docx::Block],
    line: &dyn Fn(&folio_ooxml::docx::Paragraph, Abs, Abs) -> (Abs, Abs),
) -> Option<Vec<Stands>> {
    use folio_ooxml::docx::{Block, Inline};
    /// The baselines of the text in `fragment` outside the boxes of
    /// `pictures`, with its size.
    fn baselines(
        fragment: &Fragment,
        y: Abs,
        pictures: &HashSet<Location>,
        out: &mut Vec<(Abs, Abs)>,
    ) {
        for (at, item) in &fragment.items {
            match item {
                FragmentItem::Group(group) if !pictures.contains(&group.location()) => {
                    baselines(group, y + at.y, pictures, out);
                }
                FragmentItem::Text(run) => out.push((y + at.y, run.size)),
                _ => {}
            }
        }
    }
    /// The outermost box of `location` in `fragment`.
    fn outermost(fragment: &Fragment, location: Location) -> Option<&Fragment> {
        fragment.items.iter().find_map(|(_, item)| match item {
            FragmentItem::Group(group) if group.location() == location => Some(group),
            FragmentItem::Group(group) => outermost(group, location),
            _ => None,
        })
    }
    // The paragraph of the text stage each block is of, with the ascent and
    // descent of its first line and the height of its tallest.
    let settled = folio_core::pipeline::settle(cx.db, cx.build).clone();
    let pass = cx.build.pass_of(cx.db, settled);
    let width = super::sections::body_at(cx, float.drafts.start);
    let lines = folio_core::layout::lines_in(cx.db, pass, width)?;
    let mut paragraphs = vec![None; blocks.len()];
    for draft in float.drafts.clone() {
        let at = cx.sections.block_of.get(draft)?.checked_sub(start)?;
        let index = floats.inside.get(&draft)?;
        let lines = &lines.paragraphs.get(*index)?.lines;
        let first = lines.first()?;
        let tallest = lines
            .iter()
            .map(|l| l.ascent + l.descent)
            .reduce(Abs::max)?;
        let location = cx.collected.paragraphs.get(*index)?.location;
        let slot = paragraphs.get_mut(at)?;
        if slot.is_some() {
            return None;
        }
        *slot = Some((location, first.ascent, first.descent, tallest));
    }
    let picture = |block: &Block| {
        let Block::Paragraph(paragraph) = block else {
            return false;
        };
        // A label is a bookmark around it.
        let mut content = (paragraph.content.iter()).filter(|i| !matches!(i, Inline::Mark(_)));
        matches!(
            content.next(),
            Some(Inline::Picture(_) | Inline::FormattedPicture(..) | Inline::Drawing(_))
        ) && content.next().is_none()
    };
    let pictures: HashSet<Location> = (blocks.iter().zip(&paragraphs))
        .filter(|(block, _)| picture(block))
        .filter_map(|(_, p)| p.map(|(location, ..)| location))
        .collect();
    if blocks.iter().filter(|b| !picture(b)).count() > 1 || pictures.contains(&float.location) {
        return None;
    }
    let boxed = outermost(&pages.pages.get(place.page)?.fragment, float.location)?;
    let mut text = Vec::new();
    baselines(boxed, Abs::zero(), &pictures, &mut text);
    // Not those of raised and lowered text, beside larger text less than a
    // line above or below it.
    let all = text.clone();
    text.retain(|(y, size)| {
        !all.iter().any(|(other, larger)| {
            *larger > *size * 1.1 && (*other - *y).to_pt().abs() < larger.to_pt() * 0.6
        })
    });
    let laid = places(pages, &pictures);
    let mut found = Vec::new();
    for (block, paragraph) in blocks.iter().zip(&paragraphs) {
        let (Block::Paragraph(written), Some((location, ascent, descent, tallest))) =
            (block, *paragraph)
        else {
            return None;
        };
        let (baseline, height) = line(written, ascent, descent);
        found.push(match picture(block) {
            true => {
                let at = laid.get(&location).filter(|at| at.page == place.page)?;
                // Half the leading of its line is above it.
                let leading = (at.size.height - ascent - descent).max(Abs::zero());
                let foot = at.at.y - place.at.y + leading / 2.0 + ascent;
                (foot - baseline.max(ascent), foot)
            }
            false => {
                let first = text.iter().map(|(y, _)| *y).reduce(Abs::min)?;
                let last = text.iter().map(|(y, _)| *y).reduce(Abs::max)?;
                // A paragraph of several lines breaks elsewhere in its float
                // than those lines do: which of them holds what is taller
                // than its text, such as a fraction, is not known.
                let size = text.iter().map(|(_, size)| *size).reduce(Abs::max)?;
                if last > first && tallest > size * 1.5 {
                    return None;
                }
                (first - baseline, last - baseline + height)
            }
        });
    }
    Some(found)
}

/// The side of the body a `wrap` float stands against.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub(super) enum Side {
    Left,
    Right,
    Inner,
    Outer,
}

impl FloatKind {
    /// How a float of `style` stands, or `None` where it stays in the
    /// flow: placed `here` or in the margin, or kept in the flow as a
    /// margin note.
    pub(super) fn of(
        props: &folio_core::style::Properties,
        style: &folio_core::style::ComputedStyle,
    ) -> Option<Self> {
        use folio_component::{Abs, Value};
        let value = |name: &str| style.value(props, props.builtin(name));
        let keyword = |name: &str| match value(name) {
            Some(Value::Keyword(k)) => Some(k.as_str().to_owned()),
            _ => None,
        };
        match value("placement") {
            None | Some(Value::Auto) => return Some(FloatKind::Placed),
            Some(Value::Keyword(k))
                if matches!(k.as_str(), "float" | "top" | "bottom" | "page") =>
            {
                return Some(FloatKind::Placed);
            }
            Some(Value::Keyword(k)) if k.as_str() == "wrap" => {}
            _ => return None,
        }
        let side = match keyword("side").as_deref() {
            Some("left") => Side::Left,
            Some("right") => Side::Right,
            Some("inner") => Side::Inner,
            _ => Side::Outer,
        };
        let gap = match value("wrap-gap") {
            Some(Value::Length(gap)) => (*gap).max(Abs::zero()),
            _ => Abs::pt(6.0),
        };
        Some(FloatKind::Wrap {
            side,
            both: keyword("wrap-sides").as_deref() == Some("both"),
            gap,
            line: keyword("wrap-align").as_deref() == Some("anchor-line"),
        })
    }
}

/// Where layout placed a float.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Place {
    /// The page, from 0.
    pub(super) page: usize,
    /// Its box's top-left corner from the top-left corner of the page's
    /// body.
    pub(super) at: Point,
    /// Its box's size.
    pub(super) size: Size,
    /// Its first line's baseline, from its box's top.
    pub(super) baseline: Abs,
    /// Whether it stands out of the flow, among the body's own content
    /// rather than inside the blocks of the flow.
    pub(super) out: bool,
}

/// How many of a build's pages hold a box of instance `location`.
pub(super) fn pages_holding(pages: &folio_core::layout::Pages, location: Location) -> usize {
    fn holds(fragment: &Fragment, location: Location) -> bool {
        fragment.items.iter().any(|(_, item)| match item {
            FragmentItem::Group(group) => group.location() == location || holds(group, location),
            _ => false,
        })
    }
    pages
        .pages
        .iter()
        .filter(|page| holds(&page.fragment, location))
        .count()
}

/// How far below what stands above it on its page the box of `location`
/// starts, in the flow of the page's body: the lowest box over some of its
/// width that ends above it, the body's top where there is none. `None`
/// where that is a float's, one of `floats` that is not in the flow, whose
/// own distance Word keeps.
pub(super) fn above(
    page: &folio_core::layout::Page,
    location: Location,
    place: &Place,
    floats: &HashSet<Location>,
) -> Option<Abs> {
    /// Walks the boxes of `fragment` for the lowest that ends above `top`,
    /// with whether it is a float's; the box itself and those around it are
    /// none.
    fn walk(
        fragment: &Fragment,
        origin: Point,
        location: Location,
        (left, right, top): (Abs, Abs, Abs),
        floats: &HashSet<Location>,
        low: &mut (Abs, bool),
    ) {
        for (at, item) in &fragment.items {
            let FragmentItem::Group(group) = item else {
                continue;
            };
            let here = Point::new(origin.x + at.x, origin.y + at.y);
            if group.location() == location {
                continue;
            }
            let foot = here.y + group.size.height;
            if foot <= top + Abs::pt(0.01)
                && here.x < right
                && here.x + group.size.width > left
                && foot > low.0
            {
                *low = (foot, floats.contains(&group.location()));
            }
            // Below it, only what is inside a box that goes on past it.
            if foot > top {
                walk(group, here, location, (left, right, top), floats, low);
            }
        }
    }
    let body = page.master.body.origin;
    let at = Point::new(body.x + place.at.x, body.y + place.at.y);
    let mut low = (body.y, false);
    let across = (at.x, at.x + place.size.width, at.y);
    walk(
        &page.fragment,
        Point::zero(),
        location,
        across,
        floats,
        &mut low,
    );
    (!low.1).then_some(at.y - low.0)
}

/// Where layout sets the picture at `location` in its line, where it stands
/// by points of its own (SPEC §7.1, D-965-4).
fn placed(cx: &mut super::Cx<'_>, location: Location) -> Option<folio_core::layout::PlacedPicture> {
    // Most documents name no such point, and need no layout for it.
    if cx.collected.points.is_empty() {
        return None;
    }
    let (db, build) = (cx.db, cx.build);
    let placed = cx.placed.get_or_insert_with(|| {
        let settled = folio_core::pipeline::settle(db, build).clone();
        folio_core::layout::placed_pictures(db, build.pass_of(db, settled))
    });
    placed.get(&location).cloned()
}

/// Has the image at `location` stand by its points as large as Word sets
/// it, `size`, in lines `line` wide: those of its column or section.
pub(super) fn resize(cx: &mut super::Cx<'_>, location: Location, size: Size, line: Abs) {
    if placed(cx, location).is_some()
        && let Some(placed) = cx.placed.as_mut().and_then(|p| p.get_mut(&location))
    {
        placed.resize(size, line);
    }
}

/// How far the run of the picture at `location`, `height` EMU tall and
/// `above` the foot of the box layout sets it in, is raised in its line, in
/// half-points, or lowered where negative: `None` on the line, as Word sets
/// a picture, and where it is all its paragraph holds. Word lowers one by its own height at
/// most, which the export report says where layout goes further.
pub(super) fn position(
    cx: &mut super::Cx<'_>,
    location: Location,
    height: i64,
    above: Abs,
    provenance: ProvenanceId,
) -> Option<i32> {
    // On the line of its text, as Word sets any picture.
    if cx.plain.is_some() {
        return None;
    }
    // Word may break its line elsewhere, so also where it is alone on one.
    let placed = placed(cx, location).filter(|p| !p.alone)?;
    let raise = (placed.raise + above).to_pt();
    let height = height as f64 / EMU_PER_PT as f64;
    if raise < -height - 0.25 {
        cx.omitted.push(folio_ooxml::docx::Omitted {
            property: "align-point".into(),
            element: placed.element.to_string(),
            at: Some(provenance),
        });
    }
    // Word's own range, 1,638 points either way.
    let half = (raise.max(-height).clamp(-1_638.0, 1_638.0) * 2.0).round() as i32;
    (half != 0).then_some(half)
}

/// Notes the draft written next as that of the picture at `location`, which
/// is all it holds, where it is centred by its own centre.
/// `framed` is whether Word draws a frame around it, which an indent would
/// move with it: it is centred by its box there, as the report says.
pub(super) fn note_aside(
    cx: &mut super::Cx<'_>,
    location: Location,
    framed: bool,
    provenance: ProvenanceId,
) {
    let Some(placed) = placed(cx, location) else {
        return;
    };
    let aside = (placed.aside.to_pt() * 20.0).round() as i32;
    if aside == 0 {
        return;
    }
    if framed || !placed.alone {
        cx.omitted.push(folio_ooxml::docx::Omitted {
            property: "center".into(),
            element: placed.element.to_string(),
            at: Some(provenance),
        });
        return;
    }
    cx.aside.push((cx.drafts.len(), aside));
}

/// Indents the paragraphs of the pictures centred by their own centre on
/// one side, by twice as far as they stand from the middle, so that Word
/// centres them there. That adds to the paragraph's indent on that side,
/// its own or its style's, which one of its own takes the place of.
pub(super) fn set_aside(cx: &mut super::Cx<'_>, drafts: &mut [super::body::Draft]) {
    for (draft, aside) in std::mem::take(&mut cx.aside) {
        let Some(draft) = drafts.get_mut(draft) else {
            continue;
        };
        // Its indents are from the start of its lines, which are the left
        // in text that runs left to right.
        let (start, end) = cx.styles.sides(&draft.style);
        let (side, styled) = match aside > 0 {
            true => (&mut draft.format.indent_start, start),
            false => (&mut draft.format.indent_end, end),
        };
        *side = Some(side.unwrap_or(styled) + 2 * aside.abs());
    }
}

/// The first place layout gives each wanted instance's box in a build's
/// pages.
pub(super) fn places(
    pages: &folio_core::layout::Pages,
    wanted: &HashSet<Location>,
) -> HashMap<Location, Place> {
    places_on(pages, 0..pages.pages.len(), wanted)
}

/// Where page `page` holds the box of the instance at `location`.
pub(super) fn place_on(
    pages: &folio_core::layout::Pages,
    page: usize,
    location: Location,
) -> Option<Place> {
    places_on(pages, page..page + 1, &HashSet::from([location])).remove(&location)
}

/// The heights of the boxes of the instance at `location` on page `page`,
/// one for each column it is broken across, added up; `None` for no box.
pub(super) fn height_on(
    pages: &folio_core::layout::Pages,
    page: usize,
    location: Location,
) -> Option<Abs> {
    fn walk(fragment: &Fragment, location: Location, height: &mut Option<Abs>) {
        for (_, item) in &fragment.items {
            let FragmentItem::Group(group) = item else {
                continue;
            };
            if group.location() == location {
                *height.get_or_insert(Abs::zero()) += group.size.height;
            } else {
                walk(group, location, height);
            }
        }
    }
    let mut height = None;
    walk(&pages.pages[page].fragment, location, &mut height);
    height
}

/// The first places on the pages `on`.
fn places_on(
    pages: &folio_core::layout::Pages,
    on: std::ops::Range<usize>,
    wanted: &HashSet<Location>,
) -> HashMap<Location, Place> {
    fn walk(
        fragment: &Fragment,
        origin: Point,
        depth: usize,
        page: usize,
        body: Point,
        wanted: &HashSet<Location>,
        out: &mut HashMap<Location, Place>,
    ) {
        for (at, item) in &fragment.items {
            let FragmentItem::Group(group) = item else {
                continue;
            };
            let here = Point::new(origin.x + at.x, origin.y + at.y);
            let location = group.location();
            if wanted.contains(&location) && !out.contains_key(&location) {
                out.insert(
                    location,
                    Place {
                        page,
                        at: Point::new(here.x - body.x, here.y - body.y),
                        size: group.size,
                        baseline: group.first_baseline,
                        // The body's box is the page's first group, and
                        // what floats out of the flow stands in it.
                        out: depth == 1,
                    },
                );
            }
            walk(group, here, depth + 1, page, body, wanted, out);
        }
    }
    let mut out = HashMap::new();
    for (index, page) in pages
        .pages
        .iter()
        .enumerate()
        .filter(|(i, _)| on.contains(i))
    {
        let body = page.master.body.origin;
        walk(
            &page.fragment,
            Point::zero(),
            0,
            index,
            body,
            wanted,
            &mut out,
        );
    }
    out
}

/// The page on which each paragraph of the text stage starts, by its
/// index.
pub(super) fn starts(pages: &folio_core::layout::Pages) -> HashMap<usize, usize> {
    let mut out = HashMap::new();
    for (index, page) in pages.pages.iter().enumerate() {
        for line in page.lines.iter().filter(|l| l.line == 0) {
            out.entry(line.paragraph).or_insert(index);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pptx::EXPORTS;
    use crate::{Target, World};

    /// How many boxes the writer exported to make the document of the
    /// world's build.
    fn exports(world: &World) -> usize {
        let db = world.db();
        let variant = folio_component::Name::new("paper").unwrap();
        let build = Build::new(db, world.project(), Target::Docx, Some(variant));
        EXPORTS.with(|n| n.set(0));
        assert!(crate::pipeline::docx_made(db, build).is_some());
        EXPORTS.with(|n| n.get())
    }

    #[test]
    fn an_edit_away_from_the_pictures_exports_none_again() {
        let mut world = World::new(
            "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
             compiler = \"0.0.0\"\nlang = \"en\"\n\n\
             [variants.paper]\ntargets = [\"docx\"]\n",
        )
        .unwrap();
        let main = "= Motion\n\nA ball falls.\n\n\
                    #draw(alt: \"Two crossed lines.\")[\n#path((0, 0), (1, 1))\n#path((0, 1), (1, 0))\n]\n";
        world.set_source("main.fol", main).unwrap();
        let first = exports(&world);
        assert_eq!(first, 1, "the drawing is exported");
        let at = main.find("falls").unwrap();
        world.edit_source("main.fol", at..at, "slowly ").unwrap();
        assert_eq!(exports(&world), 0);
    }
}
