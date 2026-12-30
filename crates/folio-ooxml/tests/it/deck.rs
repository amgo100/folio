//! The PPTX writer of SPEC §11.3 (`folio_ooxml::deck`): a deck with a
//! master, two layouts, placeholders, a list, a numbered list, a picture
//! placeholder, a free picture, a table with merged cells and speaker
//! notes, byte-identical across runs, every XML part well-formed, and the
//! parts and placeholders PowerPoint needs to restyle it from the master.
//! With `FOLIO_OOXML_OUT` naming a directory, the deck is written there as
//! `folio-ooxml-deck.pptx`, for the Office check (`tests/office`).

use std::io::{Cursor, Read};

use folio_ooxml::ZipOptions;
use folio_ooxml::deck::{
    Align, Bullet, Color, Deck, DeckPicture, DeckRun, DeckSlide, FontRef, FooterPiece, Frame,
    Layout, LayoutPlaceholder, LayoutTitle, Master, Metadata, Paragraph, PlaceholderKind, Section,
    Shape, Shrink, Table, TableCell, TextBody, TextColumns, TextStyle,
};
use folio_ooxml::media::Image;
use folio_ooxml::provenance::{Emitted, ProvenanceId};
use folio_ooxml::theme::{ColorSlot, FontSlot, Rgb, Theme};

fn png() -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, 4, 2);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().unwrap();
    writer
        .write_image_data(&[0x25, 0x63, 0xEB].repeat(8))
        .unwrap();
    writer.finish().unwrap();
    out
}

fn run(text: &str, id: u32) -> DeckRun {
    DeckRun {
        text: text.to_owned(),
        style: TextStyle::default(),
        provenance: ProvenanceId(id),
    }
}

fn body(paragraphs: &[&str], id: u32) -> TextBody {
    TextBody {
        paragraphs: paragraphs
            .iter()
            .map(|text| Paragraph::new(vec![run(text, id)]))
            .collect(),
        shrink: None,
        columns: None,
        grows: false,
        anchor: None,
    }
}

fn frame(x: i64, y: i64, width: i64, height: i64) -> Frame {
    Frame {
        x,
        y,
        width,
        height,
    }
}

fn picture(id: u32) -> DeckPicture {
    DeckPicture {
        image: Image::Png(png()),
        width: 914_400,
        height: 457_200,
        alt: "A blue bar".into(),
        provenance: ProvenanceId(id),
        clip: None,
        camera: false,
    }
}

fn deck() -> Deck {
    let mut theme = Theme::default();
    theme.name = "School".into();
    theme.set_color(ColorSlot::Accent1, Rgb(0x1F, 0x5F, 0xA8));
    theme.set_font(FontSlot::Major, "Source Sans 3");
    theme.set_font(FontSlot::Minor, "Source Serif 4");
    let (w, h) = (12_192_000, 6_858_000);
    let title = frame(w / 20, h / 20, w * 9 / 10, h * 3 / 20);
    let content = frame(w / 20, h * 22 / 100, w * 9 / 10, h * 70 / 100);
    let layouts = vec![
        Layout {
            name: "Title and Content".into(),
            placeholders: vec![
                LayoutPlaceholder {
                    shape: None,
                    align: None,
                    anchor: None,
                    kind: PlaceholderKind::Title,
                    frame: title,
                },
                LayoutPlaceholder {
                    shape: None,
                    align: None,
                    anchor: None,
                    kind: PlaceholderKind::Body,
                    frame: content,
                },
            ],
        },
        Layout {
            name: "Picture with Caption".into(),
            placeholders: vec![
                LayoutPlaceholder {
                    shape: None,
                    align: None,
                    anchor: None,
                    kind: PlaceholderKind::Title,
                    frame: title,
                },
                LayoutPlaceholder {
                    shape: None,
                    align: None,
                    anchor: None,
                    kind: PlaceholderKind::Picture,
                    frame: frame(w / 2, h / 4, w * 2 / 5, h / 2),
                },
                LayoutPlaceholder {
                    shape: None,
                    align: None,
                    anchor: None,
                    kind: PlaceholderKind::Other("caption".into()),
                    frame: frame(w / 20, h / 4, w * 2 / 5, h / 2),
                },
            ],
        },
    ];
    let mut list = body(&["Velocity is the rate of change of displacement."], 2);
    for (i, item) in ["It has a magnitude.", "It has a direction."]
        .iter()
        .enumerate()
    {
        list.paragraphs.push(Paragraph {
            bullet: Bullet::Inherit,
            level: i as u8,
            ..Paragraph::new(vec![DeckRun {
                style: TextStyle {
                    bold: Some(true),
                    color: Some(Color::Scheme(ColorSlot::Accent1)),
                    ..TextStyle::default()
                },
                ..run(item, 3)
            }])
        });
    }
    list.paragraphs.push(Paragraph {
        bullet: Bullet::Number(3),
        ..Paragraph::new(vec![run("Third, numbered.", 3)])
    });
    let mut first = DeckSlide::new(0);
    first.title = Some(body(&["Velocity"], 1));
    first.body = Some(list);
    first.notes = Some(body(&["Remind them that displacement is a vector."], 4));
    first.shapes.push(Shape::Table {
        frame: frame(w / 2, h * 6 / 10, w * 2 / 5, h / 4),
        table: Table {
            columns: vec![1_500_000, 1_500_000, 1_500_000],
            rows: vec![
                (
                    370_840,
                    vec![
                        TableCell::Cell {
                            body: body(&["Quantity"], 5),
                            colspan: 2,
                            rowspan: 1,
                            top: None,
                            bottom: None,
                            left: None,
                            right: None,
                            fill: None,
                        },
                        TableCell::Covered {
                            horizontal: true,
                            vertical: false,
                        },
                        TableCell::Cell {
                            body: body(&["Unit"], 5),
                            colspan: 1,
                            rowspan: 1,
                            top: None,
                            bottom: None,
                            left: None,
                            right: None,
                            fill: None,
                        },
                    ],
                ),
                (
                    370_840,
                    vec![
                        TableCell::Cell {
                            body: body(&["v"], 6),
                            colspan: 1,
                            rowspan: 1,
                            top: None,
                            bottom: None,
                            left: None,
                            right: None,
                            fill: None,
                        },
                        TableCell::Cell {
                            body: body(&["velocity"], 6),
                            colspan: 1,
                            rowspan: 1,
                            top: None,
                            bottom: None,
                            left: None,
                            right: None,
                            fill: None,
                        },
                        TableCell::Cell {
                            body: body(&["m/s"], 6),
                            colspan: 1,
                            rowspan: 1,
                            top: None,
                            bottom: None,
                            left: None,
                            right: None,
                            fill: None,
                        },
                    ],
                ),
            ],
            header: true,
            ruled: false,
        },
    });
    let mut second = DeckSlide::new(1);
    second.title = Some(body(&["A picture"], 7));
    second.pictures = vec![
        (picture(8), frame(w / 2, h / 4, w * 2 / 5, h / 2)),
        (picture(9), frame(0, 0, 914_400, 457_200)),
    ];
    second.shapes.push(Shape::Text {
        frame: frame(w / 20, h * 8 / 10, w * 9 / 10, h / 10),
        body: TextBody {
            paragraphs: vec![Paragraph::new(vec![DeckRun {
                style: TextStyle {
                    font: Some(FontRef::Minor),
                    size: Some(1800),
                    italic: Some(true),
                    color: Some(Color::Rgb(Rgb(0x33, 0x33, 0x33))),
                    ..TextStyle::default()
                },
                ..run("Questions?\nAsk now.", 10)
            }])],
            shrink: Some(Shrink {
                font_scale: 92_500,
                line_reduction: 10_000,
            }),
            columns: None,
            grows: false,
            anchor: None,
        },
    });
    // A slide of a layout with no body: its body goes in a text box.
    let mut third = DeckSlide::new(1);
    third.body = Some(body(&["Summary."], 11));
    Deck {
        theme,
        language: "en-GB".into(),
        size: (w, h),
        master: Master {
            name: "School".into(),
            background: Some(Color::Scheme(ColorSlot::Light2)),
            title: TextStyle {
                size: Some(3200),
                color: Some(Color::Scheme(ColorSlot::Accent1)),
                ..TextStyle::default()
            },
            body: TextStyle {
                size: Some(2000),
                ..TextStyle::default()
            },
            title_align: None,
            layout_titles: Vec::new(),
            space_before: None,
            raises: Vec::new(),
            line_percent: None,
            title_line_percent: None,
            bullets: Vec::new(),
        },
        layouts,
        frames: Vec::new(),
        slides: vec![first, second, third],
        metadata: Metadata {
            title: Some("Waves".into()),
            subject: Some("Year 12 physics".into()),
        },
        footer: Vec::new(),
        template: None,
        fonts: Vec::new(),
        pictures: Vec::new(),
        placed: Vec::new(),
        over_text: Vec::new(),
        unsupported: Vec::new(),
        direct: Vec::new(),
        grids: Vec::new(),
        // The title slide in an unnamed section of its own, the others in
        // one of theirs (SPEC §11.3).
        sections: vec![Section {
            name: "Waves on a string".into(),
            first: 1,
        }],
        others: Vec::new(),
        backdrops: Vec::new(),
        editable: false,
    }
}

fn entries(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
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

fn well_formed(name: &str, data: &[u8]) {
    use quick_xml::events::Event;
    let mut reader = quick_xml::Reader::from_reader(data);
    reader.config_mut().check_end_names = true;
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(e) => panic!("{name} is not well-formed: {e}"),
        }
        buf.clear();
    }
}

fn part(entries: &[(String, Vec<u8>)], name: &str) -> String {
    let data = &entries
        .iter()
        .find(|(n, _)| n == name)
        .unwrap_or_else(|| panic!("no part {name}"))
        .1;
    String::from_utf8(data.clone()).unwrap()
}

#[test]
fn deck_package() {
    let written = deck().write(&ZipOptions::default()).unwrap();
    assert_eq!(
        written.bytes,
        deck().write(&ZipOptions::default()).unwrap().bytes
    );
    if let Some(dir) = std::env::var_os("FOLIO_OOXML_OUT") {
        std::fs::write(
            std::path::Path::new(&dir).join("folio-ooxml-deck.pptx"),
            &written.bytes,
        )
        .unwrap();
    }
    let entries = entries(&written.bytes);
    for (name, data) in &entries {
        if name.ends_with(".xml") || name.ends_with(".rels") {
            well_formed(name, data);
        }
    }
    let names: Vec<&str> = entries.iter().map(|e| e.0.as_str()).collect();
    for expected in [
        "ppt/slideMasters/slideMaster1.xml",
        "ppt/slideLayouts/slideLayout1.xml",
        "ppt/slideLayouts/slideLayout2.xml",
        "ppt/notesMasters/notesMaster1.xml",
        "ppt/notesSlides/notesSlide1.xml",
        "ppt/tableStyles.xml",
        "ppt/media/image1.png",
    ] {
        assert!(names.contains(&expected), "{expected} in {names:?}");
    }
    // One image stored once, however many pictures show it.
    assert!(!names.contains(&"ppt/media/image2.png"));

    let master = part(&entries, "ppt/slideMasters/slideMaster1.xml");
    assert!(master.contains(r#"<p:ph type="title"/>"#), "{master}");
    assert!(
        master.contains(r#"<p:ph type="body" idx="1"/>"#),
        "{master}"
    );
    assert!(master.contains(r#"<p:titleStyle><a:lvl1pPr algn="l" marL="0" indent="0"><a:buNone/><a:defRPr sz="3200"><a:solidFill><a:schemeClr val="accent1"/>"#), "{master}");
    assert!(
        master.contains(
            r#"<p:cSld name="School"><p:bg><p:bgPr><a:solidFill><a:schemeClr val="bg2"/>"#
        ),
        "{master}"
    );
    let layout = part(&entries, "ppt/slideLayouts/slideLayout1.xml");
    assert!(layout.contains(r#"type="obj""#), "{layout}");
    assert!(
        layout.contains(r#"<p:cSld name="Title and Content">"#),
        "{layout}"
    );
    let layout = part(&entries, "ppt/slideLayouts/slideLayout2.xml");
    assert!(
        layout.contains(r#"<p:ph type="pic" idx="110"/>"#),
        "{layout}"
    );
    assert!(
        layout.contains(r#"<p:ph type="body" idx="10"/>"#),
        "{layout}"
    );

    let slide = part(&entries, "ppt/slides/slide1.xml");
    // The title and body go into the layout's placeholders, with only the
    // formatting their runs give themselves.
    assert!(
        slide.contains(r#"<p:ph type="title"/></p:nvPr></p:nvSpPr><p:spPr/>"#),
        "{slide}"
    );
    assert!(
        slide.contains(r#"<a:rPr lang="en-GB"/><a:t>Velocity</a:t>"#),
        "{slide}"
    );
    assert!(slide.contains(r#"<p:ph idx="1"/>"#), "{slide}");
    assert!(
        slide.contains(r#"<a:pPr marL="0" indent="0"><a:buNone/></a:pPr>"#),
        "{slide}"
    );
    assert!(slide.contains(r#"<a:pPr lvl="1"/>"#), "{slide}");
    assert!(
        slide.contains(r#"<a:buAutoNum type="arabicPeriod" startAt="3"/>"#),
        "{slide}"
    );
    assert!(
        slide
            .contains(r#"<a:tableStyleId>{5C22544A-7EE6-4342-B048-85BDC9FD1C3A}</a:tableStyleId>"#),
        "{slide}"
    );
    assert!(slide.contains(r#"<a:tc gridSpan="2">"#), "{slide}");
    assert!(slide.contains(r#"<a:tc hMerge="1">"#), "{slide}");
    let rels = part(&entries, "ppt/slides/_rels/slide1.xml.rels");
    assert!(rels.contains("notesSlide1.xml"), "{rels}");

    let slide = part(&entries, "ppt/slides/slide2.xml");
    assert!(slide.contains(r#"<p:ph type="pic" idx="110"/>"#), "{slide}");
    assert!(slide.contains(r#"<a:br>"#), "{slide}");
    assert!(slide.contains(r#"<a:latin typeface="+mn-lt"/>"#), "{slide}");
    assert!(
        slide.contains(r#"<a:normAutofit fontScale="92500" lnSpcReduction="10000"/>"#),
        "{slide}"
    );
    let slide = part(&entries, "ppt/slides/slide3.xml");
    assert!(slide.contains(r#"txBox="1""#), "{slide}");

    let notes = part(&entries, "ppt/notesSlides/notesSlide1.xml");
    assert!(notes.contains("Remind them"), "{notes}");
    let core = part(&entries, "docProps/core.xml");
    assert!(core.contains("<dc:title>Waves</dc:title>"), "{core}");
    assert!(!core.contains("dcterms"), "{core}");
    let presentation = part(&entries, "ppt/presentation.xml");
    assert!(
        presentation.contains("<p:notesMasterIdLst>"),
        "{presentation}"
    );
    // The sections (SPEC §11.3): the title slide in an unnamed one, the
    // others in theirs, after the presentation's other content, with ids
    // made from the sections, as PowerPoint writes GUIDs.
    let at = presentation.find("<p:extLst>").expect("a section list");
    assert!(at > presentation.find("<p:notesSz").unwrap());
    let sections = &presentation[at..];
    assert!(
        sections.contains(r#"<p:ext uri="{521415D9-36F7-43E2-AB2F-B90AF26B5E84}">"#),
        "{sections}"
    );
    let names: Vec<&str> = sections
        .match_indices(r#"<p14:section name=""#)
        .map(|(i, m)| {
            let rest = &sections[i + m.len()..];
            &rest[..rest.find('"').unwrap()]
        })
        .collect();
    assert_eq!(names, ["", "Waves on a string"]);
    let opening = &sections[..sections.find("Waves on a string").unwrap()];
    assert_eq!(opening.matches("<p14:sldId ").count(), 1, "{sections}");
    assert!(opening.contains(r#"<p14:sldId id="256"/>"#), "{sections}");
    assert_eq!(sections.matches("<p14:sldId ").count(), 3, "{sections}");
    let ids: Vec<&str> = sections
        .match_indices(r#" id="{"#)
        .map(|(i, _)| &sections[i + 5..i + 43])
        .collect();
    assert_eq!(ids.len(), 2);
    assert_ne!(ids[0], ids[1]);
    assert!(
        ids.iter().all(|id| id.ends_with('}') && id.len() == 38),
        "{ids:?}"
    );

    // Every run and picture is logged with its provenance, in file order.
    let log = written.provenance.entries();
    assert_eq!(log[0].provenance, ProvenanceId(1));
    assert!(
        log.iter()
            .any(|e| e.part == "/ppt/notesSlides/notesSlide1.xml"
                && e.emitted == Emitted::Run("Remind them that displacement is a vector.".into()))
    );
    assert_eq!(
        log.iter()
            .filter(|e| matches!(e.emitted, Emitted::Picture { .. }))
            .count(),
        2
    );
}

/// The names of the sections of a deck's `presentation.xml`, each with its
/// slides' ids, or `None` without a section list.
fn section_list(deck: &Deck) -> Option<Vec<(String, Vec<String>)>> {
    let entries = entries(&deck.write(&ZipOptions::default()).unwrap().bytes);
    let presentation = part(&entries, "ppt/presentation.xml");
    let at = presentation.find("<p14:sectionLst")?;
    let list = &presentation[at..];
    Some(
        list.split("<p14:section name=\"")
            .skip(1)
            .map(|section| {
                let name = section[..section.find('"').unwrap()].to_string();
                let ids = section
                    .split("<p14:sldId id=\"")
                    .skip(1)
                    .map(|id| id[..id.find('"').unwrap()].to_string())
                    .collect();
                (name, ids)
            })
            .collect(),
    )
}

/// A section that holds no slides, such as one for a heading after a
/// deck's last slide, is not written (SPEC §11.3, #1430).
#[test]
fn sections_without_slides_are_left_out() {
    let ids = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect::<Vec<_>>();
    let section = |name: &str, first| Section {
        name: name.into(),
        first,
    };

    // A heading after the last slide: no section, and no unnamed one.
    let mut d = deck();
    d.sections = vec![section("Data and formulae", 3)];
    assert_eq!(section_list(&d), None);

    // Empty sections between others and at the end are left out; the
    // others keep their slides.
    d.sections = vec![
        section("Waves on a string", 1),
        section("Interlude", 2),
        section("Standing waves", 2),
        section("Appendix", 3),
    ];
    assert_eq!(
        section_list(&d).unwrap(),
        [
            (String::new(), ids(&["256"])),
            ("Waves on a string".into(), ids(&["257"])),
            ("Standing waves".into(), ids(&["258"])),
        ]
    );

    // A section from the first slide: no unnamed one before it.
    d.sections = vec![section("Waves", 0), section("Appendix", 3)];
    assert_eq!(
        section_list(&d).unwrap(),
        [("Waves".into(), ids(&["256", "257", "258"]))]
    );
}

#[test]
fn a_body_in_columns_takes_num_col() {
    // A column set on a slide (SPEC §13.2): PowerPoint's columns on the
    // body's text, with the gap between them.
    let mut deck = deck();
    let body = deck.slides[0]
        .body
        .as_mut()
        .expect("the first slide has a body");
    body.columns = Some(TextColumns {
        count: 2,
        space: 457_200,
    });
    let written = deck.write(&ZipOptions::default()).unwrap();
    let entries = entries(&written.bytes);
    let slide = part(&entries, "ppt/slides/slide1.xml");
    well_formed("ppt/slides/slide1.xml", slide.as_bytes());
    assert!(
        slide.contains(r#"<a:bodyPr numCol="2" spcCol="457200">"#),
        "{slide}"
    );
    // The other slides' bodies keep one column.
    let second = part(&entries, "ppt/slides/slide2.xml");
    assert!(!second.contains("numCol"), "{second}");
}

#[test]
fn slides_on_several_masters() {
    // A second master (SPEC §11.3, #1321): its own part, theme and copy of
    // the layouts, listed after the first, and a slide on it relates to
    // its copy of the slide's layout.
    let mut deck = deck();
    let layouts = deck.layouts.len();
    deck.others.push(Master {
        name: "Recap".into(),
        background: Some(Color::Rgb(Rgb(0x10, 0x20, 0x30))),
        title: TextStyle {
            size: Some(4000),
            ..TextStyle::default()
        },
        title_align: Some(Align::Center),
        layout_titles: vec![LayoutTitle {
            layout: 0,
            style: TextStyle {
                bold: Some(true),
                ..TextStyle::default()
            },
            align: Some(Align::End),
            line_percent: Some(110_000),
        }],
        body: TextStyle::default(),
        space_before: None,
        raises: vec![folio_ooxml::deck::Raise {
            layout: 0,
            kind: PlaceholderKind::Title,
            by: 12_700,
        }],
        line_percent: None,
        title_line_percent: None,
        bullets: Vec::new(),
    });
    deck.slides[1].master = 1;
    let written = deck.write(&ZipOptions::default()).unwrap();
    let entries = entries(&written.bytes);
    for (name, data) in &entries {
        if name.ends_with(".xml") || name.ends_with(".rels") {
            well_formed(name, data);
        }
    }
    let presentation = part(&entries, "ppt/presentation.xml");
    assert_eq!(
        presentation.matches("<p:sldMasterId ").count(),
        2,
        "{presentation}"
    );
    let second = part(&entries, "ppt/slideMasters/slideMaster2.xml");
    assert!(second.contains(r#"name="Recap""#), "{second}");
    assert!(second.contains("102030"), "{second}");
    assert!(second.contains(r#"sz="4000""#), "{second}");
    // Its titles are centred, but on its copy of the first layout, whose
    // title has a style of its own (D-1996-1).
    assert!(
        second.contains(r#"<p:titleStyle><a:lvl1pPr algn="ctr""#),
        "{second}"
    );
    // On every level, as the master's, for a nested list in a title.
    let spacing = r#"<a:lnSpc><a:spcPct val="110000"/></a:lnSpc>"#;
    let level = |n| format!(r#"<a:lvl{n}pPr algn="r">{spacing}<a:defRPr b="1"/></a:lvl{n}pPr>"#);
    let levels: String = (1..=9).map(level).collect();
    let own = format!("<a:lstStyle>{levels}</a:lstStyle>");
    let styled = |(name, data): &&(String, Vec<u8>)| {
        name.starts_with("ppt/slideLayouts/slideLayout")
            && String::from_utf8_lossy(data).contains(&own)
    };
    let styled: Vec<_> = entries.iter().filter(styled).map(|(n, _)| n).collect();
    let copy = format!("ppt/slideLayouts/slideLayout{}.xml", layouts + 1);
    assert_eq!(styled, [&copy]);
    // Its titles start a point higher than the first master's.
    let first = part(&entries, "ppt/slideMasters/slideMaster1.xml");
    let top = |xml: &str| -> i64 {
        let title = xml.split("type=\"title\"").nth(1).unwrap();
        let y = title.split(" y=\"").nth(1).unwrap();
        y.split('"').next().unwrap().parse().unwrap()
    };
    assert_eq!(top(&first) - top(&second), 12_700);
    let rels = part(&entries, "ppt/slideMasters/_rels/slideMaster2.xml.rels");
    assert!(rels.contains("theme3.xml"), "{rels}");
    // PowerPoint calls a master by the name of its theme (#2024).
    let theme = part(&entries, "ppt/theme/theme3.xml");
    assert!(theme.contains(r#" name="Recap""#), "{theme}");
    // The ids of the masters and their layouts are unique.
    let first = part(&entries, "ppt/slideMasters/slideMaster1.xml");
    let ids = |xml: &str, tag: &str| -> Vec<String> {
        xml.split(tag)
            .skip(1)
            .map(|rest| rest.split('"').nth(1).unwrap().to_owned())
            .collect()
    };
    let mut all = ids(&presentation, "<p:sldMasterId id=");
    all.extend(ids(&first, "<p:sldLayoutId id="));
    all.extend(ids(&second, "<p:sldLayoutId id="));
    let count = all.len();
    all.sort();
    all.dedup();
    assert_eq!(all.len(), count, "{all:?}");
    assert_eq!(count, 2 + 2 * layouts);
    // The second slide's layout is the second master's copy.
    let slide = part(&entries, "ppt/slides/_rels/slide2.xml.rels");
    let layout = deck.slides[1].layout + 1 + layouts;
    assert!(
        slide.contains(&format!("slideLayout{layout}.xml")),
        "{slide}"
    );
}

#[test]
fn a_footer_on_every_slide() {
    // The master's footer (SPEC §11.3): its text in the footer
    // placeholder and the slide number, a field, in the slide-number
    // placeholder, on the master, each layout and each slide, so that
    // PowerPoint's Header & Footer shows both as on (#1067).
    let mut deck = deck();
    deck.footer = vec![
        FooterPiece::Text("Waves \u{b7} ".into()),
        FooterPiece::SlideNumber,
    ];
    let written = deck.write(&ZipOptions::default()).unwrap();
    let entries = entries(&written.bytes);
    for (name, data) in &entries {
        if name.ends_with(".xml") {
            well_formed(name, data);
        }
    }
    let master = part(&entries, "ppt/slideMasters/slideMaster1.xml");
    let ftr = r#"<p:ph type="ftr" sz="quarter" idx="9"/>"#;
    let sld_num = r#"<p:ph type="sldNum" sz="quarter" idx="8"/>"#;
    assert!(master.contains(ftr), "{master}");
    assert!(master.contains(sld_num), "{master}");
    let master_shapes = shapes(&master);
    let number = master_shapes
        .iter()
        .find(|s| s.contains(sld_num))
        .expect("a slide-number placeholder");
    assert!(
        number.contains("type=\"slidenum\"><a:rPr lang=\"en-GB\"/><a:t>\u{2039}#\u{203a}</a:t>"),
        "{number}"
    );
    assert!(number.contains(r#"<a:lvl1pPr algn="r">"#), "{number}");
    let text = master_shapes.iter().find(|s| s.contains(ftr)).unwrap();
    assert!(text.contains("<a:t>Waves</a:t>"), "{text}");
    assert!(!text.contains("slidenum"), "{text}");
    let layout = part(&entries, "ppt/slideLayouts/slideLayout1.xml");
    assert!(layout.contains(ftr), "{layout}");
    assert!(layout.contains(sld_num), "{layout}");
    let second = part(&entries, "ppt/slides/slide2.xml");
    let slide_shapes = shapes(&second);
    let text = slide_shapes
        .iter()
        .find(|s| s.contains(r#"type="ftr""#))
        .unwrap();
    // The separator that set the number off goes with it.
    assert!(text.contains("<a:t>Waves</a:t>"), "{text}");
    assert!(!text.contains("slidenum"), "{text}");
    let number = slide_shapes
        .iter()
        .find(|s| s.contains(r#"type="sldNum""#))
        .unwrap();
    assert!(
        number.contains(r#"<p:ph type="sldNum" sz="quarter" idx="8"/>"#),
        "{number}"
    );
    assert!(
        number.contains(r#"type="slidenum"><a:rPr lang="en-GB"/><a:t>2</a:t></a:fld>"#),
        "{number}"
    );
}

#[test]
fn each_masters_footer_reads_on_its_background() {
    // #1433: a master's footer placeholders are set in its body text's
    // colour, so a dark master's footer is light like its text; a master
    // whose body sets no colour writes the theme's dark text colour.
    let mut deck = deck();
    deck.footer = vec![
        FooterPiece::Text("Waves \u{b7} ".into()),
        FooterPiece::SlideNumber,
    ];
    deck.others.push(Master {
        name: "Recap".into(),
        background: Some(Color::Rgb(Rgb(0x1f, 0x2a, 0x44))),
        title: TextStyle::default(),
        body: TextStyle {
            color: Some(Color::Rgb(Rgb(0xff, 0xff, 0xff))),
            ..TextStyle::default()
        },
        title_align: None,
        layout_titles: Vec::new(),
        space_before: None,
        raises: Vec::new(),
        line_percent: None,
        title_line_percent: None,
        bullets: Vec::new(),
    });
    deck.slides[1].master = 1;
    let written = deck.write(&ZipOptions::default()).unwrap();
    let entries = entries(&written.bytes);
    for (master, fill) in [
        (
            "ppt/slideMasters/slideMaster1.xml",
            r#"<a:schemeClr val="tx1"/>"#,
        ),
        (
            "ppt/slideMasters/slideMaster2.xml",
            r#"<a:srgbClr val="FFFFFF"/>"#,
        ),
    ] {
        let master = part(&entries, master);
        let shapes = shapes(&master);
        for kind in ["ftr", "sldNum"] {
            let shape = shapes
                .iter()
                .find(|s| s.contains(&format!(r#"type="{kind}""#)))
                .expect("a footer placeholder");
            assert!(
                shape.contains(&format!(
                    r#"<a:defRPr sz="1200"><a:solidFill>{fill}</a:solidFill></a:defRPr>"#
                )),
                "{shape}"
            );
        }
    }
}

#[test]
fn layouts_hold_the_footers_text_and_field() {
    // #1099: PowerPoint copies a layout's footer and slide-number
    // placeholders onto the slides when Header & Footer turns them on
    // again, so each layout's hold the master's text and the slide-number
    // field, with no formatting of their own.
    let mut deck = deck();
    deck.footer = vec![
        FooterPiece::Text("Waves \u{b7} Slide ".into()),
        FooterPiece::SlideNumber,
    ];
    let written = deck.write(&ZipOptions::default()).unwrap();
    let entries = entries(&written.bytes);
    let layouts: Vec<&(String, Vec<u8>)> = entries
        .iter()
        .filter(|(n, _)| n.starts_with("ppt/slideLayouts/slideLayout") && n.ends_with(".xml"))
        .collect();
    assert_eq!(layouts.len(), 2);
    for (name, _) in layouts {
        let layout = part(&entries, name);
        let shapes = shapes(&layout);
        let number = shapes
            .iter()
            .find(|s| s.contains(r#"type="sldNum""#))
            .expect("a slide-number placeholder");
        assert!(
            number.contains(
                "<p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/><a:p>\
                 <a:r><a:rPr lang=\"en-GB\"/><a:t>Slide </a:t></a:r>\
                 <a:fld id=\"{B6F15528-21DE-4FAA-801E-634DDDAF4B2B}\" type=\"slidenum\">\
                 <a:rPr lang=\"en-GB\"/><a:t>\u{2039}#\u{203a}</a:t></a:fld></a:p></p:txBody>"
            ),
            "{name}: {number}"
        );
        let text = shapes
            .iter()
            .find(|s| s.contains(r#"type="ftr""#))
            .expect("a footer placeholder");
        assert!(
            text.contains(
                "<p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/><a:p>\
                 <a:r><a:rPr lang=\"en-GB\"/><a:t>Waves</a:t></a:r></a:p></p:txBody>"
            ),
            "{name}: {text}"
        );
    }
}

#[test]
fn the_footers_text_and_number_apart() {
    // #1067: the number with the words beside it, up to the nearest
    // separator, is the slide-number placeholder's, and the rest, less
    // the separators, the footer's; a footer of a number alone has no
    // footer text on the slides, and one of text alone no number.
    let field = r#"<a:fld id="{B6F15528-21DE-4FAA-801E-634DDDAF4B2B}" type="slidenum"><a:rPr lang="en-GB"/><a:t>1</a:t></a:fld>"#;
    let run = |text: &str| format!(r#"<a:r><a:rPr lang="en-GB"/><a:t>{text}</a:t></a:r>"#);
    let text = FooterPiece::Text;
    let number = FooterPiece::SlideNumber;
    for (footer, ftr_text, number_text) in [
        (vec![number.clone()], None, Some(field.to_owned())),
        (vec![text("Waves".into())], Some("Waves"), None),
        (
            vec![
                text("Waves | ".into()),
                number.clone(),
                text(" \u{2013} Year 12?".into()),
            ],
            Some("Waves | Year 12?"),
            Some(field.to_owned()),
        ),
        // Words that read with the number stay with it.
        (
            vec![text("Slide ".into()), number.clone(), text(" of 20".into())],
            None,
            Some(format!("{}{field}{}", run("Slide "), run(" of 20"))),
        ),
        (
            vec![text("Slide ".into()), number.clone(), text("/20".into())],
            None,
            Some(format!("{}{field}{}", run("Slide "), run("/20"))),
        ),
        (
            vec![
                text("Waves".into()),
                text(" \u{b7} Slide ".into()),
                number.clone(),
            ],
            Some("Waves"),
            Some(format!("{}{field}", run("Slide "))),
        ),
        // A spaced hyphen is a separator; one inside a word is not.
        (
            vec![
                FooterPiece::Field("Year-12 Waves".into()),
                text(" - ".into()),
                number.clone(),
            ],
            Some("Year-12 Waves"),
            Some(field.to_owned()),
        ),
        // A field's separator at its edge stays.
        (
            vec![FooterPiece::Field("Forces \u{2014}".into()), number.clone()],
            Some("Forces \u{2014}"),
            Some(field.to_owned()),
        ),
        // A field is never divided at a separator inside it, nor kept
        // with the number.
        (
            vec![
                FooterPiece::Field("Waves | Part 1".into()),
                text(" ".into()),
                number.clone(),
            ],
            Some("Waves | Part 1"),
            Some(field.to_owned()),
        ),
    ] {
        let mut deck = deck();
        deck.footer = footer;
        let written = deck.write(&ZipOptions::default()).unwrap();
        let entries = entries(&written.bytes);
        let slide = part(&entries, "ppt/slides/slide1.xml");
        let shapes = shapes(&slide);
        let ftr = shapes.iter().find(|s| s.contains(r#"type="ftr""#));
        match ftr_text {
            Some(text) => {
                let ftr = ftr.expect("a footer");
                assert!(ftr.contains(&format!("<a:p>{}</a:p>", run(text))), "{ftr}");
            }
            None => assert!(ftr.is_none(), "{slide}"),
        }
        let sld_num = shapes.iter().find(|s| s.contains(r#"type="sldNum""#));
        match number_text {
            Some(paragraph) => {
                let sld_num = sld_num.expect("a slide number");
                assert!(
                    sld_num.contains(&format!("<a:p>{paragraph}</a:p>")),
                    "{sld_num}"
                );
            }
            None => assert!(sld_num.is_none(), "{slide}"),
        }
    }
}

#[test]
fn a_footer_of_text_alone_can_be_numbered() {
    // #1067: the master and layouts of a deck with a footer have both the
    // footer and slide-number placeholders, so that PowerPoint's Header &
    // Footer can turn the number on; a slide has only what it shows.
    let mut deck = deck();
    deck.footer = vec![FooterPiece::Text("Waves".into())];
    let written = deck.write(&ZipOptions::default()).unwrap();
    let entries = entries(&written.bytes);
    let master = part(&entries, "ppt/slideMasters/slideMaster1.xml");
    assert!(master.contains(r#"type="ftr""#), "{master}");
    assert!(master.contains(r#"type="sldNum""#), "{master}");
    let layout = part(&entries, "ppt/slideLayouts/slideLayout1.xml");
    assert!(layout.contains(r#"type="ftr""#), "{layout}");
    assert!(layout.contains(r#"type="sldNum""#), "{layout}");
    let slide = part(&entries, "ppt/slides/slide1.xml");
    assert!(slide.contains(r#"type="ftr""#), "{slide}");
    assert!(!slide.contains(r#"type="sldNum""#), "{slide}");

    // A deck without a footer has neither.
    let written = self::deck().write(&ZipOptions::default()).unwrap();
    let bare = self::entries(&written.bytes);
    for name in [
        "ppt/slideMasters/slideMaster1.xml",
        "ppt/slideLayouts/slideLayout1.xml",
        "ppt/slides/slide1.xml",
    ] {
        let part = part(&bare, name);
        assert!(!part.contains(r#"type="ftr""#), "{part}");
        assert!(!part.contains(r#"type="sldNum""#), "{part}");
    }
}

/// The `p:sp` shapes of a part, each as its text.
fn shapes(part: &str) -> Vec<&str> {
    part.split("<p:sp>")
        .skip(1)
        .map(|s| &s[..s.find("</p:sp>").expect("a closed shape")])
        .collect()
}

#[test]
fn layout_placeholders_inherit_the_masters_text_styles() {
    // #1058: PowerPoint sets a slide placeholder's text in its own
    // defaults (18 pt, left-aligned) unless the layout's placeholder has
    // a text body, so every layout placeholder has one that adds nothing
    // to the master's styles: empty, but for the footer's and the slide
    // number's, which hold the master's text and field (#1099).
    let mut deck = deck();
    deck.footer = vec![
        FooterPiece::Text("Waves \u{b7} ".into()),
        FooterPiece::SlideNumber,
    ];
    let written = deck.write(&ZipOptions::default()).unwrap();
    let entries = entries(&written.bytes);
    let layouts: Vec<&(String, Vec<u8>)> = entries
        .iter()
        .filter(|(n, _)| n.starts_with("ppt/slideLayouts/slideLayout") && n.ends_with(".xml"))
        .collect();
    assert_eq!(layouts.len(), 2);
    for (name, _) in layouts {
        let layout = part(&entries, name);
        let shapes = shapes(&layout);
        assert!(
            shapes.iter().any(|s| s.contains(r#"type="ftr""#)),
            "{layout}"
        );
        for shape in shapes {
            assert!(shape.contains("<p:ph "), "{name}: {shape}");
            // A text body that adds nothing to the master's styles; the
            // footer's holds the master's text and field (#1099).
            assert!(
                shape.contains("<p:txBody><a:bodyPr/><a:lstStyle/><a:p>"),
                "{name}: {shape}"
            );
            if !shape.contains(r#"type="ftr""#) && !shape.contains(r#"type="sldNum""#) {
                assert!(
                    shape.contains(
                        r#"<p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:endParaRPr lang="en-GB"/></a:p></p:txBody>"#
                    ),
                    "{name}: {shape}"
                );
            }
        }
    }

    let master = part(&entries, "ppt/slideMasters/slideMaster1.xml");
    // The body's prompt has a paragraph for each of the five levels
    // PowerPoint's master view edits, so that its second level is there
    // to change.
    let body = shapes(&master)
        .into_iter()
        .find(|s| s.contains(r#"type="body""#))
        .unwrap();
    assert!(
        body.contains(
            r#"<a:p><a:r><a:rPr lang="en-GB"/><a:t>Click to edit Master text styles</a:t>"#
        ),
        "{body}"
    );
    for (level, text) in [
        (1, "Second level"),
        (2, "Third level"),
        (3, "Fourth level"),
        (4, "Fifth level"),
    ] {
        let paragraph =
            format!(r#"<a:p><a:pPr lvl="{level}"/><a:r><a:rPr lang="en-GB"/><a:t>{text}</a:t>"#);
        assert!(body.contains(&paragraph), "{body}");
    }
    // The footer's size, colour and alignment are the master footer's
    // own (#1433).
    let footer = shapes(&master)
        .into_iter()
        .find(|s| s.contains(r#"type="ftr""#))
        .unwrap();
    assert!(
        footer.contains(
            r#"<a:lstStyle><a:lvl1pPr algn="ctr"><a:defRPr sz="1200"><a:solidFill><a:schemeClr val="tx1"/></a:solidFill></a:defRPr></a:lvl1pPr></a:lstStyle>"#
        ),
        "{footer}"
    );
    // Each text style has all nine levels.
    for style in ["titleStyle", "bodyStyle", "otherStyle"] {
        let start = master.find(&format!("<p:{style}>")).unwrap();
        let end = master.find(&format!("</p:{style}>")).unwrap();
        let levels = &master[start..end];
        for level in 1..=9 {
            assert!(
                levels.contains(&format!("<a:lvl{level}pPr ")),
                "{style}: {levels}"
            );
        }
        assert!(!levels.contains("<a:lvl10pPr"), "{style}: {levels}");
    }

    // A slide's footer takes everything from the master.
    let slide = part(&entries, "ppt/slides/slide1.xml");
    let footer = shapes(&slide)
        .into_iter()
        .find(|s| s.contains(r#"type="ftr""#))
        .unwrap();
    let text = &footer[footer.find("<p:txBody>").unwrap()..];
    assert!(!text.contains("sz=") && !text.contains("algn="), "{footer}");
    assert!(text.contains("<a:lstStyle/>"), "{footer}");
}

#[test]
fn a_group_of_panels_and_lines() {
    // SPEC §5.3: a header-and-body template's grouped shapes: panels with
    // fills, outlines and insets, and border lines, one of them rising.
    use folio_ooxml::deck::{Line, Outline, Panel};
    let mut deck = deck();
    let accent = Color::Rgb(Rgb(0x1F, 0x5F, 0xA8));
    let outline = Outline {
        color: accent,
        width: 19_050,
        dash: None,
    };
    deck.slides[0].shapes.push(Shape::Group {
        frame: frame(100, 200, 1000, 800),
        name: "example".into(),
        panels: vec![
            Panel {
                master_text: false,
                frame: frame(100, 200, 1000, 800),
                fill: Some(Color::Rgb(Rgb(0xE8, 0xEE, 0xF7))),
                outline: None,
                radii: [0; 4],
                insets: [10, 300, 10, 10],
                body: body(&["The body."], 0),
            },
            Panel {
                master_text: false,
                frame: frame(100, 200, 1000, 250),
                fill: Some(accent),
                outline: Some(outline),
                radii: [0; 4],
                insets: [5, 5, 5, 5],
                body: body(&["The header."], 0),
            },
        ],
        lines: vec![
            Line {
                from: (100, 200),
                to: (100, 1000),
                outline,
                path: Vec::new(),
            },
            Line {
                from: (100, 1000),
                to: (1100, 200),
                outline,
                path: Vec::new(),
            },
        ],
        backdrop: None,
        ruled: None,
    });
    let written = deck.write(&ZipOptions::default()).unwrap();
    let entries = entries(&written.bytes);
    let slide = part(&entries, "ppt/slides/slide1.xml");
    well_formed("ppt/slides/slide1.xml", slide.as_bytes());
    let group = &slide[slide.find("<p:grpSp>").unwrap()..];
    assert!(
        group.contains(r#"<p:cNvPr id="#) && group.contains(r#"name="example"/>"#),
        "{group}"
    );
    assert!(
        group.contains(r#"<a:chOff x="100" y="200"/><a:chExt cx="1000" cy="800"/>"#),
        "{group}"
    );
    assert_eq!(group.matches("<p:sp>").count(), 2, "{group}");
    assert_eq!(group.matches("<p:cxnSp>").count(), 2, "{group}");
    assert!(group.contains(r#"tIns="300""#), "{group}");
    assert!(
        group.contains(r#"<a:ln w="19050"><a:solidFill><a:srgbClr val="1F5FA8"/>"#),
        "{group}"
    );
    assert!(group.contains(r#"<a:ln><a:noFill/></a:ln>"#), "{group}");
    // The rising line flips its frame.
    assert_eq!(group.matches(r#"flipV="1""#).count(), 1, "{group}");
    assert!(
        group.contains("The header.") && group.contains("The body."),
        "{group}"
    );
    // Shape ids stay unique on the slide.
    let mut ids: Vec<&str> = slide
        .match_indices(r#"<p:cNvPr id=""#)
        .map(|(i, m)| {
            let rest = &slide[i + m.len()..];
            &rest[..rest.find('"').unwrap()]
        })
        .collect();
    let n = ids.len();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), n, "{slide}");
}

/// Panels with rounded corners (SPEC §7.2, #1630): a custom geometry of
/// quarter arcs whose text rectangle is the whole panel, as a preset
/// `roundRect`'s is not, and a border round rounded corners an open path.
#[test]
fn rounded_panels() {
    use folio_ooxml::deck::{Line, Outline, Panel};
    use folio_ooxml::shapes::Segment;
    let mut deck = deck();
    let accent = Color::Rgb(Rgb(0x1F, 0x5F, 0xA8));
    let outline = Outline {
        color: accent,
        width: 12_700,
        dash: None,
    };
    deck.slides[0].shapes.push(Shape::Group {
        frame: frame(0, 0, 2000, 1000),
        name: "field".into(),
        panels: vec![
            Panel {
                master_text: false,
                frame: frame(0, 0, 2000, 1000),
                fill: Some(Color::Rgb(Rgb(0xE8, 0xEE, 0xF7))),
                outline: None,
                radii: [100; 4],
                insets: [10; 4],
                body: body(&["The body."], 0),
            },
            Panel {
                master_text: false,
                frame: frame(0, 0, 2000, 250),
                fill: Some(accent),
                outline: None,
                radii: [50, 50, 0, 0],
                insets: [5; 4],
                body: body(&["The tab."], 0),
            },
        ],
        lines: vec![Line {
            from: (0, 1000),
            to: (0, 0),
            outline,
            path: vec![
                Segment::Move((6, 1000)),
                Segment::Line((6, 100)),
                Segment::Cubic((6, 50), (50, 6), (100, 6)),
            ],
        }],
        backdrop: None,
        ruled: None,
    });
    let written = deck.write(&ZipOptions::default()).unwrap();
    let entries = entries(&written.bytes);
    let slide = part(&entries, "ppt/slides/slide1.xml");
    well_formed("ppt/slides/slide1.xml", slide.as_bytes());
    assert!(!slide.contains("roundRect"), "{slide}");
    assert!(
        slide.contains(r#"<a:arcTo wR="100" hR="100" stAng="16200000" swAng="5400000"/>"#),
        "{slide}"
    );
    assert_eq!(
        slide
            .matches(r#"<a:rect l="l" t="t" r="r" b="b"/>"#)
            .count(),
        2,
        "{slide}"
    );
    // Four corners of the body, two of the tab.
    assert_eq!(slide.matches("<a:arcTo ").count(), 6, "{slide}");
    assert!(slide.contains("<a:cubicBezTo>"), "{slide}");
    assert!(slide.contains(r#"fill="none""#), "{slide}");
    assert_eq!(slide.matches("<p:cxnSp>").count(), 0, "{slide}");
}

#[test]
fn a_panel_in_the_masters_styles_repeats_its_levels() {
    // SPEC §11.3, #1639: a text box takes nothing from the master's body
    // style, so a grid's cell repeats it as its own list styles.
    use folio_ooxml::deck::{GridShapes, Panel, TextColumns};
    let mut deck = deck();
    let panel = |master_text: bool| Panel {
        frame: frame(100, 200, 1000, 800),
        fill: None,
        outline: None,
        radii: [0; 4],
        insets: [0; 4],
        body: TextBody {
            columns: Some(TextColumns {
                count: 2,
                space: 360_000,
            }),
            ..body(&["A cell."], 0)
        },
        master_text,
    };
    deck.grids.push(GridShapes {
        at: ProvenanceId(0),
        holds: Some("image".into()),
        ungrouped: false,
    });
    deck.slides[0].shapes.push(Shape::Group {
        frame: frame(100, 200, 1000, 800),
        name: "grid".into(),
        panels: vec![panel(true), panel(false)],
        lines: Vec::new(),
        backdrop: None,
        ruled: None,
    });
    let written = deck.write(&ZipOptions::default()).unwrap();
    let entries = entries(&written.bytes);
    let slide = part(&entries, "ppt/slides/slide1.xml");
    well_formed("ppt/slides/slide1.xml", slide.as_bytes());
    let group = &slide[slide.find("<p:grpSp>").unwrap()..];
    let boxes: Vec<&str> = group.split("<p:sp>").skip(1).take(2).collect();
    assert!(boxes[0].contains("<a:lvl9pPr"), "{group}");
    assert!(!boxes[1].contains("<a:lvl1pPr"), "{group}");
    assert!(
        boxes[0].contains(r#"numCol="2" spcCol="360000""#),
        "{group}"
    );
    let grids = written.report.items().iter();
    let grids = grids.filter(|i| matches!(i, folio_ooxml::report::ReportItem::Grid { .. }));
    assert_eq!(grids.count(), 1);
}
