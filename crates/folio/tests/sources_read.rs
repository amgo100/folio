//! The sources a build reads, found without styling or laying it out
//! (`folio::sources_read`, #731), for `folio fmt`: the same `.fol` and
//! `.fsty` files that checking the build reads, but for the overrides
//! sheet, which the cascade reads.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use folio::loader::Loader;
use folio::{FileKind, FileRead, World};

/// The corpus directory.
fn corpus() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus")
}

/// A corpus project, read by the loader as `folio fmt` reads it.
fn project(dir: &Path) -> World {
    let mut loader = Loader::new(dir).unwrap();
    let mut world = loader.world(World::builder()).unwrap();
    loader.load(&mut world, &mut Vec::new()).unwrap();
    world
}

/// The `.fol` and `.fsty` files among `files`.
fn sources(files: &[FileRead]) -> BTreeSet<String> {
    files
        .iter()
        .filter(|f| matches!(f.kind, FileKind::Content | FileKind::Stylesheet))
        .map(|f| f.path.as_str().to_owned())
        .collect()
}

#[test]
fn every_corpus_build_reads_the_sources_its_check_reads() {
    let mut projects: Vec<PathBuf> = fs::read_dir(corpus())
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.join("folio.toml").exists())
        .collect();
    projects.sort();
    assert!(!projects.is_empty());
    for dir in projects {
        let world = project(&dir);
        let overrides = world
            .manifest()
            .formatting
            .overrides_sheet
            .as_ref()
            .map(|sheet| sheet.v.as_str().to_owned());
        for build in world.versioned_builds() {
            let (files, diagnostics) = folio::sources_read(&world, &build).unwrap();
            let checked = folio::check_versioned(
                &world,
                build.target,
                build.variant.as_ref(),
                build.version.as_ref(),
            )
            .unwrap();
            let mut expected = sources(&checked.files);
            if let Some(sheet) = &overrides {
                expected.remove(sheet);
            }
            assert_eq!(sources(&files), expected, "{} {build:?}", dir.display());
            // Its diagnostics are among the check's.
            for diagnostic in &diagnostics {
                assert!(
                    checked.diagnostics.contains(diagnostic),
                    "{} {build:?}: {diagnostic:?}",
                    dir.display()
                );
            }
        }
    }
}

#[test]
fn files_named_after_an_error_are_read_too() {
    // An include names its file literally, so the file is found from the
    // sources' text, even where an error stops the code that includes it.
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source(
            "main.fol",
            "#include \"a.fol\"\n#{ nosuch(); include \"b.fol\" }\n",
        )
        .unwrap();
    world.set_source("a.fol", "A\n").unwrap();
    world.set_source("b.fol", "B\n").unwrap();
    world.set_source("draft.fol", "C\n").unwrap();
    let build = world.versioned_builds().remove(0);
    let (files, diagnostics) = folio::sources_read(&world, &build).unwrap();
    let read: Vec<_> = sources(&files).into_iter().collect();
    assert_eq!(read, ["a.fol", "b.fol", "main.fol"]);
    assert!(
        diagnostics.iter().any(|d| d.message.contains("nosuch")),
        "{diagnostics:?}"
    );
    // A missing include is the file search's error, and the check's too.
    world
        .set_source("main.fol", "#include \"gone.fol\"\n")
        .unwrap();
    let (_, diagnostics) = folio::sources_read(&world, &build).unwrap();
    let checked = folio::check(&world, folio::Target::Pdf, None).unwrap();
    let missing: Vec<_> = diagnostics
        .iter()
        .filter(|d| d.is_error() && d.message.contains("gone.fol"))
        .collect();
    assert!(!missing.is_empty(), "{diagnostics:?}");
    for diagnostic in missing {
        assert!(checked.diagnostics.contains(diagnostic), "{diagnostic:?}");
    }
}
