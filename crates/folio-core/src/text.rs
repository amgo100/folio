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

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use ecow::{EcoString, EcoVec};
use folio_component::{Location, Name, QualifiedName, Target};
use folio_syntax::Span;
use folio_text::{Lang, Paragraph, Shaped};

use crate::db::{Build, Db, Project};
use crate::eval::Element;
use crate::fonts::{Fonts, Request, fonts};
use crate::pipeline::slides::SlideAreas;
use crate::pipeline::{resolution, step_styled};
use crate::resolve::Resolution;
use crate::style::{ComputedStyle, Properties, StyledNode};
use crate::variants::select::Space;

pub use crate::variants::select::SpaceKind;
pub use folio_text::Cache;

mod builder;
mod draw;
mod dynamic;
mod element;
mod image;
mod inline;
mod math;
mod notes;
mod page_backdrop;
mod paragraph;
mod role;
mod run_in;
mod slide;
mod template;
mod trailer;
mod types;

use self::builder::Builder;
use self::image::is_image;
use self::paragraph::Settings;
use self::role::is_builtin;

pub(crate) use self::draw::{GENERATED_WIDTH_CM, Placing, in_drawing_order, look, primitive_kind};
pub(crate) use self::page_backdrop::{PageBackdropKey, text_page_backdrop};
pub(crate) use self::paragraph::case_of;
pub(crate) use self::role::{LayoutRole, is_inline, layout_role};
pub(crate) use self::template::takes;

pub use self::draw::{
    BackdropItem, DrawGridLevel, DrawItem, DrawKind, DrawLabel, DrawLegend, DrawPoint, HeadSpec,
    LabelAt, LegendCorner, LegendSlot, LineFraction, Look, TextBackdrop, TextDrawing,
};
pub use self::math::{MathChunk, MathSettings, TextMath, math_weight, mathml_of};
pub use self::page_backdrop::{TextPageBackdrop, TextPageBackdropItem, TextPageBackdropLabel};
pub use self::role::is_margin_note;
pub use self::types::{
    CellSpec, Collected, CollectedParagraph, MAX_TRACKS, PictureAlign, PicturePoints, RunInText,
    SegmentStyle, Spacer, TableRole, Text, TextAnchor, TextBlock, TextBox, TextFlow, TextImage,
    TextObject, TextParagraph, TextPlaceholder, TextRunIn, TextSlide, TextSource, TextSpace,
};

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
