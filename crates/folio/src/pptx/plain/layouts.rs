//! The layouts of an easy-to-edit deck (SPEC §11.5): the stylesheets', and
//! one for each arrangement of slides beside them, so that no slide moves
//! its placeholders.

use super::*;

/// A placeholder a slide needs of its layout.
pub(super) struct Needed {
    pub kind: PlaceholderKind,
    pub frame: Frame,
    /// How its text is aligned, where the master's is not.
    pub align: Option<Align>,
    /// The outline of its picture, where that is no rectangle.
    pub shape: Option<PictureShape>,
}

impl Needed {
    /// Whether a layout's placeholder makes text and pictures look so.
    fn looks(&self, own: &LayoutPlaceholder) -> bool {
        (own.align, own.shape) == (self.align, self.shape)
    }
}

/// A deck's layouts.
pub(super) struct Layouts {
    list: Vec<Layout>,
    /// The first layout each comes from, by its place.
    bases: Vec<usize>,
    /// The frame of each master's title, where no layout is declared.
    titles: Vec<Frame>,
    /// Whether they are a template's, which takes none beside its own.
    template: bool,
    /// The height of a slide.
    height: i64,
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
                    shape: None,
                    frame: frame.unwrap_or_else(|| default_frame(size, &kind)),
                    // As in PowerPoint's own.
                    anchor: (kind == PlaceholderKind::Title)
                        .then_some(folio_ooxml::deck::Anchor::Middle),
                    align: None,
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
            height: size.1.max(1),
        }
    }

    /// The layouts, each of a name of its own, and the place of the one each
    /// comes from. Those that hold the same say how large their first
    /// picture or table is: *Title, Picture and Text (picture 45%)*, of the
    /// slide's height.
    pub(super) fn finish(mut self, slides: &mut [DeckSlide]) -> (Vec<Layout>, Vec<usize>) {
        self.settle(slides);
        let names: Vec<String> = self.list.iter().map(|l| l.name.clone()).collect();
        let mut taken: HashSet<String> = HashSet::new();
        for (n, layout) in self.list.iter_mut().enumerate() {
            let own = self.bases.get(n) == Some(&n);
            let shared = names.iter().filter(|name| **name == names[n]).count() > 1;
            if !own && shared {
                let sized = layout.placeholders.iter().find_map(|p| match p.kind {
                    PlaceholderKind::Picture => Some(("picture", p.frame.height)),
                    PlaceholderKind::Table => Some(("table", p.frame.height)),
                    _ => None,
                });
                if let Some((what, height)) = sized {
                    let percent = (height * 100 + self.height / 2) / self.height;
                    layout.name = format!("{} ({what} {percent}%)", names[n]);
                }
            }
            let name = layout.name.clone();
            let mut k = 1;
            while !taken.insert(layout.name.clone()) {
                k += 1;
                layout.name = format!("{name} {k}");
            }
        }
        (self.list, self.bases)
    }

    /// Gives a layout that no slide is on the looks of the one copy of it
    /// that slides are on instead ([`restyled`]), and takes the copy away.
    fn settle(&mut self, slides: &mut [DeckSlide]) {
        for base in (0..self.list.len()).rev() {
            let own = self.bases.get(base) == Some(&base);
            if !own || self.template || slides.iter().any(|s| s.layout == base) {
                continue;
            }
            let plain = bare(&self.list[base]);
            let mut copies = (base + 1..self.list.len())
                .filter(|n| self.bases[*n] == base && bare(&self.list[*n]) == plain);
            let (Some(copy), None) = (copies.next(), copies.next()) else {
                continue;
            };
            self.list[base].placeholders = self.list.remove(copy).placeholders;
            self.bases.remove(copy);
            // Copies stand after every layout that they are of.
            for slide in slides.iter_mut() {
                match slide.layout.cmp(&copy) {
                    std::cmp::Ordering::Less => {}
                    std::cmp::Ordering::Equal => slide.layout = base,
                    std::cmp::Ordering::Greater => slide.layout -= 1,
                }
            }
        }
    }

    /// The layout of a slide on the layout `base` and a master that has the
    /// placeholders `needed`: that one, another of the same frames and
    /// looks, or a new one.
    pub(super) fn of(&mut self, (base, master): (usize, usize), needed: &[Needed]) -> usize {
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
        // Its own places with another look keep its name and what else it has.
        if titles(own) == placeholders
            && let Some(layout) = restyled(own, needed)
        {
            let made = |(n, other): (usize, &Layout)| {
                self.bases.get(n) == Some(&first) && other.placeholders == layout.placeholders
            };
            if let Some(found) = self.list.iter().enumerate().position(made) {
                return found;
            }
            self.bases.push(first);
            self.list.push(layout);
            return self.list.len() - 1;
        }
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
        placeholders.extend(needed.iter().map(|needed| {
            let like = own.placeholders.iter().find(|p| p.kind == needed.kind);
            LayoutPlaceholder {
                kind: needed.kind.clone(),
                frame: needed.frame,
                anchor: like.and_then(|p| p.anchor),
                align: needed.align,
                shape: needed.shape,
            }
        }));
        self.bases.push(first);
        self.list.push(Layout { name, placeholders });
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

/// A layout's placeholders without the looks slides give them.
fn bare(layout: &Layout) -> Vec<LayoutPlaceholder> {
    let own = layout.placeholders.iter().cloned();
    own.map(|own| LayoutPlaceholder {
        align: None,
        shape: None,
        ..own
    })
    .collect()
}

/// The place on a layout of each of the placeholders, the pictures and
/// tables in the order slides fill them; `None` where it lacks one.
fn places(layout: &Layout, needed: &[Needed]) -> Option<Vec<usize>> {
    let mut seen: Vec<&PlaceholderKind> = Vec::new();
    let place = |needed: &Needed, nth: usize| {
        let own = layout.placeholders.iter().enumerate();
        let mut own = own.filter(|(_, p)| p.kind == needed.kind);
        own.nth(nth).filter(|(_, p)| p.frame == needed.frame)
    };
    (needed.iter())
        .map(|needed| {
            let nth = seen.iter().filter(|k| **k == &needed.kind).count();
            seen.push(&needed.kind);
            place(needed, nth).map(|(at, _)| at)
        })
        .collect()
}

/// Whether a layout has each of the placeholders, looks included.
fn holds(layout: &Layout, needed: &[Needed]) -> bool {
    places(layout, needed).is_some_and(|places| {
        let mut own = places.iter().zip(needed);
        own.all(|(at, needed)| needed.looks(&layout.placeholders[*at]))
    })
}

/// A layout that has the placeholders where they are needed, but not with
/// their looks, given those: *Title and Content (centred text)*.
fn restyled(layout: &Layout, needed: &[Needed]) -> Option<Layout> {
    let mut out = layout.clone();
    let mut words: Vec<&str> = Vec::new();
    for (at, needed) in places(layout, needed)?.into_iter().zip(needed) {
        let own = &mut out.placeholders[at];
        if needed.looks(own) {
            continue;
        }
        let word = match needed.align {
            None => "rounded picture",
            Some(Align::Center) => "centred text",
            Some(Align::End) => "right-aligned text",
            Some(Align::Justify) => "justified text",
            Some(Align::Start) => "left-aligned text",
        };
        if !words.contains(&word) {
            words.push(word);
        }
        (own.align, own.shape) = (needed.align, needed.shape);
    }
    out.name = format!("{} ({})", layout.name, words.join(", "));
    Some(out)
}

/// The contents of a layout, as its name says them: *Picture and Text*.
fn contents(needed: &[Needed]) -> String {
    let mut words: Vec<(&str, usize)> = Vec::new();
    for Needed { kind, .. } in needed {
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
