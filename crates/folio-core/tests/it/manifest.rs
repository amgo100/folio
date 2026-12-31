//! `folio.toml` and `folio.lock`: the examples of the specification parse into
//! the model, and invalid files give errors that point at the key or value at
//! fault (SPEC §4.1).

use std::num::NonZeroU16;

use folio_core::diag::Severity;
use folio_core::project::{
    ComponentSource, FormattingMode, Lockfile, Manifest, Name, Output, ProjectError, ProjectPath,
    Target,
};
use folio_syntax::{DiagSpanKind, FileId};

fn file() -> FileId {
    FileId::from_raw(NonZeroU16::new(1).unwrap())
}

const PROJECT: &str = r#"[project]
entry = "main.fol"
edition = "2027"
compiler = "1.2.0"
"#;

/// The TOML blocks of the specification, in order.
fn spec_blocks() -> Vec<String> {
    let spec = include_str!("../../../../docs/SPEC.md");
    let mut blocks = Vec::new();
    let mut lines = spec.lines();
    while let Some(line) = lines.next() {
        if line.trim() == "```toml" {
            let block: Vec<&str> = lines.by_ref().take_while(|l| l.trim() != "```").collect();
            blocks.push(block.join("\n") + "\n");
        }
    }
    blocks
}

fn is_lockfile(block: &str) -> bool {
    block.starts_with("version =")
}

/// A manifest fragment from the specification, completed with `[project]`.
fn spec_manifest(containing: &str) -> Manifest {
    let block = spec_blocks()
        .into_iter()
        .find(|b| b.contains(containing))
        .unwrap_or_else(|| panic!("no TOML block in SPEC.md contains {containing:?}"));
    let text = if block.contains("[project]") {
        block
    } else {
        format!("{PROJECT}\n{block}")
    };
    parse(&text)
}

fn parse(text: &str) -> Manifest {
    match Manifest::parse(text, file()) {
        Ok(manifest) => manifest,
        Err(errors) => panic!("{}", render(text, &errors)),
    }
}

/// Errors as `message @ source text` lines, with hints indented.
fn render(text: &str, errors: &[ProjectError]) -> String {
    let mut out = String::new();
    for error in errors {
        let at = match error.span.get() {
            DiagSpanKind::Range { id, range } => {
                assert_eq!(id, file());
                &text[range]
            }
            other => panic!("unexpected span {other:?}"),
        };
        out.push_str(&format!("{} @ {at}\n", error.message));
        for hint in &error.hints {
            out.push_str(&format!("  hint: {hint}\n"));
        }
    }
    out
}

/// The path of a content file.
fn content(path: &str) -> ProjectPath {
    ProjectPath::content_file(path).unwrap()
}

/// The errors of an invalid manifest; `[project]` is prepended unless given.
fn errors(text: &str) -> String {
    let text = if text.contains("[project]") {
        text.to_owned()
    } else {
        format!("{PROJECT}{text}")
    };
    match Manifest::parse(&text, file()) {
        Ok(manifest) => panic!("expected errors, got {manifest:#?}"),
        Err(errors) => render(&text, &errors),
    }
}

fn lock_errors(text: &str) -> String {
    match Lockfile::parse(text, file()) {
        Ok(lock) => panic!("expected errors, got {lock:#?}"),
        Err(errors) => render(text, &errors),
    }
}

#[test]
fn every_spec_example_parses() {
    let blocks = spec_blocks();
    assert!(blocks.len() >= 5, "found only {} TOML blocks", blocks.len());
    for block in blocks {
        if is_lockfile(&block) {
            if let Err(errors) = Lockfile::parse(&block, file()) {
                panic!("{block}\n{}", render(&block, &errors));
            }
        } else if block.contains("[project]") {
            parse(&block);
        } else {
            parse(&format!("{PROJECT}\n{block}"));
        }
    }
}

#[test]
fn spec_4_1_project() {
    let m = spec_manifest("[project]");
    let p = &m.project;
    assert_eq!(p.entry.v.as_str(), "main.fol");
    assert_eq!(p.edition.v.as_str(), "2027");
    assert_eq!(p.compiler.v, semver::Version::new(1, 2, 0));
    assert_eq!(p.lang.v.as_str(), "en");
    assert_eq!(format!("{:?}", p.styles), r#"["styles/exam.fsty"]"#);
    assert_eq!(p.today, None);

    let [house] = &m.components.declared[..] else {
        panic!()
    };
    assert_eq!(house.name.v.as_str(), "@school/house");
    assert!(matches!(&house.source, ComponentSource::Path(p) if p.v.as_str() == "../house-style"));

    let names: Vec<_> = m.variants.iter().map(|v| v.name.v.as_str()).collect();
    assert_eq!(names, ["exam", "markscheme"]);
    assert_eq!(format!("{:?}", m.variants[0].targets), "[Pdf, Docx]");
    assert_eq!(
        format!("{:?}", m.variants[1].styles),
        r#"["styles/markscheme.fsty"]"#
    );
    assert_eq!(m.formatting.mode.v, FormattingMode::Local);
}

#[test]
fn spec_3_6_components() {
    let m = spec_manifest("exam = {}");
    let c = &m.components;
    assert_eq!(c.declared.len(), 2);
    let circuits = c
        .declared
        .iter()
        .find(|d| d.name.v.as_str() == "circuits")
        .unwrap();
    let ComponentSource::Version(req) = &circuits.source else {
        panic!()
    };
    assert!(req.v.matches(&semver::Version::new(0, 3, 2)));
    assert!(!req.v.matches(&semver::Version::new(0, 4, 0)));
    assert_eq!(format!("{:?}", c.first_party), r#"["exam"]"#);
    assert!(!c.is_enabled("plot"));
    assert!(c.is_enabled("exam"));
    assert!(c.is_enabled("circuits"));
    assert!(!c.is_enabled("unknown"));
}

#[test]
fn spec_5_5_strict_mode() {
    let m = spec_manifest("strict-paths");
    let f = &m.formatting;
    assert_eq!(f.mode.v, FormattingMode::Strict);
    assert_eq!(format!("{:?}", f.strict_paths), r#"["questions/**"]"#);
    assert_eq!(
        f.overrides_sheet.as_ref().unwrap().v.as_str(),
        "styles/overrides.fsty"
    );
    assert!(f.allow_overrides_sheet.v);
    assert!(!f.allow_local_packages.v);
}

#[test]
fn spec_6_1_variants_and_numbering_groups() {
    let m = spec_manifest("[numbering-groups.paper]");
    let names: Vec<_> = m.variants.iter().map(|v| v.name.v.as_str()).collect();
    assert_eq!(names, ["exam", "markscheme", "slides", "handout"]);
    let slides = m.variant("slides").unwrap();
    assert_eq!(
        slides.targets.iter().map(|t| t.v).collect::<Vec<_>>(),
        [Target::Pptx, Target::Live]
    );
    assert_eq!(
        format!("{:?}", m.variant("handout").unwrap().styles),
        r#"["styles/slides.fsty", "styles/handout.fsty"]"#
    );

    let [paper] = &m.numbering_groups[..] else {
        panic!()
    };
    assert_eq!(paper.name.v.as_str(), "paper");
    assert_eq!(format!("{:?}", paper.variants), r#"["exam", "markscheme"]"#);
    assert_eq!(
        format!("{:?}", paper.shared_counters),
        r#"["question", "part", "figure", "equation"]"#
    );
    assert_eq!(m.numbering_group("markscheme"), Some(paper));
    assert_eq!(m.numbering_group("slides"), None);
}

#[test]
fn spec_lockfile() {
    let block = spec_blocks().into_iter().find(|b| is_lockfile(b)).unwrap();
    let lock = Lockfile::parse(&block, file()).unwrap();
    let [font] = &lock.fonts[..] else { panic!() };
    assert_eq!(font.family.v, "Source Serif 4");
    assert_eq!(font.postscript_name.v, "SourceSerif4-Regular");
    let circuits = lock.component("circuits").unwrap();
    assert_eq!(circuits.version.v, semver::Version::new(0, 3, 2));
    assert!(circuits.hash.v.to_string().starts_with("sha256:e5895263"));
    assert!(lock.packages.is_empty());
    assert_eq!(lock.bindings.element("question").unwrap().as_str(), "exam");
    assert_eq!(
        lock.bindings.element("circuit").unwrap().as_str(),
        "circuits"
    );
    assert_eq!(lock.bindings.element("figure"), None);
    assert_eq!(lock.bindings.property("question"), None);
}

#[test]
fn defaults() {
    let m = parse(PROJECT);
    assert_eq!(m.project.lang.v.as_str(), "en");
    assert!(m.project.lang.span.is_detached());
    assert!(m.project.styles.is_empty());
    assert!(m.components.declared.is_empty() && m.components.first_party.is_empty());
    assert!(m.variants.is_empty() && m.numbering_groups.is_empty());
    assert_eq!(m.formatting.mode.v, FormattingMode::Local);
    assert!(m.formatting.allow_overrides_sheet.v);
    assert!(!m.formatting.allow_local_packages.v);
    assert!(m.project.versions.is_empty());
    assert_eq!(m.version_keys(), [None]);
    assert_eq!(
        m.output.path.v.as_str(),
        "out/{dir}/{stem}-{variant}-{version}.{ext}"
    );
    assert_eq!(
        m.output
            .path
            .v
            .resolve(&content("main.fol"), Some("exam"), None, "pdf"),
        "out/main-exam.pdf"
    );
}

/// `{dir}` is the entry's directory, and goes with one separator where the
/// entry is at the top of the project (D-2097-1).
#[test]
fn output_paths_with_directories() {
    let resolve = |pattern: &str, entry: &str| {
        let m = parse(&format!("{PROJECT}\n[output]\npath = \"{pattern}\"\n"));
        m.output.path.v.resolve(&content(entry), None, None, "pdf")
    };
    let lesson = "lessons/forces/slides.fol";
    let default = "out/{dir}/{stem}-{variant}-{version}.{ext}";
    assert_eq!(resolve(default, lesson), "out/lessons/forces/slides.pdf");
    assert_eq!(resolve(default, "main.fol"), "out/main.pdf");
    assert_eq!(
        resolve("{dir}/out/{stem}.{ext}", lesson),
        "lessons/forces/out/slides.pdf"
    );
    assert_eq!(
        resolve("{dir}/out/{stem}.{ext}", "main.fol"),
        "out/main.pdf"
    );
    assert_eq!(
        resolve("out/{stem}-{dir}.{ext}", "main.fol"),
        "out/main.pdf"
    );
}

/// Another content file than `project.entry` is built with every check of
/// the manifest made for it, and an output path that would mix the
/// documents' files is an error (D-2097-1).
#[test]
fn another_entry_than_the_declared_one() {
    let parse_for = |text: &str, entry: &str| {
        Manifest::parse_for(text, file(), Some(&content(entry)))
            .map(|m| {
                assert_eq!(m.project.entry.v.as_str(), entry);
                m.output_path(None, Target::Pdf).unwrap().to_string()
            })
            .map_err(|errors| render(text, &errors))
    };
    let with = |path: &str| format!("{PROJECT}\n[output]\npath = \"{path}\"\n");
    let forces = "lessons/forces/slides.fol";
    assert_eq!(
        parse_for(PROJECT, forces).unwrap(),
        "out/lessons/forces/slides.pdf"
    );
    assert_eq!(
        parse_for(&with("out/{stem}.{ext}"), forces).unwrap_err(),
        "`lessons/forces/slides.fol` and other documents of the project would write to the \
         same file @ \"out/{stem}.{ext}\"\n  hint: add `{dir}` to the path\n"
    );
    assert_eq!(
        parse_for(&with("out/{dir}.{ext}"), forces).unwrap_err(),
        "`lessons/forces/slides.fol` and other documents of the project would write to the \
         same file @ \"out/{dir}.{ext}\"\n  hint: add `{stem}` to the path\n"
    );
    // The declared entry chosen by name is no other document, and beside
    // it the name tells files of one directory apart.
    assert_eq!(
        parse_for(&with("out/exam.{ext}"), "main.fol").unwrap(),
        "out/exam.pdf"
    );
    assert_eq!(
        parse_for(&with("out/{stem}.{ext}"), "other.fol").unwrap(),
        "out/other.pdf"
    );
}

#[test]
fn output_paths_without_variants() {
    let resolve = |pattern: &str| {
        let m = parse(&format!("{PROJECT}\n[output]\npath = \"{pattern}\"\n"));
        m.output
            .path
            .v
            .resolve(&content("main.fol"), None, None, "pdf")
    };
    assert_eq!(resolve("out/{stem}-{variant}.{ext}"), "out/main.pdf");
    assert_eq!(resolve("out/{stem}_{variant}.{ext}"), "out/main.pdf");
    assert_eq!(resolve("out/{variant}/{stem}.{ext}"), "out/main.pdf");
    assert_eq!(resolve("{variant}/{stem}.{ext}"), "main.pdf");
    assert_eq!(resolve("out/{variant}-{stem}.{ext}"), "out/main.pdf");
    assert_eq!(resolve("out/{stem}.{ext}"), "out/main.pdf");
    assert_eq!(resolve("out/{stem}/{variant}.{ext}"), "out/main/main.pdf");
    assert_eq!(resolve("{variant}.{ext}"), "main.pdf");
    assert_eq!(resolve("out/{variant}.{ext}"), "out/main.pdf");

    let m = parse(&format!(
        "{PROJECT}\n[variants.exam]\ntargets = [\"pdf\", \"live\"]\n"
    ));
    let exam = Name::new("exam").unwrap();
    assert_eq!(
        m.output_path(Some(&exam), Target::Pdf).as_deref(),
        Some("out/main-exam.pdf")
    );
    assert_eq!(m.output_path(Some(&exam), Target::Live), None);
    assert_eq!(
        parse(PROJECT).output_path(None, Target::Pdf).as_deref(),
        Some("out/main.pdf")
    );
}

/// SPEC §4.1, §6.4: `project.versions` builds every variant once per
/// version, and `{version}` names their files.
#[test]
fn versions() {
    let m = parse(&format!(
        "{PROJECT}versions = [\"A\", \"B\"]\n\n[variants.exam]\ntargets = [\"pdf\"]\n"
    ));
    let names: Vec<&str> = m.project.versions.iter().map(|v| v.v.as_str()).collect();
    assert_eq!(names, ["A", "B"]);
    let (exam, b) = (Name::new("exam").unwrap(), Name::new("B").unwrap());
    assert_eq!(
        m.version_keys(),
        [Some(Name::new("A").unwrap()), Some(b.clone())]
    );
    assert_eq!(
        m.versioned_output_path(Some(&exam), Some(&b), Target::Pdf)
            .as_deref(),
        Some("out/main-exam-B.pdf")
    );
    assert_eq!(m.output_path(Some(&exam), Target::Pdf), None);
    // Without variants, the version follows the stem.
    let m = parse(&format!("{PROJECT}versions = [\"A\", \"B\"]\n"));
    assert_eq!(
        m.versioned_output_path(None, Some(&b), Target::Pdf)
            .as_deref(),
        Some("out/main-B.pdf")
    );

    let resolve = |pattern: &str, variant, version| {
        let m = parse(&format!("{PROJECT}\n[output]\npath = \"{pattern}\"\n"));
        m.output
            .path
            .v
            .resolve(&content("main.fol"), variant, version, "pdf")
    };
    let pattern = "out/{version}/{stem}-{variant}.{ext}";
    assert_eq!(
        resolve(pattern, Some("exam"), Some("B")),
        "out/B/main-exam.pdf"
    );
    assert_eq!(resolve(pattern, Some("exam"), None), "out/main-exam.pdf");
    assert_eq!(resolve(pattern, None, None), "out/main.pdf");
    assert_eq!(resolve("out/{version}.{ext}", None, None), "out/main.pdf");
    assert_eq!(
        resolve("out/{variant}-{version}.{ext}", None, Some("B")),
        "out/B.pdf"
    );

    assert_eq!(
        errors("versions = []\n"),
        "`versions` lists no version @ []\n  \
         hint: list each version, such as `versions = [\"A\", \"B\"]`, or leave the key out\n"
    );
    assert_eq!(
        errors("versions = [\"A\", \"A\", \"a\", \"1\"]\n"),
        "duplicate item in `versions` @ \"A\"\n\
         versions `A` and `a` differ only in case @ \"a\"\n  \
         hint: their output files would have the same name on some file systems\n\
         `1` is not a valid name @ \"1\"\n  \
         hint: a name starts with a letter or `_` and continues with letters, digits, `-` or `_`\n"
    );
    assert_eq!(
        errors("versions = [\"A\", \"B\"]\n\n[output]\npath = \"out/{stem}.{ext}\"\n"),
        "every version writes to the same file @ \"out/{stem}.{ext}\"\n  \
         hint: add `{version}` to the path\n"
    );
    // Names with `-` can still meet in one file.
    assert_eq!(
        errors(
            "versions = [\"x-y\", \"y\"]\n\n[variants.exam]\ntargets = [\"pdf\"]\n\n\
             [variants.exam-x]\ntargets = [\"pdf\"]\n\n\
             [output]\npath = \"out/{stem}-{variant}-{version}.{ext}\"\n"
        ),
        "two outputs would be written to `out/main-exam-x-y.pdf` @ \
         \"out/{stem}-{variant}-{version}.{ext}\"\n  \
         hint: rename a variant or version, or separate them in the path with `/`\n"
    );
    assert_eq!(
        errors(
            "versions = [\"x-y\", \"y\"]\n\n[variants.exam]\ntargets = [\"pdf\"]\n\n\
             [variants.exam-x]\ntargets = [\"pdf\"]\n"
        ),
        "two outputs would be written to `out/main-exam-x-y.pdf` @ \"y\"\n  \
         hint: rename a variant or version, or set `[output] path`\n"
    );
    // An `[output]` table without a path keeps the default, and its check.
    assert!(
        errors(
            "versions = [\"x-y\", \"y\"]\n\n[variants.exam]\ntargets = [\"pdf\"]\n\n\
             [variants.exam-x]\ntargets = [\"pdf\"]\n\n[output]\n"
        )
        .starts_with("two outputs would be written to `out/main-exam-x-y.pdf`")
    );
    // Only the versions write files, never the paper in source order.
    let m = parse(&format!("{PROJECT}versions = [\"A\"]\n"));
    assert_eq!(m.output_path(None, Target::Pdf), None);
    // One version needs no `{version}`.
    parse(&format!(
        "{PROJECT}versions = [\"A\"]\n\n[output]\npath = \"out/{{stem}}.{{ext}}\"\n"
    ));
}

#[test]
fn spans_point_into_the_file() {
    let text = format!("{PROJECT}lang = \"pl\"\n");
    let m = parse(&text);
    let DiagSpanKind::Range { range, .. } = m.project.lang.span.get() else {
        panic!()
    };
    assert_eq!(&text[range], "\"pl\"");
}

#[test]
fn today_and_output() {
    let m = parse(&format!(
        "{PROJECT}today = 2026-11-24\n\n[variants.exam]\ntargets = [\"pdf\"]\n\n\
         [output]\npath = \"./build//{{stem}}.{{ext}}\"\n"
    ));
    assert_eq!(m.project.today.unwrap().v.to_string(), "2026-11-24");
    assert_eq!(m.output.path.v.as_str(), "build/{stem}.{ext}");
    assert_eq!(
        m.output
            .path
            .v
            .resolve(&content("main.fol"), Some("exam"), None, "pdf"),
        "build/main.pdf"
    );
}

#[test]
fn review_edge_cases() {
    // Braces in a substituted value are not placeholders.
    let m = parse(&PROJECT.replace("main.fol", "{variant}.fol"));
    let entry = &m.project.entry.v;
    assert_eq!(
        m.output.path.v.resolve(entry, Some("exam"), None, "pdf"),
        "out/{variant}-exam.pdf"
    );
    // A colon is not a drive letter unless a separator or the end follows.
    assert_eq!(
        parse(&format!("{PROJECT}styles = [\"a:b.fsty\"]\n"))
            .project
            .styles
            .len(),
        1
    );
    assert!(errors("styles = [\"C:/x.fsty\"]\n").contains("absolute path"));
    assert_eq!(
        errors("\n[components]\ndisabel = [\"plot\"]\n"),
        "`disabel` must be a table, not an array @ [\"plot\"]\n"
    );
    assert_eq!(
        errors("\n[formatting]\nmode = \"strcit\"\nstrict-paths = [\"q/**\"]\n"),
        "unknown formatting mode `strcit` @ \"strcit\"\n  hint: the modes are `local` and `strict`\n"
    );
}

#[test]
fn unknown_keys() {
    assert_eq!(
        errors("[projcet]\nentry = \"main.fol\"\n"),
        "unknown key `projcet` in the top level @ projcet\n  hint: did you mean `project`?\n"
    );
    assert_eq!(
        errors("[project]\nentyr = \"main.fol\"\nedition = \"2027\"\ncompiler = \"1.2.0\"\n"),
        "missing key `entry` in `[project]` @ [project]\n\
         unknown key `entyr` in `[project]` @ entyr\n  hint: did you mean `entry`?\n"
    );
    assert_eq!(
        errors("colour = \"red\"\n"),
        "unknown key `colour` in `[project]` @ colour\n  hint: expected `entry`, `edition`, \
         `compiler`, `lang`, `styles`, `today` or `versions`\n"
    );
    assert_eq!(
        errors("\n[variants.exam]\ntargets = [\"pdf\"]\nstyle = [\"a.fsty\"]\n"),
        "unknown key `style` in `[variants.exam]` @ style\n  hint: did you mean `styles`?\n"
    );
    assert_eq!(
        errors("\n[components]\nc = { path = \"../c\", rev = \"1\" }\n"),
        "unknown key `rev` in component `c` @ rev\n  hint: expected `path` or `version`\n"
    );
}

#[test]
fn missing_project() {
    assert_eq!(
        errors("[project]\n").lines().collect::<Vec<_>>(),
        [
            "missing key `entry` in `[project]` @ [project]",
            "missing key `edition` in `[project]` @ [project]",
            "missing key `compiler` in `[project]` @ [project]",
        ]
    );
    let text = "[variants.exam]\ntargets = [\"pdf\"]\n";
    let errors = Manifest::parse(text, file()).unwrap_err();
    assert_eq!(errors[0].message, "missing table `[project]`");
}

#[test]
fn invalid_project_values() {
    let project = |body: &str| errors(&format!("[project]\n{body}"));
    assert_eq!(
        project("entry = \"main.fol\"\nedition = 2027\ncompiler = \"1.2.0\"\n"),
        "`edition` must be a string, not an integer @ 2027\n  hint: write it in quotes: `\"2027\"`\n"
    );
    assert_eq!(
        project("entry = \"main.fol\"\nedition = \"2031\"\ncompiler = \"1.2.0\"\n"),
        "unknown edition `2031` @ \"2031\"\n  hint: this compiler supports the editions `2027`\n  \
         hint: a newer edition needs a newer compiler\n"
    );
    assert_eq!(
        project("entry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"1.2\"\n"),
        "`1.2` is not a compiler version @ \"1.2\"\n  hint: pin an exact version, such as `1.2.0`\n"
    );
    assert_eq!(
        project("entry = \"../main.fol\"\nedition = \"2027\"\ncompiler = \"1.2.0\"\n"),
        "`../main.fol` leaves the project @ \"../main.fol\"\n  \
         hint: Folio reads files only inside the project directory\n"
    );
    assert_eq!(
        project("entry = \"main.typ\"\nedition = \"2027\"\ncompiler = \"1.2.0\"\n"),
        "`main.typ` is not a content file @ \"main.typ\"\n  \
         hint: a content file has the extension `.fol`\n"
    );
    assert_eq!(
        errors("lang = \"english\"\n"),
        "`english` is not a language tag @ \"english\"\n  \
         hint: write a language tag such as `en`, `pl` or `en-GB`\n"
    );
    assert_eq!(
        errors("styles = [\"a.fsty\", \"styles\\\\b.fsty\", \"./a.fsty\"]\n"),
        "`styles\\b.fsty` contains `\\` @ \"styles\\\\b.fsty\"\n  \
         hint: separate directories with `/`: `styles/b.fsty`\n\
         duplicate item in `styles` @ \"./a.fsty\"\n"
    );
    assert_eq!(
        errors("today = \"2026-11-24\"\n"),
        "`today` must be a date such as `2026-11-24`, not a string @ \"2026-11-24\"\n  \
         hint: write the date without quotes\n"
    );
    assert_eq!(
        errors("today = 2026-11-24T08:00:00\n"),
        "`today` must be a date such as `2026-11-24`, without a time, not a date or time \
         @ 2026-11-24T08:00:00\n"
    );
}

#[test]
fn invalid_variants() {
    assert_eq!(
        errors("\n[variants.exam]\ntargets = [\"pdf\", \"html\"]\n"),
        "unknown target `html` @ \"html\"\n  hint: the targets are `pdf`, `docx`, `pptx` or `live`\n"
    );
    assert_eq!(
        errors("\n[variants.exam]\ntargets = []\n"),
        "variant `exam` has no targets @ []\n  \
         hint: list at least one of `pdf`, `docx`, `pptx` and `live`\n"
    );
    assert_eq!(
        errors("\n[variants.exam]\nstyles = [\"a.fsty\"]\n"),
        "missing key `targets` in `[variants.exam]` @ [variants.exam]\n"
    );
    assert_eq!(
        errors("\n[variants.\"mark scheme\"]\ntargets = [\"pdf\"]\n"),
        "`mark scheme` is not a valid name @ \"mark scheme\"\n  hint: a name starts with a \
         letter or `_` and continues with letters, digits, `-` or `_`\n"
    );
    assert_eq!(
        errors("\n[variants]\nexam = \"pdf\"\n"),
        "`exam` must be a table, not a string @ \"pdf\"\n"
    );
}

const TWO_VARIANTS: &str = "\n[variants.exam]\ntargets = [\"pdf\"]\n\n\
                            [variants.markscheme]\ntargets = [\"pdf\"]\n";

#[test]
fn invalid_numbering_groups() {
    assert_eq!(
        errors(&format!(
            "{TWO_VARIANTS}\n[numbering-groups.paper]\nvariants = [\"exam\", \"marksheme\"]\n"
        )),
        "no variant `marksheme` is declared @ \"marksheme\"\n  hint: did you mean `markscheme`?\n"
    );
    assert_eq!(
        errors(&format!(
            "{TWO_VARIANTS}\n[numbering-groups.a]\nvariants = [\"exam\", \"markscheme\"]\n\n\
             [numbering-groups.b]\nvariants = [\"exam\"]\n"
        )),
        "variant `exam` is already in numbering group `a` @ \"exam\"\n  \
         hint: a variant belongs to at most one numbering group\n"
    );
    assert_eq!(
        errors(&format!(
            "{TWO_VARIANTS}\n[numbering-groups.paper]\nvariants = [\"exam\"]\n\
             shared-counters = [\"exam.question\", \"a.b.c\"]\n"
        )),
        "`a.b.c` is not a valid name @ \"a.b.c\"\n  hint: write a name such as `question`, or \
         qualify it with its component: `exam.question`\n"
    );
    assert_eq!(
        errors("\n[numbering-groups.paper]\nvariants = []\n"),
        "numbering group `paper` has no variants @ []\n"
    );
}

#[test]
fn invalid_components() {
    assert_eq!(
        errors("\n[components]\nexam = { version = \"1\" }\n"),
        "`exam` is a first-party component, pinned with the compiler, so it has no `path` or \
         `version` @ { version = \"1\" }\n  hint: declare it as `exam = {}`\n"
    );
    assert_eq!(
        errors("\n[components]\nexam = true\n"),
        "`exam` must be a table, not a boolean @ true\n  \
         hint: a first-party component is declared without a source: `exam = {}`\n"
    );
    assert_eq!(
        errors("\n[components]\ndisable = [\"plot\"]\n"),
        "`disable` is not needed: a project uses only the components it declares @ disable\n  \
         hint: remove `disable`, and declare each first-party component the project uses, such \
         as `exam = {}`; they are `exam`, `multicol`, `plot`, `inputs`, `physics`, `citations`, `draw3d`, `media` or `units`\n"
    );
    assert_eq!(
        errors("\n[components]\nc = { path = \"../c\", version = \"1\" }\n"),
        "component `c` has both `path` and `version` @ { path = \"../c\", version = \"1\" }\n  \
         hint: a component comes either from a directory or from a published version\n"
    );
    assert_eq!(
        errors("\n[components]\nc = {}\n"),
        "component `c` needs `path` or `version` @ {}\n  hint: write `c = { path = \"../c\" }` \
         or `c = { version = \"1.0\" }`\n"
    );
    assert_eq!(
        errors("\n[components]\nc = { version = \"latest\" }\n"),
        "`latest` is not a version requirement @ \"latest\"\n  \
         hint: write a version such as `0.3` or `1.2.0`\n"
    );
    assert_eq!(
        errors("\n[components]\n\"school/house\" = { path = \"/srv/house\" }\n"),
        "`school/house` is not a valid component name @ \"school/house\"\n  hint: write a name \
         such as `circuits`, or a scoped name such as `@school/house`\n"
    );
    assert_eq!(
        errors("\n[components]\n\"@school/house\" = { path = \"/srv/house\" }\n"),
        "`/srv/house` is an absolute path @ \"/srv/house\"\n  hint: write it relative to the \
         directory that holds `folio.toml`, so the project can move\n"
    );
}

#[test]
fn invalid_formatting() {
    assert_eq!(
        errors("\n[formatting]\nmode = \"strcit\"\n"),
        "unknown formatting mode `strcit` @ \"strcit\"\n  hint: the modes are `local` and `strict`\n"
    );
    assert_eq!(
        errors("\n[formatting]\nstrict-paths = [\"questions/**\"]\n"),
        "`strict-paths` applies only in strict mode @ [\"questions/**\"]\n  \
         hint: set `mode = \"strict\"` to make these paths strict\n"
    );
    assert_eq!(
        errors("\n[formatting]\nmode = \"strict\"\nstrict-paths = [\"../shared/**\"]\n"),
        "`../shared/**` leaves the project @ \"../shared/**\"\n  \
         hint: patterns match files inside the project directory\n"
    );
    assert_eq!(
        errors("\n[formatting]\nallow-local-packages = \"yes\"\n"),
        "`allow-local-packages` must be `true` or `false`, not a string @ \"yes\"\n"
    );
    assert_eq!(
        errors("\n[formatting]\noverrides-sheet = \"styles/overrides.css\"\n"),
        "`styles/overrides.css` is not a stylesheet @ \"styles/overrides.css\"\n  \
         hint: a stylesheet has the extension `.fsty`\n"
    );
}

#[test]
fn invalid_output() {
    assert_eq!(
        errors(&format!(
            "{TWO_VARIANTS}\n[output]\npath = \"out/{{stem}}.{{ext}}\"\n"
        )),
        "every variant writes to the same file @ \"out/{stem}.{ext}\"\n  \
         hint: add `{variant}` to the path\n"
    );
    assert_eq!(
        errors(
            "\n[variants.exam]\ntargets = [\"pdf\", \"docx\", \"live\"]\n\n\
                [output]\npath = \"out/{stem}-{variant}.pdf\"\n"
        ),
        "the targets of variant `exam` write to the same file @ \"out/{stem}-{variant}.pdf\"\n  \
         hint: add `{ext}` to the path\n"
    );
    assert_eq!(
        errors("\n[output]\npath = \"out/{stme}.{ext}\"\n"),
        "unknown placeholder `{stme}` @ \"out/{stme}.{ext}\"\n  hint: did you mean `{stem}`?\n"
    );
    assert_eq!(
        errors("\n[output]\npath = \"out/{stem\"\n"),
        "unmatched brace in `out/{stem` @ \"out/{stem\"\n  \
         hint: placeholders are `{dir}`, `{stem}`, `{variant}`, `{version}` or `{ext}`\n"
    );
    assert_eq!(
        errors("\n[output]\npath = \"out/\"\n"),
        "the output path names a directory @ \"out/\"\n  \
         hint: end it with a file name, such as `out/{stem}-{variant}.{ext}`\n"
    );
    assert_eq!(
        errors("\n[output]\npath = \"../{stem}.{ext}\"\n"),
        "`../{stem}.{ext}` leaves the project @ \"../{stem}.{ext}\"\n  \
         hint: Folio reads files only inside the project directory\n  \
         hint: outputs are written inside the project directory\n"
    );
}

#[test]
fn output_that_replaces_a_project_file() {
    const HINT: &str = "  hint: an output may not replace the manifest, the lockfile, a content \
                        file, a stylesheet, a hidden file, a file in the font directory or a \
                        file of a component\n";
    let output = |path: &str| errors(&format!("\n[output]\npath = \"{path}\"\n"));
    for (path, message) in [
        (
            "folio.toml",
            "the output `folio.toml` would replace the manifest",
        ),
        (
            "Folio.TOML",
            "the output `Folio.TOML` would replace the manifest",
        ),
        (
            "./folio.lock",
            "the output `folio.lock` would replace the lockfile",
        ),
        ("{stem}.fol", "the output `main.fol` is the entry file"),
        ("MAIN.fol", "the output `MAIN.fol` is the entry file"),
        ("notes.fol", "the output `notes.fol` is a content file"),
        (
            "styles/out.FSTY",
            "the output `styles/out.FSTY` is a stylesheet",
        ),
        (".git/HEAD", "the output `.git/HEAD` is a hidden path"),
        (
            "out/.{stem}.{ext}",
            "the output `out/.main.pdf` is a hidden path",
        ),
        (
            "fonts/{stem}.{ext}",
            "the output `fonts/main.pdf` is in the font directory `fonts/`",
        ),
    ] {
        assert_eq!(
            output(path),
            format!("{message} @ \"{path}\"\n{HINT}"),
            "{path}"
        );
    }

    // Every build's file is checked: here only the second variant's is
    // in the font directory.
    assert_eq!(
        errors(
            "\n[variants.exam]\ntargets = [\"pdf\"]\n\n[variants.fonts]\ntargets = [\"pdf\"]\n\n\
             [output]\npath = \"{variant}/{stem}.{ext}\"\n"
        ),
        format!(
            "the output `fonts/main.pdf` is in the font directory `fonts/` \
             @ \"{{variant}}/{{stem}}.{{ext}}\"\n{HINT}"
        )
    );

    // The path is checked as it is written to, once a placeholder that
    // brings in `..` is resolved.
    assert_eq!(
        errors(
            "[project]\nentry = \"...fol\"\nedition = \"2027\"\ncompiler = \"1.2.0\"\n\n\
             [output]\npath = \"out/{stem}/folio.toml\"\n"
        ),
        format!(
            "the output `folio.toml` would replace the manifest \
             @ \"out/{{stem}}/folio.toml\"\n{HINT}"
        )
    );

    // A component declared by a path inside the project.
    assert_eq!(
        errors(
            "\n[components]\nhouse = { path = \"./styles/house\" }\n\n\
             [output]\npath = \"styles/House/{stem}.{ext}\"\n"
        ),
        format!(
            "the output `styles/House/main.pdf` is in the component directory `styles/house/` \
             @ \"styles/House/{{stem}}.{{ext}}\"\n{HINT}"
        )
    );

    // Files that are only alike are fine.
    for path in [
        "out/folio.toml.pdf",
        "out/fonts/{stem}.{ext}",
        "out/{stem}.fol.{ext}",
        "fontsx/{stem}.{ext}",
    ] {
        let text = format!("{PROJECT}\n[output]\npath = \"{path}\"\n");
        assert!(Manifest::parse(&text, file()).is_ok(), "{path}");
    }
}

/// Keys this compiler reads but does not act on yet are warned about at
/// each key that is given, and only then (#330).
#[test]
fn keys_that_are_not_implemented_yet() {
    let warnings_for = |text: &str, variant: Option<&str>| -> String {
        let text = format!("{PROJECT}{text}");
        let manifest = Manifest::parse(&text, file()).unwrap();
        let variant = variant.map(|v| manifest.variant(v).unwrap().name.v.clone());
        let mut out = String::new();
        for d in manifest.not_implemented(variant.as_ref()) {
            let DiagSpanKind::Range { range, .. } = d.span.get() else {
                panic!("detached {d:?}")
            };
            assert_eq!(d.severity, Severity::Warning);
            out.push_str(&format!("{} @ {}\n", d.message, &text[range]));
            for hint in &d.hints {
                out.push_str(&format!("  hint: {hint}\n"));
            }
        }
        out
    };
    let warnings = |text: &str| warnings_for(text, None);
    assert_eq!(warnings(""), "");
    assert_eq!(warnings("\n[formatting]\nmode = \"local\"\n"), "");
    assert_eq!(
        warnings(
            "\n[formatting]\nmode = \"strict\"\nstrict-paths = [\"questions/**\", \"a/**\"]\n\
             allow-overrides-sheet = true\nallow-local-packages = false\n"
        ),
        ""
    );
    // Numbering groups are implemented: no build warns about them.
    let grouped = "\n[variants.exam]\ntargets = [\"pdf\"]\n\n[variants.markscheme]\n\
                   targets = [\"pdf\"]\n\n[variants.slides]\ntargets = [\"pdf\"]\n\n\
                   [numbering-groups.paper]\nvariants = [\"exam\", \"markscheme\"]\n\
                   shared-counters = [\"question\"]\n";
    assert_eq!(warnings_for(grouped, Some("slides")), "");
    assert_eq!(warnings_for(grouped, Some("markscheme")), "");
}

#[test]
fn syntax_errors_and_several_errors_at_once() {
    let text = "[project]\nentry = \nedition = \"2027\"\nedition = \"2027\"\ncompiler = \"x\"\n";
    let errors = Manifest::parse(text, file()).unwrap_err();
    let messages: Vec<_> = errors.iter().map(|e| e.message.as_str()).collect();
    assert_eq!(errors.len(), 3, "{messages:?}");
    assert!(messages[0].contains("string values must be quoted"));
    assert_eq!(messages[1], "duplicate key");
    assert_eq!(messages[2], "`x` is not a compiler version");
    // In source order.
    let starts: Vec<_> = errors
        .iter()
        .map(|e| match e.span.get() {
            DiagSpanKind::Range { range, .. } => range.start,
            _ => unreachable!(),
        })
        .collect();
    assert!(starts.is_sorted());
}

const HASH: &str = "sha256:9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";

#[test]
fn lockfile_defaults() {
    assert_eq!(
        Lockfile::parse("version = 1\n", file()).unwrap(),
        Lockfile::default()
    );
}

#[test]
fn invalid_lockfiles() {
    assert_eq!(
        lock_errors("[[font]]\nfamily = \"A\"\n"),
        "missing key `version` in the lockfile @ \n  hint: this compiler writes `version = 1`\n\
         missing key `postscript-name` in `[[font]]` @ [[font]]\n\
         missing key `hash` in `[[font]]` @ [[font]]\n"
    );
    assert_eq!(
        lock_errors("version = 2\n"),
        "unknown lockfile format 2 @ 2\n  hint: the lockfile was written by a newer Folio \
         compiler\n  hint: this compiler reads format 1\n"
    );
    assert_eq!(
        lock_errors(&format!(
            "version = 1\n[[component]]\nname = \"c\"\nversion = \"0.3\"\nhash = \"{HASH}\"\n"
        )),
        "`0.3` is not an exact version @ \"0.3\"\n  hint: the lockfile records the version that \
         was resolved, such as `0.3.2`\n"
    );
    assert_eq!(
        lock_errors(
            "version = 1\n[[package]]\nname = \"p\"\nversion = \"1.0.0\"\nhash = \"abc\"\n"
        ),
        "`abc` is not a hash @ \"abc\"\n  hint: write `sha256:` followed by 64 lower-case hex \
         digits\n"
    );
    let twice = format!("[[component]]\nname = \"c\"\nversion = \"1.0.0\"\nhash = \"{HASH}\"\n");
    assert_eq!(
        lock_errors(&format!("version = 1\n{twice}{twice}")),
        "the component `c` is locked twice @ \"c\"\n"
    );
    assert_eq!(
        lock_errors("version = 1\n[bindings.elements]\nquestion = \"exma\"\n"),
        "`question` is bound to `exma`, which is not locked @ \"exma\"\n  \
         hint: did you mean `exam`?\n"
    );
    // One to a component that an earlier compiler carried is left out.
    let old = "version = 1\n[bindings.elements]\ncountdown = \"timer\"\nmark = \"exam\"\n";
    let lock = Lockfile::parse(old, file()).unwrap();
    assert_eq!(lock.bindings.elements.len(), 1);
    assert_eq!(lock.bindings.elements[0].name.v.as_str(), "mark");
    assert_eq!(
        lock_errors("version = 1\n[bindings]\nelement = {}\n"),
        "unknown key `element` in `[bindings]` @ element\n  hint: did you mean `elements`?\n"
    );
    assert_eq!(
        lock_errors("version = 1\n[[fonts]]\nfamily = \"A\"\n"),
        "unknown key `fonts` in the top level @ fonts\n  hint: did you mean `font`?\n"
    );
}

#[test]
fn compiler_pin_is_read_alone() {
    let pin = |text: &str| Manifest::compiler_pin(text, file()).map(|v| v.v.to_string());
    assert_eq!(pin(PROJECT).as_deref(), Some("1.2.0"));
    // A manifest for a newer compiler, with an edition and keys this one
    // does not know, still names its pin.
    let newer = "[project]\nentry = \"main.fol\"\nedition = \"2031\"\ncompiler = \"3.0.0\"\n\
                 colour = true\n\n[slideshow]\nloop = true\n";
    assert!(Manifest::parse(newer, file()).is_err());
    let spanned = Manifest::compiler_pin(newer, file()).unwrap();
    assert_eq!(spanned.v, semver::Version::new(3, 0, 0));
    let DiagSpanKind::Range { range, .. } = spanned.span.get() else {
        panic!("{:?}", spanned.span)
    };
    assert_eq!(&newer[range], "\"3.0.0\"");

    assert_eq!(pin("[project]\ncompiler = \"current\"\n"), None);
    assert_eq!(pin("[project]\nentry = \"main.fol\"\n"), None);
    assert_eq!(pin("project = 3\n"), None);
    assert_eq!(pin("[project\ncompiler = \"1.2.0\""), None);
}

#[test]
fn leak_allowlist() {
    let manifest = spec_manifest("[leaks]");
    assert_eq!(manifest.leaks.allow.len(), 1);
    assert!(manifest.leaks.allow[0].v.starts_with("Show that the speed"));
    assert!(parse(PROJECT).leaks.allow.is_empty());
    let text = format!("{PROJECT}\n[leaks]\nallow = [\"--\"]\n");
    assert!(
        errors(&text).contains("needs a letter or a digit"),
        "{}",
        errors(&text)
    );
    let text = format!("{PROJECT}\n[leaks]\nallowed = []\n");
    assert!(errors(&text).contains("allowed"), "{}", errors(&text));
}

/// Folio writes `folio.lock` in one form (SPEC §4.1): read back, it is the
/// same model, and writing that again gives the same text.
#[test]
fn writes_the_lockfile_canonically() {
    let text = "version = 1\n\n\
        [[font]]\nfamily = \"Zapf \\\"Quoted\\\"\"\npostscript-name = \"Zapf-Regular\"\n\
        hash = \"sha256:1111111111111111111111111111111111111111111111111111111111111111\"\n\n\
        [[font]]\nfamily = \"Calibri\"\npostscript-name = \"Calibri-Bold\"\n\
        hash = \"sha256:2222222222222222222222222222222222222222222222222222222222222222\"\n\n\
        [[component]]\nname = \"circuits\"\nversion = \"0.3.2\"\n\
        hash = \"sha256:3333333333333333333333333333333333333333333333333333333333333333\"\n\n\
        [bindings.elements]\nquestion = \"exam\"\ncircuit = \"circuits\"\n";
    let lock = Lockfile::parse(text, file()).unwrap();
    let written = lock.to_text();
    // Sorted: fonts by family, bindings by name.
    assert!(
        written.find("Calibri-Bold").unwrap() < written.find("Zapf-Regular").unwrap(),
        "{written}"
    );
    assert!(
        written.find("\"circuit\" = ").unwrap() < written.find("\"question\" = ").unwrap(),
        "{written}"
    );
    let again = Lockfile::parse(&written, file()).unwrap();
    assert_eq!(again.to_text(), written);
    assert_eq!(again.fonts.len(), 2);
    assert_eq!(
        again.font("Zapf-Regular").unwrap().family.v,
        "Zapf \"Quoted\""
    );
    assert_eq!(again.components[0].version.v.to_string(), "0.3.2");
    assert_eq!(
        again.bindings.element("circuit").map(|c| c.as_str()),
        Some("circuits")
    );
    assert_eq!(Lockfile::default().to_text(), "version = 1\n");
}

/// `[output] pdf-standard` chooses the standard of PDF outputs (SPEC
/// §11.1, D-162-1): PDF/UA-1 unless given.
#[test]
fn reads_the_pdf_standard() {
    use folio_core::project::PdfStandard;
    let read = |output: &str| parse(&format!("{PROJECT}\n[output]\n{output}\n")).output;
    assert_eq!(parse(PROJECT).output.pdf_standard.v, PdfStandard::Ua1);
    let ua1 = read("pdf-standard = \"ua-1\"");
    assert_eq!(ua1.pdf_standard.v, PdfStandard::Ua1);
    let ua2 = read("path = \"build/{stem}.{ext}\"\npdf-standard = \"ua-2\"");
    assert_eq!(ua2.pdf_standard.v, PdfStandard::Ua2);
    let text = format!("{PROJECT}\n[output]\npdf-standard = \"ua-3\"\n");
    let errors = errors(&text);
    assert!(errors.contains("unknown PDF standard `ua-3`"), "{errors}");
}

/// `[output] office` chooses how DOCX and PPTX outputs are written (SPEC
/// §11.5, D-2031-1): to be edited unless given, and as a variant says
/// where it does.
#[test]
fn reads_the_office_mode() {
    use folio_core::project::OfficeMode;
    assert_eq!(parse(PROJECT).office(None).v, OfficeMode::Editable);
    let m = parse(&format!(
        "{PROJECT}\n[output]\noffice = \"match-pdf\"\n\n[variants.exam]\ntargets = [\"docx\"]\n\n\
         [variants.slides]\ntargets = [\"pptx\"]\noffice = \"editable\"\n"
    ));
    let of = |name: &str| m.office(Some(&m.variant(name).unwrap().name.v)).v;
    assert_eq!(of("exam"), OfficeMode::MatchPdf);
    assert_eq!(of("slides"), OfficeMode::Editable);
    let text = format!("{PROJECT}\n[output]\noffice = \"pretty\"\n");
    let errors = errors(&text);
    assert!(errors.contains("unknown Office mode `pretty`"), "{errors}");
}

/// `[output] embed-fonts` embeds fonts in DOCX and PPTX outputs (SPEC §2.5,
/// §4.1, D-113-1): off when not given, a boolean when given, and read
/// beside `path` or without it.
#[test]
fn reads_embed_fonts() {
    assert!(!parse(PROJECT).output.embed_fonts.v);
    let m = parse(&format!("{PROJECT}\n[output]\nembed-fonts = true\n"));
    assert!(m.output.embed_fonts.v);
    assert_eq!(m.output.path.v.as_str(), Output::default().path.v.as_str());
    let m = parse(&format!(
        "{PROJECT}\n[output]\npath = \"build/{{stem}}.{{ext}}\"\nembed-fonts = true\n"
    ));
    assert!(m.output.embed_fonts.v);
    assert_eq!(m.output.path.v.as_str(), "build/{stem}.{ext}");
    let text = format!("{PROJECT}\n[output]\nembed-fonts = \"yes\"\n");
    assert!(errors(&text).contains("embed-fonts"), "{}", errors(&text));
}
