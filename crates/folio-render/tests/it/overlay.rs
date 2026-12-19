//! Editor overlays (SPEC §12.2, §12.4, #144): every overlay decodes to what
//! was encoded, version 2 messages still decode, a decoder skips marks a
//! later version adds, and the renderer draws the caret, a selection and
//! handles over a page.

use folio_component::{Color, SourceRef};
use folio_render::wire::{self, DecodeError, MAGIC, Message, OLDEST_VERSION, VERSION};
use folio_render::{
    ACCENT, DisplayList, Handle, HandleKind, Mark, Options, Outlines, Overlay, Rect, SELECTION,
    Severity, Span, overlay_svg, render, render_overlay, svg, svg_with_overlay,
};
use proptest::prelude::*;

fn finite() -> impl Strategy<Value = f32> {
    prop_oneof![
        Just(0.0f32),
        -2000.0f32..2000.0,
        any::<f32>().prop_filter("finite", |v| v.is_finite()),
    ]
}

fn rect() -> impl Strategy<Value = Rect> {
    (finite(), finite(), finite(), finite()).prop_map(|(x, y, width, height)| Rect {
        x,
        y,
        width,
        height,
    })
}

fn span() -> impl Strategy<Value = Span> {
    (any::<u64>(), any::<u64>()).prop_map(|(s, instance)| Span {
        source: SourceRef(s),
        instance,
    })
}

fn mark() -> impl Strategy<Value = Mark> {
    let kind = prop_oneof![
        Just(HandleKind::Block),
        Just(HandleKind::Breadcrumb),
        Just(HandleKind::Drag),
        Just(HandleKind::Snap),
    ];
    let severity = prop_oneof![
        Just(Severity::Error),
        Just(Severity::Warning),
        Just(Severity::Info),
    ];
    prop_oneof![
        (finite(), finite(), finite()).prop_map(|(x, y, height)| Mark::Caret { x, y, height }),
        rect().prop_map(Mark::Selection),
        (kind, rect(), span(), "[a-z.-]{0,12}").prop_map(|(kind, rect, span, element)| {
            Mark::Handle(Handle {
                kind,
                rect,
                span,
                element: element.into(),
            })
        }),
        (rect(), span()).prop_map(|(rect, span)| Mark::Override { rect, span }),
        (rect(), severity).prop_map(|(rect, severity)| Mark::Diagnostic { rect, severity }),
        rect().prop_map(|rect| Mark::Misspelling { rect }),
    ]
}

proptest! {
    #[test]
    fn overlays_round_trip(marks in prop::collection::vec(mark(), 0..8)) {
        let overlay = Overlay { marks };
        let bytes = wire::encode_overlay(&overlay);
        prop_assert_eq!(wire::decode(&bytes), Ok(Message::Overlay(overlay.clone())));
    }

    #[test]
    fn damaged_overlays_never_panic(marks in prop::collection::vec(mark(), 0..8), cut in any::<prop::sample::Index>(), flips in prop::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 0..4)) {
        let mut bytes = wire::encode_overlay(&Overlay { marks });
        for (at, value) in flips {
            let at = at.index(bytes.len());
            bytes[at] ^= value;
        }
        let cut = cut.index(bytes.len() + 1);
        let _ = wire::decode(&bytes[..cut]);
        let _ = wire::decode(&bytes);
    }
}

fn page() -> DisplayList {
    DisplayList {
        width: 40.0,
        height: 20.0,
        span: Span::DETACHED,
        items: Vec::new(),
    }
}

/// A list of version 2, the version before overlays, decodes as it did;
/// an overlay may not claim that version.
#[test]
fn version_two_still_decodes() {
    assert_eq!((OLDEST_VERSION, VERSION), (2, 3));
    let list = page();
    let mut bytes = wire::encode(&list);
    assert_eq!(bytes[3], VERSION);
    bytes[3] = 2;
    assert_eq!(wire::decode(&bytes), Ok(Message::List(list)));

    let mut overlay = wire::encode_overlay(&Overlay::default());
    overlay[3] = 2;
    assert_eq!(wire::decode(&overlay), Err(DecodeError::Kind(2)));
    overlay[3] = 1;
    assert_eq!(wire::decode(&overlay), Err(DecodeError::Version(1)));
}

/// A decoder keeps a mark of a later version as a placeholder and skips
/// fields appended to a mark it knows.
#[test]
fn later_marks_are_skipped() {
    let mut bytes = MAGIC.to_vec();
    bytes.extend([VERSION, 2, 2]);
    // An unknown mark of three bytes.
    bytes.extend([42, 3, 1, 2, 3]);
    // A selection's rectangle with two bytes appended.
    bytes.extend([1, 18]);
    for v in [1.0f32, 2.0, 3.0, 4.0] {
        bytes.extend(v.to_le_bytes());
    }
    bytes.extend([0xaa, 0xbb]);
    let Ok(Message::Overlay(overlay)) = wire::decode(&bytes) else {
        panic!("the overlay does not decode");
    };
    let Mark::Unknown(unknown) = &overlay.marks[0] else {
        panic!("a placeholder for the unknown mark");
    };
    assert_eq!(unknown.tag(), 42);
    assert_eq!(
        overlay.marks[1..],
        [Mark::Selection(Rect {
            x: 1.0,
            y: 2.0,
            width: 3.0,
            height: 4.0
        })]
    );
}

fn pixel(image: &folio_render::Image, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * image.width + x) * 4) as usize;
    image.rgba[i..i + 4].try_into().unwrap()
}

fn rgb(c: Color) -> [u8; 3] {
    [c.r, c.g, c.b]
}

/// The renderer draws the caret, a selection, a block handle and a
/// diagnostic's mark from an overlay, over the page.
/// A caret, a selection, a block handle and a diagnostic's mark.
fn marks() -> Overlay {
    Overlay {
        marks: vec![
            Mark::Selection(Rect {
                x: 2.0,
                y: 2.0,
                width: 10.0,
                height: 6.0,
            }),
            Mark::Caret {
                x: 20.0,
                y: 2.0,
                height: 6.0,
            },
            Mark::Handle(Handle {
                kind: HandleKind::Block,
                rect: Rect {
                    x: 26.0,
                    y: 4.0,
                    width: 10.0,
                    height: 10.0,
                },
                span: Span::DETACHED,
                element: "exam.question".into(),
            }),
            Mark::Diagnostic {
                rect: Rect {
                    x: 2.0,
                    y: 10.0,
                    width: 10.0,
                    height: 4.0,
                },
                severity: Severity::Error,
            },
        ],
    }
}

#[test]
fn renders_an_overlay() {
    let fonts: Vec<folio_render::FontBytes<'_>> = Vec::new();
    let options = Options {
        scale: 4.0,
        ..Options::default()
    };
    let overlay = marks();
    let plain = render(&page(), &fonts, &mut Outlines::new(), &options).unwrap();
    let image = render_overlay(&page(), &overlay, &fonts, &mut Outlines::new(), &options).unwrap();
    assert_eq!((image.width, image.height), (plain.width, plain.height));

    // The selection: white tinted by translucent blue.
    let [r, g, b, _] = pixel(&image, 28, 20);
    let a = f32::from(SELECTION.a) / 255.0;
    let tint = |c: u8| 255.0 * (1.0 - a) + f32::from(c) * a;
    for (got, want) in [(r, SELECTION.r), (g, SELECTION.g), (b, SELECTION.b)] {
        assert!((f32::from(got) - tint(want)).abs() <= 2.0, "{r} {g} {b}");
    }
    // The caret, one point wide at most, and white beside it.
    assert_eq!(pixel(&image, 80, 20)[..3], rgb(ACCENT));
    assert_eq!(pixel(&image, 84, 20), [255; 4]);
    // The handle's grip at its box's corner and its outline; its inside
    // left as the page draws it.
    assert_eq!(pixel(&image, 104, 16)[..3], rgb(ACCENT));
    assert_ne!(pixel(&image, 144, 40), [255; 4]);
    assert_eq!(pixel(&image, 124, 36), [255; 4]);
    // The diagnostic's wavy line under its box, in red.
    let red = (0..image.width).any(|x| {
        (56..70).any(|y| {
            let [r, g, _, _] = pixel(&image, x, y);
            r > 200 && g < 150
        })
    });
    assert!(red, "a red mark under the box");
    // The page itself is untouched where no mark is.
    assert_eq!(pixel(&image, 150, 75), pixel(&plain, 150, 75));
}

/// The overlay as SVG: a document as large as the page that `usvg` reads,
/// the same text each time, with the handle's element and instance on its
/// group and its name in a tab; and drawn over the page's own SVG.
#[test]
fn writes_an_overlay_as_svg() {
    let mut overlay = marks();
    overlay.marks.push(Mark::Override {
        rect: Rect {
            x: 30.0,
            y: 2.0,
            width: 4.0,
            height: 4.0,
        },
        span: Span {
            source: SourceRef(7),
            instance: 3,
        },
    });
    if let Mark::Handle(handle) = &mut overlay.marks[2] {
        handle.span = Span {
            source: SourceRef(41),
            instance: 2,
        };
        handle.element = "exam.\"q\" & <part>".into();
    }
    let text = overlay_svg(&overlay, 40.0, 20.0);
    assert_eq!(text, overlay_svg(&overlay, 40.0, 20.0));
    assert!(text.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"40pt\" height=\"20pt\" viewBox=\"0 0 40 20\">"), "{text}");
    assert!(text.contains("data-kind=\"block\" data-span=\"41:2\" data-element=\"exam.&quot;q&quot; &amp; &lt;part&gt;\""), "{text}");
    assert!(
        text.contains(">exam.\"q\" &amp; &lt;part&gt;</text>"),
        "{text}"
    );
    assert!(
        text.contains("data-kind=\"override\" data-span=\"7:3\""),
        "{text}"
    );
    assert!(
        text.contains("fill-opacity="),
        "the selection is translucent: {text}"
    );
    let tree = usvg::Tree::from_str(&text, &usvg::Options::default()).unwrap();
    // 40pt, which usvg reads as CSS pixels.
    assert!((tree.size().width() - 40.0 * 4.0 / 3.0).abs() < 0.01);

    // Over the page: the page's document with the marks before its end.
    let fonts: Vec<folio_render::FontBytes<'_>> = Vec::new();
    let alone = svg(&page(), &fonts, &mut Outlines::new());
    let both = svg_with_overlay(&page(), &overlay, &fonts, &mut Outlines::new());
    let body = &alone[..alone.len() - "</svg>\n".len()];
    assert!(both.starts_with(body));
    assert!(both.ends_with("</g></svg>\n") && both.contains("data-kind=\"override\""));
    usvg::Tree::from_str(&both, &usvg::Options::default()).unwrap();

    // resvg draws the caret where the raster renderer draws it, at four
    // pixels a point (three a CSS pixel).
    let tree = usvg::Tree::from_str(&text, &usvg::Options::default()).unwrap();
    let mut pixmap = tiny_skia::Pixmap::new(160, 80).unwrap();
    pixmap.fill(tiny_skia::Color::WHITE);
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(3.0, 3.0),
        &mut pixmap.as_mut(),
    );
    let at = |x: u32, y: u32| {
        let p = pixmap.pixel(x, y).unwrap();
        [p.red(), p.green(), p.blue()]
    };
    assert_eq!(at(80, 20), rgb(ACCENT));
    assert_eq!(at(84, 20), [255; 3]);
}

/// A misspelling's squiggle: drawn under its box in its own red, and a
/// decoder that does not know the mark skips it (it came within version 3).
#[test]
fn misspellings_are_squiggles() {
    let fonts: Vec<folio_render::FontBytes<'_>> = Vec::new();
    let options = Options {
        scale: 4.0,
        ..Options::default()
    };
    let overlay = Overlay {
        marks: vec![Mark::Misspelling {
            rect: Rect {
                x: 2.0,
                y: 2.0,
                width: 20.0,
                height: 6.0,
            },
        }],
    };
    let image = render_overlay(&page(), &overlay, &fonts, &mut Outlines::new(), &options).unwrap();
    let marked = (0..image.width).any(|x| {
        (32..44).any(|y| {
            let [r, g, b, _] = pixel(&image, x, y);
            r > 180 && g < 120 && b > 60
        })
    });
    assert!(marked, "a red squiggle under the box");
    let svg = overlay_svg(&overlay, 40.0, 20.0);
    assert!(svg.contains("stroke=\"#e03060\""), "{svg}");
    // On the wire, tag 5, after which a mark this decoder knows still reads.
    let mut both = overlay.clone();
    both.marks.push(Mark::Selection(Rect {
        x: 1.0,
        y: 1.0,
        width: 1.0,
        height: 1.0,
    }));
    let bytes = wire::encode_overlay(&both);
    assert!(matches!(wire::decode(&bytes), Ok(Message::Overlay(o)) if o == both));
}
