//! The room inside a padded box at the edges of a page (SPEC §7.1,
//! D-1166-1): the spaces and leading that its padding or border holds stay
//! where the box starts or ends a page or a column, so that boxes of one style are alike wherever they stand.

use folio::{FragmentItem, World};
use folio_component::{Fragment, Target};

const MANIFEST: &str = "[components]\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\n\
                        edition = \"2027\"\ncompiler = \"0.0.0\"\nlang = \"en\"\n\
                        styles = [\"main.fsty\"]\n";

const SHEET: &str = "page { page-size: A5; }\n\
    doc { font: \"Source Serif 4\"; font-size: 10pt; }\n\
    paragraph { space-before: 6pt; space-after: 7pt; }\n\
    card { padding: 5pt; background: #eeeeee; }\n\
    .new { break-before: page; }\n";

/// How tall the boxes with a background of each page are, in points, top to
/// bottom.
fn boxes(sheet: &str, main: &str) -> Vec<Vec<f64>> {
    fn walk(fragment: &Fragment, out: &mut Vec<f64>) {
        for (_, item) in &fragment.items {
            match item {
                FragmentItem::Shape { shape, .. } if shape.fill.is_some() => {
                    // The crate's path types are not re-exported: read the
                    // points from their debug form (`y: 12.5pt`).
                    let path = format!("{:?}", shape.path);
                    let ys = (path.split("y: ").skip(1))
                        .map(|rest| rest[..rest.find("pt").unwrap()].parse::<f64>().unwrap());
                    let (top, foot) =
                        ys.fold((f64::MAX, f64::MIN), |(a, b), y| (a.min(y), b.max(y)));
                    out.push(foot - top);
                }
                FragmentItem::Group(group) => walk(group, out),
                _ => {}
            }
        }
    }
    let mut world = World::builder().build(MANIFEST, None).unwrap();
    let sheet = format!("{SHEET}{sheet}");
    world.set_source("main.fsty", &sheet).unwrap();
    let main = format!("#element card() {{\n  kind: block\n  body: blocks\n}}\n\n{main}");
    world.set_source("main.fol", &main).unwrap();
    let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    let page = |page: &folio::Page| {
        let mut out = Vec::new();
        walk(&page.fragment, &mut out);
        out
    };
    pages.pages.iter().map(page).collect()
}

/// Asserts that all of `boxes` are as tall as each other.
#[track_caller]
fn alike(boxes: &[Vec<f64>]) {
    let all: Vec<f64> = boxes.iter().flatten().copied().collect();
    let same = all.iter().all(|height| (height - all[0]).abs() < 0.01);
    assert!(same, "{boxes:?}");
}

const CARD: &str = "#card[A line in a box.]\n\n";

/// A box is as tall at the top and at the foot of a page, alone on one and
/// between other blocks.
#[test]
fn a_box_is_as_tall_wherever_it_stands_on_a_page() {
    let main = format!(
        "Before.\n\n{CARD}Between.\n\n{CARD}#card(class: \"new\")[At the top.]\n\nAfter.\n\n\
         #card(class: \"new\")[Alone.]\n"
    );
    let found = boxes("", &main);
    assert_eq!(found.iter().map(Vec::len).collect::<Vec<_>>(), [2, 1, 1]);
    alike(&found);
    // Its padding, the spaces around its paragraph and the line with its
    // leading.
    assert!(found[0][0] > 10.0 + 13.0 + 10.0, "{found:?}");
    // A border alone holds them too.
    let bordered = "card { padding: 0pt; border: 1pt solid #000000; }\n";
    alike(&boxes(bordered, &main));
}

/// Cards that start and end the columns of a set are as tall as those
/// inside them.
#[test]
fn a_box_is_as_tall_at_the_ends_of_a_column() {
    let sheet = ".two { columns: 2; column-fill: auto; background: none; padding: 0pt; }\n\
                 .cut { break-before: column; }\n";
    let main = format!(
        "#card(class: \"two\")[\n{CARD}{CARD}{CARD}#card(class: \"cut\")[In the second.]\n]\n\n\
         {CARD}"
    );
    let found = boxes(sheet, &main);
    assert_eq!(found[0].len(), 5, "{found:?}");
    alike(&found);
}
