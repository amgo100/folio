//! Fonts (SPEC §2.4, §2.5): the bundled families, project fonts, locking by
//! hash, fallback, system fonts by build mode, and embedding permissions,
//! checked for every character a build sets.

use std::fs;
use std::path::Path;

use ecow::EcoVec;
use folio::{
    BUNDLED_FAMILIES, BuildMode, Compiled, Diagnostic, FaceKey, FontCache, FontHash, FontOrigin,
    FontVariant, Pin, Severity, SystemFont, Target, World, bundled_fonts,
};

const MANIFEST: &str = r#"
[project]
entry = "main.fol"
edition = "2027"
compiler = "0.0.0"
styles = ["styles/main.fsty"]
"#;

const STRICT: &str = "[formatting]\nmode = \"strict\"\n";

const SERIF: &str = "SourceSerif4-Regular.otf";

/// The contents of a bundled file.
fn bundled(name: &str) -> Vec<u8> {
    let file = bundled_fonts()
        .into_iter()
        .find(|f| f.origin() == &FontOrigin::Bundled(name.into()))
        .unwrap();
    file.data().to_vec()
}

fn lock(postscript_name: &str, hash: FontHash) -> String {
    format!(
        "version = 1\n\n[[font]]\nfamily = \"Source Serif 4\"\n\
         postscript-name = \"{postscript_name}\"\nhash = \"{hash}\"\n"
    )
}

/// A world with a stylesheet and text, and only the bundled fonts.
fn world(style: &str, text: &str) -> World {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("styles/main.fsty", style).unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

/// A world without bundled fonts, for a project that brings its own: one
/// regular face, so its heading is not bold.
fn bare(manifest: &str, lockfile: Option<&str>, mode: BuildMode) -> World {
    let mut world = World::builder()
        .bundled_fonts([])
        .mode(mode)
        .build(manifest, lockfile)
        .unwrap();
    world
        .set_source(
            "styles/main.fsty",
            "doc { font: \"Source Serif 4\"; }\nheading { font-weight: 400; }\n",
        )
        .unwrap();
    world
        .set_source("main.fol", "= Forces\n\nA ball is thrown upwards.\n")
        .unwrap();
    world
}

fn compile(world: &World) -> Compiled {
    folio::compile(world, Target::Pdf, None).unwrap()
}

fn messages(compiled: &Compiled) -> Vec<(Severity, String)> {
    compiled
        .diagnostics
        .iter()
        .map(|d| (d.severity, d.message.to_string()))
        .collect()
}

fn only(compiled: &Compiled) -> &Diagnostic {
    assert_eq!(compiled.diagnostics.len(), 1, "{:?}", compiled.diagnostics);
    &compiled.diagnostics[0]
}

#[test]
fn builds_with_only_bundled_fonts() {
    let text = "= Forces\n\nA *ball* is _thrown_ upwards at 12 m/s; ŁÓDŹ, αβγ, жёлтый.\n\n\
                ```\nlet v = 12;\n```\n";
    for family in BUNDLED_FAMILIES {
        let style = format!(
            "doc {{ font: \"{family}\"; }}\nstrong {{ font-weight: bold; }}\n\
             emph {{ font-style: italic; }}\n"
        );
        // The math fonts have Latin and Greek, but not Cyrillic.
        let text = if family.ends_with("Math") {
            "A ball, αβγ.\n"
        } else {
            text
        };
        let compiled = compile(&world(&style, text));
        assert!(
            !compiled.has_errors(),
            "{family}: {:?}",
            compiled.diagnostics
        );
        assert!(
            compiled.diagnostics.is_empty(),
            "{family}: {:?}",
            compiled.diagnostics
        );
    }

    // The default font is the bundled New Computer Modern.
    let world = world("", text);
    assert!(compile(&world).diagnostics.is_empty());
    let fonts = folio::fonts(&world).unwrap();
    assert!(fonts.faces().iter().all(|f| f.pin == Pin::Bundled));
    let face = fonts
        .select("new computer modern", FontVariant::NORMAL)
        .unwrap();
    assert_eq!(fonts.faces()[face].postscript_name, "NewCM10-Regular");
}

#[test]
fn builds_with_a_locked_project_font() {
    let root = tempfile::tempdir().unwrap();
    let data = bundled(SERIF);
    fs::create_dir_all(root.path().join("fonts")).unwrap();
    fs::write(root.path().join("fonts").join(SERIF), &data).unwrap();
    let lockfile = lock("SourceSerif4-Regular", FontHash::of(&data));

    let mut world = bare(MANIFEST, Some(&lockfile), BuildMode::Ci);
    world.load_fonts(root.path(), None).unwrap();
    let compiled = compile(&world);
    assert!(
        compiled.diagnostics.is_empty(),
        "{:?}",
        compiled.diagnostics
    );
    let fonts = folio::fonts(&world).unwrap();
    assert_eq!(fonts.faces().len(), 1);
    assert_eq!(fonts.faces()[0].pin, Pin::Project);
    assert_eq!(
        fonts.faces()[0].origin,
        FontOrigin::Project("fonts/SourceSerif4-Regular.otf".into())
    );
}

#[test]
fn a_hash_mismatch_fails_with_a_clear_error() {
    let root = tempfile::tempdir().unwrap();
    let data = bundled(SERIF);
    fs::create_dir_all(root.path().join("fonts")).unwrap();
    fs::write(root.path().join("fonts").join(SERIF), &data).unwrap();
    let locked = FontHash::of(b"the file that was locked");
    let lockfile = lock("SourceSerif4-Regular", locked);

    let mut world = bare(MANIFEST, Some(&lockfile), BuildMode::Build);
    world.load_fonts(root.path(), None).unwrap();
    let compiled = compile(&world);
    let error = only(&compiled);
    assert!(error.is_error());
    assert_eq!(
        error.message,
        "the font `SourceSerif4-Regular` does not have the hash it is locked by"
    );
    assert_eq!(
        error.hints[0],
        format!(
            "`folio.lock` locks {locked}, but the project font \
             `fonts/SourceSerif4-Regular.otf` has {}",
            FontHash::of(&data)
        )
    );
    // It points at the hash in `folio.lock`.
    let location = folio::diag::locate(&world, error.span).unwrap();
    assert_eq!(location.path, "folio.lock");
    assert_eq!(location.start.line, 6);
}

#[test]
fn a_missing_locked_font_fails() {
    let lockfile = lock("SourceSerif4-Regular", FontHash::of(b"gone"));
    let world = bare(MANIFEST, Some(&lockfile), BuildMode::Build);
    let compiled = compile(&world);
    let messages = messages(&compiled);
    assert!(
        messages.contains(&(
            Severity::Error,
            "the locked font `SourceSerif4-Regular` (family `Source Serif 4`) is not available"
                .into()
        )),
        "{messages:?}"
    );
    // The hint says where the file goes, and the command that puts it
    // there (#328, #396).
    let error = compiled
        .diagnostics
        .iter()
        .find(|d| d.message.starts_with("the locked font"))
        .unwrap();
    assert_eq!(
        error.hints[..],
        [format!(
            "put its file in the project's `fonts` directory, or copy it into the font cache \
             as `fonts/{}` in Folio's cache directory (`$FOLIO_CACHE_DIR`, by default `folio` \
             in the user's cache directory); `folio fonts lock`, run on a machine that has \
             the font, stores it there",
            FontHash::of(b"gone").hex()
        )]
    );
}

#[test]
fn takes_locked_fonts_from_the_font_cache() {
    let root = tempfile::tempdir().unwrap();
    let cache = FontCache::new(root.path().join("cache"));
    let hash = cache.insert(&bundled(SERIF)).unwrap();
    let lockfile = lock("SourceSerif4-Regular", hash);

    let mut world = bare(MANIFEST, Some(&lockfile), BuildMode::Ci);
    world.load_fonts(root.path(), Some(&cache)).unwrap();
    let compiled = compile(&world);
    assert!(
        compiled.diagnostics.is_empty(),
        "{:?}",
        compiled.diagnostics
    );
    let fonts = folio::fonts(&world).unwrap();
    assert_eq!(fonts.faces()[0].origin, FontOrigin::Cache);
    assert_eq!(fonts.faces()[0].pin, Pin::Locked);

    // Without the cache, the locked font is missing.
    world.load_fonts(root.path(), None).unwrap();
    assert!(compile(&world).has_errors());
}

/// A file copied into the font cache by hand, as the hint for a missing
/// locked font says, is read into memory rather than mapped: truncating it
/// under a live world does not reach the compiles that use it (#328).
#[test]
fn a_copied_cache_file_truncated_under_a_live_world() {
    let root = tempfile::tempdir().unwrap();
    let cache = FontCache::new(root.path().join("cache"));
    let data = bundled(SERIF);
    let hash = FontHash::of(&data);
    fs::create_dir_all(cache.dir()).unwrap();
    fs::write(cache.path(hash), &data).unwrap();
    let lockfile = lock("SourceSerif4-Regular", hash);

    let mut world = bare(MANIFEST, Some(&lockfile), BuildMode::Watch);
    world.load_fonts(root.path(), Some(&cache)).unwrap();
    let first = compile(&world);
    assert!(first.diagnostics.is_empty(), "{:?}", first.diagnostics);
    assert_eq!(
        folio::fonts(&world).unwrap().faces()[0].origin,
        FontOrigin::Cache
    );

    fs::File::options()
        .write(true)
        .open(cache.path(hash))
        .unwrap()
        .set_len(0)
        .unwrap();
    // New text in the same face, shaped and embedded from the bytes read
    // before the file was truncated.
    world
        .set_source("main.fol", "= Energy\n\nThe ball, quickly, zigzags.\n")
        .unwrap();
    let second = compile(&world);
    assert!(second.diagnostics.is_empty(), "{:?}", second.diagnostics);
    assert_ne!(first.output, second.output);

    // Loading the fonts again finds the file changed, and the build says
    // so at the lock entry.
    world.load_fonts(root.path(), Some(&cache)).unwrap();
    let messages = messages(&compile(&world));
    assert!(
        messages.contains(&(
            Severity::Error,
            "the locked font `SourceSerif4-Regular` (family `Source Serif 4`) is not available"
                .into()
        )),
        "{messages:?}"
    );
}

/// Another font copied into the cache under the locked hash is the error
/// at the lock entry that names the file and both hashes (SPEC §2.5).
#[test]
fn a_cache_file_with_another_font() {
    let root = tempfile::tempdir().unwrap();
    let cache = FontCache::new(root.path().join("cache"));
    let data = bundled(SERIF);
    let locked = FontHash::of(b"the file that was locked");
    fs::create_dir_all(cache.dir()).unwrap();
    fs::write(cache.path(locked), &data).unwrap();
    let lockfile = lock("SourceSerif4-Regular", locked);

    let mut world = bare(MANIFEST, Some(&lockfile), BuildMode::Build);
    world.load_fonts(root.path(), Some(&cache)).unwrap();
    let compiled = compile(&world);
    let error = compiled
        .diagnostics
        .iter()
        .find(|d| {
            d.message == "the font `SourceSerif4-Regular` does not have the hash it is locked by"
        })
        .unwrap();
    assert_eq!(
        error.hints[0],
        format!(
            "`folio.lock` locks {locked}, but the font cache has {}",
            FontHash::of(&data)
        )
    );
    assert_eq!(
        error.hints[1],
        format!(
            "the font cache file `fonts/{}` in Folio's cache directory (`$FOLIO_CACHE_DIR`, \
             by default `folio` in the user's cache directory) holds another file: replace it \
             with the locked file, or delete it",
            locked.hex()
        )
    );
}

/// A system font that is a copy of a bundled file in a directory of its own.
fn system_font(dir: &Path, name: &str, postscript_name: &str) -> SystemFont {
    let path = dir.join(name);
    fs::write(&path, bundled(name)).unwrap();
    SystemFont {
        path: path.to_str().unwrap().into(),
        index: 0,
        postscript_name: postscript_name.into(),
        key: FaceKey {
            families: EcoVec::from(["Source Serif 4".into()]),
            variant: FontVariant::NORMAL,
        },
    }
}

#[test]
fn system_fonts_depend_on_the_build_mode() {
    let dir = tempfile::tempdir().unwrap();
    let system = system_font(dir.path(), SERIF, "SourceSerif4-Regular");
    let message = "`SourceSerif4-Regular` is a system font, so the output depends on this machine";

    let cases = [
        (BuildMode::Watch, "", None),
        (BuildMode::Build, "", Some(Severity::Warning)),
        (BuildMode::Ci, "", Some(Severity::Error)),
        (BuildMode::Build, STRICT, Some(Severity::Error)),
    ];
    for (mode, extra, expected) in cases {
        let mut world = bare(&format!("{MANIFEST}{extra}"), None, mode);
        world.set_system_fonts([system.clone()]);
        let compiled = compile(&world);
        let expected: Vec<_> = expected
            .map(|s| (s, message.to_string()))
            .into_iter()
            .collect();
        let found = messages(&compiled);
        assert_eq!(found, expected, "{mode:?} {extra}");
        // The hints say what to put in `folio.lock` and where the file
        // goes, and name no command (#328).
        if expected.is_empty() {
            continue;
        }
        let diagnostic = compiled
            .diagnostics
            .iter()
            .find(|d| d.message == message)
            .unwrap();
        assert_eq!(
            diagnostic.hints[..],
            [
                format!(
                    "the system font `{}` is not locked: `folio fonts lock` locks it in \
                     `folio.lock` (family `Source Serif 4`, postscript-name \
                     `SourceSerif4-Regular` and the `sha256:` hash of its file) and stores \
                     the file in the font cache; or put the file in the project's `fonts` \
                     directory",
                    system.path
                ),
                "a locked font is found among the system fonts, or, on a machine that does \
                 not have it, in the font cache as `fonts/<the hash's 64 hex digits>` in \
                 Folio's cache directory (`$FOLIO_CACHE_DIR`, by default `folio` in the \
                 user's cache directory)"
                    .to_string(),
            ]
        );
    }

    // A system font that `folio.lock` locks pins the build.
    let hash = FontHash::of(&bundled(SERIF));
    let lockfile = lock("SourceSerif4-Regular", hash);
    let mut world = bare(MANIFEST, Some(&lockfile), BuildMode::Ci);
    world.set_system_fonts([system]);
    let compiled = compile(&world);
    assert!(
        compiled.diagnostics.is_empty(),
        "{:?}",
        compiled.diagnostics
    );
    assert_eq!(folio::fonts(&world).unwrap().faces()[0].pin, Pin::Locked);
}

#[test]
fn pinned_faces_are_preferred_to_system_faces() {
    let dir = tempfile::tempdir().unwrap();
    let system = system_font(dir.path(), SERIF, "SourceSerif4-Regular");
    let mut world = world("doc { font: \"Source Serif 4\"; }\n", "Text.\n");
    world.set_system_fonts([system]);
    let compiled = compile(&world);
    assert!(
        compiled.diagnostics.is_empty(),
        "{:?}",
        compiled.diagnostics
    );
    let fonts = folio::fonts(&world).unwrap();
    let face = fonts.select("Source Serif 4", FontVariant::NORMAL).unwrap();
    assert_eq!(fonts.faces()[face].pin, Pin::Bundled);
}

#[test]
fn falls_back_along_the_chain_per_character() {
    // Source Serif 4 has no Hebrew; New Computer Modern has. Only the
    // Hebrew letters and the space between them take the fallback.
    let text = "Shalom, שלום עולם, said the ball.\n";
    let chain = "doc { font: \"Source Serif 4\", \"New Computer Modern\"; }\n";
    let world = world(chain, text);
    let compiled = compile(&world);
    assert!(
        compiled.diagnostics.is_empty(),
        "{:?}",
        compiled.diagnostics
    );

    let fonts = folio::fonts(&world).unwrap();
    let serif = fonts.select("Source Serif 4", FontVariant::NORMAL).unwrap();
    let modern = fonts
        .select("New Computer Modern", FontVariant::NORMAL)
        .unwrap();
    let text = text.trim_end();
    let runs: Vec<(&str, usize)> = fonts
        .resolve(&[serif, modern], text)
        .into_iter()
        .map(|run| (&text[run.range], run.face.unwrap()))
        .collect();
    assert_eq!(
        runs,
        [
            ("Shalom, ", serif),
            ("שלום עולם", modern),
            (", said the ball.", serif)
        ]
    );
}

#[test]
fn a_glyph_missing_after_fallback_is_an_error() {
    let compiled = compile(&world(
        "doc { font: \"Source Serif 4\", \"Source Sans 3\"; }\n",
        "The symbol 漢 and שלום are missing.\n",
    ));
    let error = only(&compiled);
    assert!(error.is_error());
    assert_eq!(
        error.message,
        "no font of the `font` chain has glyphs for `漢` (U+6F22), `ש` (U+05E9), \
         `ל` (U+05DC), `ו` (U+05D5), `ם` (U+05DD)"
    );
    assert_eq!(
        error.hints[0],
        "the fonts tried are `SourceSerif4-Regular`, `SourceSans3-Regular`"
    );
}

#[test]
fn an_unknown_family_is_a_warning() {
    let compiled = compile(&world(
        "doc { font: \"Source Serif\", \"New Computer Modern\"; }\n",
        "Text.\n",
    ));
    let warning = only(&compiled);
    assert_eq!(warning.severity, Severity::Warning);
    assert_eq!(
        warning.message,
        "the font family `Source Serif` is not available"
    );
    assert_eq!(warning.hints[0], "did you mean `Source Serif 4`?");
}

/// A copy of a font file whose OS/2 `fsType` forbids embedding.
fn restricted(mut data: Vec<u8>) -> Vec<u8> {
    let tables = usize::from(u16::from_be_bytes([data[4], data[5]]));
    let os2 = (0..tables)
        .map(|i| 12 + 16 * i)
        .find(|&at| &data[at..at + 4] == b"OS/2")
        .unwrap();
    let offset = u32::from_be_bytes(data[os2 + 8..os2 + 12].try_into().unwrap()) as usize;
    data[offset + 8..offset + 10].copy_from_slice(&2u16.to_be_bytes());
    data
}

#[test]
fn a_font_that_forbids_embedding_is_an_error_in_a_pdf() {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir_all(root.path().join("fonts")).unwrap();
    fs::write(
        root.path().join("fonts").join(SERIF),
        restricted(bundled(SERIF)),
    )
    .unwrap();
    let manifest = format!("{MANIFEST}\n[variants.exam]\ntargets = [\"pdf\", \"docx\"]\n");
    let mut world = bare(&manifest, None, BuildMode::Build);
    world.load_fonts(root.path(), None).unwrap();

    let exam = folio::Name::new("exam").unwrap();
    let pdf = folio::compile(&world, Target::Pdf, Some(&exam)).unwrap();
    assert_eq!(
        messages(&pdf),
        [(
            Severity::Error,
            "the licence of `SourceSerif4-Regular` forbids embedding it, so a PDF cannot use it"
                .into()
        )]
    );
    // DOCX embeds no fonts by default, so its build says nothing.
    let docx = folio::compile(&world, Target::Docx, Some(&exam)).unwrap();
    assert_eq!(messages(&docx), []);
    assert!(docx.output.is_some());
}

#[test]
fn a_project_file_that_is_not_a_font_is_a_warning() {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir_all(root.path().join("fonts")).unwrap();
    fs::write(root.path().join("fonts/broken.ttf"), b"not a font").unwrap();
    let mut world = world("", "Text.\n");
    world.load_fonts(root.path(), None).unwrap();
    assert_eq!(
        messages(&compile(&world)),
        [(
            Severity::Warning,
            "the project font `fonts/broken.ttf` is not used: it is not a font file Folio can read"
                .into()
        )]
    );
}

#[test]
fn a_chain_with_no_available_family_is_an_error() {
    let compiled = compile(&world("doc { font: \"Nonexistent\"; }\n", "Text.\n"));
    let messages = messages(&compiled);
    assert_eq!(
        messages,
        [
            (
                Severity::Warning,
                "the font family `Nonexistent` is not available".into()
            ),
            (
                Severity::Error,
                "no font of the `font` chain is available: `Nonexistent`".into()
            ),
        ]
    );
}

#[test]
fn leading_spaces_join_the_text_after_them() {
    let world = world("", "Text.\n");
    let fonts = folio::fonts(&world).unwrap();
    let serif = fonts.select("Source Serif 4", FontVariant::NORMAL).unwrap();
    let modern = fonts
        .select("New Computer Modern", FontVariant::NORMAL)
        .unwrap();
    // Source Serif 4 lacks the Hebrew: the leading space joins it, and the
    // space between two faces takes the earlier of the chain.
    let text = " \u{5e9} x";
    let runs: Vec<_> = fonts
        .resolve(&[serif, modern], text)
        .into_iter()
        .map(|r| (&text[r.range], r.face))
        .collect();
    assert_eq!(runs, [(" \u{5e9}", Some(modern)), (" x", Some(serif))]);
}

#[test]
fn common_symbols_build_under_the_default_font() {
    // No `font`: the initial chain ends with a symbol face (#576).
    let text = "If $x$ is small, A ≤ B, f′ ≈ 2 and a → b × c.\n";
    let world = world("", text);
    let compiled = compile(&world);
    assert!(
        compiled.diagnostics.is_empty(),
        "{:?}",
        compiled.diagnostics
    );
    assert!(compiled.output.is_some());

    let fonts = folio::fonts(&world).unwrap();
    let modern = fonts
        .select("New Computer Modern", FontVariant::NORMAL)
        .unwrap();
    let symbols = fonts.select("STIX Two Math", FontVariant::NORMAL).unwrap();
    let text = "A ≤ B, f′ ≈ 2 and a → b × c.";
    let runs: Vec<(&str, usize)> = fonts
        .resolve(&[modern, symbols], text)
        .into_iter()
        .map(|run| (&text[run.range], run.face.unwrap()))
        .collect();
    assert_eq!(
        runs,
        [
            ("A ", modern),
            ("≤", symbols),
            (" B, f", modern),
            ("′ ≈", symbols),
            // New Computer Modern has `→` and `×`.
            (" 2 and a → b × c.", modern),
        ]
    );
}

#[test]
fn one_symbol_leaves_the_paragraph_in_the_first_font() {
    // A symbol the first face lacks changes the face of that symbol only,
    // not of the paragraph around it (#576).
    let text = "Tick the box ☢ if the statement about forces is true.\n";
    let world = world(
        "doc { font: \"Source Serif 4\", \"STIX Two Math\"; }\n",
        text,
    );
    let compiled = compile(&world);
    assert!(
        compiled.diagnostics.is_empty(),
        "{:?}",
        compiled.diagnostics
    );
    let fonts = folio::fonts(&world).unwrap();
    let serif = fonts.select("Source Serif 4", FontVariant::NORMAL).unwrap();
    let symbols = fonts.select("STIX Two Math", FontVariant::NORMAL).unwrap();
    let text = text.trim_end();
    let runs: Vec<(&str, usize)> = fonts
        .resolve(&[serif, symbols], text)
        .into_iter()
        .map(|run| (&text[run.range], run.face.unwrap()))
        .collect();
    assert_eq!(
        runs,
        [
            ("Tick the box ", serif),
            ("☢", symbols),
            (" if the statement about forces is true.", serif)
        ]
    );
}

/// A system font of a family no bundled font has, so that text asks for it
/// by name and is set in it.
fn local_serif(dir: &Path) -> SystemFont {
    let mut font = system_font(dir, SERIF, "SourceSerif4-Regular");
    font.key.families = EcoVec::from(["Local Serif".into()]);
    font
}

/// Text that no walk of the document's text nodes sees: the text of `raw`,
/// a link's destination shown as text, and the quotation marks the text
/// stage writes. Each is set in a font of its own style.
const UNSEEN: [(&str, &str, &str); 3] = [
    (
        "raw",
        "raw { font: \"{font}\"; }\n",
        "Code `{text}` here.\n",
    ),
    (
        "link",
        "link { font: \"{font}\"; }\n",
        "See https://example.com/{text} now.\n",
    ),
    (
        "quotation marks",
        "doc { font: \"{font}\"; }\nstrong { font: \"Source Serif 4\"; }\n",
        "\"*Hi*\"\n",
    ),
];

#[test]
fn checks_the_fonts_of_raw_text_links_and_quotation_marks() {
    let dir = tempfile::tempdir().unwrap();
    let system = local_serif(dir.path());
    let message = "`SourceSerif4-Regular` is a system font, so the output depends on this machine";
    for (what, style, text) in UNSEEN {
        let style = style.replace("{font}", "Local Serif");
        let text = text.replace("{text}", "x");
        for (mode, severity) in [
            (BuildMode::Watch, None),
            (BuildMode::Build, Some(Severity::Warning)),
            (BuildMode::Ci, Some(Severity::Error)),
        ] {
            let mut world = World::builder().mode(mode).build(MANIFEST, None).unwrap();
            world.set_source("styles/main.fsty", &style).unwrap();
            world.set_source("main.fol", &text).unwrap();
            world.set_system_fonts([system.clone()]);
            let expected: Vec<_> = severity
                .map(|s| (s, message.to_string()))
                .into_iter()
                .collect();
            assert_eq!(messages(&compile(&world)), expected, "{what}, {mode:?}");
        }
    }

    // A glyph that no font of the chain has.
    for (what, style, text) in &UNSEEN[..2] {
        let style = style.replace("{font}", "Source Serif 4");
        let text = text.replace("{text}", "漢");
        let compiled = compile(&world(&style, &text));
        assert_eq!(
            messages(&compiled),
            [(
                Severity::Error,
                "no font of the `font` chain has a glyph for `漢` (U+6F22)".into()
            )],
            "{what}"
        );
    }
    // Every bundled font has the quotation marks, so the marks are set in
    // a chain that has no font at all, while the words they quote have one.
    let (_, style, text) = UNSEEN[2];
    let compiled = compile(&world(&style.replace("{font}", "Nonexistent"), text));
    assert_eq!(
        messages(&compiled),
        [
            (
                Severity::Warning,
                "the font family `Nonexistent` is not available".into()
            ),
            (
                Severity::Error,
                "no font of the `font` chain is available: `Nonexistent`".into()
            ),
        ]
    );
}

#[test]
fn missing_glyphs_are_reported_at_each_node_that_has_them() {
    let world = world(
        "doc { font: \"Source Serif 4\"; }\n",
        "The symbols 漢 and *字* are missing.\n",
    );
    let compiled = compile(&world);
    let errors: Vec<(String, String)> = compiled
        .diagnostics
        .iter()
        .map(|d| {
            let location = folio::diag::locate(&world, d.span).unwrap();
            let source = world.source("main.fol").unwrap();
            (
                d.message.to_string(),
                source.text()[location.bytes].to_string(),
            )
        })
        .collect();
    assert_eq!(
        errors,
        [
            (
                "no font of the `font` chain has a glyph for `漢` (U+6F22)".into(),
                "The symbols 漢 and".into()
            ),
            (
                "no font of the `font` chain has a glyph for `字` (U+5B57)".into(),
                "字".into()
            ),
        ]
    );
}

#[test]
fn a_build_that_is_not_laid_out_checks_fonts_but_not_shaping_settings() {
    let manifest = format!("{MANIFEST}\n[variants.exam]\ntargets = [\"pdf\", \"docx\"]\n");
    let mut world = World::new(&manifest).unwrap();
    world
        .set_source(
            "styles/main.fsty",
            "doc { font: \"Source Serif 4\"; lang: \"yo\"; hyphenate: true; }\n",
        )
        .unwrap();
    world.set_source("main.fol", "Code `漢` here.\n").unwrap();
    let exam = folio::Name::new("exam").unwrap();
    let missing = "no font of the `font` chain has a glyph for `漢` (U+6F22)";
    let docx = folio::compile(&world, Target::Docx, Some(&exam)).unwrap();
    let docx: Vec<String> = messages(&docx).into_iter().map(|(_, m)| m).collect();
    assert_eq!(docx, [missing], "{docx:?}");
    let pdf = folio::compile(&world, Target::Pdf, Some(&exam)).unwrap();
    assert_eq!(
        messages(&pdf),
        [
            (Severity::Error, missing.into()),
            (
                Severity::Warning,
                "there are no hyphenation patterns for the language `yo`".into()
            ),
        ]
    );
}

#[test]
fn spaces_are_set_in_a_font_too() {
    // The space between the two words is set in the document's chain,
    // which has no font, so layout would drop it.
    let compiled = compile(&world(
        "doc { font: \"Nonexistent\"; }\nstrong { font: \"Source Serif 4\"; }\n",
        "*Hi* *there*\n",
    ));
    assert_eq!(
        messages(&compiled),
        [
            (
                Severity::Warning,
                "the font family `Nonexistent` is not available".into()
            ),
            (
                Severity::Error,
                "no font of the `font` chain is available: `Nonexistent`".into()
            ),
        ]
    );

    // A system font that sets the spaces and some text is reported at the
    // text, wherever the spaces come first.
    let dir = tempfile::tempdir().unwrap();
    let mut world = World::builder()
        .mode(BuildMode::Ci)
        .build(MANIFEST, None)
        .unwrap();
    world
        .set_source(
            "styles/main.fsty",
            "doc { font: \"Local Serif\"; }\nstrong { font: \"Source Serif 4\"; }\n",
        )
        .unwrap();
    let text = "*Hi* *there*\n\nPlain text.\n";
    world.set_source("main.fol", text).unwrap();
    world.set_system_fonts([local_serif(dir.path())]);
    let compiled = compile(&world);
    let error = only(&compiled);
    assert!(
        error
            .message
            .ends_with("is a system font, so the output depends on this machine")
    );
    let location = folio::diag::locate(&world, error.span).unwrap();
    assert_eq!(&text[location.bytes], "Plain text.");
}

/// A host's font settings (SPEC §2.5, #1384): the font cache in the
/// directory it gives, which the loader takes `folio.lock`'s fonts from,
/// and no system fonts.
#[test]
fn a_host_chooses_the_font_cache_and_turns_system_fonts_off() {
    let root = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let settings = folio::FontSettings::isolated().cache_dir(Some(data.path().join("fonts")));
    let cache = settings.cache().unwrap();
    let hash = cache.insert(&bundled(SERIF)).unwrap();
    assert!(cache.path(hash).starts_with(data.path()));
    assert!(cache.path(hash).is_file());

    fs::write(root.path().join("folio.toml"), MANIFEST).unwrap();
    fs::write(
        root.path().join("folio.lock"),
        lock("SourceSerif4-Regular", hash),
    )
    .unwrap();
    fs::create_dir(root.path().join("styles")).unwrap();
    fs::write(
        root.path().join("styles/main.fsty"),
        "doc { font: \"Source Serif 4\"; }\nheading { font-weight: 400; }\n",
    )
    .unwrap();
    fs::write(
        root.path().join("main.fol"),
        "= Forces\n\nA ball is thrown.\n",
    )
    .unwrap();

    let mut loader = folio::loader::Loader::new(root.path()).unwrap();
    let mut world = loader
        .world(
            World::builder()
                .bundled_fonts([])
                .mode(BuildMode::Ci)
                .font_settings(settings.clone()),
        )
        .unwrap();
    let mut warnings = Vec::new();
    loader.load(&mut world, &mut warnings).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    world.load_all_fonts(root.path()).unwrap();
    assert!(world.system_fonts().is_empty());

    let compiled = compile(&world);
    assert!(
        compiled.diagnostics.is_empty(),
        "{:?}",
        compiled.diagnostics
    );
    let fonts = folio::fonts(&world).unwrap();
    assert_eq!(fonts.faces()[0].origin, FontOrigin::Cache);
    assert_eq!(fonts.faces()[0].pin, Pin::Locked);

    // Without a cache, the locked font is missing.
    let mut loader = folio::loader::Loader::new(root.path()).unwrap();
    let mut world = loader
        .world(
            World::builder()
                .bundled_fonts([])
                .mode(BuildMode::Ci)
                .font_settings(folio::FontSettings::isolated()),
        )
        .unwrap();
    loader.load(&mut world, &mut Vec::new()).unwrap();
    assert!(compile(&world).has_errors());
}

/// A file of the bundled Source Sans 3 under another family name of the same
/// length, `Sample Sans 3`, which no bundled font has.
fn sample(name: &str) -> Vec<u8> {
    let utf16 = |s: &str| -> Vec<u8> { s.encode_utf16().flat_map(u16::to_be_bytes).collect() };
    let mut data = bundled(name);
    let (from, to) = (utf16("Source"), utf16("Sample"));
    for at in 0..data.len() - from.len() {
        if data[at..].starts_with(&from) {
            data[at..at + to.len()].copy_from_slice(&to);
        }
    }
    data
}

/// A family's faces installed on the machine.
fn installed(dir: &Path, names: &[&str]) -> Vec<SystemFont> {
    names
        .iter()
        .map(|name| {
            let path = dir.join(name);
            fs::write(&path, sample(name)).unwrap();
            let file = folio::FontFile::new(FontOrigin::Cache, sample(name));
            let info = file.faces().unwrap()[0].info().clone();
            SystemFont {
                path: path.to_str().unwrap().into(),
                index: 0,
                postscript_name: info.postscript_name.clone(),
                key: FaceKey::from(&info),
            }
        })
        .collect()
}

const SANS: &str = "SourceSans3-Regular.otf";
const SANS_BOLD: &str = "SourceSans3-Bold.otf";
const SANS_ITALIC: &str = "SourceSans3-It.otf";
const SAMPLE: &str = "doc { font: \"Sample Sans 3\", \"STIX Two Math\"; }\n";

/// A world whose `folio.lock` locks the regular face of a system family
/// (#2055).
fn half_locked(dir: &Path, mode: BuildMode, extra: &str, text: &str, names: &[&str]) -> World {
    let lockfile = lock("SampleSans3-Regular", FontHash::of(&sample(SANS)));
    let mut world = World::builder()
        .mode(mode)
        .build(&format!("{MANIFEST}{extra}"), Some(&lockfile))
        .unwrap();
    world.set_source("styles/main.fsty", SAMPLE).unwrap();
    world.set_source("main.fol", text).unwrap();
    world.set_system_fonts(installed(dir, names));
    world
}

#[test]
fn italic_text_in_a_locked_upright_face_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let all = [SANS, SANS_BOLD, SANS_ITALIC];
    let cases = [
        (BuildMode::Watch, "", Severity::Warning),
        (BuildMode::Build, "", Severity::Warning),
        (BuildMode::Ci, "", Severity::Error),
        (BuildMode::Build, STRICT, Severity::Error),
        (BuildMode::Watch, STRICT, Severity::Warning),
    ];
    for (mode, extra, severity) in cases {
        let world = half_locked(
            dir.path(),
            mode,
            extra,
            "Plain _italic_ and _more_ text.\n",
            &all,
        );
        let compiled = compile(&world);
        let found = only(&compiled);
        assert_eq!(found.severity, severity, "{mode:?} {extra}");
        assert_eq!(found.code.as_deref(), Some("font-look"));
        assert_eq!(
            found.message,
            "this text is italic, but `SampleSans3-Regular`, the closest face of `Sample Sans \
             3`, is not, so it is not set italic"
        );
        assert_eq!(
            found.hints[..],
            ["this machine has `SampleSans3-It`: `folio fonts lock` locks it in `folio.lock`"]
        );
    }
    // Text that asks for the locked face says nothing.
    let world = half_locked(dir.path(), BuildMode::Ci, "", "Plain text.\n", &all);
    assert!(compile(&world).diagnostics.is_empty());
}

#[test]
fn a_family_without_the_face_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let text = "Plain *bold* and *_both_*, with *`code`*.\n";
    let world = half_locked(dir.path(), BuildMode::Build, "", text, &[SANS]);
    let compiled = compile(&world);
    let looks: Vec<&str> = compiled
        .diagnostics
        .iter()
        .map(|d| d.message.split(',').next().unwrap())
        .collect();
    assert_eq!(looks, ["this text is bold", "this text is bold italic"]);
    let hint = &compiled.diagnostics[0].hints[0];
    assert!(
        hint.starts_with("Folio finds no bold face of `Sample Sans 3`: put its file"),
        "{hint}"
    );
}

#[test]
fn an_installed_face_that_cannot_be_locked_is_not_offered() {
    let dir = tempfile::tempdir().unwrap();
    let world = half_locked(
        dir.path(),
        BuildMode::Build,
        "",
        "Plain _italic_ text.\n",
        &[SANS, SANS_ITALIC],
    );
    // `folio fonts lock` skips a face whose licence forbids embedding.
    fs::write(
        dir.path().join(SANS_ITALIC),
        restricted(sample(SANS_ITALIC)),
    )
    .unwrap();
    let hint = only(&compile(&world)).hints[0].clone();
    assert!(hint.starts_with("Folio finds no italic face"), "{hint}");
}

#[test]
fn a_family_is_all_the_faces_that_have_its_name() {
    let dir = tempfile::tempdir().unwrap();
    let mut world = world("", "Text.\n");
    world.set_fonts([folio::FontFile::new(
        FontOrigin::Project("fonts/Mine.otf".into()),
        sample(SANS),
    )]);
    let mut system = installed(dir.path(), &[SANS_ITALIC]);
    // A second name, as a light face of a family has.
    system[0].key.families.insert(0, "Another".into());
    world.set_system_fonts(system);
    let fonts = folio::fonts(&world).unwrap();
    let names: Vec<&str> = fonts
        .family("sample sans 3")
        .into_iter()
        .map(|i| fonts.faces()[i].postscript_name.as_str())
        .collect();
    assert_eq!(names, ["SampleSans3-Regular", "SampleSans3-It"]);
}

#[test]
fn symbols_from_the_symbol_font_are_not_reported() {
    // STIX Two Math has one face; what it stands in for is no fault, but
    // text set in it by choice is.
    let world = world("", "= The set ℝ ≤ ℤ\n\nIn _ℝ_.\n");
    assert_eq!(messages(&compile(&world)), []);
    let world = self::world("doc { font: \"STIX Two Math\"; }\n", "In _words_.\n");
    let found = compile(&world);
    assert!(
        only(&found)
            .message
            .contains("the closest face of `STIX Two Math`, is not"),
        "{found:?}"
    );
}

#[test]
fn the_faces_to_lock_are_those_an_unlocked_family_would_set() {
    let dir = tempfile::tempdir().unwrap();
    let all = [SANS, SANS_BOLD, SANS_ITALIC];
    let to_lock = |text: &str, names: &[&str]| {
        let world = half_locked(dir.path(), BuildMode::Build, "", text, names);
        let faces = folio::fonts(&world).unwrap();
        folio::faces_to_lock(&world, Target::Pdf, None, None)
            .unwrap()
            .unwrap()
            .into_iter()
            .map(|i| {
                let face = &faces.faces()[i];
                (face.postscript_name.to_string(), face.pin)
            })
            .collect::<Vec<_>>()
    };
    let regular = ("SampleSans3-Regular".to_owned(), Pin::Locked);
    let italic = ("SampleSans3-It".to_owned(), Pin::Unpinned);
    assert_eq!(
        to_lock("Plain text.\n", &all),
        std::slice::from_ref(&regular)
    );
    assert_eq!(
        to_lock("Plain _italic_ text.\n", &all),
        [regular.clone(), italic]
    );
    // A family that has no such face keeps the one it has.
    assert_eq!(to_lock("Plain _italic_ text.\n", &[SANS]), [regular]);
}

/// The bold face that bold formulas are set in is locked beside the regular
/// one (SPEC §8.2, D-2056-1), of a family locked with that alone too.
#[test]
fn the_bold_face_of_bold_formulas_is_locked() {
    let dir = tempfile::tempdir().unwrap();
    let to_lock = |weight: &str| {
        let text = "At $1 + 1 = 2$.\n";
        let names = [SANS, SANS_BOLD, SANS_ITALIC];
        let mut world = half_locked(dir.path(), BuildMode::Build, "", text, &names);
        let math = format!("math {{ math-font: \"Sample Sans 3\"; math-weight: {weight}; }}\n");
        (world.set_source("styles/main.fsty", &format!("{SAMPLE}{math}"))).unwrap();
        let faces = folio::fonts(&world).unwrap();
        let found = folio::faces_to_lock(&world, Target::Pdf, None, None);
        let found = found.unwrap().unwrap().into_iter();
        let names = found.map(|i| faces.faces()[i].postscript_name.to_string());
        names.collect::<Vec<_>>()
    };
    assert_eq!(to_lock("auto"), ["SampleSans3-Regular"]);
    assert_eq!(to_lock("bold"), ["SampleSans3-Regular", "SampleSans3-Bold"]);
}

/// A manifest that declares packages in the directories of these names.
fn with_packages(names: &[&str]) -> String {
    let mut out = format!("{MANIFEST}\n[components]\n");
    for name in names {
        out.push_str(&format!("\"@school/{name}\" = {{ path = \"{name}\" }}\n"));
    }
    out
}

/// A package's name and the font files it carries, by name.
type Carried<'a> = (&'a str, &'a [(&'a str, Vec<u8>)]);

/// A world with packages that carry font files, and text in the family they
/// carry.
fn package_world(packages: &[Carried<'_>]) -> World {
    let names: Vec<&str> = packages.iter().map(|(name, _)| *name).collect();
    let mut world = World::builder()
        .mode(BuildMode::Watch)
        .build(&with_packages(&names), None)
        .unwrap();
    world.set_source("styles/main.fsty", SAMPLE).unwrap();
    world
        .set_source("main.fol", "Plain _italic_ text.\n")
        .unwrap();
    for (name, fonts) in packages {
        let manifest = format!(
            "[package]\nname = \"@school/{name}\"\nversion = \"1.0.0\"\n\
             folio-component = \"1\"\nedition = \"2027\"\n"
        );
        world
            .set_file(&format!("{name}/folio-package.toml"), manifest.into_bytes())
            .unwrap();
        world.set_source(&format!("{name}/lib.fol"), "").unwrap();
        for (file, data) in *fonts {
            world
                .set_file(&format!("{name}/fonts/{file}"), data.clone())
                .unwrap();
        }
    }
    world
}

/// The origin and pin of the face a family's regular text is set in.
fn regular(world: &World) -> (String, Pin) {
    let fonts = folio::fonts(world).unwrap();
    let face = &fonts.faces()[fonts.select("Sample Sans 3", FontVariant::NORMAL).unwrap()];
    (face.origin.to_string(), face.pin)
}

#[test]
fn a_package_carries_its_fonts() {
    let mut world = package_world(&[(
        "theme",
        &[
            ("sans/Regular.otf", sample(SANS)),
            ("sans/Italic.otf", sample(SANS_ITALIC)),
            ("sans/OFL.txt", b"licence".to_vec()),
        ],
    )]);
    let compiled = compile(&world);
    assert_eq!(messages(&compiled), []);
    assert!(compiled.output.is_some());
    // They are among the files the build read, and the licence is not.
    let read = |path: &str| compiled.files.iter().any(|f| f.path.as_str() == path);
    assert!(read("theme/fonts/sans/Italic.otf"));
    assert!(!read("theme/fonts/sans/OFL.txt"));
    assert_eq!(
        regular(&world),
        (
            "the package font `theme/fonts/sans/Regular.otf`".into(),
            Pin::Package
        )
    );

    // The package's hash covers them.
    let hash = |world: &World| folio::loader::package_pins(world).0[0].hash;
    let before = hash(&world);
    world
        .set_file("theme/fonts/sans/Italic.otf", sample(SANS_BOLD))
        .unwrap();
    assert_ne!(hash(&world), before);
    // An edit of a font file reaches the build: its italic is gone.
    assert!(only(&compile(&world)).message.contains("is italic, but"));

    // The project's own font wins.
    world.set_fonts([folio::FontFile::new(
        FontOrigin::Project("fonts/Mine.otf".into()),
        sample(SANS),
    )]);
    assert_eq!(
        regular(&world),
        ("the project font `fonts/Mine.otf`".into(), Pin::Project)
    );

    // A package the project no longer declares gives no fonts.
    world.set_manifest(MANIFEST).unwrap();
    world.set_fonts([]);
    assert!(
        !folio::fonts(&world)
            .unwrap()
            .contains_family("Sample Sans 3")
    );
}

#[test]
fn packages_that_carry_one_family_in_different_files_are_reported() {
    // Another file of the same face: a byte after its last table.
    let mut other = sample(SANS);
    other.push(0);
    let mut world = package_world(&[
        (
            "theme",
            &[("A.otf", sample(SANS)), ("I.otf", sample(SANS_ITALIC))],
        ),
        ("sheets", &[("A.otf", other)]),
    ]);
    let compiled = compile(&world);
    let found = only(&compiled);
    assert_eq!(found.severity, Severity::Warning);
    assert_eq!(found.code.as_deref(), Some("font-clash"));
    assert_eq!(
        found.message,
        "packages `@school/theme` and `@school/sheets` carry different files of the font family \
         `Sample Sans 3`"
    );
    assert_eq!(
        regular(&world).0,
        "the package font `theme/fonts/A.otf`",
        "the first declared"
    );
    // The project's own font settles it.
    world.set_fonts([folio::FontFile::new(
        FontOrigin::Project("fonts/Mine.otf".into()),
        sample(SANS),
    )]);
    assert_eq!(messages(&compile(&world)), []);

    // The same file in both is no difference.
    let world = package_world(&[
        (
            "theme",
            &[("A.otf", sample(SANS)), ("I.otf", sample(SANS_ITALIC))],
        ),
        ("sheets", &[("A.otf", sample(SANS))]),
    ]);
    assert_eq!(messages(&compile(&world)), []);
}

#[test]
fn a_package_font_that_cannot_be_used_is_reported() {
    let world = package_world(&[(
        "theme",
        &[
            ("A.otf", restricted(sample(SANS))),
            ("I.otf", sample(SANS_ITALIC)),
            ("Broken.ttf", b"not a font".to_vec()),
        ],
    )]);
    let found = messages(&compile(&world));
    assert_eq!(found.len(), 2, "{found:?}");
    assert_eq!(
        found[0],
        (
            Severity::Error,
            "the licence of `SampleSans3-Regular` forbids embedding it, so a PDF cannot use it"
                .into()
        )
    );
    assert!(
        found[1]
            .1
            .starts_with("the package font `theme/fonts/Broken.ttf` is not used: "),
        "{found:?}"
    );
}
