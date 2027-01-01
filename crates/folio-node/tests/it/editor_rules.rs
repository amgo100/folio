//! The editor's rules against the core's (#2168). Moving the caret, hits
//! and selections are written twice: in Rust, and in the TypeScript
//! packages, which answer each key without a call to the core. The test
//! asks the core a list of questions about the pages, formulas and drawings
//! of some documents, and `tests/editor-rules.mjs` asks the packages the
//! same and fails where an answer differs.
//!
//! | Rust | TypeScript |
//! | --- | --- |
//! | `folio::caret::CaretMap`, `CaretPages` | `packages/editor/src/caret.ts` |
//! | `CaretMap::math_caret`, `math_hit` | `packages/math-editor/src/caret.ts` |
//! | `folio_edit::math::Formula` | `packages/math-editor/src/navigate.ts` |
//! | `folio::graphic::Graphic` | `packages/graphic-editor/src/geometry.ts` |
//!
//! A rule added on both sides gets a question here and an answer in the
//! script. Rules that only one side has are not asked about.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;

use folio::caret::{Area, Bodies, Caret, CaretMap, CaretPages, CaretPlace, CaretRequest};
use folio::edit::math::{Formula, MathCaret};
use folio::graphic::Graphic;
use folio::span_map::Index;
use folio::{Abs, Fragment, Name, Point, Target, World};
use folio_node::graphic::graphic_json;
use folio_node::host::Host;
use folio_node::math::formula_json;
use serde_json::{Value, json};

/// The questions about one map, formula or drawing, with the core's
/// answers.
#[derive(Default)]
struct Asked(Vec<Value>);

impl Asked {
    fn ask(&mut self, question: &str, args: Value, answer: Value) {
        self.0.push(json!([question, args, answer]));
    }
}

fn at(x: f64, y: f64) -> Point {
    Point::new(Abs::pt(x), Abs::pt(y))
}

fn caret_json(caret: Option<Caret>) -> Value {
    caret.map_or(Value::Null, |c| {
        json!([c.page, c.pos.x.to_pt(), c.pos.y.to_pt(), c.height.to_pt()])
    })
}

fn areas_json(areas: &[Area]) -> Value {
    areas
        .iter()
        .map(|a| {
            json!([
                a.page,
                a.rect.origin.x.to_pt(),
                a.rect.origin.y.to_pt(),
                a.rect.size.width.to_pt(),
                a.rect.size.height.to_pt()
            ])
        })
        .collect()
}

/// Places on each page worth a click: a lattice over the whole page, and
/// the corners, edges and middles of every line and box of the map, where
/// one rule hands over to the next.
fn clicks(data: &Value, pages: &[Fragment]) -> Vec<(usize, f64, f64)> {
    let mut out = Vec::new();
    for (page, fragment) in pages.iter().enumerate() {
        let (width, height) = (fragment.size.width.to_pt(), fragment.size.height.to_pt());
        let mut y = -5.0;
        while y < height + 20.0 {
            let mut x = -5.0;
            while x < width + 30.0 {
                out.push((page, x, y));
                x += 29.3;
            }
            y += 17.7;
        }
    }
    let number = |v: &Value| v.as_f64().unwrap();
    let mut around = |page: &Value, [left, top, right, bottom]: [f64; 4]| {
        let page = usize::try_from(page.as_u64().unwrap()).unwrap();
        for y in [top, (top + bottom) / 2.0, bottom] {
            for x in [left, (left + right) / 2.0, right] {
                out.push((page, x, y));
            }
        }
    };
    let edges = |b: &Value| [0, 1, 2, 3].map(|i| number(&b[i]));
    for line in data["lines"].as_array().unwrap() {
        around(
            &line["page"],
            ["left", "top", "right", "bottom"].map(|side| number(&line[side])),
        );
        if line["cell"].is_array() {
            around(&line["page"], edges(&line["cell"]));
        }
    }
    for boxes in ["cells", "spaces"] {
        for cell in data[boxes].as_array().unwrap() {
            around(&cell["page"], edges(&cell["box"]));
        }
    }
    out
}

/// The questions about a document's caret map.
fn ask_carets(
    map: &CaretMap,
    carets: &CaretPages,
    data: &Value,
    pages: &[Fragment],
    text: &str,
) -> Asked {
    let mut asked = Asked::default();
    for (i, stop) in map.stops().iter().enumerate() {
        asked.ask("caret", json!([i]), caret_json(map.caret(i)));
        asked.ask("next", json!([i]), json!(map.next(i)));
        asked.ask("prev", json!([i]), json!(map.prev(i)));
        asked.ask("left", json!([i]), json!(map.left(i)));
        asked.ask("right", json!([i]), json!(map.right(i)));
        for x in [stop.x.to_pt(), stop.x.to_pt() + 71.3, 0.0] {
            asked.ask("up", json!([i, x]), json!(map.up(i, Abs::pt(x))));
            asked.ask("down", json!([i, x]), json!(map.down(i, Abs::pt(x))));
        }
    }
    // Past the last stop there is none.
    let past = map.len();
    for i in [past, past + 1] {
        asked.ask("next", json!([i]), json!(map.next(i)));
        asked.ask("prev", json!([i]), json!(map.prev(i)));
        asked.ask("right", json!([i]), json!(map.right(i)));
        asked.ask("caret", json!([i]), caret_json(map.caret(i)));
    }
    for offset in 0..=text.len() {
        asked.ask(
            "at",
            json!(["main.fol", offset]),
            json!(map.at("main.fol", offset)),
        );
    }
    for offset in (0..=text.len()).step_by(3) {
        let request = CaretRequest {
            at: Some(CaretPlace {
                path: "main.fol".into(),
                offset,
            }),
            ..CaretRequest::default()
        };
        let page = carets.wanted(&request).first().copied();
        asked.ask("nearPage", json!(["main.fol", offset]), json!(page));
    }
    asked.ask("at", json!(["other.fol", 0]), json!(map.at("other.fol", 0)));
    for (page, x, y) in clicks(data, pages) {
        asked.ask("hit", json!([page, x, y]), json!(map.hit(page, at(x, y))));
    }
    for start in (0..text.len()).step_by(11) {
        for length in [1, 6, 45, 700] {
            let end = (start + length).min(text.len());
            asked.ask(
                "selection",
                json!(["main.fol", start, end]),
                areas_json(&map.selection("main.fol", start..end)),
            );
        }
    }
    let whole = map.selection("main.fol", 0..text.len());
    asked.ask(
        "selection",
        json!(["main.fol", 0, text.len()]),
        areas_json(&whole),
    );
    asked
}

/// The questions about a formula: moves from every stop and from every
/// other offset of its slots, and its caret and clicks on the pages.
fn ask_formula(formula: &Formula, map: &CaretMap) -> Asked {
    let mut asked = Asked::default();
    let of =
        |c: &MathCaret| json!({"slot": {"start": c.slot.start, "end": c.slot.end}, "at": c.at});
    let mut carets = formula.stops.clone();
    for slot in &formula.slots {
        carets.extend(
            slot.range
                .clone()
                .map(|at| MathCaret::new(slot.range.clone(), at)),
        );
    }
    // In no slot of the formula.
    carets.push(MathCaret::new(0..usize::MAX >> 12, 1));
    for caret in &carets {
        for (name, answer) in [
            ("math.next", formula.next(caret)),
            ("math.prev", formula.prev(caret)),
            ("math.nextSlot", formula.next_slot(caret)),
            ("math.prevSlot", formula.prev_slot(caret)),
            ("math.exit", formula.exit(caret)),
            ("math.up", formula.up(caret)),
            ("math.down", formula.down(caret)),
        ] {
            let answer = answer.map(|c| json!([c.slot.start, c.slot.end, c.at]));
            asked.ask(name, json!([of(caret)]), json!(answer));
        }
        asked.ask(
            "math.slotOf",
            json!([of(caret)]),
            json!(formula.slot_of(caret)),
        );
    }
    let range = &formula.range;
    let mut drawn: Vec<Caret> = Vec::new();
    for offset in range.start.saturating_sub(2)..range.end + 2 {
        let caret = map.math_caret("main.fol", range.clone(), offset);
        asked.ask("math.caretAt", json!([offset]), caret_json(caret));
        drawn.extend(caret);
    }
    for caret in drawn {
        let (x, y) = (caret.pos.x.to_pt(), caret.pos.y.to_pt());
        for (dx, dy) in [(0.0, 1.0), (1.7, 4.0), (-2.3, -9.0), (40.0, 30.0)] {
            // The next page too, which shows the formula only where it is
            // made more than once.
            for page in [caret.page, caret.page + 1] {
                let hit = map.math_hit("main.fol", range.clone(), page, at(x + dx, y + dy));
                asked.ask("math.hit", json!([page, x + dx, y + dy]), json!(hit));
            }
        }
    }
    asked
}

/// The questions about a drawing: its coordinates, its grid and the part a
/// press selects.
fn ask_graphic(graphic: &Graphic) -> Asked {
    let mut asked = Asked::default();
    let pair = |p: Point| json!([p.x.to_pt(), p.y.to_pt()]);
    let [across, up] = graphic.grid;
    for i in -9..=9 {
        for part in [0.0, 0.21, 0.5, 0.77] {
            // On the grid, between two of its lines, and halfway.
            let p = [(f64::from(i) + part) * across, (f64::from(-i) + part) * up];
            asked.ask("graphic.snap", json!([p]), json!(graphic.snap(p)));
            asked.ask("graphic.toPage", json!([p]), pair(graphic.to_page(p)));
            let page = graphic.to_page(p);
            asked.ask(
                "graphic.fromPage",
                json!([pair(page)]),
                json!(graphic.from_page(page)),
            );
        }
    }
    let mut presses = Vec::new();
    let (origin, size) = (graphic.frame.origin, graphic.frame.size);
    for row in -2..=22 {
        for column in -2..=22 {
            presses.push(Point::new(
                origin.x + size.width * (f64::from(column) / 20.0),
                origin.y + size.height * (f64::from(row) / 20.0),
            ));
        }
    }
    for part in &graphic.parts {
        for p in &part.outline {
            for (dx, dy) in [(0.0, 0.0), (2.9, 0.0), (0.0, -3.1), (2.0, 2.0)] {
                presses.push(at(p.x.to_pt() + dx, p.y.to_pt() + dy));
            }
        }
        if let Some(label) = part.label_box {
            presses.push(label.origin);
            presses.push(Point::new(
                label.origin.x + label.size.width / 2.0,
                label.origin.y + label.size.height / 2.0,
            ));
        }
    }
    for p in presses {
        for tolerance in [0.0, 3.0] {
            asked.ask(
                "graphic.partAt",
                json!([pair(p), tolerance]),
                json!(graphic.part_at(p, tolerance)),
            );
        }
    }
    asked
}

/// A build of a document with what the packages are given of it and every
/// question about it.
fn document(name: &str, world: &World, variant: Option<&str>) -> Value {
    let variant = variant.map(|v| Name::new(v).unwrap());
    let variant = variant.as_ref();
    let laid = folio::pages(world, Target::Pdf, variant)
        .expect("the document lays out")
        .expect("the document has pages");
    let pages: Vec<Fragment> = laid.pages.iter().map(|p| p.fragment.clone()).collect();
    let fragments: Vec<&Fragment> = pages.iter().collect();
    let fonts = folio::fonts(world).unwrap();
    let bodies = Bodies::new(world, Target::Pdf, variant, None, false).unwrap();
    let map = CaretMap::with_bodies(world, &fragments, &fonts, &bodies);
    assert!(!map.is_empty(), "{name} shows text");
    let index = Arc::new(Index::new(world, &fragments));
    let carets = CaretPages::new(Arc::new(pages.clone()), index, fonts, bodies);
    // The map in parts, as a session asks for it: every other page first.
    // As text, since reading a number here may change its last digit.
    let part = |start: usize| {
        let request = CaretRequest {
            pages: (start..pages.len()).step_by(2).collect(),
            ..CaretRequest::default()
        };
        carets.answer(&request)
    };
    let source = world.source("main.fol").expect("the entry file");
    let text = source.text();
    let data = map.to_json();

    let mut formulas = Vec::new();
    let mut seen = BTreeSet::new();
    for (dollar, _) in text.match_indices('$') {
        if let Some(formula) = Formula::find(source.root(), dollar + 1)
            && seen.insert(formula.range.start)
        {
            let asked = ask_formula(&formula, &map).0;
            formulas.push(json!({ "formula": formula_json(&formula), "asked": asked }));
        }
    }
    let mut graphics = Vec::new();
    for (call, _) in text.match_indices("#draw(") {
        if let Some(graphic) =
            folio::graphic::graphic(world, Target::Pdf, variant, "main.fol", call + 3).unwrap()
        {
            let asked = ask_graphic(&graphic).0;
            graphics.push(json!({ "graphic": graphic_json(&graphic), "asked": asked }));
        }
    }
    json!({
        "name": name,
        "map": data,
        "parts": [part(1), part(0)],
        "asked": ask_carets(&map, &carets, &data, &pages, text).0,
        "formulas": formulas,
        "graphics": graphics,
    })
}

/// What the corpus shows too little of: text that runs right to left, a
/// formula with empty slots made more than once, matrices, empty table
/// cells, and a drawing on both sides of its origin with parts one over the
/// other.
const EXTRA: &str = "#let v = [$u$]\n\nPeace is שלום in Hebrew, and *water* is מים, office.\n\n\
    שלום מים and an efficient office שלום.\n\n\
    #for n in (1, 2, 3) [\n  Copy: $a/() + sqrt(y) + x_()^2$ ends.\n\n]\n\
    $ mat(1, 2, 3; 4, , 6; 7, 8, 9) + (a/b)/(c/d)^(e_f) - vec(v) $\n\n\
    #grid(column-tracks: (1fr, 2fr))[\n  | a |  |\n  |  | $x^2$ |\n  | long text in a cell | b |\n]\n\n\
    $c^2$ begins here, *bold*$x$ and ends with $a/b$\n\n\
    #let twice = [#grid(column-tracks: (1fr, 1fr))[\n| one | two |\n| $y$ | four |\n]]\n\
    #twice\n\nBetween the two\n\n#twice\n\n\
    #for i in (1, 2) [\nRound\n\n#grid(column-tracks: 3)[\n| #v | in | #v |\n\
    #for j in range(4) [\n| s | $t$ |  |\n]\n]\n\n]\n\n\
    #grid(column-tracks: (1fr, 1fr))[\n\
    \x20 | #cell(colspan: 2)[Wide] |\n\
    \x20 | A | #cell[Top\n\n#grid(column-tracks: (1fr, 1fr))[\n| e | f |\n|  | h |\n]\n] |\n\
    \x20 | B | C |\n  | D | E |\n  | F | G |\n  | H | I |\n  | J | K |\n  | L | M |\n]\n\n\
    #draw(unit: 1cm)[\n\
    \x20 #shape(rect((-2, -1), (3, 1.5)))\n\
    \x20 #shape(circle((0, 0), 1), label: $C$)\n\
    \x20 #path((-2, 1), (0, -1), (2, 1))\n\
    \x20 #arrow((-1.5, -1.5), (1.5, 2), label: $R$)\n\
    \x20 #label((1, -1.3))[Below]\n\
    ]\n";

fn extra() -> Host {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                    compiler = \"0.1.0-alpha.10\"\nlang = \"en-GB\"\nstyles = [\"main.fsty\"]\n";
    let mut host = Host::new(manifest, None).unwrap();
    // Three copies of the formula on three pages.
    host.set_source(
        "main.fsty",
        "page { page-size: (120mm, 60mm); margin-inner: 10mm; margin-outer: 10mm; }\n\
         doc { font: \"New Computer Modern\"; }\n",
    )
    .unwrap();
    host.set_source("main.fol", EXTRA).unwrap();
    let built = host.compile(None, "pdf", None).unwrap();
    assert!(!built.has_errors, "{}", built.diagnostics);
    host
}

#[test]
fn the_packages_answer_as_the_core_does() {
    if Command::new("node").arg("--version").output().is_err() {
        eprintln!("node is not on the path: the test of the editor's rules is skipped");
        return;
    }
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus");
    let mut documents = vec![document("extra", extra().world(), None)];
    for (project, variants) in [
        ("acceptance", &[Some("exam"), Some("markscheme")][..]),
        ("drawings", &[None]),
        ("maths", &[None]),
        ("multicol", &[Some("worksheet")]),
        ("tables", &[Some("results")]),
    ] {
        let host = crate::open_in_memory(&corpus.join(project));
        for variant in variants {
            let name = format!("{project} {}", variant.unwrap_or_default());
            documents.push(document(name.trim(), host.world(), *variant));
        }
    }
    // The documents hold what the questions are about.
    let count = |key: &str| -> usize {
        documents
            .iter()
            .map(|d| d[key].as_array().unwrap().len())
            .sum()
    };
    assert!(count("formulas") > 40, "{} formulas", count("formulas"));
    assert!(count("graphics") > 5, "{} drawings", count("graphics"));

    let dir = tempfile::tempdir().expect("a temporary directory");
    let file = dir.path().join("documents.json");
    std::fs::write(&file, serde_json::to_vec(&documents).unwrap()).unwrap();
    let output = Command::new("node")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/editor-rules.mjs"))
        .arg(&file)
        .output()
        .expect("node runs");
    assert!(
        output.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    eprintln!("{}", String::from_utf8_lossy(&output.stdout));
}
