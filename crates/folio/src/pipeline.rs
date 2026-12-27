//! The end of the compile pipeline (SPEC §2.1): the fork after Step
//! styling, the Emit stage, and the query that compiles a build.
//!
//! The stages up to Step styling are queries of `folio-core` (see
//! [`folio_core::pipeline`]). After them the pipeline forks by target:
//!
//! - **Fixed-layout targets** (PDF, live) go through Layout: the text
//!   stage, the paragraph builder and the page builder read the
//!   step-styled tree, and [`emit`] hands the pages to the target's
//!   writer. PDF writes a file, tagged with the structure of the text
//!   stage's blocks ([`structure`]); the live renderer (M7) will take the
//!   pages and writes none.
//! - **Office targets** (DOCX, PPTX) take the step-styled tree itself,
//!   using Layout only for measurement. PPTX makes a deck of the build's
//!   slides ([`crate::pptx`]) and DOCX a document of its paragraphs
//!   ([`crate::docx`]), and both write it with `folio-ooxml`.
//!
//! A build is checked ([`check_build`]) before it is emitted: the check
//! runs every stage up to the writer and the writer's own check
//! ([`folio_pdf::preflight`]), and reports every diagnostic that emitting
//! would, without writing. `folio check`, the language server and the
//! preview stop there; [`compile_build`] goes on to [`emit`].

use std::collections::HashSet;
use std::ops::Range;
use std::sync::Arc;

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{BODY, ElementKind, FontId, Location, QualifiedName, SourceRef, Target};
use folio_core::db::{Build, Bytes, Db, build_output, component_host, source_file};
use folio_core::diag::{self, Diagnostic};
use folio_core::eval::{Content, Element, Node, Value};
use folio_core::fonts::{Fonts, fonts};
use folio_core::layout::{GridLayout, Pages, deck_pages, lines};
use folio_core::lint::{ContentFinder, holds_style_values};
use folio_core::pipeline::slides::Slides;
use folio_core::pipeline::step_styled;
use folio_core::pipeline::{resolution, selected_root};
use folio_core::project::{OfficeMode, PdfStandard, ProjectPath};
use folio_core::resolve::{PagePattern, Resolution};
use folio_core::span_map::{source_ref, span};
use folio_core::style::{NodeName, Piece, StyledNode};
use folio_core::text::{TableRole, Text, TextBlock, TextFlow, TextMath, TextParagraph, text};
use folio_pdf::{
    Destination, Link, LinkTarget, ListKind, Navigation, Preflight, Provenance, Role, Span2, Tag,
};
use folio_syntax::{DiagSpan, Span, SubRange};

/// What compiling a build produces, without its diagnostics, which
/// [`crate::compile`] collects.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(crate) struct Built {
    /// The source files the build read.
    pub sources: EcoVec<ProjectPath>,
    /// The file the build writes.
    pub output: Option<Bytes>,
}

/// Compiles a build: checks it ([`check_build`]) and emits it. The
/// diagnostics of the build are those of this query and of every query it
/// depends on.
#[salsa::tracked(returns(ref))]
pub(crate) fn compile_build(db: &dyn Db, build: Build<'_>) -> Built {
    let sources = check_build(db, build).sources.clone();
    let output = emit(db, build).clone();
    Built { sources, output }
}

/// What checking a build finds, without its diagnostics.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(crate) struct Checked {
    /// The source files the build read.
    pub sources: EcoVec<ProjectPath>,
    /// Whether emitting the build would write a file.
    pub writes: bool,
}

/// Checks a build without emitting it: checks what it reads
/// ([`build_output`]) and runs it through every stage before Emit, and for
/// PDF the writer's check. Its diagnostics are those that
/// [`compile_build`] reports, but for the few that only writing finds: an
/// error of the writer itself, such as a font it cannot subset, and a
/// reason not to claim PDF/UA-1 that the writer's check does not foresee.
#[salsa::tracked(returns(ref))]
pub(crate) fn check_build(db: &dyn Db, build: Build<'_>) -> Checked {
    let checked = build_output(db, build);
    let writes = *check_target(db, build);
    Checked {
        sources: checked.sources.clone(),
        writes,
    }
}

/// Runs a build through every stage before Emit, and for PDF the writer's
/// check: whether emitting it would write a file, which only PDF does, and
/// only when the document could be styled. A target that has no writer
/// yet is reported here.
#[salsa::tracked]
pub(crate) fn check_target(db: &dyn Db, build: Build<'_>) -> bool {
    let target = build.target(db);
    match target {
        Target::Pdf => pdf_check(db, build).is_some(),
        // The live target writes no file: `folio present` shows it. Its
        // check lays out every step of every slide, as the presenter does
        // (SPEC §11.4), or the pages of a document without slides.
        Target::Live => {
            crate::live::check(db, build);
            // What the text of SVG images is drawn in, or why it is not.
            build_svg_fonts(db, build);
            false
        }
        Target::Pptx => {
            if step_styled(db, build).is_none() {
                return false;
            }
            // What each component's element becomes, warning of fallbacks.
            folio_core::mapping::target_mappings(db, build);
            pptx_written(db, build).written.is_some()
        }
        Target::Docx => {
            if step_styled(db, build).is_none() {
                return false;
            }
            // What each component's element becomes, warning of fallbacks.
            folio_core::mapping::target_mappings(db, build);
            docx_written(db, build).is_some()
        }
    }
}

/// How a build's Word or PowerPoint file is written (SPEC §11.5).
pub(crate) fn office_mode(db: &dyn Db, build: Build<'_>) -> OfficeMode {
    let variant = build.variant(db).as_ref();
    build.project(db).manifest(db).office(variant).v
}

/// What the PDF writer reads of a build besides its pages and fonts: the
/// structure, the metadata, and where problems of the whole document are
/// reported.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(crate) struct PdfInput {
    pub(crate) structure: Tag,
    pub(crate) info: folio_pdf::Info,
    /// The fonts of text in SVG images.
    svg_fonts: folio_pdf::SvgFonts,
    navigation: Navigation,
    /// The standard the project's PDF outputs are written for.
    standard: folio_pdf::Standard,
    pub(crate) whole: DiagSpan,
}

impl PdfInput {
    /// The document the writer writes, of these pages and fonts.
    pub(crate) fn document<'a>(
        &'a self,
        pages: &'a Pages,
        fonts: &'a FontTable<'a>,
    ) -> folio_pdf::Document<'a> {
        folio_pdf::Document {
            pages: pages.pages.iter().map(|page| &page.fragment).collect(),
            fonts,
            structure: &self.structure,
            info: self.info.clone(),
            navigation: &self.navigation,
            svg_fonts: &self.svg_fonts,
            standard: self.standard,
        }
    }

    /// Where the writer's problem with `source` is reported.
    fn at(&self, source: SourceRef) -> DiagSpan {
        if source.is_detached() {
            self.whole
        } else {
            span(source).into()
        }
    }

    /// Reports a warning of the writer.
    fn warn(&self, db: &dyn Db, warning: &folio_pdf::Warning) {
        let mut diagnostic = Diagnostic::warning(self.at(warning.source), warning.message.clone());
        if let Some(hint) = &warning.hint {
            diagnostic = diagnostic.with_hint(hint.clone());
        }
        diag::report(db, diagnostic);
    }
}

/// What the PDF writer reads of a PDF build besides its pages and fonts,
/// or `None` when the document could not be styled.
#[salsa::tracked(returns(ref))]
pub(crate) fn pdf_input(db: &dyn Db, build: Build<'_>) -> Option<PdfInput> {
    let text = text(db, build).as_ref()?;
    let project = build.project(db);
    // The document tree as the variant shows it: a field Select left out
    // or replaced never reaches the metadata (SPEC §6.4).
    let root = selected_root(db, build)?;
    let grids: Vec<GridLayout> = lines(db, build)
        .as_ref()
        .map(|l| l.grids.iter().cloned().collect())
        .unwrap_or_default();
    let sequenced = folio_core::pipeline::sequence(db, build);
    let slides = sequenced.as_ref().and_then(|s| s.slides.as_deref());
    // The sections that hold a deck's slides under a heading on no slide
    // show no heading (SPEC §11.3).
    let untitled: HashSet<Location> = slides
        .map(|slides| {
            slides
                .sections
                .iter()
                .filter(|section| section.slide.is_none())
                .filter_map(|section| section.holder)
                .collect()
        })
        .unwrap_or_default();
    // The blocks set in the areas of their slides' layouts (SPEC §11.3).
    let in_areas: HashSet<Location> = slides
        .iter()
        .flat_map(|slides| &slides.slides)
        .filter_map(|slide| slide.areas.as_deref())
        .flat_map(|areas| areas.blocks.iter().map(|&(block, _)| block))
        .collect();
    let standard = match project.manifest(db).output.pdf_standard.v {
        PdfStandard::Ua1 => folio_pdf::Standard::Ua1,
        PdfStandard::Ua2 => folio_pdf::Standard::Ua2,
    };
    let structure = structure(
        &text.root,
        text,
        &grids,
        resolution(db, build),
        &untitled,
        &in_areas,
        standard == folio_pdf::Standard::Ua2,
    );
    // A field that is not shown reads as a shown one would (#414).
    let plain = |field: &str| match root.field(field) {
        Some(Value::Content(content)) => {
            Some(field_reading(db, build, root.location, field, content))
        }
        Some(Value::Str(text)) => Some(text.clone()),
        _ => None,
    };
    let lang = project.manifest(db).project.lang.v.as_str();
    // The title as it is shown, with the language's quotation marks, if
    // it is shown.
    let title_block = text.root.children.iter().find_map(|child| match child {
        TextFlow::Block(block) if block.part.as_ref().is_some_and(|p| p.as_str() == "title") => {
            Some(block)
        }
        _ => None,
    });
    let shown = title_block.and_then(|block| block_text(block, text));
    // Where the metadata was read from, for the leak check (SPEC §6.4).
    let mut provenance = Vec::new();
    let title = match shown {
        Some(title) => {
            if let Some(block) = title_block {
                block_provenance(block, text, &mut provenance);
            }
            Some(title)
        }
        None => {
            field_provenance(root, "title", &mut provenance);
            plain("title").and_then(clean)
        }
    };
    // A title the source gives that the variant hides is no title of the
    // file, as hidden content reaches no output (SPEC §6.4): without one
    // the file cannot claim PDF/UA-1, which the build says (§11.1, #937).
    if title.is_none() {
        let source = folio_core::model::document(
            db,
            project,
            build.variant(db).clone(),
            build.version(db).clone(),
        );
        // A title the source gives, which Select left out or replaced:
        // not one that is `none` or empty, or shown without text.
        let given = source
            .as_ref()
            .and_then(|s| s.root.field("title"))
            .filter(|v| match v {
                Value::Content(content) => !content.is_empty(),
                Value::Str(text) => !text.trim().is_empty(),
                _ => false,
            });
        if let (Some(given), Some(source)) = (given, source.as_ref())
            && root.field("title") != Some(given)
        {
            let name = standard.name();
            diag::report(
                db,
                Diagnostic::warning(
                    source.root.span,
                    eco_format!(
                        "the PDF does not claim {name}, because the document's title is hidden, \
                         and {name} asks for one"
                    ),
                )
                .with_hint(eco_format!(
                    "the file takes its title only from what the variant shows: show the title, \
                     styled as you wish, to claim {name}"
                )),
            );
        } else if let asked = project.manifest(db).output.pdf_standard.span
            && !asked.is_detached()
        {
            // A title is optional, so a document without one says nothing,
            // unless the project asks for the standard by name (D-162-1).
            let name = standard.name();
            diag::report(
                db,
                Diagnostic::warning(
                    asked,
                    eco_format!(
                        "the PDF does not claim {name}, because the document has no title, and \
                         {name} asks for one"
                    ),
                )
                .with_hint("give it one with `#doc(title: [..])`"),
            );
        }
    }
    let subject = plain("subject").and_then(clean);
    if subject.is_some() {
        field_provenance(root, "subject", &mut provenance);
    }
    let info = folio_pdf::Info {
        title,
        subject,
        lang: Some(lang.into()),
        provenance,
    };
    let mut navigation = resolution(db, build)
        .map(|resolution| {
            navigation(resolution, root, &|link| {
                folio_core::model::link_text(db, build, link)
            })
        })
        .unwrap_or_default();
    // The step pages of a deck are labelled 4a, 4b … (SPEC §10.1).
    if let Some(deck) = deck_pages(db, build) {
        navigation.page_labels = match deck.labels.is_empty() {
            false => deck.labels.iter().map(page_label).collect(),
            // Each page of a document with the number it prints (D-881-1).
            true => (deck.pages.iter())
                .map(|page| numbered_label(&page.number))
                .collect(),
        };
        // Each slide's transition, on its first page (SPEC §10.4).
        navigation.transitions = deck
            .transitions
            .iter()
            .filter_map(|(page, effect)| Some((*page, pdf_transition(effect)?)))
            .collect();
        if let Some(slides) = slides {
            let titles = section_titles(db, build, root, slides);
            navigation.groups = bookmark_groups(slides, &titles, deck);
        }
    }
    // Problems without a source of their own concern the document.
    let whole = document_span(db, build, root.span);
    let svg_fonts = build_svg_fonts(db, build).clone();
    Some(PdfInput {
        structure,
        info,
        svg_fonts,
        navigation,
        standard,
        whole,
    })
}

/// The text of a field of the element at `location`, such as the
/// document's root, that the text stage has not set, as a shown block of it would read ([`Content::reading`]): its
/// formulas by their readings, its images by their `alt` text, its
/// references, citations and totals by the text Resolve gave them, and its
/// numbers as the document's language writes them, with the
/// `decimal-marker` of its root, and its quotation marks as the language of
/// each text does (SPEC §4.4, §7.2, §11.1).
fn field_reading(
    db: &dyn Db,
    build: Build<'_>,
    location: Location,
    field: &str,
    content: &Content,
) -> EcoString {
    let at = folio_core::style::TextPlace::new(location, field);
    folio_core::model::reading(db, build, &at, content)
}

/// Notes where the text of a block's paragraphs came from: each source
/// node with the innermost element instance it is in.
fn block_provenance(block: &TextBlock, text: &Text, out: &mut Vec<Provenance>) {
    for child in &block.children {
        match child {
            TextFlow::Block(inner) => block_provenance(inner, text, out),
            TextFlow::Paragraph(index) => {
                let paragraph = &text.paragraphs[*index];
                for source in &paragraph.sources {
                    let location = if source.location == Location::DETACHED {
                        paragraph.location
                    } else {
                        source.location
                    };
                    out.push(Provenance {
                        source: source_ref(source.span),
                        location,
                    });
                }
                for object in &paragraph.objects {
                    out.push(Provenance {
                        source: source_ref(object.span),
                        location: object.location,
                    });
                }
            }
        }
    }
}

/// Notes where the text of a field of the document's root element came
/// from: the root for a string, and the nodes of content.
fn field_provenance(root: &Element, field: &str, out: &mut Vec<Provenance>) {
    fn walk(content: &Content, location: Location, out: &mut Vec<Provenance>) {
        for node in content.nodes() {
            match node {
                Node::Text { span, .. } => out.push(Provenance {
                    source: source_ref(*span),
                    location,
                }),
                // What the reading leaves out (#414): an element that is
                // not inline, such as a note, which shows only its anchor,
                // or a display.
                Node::Element(element) if element.kind != ElementKind::Inline => {}
                Node::Element(element) => {
                    out.push(Provenance {
                        source: source_ref(element.span),
                        location: element.location,
                    });
                    for (_, value) in element.fields.iter() {
                        if let Value::Content(body) = value {
                            walk(body, element.location, out);
                        }
                    }
                }
                // The reading leaves slots out, as the text stage does.
                _ => {}
            }
        }
    }
    match root.field(field) {
        Some(Value::Content(body)) => walk(body, root.location, out),
        Some(_) => out.push(Provenance {
            source: source_ref(root.span),
            location: root.location,
        }),
        None => {}
    }
}

/// The fonts text in a build's SVG images is set in, for the PDF writer
/// and for `folio-render` (SPEC §11.1): none when no SVG image of it has
/// text, as only such a document needs them. Warns of the colour fonts
/// with bitmap or SVG glyphs that are left out.
#[salsa::tracked(returns(ref))]
pub(crate) fn build_svg_fonts(db: &dyn Db, build: Build<'_>) -> folio_pdf::SvgFonts {
    let Some(text) = text(db, build).as_ref() else {
        return folio_pdf::SvgFonts::none();
    };
    let svg_text = text.paragraphs.iter().any(|paragraph| {
        paragraph
            .objects
            .iter()
            .any(|object| object.image.as_ref().is_some_and(|image| image.loaded.text))
    });
    if !svg_text {
        return folio_pdf::SvgFonts::none();
    }
    warn_colour_svg_fonts(db, build, text);
    let families = svg_families(db, build).clone();
    let key = SvgFontsKey::new(db, build.project(db), families);
    // Text that is not drawn: a warning at each image that has some.
    for object in text.paragraphs.iter().flat_map(|p| &p.objects) {
        let Some(image) = object.image.as_ref() else {
            continue;
        };
        if image.loaded.image.format() != folio_component::ImageFormat::Svg {
            continue;
        }
        let at = DiagSpan::from(span(source_ref(object.span)));
        // Also in a drawing without text of its own, as a drawing inside it
        // may have some.
        let drawing = SvgImageText::new(db, image.loaded.image.clone(), key);
        if let Some(why) = svg_refused(db, drawing) {
            let message = eco_format!("this SVG file cannot be read: {why}");
            diag::report(db, Diagnostic::error(at, message));
            continue;
        }
        if !image.loaded.text {
            continue;
        }
        if svg_fonts(db, key).is_empty() {
            diag::report(
                db,
                Diagnostic::warning(at, "text in this SVG image cannot be drawn").with_hint(
                    "the project pins no font that can set it: colour fonts with bitmap or SVG \
                     glyphs are left out, and so are fonts that cannot be read",
                ),
            );
            continue;
        }
        let missing = svg_missing(db, drawing);
        if missing.is_empty() {
            continue;
        }
        let shown: String = missing.iter().take(8).collect();
        let more = if missing.len() > 8 { "…" } else { "" };
        let message = eco_format!(
            "the text of this SVG image has characters that are not drawn: {shown}{more}"
        );
        diag::report(
            db,
            Diagnostic::warning(at, message).with_hint(
                "SVG text is set in the families it names that the project pins, else in \
                 the first family of the document's `font`, and falls back to faces that \
                 have its characters; colour fonts with bitmap or SVG glyphs and fonts that \
                 cannot be read are left out",
            ),
        );
    }
    svg_fonts(db, key).clone()
}

/// An SVG image.
#[salsa::interned(debug)]
struct SvgImage<'db> {
    #[returns(ref)]
    image: folio_component::Image,
}

/// The font families an SVG image names ([`folio_pdf::svg_families`]),
/// kept across revisions so that an edit elsewhere does not parse the
/// drawing again.
#[salsa::tracked(returns(ref))]
fn svg_image_families<'db>(db: &'db dyn Db, key: SvgImage<'db>) -> Vec<String> {
    folio_pdf::svg_families(key.image(db).bytes())
}

/// An SVG image with text, and the fonts it is set in.
#[salsa::interned(debug)]
struct SvgImageText<'db> {
    #[returns(ref)]
    image: folio_component::Image,
    #[returns(copy)]
    fonts: SvgFontsKey<'db>,
}

/// Why an SVG image cannot be drawn with its text in its fonts: the core,
/// which reads it without fonts, does not see the filters on its text.
#[salsa::tracked(returns(ref))]
fn svg_refused<'db>(db: &'db dyn Db, key: SvgImageText<'db>) -> Option<EcoString> {
    svg_fonts(db, key.fonts(db)).refuses(key.image(db).bytes())
}

/// The characters of an SVG image's text that are not drawn in its fonts
/// ([`folio_pdf::SvgFonts::missing`]), kept across revisions so that an
/// edit elsewhere does not parse the drawing again.
#[salsa::tracked(returns(ref))]
fn svg_missing<'db>(db: &'db dyn Db, key: SvgImageText<'db>) -> Vec<char> {
    svg_fonts(db, key.fonts(db)).missing(key.image(db).bytes())
}

/// The families of the document's `font`, which text in a build's SVG
/// images falls back to (SPEC §11.1).
#[salsa::tracked(returns(ref))]
fn svg_families(db: &dyn Db, build: Build<'_>) -> Vec<EcoString> {
    let Some(styled) = step_styled(db, build) else {
        return Vec::new();
    };
    let props = &styled.properties;
    match styled.root.style.value(props, props.builtin("font")) {
        Some(folio_component::Value::Array(items)) => items
            .iter()
            .filter_map(|item| match item {
                folio_component::Value::Str(family) => Some(family.clone()),
                _ => None,
            })
            .collect(),
        Some(folio_component::Value::Str(family)) => vec![family.clone()],
        _ => Vec::new(),
    }
}

/// The fonts of a project for text in SVG images, with the families of
/// the document's `font`.
#[salsa::interned(debug)]
struct SvgFontsKey<'db> {
    #[returns(copy)]
    project: folio_core::db::Project,
    #[returns(ref)]
    families: Vec<EcoString>,
}

/// The fonts text in SVG images is set in ([`folio_pdf::SvgFonts`]): the
/// faces the project pins (bundled, in its font directory, or locked),
/// never a system font it does not lock, so that output does not depend on
/// the machine (SPEC §2.4). The faces of the document's `font` come first,
/// in its order, so that fallback tries them first. A query of its own, so
/// that an edit to the document does not build the font database again.
#[salsa::tracked(returns(ref))]
fn svg_fonts<'db>(db: &'db dyn Db, key: SvgFontsKey<'db>) -> folio_pdf::SvgFonts {
    let fonts = fonts(db, key.project(db));
    let families = key.families(db);
    // Family names compared as font lookup compares them.
    let fold = |name: &str| name.trim().to_lowercase();
    let mut pinned: Vec<(&folio_core::fonts::Face, folio_fonts::Font)> = fonts
        .faces()
        .iter()
        .filter(|face| face.pin != folio_core::fonts::Pin::Unpinned)
        .filter_map(|face| Some((face, face.font()?)))
        .collect();
    // A face ranks by the first family of the document's `font` that is
    // any of its names, so that fallback tries them in that order. A
    // stable sort keeps the order of the faces of each family.
    let wanted: Vec<String> = families.iter().map(|family| fold(family)).collect();
    pinned.sort_by_cached_key(|(_, font)| {
        let names: Vec<String> = font.info().families.iter().map(|name| fold(name)).collect();
        wanted
            .iter()
            .position(|family| names.contains(family))
            .unwrap_or(wanted.len())
    });
    // The family as the first face that answers to it spells it, so that
    // spellings that differ in case give equal fonts; the font database
    // knows the face by that name too.
    let family = families.first().map(|family| {
        let wanted = fold(family);
        pinned
            .iter()
            .flat_map(|(_, font)| font.info().families.iter())
            .find(|name| fold(name) == wanted)
            .unwrap_or(family)
            .clone()
    });
    let faces = pinned.into_iter().map(|(face, font)| {
        (
            eco_format!("{} {:?}", face.postscript_name, face.origin),
            font,
        )
    });
    folio_pdf::SvgFonts::new(faces, family.as_deref())
}

/// Warns, at each SVG image with text, of the colour fonts that its text
/// would be set in but is not, as colour fonts with bitmap or SVG glyphs
/// (`CBDT`, `sbix`, `SVG `; [`folio_pdf::is_bitmap_or_svg_colour`]) are
/// left out of SVG text
/// (SPEC §11.1): the families of the document's `font` and those the
/// drawing names that only colour faces of the project answer to, by any
/// of their names, each as it is first written.
fn warn_colour_svg_fonts(db: &dyn Db, build: Build<'_>, text: &Text) {
    let fonts = fonts(db, build.project(db));
    // Family names compared as font lookup compares them.
    let fold = |name: &str| name.trim().to_lowercase();
    // Every name each readable pinned face answers to, folded, and whether
    // it is a colour face. A face that cannot be read sets no text, as
    // `svg_fonts` leaves it out.
    let pinned: Vec<(Vec<String>, bool)> = fonts
        .faces()
        .iter()
        .filter(|face| face.pin != folio_core::fonts::Pin::Unpinned)
        .filter_map(|face| face.font())
        .map(|font| {
            let names = font.info().families.iter().map(|name| fold(name)).collect();
            (names, folio_pdf::is_bitmap_or_svg_colour(&font))
        })
        .collect();
    // The names that only colour faces answer to.
    let mut colour: Vec<&str> = pinned
        .iter()
        .filter(|(_, is_colour)| *is_colour)
        .flat_map(|(names, _)| names.iter().map(String::as_str))
        .filter(|name| {
            pinned
                .iter()
                .filter(|(names, _)| names.iter().any(|n| n == name))
                .all(|(_, is_colour)| *is_colour)
        })
        .collect();
    colour.sort_unstable();
    colour.dedup();
    if colour.is_empty() {
        return;
    }
    let families = svg_families(db, build);
    for object in text.paragraphs.iter().flat_map(|p| &p.objects) {
        let Some(image) = object.image.as_ref().filter(|image| image.loaded.text) else {
            continue;
        };
        let named_in_svg = svg_image_families(db, SvgImage::new(db, image.loaded.image.clone()));
        // Each colour family named, as the document or the drawing first
        // writes it, unless every face that answers to it has been warned
        // of already (by another of its names).
        let mut warned: Vec<usize> = Vec::new();
        let named = families
            .iter()
            .map(EcoString::as_str)
            .chain(named_in_svg.iter().map(String::as_str));
        for family in named {
            let folded = fold(family);
            if colour.binary_search(&folded.as_str()).is_err() {
                continue;
            }
            let faces: Vec<usize> = (0..pinned.len())
                .filter(|&i| pinned[i].0.contains(&folded))
                .collect();
            if faces.iter().all(|i| warned.contains(i)) {
                continue;
            }
            warned.extend(faces);
            let message = eco_format!(
                "the text of this SVG image is not set in `{family}`, a colour font with \
                 bitmap or SVG glyphs"
            );
            diag::report(
                db,
                Diagnostic::warning(DiagSpan::from(span(source_ref(object.span))), message)
                    .with_hint(
                        "Folio does not draw bitmap or SVG colour glyphs in SVG images yet; \
                         the text falls back to the project's other fonts",
                    ),
            );
        }
    }
}

/// The PDF writer's check of a build ([`folio_pdf::preflight`]), which
/// reports the warnings that writing it gives; or `None` when the document
/// could not be styled.
#[salsa::tracked(returns(ref))]
pub(crate) fn pdf_check(db: &dyn Db, build: Build<'_>) -> Option<Preflight> {
    // A deck with steps shows each slide once per step (SPEC §10.4).
    let pages = deck_pages(db, build)?;
    let input = pdf_input(db, build).as_ref()?;
    folio_core::layout::check_fitted(db, build);
    let fonts = FontTable(fonts(db, build.project(db)));
    // An edit stops the query between pages (SPEC §2.3).
    let check = &mut || db.unwind_if_revision_cancelled();
    // What drawing each image gives is kept across revisions, so an edit
    // that leaves an image alone does not decode it again.
    let document = input.document(pages, &fonts);
    let standard = document.standard;
    let prepare = &mut |image: &folio_component::Image, ua: bool| {
        image_warning(db, PdfImage::new(db, image.clone(), ua, standard)).clone()
    };
    let checked = folio_pdf::preflight_with_images(&document, check, prepare);
    for warning in &checked.warnings {
        input.warn(db, warning);
    }
    Some(checked)
}

/// An image as the PDF writer draws it, in a file written for `standard`
/// that claims it or not.
#[salsa::interned(debug)]
struct PdfImage<'db> {
    #[returns(ref)]
    image: folio_component::Image,
    #[returns(copy)]
    ua: bool,
    #[returns(copy)]
    standard: folio_pdf::Standard,
}

/// The warning drawing an image in a PDF gives
/// ([`folio_pdf::image_warning_message`]): a query of the image alone, so
/// that the check of a revision reuses it while the image is the same
/// (SPEC §2.3).
#[salsa::tracked(returns(ref))]
fn image_warning<'db>(db: &'db dyn Db, image: PdfImage<'db>) -> Option<EcoString> {
    folio_pdf::image_warning_message(image.image(db), image.ua(db), image.standard(db))
}

/// Emits a build (stage 9): the file its target writes, or `None` when the
/// document could not be styled, or the target writes no file or has no
/// writer yet. What the build's check reports ([`check_build`]) is not
/// reported again.
#[salsa::tracked(returns(ref))]
pub(crate) fn emit(db: &dyn Db, build: Build<'_>) -> Option<Bytes> {
    match build.target(db) {
        Target::Pdf => {
            let checked = pdf_check(db, build).as_ref()?;
            let pages = deck_pages(db, build)?;
            let input = pdf_input(db, build).as_ref()?;
            let fonts = FontTable(fonts(db, build.project(db)));
            let document = input.document(pages, &fonts);
            // An edit stops the query between pages (SPEC §2.3).
            let check = &mut || db.unwind_if_revision_cancelled();
            match folio_pdf::write_checked_with(&document, checked, check) {
                Ok(written) => {
                    // Those the check foresaw were reported by it. A file
                    // written again without the claim of PDF/UA-1 gives its
                    // images' warnings anew, so they are told apart by
                    // what they say, not by where they are.
                    for warning in &written.warnings {
                        if !checked.warnings.contains(warning) {
                            input.warn(db, warning);
                        }
                    }
                    Some(written.bytes.into())
                }
                Err(error) => {
                    let at = input.at(error.source);
                    diag::report(db, Diagnostic::error(at, error.message));
                    None
                }
            }
        }
        Target::Pptx => pptx_written(db, build).written.clone(),
        Target::Docx => docx_written(db, build)
            .as_ref()
            .map(|(bytes, _)| bytes.clone()),
        Target::Live => None,
    }
}

/// The title and subject a build's `#doc` gives, as the variant shows them
/// and as the PDF writer reads them when the title is not shown: for an
/// Office file's core properties (SPEC §11).
pub(crate) fn doc_metadata(
    db: &dyn Db,
    build: Build<'_>,
) -> (Option<EcoString>, Option<EcoString>) {
    let Some(root) = selected_root(db, build) else {
        return (None, None);
    };
    let plain = |field: &str| match root.field(field) {
        Some(Value::Content(content)) => {
            Some(field_reading(db, build, root.location, field, content))
        }
        Some(Value::Str(text)) => Some(text.clone()),
        _ => None,
    };
    (
        plain("title").and_then(clean),
        plain("subject").and_then(clean),
    )
}

/// A field of a build's `#doc` as plain text on one line, as the variant
/// shows it: what `field(doc.<name>)` prints in page furniture (D-1331-1).
pub(crate) fn doc_field(db: &dyn Db, build: Build<'_>, name: &str) -> Option<EcoString> {
    folio_core::layout::doc_fields(db, build)
        .into_iter()
        .find(|(n, _)| n == name)
        .and_then(|(_, text)| clean(text))
}

/// A file an Office writer wrote for a build, or `None` when the document
/// could not be styled or the writer failed, with the build's export
/// report (SPEC §2.5, §11.2): what the file could not say as Office says
/// it, empty when nothing was written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Office<W> {
    /// What the writer gave.
    pub(crate) written: Option<W>,
    /// The export report of the file.
    pub(crate) report: folio_ooxml::report::ExportReport,
}

impl<W> Office<W> {
    /// Nothing written.
    fn none() -> Self {
        Self {
            written: None,
            report: folio_ooxml::report::ExportReport::new(),
        }
    }
}

/// The presentation a build of the PPTX target writes (SPEC §11.3): its
/// deck ([`crate::pptx`]) written by `folio-ooxml`, with its export report,
/// or nothing when the document could not be styled or the writer failed,
/// which is reported. A query, so that the check and the emit of a build
/// write it once and report the same, and the export report is read
/// without writing it again.
#[salsa::tracked(returns(ref))]
pub(crate) fn pptx_written(db: &dyn Db, build: Build<'_>) -> Office<Bytes> {
    let Some(made) = pptx_made(db, build).as_ref() else {
        return Office::none();
    };
    match made.deck.write(&folio_ooxml::ZipOptions::default()) {
        Ok(written) => Office {
            written: Some(written.bytes.into()),
            report: written.report,
        },
        Err(error) => {
            if let Some(styled) = step_styled(db, build) {
                let at = document_span(db, build, styled.root.span);
                diag::report(
                    db,
                    Diagnostic::error(at, eco_format!("cannot write the presentation: {error}")),
                );
            }
            Office::none()
        }
    }
}

/// The deck of a build of the PPTX target, with the provenance of what it
/// holds ([`crate::pptx::deck`]): a query, so that the writer and the leak
/// check (SPEC §6.4) make it once. It plays what it can of the build's
/// dynamic elements by time (SPEC §10.5, D-1712-2): what a try could not
/// play is in its static state in the next.
#[salsa::tracked(returns(ref))]
pub(crate) fn pptx_made(db: &dyn Db, build: Build<'_>) -> Option<crate::pptx::Made> {
    if office_mode(db, build) == OfficeMode::Editable {
        // Dynamic elements stand still (SPEC §11.5).
        return crate::pptx::deck(db, build.with_played(db, None));
    }
    let mut barred: Vec<Location> = Vec::new();
    let mut still: Vec<Location> = Vec::new();
    loop {
        // Without those that did not play, another may (its start is the
        // slide's then).
        let mut played = folio_core::runtime::playable(db, build, &barred);
        if let Some(played) = &mut played {
            let more = still.iter().filter(|at| !played.still.contains(at));
            let more: Vec<Location> = more.copied().collect();
            played.still.extend(more);
        }
        let made = crate::pptx::deck(db, build.with_played(db, played))?;
        // Each try leaves out more than the one before.
        let (plays, targets) = made.newly_unplayed();
        if plays.is_empty() && targets.is_empty() {
            return Some(made);
        }
        barred.extend(plays);
        still.extend(targets);
    }
}

/// The build whose slides the deck of a build of the PPTX target shows: the
/// build, playing the dynamic elements that its deck does ([`pptx_made`]).
pub(crate) fn pptx_build<'db>(db: &'db dyn Db, build: Build<'db>) -> Build<'db> {
    match pptx_made(db, build) {
        Some(made) => build.with_played(db, made.played.clone()),
        None => build,
    }
}

/// The document a build of the DOCX target writes (SPEC §11.2): its
/// paragraphs ([`crate::docx`]) written by `folio-ooxml`, with the log of
/// the provenance of what it holds, in the order of the file, for the leak
/// check (SPEC §6.4, #114), or `None` when the document could not be
/// styled or the writer failed, which is reported ([`docx_package`]).
pub(crate) fn docx_written<'db>(
    db: &'db dyn Db,
    build: Build<'db>,
) -> &'db Option<(Bytes, folio_ooxml::provenance::ProvenanceLog)> {
    &docx_package(db, build).written
}

/// The document a build of the DOCX target writes, with the provenance
/// log of [`docx_written`] and its export report (SPEC §2.5, §11.2). A
/// query, so that the check, the emit, the leak check and the export
/// report of a build write it once and report the same.
#[salsa::tracked(returns(ref))]
pub(crate) fn docx_package(
    db: &dyn Db,
    build: Build<'_>,
) -> Office<(Bytes, folio_ooxml::provenance::ProvenanceLog)> {
    let Some(made) = docx_made(db, build).as_ref() else {
        return Office::none();
    };
    // An edit stops it before the file is written, in one piece.
    db.unwind_if_revision_cancelled();
    match made.docx.write(&folio_ooxml::ZipOptions::default()) {
        Ok(written) => Office {
            written: Some((written.bytes.into(), written.provenance)),
            report: written.report,
        },
        Err(error) => {
            if let Some(styled) = step_styled(db, build) {
                let at = document_span(db, build, styled.root.span);
                diag::report(
                    db,
                    Diagnostic::error(at, eco_format!("cannot write the document: {error}")),
                );
            }
            Office::none()
        }
    }
}

/// The document of a build of the DOCX target, with the provenance of
/// what it holds ([`crate::docx::document`]): a query, so that the writer
/// and the leak check (SPEC §6.4, #114) make it once.
#[salsa::tracked(returns(ref))]
pub(crate) fn docx_made(db: &dyn Db, build: Build<'_>) -> Option<crate::docx::Made> {
    folio_core::layout::check_fitted(db, build);
    crate::docx::document(db, build)
}

/// Where a problem of the whole document is reported: at its `#doc` call,
/// or, without one, at the first character of the entry file. `root` is
/// the span of the document's root element.
fn document_span(db: &dyn Db, build: Build<'_>, root: Span) -> DiagSpan {
    let project = build.project(db);
    let entry = project.manifest(db).project.entry.v.clone();
    let Some(file) = source_file(db, project, entry) else {
        return root.into();
    };
    let source = file.source(db);
    if source.root().span() != root {
        return root.into();
    }
    let first = source.text().chars().next().map_or(0, char::len_utf8);
    DiagSpan::from_span(root, SubRange::new(0, first))
}

/// The PDF page label of a page of a deck's step pages (SPEC §10.1, §10.3,
/// §10.6): `4`, `4a`, `4b-f1` or `4-s1`.
pub(crate) fn page_label(label: &folio_core::layout::SlideLabel) -> folio_pdf::PageLabel {
    match (label.step, label.sample, label.frame) {
        // A sample page of a live region: 4-s1 (SPEC §10.6).
        (_, Some(sample), _) => folio_pdf::PageLabel {
            prefix: eco_format!("{}-s", label.slide),
            numbering: Some(folio_pdf::PageNumbering::Arabic),
            number: sample,
        },
        // A frame page of a continuous animation, after its step's
        // page: 4b-f1, or 4-f1 on a slide of one step (SPEC §10.3).
        (step, None, Some(frame)) => folio_pdf::PageLabel {
            prefix: match step {
                Some(step) => eco_format!(
                    "{}{}-f",
                    label.slide,
                    folio_pdf::PageNumbering::LowerAlpha.format(step)
                ),
                None => eco_format!("{}-f", label.slide),
            },
            numbering: Some(folio_pdf::PageNumbering::Arabic),
            number: frame,
        },
        (Some(step), None, None) => folio_pdf::PageLabel {
            prefix: eco_format!("{}", label.slide),
            numbering: Some(folio_pdf::PageNumbering::LowerAlpha),
            number: step,
        },
        (None, None, None) => folio_pdf::PageLabel::arabic(label.slide),
    }
}

/// The PDF page label of a page's number (SPEC §7.1, D-881-1): `iv` or
/// `A-4`, or an empty one for a page without a number.
fn numbered_label(number: &folio_core::layout::PageNumber) -> folio_pdf::PageLabel {
    use folio_pdf::PageNumbering as N;
    let pattern = (number.numbering.as_deref()).and_then(PagePattern::parse);
    let count = u32::try_from(number.count).unwrap_or(u32::MAX);
    // PDF has no text after a number.
    let numbering = match pattern.filter(|p| p.suffix.is_empty()) {
        Some(pattern) => match pattern.symbol {
            '1' => Some(N::Arabic),
            // Past the last roman numeral Folio writes digits.
            'i' if count < 4000 => Some(N::LowerRoman),
            'I' if count < 4000 => Some(N::UpperRoman),
            'a' => Some(N::LowerAlpha),
            'A' => Some(N::UpperAlpha),
            _ => None,
        },
        _ => None,
    };
    match (numbering, pattern) {
        (Some(numbering), Some(pattern)) => folio_pdf::PageLabel {
            prefix: pattern.prefix.into(),
            numbering: Some(numbering),
            number: count,
        },
        _ => folio_pdf::PageLabel {
            prefix: number.label(),
            numbering: None,
            number: 0,
        },
    }
}

/// How a reader moves through a document (SPEC §11.1): a named destination
/// for each label the build shows, at the element it names (an equation's
/// line goes to its equation), and a link for each reference, over the
/// text Resolve gave it, to its label's destination. A reference that does
/// not resolve goes nowhere, and so does one to an element whose content
/// the variant replaces, whose label has no destination, as its name
/// reaches no output (SPEC §6.4, D-606-1). Each `link` element the build
/// shows (`https://…` in text, `#link(..)[..]`) opens its address, over the
/// text it shows (SPEC §4.2, §11.1).
///
/// Its pages' labels are added by the caller.
fn navigation(
    resolution: &Resolution,
    root: &Element,
    link_text: &dyn Fn(&Element) -> Option<EcoString>,
) -> Navigation {
    let mut destinations: Vec<Destination> = resolution
        .labels
        .iter()
        .filter(|labelled| !labelled.replaced)
        .map(|labelled| Destination {
            name: labelled.label.clone(),
            location: labelled.target.location,
        })
        .collect();
    let mut links: Vec<Link> = resolution
        .references
        .iter()
        .map(|reference| Link {
            source: reference.location.source,
            target: reference
                .target
                .filter(|_| {
                    resolution
                        .label(&reference.label)
                        .is_some_and(|labelled| !labelled.replaced)
                })
                .map(|_| LinkTarget::Destination(reference.label.clone())),
            text: reference.text.clone(),
            instances: Vec::new(),
        })
        .collect();
    entry_links(resolution, &mut destinations, &mut links);
    address_links(root, link_text, &mut links);
    Navigation {
        destinations,
        links,
        page_labels: Vec::new(),
        transitions: Vec::new(),
        groups: Vec::new(),
    }
}

/// The title of each deck section of `slides` (SPEC §11.3), in order: its
/// heading as a shown block of it would read ([`field_reading`]), its
/// spaces as one, as a bookmark's text is; `None` for a heading without
/// text.
pub(crate) fn section_titles(
    db: &dyn Db,
    build: Build<'_>,
    root: &Element,
    slides: &Slides,
) -> Vec<Option<EcoString>> {
    let wanted: HashSet<Location> = slides.sections.iter().map(|s| s.heading).collect();
    if wanted.is_empty() {
        return Vec::new();
    }
    let headings: std::collections::HashMap<Location, &Element> =
        folio_core::mapping::elements_at(root, &wanted)
            .into_iter()
            .map(|e| (e.location, e))
            .collect();
    slides
        .sections
        .iter()
        .map(
            |section| match headings.get(&section.heading)?.field(BODY) {
                Some(Value::Content(body)) => {
                    clean(field_reading(db, build, section.heading, BODY, body))
                }
                _ => None,
            },
        )
        .collect()
}

/// The bookmarks of a deck's sections whose headings are on no slide
/// (SPEC §11.1, §11.3): each at its level among the deck sections, from 1
/// for one inside none, holding the pages of its slides, from the first
/// page of its first slide to that of the first slide after it outside
/// it. A section whose heading is a section-header slide has that
/// heading's bookmark instead, and its slides' headings are below it.
fn bookmark_groups(
    slides: &Slides,
    titles: &[Option<EcoString>],
    pages: &Pages,
) -> Vec<folio_pdf::BookmarkGroup> {
    let firsts = folio_core::layout::slide_starts(pages, slides);
    // The first page of the slides from `slide` on.
    let from = |slide: usize| {
        firsts
            .get(slide..)
            .into_iter()
            .flatten()
            .flatten()
            .next()
            .copied()
            .unwrap_or(pages.pages.len())
    };
    let sections = &slides.sections;
    // The sections around each that have a bookmark, innermost last: a
    // group, or a section-header slide's heading.
    let mut around: Vec<usize> = Vec::new();
    let mut groups = Vec::new();
    for (i, section) in sections.iter().enumerate() {
        while around
            .last()
            .is_some_and(|&outer| sections[outer].level >= section.level)
        {
            around.pop();
        }
        let level = u16::try_from(around.len() + 1).unwrap_or(u16::MAX);
        if section.slide.is_some() {
            around.push(i);
            continue;
        }
        // A heading without text gives no bookmark.
        let Some(title) = titles.get(i).cloned().flatten() else {
            continue;
        };
        around.push(i);
        // It ends where the next section of its level or a higher one
        // starts.
        let end = sections[i + 1..]
            .iter()
            .find(|next| next.level <= section.level)
            .map_or(slides.slides.len(), |next| next.first);
        groups.push(folio_pdf::BookmarkGroup {
            title,
            level,
            pages: from(section.first)..from(end),
        });
    }
    groups
}

/// A slide's `transition` as a PDF page transition (SPEC §10.2, §10.4): its
/// effect, the side a `wipe` or `fly-in` comes from (`from-left`,
/// `from-right`, `from-top`, `from-bottom`), and its duration; `None` for
/// an effect PDF has none of.
fn pdf_transition(effect: &folio_core::pipeline::steps::Effect) -> Option<folio_pdf::Transition> {
    use folio_pdf::{Side, TransitionEffect};
    let kind = match effect.name.as_str() {
        "appear" => TransitionEffect::Appear,
        "fade" => TransitionEffect::Fade,
        "wipe" => TransitionEffect::Wipe,
        "fly-in" => TransitionEffect::FlyIn,
        "zoom" => TransitionEffect::Zoom,
        _ => return None,
    };
    let from = effect.args.iter().find_map(|arg| match arg {
        folio_component::Value::Keyword(side) => match side.as_str() {
            "from-left" => Some(Side::Left),
            "from-right" => Some(Side::Right),
            "from-top" => Some(Side::Top),
            "from-bottom" => Some(Side::Bottom),
            _ => None,
        },
        _ => None,
    });
    Some(folio_pdf::Transition {
        effect: kind,
        from,
        seconds: effect.duration,
    })
}

/// The links of the `link` elements of a document tree, in document order:
/// each over the glyphs of its instance and the instances inside it, with
/// the text it shows (`link_text`) as its description, to its address.
fn address_links(
    root: &Element,
    link_text: &dyn Fn(&Element) -> Option<EcoString>,
    links: &mut Vec<Link>,
) {
    struct Walk<'a> {
        link_text: &'a dyn Fn(&Element) -> Option<EcoString>,
        links: &'a mut Vec<Link>,
        found: ContentFinder,
        /// The instances inside the link being walked.
        inside: Option<Vec<Location>>,
    }
    impl Walk<'_> {
        fn content(&mut self, content: &Content) {
            for node in content.nodes() {
                match node {
                    Node::Element(element) => self.element(element),
                    Node::Slot(slot) => self.content(&slot.body),
                    _ => {}
                }
            }
        }
        fn value(&mut self, value: &Value) {
            match value {
                Value::Content(content) => self.content(content),
                // A list or dictionary without content is not walked, as its
                // shared parts could take exponential time (#491).
                _ if !self.found.holds(value) => {}
                Value::Array(items) => items.iter().for_each(|item| self.value(item)),
                Value::Dict(dict) => dict.iter().for_each(|(_, item)| self.value(item)),
                _ => {}
            }
        }
        fn element(&mut self, element: &Element) {
            if let Some(inside) = &mut self.inside {
                // A footnote's marker is part of the link, but its note,
                // drawn at the page's foot, is not, nor is a float, drawn
                // away from the link's text: links inside them are links of
                // their own. A link inside a link is part of the outer one,
                // as links do not nest.
                if matches!(element.kind, ElementKind::Note | ElementKind::Float) {
                    if element.kind == ElementKind::Note {
                        inside.push(element.location);
                    }
                    let outer = self.inside.take();
                    self.fields(element);
                    self.inside = outer;
                    return;
                }
                inside.push(element.location);
            } else if let Some(text) = (self.link_text)(element)
                && let Some(Value::Str(address)) = element.field("dest")
            {
                // The link's glyphs are those of its instance and of the
                // instances inside it, its formatting (SPEC §11.1).
                self.inside = Some(vec![element.location]);
                self.fields(element);
                let instances = self.inside.take().unwrap_or_default();
                self.links.push(Link {
                    source: source_ref(element.span),
                    target: Some(LinkTarget::Uri(address.clone())),
                    text,
                    instances,
                });
                return;
            }
            self.fields(element);
        }
        fn fields(&mut self, element: &Element) {
            for (key, field) in element.fields.iter() {
                // Style values hold no content a document shows (D-735-1).
                if !holds_style_values(element, key) {
                    self.value(field);
                }
            }
        }
    }
    Walk {
        link_text,
        links,
        found: ContentFinder::default(),
        inside: None,
    }
    .element(root);
}

/// The links of the entries of outlines and figure lists (SPEC §4.5): each
/// entry goes to the instance it lists, by its label, or else by a name
/// made for it, which no label can be, as a label has no spaces. The
/// entries of a list are glyphs of the list's source, one link after
/// another in order, each as long as its entry's text.
fn entry_links(
    resolution: &Resolution,
    destinations: &mut Vec<Destination>,
    links: &mut Vec<Link>,
) {
    let mut named: std::collections::HashMap<Location, EcoString> = resolution
        .labels
        .iter()
        .filter(|l| l.target.line.is_none() && !l.replaced)
        .map(|l| (l.target.location, l.label.clone()))
        .collect();
    for query in &resolution.queries {
        let folio_core::resolve::QueryResult::List(entries) = &query.result else {
            continue;
        };
        for entry in entries {
            let name = named
                .entry(entry.target)
                .or_insert_with(|| {
                    let name = eco_format!("entry {}", destinations.len());
                    destinations.push(Destination {
                        name: name.clone(),
                        location: entry.target,
                    });
                    name
                })
                .clone();
            links.push(Link {
                source: query.location.source,
                target: Some(LinkTarget::Destination(name)),
                text: entry.text(),
                instances: Vec::new(),
            });
        }
    }
}

/// The structure of a document for the PDF writer: a node for every block
/// of the text stage, whose boxes the page builder's fragments are, with
/// the role of its element or part (SPEC §11.1), and a node for every
/// inline formula, whose chunks are boxes too, and every image. A formula's
/// text is its alternate description, a reading of its math tree
/// ([`formula_alt`]). An image's is its `alt` text. A display that shows no
/// formula of its own, as one whose formula a placeholder replaced, is a
/// group of the text it shows (SPEC §6.3).
///
/// A grid is a table (SPEC §7.4, §11.1): a `TR` for each of its rows, as
/// `grids` place its cells, holding the cells that start in it, `TH` in
/// its header rows and `TD` in the others. A render template's header is
/// a group, and so are its rows and their cells (SPEC §5.3).
///
/// A list item's text is its marker as Resolve gives it (`1. `), which the
/// text stage sets at the start of its first paragraph: the PDF writer
/// tags the first glyphs of the item that show it as its `Lbl` (SPEC
/// §11.1). Where a render template places the item's number instead, the
/// marker is not set and the item has no `Lbl`, unless the template's own
/// text starts with the marker's.
///
/// With `ua2`, as PDF/UA-2 asks, each formula is MathML too, a group with a
/// caption is one of its own ([`Role::Captioned`]), and what the margin
/// holds beside a paragraph's text is a note in it.
pub(crate) fn structure(
    block: &TextBlock,
    text: &Text,
    grids: &[GridLayout],
    resolution: Option<&Resolution>,
    untitled: &HashSet<Location>,
    in_areas: &HashSet<Location>,
    ua2: bool,
) -> Tag {
    let s = Structure {
        text,
        grids,
        resolution,
        untitled,
        in_areas,
        ua2,
    };
    s.of(block, false)
}

/// What the structure of a build is made from.
struct Structure<'a> {
    text: &'a Text,
    grids: &'a [GridLayout],
    /// What Resolve gave the build: the markers of list items.
    resolution: Option<&'a Resolution>,
    /// The sections that show no heading of theirs: those that hold the
    /// slides of a deck section whose heading is on no slide, which are
    /// groups, not sections (SPEC §11.1, §11.3).
    untitled: &'a HashSet<Location>,
    /// The blocks that stand in the areas of their slides' layouts, drawn
    /// area by area, not in document order (SPEC §11.3).
    in_areas: &'a HashSet<Location>,
    /// Whether it is for PDF/UA-2: with formulas as MathML too, and with
    /// elements only where ISO/TS 32005 allows them.
    ua2: bool,
}

impl Structure<'_> {
    /// A formula as MathML, where the structure has it: from the math tree
    /// that layout sets, with its numbers and vectors as layout sets them.
    fn math(&self, math: &TextMath) -> Option<Arc<folio_math::mathml::Element>> {
        let settings = &math.settings;
        self.ua2
            .then(|| {
                let mathml =
                    math.formula
                        .mathml(&settings.number, settings.vector, math.display)?;
                Some(match math.display_style() {
                    true => mathml.in_display_style(),
                    false => mathml,
                })
            })
            .flatten()
            .map(Arc::new)
    }

    fn of(&self, block: &TextBlock, in_note: bool) -> Tag {
        structure_of(block, self, in_note)
    }

    /// The rows of a grid's table: each a `TR` of the grid's location,
    /// which no box names but the grid's own, holding its cells.
    fn table(&self, grid: &TextBlock, tag: &mut Tag, in_note: bool) -> bool {
        let Some(layout) = self.grids.iter().find(|g| g.location == grid.location) else {
            return false;
        };
        let mut rows: Vec<Tag> = (0..layout.rows)
            .map(|_| Tag {
                boxless: true,
                ..Tag::new(Role::TableRow, located(grid.span, grid.location))
            })
            .collect();
        for (child, place) in grid.children.iter().zip(layout.places.iter()) {
            // A block that stands for a cell without being one is its own
            // node in a cell without a box. A paragraph of the grid's own
            // has no block, which the document model never makes.
            let TextFlow::Block(cell) = child else {
                continue;
            };
            let span = Span2 {
                rows: u32::try_from(place.rowspan).unwrap_or(1),
                columns: u32::try_from(place.colspan).unwrap_or(1),
            };
            let role = if place.row < layout.header_rows {
                Role::TableHeader(span)
            } else {
                Role::TableCell(span)
            };
            let inner = self.of(cell, in_note);
            let cell_tag = if matches!(cell.table, Some(TableRole::Cell(_))) {
                Tag { role, ..inner }
            } else {
                // It names no box, so the block's box is its node's.
                Tag {
                    boxless: true,
                    children: vec![inner],
                    ..Tag::new(role, Location::DETACHED)
                }
            };
            if let Some(row) = rows.get_mut(place.row) {
                row.children.push(cell_tag);
            }
        }
        tag.children
            .extend(rows.into_iter().filter(|row| !row.children.is_empty()));
        true
    }
}

/// The location a structure node of the element at `span`, instance
/// `location`, names: the node of its span, so that an element without a
/// location still names its own node rather than none.
fn located(span: Span, location: Location) -> Location {
    Location {
        source: source_ref(span),
        instance: location.instance,
    }
}

/// The structure of a block, as [`structure`] gives it; `in_note` for the
/// blocks of a footnote, whose own footnotes are not placed, so they have
/// no node (SPEC §7.8).
fn structure_of(block: &TextBlock, s: &Structure<'_>, in_note: bool) -> Tag {
    let text = s.text;
    let mut role = role(&block.element, block.part.as_ref().map(|p| p.as_str()));
    if role == Role::Section && s.untitled.contains(&block.location) {
        role = Role::Group;
    }
    // A note a component or the project declares is a note, as a sidenote
    // is (#1334), wherever its `placement` sets it, and so is a declared
    // block set in the margin (#966).
    if (block.margin || block.note) && block.element.namespace.is_some() {
        role = Role::Note;
    }
    // The node of its span, as its boxes name it, with its instance.
    let mut tag = Tag::new(role, located(block.span, block.location));
    // A float may be drawn out of reading order (SPEC §7.5, #791); its
    // parts, such as its caption, are drawn inside its box.
    // So are a block in the margin beside its flow (SPEC §7.6), and a run-in
    // element, whose box is inside that of the paragraph it starts, though
    // it is read before it (SPEC §7.2), and a block in an area of its slide,
    // whose box is outside those of the blocks around it (SPEC §11.3).
    let in_area = !block.margin && s.in_areas.contains(&block.location);
    tag.float = (block.float || (block.margin && !in_note) || block.run_in.is_some() || in_area)
        && block.part.is_none();
    match role {
        Role::Heading => tag.text = block_text(block, text),
        // A space shows no formula, though it shares its location with the
        // display measured for it (#564).
        Role::Formula if !is_space(block, text) => match display_math(block, text) {
            Some(math) => {
                tag.text = formula_alt(math);
                tag.math = s.math(math);
            }
            // A display whose formula a placeholder replaced shows the
            // placeholder's text, not a formula: it is a group, its text in
            // a paragraph, read as the text it shows (SPEC §6.3, §11.1). It
            // never takes another instance's reading (#618).
            None => tag.role = Role::Group,
        },
        // Its marker, set at the start of its first paragraph.
        Role::ListItem => {
            tag.text = s
                .resolution
                .and_then(|r| r.marker(block.location))
                .filter(|m| m.part.is_none())
                .map(|m| m.text.clone());
        }
        _ => {}
    }
    // A render template's row sets its cells side by side: it is layout,
    // not a table, so it and its cells are groups (SPEC §5.3). A
    // template's `grid` is a table.
    let template_row = block.part.as_ref().is_some_and(|p| p.as_str() == "row");
    if matches!(block.table, Some(TableRole::Grid { .. })) && !template_row {
        tag.role = Role::Table;
        if s.table(block, &mut tag, in_note) {
            return tag;
        }
        tag.role = Role::Group;
    }
    for child in &block.children {
        match child {
            TextFlow::Block(block) => {
                tag.children.push(s.of(block, in_note));
            }
            TextFlow::Paragraph(index) => {
                // What a run-in element holds is in the element's node, which
                // stands before the paragraph's (SPEC §7.2).
                let paragraph = &text.paragraphs[*index];
                let run_in = |at: usize| paragraph.run_ins.iter().any(|r| r.range.contains(&at));
                let inside = held(paragraph, s, in_note, &|at| !run_in(at));
                tag.children.extend(inside);
            }
        }
    }
    if let Some(run_in) = &block.run_in
        && let Some(paragraph) = text.paragraphs.get(run_in.paragraph)
    {
        let inside = held(paragraph, s, in_note, &|at| run_in.range.contains(&at));
        tag.children.extend(inside);
    }
    if s.ua2 && tag.role == Role::Group && tag.children.iter().any(|c| c.role == Role::Caption) {
        tag.role = Role::Captioned;
    }
    tag
}

/// The nodes of what a paragraph holds besides its text, in order, where
/// `keep` keeps the place of it in the text: its formulas, images and
/// drawings, and, but in a footnote (`in_note`), the notes of the footnotes
/// anchored in it.
fn held(
    paragraph: &TextParagraph,
    s: &Structure<'_>,
    in_note: bool,
    keep: &dyn Fn(usize) -> bool,
) -> Vec<Tag> {
    let text = s.text;
    // A formula's first chunk, as the others continue it, and
    // each image and drawing, with its alt text as its description.
    let objects = paragraph
        .objects
        .iter()
        .filter(|o| keep(o.at))
        .filter_map(|object| {
            let mut mathml = None;
            let (role, description) = if let Some(m) = object.math.filter(|m| m.chunk == 0) {
                let math = text.maths.get(m.formula);
                mathml = math.and_then(|math| s.math(math));
                (Role::Formula, math.and_then(formula_alt))
            } else if let Some(image) = &object.image {
                (Role::Figure, image.alt.clone().and_then(clean))
            } else if let Some(slide) = &object.slide {
                // A slide of a handout is a figure, described by
                // its title (SPEC §10.4, §11.1).
                (Role::Figure, clean(slide.alt.clone()))
            } else if let Some(drawing) = &object.drawing {
                // A template's drawing decorates its element, as
                // its rules do: an artifact, in no structure node.
                if drawing.decorative {
                    return None;
                }
                // A drawing is a figure, its labels read by its
                // description (SPEC §9.4).
                (Role::Figure, drawing.alt.clone().and_then(clean))
            } else {
                return None;
            };
            let mut child = Tag::new(role, located(object.span, object.location));
            child.text = description;
            child.math = mathml;
            Some((object.at, child))
        });
    // A footnote's note, whose boxes the page builder draws
    // inside the paragraph's on the page of its anchor
    // (SPEC §7.8, §11.1).
    let notes = paragraph
        .notes
        .iter()
        .filter(|a| !in_note && keep(a.range.start))
        .map(|anchor| {
            let mut note = s.of(&text.notes[anchor.note], true);
            // Drawn after its page's body (SPEC §7.8).
            note.foot = true;
            note.margin = text.notes[anchor.note].margin;
            if s.ua2 && matches!(note.role, Role::Group | Role::Captioned) {
                note.role = Role::Note;
            }
            (anchor.range.start, note)
        });
    let mut children: Vec<(usize, Tag)> = objects.chain(notes).collect();
    children.sort_by_key(|(at, _)| *at);
    children.into_iter().map(|(_, child)| child).collect()
}

/// The formula of a display, a block of a `math` element: that of its
/// instance, so that each instance of a formula made in a loop or by a
/// closure reads as evaluation made it; by its span alone only for a block
/// without a location. `None` for a display whose formula a placeholder
/// replaced.
fn display_math<'a>(block: &TextBlock, text: &'a Text) -> Option<&'a TextMath> {
    let at = |m: &&TextMath| m.span == block.span;
    if block.location == Location::DETACHED {
        return text.maths.iter().find(at);
    }
    // A block with a location reads only its own instance's formula: one
    // of the same span may be another instance, shown elsewhere or
    // measured for a space, whose reading this variant need not show
    // (#618).
    text.maths
        .iter()
        .filter(at)
        .find(|m| m.location == block.location)
}

/// Whether `block` is one whose content `hidden` or `space` left out
/// (SPEC §6.3).
fn is_space(block: &TextBlock, text: &Text) -> bool {
    text.spaces
        .iter()
        .any(|s| s.location == block.location && s.part == block.part)
}

/// The alternate description of a formula: a reading of its evaluated
/// math tree, with its quantities in the number format of its text
/// ([`folio_math::Formula::reading`]). It is never read from the source,
/// so that comments, script code and what another variant shows do not
/// reach it (SPEC §6.4, §11.1).
fn formula_alt(math: &TextMath) -> Option<EcoString> {
    clean(math.formula.reading(&math.settings.number).into())
}

/// The text of the paragraphs a block holds directly, as [`clean`] gives
/// it: its inline formulas as their alternate descriptions
/// ([`formula_alt`]) and its images as their `alt` text, without the
/// anchors of footnotes. A heading's title and bookmark are
/// this text (SPEC §11.1).
fn block_text(block: &TextBlock, text: &Text) -> Option<EcoString> {
    let mut words = String::new();
    // A run-in element's text is the part of the paragraph after it that is
    // the element's (SPEC §7.2).
    let own = block
        .run_in
        .iter()
        .map(|r| (r.paragraph, Some(r.range.clone())));
    let held = block.children.iter().filter_map(|child| match child {
        TextFlow::Paragraph(index) => Some((*index, None)),
        TextFlow::Block(_) => None,
    });
    for (index, range) in own.chain(held) {
        if let Some(paragraph) = text.paragraphs.get(index) {
            let all = paragraph.shaped.text();
            let range = range.unwrap_or(0..all.len());
            let shown = &all[..range.end];
            // What replaces parts of the text, in order: an anchor by
            // nothing, a formula's first chunk by its reading and its other
            // chunks by nothing, an image by its description.
            let mut splices: Vec<(Range<usize>, Option<EcoString>)> = paragraph
                .notes
                .iter()
                .map(|anchor| (anchor.range.clone(), None))
                .collect();
            for object in &paragraph.objects {
                let end = all[object.at..]
                    .chars()
                    .next()
                    .map_or(object.at, |c| object.at + c.len_utf8());
                let with = if let Some(m) = object.math {
                    if m.chunk > 0 {
                        None
                    } else {
                        text.maths.get(m.formula).and_then(formula_alt)
                    }
                } else if let Some(image) = &object.image {
                    image.alt.clone()
                } else {
                    continue;
                };
                splices.push((object.at..end, with));
            }
            splices.retain(|(r, _)| range.start <= r.start && r.end <= range.end);
            splices.sort_by_key(|(range, _)| range.start);
            let mut at = range.start;
            words.push(' ');
            for (range, with) in splices {
                if range.start < at {
                    continue;
                }
                words.push_str(&shown[at..range.start]);
                if let Some(with) = with {
                    words.push_str(&with);
                }
                at = range.end;
            }
            words.push_str(&shown[at..]);
        }
    }
    clean(words.into())
}

/// The structure role of an element, or of its part `part`. An element
/// that PDF has no standard type for, such as a component's, is a group.
fn role(element: &QualifiedName, part: Option<&str>) -> Role {
    let builtin = match element.namespace {
        None => element.name.as_str(),
        Some(_) => "",
    };
    match (builtin, part) {
        ("doc", None) => Role::Document,
        ("doc", Some("title")) => Role::Title,
        ("section", None) => Role::Section,
        ("heading", None) => Role::Heading,
        ("paragraph", None) => Role::Paragraph,
        ("list", None) => Role::List(ListKind::Bulleted),
        ("enum", None) => Role::List(ListKind::Numbered),
        ("terms", None) => Role::List(ListKind::Terms),
        ("list-item" | "enum-item" | "terms-item", None) => Role::ListItem,
        ("terms-item", Some("term")) => Role::Label,
        ("footnote" | "sidenote", None) => Role::Note,
        ("raw", None) => Role::Code,
        ("math", None) => Role::Formula,
        (_, Some("caption")) => Role::Caption,
        _ => Role::Group,
    }
}

/// Text for metadata and bookmarks: line breaks and runs of spaces as one
/// space, objects (U+FFFC) left out, and `None` if nothing is left.
fn clean(text: EcoString) -> Option<EcoString> {
    let words: Vec<&str> = text
        // A narrow no-break space joins the parts of a number (`12 345`,
        // `1 × 10²¹`; SPEC §4.4) and stays.
        .split(|c: char| (c.is_whitespace() && c != '\u{202F}') || c == '\u{FFFC}')
        .filter(|w| !w.is_empty())
        .collect();
    (!words.is_empty()).then(|| words.join(" ").into())
}

/// Warns that a build's target has no writer yet, at the target in the
/// variant's `targets`.
pub(crate) fn unsupported(db: &dyn Db, build: Build<'_>, message: impl Into<EcoString>) {
    let target = build.target(db);
    let manifest = build.project(db).manifest(db);
    let span = build
        .variant(db)
        .as_ref()
        .and_then(|name| manifest.variants.iter().find(|v| &v.name.v == name))
        .and_then(|variant| variant.targets.iter().find(|t| t.v == target))
        .map_or_else(DiagSpan::detached, |t| t.span);
    diag::report(db, Diagnostic::warning(span, message));
}

/// The export report's entries of the text of a deck that has a
/// `line-height`, for one written on a PowerPoint template, which spaces its
/// lines itself (#2052): one for each kind of element.
pub(crate) fn line_heights(db: &dyn Db, build: Build<'_>) -> Vec<crate::ExportItem> {
    fn walk<'t>(block: &'t TextBlock, out: &mut Vec<&'t TextBlock>) {
        out.push(block);
        for child in &block.children {
            if let TextFlow::Block(child) = child {
                walk(child, out);
            }
        }
    }
    let (Some(text), Some(styled)) = (text(db, build), step_styled(db, build)) else {
        return vec![];
    };
    let props = &styled.properties;
    let mut blocks = vec![];
    for block in std::iter::once(&text.root).chain(&text.notes) {
        walk(block, &mut blocks);
    }
    let mut found: Vec<(&QualifiedName, u32, Span)> = vec![];
    for block in blocks {
        let holds = (block.children.iter()).any(|c| matches!(c, TextFlow::Paragraph(_)));
        let height = block.style.value(props, props.builtin("line-height"));
        if !holds || matches!(height, None | Some(folio_component::Value::Auto)) {
            continue;
        }
        match found.iter_mut().find(|(name, ..)| *name == &block.element) {
            Some((_, count, _)) => *count += 1,
            None => found.push((&block.element, 1, block.span)),
        }
    }
    found
        .into_iter()
        .map(|(element, count, span)| crate::ExportItem {
            item: folio_ooxml::report::ReportItem::Unsupported {
                property: "line-height".into(),
                element: element.to_string(),
                count,
                first: None,
            },
            span: (!span.is_detached()).then_some(span),
        })
        .collect()
}

/// The fonts of a build for a writer: its faces, by the index that glyph
/// runs name them by.
pub(crate) struct FontTable<'a>(pub(crate) &'a Fonts);

impl folio_pdf::FontTable for FontTable<'_> {
    fn font(&self, id: FontId) -> Option<folio_fonts::Font> {
        self.0.faces().get(usize::try_from(id.0).ok()?)?.font()
    }
}

/// What [`missing_alt`] finds.
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub(crate) struct MissingAlt {
    /// An error at each image and drawing without alt text.
    pub(crate) errors: EcoVec<Diagnostic>,
    /// Every element a template image without alt text is shown for, where
    /// the PDF writer warns of it.
    pub(crate) shown: EcoVec<DiagSpan>,
}

/// The code of the errors that `--strict-a11y` reports (SPEC §9.4, §11.1).
pub(crate) const STRICT_A11Y: &str = "strict-a11y";

/// The images and drawings a build shows without alt text, each an error
/// at its element, as `--strict-a11y` reports them (SPEC §9.4, §11.1),
/// whatever the target: PDF/UA-1 requires a description of each, and an
/// Office writer would export each without one. An element a component's
/// generator draws, such as a plot, is a drawing. Only what the variant
/// shows counts: the document tree after Select, less the elements it
/// shows as a space or replaces with a placeholder, with content in lists
/// and dictionaries of fields, and the `image(..)` items of the render
/// templates and trailers of the styled tree after it, each reported at
/// its primitive, with the first element it is shown for as a related
/// span. A drawing is one picture, so the images in its labels need no
/// description of their own. `alt` that is empty or only spaces describes
/// nothing, and counts as none. One error stands for every instance made
/// from one place, as a loop makes them. Empty when the document cannot
/// be styled, as nothing is written then.
#[salsa::tracked(returns(ref))]
pub(crate) fn missing_alt(db: &dyn Db, build: Build<'_>) -> MissingAlt {
    struct Walk {
        /// The components' elements that generators draw (SPEC §3.2), such
        /// as plots: each is a drawing.
        generated: Vec<QualifiedName>,
        /// The elements whose content Select replaced with a space or a
        /// placeholder (SPEC §6.3): they show no image or drawing.
        replaced: HashSet<Location>,
        found: ContentFinder,
        /// The lists and dictionaries walked, by the address and length of
        /// their storage, which clones share: shared parts are walked once
        /// (#491). The tree walked keeps the storage alive.
        walked: HashSet<(usize, usize)>,
        reported: HashSet<Span>,
        out: MissingAlt,
    }
    impl Walk {
        fn report(&mut self, span: Span, noun: &str) {
            // A detached span names no place, so each such element counts.
            if self.reported.insert(span) || span.is_detached() {
                self.out.errors.push(
                    Diagnostic::error(span, eco_format!("this {noun} has no alt text"))
                        .with_code(STRICT_A11Y)
                        .with_hint(
                            "`--strict-a11y` requires a description of every image and drawing: \
                             describe what it shows with `alt: \"..\"`",
                        ),
                );
            }
        }
        /// A template's `image(..)` without alt text: reported at the
        /// primitive, where its description belongs, once, with the
        /// element it is shown for as a related span (where layout and the
        /// PDF writer place it).
        fn report_template(&mut self, primitive: Span, element: Span) {
            self.out.shown.push(element.into());
            if self.reported.insert(primitive) || primitive.is_detached() {
                self.out.errors.push(
                    Diagnostic::error(primitive, "this template image has no alt text")
                        .with_code(STRICT_A11Y)
                        .with_related(element, "shown here")
                        .with_hint(
                            "`--strict-a11y` requires a description of every image: describe \
                             it in the template with `image(\"..\", alt: \"..\")`",
                        ),
                );
            }
        }
        fn element(&mut self, element: &Element) {
            if self.replaced.contains(&element.location) || placeholder(element) {
                self.replaced.insert(element.location);
                return;
            }
            let what = if element.name.namespace.is_none() {
                match element.name.name.as_str() {
                    "image" | "icon" => Some("image"),
                    "draw" => Some("drawing"),
                    _ => None,
                }
            } else if self.generated.contains(&element.name) {
                Some("drawing")
            } else {
                None
            };
            if let Some(noun) = what {
                let described = match element.fields.get("alt") {
                    Some(Value::Str(text)) => described(text),
                    _ => false,
                };
                if !described {
                    self.report(element.span, noun);
                }
                // A drawing is one picture, which its own `alt` describes,
                // images in its labels included.
                if noun == "drawing" {
                    return;
                }
            }
            for (key, value) in element.fields.iter() {
                // Style values hold no content a document shows (D-735-1).
                if !holds_style_values(element, key) {
                    self.value(value);
                }
            }
        }
        fn value(&mut self, value: &Value) {
            match value {
                Value::Content(content) => {
                    for node in content.nodes() {
                        if let Node::Element(child) = node {
                            self.element(child);
                        }
                    }
                }
                // A list or dictionary without content is not walked, as
                // its shared parts could take exponential time (#491).
                _ if !self.found.holds(value) => {}
                Value::Array(items) | Value::Call(_, items) => {
                    let slice = items.as_slice();
                    if self.walked.insert((slice.as_ptr() as usize, slice.len())) {
                        slice.iter().for_each(|item| self.value(item));
                    }
                }
                Value::Dict(dict) => {
                    let first = dict
                        .iter()
                        .next()
                        .map(|(_, v)| std::ptr::from_ref(v) as usize);
                    if self.walked.insert((first.unwrap_or(0), dict.len())) {
                        dict.iter().for_each(|(_, item)| self.value(item));
                    }
                }
                _ => {}
            }
        }
        fn styled(&mut self, node: &StyledNode) {
            // What Select replaced shows no template's images either.
            if self.replaced.contains(&node.location) {
                return;
            }
            // A drawing is one picture, which its own `alt` describes.
            if let NodeName::Element(name) = &node.name
                && ((name.namespace.is_none() && name.name.as_str() == "draw")
                    || self.generated.contains(name))
            {
                return;
            }
            for expansion in [&node.template, &node.trailer].into_iter().flatten() {
                if let Some(header) = &expansion.header {
                    self.pieces(&header.items, node.span);
                }
                if let Some(body) = &expansion.body {
                    self.pieces(body, node.span);
                }
            }
            for child in &node.children {
                self.styled(child);
            }
        }
        fn pieces(&mut self, pieces: &[Piece], at: Span) {
            for piece in pieces {
                match piece {
                    Piece::Image { alt, span, .. } => {
                        if !alt.as_deref().is_some_and(described) {
                            self.report_template(*span, at);
                        }
                    }
                    Piece::Block(block) => self.pieces(&block.children, at),
                    _ => {}
                }
            }
        }
    }
    fn described(text: &str) -> bool {
        !text.trim().is_empty()
    }
    /// Whether Select replaced an element's content with a placeholder's
    /// text, which stands for the whole element and records no node: its
    /// body is that text alone, and an image has lost its path.
    fn placeholder(element: &Element) -> bool {
        let body = match element.fields.get(BODY) {
            Some(Value::Content(body)) => body.nodes(),
            _ => &[],
        };
        let text = matches!(body, [Node::Text { span, .. }] if span.is_detached());
        text || (element.name.namespace.is_none()
            && matches!(element.name.name.as_str(), "image" | "icon")
            && element.fields.get("path").is_none())
    }
    let generated = component_host(db, build.project(db))
        .as_ref()
        .map(|host| {
            host.components()
                .flat_map(|c| {
                    c.declarations.generators.iter().map(|g| {
                        QualifiedName::qualified(c.manifest.namespace(), g.element.clone())
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    // Elements shown as a space keep their name but none of their content.
    let replaced = folio_core::pipeline::select(db, build.base(db))
        .as_ref()
        .map(|s| {
            s.spaces
                .iter()
                .filter(|space| space.part.is_none())
                .map(|space| space.location)
                .collect()
        })
        .unwrap_or_default();
    let mut walk = Walk {
        generated,
        replaced,
        found: ContentFinder::default(),
        walked: HashSet::new(),
        reported: HashSet::new(),
        out: MissingAlt::default(),
    };
    if let Some(root) = selected_root(db, build) {
        walk.element(root);
    }
    if let Some(styled) = step_styled(db, build) {
        walk.styled(&styled.root);
    }
    walk.out
}
