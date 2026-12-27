//! Tests of the writer: the structure tree it builds from fragments, the
//! text it gives glyphs, its fallback from PDF/UA-1, and determinism.

use std::fmt::Write as _;

use folio_component::{
    Abs, Color, Em, FontId, Fragment, FragmentItem, Glyph, GlyphRun, Location, Paint, Path, Point,
    Shape, Size, SourceRef,
};
use folio_fonts::{Font, bundled};
use krilla::tagging::{Node, TagKind, TagTree};

use super::*;

/// The fonts: every id is the first bundled face.
struct Fonts;

impl FontTable for Fonts {
    fn font(&self, _: FontId) -> Option<Font> {
        bundled()[0].faces().ok()?.first().cloned()
    }
}

struct NoFonts;

impl FontTable for NoFonts {
    fn font(&self, _: FontId) -> Option<Font> {
        None
    }
}

/// A glyph run of `text` from node `source`, a glyph per character, each
/// showing its character of the node's text.
fn run(text: &str, source: u64) -> FragmentItem {
    run_with(text, source, |range| range)
}

/// A glyph run whose glyphs show the bytes `shows` gives for each glyph's
/// own bytes.
fn run_with(text: &str, source: u64, shows: impl Fn(Range<u32>) -> Range<u32>) -> FragmentItem {
    let glyphs = text
        .char_indices()
        .map(|(i, c)| {
            let range = i as u32..(i + c.len_utf8()) as u32;
            Glyph {
                id: c as u16,
                x_advance: Em::new(0.5),
                x_offset: Em::new(0.0),
                y_offset: Em::new(0.0),
                range: range.clone(),
                source: (SourceRef(source), shows(range)),
            }
        })
        .collect();
    FragmentItem::Text(GlyphRun {
        font: FontId(0),
        size: Abs::pt(10.0),
        fill: Paint::Solid(Color::BLACK),
        text: text.into(),
        glyphs,
        instances: Default::default(),
    })
}

/// The first instance of node `source`.
fn at(source: u64) -> Location {
    Location {
        source: SourceRef(source),
        instance: 0,
    }
}

/// A box of the first instance of node `source` holding `items`, stacked
/// downwards.
fn boxed(source: u64, items: Vec<FragmentItem>) -> FragmentItem {
    let mut fragment =
        Fragment::new(Size::new(Abs::pt(300.0), Abs::pt(100.0))).with_location(at(source));
    for (i, item) in items.into_iter().enumerate() {
        fragment.push(
            Point::new(Abs::zero(), Abs::pt(12.0 * i as f64 + 10.0)),
            item,
        );
    }
    FragmentItem::Group(fragment)
}

/// A box of instance `instance` of node `source` holding `items`, as
/// the page builder makes it for a block whose location it knows.
fn located(source: u64, instance: u64, items: Vec<FragmentItem>) -> FragmentItem {
    let FragmentItem::Group(fragment) = boxed(source, items) else {
        unreachable!()
    };
    FragmentItem::Group(fragment.with_location(Location {
        source: SourceRef(source),
        instance,
    }))
}

/// A page whose body region, a box of the root as the page builder dresses
/// it, holds `items`.
fn page(items: Vec<FragmentItem>) -> Fragment {
    let mut page = Fragment::new(Size::new(Abs::pt(400.0), Abs::pt(600.0))).with_location(at(1));
    let FragmentItem::Group(body) = boxed(1, items) else {
        unreachable!()
    };
    page.push(
        Point::new(Abs::pt(50.0), Abs::pt(50.0)),
        FragmentItem::Group(body),
    );
    page
}

fn tag(role: Role, source: u64, children: Vec<Tag>) -> Tag {
    Tag {
        children,
        ..Tag::new(role, at(source))
    }
}

fn heading(source: u64, text: &str) -> Tag {
    Tag {
        text: Some(text.into()),
        ..Tag::new(Role::Heading, at(source))
    }
}

fn info(title: Option<&str>) -> Info {
    Info {
        title: title.map(Into::into),
        subject: Some("Mechanics".into()),
        lang: Some("en".into()),
        provenance: Vec::new(),
    }
}

/// No fonts for text in SVG images.
static NO_SVG_FONTS: std::sync::LazyLock<SvgFonts> = std::sync::LazyLock::new(SvgFonts::none);

/// No destinations, links or page labels.
static NO_NAVIGATION: Navigation = Navigation {
    destinations: Vec::new(),
    links: Vec::new(),
    page_labels: Vec::new(),
    transitions: Vec::new(),
    groups: Vec::new(),
};

fn document<'a>(pages: &'a [Fragment], structure: &'a Tag) -> Document<'a> {
    Document {
        pages: pages.iter().collect(),
        fonts: &Fonts,
        structure,
        info: info(Some("Forces and motion")),
        navigation: &NO_NAVIGATION,
        svg_fonts: &NO_SVG_FONTS,
        standard: Standard::Ua1,
    }
}

/// The tag tree and headings the writer builds, as indented text: an
/// element per line, `·` for each piece of marked content.
fn tagged(document: &Document<'_>) -> (String, Vec<(u16, String, usize)>) {
    let mut out = String::new();
    let mut headings = Vec::new();
    let rendered = render_with(document, true, &mut |tree: &TagTree, found| {
        describe(&tree.children, 0, &mut out);
        headings = found
            .iter()
            .map(|h| (h.level, h.text.to_string(), h.page))
            .collect();
    });
    assert!(rendered.result.is_ok(), "{:?}", rendered.result.err());
    (out, headings)
}

fn describe(nodes: &[Node], depth: usize, out: &mut String) {
    let leaves = nodes.iter().filter(|n| matches!(n, Node::Leaf(_))).count();
    if leaves > 0 {
        writeln!(out, "{}{}", "  ".repeat(depth), "·".repeat(leaves)).unwrap();
    }
    for node in nodes {
        if let Node::Group(group) = node {
            writeln!(out, "{}{}", "  ".repeat(depth), name(&group.tag)).unwrap();
            describe(&group.children, depth + 1, out);
        }
    }
}

fn name(tag: &TagKind) -> String {
    match tag {
        TagKind::Hn(h) => format!("H{} {}", h.level().get(), h.title().unwrap_or_default()),
        TagKind::L(l) => format!("L {:?}", l.numbering()),
        other => {
            let debug = format!("{other:?}");
            debug[..debug.find('(').unwrap_or(debug.len())].to_string()
        }
    }
}

fn text(pdf: &[u8]) -> String {
    String::from_utf8_lossy(pdf).into_owned()
}

/// The document of the tests: a title, then a section with a paragraph,
/// a list and a subsection.
fn structure() -> Tag {
    tag(
        Role::Document,
        1,
        vec![
            tag(Role::Title, 1, vec![]),
            tag(
                Role::Section,
                2,
                vec![
                    heading(2, "Forces"),
                    tag(Role::Paragraph, 3, vec![]),
                    tag(
                        Role::List(ListKind::Bulleted),
                        4,
                        vec![tag(
                            Role::ListItem,
                            4,
                            vec![tag(Role::Paragraph, 5, vec![])],
                        )],
                    ),
                    tag(
                        Role::Section,
                        6,
                        vec![heading(6, "Friction"), tag(Role::Group, 7, vec![])],
                    ),
                ],
            ),
        ],
    )
}

/// The structure's boxes as the page builder makes them: the root's box
/// in the body, holding the title part and the section.
fn one_page() -> Fragment {
    page(vec![boxed(
        1,
        vec![
            boxed(1, vec![run("Forces and motion", 1)]),
            boxed(
                2,
                vec![
                    boxed(2, vec![run("Forces", 12)]),
                    boxed(3, vec![run("A ball falls.", 13)]),
                    boxed(4, vec![boxed(4, vec![boxed(5, vec![run("One", 15)])])]),
                    boxed(
                        6,
                        vec![
                            boxed(6, vec![run("Friction", 16)]),
                            boxed(7, vec![run("Rough.", 17)]),
                        ],
                    ),
                ],
            ),
        ],
    )])
}

/// A fragment within the box of a node with the same source is a box of
/// its child (a heading in its section, a part in its element), and text
/// that a section or group holds goes in a `P`; list items have bodies.
#[test]
fn structure_follows_the_semantic_tree() {
    let pages = [one_page()];
    let structure = structure();
    let (tree, headings) = tagged(&document(&pages, &structure));
    assert_eq!(
        tree,
        "\
Title
  ·
Section
  H1 Forces
    ·
  P
    ·
  L Disc
    LI
      LBody
        P
          ·
  Section
    H2 Friction
      ·
    Div
      P
        ·
"
    );
    assert_eq!(
        headings,
        [(1, "Forces".into(), 0), (2, "Friction".into(), 0)]
    );
}

/// A list item's marker, the first glyphs at the start of its first
/// paragraph that name the item's source, as many bytes as its marker
/// has, is content of the item's `Lbl`, before its `LBody`; the rest of the
/// run is the paragraph's, text that names the item's source as text
/// without a node of its own does included (SPEC §11.1, #603). An item
/// that starts with a nested list has both markers in its first paragraph,
/// each in its own item's `Lbl`.
#[test]
fn list_markers_are_labels() {
    let item = |source, marker: &str, children| Tag {
        text: Some(marker.into()),
        ..tag(Role::ListItem, source, children)
    };
    let structure = tag(
        Role::Document,
        1,
        vec![tag(
            Role::List(ListKind::Numbered),
            2,
            vec![
                item(3, "1. ", vec![tag(Role::Paragraph, 4, vec![])]),
                // Its template sets "Question 3" where the marker would be.
                item(9, "3. ", vec![tag(Role::Paragraph, 10, vec![])]),
                item(
                    5,
                    "2. ",
                    vec![tag(
                        Role::List(ListKind::Bulleted),
                        6,
                        vec![item(7, "* ", vec![tag(Role::Paragraph, 8, vec![])])],
                    )],
                ),
            ],
        )],
    );
    // "1. One": the marker's three glyphs and "On", text without a node,
    // name the item (3), the rest the text (14); "2. * Two": the outer
    // item's marker, the inner's, then the text.
    let first = run_with("1. One", 0, |range| range);
    let second = run_with("2. * Two", 0, |range| range);
    let sourced = |item: FragmentItem, sources: &dyn Fn(usize) -> u64| {
        let FragmentItem::Text(mut run) = item else {
            unreachable!()
        };
        run.glyphs = run
            .glyphs
            .iter()
            .enumerate()
            .map(|(i, glyph)| {
                let mut glyph = glyph.clone();
                glyph.source.0 = SourceRef(sources(i));
                glyph
            })
            .collect();
        FragmentItem::Text(run)
    };
    let first = sourced(first, &|i| if i < 5 { 3 } else { 14 });
    let second = sourced(second, &|i| match i {
        0..3 => 5,
        3..5 => 7,
        _ => 18,
    });
    let pages = [page(vec![boxed(
        1,
        vec![boxed(
            2,
            vec![
                boxed(3, vec![boxed(4, vec![first])]),
                boxed(9, vec![boxed(10, vec![run("Question 3", 9)])]),
                boxed(
                    5,
                    vec![boxed(6, vec![boxed(7, vec![boxed(8, vec![second])])])],
                ),
            ],
        )],
    )])];
    let (tree, _) = tagged(&document(&pages, &structure));
    assert_eq!(
        tree,
        "\
L Decimal
  LI
    Lbl
      ·
    LBody
      P
        ·
  LI
    LBody
      P
        ·
  LI
    Lbl
      ·
    LBody
      L Disc
        LI
          Lbl
            ·
          LBody
            P
              ·
"
    );
}

/// A display that starts nested list items at once has all their markers
/// beside it, in one box without a source, its lead (SPEC §4.5, D-326-1):
/// each marker's glyphs are their own item's `Lbl`, the outer item's too,
/// not all of them the inner item's (#657). The tagger takes the lead for
/// the inner item's `Lbl`, and the glyphs of the outer item's marker go
/// to the outer item's, as at the start of a paragraph (#603).
#[test]
fn nested_markers_beside_a_display_are_each_items_label() {
    let item = |source, marker: &str, children| Tag {
        text: Some(marker.into()),
        ..tag(Role::ListItem, source, children)
    };
    let structure = tag(
        Role::Document,
        1,
        vec![tag(
            Role::List(ListKind::Numbered),
            2,
            vec![item(
                3,
                "1. ",
                vec![tag(
                    Role::List(ListKind::Numbered),
                    5,
                    vec![item(
                        6,
                        "a. ",
                        vec![Tag {
                            text: Some("x".into()),
                            ..tag(Role::Formula, 7, vec![])
                        }],
                    )],
                )],
            )],
        )],
    );
    // The lead "1. a. ": the outer item's marker, then the inner's.
    let lead = run_with("1. a. ", 0, |range| range);
    let FragmentItem::Text(mut lead) = lead else {
        unreachable!()
    };
    lead.glyphs = lead
        .glyphs
        .iter()
        .enumerate()
        .map(|(i, glyph)| {
            let mut glyph = glyph.clone();
            glyph.source.0 = SourceRef(if i < 3 { 3 } else { 6 });
            glyph
        })
        .collect();
    let mut lead_box = Fragment::new(Size::new(Abs::pt(30.0), Abs::pt(12.0)));
    lead_box.push(
        Point::new(Abs::zero(), Abs::pt(10.0)),
        FragmentItem::Text(lead),
    );
    let display = boxed(7, vec![FragmentItem::Group(lead_box), run("x", 7)]);
    let pages = [page(vec![boxed(
        1,
        vec![boxed(
            2,
            vec![boxed(3, vec![boxed(5, vec![boxed(6, vec![display])])])],
        )],
    )])];
    let (tree, _) = tagged(&document(&pages, &structure));
    assert_eq!(
        tree,
        "\
L Decimal
  LI
    Lbl
      ·
    LBody
      L Decimal
        LI
          Lbl
            ·
          LBody
            Formula
              ·
"
    );
}

/// A float keeps its place in the structure, in document order, wherever
/// the page builder draws it (SPEC §7.5, #791): one drawn at the top of a
/// page, before the rest of its section, which goes on from the page
/// before, and one drawn on a page of floats after the next section. A
/// float's caption, a part of its element drawn in its box with the same
/// location, stays its `Caption`.
#[test]
fn floats_keep_their_place_wherever_they_are_drawn() {
    let float = |source, paragraph| Tag {
        float: true,
        ..tag(
            Role::Group,
            source,
            vec![
                tag(Role::Paragraph, paragraph, vec![]),
                tag(Role::Caption, source, vec![]),
            ],
        )
    };
    let structure = tag(
        Role::Document,
        1,
        vec![
            tag(
                Role::Section,
                2,
                vec![
                    heading(3, "One"),
                    tag(Role::Paragraph, 4, vec![]),
                    float(5, 7),
                    tag(Role::Paragraph, 6, vec![]),
                ],
            ),
            tag(
                Role::Section,
                8,
                vec![
                    heading(9, "Two"),
                    float(11, 12),
                    tag(Role::Paragraph, 10, vec![]),
                ],
            ),
        ],
    );
    let pages = [
        page(vec![boxed(
            1,
            vec![boxed(
                2,
                vec![
                    boxed(3, vec![run("One", 3)]),
                    boxed(4, vec![run("before", 4)]),
                ],
            )],
        )]),
        // The float of section 2 at the top, then the rest of the section
        // and the next one.
        page(vec![boxed(
            1,
            vec![
                boxed(
                    5,
                    vec![
                        boxed(7, vec![run("first float", 7)]),
                        boxed(5, vec![run("one", 5)]),
                    ],
                ),
                boxed(2, vec![boxed(6, vec![run("after", 6)])]),
                boxed(
                    8,
                    vec![
                        boxed(9, vec![run("Two", 9)]),
                        boxed(10, vec![run("text", 10)]),
                    ],
                ),
            ],
        )]),
        // A page of floats.
        page(vec![boxed(
            1,
            vec![boxed(
                11,
                vec![
                    boxed(12, vec![run("second float", 12)]),
                    boxed(11, vec![run("two", 11)]),
                ],
            )],
        )]),
    ];
    let (tree, _) = tagged(&document(&pages, &structure));
    assert_eq!(
        tree,
        "\
Section
  H1 One
    ·
  P
    ·
  Div
    P
      ·
    Caption
      ·
  P
    ·
Section
  H1 Two
    ·
  Div
    P
      ·
    Caption
      ·
  P
    ·
"
    );
}

/// The page builder draws the floats at the top and foot of a page in the
/// body, beside the document's box rather than in it: one at the top of
/// the first page, before anything of the document is entered, and one at
/// the foot of the next keep their places in the structure too (#791).
#[test]
fn floats_beside_the_documents_box_keep_their_place() {
    let float = |source, paragraph| Tag {
        float: true,
        ..tag(
            Role::Group,
            source,
            vec![tag(Role::Paragraph, paragraph, vec![])],
        )
    };
    let structure = tag(
        Role::Document,
        1,
        vec![tag(
            Role::Section,
            2,
            vec![
                heading(3, "One"),
                float(5, 7),
                tag(Role::Paragraph, 4, vec![]),
                float(11, 12),
                tag(Role::Paragraph, 6, vec![]),
            ],
        )],
    );
    let pages = [
        page(vec![
            boxed(5, vec![boxed(7, vec![run("top float", 7)])]),
            boxed(
                1,
                vec![boxed(
                    2,
                    vec![
                        boxed(3, vec![run("One", 3)]),
                        boxed(4, vec![run("text", 4)]),
                    ],
                )],
            ),
        ]),
        page(vec![
            boxed(1, vec![boxed(2, vec![boxed(6, vec![run("more", 6)])])]),
            boxed(11, vec![boxed(12, vec![run("foot float", 12)])]),
        ]),
    ];
    let (tree, _) = tagged(&document(&pages, &structure));
    assert_eq!(
        tree,
        "\
Section
  H1 One
    ·
  Div
    P
      ·
  P
    ·
  Div
    P
      ·
  P
    ·
"
    );
}

/// A heading's level is the number of sections around it, so levels
/// never skip, and a heading outside any section is `H1`.
#[test]
fn heading_levels_follow_sections() {
    let structure = tag(
        Role::Document,
        1,
        vec![
            heading(9, "Preface"),
            tag(
                Role::Section,
                2,
                vec![tag(Role::Section, 3, vec![heading(3, "Deep")])],
            ),
        ],
    );
    let pages = [page(vec![boxed(
        1,
        vec![
            boxed(9, vec![run("Preface", 19)]),
            boxed(2, vec![boxed(3, vec![boxed(3, vec![run("Deep", 13)])])]),
        ],
    )])];
    let (tree, headings) = tagged(&document(&pages, &structure));
    assert!(tree.starts_with("H1 Preface\n"), "{tree}");
    assert!(tree.contains("    H2 Deep\n"), "{tree}");
    assert_eq!(headings[1].0, 2);
}

/// Boxes at the top of a page continue the boxes of the page before; the
/// boxes after them are new.
#[test]
fn boxes_continue_across_pages() {
    let structure = tag(
        Role::Document,
        1,
        vec![tag(
            Role::Section,
            2,
            vec![
                heading(2, "Forces"),
                tag(Role::Paragraph, 3, vec![]),
                tag(Role::Paragraph, 4, vec![]),
            ],
        )],
    );
    let first = page(vec![boxed(
        1,
        vec![boxed(
            2,
            vec![
                boxed(2, vec![run("Forces", 12)]),
                boxed(3, vec![run("A ball", 13)]),
            ],
        )],
    )]);
    let second = page(vec![boxed(
        1,
        vec![boxed(
            2,
            vec![
                boxed(3, vec![run("falls.", 13)]),
                boxed(4, vec![run("It lands.", 14)]),
            ],
        )],
    )]);
    let pages = [first, second];
    let (tree, headings) = tagged(&document(&pages, &structure));
    assert_eq!(
        tree,
        "\
Section
  H1 Forces
    ·
  P
    ··
  P
    ·
"
    );
    assert_eq!(headings, [(1, "Forces".into(), 0)]);
}

/// A component's container made in a loop (#257): the core gives the
/// component the location of the instance it lays out, and its boxes name
/// it (`Fragment::with_location`), so the box of the next instance at the
/// top of a page is not taken for the last one continuing. No container
/// runs here, since none is registered yet: the boxes are those a
/// container returns, which no longer can name a source without an
/// instance.
#[test]
fn loop_made_component_boxes_at_the_top_of_a_page_are_new() {
    let at = |tag: Tag, instance: u64| Tag { instance, ..tag };
    let container = |instance: u64| {
        at(
            tag(
                Role::Group,
                5,
                vec![at(tag(Role::Paragraph, 6, vec![]), instance)],
            ),
            instance,
        )
    };
    let structure = tag(Role::Document, 1, vec![container(1), container(2)]);
    // What a component returns for each instance: a box with the
    // instance's location, holding the paragraphs the core laid out.
    let column = |instance: u64, text: &str| {
        located(5, instance, vec![located(6, instance, vec![run(text, 16)])])
    };
    let first = page(vec![boxed(1, vec![column(1, "Ends the page.")])]);
    let second = page(vec![boxed(1, vec![column(2, "Starts the next.")])]);
    let pages = [first, second];
    let (tree, _) = tagged(&document(&pages, &structure));
    assert_eq!(
        tree,
        "\
Div
  P
    ·
Div
  P
    ·
"
    );
}

/// The blocks that the iterations of a loop make share a source and
/// differ in instance: a block at the top of a page that is another
/// instance than the block before it is a block of its own, with its own
/// structure element and bookmark, not a continuation (#251).
#[test]
fn loop_made_blocks_at_the_top_of_a_page_are_new() {
    let at = |tag: Tag, instance: u64| Tag { instance, ..tag };
    let section = |instance: u64, title: &str| {
        at(
            tag(
                Role::Section,
                2,
                vec![
                    at(heading(3, title), instance),
                    at(tag(Role::Paragraph, 4, vec![]), instance),
                ],
            ),
            instance,
        )
    };
    let structure = tag(
        Role::Document,
        1,
        vec![section(1, "Forces"), section(2, "Energy")],
    );
    let block = |instance: u64, title: &str, body: &str| {
        located(
            2,
            instance,
            vec![
                located(3, instance, vec![run(title, 13)]),
                located(4, instance, vec![run(body, 14)]),
            ],
        )
    };
    let first = page(vec![boxed(1, vec![block(1, "Forces", "A ball falls.")])]);
    let second = page(vec![boxed(1, vec![block(2, "Energy", "It is kept.")])]);
    let pages = [first, second];
    let (tree, headings) = tagged(&document(&pages, &structure));
    assert_eq!(
        tree,
        "\
Section
  H1 Forces
    ·
  P
    ·
Section
  H1 Energy
    ·
  P
    ·
"
    );
    assert_eq!(headings, [(1, "Forces".into(), 0), (1, "Energy".into(), 1)]);

    // The same instance at the top of the next page still continues.
    let first = page(vec![boxed(
        1,
        vec![located(2, 1, vec![located(3, 1, vec![run("Forces", 13)])])],
    )]);
    let second = page(vec![boxed(
        1,
        vec![
            located(2, 1, vec![located(4, 1, vec![run("A ball falls.", 14)])]),
            block(2, "Energy", "It is kept."),
        ],
    )]);
    let pages = [first, second];
    let (tree, headings) = tagged(&document(&pages, &structure));
    assert_eq!(
        tree,
        "\
Section
  H1 Forces
    ·
  P
    ·
Section
  H1 Energy
    ·
  P
    ·
"
    );
    assert_eq!(headings, [(1, "Forces".into(), 0), (1, "Energy".into(), 1)]);
}

/// Parts with their element's source are matched in order, and a box that
/// matches no node belongs to the node around it.
#[test]
fn parts_and_unknown_boxes() {
    let structure = tag(
        Role::Document,
        1,
        vec![tag(
            Role::Group,
            5,
            vec![
                tag(Role::Paragraph, 6, vec![]),
                tag(Role::Caption, 5, vec![]),
                tag(Role::Label, 5, vec![]),
            ],
        )],
    );
    let pages = [page(vec![boxed(
        1,
        vec![boxed(
            5,
            vec![
                boxed(6, vec![run("Body", 16)]),
                boxed(5, vec![run("Caption", 15)]),
                boxed(5, vec![run("Label", 15)]),
                boxed(99, vec![run("Stray", 99)]),
            ],
        )],
    )])];
    let (tree, _) = tagged(&document(&pages, &structure));
    assert_eq!(
        tree,
        "\
Div
  P
    ·
  Caption
    ·
  Lbl
    ·
  P
    ·
"
    );
}

/// The file claims PDF/UA-1, with the metadata, the outline, artifacts
/// for shapes and the text of every glyph.
#[test]
fn writes_pdf_ua_1() {
    let mut pages = [one_page()];
    pages[0].push(
        Point::zero(),
        FragmentItem::shape(
            Shape::filled(Path::rect(Abs::pt(10.0), Abs::pt(10.0)), Color::BLACK),
            SourceRef(1),
        ),
    );
    let structure = structure();
    let written = write(&document(&pages, &structure)).unwrap();
    assert!(written.warnings.is_empty(), "{:?}", written.warnings);
    assert!(written.pdf_ua);
    let pdf = text(&written.bytes);
    assert!(pdf.starts_with("%PDF-1.7"));
    assert!(pdf.contains("pdfuaid:part"));
    assert!(pdf.contains("/Title(Forces and motion)"));
    assert!(pdf.contains("/Subject(Mechanics)"));
    assert!(pdf.contains("/Lang(en)"));
    assert!(pdf.contains("/DisplayDocTitle true"));
    // Bookmarks: Friction within Forces.
    assert!(pdf.contains("/Count -1/Title(Forces)"));
    assert!(pdf.contains("/Title(Friction)"));
    assert!(pdf.contains("/Artifact<</Type/Layout>>BDC"));
    assert!(pdf.contains("/StructTreeRoot"));
    assert!(!pdf.contains("CreationDate"));
    assert!(!pdf.contains("ModDate"));
}

/// A hyphen a break inserts has the actual text U+00AD; one a line
/// repeats has none. Their glyphs map to `-`, as the explicit hyphen's.
#[test]
fn hyphens_at_breaks() {
    let structure = tag(Role::Document, 1, vec![tag(Role::Paragraph, 3, vec![])]);
    // "co-" ends a line, the inserted hyphen shows nothing; the next line
    // repeats the explicit hyphen of "co-op", whose source it names.
    let pages = [page(vec![boxed(
        1,
        vec![boxed(
            3,
            vec![
                run("in", 13),
                run_with("-", 13, |_| 2..2),
                run_with("co-", 23, |r| r),
                run_with("-", 23, |_| 2..3),
                run("op", 33),
            ],
        )],
    )])];
    let written = write(&document(&pages, &structure)).unwrap();
    assert!(written.warnings.is_empty(), "{:?}", written.warnings);
    let pdf = text(&written.bytes);
    assert!(pdf.contains("<002D>"), "the hyphen glyph maps to `-`");
    assert!(!pdf.contains("<00AD>"));
    assert!(
        pdf.contains("/ActualText<FEFF00AD>>>BDC"),
        "the inserted hyphen is U+00AD"
    );
    assert!(
        pdf.contains("/ActualText()>>BDC"),
        "the repeated hyphen has no text"
    );
    assert_eq!(pdf.matches("/ActualText").count(), 2);
}

/// Without a title the PDF cannot claim PDF/UA-1, which is no warning:
/// it is written tagged all the same.
#[test]
fn untitled_documents_are_tagged() {
    let pages = [one_page()];
    let structure = structure();
    let document = Document {
        info: info(None),
        ..document(&pages, &structure)
    };
    let written = write(&document).unwrap();
    assert!(!written.pdf_ua);
    assert!(written.warnings.is_empty(), "{:?}", written.warnings);
    let pdf = text(&written.bytes);
    assert!(!pdf.contains("pdfuaid:part"));
    assert!(pdf.contains("/StructTreeRoot"));
    assert!(pdf.contains("/S/H1"));
}

/// A document with a title that cannot meet PDF/UA-1, here for a heading
/// without text, is written tagged without the claim, with a warning that
/// says why.
#[test]
fn falls_back_from_pdf_ua_1_with_a_reason() {
    let structure = tag(
        Role::Document,
        1,
        vec![tag(Role::Section, 2, vec![tag(Role::Heading, 2, vec![])])],
    );
    let pages = [page(vec![boxed(
        1,
        vec![boxed(2, vec![boxed(2, vec![run("\u{a0}", 12)])])],
    )])];
    let written = write(&document(&pages, &structure)).unwrap();
    assert!(!written.pdf_ua);
    assert_eq!(written.warnings.len(), 1, "{:?}", written.warnings);
    assert!(
        written.warnings[0]
            .message
            .contains("this heading has no text")
    );
    assert_eq!(written.warnings[0].source, SourceRef(2));
    let pdf = text(&written.bytes);
    assert!(!pdf.contains("pdfuaid:part"));
    assert!(pdf.contains("/S/H1"));
}

/// A heading that shows nothing, here for want of its font, has no
/// bookmark, as it has no structure element.
#[test]
fn undrawn_headings_have_no_bookmark() {
    let pages = [one_page()];
    let structure = structure();
    let document = Document {
        fonts: &NoFonts,
        ..document(&pages, &structure)
    };
    let (tree, headings) = tagged(&document);
    assert!(tree.is_empty(), "{tree}");
    assert!(headings.is_empty(), "{headings:?}");
}

/// Text in a font that cannot be loaded is left out, with a warning at
/// its source.
#[test]
fn warns_of_missing_fonts() {
    let pages = [one_page()];
    let structure = structure();
    let document = Document {
        fonts: &NoFonts,
        ..document(&pages, &structure)
    };
    let written = write(&document).unwrap();
    assert_eq!(written.warnings.len(), 1, "one warning per font");
    assert!(written.warnings[0].message.contains("cannot be loaded"));
    assert_eq!(written.warnings[0].source, SourceRef(1));
}

/// The same input gives the same bytes, and the file's IDs follow its
/// content.
#[test]
fn deterministic() {
    let structure = structure();
    let pages = [one_page()];
    let first = write(&document(&pages, &structure)).unwrap().bytes;
    assert_eq!(first, write(&document(&pages, &structure)).unwrap().bytes);
    let other = [page(vec![boxed(1, vec![boxed(1, vec![run("Other", 1)])])])];
    let second = write(&document(&other, &structure)).unwrap().bytes;
    let id = |pdf: &[u8]| {
        let pdf = text(pdf);
        let start = pdf.find("/ID[").unwrap();
        pdf[start..start + 60].to_string()
    };
    assert_ne!(id(&first), id(&second));
}

/// A document without pages is a valid PDF: krilla gives it one blank
/// page, as a PDF needs one.
#[test]
fn no_pages() {
    let structure = tag(Role::Document, 1, vec![]);
    let written = write(&document(&[], &structure)).unwrap();
    assert!(written.warnings.is_empty(), "{:?}", written.warnings);
    assert!(text(&written.bytes).contains("/Type/Pages/Count 1"));
}

/// A hyphen in a run of its own after text from a node that maps as a
/// whole names the same source as the glyph before it, but is text: it is
/// not taken for a repeated hyphen.
#[test]
fn hyphens_from_whole_nodes_stay_text() {
    let structure = tag(Role::Document, 1, vec![tag(Role::Paragraph, 3, vec![])]);
    let whole = |_| 0..u32::MAX;
    let pages = [page(vec![boxed(
        1,
        vec![boxed(
            3,
            vec![
                run_with("co", 23, whole),
                run_with("-", 23, whole),
                run_with("op", 23, whole),
            ],
        )],
    )])];
    let written = write(&document(&pages, &structure)).unwrap();
    assert!(!text(&written.bytes).contains("/ActualText"));
}

/// An object whose content is not laid out yet is drawn as an empty frame,
/// which is not content: the page stays PDF/UA-1, and the paragraph's text
/// around it is tagged as before.
#[test]
fn objects_are_empty_frames() {
    let object = FragmentItem::Object(folio_component::ObjectBox::new(
        Size::new(Abs::pt(30.0), Abs::pt(32.0)),
        Abs::pt(24.0),
        Location {
            source: SourceRef(13),
            instance: 0,
        },
    ));
    let plain = [one_page()];
    let mut pages = [one_page()];
    let FragmentItem::Group(body) = &mut pages[0].items.make_mut()[0].1 else {
        unreachable!()
    };
    body.push(Point::new(Abs::pt(10.0), Abs::pt(40.0)), object);
    let structure = structure();
    let written = write(&document(&pages, &structure)).unwrap();
    assert!(written.warnings.is_empty(), "{:?}", written.warnings);
    assert!(written.pdf_ua);
    assert_eq!(
        tagged(&document(&pages, &structure)),
        tagged(&document(&plain, &structure))
    );
    let pdf = text(&written.bytes);
    let artifacts = |pdf: &str| pdf.matches("/Artifact<</Type/Layout>>BDC").count();
    let before = text(&write(&document(&plain, &structure)).unwrap().bytes);
    assert_eq!(artifacts(&pdf), artifacts(&before) + 1);
}

/// A glyph run of pieces of text, each from its own node, a glyph per
/// character.
fn mixed(pieces: &[(&str, u64)]) -> FragmentItem {
    let mut text = String::new();
    let mut glyphs = Vec::new();
    for (piece, source) in pieces {
        for (i, c) in piece.char_indices() {
            let start = (text.len() + i) as u32;
            glyphs.push(Glyph {
                id: c as u16,
                x_advance: Em::new(0.5),
                x_offset: Em::new(0.0),
                y_offset: Em::new(0.0),
                range: start..start + c.len_utf8() as u32,
                source: (SourceRef(*source), 0..u32::MAX),
            });
        }
        text.push_str(piece);
    }
    FragmentItem::Text(GlyphRun {
        font: FontId(0),
        size: Abs::pt(10.0),
        fill: Paint::Solid(Color::BLACK),
        text: text.into(),
        glyphs: glyphs.into(),
        instances: Default::default(),
    })
}

/// A section (node 2) with the heading `Forces` and a paragraph (node 3)
/// whose lines are `lines`.
fn linked(lines: Vec<FragmentItem>) -> (Vec<Fragment>, Tag) {
    let structure = tag(
        Role::Document,
        1,
        vec![tag(
            Role::Section,
            2,
            vec![heading(2, "Forces"), tag(Role::Paragraph, 3, vec![])],
        )],
    );
    let pages = vec![page(vec![boxed(
        1,
        vec![boxed(
            2,
            vec![boxed(2, vec![run("Forces", 2)]), boxed(3, lines)],
        )],
    )])];
    (pages, structure)
}

/// A destination `sec:forces` at the section (node 2), and the links of
/// reference node 30.
fn navigation(links: Vec<Option<&str>>) -> Navigation {
    Navigation {
        destinations: vec![Destination {
            name: "sec:forces".into(),
            location: Location {
                source: SourceRef(2),
                instance: 0,
            },
        }],
        links: links
            .into_iter()
            .map(|destination| Link {
                source: SourceRef(30),
                target: destination.map(|d| LinkTarget::Destination(d.into())),
                text: "Section\u{a0}1".into(),
                instances: Vec::new(),
            })
            .collect(),
        page_labels: Vec::new(),
        transitions: Vec::new(),
        groups: Vec::new(),
    }
}

/// A reference is a link annotation over its text, to the named
/// destination of its label, tagged as a `Link` element that holds the
/// annotation and the text, so the PDF still claims PDF/UA-1.
#[test]
fn references_link_to_named_destinations() {
    let (pages, structure) = linked(vec![mixed(&[
        ("See ", 3),
        ("Section\u{a0}1", 30),
        (" now.", 3),
    ])]);
    let navigation = navigation(vec![Some("sec:forces")]);
    let document = Document {
        navigation: &navigation,
        ..document(&pages, &structure)
    };
    let written = write(&document).unwrap();
    assert!(written.pdf_ua, "{:?}", written.warnings);
    assert!(written.warnings.is_empty(), "{:?}", written.warnings);
    let pdf = text(&written.bytes);
    assert_eq!(pdf.matches("/Subtype/Link").count(), 1);
    assert!(pdf.contains("/Dest(sec:forces)"), "{pdf}");
    assert!(pdf.contains("/Dests<</Names[(sec:forces)"), "{pdf}");
    assert!(pdf.contains("/Contents(Section 1)"));
    assert!(pdf.contains("/S/Link"));
    let (tree, _) = tagged(&document);
    assert_eq!(
        tree,
        "Section\n  H1 Forces\n    ·\n  P\n    ··\n    Link\n      ··\n"
    );
}

/// A reference broken across lines is one link with an annotation on
/// each line; a reference that does not resolve, and one to a label whose
/// element is not on the pages, is text that goes nowhere.
#[test]
fn links_across_lines_and_links_that_go_nowhere() {
    let (pages, structure) = linked(vec![
        mixed(&[("See Sec", 3), ("tion", 30)]),
        mixed(&[("\u{a0}1", 30), (" and ", 3), ("??", 30)]),
    ]);
    let navigation = navigation(vec![Some("sec:forces"), None]);
    let document = Document {
        navigation: &navigation,
        ..document(&pages, &structure)
    };
    let written = write(&document).unwrap();
    assert!(written.pdf_ua, "{:?}", written.warnings);
    let pdf = text(&written.bytes);
    assert_eq!(pdf.matches("/Subtype/Link").count(), 2);
    assert!(!pdf.contains("/QuadPoints["));
    let (tree, _) = tagged(&document);
    assert_eq!(
        tree,
        // `See Sec`, then ` and ??`, which goes nowhere, in one piece.
        "Section\n  H1 Forces\n    ·\n  P\n    ··\n    Link\n      ····\n"
    );

    let mut lost = navigation.clone();
    lost.destinations[0].location.source = SourceRef(99);
    let document = Document {
        navigation: &lost,
        ..document
    };
    let written = write(&document).unwrap();
    assert!(written.pdf_ua, "{:?}", written.warnings);
    let pdf = text(&written.bytes);
    assert!(!pdf.contains("/Subtype/Link"));
    assert!(!pdf.contains("/Dests"));
}

/// Every label has a named destination, whether or not a link goes to it.
#[test]
fn labels_without_references_have_destinations() {
    let (pages, structure) = linked(vec![run("Text.", 3)]);
    let navigation = navigation(vec![]);
    let document = Document {
        navigation: &navigation,
        ..document(&pages, &structure)
    };
    let written = write(&document).unwrap();
    assert!(written.pdf_ua, "{:?}", written.warnings);
    let pdf = text(&written.bytes);
    assert!(pdf.contains("/Dests<</Names[(sec:forces)"), "{pdf}");
    assert!(!pdf.contains("/Subtype/Link"));
}

/// Page labels as viewers show them, for front matter, the body, the
/// steps of a slide past `z`, and sample pages.
#[test]
fn page_labels_read_as_folio_writes_them() {
    let label = |prefix: &str, numbering, number| PageLabel {
        prefix: prefix.into(),
        numbering,
        number,
    };
    use PageNumbering::*;
    assert_eq!(label("", Some(LowerRoman), 4).text(), "iv");
    assert_eq!(label("", Some(UpperRoman), 1994).text(), "MCMXCIV");
    assert_eq!(label("", Some(LowerRoman), 3999).text(), "mmmcmxcix");
    assert_eq!(label("A-", Some(LowerRoman), 4000).text(), "A-4000");
    assert_eq!(label("", Some(Arabic), 12).text(), "12");
    assert_eq!(label("4", Some(LowerAlpha), 1).text(), "4a");
    assert_eq!(label("4", Some(LowerAlpha), 26).text(), "4z");
    assert_eq!(label("4", Some(LowerAlpha), 27).text(), "4aa");
    assert_eq!(label("4", Some(LowerAlpha), 28).text(), "4ab");
    assert_eq!(label("4", Some(LowerAlpha), 702).text(), "4zz");
    assert_eq!(label("4", Some(LowerAlpha), 703).text(), "4aaa");
    assert_eq!(label("", Some(UpperAlpha), 27).text(), "AA");
    assert_eq!(label("4-s", Some(Arabic), 2).text(), "4-s2");
    assert_eq!(label("4", None, 7).text(), "4");
    assert_eq!(label("A-", Some(Arabic), 0).text(), "A-");
}

/// Page labels are written where they differ from the plain numbers, as
/// ranges of the number tree; plain numbers write none.
#[test]
fn writes_page_labels_that_differ_from_plain_numbers() {
    let one = one_page();
    let pages = vec![one; 6];
    let structure = structure();
    let plain = Navigation {
        page_labels: (1..=6).map(PageLabel::arabic).collect(),
        ..Navigation::default()
    };
    let document = Document {
        navigation: &plain,
        ..document(&pages, &structure)
    };
    let written = write(&document).unwrap();
    assert!(!text(&written.bytes).contains("/PageLabels"));

    let roman = |number| PageLabel {
        prefix: "".into(),
        numbering: Some(PageNumbering::LowerRoman),
        number,
    };
    let step = |number| PageLabel {
        prefix: "1".into(),
        numbering: Some(PageNumbering::LowerAlpha),
        number,
    };
    let labelled = Navigation {
        page_labels: vec![
            roman(1),
            roman(2),
            PageLabel::arabic(1),
            step(1),
            step(27),
            roman(4000),
        ],
        ..Navigation::default()
    };
    let document = Document {
        navigation: &labelled,
        ..document
    };
    let written = write(&document).unwrap();
    assert!(written.pdf_ua, "{:?}", written.warnings);
    let pdf = text(&written.bytes);
    assert!(pdf.contains("/PageLabels"), "{pdf}");
    // i, ii; 1; 1a; then 1aa as a prefix alone, which PDF's letters
    // cannot write, and 4000, where PDF's numerals would be `mmmm`.
    assert!(pdf.contains("/Nums[0 "), "{pdf}");
    assert!(pdf.contains("/S/r/St 1"), "{pdf}");
    assert!(pdf.contains("/S/D/St 1"), "{pdf}");
    assert!(pdf.contains("/S/a/P(1)/St 1"), "{pdf}");
    assert!(pdf.contains("/P(1aa)"), "{pdf}");
    assert!(pdf.contains("/P(4000)"), "{pdf}");
}

/// Two references of one source that meet, as those of a loop can where
/// the space between them is dropped at a line break, stay two links: a
/// run of the source's glyphs ends where it has shown its link's text.
#[test]
fn references_that_meet_stay_apart() {
    let (pages, structure) = linked(vec![
        mixed(&[("See ", 3), ("Section\u{a0}1", 30)]),
        mixed(&[("Section\u{a0}1", 30), ("Section\u{a0}1", 30)]),
    ]);
    let navigation = navigation(vec![Some("sec:forces"), None, Some("sec:forces")]);
    let document = Document {
        navigation: &navigation,
        ..document(&pages, &structure)
    };
    let written = write(&document).unwrap();
    assert!(written.pdf_ua, "{:?}", written.warnings);
    let pdf = text(&written.bytes);
    // The second goes nowhere.
    assert_eq!(pdf.matches("/Subtype/Link").count(), 2, "{pdf}");
    assert_eq!(pdf.matches("/Contents(Section 1)").count(), 2);
    let (tree, _) = tagged(&document);
    assert_eq!(
        tree,
        "Section\n  H1 Forces\n    ·\n  P\n    ··\n    Link\n      ··\n    Link\n      ··\n"
    );
}

/// A link drawn by several glyph runs on a line, as where a digit falls
/// back to another font, has one annotation there. The glyphs of a
/// cluster count its bytes once, and a hyphen that a break inserts counts
/// none, so neither ends the link early.
#[test]
fn a_link_has_an_annotation_per_line() {
    // `Sec` and `tion` on one line in two runs, with a hyphen inserted
    // after them; `1` on the next line, its glyph drawn as two of one
    // cluster.
    let FragmentItem::Text(first) = mixed(&[("Sec", 30)]) else {
        unreachable!()
    };
    let FragmentItem::Text(mut hyphen) = mixed(&[("tion-", 30)]) else {
        unreachable!()
    };
    hyphen.glyphs.make_mut()[4].source.1 = 0..0;
    let FragmentItem::Text(mut last) = mixed(&[("\u{a0}1", 30)]) else {
        unreachable!()
    };
    let cluster = last.glyphs[1].clone();
    last.glyphs.push(cluster);
    let mut line = Fragment::new(Size::new(Abs::pt(300.0), Abs::pt(12.0)));
    line.push(Point::zero(), FragmentItem::Text(first));
    line.push(
        Point::new(Abs::pt(15.0), Abs::zero()),
        FragmentItem::Text(hyphen),
    );
    let (pages, structure) = linked(vec![FragmentItem::Group(line), FragmentItem::Text(last)]);
    let navigation = navigation(vec![Some("sec:forces"), Some("sec:forces")]);
    let document = Document {
        navigation: &navigation,
        ..document(&pages, &structure)
    };
    let written = write(&document).unwrap();
    assert!(written.pdf_ua, "{:?}", written.warnings);
    let pdf = text(&written.bytes);
    assert_eq!(pdf.matches("/Subtype/Link").count(), 2, "{pdf}");
    let (tree, _) = tagged(&document);
    assert_eq!(
        tree,
        "Section\n  H1 Forces\n    ·\n  P\n    Link\n      ·····\n"
    );
}

/// A link whose text has no words is described by its destination's
/// name, as PDF/UA-1 requires a description.
#[test]
fn links_without_words_are_described_by_their_label() {
    // The glyphs show spaces; the text also has an object character,
    // which is no word either.
    let (pages, structure) = linked(vec![mixed(&[("See ", 3), (" \u{a0}", 30)])]);
    let mut navigation = navigation(vec![Some("sec:forces")]);
    navigation.links[0].text = " \u{fffc}".into();
    let document = Document {
        navigation: &navigation,
        ..document(&pages, &structure)
    };
    let written = write(&document).unwrap();
    assert!(written.pdf_ua, "{:?}", written.warnings);
    assert!(text(&written.bytes).contains("/Contents(sec:forces)"));
}

/// A link without text runs until a glyph of another source.
#[test]
fn links_without_text_run_to_another_source() {
    let (pages, structure) = linked(vec![mixed(&[
        ("See ", 3),
        ("Section\u{a0}1", 30),
        (" and ", 3),
        ("Section\u{a0}1", 30),
    ])]);
    let mut navigation = navigation(vec![Some("sec:forces"), Some("sec:forces")]);
    navigation.links[0].text = "".into();
    let document = Document {
        navigation: &navigation,
        ..document(&pages, &structure)
    };
    let written = write(&document).unwrap();
    assert!(written.pdf_ua, "{:?}", written.warnings);
    let pdf = text(&written.bytes);
    assert_eq!(pdf.matches("/Subtype/Link").count(), 2, "{pdf}");
    assert_eq!(pdf.matches("/Contents(sec:forces)").count(), 1);
    let (tree, _) = tagged(&document);
    assert_eq!(
        tree,
        "Section\n  H1 Forces\n    ·\n  P\n    ··\n    Link\n      ··\n    Link\n      ··\n"
    );
}

/// Text from no node is no link's, and no destination is at it.
#[test]
fn detached_sources_neither_link_nor_land() {
    let (pages, structure) = linked(vec![mixed(&[("See ", 0), ("Section\u{a0}1", 30)])]);
    let mut navigation = navigation(vec![Some("sec:forces")]);
    navigation.links[0].source = SourceRef::DETACHED;
    navigation.destinations.push(Destination {
        name: "nowhere".into(),
        location: Location::DETACHED,
    });
    let document = Document {
        navigation: &navigation,
        ..document(&pages, &structure)
    };
    let written = write(&document).unwrap();
    let pdf = text(&written.bytes);
    assert!(!pdf.contains("/Subtype/Link"));
    assert!(!pdf.contains("(nowhere)"));
}

/// The marked-content ids of the leaves of the elements named `role` in a
/// tag tree, in tree order, by their debug form.
fn mcids(nodes: &[Node], role: &str, inside: bool, out: &mut Vec<i32>) {
    for node in nodes {
        match node {
            Node::Leaf(id) if inside => {
                let debug = format!("{id:?}");
                // krilla shows no accessor: its derived `Debug` form names
                // the id, `PageTagIdentifier { page_index: 0, mcid: 3 }`.
                let at = debug
                    .find("mcid: ")
                    .unwrap_or_else(|| panic!("no `mcid: ` in krilla's {debug}"))
                    + 6;
                let digits: String = debug[at..]
                    .chars()
                    .take_while(char::is_ascii_digit)
                    .collect();
                out.push(digits.parse().unwrap());
            }
            Node::Group(group) => {
                let here = inside || name(&group.tag) == role;
                mcids(&group.children, role, here, out);
            }
            _ => {}
        }
    }
}

/// A footnote's boxes, drawn inside the paragraph of its anchor, are
/// written after the rest of the page (SPEC §7.8): content order, which
/// text extraction follows, reads the paragraph whole and then the note,
/// while the structure keeps the note where its anchor is.
#[test]
fn footnotes_are_written_after_their_page() {
    let note = Tag {
        foot: true,
        ..tag(Role::Note, 4, vec![tag(Role::Paragraph, 5, vec![])])
    };
    let structure = tag(
        Role::Document,
        1,
        vec![
            tag(Role::Paragraph, 2, vec![note]),
            tag(Role::Paragraph, 3, vec![]),
        ],
    );
    let pages = [page(vec![boxed(
        1,
        vec![
            boxed(
                2,
                vec![
                    run("A ball is kicked.1", 12),
                    boxed(4, vec![boxed(5, vec![run("1 Ignore air.", 15)])]),
                    run("It flies.", 12),
                ],
            ),
            boxed(3, vec![run("Another.", 13)]),
        ],
    )])];
    let document = document(&pages, &structure);
    let mut body = Vec::new();
    let mut notes = Vec::new();
    let rendered = render_with(&document, true, &mut |tree: &TagTree, _| {
        mcids(&tree.children, "P", false, &mut body);
        mcids(&tree.children, "Note", false, &mut notes);
    });
    assert!(rendered.result.is_ok(), "{:?}", rendered.result.err());
    let (tree, _) = tagged(&document);
    assert!(tree.contains("Note"), "{tree}");
    assert!(!notes.is_empty());
    // Every piece of the body's text comes before the note's.
    let body: Vec<i32> = body.into_iter().filter(|id| !notes.contains(id)).collect();
    assert!(body.len() >= 2, "{body:?}");
    let last_body = body.iter().max().unwrap();
    assert!(
        notes.iter().all(|n| n > last_body),
        "body {body:?}, notes {notes:?}"
    );
}

/// The destination and the top of each link annotation, as the PDF
/// writes them.
fn annotations(pdf: &str) -> Vec<(String, f64)> {
    pdf.split("endobj")
        .filter(|object| object.contains("/Subtype/Link"))
        .map(|object| {
            let dest = object.split("/Dest(").nth(1).unwrap();
            let dest = dest[..dest.find(')').unwrap()].to_string();
            let rect = object.split("/Rect[").nth(1).unwrap();
            let rect = &rect[..rect.find(']').unwrap()];
            let top: f64 = rect.split_whitespace().nth(3).unwrap().parse().unwrap();
            (dest, top)
        })
        .collect()
}

/// Drawing a footnote after its page leaves each link where its text is:
/// three references from one source, the middle one in a note, go to
/// their own destinations in document order (#308).
#[test]
fn links_in_footnotes_keep_their_destinations() {
    let note = Tag {
        foot: true,
        ..tag(Role::Note, 4, vec![tag(Role::Paragraph, 5, vec![])])
    };
    let structure = tag(Role::Document, 1, vec![tag(Role::Paragraph, 2, vec![note])]);
    let pages = [page(vec![boxed(
        1,
        vec![boxed(
            2,
            vec![
                run("see", 30),
                boxed(4, vec![boxed(5, vec![run("see", 30)])]),
                run("see", 30),
            ],
        )],
    )])];
    let at = Location {
        source: SourceRef(2),
        instance: 0,
    };
    let navigation = Navigation {
        destinations: ["a", "b", "c"]
            .into_iter()
            .map(|name| Destination {
                name: name.into(),
                location: at,
            })
            .collect(),
        links: ["a", "b", "c"]
            .into_iter()
            .map(|name| Link {
                source: SourceRef(30),
                target: Some(LinkTarget::Destination(name.into())),
                text: "see".into(),
                instances: Vec::new(),
            })
            .collect(),
        page_labels: Vec::new(),
        transitions: Vec::new(),
        groups: Vec::new(),
    };
    let document = Document {
        navigation: &navigation,
        ..document(&pages, &structure)
    };
    let written = write(&document).unwrap();
    let mut found = annotations(&text(&written.bytes));
    assert_eq!(found.len(), 3, "{found:?}");
    // From the top of the page down: the body's first reference, its
    // last, then the note's, whose run lies lowest (its box is the second
    // item, with a box inside it). Drawn last, the note would take the
    // last reference's link, and the last reference the note's.
    found.sort_by(|a, b| b.1.total_cmp(&a.1));
    let order: Vec<&str> = found.iter().map(|(d, _)| d.as_str()).collect();
    assert_eq!(order, ["a", "c", "b"]);
}

/// A footnote whose anchor has a formula after it on the same line, which
/// the writer enters before the note's box (#308, the acceptance exam's
/// question 4): the note is still its `Note`, and still written after the
/// page's body, inside a section with a list and another section after it.
#[test]
fn a_note_after_a_formula_on_its_anchors_line_is_found_and_written_last() {
    let formula = Tag {
        instance: 0,
        text: Some("4.9".into()),
        ..tag(Role::Formula, 6, vec![])
    };
    let note = Tag {
        foot: true,
        ..tag(Role::Note, 4, vec![tag(Role::Paragraph, 5, vec![])])
    };
    let structure = tag(
        Role::Document,
        1,
        vec![
            tag(
                Role::Section,
                2,
                vec![
                    tag(Role::Paragraph, 3, vec![note, formula]),
                    tag(
                        Role::List(ListKind::Numbered),
                        7,
                        vec![tag(
                            Role::ListItem,
                            7,
                            vec![tag(Role::Paragraph, 8, vec![])],
                        )],
                    ),
                ],
            ),
            tag(Role::Section, 9, vec![tag(Role::Paragraph, 10, vec![])]),
        ],
    );
    let pages = [page(vec![boxed(
        1,
        vec![
            boxed(
                2,
                vec![
                    boxed(
                        3,
                        vec![
                            run("of the metal2 is", 13),
                            located(6, 0, vec![run("4.9", 16)]),
                            boxed(
                                4,
                                vec![
                                    // A part of the note: a box of the note's
                                    // own source, drawn once, with it.
                                    boxed(4, vec![run("2", 14)]),
                                    boxed(5, vec![run("The resistivity.", 15)]),
                                ],
                            ),
                        ],
                    ),
                    boxed(
                        7,
                        vec![boxed(7, vec![boxed(8, vec![run("(a) Show that.", 18)])])],
                    ),
                ],
            ),
            boxed(9, vec![boxed(10, vec![run("5 Progressive waves.", 20)])]),
        ],
    )])];
    let document = document(&pages, &structure);
    let (tree, _) = tagged(&document);
    // The note keeps its place before the formula, as in the source.
    let (note, formula) = (tree.find("Note"), tree.find("Formula"));
    assert!(
        note.is_some() && formula.is_some() && note < formula,
        "{tree}"
    );
    let mut body = Vec::new();
    let mut notes = Vec::new();
    let rendered = render_with(&document, true, &mut |tree: &TagTree, _| {
        mcids(&tree.children, "P", false, &mut body);
        mcids(&tree.children, "Note", false, &mut notes);
    });
    assert!(rendered.result.is_ok(), "{:?}", rendered.result.err());
    let body: Vec<i32> = body.into_iter().filter(|id| !notes.contains(id)).collect();
    // The note's part and its paragraph, both drawn.
    assert!(notes.len() >= 2 && body.len() >= 3, "{body:?} {notes:?}");
    let last_body = body.iter().max().unwrap();
    assert!(
        notes.iter().all(|n| n > last_body),
        "body {body:?}, notes {notes:?}"
    );
}

/// The navigation of the link tests below: destinations `a` and `b` at
/// node 2, and a link of source 30 to each, with the texts given.
fn two_links(texts: [&str; 2]) -> Navigation {
    let at = Location {
        source: SourceRef(2),
        instance: 0,
    };
    Navigation {
        destinations: ["a", "b"]
            .into_iter()
            .map(|name| Destination {
                name: name.into(),
                location: at,
            })
            .collect(),
        links: ["a", "b"]
            .into_iter()
            .zip(texts)
            .map(|(name, text)| Link {
                source: SourceRef(30),
                target: Some(LinkTarget::Destination(name.into())),
                text: text.into(),
                instances: Vec::new(),
            })
            .collect(),
        page_labels: Vec::new(),
        transitions: Vec::new(),
        groups: Vec::new(),
    }
}

/// A box whose items one page draws twice, sharing their buffer (as a
/// cloned fragment does): each drawing of its run is its own link, in
/// order (#308 review).
#[test]
fn a_shared_box_drawn_twice_gives_each_drawing_its_own_link() {
    let structure = tag(Role::Document, 1, vec![tag(Role::Paragraph, 2, vec![])]);
    let FragmentItem::Group(shared) = boxed(2, vec![run("see", 30)]) else {
        unreachable!()
    };
    let mut body = Fragment::new(Size::new(Abs::pt(300.0), Abs::pt(100.0))).with_location(at(1));
    body.push(
        Point::new(Abs::zero(), Abs::pt(10.0)),
        FragmentItem::Group(shared.clone()),
    );
    body.push(
        Point::new(Abs::zero(), Abs::pt(60.0)),
        FragmentItem::Group(shared),
    );
    let pages = [page(vec![FragmentItem::Group(body)])];
    let navigation = two_links(["see", "see"]);
    let document = Document {
        navigation: &navigation,
        ..document(&pages, &structure)
    };
    let written = write(&document).unwrap();
    let mut found = annotations(&text(&written.bytes));
    found.sort_by(|a, b| b.1.total_cmp(&a.1));
    let order: Vec<&str> = found.iter().map(|(d, _)| d.as_str()).collect();
    assert_eq!(order, ["a", "b"]);
}

/// A Polish line that repeats the explicit hyphen it was broken at, after
/// a line that anchors a footnote: the repeated hyphen counts no bytes of
/// its link, whose last glyph stays in it, as when no note is drawn last
/// (#308 review).
#[test]
fn a_repeated_hyphen_after_a_note_keeps_its_link() {
    let note = Tag {
        foot: true,
        ..tag(Role::Note, 4, vec![tag(Role::Paragraph, 5, vec![])])
    };
    let structure = tag(Role::Document, 1, vec![tag(Role::Paragraph, 2, vec![note])]);
    // The link `ab-cd` broken after its hyphen, which the next line
    // repeats: the same bytes 2..3 of the source.
    let pages = [page(vec![boxed(
        1,
        vec![boxed(
            2,
            vec![
                run("ab-", 30),
                boxed(4, vec![boxed(5, vec![run("1 A note.", 15)])]),
                run_with("-", 30, |_| 2..3),
                run_with("cd", 30, |r| r.start + 3..r.end + 3),
                run("ef", 30),
            ],
        )],
    )])];
    let navigation = two_links(["ab-cd", "ef"]);
    let document = Document {
        navigation: &navigation,
        ..document(&pages, &structure)
    };
    let written = write(&document).unwrap();
    let found = annotations(&text(&written.bytes));
    let count = |d: &str| found.iter().filter(|(dest, _)| dest == d).count();
    // `ab-`, `-` and `cd` are link a, on three lines; `ef` link b.
    assert_eq!((count("a"), count("b")), (3, 1), "{found:?}");
}

/// The bytes of a PDF figure, with the version of its header replaced.
fn pdf_figure(version: &[u8]) -> folio_component::Image {
    let field: &[u8] = include_bytes!("../../../tests/corpus/figures/assets/field.pdf");
    let bytes = [version, &field[8..]].concat();
    folio_component::Image::new(bytes.into(), folio_component::ImageFormat::Pdf)
}

/// A page whose image (of node 5) shows `image`, in a document that
/// cannot claim PDF/UA-1 for a heading without text, and its structure.
fn figure_page(image: folio_component::Image) -> (Vec<Fragment>, Tag) {
    let figure = FragmentItem::Image(ImageBox::new(
        Size::new(Abs::pt(100.0), Abs::pt(50.0)),
        image,
        at(5),
    ));
    let structure = tag(
        Role::Document,
        1,
        vec![tag(Role::Section, 2, vec![tag(Role::Heading, 2, vec![])])],
    );
    let pages = vec![page(vec![boxed(
        1,
        vec![boxed(2, vec![boxed(2, vec![run("\u{a0}", 12)])]), figure],
    )])];
    (pages, structure)
}

/// The warnings of drawing a document's images, as the writer gives them
/// when it does not claim PDF/UA-1.
fn drawn(document: &Document<'_>) -> Vec<Warning> {
    let rendered = render(document, false, &mut || {});
    assert!(rendered.result.is_ok());
    rendered.warnings
}

/// A titled document that cannot claim PDF/UA-1 (a heading without text)
/// is written without the claim, which draws a PDF 2.0 figure by
/// converting it: the check gives the writer's warning for it, before the
/// reason not to claim PDF/UA-1 (#354).
#[test]
fn the_check_prepares_figures_as_the_writer_draws_them() {
    let (pages, root) = figure_page(pdf_figure(b"%PDF-2.0"));
    let document = document(&pages, &root);
    let checked = preflight(&document);
    assert!(!checked.pdf_ua);
    let drawn = drawn(&document);
    assert_eq!(drawn.len(), 1, "{drawn:?}");
    assert!(drawn[0].message.contains("newer PDF version"), "{drawn:?}");
    assert_eq!(checked.warnings[0], drawn[0], "{:?}", checked.warnings);
    assert!(
        checked.warnings[1].message.contains("heading has no text"),
        "{:?}",
        checked.warnings
    );
    let written = write_checked(&document, &checked).unwrap();
    assert!(!written.pdf_ua);
    assert_eq!(written.warnings, checked.warnings);
}

/// In a document written for PDF/UA-2, which is PDF 2.0, no PDF figure is
/// of a newer version: one of PDF 2.0 is embedded, with no warning.
#[test]
fn a_figure_of_pdf_2_is_embedded_in_pdf_2() {
    let (pages, root) = figure_page(pdf_figure(b"%PDF-2.0"));
    let document = Document {
        standard: Standard::Ua2,
        ..document(&pages, &root)
    };
    let checked = preflight(&document);
    assert!(!checked.pdf_ua);
    let newer = |w: &Warning| w.message.contains("newer PDF version");
    assert!(
        !checked.warnings.iter().any(newer),
        "{:?}",
        checked.warnings
    );
    let written = write_checked(&document, &checked).unwrap();
    assert!(written.bytes.starts_with(b"%PDF-2.0"));
    assert_eq!(written.warnings, checked.warnings);
}

/// A PDF 1.x figure of such a document is embedded, as the writer does,
/// with no warning.
#[test]
fn a_figure_is_embedded_when_the_claim_fails() {
    let (pages, root) = figure_page(pdf_figure(b"%PDF-1.7"));
    let document = document(&pages, &root);
    let checked = preflight(&document);
    assert!(drawn(&document).is_empty());
    assert_eq!(checked.warnings.len(), 1, "{:?}", checked.warnings);
    assert!(checked.warnings[0].message.contains("heading has no text"));
}

/// A table and a cell, with `stray` text in the table's box outside its
/// cell when given.
fn table_with(stray: Option<&str>) -> (Vec<Fragment>, Tag) {
    let one = Span2 {
        rows: 1,
        columns: 1,
    };
    let row = Tag {
        boxless: true,
        children: vec![tag(Role::TableCell(one), 3, vec![])],
        ..Tag::new(Role::TableRow, at(2))
    };
    let structure = tag(Role::Document, 1, vec![tag(Role::Table, 2, vec![row])]);
    let mut items: Vec<FragmentItem> = stray.map(|text| run(text, 2)).into_iter().collect();
    items.push(boxed(3, vec![run("Cell", 3)]));
    (vec![page(vec![boxed(1, vec![boxed(2, items)])])], structure)
}

/// Content that the tagger can only place where PDF does not allow it,
/// here text of a table outside its cells, which would be a `P` in a
/// `Table`, is foreseen by the check: the PDF is written tagged without
/// claiming PDF/UA-1, with a warning at the table, although krilla's
/// validator does not check where elements stand (#566).
#[test]
fn misplaced_elements_do_not_claim_pdf_ua_1() {
    let (pages, structure) = table_with(None);
    let clean = document(&pages, &structure);
    assert!(preflight(&clean).pdf_ua);
    let written = write(&clean).unwrap();
    assert!(written.pdf_ua, "{:?}", written.warnings);
    assert_eq!(tagged(&clean).0, "Table\n  TR\n    TD\n      ·\n");

    let (pages, structure) = table_with(Some("Stray"));
    let stray = document(&pages, &structure);
    let checked = preflight(&stray);
    assert!(!checked.pdf_ua);
    let written = write(&stray).unwrap();
    assert!(!written.pdf_ua);
    assert_eq!(written.warnings, checked.warnings);
    assert_eq!(written.warnings.len(), 1, "{:?}", written.warnings);
    assert_eq!(written.warnings[0].source, SourceRef(2));
    assert!(
        written.warnings[0]
            .message
            .contains("cannot tag this content")
    );
    let pdf = text(&written.bytes);
    assert!(!pdf.contains("pdfuaid:part"));
    assert!(pdf.contains("/S/TD"));
}

/// A claim the check did not foresee is still not made: an element where
/// PDF does not allow it, found only while writing, writes the file again
/// without the claim.
#[test]
fn misplaced_elements_found_while_writing_drop_the_claim() {
    let (pages, structure) = table_with(Some("Stray"));
    let stray = document(&pages, &structure);
    let (clean, _) = table_with(None);
    let unforeseen = preflight(&document(&clean, &structure));
    assert!(unforeseen.pdf_ua);
    let written = write_checked(&stray, &unforeseen).unwrap();
    assert!(!written.pdf_ua);
    assert!(
        written
            .warnings
            .iter()
            .any(|w| w.message.contains("cannot tag this content"))
    );
    assert!(!text(&written.bytes).contains("pdfuaid:part"));
}

/// A region of a page marked as an artifact, as a footer or a deck's copy
/// step page is, is drawn as an artifact as a whole: its text is in no
/// structure element, and the structure is the page's without it (SPEC
/// §7.1, §10.4, §11.1, #942).
#[test]
fn an_artifact_region_of_a_page_is_an_artifact() {
    let plain = [one_page()];
    let mut pages = [one_page()];
    let FragmentItem::Group(mut footer) = boxed(1, vec![run("Page 1", 1)]) else {
        unreachable!()
    };
    footer.artifact = true;
    pages[0].push(
        Point::new(Abs::pt(50.0), Abs::pt(560.0)),
        FragmentItem::Group(footer),
    );
    let structure = structure();
    let written = write(&document(&pages, &structure)).unwrap();
    assert!(written.pdf_ua, "{:?}", written.warnings);
    assert_eq!(
        tagged(&document(&pages, &structure)),
        tagged(&document(&plain, &structure))
    );
    let artifacts = |pdf: &str| pdf.matches("/Artifact<</Type/Layout>>BDC").count();
    let before = text(&write(&document(&plain, &structure)).unwrap().bytes);
    assert_eq!(artifacts(&text(&written.bytes)), artifacts(&before) + 1);
}

/// `document` for PDF/UA-2.
fn document_ua_2<'a>(pages: &'a [Fragment], structure: &'a Tag) -> Document<'a> {
    Document {
        standard: Standard::Ua2,
        ..document(pages, structure)
    }
}

/// A destination at a box that shows no content, such as one with only a
/// border, leads to the first content of its page, not of the document.
#[test]
fn a_destination_without_content_leads_to_its_page() {
    let paragraph = |source| tag(Role::Paragraph, source, vec![]);
    let structure = tag(
        Role::Document,
        1,
        vec![paragraph(3), paragraph(2), paragraph(4)],
    );
    let pages = [
        page(vec![boxed(1, vec![boxed(3, vec![run("First", 3)])])]),
        page(vec![boxed(
            1,
            vec![boxed(2, vec![]), boxed(4, vec![run("After", 4)])],
        )]),
    ];
    let navigation = navigation(vec![]);
    let document = Document {
        navigation: &navigation,
        ..document_ua_2(&pages, &structure)
    };
    let written = write(&document).unwrap();
    assert!(written.pdf_ua, "{:?}", written.warnings);
    let pdf = text(&written.bytes);
    // The number of the object that `key` names in the object with `with`.
    let named = |with: &str, key: &str| -> String {
        let object = pdf.split("endobj").find(|o| o.contains(with)).unwrap();
        let (_, rest) = object.split_once(key).unwrap();
        rest.split(' ').next().unwrap().to_string()
    };
    let element = named("/SD[", "/SD[");
    assert_eq!(
        named(&format!("\n{element} 0 obj"), "/Pg "),
        named("/SD[", "/D[")
    );
}

/// PDF/UA-2 is PDF 2.0 (D-162-1): the claim names its part and revision,
/// the structure is in the namespace of PDF 2.0, and a bookmark leads to
/// its heading's element.
#[test]
fn writes_pdf_ua_2() {
    let pages = [one_page()];
    let structure = structure();
    let written = write(&document_ua_2(&pages, &structure)).unwrap();
    assert!(written.warnings.is_empty(), "{:?}", written.warnings);
    assert!(written.pdf_ua);
    let pdf = text(&written.bytes);
    assert!(pdf.starts_with("%PDF-2.0"));
    assert!(pdf.contains("<pdfuaid:part>2</pdfuaid:part>"), "{pdf}");
    assert!(pdf.contains("<pdfuaid:rev>2024</pdfuaid:rev>"), "{pdf}");
    assert!(pdf.contains("/NS(http://iso.org/pdf2/ssn)"));
    // Forces and Friction, each at its heading.
    assert_eq!(pdf.matches("/SD ").count(), 2, "{pdf}");
    assert!(!pdf.contains("http://www.w3.org/1998/Math/MathML"));
}

/// A paragraph with the formula `x = 2`, as math layout draws it, and its
/// MathML.
fn formula() -> (Vec<Fragment>, Tag) {
    let atom = |text: &str, source: u64| folio_math::Atom {
        text: text.into(),
        class: folio_math::MathClass::Normal,
        span: folio_syntax::Span::from_raw(source.try_into().unwrap()),
    };
    let row = folio_math::Row::new([
        folio_math::Node::Ident(atom("x", 14)),
        folio_math::Node::Symbol(folio_math::Atom {
            class: folio_math::MathClass::Relation,
            ..atom("=", 15)
        }),
        folio_math::Node::Number(atom("2", 16)),
    ]);
    let math = folio_math::Formula::row(row, folio_syntax::Span::detached())
        .mathml(
            &folio_math::NumberFormat::POINT,
            folio_math::layout::VectorStyle::BoldUpright,
            false,
        )
        .unwrap();
    let formula = Tag {
        text: Some("x = 2".into()),
        math: Some(Arc::new(math)),
        ..Tag::new(Role::Formula, at(4))
    };
    let structure = tag(
        Role::Document,
        1,
        vec![tag(Role::Paragraph, 3, vec![formula])],
    );
    let drawn = boxed(4, vec![run("x", 14), run("=", 15), run("2", 16)]);
    let pages = vec![page(vec![boxed(
        1,
        vec![boxed(3, vec![run("Here", 13), drawn])],
    )])];
    (pages, structure)
}

/// For PDF/UA-2 a formula is its MathML: an element per element of it, a
/// token with the glyphs drawn for it, and the whole as a file associated
/// with the `Formula`, which has no alternate description, as readers
/// would read that instead (D-162-3). For PDF/UA-1 it has the description
/// alone.
#[test]
fn formulas_are_mathml_in_pdf_ua_2() {
    let (pages, structure) = formula();
    let document = document_ua_2(&pages, &structure);
    let mut tree = String::new();
    let rendered = render_with(&document, true, &mut |found: &TagTree, _| {
        fn walk(nodes: &[Node], depth: usize, out: &mut String) {
            for node in nodes {
                let indent = "  ".repeat(depth);
                match node {
                    Node::Leaf(_) => writeln!(out, "{indent}·").unwrap(),
                    Node::Group(group) => {
                        writeln!(
                            out,
                            "{indent}{} {:?} {:?}",
                            name(&group.tag),
                            group.tag.alt_text(),
                            group.tag.actual_text()
                        )
                        .unwrap();
                        walk(&group.children, depth + 1, out);
                    }
                }
            }
        }
        walk(&found.children, 0, &mut tree);
    });
    assert!(rendered.result.is_ok(), "{:?}", rendered.result.err());
    assert_eq!(
        tree,
        "P None None\n  \u{b7}\n  Formula None None\n    MathML None None\n      \
         MathML None Some(\"x\")\n        \u{b7}\n      \
         MathML None Some(\"=\")\n        \u{b7}\n      \
         MathML None Some(\"2\")\n        \u{b7}\n"
    );

    let written = write(&document).unwrap();
    assert!(written.pdf_ua, "{:?}", written.warnings);
    let pdf = text(&written.bytes);
    assert!(pdf.contains("/NS(http://www.w3.org/1998/Math/MathML)"));
    assert!(pdf.contains("/AFRelationship/Supplement"));
    assert!(pdf.contains("application#2Fmathml+xml"), "{pdf}");
    assert!(!pdf.contains("/Alt(x = 2)"));
    // The leak check reads the MathML as it does the page (SPEC §6.4).
    let extracted = extract_text(&written.bytes).unwrap();
    assert!(
        extracted
            .strings
            .iter()
            .any(|s| s.split_whitespace().eq(["x", "=", "2"])),
        "{:?}",
        extracted.strings
    );

    let ua_1 = text(&write(&tests::document(&pages, &structure)).unwrap().bytes);
    assert!(ua_1.contains("/Alt(x = 2)"));
    assert!(!ua_1.contains("MathML") && !ua_1.contains("/AF"));
}

/// A group with a caption is an element of its own in PDF 2.0, where a
/// `Div` counts as what it holds and a caption is first or last.
#[test]
fn a_captioned_group_is_a_section_of_its_own() {
    let figure = |role| {
        tag(
            Role::Document,
            1,
            vec![
                tag(Role::Paragraph, 2, vec![]),
                tag(
                    role,
                    3,
                    vec![
                        tag(Role::Paragraph, 4, vec![]),
                        tag(Role::Caption, 5, vec![]),
                    ],
                ),
                tag(Role::Paragraph, 6, vec![]),
            ],
        )
    };
    let pages = [page(vec![boxed(
        1,
        vec![
            boxed(2, vec![run("Before.", 12)]),
            boxed(
                3,
                vec![
                    boxed(4, vec![run("Drawn.", 14)]),
                    boxed(5, vec![run("A wave", 15)]),
                ],
            ),
            boxed(6, vec![run("After.", 16)]),
        ],
    )])];
    let captioned = figure(Role::Captioned);
    let document = document_ua_2(&pages, &captioned);
    assert_eq!(
        tagged(&document).0,
        "P\n  ·\nSection\n  P\n    ·\n  Caption\n    ·\nP\n  ·\n"
    );
    assert!(write(&document).unwrap().pdf_ua);

    // In a `Div` the caption stands between the paragraphs around it,
    // which PDF 2.0 does not allow, and the claim is not made.
    let group = figure(Role::Group);
    let written = write(&document_ua_2(&pages, &group)).unwrap();
    assert!(!written.pdf_ua);
    assert_eq!(written.warnings.len(), 1, "{:?}", written.warnings);
    assert_eq!(written.warnings[0].source, SourceRef(5));
    assert!(written.warnings[0].message.contains("PDF/UA-2"));
    assert!(!text(&written.bytes).contains("pdfuaid:part"));
    // PDF 1.7 says nothing of it.
    assert!(write(&tests::document(&pages, &group)).unwrap().pdf_ua);
}

/// What PDF/UA-2 asks for beside PDF/UA-1: a language, and no character
/// of a private use area. A document without one or with one is written
/// without the claim, with a warning that says why.
#[test]
fn falls_back_from_pdf_ua_2_with_a_reason() {
    let pages = [one_page()];
    let structure = structure();
    let refused = |document: &Document<'_>, why: &str| {
        let written = write(document).unwrap();
        assert!(!written.pdf_ua);
        assert_eq!(written.warnings, preflight(document).warnings);
        assert_eq!(written.warnings.len(), 1, "{:?}", written.warnings);
        let message = &written.warnings[0].message;
        assert!(
            message.contains("PDF/UA-2") && message.contains(why),
            "{message}"
        );
        assert!(!text(&written.bytes).contains("pdfuaid:part"));
        written.warnings[0].source
    };
    let untold = Document {
        info: Info {
            lang: None,
            ..info(Some("Forces and motion"))
        },
        ..document_ua_2(&pages, &structure)
    };
    refused(&untold, "no language");

    let FragmentItem::Text(mut item) = run("Forces \u{e000}", 1) else {
        unreachable!()
    };
    item.glyphs.make_mut().last_mut().unwrap().id = 5;
    let item = FragmentItem::Text(item);
    let private = [page(vec![boxed(1, vec![boxed(1, vec![item])])])];
    let source = refused(&document_ua_2(&private, &structure), "private use area");
    assert_eq!(source, SourceRef(1));
    assert!(write(&document(&private, &structure)).unwrap().pdf_ua);
}

/// In PDF 2.0 a footnote is an `FENote` with its type.
#[test]
fn footnotes_have_a_type_in_pdf_ua_2() {
    let note = Tag {
        foot: true,
        ..tag(Role::Note, 4, vec![tag(Role::Paragraph, 5, vec![])])
    };
    let structure = tag(Role::Document, 1, vec![tag(Role::Paragraph, 2, vec![note])]);
    let pages = [page(vec![boxed(
        1,
        vec![boxed(
            2,
            vec![
                run("A ball is kicked.1", 12),
                boxed(4, vec![boxed(5, vec![run("1 Ignore air.", 15)])]),
            ],
        )],
    )])];
    let written = write(&document_ua_2(&pages, &structure)).unwrap();
    assert!(written.pdf_ua, "{:?}", written.warnings);
    let pdf = text(&written.bytes);
    assert!(pdf.contains("/S/FENote"));
    assert!(pdf.contains("/NoteType/Footnote"));
}

/// PDF/UA-2 requires MathML for mathematics: a formula without any, as one
/// too large for it has none, keeps the document from claiming it, with a
/// warning at the formula, which has its alternate description.
#[test]
fn a_formula_without_mathml_does_not_claim_pdf_ua_2() {
    let (pages, mut structure) = formula();
    structure.children[0].children[0].math = None;
    let document = document_ua_2(&pages, &structure);
    let written = write(&document).unwrap();
    assert!(!written.pdf_ua);
    assert_eq!(written.warnings, preflight(&document).warnings);
    assert_eq!(written.warnings.len(), 1, "{:?}", written.warnings);
    assert_eq!(written.warnings[0].source, SourceRef(4));
    assert!(written.warnings[0].message.contains("MathML"));
    let pdf = text(&written.bytes);
    assert!(!pdf.contains("pdfuaid:part"));
    assert!(pdf.contains("/Alt(x = 2)"));
    assert!(write(&tests::document(&pages, &structure)).unwrap().pdf_ua);
}
