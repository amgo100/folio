//! Namespaces across components and packages (SPEC §3.6, §5.5): a name
//! bound in `folio.lock` keeps its meaning when another component adds it,
//! with a warning that names the qualified forms, and a strict project is
//! warned of a package declared `local`.

use folio::{Diagnostic, Severity, Target, World};

const PACKAGE: &str = "[package]\nname = \"@school/house\"\nversion = \"1.0.0\"\n\
                       folio-component = \"1\"\nedition = \"2027\"\n";

fn world(formatting: &str, package: &str, lib: &str, lockfile: Option<&str>) -> World {
    let manifest = format!(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\n\
         [components]\nexam = {{}}\n\"@school/house\" = {{ path = \"house\" }}\n{formatting}"
    );
    let mut world = World::builder().build(&manifest, lockfile).unwrap();
    world
        .set_file("house/folio-package.toml", package.as_bytes().to_vec())
        .unwrap();
    world.set_source("house/lib.fol", lib).unwrap();
    world
        .set_source("main.fol", "#question(marks: 2)[A ball is thrown.]\n")
        .unwrap();
    world
}

fn with_code<'a>(found: &'a [Diagnostic], code: &str) -> Vec<&'a Diagnostic> {
    found
        .iter()
        .filter(|d| d.code.as_deref() == Some(code))
        .collect()
}

fn diagnostics(world: &World) -> Vec<Diagnostic> {
    folio::compile(world, Target::Pdf, None)
        .unwrap()
        .diagnostics
        .to_vec()
}

/// After an upgrade of the package adds `question`, the name bound to the
/// exam component keeps meaning `exam.question`, with a warning.
#[test]
fn a_bound_name_keeps_its_meaning_after_a_clash() {
    let lib = "#element question(marks: int = 0) {\n  kind: block\n}\n";
    let lockfile = "version = 1\n\n[bindings.elements]\nquestion = \"exam\"\n";
    let world = world("", PACKAGE, lib, Some(lockfile));
    let found = diagnostics(&world);
    let clashes = with_code(&found, "binding-clash");
    assert_eq!(clashes.len(), 1, "{found:?}");
    assert_eq!(clashes[0].severity, Severity::Warning);
    assert_eq!(
        clashes[0].message,
        "the element `question` is bound to component `exam`, and component `@school/house` \
         now has one too"
    );
    assert!(
        clashes[0].hints[0].contains("write `exam.question` or `house.question` where it is used"),
        "{:?}",
        clashes[0].hints
    );
    // It is still the exam's question, and no ambiguity error.
    assert!(
        !found.iter().any(|d| d.severity == Severity::Error),
        "{found:?}"
    );
    let styled = folio::styles(&world, Target::Pdf, None).unwrap().unwrap();
    let exam_questions = styled
        .nodes()
        .into_iter()
        .filter(|n| {
            matches!(&n.name, folio::style::NodeName::Element(q)
            if q.name.as_str() == "question"
                && q.namespace.as_ref().map(|n| n.as_str()) == Some("exam"))
        })
        .count();
    assert_eq!(exam_questions, 1);

    // Without the binding, the unqualified name is ambiguous.
    let world = self::world("", PACKAGE, lib, None);
    assert!(
        diagnostics(&world)
            .iter()
            .any(|d| d.severity == Severity::Error),
        "an unqualified clash without a binding is an error"
    );
}

#[test]
fn a_strict_project_is_warned_of_a_local_package() {
    let lib = "#element callout() {\n  kind: block\n}\n";
    let local = format!("{PACKAGE}formatting = \"local\"\n");
    let strict = "\n[formatting]\nmode = \"strict\"\n";
    let found = diagnostics(&world(strict, &local, lib, None));
    let warned = with_code(&found, "component-formatting");
    assert_eq!(warned.len(), 1, "{found:?}");
    assert_eq!(
        warned[0].message,
        "package `@school/house` is declared `local`: it relies on local overrides, which this \
         strict project does not allow"
    );
    // Allowed, in a local project, or declared strict: no warning. A
    // package that gives no mode is `local` (D-1148-1).
    let declared_strict = format!("{PACKAGE}formatting = \"strict\"\n");
    let allowed = "\n[formatting]\nmode = \"strict\"\nallow-local-packages = true\n";
    for (formatting, package) in [(allowed, &local), ("", &local), (strict, &declared_strict)] {
        let found = diagnostics(&world(formatting, package, lib, None));
        assert!(
            with_code(&found, "component-formatting").is_empty(),
            "{found:?}"
        );
    }
}
