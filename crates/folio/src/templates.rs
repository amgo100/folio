//! The project templates (SPEC §12.1, §12.4): `folio new` writes one into a
//! folder, and an editor such as Folio Studio starts a project from one.
//!
//! The templates are `exam`, a question paper with its mark scheme written
//! with the exam component, `notes` (decision recorded: D-74-2 = A), and
//! `slides`, a lesson's slides as step pages and a PowerPoint deck, with its
//! handout as a PDF and a Word document. They use only bundled fonts and
//! first-party components, so they need no `folio.lock` and build without a
//! network. Each manifest pins this compiler ([`crate::VERSION`]).

/// A project template.
#[derive(Debug, Clone, Copy)]
pub struct Template {
    /// Its name, as `folio new` takes it.
    pub name: &'static str,
    /// What it makes, in a few words: "a question paper and its mark scheme".
    pub what: &'static str,
    /// Its files, each a path in the project, `/` between parts, and its
    /// text, in which `{compiler}` stands for the compiler version the
    /// manifest pins; [`Template::files`] writes it in.
    raw: &'static [(&'static str, &'static str)],
}

impl Template {
    /// Its files, each a path in the project and its text, the manifest
    /// first, pinned to this compiler.
    pub fn files(&self) -> Vec<(&'static str, String)> {
        self.raw
            .iter()
            .map(|(path, text)| (*path, text.replace("{compiler}", crate::VERSION)))
            .collect()
    }
}

/// Every template, in the order a list shows them.
pub const TEMPLATES: &[Template] = &[
    Template {
        name: "exam",
        what: "a question paper and its mark scheme",
        raw: &[
            ("folio.toml", include_str!("../templates/exam/folio.toml")),
            ("main.fol", include_str!("../templates/exam/main.fol")),
            (
                "styles/exam.fsty",
                include_str!("../templates/exam/styles/exam.fsty"),
            ),
        ],
    },
    Template {
        name: "notes",
        what: "notes",
        raw: &[
            ("folio.toml", include_str!("../templates/notes/folio.toml")),
            ("main.fol", include_str!("../templates/notes/main.fol")),
            (
                "styles/notes.fsty",
                include_str!("../templates/notes/styles/notes.fsty"),
            ),
        ],
    },
    Template {
        name: "slides",
        what: "a lesson's slides",
        raw: &[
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
    },
];

/// The template of a name.
pub fn template(name: &str) -> Option<&'static Template> {
    TEMPLATES.iter().find(|t| t.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_pin_this_compiler() {
        for template in TEMPLATES {
            let (path, raw) = template.raw[0];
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
}
