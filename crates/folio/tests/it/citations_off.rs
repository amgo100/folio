//! A compiler built without the Cargo feature `citations` (SPEC §2.2,
//! D-1565-1): each citation and bibliography the variant shows is a
//! `citations-unavailable` error, a citation shows `??`, a bibliography
//! lists nothing, and `bib()` fails with the same words. `scripts/check.sh
//! --full` runs it: `cargo test -p folio --no-default-features --test it
//! citations_off::`.

use folio::{Registry, Severity, Target, World};

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en\"\n";

const BIB: &str = "@book{newton, author = {Newton, Isaac}, title = {Principia}, year = {1687}}\n";

fn world(text: &str) -> World {
    let mut world = World::builder()
        .components(Registry::new())
        .build(MANIFEST, None)
        .unwrap();
    world.set_file("refs.bib", BIB.as_bytes().to_vec()).unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

/// The code and severity of each diagnostic of the PDF build.
fn diagnostics(world: &World) -> Vec<(Severity, Option<String>, String)> {
    folio::compile(world, Target::Pdf, None)
        .unwrap()
        .diagnostics
        .iter()
        .map(|d| {
            (
                d.severity,
                d.code.as_ref().map(ToString::to_string),
                d.message.to_string(),
            )
        })
        .collect()
}

#[test]
fn citations_and_bibliographies_are_errors() {
    let world = world("Gravity #cite(<newton>).\n\n#bibliography(\"refs.bib\")\n");
    let unavailable: Vec<_> = diagnostics(&world)
        .into_iter()
        .filter(|(_, code, _)| code.as_deref() == Some("citations-unavailable"))
        .collect();
    assert_eq!(unavailable.len(), 2, "{unavailable:?}");
    assert!(unavailable.iter().all(|(severity, _, message)| {
        *severity == Severity::Error && message.contains("citations")
    }));
    let resolution = folio::resolve(&world, Target::Pdf, None).unwrap().unwrap();
    assert_eq!(resolution.citations[0].text, "??");
    assert!(resolution.bibliographies[0].entries.is_empty());
}

#[test]
fn bib_fails() {
    let world = world("#bib(\"refs.bib\").len()\n");
    let errors: Vec<_> = diagnostics(&world)
        .into_iter()
        .filter(|(severity, ..)| *severity == Severity::Error)
        .collect();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0].1.as_deref(), Some("citations-unavailable"));
    assert!(errors[0].2.contains("cannot set citations"), "{errors:?}");
}
