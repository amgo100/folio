//! What collecting reads of slides, and the slides of a handout (SPEC
//! §10.4).

use std::collections::HashSet;

use ecow::{EcoString, eco_format};
use folio_component::{BODY, ElementKind, Location, Target, Value};

use crate::diag::Diagnostic;
use crate::eval::{self, Content, Element, Node};
use crate::pipeline::steps::ControlKind;
use crate::style::StyledNode;
use crate::style::builtin_id;

use super::Collector;
use super::role::is_builtin;
use super::types::TextSlide;

impl Collector<'_> {
    /// The build's slides, if it is a deck.
    fn slides(&self) -> Option<&crate::pipeline::slides::Slides> {
        crate::pipeline::sequence(self.db, self.build)
            .as_ref()?
            .slides
            .as_deref()
    }

    /// Whether what is collected now is on a slide: a `#slide`, or an
    /// element its component makes one (SPEC §11.3).
    pub(super) fn on_slide(&self) -> bool {
        self.slides().is_some_and(|slides| {
            let mut starts = slides.slides.iter().map(|slide| slide.start);
            starts.any(|start| self.blocks.iter().any(|b| b.location == start))
        })
    }

    /// Whether the steps of a slide show `a` and `b`, siblings, alike
    /// (SPEC §10.1), so that one paragraph can hold both.
    pub(super) fn share_steps(&self, a: &Element, b: &Element) -> bool {
        let Some(slides) = self.slides().filter(|_| self.on_slide()) else {
            return true;
        };
        let of = |element: &Element| -> Vec<_> {
            let controls = slides.slides.iter().flat_map(|slide| &slide.controls);
            controls
                .filter(|control| {
                    control.location == element.location
                        && !matches!(control.kind, ControlKind::Alert | ControlKind::Pause)
                })
                .map(|control| &control.steps)
                .collect()
        };
        of(a) == of(b)
    }

    /// A slide of a handout (SPEC §10.4): a paragraph that holds its
    /// picture, described by the text of its first heading.
    pub(super) fn handout_slide(&mut self, element: &Element, node: &StyledNode) {
        self.handout_slides += 1;
        // The slide in the deck of the handout, which numbers it and says
        // what its last step, which the picture shows, leaves out.
        let deck =
            crate::pipeline::sequence(self.db, self.build.base(self.db).deck_of_handout(self.db))
                .as_ref()
                .and_then(|sequenced| sequenced.slides.clone());
        let found = deck.as_ref().and_then(|deck| {
            let index = deck
                .slides
                .iter()
                .position(|slide| slide.start == element.location)?;
            Some((index, &deck.slides[index]))
        });
        let number = found.map_or(self.handout_slides, |(index, _)| index + 1);
        let unseen: HashSet<Location> = found
            .map(|(_, slide)| {
                let state = slide.state(slide.flat_step().unwrap_or(slide.steps));
                state.absent.into_iter().chain(state.hidden).collect()
            })
            .unwrap_or_default();
        let languages = crate::style::languages(self.db, self.build);
        let alt = first_heading(element, &unseen, languages)
            .map(|title| title.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|title| !title.is_empty())
            .map_or_else(|| eco_format!("Slide {number}"), EcoString::from);
        let slide = TextSlide {
            width: node
                .style
                .value(self.props, builtin_id!("width"))
                .cloned()
                .unwrap_or(Value::Auto),
            alt,
        };
        // PowerPoint does not show a handout's slides: a deck's slides are
        // its own (SPEC §10.4).
        if self.build.target(self.db) == Target::Pptx {
            self.report_once(
                EcoString::from("handout-pptx"),
                Diagnostic::warning(
                    element.span,
                    "a PowerPoint file does not show the slides of a handout, so it leaves them out",
                )
                .with_hint(
                    "build the handout as a PDF or a Word document, or the deck as a PowerPoint \
                     file",
                ),
            );
        }
        let mut builder = self.builder();
        builder.slide_object(&node.style, element, node.location, slide);
        self.finish(builder, &node.style, element);
    }
}

/// The plain text of the first heading a slide holds, as the description
/// of its picture in a handout (SPEC §10.4), without what its picture does
/// not show: the elements at `unseen` and all they hold, notes and speaker
/// notes; `None` where it holds no such heading.
pub(super) fn first_heading(
    element: &Element,
    unseen: &HashSet<Location>,
    languages: &crate::style::Languages,
) -> Option<EcoString> {
    fn skipped(element: &Element, unseen: &HashSet<Location>) -> bool {
        unseen.contains(&element.location)
            || element.kind == ElementKind::Note
            || is_builtin(&element.name, "speaker")
    }
    fn find(
        content: &Content,
        unseen: &HashSet<Location>,
        languages: &crate::style::Languages,
    ) -> Option<EcoString> {
        for node in content.nodes() {
            let Node::Element(element) = node else {
                continue;
            };
            if skipped(element, unseen) {
                continue;
            }
            if is_builtin(&element.name, "heading") {
                let Some(eval::Value::Content(body)) = element.field(BODY) else {
                    return Some(EcoString::new());
                };
                let at = crate::style::TextPlace::new(element.location, BODY);
                let skipped = |element: &Element| skipped(element, unseen);
                return Some(body.shown_text_without(languages, &at, &skipped));
            }
            for (_, value) in element.fields.iter() {
                if let eval::Value::Content(body) = value
                    && let Some(found) = find(body, unseen, languages)
                {
                    return Some(found);
                }
            }
        }
        None
    }
    element.fields.iter().find_map(|(_, value)| match value {
        eval::Value::Content(body) => find(body, unseen, languages),
        _ => None,
    })
}
