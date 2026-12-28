//! Reading a PowerPoint template (SPEC §11.3, `pptx-template`): a small
//! `.potx` written by hand, with what a template lends (slide size,
//! master, layouts with their placeholders, theme, an image) and what it
//! must not bring along (macros, an embedded object, an external link).

use std::collections::BTreeMap;
use std::io::{Cursor, Read, Write};
use std::sync::Arc;

use folio_ooxml::ZipOptions;
use folio_ooxml::deck::{
    Deck, DeckRun, DeckSlide, Frame, Layout, LayoutPlaceholder, Paragraph, PlaceholderKind,
    TextBody, TextStyle,
};
use folio_ooxml::provenance::ProvenanceId;
use folio_ooxml::template::{Limits, TemplateError, read_template};
use zip::write::SimpleFileOptions;

const P: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const REL: &str = "http://schemas.openxmlformats.org/package/2006/relationships";

fn rels(items: &[(&str, &str, &str)]) -> String {
    let mut out = format!(r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="{REL}">"#);
    for (id, kind, target) in items {
        let external = if target.starts_with("http") {
            r#" TargetMode="External""#
        } else {
            ""
        };
        out.push_str(&format!(
            r#"<Relationship Id="{id}" Type="{R}/{kind}" Target="{target}"{external}/>"#
        ));
    }
    out.push_str("</Relationships>");
    out
}

fn shape(ph: &str, frame: Option<(i64, i64, i64, i64)>) -> String {
    let xfrm = frame.map_or(String::new(), |(x, y, cx, cy)| {
        format!(r#"<a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm>"#)
    });
    format!(
        r#"<p:sp><p:nvSpPr><p:cNvPr id="2" name="P"/><p:cNvSpPr/><p:nvPr>{ph}</p:nvPr></p:nvSpPr><p:spPr>{xfrm}</p:spPr></p:sp>"#
    )
}

fn layout(name: &str, shapes: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><p:sldLayout xmlns:p="{P}" xmlns:a="{A}" xmlns:r="{R}"><p:cSld name="{name}"><p:spTree>{shapes}</p:spTree></p:cSld></p:sldLayout>"#
    )
}

/// A 4:3 template: a master with a title and a body, two layouts, a theme,
/// a logo, an external link, an embedded object in a layout and macros.
fn potx() -> Vec<u8> {
    potx_with(true)
}

/// The template, with the embedded object or without it.
fn potx_with(ole: bool) -> Vec<u8> {
    potx_edited(ole, |_| {})
}

/// The template, with the embedded object or without it, its parts then
/// changed by `edit`.
fn potx_edited(ole: bool, edit: impl FnOnce(&mut Vec<(&str, Vec<u8>)>)) -> Vec<u8> {
    let master = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><p:sldMaster xmlns:p="{P}" xmlns:a="{A}" xmlns:r="{R}"><p:cSld><p:spTree>{}{}</p:spTree></p:cSld><p:sldLayoutIdLst><p:sldLayoutId id="2147483649" r:id="rId1"/><p:sldLayoutId id="2147483650" r:id="rId2"/></p:sldLayoutIdLst></p:sldMaster>"#,
        shape(
            r#"<p:ph type="title"/>"#,
            Some((457200, 274638, 8229600, 1143000))
        ),
        shape(
            r#"<p:ph type="body" idx="1"/>"#,
            Some((457200, 1600200, 8229600, 4525963))
        ),
    );
    let mut parts: Vec<(&str, Vec<u8>)> = vec![
        ("[Content_Types].xml", br#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"/>"#.to_vec()),
        ("_rels/.rels", rels(&[("rId1", "officeDocument", "ppt/presentation.xml")]).into_bytes()),
        (
            "ppt/presentation.xml",
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?><p:presentation xmlns:p="{P}" xmlns:r="{R}"><p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId1"/></p:sldMasterIdLst><p:sldSz cx="9144000" cy="6858000"/></p:presentation>"#
            )
            .into_bytes(),
        ),
        (
            "ppt/_rels/presentation.xml.rels",
            rels(&[("rId1", "slideMaster", "slideMasters/slideMaster1.xml"), ("rId2", "vbaProject", "vbaProject.bin")]).into_bytes(),
        ),
        ("ppt/vbaProject.bin", b"macros".to_vec()),
        ("ppt/slideMasters/slideMaster1.xml", master.into_bytes()),
        (
            "ppt/slideMasters/_rels/slideMaster1.xml.rels",
            rels(&[
                ("rId1", "slideLayout", "../slideLayouts/slideLayout1.xml"),
                ("rId2", "slideLayout", "../slideLayouts/slideLayout2.xml"),
                ("rId3", "theme", "../theme/theme1.xml"),
                ("rId4", "image", "../media/logo.png"),
                ("rId5", "hyperlink", "https://example.org/"),
            ])
            .into_bytes(),
        ),
        (
            "ppt/slideLayouts/slideLayout1.xml",
            layout("Title Slide", &shape(r#"<p:ph type="ctrTitle"/>"#, Some((685800, 2130425, 7772400, 1470025)))).into_bytes(),
        ),
        ("ppt/slideLayouts/_rels/slideLayout1.xml.rels", rels(&[("rId1", "slideMaster", "../slideMasters/slideMaster1.xml")]).into_bytes()),
        (
            "ppt/slideLayouts/slideLayout2.xml",
            layout(
                "Title and Content",
                &format!(
                    "{}{}",
                    shape(r#"<p:ph type="title"/>"#, None),
                    shape(r#"<p:ph idx="1"/>"#, Some((457200, 1700000, 8229600, 4400000)))
                ),
            )
            .into_bytes(),
        ),
        (
            "ppt/slideLayouts/_rels/slideLayout2.xml.rels",
            if ole {
                rels(&[
                    ("rId1", "slideMaster", "../slideMasters/slideMaster1.xml"),
                    ("rId2", "oleObject", "../embeddings/oleObject1.bin"),
                ])
            } else {
                rels(&[("rId1", "slideMaster", "../slideMasters/slideMaster1.xml")])
            }
            .into_bytes(),
        ),
        ("ppt/embeddings/oleObject1.bin", b"ole".to_vec()),
        (
            "ppt/theme/theme1.xml",
            format!(r#"<?xml version="1.0" encoding="UTF-8"?><a:theme xmlns:a="{A}" name="School"/>"#).into_bytes(),
        ),
        ("ppt/media/logo.png", b"\x89PNG\r\n\x1a\nlogo".to_vec()),
    ];
    edit(&mut parts);
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in parts {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(&data).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[test]
fn a_template_lends_its_master_layouts_theme_and_images() {
    let template = read_template(&potx(), Limits::default()).unwrap();
    assert_eq!(template.size, (9_144_000, 6_858_000));
    assert_eq!(template.master.name, "ppt/slideMasters/slideMaster1.xml");
    let names: Vec<&str> = template.layouts.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(names, ["Title Slide", "Title and Content"]);
    // Placeholders by type and index; an untyped one is `obj`.
    let content = &template.layouts[1];
    let kinds: Vec<(&str, u32)> = content
        .placeholders
        .iter()
        .map(|p| (p.kind.as_str(), p.idx))
        .collect();
    assert_eq!(kinds, [("title", 0), ("obj", 1)]);
    // A title without a frame of its own takes the master's.
    assert_eq!(
        template
            .frame(&content.placeholders[0])
            .map(|f| (f.y, f.height)),
        Some((274_638, 1_143_000))
    );
    assert_eq!(
        template.frame(&content.placeholders[1]).map(|f| f.y),
        Some(1_700_000)
    );
    // The theme and the logo are lent; the hyperlink is outside the
    // package; the embedded object is not copied, and named.
    let others: Vec<&str> = template.others.keys().map(String::as_str).collect();
    assert_eq!(others, ["ppt/media/logo.png", "ppt/theme/theme1.xml"]);
    assert_eq!(template.external, 1);
    assert_eq!(template.unsupported, ["ppt/embeddings/oleObject1.bin"]);
    // The macros are never read, but noticed.
    assert!(template.macros);
}

#[test]
fn a_template_that_reaches_outside_the_deck_is_refused() {
    let layout = "ppt/slideLayouts/_rels/slideLayout2.xml.rels";
    let theme = "ppt/theme/_rels/theme1.xml.rels";
    let image = "ppt/media/_rels/logo.png.rels";
    let refused = |name: &'static str, kind: &str, target: &str| {
        let data = rels(&[("rId9", kind, target)])
            .replace("/>", r#" TargetMode="External"/>"#)
            .replace(
                r#"TargetMode="External" TargetMode="External""#,
                r#"TargetMode="External""#,
            );
        let file = potx_edited(false, |parts| {
            parts.retain(|(n, _)| *n != name);
            parts.push((name, data.into_bytes()));
        });
        match read_template(&file, Limits::default()) {
            Ok(_) => None,
            Err(TemplateError::Outside { part, .. }) => Some(part),
            Err(other) => panic!("{other}"),
        }
    };
    let image_at = "http://tracker.example/x.png";
    for (name, kind, target, part) in [
        (
            layout,
            "image",
            image_at,
            "ppt/slideLayouts/slideLayout2.xml",
        ),
        (
            layout,
            "oleObject",
            "file:///C:/sheet.xlsx",
            "ppt/slideLayouts/slideLayout2.xml",
        ),
        (
            layout,
            "video",
            "https://tracker.example/v",
            "ppt/slideLayouts/slideLayout2.xml",
        ),
        (
            layout,
            "hyperlink",
            "file:///C:/program.exe",
            "ppt/slideLayouts/slideLayout2.xml",
        ),
        (theme, "image", image_at, "ppt/theme/theme1.xml"),
        (image, "image", image_at, "ppt/media/logo.png"),
    ] {
        assert_eq!(
            refused(name, kind, target).as_deref(),
            Some(part),
            "{name} {kind}"
        );
    }
    assert_eq!(
        refused(layout, "hyperlink", "mailto:office@school.example"),
        None
    );
}

#[test]
fn a_template_outside_the_limits_is_refused() {
    let file = potx();
    let read = |limits: Limits| read_template(&file, limits);
    assert!(matches!(
        read(Limits {
            entries: 5,
            ..Limits::default()
        }),
        Err(TemplateError::Limit(_))
    ));
    assert!(matches!(
        read(Limits {
            file_bytes: 100,
            ..Limits::default()
        }),
        Err(TemplateError::Limit(_))
    ));
    assert!(matches!(
        read(Limits {
            unpacked_bytes: 500,
            ..Limits::default()
        }),
        Err(TemplateError::Limit(_))
    ));
    assert_eq!(
        read_template(b"PK not really", Limits::default()),
        Err(TemplateError::NotZip)
    );
}

fn text(text: &str, id: u32) -> TextBody {
    TextBody {
        paragraphs: vec![Paragraph::new(vec![DeckRun {
            text: text.to_owned(),
            style: TextStyle::default(),
            provenance: ProvenanceId(id),
        }])],
        shrink: None,
        columns: None,
        grows: false,
        anchor: None,
    }
}

fn entries(bytes: &[u8]) -> BTreeMap<String, Vec<u8>> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    (0..archive.len())
        .map(|i| {
            let mut file = archive.by_index(i).unwrap();
            let name = file.name().unwrap().into_owned();
            let mut data = Vec::new();
            file.read_to_end(&mut data).unwrap();
            (name, data)
        })
        .collect()
}

#[test]
fn a_deck_is_written_on_a_templates_master_and_layouts() {
    let template = read_template(&potx_with(false), Limits::default()).unwrap();
    let frame = |y| Frame {
        x: 457_200,
        y,
        width: 8_229_600,
        height: 1_000_000,
    };
    let layouts = template
        .layouts
        .iter()
        .map(|l| Layout {
            name: l.name.clone(),
            placeholders: vec![
                LayoutPlaceholder {
                    shape: None,
                    align: None,
                    anchor: None,
                    kind: PlaceholderKind::Title,
                    frame: frame(300_000),
                },
                LayoutPlaceholder {
                    shape: None,
                    align: None,
                    anchor: None,
                    kind: PlaceholderKind::Body,
                    frame: frame(1_700_000),
                },
            ],
        })
        .collect();
    let mut cover = DeckSlide::new(0);
    cover.title = Some(text("Waves", 1));
    let mut content = DeckSlide::new(1);
    content.title = Some(text("Superposition", 2));
    content.body = Some(text("Displacements add.", 3));
    let deck = Deck {
        size: template.size,
        layouts,
        slides: vec![cover, content],
        template: Some(Arc::new(template)),
        ..Deck::default()
    };
    let written = deck.write(&ZipOptions::default()).unwrap();
    assert_eq!(
        written.bytes,
        deck.write(&ZipOptions::default()).unwrap().bytes
    );
    let files = entries(&written.bytes);
    let file = |name: &str| String::from_utf8(files[name].clone()).unwrap();
    // The template's parts, under the package's own names, with their
    // bytes; nothing of the deck's own master.
    let names: Vec<&str> = files.keys().map(String::as_str).collect();
    for name in [
        "ppt/slideMasters/slideMaster1.xml",
        "ppt/slideLayouts/slideLayout1.xml",
        "ppt/slideLayouts/slideLayout2.xml",
        "ppt/theme/theme1.xml",
        "ppt/media/template1.png",
    ] {
        assert!(names.contains(&name), "{name} missing from {names:?}");
    }
    assert!(!names.iter().any(|n| n.contains("vbaProject")));
    assert!(!names.contains(&"ppt/slideLayouts/slideLayout3.xml"));
    assert!(file("ppt/theme/theme1.xml").contains(r#"name="School""#));
    assert!(file("ppt/slideLayouts/slideLayout1.xml").contains(r#"name="Title Slide""#));
    // The master keeps its relationship ids, its hyperlink outside the
    // package included, so its markup still finds what it names.
    let master_rels = file("ppt/slideMasters/_rels/slideMaster1.xml.rels");
    for (id, target) in [
        ("rId1", "../slideLayouts/slideLayout1.xml"),
        ("rId2", "../slideLayouts/slideLayout2.xml"),
        ("rId3", "../theme/theme1.xml"),
        ("rId4", "../media/template1.png"),
        ("rId5", "https://example.org/"),
    ] {
        assert!(
            master_rels.contains(&format!(r#"Id="{id}""#))
                && master_rels.contains(&format!(r#"Target="{target}""#)),
            "{id} -> {target} in {master_rels}"
        );
    }
    assert!(master_rels.contains(r#"TargetMode="External""#));
    assert!(file("ppt/presentation.xml").contains(r#"<p:sldMasterId id="2147483648""#));
    assert!(file("ppt/presentation.xml").contains(r#"cx="9144000" cy="6858000""#));
    // Each slide relates to its template layout and takes its
    // placeholders' types and indices.
    let rels = |n| file(&format!("ppt/slides/_rels/slide{n}.xml.rels"));
    assert!(rels(1).contains("slideLayout1.xml"));
    assert!(rels(2).contains("slideLayout2.xml"));
    assert!(file("ppt/slides/slide1.xml").contains(r#"<p:ph type="ctrTitle"/>"#));
    let second = file("ppt/slides/slide2.xml");
    assert!(second.contains(r#"<p:ph type="title"/>"#));
    assert!(second.contains(r#"<p:ph idx="1"/>"#), "{second}");
    let types = file("[Content_Types].xml");
    assert!(types.contains("slideMaster1.xml"));
    assert!(types.contains(r#"Extension="png""#) || types.contains("template1.png"));
}

#[test]
fn a_template_with_an_embedded_object_is_not_copied() {
    let template = read_template(&potx(), Limits::default()).unwrap();
    let deck = Deck {
        slides: vec![DeckSlide::new(0)],
        template: Some(Arc::new(template)),
        ..Deck::default()
    };
    assert!(deck.write(&ZipOptions::default()).is_err());
}

/// Replaces a part's bytes.
fn replace(parts: &mut [(&str, Vec<u8>)], name: &str, bytes: Vec<u8>) {
    parts.iter_mut().find(|(n, _)| *n == name).unwrap().1 = bytes;
}

#[test]
fn a_master_without_layouts_is_no_template() {
    let file = potx_edited(false, |parts| {
        let master = String::from_utf8(
            parts
                .iter()
                .find(|(n, _)| *n == "ppt/slideMasters/slideMaster1.xml")
                .unwrap()
                .1
                .clone(),
        )
        .unwrap();
        let start = master.find("<p:sldLayoutIdLst>").unwrap();
        let end = master.find("</p:sldLayoutIdLst>").unwrap() + "</p:sldLayoutIdLst>".len();
        let emptied = format!("{}<p:sldLayoutIdLst/>{}", &master[..start], &master[end..]);
        replace(
            parts,
            "ppt/slideMasters/slideMaster1.xml",
            emptied.into_bytes(),
        );
    });
    assert_eq!(
        read_template(&file, Limits::default()),
        Err(TemplateError::NotPresentation)
    );
}

#[test]
fn a_slide_size_outside_powerpoints_is_brought_within_it() {
    let file = potx_edited(false, |parts| {
        let presentation = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><p:presentation xmlns:p="{P}" xmlns:r="{R}"><p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId1"/></p:sldMasterIdLst><p:sldSz cx="0" cy="99999999999"/></p:presentation>"#
        );
        replace(parts, "ppt/presentation.xml", presentation.into_bytes());
    });
    let template = read_template(&file, Limits::default()).unwrap();
    assert_eq!(template.size, (914_400, 51_206_400));
}

#[test]
fn placeholders_inherit_as_powerpoint_inherits_them() {
    // A centred title and a subtitle without frames of their own, and
    // pictures listed out of the order of their indices, one without a
    // frame.
    let file = potx_edited(false, |parts| {
        let shapes = [
            shape(r#"<p:ph type="ctrTitle"/>"#, None),
            shape(r#"<p:ph type="subTitle" idx="1"/>"#, None),
            shape(r#"<p:ph type="pic" idx="14"/>"#, Some((0, 0, 100, 100))),
            shape(r#"<p:ph type="pic" idx="12"/>"#, None),
            shape(r#"<p:ph type="pic" idx="13"/>"#, Some((200, 0, 100, 100))),
        ]
        .concat();
        replace(
            parts,
            "ppt/slideLayouts/slideLayout1.xml",
            layout("Title Slide", &shapes).into_bytes(),
        );
    });
    let template = read_template(&file, Limits::default()).unwrap();
    let cover = &template.layouts[0];
    let frame =
        |kind: &str| template.frame(cover.placeholders.iter().find(|p| p.kind == kind).unwrap());
    assert_eq!(frame("ctrTitle").map(|f| f.y), Some(274_638));
    assert_eq!(frame("subTitle").map(|f| f.y), Some(1_600_200));
    let pictures: Vec<u32> = template.pictures(cover).iter().map(|p| p.idx).collect();
    assert_eq!(pictures, [13, 14]);
}

#[test]
fn an_image_without_an_extension_is_named_by_its_bytes() {
    let file = potx_edited(false, |parts| {
        let rels = rels(&[
            ("rId1", "slideLayout", "../slideLayouts/slideLayout1.xml"),
            ("rId2", "slideLayout", "../slideLayouts/slideLayout2.xml"),
            ("rId3", "theme", "../theme/theme1.xml"),
            ("rId4", "image", "../media/image1"),
            ("rId5", "hyperlink", "https://example.org/"),
        ]);
        replace(
            parts,
            "ppt/slideMasters/_rels/slideMaster1.xml.rels",
            rels.into_bytes(),
        );
        parts.push(("ppt/media/image1", b"\x89PNG\r\n\x1a\nlogo".to_vec()));
    });
    let template = read_template(&file, Limits::default()).unwrap();
    let deck = Deck {
        slides: vec![DeckSlide::new(0)],
        layouts: vec![Layout {
            name: "Title Slide".into(),
            placeholders: Vec::new(),
        }],
        template: Some(Arc::new(template)),
        ..Deck::default()
    };
    let written = deck.write(&ZipOptions::default()).unwrap();
    let files = entries(&written.bytes);
    assert!(
        files.contains_key("ppt/media/template1.png"),
        "{:?}",
        files.keys()
    );
}

#[test]
fn a_limits_message_names_the_limit_in_force() {
    let error = read_template(
        &potx(),
        Limits {
            entries: 5,
            ..Limits::default()
        },
    )
    .unwrap_err();
    assert_eq!(
        error.to_string(),
        "the template is too large: it has more than 5 entries"
    );
}
