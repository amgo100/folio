//! Reading a PowerPoint template (SPEC §11.3, `pptx-template`): a small
//! `.potx` written by hand, with what a template lends (slide size,
//! master, layouts with their placeholders, theme, an image) and what it
//! must not bring along (macros, an embedded object, an external link).

use std::io::{Cursor, Write};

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
    let parts: Vec<(&str, Vec<u8>)> = vec![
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
            rels(&[
                ("rId1", "slideMaster", "../slideMasters/slideMaster1.xml"),
                ("rId2", "oleObject", "../embeddings/oleObject1.bin"),
            ])
            .into_bytes(),
        ),
        ("ppt/embeddings/oleObject1.bin", b"ole".to_vec()),
        (
            "ppt/theme/theme1.xml",
            format!(r#"<?xml version="1.0" encoding="UTF-8"?><a:theme xmlns:a="{A}" name="School"/>"#).into_bytes(),
        ),
        ("ppt/media/logo.png", b"\x89PNG\r\n\x1a\nlogo".to_vec()),
    ];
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
