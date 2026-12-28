//! The bodies of the fuzz targets for the other files a project takes from
//! elsewhere (SPEC §14.2, §14.3, #166): `data`, `font`, `package` and
//! `portable`.
//!
//! - `data`: the first byte chooses the reader ([`FORMATS`]) and the rest is
//!   a data file, which a script reads; a bibliography is cited and listed
//!   too. What cannot be read is an error of the build, never a panic.
//! - `font`: a font file of the project, set in a small document that is
//!   built to PDF and to Word with its fonts embedded, and drawn as a page
//!   image.
//! - `package`: a package's `folio-package.toml`, its entry file, its
//!   stylesheet and the document that uses it, separated by NUL bytes,
//!   checked as builds to PDF and Word.
//! - `portable`: the zip of a portable project, read, packed again to the
//!   same files and imported with every build and the leak check.
//!
//! They are registered with the other targets in [`crate::fuzz`], whose
//! tests replay their seeds and `fuzz/regressions/<target>/`.

use std::fs;

use folio::portable::{Portable, import};
use folio::{BuildMode, Target, World};
use folio_fonts::{Font, FontFile, FontOrigin};

use crate::corpus;
use crate::fuzz::STYLE_LIMITS;
use crate::golden;

/// The readers of `data`, with the call that reads the file `data`.
pub const FORMATS: &[(&str, &str)] = &[
    ("txt", "read(\"data\")"),
    ("json", "json(\"data\")"),
    ("toml", "toml(\"data\")"),
    ("csv", "csv(\"data\")"),
    ("csv-header", "csv(\"data\", header: true)"),
    ("yaml", "yaml(\"data\")"),
    ("bib", "read(\"data\", format: \"bib\")"),
    ("csl-json", "read(\"data\", format: \"csl-json\")"),
];

/// A world with the given lines after the `[project]` table's own, within
/// the limits of the style targets and in CI mode, so that no system font
/// is read.
fn world(manifest: &str) -> Result<World, Vec<folio::ProjectError>> {
    World::builder()
        .limits(STYLE_LIMITS)
        .mode(BuildMode::Ci)
        .build(
            &format!(
                "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                 styles = [\"main.fsty\"]\n{manifest}"
            ),
            None,
        )
}

/// The body of the `data` fuzz target.
pub fn data(data: &[u8]) {
    let Some((&choice, file)) = data.split_first() else {
        return;
    };
    let (name, call) = FORMATS[usize::from(choice) % FORMATS.len()];
    let mut world = world("[components]\ncitations = {}\n").expect("the manifest is valid");
    let list = match name {
        "bib" => "\n#bibliography(\"data.bib\")\n",
        "csl-json" => "\n#bibliography(\"data.json\")\n",
        _ => "",
    };
    world
        .set_source(
            "main.fol",
            &format!("#let data = {call}\n#repr(data)\n{list}"),
        )
        .expect("a source path");
    world
        .set_source("main.fsty", "")
        .expect("a stylesheet path");
    for path in ["data", "data.bib", "data.json"] {
        world.set_file(path, file.to_vec()).expect("a file path");
    }
    let _ = folio::check(&world, Target::Pdf, None);
}

/// Up to 24 letters, digits and private-use characters a face has glyphs
/// for, so that a font without Latin letters is set too.
fn sample(face: &Font) -> String {
    ('0'..'\u{f900}')
        .filter(|c| c.is_alphanumeric() || ('\u{e000}'..'\u{f900}').contains(c))
        .filter(|c| face.has_char(*c))
        .take(24)
        .collect()
}

/// The body of the `font` fuzz target.
pub fn font(data: &[u8]) {
    let file = FontFile::new(FontOrigin::Project("fonts/fuzz.ttf".into()), data.to_vec());
    let Ok(faces) = file.faces() else {
        return;
    };
    let Some(face) = faces.first() else {
        return;
    };
    let family = face.info().family.clone();
    let sample = sample(face);
    // The family is named in a stylesheet's string.
    if family.chars().any(|c| c.is_control() || "\"\\".contains(c)) {
        return;
    }
    let mut world = world("[output]\nembed-fonts = true\n").expect("the manifest is valid");
    world
        .set_source(
            "main.fsty",
            &format!(
                "page {{ page-size: (60mm, 60mm); margin-inner: 5mm; margin-outer: 5mm; }}\n\
                 doc {{ font: \"{family}\"; math-font: \"{family}\"; }}\n"
            ),
        )
        .expect("a stylesheet path");
    world
        .set_source(
            "main.fol",
            &format!(
                "The office fits $sqrt(x^2) + a/b$, AVA 0123.\n\n{sample}\n\n\
                 $ integral_0^1 (a/b) dif x $\n"
            ),
        )
        .expect("a source path");
    world.set_fonts(vec![file]);
    for target in [Target::Pdf, Target::Docx] {
        let _ = folio::compile(&world, target, None);
    }
    if let Ok(Some(pages)) = folio::pages(&world, Target::Pdf, None) {
        let _ = golden::page_images(&world, &pages);
    }
}

/// The body of the `package` fuzz target.
pub fn package(data: &[u8]) {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let mut parts = text.splitn(4, '\0');
    let manifest = parts.next().unwrap_or_default();
    let entry = parts.next().unwrap_or_default();
    let theme = parts.next().unwrap_or_default();
    let main = parts.next().unwrap_or_default();
    // The project declares the package by the name its manifest gives, and
    // its stylesheet stands where the manifest names it.
    let named = |key: &str| {
        let line = manifest.lines().find_map(|line| line.strip_prefix(key))?;
        let value = line.strip_prefix(" = \"")?.strip_suffix('"')?;
        value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "@/-._".contains(c))
            .then_some(value)
    };
    let name = named("name").unwrap_or("@school/theme");
    let Ok(mut world) = world(&format!(
        "[components]\nexam = {{}}\nplot = {{}}\n\"{name}\" = {{ path = \"school\" }}\n"
    )) else {
        return;
    };
    world.set_source("main.fol", main).expect("a source path");
    world
        .set_source("main.fsty", "")
        .expect("a stylesheet path");
    world
        .set_source("school/lib.fol", entry)
        .expect("a source path");
    let style = named("style").unwrap_or("theme.fsty");
    let _ = world.set_source(&format!("school/{style}"), theme);
    world
        .set_file("school/folio-package.toml", manifest.as_bytes().to_vec())
        .expect("a file path");
    for target in [Target::Pdf, Target::Docx] {
        let _ = folio::check(&world, target, None);
    }
}

/// The body of the `portable` fuzz target.
pub fn portable(data: &[u8]) {
    let Ok(copy) = Portable::from_zip(data) else {
        return;
    };
    let again = Portable::from_zip(&copy.to_zip()).expect("a copy's zip reads back");
    assert_eq!(copy.files(), again.files(), "a copy's zip keeps its files");
    let builder = World::builder().limits(STYLE_LIMITS).mode(BuildMode::Ci);
    let _ = import(&copy, None, builder);
}

/// The seed inputs of `data`: a small file for each reader, and the
/// corpus's bibliography.
pub fn data_seeds() -> Vec<(String, Vec<u8>)> {
    let bib = fs::read(crate::root().join("tests/corpus/citations/refs.bib"))
        .expect("the corpus has a bibliography");
    let mut out = Vec::new();
    for (i, (name, _)) in FORMATS.iter().enumerate() {
        let text: &[u8] = match *name {
            "json" => br#"{"a": [1, 2.5e3, -0, "\u00e9", null, true], "b": {"c": []}}"#,
            "toml" => b"a = 1\nb = [1.5, 2]\n[c.d]\ne = 2026-12-22\nf = \"x\"\n[[g]]\nh = true\n",
            "csv" | "csv-header" => b"t,v\n0.5,\"a \"\"b\"\"\nc\"\n1.0,2\n",
            "yaml" => b"a: &x [1, 2.5, ~, yes]\nb: *x\nc:\n  - d: |\n      text\n  - 'e'\n",
            "bib" => &bib,
            "csl-json" => {
                br#"[{"id": "a", "type": "book", "title": "T", "author": [{"family": "F", "given": "G"}], "issued": {"date-parts": [[1905]]}}]"#
            }
            _ => "Text, \u{105}.\n".as_bytes(),
        };
        let mut input = vec![u8::try_from(i).expect("few formats")];
        input.extend_from_slice(text);
        out.push((format!("{name}.bin"), input));
    }
    out
}

/// The seed inputs of `font`: the small fonts of the tests.
pub fn font_seeds() -> Vec<(String, Vec<u8>)> {
    [
        "tests/corpus/figures/fonts/FolioColour.ttf",
        "crates/folio/tests/fonts/FolioCarets.ttf",
        "crates/folio-pdf/tests/data/colr-nested.ttf",
        "crates/folio-pdf/tests/data/bitmap-large.ttf",
        "crates/folio-pdf/tests/data/colr-hostile.ttf",
        "crates/folio-math/tests/fonts/FiraMath-Regular.otf",
    ]
    .into_iter()
    .map(|path| {
        let name = path.rsplit('/').next().unwrap_or(path);
        let bytes = fs::read(crate::root().join(path))
            .unwrap_or_else(|e| panic!("cannot read {path}: {e}"));
        (name.to_string(), bytes)
    })
    .collect()
}

/// The seed inputs of `package`: the corpus's packages, with the documents
/// that use them.
pub fn package_seeds() -> Vec<(String, Vec<u8>)> {
    let root = crate::root().join("tests/corpus");
    let mut out = Vec::new();
    for (project, dir, theme) in [
        ("dynamic", "clock", "clock.fsty"),
        ("marking", "packages/school-scan", ""),
        ("packages", "house-style", "house.fsty"),
        ("scanned", "scan-paper", ""),
        ("scheme", "packages/scheme", "scheme.fsty"),
        ("timers", "school", "theme.fsty"),
    ] {
        let read = |path: &str| {
            fs::read_to_string(root.join(project).join(path))
                .unwrap_or_else(|e| panic!("{project}: cannot read {path}: {e}"))
        };
        let theme = if theme.is_empty() {
            String::new()
        } else {
            read(&format!("{dir}/{theme}"))
        };
        let parts = [
            read(&format!("{dir}/folio-package.toml")),
            read(&format!("{dir}/lib.fol")),
            theme,
            read("main.fol"),
        ];
        out.push((format!("{project}.bin"), parts.join("\0").into_bytes()));
    }
    out
}

/// The seed inputs of `portable`: small corpus projects, exported.
pub fn portable_seeds() -> Vec<(String, Vec<u8>)> {
    corpus::projects()
        .into_iter()
        .filter(|project| ["citations", "timers", "variants"].contains(&project.name.as_str()))
        .map(|project| {
            let export = folio::portable::export(&project.world(BuildMode::Ci));
            (format!("{}.zip", project.name), export.portable.to_zip())
        })
        .collect()
}
