//! Open Packaging Conventions (ECMA-376 Part 2): parts, content types and
//! relationships, written as a zip file.
//!
//! A [`Package`] holds its parts in the order they were added, and writes
//! them in that order after `[Content_Types].xml` and the package's
//! relationships, each part's relationships right after the part. Ids are
//! given in order too (`rId1`, `rId2`, …), so the same calls give the same
//! bytes (SPEC §2.4).

use std::collections::BTreeMap;
use std::fmt;

use crate::archive::{self, ZipOptions};
use crate::xml::XmlWriter;

/// Content types of the parts this crate writes.
pub mod content_type {
    /// A relationships part.
    pub const RELATIONSHIPS: &str = "application/vnd.openxmlformats-package.relationships+xml";
    /// Plain XML.
    pub const XML: &str = "application/xml";
    /// A theme part.
    pub const THEME: &str = "application/vnd.openxmlformats-officedocument.theme+xml";
    /// Core properties (`docProps/core.xml`).
    pub const CORE_PROPERTIES: &str = "application/vnd.openxmlformats-package.core-properties+xml";
    /// Extended properties (`docProps/app.xml`).
    pub const EXTENDED_PROPERTIES: &str =
        "application/vnd.openxmlformats-officedocument.extended-properties+xml";
    /// A PNG image.
    pub const PNG: &str = "image/png";
    /// A JPEG image.
    pub const JPEG: &str = "image/jpeg";
    /// An SVG image.
    pub const SVG: &str = "image/svg+xml";
    /// The main part of a Word document.
    pub const DOCX_DOCUMENT: &str =
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml";
    /// Word styles.
    pub const DOCX_STYLES: &str =
        "application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml";
    /// Word settings.
    pub const DOCX_SETTINGS: &str =
        "application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml";
    /// The main part of a presentation.
    pub const PPTX_PRESENTATION: &str =
        "application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml";
    /// A slide master.
    pub const PPTX_SLIDE_MASTER: &str =
        "application/vnd.openxmlformats-officedocument.presentationml.slideMaster+xml";
    /// A slide layout.
    pub const PPTX_SLIDE_LAYOUT: &str =
        "application/vnd.openxmlformats-officedocument.presentationml.slideLayout+xml";
    /// A slide.
    pub const PPTX_SLIDE: &str =
        "application/vnd.openxmlformats-officedocument.presentationml.slide+xml";
    /// The notes master.
    pub const PPTX_NOTES_MASTER: &str =
        "application/vnd.openxmlformats-officedocument.presentationml.notesMaster+xml";
    /// A slide's notes.
    pub const PPTX_NOTES_SLIDE: &str =
        "application/vnd.openxmlformats-officedocument.presentationml.notesSlide+xml";
    /// The table styles of a presentation.
    pub const PPTX_TABLE_STYLES: &str =
        "application/vnd.openxmlformats-officedocument.presentationml.tableStyles+xml";
}

/// Relationship types of the parts this crate writes.
pub mod rel_type {
    const OFFICE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    /// The package's main part.
    pub const OFFICE_DOCUMENT: &str =
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument";
    /// Core properties.
    pub const CORE_PROPERTIES: &str =
        "http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties";
    /// Extended properties.
    pub const EXTENDED_PROPERTIES: &str =
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships/extended-properties";
    /// A theme.
    pub const THEME: &str =
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships/theme";
    /// An image.
    pub const IMAGE: &str =
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships/image";
    /// A hyperlink, external.
    pub const HYPERLINK: &str =
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink";
    /// Word styles.
    pub const STYLES: &str =
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles";
    /// Word settings.
    pub const SETTINGS: &str =
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings";
    /// A slide master.
    pub const SLIDE_MASTER: &str =
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideMaster";
    /// A slide layout.
    pub const SLIDE_LAYOUT: &str =
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout";
    /// A slide.
    pub const SLIDE: &str =
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide";
    /// The notes master.
    pub const NOTES_MASTER: &str =
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships/notesMaster";
    /// A slide's notes.
    pub const NOTES_SLIDE: &str =
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships/notesSlide";
    /// The table styles of a presentation.
    pub const TABLE_STYLES: &str =
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships/tableStyles";

    /// The namespace of the `r:` prefix in the parts' markup.
    pub const NAMESPACE: &str = OFFICE;
}

/// What can go wrong while building or writing a package.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// A part name that OPC does not allow (§9.1.1 of ECMA-376 Part 2).
    InvalidPartName(String),
    /// Two parts whose names compare equal without regard to ASCII case.
    DuplicatePart(String),
    /// A part whose name, segment by segment, begins another part's name
    /// or is begun by it (the new part's name, then the other's).
    PrefixPart(String, String),
    /// The zip writer failed.
    Zip(String),
    /// A template's part that the writer cannot copy (its name), such as
    /// an embedded object its master or a layout names.
    Template(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPartName(name) => write!(f, "invalid part name `{name}`"),
            Self::DuplicatePart(name) => write!(f, "the package already has a part `{name}`"),
            Self::PrefixPart(name, other) => {
                write!(
                    f,
                    "the part `{name}` and the part `{other}` would share a folder name"
                )
            }
            Self::Zip(message) => write!(f, "cannot write the package: {message}"),
            Self::Template(name) => {
                write!(f, "the template's part `{name}` cannot be copied")
            }
        }
    }
}

impl std::error::Error for Error {}

/// Whether the part name `prefix` names a folder holding `name`, ignoring
/// case: `/word` of `/word/document.xml`, not `/wo` of it.
fn segment_prefix(prefix: &str, name: &str) -> bool {
    name.len() > prefix.len()
        && name.as_bytes()[prefix.len()] == b'/'
        && name[..prefix.len()].eq_ignore_ascii_case(prefix)
}

/// The name of a part: an absolute path inside the package, such as
/// `/word/document.xml`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PartName(String);

impl PartName {
    /// Checks a part name: it starts with `/`, its segments are not empty,
    /// do not end with `.` and hold only the ASCII characters that need no
    /// percent-encoding in a URI path. Folio names its own parts, so the
    /// narrower ASCII set is enough.
    pub fn new(name: &str) -> Result<Self, Error> {
        let invalid = || Error::InvalidPartName(name.to_owned());
        let rest = name.strip_prefix('/').ok_or_else(invalid)?;
        for segment in rest.split('/') {
            let allowed = |c: char| c.is_ascii_alphanumeric() || "-._~!$&'()*+,;=:@".contains(c);
            if segment.is_empty() || segment.ends_with('.') || !segment.chars().all(allowed) {
                return Err(invalid());
            }
        }
        // `[Content_Types].xml` is not a part, nor is anything in a `_rels`
        // folder or ending in `.rels`: the package writes its relationships
        // parts itself.
        if rest.eq_ignore_ascii_case("[Content_Types].xml")
            || rest.to_ascii_lowercase().ends_with(".rels")
            || rest.split('/').any(|s| s.eq_ignore_ascii_case("_rels"))
        {
            return Err(invalid());
        }
        Ok(Self(name.to_owned()))
    }

    /// The name, starting with `/`.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The extension of the last segment, if any, in ASCII lower case.
    fn extension(&self) -> Option<String> {
        let last = self.0.rsplit('/').next()?;
        last.rsplit_once('.')
            .map(|(_, ext)| ext.to_ascii_lowercase())
    }

    /// The name of this part's relationships part, without the leading `/`.
    fn rels_entry(&self) -> String {
        let (dir, file) = self.0.rsplit_once('/').unwrap_or(("", &self.0));
        format!("{}/_rels/{file}.rels", dir.trim_start_matches('/'))
            .trim_start_matches('/')
            .to_owned()
    }

    /// The path of `target` relative to this part's folder, as a
    /// relationship's `Target` writes it.
    fn relative(&self, target: &PartName) -> String {
        let from: Vec<&str> = self.0[1..].split('/').collect();
        let to: Vec<&str> = target.0[1..].split('/').collect();
        let from_dir = &from[..from.len() - 1];
        let common = from_dir.iter().zip(&to).take_while(|(a, b)| a == b).count();
        let mut path = "../".repeat(from_dir.len() - common);
        path.push_str(&to[common..].join("/"));
        path
    }
}

impl fmt::Display for PartName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A part of a [`Package`], by the order it was added in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PartId(usize);

/// The id of a relationship in its source's relationships part (`rId3`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RelId(String);

impl RelId {
    /// The id as the markup writes it.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for RelId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Where a relationship points.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Target {
    Part(PartId),
    External(String),
}

/// The relationships of one source, the package or a part.
#[derive(Debug, Clone, Default)]
struct Relationships {
    list: Vec<(String, Target)>,
    /// Ids given to relationships, by their place in `list`: those of a
    /// part copied from another package, whose markup names them. The
    /// others are numbered by their place (`rId1`, `rId2`, …).
    given: BTreeMap<usize, String>,
}

impl Relationships {
    /// Adds a relationship, or finds the same one added before.
    fn add(&mut self, kind: &str, target: Target) -> RelId {
        let index = match self
            .list
            .iter()
            .position(|(k, t)| k == kind && *t == target)
        {
            Some(index) => index,
            None => {
                self.list.push((kind.to_owned(), target));
                self.list.len() - 1
            }
        };
        RelId(self.id(index))
    }

    /// Adds a relationship with an id of its own.
    fn add_with_id(&mut self, kind: &str, target: Target, id: &str) -> RelId {
        self.list.push((kind.to_owned(), target));
        self.given.insert(self.list.len() - 1, id.to_owned());
        RelId(id.to_owned())
    }

    /// The id of the relationship at `index`.
    fn id(&self, index: usize) -> String {
        self.given
            .get(&index)
            .cloned()
            .unwrap_or_else(|| format!("rId{}", index + 1))
    }
}

/// A part: its name, content type, bytes and relationships.
#[derive(Debug, Clone)]
struct Part {
    name: PartName,
    content_type: String,
    data: Vec<u8>,
    rels: Relationships,
}

/// An OPC package being built.
#[derive(Debug, Clone)]
pub struct Package {
    parts: Vec<Part>,
    rels: Relationships,
    defaults: BTreeMap<String, String>,
}

impl Default for Package {
    fn default() -> Self {
        Self::new()
    }
}

impl Package {
    /// An empty package whose default content types cover relationships,
    /// plain XML and the image formats.
    pub fn new() -> Self {
        let defaults = [
            ("rels", content_type::RELATIONSHIPS),
            ("xml", content_type::XML),
            ("png", content_type::PNG),
            ("jpeg", content_type::JPEG),
            ("svg", content_type::SVG),
        ];
        Self {
            parts: Vec::new(),
            rels: Relationships::default(),
            defaults: defaults
                .into_iter()
                .map(|(e, t)| (e.to_owned(), t.to_owned()))
                .collect(),
        }
    }

    /// Checks that a part named `name` could be added: the name is valid
    /// and no part has it or shares a folder name with it (see
    /// [`Package::add_part`]).
    pub(crate) fn check_new(&self, name: &str) -> Result<PartName, Error> {
        let name = PartName::new(name)?;
        if self
            .parts
            .iter()
            .any(|p| p.name.0.eq_ignore_ascii_case(&name.0))
        {
            return Err(Error::DuplicatePart(name.0));
        }
        if let Some(other) = self
            .parts
            .iter()
            .find(|p| segment_prefix(&p.name.0, &name.0) || segment_prefix(&name.0, &p.name.0))
        {
            return Err(Error::PrefixPart(name.0, other.name.0.clone()));
        }
        Ok(name)
    }

    /// Adds a part. Its content type is written as an override unless the
    /// default for its extension is the same. A name equal to another
    /// part's ignoring case is refused, and so is one whose segments begin
    /// another part's segments, or the other way round (`/word` beside
    /// `/word/document.xml`; ECMA-376 Part 2 §9.1.1).
    pub fn add_part(
        &mut self,
        name: &str,
        content_type: &str,
        data: Vec<u8>,
    ) -> Result<PartId, Error> {
        let name = self.check_new(name)?;
        self.parts.push(Part {
            name,
            content_type: content_type.to_owned(),
            data,
            rels: Relationships::default(),
        });
        Ok(PartId(self.parts.len() - 1))
    }

    /// The name of a part.
    pub fn name(&self, part: PartId) -> &PartName {
        &self.parts[part.0].name
    }

    /// Finds a part by name, without regard to ASCII case.
    pub fn find(&self, name: &str) -> Option<PartId> {
        self.parts
            .iter()
            .position(|p| p.name.0.eq_ignore_ascii_case(name))
            .map(PartId)
    }

    /// Replaces the bytes of a part, which may be written after the parts it
    /// relates to, once their ids are known.
    pub fn set_data(&mut self, part: PartId, data: Vec<u8>) {
        self.parts[part.0].data = data;
    }

    /// Relates the package to a part (the main part, properties).
    pub fn relate_package(&mut self, kind: &str, target: PartId) -> RelId {
        self.rels.add(kind, Target::Part(target))
    }

    /// Relates a part to another. The same relationship added twice has
    /// one id.
    pub fn relate(&mut self, source: PartId, kind: &str, target: PartId) -> RelId {
        self.parts[source.0].rels.add(kind, Target::Part(target))
    }

    /// Relates a part to another with a given id, as the markup of a part
    /// copied from another package names it. A part related so should be
    /// related only so, so that its numbered ids do not meet given ones.
    pub fn relate_with_id(
        &mut self,
        source: PartId,
        kind: &str,
        target: PartId,
        id: &str,
    ) -> RelId {
        self.parts[source.0]
            .rels
            .add_with_id(kind, Target::Part(target), id)
    }

    /// Relates a part to an address outside the package with a given id,
    /// as [`Package::relate_with_id`] does a part.
    pub fn relate_external_with_id(
        &mut self,
        source: PartId,
        kind: &str,
        address: &str,
        id: &str,
    ) -> RelId {
        self.parts[source.0]
            .rels
            .add_with_id(kind, Target::External(address.to_owned()), id)
    }

    /// Relates a part to an address outside the package (a hyperlink).
    pub fn relate_external(&mut self, source: PartId, kind: &str, address: &str) -> RelId {
        self.parts[source.0]
            .rels
            .add(kind, Target::External(address.to_owned()))
    }

    /// The names of the package's entries in the order [`Package::write`]
    /// writes them.
    pub fn entries(&self) -> Vec<String> {
        let mut entries = vec!["[Content_Types].xml".to_owned()];
        if !self.rels.list.is_empty() {
            entries.push("_rels/.rels".to_owned());
        }
        for part in &self.parts {
            entries.push(part.name.0[1..].to_owned());
            if !part.rels.list.is_empty() {
                entries.push(part.name.rels_entry());
            }
        }
        entries
    }

    /// Writes the package as a zip file.
    pub fn write(&self, options: &ZipOptions) -> Result<Vec<u8>, Error> {
        let mut zip = archive::Writer::new(options);
        zip.add("[Content_Types].xml", &self.content_types())?;
        if !self.rels.list.is_empty() {
            zip.add("_rels/.rels", &self.rels_xml(None, &self.rels))?;
        }
        for part in &self.parts {
            zip.add(&part.name.0[1..], &part.data)?;
            if !part.rels.list.is_empty() {
                zip.add(
                    &part.name.rels_entry(),
                    &self.rels_xml(Some(&part.name), &part.rels),
                )?;
            }
        }
        zip.finish()
    }

    /// `[Content_Types].xml`: the defaults by extension, then an override
    /// for each part the defaults do not cover, in part order.
    fn content_types(&self) -> Vec<u8> {
        let mut w = XmlWriter::new();
        w.start(
            "Types",
            &[(
                "xmlns",
                "http://schemas.openxmlformats.org/package/2006/content-types",
            )],
        );
        for (ext, ty) in &self.defaults {
            w.empty("Default", &[("Extension", ext), ("ContentType", ty)]);
        }
        for part in &self.parts {
            let default = part.name.extension().and_then(|e| self.defaults.get(&e));
            if default != Some(&part.content_type) {
                w.empty(
                    "Override",
                    &[
                        ("PartName", part.name.as_str()),
                        ("ContentType", &part.content_type),
                    ],
                );
            }
        }
        w.end("Types");
        w.finish()
    }

    /// A relationships part of `source` (`None` for the package).
    fn rels_xml(&self, source: Option<&PartName>, rels: &Relationships) -> Vec<u8> {
        let mut w = XmlWriter::new();
        w.start(
            "Relationships",
            &[(
                "xmlns",
                "http://schemas.openxmlformats.org/package/2006/relationships",
            )],
        );
        for (i, (kind, target)) in rels.list.iter().enumerate() {
            let id = rels.id(i);
            match target {
                Target::Part(part) => {
                    let name = &self.parts[part.0].name;
                    let path = match source {
                        Some(source) => source.relative(name),
                        None => name.0[1..].to_owned(),
                    };
                    w.empty(
                        "Relationship",
                        &[("Id", &id), ("Type", kind), ("Target", &path)],
                    );
                }
                Target::External(address) => w.empty(
                    "Relationship",
                    &[
                        ("Id", &id),
                        ("Type", kind),
                        ("Target", address),
                        ("TargetMode", "External"),
                    ],
                ),
            }
        }
        w.end("Relationships");
        w.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn part_names() {
        assert!(PartName::new("/word/document.xml").is_ok());
        for bad in [
            "word/document.xml",
            "/word//document.xml",
            "/word/",
            "/a./b",
            "/a b",
            "/[Content_Types].xml",
            "/_rels/.rels",
            "/é",
            "/word/a[1].xml",
            "/x.RELS",
            "/_rels/x.xml",
            "/word/_RELS/document.xml",
        ] {
            assert!(PartName::new(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn relative_targets() {
        let p = |s| PartName::new(s).unwrap();
        let slide = p("/ppt/slides/slide1.xml");
        assert_eq!(
            slide.relative(&p("/ppt/slideLayouts/slideLayout1.xml")),
            "../slideLayouts/slideLayout1.xml"
        );
        assert_eq!(slide.relative(&p("/ppt/slides/slide2.xml")), "slide2.xml");
        assert_eq!(
            p("/word/document.xml").relative(&p("/word/media/image1.png")),
            "media/image1.png"
        );
        assert_eq!(p("/a.xml").relative(&p("/x/y/z.xml")), "x/y/z.xml");
        assert_eq!(slide.rels_entry(), "ppt/slides/_rels/slide1.xml.rels");
        assert_eq!(p("/a.xml").rels_entry(), "_rels/a.xml.rels");
    }

    #[test]
    fn duplicate_parts_and_relationships() {
        let mut pkg = Package::new();
        let a = pkg.add_part("/a.xml", content_type::XML, vec![]).unwrap();
        assert_eq!(
            pkg.add_part("/A.XML", content_type::XML, vec![]),
            Err(Error::DuplicatePart("/A.XML".into()))
        );
        let b = pkg.add_part("/b.png", content_type::PNG, vec![]).unwrap();
        assert_eq!(pkg.relate(a, rel_type::IMAGE, b).as_str(), "rId1");
        assert_eq!(pkg.relate(a, rel_type::IMAGE, b).as_str(), "rId1");
        assert_eq!(
            pkg.relate_external(a, rel_type::HYPERLINK, "https://example.org")
                .as_str(),
            "rId2"
        );
        let types = String::from_utf8(pkg.content_types()).unwrap();
        // `/a.xml` is application/xml by default, so it has no override.
        assert!(!types.contains("Override"), "{types}");
    }

    #[test]
    fn parts_sharing_a_folder_name() {
        let mut pkg = Package::new();
        pkg.add_part("/word/document.xml", content_type::XML, vec![])
            .unwrap();
        assert_eq!(
            pkg.add_part("/WORD", content_type::XML, vec![]),
            Err(Error::PrefixPart(
                "/WORD".into(),
                "/word/document.xml".into()
            ))
        );
        assert_eq!(
            pkg.add_part("/word/document.xml/x.xml", content_type::XML, vec![]),
            Err(Error::PrefixPart(
                "/word/document.xml/x.xml".into(),
                "/word/document.xml".into()
            ))
        );
        // A shared beginning that is not a whole segment is allowed.
        pkg.add_part("/wor", content_type::XML, vec![]).unwrap();
        pkg.add_part("/word/document.xml.bak", content_type::XML, vec![])
            .unwrap();
    }
}
