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
//! reads, and the other text a reader can come upon outside the runs: the
//! instructions of fields (`w:instrText`, `w:fldSimple`'s `instr`), the
//! names of bookmarks, the tooltips of links, the values of document
//! variables, content controls and form fields, the names of custom
//! document properties, and the addresses of external links.
//!
//! Text a Word run hides (`w:vanish`) and text a tracked deletion holds
//! (`w:delText`) are a run's text like any other: hidden from view, they
//! are still in the file.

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
    /// How many text parts could not be read, and so are not in the text.
    pub unread: usize,
    /// The names of the bookmarks of a Word document (`w:bookmarkStart`),
    /// in the package's order, which the leak check also checks against
    /// the labels a variant does not show (D-606-1). They are among
    /// [`Extracted::strings`] too.
    pub bookmarks: Vec<String>,
}

/// Extracts the text of an Office package, or `None` when it is not a zip
/// file. A part that cannot be read, or that is not UTF-8 or not
/// well-formed, is left out, and counted in [`Extracted::unread`]: the
/// rest is still read.
pub fn extract_text(package: &[u8]) -> Option<Extracted> {
    let mut archive = zip::ZipArchive::new(Cursor::new(package)).ok()?;
    let mut extracted = Extracted::default();
    for i in 0..archive.len() {
        let Ok(mut file) = archive.by_index(i) else {
            extracted.unread += 1;
            continue;
        };
        let Ok(name) = file.name().map(|n| n.into_owned()) else {
            extracted.unread += 1;
            continue;
        };
        let page = is_page(&name);
        let rels = name.ends_with(".rels");
        if !(name.ends_with(".xml") || name.ends_with(".svg") || rels) {
            continue;
        }
        let mut data = Vec::new();
        let read = file
            .read_to_end(&mut data)
            .ok()
            .and_then(|_| std::str::from_utf8(&data).ok())
            .and_then(|text| part_text(text, name.ends_with(".svg")));
        let Some(Part {
            body,
            attributes,
            bookmarks,
        }) = read
        else {
            extracted.unread += 1;
            continue;
        };
        extracted.bookmarks.extend(bookmarks);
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

/// The text of a part.
struct Part {
    /// Its body: the runs of a paragraph joined, each paragraph ending a
    /// line, and elsewhere each element's text a line.
    body: String,
    /// The text outside the body: alternate descriptions and titles, field
    /// instructions and the other attributes [`described`] reads.
    attributes: Vec<String>,
    /// The names of its bookmarks, which are among `attributes` too.
    bookmarks: Vec<String>,
}

/// The text of a part ([`Part`]). An entity the part does not define stays
/// as it is written.
fn part_text(text: &str, svg: bool) -> Option<Part> {
    let mut reader = quick_xml::Reader::from_str(text);
    reader.config_mut().check_end_names = true;
    // How many elements are open: none at the end of a well-formed part.
    let mut open = 0usize;
    let mut body = String::new();
    let mut attributes = Vec::new();
    let mut bookmarks = Vec::new();
    // Whether the text being read is that of a run (`a:t`, `w:t`, and a
    // tracked deletion's `w:delText`).
    let mut in_run = false;
    // A field's instruction being read (`w:instrText`), which is a string
    // of its own: it stands between the words of the text around it.
    let mut instruction: Option<String> = None;
    // Whether text outside a run was read since the last line ended.
    let mut loose = false;
    loop {
        match reader.read_event().ok()? {
            Event::Start(start) => {
                open += 1;
                in_run = matches!(local(&start), "t" | "delText");
                if !svg && matches!(local(&start), "instrText" | "delInstrText") {
                    instruction = Some(String::new());
                }
                // A line break with its run properties, as PowerPoint
                // writes one, parts words as an empty one does.
                if matches!(local(&start), "br" | "tab") {
                    body.push(' ');
                }
                described(&start, &mut attributes, &mut bookmarks)?;
            }
            Event::Empty(start) => {
                if matches!(local(&start), "br" | "tab") {
                    body.push(' ');
                }
                described(&start, &mut attributes, &mut bookmarks)?;
            }
            Event::End(end) => {
                open = open.checked_sub(1)?;
                in_run = false;
                if let Some(text) = instruction.take() {
                    if !text.trim().is_empty() {
                        attributes.push(text);
                    }
                    continue;
                }
                let name = end.name();
                let local = name.local_name();
                let local = local.as_ref();
                // In SVG a line of text is a `text`, whose `tspan`s
                // and links may part a word.
                let ends = match svg {
                    true => matches!(local, "text" | "title" | "desc"),
                    false => loose || local == "p",
                };
                if ends {
                    body.push('\n');
                    loose = false;
                }
            }
            Event::Text(t) => {
                let t = t.xml10_content();
                if let Some(text) = &mut instruction {
                    text.push_str(&t);
                    continue;
                }
                // Spaces between elements are no text; between references
                // in one, they are.
                if t.trim().is_empty() && !in_run && !loose {
                    continue;
                }
                body.push_str(&t);
                loose |= !in_run;
            }
            Event::CData(t) => {
                let t = t.into_inner();
                match &mut instruction {
                    Some(text) => text.push_str(&t),
                    None => body.push_str(&t),
                }
            }
            Event::GeneralRef(r) => {
                let resolved = match r.resolve_char_ref().ok()? {
                    Some(c) => c.to_string(),
                    None => match quick_xml::escape::resolve_predefined_entity(&r) {
                        Some(text) => text.to_owned(),
                        None => format!("&{};", &*r),
                    },
                };
                match &mut instruction {
                    Some(text) => text.push_str(&resolved),
                    None => {
                        body.push_str(&resolved);
                        loose |= !in_run;
                    }
                }
            }
            Event::Eof if open == 0 => break,
            Event::Eof => return None,
            _ => {}
        }
    }
    Some(Part {
        body,
        attributes,
        bookmarks,
    })
}

/// An element's local name, without its prefix.
fn local<'a>(start: &'a BytesStart<'_>) -> &'a str {
    let name = start.name().0;
    name.rsplit(':').next().unwrap_or(name)
}

/// Adds the text an element carries in its attributes that a reader can
/// come upon: an alternate description or title (`descr`, `title`), a
/// field's instruction (`w:fldSimple`'s `instr`), a link's tooltip, a
/// bookmark's name (also to `bookmarks`), the value of a document
/// variable, a content control's alias or tag, or a form field's text, the
/// name of a custom document property, and the address of an external
/// link (a relationship's `Target` with `TargetMode="External"`).
fn described(
    start: &BytesStart<'_>,
    out: &mut Vec<String>,
    bookmarks: &mut Vec<String>,
) -> Option<()> {
    let element = local(start);
    let mut external = false;
    let mut target = None;
    for attribute in start.attributes() {
        let attribute = attribute.ok()?;
        let key = attribute.key.local_name();
        let key: &str = key.as_ref();
        let read = match (element, key) {
            (_, "descr" | "title" | "tooltip") => true,
            ("fldSimple", "instr") => true,
            ("bookmarkStart" | "property", "name") => true,
            (
                "docVar" | "alias" | "tag" | "helpText" | "statusText" | "default" | "listEntry"
                | "name",
                "val",
            ) => true,
            ("docVar", "name") => true,
            ("Relationship", "TargetMode") => {
                external = &*attribute.value == "External";
                false
            }
            ("Relationship", "Target") => {
                target = Some(
                    attribute
                        .normalized_value(XmlVersion::Implicit1_0)
                        .ok()?
                        .into_owned(),
                );
                false
            }
            _ => false,
        };
        if !read {
            continue;
        }
        let value = attribute
            .normalized_value(XmlVersion::Implicit1_0)
            .ok()?
            .into_owned();
        if value.trim().is_empty() {
            continue;
        }
        if element == "bookmarkStart" {
            bookmarks.push(value.clone());
        }
        out.push(value);
    }
    if let Some(target) = target.filter(|t| external && !t.trim().is_empty()) {
        out.push(target);
    }
    Some(())
}
