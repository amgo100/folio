//! The exam, a first-party package the compiler carries (#1588): its
//! lints, totals and page furniture in English and Polish, checked against
//! golden files in `tests/exam/` that were written while the package gave
//! the same outputs and diagnostics as the native component it replaced.
//! `FOLIO_BLESS=1` rewrites them.

use std::path::Path;

use folio::{Target, World};

/// A world of `main`, a paper and its mark scheme in every target.
pub(crate) fn world(lang: &str, main: &str, style: &str) -> World {
    let manifest = format!(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
         lang = \"{lang}\"\nstyles = [\"main.fsty\"]\n\n[components]\nexam = {{}}\n\n\
         [variants.exam]\ntargets = [\"pdf\", \"docx\", \"pptx\"]\n\
         [variants.markscheme]\ntargets = [\"pdf\", \"docx\", \"pptx\"]\n\n\
         [numbering-groups.paper]\nvariants = [\"exam\", \"markscheme\"]\n"
    );
    let mut world = World::builder().build(&manifest, None).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world.set_source("main.fol", main).unwrap();
    world.set_source("main.fsty", style).unwrap();
    world
}

/// Every build of `world` as text: its key, the text its output shows and
/// its diagnostics in full, with their hints and related places and where
/// each is.
pub(crate) fn full(world: &World) -> Vec<(String, Vec<String>)> {
    let snapshot = world.snapshot();
    folio::compile_all(world)
        .into_iter()
        .map(|output| {
            let key = format!(
                "{:?} {:?} {:?}",
                output.variant, output.version, output.target
            );
            let compiled = output.result.unwrap();
            let text = match (&compiled.output, output.target) {
                (Some(bytes), Target::Pdf) => folio_pdf::extract_text(bytes).map(|e| e.pages),
                (Some(bytes), _) => folio_ooxml::extract::extract_text(bytes).map(|e| e.pages),
                (None, _) => None,
            };
            let mut lines: Vec<String> = text
                .unwrap_or_default()
                .into_iter()
                .map(|page| format!("page: {page:?}"))
                .collect();
            let mut diagnostics: Vec<String> = compiled
                .diagnostics
                .iter()
                .map(|d| {
                    format!(
                        "diagnostic: {}",
                        without_file_ids(&format!("{:?}", folio::diag::resolve(&snapshot, d)))
                    )
                })
                .collect();
            diagnostics.sort();
            lines.extend(diagnostics);
            (key, lines)
        })
        .collect()
}

/// Checks `got` against the golden file `name`, or writes it with
/// `FOLIO_BLESS`.
pub(crate) fn golden(name: &str, got: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/exam")
        .join(name);
    if std::env::var_os("FOLIO_BLESS").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, got).unwrap();
        return;
    }
    let want = std::fs::read_to_string(&path)
        .unwrap_or_else(|_| panic!("{} is missing: run with FOLIO_BLESS=1", path.display()));
    assert!(
        want == got,
        "{name} differs: run with FOLIO_BLESS=1 and review the diff"
    );
}

/// Every build of `world` as the text of a golden file: each build's
/// key, then its pages' text and its diagnostics.
pub(crate) fn rendered(world: &World) -> String {
    let mut text = String::new();
    for (key, lines) in full(world) {
        text.push_str(&format!("== {key}\n"));
        for line in lines {
            text.push_str(&line);
            text.push('\n');
        }
    }
    text
}

pub(crate) const LINTED: &str = "\
#question(marks: 5)[
  A ball is thrown. Total: #exam.total-marks().
  #part(marks: 2)[Find its speed. #answer(lines: 0)[]]
  #part(marks: 1.5)[Find its height. #answer(lines: 50)[#mark(\"M1\") 2 m]]
  #part[Find its range. #answer(lines: 3)[]]
]

#question[
  #part(marks: 0.1)[A.]
  #part(marks: 0.2)[B.]
]

#question(marks: 5)[
  #part(marks: 1)[Same. #answer(lines: 2)[]]
  #part(marks: 1)[Same. #answer(lines: 2)[]]
]

#question(marks: 6)[
  #part(marks: 2)[#part(marks: 1)[Inner.] #part(marks: 1)[Inner.]]
  #part(marks: 1)[Outer.]
]

#question(marks: 3)[
  #part(marks: 1e308 * 10 - 1e308 * 10)[Not a number.]
  #part(marks: 1)[One.]
]

#question[
  #part(marks: 9223372036854775807)[Huge.]
  #part(marks: 9223372036854775807)[Huge.]
]

#question(marks: 1)[One mark. #markscheme-note[Accept either.]]

#lorem
";

pub(crate) const FURNISHED: &str = "\
page { page-size: A5; sides: two; }
page footer { content: turn-over() \" \" continuation-note(); }
";

#[test]
fn lints_totals_and_furniture_are_the_golden_ones() {
    let long = (1..40)
        .map(|n| format!("Line {n} of a long question."))
        .collect::<Vec<_>>()
        .join("\n\n");
    let main = LINTED.replace("#lorem", &format!("#question(marks: 2)[{long}]"));
    for lang in ["en", "pl"] {
        let text = rendered(&world(lang, &main, FURNISHED));
        // The lints fired.
        assert!(text.contains("exam.marks-sum"), "{text}");
        assert!(text.contains("exam.answer-lines"), "{text}");
        golden(&format!("lints-{lang}.txt"), &text);
    }
}

/// A question's total counts the nearest questions and parts inside it:
/// those inside an answer too, a part without marks of its own by its
/// parts, and not the parts of a part that has marks (#1625).
#[test]
fn a_total_counts_the_nearest_marks_inside() {
    let main = "\
#question[
  #answer[#part(marks: 0.1)[In an answer.] #part(marks: 0.2)[Also.]]
  #part[#part[#part(marks: 3)[Deep.]] #part[No marks.]]
  #part(marks: 4)[#part(marks: 1)[Not counted.] #part(marks: 3)[Nor this.]]
]

Paper: #exam.total-marks() in all.
";
    let sheet = "part { display: block; }\n";
    for (key, lines) in full(&world("en", main, sheet)) {
        let text = lines.join("\n");
        assert!(!text.contains("exam.marks-sum"), "{key}: {text}");
        if key.contains("Pdf") {
            assert!(text.contains("Paper: 7.3 in all."), "{key}: {text}");
            assert!(text.contains("Question 1: 7.3 marks"), "{key}: {text}");
        }
    }
}

/// Marks past what a float holds: the native exam's sums are infinite, which
/// a script's are never, so the package keeps them at the largest float and
/// still warns, with no error.
#[test]
fn the_package_warns_of_marks_past_the_largest_float() {
    let main = "\
#question(marks: 2)[
  #part(marks: 1e308)[One.]
  #part(marks: 1e308)[Two.]
]

#question(marks: 1)[
  #part(marks: -1e308)[One.]
  #part(marks: 1e308)[Two.]
]
";
    let all: Vec<String> = full(&world("en", main, FURNISHED))
        .into_iter()
        .flat_map(|b| b.1)
        .collect();
    assert!(all.iter().all(|d| !d.contains("error")), "{all:?}");
    assert!(
        all.iter().filter(|d| d.contains("exam.marks-sum")).count() >= 2,
        "{all:?}"
    );
}

/// A resolved diagnostic's text without the file ids, which differ between
/// worlds that read the same files in another order; paths and bytes stay.
pub(crate) fn without_file_ids(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("FileId(") {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        rest = &tail[tail.find(')').map_or(tail.len(), |end| end + 1)..];
    }
    out.push_str(rest);
    out
}

/// The exam's furniture belongs on paper: on a slide's page, in a deck,
/// neither *Turn over* nor a continuation note prints (#1638).
#[test]
fn the_exam_s_furniture_prints_nothing_on_slides() {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
        lang = \"en\"\nstyles = [\"main.fsty\"]\n\n[components]\nexam = {}\n\n\
        [variants.deck]\ntargets = [\"pdf\"]\n";
    let mut world = World::builder().build(manifest, None).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world
        .set_source(
            "main.fol",
            "#slide[One.]\n\n#slide[Two.]\n\n#slide[Three.]\n",
        )
        .unwrap();
    world
        .set_source(
            "main.fsty",
            "page footer { content: \"Foot\" turn-over() continuation-note(); }\n",
        )
        .unwrap();
    let variant = folio::Name::new("deck");
    let compiled = folio::compile(&world, Target::Pdf, variant.as_ref()).unwrap();
    let pages = folio_pdf::extract_text(compiled.output.as_ref().unwrap())
        .unwrap()
        .pages;
    assert_eq!(pages.len(), 3);
    for page in &pages {
        assert!(page.contains("Foot"), "{page}");
        assert!(!page.contains("Turn over"), "{page}");
    }
}
