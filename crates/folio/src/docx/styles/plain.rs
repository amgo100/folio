//! The styles of an easy-to-edit document (`office = "editable"`, SPEC
//! §11.5, D-2031-1): one paragraph style for each element, which holds its
//! whole look, indents and tab stops included, a numbered variant only where
//! the text itself looks different, and direct formatting for overrides.

use super::*;

/// The prefix of the id a paragraph's draft takes until the styles are made.
const NOTED: char = '\u{2}';

/// A paragraph as the walk noted it.
#[derive(Debug, Clone)]
pub(in crate::docx) struct Use {
    pub(in crate::docx) source: StyleSource,
    /// Its text's formatting.
    pub(in crate::docx) run: RunFormat,
    /// Its whole paragraph formatting.
    pub(in crate::docx) format: ParagraphFormat,
    /// The fields content overrides set.
    pub(in crate::docx) mask: Mask,
}

/// The style a noted paragraph takes.
#[derive(Debug, Clone)]
pub(in crate::docx) struct Taken {
    pub(in crate::docx) id: String,
    /// The text formatting the style gives.
    pub(in crate::docx) run: RunFormat,
    /// What the paragraph says beyond it, with the reasons, by property.
    pub(in crate::docx) direct: ParagraphFormat,
    pub(in crate::docx) reasons: Vec<(&'static str, DirectReason)>,
}

/// The styles made.
#[derive(Debug)]
pub(in crate::docx) struct Plain {
    /// The character styles, and the text formatting of `Normal`.
    pub(in crate::docx) made: Made,
    taken: Vec<Taken>,
}

impl Plain {
    /// The style of the paragraph whose draft has the style id `id`.
    pub(in crate::docx) fn paragraph(&self, id: &str) -> Taken {
        id.strip_prefix(NOTED)
            .and_then(|n| n.parse::<usize>().ok())
            .and_then(|n| self.taken.get(n))
            .cloned()
            .unwrap_or_else(|| Taken {
                id: "Normal".into(),
                run: self.made.normal.run.clone(),
                direct: ParagraphFormat::default(),
                reasons: Vec::new(),
            })
    }
}

/// The paragraphs noted and the style after each.
#[derive(Debug, Default)]
pub(in crate::docx) struct Uses {
    uses: Vec<Use>,
    next: HashMap<StyleSource, StyleSource>,
}

impl Uses {
    /// Notes a paragraph, and returns the id its draft takes.
    pub(in crate::docx) fn note(&mut self, used: Use) -> String {
        self.uses.push(used);
        format!("{NOTED}{}", self.uses.len() - 1)
    }

    /// Says which style Enter gives after a paragraph of `source`, unless
    /// that is known.
    pub(in crate::docx) fn follow(&mut self, source: &StyleSource, next: StyleSource) {
        if *source != next {
            self.next.entry(source.clone()).or_insert(next);
        }
    }
}

/// A paragraph's formatting with what says nothing left out, so that two
/// that look the same are the same.
fn settled(format: &ParagraphFormat, defaults: &Defaults, hyphenate: bool) -> ParagraphFormat {
    let some = |value: Option<bool>| value.filter(|v| *v);
    let space = |value: Option<u32>| value.filter(|v| *v > 0);
    let indent = |value: Option<i32>| value.filter(|v| *v != 0);
    ParagraphFormat {
        keep_next: some(format.keep_next),
        keep_lines: some(format.keep_lines),
        page_break_before: some(format.page_break_before),
        space_before: space(format.space_before),
        space_after: space(format.space_after),
        line_exact: format.line_exact,
        line: format.line.filter(|_| format.line_exact.is_none()),
        indent_start: indent(format.indent_start),
        indent_end: indent(format.indent_end),
        hanging: indent(format.hanging),
        first_line: indent(format.first_line),
        align: (format.align.or(defaults.paragraph.align)).filter(|a| *a != Align::Start),
        border_bottom: format.border_bottom,
        borders: format.borders.filter(|b| *b != ParagraphBorders::default()),
        shading: format.shading.flatten().map(Some),
        end_tab: format.end_tab,
        end_tab_dots: format.end_tab_dots,
        header_stops: format.header_stops.clone(),
        outline_level: format.outline_level.filter(|l| *l < 9),
        // Word hyphenates what no style says otherwise.
        hyphenate: (hyphenate && format.hyphenate == Some(false)).then_some(false),
        contextual: some(format.contextual),
        ..ParagraphFormat::default()
    }
}

/// What `mine` says that `base` does not, each settled ([`settled`]).
fn beyond(mine: &ParagraphFormat, base: &ParagraphFormat) -> ParagraphFormat {
    fn differs<T: PartialEq + Clone>(mine: &Option<T>, base: &Option<T>, none: T) -> Option<T> {
        (mine != base).then(|| mine.clone().unwrap_or(none))
    }
    let framed = mine.borders != base.borders;
    let (left, right) = mine.borders.map_or((0, 0), |b| b.inset());
    // Word counts an indent from the frame's side, and the writer adds that
    // to those written beside a frame. A frame that is the base's is not
    // written again, and one written takes the place of the base's indents.
    let indent = |mine: Option<i32>, base: Option<i32>, inset: i32| match framed {
        true => Some(mine.unwrap_or(0)),
        false => (mine != base).then(|| mine.unwrap_or(0) + inset),
    };
    ParagraphFormat {
        keep_next: differs(&mine.keep_next, &base.keep_next, false),
        keep_lines: differs(&mine.keep_lines, &base.keep_lines, false),
        page_break_before: differs(&mine.page_break_before, &base.page_break_before, false),
        space_before: differs(&mine.space_before, &base.space_before, 0),
        space_after: differs(&mine.space_after, &base.space_after, 0),
        line_exact: (mine.line_exact != base.line_exact)
            .then_some(mine.line_exact)
            .flatten(),
        line: differs(&mine.line, &base.line, LineHeight::Multiple(240)),
        indent_start: indent(mine.indent_start, base.indent_start, left),
        indent_end: indent(mine.indent_end, base.indent_end, right),
        hanging: differs(&mine.hanging, &base.hanging, 0),
        first_line: differs(&mine.first_line, &base.first_line, 0),
        align: differs(&mine.align, &base.align, Align::Start),
        border_bottom: (mine.border_bottom != base.border_bottom)
            .then_some(mine.border_bottom)
            .flatten(),
        borders: differs(&mine.borders, &base.borders, ParagraphBorders::default()),
        shading: differs(&mine.shading, &base.shading, None),
        end_tab: (mine.end_tab != base.end_tab)
            .then_some(mine.end_tab)
            .flatten(),
        end_tab_dots: mine.end_tab_dots,
        header_stops: (mine.header_stops != base.header_stops)
            .then(|| mine.header_stops.clone())
            .flatten(),
        outline_level: differs(&mine.outline_level, &base.outline_level, 9),
        hyphenate: differs(&mine.hyphenate, &base.hyphenate, true),
        contextual: differs(&mine.contextual, &base.contextual, false),
        ..ParagraphFormat::default()
    }
}

/// `used` with the fields that `mask` marks as `from` has them.
fn unmasked(
    used: &(RunFormat, ParagraphFormat),
    mask: Mask,
    from: &(RunFormat, ParagraphFormat),
) -> (RunFormat, ParagraphFormat) {
    let mut format = used.1.clone();
    let from_format = &from.1;
    for (field, copy) in [
        (
            SPACE_BEFORE,
            (|a, b| a.space_before = b.space_before) as fn(&mut ParagraphFormat, &ParagraphFormat),
        ),
        (SPACE_AFTER, |a, b| a.space_after = b.space_after),
        (ALIGN, |a, b| a.align = b.align),
        (KEEP_NEXT, |a, b| a.keep_next = b.keep_next),
        (KEEP_LINES, |a, b| a.keep_lines = b.keep_lines),
        (BREAK, |a, b| a.page_break_before = b.page_break_before),
        (FRAME, |a, b| a.borders = b.borders),
        (SHADING, |a, b| a.shading = b.shading),
        (HYPHENATE, |a, b| a.hyphenate = b.hyphenate),
        (LEADING | FONT | SIZE, |a, b| a.line = b.line),
        (FIRST_LINE, |a, b| a.first_line = b.first_line),
        (SIDES, |a, b| {
            a.indent_start = b.indent_start;
            a.indent_end = b.indent_end;
        }),
    ] {
        if mask & field != 0 {
            copy(&mut format, from_format);
        }
    }
    (masked_run(&used.0, mask, &from.0), format)
}

/// Whether two looks differ in what a reader sees as another kind of text,
/// not only in where it stands.
fn another_kind(a: &(RunFormat, ParagraphFormat), b: &(RunFormat, ParagraphFormat)) -> bool {
    a.0 != b.0
        || a.1.borders != b.1.borders
        || a.1.shading != b.1.shading
        || a.1.border_bottom != b.1.border_bottom
}

/// Whether Enter after a paragraph of `source` gives another, as in the
/// middle of a list or of a box's text, and not the text below a heading.
fn repeats(source: &StyleSource) -> bool {
    match source {
        StyleSource::Builtin(builtin) => !matches!(
            builtin,
            BuiltinStyle::Heading(_) | BuiltinStyle::Title | BuiltinStyle::Normal
        ),
        StyleSource::Named(name) => {
            !([" Title", " Box"].iter().any(|end| name.ends_with(end))
                || matches!(name.as_str(), "Equation" | "Figure" | "Line"))
        }
    }
}

/// How many paragraphs of a source that stand otherwise than its others
/// share a style of their own; fewer say so themselves.
const OFTEN: usize = 3;

type Look = (RunFormat, ParagraphFormat);

impl Styles {
    /// Makes the styles of an easy-to-edit document from the paragraphs
    /// `noted`, and those of page furniture and contents, which are noted as
    /// a faithful document's are. The ids of their `drafts` are changed to
    /// noted ones.
    pub(in crate::docx) fn make_plain(
        &mut self,
        mut noted: Uses,
        drafts: &mut [super::super::body::Draft],
        defaults: &mut Defaults,
    ) -> Plain {
        let others = std::mem::take(&mut self.paragraphs);
        let normal_source = StyleSource::Builtin(BuiltinStyle::Normal);
        for draft in drafts {
            let Some(other) = provisional(&draft.style).and_then(|i| others.get(i)) else {
                continue;
            };
            // Its lines are as `Normal`'s, whose text it is.
            let format = ParagraphFormat {
                line: None,
                ..other.signature.paragraph.clone()
            };
            draft.style = noted.note(Use {
                source: other.source.clone(),
                run: other.signature.run.clone(),
                format,
                mask: other.mask,
            });
        }
        let Uses { uses, next } = noted;
        let hyphenate = uses.iter().any(|u| u.format.hyphenate == Some(true));
        self.hyphenate.set(hyphenate);
        let looks: Vec<Look> = uses
            .iter()
            .map(|u| {
                let run = RunFormat {
                    vert: None,
                    position: None,
                    ..complete_run(&u.run, defaults)
                };
                (run, settled(&u.format, defaults, hyphenate))
            })
            .collect();
        // Which starts a page is each paragraph's own, unless all of its
        // source do.
        let sources = first_used(uses.iter().map(|u| &u.source));
        let of = |source: &StyleSource| -> Vec<usize> {
            (0..uses.len())
                .filter(|&i| uses[i].source == *source)
                .collect()
        };
        let still = |i: usize, breaks: bool| {
            let (run, mut format) = looks[i].clone();
            if !breaks {
                format.page_break_before = None;
            }
            (run, format)
        };

        // `Normal`: the look its paragraphs have most, set where the text is.
        let flush = |i: &usize| {
            let format = &looks[*i].1;
            format.indent_start.is_none()
                && format.borders.is_none()
                && format.shading.is_none()
                && format.align.is_none_or(|a| a == Align::Justify)
                && format.line_exact.is_none()
        };
        let plain: Vec<Look> = of(&normal_source)
            .iter()
            .filter(|i| uses[**i].mask == 0)
            .filter(|i| flush(i))
            .map(|&i| still(i, false))
            .collect();
        let base_look: Look = (
            complete_run(&RunFormat::default(), defaults),
            settled(&ParagraphFormat::default(), defaults, hyphenate),
        );
        let normal: Look = most_common(plain.iter()).cloned().unwrap_or_else(|| {
            // Its lines as most text has them.
            let line = most_common(looks.iter().filter_map(|l| l.1.line.as_ref())).copied();
            let mut look = base_look.clone();
            look.1.line = line;
            look
        });
        // A paragraph that says nothing of its lines has `Normal`'s.
        let mut looks: Vec<Look> = (0..uses.len())
            .map(|i| {
                let mut look = looks[i].clone();
                if look.1.line.is_none() && look.1.line_exact.is_none() {
                    look.1.line = normal.1.line;
                }
                look
            })
            .collect();
        // The tab stop some paragraphs of a source end with is all of
        // theirs, as it shows only after a tab.
        for source in &sources {
            let members = of(source);
            let stops = members.iter().filter_map(|&i| looks[i].1.end_tab.as_ref());
            let Some(stop) = most_common(stops).copied() else {
                continue;
            };
            for i in members {
                looks[i].1.end_tab.get_or_insert(stop);
            }
        }
        let still = |i: usize, breaks: bool| {
            let mut look = looks[i].clone();
            if !breaks {
                look.1.page_break_before = None;
            }
            look
        };

        // The character styles keep the names the walk gave them.
        let mut made = self.make(defaults);
        let characters = std::mem::take(&mut made.styles);
        let mut names = Names::default();
        for style in &characters {
            names.take(&style.id, &style.name);
        }

        let mut styles: Vec<ParagraphStyle> = Vec::new();
        let mut taken: Vec<Option<Taken>> = vec![None; uses.len()];
        let mut mains: HashMap<StyleSource, String> = HashMap::new();
        let mut first = ParagraphStyle::new("Normal", "Normal");
        first.run = run_diff(&normal.0, &base_look.0);
        first.paragraph = beyond(&normal.1, &base_look.1);
        styles.push(first);
        mains.insert(normal_source.clone(), "Normal".into());
        // The names of the main styles first, so that they keep their own.
        for source in sources.iter().filter(|s| **s != normal_source) {
            let (id, name) = match source {
                StyleSource::Builtin(builtin) => (builtin.id(), builtin.name()),
                StyleSource::Named(name) if names.has_name(name) => names.numbered(name),
                StyleSource::Named(name) => {
                    let id = folio_ooxml::docx::styles::style_id(name);
                    // Word's own `caption` has the id `Caption`.
                    let id = match name.as_str() {
                        "caption" => "Caption".into(),
                        _ => names.id(&id),
                    };
                    (id, name.clone())
                }
            };
            names.take(&id, &name);
            mains.insert(source.clone(), id);
        }
        for source in &sources {
            let members = of(source);
            let breaks = members.len() > 1
                && members
                    .iter()
                    .all(|&i| looks[i].1.page_break_before == Some(true));
            let voters: Vec<Look> = {
                let own = |masked: bool| -> Vec<Look> {
                    members
                        .iter()
                        .filter(|&&i| masked || uses[i].mask == 0)
                        .map(|&i| still(i, breaks))
                        .collect()
                };
                let plain = own(false);
                if plain.is_empty() { own(true) } else { plain }
            };
            let main = match *source == normal_source {
                true => normal.clone(),
                false => most_common(voters.iter())
                    .cloned()
                    .unwrap_or_else(|| normal.clone()),
            };
            let id = mains[source].clone();
            if *source != normal_source {
                let name = match source {
                    StyleSource::Builtin(builtin) => builtin.name(),
                    StyleSource::Named(name) => name.clone(),
                };
                let mut style = ParagraphStyle::new(&id, &name);
                style.run = run_diff(&main.0, &normal.0);
                style.paragraph = beyond(&main.1, &normal.1);
                style.next = Some(match next.get(source).and_then(|n| mains.get(n)) {
                    Some(next) => next.clone(),
                    None if repeats(source) => id.clone(),
                    None => "Normal".into(),
                });
                styles.push(style);
            }
            let base_name = match source {
                StyleSource::Builtin(builtin) => builtin.display_name(),
                StyleSource::Named(name) => name.clone(),
            };
            // The variants: another kind of text, or many that stand
            // otherwise.
            let mut variants: Vec<(Look, String)> = Vec::new();
            let mut counted: Vec<(Look, usize)> = Vec::new();
            for &i in members.iter().filter(|&&i| uses[i].mask == 0) {
                let look = still(i, breaks);
                match counted.iter_mut().find(|(l, _)| *l == look) {
                    Some((_, n)) => *n += 1,
                    None => counted.push((look, 1)),
                }
            }
            for (look, count) in &counted {
                if *look == main || !(another_kind(look, &main) || *count >= OFTEN) {
                    continue;
                }
                let (id, name) = names.numbered(&base_name);
                let mut style = ParagraphStyle::new(&id, &name);
                // Without the line below it that the main style has, which
                // no style based on that one can take off.
                let unruled = main.1.border_bottom.is_some() && look.1.border_bottom.is_none();
                let own = *source != normal_source && !unruled;
                let base = if own { &main } else { &normal };
                style.based_on = own.then(|| mains[source].clone());
                style.next = Some(match next.get(source).and_then(|n| mains.get(n)) {
                    Some(next) => next.clone(),
                    None if repeats(source) => id.clone(),
                    None => "Normal".into(),
                });
                style.run = run_diff(&look.0, &base.0);
                style.paragraph = beyond(&look.1, &base.1);
                styles.push(style);
                variants.push((look.clone(), id));
            }
            for &i in &members {
                let mask = uses[i].mask;
                let own = unmasked(&still(i, breaks), mask, &main);
                let (look, id) = variants
                    .iter()
                    .find(|(look, _)| *look == own)
                    .map_or((&main, &id), |(look, id)| (look, id));
                let direct = beyond(&looks[i].1, &look.1);
                let reasons = paragraph_fields(&direct)
                    .into_iter()
                    .map(|(name, field)| {
                        (name, reason(mask, field, DirectReason::NoStyleEquivalent))
                    })
                    .collect();
                taken[i] = Some(Taken {
                    id: id.clone(),
                    run: look.0.clone(),
                    direct,
                    reasons,
                });
            }
        }
        styles.extend(characters);
        made.styles = styles;
        made.normal = Signature {
            run: normal.0,
            ..Signature::defaults(defaults)
        };
        Plain {
            made,
            taken: taken.into_iter().flatten().collect(),
        }
    }
}
