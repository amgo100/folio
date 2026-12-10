//! Packages pinned in `folio.lock` by version and content hash (SPEC §3.6,
//! §4.1): an unlocked package is a warning (an error in CI), and a package
//! whose version or files changed since it was locked fails the build until
//! it is locked again.

use folio::loader::package_pins;
use folio::{BuildMode, Diagnostic, Lockfile, Severity, Target, World};

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\n\
                        [components]\n\"@school/house\" = { path = \"house\" }\n";

const PACKAGE: &str = "[package]\nname = \"@school/house\"\nversion = \"1.0.0\"\n\
                       folio-component = \"1\"\nedition = \"2027\"\n";

const LIB: &str = "#element callout() {\n  kind: block\n}\n";

fn world(lockfile: Option<&str>, mode: BuildMode) -> World {
    let mut world = World::builder()
        .mode(mode)
        .build(MANIFEST, lockfile)
        .unwrap();
    world
        .set_file("house/folio-package.toml", PACKAGE.as_bytes().to_vec())
        .unwrap();
    world.set_source("house/lib.fol", LIB).unwrap();
    world.set_source("main.fol", "#callout[Text.]\n").unwrap();
    world
}

/// The lockfile that locks the world's packages as they are.
fn locked(world: &World) -> String {
    let (pins, problems) = package_pins(world);
    assert!(problems.is_empty(), "{problems:?}");
    let mut lock = world.lockfile().clone();
    for pin in pins {
        lock.set_component(pin.name, pin.version, pin.hash);
    }
    lock.to_text()
}

fn pin_diagnostics(world: &World) -> Vec<Diagnostic> {
    folio::compile(world, Target::Pdf, None)
        .unwrap()
        .diagnostics
        .iter()
        .filter(|d| d.code.as_deref() == Some("package-pin"))
        .cloned()
        .collect()
}

#[test]
fn an_unlocked_package_is_a_warning_and_an_error_in_ci() {
    let found = pin_diagnostics(&world(None, BuildMode::Build));
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].severity, Severity::Warning);
    assert_eq!(
        found[0].message,
        "package `@school/house` is not locked in `folio.lock`, so the output depends on \
         whatever its directory holds"
    );
    let found = pin_diagnostics(&world(None, BuildMode::Ci));
    assert_eq!(found[0].severity, Severity::Error);
    assert!(pin_diagnostics(&world(None, BuildMode::Watch)).is_empty());
}

#[test]
fn a_locked_package_builds_and_the_lockfile_round_trips() {
    let text = locked(&world(None, BuildMode::Build));
    assert!(text.contains(
        "[[component]]\nname = \"@school/house\"\nversion = \"1.0.0\"\nhash = \"sha256:"
    ));
    let world = world(Some(&text), BuildMode::Ci);
    assert!(pin_diagnostics(&world).is_empty());
    // Written again from what it reads, it is the same text.
    let parsed = Lockfile::parse(&text, World::LOCKFILE).unwrap();
    assert_eq!(parsed.to_text(), text);
    assert_eq!(locked(&world), text);
}

#[test]
fn an_edited_package_fails_until_it_is_locked_again() {
    let text = locked(&world(None, BuildMode::Build));
    let mut world = world(Some(&text), BuildMode::Build);
    world
        .set_source("house/lib.fol", &format!("{LIB}// A comment.\n"))
        .unwrap();
    let found = pin_diagnostics(&world);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].severity, Severity::Error);
    assert_eq!(
        found[0].message,
        "the files of package `@school/house` changed since it was locked at version 1.0.0"
    );
    // A new file in the package changes it too.
    let mut added = self::world(Some(&text), BuildMode::Build);
    added.set_file("house/data.csv", b"a,b\n".to_vec()).unwrap();
    assert_eq!(pin_diagnostics(&added).len(), 1);

    // A new version.
    world
        .set_file(
            "house/folio-package.toml",
            PACKAGE.replace("1.0.0", "1.1.0").into_bytes(),
        )
        .unwrap();
    let found = pin_diagnostics(&world);
    assert_eq!(
        found[0].message,
        "package `@school/house` is locked at version 1.0.0, but its manifest gives 1.1.0"
    );

    // Locked again, it builds.
    let again = locked(&world);
    world.set_lockfile(Some(&again)).unwrap();
    assert!(pin_diagnostics(&world).is_empty());
    assert!(
        !folio::compile(&world, Target::Pdf, None)
            .unwrap()
            .has_errors()
    );
}

#[test]
fn a_lock_of_an_undeclared_component_is_a_warning() {
    let text = locked(&world(None, BuildMode::Build)).replace("@school/house", "@school/gone");
    let world = world(Some(&text), BuildMode::Build);
    let messages: Vec<String> = pin_diagnostics(&world)
        .iter()
        .map(|d| d.message.to_string())
        .collect();
    assert!(
        messages.contains(
            &"`folio.lock` locks component `@school/gone`, which the project does not declare"
                .to_string()
        ),
        "{messages:?}"
    );
}

/// A component declared by version has no registry to come from.
#[test]
fn a_component_by_version_says_there_is_no_registry() {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\n\
                    [components]\ncircuits = { version = \"0.3\" }\n";
    let mut world = World::builder().build(manifest, None).unwrap();
    world.set_source("main.fol", "Text.\n").unwrap();
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    let found = compiled
        .diagnostics
        .iter()
        .find(|d| d.message == "component `circuits` cannot be loaded")
        .expect("an error");
    assert_eq!(found.severity, Severity::Error);
    assert!(found.hints[0].starts_with("components are not resolved from a registry yet"));
}

/// Watch mode keeps no output and checks a package's version only.
#[test]
fn watch_mode_checks_versions_only() {
    let text = locked(&world(None, BuildMode::Build));
    let mut world = world(Some(&text), BuildMode::Watch);
    world
        .set_source("house/lib.fol", &format!("{LIB}// A comment.\n"))
        .unwrap();
    assert!(pin_diagnostics(&world).is_empty());
    world
        .set_file(
            "house/folio-package.toml",
            PACKAGE.replace("1.0.0", "2.0.0").into_bytes(),
        )
        .unwrap();
    assert_eq!(pin_diagnostics(&world).len(), 1);
}

/// Removing a component's lock removes the bindings that name it, which a
/// lockfile may not keep without the lock.
#[test]
fn removing_a_lock_removes_its_bindings() {
    let text = locked(&world(None, BuildMode::Build));
    let text = format!("{text}\n[bindings.elements]\ncallout = \"@school/house\"\n");
    let mut lock = Lockfile::parse(&text, World::LOCKFILE).unwrap();
    assert!(lock.remove_component("@school/house"));
    assert!(lock.bindings.elements.is_empty());
    Lockfile::parse(&lock.to_text(), World::LOCKFILE).unwrap();
}

/// A checkout that ends lines with a carriage return too hashes as one
/// with line feeds alone, so a lock made on one platform holds on another.
#[test]
fn line_endings_do_not_change_the_hash() {
    let text = locked(&world(None, BuildMode::Build));
    let mut crlf = world(Some(&text), BuildMode::Build);
    crlf.set_source("house/lib.fol", &LIB.replace('\n', "\r\n"))
        .unwrap();
    assert!(pin_diagnostics(&crlf).is_empty());
}
