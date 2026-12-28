//! Packages' output files (SPEC §3.4, D-1645-1): a file a package computes
//! from where the elements it names stand on a PDF build's pages, written
//! beside the PDF where a variant asks for it, as the marking file of
//! the corpus project `marking` is.

use std::path::{Path, PathBuf};

use folio::{Compiled, Name, Target, World};

/// The corpus project `marking`.
fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/marking")
}

const FILES: &[&str] = &[
    "main.fol",
    "packages/school-scan/folio-package.toml",
    "packages/school-scan/lib.fol",
    "styles/paper.fsty",
];

/// The corpus project in memory, without its lockfile, with `files`
/// replacing its files or adding to them and `manifest` its manifest if
/// given.
fn world_with(manifest: Option<&str>, files: &[(&str, &str)]) -> World {
    let read = |path: &str| std::fs::read_to_string(dir().join(path)).unwrap();
    let manifest = manifest.map_or_else(|| read("folio.toml"), str::to_owned);
    let mut world = World::builder().build(&manifest, None).unwrap();
    for path in FILES {
        let text = files
            .iter()
            .find(|(p, _)| p == path)
            .map_or_else(|| read(path), |(_, t)| (*t).to_owned());
        if path.ends_with(".toml") {
            world.set_file(path, text.into_bytes()).unwrap();
        } else {
            world.set_source(path, &text).unwrap();
        }
    }
    for (path, text) in files {
        if !FILES.contains(path) {
            world.set_source(path, text).unwrap();
        }
    }
    world
}

fn compile(world: &World, variant: &str) -> Compiled {
    folio::compile(world, Target::Pdf, Some(&Name::new(variant).unwrap())).unwrap()
}

/// The errors of a build, and their hints, but for the pins that a world
/// without a lockfile cannot have.
fn errors(compiled: &Compiled) -> Vec<String> {
    compiled
        .diagnostics
        .iter()
        .filter(|d| d.is_error() && d.code.as_deref() != Some("package-pin"))
        .map(|d| {
            let mut text = d.message.to_string();
            for hint in &d.hints {
                text.push_str(" | ");
                text.push_str(hint);
            }
            text
        })
        .collect()
}

fn marking(compiled: &Compiled) -> serde_json::Value {
    let [file] = &compiled.packages[..] else {
        panic!("one package file: {:?}", compiled.packages);
    };
    assert_eq!(file.name, "scan.marking");
    assert_eq!(file.extension, "marking.json");
    assert_eq!(
        file.path_beside("out/main-paper.pdf"),
        "out/main-paper.marking.json"
    );
    serde_json::from_slice(&file.bytes).unwrap()
}

#[test]
fn the_marking_file_holds_the_regions_of_the_paper() {
    // The second question breaks across the pages where a break inside it
    // costs nothing.
    let sheet = std::fs::read_to_string(dir().join("styles/paper.fsty")).unwrap()
        + "\nquestion, part { break-cost: 0; }\n";
    let world = world_with(None, &[("styles/paper.fsty", &sheet)]);
    let paper = compile(&world, "paper");
    assert_eq!(errors(&paper), Vec::<String>::new());
    let json = marking(&paper);
    assert_eq!(json["format"], "school-marking");
    assert_eq!(json["pdf"], "out/main-paper.pdf");
    assert_eq!(json["variant"], "paper");
    let pages = json["pages"].as_array().unwrap();
    assert_eq!(pages.len(), 2, "{json:#}");
    assert_eq!(pages[0]["size"], serde_json::json!([595.28, 841.89]));
    // The boxes the master's backdrop reserves by name, on every page, and
    // the master's name, `none` for the default master.
    for page in pages {
        assert_eq!(page["master"], serde_json::Value::Null);
        assert_eq!(
            page["zones"],
            serde_json::json!([
                {"name": "frame", "rect": [28.35, 28.35, 538.58, 785.2]},
                {"name": "page-code", "rect": [425.2, 8.5, 141.73, 17.01]},
            ]),
            "{json:#}"
        );
    }
    let regions: Vec<&serde_json::Value> = pages
        .iter()
        .flat_map(|p| p["regions"].as_array().unwrap())
        .collect();
    let kinds: Vec<&str> = regions
        .iter()
        .map(|r| r["kind"].as_str().unwrap())
        .collect();
    assert_eq!(
        kinds,
        [
            "question", "part", "answer", "part", "answer", "question", "part", "question", "part",
            "answer"
        ]
    );
    // A part's parent is its question, an answer's its part.
    assert_eq!(regions[1]["parent"], regions[0]["id"]);
    assert_eq!(regions[2]["parent"], regions[1]["id"]);
    assert_eq!(regions[0]["label"], "q:ball");
    assert_eq!(regions[1]["number"], "(a)");
    assert_eq!(regions[1]["marks"], 2);
    // A slice of the second question is on each page.
    assert_eq!(regions[5]["slice"], serde_json::json!([1, 2]));
    assert_eq!(regions[7]["slice"], serde_json::json!([2, 2]));
    assert_eq!(regions[5]["id"], regions[7]["id"]);
    // Each region lies inside its parent.
    let rect = |r: &serde_json::Value| -> Vec<f64> {
        r["rect"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_f64().unwrap())
            .collect()
    };
    let (part, answer) = (rect(regions[1]), rect(regions[2]));
    assert!(
        answer[0] >= part[0] && answer[1] >= part[1],
        "{part:?} {answer:?}"
    );
    assert!(answer[0] + answer[2] <= part[0] + part[2] + 0.01);
    assert!(answer[1] + answer[3] <= part[1] + part[3] + 0.01);
    // The same build writes the same bytes.
    assert_eq!(compile(&world, "paper").packages, paper.packages);
}

#[test]
fn only_a_variant_that_asks_writes_the_file() {
    let world = world_with(None, &[]);
    let scheme = compile(&world, "markscheme");
    assert_eq!(errors(&scheme), Vec::<String>::new());
    assert!(scheme.packages.is_empty());
}

#[test]
fn an_output_no_package_declares_is_an_error() {
    let manifest = std::fs::read_to_string(dir().join("folio.toml"))
        .unwrap()
        .replace("\"scan.marking\"", "\"scan.marks\"");
    let world = world_with(Some(&manifest), &[]);
    let paper = compile(&world, "paper");
    assert_eq!(
        errors(&paper),
        [
            "no package declares the output `scan.marks` | the packages' outputs are \
          `scan.marking`"
        ]
    );
    assert!(paper.packages.is_empty());
}

#[test]
fn a_value_json_cannot_hold_is_an_error_in_the_package() {
    let lib = "#let marking-file(build) = (page: 1pt)\n";
    let world = world_with(None, &[("packages/school-scan/lib.fol", lib)]);
    let paper = compile(&world, "paper");
    assert_eq!(
        errors(&paper),
        [
            "package `@school/scan`: output `scan.marking`: a length cannot be written as JSON | \
          an output of format `json` returns plain data: `none`, booleans, integers, floats, \
          strings, arrays and dictionaries"
        ]
    );
    assert!(paper.packages.is_empty());
}

#[test]
fn a_text_output_is_written_as_it_is() {
    let package = std::fs::read_to_string(dir().join("packages/school-scan/folio-package.toml"))
        .unwrap()
        .replace(
            "extension = \"marking.json\"",
            "extension = \"txt\"\nformat = \"text\"",
        );
    let lib =
        "#let marking-file(build) = build.pages.map(p => str(p.instances.len())).join(\",\")\n";
    let world = world_with(
        None,
        &[
            ("packages/school-scan/folio-package.toml", &package),
            ("packages/school-scan/lib.fol", lib),
        ],
    );
    let paper = compile(&world, "paper");
    assert_eq!(errors(&paper), Vec::<String>::new());
    let [file] = &paper.packages[..] else {
        panic!("{:?}", paper.packages);
    };
    assert_eq!(&file.bytes[..], b"5,3");
}

#[test]
fn a_file_that_holds_hidden_text_leaks() {
    // The package cannot see the answers the paper hides, but a file can
    // still hold their words, which the leak check finds.
    let lib = "#let marking-file(build) = (note: \"The force is 1.5 newtons from its rate of change \
               of momentum.\")\n";
    let world = world_with(None, &[("packages/school-scan/lib.fol", lib)]);
    let paper = compile(&world, "paper");
    let errors = errors(&paper);
    assert!(
        errors
            .iter()
            .any(|e| e.contains("does not show is in its package's output file")),
        "{errors:?}"
    );
}

#[test]
fn an_output_may_not_replace_the_build_s_own_file() {
    let package = std::fs::read_to_string(dir().join("packages/school-scan/folio-package.toml"))
        .unwrap()
        .replace("extension = \"marking.json\"", "extension = \"pdf\"");
    let world = world_with(
        None,
        &[("packages/school-scan/folio-package.toml", &package)],
    );
    let paper = compile(&world, "paper");
    assert_eq!(
        errors(&paper),
        [
            "output `scan.marking` would replace the build's own `.pdf` file | give the output \
          an extension of its own, such as `marking.json`"
        ]
    );
    assert!(paper.packages.is_empty());
}

#[test]
fn a_check_reports_what_the_build_would() {
    let manifest = std::fs::read_to_string(dir().join("folio.toml"))
        .unwrap()
        .replace("\"scan.marking\"", "\"scan.marks\"");
    let world = world_with(Some(&manifest), &[]);
    let checked = folio::check(&world, Target::Pdf, Some(&Name::new("paper").unwrap())).unwrap();
    assert!(
        checked
            .diagnostics
            .iter()
            .any(|d| d.message == "no package declares the output `scan.marks`"),
        "{:?}",
        checked.diagnostics
    );
}

/// A page of a named master is told its master's name, and the boxes that
/// master's own backdrop reserves.
#[test]
fn a_page_is_told_its_master() {
    let style = "page { backdrop: shape(rect((10mm, 10mm), (200mm, 287mm)), region: \"frame\"); }\n\
                 page.answers { backdrop: shape(rect((20mm, 20mm), (190mm, 277mm)), region: \"grid\"); }\n\
                 question { break-before: page(answers); }\n";
    let world = world_with(None, &[("styles/paper.fsty", style)]);
    let paper = compile(&world, "paper");
    assert_eq!(errors(&paper), Vec::<String>::new());
    let json = marking(&paper);
    let pages = json["pages"].as_array().unwrap();
    let masters: Vec<&serde_json::Value> = pages.iter().map(|p| &p["master"]).collect();
    assert_eq!(masters.first(), Some(&&serde_json::Value::Null), "{json:#}");
    assert_eq!(
        masters.last(),
        Some(&&serde_json::json!("answers")),
        "{json:#}"
    );
    let last = pages.last().unwrap();
    assert_eq!(last["zones"][0]["name"], "grid", "{json:#}");
}
