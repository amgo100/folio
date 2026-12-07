//! When builds run the leak check without being asked (SPEC §6.4,
//! D-602-1): in CI builds, in strict mode, and in every build of a project
//! with two or more variants in a numbering group unless `[leaks] check =
//! false`; `check = true` turns it on for any project.

use folio::leaks::{LEAK, LEAK_TEXT};
use folio::{BuildMode, Diagnostic, Name, Target, World};

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en\"\n\
                        styles = [\"paper.fsty\"]\n\n\
                        [variants.exam]\ntargets = [\"pdf\"]\n\n\
                        [variants.markscheme]\ntargets = [\"pdf\"]\n";

const GROUP: &str = "\n[numbering-groups.paper]\nvariants = [\"exam\", \"markscheme\"]\n\
                     shared-counters = [\"figure\"]\n";

const STYLE: &str = "figure.answer { display: none; }\n\
                     @variant markscheme { figure.answer { display: block; } }\n";

/// An answer of more than six words, which the paper's subject repeats.
const ANSWER: &str = "The speed is nineteen point six metres per second";

/// A world of a paper that leaks its answer through its subject, with
/// `extra` after the manifest's variants, in a build mode.
fn world(extra: &str, mode: BuildMode) -> World {
    let manifest = format!("{MANIFEST}{extra}");
    let mut world = World::builder().mode(mode).build(&manifest, None).unwrap();
    world.set_source("paper.fsty", STYLE).unwrap();
    world
        .set_source(
            "main.fol",
            &format!(
                "#doc(title: [Forces], subject: \"{ANSWER}\")\n\n\
                 #figure(class: \"answer\")[{ANSWER}.]\n"
            ),
        )
        .unwrap();
    world
}

fn leak_codes(diagnostics: &[Diagnostic]) -> Vec<&str> {
    diagnostics
        .iter()
        .filter_map(|d| d.code.as_deref())
        .filter(|c| [LEAK, LEAK_TEXT].contains(c))
        .collect()
}

/// Whether compiling and checking the exam report the leak.
fn reports_leak(world: &World) -> bool {
    let exam = Name::new("exam").unwrap();
    let compiled = folio::compile(world, Target::Pdf, Some(&exam)).unwrap();
    let checked = folio::check(world, Target::Pdf, Some(&exam)).unwrap();
    let found = leak_codes(&compiled.diagnostics) == [LEAK_TEXT];
    assert_eq!(found, leak_codes(&checked.diagnostics) == [LEAK_TEXT]);
    assert_eq!(found, compiled.has_errors());
    found
}

#[test]
fn a_numbering_group_is_checked_without_asking() {
    let world = world(GROUP, BuildMode::Build);
    assert!(folio::checks_leaks_by_default(&world));
    assert!(reports_leak(&world));
}

#[test]
fn variants_outside_a_group_are_checked_only_when_asked() {
    let world = world("", BuildMode::Build);
    assert!(!folio::checks_leaks_by_default(&world));
    assert!(!reports_leak(&world));

    // A group of one variant shares no numbers with another.
    let one = "\n[numbering-groups.paper]\nvariants = [\"exam\"]\n\
               shared-counters = [\"figure\"]\n";
    let world = self::world(one, BuildMode::Build);
    assert!(!folio::checks_leaks_by_default(&world));
}

#[test]
fn the_manifest_turns_the_check_off_or_on() {
    let off = format!("{GROUP}\n[leaks]\ncheck = false\n");
    let world = world(&off, BuildMode::Build);
    assert!(!folio::checks_leaks_by_default(&world));
    assert!(!reports_leak(&world));

    let world = self::world("\n[leaks]\ncheck = true\n", BuildMode::Build);
    assert!(folio::checks_leaks_by_default(&world));
    assert!(reports_leak(&world));
}

#[test]
fn ci_and_strict_builds_are_checked_whatever_the_manifest_says() {
    let off = format!("{GROUP}\n[leaks]\ncheck = false\n");
    let world = world(&off, BuildMode::Ci);
    assert!(folio::checks_leaks_by_default(&world));
    assert!(reports_leak(&world));

    let strict = format!("{off}\n[formatting]\nmode = \"strict\"\n");
    let world = self::world(&strict, BuildMode::Build);
    assert!(folio::checks_leaks_by_default(&world));
    assert!(reports_leak(&world));
}

#[test]
fn check_must_be_true_or_false() {
    let manifest = format!("{MANIFEST}\n[leaks]\ncheck = \"yes\"\n");
    assert!(World::new(&manifest).is_err());
}
