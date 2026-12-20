//! Data files saved with a UTF-8 byte order mark (SPEC §4.4): `read`,
//! `csv`, `json`, `toml`, `yaml` and components' importers leave the mark out, and the
//! errors in such a file point at the right bytes of the file on disk.

use folio::{Diagnostic, Target, World, diag};

const MANIFEST: &str = "\
[project]
entry = \"main.fol\"
edition = \"2027\"
compiler = \"0.0.0\"

[components]
citations = {}
units = {}
";

/// The UTF-8 byte order mark, as Excel's "CSV UTF-8" and some editors
/// write it.
const BOM: &[u8] = b"\xEF\xBB\xBF";

/// A world with `main.fol` and data files, each saved with a mark.
fn world(main: &str, files: &[(&str, &str)]) -> World {
    let mut world = World::builder().build(MANIFEST, None).unwrap();
    world.set_source("main.fol", main).unwrap();
    for (path, text) in files {
        world
            .set_file(path, [BOM, text.as_bytes()].concat())
            .unwrap();
    }
    world
}

fn errors(world: &World) -> Vec<Diagnostic> {
    folio::compile(world, Target::Pdf, None)
        .unwrap()
        .diagnostics
        .iter()
        .filter(|d| d.is_error())
        .cloned()
        .collect()
}

/// The plain text of the document, which fails on errors.
fn text(world: &World) -> String {
    let errors = errors(world);
    assert!(errors.is_empty(), "{}", diag::render(world, &errors, false));
    folio::evaluate(world, None)
        .unwrap()
        .expect("the document evaluates")
        .plain_text()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// The text of each paragraph of the document, which fails on errors.
fn paragraphs(world: &World) -> Vec<String> {
    let errors = errors(world);
    assert!(errors.is_empty(), "{}", diag::render(world, &errors, false));
    folio::text(world, Target::Pdf, None)
        .unwrap()
        .unwrap()
        .paragraphs
        .iter()
        .map(|p| p.shaped.text().to_string())
        .collect()
}

/// The one error of a build, with its place in the data file as bytes of
/// the file on disk.
fn error_in_file(world: &World) -> (String, std::ops::Range<usize>) {
    let errors = errors(world);
    assert_eq!(errors.len(), 1, "{}", diag::render(world, &errors, false));
    let resolved = diag::resolve_in_file(world, &errors[0]);
    let place = &resolved.related[0];
    assert_eq!(place.message, "here in the file");
    (resolved.message.to_string(), place.location.bytes.clone())
}

#[test]
fn every_reader_leaves_out_the_mark() {
    let world = world(
        "#read(\"a.txt\").len() \
         #csv(\"a.csv\").at(0).at(0).len() \
         #json(\"a.json\").x \
         #toml(\"a.toml\").x \
         #yaml(\"a.yaml\").x \
         #read(\"a.bib\", format: \"bib\").at(0).key \
         #read(\"b.json\", format: \"csl-json\").at(0).key\n",
        &[
            ("a.txt", "abc"),
            ("a.csv", "abc,d\n"),
            ("a.json", "{\"x\": 1}"),
            ("a.toml", "x = 2\n"),
            ("a.yaml", "x: 3\n"),
            (
                "a.bib",
                "@book{newton, title = {Principia}, year = {1687}}\n",
            ),
            ("b.json", "[{\"id\": \"maxwell\", \"type\": \"book\"}]"),
        ],
    );
    assert_eq!(text(&world), "3 3 1 2 3 newton maxwell");
    // So does a bibliography the document sets.
    let world = self::world(
        "Gravity #cite(<newton>).\n\n#bibliography(\"a.bib\")\n",
        &[(
            "a.bib",
            "@book{newton, title = {Principia}, year = {1687}}\n",
        )],
    );
    assert!(errors(&world).is_empty(), "{:?}", errors(&world));
}

/// What Excel's "CSV UTF-8" writes: a mark and CRLF line ends. The first
/// value is a number, and the first header cell has no mark.
#[test]
fn excel_csv_utf8() {
    let world = world(
        "#let v = csv(\"d.csv\").at(0).at(0)\n#(v == \"0.200\") #qty(v, \"m\")\n",
        &[("d.csv", "0.200,0.897\r\n0.3,1.1\r\n")],
    );
    assert_eq!(text(&world), "true");
    let world = self::world(
        "#grid(rows: csv(\"d.csv\"), header: auto)\n",
        &[("d.csv", "l,T\r\n0.200,0.897\r\n0.3,1.1\r\n")],
    );
    let paragraphs = paragraphs(&world);
    assert_eq!(paragraphs[0], "l", "{paragraphs:?}");
    assert!(
        paragraphs.iter().all(|p| !p.contains('\u{FEFF}')),
        "{paragraphs:?}"
    );
}

/// Lines and columns count in the text, as an editor shows it; byte
/// ranges count in the file, mark included.
#[test]
fn errors_point_past_the_mark() {
    // JSON: the error is at `]`, byte 8 of the text.
    let world = world("#json(\"d.json\")\n", &[("d.json", "{\"a\": 1]")]);
    let (message, bytes) = error_in_file(&world);
    assert!(message.ends_with("(line 1, column 8)"), "{message}");
    assert_eq!(bytes.start, 3 + 7, "{message}");
    // CSV: a quote in an unquoted field on the first line.
    let world = self::world("#csv(\"d.csv\")\n", &[("d.csv", "ab\"c\n")]);
    let (message, bytes) = error_in_file(&world);
    assert_eq!(message, "a quote in an unquoted field (line 1, column 3)");
    assert_eq!(bytes, 5..6);
    // TOML, on the second line.
    let world = self::world("#toml(\"d.toml\")\n", &[("d.toml", "a = 1\nb = \n")]);
    let (message, bytes) = error_in_file(&world);
    assert!(message.ends_with("(line 2, column 5)"), "{message}");
    assert_eq!(bytes.start, 3 + 10, "{message}");
    // YAML, on the first line.
    let world = self::world("#yaml(\"d.yaml\")\n", &[("d.yaml", "a: [1, 2\n")]);
    let (message, bytes) = error_in_file(&world);
    assert!(message.ends_with("(line 2, column 1)"), "{message}");
    // The end of the text, 9 bytes after the mark.
    assert_eq!(bytes, 12..12, "{message}");
    // UTF-8 that breaks off after the mark counts from the text too.
    let mut world = self::world("#read(\"d.txt\")\n", &[]);
    world
        .set_file("d.txt", [BOM, b"ab\xFF".as_slice()].concat())
        .unwrap();
    let errors = errors(&world);
    assert_eq!(errors.len(), 1);
    assert_eq!(
        errors[0].message,
        "the file is not valid UTF-8 text (line 1, column 3)"
    );
    // BibTeX, from the citations component's importer and from a
    // bibliography.
    let bad = [("d.bib", "@book{newton, title = {Principia}\n")];
    for main in [
        "#read(\"d.bib\", format: auto)\n",
        "Gravity #cite(<newton>).\n\n#bibliography(\"d.bib\")\n",
    ] {
        let world = self::world(main, &bad);
        let errors = self::errors(&world);
        let error = errors
            .iter()
            .find(|e| e.message.starts_with("cannot read `d.bib`"))
            .unwrap_or_else(|| panic!("{errors:?}"));
        let resolved = diag::resolve_in_file(&world, error);
        let bytes = &resolved.related[0].location.bytes;
        // The end of the text, 34 bytes after the mark.
        assert_eq!(*bytes, 37..37, "{}", error.message);
    }
}

/// The place in the file has the line and column its message names, counted
/// in the text after the mark, through the world and a snapshot of it; its
/// bytes count in the text for `resolve` and in the file for
/// `resolve_in_file` (#623).
#[test]
fn the_place_has_the_column_of_the_message() {
    let cases = [
        // CSV: a quote in an unquoted field, column 3, byte 2 of the text.
        ("#csv(\"d.csv\")\n", ("d.csv", "ab\"c\n"), (1, 3), 2),
        // JSON: `]` at column 8 of the first line.
        ("#json(\"d.json\")\n", ("d.json", "{\"a\": 1]"), (1, 8), 7),
        // TOML, on the second line.
        (
            "#toml(\"d.toml\")\n",
            ("d.toml", "a = 1\nb = \n"),
            (2, 5),
            10,
        ),
    ];
    for (main, file, (line, column), byte) in cases {
        let world = world(main, &[file]);
        let errors = errors(&world);
        assert_eq!(errors.len(), 1, "{}", diag::render(&world, &errors, false));
        let error = &errors[0];
        assert!(
            error
                .message
                .ends_with(&format!("(line {line}, column {column})")),
            "{}",
            error.message
        );
        let snapshot = world.snapshot();
        let files: [&dyn diag::Files; 2] = [&world, &snapshot];
        for files in files {
            let in_text = diag::resolve(files, error);
            let in_file = diag::resolve_in_file(files, error);
            for (resolved, start) in [(&in_text, byte), (&in_file, 3 + byte)] {
                let place = &resolved.related[0].location;
                assert_eq!(
                    (place.start.line, place.start.column),
                    (line, column),
                    "{}",
                    error.message
                );
                assert_eq!(place.bytes.start, start, "{}", error.message);
            }
        }
        // The excerpt shows the text, not the mark, at the same column.
        let rendered = diag::render(&world, &errors, false);
        assert!(
            rendered.contains(&format!("{}:{line}:{column}", file.0)),
            "{rendered}"
        );
        assert!(!rendered.contains('\u{FEFF}'), "{rendered}");
    }
}

/// A source read as data, saved with two marks (#673): the loader leaves
/// out the first, the source's text keeps the second, and the reader leaves
/// that one out too. The place in the file still points at what the
/// message names, not one character early, and the message's column is
/// the place's.
#[test]
fn a_source_read_as_data_with_a_second_mark() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("folio.toml"), MANIFEST).unwrap();
    std::fs::write(dir.path().join("main.fol"), "#json(\"q.fol\")\n").unwrap();
    let marks = [BOM, BOM].concat();
    std::fs::write(
        dir.path().join("q.fol"),
        [marks.as_slice(), b"{\"a\": 1]"].concat(),
    )
    .unwrap();
    let mut loader = folio::loader::Loader::new(dir.path()).unwrap();
    let mut world = loader.world(World::builder()).unwrap();
    loader.load(&mut world, &mut Vec::new()).unwrap();
    let errors = errors(&world);
    assert_eq!(errors.len(), 1, "{}", diag::render(&world, &errors, false));
    let json = &errors[0];
    // The message counts the second mark as the place does.
    assert!(
        json.message.ends_with("(line 1, column 9)"),
        "{}",
        json.message
    );
    let in_file = diag::resolve_in_file(&world, json);
    let place = &in_file.related[0].location;
    // `]` is 7 bytes into the text after both marks: byte 13 of the file.
    assert_eq!(place.bytes.start, 6 + 7, "{}", json.message);
    // The editor shows the second mark as a character of the first line.
    assert_eq!((place.start.line, place.start.column), (1, 9));
    let rendered = diag::render(&world, std::slice::from_ref(json), false);
    assert!(rendered.contains("q.fol:1:9"), "{rendered}");
}

/// A source whose text keeps its only mark, as one a world was given as
/// text has: the reader leaves the mark out, and the place and the message
/// count it as the text does (#673).
#[test]
fn a_source_read_as_data_that_keeps_its_mark() {
    let mut world = World::builder().build(MANIFEST, None).unwrap();
    world.set_source("main.fol", "#json(\"q.fol\")\n").unwrap();
    world.set_source("q.fol", "\u{FEFF}{\"a\": 1]").unwrap();
    let errors = errors(&world);
    assert_eq!(errors.len(), 1, "{}", diag::render(&world, &errors, false));
    let error = &errors[0];
    assert!(
        error.message.ends_with("(line 1, column 9)"),
        "{}",
        error.message
    );
    let resolved = diag::resolve(&world, error);
    let place = &resolved.related[0].location;
    assert_eq!(place.bytes.start, 3 + 7, "{}", error.message);
    assert_eq!((place.start.line, place.start.column), (1, 9));
}
