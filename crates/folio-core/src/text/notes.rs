//! What is collected into a tree of its own or beside the flow: footnotes
//! (SPEC §7.8), margin blocks (SPEC §7.6) and spaces (SPEC §6.3).

use ecow::eco_format;
use folio_component::{BODY, ElementKind};

use crate::diag::{self, Diagnostic};
use crate::eval::{self, Element, Node};
use crate::locate::StyledChildren;
use crate::style::StyledNode;
use crate::variants::select::{Measure, Space};

use super::builder::Builder;
use super::role::{LayoutRole, declared_role, is_builtin};
use super::types::{TextBlock, TextFlow, TextSource, TextSpace};
use super::{Collector, Pending};

impl Collector<'_> {
    /// Collects a block that stands in the margin beside the flow it is
    /// written in (`placement: margin`, SPEC §7.6): a block of its parent,
    /// which layout takes out of the flow as it does a float. Inside a note
    /// it is a block of the note, which stands in the margin or at the foot
    /// already. In a table cell or a float no margin column sets it.
    pub(super) fn margin_block(&mut self, element: &Element, node: &StyledNode) {
        let declared = declared_role(element) == LayoutRole::Margin;
        if self.in_note {
            if declared {
                self.note_in_note(element, true);
            } else {
                self.noting = Some(element.location);
                self.staying = Some(element.location);
                self.element(element, node);
            }
            return;
        }
        let within = match (self.in_table_cell(), self.in_float()) {
            (true, _) => Some("a table cell"),
            (_, true) if !declared => Some("a float"),
            _ => None,
        };
        if let Some(within) = within {
            // In every target: its content is in none.
            if !self
                .reported
                .insert(eco_format!("margin-within:{:?}", element.location))
            {
                return;
            }
            diag::report(
                self.db,
                Diagnostic::error(
                    element.span,
                    eco_format!(
                        "this `{}` is placed in the margin from inside {within}, where no margin \
                         column sets it",
                        element.name
                    ),
                )
                .with_hint("move it out into the text, or set it there with `placement: here`"),
            );
            return;
        }
        let in_note = std::mem::replace(&mut self.in_note, true);
        let markers = std::mem::take(&mut self.markers);
        self.noting = Some(element.location);
        self.element(element, node);
        self.markers = markers;
        self.in_note = in_note;
    }

    /// Collects a paragraph the document model made of nothing but notes
    /// and blocks that show nothing in its line: what stands between two
    /// blocks, such as a margin note on its own, stands beside the flow or
    /// in it as a block, and leaves no empty line. `false`, with nothing
    /// collected, for any other element, and for a note whose number its
    /// anchor shows.
    pub(super) fn anchors_only(&mut self, element: &Element, node: &StyledNode) -> bool {
        if self.in_note
            || !is_builtin(&element.name, "paragraph")
            || node.template.is_some()
            || !self.markers.is_empty()
            || self.resolution.marker(element.location).is_some()
            || self.spaces.contains_key(&(element.location, None))
            || self.in_table_cell()
            || self.in_float()
        {
            return false;
        }
        let Some(eval::Value::Content(body)) = element.field(BODY) else {
            return false;
        };
        let mut kids = StyledChildren::new(node);
        let mut found = Vec::new();
        for child in body.nodes() {
            match child {
                Node::Space(_) => {}
                Node::Element(child)
                    if child.kind != ElementKind::Inline
                        && !is_builtin(&child.name, "footnote") =>
                {
                    let Some(styled) = kids.element(child) else {
                        return false;
                    };
                    let marked = self
                        .resolution
                        .marker(child.location)
                        .is_some_and(|m| m.part.is_none() && !m.text.is_empty());
                    if self.resolution.is_left_out(child.location)
                        || (marked
                            && child.kind == ElementKind::Note
                            && self.role(child, &styled.style) == LayoutRole::Margin)
                    {
                        return false;
                    }
                    found.push((child, styled));
                }
                _ => return false,
            }
        }
        if found.is_empty() {
            return false;
        }
        for (child, styled) in found {
            self.element(child, styled);
        }
        true
    }

    /// Warns of a note inside a note, which is not placed: a margin note
    /// (`margin`) or a footnote.
    pub(super) fn note_in_note(&mut self, element: &Element, margin: bool) {
        // A margin note, a declared one too, names itself (#1334).
        let (message, hint) = match margin {
            false => (
                "a footnote inside a footnote is not placed, so the output shows only its marker",
                "write its text into the outer footnote",
            ),
            true => (
                "a margin note inside a note is not placed, so the output shows only its marker",
                "write its text into the outer note",
            ),
        };
        self.report_once(
            "footnote-in-footnote".into(),
            Diagnostic::warning(element.span, message).with_hint(hint),
        );
    }

    /// Records a space of `element` (SPEC §6.3), with the block of the
    /// content it measures, collected into a tree of its own, in no block
    /// of the document's, as a footnote's blocks are; markers waiting for
    /// a paragraph do not reach it.
    pub(super) fn space(&mut self, space: &Space, element: &Element) {
        let measure = space.measure.as_ref().and_then(|measure| {
            let blocks = std::mem::take(&mut self.blocks);
            let root = self.root.take();
            let markers = std::mem::take(&mut self.markers);
            match measure {
                Measure::Element(shown, node) => {
                    let measuring = self.measuring.replace(element.location);
                    self.element(shown, node);
                    self.measuring = measuring;
                }
                Measure::Part(content, node) => {
                    let mut kids = StyledChildren::new(node);
                    self.open(&node.style, element, space.part.clone());
                    let owner = self.own(element);
                    // The part's marker starts it, as where it is shown.
                    if let Some(marker) = self.resolution.marker(element.location)
                        && marker.part == space.part
                    {
                        self.markers.push(Pending {
                            text: marker.text.clone(),
                            style: node.style.clone(),
                            look: node.marker_style().clone(),
                            span: element.span,
                            location: element.location,
                        });
                    }
                    self.content(content, &node.style, element, &mut kids);
                    self.markers.clear();
                    self.owner = owner;
                    self.close();
                }
                // As the template places it where it is shown (D-880-1).
                Measure::Node(measured) => {
                    let placed = std::mem::take(&mut self.placed);
                    let owner = self.own(element);
                    self.template_block_at(
                        &measured.element,
                        &measured.node,
                        &measured.block,
                        space.location,
                    );
                    self.owner = owner;
                    self.placed = placed;
                }
            }
            let measured = self.root.take();
            self.root = root;
            self.blocks = blocks;
            self.markers = markers;
            measured
        });
        self.measured.push(TextSpace {
            location: space.location,
            part: space.part.clone(),
            kind: space.kind,
            measure,
        });
    }

    /// Collects the blocks of footnote `index` into a tree of their own,
    /// whose root is the footnote's block (SPEC §7.8). The block, and the
    /// marker before the note, take the note's style, which inherits from
    /// the document rather than from the anchor, but for the anchor's
    /// `lang`, and its `font` in another language
    /// ([`StyledNode::note_style`]).
    pub(super) fn note(&mut self, element: &Element, node: &StyledNode, index: usize) {
        let restyled;
        let node = match node.note_style() {
            Some(note) => {
                // The note's own marker, last, stands for the anchor's.
                let mut children = node.children.clone();
                children.extend(note.children.iter().cloned());
                restyled = StyledNode {
                    style: note.style.clone(),
                    children,
                    ..node.clone()
                };
                &restyled
            }
            None => node,
        };
        let blocks = std::mem::take(&mut self.blocks);
        let root = self.root.take();
        let markers = std::mem::take(&mut self.markers);
        let in_note = std::mem::replace(&mut self.in_note, true);
        self.noting = Some(element.location);
        self.element(element, node);
        self.in_note = in_note;
        let note = self.root.take();
        let mark = note
            .as_ref()
            .and_then(|note| self.continuation(note, element));
        self.continued[index] = mark;
        self.root = root;
        self.blocks = blocks;
        self.markers = markers;
        self.notes[index] = note;
    }

    /// The paragraph of the mark that starts the part of a footnote that
    /// runs onto the next page: the word `continued` in the language and
    /// style of the note's first paragraph (SPEC §7.8). Called with no
    /// block open, so that the paragraph is in none.
    fn continuation(&mut self, note: &TextBlock, element: &Element) -> Option<usize> {
        fn first(block: &TextBlock) -> Option<usize> {
            block.children.iter().find_map(|child| match child {
                TextFlow::Paragraph(i) => Some(*i),
                TextFlow::Block(b) => first(b),
            })
        }
        let style = self.pending.get(first(note)?)?.style.clone();
        let lang = self.settings(&style, element.span).lang;
        let word = crate::locale::word(&lang, "continued")?;
        let mut builder = Builder::default();
        builder.push_part(word.text, &style, element.span, TextSource::WHOLE, false);
        let index = self.pending.len();
        self.finish(builder, &style, element);
        (self.pending.len() > index).then_some(index)
    }
}
