//! What ends a deck of either kind: its transitions, furniture,
//! backdrops, footer, sections and fonts, and what most of its slides share
//! on their masters.

use ecow::EcoString;
use folio_core::db::Played;
use folio_core::pipeline::slides::Slides;
use folio_ooxml::deck::{Color, Deck, DeckSlide, PlaceholderKind, Shape, TableCell, TextBody};
use folio_ooxml::theme::{ColorSlot, Rgb};

use super::cx::Cx;
use super::footer::{footer, footer_text};
use super::masters::{
    body_texts, common_bullets, common_lines, common_space, raises, title_lines, title_looks,
    top_against_layout,
};
use super::setup::{Setup, lang};
use super::{Made, Unplayed, backdrops, clock, coverage, furniture, native, written};

/// PowerPoint's sections of a deck (SPEC §11.3, D-1014-3): one for each
/// deck section of the highest level the deck has, named by its title in
/// `titles`, from the first slide of the deck that a slide of it made,
/// `groups` giving the deck's slides that each slide made. PowerPoint's
/// sections do not nest, so the deck sections below them are none of their
/// own, and a heading without text, which names no section, is none
/// either: its slides stay in the section before it, as they have no
/// bookmark of their own in PDF.
fn deck_sections(
    slides: &Slides,
    titles: &[Option<EcoString>],
    groups: &[(usize, std::ops::Range<usize>, usize)],
) -> Vec<folio_ooxml::deck::Section> {
    let Some(top) = slides.sections.iter().map(|s| s.level).min() else {
        return Vec::new();
    };
    let count = groups
        .iter()
        .map(|(_, range, _)| range.end)
        .max()
        .unwrap_or(0);
    slides
        .sections
        .iter()
        .zip(titles)
        .filter(|(section, _)| section.level == top)
        .filter_map(|(section, title)| Some((section, title.as_ref()?)))
        .map(|(section, title)| folio_ooxml::deck::Section {
            name: title.to_string(),
            // The first of the deck's slides that a slide of the section,
            // or after it, made.
            first: groups
                .iter()
                .find(|(group, range, _)| *group >= section.first && !range.is_empty())
                .map_or(count, |(_, range, _)| range.start),
        })
        .collect()
}

/// The slides a kind of deck makes ([`finish`]).
pub(super) struct MadeSlides {
    pub slides: Vec<DeckSlide>,
    /// As [`Made::groups`], [`Made::plannings`] and the others.
    pub groups: Vec<(usize, std::ops::Range<usize>, usize)>,
    pub plannings: Vec<coverage::Recorded>,
    pub dynamics: clock::Stills,
    pub unplayed: Unplayed,
    pub played: Option<Played>,
    /// Which of the declared layouts each of the deck's comes from; empty
    /// where all are declared.
    pub bases: Vec<usize>,
}

/// The deck of slides that are made: their transitions, what most of them
/// share on their masters, their furniture and backdrops, its footer,
/// sections and fonts.
pub(super) fn finish(mut cx: Cx<'_>, setup: Setup<'_>, made: MadeSlides) -> Made {
    let Setup {
        styled,
        root,
        sheet,
        slides,
        mut master,
        mut others,
        title_aligns,
        master_decl,
        template,
        layouts,
        frames,
        size,
        scale,
        theme,
        mapped,
        fonts,
        notes_font,
        ..
    } = setup;
    let MadeSlides {
        slides: mut deck_slides,
        groups,
        plannings,
        dynamics,
        unplayed,
        played,
        bases,
    } = made;
    let (db, build, props) = (cx.db, cx.build, cx.props);
    let on_template = template.is_some();
    // An easy-to-edit deck sets nothing by where layout has its lines.
    let measured = cx.plain.is_none();
    // Each slide's transition, on the first of the slides it makes, as
    // PDF has it on its first page only (SPEC §10.2, §11.3).
    for (group, range, _) in &groups {
        let transition = slides
            .slides
            .get(*group)
            .and_then(|s| s.transition.as_ref())
            .and_then(native::transition);
        if let Some(first) = deck_slides.get_mut(range.start)
            && !range.is_empty()
        {
            first.transition = transition;
        }
    }
    if !on_template && cx.plain.is_none() {
        for slide in &mut deck_slides {
            top_against_layout(slide, &layouts);
        }
    }
    // The space most of a master's paragraphs keep above them is their
    // style's, on the master, and only what differs direct formatting.
    if build.sample(db).is_none() {
        for (n, master) in std::iter::once(&mut master)
            .chain(others.iter_mut().map(|(_, master)| master))
            .enumerate()
        {
            master.space_before = common_space(&mut deck_slides, &layouts, n);
            let texts = body_texts(&mut deck_slides, &layouts, n);
            master.bullets = common_bullets(texts, on_template);
            if !on_template {
                let own = frames.get(n);
                let size = master.title.size;
                let mut kinds = vec![PlaceholderKind::Title, PlaceholderKind::Body];
                for placeholder in layouts.iter().flat_map(|l| &l.placeholders) {
                    if matches!(placeholder.kind, PlaceholderKind::Other(_))
                        && !kinds.contains(&placeholder.kind)
                    {
                        kinds.push(placeholder.kind.clone());
                    }
                }
                for kind in kinds.into_iter().filter(|_| measured) {
                    let own = own.and_then(|[title, body]| match kind {
                        PlaceholderKind::Title => Some(*title),
                        PlaceholderKind::Body => Some(*body),
                        _ => None,
                    });
                    let raised = raises(&kind, &mut deck_slides, &layouts, (own, size), n);
                    master.raises.extend(raised);
                }
                master.line_percent = common_lines(body_texts(&mut deck_slides, &layouts, n));
                title_looks(
                    (master, title_aligns[n]),
                    &mut deck_slides,
                    &layouts,
                    &groups,
                    n,
                );
                title_lines(master, &mut deck_slides, &layouts, &groups, n);
            }
        }
    }
    // Each slide's page furniture, as Folio sets it (SPEC §7.8, #1638).
    let furniture_text = {
        let settled = folio_core::pipeline::settle(db, build).clone();
        let pass = build.pass_of(db, settled);
        match folio_core::layout::pages(db, pass).as_ref() {
            Some(pages) => furniture::apply(
                &mut cx,
                pages,
                &slides,
                &mut deck_slides,
                &groups,
                scale,
                &fonts,
            ),
            None => Vec::new(),
        }
    };
    // The overflow check of live regions (SPEC §10.6).
    if build.sample(db).is_none() {
        folio_core::live::check_overflow(db, build);
    }

    let language = lang(db, build, styled, props);
    // The master's footer (SPEC §11.3).
    let (footer, slide_footers) = master_decl
        .filter(|_| template.is_none())
        .map(|m| footer(db, build, m, deck_slides.len()))
        .unwrap_or_default();
    // A footer that reads its slide is each slide's own (#1638).
    if let Some(each) = &slide_footers {
        for (group, range, _) in &groups {
            let Some(own) = each.get(*group) else {
                continue;
            };
            for slide in deck_slides.get_mut(range.clone()).into_iter().flatten() {
                slide.footer = Some(own.clone());
            }
        }
    }
    // The footer's text, in the theme's body font, and the master's
    // slide-number prompt, which the deck's fonts take too (#1075).
    // The graphics of the masters' backdrops (SPEC §7.1, D-1637-4), and the
    // faces their labels need.
    let deck_master = sheet.deck_master(
        styled
            .root
            .style
            .value(props, props.builtin("slide-master")),
    );
    let masters: Vec<Option<usize>> = std::iter::once(deck_master)
        .chain(others.iter().map(|(name, _)| sheet.named(name)))
        .collect();
    let mut backdrop_ids = backdrops::Ids::new();
    let backdrops = backdrops::backdrops(
        &mut cx,
        sheet,
        &masters,
        (&layouts, &bases),
        scale,
        on_template,
        &mut backdrop_ids,
    );
    // The slides whose backdrops are not their masters' (#1638).
    if !on_template {
        let settled = folio_core::pipeline::settle(db, build).clone();
        let pass = build.pass_of(db, settled);
        if let Some(pages) = folio_core::layout::pages(db, pass).as_ref() {
            backdrops::slide_backdrops(
                &mut cx,
                pages,
                &slides,
                &mut deck_slides,
                &groups,
                &backdrops,
                scale,
                &mut backdrop_ids,
            );
        }
    }
    // A black screen has none of this.
    for slide in deck_slides.iter_mut().filter(|slide| slide.black) {
        *slide = DeckSlide {
            notes: slide.notes.take(),
            transition: slide.transition,
            ..DeckSlide::black(slide.layout, slide.master)
        };
    }
    let mut backdrop_text = Vec::new();
    for shape in backdrops
        .iter()
        .flat_map(|f| f.master.iter().chain(f.layouts.iter().flatten()))
        .chain(deck_slides.iter().flat_map(|s| s.backdrop.iter().flatten()))
    {
        crate::docx::embed::labels(&shape.drawing.items, &mut backdrop_text);
    }
    let footer_text = notes_font.as_deref().and_then(|family| {
        // The deck's, and each slide's own (#1638).
        let text: String = std::iter::once(&footer)
            .chain(slide_footers.iter().flatten())
            .filter_map(|pieces| footer_text(pieces))
            .collect::<Vec<_>>()
            .join(" ");
        if text.is_empty() {
            return None;
        }
        Some(crate::docx::embed::Extra {
            family: family.to_owned(),
            bold: false,
            italic: false,
            text,
            span: master_decl.map(|m| m.span),
        })
    });
    let titles = crate::pipeline::section_titles(db, build, root, &slides);
    let sections = deck_sections(&slides, &titles, &groups);
    let mut made = Made {
        deck: Deck {
            theme,
            language,
            size,
            master,
            layouts,
            frames,
            slides: deck_slides,
            metadata: {
                let (title, subject) = crate::pipeline::doc_metadata(db, build);
                folio_ooxml::deck::Metadata {
                    title: title.map(|t| t.to_string()),
                    subject: subject.map(|s| s.to_string()),
                }
            },
            footer,
            template: template.map(|(_, read)| read),
            // Read from the finished slides, below.
            fonts: Vec::new(),
            pictures: std::mem::take(&mut cx.render.pictures),
            placed: std::mem::take(&mut cx.render.placed),
            over_text: std::mem::take(&mut cx.render.over_text),
            unsupported: cx
                .unsupported()
                .into_iter()
                .map(|(property, element, at)| (property.to_owned(), element, at))
                .collect(),
            direct: std::mem::take(&mut cx.report.direct),
            grids: std::mem::take(&mut cx.report.grids),
            sections,
            others: others.into_iter().map(|(_, master)| master).collect(),
            backdrops,
            editable: cx.plain.is_some(),
        },
        provenance: cx.log.provenance,
        groups,
        plannings,
        dynamics,
        exported: cx.render.exporter.exported,
        pieces: cx.log.pieces,
        stepped: cx.log.stepped,
        unplayed,
        played,
    };
    let written = written::written(&made.deck, &fonts, &made.provenance);
    made.deck.fonts = crate::docx::embed::deck_fonts(
        db,
        build,
        &slides,
        made.stepped
            .iter()
            .chain(&footer_text)
            .chain(&backdrop_text)
            .chain(&furniture_text),
        &written,
    );
    // Colours of the slots the stylesheets map are the slots themselves,
    // so that a theme change in PowerPoint restyles them (SPEC §11.2).
    scheme_colors(&mut made.deck, &mapped);
    made
}

/// The colour slots `@export theme` maps, with their colours.
pub(super) fn mapped_slots(theme: &folio_core::style::ExportTheme) -> Vec<(ColorSlot, Rgb)> {
    theme
        .colors
        .iter()
        .filter_map(|(name, c)| Some((ColorSlot::from_name(name)?, Rgb(c.r, c.g, c.b))))
        // Where two slots share a colour, the first in the theme's order.
        .sorted_by_slot()
}

/// Slots in the theme's order ([`ColorSlot::ALL`]).
trait SortedBySlot {
    fn sorted_by_slot(self) -> Vec<(ColorSlot, Rgb)>;
}

impl<I: Iterator<Item = (ColorSlot, Rgb)>> SortedBySlot for I {
    fn sorted_by_slot(self) -> Vec<(ColorSlot, Rgb)> {
        let mut slots: Vec<_> = self.collect();
        slots.sort_by_key(|(slot, _)| ColorSlot::ALL.iter().position(|s| s == slot));
        slots
    }
}

/// Writes each fixed colour of a deck that is the colour of a mapped slot
/// as that slot, the first mapped where two share a colour.
fn scheme_colors(deck: &mut Deck, mapped: &[(ColorSlot, Rgb)]) {
    if mapped.is_empty() {
        return;
    }
    let scheme = |color: &mut Option<Color>| {
        if let Some(Color::Rgb(rgb)) = color
            && let Some((slot, _)) = mapped.iter().find(|(_, c)| c == rgb)
        {
            *color = Some(Color::Scheme(*slot));
        }
    };
    let body = |body: &mut TextBody| {
        for paragraph in &mut body.paragraphs {
            for run in &mut paragraph.runs {
                scheme(&mut run.style.color);
            }
            for math in &mut paragraph.math {
                scheme(&mut math.style.color);
            }
        }
    };
    let outline_scheme = |color: &mut Color| {
        let mut some = Some(*color);
        scheme(&mut some);
        *color = some.unwrap_or(*color);
    };
    for master in std::iter::once(&mut deck.master).chain(&mut deck.others) {
        scheme(&mut master.background);
        scheme(&mut master.title.color);
        for own in &mut master.layout_titles {
            scheme(&mut own.style.color);
        }
        scheme(&mut master.body.color);
    }
    for slide in &mut deck.slides {
        scheme(&mut slide.background);
        slide
            .title
            .iter_mut()
            .chain(&mut slide.body)
            .chain(&mut slide.notes)
            .chain(slide.areas.iter_mut().map(|a| &mut a.body))
            .for_each(body);
        for furniture in &mut slide.furniture {
            body(&mut furniture.body);
            if let Some(boxed) = &mut furniture.boxed {
                scheme(&mut boxed.fill);
                if let Some(outline) = &mut boxed.outline {
                    outline_scheme(&mut outline.color);
                }
            }
        }
        for shape in &mut slide.shapes {
            match shape {
                Shape::Text { body: text, .. } => body(text),
                Shape::Table { table, .. } => {
                    for (_, cells) in &mut table.rows {
                        for cell in cells {
                            if let TableCell::Cell { body: text, .. } = cell {
                                body(text);
                            }
                        }
                    }
                }
                Shape::Group { panels, lines, .. } => {
                    for panel in panels {
                        body(&mut panel.body);
                        scheme(&mut panel.fill);
                        if let Some(outline) = &mut panel.outline {
                            outline_scheme(&mut outline.color);
                        }
                    }
                    for line in lines {
                        outline_scheme(&mut line.outline.color);
                    }
                }
                Shape::Callout { panel, bars, .. } => {
                    bars.iter_mut()
                        .for_each(|bar| outline_scheme(&mut bar.fill));
                    body(&mut panel.body);
                    scheme(&mut panel.fill);
                    if let Some(outline) = &mut panel.outline {
                        outline_scheme(&mut outline.color);
                    }
                }
                Shape::Math { body: text, .. } => body(text),
                _ => {}
            }
        }
    }
}
