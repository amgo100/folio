//! The physics component's constants and units, as a project that
//! declares it reads and speaks them (SPEC §13.6, D-1560-1).

use folio::mirror::formula_speech;
use folio::{BuildKey, Target, World};
use folio_component_physics::{constants, units};

fn world(declared: bool, lang: &str, text: &str) -> World {
    let components = if declared {
        "\n[components]\nphysics = {}\nunits = {}\n"
    } else {
        "\n[components]\nunits = {}\n"
    };
    let manifest = format!(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
         lang = \"{lang}\"\nstyles = [\"styles/main.fsty\"]\n{components}"
    );
    let mut world = World::builder().build(&manifest, None).unwrap();
    world
        .set_source(
            "styles/main.fsty",
            "doc { font: \"Source Serif 4\"; font-size: 10pt; }\n",
        )
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

/// Every diagnostic's message, but the lockfile's.
fn diagnostics(world: &World) -> Vec<String> {
    folio::compile(world, Target::Pdf, None)
        .unwrap()
        .diagnostics
        .iter()
        .filter(|d| d.code.as_deref() != Some("package-pin"))
        .map(|d| d.message.to_string())
        .collect()
}

fn spoken(world: &World, text: &str, at: &str) -> String {
    let key = BuildKey {
        target: Target::Pdf,
        variant: None,
        version: None,
    };
    formula_speech(world, &key, "main.fol", text.find(at).unwrap())
        .unwrap()
        .unwrap()
}

#[test]
fn every_constant_and_unit_is_in_the_registry() {
    // Each constant in every form, and each unit in a quantity: no
    // declaration is left out, and every one reads.
    let mut text = String::new();
    for constant in constants() {
        text.push_str(&format!(
            "$constant(\"{0}\", show: \"both\")$ #constant(\"{0}\")\n\n",
            constant.name
        ));
    }
    for unit in units() {
        text.push_str(&format!("$qty(2, \"{}\")$\n\n", unit.symbol));
    }
    let world = world(true, "en-GB", &text);
    assert_eq!(diagnostics(&world), Vec::<String>::new());
}

#[test]
fn constants_and_units_are_spoken() {
    let text = "$constant(\"N_A\", show: \"both\", digits: 3)$ and $qty(4.2, \"ly\")$\n";
    let world = world(true, "en-GB", text);
    assert_eq!(
        spoken(&world, text, "constant"),
        "Avogadro constant equals 6.02 times ten to the power 23 per mole"
    );
    assert_eq!(spoken(&world, text, "qty"), "4.2 light-years");
    let world = world_pl(text);
    assert_eq!(spoken(&world, text, "qty"), "4,2 roku świetlnego");
}

fn world_pl(text: &str) -> World {
    world(true, "pl", text)
}

#[test]
fn a_project_that_does_not_declare_it_has_no_constants() {
    let world = world(false, "en-GB", "$constant(\"g\")$\n");
    let messages = diagnostics(&world);
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(messages[0].contains("no constant `g`"), "{messages:?}");
}
