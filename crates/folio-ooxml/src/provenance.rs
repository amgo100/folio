//! Provenance of what a package shows, for the leak check (SPEC §6.4).
//!
//! Every run of text and every picture a writer emits carries a
//! [`ProvenanceId`], an index the caller gives into its own table of
//! source spans and element instances. The ids never reach the file: the
//! writer returns them beside it in a [`ProvenanceLog`], in the order the
//! file shows the runs, with the text of each, so the leak check can check
//! each run by provenance and search the text with runs joined.

/// The caller's name for the source node and element instance an emitted
/// run or picture comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ProvenanceId(pub u32);

/// What was emitted.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Emitted {
    /// A run of text, as the file holds it.
    Run(String),
    /// A picture, with its alternative text.
    Picture {
        /// The alternative text (`descr`).
        alt: String,
    },
    /// A shape of a drawing written as editable shapes (SPEC §9.4), or a
    /// group of them, by its name in the selection pane. Its labels' text
    /// is logged as runs.
    Shape {
        /// Its name.
        name: String,
    },
}

/// One emitted item.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Entry {
    /// The part it is in (`/word/document.xml`).
    pub part: String,
    /// The paragraph it is in, counted from 0 within the part, so that runs
    /// can be joined into the text a reader sees.
    pub paragraph: u32,
    /// What it is.
    pub emitted: Emitted,
    /// Where it comes from.
    pub provenance: ProvenanceId,
}

/// Everything a writer emitted, in the order of the file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProvenanceLog {
    entries: Vec<Entry>,
}

impl ProvenanceLog {
    /// An empty log.
    pub fn new() -> Self {
        Self::default()
    }

    /// Records an emitted item.
    pub fn record(
        &mut self,
        part: &str,
        paragraph: u32,
        emitted: Emitted,
        provenance: ProvenanceId,
    ) {
        // The writer leaves out what XML cannot hold; the log keeps the text
        // as the file holds it, so the text search sees what a reader sees.
        let emitted = match emitted {
            Emitted::Run(text) => Emitted::Run(crate::xml::xml_chars(&text).into_owned()),
            Emitted::Picture { alt } => Emitted::Picture {
                alt: crate::xml::xml_chars(&alt).into_owned(),
            },
            Emitted::Shape { name } => Emitted::Shape {
                name: crate::xml::xml_chars(&name).into_owned(),
            },
        };
        self.entries.push(Entry {
            part: part.to_owned(),
            paragraph,
            emitted,
            provenance,
        });
    }

    /// The entries, in the order of the file.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// The alternative texts of the pictures, as (part, alt text), in the
    /// order of the file. The file holds them as strings of its own, so the
    /// text search reads them beside [`ProvenanceLog::paragraphs`].
    pub fn alt_texts(&self) -> impl Iterator<Item = (&str, &str)> {
        self.entries
            .iter()
            .filter_map(|entry| match &entry.emitted {
                Emitted::Picture { alt } => Some((entry.part.as_str(), alt.as_str())),
                Emitted::Run(_) | Emitted::Shape { .. } => None,
            })
    }

    /// The text of each paragraph, its runs joined, as (part, paragraph,
    /// text), in the order of the file. Alternative texts are not part of
    /// it: see [`ProvenanceLog::alt_texts`].
    pub fn paragraphs(&self) -> Vec<(&str, u32, String)> {
        let mut out: Vec<(&str, u32, String)> = Vec::new();
        for entry in &self.entries {
            let Emitted::Run(text) = &entry.emitted else {
                continue;
            };
            match out.last_mut() {
                Some((part, paragraph, joined))
                    if *part == entry.part && *paragraph == entry.paragraph =>
                {
                    joined.push_str(text)
                }
                _ => out.push((&entry.part, entry.paragraph, text.clone())),
            }
        }
        out
    }
}
