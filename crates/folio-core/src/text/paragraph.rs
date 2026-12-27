//! Finishing a paragraph: its segments, fonts and the settings that shaping
//! reads, with the warnings about its style.

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{Location, QualifiedName, Value};
use folio_syntax::Span;
use folio_text::{Feature, Lang, Paragraph, Segment, SegmentKind, TextFont};

use crate::diag::{self, Diagnostic};
use crate::eval::Element;
use crate::fonts::Request;
use crate::style::ComputedStyle;
use crate::style::builtin_id;

use super::Collector;
use super::builder::{Builder, PieceKind};
use super::types::{CollectedParagraph, SegmentStyle, TextFlow, TextSource};

/// What shaping and breaking read of a style.
#[derive(Clone)]
pub(super) struct Settings {
    pub(super) lang: Lang,
    hyphenate: bool,
    features: EcoVec<Feature>,
    /// The case letters are set in (`text-transform`, D-1339-1).
    case: folio_text::Case,
}

impl Collector<'_> {
    /// Warns, once per build and element, that layout does not draw an
    /// element yet, so the output leaves it out (SPEC §7.9): the boxes of
    /// content that no stage lays out (#214).
    pub(super) fn not_laid_out(&mut self, element: &Element) {
        let name = &element.name;
        let message = eco_format!("`{name}` is not laid out yet, so the output leaves it out");
        self.report_once(
            eco_format!("not-laid-out:{name}"),
            Diagnostic::warning(element.span, message)
                .with_hint("this version of Folio checks it but does not draw it"),
        );
    }

    /// Warns, once per build and element, that an inline element other
    /// than an image or a drawing, or the slide of a deck, has a `width`,
    /// which sizes neither (SPEC §7.2, §7.9). The style stage warns at a declaration in a rule whose subject names the
    /// element; this warns of the widths of elements it did not name, such
    /// as an element's own hint or a class rule's, which the style stage
    /// cannot judge. An element it named is not reported here again, even
    /// where its width comes from another rule.
    pub(super) fn check_width(&mut self, element: &Element, style: &ComputedStyle) {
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
    pub(super) fn builder(&mut self) -> Builder {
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
    pub(super) fn finish(&mut self, builder: Builder, style: &ComputedStyle, owner: &Element) {
        self.finish_as(builder, style, owner.span, owner.location);
    }

    /// As [`Self::finish`], for the content of the element instance at
    /// `location`, written at `span`.
    pub(super) fn finish_as(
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
    pub(super) fn segments_of(
        &mut self,
        builder: &Builder,
    ) -> (EcoVec<Segment>, EcoVec<SegmentStyle>) {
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
    pub(super) fn settings(&mut self, style: &ComputedStyle, span: Span) -> Settings {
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
    pub(super) fn float_hints(&mut self, element: &Element, style: &ComputedStyle) {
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

    pub(super) fn report_once(&mut self, key: EcoString, diagnostic: Diagnostic) {
        if self.laid_out && self.reported.insert(key) {
            diag::report(self.db, diagnostic);
        }
    }
}

/// The case a computed `text-transform` sets letters in (D-1339-1).
pub(crate) fn case_of(value: Option<&Value>) -> folio_text::Case {
    match value {
        Some(Value::Keyword(k)) if k.as_str() == "uppercase" => folio_text::Case::Upper,
        Some(Value::Keyword(k)) if k.as_str() == "lowercase" => folio_text::Case::Lower,
        _ => folio_text::Case::AsWritten,
    }
}
