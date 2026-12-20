//! The project templates (SPEC §12.1, §12.4): `folio new` writes one into a
//! folder, and an editor such as Folio Studio starts a project from one.
//!
//! The core's own are `notes` (decision recorded: D-74-2 = A) and `slides`,
//! a lesson's slides as step pages and a PowerPoint deck, with its handout
//! as a PDF and a Word document. Components offer more through the
//! project-template extension point (SPEC §3.2, D-1564-1): the exam
//! component offers `exam`, a question paper with its mark scheme. A list
//! of templates is the core's, then each registered component's in the
//! order the components were registered. Templates use only bundled fonts
//! and first-party components, so they need no `folio.lock` and build
//! without a network. Each manifest pins this compiler
//! ([`crate::VERSION`]).

use ecow::EcoString;
use folio_component::{COMPILER_PLACEHOLDER, ComponentName, Registry};

/// A project template.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Template {
    /// Its name, as `folio new` takes it.
    pub name: EcoString,
    /// What it makes, in a few words: "a question paper and its mark scheme".
    pub what: EcoString,
    /// The component that offers it, or `None` for the core's own.
    pub component: Option<ComponentName>,
    /// Its files, each a path in the project, `/` between parts, and its
    /// text, in which `{compiler}` stands for the compiler version the
    /// manifest pins; [`Template::files`] writes it in.
    raw: Vec<(EcoString, EcoString)>,
}

impl Template {
    /// Its files, each a path in the project and its text, the manifest
    /// first, pinned to this compiler.
    pub fn files(&self) -> Vec<(EcoString, String)> {
        self.raw
            .iter()
            .map(|(path, text)| {
                (
                    path.clone(),
                    text.replace(COMPILER_PLACEHOLDER, crate::VERSION)
                        .to_string(),
                )
            })
            .collect()
    }
}

/// A template of the core's own: its name, what it makes, and its files,
/// each a path and its text.
type CoreTemplate = (
    &'static str,
    &'static str,
    &'static [(&'static str, &'static str)],
);

/// The core's own templates, in the order a list shows them.
const CORE: &[CoreTemplate] = &[
    (
        "notes",
        "notes",
        &[
            ("folio.toml", include_str!("../templates/notes/folio.toml")),
            ("main.fol", include_str!("../templates/notes/main.fol")),
            (
                "styles/notes.fsty",
                include_str!("../templates/notes/styles/notes.fsty"),
            ),
        ],
    ),
    (
        "slides",
        "a lesson's slides",
        &[
            ("folio.toml", include_str!("../templates/slides/folio.toml")),
            ("main.fol", include_str!("../templates/slides/main.fol")),
            (
                "styles/deck.fsty",
                include_str!("../templates/slides/styles/deck.fsty"),
            ),
            (
                "styles/handout.fsty",
                include_str!("../templates/slides/styles/handout.fsty"),
            ),
        ],
    ),
];

/// Every template the core and `registry`'s components offer: the core's
/// first, then each component's in the order the registry holds them. The
/// registry checks that no two have a name (SPEC §3.2).
pub fn templates(registry: &Registry) -> Vec<Template> {
    let core = CORE.iter().map(|(name, what, files)| Template {
        name: (*name).into(),
        what: (*what).into(),
        component: None,
        raw: files
            .iter()
            .map(|(path, text)| ((*path).into(), (*text).into()))
            .collect(),
    });
    let components = registry.components().flat_map(|component| {
        component
            .declarations
            .project_templates
            .iter()
            .map(|template| Template {
                name: template.name.as_str().into(),
                what: template.what.clone(),
                component: Some(component.manifest.name.clone()),
                raw: template.files.iter().cloned().collect(),
            })
    });
    core.chain(components).collect()
}

/// The template of a name among those [`templates`] lists.
pub fn template(registry: &Registry, name: &str) -> Option<Template> {
    templates(registry).into_iter().find(|t| t.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn first_party() -> Vec<Template> {
        templates(&crate::WorldBuilder::first_party())
    }

    #[test]
    fn templates_pin_this_compiler() {
        for template in first_party() {
            let (path, raw) = &template.raw[0];
            assert_eq!(path, "folio.toml");
            assert!(
                raw.contains("compiler = \"{compiler}\""),
                "{}",
                template.name
            );
            let (_, manifest) = &template.files()[0];
            assert!(
                manifest.contains(&format!("compiler = \"{}\"", crate::VERSION)),
                "{}",
                template.name
            );
        }
    }

    /// The core's templates come first, then the exam component's, which
    /// the core does not hold (D-1564-1).
    #[test]
    fn the_exam_template_comes_from_its_component() {
        let all = first_party();
        let names: Vec<(&str, Option<&str>)> = all
            .iter()
            .map(|t| (t.name.as_str(), t.component.as_ref().map(|c| c.as_str())))
            .collect();
        assert_eq!(
            names,
            [("notes", None), ("slides", None), ("exam", Some("exam"))]
        );
        assert!(templates(&Registry::new()).iter().all(|t| t.name != "exam"));
    }
}
