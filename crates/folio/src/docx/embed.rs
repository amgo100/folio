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
//! Text beside the body's paragraphs, such as headers and footers, is set
//! in the face its family has for its weight and style. Every subset has
//! the digits, since Office computes the numbers of fields itself.
//!
//! Only text the file holds counts (#1034): not the content that a space
//! of `hidden` or `answer-space` only measures ([`Measured`]), and in a
//! deck, also the text of the slides of its live regions' samples, which
//! builds of their own set ([`deck_fonts`]).
//!
//! A face whose licence forbids embedding is an error at the first text
//! set in it (`embed-fonts`), naming the family and what to do; one that
//! cannot be read for embedding is a warning, and the file names it
//! without embedding it.

use std::collections::{BTreeSet, HashSet};

use ecow::eco_format;
use folio_component::Value;
use folio_core::db::{Build, Db};
use folio_core::diag::{self, Diagnostic};
use folio_core::style::{ComputedStyle, Properties};
use folio_core::text::{Collected, CollectedParagraph, TextBlock, TextFlow, collect_text};
use folio_fonts::{EmbedError, OfficeStyle, office_face};
use folio_ooxml::fonts::{EmbeddedFace, FaceSlot, OfficeFont};
use folio_syntax::Span;
use folio_text::SegmentKind;

/// The diagnostic code of a face that cannot be embedded.
pub(crate) const CODE: &str = "embed-fonts";

/// What the text stage collects that no writer writes: the content a
/// space of `hidden` or `answer-space` measures (`TextSpace::measure`),
/// whose height layout needs but whose text no output holds (#1012,
/// #1034). The leak check and the fonts of Office files both leave it
/// out.
#[derive(Debug, Default)]
pub(crate) struct Measured {
    /// The paragraphs of the measured blocks, as indices into
    /// [`Collected::paragraphs`], with those of the footnotes anchored in
    /// them and the marks of their parts continued on a next page.
    pub paragraphs: HashSet<usize>,
    /// The footnotes anchored in measured paragraphs, as indices into
    /// [`Collected::notes`].
    pub notes: HashSet<usize>,
}

impl Measured {
    /// What `collected` holds only for measuring.
    pub(crate) fn of(collected: &Collected) -> Self {
        let mut out = Self::default();
        for space in &collected.spaces {
            if let Some(block) = &space.measure {
                out.block(block, collected);
            }
        }
        out
    }

    fn block(&mut self, block: &TextBlock, collected: &Collected) {
        for child in &block.children {
            match child {
                TextFlow::Block(child) => self.block(child, collected),
                TextFlow::Paragraph(index) => {
                    self.paragraphs.insert(*index);
                    let anchors = collected.paragraphs.get(*index).map(|p| &p.notes);
                    for anchor in anchors.into_iter().flatten() {
                        if self.notes.insert(anchor.note)
                            && let Some(note) = collected.notes.get(anchor.note)
                        {
                            self.block(note, collected);
                            // And the mark of its part continued on the
                            // next page, which carries its instance.
                            if let Some(Some(mark)) = collected.continued.get(anchor.note) {
                                self.paragraphs.insert(*mark);
                            }
                        }
                    }
                }
            }
        }
    }
}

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

/// Text the file holds beside the body's paragraphs, such as that of
/// headers and footers: its family, whether it is bold and italic, and
/// the text.
pub(crate) struct Extra {
    pub family: String,
    pub bold: bool,
    pub italic: bool,
    pub text: String,
}

/// The text of a Word document's headers and footers, by the family its
/// runs and fields name, the theme's body font where they name none.
pub(crate) fn furniture(docx: &folio_ooxml::docx::Docx) -> Vec<Extra> {
    use folio_ooxml::docx::{FontRef, Inline, RunFormat};
    use folio_ooxml::theme::FontSlot;
    let family = |format: &RunFormat| match &format.font {
        Some(FontRef::Major) => docx.theme.font(FontSlot::Major).to_owned(),
        Some(FontRef::Family(family)) => family.clone(),
        Some(FontRef::Minor) | None => docx.theme.font(FontSlot::Minor).to_owned(),
    };
    let mut out = Vec::new();
    for section in &docx.sections {
        for parts in [&section.headers, &section.footers] {
            for paragraph in parts.default.iter().chain(&parts.first).chain(&parts.even) {
                for inline in &paragraph.content {
                    let (format, text) = match inline {
                        Inline::Run(run) => (&run.format, &run.text),
                        Inline::Field(field) => (&field.format, &field.result),
                        _ => continue,
                    };
                    out.push(Extra {
                        family: family(format),
                        bold: format.bold == Some(true),
                        italic: format.italic == Some(true),
                        text: text.clone(),
                    });
                }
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
    gathered.build(db, build, None);
    for extra in extra {
        gathered.extra(extra);
    }
    gathered.finish(db, build)
}

/// The families of a PowerPoint deck's text, as [`office_fonts`] gives
/// them: those of the build's text but what it only measures, and of the
/// slides of the samples of its live regions (SPEC §10.6), which the deck
/// writes after their slides from builds of their own. A sample's deck
/// is made only for its slides, and has no fonts.
pub(crate) fn deck_fonts(
    db: &dyn Db,
    build: Build<'_>,
    slides: &folio_core::pipeline::slides::Slides,
) -> Vec<OfficeFont> {
    if build.sample(db).is_some() {
        return Vec::new();
    }
    let mut gathered = Gathered::new(db, build);
    gathered.build(db, build, None);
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
        gathered.build(db, build.with_sample(db, *sample), Some(blocks));
    }
    gathered.finish(db, build)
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

    /// The text of a build but what it only measures; with `blocks`, only
    /// that of those blocks.
    fn build(
        &mut self,
        db: &dyn Db,
        build: Build<'_>,
        blocks: Option<&HashSet<folio_component::Location>>,
    ) {
        let (Some(styled), Some(text)) = (
            folio_core::pipeline::step_styled(db, build),
            collect_text(db, build),
        ) else {
            return;
        };
        let props = &*styled.properties;
        let measured = Measured::of(text);
        let within = blocks.map(|blocks| {
            let mut out = HashSet::new();
            within(&text.root, blocks, false, &mut out);
            out
        });
        let written = text.paragraphs.iter().enumerate().filter(|(index, _)| {
            !measured.paragraphs.contains(index)
                && within.as_ref().is_none_or(|w| w.contains(index))
        });
        for (_, paragraph) in written {
            self.paragraph(props, paragraph);
        }
    }

    fn paragraph(&mut self, props: &Properties, paragraph: &CollectedParagraph) {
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
            let chars = string.get(range.clone()).unwrap_or_default().chars();
            match family.faces.iter_mut().find(|(f, ..)| *f == face) {
                Some((_, set, _)) => set.extend(chars),
                None => family
                    .faces
                    .push((face, chars.collect(), span_at(paragraph, range.start))),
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
            None => family
                .faces
                .push((face, extra.text.chars().collect(), self.root)),
        }
    }

    /// The families, with their faces embedded where the manifest asks.
    fn finish(self, db: &dyn Db, build: Build<'_>) -> Vec<OfficeFont> {
        let embed = build.project(db).manifest(db).output.embed_fonts.v;
        let fonts = self.fonts;
        self.families
            .into_iter()
            .map(|family| {
                let faces = if embed {
                    embedded(db, fonts, &family)
                } else {
                    Vec::new()
                };
                OfficeFont {
                    family: family.name,
                    faces,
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
/// allow it, the others reported.
fn embedded(db: &dyn Db, fonts: &folio_core::fonts::Fonts, family: &Family) -> Vec<EmbeddedFace> {
    let mut out = Vec::new();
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
        match office_face(&font, &chars, &family.name, style) {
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
    out
}
