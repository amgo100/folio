//! The layouts of an easy-to-edit deck (SPEC §11.5): the stylesheets', and
//! one for each arrangement of slides beside them, so that no slide moves
//! its placeholders.

use super::*;

/// A deck's layouts.
pub(super) struct Layouts {
    list: Vec<Layout>,
    /// The first layout each comes from, by its place.
    bases: Vec<usize>,
    /// The frame of each master's title, where no layout is declared.
    titles: Vec<Frame>,
    /// Whether they are a template's, which takes none beside its own.
    template: bool,
}

impl Layouts {
    /// Those declared, or where none is, one with a title and a body at
    /// `frames`, the first master's.
    pub(super) fn new(
        mut list: Vec<Layout>,
        frames: &[[Frame; 2]],
        size: (i64, i64),
        template: bool,
    ) -> Self {
        let mut titles = Vec::new();
        if list.is_empty() && !template {
            titles.extend(frames.iter().map(|f| f[0]));
            let own = |n: usize, kind| {
                let frame = frames.first().map(|f| f[n]);
                LayoutPlaceholder {
                    frame: frame.unwrap_or_else(|| default_frame(size, &kind)),
                    // As in PowerPoint's own.
                    anchor: (kind == PlaceholderKind::Title)
                        .then_some(folio_ooxml::deck::Anchor::Middle),
                    kind,
                }
            };
            list.push(Layout {
                name: "Title and Content".into(),
                placeholders: vec![
                    own(0, PlaceholderKind::Title),
                    own(1, PlaceholderKind::Body),
                ],
            });
        }
        Self {
            bases: (0..list.len()).collect(),
            list,
            titles,
            template,
        }
    }

    /// The layouts, and the place of the one each comes from.
    pub(super) fn finish(self) -> (Vec<Layout>, Vec<usize>) {
        (self.list, self.bases)
    }

    /// The layout of a slide on the layout `base` and a master that has the
    /// placeholders `needed`: that one, another of the same frames, or a new
    /// one.
    pub(super) fn of(
        &mut self,
        (base, master): (usize, usize),
        needed: &[(PlaceholderKind, Frame)],
    ) -> usize {
        let Some(own) = self.list.get(base) else {
            return base;
        };
        if self.template {
            return base;
        }
        let titles = |layout: &Layout| -> Vec<LayoutPlaceholder> {
            let own = layout.placeholders.iter();
            own.filter(|p| p.kind == PlaceholderKind::Title)
                .cloned()
                .collect()
        };
        let mut placeholders = titles(own);
        if let Some(frame) = self.titles.get(master) {
            placeholders.iter_mut().for_each(|p| p.frame = *frame);
        }
        if titles(own) == placeholders && holds(own, needed) {
            return base;
        }
        let first = self.bases.get(base).copied().unwrap_or(base);
        let alike = |(n, layout): (usize, &Layout)| {
            self.bases.get(n) == Some(&first)
                && titles(layout) == placeholders
                && layout.placeholders.len() == placeholders.len() + needed.len()
                && holds(layout, needed)
        };
        if let Some(found) = (self.list.iter().enumerate()).position(alike) {
            return found;
        }
        let mut name = String::new();
        if own.name != "Title and Content" {
            name = format!("{}, ", own.name);
        } else if !placeholders.is_empty() {
            name.push_str("Title, ");
        }
        name.push_str(&contents(needed));
        placeholders.extend(needed.iter().map(|(kind, frame)| {
            let like = own.placeholders.iter().find(|p| p.kind == *kind);
            LayoutPlaceholder {
                kind: kind.clone(),
                frame: *frame,
                anchor: like.and_then(|p| p.anchor),
            }
        }));
        let taken = |name: &str| self.list.iter().any(|l| l.name == name);
        let mut n = 1;
        let mut own = name.clone();
        while taken(&own) {
            n += 1;
            own = format!("{name} {n}");
        }
        self.bases.push(first);
        self.list.push(Layout {
            name: own,
            placeholders,
        });
        self.list.len() - 1
    }

    /// The placeholder of a layout for the area `name`, and whether it is
    /// at `frame`.
    pub(super) fn area(
        &self,
        layout: usize,
        name: &str,
        frame: Frame,
    ) -> Option<(AreaPlaceholder, bool)> {
        let (place, own) = self.list.get(layout)?.area(name)?;
        Some((place, own == frame))
    }
}

/// Whether a layout has each of the placeholders, the pictures and tables
/// in the order slides fill them.
fn holds(layout: &Layout, needed: &[(PlaceholderKind, Frame)]) -> bool {
    let mut seen: Vec<&PlaceholderKind> = Vec::new();
    needed.iter().all(|(kind, frame)| {
        let nth = seen.iter().filter(|k| **k == kind).count();
        seen.push(kind);
        let own = layout.placeholders.iter().filter(|p| p.kind == *kind);
        own.map(|p| p.frame).nth(nth) == Some(*frame)
    })
}

/// The contents of a layout, as its name says them: *Picture and Text*.
fn contents(needed: &[(PlaceholderKind, Frame)]) -> String {
    let mut words: Vec<(&str, usize)> = Vec::new();
    for (kind, _) in needed {
        let word = match kind {
            PlaceholderKind::Title => "Title",
            PlaceholderKind::Body => "Text",
            PlaceholderKind::Picture => "Picture",
            PlaceholderKind::Table => "Table",
            PlaceholderKind::Other(name) => {
                let own = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == ' ');
                if own.is_empty() { name } else { own }
            }
        };
        match words.iter_mut().find(|(w, _)| *w == word) {
            Some((_, n)) => *n += 1,
            None => words.push((word, 1)),
        }
    }
    let words: Vec<String> = words
        .into_iter()
        .map(|(word, n)| match n {
            1 => word.to_owned(),
            n => format!("{n} {word}s"),
        })
        .collect();
    match words.split_last() {
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        None => "Blank".into(),
    }
}
