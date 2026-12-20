//! The unit registry (SPEC §8.1, §3.2, D-1560-1, D-1560-2): units,
//! prefixes and named constants a component adds to the SI set, read by
//! quantities, `constant(..)` and speech.

use folio::mirror::formula_speech;
use folio::{BuildKey, Target, World};

const PACKAGE: &str = "\
[package]
name = \"@school/measures\"
version = \"1.0.0\"
folio-component = \"1\"
edition = \"2027\"

[units.pc]
names = [\"parsec\"]
en = \"parsec\"
pl = [\"parsek\", \"parseka\", \"parseki\", \"parseków\", \"parsek\"]

[units.ly]
names = [\"lightyear\"]
prefixed-names = true
en = \"light-year\"

[prefixes.X]
names = [\"xenna\"]
en = \"xenna\"

[constants.g]
symbol = \"g\"
value = \"9.81\"
unit = \"m s^-2\"
en = \"acceleration of free fall\"
pl = \"przyspieszenie ziemskie\"

[constants.N_A]
subscript = \"A\"
value = \"6.02214076e23\"
unit = \"mol^-1\"
en = \"Avogadro constant\"
";

fn world_with(package: &str, lang: &str, text: &str) -> World {
    let manifest = format!(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
         lang = \"{lang}\"\nstyles = [\"styles/main.fsty\"]\n\n\
         [components]\nunits = {{}}\n\"@school/measures\" = {{ path = \"units\" }}\n"
    );
    let mut world = World::builder().build(&manifest, None).unwrap();
    world
        .set_file("units/folio-package.toml", package.as_bytes().to_vec())
        .unwrap();
    world.set_source("units/lib.fol", "").unwrap();
    world
        .set_source(
            "styles/main.fsty",
            "doc { font: \"Source Serif 4\"; font-size: 10pt; }\n",
        )
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

fn world(text: &str) -> World {
    world_with(PACKAGE, "en-GB", text)
}

fn pdf() -> BuildKey {
    BuildKey {
        target: Target::Pdf,
        variant: None,
        version: None,
    }
}

/// Every diagnostic's message and hints, joined, but the lockfile's.
fn diagnostics(world: &World) -> Vec<String> {
    folio::compile(world, Target::Pdf, None)
        .unwrap()
        .diagnostics
        .iter()
        .filter(|d| d.code.as_deref() != Some("package-pin"))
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

fn spoken(text: &str, at: &str) -> String {
    spoken_in(&world(text), text, at)
}

fn spoken_in(world: &World, text: &str, at: &str) -> String {
    let at = text.find(at).unwrap();
    formula_speech(world, &pdf(), "main.fol", at)
        .unwrap()
        .unwrap()
}

#[test]
fn a_component_s_units_are_read_and_spoken() {
    let text = "A star $qty(2.5, \"pc\")$ away, or $qty(4, \"kly\")$.\n";
    let world = world(text);
    assert_eq!(diagnostics(&world), Vec::<String>::new());
    assert_eq!(spoken_in(&world, text, "2.5"), "2.5 parsecs");
    assert_eq!(spoken_in(&world, text, "4,"), "4 kilolight-years");
}

#[test]
fn a_unit_s_name_is_read_as_its_symbol() {
    let text = "$qty(2.5, \"klightyear\")$, $qty(3, \"xennam\")$ and $qty(7, \"parsec\")$\n";
    let world = world(text);
    assert_eq!(diagnostics(&world), Vec::<String>::new());
    assert_eq!(spoken_in(&world, text, "2.5"), "2.5 kilolight-years");
    assert_eq!(spoken_in(&world, text, "3,"), "3 xennametres");
    assert_eq!(spoken_in(&world, text, "7,"), "7 parsecs");
}

#[test]
fn polish_speech_takes_the_declared_forms() {
    let text = "$qty(5, \"pc\")$\n";
    let world = world_with(PACKAGE, "pl", text);
    assert_eq!(spoken_in(&world, text, "5"), "5 parseków");
    // A unit without Polish words says its English name, in English's
    // number: a fraction is plural.
    let text = "$qty(2.5, \"ly\")$\n";
    let world = world_with(PACKAGE, "pl", text);
    let said = spoken_in(&world, text, "2");
    assert!(said.ends_with("light-years"), "{said}");
}

#[test]
fn a_name_no_unit_has_is_still_an_error() {
    let text = "$qty(2, \"xparsec\")$ $qty(2, \"kparsec\")$\n";
    let messages = diagnostics(&world(text));
    assert_eq!(messages.len(), 2, "{messages:?}");
}

#[test]
fn without_a_component_there_are_no_constants() {
    let empty = "[package]\nname = \"@school/measures\"\nversion = \"1.0.0\"\n\
                 folio-component = \"1\"\nedition = \"2027\"\n";
    let messages = diagnostics(&world_with(empty, "en-GB", "$constant(\"g\")$\n"));
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(messages[0].contains("to `[components]`"), "{messages:?}");
}

#[test]
fn a_constant_shows_its_value_its_symbol_or_both() {
    let text = "$constant(\"g\")$, #constant(\"g\", show: \"symbol\"), \
                $constant(\"g\", show: \"both\", digits: 2)$ and \
                #constant(\"N_A\", show: \"both\", digits: 3).\n";
    let world = world(text);
    assert_eq!(diagnostics(&world), Vec::<String>::new());
    assert_eq!(
        spoken_in(&world, text, "\"g\")$"),
        "9.81 metres per second squared"
    );
    assert_eq!(
        spoken_in(&world, text, "\"g\", show: \"symbol\""),
        "acceleration of free fall"
    );
    assert_eq!(
        spoken_in(&world, text, "\"g\", show: \"both\""),
        "acceleration of free fall equals 9.8 metres per second squared"
    );
    let said = spoken_in(&world, text, "\"N_A\"");
    assert!(said.starts_with("Avogadro constant equals 6.02"), "{said}");
}

#[test]
fn an_unknown_constant_is_an_error_with_a_hint() {
    let messages = diagnostics(&world("$constant(\"G\")$ #constant(\"gg\")\n"));
    assert_eq!(messages.len(), 2, "{messages:?}");
    assert!(messages[0].contains("no constant `G`"), "{messages:?}");
    assert!(
        messages[1].contains("no constant `gg` | did you mean `g`?"),
        "{messages:?}"
    );
    assert!(spoken("$constant(\"g\")$\n", "constant").contains("9.81"));
}

#[test]
fn a_bad_show_or_digits_is_an_error() {
    let messages = diagnostics(&world(
        "$constant(\"g\", show: \"name\")$ #constant(\"g\", show: \"symbol\", digits: 2)\n",
    ));
    assert_eq!(messages.len(), 2, "{messages:?}");
}

#[test]
fn a_clash_with_the_si_set_is_an_error_at_the_component() {
    let package = format!("{PACKAGE}\n[units.m]\nen = \"mile\"\n");
    let messages = diagnostics(&world_with(&package, "en-GB", "$qty(3, \"m\")$\n"));
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(
        messages[0].contains("unit `m` of `@school/measures` is left out"),
        "{messages:?}"
    );
    // The core's metre stands.
    let text = "$qty(3, \"m\")$\n";
    assert_eq!(
        spoken_in(&world_with(&package, "en-GB", text), text, "3"),
        "3 metres"
    );
}

#[test]
fn a_lone_constant_symbol_is_a_formula_in_word() {
    // A quantity alone is its text in Word (D-969-1); one that shows a
    // constant's symbol stays a formula (D-1560-2).
    let world = world("Take #constant(\"g\", show: \"both\") and #constant(\"g\").\n");
    let compiled = folio::compile(&world, Target::Docx, None).unwrap();
    let bytes = compiled.output.expect("a document");
    let document = folio_ooxml_text(&bytes);
    assert_eq!(document.matches("<m:oMath ").count(), 1, "{document}");
}

/// The text of `word/document.xml` in a written package.
fn folio_ooxml_text(bytes: &[u8]) -> String {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut file = archive.by_name("word/document.xml").unwrap();
    let mut text = String::new();
    std::io::Read::read_to_string(&mut file, &mut text).unwrap();
    text
}

#[test]
fn a_constant_the_manifest_cannot_read_is_an_error() {
    let package = format!("{PACKAGE}\n[constants.h]\nsymbol = \"h\"\nvalue = \"six\"\n");
    let messages = diagnostics(&world_with(&package, "en-GB", "Text.\n"));
    assert_eq!(messages.len(), 1, "{messages:?}");
    let package = format!("{PACKAGE}\n[units.Z]\npl = [\"a\", \"b\", \"c\", \"d\", \"e\"]\n");
    let messages = diagnostics(&world_with(&package, "en-GB", "Text.\n"));
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(messages[0].contains("`pl` needs `en`"), "{messages:?}");
    let package = format!("{PACKAGE}\n[units.\"two words\"]\nen = \"x\"\n");
    let messages = diagnostics(&world_with(&package, "en-GB", "Text.\n"));
    assert_eq!(messages.len(), 1, "{messages:?}");
}

#[test]
fn a_component_s_errors_are_reported_without_a_quantity() {
    let package = format!("{PACKAGE}\n[units.ohm]\nen = \"other ohm\"\n");
    let messages = diagnostics(&world_with(&package, "en-GB", "Text.\n"));
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(
        messages[0].contains("`ohm` is already a unit's name"),
        "{messages:?}"
    );
    // A prefix's name of one letter is refused when the package registers.
    let package = format!("{PACKAGE}\n[prefixes.Ki]\nnames = [\"b\"]\n");
    let messages = diagnostics(&world_with(&package, "en-GB", "Text.\n"));
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(messages[0].contains("at least two"), "{messages:?}");
}

#[test]
fn a_name_the_registry_already_reads_is_refused() {
    // `km` is a prefixed metre; a unit named so would change it. A unit's
    // symbol may be a prefix's (`d`, a day), which is read as letters.
    let package = format!("{PACKAGE}\n[units.X]\nnames = [\"km\"]\n\n[units.d]\nen = \"day\"\n");
    let text = "$qty(5, \"km\")$ $qty(3, \"d\")$\n";
    let world = world_with(&package, "en-GB", text);
    let messages = diagnostics(&world);
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(
        messages[0].contains("`km` is already read otherwise"),
        "{messages:?}"
    );
    assert_eq!(spoken_in(&world, text, "5"), "5 kilometres");
    assert_eq!(spoken_in(&world, text, "3"), "3 days");
}

#[test]
fn names_that_would_change_or_hide_a_unit_are_refused() {
    let cases = [
        "[units.inch]\nnames = [\"in\"]\n",
        "[units.Z]\nnames = [\"z\"]\n",
        "[prefixes.Y]\nnames = [\"mi\"]\n",
        "[prefixes.Y]\nnames = [\"in\"]\n",
        "[prefixes.Y]\nnames = [\"kg\"]\n",
        "[units.micron]\nen = \"micron\"\n",
        "[units.nm]\nen = \"nautical mile\"\n",
    ];
    for case in cases {
        let package = format!("{PACKAGE}\n{case}");
        let text = "$qty(5, \"min\")$\n";
        let world = world_with(&package, "en-GB", text);
        let messages = diagnostics(&world);
        assert_eq!(messages.len(), 1, "{case}: {messages:?}");
        assert!(messages[0].contains("is left out"), "{case}: {messages:?}");
        assert_eq!(spoken_in(&world, text, "5"), "5 minutes", "{case}");
    }
}

#[test]
fn a_constant_s_unit_may_be_the_package_s_own() {
    let package = format!(
        "{PACKAGE}\n[constants.d_sun]\nsymbol = \"d\"\nvalue = \"1.6e-5\"\nunit = \"lightyear\"\n"
    );
    let text = "$constant(\"d_sun\")$\n";
    let world = world_with(&package, "en-GB", text);
    assert_eq!(diagnostics(&world), Vec::<String>::new());
    let said = spoken_in(&world, text, "constant");
    assert!(said.ends_with("light-years"), "{said}");
}
