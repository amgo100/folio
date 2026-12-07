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
    /// The part each of [`Extracted::pages`] is read from
    /// (`word/footer1.xml`), in the same order.
    pub page_parts: Vec<String>,
    /// How many text parts could not be read, and so are not in the text.
    pub unread: usize,
    /// The names of the bookmarks of a Word document (`w:bookmarkStart`),
    /// in the package's order, which the leak check also checks against
    /// the labels a variant does not show (D-606-1). They are among
    /// [`Extracted::strings`] too.
    pub bookmarks: Vec<String>,
    /// The bookmarks the links and fields of a Word document name: a
    /// link's `w:anchor`, and the bookmark of a `REF`, `PAGEREF`, `NOTEREF`
    /// or `HYPERLINK \l` field, in the package's order, which the leak
    /// check checks as it checks [`Extracted::bookmarks`].
    pub links: Vec<String>,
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
            links,
        }) = read
        else {
            extracted.unread += 1;
            continue;
        };
        extracted.bookmarks.extend(bookmarks);
        extracted.links.extend(links);
        if page {
            extracted.pages.push(body);
            extracted.page_parts.push(name);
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
        || [
            "word/header",
            "word/footer",
            "word/templateHeader",
            "word/templateFooter",
        ]
        .iter()
        .any(|folder| in_folder(folder))
}

/// The text of a part.
#[derive(Default)]
struct Part {
    /// Its body: the runs of a paragraph joined, each paragraph ending a
    /// line, and elsewhere each element's text a line.
    body: String,
    /// The text outside the body: alternate descriptions and titles, field
    /// instructions and the other attributes [`described`] reads.
    attributes: Vec<String>,
    /// The names of its bookmarks, which are among `attributes` too.
    bookmarks: Vec<String>,
    /// The bookmarks its links and fields name ([`Extracted::links`]).
    links: Vec<String>,
}

impl Part {
    /// Adds a field's instruction, and the bookmark it names, if any.
    fn instruction(&mut self, text: String) {
        if text.trim().is_empty() {
            return;
        }
        if let Some(target) = field_target(&text) {
            self.links.push(target);
        }
        self.attributes.push(text);
    }
}

/// The bookmark a field's instruction names: the first argument of `REF`,
/// `PAGEREF` and `NOTEREF`, and the `\l` argument of `HYPERLINK`, without
/// quotation marks.
fn field_target(instruction: &str) -> Option<String> {
    let mut words = instruction.split_whitespace();
    let unquote = |word: &str| word.trim_matches('"').to_owned();
    match words.next()?.to_ascii_uppercase().as_str() {
        "REF" | "PAGEREF" | "NOTEREF" => words.next().map(unquote),
        "HYPERLINK" => {
            let switch = |w: &&str| w.get(..2).is_some_and(|p| p.eq_ignore_ascii_case("\\l"));
            let mut words = words.skip_while(|w| !switch(w));
            // The switch's argument, after it or joined to it (`\l"name"`).
            match &words.next()?[2..] {
                "" => words.next().map(unquote),
                joined => Some(unquote(joined)),
            }
        }
        _ => None,
    }
    .filter(|target| !target.is_empty())
}

/// The text of a part ([`Part`]). An entity the part does not define stays
/// as it is written.
fn part_text(text: &str, svg: bool) -> Option<Part> {
    let mut reader = quick_xml::Reader::from_str(text);
    reader.config_mut().check_end_names = true;
    // How many elements are open: none at the end of a well-formed part.
    let mut open = 0usize;
    let mut part = Part::default();
    // Whether the text being read is that of a run (`a:t`, `w:t`, and a
    // tracked deletion's `w:delText`).
    let mut in_run = false;
    // Whether the text being read is a field's instruction (`w:instrText`),
    // which is a string of its own: it stands between the words of the
    // text around it.
    let mut in_instruction = false;
    // The instructions of the fields being read, innermost last, each
    // from its `w:fldChar` of type `begin` until its result starts (type
    // `separate`) or it ends (`end`): a field's runs may split its
    // instruction, and a field may stand inside another's.
    // A field whose result has started stays until it ends, its
    // instruction taken (`None`).
    let mut fields: Vec<Option<String>> = Vec::new();
    // Whether text outside a run was read since the last line ended.
    let mut loose = false;
    loop {
        match reader.read_event().ok()? {
            Event::Start(start) => {
                open += 1;
                let name = local(&start);
                in_run = matches!(name, "t" | "delText");
                if !svg && matches!(name, "instrText" | "delInstrText") {
                    in_instruction = true;
                    // An instruction outside a field's markers is a field
                    // of its own.
                    if !matches!(fields.last(), Some(Some(_))) {
                        fields.push(Some(String::new()));
                    }
                }
                // A line break with its run properties, as PowerPoint
                // writes one, parts words as an empty one does.
                if matches!(name, "br" | "tab") {
                    part.body.push(' ');
                }
                field_char(&start, &mut fields, &mut part);
                described(&start, &mut part)?;
            }
            Event::Empty(start) => {
                if matches!(local(&start), "br" | "tab") {
                    part.body.push(' ');
                }
                field_char(&start, &mut fields, &mut part);
                described(&start, &mut part)?;
            }
            Event::End(end) => {
                open = open.checked_sub(1)?;
                in_run = false;
                if in_instruction {
                    in_instruction = false;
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
                    part.body.push('\n');
                    loose = false;
                }
            }
            Event::Text(t) => {
                let t = t.xml10_content();
                if in_instruction {
                    if let Some(Some(field)) = fields.last_mut() {
                        field.push_str(&t);
                    }
                    continue;
                }
                // Spaces between elements are no text; between references
                // in one, they are.
                if t.trim().is_empty() && !in_run && !loose {
                    continue;
                }
                part.body.push_str(&t);
                loose |= !in_run;
            }
            Event::CData(t) => {
                let t = t.into_inner();
                match (in_instruction, fields.last_mut()) {
                    (true, Some(Some(field))) => field.push_str(&t),
                    (true, _) => {}
                    (false, _) => part.body.push_str(&t),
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
                if in_instruction {
                    if let Some(Some(field)) = fields.last_mut() {
                        field.push_str(&resolved);
                    }
                    continue;
                }
                part.body.push_str(&resolved);
                loose |= !in_run;
            }
            Event::Eof if open == 0 => break,
            Event::Eof => return None,
            _ => {}
        }
    }
    // Fields whose results never started.
    for text in fields.into_iter().flatten() {
        part.instruction(text);
    }
    Some(part)
}

/// Follows a `w:fldChar`: one of type `begin` starts a field's
/// instruction, one of type `separate` takes the innermost field's, as its
/// result starts, and one of type `end` ends it, taking its instruction
/// where its result never started. An instruction taken is added to the
/// part.
fn field_char(start: &BytesStart<'_>, fields: &mut Vec<Option<String>>, part: &mut Part) {
    if local(start) != "fldChar" {
        return;
    }
    let kind = start
        .attributes()
        .flatten()
        .find(|a| a.key.local_name().as_ref() == "fldCharType")
        .map(|a| a.value.into_owned());
    match kind.as_deref() {
        Some("begin") => fields.push(Some(String::new())),
        Some("separate") => {
            if let Some(text) = fields.last_mut().and_then(Option::take) {
                part.instruction(text);
            }
        }
        Some("end") => {
            if let Some(text) = fields.pop().flatten() {
                part.instruction(text);
            }
        }
        _ => {}
    }
}

/// An element's local name, without its prefix.
fn local<'a>(start: &'a BytesStart<'_>) -> &'a str {
    let name = start.name().0;
    name.rsplit(':').next().unwrap_or(name)
}

/// Adds the text an element carries in its attributes that a reader can
/// come upon: an alternate description or title (`descr`, `title`), a
/// field's instruction (`w:fldSimple`'s `instr`), a link's tooltip and the
/// bookmark it goes to (`w:hyperlink`'s `anchor` or `docLocation`, also to
/// the part's links), a bookmark's name (also to its bookmarks), the value of a
/// document variable, a content control's alias or tag, or a form field's
/// text, the name of a custom document property, and the address of an
/// external link (a relationship's `Target` with `TargetMode="External"`).
fn described(start: &BytesStart<'_>, part: &mut Part) -> Option<()> {
    let element = local(start);
    let mut external = false;
    let mut target = None;
    for attribute in start.attributes() {
        let attribute = attribute.ok()?;
        let key = attribute.key.local_name();
        let key: &str = key.as_ref();
        let read = match (element, key) {
            (_, "descr" | "title" | "tooltip") => true,
            ("fldSimple", "instr") | ("hyperlink", "anchor" | "docLocation") => true,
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
        match (element, key) {
            ("fldSimple", _) => {
                part.instruction(value);
                continue;
            }
            ("bookmarkStart", _) => part.bookmarks.push(value.clone()),
            ("hyperlink", "anchor" | "docLocation") => part.links.push(value.clone()),
            _ => {}
        }
        part.attributes.push(value);
    }
    if let Some(target) = target.filter(|t| external && !t.trim().is_empty()) {
        part.attributes.push(target);
    }
    Some(())
}
