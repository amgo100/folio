//! Speaker notes as a presenter view shows them (SPEC §10.1, §11.4,
//! D-2279-1): their blocks, with emphasis, lists, links and formulas, and
//! the plain paragraphs of the same text.

use std::collections::HashMap;

use folio_component::{ElementKind, Location};
use folio_core::db::{Build, Db};
use folio_core::eval::{Content, Element, Node, Run, Value};
use folio_core::model::is_block;
use folio_core::style::TextPlace;

use super::{
    NoteBlock, NoteItem, NoteMath, NoteRun, NoteSource, StagedNote, collapse, element_text,
};
use crate::World;

/// The speaker notes of `elements` by their locations, each without its
/// steps.
pub(super) fn read(
    world: Option<&World>,
    db: &dyn Db,
    build: Build<'_>,
    elements: &[&Element],
) -> HashMap<Location, StagedNote> {
    let mut reader = Reader {
        db,
        build,
        formulas: Vec::new(),
    };
    let mut notes: HashMap<Location, StagedNote> = HashMap::new();
    for element in elements {
        let mut blocks = Vec::new();
        reader.fields(element, None, &mut blocks);
        // A `#speaker`'s blocks are a paragraph each (D-1014-4); another
        // note element is one.
        let mut paragraphs = Vec::new();
        if folio_core::model::is_speaker(&element.name) {
            plain(&blocks, &mut paragraphs);
        } else {
            paragraphs.push(element_text(db, build, element));
        }
        paragraphs.retain(|text| !text.is_empty());
        let at = world.and_then(|world| crate::diag::locate(world, element.span.into()));
        let source = at.map(|at| NoteSource {
            path: at.path.to_string(),
            range: at.bytes,
        });
        let note = StagedNote {
            steps: None,
            paragraphs,
            blocks,
            source,
        };
        notes.insert(element.location, note);
    }
    // The styles of the formulas are found in one walk of the tree.
    let formulas: Vec<&Element> = reader.formulas.iter().collect();
    let mathml = folio_core::text::mathml_of(db, build, &formulas);
    let source = |element: &Element| {
        let world = world?;
        let at = crate::diag::locate(world, element.span.into())?;
        let source = crate::diag::Files::source(world, at.id)?;
        Some(source.text().get(at.bytes)?.to_owned())
    };
    // In the order they were read, which is that of the walk below.
    let mut formulas = formulas.into_iter().map(|element| NoteMath {
        source: source(element),
        mathml: mathml.get(&element.location).cloned(),
        display: element.kind == ElementKind::Block,
    });
    for element in elements {
        if let Some(note) = notes.get_mut(&element.location) {
            give(&mut note.blocks, &mut formulas);
        }
    }
    notes
}

/// Gives the formulas of blocks, in order, what they are.
fn give(blocks: &mut [NoteBlock], formulas: &mut impl Iterator<Item = NoteMath>) {
    for block in blocks {
        match block {
            NoteBlock::Paragraph { runs } | NoteBlock::Heading { runs, .. } => {
                for run in runs.iter_mut().filter(|run| run.math.is_some()) {
                    run.math = formulas.next();
                }
            }
            NoteBlock::List { items } => {
                for item in items {
                    give(&mut item.blocks, formulas);
                }
            }
        }
    }
}

/// The text of blocks, a paragraph each.
pub(super) fn plain(blocks: &[NoteBlock], out: &mut Vec<String>) {
    for block in blocks {
        match block {
            NoteBlock::Paragraph { runs } | NoteBlock::Heading { runs, .. } => {
                let text: String = runs.iter().map(|run| run.text.as_str()).collect();
                out.push(collapse(&text));
            }
            NoteBlock::List { items } => {
                for item in items {
                    plain(&item.blocks, out);
                }
            }
        }
    }
}

/// What reads the notes of a build.
struct Reader<'a> {
    db: &'a dyn Db,
    build: Build<'a>,
    /// The formulas read, in order.
    formulas: Vec<Element>,
}

impl Reader<'_> {
    /// The blocks of an element's content fields.
    fn fields(&mut self, element: &Element, at: Option<&TextPlace<'_>>, out: &mut Vec<NoteBlock>) {
        for (name, value) in element.fields.iter() {
            if let Value::Content(content) = value {
                let within = match at {
                    Some(at) => at.inside(element.location, name),
                    None => TextPlace::new(element.location, name),
                };
                self.blocks(content, &within, out);
            }
        }
    }

    /// The blocks of content: one for each block that holds no blocks, and
    /// one for each run of inline content between blocks.
    fn blocks(&mut self, content: &Content, at: &TextPlace<'_>, out: &mut Vec<NoteBlock>) {
        let mut inline: Vec<Node> = Vec::new();
        for node in content.nodes() {
            match node {
                Node::Element(element) if is_block(element.kind) => {
                    self.flush(&mut inline, at, out);
                    self.block(element, at, out);
                }
                Node::Parbreak(_) => self.flush(&mut inline, at, out),
                _ => inline.push(node.clone()),
            }
        }
        self.flush(&mut inline, at, out);
    }

    /// A paragraph of the inline content gathered, if it has text.
    fn flush(&mut self, inline: &mut Vec<Node>, at: &TextPlace<'_>, out: &mut Vec<NoteBlock>) {
        let content: Content = inline.drain(..).collect();
        let runs = self.runs(&content, at);
        if !runs.is_empty() {
            out.push(NoteBlock::Paragraph { runs });
        }
    }

    fn block(&mut self, element: &Element, at: &TextPlace<'_>, out: &mut Vec<NoteBlock>) {
        let name = match element.name.namespace {
            None => element.name.name.as_str(),
            Some(_) => "",
        };
        match name {
            // A display formula and a block of code read as they do in a
            // line.
            "math" | "raw" => {
                let mut shown = element.clone();
                shown.kind = ElementKind::Inline;
                let content = Content::from_iter([Node::Element(shown)]);
                let formulas = self.formulas.len();
                let runs = self.runs(&content, at);
                for formula in &mut self.formulas[formulas..] {
                    formula.kind = ElementKind::Block;
                }
                if !runs.is_empty() {
                    out.push(NoteBlock::Paragraph { runs });
                }
            }
            "heading" => {
                let Some(Value::Content(body)) = element.field("body") else {
                    return;
                };
                let runs = self.runs(body, &at.inside(element.location, "body"));
                let level = match element.field("level") {
                    Some(Value::Int(level)) => *level,
                    _ => 1,
                };
                if !runs.is_empty() {
                    out.push(NoteBlock::Heading { level, runs });
                }
            }
            "list" | "enum" => {
                let Some(Value::Content(body)) = element.field("body") else {
                    return;
                };
                let within = at.inside(element.location, "body");
                let mut items = Vec::new();
                let mut count = 0;
                for node in body.nodes() {
                    let Node::Element(item) = node else { continue };
                    // As Resolve counts them (SPEC §4.5).
                    count = match item.field("number") {
                        Some(Value::Int(number)) => u64::try_from(*number).unwrap_or(0),
                        _ => count + 1,
                    };
                    let mut blocks = Vec::new();
                    self.fields(item, Some(&within), &mut blocks);
                    if !blocks.is_empty() {
                        items.push(NoteItem {
                            number: (name == "enum").then_some(count),
                            blocks,
                        });
                    }
                }
                if !items.is_empty() {
                    out.push(NoteBlock::List { items });
                }
            }
            _ => self.fields(element, Some(at), out),
        }
    }

    /// The runs of inline content, white space collapsed as in
    /// [`collapse`], but with its line breaks and the lines of code.
    fn runs(&mut self, content: &Content, at: &TextPlace<'_>) -> Vec<NoteRun> {
        let read = folio_core::model::reading_runs(self.db, self.build, at, content);
        let mut out: Vec<NoteRun> = Vec::new();
        // Whether what is written last ends with white space, or nothing is
        // written.
        let mut spaced = true;
        for run in read {
            let Run {
                text,
                strong,
                emph,
                code,
                link,
                formula,
            } = run;
            let text = text.as_str().replace('\u{FFFC}', "");
            let text = match code || formula.is_some() {
                true => text,
                false => spaces(&text, spaced),
            };
            if text.is_empty() && formula.is_none() {
                continue;
            }
            spaced = formula.is_none() && text.ends_with([' ', '\n']);
            out.push(NoteRun {
                text,
                strong,
                emph,
                code,
                link: link.map(String::from),
                // What it is comes once all are read.
                math: formula.as_ref().map(|_| NoteMath {
                    source: None,
                    mathml: None,
                    display: false,
                }),
            });
            self.formulas.extend(formula);
        }
        while let Some(last) = out.last_mut().filter(|run| run.math.is_none()) {
            last.text.truncate(last.text.trim_end().len());
            if !last.text.is_empty() {
                break;
            }
            out.pop();
        }
        out
    }
}

/// Text with each run of white space one space, or one line feed where it
/// has one, and none at its start where `spaced`.
fn spaces(text: &str, mut spaced: bool) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if !c.is_whitespace() {
            out.push(c);
            spaced = false;
        } else if !spaced {
            out.push(if c == '\n' { '\n' } else { ' ' });
            spaced = true;
        } else if c == '\n' && out.ends_with(' ') {
            out.pop();
            out.push('\n');
        }
    }
    out
}
