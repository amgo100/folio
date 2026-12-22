//! The fonts a DOCX or PPTX build uses, with the faces it embeds (SPEC
//! §2.5, D-113-1): the families its runs name and, where the manifest's
//! `[output] embed-fonts` is on, a subset of each face of those families
//! that the text stage set text in, made by `folio_fonts::office_face`.
//!
//! A family is the first of the `font` chain of the text, as the writers
//! name it in runs and the theme. A face set by fallback from a later
//! family of the chain is not embedded, since the file names its family
//! nowhere. Office knows four faces of a family: a face goes in the slot
//! of its own weight and style, and where two share one, the face nearer
//! the slot's weight is embedded with the characters of both.
//!
//! Text beside the body's paragraphs, such as headers and footers and a
//! deck's footer (#1075), and the runs of a deck that a step restyles or
//! emphasises (#1038), is set in the face its family has for its weight
//! and style. Every subset has the digits, since Office computes the
//! numbers of fields itself.
//!
//! Only text the file holds counts (#1034): not the content that a space
//! of `hidden` or `space` only measures ([`Measured`]), and in a
//! deck, also the text of the slides of its live regions' samples, which
//! builds of their own set ([`deck_fonts`]).
//!
//! A face whose licence forbids embedding is an error at the first text
//! set in it (`embed-fonts`), naming the family and what to do; one that
//! cannot be read for embedding is a warning, and the file names it
//! without embedding it. A face with CFF outlines, which Word and
//! PowerPoint ignore, is not embedded either (D-1069-1): a warning at the
//! first text set in it (`embed-fonts-cff`), and the export report lists
//! its family as one recipients need.

use std::collections::{BTreeSet, HashSet};

use ecow::eco_format;
use folio_component::Value;
use folio_core::db::{Build, Db};
use folio_core::diag::{self, Diagnostic};
use folio_core::style::{ComputedStyle, Properties};
use folio_core::text::{CollectedParagraph, TextBlock, TextFlow, collect_text};

use crate::leaks::Measured;
use folio_fonts::{EmbedError, OfficeStyle, office_face};
use folio_ooxml::docx::drawing::Floated;
use folio_ooxml::docx::{Block, Docx, FontRef, Inline, Paragraph, RunFormat};
use folio_ooxml::fonts::{EmbeddedFace, FaceSlot, OfficeFont};
use folio_ooxml::shapes;
use folio_ooxml::theme::FontSlot;
use folio_syntax::Span;
use folio_text::SegmentKind;

/// The diagnostic code of a face that cannot be embedded.
pub(crate) const CODE: &str = "embed-fonts";

/// The diagnostic code of a face with CFF outlines, which Word and
/// PowerPoint do not embed (D-1069-1).
pub(crate) const CODE_CFF: &str = "embed-fonts-cff";

/// The first family of the `font` chain of a computed style.
fn first_family(props: &Properties, style: &ComputedStyle) -> Option<String> {
    match style.value(props, props.builtin("font"))? {
        Value::Array(families) => families.iter().find_map(|f| match f {
            Value::Str(s) => Some(s.to_string()),
            _ => None,
        }),
        Value::Str(s) => Some(s.to_string()),
        _ => None,
    }
}

/// Where the text at `at` of a paragraph came from.
fn span_at(paragraph: &CollectedParagraph, at: usize) -> Span {
    paragraph
        .sources
        .iter()
        .find(|s| s.range.contains(&at))
        .map_or(paragraph.span, |s| s.span)
}

/// The faces of a family that text was set in, with their characters and
/// where each was first met.
#[derive(Default)]
struct Family {
    name: String,
    /// Face index, characters, first place.
    faces: Vec<(usize, BTreeSet<char>, Span)>,
}

fn slot(style: OfficeStyle) -> FaceSlot {
    match style {
        OfficeStyle::Regular => FaceSlot::Regular,
        OfficeStyle::Bold => FaceSlot::Bold,
        OfficeStyle::Italic => FaceSlot::Italic,
        OfficeStyle::BoldItalic => FaceSlot::BoldItalic,
    }
}

/// Text the file holds that the text stage did not set as it is written:
/// that of headers and footers beside the body's paragraphs, and a deck's
/// runs that a step restyles or emphasises (#1038). Its family, whether
/// it is bold and italic, the text, and where it comes from, if known.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Extra {
    pub family: String,
    pub bold: bool,
    pub italic: bool,
    pub text: String,
    /// Where a face it needs is reported; the document's root if `None`.
    pub span: Option<Span>,
}

/// A family's text in a look. In `caps`, Word sets it in capitals, which
/// it needs beside the letters as written.
fn extra(family: &str, bold: bool, italic: bool, caps: bool, text: &str) -> Extra {
    let mut text = text.to_owned();
    if caps {
        text += &folio_text::case::transform(&text, folio_text::Case::Upper, None);
    }
    Extra {
        family: family.to_owned(),
        bold,
        italic,
        text,
        span: None,
    }
}

/// The runs of a drawing's labels.
pub(crate) fn labels(items: &[shapes::Item], out: &mut Vec<Extra>) {
    for item in items {
        match item {
            shapes::Item::Group(group) => labels(&group.items, out),
            shapes::Item::Label(label) => {
                out.extend(label.pieces.iter().filter_map(|piece| match piece {
                    shapes::Piece::Run { text, look, .. } => {
                        Some(extra(&look.font, look.bold, look.italic, look.caps, text))
                    }
                    shapes::Piece::Math { .. } => None,
                }));
            }
            shapes::Item::Shape(_) | shapes::Item::Unsupported { .. } => {}
        }
    }
}

/// The text of a paragraph of a header or footer: its runs and fields, and
/// those of the drawings and text boxes it holds (#1221), in the families
/// `family` gives their formats.
fn paragraph_text(
    paragraph: &Paragraph,
    family: &dyn Fn(&RunFormat) -> String,
    out: &mut Vec<Extra>,
) {
    fn blocks(of: &[Block], family: &dyn Fn(&RunFormat) -> String, out: &mut Vec<Extra>) {
        for block in of {
            match block {
                Block::Paragraph(paragraph) => paragraph_text(paragraph, family, out),
                Block::Table(table) => {
                    for cell in table.rows.iter().flat_map(|row| &row.cells) {
                        blocks(&cell.content, family, out);
                    }
                }
            }
        }
    }
    for inline in &paragraph.content {
        let (format, text) = match inline {
            Inline::Run(run) => (&run.format, &run.text),
            Inline::Field(field) => (&field.format, &field.result),
            Inline::Drawing(drawing) => {
                labels(&drawing.drawing.items, out);
                continue;
            }
            Inline::Anchored(anchored) => {
                match &anchored.content {
                    Floated::Drawing(drawing) => labels(&drawing.drawing.items, out),
                    Floated::TextBox(boxed) => blocks(boxed, family, out),
                    Floated::Picture(_) => {}
                }
                continue;
            }
            _ => continue,
        };
        out.push(extra(
            &family(format),
            format.bold == Some(true),
            format.italic == Some(true),
            format.caps == Some(true),
            text,
        ));
    }
}

/// The text of a Word document's headers and footers, by the family its
/// runs and fields name, the theme's body font where they name none.
pub(crate) fn furniture(docx: &Docx) -> Vec<Extra> {
    let family = |format: &RunFormat| match &format.font {
        Some(FontRef::Major) => docx.theme.font(FontSlot::Major).to_owned(),
        Some(FontRef::Family(family)) => family.clone(),
        Some(FontRef::Minor) | None => docx.theme.font(FontSlot::Minor).to_owned(),
    };
    let mut out = Vec::new();
    for section in &docx.sections {
        for parts in [&section.headers, &section.footers] {
            for paragraph in parts.default.iter().chain(&parts.first).chain(&parts.even) {
                paragraph_text(paragraph, &family, &mut out);
            }
        }
    }
    out
}

/// The families a Word document's text names, in the order the text
/// first names them, leaving out what the build only measures
/// ([`Measured`]), each with the faces embedded for it where the manifest
/// asks for embedding. `extra` is text the file holds beside the body's
/// paragraphs, such as headers and footers, set in the face its family
/// has for it.
pub(crate) fn office_fonts(db: &dyn Db, build: Build<'_>, extra: &[Extra]) -> Vec<OfficeFont> {
    let mut gathered = Gathered::new(db, build);
    gathered.build(db, build, Scope::All);
    for extra in extra {
        gathered.extra(extra);
    }
    gathered.finish(db, build)
}

/// The families of a PowerPoint deck's text, as [`office_fonts`] gives
/// them: those of the build's document but what it only measures (a deck
/// writes no footnotes), and of the
/// slides of the samples of its live regions (SPEC §10.6), which the deck
/// writes after their slides from builds of their own, and `stepped`,
/// text the deck writes beside what the text stage set: the runs its
/// steps set in another family, weight or style, as `:step` rules and
/// alerts do (#1038), and the master's footer (#1075). A sample's deck is
/// made only for its slides, and has no fonts.
pub(crate) fn deck_fonts<'e>(
    db: &dyn Db,
    build: Build<'_>,
    slides: &folio_core::pipeline::slides::Slides,
    stepped: impl IntoIterator<Item = &'e Extra>,
) -> Vec<OfficeFont> {
    if build.sample(db).is_some() {
        return Vec::new();
    }
    let mut gathered = Gathered::new(db, build);
    gathered.build(db, build, Scope::Document);
    let mut samples: Vec<(u32, HashSet<folio_component::Location>)> = Vec::new();
    for slide in &slides.slides {
        for page in folio_core::live::sample_pages(db, build, slide) {
            let index = match samples.iter().position(|(s, _)| *s == page.sample) {
                Some(i) => i,
                None => {
                    samples.push((page.sample, HashSet::new()));
                    samples.len() - 1
                }
            };
            let blocks = &mut samples[index].1;
            blocks.insert(slide.start);
            blocks.extend(slide.blocks.iter().copied());
        }
    }
    for (sample, blocks) in &samples {
        gathered.build(db, build.with_sample(db, *sample), Scope::Blocks(blocks));
    }
    for extra in stepped {
        gathered.extra(extra);
    }
    gathered.finish(db, build)
}

/// Which paragraphs of a build's text [`Gathered::build`] reads, of
/// those it does not only measure.
enum Scope<'a> {
    /// Every one: the document's and its footnotes'.
    All,
    /// The document's, without its footnotes.
    Document,
    /// Those of the document's blocks at these locations.
    Blocks(&'a HashSet<folio_component::Location>),
}

/// The faces of the families of a build's text, gathered.
struct Gathered<'a> {
    fonts: &'a folio_core::fonts::Fonts,
    families: Vec<Family>,
    /// Where text beside the body's paragraphs is first met: the
    /// document's root.
    root: Span,
}

impl<'a> Gathered<'a> {
    fn new(db: &'a dyn Db, build: Build<'_>) -> Self {
        Self {
            fonts: folio_core::fonts::fonts(db, build.project(db)),
            families: Vec::new(),
            root: folio_core::pipeline::step_styled(db, build)
                .map_or(Span::detached(), |s| s.root.span),
        }
    }

    /// The index of a family in [`Self::families`], added where new.
    fn family(&mut self, name: &str) -> usize {
        match self
            .families
            .iter()
            .position(|f| f.name.eq_ignore_ascii_case(name))
        {
            Some(i) => i,
            None => {
                self.families.push(Family {
                    name: name.to_owned(),
                    ..Family::default()
                });
                self.families.len() - 1
            }
        }
    }

    /// The text of a build in `scope`, but what it only measures.
    fn build(&mut self, db: &dyn Db, build: Build<'_>, scope: Scope<'_>) {
        let (Some(styled), Some(text)) = (
            folio_core::pipeline::step_styled(db, build),
            collect_text(db, build),
        ) else {
            return;
        };
        let props = &*styled.properties;
        let measured = Measured::of(text);
        // PowerPoint hyphenates nothing.
        let hyphens = matches!(scope, Scope::All);
        let within = match scope {
            Scope::All => None,
            Scope::Document => {
                let mut out = HashSet::new();
                within(&text.root, &HashSet::new(), true, &mut out);
                Some(out)
            }
            Scope::Blocks(blocks) => {
                let mut out = HashSet::new();
                within(&text.root, blocks, false, &mut out);
                Some(out)
            }
        };
        // With the text of the boxes of missing images, which stands in no
        // block.
        let within = within.map(|mut paragraphs: HashSet<usize>| {
            let boxes: Vec<usize> = (paragraphs.iter())
                .filter_map(|index| text.paragraphs.get(*index))
                .flat_map(|p| &p.objects)
                .filter_map(|o| Some(o.placeholder.as_ref()?.paragraph))
                .collect();
            paragraphs.extend(boxes);
            paragraphs
        });
        let written = text.paragraphs.iter().enumerate().filter(|(index, _)| {
            !measured.paragraphs.contains(index)
                && within.as_ref().is_none_or(|w| w.contains(index))
        });
        for (_, paragraph) in written {
            // An edit stops the walk between paragraphs (SPEC §2.3).
            db.unwind_if_revision_cancelled();
            self.paragraph(props, paragraph, hyphens);
        }
    }

    fn paragraph(&mut self, props: &Properties, paragraph: &CollectedParagraph, hyphens: bool) {
        let string = paragraph.paragraph.text.as_str();
        for (segment, info) in paragraph.paragraph.segments.iter().zip(&paragraph.segments) {
            if !matches!(segment.kind, SegmentKind::Text { .. }) {
                continue;
            }
            let Some(name) = first_family(props, &info.style) else {
                continue;
            };
            let index = self.family(&name);
            let Some(face) = info.face else { continue };
            let Some(font) = self.fonts.faces().get(face).and_then(|f| f.font()) else {
                continue;
            };
            let family = &mut self.families[index];
            let own = font
                .info()
                .families
                .iter()
                .any(|f| f.eq_ignore_ascii_case(&family.name));
            if !own {
                continue;
            }
            let range = segment.range.clone();
            let mut chars: Vec<char> = string
                .get(range.clone())
                .unwrap_or_default()
                .chars()
                .collect();
            // Office shows transformed letters: capitals it sets itself
            // and small letters written so (D-1339-1). Both are embedded.
            if let SegmentKind::Text { case, .. } = &segment.kind
                && *case != folio_text::Case::AsWritten
                && string.get(range.clone()).is_some()
            {
                folio_text::case::map_range(
                    string,
                    range.clone(),
                    *case,
                    segment.lang.as_ref(),
                    |c, _| chars.push(c),
                );
            }
            // A word broken at a line's end has a hyphen, written by Folio
            // over ruled lines or set by Word.
            let breaks = chars.contains(&'\u{ad}') || super::styles::hyphenates(props, &info.style);
            if hyphens && breaks {
                chars.push('-');
            }
            match family.faces.iter_mut().find(|(f, ..)| *f == face) {
                Some((_, set, _)) => set.extend(chars),
                None => family.faces.push((
                    face,
                    chars.into_iter().collect(),
                    span_at(paragraph, range.start),
                )),
            }
        }
    }

    fn extra(&mut self, extra: &Extra) {
        let index = self.family(&extra.family);
        let variant = folio_fonts::FontVariant {
            weight: if extra.bold { 700 } else { 400 },
            style: if extra.italic {
                folio_fonts::FontStyle::Italic
            } else {
                folio_fonts::FontStyle::Normal
            },
            ..folio_fonts::FontVariant::NORMAL
        };
        let Some(face) = self.fonts.select(&extra.family, variant) else {
            return;
        };
        let family = &mut self.families[index];
        match family.faces.iter_mut().find(|(f, ..)| *f == face) {
            Some((_, set, _)) => set.extend(extra.text.chars()),
            None => family.faces.push((
                face,
                extra.text.chars().collect(),
                extra.span.unwrap_or(self.root),
            )),
        }
    }

    /// The families, with their faces embedded where the manifest asks.
    fn finish(self, db: &dyn Db, build: Build<'_>) -> Vec<OfficeFont> {
        let embed = build.project(db).manifest(db).output.embed_fonts.v;
        let fonts = self.fonts;
        self.families
            .into_iter()
            .map(|family| {
                let (faces, incomplete) = if embed {
                    embedded(db, fonts, &family)
                } else {
                    (Vec::new(), false)
                };
                OfficeFont {
                    family: family.name,
                    faces,
                    incomplete,
                }
            })
            .collect()
    }
}

/// The paragraphs of `block` that are in one of `blocks`, or all of them
/// where `inside`.
fn within(
    block: &TextBlock,
    blocks: &HashSet<folio_component::Location>,
    inside: bool,
    out: &mut HashSet<usize>,
) {
    let inside = inside || blocks.contains(&block.location);
    for child in &block.children {
        match child {
            TextFlow::Block(child) => within(child, blocks, inside, out),
            TextFlow::Paragraph(index) if inside => {
                out.insert(*index);
            }
            TextFlow::Paragraph(_) => {}
        }
    }
}

/// The faces of a family to embed, one per slot: those whose licences
/// allow it, the others reported; and whether a face was left out, so
/// that recipients still need the family.
fn embedded(
    db: &dyn Db,
    fonts: &folio_core::fonts::Fonts,
    family: &Family,
) -> (Vec<EmbeddedFace>, bool) {
    let mut out = Vec::new();
    let mut incomplete = false;
    for style in OfficeStyle::ALL {
        let mut chosen: Option<(u16, usize, Span)> = None;
        // The digits, which Word and PowerPoint compute for page and slide
        // numbers, references and sequence fields after Folio has.
        let mut chars: BTreeSet<char> = ('0'..='9').collect();
        for (face, set, span) in &family.faces {
            let Some(font) = fonts.faces()[*face].font() else {
                continue;
            };
            let variant = font.info().variant;
            let italic = variant.style != folio_fonts::FontStyle::Normal;
            if OfficeStyle::of(variant.weight, italic) != style {
                continue;
            }
            chars.extend(set.iter().copied());
            let distance = variant.weight.abs_diff(style.weight());
            if chosen.is_none_or(|(d, f, _)| (distance, *face) < (d, f)) {
                chosen = Some((distance, *face, *span));
            }
        }
        let Some((_, face, span)) = chosen else {
            continue;
        };
        let Some(font) = fonts.faces()[face].font() else {
            continue;
        };
        let chars: Vec<char> = chars.into_iter().collect();
        let postscript = &font.info().postscript_name;
        let made = office_face(&font, &chars, &family.name, style);
        incomplete |= made.is_err();
        match made {
            Ok(made) => out.push(EmbeddedFace {
                slot: slot(style),
                data: made.data,
                subset: made.subset,
            }),
            Err(EmbedError::Restricted) => diag::report(
                db,
                Diagnostic::error(
                    span,
                    eco_format!(
                        "the licence of `{postscript}` ({}) forbids embedding it, so the \
                         Office file cannot embed it",
                        family.name
                    ),
                )
                .with_code(CODE)
                .with_hint(eco_format!(
                    "choose a font whose licence allows embedding for this text, or turn off \
                     `embed-fonts` in `[output]` of `folio.toml`, so that recipients need `{}` \
                     installed",
                    family.name
                )),
            ),
            Err(EmbedError::Cff) => diag::report(
                db,
                Diagnostic::warning(
                    span,
                    eco_format!(
                        "`{postscript}` ({}) is not embedded: its outlines are CFF, and Word \
                         and PowerPoint embed only TrueType outlines",
                        family.name
                    ),
                )
                .with_code(CODE_CFF)
                .with_hint(eco_format!(
                    "recipients need `{}` installed, or a TrueType version of it; the export \
                     report lists it",
                    family.name
                )),
            ),
            Err(error) => diag::report(
                db,
                Diagnostic::warning(span, eco_format!("`{postscript}` is not embedded: {error}"))
                    .with_code(CODE)
                    .with_hint(eco_format!(
                        "recipients need `{}` installed; the export report lists it",
                        family.name
                    )),
            ),
        }
    }
    (out, incomplete)
}
