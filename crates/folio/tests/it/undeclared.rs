//! First-party components a project does not declare (SPEC §3.6,
//! D-1557-1): their names are unbound, and each use is a diagnostic that
//! names the component and the line of `folio.toml` to add, with a fix
//! that adds it.

use folio::{Target, World};

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en-GB\"\nstyles = [\"main.fsty\"]\n";

/// The `component-undeclared` diagnostics of a build of `main` and
/// `sheet`: each message, whether it is an error, and the text each fix
/// inserts.
fn undeclared(main: &str, sheet: &str) -> Vec<(String, bool, Vec<String>)> {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("main.fol", main).unwrap();
    world.set_source("main.fsty", sheet).unwrap();
    folio::compile(&world, Target::Pdf, None)
        .unwrap()
        .diagnostics
        .iter()
        .filter(|d| d.code.as_deref() == Some("component-undeclared"))
        .map(|d| {
            assert_eq!(d.hints.as_slice(), [d.hints[0].clone()], "one hint: {d:?}");
            assert!(d.hints[0].starts_with("add `"), "{d:?}");
            let fixes = d
                .fixes
                .iter()
                .flat_map(|f| f.edits.iter().map(|e| e.replacement.to_string()))
                .collect();
            (
                d.message.to_string(),
                d.severity == folio::Severity::Error,
                fixes,
            )
        })
        .collect()
}

#[test]
fn an_undeclared_element_in_content_is_an_error_with_a_fix() {
    let found = undeclared("#question(marks: 2)[Find it.]\n", "");
    assert_eq!(
        found,
        [(
            "`question` is an element of the `exam` component, which folio.toml does not declare"
                .to_owned(),
            true,
            vec!["\n[components]\nexam = {}\n".to_owned()],
        )]
    );
}

#[test]
fn an_undeclared_namespace_in_content_is_an_error() {
    let found = undeclared("Total: #exam.total-marks().\n", "");
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0]
            .0
            .starts_with("`exam` is the namespace of the `exam` component"),
        "{found:?}"
    );
}

#[test]
fn stylesheets_name_the_component_of_an_undeclared_name() {
    let found = undeclared(
        "Text.\n",
        "question { color: #c00000; }\n\
         exam.part { color: #c00000; }\n\
         doc { multicol.columns: 2; }\n",
    );
    let messages: Vec<&str> = found.iter().map(|(m, _, _)| m.as_str()).collect();
    assert_eq!(
        messages,
        [
            "`question` is an element of the `exam` component, which folio.toml does not \
             declare; the rule matches nothing",
            "`exam.part` is an element of the `exam` component, which folio.toml does not \
             declare; the rule matches nothing",
            "`multicol.columns` is a property of the `multicol` component, which folio.toml \
             does not declare",
        ],
        "{found:?}"
    );
    assert!(
        found.iter().all(|(_, _, fixes)| fixes.len() == 1),
        "{found:?}"
    );
}

#[test]
fn undeclared_page_furniture_is_an_error() {
    let found = undeclared("Text.\n", "page footer { content: turn-over(); }\n");
    assert_eq!(
        found,
        [(
            "`turn-over()` is a page-furniture function of the `exam` component, which \
             folio.toml does not declare"
                .to_owned(),
            true,
            vec!["\n[components]\nexam = {}\n".to_owned()],
        )]
    );
}

/// A selector `plot.legend` on the project's own `plot` element, in a
/// project that does not declare the plot component, is that element
/// with a class, not the component's element.
#[test]
fn an_element_of_the_project_keeps_its_class_selector() {
    let found = undeclared(
        "#element plot() {\n  kind: block\n}\n\n#plot(class: \"legend\")[Mine.]\n",
        "plot.legend { color: #c00000; }\n",
    );
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn a_declared_component_has_no_such_diagnostics() {
    let mut world = World::new(&format!(
        "{MANIFEST}\n[components]\nexam = {{}}\nmulticol = {{}}\n"
    ))
    .unwrap();
    world
        .set_source("main.fol", "#question(marks: 2)[Find it.]\n")
        .unwrap();
    world
        .set_source(
            "main.fsty",
            "question { color: #c00000; }\nexam.part { color: #c00000; }\ndoc { multicol.columns: 2; }\n",
        )
        .unwrap();
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    assert!(
        compiled
            .diagnostics
            .iter()
            .all(|d| d.code.as_deref() != Some("component-undeclared")),
        "{:?}",
        compiled.diagnostics
    );
}
