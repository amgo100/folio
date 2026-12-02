//! Text extraction for the leak check (SPEC §6.4): the text of an Office
//! package as a reader sees it, from the OOXML text model with runs
//! joined.
//!
//! Each slide, notes page or document body part is one page of text, its
//! paragraphs one line each, the text of a paragraph's runs joined without
//! a break. Every other XML part (masters, layouts, document properties)
//! and every SVG picture is a string of its own, the text of each element
//! on a line. So are the alternate descriptions and titles of shapes and
//! pictures (`descr`, `title`), which a reader's assistive technology
//! reads.

use std::io::{Cursor, Read};

use quick_xml::XmlVersion;
use quick_xml::events::{BytesStart, Event};

/// The text of an Office package.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Extracted {
    /// The text of each slide, notes page and document body, in the
    /// package's order, its paragraphs on lines of their own.
    pub pages: Vec<String>,
    /// The text of the package's other parts, its SVG pictures, and the
    /// alternate descriptions and titles of its shapes, in the package's
    /// order.
    pub strings: Vec<String>,
}

/// Extracts the text of an Office package, or `None` when it cannot be
/// read: a part that is not a zip entry, not UTF-8 or not well-formed.
pub fn extract_text(package: &[u8]) -> Option<Extracted> {
    let mut archive = zip::ZipArchive::new(Cursor::new(package)).ok()?;
    let mut extracted = Extracted::default();
    for i in 0..archive.len() {
        let mut file = archive.by_index(i).ok()?;
        let name = file.name().ok()?.into_owned();
        let page = is_page(&name);
        if !(name.ends_with(".xml") || name.ends_with(".svg")) {
            continue;
        }
        let mut data = Vec::new();
        file.read_to_end(&mut data).ok()?;
        let text = std::str::from_utf8(&data).ok()?;
        let (body, attributes) = part_text(text, page)?;
        if page {
            extracted.pages.push(body);
        } else if !body.trim().is_empty() {
            extracted.strings.push(body);
        }
        extracted.strings.extend(attributes);
    }
    Some(extracted)
}

/// Whether a part is a page of text: a slide, a notes page or a document's
/// body, header, footer or notes.
fn is_page(name: &str) -> bool {
    let in_folder = |folder: &str| {
        name.strip_prefix(folder)
            .is_some_and(|rest| !rest.contains('/') && rest.ends_with(".xml"))
    };
    in_folder("ppt/slides/")
        || in_folder("ppt/notesSlides/")
        || matches!(
            name,
            "word/document.xml" | "word/footnotes.xml" | "word/endnotes.xml" | "word/comments.xml"
        )
        || (name.starts_with("word/header") || name.starts_with("word/footer"))
            && name.ends_with(".xml")
}

/// The text of a part, and its alternate descriptions and titles. On a
/// page, the runs of a paragraph are joined and each paragraph ends a
/// line; elsewhere each element's text is a line.
fn part_text(text: &str, page: bool) -> Option<(String, Vec<String>)> {
    let mut reader = quick_xml::Reader::from_str(text);
    reader.config_mut().check_end_names = true;
    // How many elements are open: none at the end of a well-formed part.
    let mut open = 0usize;
    let mut body = String::new();
    let mut attributes = Vec::new();
    // Whether the text being read is that of a run (`a:t`, `w:t`).
    let mut in_run = false;
    loop {
        match reader.read_event().ok()? {
            Event::Start(start) => {
                open += 1;
                in_run = local(&start) == "t";
                described(&start, &mut attributes)?;
            }
            Event::Empty(start) => {
                if matches!(local(&start), "br" | "tab") {
                    body.push(' ');
                }
                described(&start, &mut attributes)?;
            }
            Event::End(end) => {
                open = open.checked_sub(1)?;
                in_run = false;
                let name = end.name();
                if page && name.local_name().as_ref() == "p" {
                    body.push('\n');
                }
            }
            Event::Text(t) => {
                let t = t.xml10_content();
                if t.trim().is_empty() && !in_run {
                    continue;
                }
                body.push_str(&t);
                if !page && !in_run {
                    body.push('\n');
                }
            }
            Event::CData(t) => {
                body.push_str(&t.into_inner());
            }
            Event::GeneralRef(r) => {
                let resolved = match r.resolve_char_ref().ok()? {
                    Some(c) => c.to_string(),
                    None => quick_xml::escape::resolve_predefined_entity(&r)?.to_owned(),
                };
                body.push_str(&resolved);
            }
            Event::Eof if open == 0 => break,
            Event::Eof => return None,
            _ => {}
        }
    }
    Some((body, attributes))
}

/// An element's local name, without its prefix.
fn local<'a>(start: &'a BytesStart<'_>) -> &'a str {
    let name = start.name().0;
    name.rsplit(':').next().unwrap_or(name)
}

/// Adds the alternate description and title an element carries.
fn described(start: &BytesStart<'_>, out: &mut Vec<String>) -> Option<()> {
    for attribute in start.attributes() {
        let attribute = attribute.ok()?;
        if matches!(attribute.key.local_name().as_ref(), "descr" | "title") {
            let value = attribute
                .normalized_value(XmlVersion::Implicit1_0)
                .ok()?
                .into_owned();
            if !value.trim().is_empty() {
                out.push(value);
            }
        }
    }
    Some(())
}
