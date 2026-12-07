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
//! A face whose licence forbids embedding is an error at the first text
//! set in it (`embed-fonts`), naming the family and what to do; one that
//! cannot be read for embedding is a warning, and the file names it
//! without embedding it.

use std::collections::BTreeSet;

use ecow::eco_format;
use folio_component::Value;
use folio_core::db::{Build, Db};
use folio_core::diag::{self, Diagnostic};
use folio_core::style::{ComputedStyle, Properties};
use folio_core::text::{CollectedParagraph, collect_text};
use folio_fonts::{EmbedError, OfficeStyle, office_face};
use folio_ooxml::fonts::{EmbeddedFace, FaceSlot, OfficeFont};
use folio_syntax::Span;
use folio_text::SegmentKind;

/// The diagnostic code of a face that cannot be embedded.
pub(crate) const CODE: &str = "embed-fonts";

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

/// The families a DOCX or PPTX build's text names, in the order the text
/// first names them, each with the faces embedded for it where the
/// manifest asks for embedding.
pub(crate) fn office_fonts(db: &dyn Db, build: Build<'_>) -> Vec<OfficeFont> {
    let project = build.project(db);
    let embed = project.manifest(db).output.embed_fonts.v;
    let (Some(styled), Some(text)) = (
        folio_core::pipeline::step_styled(db, build),
        collect_text(db, build),
    ) else {
        return Vec::new();
    };
    let props = &*styled.properties;
    let fonts = folio_core::fonts::fonts(db, project);
    let mut families: Vec<Family> = Vec::new();
    for paragraph in &text.paragraphs {
        let string = paragraph.paragraph.text.as_str();
        for (segment, info) in paragraph.paragraph.segments.iter().zip(&paragraph.segments) {
            if !matches!(segment.kind, SegmentKind::Text { .. }) {
                continue;
            }
            let Some(name) = first_family(props, &info.style) else {
                continue;
            };
            let index = match families
                .iter()
                .position(|f| f.name.eq_ignore_ascii_case(&name))
            {
                Some(i) => i,
                None => {
                    families.push(Family {
                        name,
                        ..Family::default()
                    });
                    families.len() - 1
                }
            };
            let Some(face) = info.face else { continue };
            let Some(font) = fonts.faces().get(face).and_then(|f| f.font()) else {
                continue;
            };
            let family = &mut families[index];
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

    families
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

/// The faces of a family to embed, one per slot: those whose licences
/// allow it, the others reported.
fn embedded(db: &dyn Db, fonts: &folio_core::fonts::Fonts, family: &Family) -> Vec<EmbeddedFace> {
    let mut out = Vec::new();
    for style in OfficeStyle::ALL {
        let mut chosen: Option<(u16, usize, Span)> = None;
        let mut chars: BTreeSet<char> = BTreeSet::new();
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
