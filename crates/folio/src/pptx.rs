//! The PPTX target's Emit stage (SPEC §11.3): a build's slides, as the
//! Sequence stage split them, made into a deck for
//! [`folio_ooxml::deck`].
//!
//! - **Master and layouts**: the build's slide master (the last its
//!   stylesheets define) is the deck's master, its `title` and `body`
//!   placeholders' declarations its text styles and its `background` the
//!   slides' background; each `slide-layout` is a layout of the same
//!   name, its areas typed placeholders (`title`, `body`, `picture`, and
//!   any other name a text placeholder of that name).
//! - **Placeholders**: a slide's title (its first element whose
//!   `slide-role` is `title`) goes into the title placeholder, its other
//!   text into the body placeholder, its pictures (`slide-role: picture`)
//!   into picture placeholders, and its speaker notes (`slide-role:
//!   notes`) into the notes page. Text in a placeholder carries only the
//!   formatting that differs from the master's, so it restyles from the
//!   master (§11.3).
//! - **Other content**: tables become PowerPoint tables in its default
//!   table style, or shapes where `pptx-grid` or their content asks
//!   (`grid`, #1639), and images pictures, placed where layout has them.
//!   Text outside a placeholder is formatted directly, in the theme's
//!   fonts where it uses them.
//! - **Theme**: the master's title and body fonts are the theme's heading
//!   and body fonts.
//!
//! The text is the text stage's ([`collect_text`]): generated text, such
//! as numbers and references, is in it, and list markers become
//! PowerPoint's own bullets and numbers.

use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;

use ecow::{EcoString, eco_format};
use folio_component::{
    Abs, ExportBlock, ExportInline, Fragment, FragmentItem, ImageFormat, Location, Mapping,
    SourceRef, Value,
};
use folio_core::db::{Build, Db, Played};
use folio_core::diag::{self, Diagnostic};
use folio_core::eval::{Content, Element, Node};
use folio_core::layout::{AlignContent, LineHeightKind, TextLineBox};
use folio_core::mapping::ComponentExports;
use folio_core::pipeline::slides::{Slide, SlideLayout, SlideMaster, Slides};
use folio_core::pipeline::steps::{Effect, part_path};
use folio_core::pipeline::{resolution, selected_root, sequence, step_styled};
use folio_core::resolve::Resolution;
use folio_core::style::{ComputedStyle, Properties, Styled, TextPlace, compute, languages};
use folio_core::text::{
    Collected, CollectedParagraph, SpaceKind, TableRole, TextBlock, TextFlow, collect_text,
};
use folio_ooxml::deck::{
    AreaPlaceholder, AreaText, Bullet, Color, Deck, DeckPicture, DeckRun, DeckSlide, FontRef,
    FooterPiece, Frame, InlineMath, Layout, LayoutPlaceholder, MarkerLook, Master, Paragraph,
    PlaceholderKind, Shape, Shrink, Table, TableCell, TextBody, TextStyle,
};
use folio_ooxml::media::Image;
use folio_ooxml::provenance::ProvenanceId;
use folio_ooxml::report::SplitReason;
use folio_ooxml::theme::{ColorSlot, FontSlot, Rgb, Theme};
use folio_syntax::Span;

use crate::dynamic::{self, Drawn, Dynamic};
use crate::formulas::Formulas;
use boxed::{BlockId, BoxedText, InnerBox, Laid, Mark, RowCell, Step, block_id, divided};

/// EMU per point.
const EMU_PER_PT: f64 = 12_700.0;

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

/// A deck and the element instance each provenance id names.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Made {
    pub deck: Deck,
    /// Each [`ProvenanceId`]'s source node and element instance.
    pub provenance: Vec<(Span, Location)>,
    /// The deck's slides that each slide of the build made, by the
    /// slide's index, with its number of steps: for a slide too long for its
    /// body, the slides of each part it is split into, part by part, in a
    /// sample's deck one per step.
    pub groups: Vec<(usize, std::ops::Range<usize>, usize)>,
    /// What the step planner made of each slide's steps, by the slide's
    /// index, for the animation coverage ([`coverage`], #127).
    pub plannings: Vec<coverage::Recorded>,
    /// What PowerPoint does not play of each element (SPEC §10.5), by the
    /// element's location.
    pub dynamics: clock::Stills,
    /// The boxes of Folio's layout drawn as pictures on the slides, in
    /// order: drawings, formulas and fallbacks (D-92-2), which the leak
    /// check reads as it reads a PDF's pages (SPEC §6.4).
    pub exported: Vec<Fragment>,
    /// The text of the deck's runs, piece by piece as the text stage gives
    /// it, each with its text node, in the order made: what the leak check
    /// counts as shown where it is a shown node's text (SPEC §6.4), as it
    /// does a PDF's glyphs. A piece with no text ends a paragraph.
    pub pieces: Vec<Piece>,
    /// The text of the runs that a step sets in another family, weight or
    /// style than the text stage did, by a `:step` rule or an alert's
    /// emphasis, with what it is set in: the faces it needs (#1038).
    pub stepped: Vec<crate::docx::embed::Extra>,
    /// What of the dynamic elements it was to play (SPEC §10.5) it
    /// could not: a deck that has some is made again without
    /// ([`Self::newly_unplayed`]).
    pub unplayed: Unplayed,
    /// The dynamic elements the deck was made to play
    /// ([`Build::played`]), whose build its slides are of.
    pub played: Option<Played>,
}

/// What a deck could not play ([`Made::unplayed`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub(crate) struct Unplayed {
    /// The dynamic elements themselves.
    pub plays: Vec<Location>,
    /// The elements their states restyle.
    pub targets: Vec<Location>,
}

impl Made {
    /// The dynamic elements that the deck was to play and did not, and what
    /// it was to restyle and did not, to make it again without; none where
    /// it played all it was to.
    pub(crate) fn newly_unplayed(&self) -> (Vec<Location>, Vec<Location>) {
        let Some(played) = &self.played else {
            return (Vec::new(), Vec::new());
        };
        let Unplayed { plays, targets } = &self.unplayed;
        let plays = plays.iter().filter(|at| played.plays.contains(at));
        let targets = targets.iter().filter(|at| !played.still.contains(at));
        (plays.copied().collect(), targets.copied().collect())
    }
}

/// A piece of a run's text and where it comes from ([`Made::pieces`]).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Piece {
    /// Its text node, or the expression or element that gave it.
    pub source: Span,
    /// The innermost element instance it is in.
    pub location: Location,
    /// The bytes of the node's text it is (`TextSource::within`).
    pub within: std::ops::Range<usize>,
    /// Whether `within` are its bytes exactly, not the bytes of a whole
    /// that the piece is a part of (a node with an escape or a smart
    /// quote, or text that names a node as a whole).
    pub exact: bool,
    /// The text.
    pub text: EcoString,
}

fn emu(abs: Abs) -> i64 {
    (abs.to_pt() * EMU_PER_PT).round() as i64
}

/// Makes the deck of a build of the PPTX target, or `None` when the
/// document could not be styled.
pub(crate) fn deck(db: &dyn Db, build: Build<'_>) -> Option<Made> {
    deck_of(db, build, &|_| true)
}

/// Whether a deck's slide master names a PowerPoint template, which spaces
/// its lines itself.
pub(crate) fn on_template(db: &dyn Db, build: Build<'_>) -> bool {
    let Some(styled) = step_styled(db, build) else {
        return false;
    };
    let props = &styled.properties;
    let named = (styled.root.style).value(props, props.builtin("slide-master"));
    let master = styled.slides.deck_master(named);
    master.is_some_and(|i| styled.slides.masters[i].template.is_some())
}

/// The deck of a build with only those of its slides that `wanted_slide`
/// names by their index.
fn deck_of(db: &dyn Db, build: Build<'_>, wanted_slide: &dyn Fn(usize) -> bool) -> Option<Made> {
    folio_core::layout::check_fitted(db, build);
    let sequenced = sequence(db, build).as_ref()?;
    let styled = step_styled(db, build)?;
    let collected = collect_text(db, build).as_ref()?;
    let resolution = resolution(db, build)?;
    let root = selected_root(db, build)?;
    let props = &*styled.properties;
    let sheet = &styled.slides;

    // The number format of the document's text, which the speaker notes'
    // formulas are read in.
    let number = {
        let tag = lang(db, build, styled, props);
        let lang = folio_text::Lang::new(&tag)
            .unwrap_or_else(|| folio_text::Lang::new("en").expect("`en` is a language"));
        let marker = styled
            .root
            .style
            .value(props, props.builtin("decimal-marker"));
        folio_core::locale::number_format(&lang, marker)
    };
    let mut cx = Cx {
        db,
        build,
        props,
        collected,
        formulas: Formulas::new(&collected.maths),
        resolution,
        provenance: Vec::new(),
        warned: Default::default(),
        blocks: HashMap::new(),
        skip: Default::default(),
        pictures: Default::default(),
        pending: None,
        exports: folio_core::mapping::component_exports(db, build).as_ref(),
        render: Render::new(db, build),
        fallbacks: folio_core::mapping::fallbacks(
            db,
            build,
            folio_core::mapping::target_mappings(db, build).as_ref(),
            folio_core::mapping::component_exports(db, build).as_ref(),
        ),
        mappings: folio_core::mapping::target_mappings(db, build).as_ref(),
        step: None,
        redrawn: HashSet::new(),
        boxed_steps: HashSet::new(),
        ruled_steps: HashSet::new(),
        relined: HashSet::new(),
        ruled_boxes: HashMap::new(),
        graphics: HashMap::new(),
        changes: false,
        parents: HashMap::new(),
        hiding: 0,
        grouping: false,
        row_cells: None,
        marks_in: None,
        unders: HashMap::new(),
        inner_drawn: HashSet::new(),
        in_cell: false,
        under: Rgb(0xFF, 0xFF, 0xFF),
        slots: Default::default(),
        owners: None,
        columns: None,
        one_column: crate::one_column::OneColumn::new(db, build),
        owner_columns: Vec::new(),
        set_span: None,
        in_order: false,
        away: Vec::new(),
        pieces: Vec::new(),
        stepped: Vec::new(),
        opened: HashMap::new(),
        beside: HashSet::new(),
        left_out: HashSet::new(),
        rooms: Vec::new(),
        around: HashSet::new(),
        behind: 0,
        boxed_in: HashMap::new(),
        list_insets: HashMap::new(),
        fitted: HashSet::new(),
        boxes_left_out: HashSet::new(),
        lines_left_out: HashSet::new(),
        lines_drawn: HashMap::new(),
        lines_cut: HashSet::new(),
        group_lines: None,
        grouped: None,
        in_text: HashSet::new(),
        widths: HashMap::new(),
        drawn: HashSet::new(),
        over: HashSet::new(),
        roomless: HashSet::new(),
        in_text_spacers: 0,
        enclosing: Vec::new(),
        enclosing_blocks: Vec::new(),
        enclosing_names: Vec::new(),
        styled_root: &styled.root,
        names: OnceCell::new(),
        part_styles: OnceCell::new(),
        direct: Vec::new(),
        grids: Vec::new(),
        grids_seen: HashSet::new(),
        markers: HashMap::new(),
        first_paragraphs: HashMap::new(),
        changed: grid::Changed::default(),
        cell_base: None,
        title_part: None,
        title_font: None,
        title_insets: None,
        on_template: false,
        number,
        faces: folio_core::fonts::fonts(db, build.project(db)),
        inline_math: Vec::new(),
        shaped: folio_core::runtime::drawn(db, build),
        hidden_at_start: folio_core::runtime::hidden_at_start(db, build),
        dynamics: HashMap::new(),
        plain: None,
    };
    index_blocks(&collected.root, &mut cx.blocks);

    let root_size = match styled.root.style.value(props, props.builtin("font-size")) {
        Some(Value::Length(size)) => *size,
        _ => Abs::pt(11.0),
    };
    let slides: Slides = match &sequenced.slides {
        Some(slides) => (**slides).clone(),
        None => {
            // No `#slide`, or a handout, which the Sequence stage warned
            // of: the whole document is one slide.
            let handout = matches!(
                styled.root.style.value(props, props.builtin("presentation")),
                Some(Value::Keyword(k)) if k.as_str() == "handout"
            );
            if !handout {
                diag::report(
                    db,
                    Diagnostic::warning(
                        styled.root.span,
                        "this document has no `#slide`, so the presentation has one slide",
                    )
                    .with_hint("write each slide as a `#slide[..]` (SPEC §11.3)"),
                );
            }
            one_slide(collected)
        }
    };
    // The template the master names (SPEC §11.3, D-903-1), whose master,
    // theme, slide size and layouts the deck is written on.
    // The deck's master (SPEC §11.3): the one `doc` names, or the last.
    let master_decl = sheet
        .deck_master(
            styled
                .root
                .style
                .value(props, props.builtin("slide-master")),
        )
        .map(|i| &sheet.masters[i]);
    let template = master_decl
        .and_then(|m| m.template.as_ref())
        .and_then(|t| Some((t, crate::pptx_template::load(db, build, t)?)));
    cx.on_template = template.is_some();
    // PowerPoint's slides are 1 to 56 inches a side: a slide outside that
    // is written at the nearest size, and what layout places on it is
    // scaled to fit (`scale`), as it is to a template's size.
    let side = |abs: Abs| emu(abs).clamp(914_400, 51_206_400);
    let laid = (
        emu(slides.size.width).max(1),
        emu(slides.size.height).max(1),
    );
    let size = match &template {
        Some((_, read)) => read.size,
        None => (side(slides.size.width), side(slides.size.height)),
    };
    let scale = (size.0 as f64 / laid.0 as f64, size.1 as f64 / laid.1 as f64);
    if template.is_none() && size != laid {
        let span = master_decl.map_or(styled.root.span, |m| m.span);
        diag::report(
            db,
            Diagnostic::warning(
                span,
                "PowerPoint's slides are 1 to 56 inches a side, so the presentation's slides \
                 are made that size",
            )
            .with_code("pptx-slide-size"),
        );
    }

    // The master's text styles and the theme's fonts.
    let base = run_style(props, &styled.root.style);
    // On a template, these are left out with the rest of the master
    // (D-903-2), but text still carries only what differs from them, so
    // that it takes the template's master's styles.
    let (title_style, body_style) = match master_decl {
        Some(master) => (
            placeholder_style(props, master, "title", root_size),
            placeholder_style(props, master, "body", root_size),
        ),
        None => (TextStyle::default(), TextStyle::default()),
    };
    let mut theme = Theme::default();
    let minor = family(&body_style).or_else(|| family(&base));
    let major = family(&title_style).or_else(|| minor.clone());
    if let Some(minor) = &minor {
        theme.set_font(FontSlot::Minor, minor);
    }
    if let Some(major) = &major {
        theme.set_font(FontSlot::Major, major);
    }
    // What the stylesheets map to the theme (SPEC §11.2) wins over the
    // fonts the master implies.
    let exported = &folio_core::style::cascade(db, build).theme;
    // A template keeps its own theme: what the stylesheets map to one is
    // left out, with a warning, and no colour or font refers to its slots.
    let unmapped = folio_core::style::ExportTheme::default();
    let exported = match (&template, master_decl) {
        (Some((declared, read)), Some(master)) => {
            crate::pptx_template::warn_replaced(db, props, master, declared, read, exported, laid);
            theme.set_font(FontSlot::Major, "");
            theme.set_font(FontSlot::Minor, "");
            &unmapped
        }
        _ => exported,
    };
    if let Some(major) = &exported.major_font {
        theme.set_font(FontSlot::Major, major);
    }
    if let Some(minor) = &exported.minor_font {
        theme.set_font(FontSlot::Minor, minor);
    }
    let mapped = mapped_slots(exported);
    cx.slots = mapped.clone().into();
    for (slot, rgb) in &mapped {
        theme.set_color(*slot, *rgb);
    }
    theme.name = master_decl
        .map(|m| m.name.to_string())
        .unwrap_or_else(|| "Folio".to_owned());
    let fonts = ThemeFonts {
        major: theme.font(FontSlot::Major).to_owned(),
        minor: theme.font(FontSlot::Minor).to_owned(),
    };
    // Speaker notes are set in the theme's body font. On a template it is
    // the template's, unknown to Folio: the theme's slot is left empty
    // above, so it names no family.
    let notes_font = fonts.family(Some(&FontRef::Minor));
    // The master's styles as the writer reads them: the body's from the
    // document's own style where the master says nothing, as the body
    // placeholder styles the document (§11.3).
    // On a template, body text keeps what differs from the document's own
    // style, the left-out body placeholder's included (D-903-2).
    let body_master = match &template {
        Some(_) => fonts.refer(&base),
        None => fonts.refer(&merge(&body_style, &base)),
    };
    let title_master = fonts.refer(&merge(&title_style, &body_master_plain(&base)));
    // The colour of body text that sets none on a slide master: the
    // master's, or on Folio's own masters without one the theme's text
    // colour. A template's placeholders set their own, unknown to Folio.
    let on_template = template.is_some();
    let body_text = |body: &TextStyle| match on_template {
        true => None,
        false => body.color.or(Some(Color::Scheme(ColorSlot::Dark1))),
    };
    let slide_background = master_decl
        .filter(|_| template.is_none())
        .and_then(background);
    if let Some(Color::Rgb(rgb)) = slide_background {
        cx.under = rgb;
    }
    let master = Master {
        name: master_decl
            .map(|m| m.name.to_string())
            .unwrap_or_else(|| "Folio".to_owned()),
        background: slide_background,
        title: title_master.clone(),
        title_align: None,
        layout_titles: Vec::new(),
        body: body_master.clone(),
        // Read from its slides once they are made.
        space_before: None,
        raises: Vec::new(),
        line_percent: None,
        title_line_percent: None,
    };
    // The other slide masters the slides are on (SPEC §11.3, #1321), in
    // the order the stylesheets define them, each with the styles the
    // writer reads: a slide on one takes its `body` placeholder over the
    // deck's, as it does in Folio's layout, and its `title` placeholder.
    // A template's master is every slide's (D-903-2).
    let mut others: Vec<(EcoString, Master)> = Vec::new();
    // How each of these masters says its titles are aligned: by its `title`
    // placeholder, or as the text of its slides.
    let text_align = master_decl
        .and_then(|master| placeholder_align(props, master, "body", root_size))
        .or_else(|| grid::alignment(props, &styled.root.style))
        .unwrap_or(folio_ooxml::deck::Align::Start);
    let mut title_aligns = vec![
        master_decl
            .and_then(|master| placeholder_align(props, master, "title", root_size))
            .unwrap_or(text_align),
    ];
    if template.is_none() {
        // Only the slides that are slides: one that holds nothing is none
        // (below).
        let used: HashSet<&EcoString> = slides
            .slides
            .iter()
            .filter(|s| !(s.blocks.is_empty() && s.title.is_none() && s.pictures.is_empty()))
            .filter_map(|s| s.master.as_ref())
            .filter(|name| Some(*name) != slides.master.as_ref())
            .collect();
        let mut found: Vec<usize> = used.iter().filter_map(|n| sheet.named(n)).collect();
        found.sort_unstable();
        for i in found {
            let other = &sheet.masters[i];
            let title = placeholder_style(props, other, "title", root_size);
            let body = placeholder_style(props, other, "body", root_size);
            // The deck's footer is every master's: PowerPoint's footer
            // placeholders are written from it alone.
            if other.placeholder("footer").is_some() {
                diag::report(
                    db,
                    Diagnostic::warning(
                        other
                            .placeholder("footer")
                            .map_or(other.span, |p| p.rule.span()),
                        eco_format!(
                            "a PowerPoint file takes its footer from the deck's slide master, so \
                             `{}`'s footer is left out of it",
                            other.name
                        ),
                    )
                    .with_code("pptx-footer-unsupported"),
                );
            }
            // Its slides' text inherits its `body` placeholder, which
            // styles them as a rule on the `#slide`, titles included.
            let slide_base = merge(&body, &merge(&body_style, &base));
            let align = |name| placeholder_align(props, other, name, root_size);
            title_aligns.push(align("title").or(align("body")).unwrap_or(text_align));
            others.push((
                other.name.clone(),
                Master {
                    name: other.name.to_string(),
                    background: background(other),
                    title: fonts.refer(&merge(&title, &body_master_plain(&slide_base))),
                    title_align: None,
                    layout_titles: Vec::new(),
                    body: fonts.refer(&slide_base),
                    space_before: None,
                    raises: Vec::new(),
                    line_percent: None,
                    title_line_percent: None,
                },
            ));
        }
    }

    // The layouts, by name, the last definition of each name winning; on a
    // template, its own, matched by name (D-903-3).
    let (layouts, layout_index) = match &template {
        Some((_, read)) => (crate::pptx_template::layouts(read), HashMap::new()),
        None => layouts(&sheet.layouts, size),
    };
    // Without a layout, the frames of the title and the body on each
    // master's slides.
    let frames = match layouts.is_empty() && sequenced.slides.is_some() {
        true => margin_frames(
            db,
            build,
            std::iter::once(master_decl.and_then(|m| sheet.named(&m.name)))
                .chain(others.iter().map(|(name, _)| sheet.named(name))),
            (size, scale),
            master_decl.is_some_and(|m| m.placeholder("footer").is_some()),
        ),
        false => Vec::new(),
    };
    let mut matcher = template
        .as_ref()
        .map(|_| crate::pptx_template::Matcher::new(&layouts, &sheet.layouts));
    let mut layout_of = |name: Option<&EcoString>| match &mut matcher {
        Some(matcher) => matcher.index(db, name),
        None => name
            .and_then(|name| layout_index.get(name).copied())
            .unwrap_or(0),
    };

    // The speaker notes' elements, found in one walk of the document tree.
    let wanted_notes: HashSet<Location> = slides
        .slides
        .iter()
        .flat_map(|s| s.notes.iter().copied())
        .collect();
    let note_elements: HashMap<Location, &Element> = match wanted_notes.is_empty() {
        true => HashMap::new(),
        false => folio_core::mapping::elements_at(root, &wanted_notes)
            .into_iter()
            .map(|e| (e.location, e))
            .collect(),
    };

    // The blocks in the margin, with all they hold.
    let mut in_margin = HashSet::new();
    margin_blocks(&collected.root, false, &mut in_margin);
    let mut deck_slides = Vec::with_capacity(slides.slides.len());
    // The background of the deck's master, under what has none of its own,
    // and the slide masters other than the deck's already warned of.
    let master_under = cx.under;
    let mut master_warned: HashSet<EcoString> = HashSet::new();
    // The speaker notes of slides that are no slides, waiting for one.
    let mut carried: Vec<Location> = Vec::new();
    // Where the last slide's first step slide is.
    // The figures that picture placeholders hold whole, with their pictures.
    let mut vacated: HashSet<Location> = HashSet::new();
    let mut last_slide = 0;
    // The steps of each slide (SPEC §10.1, §10.4), and each element's
    // parent, for what a step shows of what an element holds and what holds
    // a slide's picture.
    let step_styles = folio_core::pipeline::step_styles(db, build).clone();
    // The slides a step of which changes a drawing on them (#1269).
    let mut changed: HashSet<usize> = HashSet::new();
    if (slides.slides.iter()).any(|s| s.steps > 1 || !s.pictures.is_empty()) {
        cx.parents = folio_core::mapping::parents_of(root);
    }
    cx.widths = widths_beside_words(db, build, collected, &slides, &cx.parents, |at| {
        let marker = resolution.marker(at)?;
        marker.part.is_none().then(|| marker.text.clone())
    });
    for width in cx.widths.values_mut() {
        *width = *width * scale.0;
    }
    if crate::pipeline::office_mode(db, build) == folio_core::project::OfficeMode::Editable {
        cx.parents = folio_core::mapping::parents_of(root);
        let declared = layouts.clone();
        let made = plain::slides(
            &mut cx,
            plain::Of {
                styled,
                sheet,
                slides: &slides,
                frames: &frames,
                layout_index: &layout_index,
                declared: &declared,
                others: &others,
                master: &master,
                fonts: &fonts,
                notes_font: notes_font.as_deref(),
                note_elements: &note_elements,
                step_styles: step_styles.as_ref(),
                template: template.as_ref().map(|(_, read)| &**read),
                size,
                scale,
            },
            layouts,
        );
        let rest = Rest {
            styled,
            root,
            sheet,
            slides,
            deck_slides: made.slides,
            groups: made.groups,
            plannings: made.plannings,
            dynamics: Default::default(),
            unplayed: Unplayed::default(),
            played: None,
            layouts: made.layouts,
            bases: made.bases,
            frames: Vec::new(),
            master,
            others,
            title_aligns,
            master_decl,
            template,
            size,
            scale,
            theme,
            mapped,
            fonts,
            notes_font,
        };
        return Some(finish(cx, rest));
    }
    // The last slide that held nothing but notes, for a slide of their own
    // where no slide takes them.
    let mut notes_from: Option<(usize, &Slide)> = None;
    // Whether the last slide is not wanted.
    let mut left_out = false;
    for (index, slide) in slides.slides.iter().enumerate() {
        // A slide that holds nothing, such as an empty `#slide` or one of
        // speaker notes alone, is no slide, as it is no page of the PDF
        // slides.
        if slide.blocks.is_empty() && slide.title.is_none() && slide.pictures.is_empty() {
            // Its speaker notes go with the next slide that is one.
            if !slide.notes.is_empty() {
                notes_from = Some((index, slide));
            }
            carried.extend(slide.notes.iter().copied());
            continue;
        }
        // The notes it would take are left out with it.
        left_out = !wanted_slide(index);
        if left_out {
            carried.clear();
            continue;
        }
        let layout = layout_of(slide.layout.as_ref());
        let deck_layout = layouts.get(layout);
        // The stylesheets' own, and what stands in its areas where the
        // slide is set by them (D-1640-1).
        let named = slide.layout.as_ref();
        let sheet_layout = named
            .and_then(|name| sheet.layouts.iter().rfind(|l| l.name == *name))
            .or(sheet.layouts.first());
        let placing = slide.areas.as_deref();
        // The area each block stands in, with what the block holds.
        let mut within: HashMap<Location, usize> = HashMap::new();
        for (block, area) in placing.iter().flat_map(|a| &a.blocks) {
            if let Some(block) = cx.blocks.get(block) {
                stand_in(block, *area, &mut within);
            }
        }
        // Where not `body`.
        let area_of = |l: &Location| {
            let area = within.get(l).copied();
            area.filter(|&area| placing.is_some_and(|a| a.body() != Some(area)))
        };
        // Its slide master (SPEC §11.3, #1321): the deck's, or another one
        // the stylesheets define, with its text styles and background.
        let other = slide
            .master
            .as_ref()
            .filter(|name| Some(*name) != slides.master.as_ref());
        let slide_master = other.and_then(|name| others.iter().position(|(n, _)| n == name));
        if let Some(master) = other
            && slide_master.is_none()
            && master_warned.insert(master.clone())
        {
            diag::report(
                db,
                Diagnostic::warning(
                    slide.span,
                    eco_format!(
                        "a PowerPoint template's master is every slide's, so this slide is on \
                         it, not on `{master}`"
                    ),
                )
                .with_code("pptx-slide-master"),
            );
        }
        let (slide_title, slide_body, master_background) = match slide_master {
            Some(k) => (
                &others[k].1.title,
                &others[k].1.body,
                others[k].1.background,
            ),
            None => (&title_master, &body_master, None),
        };
        let slide_background = slide.background.map(rgb_color);
        cx.under = match slide_background.or(master_background) {
            Some(Color::Rgb(rgb)) => rgb,
            _ => master_under,
        };
        cx.unders.insert(index, cx.under);
        // Speaker notes: plain text of the selected tree, which keeps them,
        // the same on every slide a slide's steps split into.
        let notes_of: Vec<Location> = carried
            .drain(..)
            .chain(slide.notes.iter().copied())
            .collect();
        // A slide of several steps is a slide per step, which look like
        // one animated slide (SPEC §10.4).
        let steps = slide.steps.max(1);
        last_slide = deck_slides.len();
        cx.cell_base = template.is_none().then(|| slide_body.clone());
        cx.changed = match steps > 1 {
            true => grid::Changed::new(
                slide,
                step_styles.as_ref().and_then(|s| s.slides.get(index)),
                &cx.parents,
            ),
            false => grid::Changed::default(),
        };
        cx.ruled_steps = step_styles
            .as_ref()
            .and_then(|s| s.slides.get(index))
            .into_iter()
            .flat_map(|s| s.steps.iter().flat_map(|step| &step.restyled))
            .filter(|(_, style)| ruled::has_lines(props, style, slide.span))
            .map(|(location, _)| *location)
            .collect();
        cx.relined = step_styles
            .as_ref()
            .and_then(|s| s.slides.get(index))
            .into_iter()
            .flat_map(|s| s.steps.iter().flat_map(|step| &step.restyled))
            .filter(|(location, style)| {
                let block = cx.blocks.get(location);
                block.is_some_and(|b| ruled::relines(props, [&b.style, style], b.span))
            })
            .map(|(location, _)| *location)
            .collect();
        cx.boxed_steps = step_styles
            .as_ref()
            .and_then(|s| s.slides.get(index))
            .into_iter()
            .flat_map(|s| s.steps.iter().flat_map(|step| &step.restyled))
            .filter(|(_, style)| {
                let look = Look::styled(props, style, slide.span, cx.under);
                look.fill.is_some() || look.borders.iter().any(Option::is_some)
            })
            .map(|(location, _)| *location)
            .collect();
        let placeholders: Vec<Frame> = deck_layout.map_or_else(Vec::new, |l| {
            l.placeholders
                .iter()
                .filter(|p| p.kind == PlaceholderKind::Picture)
                .map(|p| p.frame)
                .collect()
        });
        let step_view = |step: u32| {
            (steps > 1).then(|| {
                let styles = step_styles
                    .as_ref()
                    .and_then(|s| s.slides.get(index))
                    .and_then(|s| s.steps.get(step as usize - 1));
                StepView::new(slide, step, styles)
            })
        };
        // The slide's pictures, but for those in the margin, shapes there with
        // their captions, and for a figure in another one, whose images are
        // the outer one's.
        let figures: Vec<Location> = (slide.pictures.iter().copied())
            .filter(|l| !in_margin.contains(l) && !cx.stands_in_one(*l, &slide.pictures))
            .collect();
        // The figures of one picture that a placeholder holds on every step
        // that shows them.
        let mut holding: HashMap<Location, bool> = HashMap::new();
        cx.roomless.clear();
        let mut loose: HashSet<Location> = HashSet::new();
        for step in (1..=steps).filter(|_| !placeholders.is_empty() && placing.is_none()) {
            cx.step = step_view(step);
            let mut held = 0;
            for location in &figures {
                let Some(block) = cx.blocks.get(location).copied() else {
                    continue;
                };
                let mut pictures = Vec::new();
                cx.images(block, &mut pictures);
                let alone = pictures.len() == 1;
                let shows = matches!(cx.shown(*location), Shown::Visible(_))
                    && holds_words(block, collected);
                for (picture, _) in pictures {
                    if !matches!(cx.shown(picture), Shown::Visible(_)) {
                        // A caption shown before its picture has none to
                        // stand under.
                        if shows {
                            holding.insert(*location, false);
                        }
                        continue;
                    }
                    let holds = held < placeholders.len();
                    held += usize::from(holds);
                    match holds {
                        true => cx.roomless.insert(picture),
                        false => loose.insert(picture),
                    };
                    *holding.entry(*location).or_insert(alone) &= holds;
                }
            }
        }
        // One that stands where layout sets it on another step keeps its
        // room, and so does one in a line with an image that no placeholder
        // holds.
        cx.roomless.retain(|l| !loose.contains(l));
        if !cx.roomless.is_empty() {
            for location in &figures {
                if let Some(block) = cx.blocks.get(location).copied() {
                    cx.keep_shared_rooms(block);
                }
            }
        }
        for step in 1..=steps {
            cx.step = step_view(step);
            let mut out = DeckSlide::new(layout);
            out.background = slide_background;
            out.master = slide_master.map_or(0, |k| k + 1);
            let own_frames = frames.get(out.master);
            let body_frame = deck_layout
                .and_then(|l| l.frame(&PlaceholderKind::Body))
                .or(own_frames.map(|[_, body]| *body))
                .unwrap_or_else(|| default_body(size));
            let mut free = Vec::new();
            let mut pictured = Vec::new();

            cx.skip.clear();
            cx.pictures.clear();
            cx.drawn.clear();
            cx.over.clear();
            // The title: the element with `slide-role: title`, or where no
            // element has it, the first part of a template that does, such
            // as the exam's question on slides (SPEC §13.1).
            cx.title_part = None;
            // On a slide set by areas without such an element, the first
            // that names the area `title`.
            let title = slide.title.or_else(|| {
                let areas = placing?;
                let area = areas
                    .areas
                    .iter()
                    .position(|a| a.name.as_str() == "title")?;
                areas
                    .blocks
                    .iter()
                    .find(|(l, a)| *a == area && !slide.pictures.contains(l))
                    .map(|(l, _)| *l)
            });
            // The area its title stands in, and whether anything else does.
            let titled = title.and_then(|title| {
                let areas = placing?;
                let at = areas.of(title)?;
                let mut blocks = areas.blocks.iter();
                let shared = blocks.any(|(l, area)| *area == at && *l != title);
                Some((at, &areas.areas[at], shared))
            });
            let moved_title = titled
                .filter(|(_, area, _)| area.name.as_str() != "title")
                .and_then(|(_, area, _)| area_frame(sheet_layout?, area.name.as_str(), size));
            out.title_frame = moved_title;
            // The block that holds each of its paragraphs: one of those it is
            // made of, or itself.
            let mut title_owners = Vec::new();
            let title_block = match title {
                Some(title) => cx.blocks.get(&title).copied(),
                // Only the `#slide` or the first block it holds gives one,
                // so a second question on a slide keeps its own heading.
                None => {
                    let part = cx.blocks.get(&slide.start).and_then(|b| {
                        title_part(b, props).or_else(|| {
                            b.children
                                .iter()
                                .find_map(|child| match child {
                                    TextFlow::Block(first) if first.part.is_none() => Some(first),
                                    _ => None,
                                })
                                .and_then(|first| title_part(first, props))
                        })
                    });
                    cx.title_part = part;
                    part
                }
            };
            if let Some(block) = title_block {
                let mut body = TextBody::default();
                // The title part itself, which the body leaves out.
                let part = cx.title_part.take();
                // On a template, whose master's title look Folio does not
                // know, the title keeps only what its runs say beyond the
                // title's own style: its emphasis (D-903-2).
                let title_base = match &template {
                    Some(_) => fonts.refer(&run_style(props, &block.style)),
                    None => slide_title.clone(),
                };
                if part.is_some() {
                    cx.title_font = Some(match &template {
                        Some(_) => None,
                        None => fonts.family(slide_title.font.as_ref()),
                    });
                }
                let grouped = cx.grouped.replace(Vec::new());
                // A template's own title placeholder keeps its indents.
                cx.title_insets = (part.is_none() && template.is_none()).then(HashMap::new);
                cx.block(block, &title_base, &fonts, 0, &mut body, &mut free, false);
                title_owners = std::mem::replace(&mut cx.grouped, grouped).unwrap_or_default();
                cx.title_font = None;
                // Its text stands inside the padding around it, as in layout
                // (#2014).
                let insets = cx.title_insets.take().unwrap_or_default();
                let x = |v: i64| (v as f64 * scale.0).round() as i64;
                let past = |inset: i64| if inset > TEXT_SLACK { inset } else { 0 };
                for (paragraph, owner) in body.paragraphs.iter_mut().zip(&title_owners) {
                    if let Some((left, right)) = insets.get(owner) {
                        paragraph.inset = (past(x(*left)), past(x(*right)));
                    }
                }
                // A template's part takes the font, size and colour of the
                // text around it; as a title it takes the master's title
                // look, keeping only its own emphasis and a unit's raised
                // powers.
                if part.is_some() {
                    for run in body.paragraphs.iter_mut().flat_map(|p| &mut p.runs) {
                        run.style = TextStyle {
                            bold: run.style.bold,
                            italic: run.style.italic,
                            caps: run.style.caps,
                            hidden: run.style.hidden,
                            baseline: run.style.baseline,
                            // The room kept for an icon (D-1642-3), and
                            // a horizontal space (D-1345-4), in the size
                            // its spacing makes up the width at.
                            spacing: run.style.spacing,
                            size: run.style.size.filter(|_| {
                                run.style.spacing.is_some() && run.text.trim().is_empty()
                            }),
                            ..TextStyle::default()
                        };
                    }
                }
                cx.title_part = part;
                // PowerPoint centres a title in its placeholder; layout sets
                // one that shares its area, or has another's, at its top.
                if let Some((_, area, shared)) = titled {
                    body.anchor = match anchor(area.align) {
                        _ if shared => Some(folio_ooxml::deck::Anchor::Top),
                        None if moved_title.is_some() => Some(folio_ooxml::deck::Anchor::Top),
                        anchor => anchor,
                    };
                }
                // What stands in the area `title` may hold no text.
                if slide.title.is_some() || title.is_none() || !body.is_empty() {
                    out.title = Some(body);
                }
            }
            // Pictures: into the layout's picture placeholders, or placed
            // with the slide's other content where it has none.
            // The figures whose captions stand there with their pictures
            // (D-1734-1).
            let mut captioned: Vec<Location> = Vec::new();
            let mut captions: Vec<Caption> = Vec::new();
            // A picture without an image (a drawing, a formula, a table) is
            // written as the body writes it.
            let mut with_images = Vec::new();
            let mut placed = Vec::new();
            // Of what leaves the text, what stands in an area.
            let mut in_areas: Vec<(usize, Location, bool)> = Vec::new();
            // Whether an image stands in a grid's cell.
            let mut over_cells = false;
            for location in &figures {
                if let Some(block) = cx.blocks.get(location).copied() {
                    // One that holds more than its images and its caption,
                    // such as words beside an image, is written as the body
                    // writes any figure, but for the images drawn here
                    // (#1772).
                    let mixed = cx.writes_text(block) && cx.holds_more(block);
                    let area = area_of(location);
                    // On a slide set by areas, a picture without a caption
                    // alone in the area `picture`: others stand where
                    // layout sets them, with what is beside them, and so
                    // does one that starts as high as its row (D-2059-1).
                    let fills = match (placing, area) {
                        (Some(areas), Some(area)) => {
                            areas.areas[area].name.as_str() == "picture"
                                && !areas.in_row(area)
                                && areas.of(*location) == Some(area)
                                && areas.blocks.iter().filter(|(_, a)| *a == area).count() == 1
                                && !holds_text(block, collected)
                                && !mixed
                        }
                        (Some(_), None) => false,
                        (None, _) => true,
                    };
                    let mut pictures = Vec::new();
                    cx.images(block, &mut pictures);
                    let mut in_cells = HashSet::new();
                    cx.cell_images(block, cx.stands_in_cell(block), &mut in_cells);
                    over_cells |= !in_cells.is_empty();
                    if !pictures.is_empty() && !mixed {
                        with_images.push(*location);
                    }
                    let held = holding.get(location) == Some(&true);
                    let whole = held && cx.stands_free(block);
                    let caption = match whole {
                        true => cx.caption_of(block),
                        false => Vec::new(),
                    };
                    if !caption.is_empty() {
                        captioned.push(*location);
                    }
                    // A figure that goes to the placeholders whole leaves
                    // no room in the text.
                    if whole && !mixed && (!caption.is_empty() || !holds_words(block, collected)) {
                        vacated.insert(*location);
                        vacated.extend(pictures.iter().map(|(l, _)| *l));
                    }
                    // Nor does an image that a placeholder holds of one that
                    // stays in the text.
                    if mixed {
                        let held = pictures.iter().map(|(l, _)| *l);
                        vacated.extend(held.filter(|l| cx.roomless.contains(l)));
                    }
                    // The boxes of missing images in cells stand over the
                    // table too, as it holds none.
                    if mixed {
                        for object in cx.missing_in(block, &in_cells) {
                            let location = object.location;
                            cx.over.insert(location);
                            let shown = matches!(cx.shown(location), Shown::Visible(_));
                            if let Some(area) = area {
                                in_areas.push((area, location, shown));
                            }
                            if !shown {
                                placed.push(location);
                            } else if let Some(missing) = cx.missing(object, &fonts) {
                                cx.drawn.insert(location);
                                let around = [None, Some(block.location)];
                                cx.opened.entry(location).or_insert(around);
                                free.push(Free {
                                    location,
                                    kind: FreeKind::Native(Box::new(missing)),
                                });
                            }
                        }
                    }
                    for (location, picture) in pictures {
                        // A picture a step does not show is left off its slide.
                        let shown = matches!(cx.shown(location), Shown::Visible(_));
                        let place = placeholders.get(out.pictures.len()).copied();
                        let place = place.filter(|_| shown && fills);
                        let holds = place.is_some();
                        // One that a step hides keeps its place.
                        if in_cells.contains(&location) && !cx.roomless.contains(&location) {
                            cx.over.insert(location);
                        }
                        if mixed && !holds && !in_cells.contains(&location) {
                            continue;
                        }
                        if mixed && shown {
                            cx.drawn.insert(location);
                        }
                        if let Some(area) = area {
                            in_areas.push((area, location, shown && !holds));
                        }
                        if !shown {
                            placed.push(location);
                            continue;
                        }
                        if let Some(place) = place {
                            placed.push(location);
                            pictured.push(location);
                            if !caption.is_empty() {
                                captions.push(Caption {
                                    location: caption[0].location,
                                    body: cx.caption(&caption, &fonts, &mut free),
                                    paragraphs: caption
                                        .iter()
                                        .flat_map(|b| paragraphs_of(b))
                                        .collect(),
                                    align: grid::alignment(props, &caption[0].style),
                                    picture: out.pictures.len(),
                                });
                            }
                            out.pictures.push((picture, place));
                        } else {
                            // Its caption stands below it.
                            let around = [None, Some(block.location)];
                            cx.opened.entry(location).or_insert(around);
                            free.push(Free {
                                location,
                                kind: FreeKind::Picture(picture, None),
                            });
                        }
                    }
                }
            }
            // The body: every other block of the slide, each paragraph
            // with the block it is the content of, whose box measures it.
            let mut body = TextBody::default();
            cx.skip = title
                .iter()
                .chain(&with_images)
                .chain(placing.iter().flat_map(|a| a.blocks.iter().map(|(l, _)| l)))
                .copied()
                .collect();
            cx.pictures = with_images
                .iter()
                .filter(|l| !captioned.contains(l))
                .copied()
                .collect();
            // Without the figures whose captions leave it with their
            // pictures. On a slide set by areas, what stands in none and in
            // the area `body`: not the blocks of a section that stands in one
            // whole, which the slide lists in its place (#2060).
            let flowing: Vec<Location> = slide
                .blocks
                .iter()
                .filter(|l| !within.contains_key(*l))
                .chain(placing.iter().flat_map(|a| {
                    let blocks = a.blocks.iter();
                    blocks
                        .filter(|(_, at)| Some(*at) == a.body())
                        .map(|(l, _)| l)
                }))
                .copied()
                .filter(|l| !captioned.contains(l))
                .collect();
            let pictures = free.len();
            let spacers = (cx.in_text_spacers, cx.behind);
            let owners = cx.text(&flowing, title, (slide_body, &fonts), &mut body, &mut free);
            if !body.is_empty() {
                out.body = Some(body);
            }
            let away: Vec<Location> = cx.away.drain(..).collect();
            // The title leaves the text of its own area, which stands clear
            // of it as of what layout places there.
            let title_in = |area: Option<usize>| match titled {
                Some((at, _, shared)) => {
                    let at = Some(at).filter(|at| placing.and_then(|a| a.body()) != Some(*at));
                    title.filter(|_| shared && at == area)
                }
                None => None,
            };
            let laid: Vec<Location> = free
                .iter()
                // A box the text stands in is behind it.
                .filter(|f| !cx.holds_text(f))
                .map(|f| f.location)
                .filter(|l| !in_areas.iter().any(|(_, at, _)| at == l))
                // A picture among words stands on its line (D-1642-3).
                .filter(|l| !cx.in_text.contains(l))
                // One in the margin stands beside the text, not above it.
                .filter(|l| !cx.beside.contains(l))
                .chain(title_in(None))
                .collect();
            let lined =
                (cx.in_text_spacers, cx.behind) != spacers || free.iter().any(Free::under_text);
            cx.report_rooms(lined);
            // Each other area's text, in its placeholder.
            let mut parts = Vec::new();
            for (n, area) in placing.iter().flat_map(|a| a.areas.iter().enumerate()) {
                let blocks: Vec<Location> = placing
                    .iter()
                    .flat_map(|a| &a.blocks)
                    .filter(|(l, at)| *at == n && area_of(l) == Some(n))
                    .map(|(l, _)| *l)
                    .collect();
                if blocks.is_empty() {
                    continue;
                }
                let mut text = TextBody::default();
                let before = free.len();
                let spacers = (cx.in_text_spacers, cx.behind);
                let owners = cx.text(&blocks, title, (slide_body, &fonts), &mut text, &mut free);
                let away: Vec<Location> = cx.away.drain(..).collect();
                if text.is_empty() {
                    continue;
                }
                let own = &free[before..];
                let pictures = in_areas.iter().filter(|(at, ..)| *at == n);
                let laid: Vec<Location> = pictures
                    .clone()
                    .filter(|(.., free)| *free)
                    .map(|(_, l, _)| *l)
                    .chain(
                        own.iter()
                            .filter(|f| !cx.holds_text(f))
                            .map(|f| f.location)
                            .filter(|l| !cx.in_text.contains(l) && !cx.beside.contains(l)),
                    )
                    .chain(title_in(Some(n)))
                    .collect();
                let lined =
                    (cx.in_text_spacers, cx.behind) != spacers || own.iter().any(Free::under_text);
                cx.report_rooms(lined);
                parts.push(Part {
                    area: n,
                    owners,
                    elsewhere: away
                        .into_iter()
                        .chain(pictures.map(|(_, l, _)| *l))
                        .chain(
                            with_images
                                .iter()
                                .filter(|l| area_of(l) == Some(n))
                                .copied(),
                        )
                        .chain(laid.iter().copied())
                        .filter(|l| !cx.beside.contains(l))
                        .collect(),
                    laid,
                    lined,
                });
                out.areas.push(AreaText {
                    name: area.name.to_string(),
                    // Found once every step is made, below.
                    placeholder: None,
                    frame: body_frame,
                    moved: true,
                    body: text,
                });
            }
            // The slide's pictures above the boxes of a grid that holds them,
            // or its table, whose cells' fill would cover them.
            if free[pictures..].iter().any(|f| match f.kind {
                FreeKind::Cells(_) => true,
                FreeKind::Table(..) => over_cells,
                _ => false,
            }) {
                free.rotate_left(pictures);
            }
            let notes = cx.notes(&note_elements, &notes_of, notes_font.as_deref());
            if !notes.is_empty() {
                out.notes = Some(notes);
            }
            // What leaves the body, whose boxes are not its text's; what
            // stands in the margin takes none of its room.
            let elsewhere = placed
                .into_iter()
                .filter(|l| !in_areas.iter().any(|(_, at, _)| at == l))
                .chain(title.filter(|_| titled.is_none()))
                .chain(away)
                .chain(with_images.iter().filter(|l| area_of(l).is_none()).copied())
                .chain(laid.iter().copied())
                .filter(|l| !cx.beside.contains(l))
                .collect();
            deck_slides.push(Draft {
                out,
                title: title_block.map(|block| block.location),
                title_owners,
                pictured,
                captions,
                elsewhere,
                free,
                laid,
                lined,
                areas: parts,
                body_frame,
                title_in: titled
                    .map(|_| (moved_title, title.filter(|_| titled.is_some_and(|t| t.2)))),
                own_title: title,
                title_frame: moved_title
                    .or_else(|| deck_layout.and_then(|l| l.frame(&PlaceholderKind::Title)))
                    .or(own_frames.map(|[title, _]| *title))
                    .unwrap_or_else(|| default_frame(size, &PlaceholderKind::Title)),
                owners,
                fitting: Fitting::of(
                    props,
                    &styled.root.style,
                    cx.blocks.get(&slide.start).map(|b| &b.style),
                ),
                span: slide.span,
                group: index,
                step: cx.step.as_ref().map_or(0, |step| step.number),
                text: body_text(slide_body),
            });
        }
        cx.step = None;
        // The placeholder of each area on the slide's layout, or, on a
        // template's that lacks it, a text box where the area is.
        if let Some(areas) = placing {
            let drafts = &mut deck_slides[last_slide..];
            let flows = sheet_layout.is_some_and(|l| l.area("body").is_some())
                || drafts.iter().any(|d| d.out.body.is_some());
            let on = template
                .as_ref()
                .and_then(|(_, read)| Some((&**read, read.layouts.get(layout)?)));
            let places = area_places(on, deck_layout, sheet_layout, flows);
            let mut reported = HashSet::new();
            for draft in drafts {
                for (text, part) in draft.out.areas.iter_mut().zip(&draft.areas) {
                    if let Some((placeholder, frame)) = places.get(&text.name) {
                        text.placeholder = Some(placeholder.clone());
                        text.frame = *frame;
                        text.moved = false;
                        continue;
                    }
                    if let Some(frame) = sheet_layout.and_then(|l| area_frame(l, &text.name, size))
                    {
                        text.frame = frame;
                    }
                    if reported.insert(part.area)
                        && let Some((block, _)) =
                            areas.blocks.iter().find(|(_, area)| *area == part.area)
                    {
                        let span = cx.blocks.get(block).map_or(slide.span, |b| b.span);
                        let element = cx.element_name(*block).unwrap_or_default();
                        let at = cx.id(span, *block);
                        cx.direct.push(folio_ooxml::docx::Direct {
                            property: "slide-area".to_owned(),
                            element,
                            reason: folio_ooxml::report::DirectReason::FixedPlace,
                            at,
                        });
                    }
                }
            }
        }
        // So are those of an aligned slide, whose content stands where its
        // last step sets it (SPEC §11.3, D-1634-1).
        let aligned = slide.steps > 1 && slide.aligns();
        // And of one a step of which restyles ruled lines.
        let ruled = !cx.relined.is_empty();
        if std::mem::take(&mut cx.changes) || aligned || ruled {
            changed.insert(index);
        }
    }
    if left_out {
        carried.clear();
    }
    // Notes after the last slide go with it: with each slide its steps
    // split into. Where no slide holds anything, they go on a slide of
    // their own, blank but for them, rather than nowhere (#921).
    if !carried.is_empty()
        && deck_slides.is_empty()
        && let Some((index, slide)) = notes_from
    {
        // On the layout the slide asked for.
        let layout = layout_of(slide.layout.as_ref());
        deck_slides.push(Draft {
            out: DeckSlide::new(layout),
            title: None,
            title_owners: Vec::new(),
            pictured: Vec::new(),
            captions: Vec::new(),
            elsewhere: Vec::new(),
            free: Vec::new(),
            laid: Vec::new(),
            lined: false,
            areas: Vec::new(),
            body_frame: layouts
                .get(layout)
                .and_then(|l| l.frame(&PlaceholderKind::Body))
                .or(frames.first().map(|[_, body]| *body))
                .unwrap_or_else(|| default_body(size)),
            title_in: None,
            own_title: None,
            title_frame: frames.first().map_or_else(
                || default_frame(size, &PlaceholderKind::Title),
                |[title, _]| *title,
            ),
            owners: Vec::new(),
            fitting: Fitting::of(props, &styled.root.style, None),
            span: slide.span,
            group: index,
            step: 0,
            text: body_text(&body_master),
        });
        last_slide = 0;
    }
    if !carried.is_empty() {
        for made in &mut deck_slides[last_slide..] {
            let more = cx.notes(&note_elements, &carried, notes_font.as_deref());
            made.out
                .notes
                .get_or_insert_with(TextBody::default)
                .paragraphs
                .extend(more.paragraphs);
        }
    }

    // Free content goes where Folio's layout of the slides puts it
    // (D-92-2): the build is laid out only when a slide has some.
    // A table's cells too, whose boxes size its tracks.
    let wanted: HashSet<Location> = deck_slides
        .iter()
        .flat_map(|made| made.free.iter())
        .flat_map(Free::placed_at)
        .collect();
    // And the blocks of the body's paragraphs, which measure whether the
    // body fits its placeholder (SPEC §11.3): only where they are.
    let measured: HashSet<Location> = deck_slides.iter().flat_map(Draft::measured).collect();
    // The nodes of the inline boxes drawn as shapes (SPEC §7.2).
    let inline_wanted: HashSet<SourceRef> = deck_slides
        .iter()
        .flat_map(|made| made.free.iter())
        .filter_map(|f| match &f.kind {
            FreeKind::Inline(boxed) | FreeKind::OverInline(boxed) => Some(boxed.source),
            _ => None,
        })
        .collect();
    // How far down layout moves the content of each aligned slide, by its
    // index, where it has several, its step, and its area where not `body`,
    // in EMU on the slide.
    let mut moves: HashMap<(usize, u32, Option<usize>), i64> = HashMap::new();
    let mut note_moves = |pages: &folio_core::layout::Pages, only: Option<(usize, u32)>| {
        for aligned in &pages.aligned {
            let Some(group) = slides.slides.iter().position(|s| s.start == aligned.slide) else {
                continue;
            };
            let step = match only {
                None => 0,
                Some((of, step)) if of == group => step,
                Some(_) => continue,
            };
            // A row at the top (`align-areas: start`) is where Folio's own
            // placeholders set it; a template's may set each text elsewhere.
            let areas = slides.slides[group].areas.as_deref();
            let at = areas.zip(aligned.area.as_ref());
            let placed = at.and_then(|(set, name)| set.areas.iter().find(|a| a.name == *name));
            if placed.is_some_and(|a| a.align == AlignContent::Start) && !on_template {
                continue;
            }
            let moved = (aligned.moved.to_pt() * EMU_PER_PT * scale.1).round() as i64;
            let area = aligned.area.as_ref().and_then(|name| {
                let areas = slides.slides[group].areas.as_deref()?;
                let area = areas.areas.iter().position(|a| a.name == *name)?;
                (Some(area) != areas.body()).then_some(area)
            });
            moves.insert((group, step, area), moved);
        }
    };
    let mut marks = Marks {
        markers: &cx.markers,
        led: HashSet::new(),
        footed: HashSet::new(),
        columned: HashSet::new(),
    };
    marks.add(&collected.root, props);
    let (mut boxes, mut extents, inline) = match wanted.is_empty() && measured.is_empty() {
        true => Default::default(),
        false => {
            // The last layout pass of the page-number fixpoint, which lays
            // the build out for measurement and reports nothing (SPEC
            // §2.3); the PPTX build itself reports no layout warnings.
            let settled = folio_core::pipeline::settle(db, build).clone();
            // A sample's build keeps its sample (SPEC §10.6).
            let pass = build.pass_of(db, settled);
            folio_core::layout::pages(db, pass)
                .as_ref()
                .map(|pages| {
                    note_moves(pages, None);
                    let raised = raised(db, pass);
                    let (boxes, extents) = boxes(pages, &wanted, &measured, &marks, &raised, scale);
                    let inline = match inline_wanted.is_empty() {
                        true => InlineParts::new(),
                        false => inline_parts(pages, &inline_wanted, scale),
                    };
                    (boxes, extents, inline)
                })
                .unwrap_or_default()
        }
    };
    // The drawings written as shapes, as the same layout pass resolved
    // them (SPEC §9.4).
    let natives: Vec<Location> = deck_slides
        .iter()
        .flat_map(|made| made.free.iter())
        .flat_map(|f| match &f.kind {
            FreeKind::Native(_) => vec![f.location],
            FreeKind::Dynamic(dynamic) => dynamic.drawings.iter().copied().collect(),
            _ => Vec::new(),
        })
        .collect();
    let mut drawings: Drawings = match natives.is_empty() {
        true => Drawings::new(),
        false => {
            let settled = folio_core::pipeline::settle(db, build).clone();
            let pass = build.pass_of(db, settled);
            natives
                .iter()
                .filter_map(|l| {
                    let drawing = folio_core::layout::placed_drawing(db, pass, *l)?;
                    Some(((*l, 0), drawing.clone()))
                })
                .collect()
        }
    };
    // Text that starts with another block on another step stands where that
    // step's pages set it: the build's own layout sets the blocks one below
    // the other (D-1969-1).
    if !on_template {
        let mut starts: HashMap<(usize, Option<usize>), Location> = HashMap::new();
        for made in &deck_slides {
            for (area, owners, _) in made.parts() {
                if let Some(first) = owners.first()
                    && starts.entry((made.group, area)).or_insert(*first) != first
                {
                    changed.insert(made.group);
                }
            }
        }
    }
    // The slides a step of which changes a drawing on them place their
    // free content from the step's pages as PDF shows them, and write their
    // native drawings as the step's build resolves them (SPEC §10.4,
    // #1262, #1269): what the step leaves out is not there, what it hides
    // is left out of the pictures with its space kept, and its alerts and
    // `:step` rules apply. Only those slides' steps are laid out.
    let mut step_boxes: HashMap<(usize, u32), Boxes> = HashMap::new();
    let mut step_inline: HashMap<(usize, u32), InlineParts> = HashMap::new();
    // And their text's blocks, so that each step's body starts below that
    // step's own pictures (D-907-1, #1274).
    let mut step_extents: HashMap<(usize, u32), Extents> = HashMap::new();
    if deck_slides
        .iter()
        .any(|made| made.step != 0 && changed.contains(&made.group))
    {
        let settled = folio_core::pipeline::settle(db, build).clone();
        let pass = build.pass_of(db, settled);
        let plain = folio_core::layout::pages(db, pass).as_ref();
        let steps = deck_slides.iter().filter(|m| changed.contains(&m.group));
        let steps: BTreeSet<u32> = steps.map(|m| m.step).collect();
        for &step in steps.iter().filter(|&&step| step != 0) {
            folio_core::layout::check_fitted_step(db, pass, step);
        }
        for made in deck_slides
            .iter()
            .filter(|made| made.step != 0 && changed.contains(&made.group))
        {
            let wanted: HashSet<Location> = made.free.iter().flat_map(Free::placed_at).collect();
            // Where the step cannot be laid out, the slide keeps the
            // build's own layout.
            let (Some(plain), Some(pages)) = (
                plain,
                folio_core::layout::slide_step_pages(db, pass, made.group, made.step),
            ) else {
                continue;
            };
            let mut on = plain.clone();
            on.pages = pages.into_iter().collect();
            let wanted_extents: HashSet<Location> = made.measured().collect();
            step_boxes.insert(
                (made.group, made.step),
                self::boxes(&on, &wanted, &HashSet::new(), &marks, &Raised::new(), scale).0,
            );
            // And the inline boxes on the step's pages, all of them this
            // slide's.
            if !inline_wanted.is_empty() {
                step_inline.insert(
                    (made.group, made.step),
                    inline_parts(&on, &inline_wanted, scale),
                );
            }
            // Measured on the step build's own pages, before what the
            // step hides is left out of them: a picture it hides keeps its
            // space there, as on its PDF step page.
            let at = pass.base(db).with_step(db, made.step);
            if let Some(laid) = folio_core::layout::pages(db, at).as_ref() {
                note_moves(laid, Some((made.group, made.step)));
                let measured: HashSet<Location> =
                    wanted.iter().chain(&wanted_extents).copied().collect();
                let raised = raised(db, at);
                step_extents.insert(
                    (made.group, made.step),
                    self::boxes(laid, &HashSet::new(), &measured, &marks, &raised, scale).1,
                );
            }
            let stepped = build.base(db).with_step(db, made.step);
            if let Some(step_text) = collect_text(db, stepped).as_ref() {
                let natives = made.free.iter().flat_map(|f| match &f.kind {
                    FreeKind::Native(_) => vec![f.location],
                    FreeKind::Dynamic(dynamic) => dynamic.drawings.iter().copied().collect(),
                    _ => Vec::new(),
                });
                for location in natives {
                    if let (Some(drawing), Some(plain)) = (
                        folio_core::layout::placed_drawing(db, stepped, location),
                        drawings.get(&(location, 0)),
                    ) {
                        let drawing = with_paragraphs_of(drawing, step_text, plain, collected);
                        drawings.insert((location, made.step), std::sync::Arc::new(drawing));
                    }
                }
            }
        }
    }
    // How the lines of each block stand in Folio's layout, for what a deck
    // sets by them in PowerPoint (SPEC §7.2, §11.3): on a template, only
    // where shapes stand on lines or layout places anything beside text.
    let mut line_sets: HashMap<Location, LineSet> = {
        // The spaces between paragraphs, which a template sets itself, are
        // measured between those lines (#1960).
        let lined = |made: &Draft| {
            made.lined || made.areas.iter().any(|part| part.lined) || !made.free.is_empty()
        };
        let wanted = !on_template || deck_slides.iter().any(lined);
        let settled = wanted.then(|| folio_core::pipeline::settle(db, build).clone());
        let set = settled.and_then(|s| {
            let pass = build.pass_of(db, s);
            let lines = folio_core::layout::lines(db, pass).as_ref()?;
            Some((lines, folio_core::text::text(db, pass).as_ref()?))
        });
        set.map_or_else(HashMap::new, |(lines, text)| {
            // How each face shares PowerPoint's single spacing, read once.
            let drops = std::cell::RefCell::new(HashMap::<usize, Option<f64>>::new());
            let set = |(owner, (index, block)): (&Location, &(usize, &TextBlock))| {
                let length = |name: &str| match block.style.value(props, props.builtin(name)) {
                    Some(Value::Length(l)) => *l,
                    _ => Abs::zero(),
                };
                let laid = lines;
                let mut lines = Cow::Borrowed(&laid.paragraphs.get(*index)?.lines[..]);
                let size = length("font-size");
                let paragraph = text.paragraphs.get(*index)?;
                let mut input = folio_core::layout::input(paragraph, props, cx.render.fonts);
                input.objects = laid.maths.metrics(&paragraph.objects);
                // The marker that PowerPoint sets as a bullet or a number is
                // not on its line, but in the room beside the line.
                let starts =
                    |m: &&EcoString| paragraph.shaped.paragraph.text.starts_with(m.as_str());
                let marker = cx.markers.get(owner).filter(starts).map_or(0, |m| m.len());
                let led = |range: &std::ops::Range<usize>| range.end <= marker;
                let more = without_marker(&mut lines, &paragraph.shaped, &input, led);
                let lines = &*lines;
                let of_style =
                    folio_core::layout::text_line_box(cx.render.fonts, &paragraph.style, props);
                // Its text on the line, not raised, and no objects, which
                // have no face.
                let ranges = paragraph.shaped.paragraph.segments.iter();
                let segments = paragraph.segments.iter().zip(&input.segments);
                let mut texts: Vec<_> = ranges
                    .zip(segments)
                    .filter(|(_, (_, m))| m.shift == Abs::zero())
                    .filter_map(|(t, (s, m))| {
                        let drop = *drops.borrow_mut().entry(s.face?).or_insert_with(|| {
                            let font = cx.render.fonts.faces().get(s.face?)?.font()?;
                            let spacing = font.office_spacing();
                            (spacing > 0.0).then(|| 1.0 - font.office_descent() / spacing)
                        });
                        // A marker beside the line is as large as the text there.
                        let share = match led(&t.range) && m.size > size {
                            true => size.to_pt() / m.size.to_pt(),
                            false => 1.0,
                        };
                        let own = m.size * share;
                        // A `line-height` sets how far its line reaches,
                        // whatever its font does.
                        let (ascent, descent) = match &input.style.strut {
                            Some(strut) => strut.text(&input.style, own),
                            None => (m.ascent * share, m.descent * share),
                        };
                        Some((&t.range, TextLine::of(own, ascent, descent, drop)))
                    })
                    .collect();
                // A line is its text's, where its marker is no larger.
                texts.sort_by_key(|(range, _)| led(range));
                let texts = || texts.iter().copied();
                // The largest text on a line is what PowerPoint spaces it by.
                let on = |line: &folio_core::layout::Line| {
                    texts()
                        .filter(|(range, _)| {
                            range.start < line.content_end && range.end > line.range.start
                        })
                        .map(|(_, text)| text)
                        .reduce(|a, b| if b.size > a.size { b } else { a })
                };
                let own = texts()
                    .map(|(_, text)| text)
                    .find(|t| t.size == size.to_pt());
                let mut set = LineSet::of(lines, on, own, size, of_style, scale)?;
                set.marker = more;
                // A template spaces its lines itself, and the percentage would
                // widen a line that holds a tall formula by more than
                // layout's leading: a block without a second line does not
                // need it.
                let mut wraps = false;
                let mut tall = false;
                for child in &block.children {
                    let TextFlow::Paragraph(index) = child else {
                        continue;
                    };
                    wraps |= laid.paragraphs.get(*index)?.lines.len() > 1;
                    tall |= holds_tall(text.paragraphs.get(*index)?, &laid.maths, size);
                }
                if on_template || (tall && !wraps) {
                    set.percent = SINGLE;
                    set.single = true;
                }
                // Cambria Math sets the parts of a fraction further apart.
                let formulas = collected.paragraphs.get(*index)?.objects.iter();
                let mut formulas = formulas
                    .filter_map(|o| collected.maths.get(o.math.as_ref()?.formula))
                    .map(|math| &math.formula);
                if !on_template
                    && tall
                    && !wraps
                    && texts().next().is_some()
                    && formulas.any(folio_ooxml::omml::has_fraction)
                {
                    let single = set.first.single(set.scale).1;
                    let reach = FRACTION * set.first.size / set.scale;
                    set.grown = (reach - set.raised - single).max(0.0);
                }
                if tall && wraps {
                    let first = lines.first()?;
                    let objects = collected.paragraphs.get(*index)?.objects.iter();
                    let mut maths = objects
                        .filter(|o| first.range.contains(&o.at))
                        .filter_map(|o| collected.maths.get(o.math.as_ref()?.formula))
                        .map(|math| &math.formula);
                    let above = set.raised + set.first.single(set.scale).1;
                    let reach = FRACTION * set.first.size / set.scale;
                    set.grows = Some(match maths.any(folio_ooxml::omml::has_fraction) {
                        true => (reach - above).max(0.0),
                        false => 0.0,
                    });
                }
                // One line of a formula alone, which has no face.
                let alone = collected.paragraphs.get(*index)?.objects.iter();
                let mut alone = alone.filter(|o| o.math.is_some()).peekable();
                if let [line] = lines
                    && texts().next().is_none()
                    && alone.peek().is_some()
                    && let Some(font) =
                        crate::office_shapes::text_font(props, &block.style, cx.render.fonts)
                    && font.office_spacing() > 0.0
                {
                    let drop = 1.0 - font.office_descent() / font.office_spacing();
                    let text = TextLine::of(size, line.ascent, line.descent, Some(drop));
                    let (single, drop) = text.single(set.scale);
                    // The line is as tall as text (SPEC §8.2), which has its room
                    // in PowerPoint's own spacing.
                    let sizes = || input.objects.iter();
                    let above = sizes().map(|m| m.ascent.to_pt()).fold(drop, f64::max);
                    let below = (sizes().map(|m| m.descent.to_pt())).fold(single - drop, f64::max);
                    let mut maths = alone.filter_map(|o| {
                        let math = collected.maths.get(o.math.as_ref()?.formula)?;
                        Some(&math.formula)
                    });
                    let fraction = match maths.any(folio_ooxml::omml::has_fraction) {
                        true => FRACTION * text.size / set.scale,
                        false => 0.0,
                    };
                    set.lone = Some((above.max(fraction), below));
                }
                // The lines of a block of several paragraphs are not known
                // by its first.
                let paragraphs = block.children.iter();
                let paragraphs = paragraphs.filter(|c| matches!(c, TextFlow::Paragraph(_)));
                if paragraphs.count() == 1 {
                    set.pieces = folio_core::layout::pieces(&input);
                }
                let gutter = input.style.hang.map_or(0.0, |hang| hang.gutter.to_pt());
                set.gutter = gutter;
                set.slot = laid.slots.get(*index)?.width.to_pt();
                set.stretches = stretches(&collected.paragraphs.get(*index)?.paragraph.text, lines);
                // Of all its paragraphs, such as those around a list in it.
                let own = block.children.iter().filter_map(|child| match child {
                    TextFlow::Paragraph(index) => Some(*index),
                    TextFlow::Block(_) => None,
                });
                set.whole = Whole::most(own.filter_map(|i| {
                    Whole::of(
                        collected.paragraphs.get(i)?,
                        &text.paragraphs.get(i)?.shaped.breaks,
                        &laid.paragraphs.get(i)?.lines,
                        laid.slots.get(i)?.width,
                    )
                }));
                // An image on its first line leaves the text, whose line is
                // no taller for it, as it is for a formula.
                let first = lines.first()?.range.clone();
                let objects = collected.paragraphs.get(*index)?.objects.iter();
                let mut objects = objects.filter(|o| first.contains(&o.at)).peekable();
                if objects.peek().is_some() && objects.all(|o| o.image.is_some()) {
                    set.raised = 0.0;
                }
                // Nor is its last line deeper for one that hangs below it.
                let last = lines.last()?.range.clone();
                let objects = collected.paragraphs.get(*index)?.objects.iter();
                let mut objects = objects.filter(|o| last.contains(&o.at)).peekable();
                if objects.peek().is_some() && objects.all(|o| o.image.is_some()) {
                    set.lowered = 0.0;
                }
                let objects = &collected.paragraphs.get(*index)?.objects;
                set.set_heights(lines, on, |line| {
                    let mut objects = objects.iter().filter(|o| line.range.contains(&o.at));
                    objects.any(|o| o.image.is_none())
                });
                Some((*owner, set))
            };
            cx.first_paragraphs.iter().filter_map(set).collect()
        })
    };
    // PowerPoint sets text in a placeholder across it, but for the padding
    // of a box drawn behind it: not for what layout leaves beside a block
    // without one.
    for made in deck_slides
        .iter()
        .filter(|made| !on_template && !made.lined)
    {
        let body = made.out.body.iter().map(|body| (body, made.body_frame));
        let body = body.map(|(body, frame)| (body, frame, &made.owners));
        let areas = made.out.areas.iter().zip(&made.areas);
        let areas = areas.filter(|(_, part)| !part.lined);
        let areas = areas.map(|(area, part)| (&area.body, area.frame, &part.owners));
        for (text, frame, owners) in body.chain(areas) {
            if text.columns.is_some() || text.paragraphs.len() != owners.len() {
                continue;
            }
            for (paragraph, owner) in text.paragraphs.iter().zip(owners) {
                if paragraph.level > 0 || paragraph.hang.is_some() {
                    continue;
                }
                let sides = 2 * INSET_X + paragraph.inset.0 + paragraph.inset.1;
                let width = (frame.width - sides) as f64 / EMU_PER_PT / scale.0;
                if let Some(set) = line_sets.get_mut(owner) {
                    set.slot = set.slot.max(width);
                }
            }
        }
    }
    // Text that PowerPoint breaks into more lines than layout does keeps its
    // height beside what layout places, which it would run into: on every
    // step alike.
    let placed: HashSet<usize> = deck_slides
        .iter()
        .filter(|made| {
            made.free
                .iter()
                .any(|f| !matches!(f.kind, FreeKind::Inline(_)))
        })
        .map(|made| made.group)
        .collect();
    let beside: HashSet<Location> = deck_slides
        .iter()
        .filter(|made| placed.contains(&made.group))
        .flat_map(|made| {
            let groups = made.free.iter().filter_map(|f| match &f.kind {
                FreeKind::Group(group) => Some(group.owners()),
                _ => None,
            });
            let groups = groups.flatten();
            made.blocks()
                .copied()
                .chain(made.cell_owners())
                .chain(groups)
        })
        .collect();
    for owner in &beside {
        if let Some(set) = line_sets.get_mut(owner)
            // Not in columns, whose lines are broken at another width.
            && (extents.first_lines.get(owner)).is_some_and(|f| set.count(f) == set.heights.len())
        {
            set.keep_height();
        }
    }
    // A slide taller than its page, whose pictures would run past its foot.
    let shift = |style: &ComputedStyle| match grid::alignment(props, style) {
        Some(folio_ooxml::deck::Align::Center) => 0.5,
        Some(folio_ooxml::deck::Align::End) => 1.0,
        _ => 0.0,
    };
    let before = |picture: Location| {
        let block = cx.blocks.get(&picture);
        block.map_or(0.0, |block| shift(&block.style))
    };
    let in_lines = |extents: &Extents| tall::in_lines(&collected.paragraphs, extents, shift);
    let smaller = tall::fit_pictures(
        &deck_slides,
        scale,
        (&mut boxes, &mut extents),
        (&mut step_boxes, &mut step_extents),
        (&cx.in_text, &cx.opened),
        (before, in_lines, |text, opens| {
            let block = cx.blocks.get(&text);
            let leading = block.map_or(0, |b| leading_of(cx.render.fonts, props, b));
            let half = if opens { 0 } else { leading / 2 };
            half + line_sets.get(&text).map_or(0, LineSet::lower)
        }),
        |texts| {
            most_percent(
                texts
                    .iter()
                    .filter_map(|l| line_sets.get(l))
                    .map(|s| s.percent),
            )
        },
    );
    // Their drawings are drawn again at that size, their text at its own.
    refit::redraw(
        db,
        build,
        &smaller.pictures,
        (&mut boxes, &mut step_boxes),
        &before,
    );
    // The text shrunk with them, as PowerPoint sets it then.
    let laid_for = smaller.text;
    let mut shrunk_blocks: HashMap<Location, f64> = HashMap::new();
    for made in &deck_slides {
        let Some(&tall::LaidFor::Shrunk(shrunk)) = laid_for.get(&made.group) else {
            continue;
        };
        let width = (made.body_frame.width - 2 * INSET_X) as f64 / scale.0;
        for owner in &made.owners {
            let percent = line_sets.get(owner).map_or(SINGLE, |set| set.percent);
            let share = tall::height_share(shrunk, percent);
            if shrunk_blocks.insert(*owner, share).is_some() {
                continue;
            }
            let Some(set) = line_sets.get_mut(owner) else {
                continue;
            };
            let every = std::iter::once(&mut extents).chain(step_extents.values_mut());
            let mut laid = every.filter_map(|e| {
                let own = e.boxes.get(owner)?.first()?.1.width;
                Some((own, e.first_lines.get_mut(owner)?))
            });
            let Some((own, first)) = laid.next() else {
                continue;
            };
            let reach = set.shrink(shrunk, width.min(own as f64));
            first.reach = reach;
            laid.for_each(|(_, first)| first.reach = reach);
        }
    }
    for (location, group, share) in smaller.pictures {
        // A drawing written as shapes is its picture here; the box of a
        // missing image is made smaller, its words at their own size.
        let drafts = deck_slides.iter_mut().filter(|made| made.group == group);
        for item in drafts.flat_map(|made| &mut made.free) {
            if item.location == location
                && let FreeKind::Native(native) = &mut item.kind
            {
                if native.missing.is_some() {
                    native.share = share;
                    continue;
                }
                item.kind = FreeKind::Laid {
                    alt: native.alt.clone(),
                    provenance: native.id,
                    math: None,
                };
            }
        }
        let span = cx.blocks.get(&location).map_or_else(
            || {
                slides
                    .slides
                    .get(group)
                    .map_or(Span::detached(), |s| s.span)
            },
            |block| block.span,
        );
        let element = cx.element_name(location).unwrap_or_default();
        let at = cx.id(span, location);
        cx.direct.push(folio_ooxml::docx::Direct {
            property: "width".to_owned(),
            element,
            reason: folio_ooxml::report::DirectReason::FittedToSlide,
            at,
        });
    }
    // Drawings written as shapes whose animation plays a flipbook show
    // its state at `from` before its start (SPEC §10.3).
    // A change of one of those drawings splits its slide, so that the
    // flipbook's split slides start there.
    let flipbooks = flipbook::before_planning(db, build, &deck_slides, &mut drawings);
    // The boxes behind text that is on another slide or page than they are.
    let mut left_boxes: Vec<Location> = Vec::new();
    // The dynamic elements the deck is to play, by their slides,
    // and what their states restyle (SPEC §10.5).
    let played = build.played(db).clone();
    let playing: Vec<(usize, Location)> = match &played {
        None => Vec::new(),
        Some(played) => folio_core::runtime::sites(db, build)
            .into_iter()
            .map(|site| (site.slide, site.element.location))
            .filter(|(_, at)| played.plays.contains(at))
            .collect(),
    };
    let restyled = folio_core::runtime::restyled_by(db, build);
    let mut unplayed = Unplayed::default();
    let mut fitted = Vec::with_capacity(deck_slides.len());
    let mut groups = Vec::new();
    // What the step planner made of each slide's steps, for the animation
    // coverage (#127).
    let mut plannings = Vec::new();
    // The steps each slide the planner joined shows, and each slide of a
    // split one, by its index.
    let mut shown: HashMap<usize, std::ops::RangeInclusive<u32>> = HashMap::new();
    // How much shorter PowerPoint sets each block's lines than Folio does:
    // its single spacing is about 1.2 times the font's size, where Folio's
    // lines are as tall as their text and `leading` apart (D-1432-1). Not
    // where its lines are given layout's distance (D-1960-1).
    let tighter: HashMap<Location, f64> = deck_slides
        .iter()
        .flat_map(|made| made.blocks().copied().chain(made.cell_owners()))
        .filter_map(|owner| {
            let block = cx.blocks.get(&owner)?;
            let length = |name: &str| match block.style.value(props, props.builtin(name)) {
                Some(Value::Length(l)) => Some(l.to_pt()),
                _ => None,
            };
            let size = length("font-size")?;
            let line = folio_core::layout::text_line_box(cx.render.fonts, &block.style, props);
            let single = 1.2 * size;
            let pitch = match line.set {
                Some(_) => line.height().to_pt(),
                None => single + line.leading.to_pt().max(0.0),
            };
            (single > 0.0 && pitch > 0.0).then(|| (owner, single / pitch))
        })
        .collect();
    // How tall a line of each block is in PowerPoint's single spacing.
    let singles: HashMap<Location, i64> = tighter
        .keys()
        .filter_map(|owner| {
            let block = cx.blocks.get(owner)?;
            match block.style.value(props, props.builtin("font-size")) {
                Some(Value::Length(size)) => Some((*owner, emu(*size * 1.2))),
                _ => None,
            }
        })
        .collect();
    // The leading of each block's lines, which Folio sets half above and
    // half below each and PowerPoint's single spacing leaves out: part of
    // the space between two blocks.
    let leadings: HashMap<Location, i64> = deck_slides
        .iter()
        .flat_map(|made| made.blocks().copied().chain(made.grouped_owners()))
        .filter_map(|owner| {
            let leading = leading_of(cx.render.fonts, props, cx.blocks.get(&owner)?) as f64;
            let share = shrunk_blocks.get(&owner).copied().unwrap_or(1.0);
            Some((owner, (leading * share).round() as i64))
        })
        .collect();
    // Where the text of each block stands in its box.
    let insides: HashMap<Location, Inside> = deck_slides
        .iter()
        .flat_map(|made| made.blocks().copied().chain(made.grouped_owners()))
        .flat_map(|owner| std::iter::once(owner).chain(cx.boxed_in.get(&owner).copied()))
        .filter_map(|at| {
            let block = cx.blocks.get(&at)?;
            let pitch = pitch_of(cx.render.fonts, props, block);
            let inside = Inside::of(props, block, cx.around.contains(&at), pitch);
            Some((at, inside))
        })
        .collect();
    let inner = inner_extents(&extents, &insides);
    // Where the content of each page starts.
    let mut tops: HashMap<usize, i64> = HashMap::new();
    for (page, f) in extents.values().flatten() {
        let top = tops.entry(*page).or_insert(f.y);
        *top = f.y.min(*top);
    }
    // And that of each area of a slide, by the blocks of its text: an area
    // starts as a page does (D-1977-1).
    let mut area_tops: HashMap<(Location, usize), i64> = HashMap::new();
    for made in &deck_slides {
        let by_areas = slides.slides.get(made.group);
        if by_areas.is_none_or(|slide| slide.areas.is_none()) {
            continue;
        }
        let body = (&made.owners, &made.elsewhere);
        let areas = made
            .areas
            .iter()
            .map(|part| (&part.owners, &part.elsewhere));
        for (owners, elsewhere) in std::iter::once(body).chain(areas) {
            let mut firsts: HashMap<usize, i64> = HashMap::new();
            let blocks = owners.iter().chain(elsewhere);
            for (page, f) in blocks.filter_map(|l| extents.get(l)).flatten() {
                let top = firsts.entry(*page).or_insert(f.y);
                *top = f.y.min(*top);
            }
            for owner in owners {
                area_tops.extend(firsts.iter().map(|(page, top)| ((*owner, *page), *top)));
            }
        }
    }
    let step_inner: HashMap<(usize, u32), Extents> = step_extents
        .iter()
        .map(|(at, extents)| (*at, inner_extents(extents, &insides)))
        .collect();
    // The blocks of each text on any step, and what leaves it, by its slide
    // and its area; the space layout keeps above each block, and the sides
    // of each text, alike on every step.
    let mut whole: BTreeMap<(usize, Option<usize>), [Vec<Location>; 2]> = BTreeMap::new();
    // The blocks whose text is aligned.
    let mut aligned_text: HashSet<Location> = HashSet::new();
    for made in &deck_slides {
        let areas = made.areas.iter().zip(&made.out.areas);
        let texts = areas.map(|(part, text)| {
            (
                Some(part.area),
                &part.owners,
                &part.elsewhere,
                Some(&text.body),
            )
        });
        let body = (None, &made.owners, &made.elsewhere, made.out.body.as_ref());
        for (area, owners, elsewhere, text) in std::iter::once(body).chain(texts) {
            let paragraphs = text.map_or(&[][..], |t| &t.paragraphs);
            for (paragraph, owner) in paragraphs.iter().zip(owners) {
                if paragraph.align.is_some() {
                    aligned_text.insert(*owner);
                }
            }
            let of = whole.entry((made.group, area)).or_default();
            for (of, more) in of.iter_mut().zip([owners, elsewhere]) {
                for location in more {
                    if !of.contains(location) {
                        of.push(*location);
                    }
                }
            }
        }
    }
    // How far in from its list the text of each block with hanging markers
    // stands: as its box does, and what `inner` leaves out of that.
    let list_insets: HashMap<Location, i64> = cx
        .list_insets
        .iter()
        .filter_map(|(owner, inset)| {
            let left = |extents: &Extents| Some(extents.get(owner)?.first()?.1.x);
            Some((*owner, inset + left(&inner)? - left(&extents)?))
        })
        .collect();
    let mut spaces: HashMap<Location, i64> = HashMap::new();
    let mut sides: HashMap<(usize, Option<usize>), (i64, i64)> = HashMap::new();
    for (at, [owners, elsewhere]) in &whole {
        // Folio does not know how far apart a template sets paragraphs, and
        // leaves them to it.
        if !on_template {
            spaces.extend(natural_spaces(
                owners, elsewhere, &inner, &leadings, &line_sets,
            ));
        }
        let x = |v: i64| (v as f64 * scale.0).round() as i64;
        let across = owners.iter().filter_map(|owner| {
            let around = cx.boxed_in.get(owner).unwrap_or(owner);
            let (_, f) = inner.get(around)?.first()?;
            // PowerPoint may set a line a little wider than Folio does,
            // which a box as wide as its text would break.
            let right = match cx.fitted.contains(around) && !aligned_text.contains(owner) {
                true => size.0,
                false => x(f.x + f.width),
            };
            // A text that is only a list starts where the list does, so that
            // its markers are inside the frame and its items as far in as
            // the slide master's levels (#1896).
            let list = list_insets.get(owner).zip(inner.get(owner)?.first());
            let left = list.map_or(f.x, |(inset, (_, own))| f.x.min(own.x - inset));
            Some((x(left), right))
        });
        if let Some(of) = across.reduce(|(a, b), (c, d)| (a.min(c), b.max(d))) {
            sides.insert(*at, of);
        }
    }
    // Text that shapes stand on or behind, or that content layout places is
    // beside, keeps layout's places, the room of the figures between it with
    // them.
    let placed = |made: &&Draft| made.lined || !made.laid.is_empty();
    for made in deck_slides.iter().filter(placed) {
        vacated.retain(|l| !made.elsewhere.contains(l));
    }
    let measured = Measured {
        extents: &inner,
        opened: &cx.opened,
        natural: on_template,
        tighter: &tighter,
        singles: &singles,
        leadings: &leadings,
        tops: &tops,
        area_tops: &area_tops,
        exact: &[],
        line_sets: &line_sets,
        scale: scale.1,
        keep_room: true,
        spaces: (!on_template).then_some(&spaces),
        vacated: &vacated,
        boxed_in: &cx.boxed_in,
        list_insets: &list_insets,
        fitted: &cx.fitted,
    };
    // The lines and the paragraphs of a title as far apart as layout sets
    // them (#2014).
    let title_sizes: Vec<Option<u32>> = std::iter::once(master.title.size)
        .chain(others.iter().map(|(_, m)| m.title.size))
        .collect();
    if !on_template {
        let above = title_spaces(&deck_slides, &extents, &line_sets, &title_sizes, |owner| {
            let block = cx.blocks.get(&owner)?;
            let leading = leading_of(cx.render.fonts, props, block);
            let pitch = pitch_of(cx.render.fonts, props, block);
            Some((Inside::of(props, block, false, pitch), leading))
        });
        for (made, spaces) in deck_slides.iter_mut().zip(above) {
            let size = made.title_size(&title_sizes);
            let paragraphs = made.out.title.iter_mut().flat_map(|t| &mut t.paragraphs);
            for ((paragraph, owner), space) in paragraphs.zip(&made.title_owners).zip(spaces) {
                paragraph.own_space = space.map(|space| rounded_space(space, scale));
                let set = line_sets.get(owner).map(|set| set.resized(size));
                let percent = set.map(|set| set.percent);
                paragraph.line_percent = percent.filter(|percent| *percent != SINGLE);
            }
        }
    }
    // The slides whose text PowerPoint's own anchor would not set where
    // layout does on every step: those that place content beside their text
    // on any step, and those whose steps hold different paragraphs. Each
    // with its area, `None` for the body.
    let mut uneven: HashSet<(usize, Option<usize>)> = deck_slides
        .iter()
        .flat_map(|made| {
            let beside = made.parts().filter(|(.., beside)| *beside);
            beside.map(|(area, ..)| (made.group, area))
        })
        .collect();
    // A step that shows none of a text sets none of it elsewhere.
    let mut texts: HashMap<(usize, Option<usize>), &[Location]> = HashMap::new();
    for made in &deck_slides {
        for (area, owners, _) in made.parts().filter(|(_, owners, _)| !owners.is_empty()) {
            if *texts.entry((made.group, area)).or_insert(owners) != owners {
                uneven.insert((made.group, area));
            }
        }
    }
    // And those whose areas start at one height (`align-areas`, D-2059-1),
    // where PowerPoint, or a template's placeholders, would align each by
    // itself.
    for made in &deck_slides {
        let Some(areas) = slides.slides.get(made.group).and_then(|s| s.areas.as_ref()) else {
            continue;
        };
        for (n, _) in areas
            .areas
            .iter()
            .enumerate()
            .filter(|(n, _)| areas.in_row(*n))
        {
            uneven.insert((made.group, (Some(n) != areas.body()).then_some(n)));
        }
    }
    // The slides whose text stands where layout aligns it, for the export
    // report.
    let mut fixed: Vec<&Slide> = Vec::new();
    // The grids written as shapes already warned of as too tall.
    let mut overflowing: HashSet<Span> = HashSet::new();
    // The lines of the captions that stand under pictures in placeholders.
    let caption_lines = deck_slides
        .iter()
        .any(|made| !made.captions.is_empty())
        .then(|| {
            let settled = folio_core::pipeline::settle(db, build).clone();
            folio_core::layout::lines(db, build.pass_of(db, settled))
        });
    // Those too long for their places, already reported.
    let mut long_captions: HashSet<Location> = HashSet::new();
    // Where a template's placeholders set their text.
    let anchors = |slide: &DeckSlide, area: Option<usize>| {
        let (_, read) = template.as_ref()?;
        let idx = match area {
            Some(n) => Some(slide.areas.get(n)?.placeholder.as_ref()?.idx),
            None => None,
        };
        read.anchor(read.layouts.get(slide.layout)?, idx)
    };
    // The slides of one source slide's steps are fitted together.
    let mut drafts = deck_slides.into_iter().peekable();
    while let Some(first) = drafts.next() {
        let group = first.group;
        let made: Vec<Draft> = std::iter::once(first)
            .chain(std::iter::from_fn(|| drafts.next_if(|d| d.group == group)))
            .collect();
        let first = &made[0];
        // Its title's place is read from the first step that has one.
        let titled = (made.iter()).find(|d| d.out.title.is_some());
        let titled = titled.unwrap_or(first);
        let (moved_title, shared_title) = titled.title_in.unwrap_or_default();
        let title_at = titled.own_title;
        let title_size = titled.title_size(&title_sizes);
        // Text stands where layout sets it, but in its placeholder on a
        // template and beside the placeholder of a picture, which layout set
        // in the text.
        let beside_picture = (slides.slides.get(first.group))
            .is_some_and(|s| s.areas.is_none() && !s.pictures.is_empty())
            && layouts.get(first.out.layout).is_some_and(|l| {
                (l.placeholders.iter()).any(|p| p.kind == PlaceholderKind::Picture)
            });
        let alone = !on_template && !beside_picture;
        // A title at the top of its box stands where layout sets it
        // (D-1969-1); one its area's rule aligns stands where PowerPoint's
        // anchor puts it, as on a template, whose placeholder is its own.
        // One that layout sets below a picture, which leaves for its own
        // placeholder, stays in its own too.
        let below_picture = beside_picture
            && title_at
                .and_then(|title| extents.get(&title)?.first())
                .zip(slides.slides.get(group))
                .is_some_and(|((page, title), slide)| {
                    let pictures = slide.pictures.iter();
                    let boxes = pictures.filter_map(|p| extents.get(p)?.first());
                    boxes.into_iter().any(|(on, f)| (on, f.y) < (page, title.y))
                });
        let title_starts = !on_template
            && !below_picture
            && titled.out.title.as_ref().is_some_and(|title| {
                matches!(title.anchor, None | Some(folio_ooxml::deck::Anchor::Top))
            });
        let title_line = titled.title_owners.first().copied();
        let title_line = title_line.or(titled.title).filter(|_| title_starts);
        let title_owners = made.iter().flat_map(|made| &made.title_owners);
        let title_owners: Vec<Location> = title_owners.copied().collect();
        let (first_frame, title_frame, fitting, span, text) = (
            first.body_frame,
            titled.title_frame,
            first.fitting,
            first.span,
            first.text,
        );
        let mut frame = first_frame;
        let mut steps = Vec::new();
        // The body starts below the pictures above all its text, on every
        // step at the lowest place a step needs (D-907-1); on a slide whose
        // steps change a drawing, each step below its own pictures, as its
        // step page sets its text (#1274).
        let mut own_lifts: Vec<Option<Lift>> = Vec::new();
        // And each area's text, by its area: its step, its place among the
        // step's areas and its lift.
        let mut area_lifts: BTreeMap<usize, Vec<(usize, usize, Lift)>> = BTreeMap::new();
        let mut placed_areas: HashSet<usize> = HashSet::new();
        // Whether its text stands where layout aligns it, rather than as
        // PowerPoint anchors it.
        let mut placed_text = false;
        // Whether every step with a body has its own step layout.
        let mut stepped = true;
        // The element of each shape each step places, for the planner.
        let mut placements = Vec::new();
        // And the number of each step, its title and pictures, whether shapes
        // stand on its body's lines, and its areas' texts.
        let mut numbers = Vec::new();
        let mut step_lined: Vec<bool> = Vec::new();
        let mut step_laid: Vec<Vec<Location>> = Vec::new();
        let mut step_parts: Vec<Vec<Part>> = Vec::new();
        for made in made {
            let Draft {
                mut out,
                title,
                pictured,
                captions,
                mut free,
                body_frame,
                owners,
                elsewhere,
                laid,
                lined,
                areas,
                step,
                ..
            } = made;
            // A box layout sets on a later page of the slide, in part or
            // whole, has no place on the one slide PowerPoint has.
            let at = step_extents.get(&(group, step)).unwrap_or(&extents);
            let page = |l: Location| at.get(&l)?.first().map(|(page, _)| *page);
            let last_page = |l: Location| at.get(&l)?.last().map(|(page, _)| *page);
            let all = owners.iter().chain(areas.iter().flat_map(|a| &a.owners));
            let all = all.copied().chain(free.iter().map(|f| f.location));
            let first_page = all.filter_map(page).min();
            free.retain(|item| {
                let on = !matches!(item.kind, FreeKind::Backdrop(_))
                    || last_page(item.location).is_none_or(|p| Some(p) == first_page);
                if !on {
                    left_boxes.push(item.location);
                }
                on
            });
            for item in &free {
                let of = match &item.kind {
                    FreeKind::Group(grouped) => &grouped.ruled[..],
                    FreeKind::Backdrop(b) | FreeKind::Over(b) => &b.ruled[..],
                    _ => &[],
                };
                let whole = page(item.location);
                let cut = of.iter().filter(|r| last_page(r.location()) != whole);
                cx.lines_cut.extend(cut.map(ruled::Ruled::id));
            }
            // Text alone that layout sets on a later page than the title's
            // has no place below it.
            let below_title = |owners: &[Location]| {
                let text = owners.iter().filter_map(|o| page(*o)).min();
                title.and_then(page).is_none_or(|on| text == Some(on))
            };
            let mut own_lift = None;
            let align = slides
                .slides
                .get(group)
                .map_or(AlignContent::Start, |s| s.align_content);
            // The boxes of a grid's cells as they are.
            let outer = Measured {
                extents: step_extents.get(&(group, step)).unwrap_or(&extents),
                spaces: None,
                ..measured
            };
            let measured = match step_inner.get(&(group, step)) {
                Some(extents) => Measured {
                    extents,
                    ..measured
                },
                None => {
                    stepped &= out.body.is_none() && areas.is_empty();
                    measured
                }
            };
            // Where layout aligns the slide's content (SPEC §11.3,
            // D-1634-2): how far down it moves it.
            let moved_in = |area| {
                let moved = moves.get(&(group, step, area)).copied();
                moved.map(|moved| (moved, uneven.contains(&(group, area))))
            };
            let pad = |at: Location| match cx.blocks.get(&at) {
                Some(block) => Look::of(props, block, master_under).padding,
                None => [0; 4],
            };
            for span in grid::settle(&mut free, outer, scale, &pad) {
                if !overflowing.insert(span) {
                    continue;
                }
                diag::report(
                    db,
                    Diagnostic::warning(
                        span,
                        "this grid is taller than its slide, so its shapes on the PowerPoint \
                         slide overlap where the PDF slide continues on another page",
                    )
                    .with_code("pptx-grid-overflow"),
                );
            }
            if !on_template {
                for item in &mut free {
                    if let FreeKind::Group(grouped) = &mut item.kind {
                        grouped.space(item.location, measured, scale);
                    }
                }
            }
            if let Some(body) = &mut out.body {
                let part = Seat {
                    owners: &owners,
                    laid: &laid,
                    elsewhere: &elsewhere,
                    lined,
                    sides: sides.get(&(group, None)).copied(),
                    align,
                    moved: moved_in(None),
                    alone: alone && below_title(&owners),
                };
                own_lift = Some(part.set(body, body_frame, measured, scale));
                placed_text |= moved_in(None).is_some_and(|(_, uneven)| uneven);
            }
            for (n, (text, part)) in out.areas.iter_mut().zip(&areas).enumerate() {
                let align = slides
                    .slides
                    .get(group)
                    .and_then(|s| s.areas.as_ref()?.areas.get(part.area))
                    .map_or(AlignContent::Start, |a| a.align);
                let seat = Seat {
                    owners: &part.owners,
                    laid: &part.laid,
                    elsewhere: &part.elsewhere,
                    lined: part.lined,
                    sides: sides.get(&(group, Some(part.area))).copied(),
                    align,
                    moved: moved_in(Some(part.area)),
                    alone: alone && below_title(&part.owners),
                };
                let lift = seat.set(&mut text.body, text.frame, measured, scale);
                if seat.moved.is_some_and(|(_, uneven)| uneven) {
                    placed_areas.insert(part.area);
                }
                let lifts = area_lifts.entry(part.area).or_default();
                lifts.push((steps.len(), n, lift));
            }
            own_lifts.push(own_lift);
            let cells: Vec<Location> = free.iter().flat_map(Free::measured).collect();
            let mut placed = place(
                &mut out,
                free,
                body_frame,
                (&boxes, step_boxes.get(&(group, step))),
                (&drawings, step),
                match step_inline.get(&(group, step)) {
                    Some(parts) => (parts, None),
                    // The slide's page of the build's own layout.
                    None => (
                        &inline,
                        Some(
                            owners
                                .iter()
                                .chain(areas.iter().flat_map(|part| &part.owners))
                                .chain(&cells)
                                .find_map(|o| extents.get(o)?.first().map(|(page, _)| *page))
                                .unwrap_or(usize::MAX),
                        ),
                    ),
                },
                scale,
                &mut cx.render,
            );
            for caption in captions {
                placed.note(&out, Some(caption.location));
                let location = caption.location;
                let lines = |index: usize| {
                    let laid = caption_lines.and_then(|l| l.as_ref())?;
                    let text = &collected.paragraphs.get(index)?.paragraph.text;
                    Some((text.as_str(), &**laid.paragraphs.get(index)?))
                };
                if let Some(ratio) = caption.set(&mut out, lines, fitting)
                    && long_captions.insert(location)
                {
                    report_long_caption(db, ratio, fitting, span);
                }
                placed.note(&out, None);
            }
            placements.push(placed);
            numbers.push((step, title, pictured));
            step_lined.push(lined);
            step_laid.push(laid);
            steps.push((out, owners, elsewhere));
            step_parts.push(areas);
        }
        let lifts: Vec<Lift> = own_lifts.iter().flatten().copied().collect();
        // The highest of what must stand clear of the title: a lifted body,
        // on any step, and where its text starts.
        let mut highest: Option<i64> = None;
        let mut text_top: Option<i64> = None;
        if let Some(lifted) = lowest(&lifts) {
            for ((out, ..), own) in steps.iter_mut().zip(&own_lifts) {
                if let Some(own) = own {
                    out.body_frame = own.frame(stepped, lifted);
                }
            }
            // Fitted to the smallest frame a step gives its body.
            frame = steps
                .iter()
                .filter(|(out, ..)| out.body.is_some())
                .map(|(out, ..)| out.body_frame.unwrap_or(first_frame))
                .max_by_key(|f| f.y)
                .unwrap_or(lifted);
            // The title clear of the highest body a step has, on every
            // step alike, so that the steps still look like one slide.
            // Not a title beside the body.
            if across(text_across(title_frame), text_across(first_frame)) {
                let bodies = || steps.iter().filter(|(out, ..)| out.body.is_some());
                // Its box starts higher by what its first line has above its
                // text, which shows nothing.
                let top = |own: Frame, owners: &[Location]| {
                    let set = owners.first().and_then(|owner| line_sets.get(owner));
                    let set = set.filter(|_| !on_template);
                    own.y + (set.map_or(0, LineSet::blank) as f64 * scale.1) as i64
                };
                // In its placeholder, its text, as its box may reach into
                // the title's.
                highest = bodies()
                    .map(|(out, owners, _)| match out.body_frame {
                        Some(own) => top(own, owners),
                        None => first_frame.y + INSET_Y,
                    })
                    .min();
                text_top = bodies()
                    .map(|(out, owners, _)| match out.body_frame {
                        Some(own) => top(own, owners) + INSET_Y,
                        None => first_frame.y + INSET_Y,
                    })
                    .min();
            }
        }
        // And what layout sets below the title, which stands where layout
        // sets it while the title stands where the master does.
        let y = |v: i64| (v as f64 * scale.1).round() as i64;
        let laid_title = title_at
            .and_then(|title| extents.get(&title)?.first().copied())
            .map(|(_, f)| (y(f.y + f.height), y(f.height)));
        let below = laid_title.map_or(title_frame.y + 1, |(foot, _)| foot - TEXT_SLACK);
        let shapes = steps
            .iter()
            .flat_map(|(out, ..)| out.shapes.iter().chain(&out.behind))
            .map(native::frame_of)
            .filter(|f| across(text_across(title_frame), *f) && f.y >= below)
            .map(|f| f.y)
            .min();
        let next = shapes.into_iter().chain(text_top).min();
        let highest = shapes.into_iter().chain(highest).min();
        // Its lines, the first on layout's baseline.
        let set_title = title_line.and_then(|title| {
            let (page, top, foot) = measured.title_lines(title, title_size)?;
            // Down to the foot of its last paragraph on any step.
            let feet = title_owners
                .iter()
                .filter_map(|owner| measured.title_lines(*owner, title_size))
                .filter(|(on, ..)| *on == page)
                .map(|(.., foot)| foot);
            let foot = feet.fold(foot, i64::max);
            let (top, foot) = (y(top), y(foot));
            if title_at.is_some() {
                return Some((top, foot));
            }
            // One in another size than layout's, and so taller, ends above
            // what follows it, a shape's box or the body's text, and stays
            // on the slide.
            let blank = measured.title_blank(title, title_size);
            let past = next
                .map_or(0, |next| (foot - next).max(0))
                .min(top + y(blank));
            Some((top - past, foot - past))
        });
        // As tall as layout sets it, where it takes several lines.
        let least = match (laid_title, set_title) {
            (Some((_, height)), Some((top, foot))) => height.max(foot - top) + 2 * INSET_Y,
            (Some((_, height)), None) => height + 2 * INSET_Y,
            (None, Some((top, foot))) => foot - top + 2 * INSET_Y,
            (None, None) => 0,
        };
        // A title set by its first line is clear of what follows it, as in
        // layout, without a shorter box.
        let highest = highest.filter(|_| set_title.is_none());
        if let Some(title) = highest.and_then(|top| title_above(title_frame, top, least)) {
            for (out, ..) in &mut steps {
                if out.title.is_some() {
                    out.title_frame = Some(title);
                }
            }
        }
        // Text that layout moved down is fitted to the room it had above,
        // and its frame ends where its placeholder does: a template's, whose
        // text may reach its foot, the inset below it.
        let past_foot = if on_template { INSET_Y } else { 0 };
        if placed_text {
            let foot = first_frame.y + first_frame.height + past_foot;
            for (out, ..) in &mut steps {
                if let Some(at) = &mut out.body_frame {
                    at.height = at.height.min(foot - at.y);
                }
            }
        }
        // The boxes of ruled lines behind its text, each with the area it
        // stands in, and the room each text keeps for what stands there.
        let set = slides.slides.get(group).and_then(|s| s.areas.as_deref());
        let body_area = set.and_then(|areas| areas.body());
        let mut within = HashMap::new();
        for (block, area) in set.into_iter().flat_map(|areas| &areas.blocks) {
            if let Some(block) = cx.blocks.get(block) {
                stand_in(block, *area, &mut within);
            }
        }
        let ruled: HashMap<Location, Option<usize>> = placements
            .iter()
            .flat_map(|placed| placed.behind.iter().flatten())
            .filter(|location| cx.ruled_boxes.contains_key(location))
            .map(|location| (*location, within.get(location).copied().or(body_area)))
            .collect();
        let lines = |area: Option<usize>| ruled.values().any(|of| *of == area);
        let rooms: Vec<Vec<(Option<usize>, Vec<bool>)>> = steps
            .iter()
            .zip(&step_parts)
            .map(|((out, ..), parts)| {
                let areas = parts.iter().map(|part| Some(part.area));
                areas.chain([body_area]).zip(kept_rooms(out)).collect()
            })
            .collect();
        // The areas' texts likewise, each in its own area, and shrunk to
        // it where they are too long.
        for (area, lifts) in &area_lifts {
            let own: Vec<Lift> = lifts.iter().map(|(.., lift)| *lift).collect();
            // The foot of each step's area.
            let mut feet = Vec::with_capacity(lifts.len());
            for &(at, n, own_lift) in lifts {
                let text = &mut steps[at].0.areas[n];
                // A template's own placeholder, or a box as large as the
                // area and its insets.
                let past = text.placeholder.as_ref().map_or(0, |_| past_foot);
                feet.push(text.frame.y + text.frame.height + past);
                if let Some(frame) = lowest(&own).and_then(|l| own_lift.frame(stepped, l)) {
                    text.frame = frame;
                    text.moved = true;
                }
            }
            let texts: Vec<(usize, usize)> = lifts.iter().map(|&(at, n, _)| (at, n)).collect();
            fit_area(
                db,
                &mut steps,
                &step_parts,
                &texts,
                (fitting, lines(Some(*area)), own.contains(&Lift::There)),
                span,
                measured,
            );
            // Fitted to the room it had above, as the body is.
            if placed_areas.contains(area) {
                for (&(at, n, _), foot) in lifts.iter().zip(feet) {
                    let frame = &mut steps[at].0.areas[n].frame;
                    frame.height = frame.height.min(foot - frame.y);
                }
            }
        }
        // The list items of the texts shapes stand on hang from where
        // layout sets them, now that their frames are known.
        for (at, (out, owners, _)) in steps.iter_mut().enumerate() {
            let measured = Measured {
                extents: step_inner
                    .get(&(group, numbers[at].0))
                    .unwrap_or(measured.extents),
                ..measured
            };
            if step_lined[at]
                && let Some(body) = &mut out.body
            {
                let frame = out.body_frame.unwrap_or(first_frame);
                let across = (frame.x + INSET_X, frame.width - 2 * INSET_X);
                hang_items(body, owners, across, measured, scale);
            }
            for (text, part) in out.areas.iter_mut().zip(&step_parts[at]) {
                if part.lined {
                    let across = (text.frame.x + INSET_X, text.frame.width - 2 * INSET_X);
                    hang_items(&mut text.body, &part.owners, across, measured, scale);
                }
            }
        }
        // A title that shares its area stands where layout sets it.
        let own_title = shared_title
            .and_then(|title| extents.get(&title)?.first().copied())
            .map(|(_, laid)| {
                let down = |v: i64| (v as f64 * scale.1).round() as i64;
                Frame {
                    y: down(laid.y) - INSET_Y,
                    height: down(laid.height) + 2 * INSET_Y,
                    ..title_frame
                }
            })
            .or(moved_title);
        // Its first line on layout's baseline, down to its box's foot. A
        // slide that needs no box of its own for that follows its master
        // ([`raises`]).
        let set_title = set_title.map(|(top, _)| {
            let within = own_title.unwrap_or(title_frame);
            let y = top - INSET_Y;
            Frame {
                y,
                height: (within.y + within.height - y).max(least).max(2 * INSET_Y),
                ..within
            }
        });
        let own_title = set_title.or(own_title);
        if let Some(own_title) = own_title {
            for (out, ..) in &mut steps {
                if out.title.is_some()
                    && (set_title.is_some() || shared_title.is_some() || out.title_frame.is_none())
                {
                    out.title_frame = Some(own_title);
                }
            }
        }
        // What the slides of a slide split by its text's length keep: its
        // title's place, and its body's below a title in the same area.
        let body_shared = shared_title.is_some()
            && slides
                .slides
                .get(group)
                .and_then(|s| s.areas.as_deref())
                .zip(shared_title)
                .is_some_and(|(areas, title)| areas.of(title) == areas.body());
        // Text with nothing beside it starts as high on each of them,
        // but where layout aligned them all together.
        let text_alone = alone
            && !placed_text
            && lowest(&lifts).is_some()
            && step_laid.iter().all(Vec::is_empty)
            && !step_lined.contains(&true);
        let keeps_body = body_shared || text_alone;
        // Below the title, not below shapes that take most of the room, which
        // the later slides do not have (#2082).
        let rest = match own_title.filter(|_| body_shared && !text_alone) {
            Some(title) => {
                let y = title.y + title.height - INSET_Y;
                let below = lowered(first_frame, y - first_frame.y);
                match 2 * frame.height < below.height {
                    true => below,
                    false => frame,
                }
            }
            None => frame,
        };
        let kept = Kept {
            title: own_title,
            body: keeps_body.then_some(rest),
            lines: lines(body_area),
            there: lifts.contains(&Lift::There),
        };
        if placed_text || !placed_areas.is_empty() {
            fixed.extend(slides.slides.get(group));
        }
        // How tall the columns of the texts in columns are, whose boxes
        // follow them (D-1902-1).
        let mut tops: HashMap<Option<usize>, columns::Tops> = HashMap::new();
        let in_columns =
            |steps: &[(DeckSlide, Vec<Location>, _)],
             mut read: Option<&mut HashMap<Option<usize>, columns::Tops>>| {
                let mut heights = columns::Heights::new();
                for (at, (out, owners, _)) in steps.iter().enumerate() {
                    let step = numbers[at].0;
                    let measured = Measured {
                        extents: step_inner.get(&(group, step)).unwrap_or(measured.extents),
                        ..measured
                    };
                    let body = out.body.as_ref();
                    let body = body.map(|b| (None, b, &**owners, &*step_laid[at]));
                    let areas = out.areas.iter().zip(&step_parts[at]).map(|(text, part)| {
                        (Some(part.area), &text.body, &*part.owners, &*part.laid)
                    });
                    for (area, text, owners, laid) in body.into_iter().chain(areas) {
                        if text.grows {
                            let height = columns::tallest(text, owners, laid, measured, scale);
                            heights.insert((step, area), height);
                            if let Some(tops) = &mut read {
                                tops.entry(area).or_default().add(text, owners, measured);
                            }
                        }
                    }
                }
                heights
            };
        let heights = in_columns(&steps, Some(&mut tops));
        // Not in a box that stays tall, whose first column holds them all.
        tops.retain(|area, _| heights.iter().all(|((_, of), h)| of != area || h.is_some()));
        for ((out, owners, _), parts) in steps.iter_mut().zip(&step_parts) {
            if let (Some(text), Some(tops)) = (&mut out.body, tops.get(&None)) {
                tops.space(text, owners);
            }
            for (text, part) in out.areas.iter_mut().zip(parts) {
                if let Some(tops) = tops.get(&Some(part.area)) {
                    tops.space(&mut text.body, &part.owners);
                }
            }
        }
        // With the spaces just given.
        let heights = in_columns(&steps, None);
        let step_areas: Vec<Vec<usize>> = step_parts
            .iter()
            .map(|parts| parts.iter().map(|part| part.area).collect())
            .collect();
        let start = fitted.len();
        let owners_of: Vec<Vec<Location>> = steps.iter().map(|(_, o, _)| o.clone()).collect();
        let later = fit(
            db,
            steps,
            [frame, if keeps_body { rest } else { first_frame }],
            kept,
            (fitting, laid_for.get(&group).copied()),
            span,
            measured,
            &mut fitted,
        );
        // Text too long for its placeholder even shrunk keeps no room, so
        // that it would stand across the lines.
        let mut closed: HashSet<Option<usize>> = HashSet::new();
        for (slide, before) in fitted[start..].iter().zip(&rooms) {
            for ((area, before), after) in before.iter().zip(kept_rooms(slide)) {
                if before
                    .iter()
                    .zip(after)
                    .any(|(before, after)| *before && !after)
                {
                    closed.insert(*area);
                }
            }
        }
        closed.retain(|area| lines(*area));
        // The first part of a split slide keeps its boxes but for those of
        // text that a later part holds, or that stand below where it starts.
        if !later.is_empty() || !closed.is_empty() {
            let at = |l: &Location| extents.get(l)?.first().copied();
            let from = later
                .iter()
                .filter_map(at)
                .min_by_key(|(page, f)| (*page, f.y));
            // Whether a box goes with a later part.
            let gone = |location: &Location| {
                let holds = || {
                    later.iter().any(|text| {
                        std::iter::successors(Some(text), |l| cx.parents.get(l))
                            .any(|l| l == location)
                    })
                };
                let below = || {
                    let area = within.get(location).copied().or(body_area);
                    area == body_area
                        && from
                            .zip(at(location))
                            .is_some_and(|((page, text), (on, own))| {
                                across(text, own) && (on, own.y) >= (page, text.y)
                            })
                };
                cx.around.contains(location) && (holds() || below())
            };
            // Whether its ruled lines would stand under other text.
            let crossed = |location: &Location| {
                let area = ruled.get(location);
                area.is_some_and(|area| closed.contains(area))
            };
            let mut unlined: Vec<Location> = Vec::new();
            for (slide, placed) in fitted[start..].iter_mut().zip(&mut placements) {
                let mut kept = Vec::new();
                let mut at = placed.behind.iter();
                slide.behind.retain_mut(|shape| {
                    let at = at.next().copied().flatten();
                    let crossed = at.filter(|at| crossed(at) && !gone(at));
                    unlined.extend(crossed);
                    // The rest of its box stays.
                    if crossed.is_some() && !ruled::without_lines(shape) {
                        left_boxes.extend(crossed);
                        return false;
                    }
                    let of = at.filter(gone);
                    left_boxes.extend(of);
                    if of.is_none() {
                        kept.push(at);
                    }
                    of.is_none()
                });
                placed.behind = kept;
            }
            let ids = unlined.iter().filter_map(|l| cx.ruled_boxes.get(l));
            cx.lines_cut.extend(ids.flatten().cloned());
        }
        let source = slides.slides.get(group);
        // The steps PowerPoint can show on one slide are one slide with a
        // click build sequence (SPEC §10.4), where `slide-overflow` has
        // not split them and they have no sample slides after them, which
        // a sample's deck takes by its step (SPEC §10.6).
        let overflowed = fitted.len() - start != owners_of.len();
        // A slide split by its text's length holds other text than was
        // measured, and its boxes stay as tall as they are. The steps have
        // one height until the planner has said which share a slide.
        for (slide, areas) in fitted[start..].iter_mut().zip(&step_areas) {
            if !overflowed {
                columns::grow_all(slide, first_frame, areas, &heights, &anchors);
            }
        }
        if overflowed {
            for slide in &mut fitted[start..] {
                let areas = slide.areas.iter_mut().map(|area| &mut area.body);
                slide
                    .body
                    .iter_mut()
                    .chain(areas)
                    .for_each(|text| text.grows = false);
            }
        }
        let step_numbers: Vec<u32> = numbers.iter().map(|(step, ..)| *step).collect();
        let sampled = || {
            build.sample(db).is_some()
                || source.is_some_and(|s| !folio_core::live::sample_pages(db, build, s).is_empty())
        };
        // The dynamic elements it plays, and what they restyle.
        let plays_here: HashSet<Location> = playing
            .iter()
            .filter(|(slide, _)| *slide == group)
            .map(|(_, at)| *at)
            .collect();
        let restyled_here: Vec<Location> = restyled
            .iter()
            .filter(|(play, _)| plays_here.contains(play))
            .map(|(_, target)| *target)
            .collect();
        // Each part of a split slide has a slide for the steps that show
        // something new on it (D-2128-1); a sample's deck keeps them all, by
        // whose place its slides are found.
        let mut apart: Vec<u32> = step_numbers.iter().skip(1).copied().collect();
        if overflowed && owners_of.len() > 1 && build.sample(db).is_none() {
            let starts = parts::starts(db, build);
            let made = fitted.split_off(start);
            let seen = parts::seen(made, &step_numbers, &starts, &cx.provenance);
            apart = seen.iter().skip(1).map(|(_, step)| *step).collect();
            for (slide, step) in seen {
                shown.insert(fitted.len(), step..=step);
                fitted.push(slide);
            }
        } else if overflowed {
            let steps = step_numbers.iter().cycle().map(|step| (*step).max(1));
            apart = steps.take(fitted.len() - start).skip(1).collect();
        }
        // What the coverage says of the slide where the planner does not
        // join its steps (#127).
        let mut planning = match () {
            _ if overflowed => coverage::Planning::Apart(SplitReason::Overflow, apart),
            _ if owners_of.len() < 2 => coverage::Planning::One,
            _ if sampled() => coverage::Planning::Apart(SplitReason::Samples, apart),
            _ => coverage::Planning::Planned,
        };
        if let Some(source) = source
            && matches!(planning, coverage::Planning::Planned)
        {
            let made = fitted
                .drain(start..)
                .zip(owners_of)
                .zip(step_parts)
                .zip(placements)
                .zip(numbers)
                .map(
                    |((((slide, owners), parts), placed), (step, title, pictured))| native::Made {
                        slide,
                        title,
                        pictures: pictured,
                        owners,
                        areas: parts.into_iter().map(|p| (p.area, p.owners)).collect(),
                        placed,
                        alerted: source.state(step).alerted,
                        step,
                    },
                )
                .collect();
            let controls = native::Controls {
                controls: &source.controls,
                parents: &cx.parents,
                text,
                flipbooks: &flipbooks,
                restyled: &restyled_here,
                copies: true,
            };
            let causes: Vec<_> = source.moments.iter().map(|m| m.cause).collect();
            let moments = native::Moments {
                causes: &causes,
                plays: &plays_here,
            };
            let joined = native::join(made, &moments, &controls);
            for (slide, steps) in joined.slides {
                shown.insert(fitted.len(), steps);
                fitted.push(slide);
            }
            if !joined.timed.is_empty()
                && let Some(last) = fitted.last_mut()
            {
                last.timelines.push(clock::waiting(joined.timed));
            }
            if let Some(last) = fitted.last_mut() {
                for (on, clicks) in joined.clicked {
                    // One that is not among the slide's shapes does not
                    // play (`clock::apply`).
                    let own = clock::index_of(last, on, &cx.provenance);
                    last.interactive
                        .extend(own.map(|own| clock::waiting_clicks(own, clicks)));
                }
            }
            // And the backdrops a moment would draw another way.
            for at in &cx.redrawn {
                unplayed.targets.extend(cx.related(*at, &restyled_here));
            }
            for culprit in joined.unplayed {
                let targets = culprit.map(|at| cx.related(at, &restyled_here));
                match targets.filter(|targets| !targets.is_empty()) {
                    Some(targets) => unplayed.targets.extend(targets),
                    // Whose change it is, nothing says: any of them.
                    None if !restyled_here.is_empty() => {
                        unplayed.targets.extend(&restyled_here);
                    }
                    None => unplayed.plays.extend(plays_here.iter().copied()),
                }
            }
            planning = coverage::Planning::Joined(joined.planned);
        } else if source.is_some_and(|s| !s.moments.is_empty()) {
            // Its steps are slides of their own, which no clock spans.
            unplayed.plays.extend(plays_here.iter().copied());
        }
        if !overflowed {
            for (at, slide) in fitted.iter_mut().enumerate().skip(start) {
                let own = step_numbers.get(at - start).map(|step| *step..=*step);
                let Some(steps) = shown.get(&at).cloned().or(own) else {
                    continue;
                };
                // Its areas are those of all its steps, in order.
                let areas = step_numbers.iter().zip(&step_areas);
                let areas = areas.filter(|(step, _)| steps.contains(step));
                let areas: BTreeSet<usize> = areas.flat_map(|(_, a)| a).copied().collect();
                let areas: Vec<usize> = areas.into_iter().collect();
                columns::settle(slide, &areas, &heights, steps, &anchors);
            }
        }
        let steps = source.map_or(1, Slide::last_step) as usize;
        groups.push((group, start..fitted.len(), steps));
        plannings.push(coverage::Recorded {
            group,
            planning,
            samples: 0,
        });
    }
    for location in left_boxes {
        cx.leave_box(location);
    }
    for slide in fixed {
        let at = cx.id(slide.span, slide.start);
        cx.direct.push(folio_ooxml::docx::Direct {
            property: "align-content".to_owned(),
            element: "slide".to_owned(),
            reason: folio_ooxml::report::DirectReason::FixedPlace,
            at,
        });
    }
    // The motion paths of continuous animations (SPEC §10.3), on the
    // slides of each source slide's steps.
    let shown = shown_steps(&groups, fitted.len(), &shown);
    motion::apply(
        db,
        build,
        &mut fitted,
        &groups,
        &shown,
        (&boxes, size),
        &mut motion::Cx {
            provenance: &mut cx.provenance,
            render: &mut cx.render,
        },
    );
    // The dynamic elements (SPEC §10.5).
    let drawn: Drawn = drawings
        .iter()
        .filter(|((_, step), _)| *step == 0)
        .map(|((location, _), drawing)| (*location, drawing.clone()))
        .collect();
    let split = flipbook::split(db, build, &fitted, &groups, &shown, &cx.provenance);
    let dynamics = clock::apply(
        db,
        build,
        &mut fitted,
        &groups,
        &shown,
        &clock::Cx {
            provenance: &cx.provenance,
            dynamics: &cx.dynamics,
            boxes: &boxes,
            drawn: &drawn,
            restyled: &restyled,
            split: &split,
        },
        &mut unplayed.plays,
    );
    // And the flipbooks of their sampled frames (SPEC §10.3).
    let fitted = flipbook::apply(
        db,
        build,
        fitted,
        &mut groups,
        &shown,
        &boxes,
        &mut motion::Cx {
            provenance: &mut cx.provenance,
            render: &mut cx.render,
        },
    );
    // A slide of each sample of its live regions after its steps (SPEC
    // §10.6).
    let unsampled: Vec<usize> = groups.iter().map(|(_, range, _)| range.len()).collect();
    let deck_slides = samples::insert(
        db,
        build,
        &slides,
        fitted,
        &mut groups,
        &mut samples::Joined {
            provenance: &mut cx.provenance,
            exported: &mut cx.render.exported,
            pieces: &mut cx.pieces,
            stepped: &mut cx.stepped,
        },
    );
    // The sample slides each slide's live regions added, for the
    // animation coverage.
    for (recorded, ((_, range, _), before)) in
        plannings.iter_mut().zip(groups.iter().zip(&unsampled))
    {
        recorded.samples = range.len().saturating_sub(*before) as u32;
    }
    let rest = Rest {
        styled,
        root,
        sheet,
        slides,
        deck_slides,
        plannings,
        dynamics,
        unplayed,
        played,
        frames,
        master,
        others,
        title_aligns,
        master_decl,
        template,
        size,
        scale,
        theme,
        mapped,
        fonts,
        notes_font,
        layouts,
        bases: Vec::new(),
        groups,
    };
    Some(finish(cx, rest))
}

/// What makes a deck of slides that are made ([`finish`]).
struct Rest<'a> {
    styled: &'a Styled,
    root: &'a Element,
    sheet: &'a folio_core::pipeline::slides::SlideSheet,
    /// The build's slides, and the deck's.
    slides: Slides,
    deck_slides: Vec<DeckSlide>,
    /// As [`Made::groups`], [`Made::plannings`] and the others.
    groups: Vec<(usize, std::ops::Range<usize>, usize)>,
    plannings: Vec<coverage::Recorded>,
    dynamics: clock::Stills,
    unplayed: Unplayed,
    played: Option<Played>,
    /// The layouts, or without any the frames of each master's title and
    /// body.
    layouts: Vec<Layout>,
    /// Which of the layouts each comes from; empty where all are declared.
    bases: Vec<usize>,
    frames: Vec<[Frame; 2]>,
    /// The deck's master and the others, with how each aligns its titles.
    master: Master,
    others: Vec<(EcoString, Master)>,
    title_aligns: Vec<folio_ooxml::deck::Align>,
    master_decl: Option<&'a SlideMaster>,
    template: Option<(
        &'a folio_core::pipeline::slides::PptxTemplate,
        std::sync::Arc<folio_ooxml::template::Template>,
    )>,
    size: (i64, i64),
    scale: (f64, f64),
    theme: Theme,
    /// The colour slots the stylesheets map.
    mapped: Vec<(ColorSlot, Rgb)>,
    fonts: ThemeFonts,
    notes_font: Option<String>,
}

/// The deck of slides that are made: their transitions, what most of them
/// share on their masters, their furniture and backdrops, its footer,
/// sections and fonts.
fn finish(mut cx: Cx<'_>, rest: Rest<'_>) -> Made {
    let Rest {
        styled,
        root,
        sheet,
        slides,
        mut deck_slides,
        groups,
        plannings,
        dynamics,
        unplayed,
        played,
        layouts,
        bases,
        frames,
        mut master,
        mut others,
        title_aligns,
        master_decl,
        template,
        size,
        scale,
        theme,
        mapped,
        fonts,
        notes_font,
    } = rest;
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
            direct: std::mem::take(&mut cx.direct),
            grids: std::mem::take(&mut cx.grids),
            sections,
            others: others.into_iter().map(|(_, master)| master).collect(),
            backdrops,
            editable: cx.plain.is_some(),
        },
        provenance: cx.provenance,
        groups,
        plannings,
        dynamics,
        exported: cx.render.exported,
        pieces: cx.pieces,
        stepped: cx.stepped,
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
fn mapped_slots(theme: &folio_core::style::ExportTheme) -> Vec<(ColorSlot, Rgb)> {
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
                Shape::Callout { panel, .. } => {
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

/// The text a footer's pieces write, and the slide-number prompt `‹#›`,
/// which the master's slide-number placeholder shows whenever there is a
/// footer; `None` for no footer.
fn footer_text(pieces: &[FooterPiece]) -> Option<String> {
    if pieces.is_empty() {
        return None;
    }
    let mut text = String::from("\u{2039}#\u{203a}");
    for piece in pieces {
        match piece {
            FooterPiece::Text(t) | FooterPiece::Field(t) | FooterPiece::Count(t) => {
                text.push_str(t)
            }
            _ => {}
        }
    }
    Some(text)
}

/// The master's footer (SPEC §11.3): what its `footer` placeholder's
/// `content` holds, `footer { content: field(doc.title) " · "
/// slide-number(); }`: text, the document's title or subject
/// (`field(doc.title)`, `field(doc.subject)`), and the slide's number
/// (`slide-number()`, or `page-number()`, which a slide's page number is),
/// and the deck's `slide_count` as text (`page-count()`, D-1330-1).
/// `content: none`, or no footer, gives none; anything else is left out
/// with a warning.
/// A piece of the master's footer, which may read its slide (#1638).
enum FooterPart {
    /// The same on every slide.
    Fixed(FooterPiece),
    /// A field of the slide (`field(slide.name)`, D-1638-1).
    Slide(EcoString),
    /// The number of the slide's outermost deck section
    /// (`section-number()`, D-1638-2).
    Section,
}

/// The master's footer (SPEC §11.3): the deck's, and where it reads its
/// slide, each slide's by its index among the build's slides.
fn footer(
    db: &dyn Db,
    build: Build<'_>,
    master: &SlideMaster,
    slide_count: usize,
) -> (Vec<FooterPiece>, Option<Vec<Vec<FooterPiece>>>) {
    let parts = footer_parts(db, build, master, slide_count);
    let fixed = |parts: &[FooterPart],
                 slide: Option<(Option<usize>, &folio_core::layout::SlideFields)>| {
        let mut out: Vec<FooterPiece> = Vec::new();
        for part in parts {
            match (part, slide) {
                (FooterPart::Fixed(piece), _) => out.push(piece.clone()),
                (FooterPart::Slide(name), Some((_, fields))) => {
                    if let Some((_, text)) = fields.iter().find(|(n, _)| n == name) {
                        out.push(FooterPiece::Field(text.to_string()));
                    }
                }
                (FooterPart::Section, Some((Some(section), _))) => {
                    out.push(FooterPiece::Text(section.to_string()));
                }
                _ => {}
            }
        }
        out
    };
    let deck = fixed(&parts, None);
    if parts.iter().all(|p| matches!(p, FooterPart::Fixed(_))) {
        return (deck, None);
    }
    let Some(read) = folio_core::layout::slide_furniture(db, build) else {
        return (deck, None);
    };
    let slides = read
        .slides
        .iter()
        .map(|(section, fields)| fixed(&parts, Some((*section, fields))))
        .collect();
    (deck, Some(slides))
}

fn footer_parts(
    db: &dyn Db,
    build: Build<'_>,
    master: &SlideMaster,
    slide_count: usize,
) -> Vec<FooterPart> {
    use folio_syntax::ast::{self, AstNode};
    let Some(rule) = master
        .placeholder("footer")
        .and_then(|p| p.rule.cast::<ast::PlaceholderRule<'_>>())
    else {
        return Vec::new();
    };
    let warn = |span: Span, message: &str| {
        diag::report(
            db,
            Diagnostic::warning(span, message).with_code("pptx-footer-unsupported"),
        );
    };
    // The footer takes the master's look; its own properties are not
    // written yet.
    // A declaration with a syntax error is reported by the parser.
    let declarations = || {
        rule.declarations()
            .filter(|d| !d.to_untyped().diagnosis().errors)
    };
    for decl in declarations() {
        if decl.namespace().is_some() || decl.property().get() != "content" {
            warn(
                decl.span(),
                "a PowerPoint footer shows only its `content` and takes its look from the \
                 master, so this declaration has no effect on it",
            );
        }
    }
    let Some(content) =
        declarations().rfind(|d| d.namespace().is_none() && d.property().get() == "content")
    else {
        return Vec::new();
    };
    let (title, subject) = crate::pipeline::doc_metadata(db, build);
    let mut out = Vec::new();
    let unsupported = |span: Span| {
        warn(
            span,
            "a PowerPoint footer shows text, `field(doc.title)`, `field(doc.subject)`, \
             `field(slide.<name>)`, `slide-number()`, `page-count()`, `section-number()` and \
             `section-count()`, so this is left out of it",
        );
    };
    let mut groups = content.groups().into_iter();
    let first = groups.next().unwrap_or_default();
    // `content: none` alone is no footer.
    if let [ast::Expr::None(_)] = first.as_slice() {
        return Vec::new();
    }
    for expr in groups.flatten() {
        unsupported(expr.span());
    }
    for expr in first {
        match expr {
            ast::Expr::Str(text) => {
                out.push(FooterPart::Fixed(FooterPiece::Text(text.get().to_string())))
            }
            ast::Expr::FuncCall(call) => {
                let name = match call.callee() {
                    ast::Expr::Ident(ident) => ident.get().clone(),
                    _ => {
                        unsupported(expr.span());
                        continue;
                    }
                };
                match name.as_str() {
                    // PowerPoint's slide-number placeholder holds one
                    // number (#1067).
                    "slide-number" | "page-number"
                        if out
                            .iter()
                            .any(|p| matches!(p, FooterPart::Fixed(FooterPiece::SlideNumber))) =>
                    {
                        // The words that went with it go with it.
                        while matches!(out.last(), Some(FooterPart::Fixed(FooterPiece::Text(_)))) {
                            out.pop();
                        }
                        warn(
                            expr.span(),
                            "a PowerPoint footer shows the slide number once, in its slide-number \
                             placeholder, so this second one, and the text between the two, are \
                             left out of it",
                        );
                    }
                    "slide-number" | "page-number" => {
                        out.push(FooterPart::Fixed(FooterPiece::SlideNumber))
                    }
                    "section-number" => out.push(FooterPart::Section),
                    // The deck's outermost sections, the same on every
                    // slide (D-1638-2).
                    "section-count" => {
                        let count = folio_core::layout::slide_furniture(db, build)
                            .map_or(0, |read| read.sections.len());
                        if count > 0 {
                            out.push(FooterPart::Fixed(FooterPiece::Text(count.to_string())));
                        }
                    }
                    // PowerPoint has no field for the slide count, so it is
                    // written as text (D-1330-1).
                    "page-count" => out.push(FooterPart::Fixed(FooterPiece::Count(
                        slide_count.to_string(),
                    ))),
                    "field" => {
                        let field = call.args().items().next().and_then(|arg| match arg {
                            ast::Arg::Pos(ast::Expr::FieldAccess(access)) => {
                                match access.target() {
                                    ast::Expr::Ident(of)
                                        if matches!(of.get().as_str(), "doc" | "slide") =>
                                    {
                                        Some((of.get().clone(), access.field().get().clone()))
                                    }
                                    _ => None,
                                }
                            }
                            _ => None,
                        });
                        // A slide's field, on each slide (D-1638-1).
                        if let Some((of, name)) = &field
                            && of == "slide"
                        {
                            out.push(FooterPart::Slide(name.clone()));
                            continue;
                        }
                        let own;
                        let value = match field.as_ref().map(|(_, name)| name.as_str()) {
                            Some("title") => &title,
                            Some("subject") => &subject,
                            // What the document says of itself (D-2053-1).
                            Some(name) => {
                                own = crate::pipeline::doc_field(db, build, name);
                                &own
                            }
                            None => {
                                unsupported(expr.span());
                                continue;
                            }
                        };
                        match value {
                            Some(text) => {
                                out.push(FooterPart::Fixed(FooterPiece::Field(text.to_string())))
                            }
                            None => warn(
                                expr.span(),
                                "the document gives no such field (`#doc(title: ..)`), so the \
                                 footer shows nothing for it",
                            ),
                        }
                    }
                    _ => unsupported(expr.span()),
                }
            }
            _ => unsupported(expr.span()),
        }
    }
    out
}

/// A slide being made: its parts before free content is placed and its
/// body fitted to its placeholder.
struct Draft {
    out: DeckSlide,
    /// The element that is its title, or whose part is.
    title: Option<Location>,
    /// The block each paragraph of the title is the content of.
    title_owners: Vec<Location>,
    /// The elements in its picture placeholders.
    pictured: Vec<Location>,
    /// The captions that stand under them.
    captions: Vec<Caption>,
    free: Vec<Free>,
    body_frame: Frame,
    /// The frame of its layout's title placeholder, or of the text box
    /// that stands for it.
    title_frame: Frame,
    /// On a slide set by areas, the frame of the title's area where it is
    /// not `title`, and the title where its area holds more than it.
    title_in: Option<(Option<Frame>, Option<Location>)>,
    /// The title where an element is one, not a part of a template, whose
    /// box is its element's.
    own_title: Option<Location>,
    /// The block each body paragraph is the content of.
    owners: Vec<Location>,
    /// The pictures, tables and formulas that leave the body.
    elsewhere: Vec<Location>,
    /// Those of [`Self::free`] that leave the body, not another area.
    laid: Vec<Location>,
    /// Whether shapes stand on the body's lines (SPEC §7.2).
    lined: bool,
    /// The texts of the slide's other areas, as [`DeckSlide::areas`].
    areas: Vec<Part>,
    fitting: Fitting,
    span: Span,
    /// The index of the source slide, whose steps are fitted together.
    group: usize,
    /// The step of the slide it is, where the slide has several; else 0.
    step: u32,
    /// The colour of its body text that sets none, where Folio knows it.
    text: Option<Color>,
}

impl Draft {
    /// The font size of its title, in hundredths of a point, where that is not
    /// layout's: the part of an element that a template makes the title takes
    /// that of its slide's master, of which `sizes` has each one's.
    fn title_size(&self, sizes: &[Option<u32>]) -> Option<u32> {
        match self.own_title {
            Some(_) => None,
            None => sizes.get(self.out.master).copied().flatten(),
        }
    }

    /// The blocks of all its text's paragraphs, the body's first.
    fn blocks(&self) -> impl Iterator<Item = &Location> {
        self.owners
            .iter()
            .chain(self.areas.iter().flat_map(|part| &part.owners))
    }

    /// What layout measures of it: its text's blocks and what leaves them.
    fn measured(&self) -> impl Iterator<Item = Location> {
        self.blocks()
            .chain(&self.elsewhere)
            .chain(self.areas.iter().flat_map(|part| &part.elsewhere))
            .copied()
            .chain(self.title)
            .chain(self.title_owners.iter().copied())
            .chain(self.own_title)
            .chain(self.free.iter().flat_map(Free::measured))
    }

    /// Its text's parts: the body, `None`, and each area, with the block of
    /// each paragraph and whether layout places anything beside the text.
    fn parts(&self) -> impl Iterator<Item = (Option<usize>, &[Location], bool)> {
        std::iter::once((None, &self.owners[..], !self.laid.is_empty() || self.lined)).chain(
            self.areas.iter().map(|part| {
                (
                    Some(part.area),
                    &part.owners[..],
                    !part.laid.is_empty() || part.lined,
                )
            }),
        )
    }

    /// The blocks that hold the text of its grouped elements.
    fn grouped_owners(&self) -> impl Iterator<Item = Location> + '_ {
        self.free.iter().flat_map(|f| match &f.kind {
            FreeKind::Group(grouped) => grouped.owners().collect(),
            _ => Vec::new(),
        })
    }

    /// The blocks that hold the text of its grids' cells.
    fn cell_owners(&self) -> impl Iterator<Item = Location> + '_ {
        self.free.iter().flat_map(|f| match &f.kind {
            FreeKind::Cells(cells) => cells.owners().collect(),
            FreeKind::Table(_, cells) => {
                let owners = cells.places.iter().flat_map(|c| &c.owners);
                owners.copied().collect()
            }
            _ => Vec::new(),
        })
    }
}

/// The text of an area of a slide other than its body (SPEC §11.3,
/// D-1640-1), as a step makes it.
struct Part {
    /// The area, as an index in the slide's areas.
    area: usize,
    /// The block each of its paragraphs is the content of.
    owners: Vec<Location>,
    /// The pictures, tables and formulas that leave it.
    elsewhere: Vec<Location>,
    /// Those of them layout places, not in a placeholder.
    laid: Vec<Location>,
    /// Whether shapes stand on its lines (SPEC §7.2).
    lined: bool,
}

/// What a slide does with text too long for its body placeholder (SPEC
/// §11.3): `slide-overflow` and `slide-fit-margin`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Fitting {
    overflow: Overflow,
    /// The share of the placeholder's height kept free, since Folio's line
    /// breaking only estimates PowerPoint's.
    margin: f64,
    /// The smallest scale `auto` shrinks text to before it splits the slide.
    least: f64,
}

/// The values of `slide-overflow`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Overflow {
    /// Shrink the text, and split the slide where even the smallest scale
    /// does not fit (`auto`).
    Auto,
    Shrink,
    Split,
    Error,
}

/// The smallest scale `slide-overflow: auto` shrinks text to before it
/// splits the slide, where the file matches the PDF, and the smallest
/// PowerPoint is given.
const MIN_AUTO_SCALE: f64 = 0.5;
const MIN_SCALE: f64 = 0.25;
/// The font scale below which shrinking a slide's text is warned of
/// (D-93-1).
const WARN_SCALE: f64 = 0.7;

/// What PowerPoint keeps free inside a placeholder, above and below its
/// text and either side of it, in EMU (`bodyPr`'s default insets).
const INSET_Y: i64 = 45_720;
const INSET_X: i64 = 91_440;

impl Fitting {
    /// How the text of a body shrinks to `ratio` of its height, where it may
    /// shrink that far rather than split, its lines `percent` apart.
    fn shrinks_to(self, ratio: f64, percent: u32) -> Option<Shrink> {
        let shrunk = shrinking(ratio, percent);
        let scale = f64::from(shrunk.font_scale) / 100_000.0;
        let shrinks = match self.overflow {
            Overflow::Shrink => true,
            Overflow::Auto => scale >= self.least,
            Overflow::Split | Overflow::Error => false,
        };
        shrinks.then_some(shrunk)
    }

    /// The fitting of a slide: the values on the block that starts it,
    /// which inherits them from the document.
    fn of(props: &Properties, root: &ComputedStyle, start: Option<&ComputedStyle>) -> Self {
        let style = start.unwrap_or(root);
        let read = |name: &str| style.value(props, props.builtin(name)).cloned();
        let overflow = match read("slide-overflow") {
            Some(Value::Keyword(k)) => match k.as_str() {
                "shrink" => Overflow::Shrink,
                "split" => Overflow::Split,
                "error" => Overflow::Error,
                _ => Overflow::Auto,
            },
            _ => Overflow::Auto,
        };
        let margin = match read("slide-fit-margin") {
            Some(Value::Ratio(r)) if r.get().is_finite() => r.get().clamp(0.0, 0.9),
            _ => 0.05,
        };
        Self {
            overflow,
            margin,
            least: MIN_AUTO_SCALE,
        }
    }
}

/// The leading of a block's lines, in EMU.
fn leading_of(fonts: &folio_core::fonts::Fonts, props: &Properties, block: &TextBlock) -> i64 {
    let line = folio_core::layout::text_line_box(fonts, &block.style, props);
    emu(line.leading).max(0)
}

/// How far apart a block's lines are, in EMU: its `line-height`, or
/// PowerPoint's single spacing and its leading.
fn pitch_of(fonts: &folio_core::fonts::Fonts, props: &Properties, block: &TextBlock) -> i64 {
    let line = folio_core::layout::text_line_box(fonts, &block.style, props);
    let size = match block.style.value(props, props.builtin("font-size")) {
        Some(Value::Length(size)) => *size,
        _ => Abs::zero(),
    };
    match line.set {
        Some(_) => emu(line.height()),
        None => emu(size * 1.2) + emu(line.leading).max(0),
    }
}

/// Every box of the settled layout pass, with its page.
#[derive(Clone, Copy)]
struct Measured<'a> {
    extents: &'a Extents,
    /// The blocks each inline picture is in, which it opens where it
    /// stands at the block's top.
    opened: &'a HashMap<Location, [Option<Location>; 2]>,
    /// Whether its lines have PowerPoint's single spacing, as on a template
    /// and in the cells of a table, rather than layout's ([`LineSet::percent`]).
    natural: bool,
    /// The share of its height in Folio's layout that each block's text
    /// takes in PowerPoint's single spacing.
    tighter: &'a HashMap<Location, f64>,
    /// How tall a line of each block is in PowerPoint's single spacing, in
    /// EMU.
    singles: &'a HashMap<Location, i64>,
    /// The leading of each block's lines, half of which layout sets above
    /// its first.
    leadings: &'a HashMap<Location, i64>,
    /// Where the content of each page starts: layout leaves out half the
    /// leading above a line there, on the deck's first slide too
    /// (D-1957-1).
    tops: &'a HashMap<usize, i64>,
    /// Where the content of its area starts on each page, for the blocks of
    /// a slide set by areas, each of which leaves it out too (D-1977-1).
    area_tops: &'a HashMap<(Location, usize), i64>,
    /// Whether each of the text's paragraphs has its lines as far apart as
    /// layout has them, their leading with them; empty where none has.
    exact: &'a [bool],
    /// How each block's lines stand in Folio's layout, where shapes stand
    /// on lines.
    line_sets: &'a HashMap<Location, LineSet>,
    /// How many times the size of layout's page the slide is down it.
    scale: f64,
    /// Whether fitting counts the room paragraphs keep for what layout
    /// sets between them ([`Self::gaps`]).
    keep_room: bool,
    /// The space kept above each block below another, in EMU, where
    /// the deck writes it ([`natural_spaces`]).
    spaces: Option<&'a HashMap<Location, i64>>,
    /// The figures that picture placeholders hold whole, and their
    /// pictures: the text around them closes up.
    vacated: &'a HashSet<Location>,
    /// The box drawn behind the text of each block that stands in one, and
    /// which of them are as wide as their text.
    boxed_in: &'a HashMap<Location, Location>,
    fitted: &'a HashSet<Location>,
    /// How far in from the start of its list, in its column, the text of
    /// each block with hanging markers stands, in EMU.
    list_insets: &'a HashMap<Location, i64>,
}

/// Where a block's text stands in its box ([`inner_extents`]).
struct Inside {
    /// Its borders and padding: left, top, right, bottom. Either side only
    /// for one whose box is drawn, as PowerPoint indents lists itself.
    padding: [i64; 4],
    /// Where its lines stand in a box taller than they are, where they are
    /// all it holds.
    align: AlignContent,
    /// How tall a line is in PowerPoint.
    pitch: i64,
}

impl Inside {
    fn of(props: &Properties, block: &TextBlock, drawn: bool, pitch: i64) -> Self {
        let [left, top, right, bottom] = Look::of(props, block, Rgb(0xff, 0xff, 0xff)).padding;
        let boxed = folio_core::layout::BlockBox::for_office(&block.style, props, block.span);
        let alone = block
            .children
            .iter()
            .all(|child| matches!(child, TextFlow::Paragraph(_)));
        Self {
            padding: match drawn {
                true => [left, top, right, bottom],
                false => [0, top, 0, bottom],
            },
            align: match alone && boxed.min_height > Abs::zero() {
                true => boxed.align_content,
                false => AlignContent::Start,
            },
            pitch,
        }
    }
}

/// The boxes of `extents` with those of text less what stands around the
/// text: the borders and padding of its block, and the room above and
/// below its lines (`baselines`) in a block that places them by
/// `align-content`.
fn inner_extents(extents: &Extents, insides: &HashMap<Location, Inside>) -> Extents {
    let mut out = extents.clone();
    for (location, inside) in insides {
        let Some(boxes) = out.boxes.get_mut(location) else {
            continue;
        };
        let broken = boxes.windows(2).any(|w| w[0].0 != w[1].0);
        let Some((_, frame)) = boxes.first_mut() else {
            continue;
        };
        let [left, top, right, bottom] = inside.padding;
        let bottom = if broken { 0 } else { bottom };
        frame.x += left;
        frame.y += top;
        frame.width = (frame.width - left - right).max(0);
        frame.height = (frame.height - top - bottom).max(0);
        let Some(line) = out.first_lines.get(location).filter(|_| !broken) else {
            continue;
        };
        let height = line.reach + inside.pitch;
        let free = frame.height - height;
        if free > 0 && inside.align != AlignContent::Start {
            frame.y += match inside.align {
                AlignContent::Center => free / 2,
                _ => free,
            };
            frame.height = height;
        }
    }
    out
}

/// Where the part of a block that holds its own text starts on a page whose
/// box of the block is `frame`, if other text of `owners` stands in the
/// block above it, as words in a figure do above its caption (#1772).
fn own_part(
    extents: &Extents,
    owners: &[Location],
    owner: Location,
    page: usize,
    frame: Frame,
) -> Option<i64> {
    let on_page = |l: &Location| {
        let boxes = extents.get(l).map_or(&[][..], |e| e.as_slice());
        boxes.iter().filter(|(p, _)| *p == page).map(|(_, f)| *f)
    };
    let line = extents
        .first_lines
        .get(&owner)
        .filter(|f| f.page == page)?
        .baseline;
    let part = on_page(&owner)
        .filter(|f| f.y > frame.y && f.y <= line && line <= f.y + f.height)
        .map(|f| f.y)
        .max()?;
    owners
        .iter()
        .filter(|o| **o != owner)
        .flat_map(on_page)
        .any(|f| f.y >= frame.y && f.y + f.height <= part && f.height > 0)
        .then_some(part)
}

/// The space PowerPoint keeps above each block of a text, in EMU, but for the
/// topmost, for its first line to stand as far below the last line before it
/// as in layout: down from the foot of what is nearest above it, another
/// block or something that leaves the text (`elsewhere`), on its page, with
/// the half of its lines' leading (`leadings`) above its first line and,
/// below another block, the half below that one's last, corrected by how
/// much PowerPoint's lines take beyond layout's there (`line_sets`, #1960).
fn natural_spaces(
    owners: &[Location],
    elsewhere: &[Location],
    extents: &Extents,
    leadings: &HashMap<Location, i64>,
    line_sets: &HashMap<Location, LineSet>,
) -> Vec<(Location, i64)> {
    let half = |l: &Location| leadings.get(l).map_or(0, |leading| leading / 2);
    // What leaves the text has no line of PowerPoint's in it.
    let under = |l: &Location| {
        let set = line_sets.get(l).filter(|_| owners.contains(l));
        // The leading below a set's last line is below its box already.
        let half = match extents.unled_below.contains(l) {
            true => 0,
            false => half(l),
        };
        half - set.map_or(0, LineSet::deeper)
    };
    let boxes = |l: &Location| extents.get(l).map_or(&[][..], |e| e.as_slice());
    let first = |l: &Location| boxes(l).first().copied();
    let topmost = owners
        .iter()
        .filter_map(|o| first(o).map(|(page, f)| (page, f.y)))
        .min();
    let mut out: Vec<(Location, i64)> = Vec::with_capacity(owners.len());
    for (i, owner) in owners.iter().enumerate() {
        if owners[..i].contains(owner) {
            continue;
        }
        let Some((page, mut frame)) = first(owner) else {
            continue;
        };
        if let Some(part) = own_part(extents, owners, *owner, page, frame) {
            frame.y = part;
        }
        if topmost == Some((page, frame.y)) {
            continue;
        }
        let foot = owners
            .iter()
            .chain(elsewhere)
            .filter(|l| *l != owner)
            .flat_map(|l| boxes(l).iter().map(move |(p, f)| (l, p, f)))
            .filter(|(_, p, f)| **p == page && across(**f, frame))
            .map(|(l, _, f)| (f.y + f.height, under(l)))
            .filter(|(foot, _)| *foot <= frame.y + TEXT_SLACK)
            .max();
        // The leading above a set's first line is above its box already.
        let above = match extents.unled.contains(owner) {
            true => 0,
            false => half(owner),
        } + line_sets.get(owner).map_or(0, LineSet::lower);
        let space = match foot {
            Some((foot, below)) => ((frame.y - foot).max(0) + below + above).max(0),
            // Layout drops the space at the top of the pages after the
            // first, which are one slide here.
            None => match out.last() {
                Some((_, last)) if topmost.is_some_and(|(first, _)| page > first) => *last,
                _ => above.max(0),
            },
        };
        out.push((*owner, space));
    }
    out
}

/// The space PowerPoint keeps above each paragraph of each slide's title, in
/// EMU, as [`natural_spaces`] has it for body text, on every step of a slide
/// alike. A template's part has the title size of its slide's master
/// (`sizes`). `inside` says how a block's text stands in its box, and its
/// leading.
fn title_spaces(
    slides: &[Draft],
    extents: &Extents,
    line_sets: &HashMap<Location, LineSet>,
    sizes: &[Option<u32>],
    inside: impl Fn(Location) -> Option<(Inside, i64)>,
) -> Vec<Vec<Option<i64>>> {
    // The blocks of each title on any step.
    let mut whole: BTreeMap<usize, Vec<Location>> = BTreeMap::new();
    for made in slides {
        let of = whole.entry(made.group).or_default();
        for owner in &made.title_owners {
            if !of.contains(owner) {
                of.push(*owner);
            }
        }
    }
    let mut spaces: HashMap<(usize, Location), i64> = HashMap::new();
    for made in slides {
        // Once a slide, and only for a title of several blocks.
        let Some(owners) = whole.remove(&made.group).filter(|of| of.len() > 1) else {
            continue;
        };
        let size = made.title_size(sizes);
        let mut own = Extents::default();
        let (mut insides, mut leadings) = (HashMap::new(), HashMap::new());
        let mut sets = HashMap::new();
        for owner in &owners {
            if let Some(boxes) = extents.boxes.get(owner) {
                own.boxes.insert(*owner, boxes.clone());
            }
            if let Some(line) = extents.first_lines.get(owner) {
                own.first_lines.insert(*owner, *line);
            }
            if extents.unled.contains(owner) {
                own.unled.insert(*owner);
            }
            if extents.unled_below.contains(owner) {
                own.unled_below.insert(*owner);
            }
            if let Some((inside, leading)) = inside(*owner) {
                insides.insert(*owner, inside);
                leadings.insert(*owner, leading);
            }
            if let Some(set) = line_sets.get(owner) {
                sets.insert(*owner, set.resized(size));
            }
        }
        let inner = inner_extents(&own, &insides);
        for (owner, space) in natural_spaces(&owners, &[], &inner, &leadings, &sets) {
            spaces.insert((made.group, owner), space);
        }
    }
    slides
        .iter()
        .map(|made| {
            let owners = &made.title_owners;
            let space = |(i, owner): (usize, &Location)| {
                let space = spaces.get(&(made.group, *owner)).copied();
                space.filter(|space| *space > 0 && !owners[..i].contains(owner))
            };
            owners.iter().enumerate().map(space).collect()
        })
        .collect()
}

/// A space above a paragraph in hundredths of a point, to a tenth of one.
fn rounded_space(emu: i64, scale: (f64, f64)) -> u32 {
    space_points(emu, scale).saturating_add(5) / 10 * 10
}

impl Grouped {
    /// Gives the paragraphs of its body the space layout keeps above their
    /// blocks, and finds where its text and its header's start.
    fn space(&mut self, element: Location, measured: Measured<'_>, scale: (f64, f64)) {
        let (extents, leadings) = (measured.extents, measured.leadings);
        // Its lines keep PowerPoint's spacing where their blocks are not
        // known, and those of its header do.
        let known = self.text.body.paragraphs.len() == self.text.owners.len();
        let single = Measured {
            natural: true,
            ..measured
        };
        let measured = if known { measured } else { single };
        // On the page its box starts on, which is the shape's.
        let starts = extents.get(&element).and_then(|e| e.first());
        let top = |owner: Location, measured: Measured<'_>| {
            let (page, top, _) = measured.on_first_line(owner)?;
            starts.is_none_or(|(p, _)| *p == page).then_some(())?;
            Some((top as f64 * scale.1).round() as i64)
        };
        // Text that `align-content` moves in its box PowerPoint moves too,
        // and text the element's template writes in both its header and its
        // body has only the header's line measured.
        let shared = self.header.as_ref().and_then(GroupHeader::owner);
        if self.text.body.anchor.is_none() {
            let owner = self.text.owners.first().copied();
            let owner = owner.filter(|o| shared != Some(*o));
            self.top = owner.and_then(|owner| top(owner, measured));
        }
        // Text with boxes in it, piece by piece (#2061).
        let page = starts.map(|(page, _)| *page);
        let mut seen = HashSet::new();
        if let Some(header) = &mut self.header {
            header.top = header.owner().and_then(|owner| top(owner, single));
            if !header.inner.is_empty() {
                (header.text).settle(&mut header.cells, single, page, scale, &mut seen);
            }
        }
        if !self.inner.is_empty() {
            seen.extend(shared);
            (self.text).settle(&mut self.cells, measured, page, scale, &mut seen);
            return;
        }
        if !known {
            return;
        }
        let sets = measured.line_sets;
        let spaces = natural_spaces(&self.text.owners, &[], extents, leadings, sets);
        for (i, paragraph) in self.text.body.paragraphs.iter_mut().enumerate() {
            let owner = self.text.owners[i];
            paragraph.line_percent = measured.line_percent(owner).filter(|p| *p != SINGLE);
            if let Some((_, space)) = spaces.iter().find(|(l, _)| *l == owner)
                && !self.text.owners[..i].contains(&owner)
                && *space > 0
            {
                paragraph.own_space = Some(rounded_space(*space, scale));
            }
        }
    }
}

/// How the lines of a block's text are set, at any width.
#[derive(Debug, Clone)]
struct LineSet {
    /// The baselines of its lines in layout, below the first, in points.
    baselines: Vec<f64>,
    /// The space between its lines, in points.
    leading: f64,
    /// What a `line-height` sets them apart by, if one does.
    set: Option<LineHeightKind>,
    /// From one line's baseline to the next's, in points, where no line is
    /// taller than its text: its height and `leading`.
    pitch: f64,
    /// Its line's ascent as a share of the line's height.
    ascent: f64,
    /// Its font size, in points.
    size: f64,
    /// How many times the size of layout's the slide is, down it.
    scale: f64,
    /// The text of its first line, and that of the lines after it.
    first: TextLine,
    rest: TextLine,
    /// The spacing its lines are given in PowerPoint for them to stand as
    /// far apart as in layout, in thousandths of a percent of its single
    /// spacing.
    percent: u32,
    /// Whether it has single spacing whatever its leading, for a tall formula
    /// in its one line or on a template.
    single: bool,
    /// How tall each of its lines is in PowerPoint at that spacing, in
    /// points of layout's page: by its largest text, and taller in the same
    /// proportion for a formula in it.
    heights: Vec<f64>,
    /// How far above its text's ascent its first line reaches, and below
    /// its text's descent its last, for a tall object in it, in points.
    raised: f64,
    lowered: f64,
    /// How far below its text's descent its first line reaches, in points.
    hangs: f64,
    /// How much further its first line reaches in layout above and below the
    /// baseline for a larger marker, in points: PowerPoint's bullets and
    /// numbers take no room in their line.
    marker: (f64, f64),
    /// How much higher than `raised` PowerPoint's first line reaches above its
    /// baseline for a fraction in it, in points.
    grown: f64,
    /// How far above and below its baseline PowerPoint's line reaches, in
    /// points, where it is a formula alone.
    lone: Option<(f64, f64)>,
    /// How much higher than its text its first line reaches in single spacing
    /// for a fraction in it, in points, where it is several lines and one of
    /// them holds a tall formula, which PowerPoint widens by the percentage as
    /// a whole.
    grows: Option<f64>,
    /// The widths of its lines, from one forced break to the next.
    stretches: Vec<Vec<f64>>,
    /// The words of its text, how wide its lines may be, and how much wider
    /// its first, for the markers that hang before it, in points. A slide's
    /// paragraphs have no indent of their own.
    pieces: Vec<folio_core::layout::Piece>,
    slot: f64,
    gutter: f64,
    /// How many more lines than layout's PowerPoint is thought to need,
    /// where its lines are set closer for them ([`Self::keep_height`]).
    more: usize,
    /// Its line that needs the most room to stay whole.
    whole: Option<Whole>,
}

/// A line of text that must not break where PowerPoint sets it wider, and
/// how wide the line may be in Folio's layout.
#[derive(Debug, Clone, Copy)]
struct Whole {
    text: Abs,
    /// The room it needs beside it in PowerPoint.
    wants: Abs,
    slot: Abs,
}

impl Whole {
    /// The one of `lines` that lacks the most room.
    fn most(lines: impl Iterator<Item = Self>) -> Option<Self> {
        let lacks = |w: &Self| w.text + w.wants - w.slot;
        lines.reduce(|a, b| if lacks(&b) > lacks(&a) { b } else { a })
    }

    /// The one of a paragraph's `lines` that needs the most room: of those
    /// that no width breaks in layout, and of the single words that stand
    /// alone on a line of text it wraps, whose other lines may break
    /// elsewhere. None for a paragraph with a trailer, which stands at the
    /// other side of its line.
    fn of(
        paragraph: &CollectedParagraph,
        breaks: &[folio_text::Break],
        lines: &[folio_core::layout::Line],
        slot: Abs,
    ) -> Option<Self> {
        if paragraph.trailer.is_some() {
            return None;
        }
        let text = &paragraph.paragraph.text;
        let ends = |line: &folio_core::layout::Line| {
            line.range.end == text.len()
                || (text.get(..line.range.end)).is_some_and(|t| t.ends_with('\u{2028}'))
        };
        let mut starts = true;
        let mut hyphen = false;
        let mut whole: Option<Self> = None;
        for line in lines {
            let (alone, part) = (starts && ends(line), hyphen || line.hyphen);
            (starts, hyphen) = (ends(line), line.hyphen);
            let inside = |b: &folio_text::Break| {
                b.kind != folio_text::BreakKind::Hyphenate
                    && line.range.start < b.offset
                    && b.offset < line.content_end
            };
            let word = !part && line.range.start < line.content_end && !breaks.iter().any(inside);
            if !alone && !word {
                continue;
            }
            let formula = (paragraph.objects.iter())
                .any(|object| object.math.is_some() && line.range.contains(&object.at));
            let wants = match formula {
                true => crate::office_shapes::formula_wants(line.width),
                false => crate::office_shapes::line_wants(line.width),
            };
            if whole.is_none_or(|w| line.width + wants > w.text + w.wants) {
                whole = Some(Self {
                    text: line.width,
                    wants,
                    slot,
                });
            }
        }
        whole
    }
}

/// How tall a formula on a line may be, as a share of the font size, before
/// PowerPoint's line grows for it, whose fractions stand taller than layout's.
const TALL: f64 = 1.0;

/// How far above its baseline a line of single spacing reaches in PowerPoint
/// for a stacked fraction in it, as a share of the font size (measured,
/// `tests/office/README.md`).
const FRACTION: f64 = 1.1;

/// Whether a paragraph set at `size` holds a formula that PowerPoint's line
/// grows for, or is formulas alone, with no text to measure its line by. A
/// picture stands beside the text, not in its line.
fn holds_tall(
    paragraph: &folio_core::text::TextParagraph,
    maths: &folio_core::layout::Maths,
    size: Abs,
) -> bool {
    let alone = paragraph.segments.iter().all(|s| s.face.is_none());
    let sizes = maths.metrics(&paragraph.objects);
    paragraph.objects.iter().zip(&sizes).any(|(object, m)| {
        let high = (m.ascent + m.descent).to_pt() > TALL * size.to_pt();
        object.math.is_some() && (alone || high)
    })
}

/// Takes the segments of the marker, which `led` tells, out of the reach of
/// a paragraph's first line, and gives how much further it reached above and
/// below its baseline for them, in points.
fn without_marker(
    lines: &mut Cow<'_, [folio_core::layout::Line]>,
    shaped: &folio_text::Shaped,
    input: &folio_core::layout::ParagraphInput<'_>,
    led: impl Fn(&std::ops::Range<usize>) -> bool,
) -> (f64, f64) {
    let Some(first) = lines.first() else {
        return (0.0, 0.0);
    };
    let taller = |reach: (Abs, Abs), by: (Abs, Abs)| (reach.0.max(by.0), reach.1.max(by.1));
    let (mut marker, mut rest) = ((Abs::zero(), Abs::zero()), (Abs::zero(), Abs::zero()));
    for (segment, m) in shaped.paragraph.segments.iter().zip(&input.segments) {
        let on = segment.range.start < first.range.end && first.range.start < segment.range.end;
        if !on || matches!(segment.kind, folio_text::SegmentKind::Object) {
            continue;
        }
        let reach = match led(&segment.range) {
            true => &mut marker,
            false => &mut rest,
        };
        // Lines with a `line-height` reach as far as that says.
        let own = match &input.style.strut {
            Some(strut) => strut.segment(&input.style, m),
            None => (m.ascent, m.descent),
        };
        *reach = taller(*reach, own);
    }
    let offsets = folio_core::layout::object_offsets(shaped);
    for (at, object) in offsets.iter().zip(&input.objects) {
        if first.range.contains(at) {
            let own = (object.ascent, object.descent);
            let own = match &input.style.strut {
                Some(strut) => strut.object(&input.style, own),
                None => own,
            };
            rest = taller(rest, own);
        }
    }
    // Only where nothing else on the line reaches as far.
    let beyond = |marker: Abs, rest: Abs, line: Abs| match marker >= line && rest > Abs::zero() {
        true => (line - rest).max(Abs::zero()),
        false => Abs::zero(),
    };
    let more = (
        beyond(marker.0, rest.0, first.ascent),
        beyond(marker.1, rest.1, first.descent),
    );
    if more == (Abs::zero(), Abs::zero()) {
        return (0.0, 0.0);
    }
    let first = &mut lines.to_mut()[0];
    first.ascent -= more.0;
    first.descent -= more.1;
    (more.0.to_pt(), more.1.to_pt())
}

/// The widths of a paragraph's lines, in points, from one forced break to
/// the next.
fn stretches(text: &str, lines: &[folio_core::layout::Line]) -> Vec<Vec<f64>> {
    let breaks = |line: &folio_core::layout::Line| {
        let ends = text.get(..line.range.end);
        ends.is_some_and(|t| t.ends_with('\u{2028}'))
    };
    lines
        .split_inclusive(breaks)
        .map(|lines| lines.iter().map(|line| line.width.to_pt()).collect())
        .collect()
}

/// A line of text alone, of one size, in points.
#[derive(Debug, Clone, Copy)]
struct TextLine {
    /// The font size.
    size: f64,
    /// How far it reaches above its baseline and below it.
    ascent: f64,
    descent: f64,
    /// The share of PowerPoint's single spacing above its baseline.
    drop: f64,
}

impl TextLine {
    /// Text of a face that shares single spacing by `drop`, else by its
    /// ascent and descent.
    fn of(size: Abs, ascent: Abs, descent: Abs, drop: Option<f64>) -> Self {
        let (ascent, descent) = (ascent.to_pt(), descent.to_pt());
        let height = ascent + descent;
        let own = if height > 0.0 { ascent / height } else { 0.0 };
        Self {
            size: size.to_pt(),
            ascent,
            descent,
            drop: drop.unwrap_or(own),
        }
    }

    fn height(&self) -> f64 {
        self.ascent + self.descent
    }

    /// Its height in PowerPoint's own single spacing, 1.2 times the font's
    /// size, and how far below its top its baseline is there: the font's
    /// metrics share it, its line gap above the text as in Word
    /// ([`folio_fonts::Font::office_descent`]). In points of layout's page, on
    /// a slide `scale` times its size.
    fn single(&self, scale: f64) -> (f64, f64) {
        let single = 1.2 * self.size / scale;
        (single, single * self.drop)
    }

    /// That height where the paragraph has `percent` of single spacing.
    fn spaced(&self, scale: f64, percent: u32) -> f64 {
        self.single(scale).0 * percent_share(percent)
    }

    /// The share of a line, `tall` at `percent` of single spacing, below its
    /// baseline: a quarter, but lines closer than single ones are cut above
    /// their text and keep what single spacing has below it (measured,
    /// `tests/office/README.md`), with a formula that hangs `depth` below the
    /// text.
    fn below(&self, scale: f64, percent: u32, tall: f64, depth: f64) -> f64 {
        let quarter = tall * (1.0 - EXACT_DROP);
        let (single, drop) = self.single(scale);
        match percent <= SINGLE {
            true => (single - drop + depth).clamp(0.0, tall.max(0.0)),
            false => quarter,
        }
    }
}

/// The share of an exact line spacing above the baseline in PowerPoint, in
/// every font, and of a percentage of its single spacing (measured,
/// `tests/office/README.md`).
const EXACT_DROP: f64 = 0.75;

/// PowerPoint's single spacing, in thousandths of a percent of it.
const SINGLE: u32 = 100_000;

fn percent_share(percent: u32) -> f64 {
    f64::from(percent) / f64::from(SINGLE)
}

/// The percentage that makes lines whose single spacing is `single` stand
/// `pitch` apart, to a tenth of a percent, a font's metrics halfway between two
/// alike at every size.
fn percent_for(pitch: f64, single: f64) -> u32 {
    let percent = (pitch.max(0.0) / single * 1000.0 + 0.01).round() as u32 * 100;
    if percent > 0 { percent } else { SINGLE }
}

/// The widest of the spacings of a text's lines, of which shrinking takes
/// the smallest share: single spacing without any.
fn most_percent(percents: impl Iterator<Item = u32>) -> u32 {
    percents.max().unwrap_or(SINGLE)
}

/// The widest of the spacings of a text's paragraphs.
fn percent_of(text: &TextBody) -> u32 {
    let lines = text.paragraphs.iter();
    // Exact ones do not come closer.
    let lines = lines.filter(|p| p.line_spacing.is_none());
    most_percent(lines.map(|p| p.line_percent.unwrap_or(SINGLE)))
}

impl LineSet {
    /// The lines of a paragraph set at `size`, on a slide `scale` times the
    /// size of layout's: `on` gives the text of a line, where it has any,
    /// and `own` is the text at the paragraph's own size.
    fn of(
        lines: &[folio_core::layout::Line],
        on: impl Fn(&folio_core::layout::Line) -> Option<TextLine>,
        own: Option<TextLine>,
        size: Abs,
        of_style: TextLineBox,
        scale: (f64, f64),
    ) -> Option<Self> {
        let leading = of_style.leading;
        let (line, last) = (lines.first()?, lines.last()?);
        let tall = (line.ascent + line.descent).to_pt();
        let pitch = tall + leading.to_pt();
        let plain = |text: &TextLine| text.height() > 0.0;
        let first = on(line)
            .or(own)
            .filter(plain)
            .unwrap_or_else(|| TextLine::of(size, line.ascent, line.descent, None));
        let ending = on(last).or(own).filter(plain).unwrap_or(first);
        let rest = own.filter(plain).unwrap_or(first);
        let percent = percent_for(rest.height() + leading.to_pt(), rest.single(scale.1).0);
        (pitch > 0.0 && tall > 0.0).then(|| Self {
            baselines: lines
                .iter()
                .map(|l| (l.baseline - line.baseline).to_pt())
                .collect(),
            leading: leading.to_pt(),
            set: of_style.set,
            pitch,
            ascent: line.ascent.to_pt() / tall,
            size: size.to_pt(),
            scale: scale.1,
            first,
            rest,
            percent,
            single: false,
            heights: Vec::new(),
            raised: (line.ascent.to_pt() - first.ascent).max(0.0),
            lowered: (last.descent.to_pt() - ending.descent).max(0.0),
            hangs: 0.0,
            marker: (0.0, 0.0),
            grown: 0.0,
            lone: None,
            grows: None,
            stretches: Vec::new(),
            pieces: Vec::new(),
            slot: 0.0,
            gutter: 0.0,
            more: 0,
            whole: None,
        })
    }

    /// The same lines where PowerPoint sets their text at `size`, in
    /// hundredths of a point, with the same leading, if it is not layout's.
    fn resized(&self, size: Option<u32>) -> Self {
        let mut set = self.clone();
        let Some(size) = size.map(|size| f64::from(size) / 100.0) else {
            return set;
        };
        (set.first.size, set.rest.size) = (size, size);
        set.more = 0;
        if !self.single && self.first.size > 0.0 && self.rest.size > 0.0 {
            let times = size / self.rest.size;
            let pitch = match self.set {
                None => self.rest.height() * times + self.leading,
                // Of its own size, or as far apart at every size.
                Some(LineHeightKind::Number) => (self.rest.height() + self.leading) * times,
                Some(LineHeightKind::Length) => self.rest.height() + self.leading,
            };
            set.percent = percent_for(pitch, set.rest.single(set.scale).0);
            let wider = percent_share(set.percent) / percent_share(self.percent);
            for (i, height) in set.heights.iter_mut().enumerate() {
                let own = if i == 0 { self.first } else { self.rest };
                *height *= wider * size / own.size;
            }
        }
        set
    }

    /// Finds how tall PowerPoint sets each of the lines, of which `on` gives
    /// the largest text and `holds` whether a formula is on one: an image
    /// leaves the text, whose line is as much taller as layout's.
    fn set_heights(
        &mut self,
        lines: &[folio_core::layout::Line],
        on: impl Fn(&folio_core::layout::Line) -> Option<TextLine>,
        holds: impl Fn(&folio_core::layout::Line) -> bool,
    ) {
        let times = percent_share(self.percent);
        let height = |(i, line): (usize, &folio_core::layout::Line)| {
            let text = match i {
                0 => self.first,
                _ => on(line).filter(|t| t.height() > 0.0).unwrap_or(self.rest),
            };
            let above = match i {
                0 => self.raised + self.grown,
                _ => (line.ascent.to_pt() - text.ascent).max(0.0),
            };
            let below = match i + 1 == lines.len() {
                true => self.lowered,
                false => (line.descent.to_pt() - text.descent).max(0.0),
            };
            let times = if holds(line) { times } else { 1.0 };
            text.spaced(self.scale, self.percent) + (above + below) * times
        };
        self.heights = lines.iter().enumerate().map(height).collect();
        self.hangs = match lines {
            [first, _, ..] => (first.descent.to_pt() - self.first.descent).max(0.0),
            _ => self.lowered,
        };
    }

    /// How many lines PowerPoint breaks the text into at `font` times its
    /// size: each takes the words that fit it, none hyphenated or closer
    /// together than their spaces are.
    fn breaks(&self, font: f64) -> usize {
        // Sums of widths carry rounding.
        const SLACK: f64 = 0.05;
        let mut lines = 0;
        let mut reached: Option<f64> = None;
        let mut gap = 0.0;
        for piece in &self.pieces {
            // PowerPoint does not scale text with its slide.
            let slot = match lines <= 1 {
                true => self.slot * self.scale + self.gutter,
                false => self.slot * self.scale,
            };
            let width = piece.width * font;
            reached = match reached {
                Some(at) if at + gap + width <= slot + SLACK => Some(at + gap + width),
                _ => {
                    lines += 1;
                    Some(width)
                }
            };
            gap = piece.gap * font;
            if piece.ends {
                reached = None;
            }
        }
        lines.max(1)
    }

    /// Sets the lines closer where PowerPoint breaks the text into more of
    /// them than layout does, for all of them to be as tall together, down
    /// to just above single spacing, whose lines have their baselines
    /// elsewhere.
    fn keep_height(&mut self) {
        let (laid, own) = (self.heights.len(), self.breaks(1.0));
        // A line of its own is kept whole ([`Whole`]).
        if own <= laid || laid < 2 || self.percent <= SINGLE {
            return;
        }
        let share = laid as f64 / own as f64;
        let percent = (f64::from(self.percent) * share / 100.0).round() as u32 * 100;
        let percent = percent.max(SINGLE + 100);
        let share = f64::from(percent) / f64::from(self.percent);
        self.heights.iter_mut().for_each(|h| *h *= share);
        self.percent = percent;
        self.more = own - laid;
    }

    /// How tall the lines are together where PowerPoint shrinks the text, at
    /// layout's width, in points: the tallest of them, as many as the
    /// smaller words need.
    fn shrunk_height(&self, shrunk: Shrink) -> f64 {
        let font = self.shrunk_font(shrunk);
        let count = self.breaks(font);
        let mut heights = self.heights.clone();
        heights.sort_by(|a, b| b.total_cmp(a));
        let more = count.saturating_sub(heights.len()) as f64;
        let more = more * self.rest.spaced(self.scale, self.percent);
        let lines = heights.iter().take(count).sum::<f64>() + more;
        lines * font * line_share(shrunk.line_reduction, self.percent)
    }

    /// The share of its size that PowerPoint sets the text at where it is
    /// shrunk: it rounds the size to whole points (measured,
    /// `tests/office/README.md`), a half up.
    fn shrunk_font(&self, shrunk: Shrink) -> f64 {
        if shrunk.font_scale == 100_000 {
            return 1.0;
        }
        let size = self.size * f64::from(shrunk.font_scale) / 100_000.0;
        ((size + 0.501).floor() / self.size.max(1.0)).clamp(0.01, 1.0)
    }

    /// [`Self::blank`] where PowerPoint shrinks the text.
    fn shrunk_blank(&self, shrunk: Shrink) -> i64 {
        let font = self.shrunk_font(shrunk);
        let Some(tall) = self.heights.first().filter(|_| self.percent != SINGLE) else {
            return (self.blank() as f64 * font) as i64;
        };
        let tall = tall * line_share(shrunk.line_reduction, self.percent);
        let percent = self.percent.saturating_sub(shrunk.line_reduction);
        let drop = (tall - self.first.below(self.scale, percent, tall, self.hangs)) * font;
        emu(Abs::pt(drop - (self.first.ascent + self.raised) * font)).max(0)
    }

    /// Sets the lines smaller, as PowerPoint shrinks text, `width` of
    /// layout's page wide, in EMU: gives how far below the first baseline
    /// the last is then, in EMU. Smaller text takes fewer lines, by their
    /// length, which PowerPoint may set a little wider.
    fn shrink(&mut self, shrunk: Shrink, width: f64) -> i64 {
        let font = f64::from(shrunk.font_scale) / 100_000.0;
        let width = width / EMU_PER_PT;
        let count = |lines: &Vec<f64>| {
            let long = 1.05 * lines.iter().sum::<f64>() * font / width.max(1.0);
            ((long + 0.15).ceil().max(1.0) as usize).min(lines.len())
        };
        let lines: usize = self.stretches.iter().map(count).sum();
        self.baselines.truncate(lines.max(1));
        let share = tall::height_share(shrunk, self.percent);
        self.heights.truncate(lines.max(1));
        if self.more > 0 {
            self.more = self.breaks(font).saturating_sub(lines);
        }
        let sizes = self.baselines.iter_mut().chain(&mut self.heights);
        sizes.for_each(|size| *size *= share);
        for v in [
            &mut self.leading,
            &mut self.pitch,
            &mut self.size,
            &mut self.raised,
            &mut self.lowered,
            &mut self.hangs,
            &mut self.marker.0,
            &mut self.marker.1,
            &mut self.grown,
        ] {
            *v *= share;
        }
        for text in [&mut self.first, &mut self.rest] {
            text.size *= share;
            text.ascent *= share;
            text.descent *= share;
        }
        emu(Abs::pt(self.baselines.last().copied().unwrap_or(0.0)))
    }

    /// How many lines stand where `first` was measured: those of the
    /// paragraph down to its last baseline there, where they are as wide as
    /// layout first broke them, else as many as its runs seem to be on.
    fn count(&self, first: &FirstLine) -> usize {
        let reach = first.reach as f64 / folio_ooxml::content::EMU_PER_PT as f64;
        let last = self.baselines.iter().position(|b| (b - reach).abs() < 0.1);
        last.map_or(first.lines, |last| last + 1)
    }

    /// How far below the top of a line of its text in layout the top of
    /// PowerPoint's is, for both to have one baseline, in EMU of layout's
    /// page.
    fn lower(&self) -> i64 {
        emu(Abs::pt(self.marker.0)) + self.start()
    }

    /// The same without the room of a larger marker, which is no part of
    /// its text.
    fn start(&self) -> i64 {
        match self.of_lines(1) {
            Some((drop, _)) => emu(Abs::pt(self.first.ascent + self.raised - drop)),
            None => {
                let drop = self.first.single(self.scale).1 + self.grown;
                emu(Abs::pt(self.first.ascent - drop))
            }
        }
    }

    /// Where its lines are given a percentage of PowerPoint's single spacing,
    /// how far below the top of its first the baseline is, and how tall
    /// `count` of them are together.
    fn of_lines(&self, count: usize) -> Option<(f64, f64)> {
        let first = self.heights.first().filter(|_| self.percent != SINGLE)?;
        let rest = self.rest.spaced(self.scale, self.percent);
        let more = (count.saturating_sub(self.heights.len()) + self.more) as f64 * rest;
        let lines = self.heights.iter().take(count.max(1)).sum::<f64>();
        let below = self
            .first
            .below(self.scale, self.percent, *first, self.hangs);
        Some((first - below, lines + more))
    }

    /// How far above its text's ascent PowerPoint's first line starts, in EMU
    /// of layout's page: room that shows nothing and may overlap what stands
    /// above the text.
    fn blank(&self) -> i64 {
        (-self.start()).max(0)
    }

    /// How far below the foot of its last line's text in layout the foot of
    /// PowerPoint's is, where both have one baseline, in EMU of layout's
    /// page.
    fn deeper(&self) -> i64 {
        self.foot() - emu(Abs::pt(self.marker.1))
    }

    /// The same without the room of a larger marker, which moves the foot
    /// down in layout whichever line it is on.
    fn foot(&self) -> i64 {
        if self.more > 0
            && let Some((drop, lines)) = self.of_lines(self.heights.len())
        {
            let laid = self.baselines.last().copied().unwrap_or(0.0) + self.rest.descent;
            return emu(Abs::pt(lines - drop - laid - self.lowered));
        }
        if let Some(last) = self.heights.last().filter(|_| self.percent != SINGLE) {
            let text = match self.baselines.len() {
                0 | 1 => self.first,
                _ => self.rest,
            };
            let below = text.below(self.scale, self.percent, *last, self.lowered);
            return emu(Abs::pt(below - text.descent - self.lowered));
        }
        let last = match self.baselines.len() {
            0 | 1 => self.first,
            _ => self.rest,
        };
        let (single, drop) = last.single(self.scale);
        emu(Abs::pt(single - drop - last.descent))
    }

    /// How much less of its height its last line takes at the end of a text,
    /// in EMU of layout's page: spaced wider than single lines, it keeps below
    /// its baseline only what a single line has there (measured,
    /// `tests/office/README.md`).
    fn cut(&self) -> i64 {
        let Some(last) = self.heights.last().filter(|_| self.percent > SINGLE) else {
            return 0;
        };
        let text = match self.baselines.len() {
            0 | 1 => self.first,
            _ => self.rest,
        };
        let (single, drop) = text.single(self.scale);
        let below = text.below(self.scale, self.percent, *last, self.lowered);
        emu(Abs::pt((below - (single - drop) - self.lowered).max(0.0)))
    }

    /// From one line's baseline to the next's, in points, where the last
    /// of `lines` is `reach` below the first: alike, as PowerPoint sets
    /// them, where a tall object in one spaces them unevenly in layout.
    fn pitch(&self, reach: f64, lines: usize) -> f64 {
        match lines {
            0 | 1 => self.pitch,
            _ => reach / (lines - 1) as f64,
        }
    }

    /// A pitch as a slide's exact line spacing, in hundredths of a point.
    fn spacing(&self, pitch: f64) -> u32 {
        (pitch * self.scale * 100.0).round() as u32
    }

    /// How far below its top PowerPoint sets the baseline of a line of this
    /// exact spacing, as a share of the spacing. It takes 1.2 times the
    /// font size for its own single spacing, which shares the line as the
    /// font does.
    fn drop(&self, pitch: f64) -> f64 {
        match self.spacing(pitch) == (self.size * 120.0).round() as u32 {
            true => self.ascent,
            false => EXACT_DROP,
        }
    }
}

impl Measured<'_> {
    /// The part of a block's leading that layout sets above its first line
    /// and PowerPoint does not, its text starting at `top` on `page`.
    fn half_leading(&self, owner: &Location, page: usize, top: i64) -> i64 {
        let first = self.area_tops.get(&(*owner, page));
        let first = first.or_else(|| self.tops.get(&page));
        if first.is_some_and(|first| top <= *first) || self.extents.unled.contains(owner) {
            return 0;
        }
        self.leadings.get(owner).map_or(0, |leading| leading / 2)
    }

    /// Whether the lines of the text's `i`th paragraph are set exactly as
    /// far apart as layout has them.
    fn is_exact(&self, i: usize) -> bool {
        self.exact.get(i).copied().unwrap_or(false)
    }

    /// Where a text starts, on its first page, beside what is laid out
    /// (`laid`): the page, the top of its first block's text, and how far
    /// below it PowerPoint's line starts, below its leading there, and how
    /// much of that line is above its text ([`Self::blank`]).
    /// Layout's baselines say where it starts, where they are known.
    fn start(
        &self,
        owners: &[Location],
        laid: &[(Location, usize, Frame)],
    ) -> Option<(usize, i64, i64, i64)> {
        let boxes = |l: &Location| self.extents.get(l).map_or(&[][..], |e| e.as_slice());
        owners
            .iter()
            .enumerate()
            .flat_map(|(i, o)| boxes(o).iter().map(move |(p, f)| (i, *o, *p, *f)))
            .map(|(i, owner, page, f)| {
                // Shapes on its lines meet them where its baselines are.
                let exact = self.on_lines(owner).filter(|_| self.is_exact(i));
                if let Some((_, top, _)) = exact.filter(|(p, ..)| *p == page) {
                    return (page, top, 0, 0);
                }
                let top = self.text_top(owners, owner, page, f, laid);
                let line = self.on_first_line(owner).filter(|_| !self.is_exact(i));
                let above = match line.filter(|(p, ..)| *p == page) {
                    // Clear of what opens its block, such as an image on
                    // its line.
                    Some((_, line, _)) if top > f.y => (line - top).max(-self.blank(owner)),
                    Some((_, line, _)) => line - top,
                    None if self.is_exact(i) => 0,
                    None => self.half_leading(&owner, page, top),
                };
                let blank = if self.is_exact(i) {
                    0
                } else {
                    self.blank(owner)
                };
                (page, top, above, blank)
            })
            .min_by_key(|(page, top, ..)| (*page, *top))
    }

    /// How far apart the lines of a block stand on its first page, in
    /// points, with where they start and how they are set.
    fn lines_of(&self, owner: Location) -> Option<(f64, &FirstLine, &LineSet)> {
        let set = self.line_sets.get(&owner)?;
        let first = self.extents.first_lines.get(&owner)?;
        let reach = first.reach as f64 / folio_ooxml::content::EMU_PER_PT as f64;
        Some((set.pitch(reach, set.count(first)), first, set))
    }

    /// The line of the blocks `owners` that lacks the most room to stay
    /// whole in PowerPoint.
    fn whole(&self, owners: &[Location]) -> Option<Whole> {
        Whole::most(owners.iter().filter_map(|o| self.line_sets.get(o)?.whole))
    }

    /// The exact line spacing of a block's text on a slide, in hundredths
    /// of a point, which sets its lines as far apart as layout does.
    fn line_spacing(&self, owner: Location) -> Option<u32> {
        let (pitch, _, set) = self.lines_of(owner)?;
        Some(set.spacing(pitch))
    }

    /// The spacing of a block's lines, in thousandths of a percent of
    /// PowerPoint's single spacing.
    fn percent(&self, owner: Location) -> u32 {
        let set = self.line_sets.get(&owner).filter(|_| !self.natural);
        set.map_or(SINGLE, |set| set.percent)
    }

    /// That spacing for a paragraph of the block, where the deck sets it.
    fn line_percent(&self, owner: Location) -> Option<u32> {
        (!self.natural).then(|| self.percent(owner))
    }

    /// The share of its height in Folio's layout that a block's text takes
    /// in PowerPoint, by its lines' spacing.
    fn tighter(&self, owner: Location) -> f64 {
        match self.line_sets.contains_key(&owner) && !self.natural {
            true => 1.0,
            false => self.tighter.get(&owner).copied().unwrap_or(1.0),
        }
    }

    /// How much less of its height the last line of a block takes at the end
    /// of a text in PowerPoint, in EMU of layout's page.
    fn cut(&self, owner: Location) -> i64 {
        let set = self.line_sets.get(&owner).filter(|_| !self.natural);
        set.map_or(0, LineSet::cut)
    }

    /// Whether a text is one line of one block.
    fn is_one_line(&self, owners: &[Location]) -> bool {
        let [owner] = owners else {
            return false;
        };
        let set = self.line_sets.get(owner);
        set.is_some_and(|set| set.heights.len() == 1 && set.more == 0)
    }

    /// How much higher than its text the first line of a text reaches in
    /// single spacing for a fraction in it, in EMU of layout's page, where one
    /// of its wrapped blocks holds a tall formula ([`LineSet::grows`]).
    fn grows(&self, owners: &[Location]) -> Option<i64> {
        let sets = owners.iter().map(|owner| self.line_sets.get(owner));
        let mut rises = sets.map(|set| set.and_then(|set| set.grows));
        let first = rises.next()?;
        let any = first.is_some() || rises.any(|rise| rise.is_some());
        any.then(|| emu(Abs::pt(first.unwrap_or(0.0))))
    }

    /// How far above a block's text its first line starts in PowerPoint
    /// ([`LineSet::blank`]).
    fn blank(&self, owner: Location) -> i64 {
        let set = self.line_sets.get(&owner).filter(|_| !self.natural);
        set.map_or(0, LineSet::blank)
    }

    /// How far below the top of a block's text its first line starts in
    /// PowerPoint ([`LineSet::lower`]), on the slide.
    fn lower(&self, owner: Location) -> i64 {
        let set = self.line_sets.get(&owner).filter(|_| !self.natural);
        set.map_or(0, |set| (set.lower() as f64 * self.scale).round() as i64)
    }

    /// How tall PowerPoint sets a text of blocks at layout's width, in EMU,
    /// shrunk with others whose lines are at most `percent` of single
    /// spacing apart, with where each paragraph starts: `None` where its
    /// lines are not known, or not all as layout first broke them.
    fn tall(
        &self,
        text: &TextBody,
        owners: &[Location],
        (shrunk, percent): (Shrink, u32),
    ) -> Option<(Vec<i64>, i64)> {
        if self.natural || text.columns.is_some() || text.paragraphs.len() != owners.len() {
            return None;
        }
        let share = tall::height_share(shrunk, percent);
        let mut total = 0.0;
        let mut starts = Vec::with_capacity(owners.len());
        for (i, (paragraph, owner)) in text.paragraphs.iter().zip(owners).enumerate() {
            let set = self.line_sets.get(owner)?;
            let first = self.extents.first_lines.get(owner)?;
            // One that layout breaks across pages is all of its lines, but
            // not one it breaks between columns, which are narrower.
            let boxes = self.extents.get(owner);
            let paged = boxes.is_some_and(|boxes| {
                boxes.len() > 1 && boxes.windows(2).all(|two| two[0].0 != two[1].0)
            });
            let known = !set.pieces.is_empty()
                && (set.count(first) == set.heights.len() || paged)
                && paragraph.math.is_empty()
                && paragraph.line_spacing.is_none()
                && !owners[..i].contains(owner);
            if !known {
                return None;
            }
            let points = |space: Option<u32>| f64::from(space.unwrap_or(0)) / 100.0;
            if i > 0 {
                total += match paragraph.space_before {
                    Some(_) => points(paragraph.space_before),
                    None => points(paragraph.own_space) * share,
                };
            }
            starts.push(emu(Abs::pt(total)));
            total += set.shrunk_height(shrunk) * self.scale;
        }
        Some((starts, emu(Abs::pt(total))))
    }

    /// How much less room the first line of a text has above it where the
    /// text is shrunk, so that a text set `lifted` where layout has it must
    /// start lower by that.
    fn sinks(&self, text: &TextBody, owners: &[Location], shrunk: Shrink) -> i64 {
        let set = owners.first().and_then(|owner| self.line_sets.get(owner));
        let first = text.paragraphs.first();
        let plain = first.is_some_and(|p| p.line_spacing.is_none());
        match set.filter(|_| plain && !self.natural && text.paragraphs.len() == owners.len()) {
            Some(set) => {
                let sinks = (set.blank() - set.shrunk_blank(shrunk)).max(0);
                (sinks as f64 * self.scale).round() as i64
            }
            None => 0,
        }
    }

    /// The share of their height that `texts` shrink to for all of them to be
    /// `available` tall: the largest at which their words take few enough
    /// lines, where those are known, else the largest up to `ratio`, that of
    /// the heights, at which each fits.
    fn shrunk_to(&self, texts: &[TooTall<'_>], available: i64, ratio: f64, percent: u32) -> f64 {
        let sinks = |of: &TooTall<'_>, shrunk| match of.lifted {
            true => self.sinks(of.text, of.owners, shrunk),
            false => 0,
        };
        let fits = |ratio: f64| {
            let shrunk = shrinking(ratio, percent);
            texts.iter().try_fold(true, |fits, of| {
                let (_, tall) = self.tall(of.text, of.owners, (shrunk, percent))?;
                Some(fits && tall + sinks(of, shrunk) <= available)
            })
        };
        let steps = || (1..=80).rev().map(|step| f64::from(step) / 80.0);
        for ratio in steps() {
            match fits(ratio) {
                Some(true) => return ratio,
                Some(false) => {}
                None => break,
            }
        }
        // PowerPoint's whole sizes may be larger than the scale says, and a
        // text that starts lower has less room (#1969).
        let holds = |ratio: f64| {
            let shrunk = shrinking(ratio, percent);
            let lines = line_share(shrunk.line_reduction, percent);
            texts.iter().all(|of| {
                let kept = of.kept();
                let share = self.shrunk_share(of.owners, shrunk) * lines;
                let tall = ((of.needed - kept) as f64 * share).floor() as i64 + kept;
                tall + sinks(of, shrunk) <= available
            })
        };
        let smaller = steps().filter(|at| *at < ratio);
        let mut steps = std::iter::once(ratio).chain(smaller);
        steps.find(|at| holds(*at)).unwrap_or(ratio)
    }

    /// The share of its size that PowerPoint sets the text of blocks at where
    /// it is shrunk ([`LineSet::shrunk_font`]), by how tall each block is.
    fn shrunk_share(&self, owners: &[Location], shrunk: Shrink) -> f64 {
        // A block written as several paragraphs counts once.
        let mut seen = HashSet::new();
        let blocks = owners.iter().filter(|owner| seen.insert(**owner));
        let sets = blocks.filter_map(|owner| self.line_sets.get(owner));
        let (share, tall) = sets.fold((0.0, 0.0), |(share, tall), set| {
            let height = set.baselines.len() as f64 * set.pitch;
            (share + height * set.shrunk_font(shrunk), tall + height)
        });
        match tall > 0.0 {
            true => share / tall,
            false => f64::from(shrunk.font_scale) / 100_000.0,
        }
    }

    /// Where PowerPoint's text of a block starts and ends down layout's
    /// page, in EMU, for its lines, set exactly as far apart as layout
    /// sets them, to stand on layout's baselines: with its page.
    fn on_lines(&self, owner: Location) -> Option<(usize, i64, i64)> {
        let (pitch, first, set) = self.lines_of(owner)?;
        let drop = set.drop(pitch);
        let above = emu(Abs::pt(pitch * drop));
        let below = first.reach + emu(Abs::pt(pitch * (1.0 - drop)));
        Some((first.page, first.baseline - above, first.baseline + below))
    }

    /// Where PowerPoint's text of a block starts and ends down layout's
    /// page, in EMU, for its first line, in PowerPoint's own spacing or at
    /// the percentage of it the deck sets, to stand on layout's baseline:
    /// with its page. A line is as much taller there as an object in it
    /// makes it in layout, times that percentage.
    fn on_first_line(&self, owner: Location) -> Option<(usize, i64, i64)> {
        let set = self.line_sets.get(&owner)?;
        let first = self.extents.first_lines.get(&owner)?;
        let points = |pt: f64| emu(Abs::pt(pt));
        if let Some((drop, lines)) = set.of_lines(set.count(first)).filter(|_| !self.natural) {
            let top = first.baseline - points(drop);
            return Some((first.page, top, top + points(lines)));
        }
        let (single, drop) = set.first.single(set.scale);
        let (after, _) = set.rest.single(set.scale);
        let more = set.count(first).saturating_sub(1);
        // What tall objects and larger text add to the lines after the first.
        let evenly = match more {
            0 => 0,
            _ => {
                let (from, to) = (set.first.descent, set.rest.ascent);
                let between = (more - 1) as f64 * set.rest.height();
                points(from + between + to + more as f64 * set.leading)
            }
        };
        let taller = (first.reach - evenly).max(0) + points(set.lowered);
        let top = first.baseline - points(set.raised + drop + set.grown);
        let foot = first.baseline + points(single - drop + more as f64 * after) + taller;
        Some((first.page, top, foot))
    }

    /// How far below where layout starts the first line of a block's text
    /// PowerPoint's text starts for [`Self::on_first_line`], in EMU: where
    /// the line opens its page, and below the half leading over it
    /// elsewhere.
    fn lift(&self, owner: Location) -> Option<(i64, i64)> {
        let (_, top, _) = self.on_first_line(owner)?;
        let ascent = self.line_sets.get(&owner)?.first.ascent;
        let line = self.extents.first_lines.get(&owner)?.baseline - emu(Abs::pt(ascent));
        let half = emu(Abs::pt(self.line_sets.get(&owner)?.leading / 2.0));
        Some((top - line, top - line + half))
    }

    /// Where the line of a block that is a formula alone starts and ends down
    /// layout's page in PowerPoint, as [`Self::on_first_line`].
    fn on_lone(&self, owner: Location) -> Option<(usize, i64, i64)> {
        let (above, below) = self.line_sets.get(&owner)?.lone?;
        let down = self.extents.lone.get(&owner)?;
        let (page, frame) = self.extents.get(&owner)?.first()?;
        let baseline = frame.y + down;
        let points = |pt: f64| emu(Abs::pt(pt));
        Some((*page, baseline - points(above), baseline + points(below)))
    }

    /// Where PowerPoint's text of a title starts and ends down layout's page,
    /// as [`Self::on_first_line`], in the font size `size`, in hundredths of
    /// a point, where that is not layout's.
    fn title_lines(&self, title: Location, size: Option<u32>) -> Option<(usize, i64, i64)> {
        let Some(size) = size else {
            return self.on_first_line(title);
        };
        let single = Measured {
            natural: true,
            ..*self
        };
        let (page, top, foot) = single.on_first_line(title)?;
        let set = self.line_sets.get(&title)?;
        let text = TextLine {
            size: f64::from(size) / 100.0,
            ..set.first
        };
        let ((line, drop), (own, own_drop)) = (set.first.single(set.scale), text.single(set.scale));
        let points = |pt: f64| emu(Abs::pt(pt));
        // Every line is as much taller, and larger words may take more.
        let count = set.count(self.extents.first_lines.get(&title)?).max(1);
        let lines = match set.first.size > 0.0 && text.size > set.first.size {
            true => set.breaks(text.size / set.first.size).max(count),
            false => count,
        };
        let below = (own - own_drop) - (line - drop)
            + (count - 1) as f64 * (own - line)
            + (lines - count) as f64 * own;
        let resized = set.resized(Some(size));
        if let Some((drop, tall)) = resized.of_lines(count).filter(|_| !self.natural) {
            let more = (lines - count) as f64 * resized.rest.spaced(set.scale, resized.percent);
            let top = self.extents.first_lines.get(&title)?.baseline - points(drop);
            return Some((page, top, top + points(tall + more)));
        }
        Some((page, top - points(own_drop - drop), foot + points(below)))
    }

    /// How far below the top of its first line the text of such a title starts,
    /// in EMU of layout's page: room that shows nothing.
    fn title_blank(&self, title: Location, size: Option<u32>) -> i64 {
        let Some(set) = self.line_sets.get(&title) else {
            return 0;
        };
        let resized = set.resized(size);
        let drop = match resized.of_lines(1).filter(|_| !self.natural) {
            Some((drop, _)) => drop,
            None => resized.first.single(resized.scale).1,
        };
        let larger = resized.first.size / set.first.size.max(1.0);
        emu(Abs::pt(drop - set.first.ascent * larger - set.raised)).max(0)
    }

    /// Where a column set starts across a slide and how wide it is, in EMU,
    /// from the boxes of the blocks in it, which may start further in than
    /// their column does, as list items do.
    fn column_set(
        &self,
        owners: &[Location],
        columns: folio_ooxml::deck::TextColumns,
        scale: (f64, f64),
    ) -> Option<(i64, i64)> {
        let x = |v: i64| (v as f64 * scale.0).round() as i64;
        let boxes: Vec<(i64, i64)> = owners
            .iter()
            .filter_map(|o| self.extents.get(o)?.first())
            .map(|(_, f)| (x(f.x), x(f.x + f.width)))
            .collect();
        // A step whose set is one column (D-1344-3) on a slide that has it
        // in columns on others: the text is as wide as the set.
        let sets: Option<Vec<(i64, i64)>> = (owners.iter())
            .map(|o| self.extents.single.get(o).copied())
            .collect();
        if let Some(sets) = sets.filter(|sets| !sets.is_empty()) {
            let left = sets.iter().map(|(l, _)| *l).min()?;
            let right = sets.iter().map(|(_, r)| *r).max()?;
            return Some((x(left), x(right) - x(left)));
        }
        let near = |a: i64, b: i64| (a - b).abs() <= TEXT_SLACK;
        let first = *boxes.iter().min_by_key(|(l, r)| (*l, -*r))?;
        let next = boxes.iter().filter(|(l, _)| *l >= first.1);
        let next = next.min_by_key(|(l, r)| (*l, -*r));
        let (left, width) = match next {
            // Boxes alike in both columns, such as a list's items: they are
            // as far apart as the columns are, and end where those do.
            Some(next) if near(next.0 - first.0, next.1 - first.1) => {
                let width = next.0 - first.0 - columns.space;
                (first.1 - width, width)
            }
            // Else the widest is as wide as its column.
            // An item's list is, its gutters with it (#1896).
            _ => {
                let lists = owners.iter().filter_map(|o| {
                    let (_, f) = self.extents.get(o)?.first()?;
                    let inset = self.list_insets.get(o).copied().unwrap_or(0);
                    Some((x(f.x - inset), x(f.x + f.width)))
                });
                let lists: Vec<(i64, i64)> = lists.collect();
                let first = lists.iter().map(|(l, _)| *l).min()?;
                let widest = *lists.iter().max_by_key(|(l, r)| (r - l, -*l))?;
                let width = widest.1 - widest.0;
                let step = (width + columns.space).max(1);
                // To the nearest column, past any indent.
                let at = (widest.0 - first + step / 2) / step;
                (widest.0 - at * step, width)
            }
        };
        let count = i64::from(columns.count.max(1));
        Some((left, width * count + columns.space * (count - 1)))
    }

    /// Where the text of a block starts on a page whose box of it is
    /// `frame`: at its top, or below what is laid out at its top and opens
    /// it, such as the picture of a figure whose caption is its text. Where
    /// other text of `owners` stands in the block above its own, as words in
    /// a figure above its caption do, at the top of the part that holds its
    /// own (#1772).
    fn text_top(
        &self,
        owners: &[Location],
        owner: Location,
        page: usize,
        frame: Frame,
        laid: &[(Location, usize, Frame)],
    ) -> i64 {
        let mut top = frame.y;
        while let Some(below) = laid
            .iter()
            .filter(|(l, p, b)| {
                self.opened.get(l).is_some_and(|o| o.contains(&Some(owner)))
                    && *p == page
                    && b.y <= top + OPENS
                    && b.y + b.height > top
            })
            .map(|(_, _, b)| b.y + b.height)
            .max()
        {
            top = below;
        }
        let part = own_part(self.extents, owners, owner, page, frame);
        part.map_or(top, |part| part.max(top))
    }

    /// The boxes of what leaves the body (`elsewhere`), with their pages.
    fn laid(&self, owners: &[Location], elsewhere: &[Location]) -> Vec<(Location, usize, Frame)> {
        elsewhere
            .iter()
            .filter(|l| !owners.contains(l))
            .flat_map(|l| {
                self.extents
                    .get(l)
                    .map_or(&[][..], |e| e.as_slice())
                    .iter()
                    .map(move |(p, f)| (*l, *p, *f))
            })
            .filter(|(_, _, f)| f.height > 0)
            .collect()
    }

    /// Whether text of `owners` stands level with a box on a page: the lines
    /// of a block of one paragraph, else the block's box, share more than
    /// half the height of the lower of the two with it.
    fn beside(&self, owners: &[Location], page: usize, frame: Frame) -> bool {
        let level = |top: i64, foot: i64| {
            let shared = foot.min(frame.y + frame.height) - top.max(frame.y);
            2 * shared > (foot - top).min(frame.height)
        };
        owners.iter().any(|owner| {
            let alone = owners.iter().filter(|o| *o == owner).count() == 1;
            match self.on_first_line(*owner).filter(|_| alone) {
                Some((on, top, foot)) => on == page && level(top, foot),
                None => self
                    .extents
                    .get(owner)
                    .into_iter()
                    .flatten()
                    .any(|(on, f)| *on == page && level(f.y, f.y + f.height)),
            }
        })
    }

    /// For each body paragraph that starts a block, where layout sets
    /// something that leaves the body (`elsewhere`: a display formula, a
    /// drawing, a figure's picture, a table) between the text of the block
    /// before and its own: `(page, from, to)` in EMU down the page, from
    /// where the text of the block before ends, its laid-out content below
    /// its text left out, to where its own text starts. That is the room
    /// the paragraph keeps before it in PowerPoint, so that its text stands
    /// clear of what layout sets there, as on the PDF slide (D-1432-1).
    /// `None` for the first paragraph, for a later paragraph of the same
    /// block and where nothing stands between. Last, where the text of the
    /// block before starts: what is laid out from there to `to` takes
    /// room in the body.
    #[allow(clippy::type_complexity)]
    fn gaps(
        &self,
        owners: &[Location],
        elsewhere: &[Location],
    ) -> Vec<Option<(usize, i64, i64, i64)>> {
        let boxes = |l: &Location| self.extents.get(l).map_or(&[][..], |e| e.as_slice());
        // What is laid out across the text's column, not beside it.
        let column = owners
            .iter()
            .flat_map(boxes)
            .fold(None, |c: Option<(i64, i64)>, (_, f)| {
                let (from, to) = c.unwrap_or((f.x, f.x + f.width));
                Some((from.min(f.x), to.max(f.x + f.width)))
            });
        let Some((left, right)) = column else {
            return vec![None; owners.len()];
        };
        let laid: Vec<(Location, usize, Frame)> = self
            .laid(owners, elsewhere)
            .into_iter()
            .filter(|(l, ..)| !self.vacated.contains(l))
            .filter(|(l, page, f)| {
                // An image in a line of the text is under it.
                let block = self.opened.get(l).and_then(|o| o[0]);
                if block.is_some_and(|block| owners.contains(&block)) {
                    return true;
                }
                // What is wholly beside the text's middle half may stand
                // beside a block of the text; where it stands beside none,
                // it is between two, however narrow it is (#1787).
                let quarter = (right - left) / 4;
                f.x < right - quarter && f.x + f.width > left + quarter
                    || f.x < right && f.x + f.width > left && !self.beside(owners, *page, *f)
            })
            .collect();
        let mut out = vec![None; owners.len()];
        // Each run of paragraphs of one block: its first paragraph, its
        // block, and where its text starts and its box ends, on the page
        // the text starts on. A block whose paragraphs are not in one run
        // is measured by its first.
        let mut runs: Vec<(usize, Location, i64, i64)> = Vec::new();
        let mut page = None;
        for (i, owner) in owners.iter().enumerate() {
            if owners[..i].contains(owner) {
                continue;
            }
            let Some((on, frame)) = boxes(owner).first().copied() else {
                continue;
            };
            if *page.get_or_insert(on) != on {
                continue;
            }
            let bottom = boxes(owner)
                .iter()
                .filter(|(p, _)| *p == on)
                .map(|(_, f)| f.y + f.height)
                .max()
                .unwrap_or(frame.y);
            runs.push((
                i,
                *owner,
                self.text_top(owners, *owner, on, frame, &laid),
                bottom,
            ));
        }
        let Some(page) = page else {
            return out;
        };
        // Where PowerPoint's text has reached, in layout's place down the
        // page: it sets the paragraphs of a block one after another, with
        // the spaces between blocks that the deck writes, and its lines
        // closer than Folio's, so the text before what is laid out may end
        // above where layout ends it. The paragraph after takes the room down to its
        // place in layout.
        let mut reached = None;
        for (k, (i, owner, top, bottom)) in runs.iter().enumerate() {
            // Its text, to its box's foot or the next block's top, less what
            // is laid out in it, as tall as PowerPoint sets it.
            let end = runs
                .get(k + 1)
                .map_or(*bottom, |next| (*bottom).min(next.2));
            let height = (end - top - laid_within(&laid, page, *top, end)).max(0);
            let exact = self.is_exact(*i);
            let tighter = if exact { 1.0 } else { self.tighter(*owner) };
            let height = (height as f64 * tighter) as i64;
            let space = self.spaces.and_then(|s| s.get(owner)).copied();
            let set = self
                .on_first_line(*owner)
                .filter(|(p, ..)| !exact && *p == page);
            // Not the lines of one paragraph for a block of several.
            let alone = owners.iter().filter(|o| *o == owner).count() == 1;
            let height = match set.filter(|_| alone) {
                Some((_, top, foot)) => foot - top,
                None => height,
            };
            let line = match (exact, set) {
                (true, _) => *top,
                // Clear of what opens its block, as where the text starts.
                (_, Some((_, line, _))) if boxes(owner).iter().any(|(_, f)| *top > f.y) => {
                    line.max(*top - self.blank(*owner))
                }
                (_, Some((_, line, _))) => line,
                _ => top + self.half_leading(owner, page, *top),
            };
            let Some(at) = reached else {
                reached = Some(line + height);
                continue;
            };
            let (_, _, before_top, _) = runs[k - 1];
            if laid_within(&laid, page, before_top, *top) > TEXT_SLACK && line > at {
                out[*i] = Some((page, at, line, before_top));
                reached = Some(line + height);
            } else {
                reached = Some(at + space.unwrap_or(0) + height);
            }
        }
        out
    }

    /// Where each body paragraph starts in Folio's layout of the slide, in
    /// EMU down its text, and how tall the text is, from the boxes of the
    /// blocks the paragraphs are the content of: on each page, from the
    /// top of the first of them to the foot of the last, less what lies
    /// between but leaves the body (`elsewhere`: a picture in a figure
    /// whose caption is a paragraph, a display formula in a block), the
    /// pages one after another. Also the width layout set the text at, the
    /// widest of the blocks. A paragraph whose block has no box starts
    /// where the one before it does.
    fn measure(&self, owners: &[Location], elsewhere: &[Location]) -> (Vec<i64>, i64, i64) {
        let boxes = |l: &Location| self.extents.get(l).map_or(&[][..], |e| e.as_slice());
        // Each page's stretch of text.
        let mut stretches: BTreeMap<usize, (i64, i64)> = BTreeMap::new();
        let mut width = 0;
        for (page, frame) in owners.iter().flat_map(boxes) {
            width = width.max(frame.width);
            let stretch = stretches
                .entry(*page)
                .or_insert((frame.y, frame.y + frame.height));
            stretch.0 = stretch.0.min(frame.y);
            stretch.1 = stretch.1.max(frame.y + frame.height);
        }
        // What leaves the body, within each page's stretch, merged.
        let mut away: BTreeMap<usize, Vec<(i64, i64)>> = BTreeMap::new();
        // A block whose paragraphs are the body's stays, though a part of
        // it leaves (a component's table, a block's display formula).
        // What stands between two paragraphs, which the second keeps room
        // for, stays too ([`Self::gaps`]).
        // Its line may start above what stands there ([`Self::blank`]).
        let gaps: Vec<(usize, i64, i64, i64)> = match self.keep_room {
            true => (self.gaps(owners, elsewhere).into_iter().zip(owners))
                .filter_map(|(gap, owner)| {
                    let (page, from, to, start) = gap?;
                    Some((page, from, to + self.blank(*owner), start))
                })
                .collect(),
            false => Vec::new(),
        };
        let kept = |page: usize, frame: &Frame| {
            gaps.iter().any(|(p, _, to, start)| {
                *p == page && frame.y >= *start && frame.y + frame.height <= to + TEXT_SLACK
            })
        };
        let elsewhere = elsewhere.iter().filter(|l| !owners.contains(l));
        for (page, frame) in elsewhere.flat_map(boxes) {
            if kept(*page, frame) {
                continue;
            }
            if let Some((top, bottom)) = stretches.get(page) {
                let cut = (frame.y.max(*top), (frame.y + frame.height).min(*bottom));
                if cut.1 > cut.0 {
                    away.entry(*page).or_default().push(cut);
                }
            }
        }
        for cuts in away.values_mut() {
            cuts.sort_unstable();
            let mut merged: Vec<(i64, i64)> = Vec::with_capacity(cuts.len());
            for (top, bottom) in cuts.drain(..) {
                match merged.last_mut() {
                    Some(last) if top <= last.1 => last.1 = last.1.max(bottom),
                    _ => merged.push((top, bottom)),
                }
            }
            *cuts = merged;
        }
        // A place on a page as a distance down the text.
        let taken_above = |page: usize, y: i64| -> i64 {
            away.get(&page).map_or(0, |cuts| {
                cuts.iter()
                    .map(|(top, bottom)| (y.min(*bottom) - top).max(0))
                    .sum()
            })
        };
        let mut base = BTreeMap::new();
        let mut total = 0;
        for (page, (top, bottom)) in &stretches {
            base.insert(*page, total);
            total += bottom - top - taken_above(*page, *bottom);
        }
        let down = |page: usize, y: i64| -> i64 {
            let (top, _) = stretches[&page];
            base[&page] + (y - top) - taken_above(page, y)
        };
        let mut starts = Vec::with_capacity(owners.len());
        let mut last = 0;
        for owner in owners {
            if let Some((page, frame)) = boxes(owner).first() {
                last = last.max(down(*page, frame.y));
            }
            starts.push(last);
        }
        (starts, total, width)
    }
}

/// Where text stands in its shape, for the `align-content` of the slide,
/// block or cell it is the content of (D-1634-2).
fn anchor(align: AlignContent) -> Option<folio_ooxml::deck::Anchor> {
    use folio_ooxml::deck::Anchor;
    match align {
        AlignContent::Start => None,
        AlignContent::Center => Some(Anchor::Middle),
        AlignContent::End => Some(Anchor::Bottom),
    }
}

/// Where a slide's body starts relative to where Folio's layout sets its
/// text ([`body_at_text`]).
#[derive(Debug, Clone, Copy, PartialEq)]
enum Lift {
    /// Nothing is placed beside the text: the body keeps its frame.
    Nothing,
    /// The text starts where the placeholder does: the body keeps its
    /// frame, whose first line is where layout sets it.
    There,
    /// Where layout sets the text, in this frame.
    At(Frame),
}

impl Lift {
    /// The frame of a step's text whose lift this is, where a step of the
    /// slide is lifted to `lowest`: its own where every step has its own
    /// layout (`stepped`).
    fn frame(self, stepped: bool, lowest: Frame) -> Option<Frame> {
        match (stepped, self) {
            (true, Self::At(own)) => Some(own),
            (true, Self::Nothing | Self::There) => None,
            _ => Some(lowest),
        }
    }
}

/// The lowest frame a step's text is lifted to, if one is.
fn lowest(lifts: &[Lift]) -> Option<Frame> {
    let mut lowest: Option<Frame> = None;
    for lift in lifts {
        if let Lift::At(at) = lift
            && lowest.is_none_or(|l| at.y > l.y)
        {
            lowest = Some(*at);
        }
    }
    lowest
}

/// The least height, inside its insets, of the frame of a text that is set
/// where layout sets it with nothing above it: 8pt, a small line, in EMU.
const LEAST_ROOM: i64 = 101_600;
/// The height below which the frame of a text under a shape reaches past the
/// placeholder's foot to where layout ends the text, where that is lower: half
/// an inch.
const LOW_ROOM: i64 = 457_200;

/// A text of a step's slide, its body or an area's, and where layout sets
/// it and what is beside it.
struct Seat<'a> {
    /// The block each of its paragraphs is the content of.
    owners: &'a [Location],
    /// What layout places beside it, not in a placeholder.
    laid: &'a [Location],
    /// All that leaves it.
    elsewhere: &'a [Location],
    /// Whether shapes stand on its lines, or behind them.
    lined: bool,
    /// Where its blocks start and end across the slide on any step.
    sides: Option<(i64, i64)>,
    /// Where it stands in its area.
    align: AlignContent,
    /// How far down layout moves it to align it, if it does, and whether
    /// PowerPoint's own anchor would not set it there on every step.
    moved: Option<(i64, bool)>,
    /// Whether text with nothing beside it stands where layout sets it too
    /// (D-1969-1), not where its placeholder starts, as on a template and
    /// beside a picture in its placeholder.
    alone: bool,
}

impl Seat<'_> {
    /// Anchors the text and gives its paragraphs the room of what layout
    /// sets between them; where it starts relative to `frame`.
    fn set(
        &self,
        text: &mut TextBody,
        frame: Frame,
        measured: Measured<'_>,
        scale: (f64, f64),
    ) -> Lift {
        let owners = self.owners;
        // The paragraphs whose lines are set exactly where shapes stand on
        // them: not where a formula may make a line taller, which an exact
        // spacing would not let it be.
        let exact: Vec<bool> = text
            .paragraphs
            .iter()
            .map(|p| self.lined && p.math.is_empty())
            .collect();
        let measured = Measured {
            exact: &exact,
            // Where its blocks are not known, its lines keep PowerPoint's
            // spacing.
            natural: measured.natural || text.paragraphs.len() != owners.len(),
            ..measured
        };
        let lift = body_at_text(
            frame,
            owners,
            (self.laid, self.lined.then_some(self.sides)),
            measured,
            scale,
            // Text that PowerPoint's own anchor aligns keeps its placeholder.
            match self.moved {
                None => (0, self.alone),
                Some(moved) => moved,
            },
        );
        // Text in columns spans its column set, which PowerPoint divides.
        let stands = match lift {
            Lift::At(at) => Some(at),
            Lift::There => Some(frame),
            Lift::Nothing => None,
        };
        let lift = match (stands, text.columns) {
            (Some(at), Some(columns)) if self.lined => {
                let (left, width) = measured
                    .column_set(owners, columns, scale)
                    .map_or((at.x, at.width), |(left, width)| {
                        (left - INSET_X, width + 2 * INSET_X)
                    });
                let at = Frame {
                    x: left,
                    width,
                    ..at
                };
                match starts_alike(at, frame) {
                    true => Lift::There,
                    false => Lift::At(at),
                }
            }
            _ => lift,
        };
        // Text alone in its area stands in its placeholder as PowerPoint's
        // own anchor sets it, and follows edits; text beside what layout
        // places stands where layout sets it.
        if let Some((_, uneven)) = self.moved {
            text.anchor = match uneven {
                true => Some(folio_ooxml::deck::Anchor::Top),
                false => anchor(self.align),
            };
        }
        // The room of what layout sets between two of its paragraphs, such
        // as a display formula or a drawing, before the second (D-1432-1).
        if text.paragraphs.len() != owners.len() {
            return lift;
        }
        // Its lines as far apart as layout's (D-1960-1).
        for (paragraph, owner) in text.paragraphs.iter_mut().zip(owners) {
            paragraph.line_percent = measured.line_percent(*owner);
        }
        // The space layout keeps above each block, and none between the
        // paragraphs of one.
        if let Some(spaces) = measured.spaces {
            for (i, (paragraph, owner)) in text.paragraphs.iter_mut().zip(owners).enumerate() {
                paragraph.own_space = match owners[..i].contains(owner) {
                    // A trailer below its element, which keeps its own.
                    _ if paragraph.own_space.is_some() => paragraph
                        .own_space
                        .map(|space| (f64::from(space) * scale.1).round() as u32),
                    true => Some(0),
                    false => spaces.get(owner).map(|space| rounded_space(*space, scale)),
                };
            }
        }
        // Text in a box drawn behind it stands inside the box.
        if self.lined {
            let across = match lift {
                Lift::At(at) => at,
                _ => frame,
            };
            let (left, right) = (across.x + INSET_X, across.x + across.width - INSET_X);
            let x = |v: i64| (v as f64 * scale.0).round() as i64;
            let past = |inset: i64| if inset > TEXT_SLACK { inset } else { 0 };
            // The column a box is in, whose sides PowerPoint measures from.
            let columns = text.columns.map(|c| {
                let count = i64::from(c.count.max(1));
                let width = (right - left - c.space * (count - 1)) / count;
                (width, (width + c.space).max(1), count)
            });
            let column = |at: i64| match columns {
                Some((width, step, count)) => {
                    let n = ((at - left + TEXT_SLACK) / step).clamp(0, count - 1);
                    (left + n * step, left + n * step + width)
                }
                None => (left, right),
            };
            for (paragraph, owner) in text.paragraphs.iter_mut().zip(owners) {
                let Some(around) = measured.boxed_in.get(owner) else {
                    continue;
                };
                let Some((_, f)) = measured.extents.get(around).and_then(|e| e.first()) else {
                    continue;
                };
                let (left, right) = column(x(f.x));
                let end = match measured.fitted.contains(around) && paragraph.align.is_none() {
                    true => 0,
                    false => right - x(f.x + f.width),
                };
                paragraph.inset = (past(x(f.x) - left), past(end));
            }
        }
        for (paragraph, gap) in text
            .paragraphs
            .iter_mut()
            .zip(measured.gaps(owners, self.elsewhere))
        {
            if let Some((_, from, to, _)) = gap {
                paragraph.space_before = Some(space_points(to - from, scale));
            }
        }
        // Where shapes stand on the text's lines, its lines as far apart as
        // layout sets them, and each block's text as far below the one
        // before as takes them to layout's baselines.
        if self.lined {
            let spaces = block_spaces(owners, measured);
            for ((paragraph, space), owner) in text.paragraphs.iter_mut().zip(spaces).zip(owners) {
                // Without exact lines, the room of what stands between is
                // reckoned as on any slide, above.
                if let Some((space, on_lines)) = space
                    && (on_lines || paragraph.space_before.is_none())
                {
                    paragraph.space_before = Some(space_points(space, scale));
                }
                if paragraph.math.is_empty() {
                    paragraph.line_spacing = measured.line_spacing(*owner);
                }
            }
        }
        lift
    }
}

/// How far below the top of a block what is laid out there may start and
/// still open it, such as a figure's padding above its picture: 12pt, in
/// EMU.
const OPENS: i64 = 152_400;

/// How far the top of the text may stand from the placeholder's and leave
/// the placeholder where its layout puts it: 1pt, in EMU.
const TEXT_SLACK: i64 = 12_700;

/// The height of what is laid out within a stretch of a page, what overlaps
/// counted once.
fn laid_within(laid: &[(Location, usize, Frame)], page: usize, from: i64, to: i64) -> i64 {
    let mut cuts: Vec<(i64, i64)> = laid
        .iter()
        .filter(|(_, p, _)| *p == page)
        .map(|(_, _, f)| (f.y.max(from), (f.y + f.height).min(to)))
        .filter(|(a, b)| b > a)
        .collect();
    cuts.sort_unstable();
    let mut height = 0;
    let mut reached = i64::MIN;
    for (a, b) in cuts {
        let a = a.max(reached);
        if b > a {
            height += b - a;
            reached = b;
        }
    }
    height
}

/// The left edge and the width of the text of a slide whose lines shapes stand
/// on, across the slide, where layout says.
type Sides = Option<(i64, i64)>;

/// Where a slide's body starts on a slide where content is placed where
/// Folio's layout puts it (D-92-2): at the top of its text there, so that
/// the text and what is placed beside it stand as on the PDF slide, and
/// never above the foot of the pictures, tables and drawings layout sets
/// above all its text, beside the body (D-907-1, D-1432-1). Its frame runs
/// from there to the placeholder's foot, however little that leaves, as the
/// text is fitted to it by `slide-overflow` (#2082). Text that layout sets on
/// a later page than what stands above it starts below that. `Nothing` where
/// no such content is on the slide; `There` where the text starts where the
/// placeholder does.
/// `laid` are the slide's free items, placed where layout puts them.
/// `sides` is there where shapes stand on the text's own lines, as inline
/// boxes do (SPEC §7.2), or behind them, which the text must then start
/// where layout starts it to meet: where layout sets the text across the
/// slide.
/// `moved` is how far down layout moved it on a slide whose content it aligns
/// (`align-content`), whose frame is then as tall as before the move, as far
/// as the slide's body can be, and `alone` whether text with nothing beside it
/// is placed too.
fn body_at_text(
    frame: Frame,
    owners: &[Location],
    (laid, sides): (&[Location], Option<Sides>),
    measured: Measured<'_>,
    scale: (f64, f64),
    (moved, alone): (i64, bool),
) -> Lift {
    let laid = measured.laid(owners, laid);
    let lined = sides.is_some();
    if laid.is_empty() && !lined && !alone {
        return Lift::Nothing;
    }
    // The top of the text, on the first page it is on: below what is laid
    // out at the top of its block, such as the picture of a figure whose
    // caption is the text.
    let Some((page, top, above, blank)) = measured.start(owners, &laid) else {
        return Lift::Nothing;
    };
    // Layout's positions on the slide, as `boxes` scales them.
    let x = |v: i64| (v as f64 * scale.0).round() as i64;
    let y = |v: i64| (v as f64 * scale.1).round() as i64;
    let above_text = laid.iter().filter(|(_, p, f)| {
        (*p < page || (*p == page && f.y + f.height <= top))
            && x(f.x) < frame.x + frame.width
            && x(f.x + f.width) > frame.x
    });
    // On a page after what stands above it, which PowerPoint's one slide
    // does not have.
    let later = above_text.clone().any(|(_, p, _)| *p < page);
    // What breaks across pages is drawn where it starts.
    let drawn = |(l, _, f): &(Location, usize, Frame)| match later {
        true => laid.iter().find(|(of, ..)| of == l).map_or(*f, |l| l.2),
        false => *f,
    };
    let foot = above_text.map(drawn).map(|f| y(f.y + f.height)).max();
    // Its first line is below half its leading, which PowerPoint leaves out
    // but where the lines have layout's spacing.
    let top = top + above;
    // The placeholder's text starts its inset below its top. What is above
    // the text in its line may overlap what stands above, its inset too.
    let over = if blank > 0 { y(blank) + INSET_Y } else { 0 };
    let at = match foot {
        Some(foot) if later => foot,
        Some(foot) => (foot - over).max(y(top) - INSET_Y),
        None => y(top) - INSET_Y,
    };
    // Where shapes stand on the text's lines, across the page too, as wide
    // as layout sets the text, its inset either side.
    let (left, width) = match sides.flatten() {
        Some((l, r)) => {
            // Text in a box as wide as it may run on, to the frame's end.
            let r = r.min((frame.x + frame.width - INSET_X).max(l));
            (l - INSET_X, r - l + 2 * INSET_X)
        }
        None => (frame.x, frame.width),
    };
    let end = frame.y + frame.height + moved;
    let stands = Frame {
        x: left,
        y: at,
        width,
        height: end - at,
    };
    if starts_alike(stands, frame) {
        return Lift::There;
    }
    let inside = stands.height - 2 * INSET_Y;
    if foot.is_none_or(|foot| foot <= frame.y) {
        return match inside > LEAST_ROOM {
            true => Lift::At(stands),
            // Too little room below where layout sets the text, though
            // nothing above it pushes it there: the placeholder's frame.
            false => Lift::Nothing,
        };
    }
    if inside > LOW_ROOM {
        return Lift::At(stands);
    }
    // Near the placeholder's foot, or past that of a template's, which may
    // end higher than layout's: down to where layout ends the text. A last line
    // that fits there keeps its size: PowerPoint counts the whole leading
    // above it, and `slide-fit-margin` takes less than an inset's height.
    let ends = owners
        .iter()
        .filter_map(|owner| measured.extents.get(owner))
        .flatten()
        .filter(|(p, _)| *p == page && !later)
        .map(|(_, f)| y(f.y + f.height + above.max(0)) + 2 * INSET_Y)
        .max();
    let height = ends.map_or(stands.height, |ends| stands.height.max(ends - at));
    Lift::At(Frame {
        height: height.max(2 * INSET_Y),
        ..stands
    })
}

/// For each body paragraph that starts a block after another on the same
/// page, how far below the end of the text before PowerPoint must start it
/// for its lines to stand where layout sets them ([`Measured::on_lines`]),
/// in EMU; `None` for the first and for a later paragraph of a block.
/// Where a paragraph's spacing is not `exact`, its box stands for it.
/// With each, whether both texts' lines are set exactly.
fn block_spaces(owners: &[Location], measured: Measured<'_>) -> Vec<Option<(i64, bool)>> {
    let on_lines = |i: usize| {
        let alone = owners.iter().filter(|o| **o == owners[i]).count() == 1;
        (alone && measured.is_exact(i))
            .then(|| measured.on_lines(owners[i]))
            .flatten()
    };
    let boxed = |i: usize| measured.extents.get(&owners[i]);
    // The half leading that PowerPoint leaves out above and below lines in
    // its own spacing.
    let half = |i: usize| match measured.is_exact(i) {
        true => 0,
        false => measured.leadings.get(&owners[i]).map_or(0, |l| l / 2),
    };
    // How much deeper than layout's its last line is there.
    let deeper = |i: usize| match measured.is_exact(i) {
        true => 0,
        false => (measured.line_sets.get(&owners[i])).map_or(0, LineSet::deeper),
    };
    (0..owners.len())
        .map(|i| {
            let before = i.checked_sub(1).filter(|b| owners[*b] != owners[i])?;
            let own = on_lines(i);
            let (page, top) = match own {
                Some((page, top, _)) => (page, top),
                None => {
                    let (page, f) = boxed(i)?.first()?;
                    let line = measured.on_first_line(owners[i]);
                    let line = line.filter(|(p, ..)| p == page);
                    // Above the box already, at the top of a one-column set.
                    let above = match measured.extents.unled.contains(&owners[i]) {
                        true => 0,
                        false => half(i),
                    };
                    (*page, line.map_or(f.y + above, |(_, top, _)| top))
                }
            };
            let above = on_lines(before).filter(|(p, ..)| *p == page);
            let foot = match above {
                Some((.., foot)) => foot,
                None => {
                    // Below the box already, at the foot of a set.
                    let below = match measured.extents.unled_below.contains(&owners[before]) {
                        true => 0,
                        false => half(before),
                    };
                    boxed(before)?
                        .iter()
                        .filter(|(p, _)| *p == page)
                        .map(|(_, f)| f.y + f.height - below + deeper(before))
                        .max()?
                }
            };
            Some(((top - foot).max(0), own.is_some() && above.is_some()))
        })
        .collect()
}

/// Sets the list items of a text whose lines shapes stand on where layout
/// sets them, its text starting `left` EMU from the slide's left: each
/// marker and what follows it where layout has them, and the lines after
/// under the one or the other, as the marker hangs or stands in the line,
/// rather than at the indents of the slide master's levels, which are
/// PowerPoint's own (#1728). `width` is how wide the text is inside its
/// box, whose columns, if it has them, PowerPoint indents items in.
fn hang_items(
    text: &mut TextBody,
    owners: &[Location],
    (left, width): (i64, i64),
    measured: Measured<'_>,
    scale: (f64, f64),
) {
    if text.paragraphs.len() != owners.len() {
        return;
    }
    // From one column's left to the next's.
    let step = text.columns.map(|c| {
        let count = i64::from(c.count.max(1));
        (width - c.space * (count - 1)) / count + c.space
    });
    for (i, (paragraph, owner)) in text.paragraphs.iter_mut().zip(owners).enumerate() {
        let Some((_, frame)) = measured.extents.get(owner).and_then(|e| e.first()) else {
            continue;
        };
        let x = |v: i64| (v as f64 * scale.0).round() as i64 - left;
        // Where its column starts.
        let column = match step.filter(|step| *step > 0) {
            Some(step) => (x(frame.x).max(0) + TEXT_SLACK) / step * step,
            None => 0,
        };
        // From the box it stands in, whose side it is as far in from too.
        let inside = paragraph.inset.0.max(0);
        let x = |v: i64| x(v) - column - inside;
        let first = !owners[..i].contains(owner);
        let marker = measured.extents.first_lines.get(owner);
        let marker = marker.and_then(|line| line.marker).filter(|_| first);
        if let Some((start, after)) = marker {
            // The left side of a box that starts the words is the spacing
            // of a zero-width space before them.
            let side = paragraph.runs.first().filter(|r| r.text == "\u{200B}");
            let side = side.and_then(|r| r.style.spacing).unwrap_or(0);
            let after = x(after) - i64::from(side) * folio_ooxml::content::EMU_PER_PT / 100;
            let (start, after) = (x(start).max(0), after.max(0));
            let gutter = (after - start).max(0);
            paragraph.hang = Some(match paragraph.hang {
                Some(_) => (after, gutter),
                None => (start, -gutter),
            });
        } else if paragraph.level > 0
            && paragraph.bullet == Bullet::None
            && paragraph.hang.is_none()
        {
            // A later paragraph of an item, under its text.
            paragraph.hang = Some((x(frame.x).max(0), 0));
        }
    }
}

/// The stretch across the slide that the text of a text box takes: the
/// boxes of areas side by side reach into each other, their text does not.
fn text_across(frame: Frame) -> Frame {
    Frame {
        x: frame.x + INSET_X,
        width: frame.width - 2 * INSET_X,
        ..frame
    }
}

/// Whether text starts at the same place in two frames and runs as wide.
fn starts_alike(a: Frame, b: Frame) -> bool {
    [(a.x, b.x), (a.y, b.y), (a.width, b.width)]
        .iter()
        .all(|(a, b)| (a - b).abs() <= TEXT_SLACK)
}

/// Whether two frames stand one above the other, not side by side.
fn across(a: Frame, b: Frame) -> bool {
    a.x < b.x + b.width && b.x < a.x + a.width
}

/// The frame of a title that PowerPoint may not set at the top of it, a
/// template's or one its area's rule aligns, on a slide whose body
/// ([`body_at_text`]), or a shape layout sets below the title, starts above
/// the foot of the room of its title placeholder's text: the placeholder's
/// frame, its text's room ending where that starts, so that the title,
/// wherever in it, keeps clear of it as on the PDF slide, and starting higher
/// where it would be thinner than a line or than `least`. Only the inset below
/// its text reaches further, as the boxes of areas one below the other reach
/// into each other (#1903). `None` where the body starts below that room or
/// above the frame's top.
fn title_above(title: Frame, body_top: i64, least: i64) -> Option<Frame> {
    // Never thinner than a line of a large title with its insets: a frame
    // that would be starts higher, as far as the slide's top.
    const THINNEST: i64 = 2 * INSET_Y + 304_800;
    let foot = body_top + INSET_Y;
    (body_top > title.y && foot < title.y + title.height).then(|| {
        let y = title.y.min(foot - least.max(THINNEST)).max(title.y.min(0));
        Frame {
            y,
            height: foot - y,
            ..title
        }
    })
}

/// Whether each paragraph of a text was given layout's spacing of its lines.
fn exact_lines(text: &TextBody) -> Vec<bool> {
    let lines = text.paragraphs.iter();
    lines.map(|p| p.line_spacing.is_some()).collect()
}

/// Whether each paragraph of a slide's texts, its areas' and its body's, keeps room above it for what
/// layout sets there.
fn kept_rooms(slide: &DeckSlide) -> Vec<Vec<bool>> {
    let areas = slide.areas.iter().map(|area| &area.body);
    let kept = |b: &TextBody| {
        b.paragraphs
            .iter()
            .map(|p| p.space_before.is_some())
            .collect()
    };
    areas.chain(&slide.body).map(kept).collect()
}

/// Takes the room of what layout sets before a paragraph off it, on a slide
/// too full for it: its block's space is left, without the leading where its
/// lines have it.
fn drop_room(paragraph: &mut Paragraph) {
    let room = paragraph.space_before.take();
    if let Some((room, own)) = room.zip(paragraph.own_space)
        && paragraph.line_spacing.is_some()
    {
        paragraph.own_space = Some(own.min(room));
    }
}

/// The room text has in a frame, less the share `slide-fit-margin` keeps
/// free.
fn room(frame: Frame, fitting: Fitting) -> i64 {
    ((frame.height - 2 * INSET_Y).max(0) as f64 * (1.0 - fitting.margin)).floor() as i64
}

/// Where each paragraph of a text starts and how tall it is
/// ([`Measured::measure`]) in a frame: text set in a narrower one than
/// layout's takes more lines, in proportion. One `lifted` to where layout
/// sets its first line does without the leading above it.
fn measure_in(
    frame: Frame,
    lifted: bool,
    (owners, elsewhere): (&[Location], &[Location]),
    measured: Measured<'_>,
) -> (Vec<i64>, i64) {
    let width = (frame.width - 2 * INSET_X).max(1);
    let (mut starts, mut total, laid_width) = measured.measure(owners, elsewhere);
    // A line that starts above its text takes that room in any frame.
    let start = measured.start(owners, &measured.laid(owners, elsewhere));
    if let Some((.., above, _)) = start.filter(|(.., above, _)| lifted || *above < 0) {
        starts.iter_mut().for_each(|s| *s = (*s - above).max(0));
        total = (total - above).max(0);
    }
    // So do those of the later blocks, one of which may start a slide.
    for (i, (start, owner)) in starts.iter_mut().zip(owners).enumerate() {
        if i > 0 && !measured.is_exact(i) && !owners[..i].contains(owner) {
            *start = (*start - measured.blank(*owner)).max(0);
        }
    }
    if laid_width > width {
        let ratio = laid_width as f64 / width as f64;
        let widen = |h: i64| (h as f64 * ratio).ceil() as i64;
        starts.iter_mut().for_each(|s| *s = widen(*s));
        total = widen(total);
    }
    (starts, total)
}

/// A text that is to shrink to the room it has ([`Measured::shrunk_to`]).
struct TooTall<'a> {
    text: &'a TextBody,
    owners: &'a [Location],
    /// Whether it starts where layout sets it.
    lifted: bool,
    /// How tall it is, in EMU.
    needed: i64,
}

impl TooTall<'_> {
    /// What its paragraphs keep between them for what layout sets there
    /// (D-1432-1), which does not shrink.
    fn kept(&self) -> i64 {
        let spaces = self.text.paragraphs.iter().filter_map(|p| p.space_before);
        let kept: i64 = spaces.map(|space| i64::from(space) * 127).sum();
        kept.min(self.needed)
    }
}

/// Fits the text of an area, `texts` by step and place among the step's
/// areas, to its frame (SPEC §11.3): shrunk by one scale on every step, as
/// a body is, but never split, as its slide's other areas would be too.
/// `there` where the text starts where layout sets it though in the area's
/// own frame.
fn fit_area(
    db: &dyn Db,
    steps: &mut [(DeckSlide, Vec<Location>, Vec<Location>)],
    parts: &[Vec<Part>],
    texts: &[(usize, usize)],
    (fitting, lines, there): (Fitting, bool, bool),
    span: Span,
    measured: Measured<'_>,
) {
    let texts_of = texts.iter().map(|&(at, n)| &steps[at].0.areas[n].body);
    let percent = most_percent(texts_of.map(percent_of));
    let mut ratio = 1.0_f64;
    let mut keeps = false;
    for &(at, n) in texts {
        let (text, part) = (&steps[at].0.areas[n], &parts[at][n]);
        let exact = exact_lines(&text.body);
        let measured = Measured {
            exact: &exact,
            ..measured
        };
        let of = (&part.owners[..], &part.elsewhere[..]);
        let (_, needed) = measure_in(text.frame, text.moved || there, of, measured);
        let known = measured.tall(&text.body, &part.owners, (WHOLE, percent));
        let needed = needs(known.map(|(_, tall)| tall), needed, text.frame);
        let one = TooTall {
            text: &text.body,
            owners: &part.owners,
            lifted: text.moved,
            needed,
        };
        let kept = one.kept();
        let available = room(text.frame, fitting);
        let whole = (text.frame.height - 2 * INSET_Y).max(0);
        if needed > available && !(lines && needed <= whole) {
            keeps |= kept > 0;
            let scale = shrink_scale(available - kept, needed - kept);
            ratio = ratio.min(measured.shrunk_to(&[one], available, scale, percent));
        }
    }
    if ratio >= 1.0 {
        return;
    }
    // An area too full even so keeps no room between its paragraphs, as a
    // body does not ([`fit`]).
    let least = (MIN_AUTO_SCALE * 100_000.0) as u32;
    let mut shrunk = shrinking(ratio, percent);
    if keeps && (shrunk.font_scale < least || fitting.overflow == Overflow::Error) {
        for &(at, n) in texts {
            for paragraph in &mut steps[at].0.areas[n].body.paragraphs {
                drop_room(paragraph);
            }
        }
        let measured = Measured {
            keep_room: false,
            ..measured
        };
        return fit_area(
            db,
            steps,
            parts,
            texts,
            (fitting, lines, there),
            span,
            measured,
        );
    }
    let name = texts
        .first()
        .map(|&(at, n)| steps[at].0.areas[n].name.clone())
        .unwrap_or_default();
    if fitting.overflow == Overflow::Error {
        diag::report(
            db,
            Diagnostic::error(
                span,
                eco_format!("the text of this slide's area `{name}` does not fit it"),
            )
            .with_hint("shorten it, or set `slide-overflow: shrink` on the slide (SPEC §11.3)")
            .with_code("pptx-slide-overflow"),
        );
        return;
    }
    shrunk.font_scale = shrunk.font_scale.max(least);
    if f64::from(shrunk.font_scale) / 100_000.0 < WARN_SCALE {
        diag::report(
            db,
            Diagnostic::warning(
                span,
                eco_format!(
                    "the text of this slide's area `{name}` is shrunk to {}% of its size to fit \
                     it in PowerPoint",
                    shrunk.font_scale / 1_000,
                ),
            )
            .with_hint("shorten it, or make the area taller in its `slide-layout`")
            .with_code("pptx-slide-shrunk"),
        );
    }
    for &(at, n) in texts {
        let text = &mut steps[at].0.areas[n];
        if text.moved {
            let sinks = measured.sinks(&text.body, &parts[at][n].owners, shrunk);
            text.frame = lowered(text.frame, sinks);
        }
        shrink_text(&mut text.body, shrunk, percent);
    }
}

/// The frames that the later parts of a slide `split` divides keep, where
/// not their placeholders': on a slide set by areas, its title's in another
/// area, and its body's below a title in the same area.
#[derive(Debug, Clone, Copy, Default)]
struct Kept {
    title: Option<Frame>,
    body: Option<Frame>,
    /// Whether ruled lines stand where layout sets its text, which keeps
    /// its places as long as it fits the whole placeholder.
    lines: bool,
    /// Whether its text starts where layout sets it though the body keeps
    /// its placeholder's frame ([`Lift::There`]).
    there: bool,
}

/// Fits a slide's body text to its placeholder (SPEC §11.3) and adds its
/// slides, one per step, or the slides they are split into, to `out`: the
/// text as Folio lays it out, at the width of the placeholder, against the
/// placeholder's height less `slide-fit-margin`. The steps of a slide are
/// fitted as their tallest is: they shrink by one scale and split at the
/// same blocks, each part a slide per step, so that the steps still build
/// one slide up. The text of a slide laid out for a scale (`laid_for`), its
/// spaces with it, takes that one ([`tall`]). Gives the blocks that later
/// parts of a split slide hold.
#[allow(clippy::too_many_arguments)]
fn fit(
    db: &dyn Db,
    steps: Vec<(DeckSlide, Vec<Location>, Vec<Location>)>,
    [frame, rest]: [Frame; 2],
    kept_frames: Kept,
    (fitting, laid_for): (Fitting, Option<tall::LaidFor>),
    span: Span,
    measured: Measured<'_>,
    out: &mut Vec<DeckSlide>,
) -> HashSet<Location> {
    if let Some(tall::LaidFor::Shrunk(shrunk)) = laid_for {
        report_shrunk(db, shrunk, span);
        for (mut slide, ..) in steps {
            if let Some(body) = &mut slide.body {
                body.shrink = Some(shrunk);
            }
            out.push(slide);
        }
        return HashSet::new();
    }
    let room = |f: Frame| room(f, fitting);
    let available = room(frame);
    let bodies = steps.iter().filter_map(|(slide, ..)| slide.body.as_ref());
    let percent = most_percent(bodies.map(percent_of));
    // Each step's paragraphs' starts and its text's height.
    let measures: Vec<Option<(Vec<i64>, i64)>> = steps
        .iter()
        .map(|(slide, owners, elsewhere)| {
            let body = slide.body.as_ref()?;
            if owners.len() != body.paragraphs.len() {
                return None;
            }
            let lifted = slide.body_frame.is_some() || kept_frames.there;
            let known = measured.tall(body, owners, (WHOLE, percent));
            let known = known.filter(|_| laid_for.is_none());
            let exact = exact_lines(body);
            let measured = Measured {
                exact: &exact,
                ..measured
            };
            let (starts, needed) = measure_in(frame, lifted, (owners, elsewhere), measured);
            Some(match known {
                Some((starts, tall)) if needs(Some(tall), needed, frame) == tall => (starts, tall),
                _ => (starts, needed),
            })
        })
        .collect();
    if laid_for == Some(tall::LaidFor::Parts) {
        return split_around(
            steps,
            measures,
            [frame, rest],
            kept_frames,
            fitting,
            measured,
            out,
        );
    }
    let needed = |i: usize| measures[i].as_ref().map_or(0, |m| m.1);
    let Some(tallest) = (0..steps.len()).max_by_key(|&i| (needed(i), usize::MAX - i)) else {
        return HashSet::new();
    };
    let most = needed(tallest);
    let whole = (frame.height - 2 * INSET_Y).max(0);
    if most <= available || (kept_frames.lines && most <= whole) {
        out.extend(steps.into_iter().map(|(slide, ..)| slide));
        return HashSet::new();
    }
    // The room the tallest step keeps between its paragraphs for what
    // layout sets there (D-1432-1), which no shrinking of its text makes
    // smaller.
    // That is the room its paragraphs keep before them, as each step's
    // own layout set it: the most any step keeps.
    let kept = steps
        .iter()
        .map(|(slide, ..)| {
            slide
                .body
                .iter()
                .flat_map(|b| &b.paragraphs)
                .filter_map(|p| p.space_before)
                .map(|space| i64::from(space) * 127)
                .sum::<i64>()
        })
        .max()
        .unwrap_or(0)
        .min(most);
    let ratio = shrink_scale(available - kept, most - kept);
    let texts: Vec<TooTall<'_>> = steps
        .iter()
        .enumerate()
        .filter_map(|(i, (slide, owners, _))| {
            Some(TooTall {
                text: slide.body.as_ref()?,
                owners,
                lifted: slide.body_frame.is_some(),
                needed: needed(i),
            })
        })
        .collect();
    let ratio = measured.shrunk_to(&texts, available, ratio, percent);
    let shrunk = shrinking(ratio, percent);
    let shrinks = fitting.shrinks_to(ratio, percent).is_some();
    // A slide too full for its text and what layout sets between its
    // paragraphs even with its text shrunk, as its PDF slide overflows
    // too, keeps no room for them rather than split around them: its text
    // is fitted as before (D-1432-1).
    if kept > 0 && (!shrinks || kept >= available || ratio < MIN_SCALE) {
        let mut steps = steps;
        for (slide, ..) in &mut steps {
            for paragraph in slide.body.iter_mut().flat_map(|b| &mut b.paragraphs) {
                drop_room(paragraph);
            }
        }
        let measured = Measured {
            keep_room: false,
            ..measured
        };
        return fit(
            db,
            steps,
            [frame, rest],
            kept_frames,
            (fitting, None),
            span,
            measured,
            out,
        );
    }
    if fitting.overflow == Overflow::Error {
        diag::report(
            db,
            Diagnostic::error(
                span,
                eco_format!(
                    "the text of this slide does not fit its placeholder: it needs {}% of \
                     the room the placeholder leaves",
                    most.saturating_mul(100) / available.max(1),
                ),
            )
            .with_hint(
                "shorten the slide, or set `slide-overflow: shrink` or `split` on it (SPEC \
                 §11.3)",
            )
            .with_code("pptx-slide-overflow"),
        );
        out.extend(steps.into_iter().map(|(slide, ..)| slide));
    } else if shrinks {
        report_shrunk(db, shrunk, span);
        for (mut slide, owners, _) in steps {
            if let Some(body) = &mut slide.body {
                let sinks = measured.sinks(body, &owners, shrunk);
                slide.body_frame = slide.body_frame.map(|frame| lowered(frame, sinks));
                shrink_text(body, shrunk, percent);
            }
            out.push(slide);
        }
    } else {
        // Parts after the first have the layout's frame, not the first's,
        // which starts below its pictures.
        return split(
            steps,
            &measures,
            tallest,
            [available, room(rest)],
            kept_frames,
            (measured, None),
            out,
        );
    }
    HashSet::new()
}

/// Warns of text shrunk so far that it is hard to read (D-93-1).
fn report_shrunk(db: &dyn Db, shrunk: Shrink, span: Span) {
    if f64::from(shrunk.font_scale) / 100_000.0 >= WARN_SCALE {
        return;
    }
    diag::report(
        db,
        Diagnostic::warning(
            span,
            eco_format!(
                "the text of this slide is shrunk to {}% of its size to fit its placeholder in \
                 PowerPoint",
                shrunk.font_scale / 1_000,
            ),
        )
        .with_hint(
            "shorten the slide, or set `slide-overflow: split` on it to split it into slides at \
             their size (SPEC §11.3)",
        )
        .with_code("pptx-slide-shrunk"),
    );
}

/// Splits the slides of a slide's steps whose body is too long into parts
/// that each hold what fits, between blocks, as the tallest step fits
/// (`measures`: where each step's paragraphs start and how tall its text
/// is): each part a slide per step, with the slide's title and notes, the
/// first part with its pictures and shapes. A block taller than the
/// placeholder is a part of its own, shrunk to fit. Gives the blocks of the
/// parts after the first.
fn split(
    steps: Vec<(DeckSlide, Vec<Location>, Vec<Location>)>,
    measures: &[Option<(Vec<i64>, i64)>],
    tallest: usize,
    [first_room, rest_room]: [i64; 2],
    kept: Kept,
    (measured, around): (Measured<'_>, Option<Around<'_>>),
    out: &mut Vec<DeckSlide>,
) -> HashSet<Location> {
    let bodies = steps.iter().filter_map(|(slide, ..)| slide.body.as_ref());
    let percent = most_percent(bodies.map(percent_of));
    let (starts, total) = measures[tallest].clone().unwrap_or_default();
    // The part each block of the tallest step is in: a new part starts at
    // a block, not at a later paragraph of one, when what the current part
    // holds and the paragraph would not fit.
    let reference = &steps[tallest].1;
    let mut part_of: HashMap<Location, usize> = HashMap::new();
    let mut tops = vec![0];
    let mut openers: Vec<Location> = reference.first().copied().into_iter().collect();
    // How much lower than the frame the parts keep, which is the first's, one
    // that `owner` opens starts, for its text to start as high: PowerPoint has
    // more above a larger line, or one further from the next. Pictures between
    // the text have their places from the frame.
    let first_lower = openers.first().map_or(0, |first| measured.lower(*first));
    let keeps = kept.body.is_some() && around.is_none();
    let down = |owner: Location| match keeps {
        true => measured.lower(owner) - first_lower,
        false => 0,
    };
    let room = |k: usize, openers: &[Location]| match (k, openers.get(k)) {
        (0, _) => first_room,
        (_, Some(opener)) => rest_room - down(*opener),
        _ => rest_room,
    };
    for (i, owner) in reference.iter().enumerate() {
        let new_block = !part_of.contains_key(owner);
        // Where the block's run of paragraphs ends.
        let end = (i + 1..reference.len())
            .find(|&j| reference[j] != *owner)
            .map_or(total, |j| starts[j]);
        // What stands above the text takes more than half its room and leaves
        // its first block less than text that is still easy to read needs:
        // the first slide holds no text (#2082).
        if i == 0
            && around.is_none()
            && 2 * first_room < rest_room
            && (first_room as f64) < end as f64 * WARN_SCALE
        {
            tops.push(0);
            openers.push(*owner);
        }
        let top = *tops.last().expect("never empty");
        if new_block && i > 0 && end - top > room(tops.len() - 1, &openers) && starts[i] > top {
            tops.push(starts[i]);
            openers.push(*owner);
        }
        part_of.entry(*owner).or_insert(tops.len() - 1);
    }
    // The blocks only other steps show go in the part where they start in
    // their own step.
    for ((_, owners, _), measure) in steps.iter().zip(measures) {
        let Some((starts, _)) = measure else { continue };
        for (owner, start) in owners.iter().zip(starts) {
            part_of
                .entry(*owner)
                .or_insert_with(|| tops.partition_point(|t| t <= start).max(1) - 1);
        }
    }
    let heights: Vec<i64> = tops
        .iter()
        .enumerate()
        .map(|(k, top)| tops.get(k + 1).copied().unwrap_or(total) - top)
        .collect();
    // Each part's slides, with the blocks of their paragraphs.
    let mut parts: Vec<Vec<(DeckSlide, Vec<Location>)>> =
        (0..tops.len()).map(|_| Vec::new()).collect();
    let around = around.map(|around| {
        let starts = around.starts(&openers, &steps);
        (around, starts)
    });
    for (slide, owners, elsewhere) in steps {
        let DeckSlide {
            layout,
            title,
            body,
            body_frame,
            title_frame,
            areas,
            pictures,
            fills: _,
            shapes,
            behind,
            notes,
            animation: _,
            background,
            master,
            transition,
            motions: _,
            flipbooks: _,
            timelines: _,
            interactive: _,
            advance: _,
            footer,
            furniture,
            furniture_drawings,
            backdrop,
        } = slide;
        // Every step's paragraphs go in the part of their block, never
        // back to an earlier part than the paragraph before.
        let mut bodies: Vec<Vec<Paragraph>> = (0..tops.len()).map(|_| Vec::new()).collect();
        let mut part = 0;
        // The first paragraph of each part.
        let mut firsts: Vec<Option<usize>> = vec![None; tops.len()];
        let columns = body.as_ref().and_then(|b| b.columns);
        let anchor = body.as_ref().and_then(|b| b.anchor);
        let paragraphs = body.map(|b| b.paragraphs).unwrap_or_default();
        for (i, paragraph) in paragraphs.into_iter().enumerate() {
            if let Some(owner) = owners.get(i) {
                part = part_of.get(owner).copied().unwrap_or(part).max(part);
            }
            firsts[part].get_or_insert(i);
            bodies[part].push(paragraph);
        }
        let mut held = match &around {
            Some((around, starts)) => around.parts(&shapes, starts, &firsts, (&owners, &elsewhere)),
            None => vec![PartShapes::default(); tops.len()],
        };
        for (k, mut paragraphs) in bodies.into_iter().enumerate() {
            let mut slide = DeckSlide::new(layout);
            slide.title = title.clone();
            slide.notes = notes.clone();
            slide.background = background;
            slide.master = master;
            slide.footer = footer.clone();
            slide.furniture = furniture.clone();
            slide.furniture_drawings = furniture_drawings.clone();
            slide.backdrop = backdrop.clone();
            if k == 0 {
                slide.transition = transition;
                slide.areas = areas.clone();
                slide.pictures = pictures.clone();
                slide.shapes = match around {
                    Some(_) => std::mem::take(&mut held[k].shapes),
                    None => shapes.clone(),
                };
                slide.behind = behind.clone();
                slide.body_frame = body_frame.filter(|_| !paragraphs.is_empty());
                slide.title_frame = title_frame;
            } else {
                slide.title_frame = kept.title.filter(|_| slide.title.is_some());
                let body = kept.body.filter(|_| !paragraphs.is_empty());
                let down = openers.get(k).map_or(0, |opener| down(*opener));
                slide.body_frame = body.map(|frame| lowered(frame, down));
                slide.shapes = std::mem::take(&mut held[k].shapes);
                slide.body_frame = held[k].body.or(slide.body_frame);
                // The shapes the room is for stay on the first part, or are
                // above the text of their own.
                let without = if around.is_some() {
                    1
                } else {
                    paragraphs.len()
                };
                for paragraph in paragraphs.iter_mut().take(without) {
                    drop_room(paragraph);
                }
            }
            if !paragraphs.is_empty() {
                slide.body = Some(TextBody {
                    anchor,
                    paragraphs,
                    shrink: None,
                    columns,
                    grows: false,
                });
            }
            let count = slide.body.as_ref().map_or(0, |b| b.paragraphs.len());
            let of = firsts[k].and_then(|first| owners.get(first..first + count));
            parts[k].push((slide, of.unwrap_or_default().to_vec()));
        }
    }
    for (k, part) in parts.iter_mut().enumerate() {
        let room = room(k, &openers);
        if heights[k] > room {
            shrink_part(part, (heights[k], room), percent, measured);
        }
    }
    out.extend(parts.into_iter().flatten().map(|(slide, _)| slide));
    part_of.retain(|_, part| *part > 0);
    part_of.into_keys().collect()
}

/// Shrinks the text of a part of a split slide, `needed` tall and a slide per
/// step, to the room `available` for it, by one scale on every step: by the
/// whole sizes PowerPoint sets, as text on one slide is (#2007). In a frame of
/// its own it starts where layout sets it, on every part.
fn shrink_part(
    part: &mut [(DeckSlide, Vec<Location>)],
    (needed, available): (i64, i64),
    percent: u32,
    measured: Measured<'_>,
) {
    let texts: Vec<TooTall<'_>> = part
        .iter()
        .filter_map(|(slide, owners)| {
            Some(TooTall {
                text: slide.body.as_ref()?,
                owners,
                lifted: slide.body_frame.is_some(),
                needed,
            })
        })
        .collect();
    // The room its paragraphs keep between them does not shrink; where that
    // is all there is, nothing holds the text.
    let kept = texts.iter().map(TooTall::kept).max().unwrap_or(0);
    let kept = if kept < available { kept } else { 0 };
    let ratio = shrink_scale(available - kept, needed - kept);
    let ratio = measured.shrunk_to(&texts, available, ratio, percent);
    if ratio >= 1.0 {
        return;
    }
    let shrunk = shrinking(ratio, percent);
    for (slide, owners) in part {
        if let Some(body) = &mut slide.body {
            let sinks = measured.sinks(body, owners, shrunk);
            slide.body_frame = slide.body_frame.map(|frame| lowered(frame, sinks));
            shrink_text(body, shrunk, percent);
        }
    }
}

/// Splits a tall slide set as one page ([`tall::LaidFor::Parts`]) with the
/// pictures between its text, each on the slide of the text it stands in
/// (#1797).
fn split_around(
    steps: Vec<(DeckSlide, Vec<Location>, Vec<Location>)>,
    mut measures: Vec<Option<(Vec<i64>, i64)>>,
    [frame, rest]: [Frame; 2],
    kept: Kept,
    fitting: Fitting,
    measured: Measured<'_>,
    out: &mut Vec<DeckSlide>,
) -> HashSet<Location> {
    // A picture below all the text takes room under it.
    for ((_, owners, elsewhere), measure) in steps.iter().zip(&mut measures) {
        let Some((starts, total)) = measure else {
            continue;
        };
        let last = owners.last().and_then(|o| measured.extents.get(o)?.first());
        let laid = measured.laid(owners, elsewhere);
        let foot = laid.iter().map(|(.., f)| f.y + f.height).max();
        if let (Some((_, last)), Some(foot), Some(start)) = (last, foot, starts.last()) {
            // Which its start leaves out where it is not the first block's.
            let blank = match owners.split_last() {
                Some((owner, before)) if !before.is_empty() && !before.contains(owner) => {
                    measured.blank(*owner)
                }
                _ => 0,
            };
            *total = (*total).max(start + blank + foot - last.y);
        }
    }
    let needed = |i: usize| measures[i].as_ref().map_or(0, |m| m.1);
    let Some(tallest) = (0..steps.len()).max_by_key(|&i| (needed(i), usize::MAX - i)) else {
        return HashSet::new();
    };
    let around = Around {
        measured,
        frame: kept.body.unwrap_or(rest),
        scale: measured.scale,
    };
    let room = |f: Frame| room(f, fitting);
    let rooms = [room(frame), room(rest)];
    split(
        steps,
        &measures,
        tallest,
        rooms,
        kept,
        (measured, Some(around)),
        out,
    )
}

/// Where the pictures between the text of a tall slide stand on the slides
/// it is split into.
#[derive(Clone, Copy)]
struct Around<'a> {
    measured: Measured<'a>,
    /// The frame of the text of the parts after the first.
    frame: Frame,
    /// How many times the size of layout's page the slide is down it.
    scale: f64,
}

/// The pictures of a part of a slide, and the frame of its text where they
/// stand above it.
#[derive(Clone, Default)]
struct PartShapes {
    shapes: Vec<Shape>,
    body: Option<Frame>,
}

impl Around<'_> {
    /// Where the box of a block and its first line start down its slide.
    fn start(&self, owner: Location, owners: &[Location], out: &[Location]) -> Option<(i64, i64)> {
        let y = |v: i64| (v as f64 * self.scale).round() as i64;
        let laid = self.measured.laid(owners, out);
        let (page, f) = self.measured.extents.get(&owner)?.first().copied()?;
        let top = self.measured.text_top(owners, owner, page, f, &laid);
        let line = self.measured.on_first_line(owner);
        let blank = self.measured.blank(owner);
        let line = line.map_or(top, |(_, line, _)| line.max(top - blank));
        Some((y(f.y), y(line)))
    }

    /// The part whose stretch of the slide holds a shape's middle.
    fn part(starts: &[(i64, i64)], shape: &Shape) -> usize {
        let at = native::frame_of(shape);
        let middle = at.y + at.height / 2;
        starts
            .partition_point(|(box_top, _)| *box_top <= middle)
            .max(1)
            - 1
    }

    /// Where each part starts, by the box of the block that opens it, and
    /// where the first of its text and its pictures is on any step, so that
    /// every step sets them alike.
    fn starts(
        &self,
        openers: &[Location],
        steps: &[(DeckSlide, Vec<Location>, Vec<Location>)],
    ) -> Vec<(i64, i64)> {
        let mut starts: Vec<(i64, i64)> = Vec::with_capacity(openers.len());
        for opener in openers {
            let of = steps.iter().find(|(_, owners, _)| owners.contains(opener));
            let start = of.and_then(|(_, owners, out)| self.start(*opener, owners, out));
            starts.push(start.or(starts.last().copied()).unwrap_or_default());
        }
        let mut firsts: Vec<i64> = starts.iter().map(|(_, line)| *line).collect();
        for shape in steps.iter().flat_map(|(slide, ..)| &slide.shapes) {
            if let Some(first) = firsts.get_mut(Self::part(&starts, shape)) {
                *first = (*first).min(native::frame_of(shape).y);
            }
        }
        starts
            .iter()
            .zip(firsts)
            .map(|(s, first)| (s.0, first))
            .collect()
    }

    /// The pictures of each part of a step, whose text starts at the
    /// paragraphs `firsts` of `owners`, as far from its text as layout sets
    /// them.
    fn parts(
        &self,
        shapes: &[Shape],
        starts: &[(i64, i64)],
        firsts: &[Option<usize>],
        (owners, elsewhere): (&[Location], &[Location]),
    ) -> Vec<PartShapes> {
        let mut out = vec![PartShapes::default(); firsts.len()];
        for shape in shapes {
            out[Self::part(starts, shape)].shapes.push(shape.clone());
        }
        for ((part, (_, top)), first) in out.iter_mut().zip(starts).zip(firsts).skip(1) {
            for shape in &mut part.shapes {
                let mut at = native::frame_of(shape);
                at.y += self.frame.y + INSET_Y - top;
                native::set_frame(shape, at);
            }
            let line = first.and_then(|i| self.start(owners[i], owners, elsewhere));
            let down = line.map_or(0, |(_, line)| line - top);
            part.body = (down > 0).then(|| Frame {
                y: self.frame.y + down,
                height: (self.frame.height - down).max(2 * INSET_Y),
                ..self.frame
            });
        }
        out
    }
}

/// The scale text set `needed` tall shrinks by to be `available` tall:
/// the ratio of the heights, which a list of one-line items needs. Text
/// whose lines wrap takes fewer lines when smaller, so it ends a little
/// short of the placeholder's foot, never past it.
fn shrink_scale(available: i64, needed: i64) -> f64 {
    available.max(0) as f64 / needed.max(1) as f64
}

/// How much room a text needs in a frame, of the height PowerPoint is
/// `known` to set it at and that of its boxes in layout: the smaller, as
/// `slide-fit-margin` is for what is not known, unless it is known not to
/// fit the frame.
fn needs(known: Option<i64>, laid: i64, frame: Frame) -> i64 {
    match known {
        Some(known) if known <= frame.height - 2 * INSET_Y => known.min(laid),
        Some(known) => known,
        None => laid,
    }
}

/// Text at its full size.
const WHOLE: Shrink = Shrink {
    font_scale: 100_000,
    line_reduction: 0,
};

/// A frame whose top is `down` lower, its foot in place.
fn lowered(frame: Frame, down: i64) -> Frame {
    Frame {
        y: frame.y + down,
        height: frame.height - down,
        ..frame
    }
}

/// Shrinks a text, with the spaces above its paragraphs, which PowerPoint
/// leaves as they are, its lines and those of the texts shrunk with it at
/// most `percent` of single spacing apart.
fn shrink_text(text: &mut TextBody, shrunk: Shrink, percent: u32) {
    text.shrink = Some(shrunk);
    let share = tall::height_share(shrunk, percent);
    for paragraph in &mut text.paragraphs {
        if let Some(space) = &mut paragraph.own_space {
            let scaled = f64::from(*space) * share;
            *space = (scaled as u32).saturating_add(5) / 10 * 10;
        }
    }
}

/// What share of their distance lines `percent` of single spacing apart keep
/// where PowerPoint sets them closer by `reduction`, which it takes off that
/// percentage (measured, `tests/office/README.md`).
fn line_share(reduction: u32, percent: u32) -> f64 {
    let percent = f64::from(percent.max(1));
    ((percent - f64::from(reduction)) / percent).max(0.1)
}

/// How PowerPoint shrinks text to `ratio` of its height (D-93-1): its lines
/// set closer, by 10% where it is to lose up to a fifth of its height and
/// by 20%, PowerPoint's most, where more, and its font smaller by the rest,
/// rounded down to PowerPoint's steps of 2.5% and no smaller than 25%. It
/// takes the 10% or 20% off the spacing its lines have, `percent` of single
/// spacing in thousandths.
fn shrinking(ratio: f64, percent: u32) -> Shrink {
    let line_reduction = match ratio {
        r if r >= 0.9 => 0,
        r if r >= 0.8 => 10_000,
        _ => 20_000,
    };
    let lines = line_share(line_reduction, percent);
    let steps = (ratio / lines).clamp(MIN_SCALE, 1.0) * 40.0;
    Shrink {
        font_scale: steps.floor() as u32 * 2_500,
        line_reduction,
    }
}

/// The first part of a template, in a block or what it holds, whose style
/// makes it a slide's title (`slide-role: title`): a title set by an
/// element's template, as the exam's question on slides sets "Question 1
/// (6 marks)" (SPEC §13.1).
fn title_part<'b>(block: &'b TextBlock, props: &Properties) -> Option<&'b TextBlock> {
    let is_title = block.part.is_some()
        && matches!(
            block.style.value(props, props.builtin("slide-role")),
            Some(Value::Keyword(k)) if k.as_str() == "title"
        );
    if is_title {
        return Some(block);
    }
    // The block's own template parts, not the elements it holds.
    block.children.iter().find_map(|child| match child {
        TextFlow::Block(inner) if inner.part.is_some() => title_part(inner, props),
        _ => None,
    })
}

/// The base style with only its font and colour: what a title inherits
/// from the document beside its own placeholder's style.
fn body_master_plain(base: &TextStyle) -> TextStyle {
    TextStyle {
        font: base.font.clone(),
        color: base.color,
        ..TextStyle::default()
    }
}

/// The language of the document's text: the root's `lang`, else the
/// manifest's.
fn lang(db: &dyn Db, build: Build<'_>, styled: &Styled, props: &Properties) -> String {
    if let Some(Value::Str(lang)) = styled.root.style.value(props, props.builtin("lang")) {
        return lang.to_string();
    }
    build.project(db).manifest(db).project.lang.v.to_string()
}

/// The theme's fonts, which runs in them refer to by slot.
struct ThemeFonts {
    major: String,
    minor: String,
}

impl ThemeFonts {
    /// The family a font refers to, where it is known: a theme slot's
    /// font, or a family by name.
    fn family(&self, font: Option<&FontRef>) -> Option<String> {
        let family = match font? {
            FontRef::Major => &self.major,
            FontRef::Minor => &self.minor,
            FontRef::Family(family) => family,
        };
        (!family.is_empty()).then(|| family.clone())
    }

    fn refer(&self, style: &TextStyle) -> TextStyle {
        let mut style = style.clone();
        if let Some(FontRef::Family(family)) = &style.font {
            if *family == self.minor {
                style.font = Some(FontRef::Minor);
            } else if *family == self.major {
                style.font = Some(FontRef::Major);
            }
        }
        style
    }
}

fn family(style: &TextStyle) -> Option<String> {
    match &style.font {
        Some(FontRef::Family(family)) => Some(family.clone()),
        _ => None,
    }
}

/// `over` where it says something, else `base`.
fn merge(over: &TextStyle, base: &TextStyle) -> TextStyle {
    TextStyle {
        font: over.font.clone().or_else(|| base.font.clone()),
        size: over.size.or(base.size),
        color: over.color.or(base.color),
        bold: over.bold.or(base.bold),
        italic: over.italic.or(base.italic),
        hidden: over.hidden || base.hidden,
        spacing: over.spacing.or(base.spacing),
        baseline: over.baseline.or(base.baseline),
        highlight: over.highlight.or(base.highlight),
        caps: over.caps.or(base.caps),
    }
}

/// The quantity a formula is, when it is one quantity alone and nothing
/// else: what `qty` and `num` make in text, and what a control's fallback
/// shows (D-969-1).
fn lone_quantity(formula: &folio_math::Formula) -> Option<&folio_math::MathCall> {
    formula.lone_text_call()
}

/// What `style` says that `base` does not.
fn diff(style: &TextStyle, base: &TextStyle) -> TextStyle {
    TextStyle {
        font: (style.font != base.font)
            .then(|| style.font.clone())
            .flatten(),
        size: (style.size != base.size).then_some(style.size).flatten(),
        color: (style.color != base.color).then_some(style.color).flatten(),
        bold: (style.bold.unwrap_or(false) != base.bold.unwrap_or(false))
            .then_some(style.bold)
            .flatten(),
        italic: (style.italic.unwrap_or(false) != base.italic.unwrap_or(false))
            .then_some(style.italic)
            .flatten(),
        hidden: style.hidden,
        spacing: style.spacing,
        baseline: style.baseline,
        highlight: style.highlight,
        caps: (style.caps.unwrap_or(false) != base.caps.unwrap_or(false))
            .then_some(style.caps)
            .flatten(),
    }
}

/// How far a unit's power is raised, in thousandths of a percent of the
/// text's size: PowerPoint's own superscript.
const SUPERSCRIPT: i32 = 30_000;
/// How far lowered text is lowered: PowerPoint's own subscript.
const SUBSCRIPT: i32 = -25_000;

/// The formatting a computed style gives text.
pub(crate) fn run_style(props: &Properties, style: &ComputedStyle) -> TextStyle {
    let value = |name: &str| style.value(props, props.builtin(name));
    values_style(&|name| value(name).cloned())
}

/// The formatting of text that a lookup of property values gives.
fn values_style(value: &dyn Fn(&str) -> Option<Value>) -> TextStyle {
    let font = match value("font") {
        Some(Value::Array(families)) => families.iter().find_map(|f| match f {
            Value::Str(s) => Some(FontRef::Family(s.to_string())),
            _ => None,
        }),
        Some(Value::Str(s)) => Some(FontRef::Family(s.to_string())),
        _ => None,
    };
    let size = match value("font-size") {
        Some(Value::Length(size)) => {
            Some((size.to_pt() * 100.0).round().clamp(100.0, 400_000.0) as u32)
        }
        _ => None,
    };
    let color = match value("color") {
        Some(Value::Color(c)) => Some(Color::Rgb(Rgb(c.r, c.g, c.b))),
        _ => None,
    };
    let bold = match value("font-weight") {
        Some(Value::Int(weight)) => Some(weight >= 600),
        Some(Value::Keyword(k)) => Some(k.as_str() == "bold"),
        _ => None,
    };
    let italic = match value("font-style") {
        Some(Value::Keyword(k)) => Some(matches!(k.as_str(), "italic" | "oblique")),
        _ => None,
    };
    // Raised and lowered text, such as a footnote's mark, as PowerPoint's
    // superscript and subscript, as Word's (#1073).
    let baseline = match value("baseline-shift") {
        Some(Value::Length(shift)) if shift.to_pt() > 0.0 => Some(SUPERSCRIPT),
        Some(Value::Length(shift)) if shift.to_pt() < 0.0 => Some(SUBSCRIPT),
        _ => None,
    };
    // PowerPoint shows capitals itself; small letters are written so
    // (D-1339-1).
    let caps = match value("text-transform") {
        Some(Value::Keyword(k)) => Some(k.as_str() == "uppercase"),
        _ => None,
    };
    TextStyle {
        font,
        size,
        color,
        bold,
        italic,
        hidden: false,
        spacing: None,
        baseline,
        highlight: None,
        caps,
    }
}

/// The values of a placeholder's declarations, computed at the document's
/// font size.
fn placeholder_values(
    props: &Properties,
    master: &SlideMaster,
    name: &str,
    size: Abs,
) -> HashMap<String, Value> {
    let declarations = master.placeholder(name).into_iter();
    declarations
        .flat_map(|placeholder| &placeholder.declarations)
        .filter_map(|decl| {
            let v = compute(decl.value.declared()?, size).ok()?;
            Some((props.get(decl.prop).name.name.to_string(), v))
        })
        .collect()
}

/// The text style those values make.
fn placeholder_style(props: &Properties, master: &SlideMaster, name: &str, size: Abs) -> TextStyle {
    let values = placeholder_values(props, master, name, size);
    values_style(&|name| values.get(name).cloned())
}

/// The alignment a placeholder declares, if any.
fn placeholder_align(
    props: &Properties,
    master: &SlideMaster,
    name: &str,
    size: Abs,
) -> Option<folio_ooxml::deck::Align> {
    let values = placeholder_values(props, master, name, size);
    let align = values.get("align")?;
    Some(grid::align_of(align).unwrap_or(folio_ooxml::deck::Align::Start))
}

/// The master's `background`, where it is a colour.
fn background(master: &SlideMaster) -> Option<Color> {
    master.background().map(rgb_color)
}

/// A colour as the deck writer takes it: a fixed one, which
/// [`scheme_colors`] turns into a theme slot where one is mapped.
fn rgb_color(c: folio_component::Color) -> Color {
    Color::Rgb(Rgb(c.r, c.g, c.b))
}

/// The frames of the title and the body on the slides of each of `masters`,
/// in a deck that declares no layout: inside the margins of the page Folio
/// lays such a slide out on, the text of both starting and ending at the
/// margins across the slide, as its page sets it and what layout places
/// (#1812). They share the page's body as PowerPoint's own share a slide
/// with its margins, the body above the footer where the deck has one.
fn margin_frames(
    db: &dyn Db,
    build: Build<'_>,
    masters: impl Iterator<Item = Option<usize>>,
    (size, scale): ((i64, i64), (f64, f64)),
    footer: bool,
) -> Vec<[Frame; 2]> {
    let Some(styled) = folio_core::style::styles(db, build).as_ref() else {
        return Vec::new();
    };
    let props = &*styled.properties;
    let styles = folio_core::style::slide_masters(db, build);
    // Above PowerPoint's footer placeholders, where the deck has them.
    let end = match footer {
        true => size.1 * 37 / 40,
        false => size.1,
    };
    masters
        .map(|master| {
            let name = folio_core::pipeline::slides::master_name(master, None, false);
            let page = styles
                .iter()
                .find(|s| s.name.as_ref() == Some(&name) && !s.first && !s.left)
                .map(|s| folio_core::layout::PageMaster::of(&s.page, props).body);
            let Some(body) = page else {
                return [PlaceholderKind::Title, PlaceholderKind::Body]
                    .map(|kind| default_frame(size, &kind));
            };
            let across = |v: Abs| (emu(v) as f64 * scale.0).round() as i64;
            let down = |v: Abs| (emu(v) as f64 * scale.1).round() as i64;
            let x = across(body.origin.x) - INSET_X;
            let right = across(body.origin.x + body.size.width) + INSET_X;
            let top = down(body.origin.y);
            let height = down(body.size.height);
            // A stretch of the page's body, in thousandths of it.
            let part = |from: i64, to: i64| {
                let y = top + height * from / 1000 - INSET_Y;
                let foot = (top + height * to / 1000 + INSET_Y).min(end);
                Frame {
                    x,
                    y,
                    width: right - x,
                    height: (foot - y).max(1),
                }
            };
            [part(0, 210), part(240, 1000)]
        })
        .collect()
}

/// The body area of a slide whose layout gives none: PowerPoint's.
fn default_body(size: (i64, i64)) -> Frame {
    default_frame(size, &PlaceholderKind::Body)
}

/// Where PowerPoint's default layout puts a placeholder of a kind.
fn default_frame(size: (i64, i64), kind: &PlaceholderKind) -> Frame {
    Deck {
        size,
        ..Deck::default()
    }
    .default_frame(kind)
}

/// A distance in layout's EMU as a paragraph's space, in hundredths of a
/// point, as `boxes` scales it.
fn space_points(emu: i64, scale: (f64, f64)) -> u32 {
    (emu.max(0) as f64 * scale.1 / 127.0).round() as u32
}

/// Where an area of a layout is on a slide of `size`.
fn frame_of_area(area: &folio_core::pipeline::slides::Area, size: (i64, i64)) -> Frame {
    let fraction = |s: f64, side: i64| (s * side as f64).round() as i64;
    Frame {
        x: fraction(area.x.get(), size.0),
        y: fraction(area.y.get(), size.1),
        width: fraction(area.width.get(), size.0),
        height: fraction(area.height.get(), size.1),
    }
}

/// The text box whose text is on the edges of `area`: the area and
/// PowerPoint's insets around it, past the slide's edge where the area is at
/// it (D-1903-1).
fn text_box(area: Frame) -> Frame {
    Frame {
        x: area.x - INSET_X,
        y: area.y - INSET_Y,
        width: area.width + 2 * INSET_X,
        height: area.height + 2 * INSET_Y,
    }
}

/// The text box of the area `name` of a layout, if the layout has it.
fn area_frame(layout: &SlideLayout, name: &str, size: (i64, i64)) -> Option<Frame> {
    let area = layout.area(name)?;
    Some(text_box(frame_of_area(area, size)))
}

/// The placeholder each area of a slide's layout fills, and its frame (SPEC
/// §11.3, D-1640-3), without `title`, `body` and `picture`, which have
/// placeholders of their own: on Folio's own layouts (`made`) the area's;
/// on a template's, by name and then by type, `body` saying whether the
/// slide's body takes one.
fn area_places(
    template: Option<(
        &folio_ooxml::template::Template,
        &folio_ooxml::template::TemplateLayout,
    )>,
    made: Option<&Layout>,
    sheet: Option<&SlideLayout>,
    body: bool,
) -> HashMap<String, (AreaPlaceholder, Frame)> {
    let mut names: Vec<&str> = Vec::new();
    for area in sheet.iter().flat_map(|l| &l.areas) {
        let name = area.name.as_str();
        if !matches!(name, "title" | "body" | "picture") && !names.contains(&name) {
            names.push(name);
        }
    }
    let found: Vec<Option<(AreaPlaceholder, Frame)>> = match template {
        Some((read, layout)) => read
            .areas(layout, &names, body)
            .into_iter()
            .map(|found| {
                let (ph, frame) = found?;
                let placeholder = AreaPlaceholder {
                    kind: ph.kind.clone(),
                    idx: ph.idx,
                };
                Some((placeholder, frame))
            })
            .collect(),
        None => names.iter().map(|name| made?.area(name)).collect(),
    };
    names
        .into_iter()
        .zip(found)
        .filter_map(|(name, found)| Some((name.to_owned(), found?)))
        .collect()
}

/// Notes that a block and what it holds stand in `area`, over what is noted
/// of an area around it.
fn stand_in(block: &TextBlock, area: usize, within: &mut HashMap<Location, usize>) {
    within.insert(block.location, area);
    for child in &block.children {
        if let TextFlow::Block(child) = child {
            stand_in(child, area, within);
        }
    }
}

/// Whether a block or what it holds has text of its own, not only images.
fn holds_text(block: &TextBlock, collected: &Collected) -> bool {
    block.children.iter().any(|child| match child {
        TextFlow::Paragraph(index) => collected.paragraphs[*index]
            .paragraph
            .text
            .chars()
            .any(|c| !c.is_whitespace() && c != '\u{FFFC}'),
        TextFlow::Block(child) => holds_text(child, collected),
    })
}

/// Whether a block holds text or formulas.
fn holds_words(block: &TextBlock, collected: &Collected) -> bool {
    block.children.iter().any(|child| match child {
        TextFlow::Paragraph(index) => {
            let paragraph = &collected.paragraphs[*index];
            let mut text = paragraph.paragraph.text.chars();
            text.any(|c| !c.is_whitespace() && c != '\u{FFFC}')
                || paragraph.objects.iter().any(|o| o.math.is_some())
        }
        TextFlow::Block(child) => holds_words(child, collected),
    })
}

/// The deck's layouts from the stylesheets', the last definition of each
/// name winning, in the order each name first appears, and where each
/// name is.
fn layouts(sheet: &[SlideLayout], size: (i64, i64)) -> (Vec<Layout>, HashMap<EcoString, usize>) {
    let mut index: HashMap<EcoString, usize> = HashMap::new();
    let mut out: Vec<Layout> = Vec::new();
    for layout in sheet {
        let placeholders = layout
            .areas
            .iter()
            .map(|area| {
                let kind = match area.name.as_str() {
                    "title" => PlaceholderKind::Title,
                    "body" => PlaceholderKind::Body,
                    "picture" => PlaceholderKind::Picture,
                    other => PlaceholderKind::Other(other.to_owned()),
                };
                let frame = frame_of_area(area, size);
                LayoutPlaceholder {
                    align: None,
                    // A picture fills its placeholder; text stands inside
                    // PowerPoint's insets.
                    frame: match kind {
                        PlaceholderKind::Picture => frame,
                        _ => text_box(frame),
                    },
                    anchor: area.align.and_then(anchor),
                    kind,
                }
            })
            .collect();
        let made = Layout {
            name: layout.name.to_string(),
            placeholders,
        };
        match index.get(&layout.name) {
            Some(&i) => out[i] = made,
            None => {
                index.insert(layout.name.clone(), out.len());
                out.push(made);
            }
        }
    }
    (out, index)
}

/// The slides of a document without a `#slide`: one, of every top-level
/// block.
fn one_slide(collected: &Collected) -> Slides {
    let blocks = collected
        .root
        .children
        .iter()
        .filter_map(|child| match child {
            // A part of the document itself, such as its title, is left
            // out, as on the slides of a deck: it shares the root's
            // location, which would name the whole document (#1687). The
            // parts of other elements, such as a template's header, stay.
            TextFlow::Block(block)
                if block.part.is_none() || block.location != collected.root.location =>
            {
                Some(block.location)
            }
            TextFlow::Block(_) | TextFlow::Paragraph(_) => None,
        })
        .collect();
    Slides {
        master: None,
        size: folio_core::pipeline::slides::DEFAULT_SLIDE_SIZE,
        slides: [Slide {
            align_content: AlignContent::Start,
            areas: None,
            start: collected.root.location,
            span: collected.root.span,
            blocks,
            layout: None,
            title: None,
            pictures: Default::default(),
            notes: Default::default(),
            handout_notes: Default::default(),
            section: None,
            steps: 1,
            moments: Default::default(),
            start_hidden: Default::default(),
            controls: Default::default(),
            transition: None,
            master: None,
            background: None,
            scope: None,
        }]
        .into_iter()
        .collect(),
        sections: Default::default(),
        handout_notes: Default::default(),
    }
}

/// Indexes every element's own block (not its parts') by its location.
fn index_blocks<'a>(block: &'a TextBlock, index: &mut HashMap<Location, &'a TextBlock>) {
    if block.part.is_none() {
        index.entry(block.location).or_insert(block);
    }
    for child in &block.children {
        if let TextFlow::Block(child) = child {
            index_blocks(child, index);
        }
    }
}

/// What [`boxes`] needs to know of a build's elements to measure them.
struct Marks<'a> {
    /// The items' markers.
    markers: &'a HashMap<Location, EcoString>,
    /// The elements whose box, or a part's, keeps the leading above its
    /// first line inside it wherever it stands: one that shows, or with
    /// room at its top.
    led: HashSet<Location>,
    /// The elements whose box, or a part's, keeps the leading below its last
    /// line inside it at the foot of a column set: one with padding or a
    /// border there.
    footed: HashSet<Location>,
    /// The elements that ask for columns.
    columned: HashSet<Location>,
}

impl Marks<'_> {
    /// Adds the elements of `block`.
    fn add(&mut self, block: &TextBlock, props: &Properties) {
        let zero = Abs::zero();
        let boxed = folio_core::layout::BlockBox::of(&block.style, props, block.span, zero, zero);
        if boxed.shows() || boxed.padding.top > zero {
            self.led.insert(block.location);
        }
        if boxed.padding.bottom > zero || boxed.border.bottom.is_some() {
            self.footed.insert(block.location);
        }
        if crate::docx::columns_of(props, &block.style).is_some() {
            self.columned.insert(block.location);
        }
        for child in &block.children {
            if let TextFlow::Block(child) = child {
                self.add(child, props);
            }
        }
    }
}

/// The elements that stand in the margin (SPEC §7.6), and those they hold.
fn margin_blocks(block: &TextBlock, inside: bool, out: &mut HashSet<Location>) {
    let inside = inside || block.margin;
    if inside {
        out.insert(block.location);
    }
    for child in &block.children {
        if let TextFlow::Block(child) = child {
            margin_blocks(child, inside, out);
        }
    }
}

/// The text of speaker notes as it is gathered: pieces, each raised or
/// not.
#[derive(Default)]
struct NoteText {
    pieces: Vec<(String, bool)>,
    marks: folio_text::QuoteReader,
}

impl NoteText {
    fn text(&mut self, text: &str) {
        let mark = self.marks.text(text);
        self.mark(mark);
        self.push(text, false);
    }

    /// Notes that an object, such as a formula, stands next.
    fn object(&mut self) {
        let mark = self.marks.object();
        self.mark(mark);
    }

    fn quote(&mut self, quotes: folio_text::Quotes, double: bool) {
        let mark = self.marks.quote(quotes, double);
        self.mark(mark);
    }

    /// Ends the text so far; what follows starts another.
    fn end(&mut self) {
        let mark = self.marks.end();
        self.mark(mark);
    }

    /// Writes a quotation mark that waited for what follows it.
    fn mark(&mut self, mark: Option<char>) {
        if let Some(mark) = mark {
            self.push(mark.encode_utf8(&mut [0; 4]), false);
        }
    }

    fn push(&mut self, text: &str, raised: bool) {
        match self.pieces.last_mut() {
            Some((last, r)) if *r == raised => last.push_str(text),
            _ => self.pieces.push((text.to_owned(), raised)),
        }
    }

    /// The pieces without the white space at either end, and without the
    /// pieces left empty.
    fn trimmed(mut self) -> Vec<(String, bool)> {
        self.end();
        while let Some((first, _)) = self.pieces.first_mut() {
            *first = first.trim_start().to_owned();
            if !first.is_empty() {
                break;
            }
            self.pieces.remove(0);
        }
        while let Some((last, _)) = self.pieces.last_mut() {
            *last = last.trim_end().to_owned();
            if !last.is_empty() {
                break;
            }
            self.pieces.pop();
        }
        self.pieces.retain(|(text, _)| !text.is_empty());
        self.pieces
    }
}

/// What making a deck reads and gathers.
struct Cx<'a> {
    db: &'a dyn Db,
    build: Build<'a>,
    props: &'a Properties,
    collected: &'a Collected,
    /// Its formulas by element instance.
    formulas: Formulas<'a>,
    resolution: &'a Resolution,
    provenance: Vec<(Span, Location)>,
    warned: HashSet<&'static str>,
    blocks: HashMap<Location, &'a TextBlock>,
    /// The blocks the body leaves out: the slide's title and pictures,
    /// which have places of their own. A picture's parts, such as its
    /// caption, stay in the body.
    skip: HashSet<Location>,
    /// The slide's pictures, whose parts the body keeps.
    pictures: HashSet<Location>,
    /// The marker of a list item that waits for the item's first
    /// paragraph: the bullet, the item's level and the marker's text.
    pending: Option<(Bullet, u8, Option<EcoString>)>,
    /// The output components give for the instances they map to PPTX
    /// themselves (D-92-1).
    exports: Option<&'a ComponentExports>,
    /// What exports boxes and images as pictures.
    render: Render<'a>,
    /// What each instance of a component's element becomes (SPEC §3.5).
    mappings: Option<&'a folio_core::mapping::TargetMappings>,
    /// The fallback of each instance whose component declares output of its
    /// own for PowerPoint and gives none.
    fallbacks: HashMap<Location, Mapping>,
    /// The step being written, for a slide split into a slide per step
    /// (SPEC §10.4).
    step: Option<StepView>,
    /// The elements that a moment restyles in what their backdrop inherits,
    /// which keeps its look.
    redrawn: HashSet<Location>,
    /// The elements a step or moment of the slide gives a box of their own.
    boxed_steps: HashSet<Location>,
    /// Those whose ruled lines some step's restyling shows, and those it
    /// gives other lines.
    ruled_steps: HashSet<Location>,
    relined: HashSet<Location>,
    /// The blocks whose ruled lines the shapes behind an element's text
    /// draw, by the element.
    ruled_boxes: HashMap<Location, HashSet<ruled::RuledId>>,
    /// What the backdrop of each element inherits on the last step written.
    graphics: HashMap<Location, std::sync::Arc<folio_core::style::PropertyGroup>>,
    /// Whether a step of the slide being written changes a drawing on it,
    /// which then takes its place and look from the step's pages (#1269).
    changes: bool,
    /// Each element's parent in the document tree, for what a step shows
    /// of what an element holds.
    parents: HashMap<Location, Location>,
    /// How deep the blocks being written lie inside a block a step hides.
    hiding: u32,
    /// Whether the blocks being written are those of grouped shapes, in
    /// which a template's row is a line of text, its cells side by side.
    grouping: bool,
    /// Where a row in a grouped element's text writes each cell's text as a
    /// text box of its own, set in its cell (#1689): the cells.
    row_cells: Option<Vec<RowCell>>,
    /// In a text with boxes inside it, where the blocks met in what is being
    /// written start and end ([`BoxedText::marks`]).
    marks_in: Option<Vec<(usize, Mark)>>,
    /// The blocks whose boxes a text with boxes inside it draws.
    inner_drawn: HashSet<BlockId>,
    /// Whether the text being written is a cell's of a grid written as
    /// shapes, beside which layout sets no margin note (SPEC §7.6).
    in_cell: bool,
    /// The colour of the slides, which translucent fills show over.
    under: Rgb,
    /// Those of each slide written, by its index in the build's.
    unders: HashMap<usize, Rgb>,
    /// The slots of the theme that `@export theme` maps, with their colours.
    slots: Rc<[(ColorSlot, Rgb)]>,
    /// While the slide's body is written, the block each of its paragraphs
    /// is the content of, whose box measures it (SPEC §11.3).
    owners: Option<Vec<Location>>,
    /// The columns of the column set or spanning block the blocks being
    /// written stand in (SPEC §13.2), `None` for one column.
    columns: Option<folio_ooxml::docx::Columns>,
    /// The column sets that layout sets as one column.
    one_column: crate::one_column::OneColumn<'a>,
    /// While the slide's body is written, the columns each of its
    /// paragraphs stands in, beside [`Cx::owners`].
    owner_columns: Vec<Option<folio_ooxml::docx::Columns>>,
    /// The span of the first column set of the slide's body.
    set_span: Option<Span>,
    /// Whether a column set of the slide's body fills its columns in order
    /// rather than evenly, as PowerPoint does in a tall text box.
    in_order: bool,
    /// While the slide's body is written, the blocks a step leaves out or
    /// hides without a place in the body: their boxes are not its text's.
    away: Vec<Location>,
    /// The text of the runs made, piece by piece ([`Made::pieces`]).
    pieces: Vec<Piece>,
    /// The text of runs a step restyles ([`Made::stepped`]).
    stepped: Vec<crate::docx::embed::Extra>,
    /// The block each inline picture placed with the free content is in,
    /// and the block around that.
    opened: HashMap<Location, [Option<Location>; 2]>,
    /// The free content of notes and blocks in the margin (SPEC §7.6),
    /// which stand beside the slide's text.
    beside: HashSet<Location>,
    /// The aligned blocks whose room is left out, noted for the export
    /// report.
    left_out: HashSet<Location>,
    /// The aligned blocks of the text being written, whose room is left out
    /// unless the text is set where layout sets it: their instance, node
    /// and element.
    rooms: Vec<(Location, Span, String)>,
    /// The elements whose own box, or backdrop, is drawn behind the text
    /// that stands in it (SPEC §11.3).
    around: HashSet<Location>,
    /// How many times one of them was met, on steps that hide it too.
    behind: usize,
    /// The innermost of them around each block of a slide's text.
    boxed_in: HashMap<Location, Location>,
    /// How far in from the start of the outermost list around it, in its
    /// column, the box of each block with hanging markers starts, in EMU.
    list_insets: HashMap<Location, i64>,
    /// Those whose box is as wide as their text.
    fitted: HashSet<Location>,
    /// The elements noted for the export report as having a box that is
    /// not drawn.
    boxes_left_out: HashSet<Location>,
    /// The blocks whose ruled lines (`rule-lines`) the export report says
    /// are left out.
    lines_left_out: HashSet<(Location, Option<crate::Name>)>,
    /// The blocks whose ruled lines a slide is to draw, with their elements.
    lines_drawn: HashMap<ruled::RuledId, (String, ProvenanceId)>,
    /// Those of them whose lines layout sets on more pages than the slide has.
    lines_cut: HashSet<ruled::RuledId>,
    /// While a grouped element's text is written, the blocks in it whose
    /// ruled lines its group draws.
    group_lines: Option<Vec<ruled::Ruled>>,
    /// While a grouped element's text is written, the block each of its
    /// paragraphs is the content of.
    grouped: Option<Vec<Location>>,
    /// The pictures among words, such as icons, placed over the text where
    /// layout sets them (D-1642-3): a slide with one sets its text where
    /// layout does, as a slide with inline boxes' shapes does.
    in_text: HashSet<Location>,
    /// The widths on the slide of the images sized by their lines, or by
    /// their natural width, that stand beside words
    /// ([`widths_beside_words`]).
    widths: HashMap<Location, Abs>,
    /// The images of figures with words beside them that are on the step's
    /// slide before its text is written: in picture placeholders, or over
    /// tables (#1772).
    drawn: HashSet<Location>,
    /// The images of figures that stand over grids' cells on the step's slide,
    /// those it hides included.
    over: HashSet<Location>,
    /// The images that a picture placeholder holds on each step of the slide
    /// that shows them, which keep no room in their lines on any.
    roomless: HashSet<Location>,
    /// How many no-break spaces have kept a picture's width in a line, by
    /// which a slide knows it sets its text where layout does (D-1642-3).
    in_text_spacers: usize,
    /// The blocks being written, outermost first.
    enclosing: Vec<Location>,
    /// The same blocks, where the text of hanging markers starts is read
    /// from (SPEC §4.5).
    enclosing_blocks: Vec<&'a TextBlock>,
    /// Their elements' names, for the export report.
    enclosing_names: Vec<String>,
    /// The styled tree, whose elements' names the export report reads.
    styled_root: &'a folio_core::style::StyledNode,
    /// Each element's name by its location, made the first time the
    /// export report needs one.
    names: OnceCell<HashMap<Location, String>>,
    /// The styles of each element's markers and trailer that differ from
    /// the text's around them, with their places below it, made the first
    /// time a step needs them.
    part_styles: OnceCell<PartStyles>,
    /// What the slides hold as fixed text, for the export report.
    direct: Vec<folio_ooxml::docx::Direct>,
    /// The grids written as shapes, for the export report, and where they
    /// are, so that a grid on several steps is one.
    grids: Vec<folio_ooxml::deck::GridShapes>,
    grids_seen: HashSet<Location>,
    /// The marker of each list item that PowerPoint sets as its own bullet
    /// or number, by the block whose text it starts.
    markers: HashMap<Location, EcoString>,
    /// The first paragraph of each block or part written as text, by the
    /// block its paragraphs are owned by, with the block that styles it.
    first_paragraphs: HashMap<Location, (usize, &'a TextBlock)>,
    /// What the steps of the slide being written change, which a grid
    /// written as shapes keeps apart.
    changed: grid::Changed,
    /// The style of body text on the slide being written, which the text
    /// of a grid's shapes takes; `None` on a template, whose styles Folio
    /// does not know.
    cell_base: Option<TextStyle>,
    /// The part of a template that is the slide's title, which its body
    /// leaves out.
    title_part: Option<&'a TextBlock>,
    /// While a template's part is written as the slide's title, the
    /// family its runs take: the master's title font, or `None` where a
    /// template's master sets one Folio does not know.
    title_font: Option<Option<String>>,
    /// While an element is written as the slide's title, how far in from the
    /// sides of its box the text of each block in it stands, in EMU of layout's
    /// page.
    title_insets: Option<HashMap<Location, (i64, i64)>>,
    /// Whether the deck is made on a template, whose fonts Folio does not
    /// know.
    on_template: bool,
    /// The number format of the document's text, for the formulas of the
    /// speaker notes.
    number: folio_math::NumberFormat,
    /// The faces the project can use, whose coverage chooses the spaces of
    /// a quantity's text.
    faces: &'a folio_core::fonts::Fonts,
    /// The formulas of the paragraph [`Cx::runs`] writes now, which go
    /// with its runs into its [`Paragraph`] (SPEC §8.3).
    inline_math: Vec<InlineMath>,
    /// The block elements whose states follow a clock (SPEC §10.5), and
    /// the dynamic elements made of them, as the last step that shows each does.
    shaped: HashSet<Location>,
    /// What those that play by time hide of themselves as they start.
    hidden_at_start: HashSet<Location>,
    dynamics: clock::Dynamics,
    /// What the walk of an easy-to-edit deck keeps (SPEC §11.5); `None` for
    /// one that matches the PDF.
    plain: Option<Box<plain::State>>,
}

/// What a step shows of an element or a piece of text (SPEC §10.1).
#[derive(Debug, Clone, PartialEq)]
enum Shown {
    /// Shown, emphasised by an `#alert` with its effect where it has one.
    Visible(Option<Effect>),
    /// Its space kept, shown on a later step (`#uncover`, after a `#pause`,
    /// `steps:`, `reveal`).
    Hidden,
    /// Not there on this step (`#only`).
    Absent,
}

impl Shown {
    /// Formats text as the step shows it: hidden text keeps its space and
    /// shows nothing; an alert's `emphasis-effect` colours or bolds it.
    fn apply(&self, style: &mut TextStyle) {
        match self {
            Self::Hidden => style.hidden = true,
            Self::Visible(Some(effect)) => match effect.name.as_str() {
                "color" => {
                    if let Some(Value::Color(c)) = effect.args.first() {
                        style.color = Some(Color::Rgb(Rgb(c.r, c.g, c.b)));
                    }
                }
                "bold" => style.bold = Some(true),
                _ => {}
            },
            Self::Visible(None) | Self::Absent => {}
        }
    }
}

/// What one step of a slide leaves out, hides, emphasises and restyles.
struct StepView {
    absent: HashSet<Location>,
    hidden: HashSet<Location>,
    /// The elements it emphasises, with their `emphasis-effect`.
    alerted: HashMap<Location, Option<Effect>>,
    /// The pauses it has not reached: the text after each in its paragraph
    /// is hidden.
    pauses: Vec<Location>,
    /// The elements its `:step` rules restyle, with their style on it.
    restyled: HashMap<Location, ComputedStyle>,
    /// The parts of elements they restyle, by element and place below it,
    /// with their style on it.
    parts: HashMap<(Location, EcoString), ComputedStyle>,
    /// The pauses after which nothing is there at all, not even space.
    cut: Vec<Location>,
    /// Its number, from 1.
    number: u32,
    /// Whether it is a moment after the slide's steps ([`Slide::moments`]).
    moment: bool,
}

/// The styles of elements' markers and trailers by element, each with its
/// place below it.
type PartStyles = HashMap<Location, Vec<(EcoString, ComputedStyle)>>;

/// Adds the markers and trailers of `node`, which stands at `above` below
/// its element, and of all it holds, where they have a look of their own.
fn part_styles(node: &folio_core::style::StyledNode, above: &str, out: &mut PartStyles) {
    use folio_core::style::{MARKER_PART, Piece, TRAILER_PART, TemplateBlock};
    let path = part_path(node, above).unwrap_or_default();
    let marker = node.marker_style();
    if *marker != node.style {
        let place = match path.as_str() {
            "" => MARKER_PART.into(),
            part => eco_format!("{part}/{MARKER_PART}"),
        };
        let parts = out.entry(node.location).or_default();
        parts.push((place, marker.clone()));
    }
    let trailer = (node.trailer.as_ref()).and_then(|trailer| trailer.body.as_ref()?.first());
    if let Some(Piece::Block(TemplateBlock { style, .. }) | Piece::Text { style, .. }) = trailer
        && *style != node.style
    {
        let parts = out.entry(node.location).or_default();
        parts.push((TRAILER_PART.into(), style.clone()));
    }
    for child in &node.children {
        part_styles(child, &path, out);
    }
}

/// The place in a paragraph of the first of `pauses` in it.
fn after_pauses(paragraph: &CollectedParagraph, pauses: &[Location]) -> Option<usize> {
    let own = paragraph.pauses.iter();
    let own = own.filter(|(_, pause)| pauses.contains(pause));
    own.map(|(at, _)| *at).min()
}

impl StepView {
    fn new(
        slide: &Slide,
        step: u32,
        styles: Option<&folio_core::pipeline::steps::StepStyle>,
    ) -> Self {
        let state = slide.state(step);
        let alerted = slide
            .controls
            .iter()
            .filter(|c| state.alerted.contains(&c.location))
            .map(|c| (c.location, c.effects.emphasis.clone()))
            .collect();
        let pauses = slide
            .controls
            .iter()
            .filter(|c| state.pauses.contains(&c.location))
            .map(|c| c.location)
            .collect();
        Self {
            absent: state.absent.into_iter().collect(),
            hidden: state.hidden.into_iter().collect(),
            alerted,
            pauses,
            restyled: styles
                .map(|s| s.restyled.iter().cloned().collect())
                .unwrap_or_default(),
            parts: styles
                .map(|s| {
                    let parts = s.parts.iter().cloned();
                    parts.map(|(at, path, style)| ((at, path), style)).collect()
                })
                .unwrap_or_default(),
            cut: Vec::new(),
            number: step,
            moment: step > slide.last_step(),
        }
    }
}

/// The caption of a figure whose picture is in a picture placeholder, which
/// stands in a text box of its own under the picture, inside the
/// placeholder's area (SPEC §11.3, D-1734-1).
struct Caption {
    /// Its block.
    location: Location,
    body: TextBody,
    /// Its paragraphs, by their index in the build's text.
    paragraphs: Vec<usize>,
    align: Option<folio_ooxml::deck::Align>,
    /// Its picture, by its place among the slide's.
    picture: usize,
}

impl Caption {
    /// Sets it on its slide under its picture, which is fitted in what it
    /// leaves of the placeholder's area, at least half. Gives how much of
    /// the height its text needs it then has, where that is not all.
    fn set<'l>(
        mut self,
        slide: &mut DeckSlide,
        lines: impl Fn(usize) -> Option<(&'l str, &'l folio_core::layout::ParagraphLayout)>,
        fitting: Fitting,
    ) -> Option<f64> {
        use folio_ooxml::deck::Align;
        let (picture, area) = slide.pictures.get_mut(self.picture)?;
        let whole = *area;
        // In line with the picture's side its text is aligned to.
        let under = |room: i64| {
            let area = Frame {
                height: whole.height - room,
                ..whole
            };
            let picture = folio_ooxml::deck::fit(picture, area);
            let (left, right) = (whole.x, whole.x + whole.width);
            let (left, right) = match self.align {
                Some(Align::Center) => (left, right),
                Some(Align::End) => (left, picture.x + picture.width + INSET_X),
                _ => (picture.x - INSET_X, right),
            };
            let frame = Frame {
                x: left,
                y: picture.y + picture.height,
                width: right - left,
                height: room,
            };
            (area, frame)
        };
        // A smaller picture may leave the text less width, so it is measured
        // again until its room holds.
        let mut needed = 0;
        let mut room = 0;
        for _ in 0..4 {
            let more = self.height(under(room).1.width, &lines);
            if more <= needed {
                break;
            }
            needed = more;
            room = needed.min(whole.height / 2);
        }
        let (left, frame) = under(room);
        *area = left;
        let tall = |h: i64| (h - 2 * INSET_Y).max(0) as f64;
        let ratio = (needed > room).then(|| tall(room) / tall(needed).max(1.0));
        if fitting.overflow != Overflow::Error {
            self.body.shrink = ratio.map(|ratio| shrinking(ratio, SINGLE));
        }
        // A text box takes no alignment from a placeholder.
        for paragraph in &mut self.body.paragraphs {
            paragraph.align = paragraph.align.or(self.align);
        }
        slide.shapes.push(Shape::Text {
            frame,
            body: self.body,
        });
        ratio
    }

    /// How tall its text box is at a width, by its lines in Folio's layout.
    fn height<'l>(
        &self,
        width: i64,
        lines: &impl Fn(usize) -> Option<(&'l str, &'l folio_core::layout::ParagraphLayout)>,
    ) -> i64 {
        let width = (width - 2 * INSET_X).max(1) as f64 / EMU_PER_PT;
        let tall: f64 = self
            .paragraphs
            .iter()
            .filter_map(|&index| {
                let (text, laid) = lines(index)?;
                // By the length of their text, which PowerPoint may set a
                // little wider: no more lines than in layout where each of
                // those fits, else no fewer.
                let mut count = 0.0;
                for stretch in stretches(text, &laid.lines) {
                    let own = stretch.len() as f64;
                    let widest = stretch.iter().copied().fold(0.0, f64::max);
                    let long = 1.05 * stretch.iter().sum::<f64>() / width;
                    count += match widest <= width {
                        true => (long + 0.15).ceil().min(own),
                        false => long.ceil().max(own),
                    };
                }
                let line = laid.lines.iter().map(|l| emu(l.ascent + l.descent) as f64);
                Some(count * LINE_ROOM * line.fold(0.0, f64::max))
            })
            .sum();
        tall.round() as i64 + 2 * INSET_Y
    }
}

/// Reports a caption that needs more than its share of its placeholder's
/// area, of which it has `ratio`, as other text too long for its place is.
fn report_long_caption(db: &dyn Db, ratio: f64, fitting: Fitting, span: Span) {
    let shrunk = shrinking(ratio, SINGLE);
    let scale = shrunk.font_scale;
    // PowerPoint's smallest text, at its closest lines, is still too tall.
    let lines = 1.0 - f64::from(shrunk.line_reduction) / 100_000.0;
    let too_long = ratio < MIN_SCALE * lines;
    let diagnostic = if fitting.overflow == Overflow::Error {
        Diagnostic::error(
            span,
            "a caption on this slide does not fit under its picture in the picture placeholder",
        )
        .with_hint("shorten it, or set `slide-overflow: shrink` on the slide (SPEC §11.3)")
        .with_code("pptx-slide-overflow")
    } else if too_long {
        Diagnostic::warning(
            span,
            "a caption on this slide does not fit under its picture in PowerPoint, even at the \
             smallest size PowerPoint shrinks text to",
        )
        .with_hint("shorten it, or make the area `picture` taller in its `slide-layout`")
        .with_code("pptx-slide-overflow")
    } else if f64::from(scale) / 100_000.0 < WARN_SCALE {
        Diagnostic::warning(
            span,
            eco_format!(
                "a caption on this slide is shrunk to {}% of its size to fit under its picture \
                 in PowerPoint",
                scale / 1_000,
            ),
        )
        .with_hint("shorten it, or make the area `picture` taller in its `slide-layout`")
        .with_code("pptx-slide-shrunk")
    } else {
        return;
    };
    diag::report(db, diagnostic);
}

/// How tall a line of PowerPoint's single spacing is at most, as a share of
/// a line of the same text in Folio's layout without its leading.
const LINE_ROOM: f64 = 1.2;

/// The paragraphs a block holds itself, by their index in the build's text.
fn paragraphs_of(block: &TextBlock) -> impl Iterator<Item = usize> + '_ {
    block.children.iter().filter_map(|child| match child {
        TextFlow::Paragraph(index) => Some(*index),
        TextFlow::Block(_) => None,
    })
}

/// Content of a slide that goes in no placeholder: placed after the text.
struct Free {
    /// The element instance whose box layout places it.
    location: Location,
    kind: FreeKind,
}

enum FreeKind {
    /// A table, with the instance of each cell that starts at a row and
    /// column, to size its tracks as layout does.
    Table(Table, grid::TableCells),
    /// A picture of an image, with the image where its box crops or
    /// rounds it, which is fitted again to the box layout gives it (#1633).
    Picture(DeckPicture, Option<Box<folio_core::text::TextImage>>),
    /// A display formula or a drawing, exported as a picture of its
    /// laid-out box (SPEC §9.4), with its reading or `alt` as its
    /// description; where layout has no box, its description as text.
    Laid {
        alt: String,
        provenance: ProvenanceId,
        /// A display formula's paragraphs as Office Math, written with the
        /// picture as their fallback (SPEC §8.3).
        math: Option<Box<TextBody>>,
    },
    /// An element shown with a template of a header and a body (SPEC
    /// §5.3): grouped shapes, the element's box with its body's text and
    /// the header's box above it.
    Group(Box<Grouped>),
    /// The backdrop of an element whose text is in a placeholder or text
    /// box (SPEC §5.3, §11.3): a group of shapes behind the placeholders,
    /// at the element's laid-out box.
    Backdrop(Box<Backdrop>),
    /// The backdrop of a grid written as shapes, or of an element in one
    /// of its cells, above the boxes placed before it.
    Over(Box<Backdrop>),
    /// The box of an inline element in such a cell, likewise.
    OverInline(Box<InlineShape>),
    /// The cells of a grid written as shapes (SPEC §11.3).
    Cells(Box<grid::Cells>),
    /// The box of an inline element with a border (SPEC §7.2): a shape
    /// behind the placeholders for each part of it on the slide's lines,
    /// where Folio's layout sets it (D-1631-2).
    Inline(Box<InlineShape>),
    /// A drawing with `export-as: native` (SPEC §9.4): a group of shapes
    /// at its laid-out box, or its picture where they cannot express it.
    Native(Box<Native>),
    /// A dynamic element (SPEC §10.5): a group of shapes of its start state at its
    /// laid-out box, or its picture where shapes cannot show it.
    Dynamic(Rc<Dynamic>),
}

impl Free {
    /// The boxes that place it: its own, and those of the cells it holds.
    fn placed_at(&self) -> Vec<Location> {
        let mut out = vec![self.location];
        match &self.kind {
            FreeKind::Table(_, cells) => out.extend(cells.places.iter().map(|c| c.at)),
            FreeKind::Cells(cells) => out.extend(cells.boxes()),
            _ => {}
        }
        out
    }

    /// The boxes that measure the text of the cells it holds.
    fn measured(&self) -> Vec<Location> {
        match &self.kind {
            FreeKind::Cells(cells) => cells.measured().collect(),
            FreeKind::Table(_, cells) => cells.places.iter().flat_map(|c| c.measured()).collect(),
            FreeKind::Group(grouped) => {
                let ruled = grouped.ruled.iter().map(ruled::Ruled::location);
                grouped.owners().chain(ruled).collect()
            }
            FreeKind::Backdrop(b) => vec![self.location]
                .into_iter()
                .chain(b.ruled.iter().map(ruled::Ruled::location))
                .collect(),
            FreeKind::Over(b) if !b.ruled.is_empty() => vec![self.location]
                .into_iter()
                .chain(b.ruled.iter().map(ruled::Ruled::location))
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Whether it is a shape behind the text, which then stands where
    /// layout sets it (SPEC §7.2, §11.3).
    fn under_text(&self) -> bool {
        matches!(self.kind, FreeKind::Inline(_) | FreeKind::Backdrop(_))
    }

    /// Whether it stands in its element's whole box, whatever else does.
    fn whole(&self) -> bool {
        matches!(
            self.kind,
            FreeKind::Cells(_) | FreeKind::Over(_) | FreeKind::OverInline(_)
        )
    }
}

/// A drawing written as editable shapes, with what the walk knows of it
/// before layout resolves it.
struct Native {
    /// Its element's name, which names the group.
    name: String,
    /// Its description.
    alt: String,
    /// Its own provenance.
    id: ProvenanceId,
    /// The provenance of each primitive, by its node and instance.
    ids: HashMap<(Span, Location), ProvenanceId>,
    /// Its labels' text as runs and formulas, by paragraph; `None` for one
    /// the shapes writer cannot write.
    labels: HashMap<usize, Option<Vec<folio_ooxml::shapes::Piece>>>,
    /// The primitives, by node and instance, that the step its slide shows
    /// leaves out or hides (SPEC §10.4): not drawn, the rest where the
    /// drawing's layout puts them, so what is hidden keeps its place.
    unshown: HashSet<(Span, Location)>,
    /// For an image whose file does not exist, the box that stands for it
    /// (SPEC §7.2, #1341), which its laid-out box sizes.
    missing: Option<crate::missing::Missing>,
    /// The share of its laid-out size that box keeps where its slide is too
    /// full for its pictures (`tall`).
    share: f64,
}

impl Native {
    /// Its shapes, as layout resolved it, without what its step does not
    /// show. Whether shapes can express it is decided on the whole drawing,
    /// so that every step of a slide writes it the same way.
    /// `plain` is the drawing as the build resolves it, `resolved` as the
    /// step's build does on a slide a step of which changes it (#1262,
    /// #1269); a step whose drawing shapes cannot express is reported and
    /// written as its picture.
    fn shapes(
        &self,
        plain: &folio_core::layout::resolved::ResolvedDrawing,
        resolved: &folio_core::layout::resolved::ResolvedDrawing,
    ) -> Result<Box<folio_ooxml::shapes::Drawing>, folio_ooxml::shapes::Fallback> {
        let whole =
            crate::office_shapes::native(plain, &self.name, self.id, &self.ids, &self.labels);
        if whole.is_err() || (self.unshown.is_empty() && std::ptr::eq(plain, resolved)) {
            return whole.map(Box::new);
        }
        let without = |drawing: &folio_core::layout::resolved::ResolvedDrawing| {
            let mut stepped = drawing.clone();
            for item in stepped.items.make_mut() {
                let key = (item.provenance.span, item.provenance.location);
                item.hidden |= self.unshown.contains(&key);
            }
            crate::office_shapes::native(&stepped, &self.name, self.id, &self.ids, &self.labels)
        };
        without(resolved).map(Box::new)
    }
}

/// The box of an inline element that a slide draws as a shape: a run
/// cannot have a border, and slide text does not break again unless it
/// is edited (SPEC §7.2, §11.3, D-1631-2).
struct InlineShape {
    /// The shape's name, `Folio: ` and the element's.
    name: String,
    /// The shapes layout draws for the box come from this node.
    source: SourceRef,
    /// The box's background.
    fill: Option<folio_ooxml::shapes::Rgba>,
    /// Its border, the first side it has.
    line: folio_ooxml::shapes::Line,
    /// The element's provenance.
    provenance: ProvenanceId,
}

impl InlineShape {
    /// The shapes of its parts on `page`, or on every page of a step's own.
    fn shapes<'s>(
        &'s self,
        parts: &'s InlineParts,
        page: Option<usize>,
    ) -> impl Iterator<Item = Shape> + 's {
        parts
            .get(&self.source)
            .into_iter()
            .flatten()
            .filter(move |p| page.is_none_or(|page| p.page == page))
            .map(|part| self.shape(part))
    }

    /// The shape of a part of the box on a slide: its frame, and the
    /// outlines layout draws for it there, its fill and its borders, so
    /// that only the sides the part closes are drawn and its corners are
    /// rounded as layout rounds them (`border-radius`).
    fn shape(&self, part: &InlinePart) -> Shape {
        let frame = part.frame;
        let item = folio_ooxml::shapes::Item::Shape(folio_ooxml::shapes::Shape {
            name: self.name.clone(),
            geometry: folio_ooxml::shapes::Geometry::Custom(part.paths.clone()),
            fill: self.fill,
            line: Some(self.line.clone()),
            provenance: self.provenance,
            text: None,
        });
        Shape::Drawing {
            frame,
            drawing: Box::new(folio_ooxml::shapes::Drawing {
                width: frame.width,
                height: frame.height,
                name: self.name.clone(),
                alt: String::new(),
                items: vec![item],
                provenance: self.provenance,
            }),
        }
    }
}

/// A part of an inline box on one line of a page, as layout draws it.
#[derive(Debug, Clone)]
struct InlinePart {
    /// Its page.
    page: usize,
    /// Where it is on the slide: the union of its shapes.
    frame: Frame,
    /// Its fill's outline, filled, and its borders, stroked, in EMU from
    /// the frame's top-left corner.
    paths: Vec<folio_ooxml::shapes::Path>,
}

/// The parts of inline boxes on a build's pages, by the node their
/// shapes come from (SPEC §7.2).
type InlineParts = HashMap<SourceRef, Vec<InlinePart>>;

/// The parts on `pages` of the inline boxes whose shapes come from the
/// nodes in `wanted`, at the slide's `scale`. A part is the shapes of one
/// line that touch: its fill and its sides.
fn inline_parts(
    pages: &folio_core::layout::Pages,
    wanted: &HashSet<SourceRef>,
    scale: (f64, f64),
) -> InlineParts {
    /// A part's shapes with where each stands on the page, in points, and
    /// the union of their points.
    struct Found {
        source: SourceRef,
        page: usize,
        shapes: Vec<(folio_component::Shape, (f64, f64))>,
        union: (f64, f64, f64, f64),
    }
    fn walk(
        fragment: &Fragment,
        origin: folio_component::Point,
        page: usize,
        wanted: &HashSet<SourceRef>,
        out: &mut Vec<Found>,
    ) {
        // The parts of this fragment's own line.
        let mut own: Vec<Found> = Vec::new();
        for (at, item) in &fragment.items {
            match item {
                FragmentItem::Group(group) => walk(group, origin + *at, page, wanted, out),
                FragmentItem::Shape { shape, source, .. } if wanted.contains(source) => {
                    let Some((x0, y0, x1, y1)) = path_bounds(&shape.path) else {
                        continue;
                    };
                    let (dx, dy) = ((origin.x + at.x).to_pt(), (origin.y + at.y).to_pt());
                    let (x0, y0, x1, y1) = (x0 + dx, y0 + dy, x1 + dx, y1 + dy);
                    let touching = own.iter_mut().rev().find(|f| {
                        f.source == *source && x0 <= f.union.2 + 0.01 && x1 >= f.union.0 - 0.01
                    });
                    match touching {
                        Some(f) => {
                            let u = f.union;
                            f.union = (u.0.min(x0), u.1.min(y0), u.2.max(x1), u.3.max(y1));
                            f.shapes.push((shape.clone(), (dx, dy)));
                        }
                        None => own.push(Found {
                            source: *source,
                            page,
                            shapes: vec![(shape.clone(), (dx, dy))],
                            union: (x0, y0, x1, y1),
                        }),
                    }
                }
                _ => {}
            }
        }
        out.extend(own);
    }
    let mut found = Vec::new();
    for (i, page) in pages.pages.iter().enumerate() {
        walk(
            &page.fragment,
            folio_component::Point::zero(),
            i,
            wanted,
            &mut found,
        );
    }
    let mut out: InlineParts = HashMap::new();
    for part in found {
        let parts = out.entry(part.source).or_default();
        let (x0, y0, x1, y1) = part.union;
        let origin = folio_component::Point::new(Abs::pt(x0) * scale.0, Abs::pt(y0) * scale.1);
        let size =
            folio_component::Size::new(Abs::pt(x1 - x0) * scale.0, Abs::pt(y1 - y0) * scale.1);
        let emu = |x: f64, y: f64| -> folio_ooxml::shapes::Pt {
            (
                ((x - x0) * scale.0 * EMU_PER_PT).round() as i64,
                ((y - y0) * scale.1 * EMU_PER_PT).round() as i64,
            )
        };
        let paths = part
            .shapes
            .iter()
            .map(|(shape, (dx, dy))| {
                let at = |p: folio_component::Point| emu(p.x.to_pt() + dx, p.y.to_pt() + dy);
                let segments = shape
                    .path
                    .0
                    .iter()
                    .map(|item| match *item {
                        folio_component::PathItem::MoveTo(p) => {
                            folio_ooxml::shapes::Segment::Move(at(p))
                        }
                        folio_component::PathItem::LineTo(p) => {
                            folio_ooxml::shapes::Segment::Line(at(p))
                        }
                        folio_component::PathItem::CubicTo(a, b, p) => {
                            folio_ooxml::shapes::Segment::Cubic(at(a), at(b), at(p))
                        }
                        folio_component::PathItem::ClosePath => folio_ooxml::shapes::Segment::Close,
                    })
                    .collect();
                folio_ooxml::shapes::Path {
                    segments,
                    filled: shape.fill.is_some(),
                    stroked: shape.stroke.is_some(),
                }
            })
            .collect();
        parts.push(InlinePart {
            page: part.page,
            frame: frame_of(origin, size),
            paths,
        });
    }
    out
}

/// Says that a text stands at the top of its box where the slide's layout
/// aligns its placeholder's text (D-1969-1), which it would follow.
fn top_against_layout(slide: &mut DeckSlide, layouts: &[Layout]) {
    let Some(layout) = layouts.get(slide.layout) else {
        return;
    };
    let aligns = |kind: &PlaceholderKind| {
        let mut own = layout.placeholders.iter().filter(|p| p.kind == *kind);
        own.any(|p| p.anchor.is_some())
    };
    let areas = slide.areas.iter_mut().map(|area| {
        let kind = PlaceholderKind::Other(area.name.clone());
        (kind, &mut area.body)
    });
    let title = slide.title.as_mut().map(|t| (PlaceholderKind::Title, t));
    let body = slide.body.as_mut().map(|b| (PlaceholderKind::Body, b));
    for (kind, text) in title.into_iter().chain(body).chain(areas) {
        if text.anchor.is_none() && aligns(&kind) {
            text.anchor = Some(folio_ooxml::deck::Anchor::Top);
        }
    }
}

/// How much higher than each layout says the text of its placeholder of `kind`
/// starts on most of its slides under the `master`th
/// master, in EMU (D-1969-1), whose slides follow that layout then: the others
/// keep boxes of their own. Body text below something else, such as a picture,
/// starts where that ends, and says nothing of its layout, nor does text on a
/// slide that has no title above it. A layout without
/// slides takes what most of the master's do, where that is about where their
/// layouts say, but for the room that a title's line spacing leaves above it,
/// at the master's title size `size` where its text has none. `own` is where
/// the text stands in a deck without layouts.
fn raises(
    kind: &PlaceholderKind,
    slides: &mut [DeckSlide],
    layouts: &[Layout],
    (own, size): (Option<Frame>, Option<u32>),
    master: usize,
) -> Vec<folio_ooxml::deck::Raise> {
    let title = *kind == PlaceholderKind::Title;
    let area = |slide: &DeckSlide| match kind {
        PlaceholderKind::Other(name) => {
            (slide.areas.iter()).position(|area| area.name == *name && area.placeholder.is_some())
        }
        _ => None,
    };
    let text = |slide: &DeckSlide| {
        let text = match kind {
            PlaceholderKind::Title => slide.title.as_ref(),
            PlaceholderKind::Body => slide.body.as_ref(),
            _ => area(slide).map(|n| &slide.areas[n].body),
        };
        text.map(|text| (text.anchor, text.grows))
    };
    let top = |anchor| matches!(anchor, None | Some(folio_ooxml::deck::Anchor::Top));
    let placed = |slide: &DeckSlide| match kind {
        PlaceholderKind::Title => slide.title_frame,
        PlaceholderKind::Body => slide.body_frame,
        _ => (area(slide).map(|n| &slide.areas[n]))
            .filter(|area| area.moved)
            .map(|area| area.frame),
    };
    let foot = |f: Frame| f.y + f.height;
    let laid = |layout: usize| match layouts.get(layout) {
        Some(layout) => layout.frame(kind),
        None => own,
    };
    let raise = |slide: &DeckSlide| {
        let (anchor, grows) = text(slide)?;
        let laid = laid(slide.layout)?;
        let set = match placed(slide) {
            // Not body text in a box as tall as its columns (D-1902-1) or one
            // that the slide aligns.
            Some(set) if title || (!grows && top(anchor)) => set,
            // One without a box of its own stands where the layout says.
            None if !grows && top(anchor) => laid,
            _ => return None,
        };
        // Nor a text in another place, such as another area.
        let alike = (set.x, set.width, foot(set)) == (laid.x, laid.width, foot(laid));
        alike.then_some(laid.y - set.y)
    };
    let below_others = |slide: &DeckSlide| {
        let pictures = slide.pictures.iter().map(|(_, frame)| *frame);
        let mut others = slide.shapes.iter().map(native::frame_of).chain(pictures);
        !title
            && placed(slide).is_some_and(|set| {
                others.any(|f| f.y < set.y && f.x < set.x + set.width && set.x < f.x + f.width)
            })
    };
    // The least of those as common.
    let most = |raises: &mut dyn Iterator<Item = i64>| {
        let mut counts: BTreeMap<i64, usize> = BTreeMap::new();
        for raise in raises {
            *counts.entry(raise).or_default() += 1;
        }
        let common = counts
            .into_iter()
            .max_by_key(|(raise, count)| (*count, std::cmp::Reverse(raise.abs())));
        common.map(|(raise, _)| raise)
    };
    let of_master = |slide: &&DeckSlide| slide.master == master && text(slide).is_some();
    // Text on a slide without the title its layout has a place for starts
    // where the title would be.
    let untitled = |slide: &DeckSlide| {
        let layout = layouts.get(slide.layout);
        !title
            && slide.title.is_none()
            && layout.is_none_or(|l| l.frame(&PlaceholderKind::Title).is_some())
    };
    let says = |slide: &&DeckSlide| of_master(slide) && !below_others(slide) && !untitled(slide);
    // What a title's first line has above it for its spacing.
    let spaced = |slide: &DeckSlide| {
        let line = slide.title.as_ref().filter(|_| title);
        let line = line.and_then(|text| text.paragraphs.first());
        let Some((line, percent)) = line.and_then(|line| Some((line, line.line_percent?))) else {
            return 0;
        };
        let sizes = line.runs.iter().filter_map(|run| run.style.size.or(size));
        let single = 1.2 * f64::from(sizes.max().unwrap_or(0)) / 100.0;
        emu(Abs::pt(
            EXACT_DROP * single * (percent_share(percent) - 1.0),
        ))
    };
    let near = most(
        &mut (slides.iter().filter(says))
            .filter_map(|slide| Some((raise(slide)?, spaced(slide))))
            .filter(|(raise, spaced)| (raise - spaced).abs() <= OPENS)
            .map(|(raise, _)| raise),
    );
    let raises: Vec<i64> = (0..layouts.len().max(1))
        .map(|n| {
            // One whose rule aligns its text sets it in its own area.
            let placeholders = layouts.get(n).map(|l| l.placeholders.iter());
            let mut aligned = placeholders
                .into_iter()
                .flatten()
                .filter(|p| p.kind == *kind);
            if aligned.any(|p| p.anchor.is_some()) {
                return 0;
            }
            let on = || slides.iter().filter(says).filter(|s| s.layout == n);
            match slides.iter().filter(of_master).any(|s| s.layout == n) {
                true => most(&mut on().filter_map(raise)),
                false => near,
            }
            .unwrap_or(0)
        })
        .collect();
    for slide in slides.iter_mut().filter(|s| s.master == master) {
        let common = raises.get(slide.layout).copied().unwrap_or(0);
        let frame = if raise(slide).is_some_and(|own| (own - common).abs() <= TEXT_SLACK) {
            None
        } else if common != 0
            && placed(slide).is_none()
            && let Some((anchor, _)) = text(slide)
            && (!title || !top(anchor))
        {
            // A title that PowerPoint aligns, and body text in its layout's
            // place, stand so in the layout's own area.
            laid(slide.layout)
        } else {
            continue;
        };
        match kind {
            PlaceholderKind::Title => slide.title_frame = frame,
            PlaceholderKind::Body => slide.body_frame = frame,
            _ => {
                if let Some(n) = area(slide) {
                    slide.areas[n].moved = frame.is_some();
                }
            }
        }
    }
    (raises.into_iter().enumerate())
        .filter(|(_, by)| *by != 0)
        .map(|(layout, by)| folio_ooxml::deck::Raise {
            layout,
            kind: kind.clone(),
            by,
        })
        .collect()
}

/// The body text on the slides of the `master`th master that takes its style
/// from it.
fn body_texts<'a>(
    slides: &'a mut [DeckSlide],
    layouts: &'a [Layout],
    master: usize,
) -> Vec<&'a mut TextBody> {
    slides
        .iter_mut()
        .filter(|slide| slide.master == master)
        .flat_map(|slide| {
            // Text in a box of its own does not follow the master.
            let layout = layouts.get(slide.layout);
            let follows = layout.is_none_or(|l| l.frame(&PlaceholderKind::Body).is_some());
            let areas = slide.areas.iter_mut();
            let held = areas.filter(|area| area.placeholder.is_some());
            let body = slide.body.iter_mut().filter(move |_| follows);
            body.chain(held.map(|area| &mut area.body))
        })
        .collect()
}

/// The spacing of the lines of most paragraphs of the body `texts` of a
/// master's slides that are not in single spacing, in thousandths of a percent
/// of it, taken off those that have it; `None` where all are. The others say
/// theirs, single spacing too.
fn common_lines(mut texts: Vec<&mut TextBody>) -> Option<u32> {
    let mut counts: BTreeMap<u32, usize> = BTreeMap::new();
    let paragraphs = texts.iter().flat_map(|text| &text.paragraphs);
    for paragraph in paragraphs.filter(|p| p.line_spacing.is_none()) {
        let percent = paragraph.line_percent.unwrap_or(SINGLE);
        *counts.entry(percent).or_default() += 1;
    }
    // New text takes it: not the single spacing of paragraphs with formulas,
    // unless all have it. The smallest of those as common.
    let (common, _) = counts
        .into_iter()
        .max_by_key(|(percent, count)| (*percent != SINGLE, *count, std::cmp::Reverse(*percent)))?;
    for paragraph in texts.iter_mut().flat_map(|text| &mut text.paragraphs) {
        let percent = paragraph.line_percent.unwrap_or(SINGLE);
        paragraph.line_percent = (percent != common).then_some(percent);
    }
    (common != SINGLE).then_some(common)
}

/// Gives the title style of the `n`th master the spacing most of its slides'
/// titles have, and a layout's title what most of its own have where that is
/// another, and takes both off the titles (D-2014-1). As in [`title_looks`],
/// which gave the styles their sizes, each slide of the document counts once
/// (`groups`), and a title that mixes two spacings does not count; of two as
/// common, it is the one of titles in the style's size.
fn title_lines(
    master: &mut Master,
    slides: &mut [DeckSlide],
    layouts: &[Layout],
    groups: &[(usize, std::ops::Range<usize>, usize)],
    n: usize,
) {
    use folio_ooxml::deck::LayoutTitle;
    let count = layouts.len().max(1);
    let own_size = |layout| {
        let own = master.layout_titles.iter().find(|own| own.layout == layout);
        own.and_then(|own| own.style.size).or(master.title.size)
    };
    let sizes: Vec<Option<u32>> = (0..count).map(own_size).collect();
    // A title in a box of its own does not follow the master.
    let follows = |slide: &DeckSlide| {
        let layout = layouts.get(slide.layout);
        slide.master == n && layout.is_none_or(|l| l.frame(&PlaceholderKind::Title).is_some())
    };
    // Each title's layout, spacing and size.
    let counted: Vec<(usize, u32, Option<u32>)> = groups
        .iter()
        .filter_map(|(_, range, _)| {
            let mut slides = slides.get(range.clone())?.iter();
            let slide = slides.find(|s| s.title.is_some())?;
            let title = slide.title.as_ref().filter(|_| follows(slide))?;
            let paragraphs = title.paragraphs.iter();
            // Not the single spacing of titles with formulas.
            let mut spaced = paragraphs.filter_map(|p| {
                let percent = p.line_percent.filter(|percent| *percent != SINGLE)?;
                p.line_spacing.is_none().then_some((p, percent))
            });
            let (first, percent) = spaced.next()?;
            let size = first.runs.first().and_then(|run| run.style.size);
            let size = size.or(sizes.get(slide.layout).copied().flatten());
            let alike = spaced.all(|(_, other)| other == percent);
            alike.then_some((slide.layout, percent, size))
        })
        .collect();
    let most = |on: Option<usize>, size: Option<u32>| {
        let mut counts: BTreeMap<u32, (usize, usize)> = BTreeMap::new();
        for (layout, percent, own) in &counted {
            if on.is_none_or(|on| on == *layout) {
                let (all, sized) = counts.entry(*percent).or_default();
                *all += 1;
                *sized += usize::from(*own == size);
            }
        }
        let common = counts
            .into_iter()
            .max_by_key(|(percent, count)| (*count, std::cmp::Reverse(*percent)));
        common.map(|(percent, _)| percent)
    };
    let common = most(None, master.title.size);
    let looks: Vec<Option<u32>> = (0..count)
        .map(|layout| most(Some(layout), sizes[layout]).or(common))
        .collect();
    for slide in slides.iter_mut().filter(|s| follows(s)) {
        let style = looks.get(slide.layout).copied().flatten().or(common);
        let paragraphs = slide.title.iter_mut().flat_map(|t| &mut t.paragraphs);
        for paragraph in paragraphs.filter(|p| p.line_spacing.is_none()) {
            let percent = paragraph.line_percent.unwrap_or(SINGLE);
            paragraph.line_percent = (percent != style.unwrap_or(SINGLE)).then_some(percent);
        }
    }
    master.title_line_percent = common;
    for (layout, percent) in looks.into_iter().enumerate() {
        let Some(percent) = percent.filter(|_| percent != common) else {
            continue;
        };
        let titles = &mut master.layout_titles;
        match titles.iter_mut().find(|own| own.layout == layout) {
            Some(own) => own.line_percent = Some(percent),
            None => titles.push(LayoutTitle {
                layout,
                style: TextStyle::default(),
                align: None,
                line_percent: Some(percent),
            }),
        }
    }
}

/// The space above most paragraphs of the body text on the slides of the
/// `master`th master, in hundredths of a point, taken off those that have
/// it; `None` where most have none.
fn common_space(slides: &mut [DeckSlide], layouts: &[Layout], master: usize) -> Option<u32> {
    let mut counts: BTreeMap<u32, usize> = BTreeMap::new();
    let mut texts = body_texts(slides, layouts, master);
    let paragraphs = |text: &&mut TextBody| -> Vec<u32> {
        let written = text.paragraphs.iter().filter(|p| p.space_before.is_none());
        written.filter_map(|p| p.own_space).collect()
    };
    for space in texts.iter().flat_map(paragraphs) {
        *counts.entry(space).or_default() += 1;
    }
    // The smallest of those as common.
    let (common, _) = counts
        .into_iter()
        .max_by_key(|(space, count)| (*count, std::cmp::Reverse(*space)))?;
    for paragraph in texts.iter_mut().flat_map(|text| &mut text.paragraphs) {
        if paragraph.own_space == Some(common) {
            paragraph.own_space = None;
        }
    }
    (common > 0).then_some(common)
}

/// A title's look, the properties its master and layout may hold for it: the
/// font, size, colour, weight, italics and capitals, all said, and the
/// alignment.
type TitleLook = (TextStyle, folio_ooxml::deck::Align);

/// Gives the title style of the `master`th master what most of its slides'
/// titles have, and a layout's title what most of its own have beyond that,
/// and takes both off the titles, which say only what differs (D-1996-1): a
/// slide added in PowerPoint then has a title as the deck's own, and a change
/// of the master reaches them. Each slide of the document counts once, by the
/// first of the slides it makes (`groups`). `align` is how the master says
/// its titles are aligned.
fn title_looks(
    (master, align): (&mut Master, folio_ooxml::deck::Align),
    slides: &mut [DeckSlide],
    layouts: &[Layout],
    groups: &[(usize, std::ops::Range<usize>, usize)],
    n: usize,
) {
    use folio_ooxml::deck::{Align, LayoutTitle};
    // A title in a text box of its own takes the master's style, which the
    // writer repeats on it, but no alignment and nothing of a layout.
    let follows = |slide: &DeckSlide| {
        let layout = layouts.get(slide.layout);
        layout.is_none_or(|l| l.frame(&PlaceholderKind::Title).is_some())
    };
    let declared: TitleLook = (all_said(&master.title_on(0)), align);
    let counted: Vec<(usize, Vec<TitleLook>)> = groups
        .iter()
        .filter_map(|(_, range, _)| {
            slides
                .get(range.clone())?
                .iter()
                .find(|s| s.title.is_some())
        })
        .filter(|slide| slide.master == n && follows(slide))
        .map(|slide| {
            let paragraphs = slide.title.iter().flat_map(|title| &title.paragraphs);
            let runs = paragraphs.flat_map(|p| {
                let align = p.align.unwrap_or(Align::Start);
                // Not a space that keeps room for something.
                let text = p.runs.iter().filter(|run| !run.text.trim().is_empty());
                text.map(move |run| (run, align))
            });
            let look =
                |(run, align): (&DeckRun, _)| (all_said(&merge(&run.style, &declared.0)), align);
            (slide.layout, runs.map(look).collect())
        })
        .collect();
    let all: Vec<&[TitleLook]> = counted.iter().map(|(_, title)| &**title).collect();
    let common = common_look(&all, &declared);
    // Only what the master's style does not say already.
    master.title = merge(&diff(&common.0, &declared.0), &master.title);
    master.title_align = (common.1 != Align::Start).then_some(common.1);
    let looks: Vec<TitleLook> = (0..layouts.len().max(1))
        .map(|layout| {
            let own = counted.iter().filter(|(on, _)| *on == layout);
            let own: Vec<&[TitleLook]> = own.map(|(_, title)| &**title).collect();
            common_look(&own, &common)
        })
        .collect();
    master.layout_titles = looks
        .iter()
        .enumerate()
        .filter(|(_, look)| **look != common)
        .map(|(layout, look)| LayoutTitle {
            layout,
            style: diff(&look.0, &common.0),
            align: (look.1 != common.1).then_some(look.1),
            line_percent: None,
        })
        .collect();
    for slide in slides.iter_mut().filter(|s| s.master == n) {
        let follows = follows(slide);
        let look = looks.get(slide.layout).filter(|_| follows);
        let (style, align) = look.unwrap_or(&common);
        for paragraph in slide.title.iter_mut().flat_map(|t| &mut t.paragraphs) {
            for run in &mut paragraph.runs {
                run.style = diff(&all_said(&merge(&run.style, &declared.0)), style);
            }
            for math in &mut paragraph.math {
                // A formula in bold text or in capitals stays as it is.
                let off = |on: Option<bool>| (on == Some(true)).then_some(false);
                math.style.bold = math.style.bold.or(off(style.bold));
                math.style.caps = math.style.caps.or(off(style.caps));
            }
            if !follows {
                continue;
            }
            let own = paragraph.align.unwrap_or(Align::Start);
            paragraph.align = (own != *align).then_some(own);
            // The master's title style has no marker and no indent.
            if paragraph.bullet == Bullet::None
                && paragraph.level == 0
                && paragraph.hang.is_none()
                && paragraph.inset.0 <= 0
                && !paragraph.hidden
            {
                paragraph.bullet = Bullet::Inherit;
            }
        }
    }
}

/// `style` with what it leaves out said: not bold, not italic, no capitals.
fn all_said(style: &TextStyle) -> TextStyle {
    TextStyle {
        bold: Some(style.bold == Some(true)),
        italic: Some(style.italic == Some(true)),
        caps: Some(style.caps == Some(true)),
        ..style.clone()
    }
}

/// For each property of a look, what most of `titles` have, each the looks of
/// its runs, those with one value in all of them: `base`'s where as many have
/// it, else the first of those as common.
fn common_look(titles: &[&[TitleLook]], base: &TitleLook) -> TitleLook {
    fn most<T: PartialEq + Clone>(
        titles: &[&[TitleLook]],
        base: &TitleLook,
        of: impl Fn(&TitleLook) -> &T,
    ) -> T {
        let mut counts: Vec<(&T, usize)> = vec![(of(base), 0)];
        for title in titles {
            let Some(value) = title.first().map(&of) else {
                continue;
            };
            if title.iter().any(|look| of(look) != value) {
                continue;
            }
            match counts.iter_mut().find(|(other, _)| *other == value) {
                Some((_, count)) => *count += 1,
                None => counts.push((value, 1)),
            }
        }
        let most = counts.iter().map(|(_, count)| *count).max();
        let found = counts.iter().find(|(_, count)| Some(*count) == most);
        found.map_or_else(|| of(base).clone(), |(value, _)| (*value).clone())
    }
    let style = TextStyle {
        font: most(titles, base, |(style, _)| &style.font),
        size: most(titles, base, |(style, _)| &style.size),
        color: most(titles, base, |(style, _)| &style.color),
        bold: most(titles, base, |(style, _)| &style.bold),
        italic: most(titles, base, |(style, _)| &style.italic),
        caps: most(titles, base, |(style, _)| &style.caps),
        ..base.0.clone()
    };
    (style, most(titles, base, |(_, align)| align))
}

/// The box around a path's points, in points; `None` for an empty path.
fn path_bounds(path: &folio_component::Path) -> Option<(f64, f64, f64, f64)> {
    let mut points = path.0.iter().flat_map(|item| match *item {
        folio_component::PathItem::MoveTo(p) | folio_component::PathItem::LineTo(p) => vec![p],
        folio_component::PathItem::CubicTo(a, b, p) => vec![a, b, p],
        _ => Vec::new(),
    });
    let first = points.next()?;
    let start = (
        first.x.to_pt(),
        first.y.to_pt(),
        first.x.to_pt(),
        first.y.to_pt(),
    );
    Some(points.fold(start, |(x0, y0, x1, y1), p| {
        let (x, y) = (p.x.to_pt(), p.y.to_pt());
        (x0.min(x), y0.min(y), x1.max(x), y1.max(y))
    }))
}

/// An element's backdrop, with the provenance of what it draws, which the
/// walk names before layout sizes it.
struct Backdrop {
    drawn: std::sync::Arc<folio_core::text::TextBackdrop>,
    /// The element's name, which names the group.
    name: String,
    /// The element's own provenance.
    id: ProvenanceId,
    /// The provenance of each primitive, by its node and instance.
    ids: HashMap<(Span, Location), ProvenanceId>,
    /// The element's own box, whose corners its grid keeps inside and
    /// whose borders lie over the grid; without borders where the element
    /// is written as grouped shapes, whose panel has them.
    boxed: Box<folio_core::layout::BlockBox>,
    /// The colour under it, the element's `background`; the panel of an
    /// element written as grouped shapes, which lies over it, has none.
    /// `None` where the panel of a grid or a cell below it has the colour.
    fill: Option<Rgb>,
    /// The slots `@export theme` maps, as which its box is written.
    slots: Rc<[(ColorSlot, Rgb)]>,
    /// The corners of its grid that a cell with none of its own follows.
    corners: Option<grid::Corners>,
    /// Its blocks whose ruled lines it draws, over all the rest of it.
    ruled: Vec<ruled::Ruled>,
    /// Whether the lines in its box change from step to step.
    relined: bool,
}

impl Backdrop {
    /// Whether ruled lines are all it draws.
    fn only_lines(&self) -> bool {
        let (grid, drawn) = self.drawn.layers();
        let drawn = drawn.is_some_and(|d| !d.items.is_empty());
        let plain = grid.is_none() && !drawn && self.fill.is_none();
        let side = Abs::pt(100.0);
        let borders = self.frame(folio_component::Size::new(side, side)).1;
        plain && borders.is_empty() && !self.ruled.is_empty()
    }

    /// The element's box, `size` large, as layout draws it: its outline
    /// filled with the colour under the backdrop, and its borders.
    fn frame(
        &self,
        size: folio_component::Size,
    ) -> (Option<folio_component::Shape>, Vec<folio_component::Shape>) {
        let mut boxed = (*self.boxed).clone();
        boxed.background = self.fill.map(|Rgb(r, g, b)| {
            folio_component::Paint::Solid(folio_component::Color { r, g, b, a: 255 })
        });
        let radii = boxed.radii(size, true, true);
        let mut shapes = folio_core::layout::rounded_shapes(&boxed, size, radii, true, true);
        // The filled outline comes first.
        let borders = shapes.split_off(usize::from(self.fill.is_some()));
        (shapes.pop(), borders)
    }

    /// Its shapes in the element's box, `laid`, as layout fits it: `None`
    /// where it draws nothing, an error where it holds what the shapes
    /// writer cannot write, which [`Backdrop::picture`] draws.
    fn shapes(
        &self,
        laid: &Fragment,
    ) -> Option<Result<Box<folio_ooxml::shapes::Drawing>, folio_ooxml::shapes::Fallback>> {
        let size = laid.size;
        // The element's own grid lies below what its template draws.
        let (grid, drawn) = self.drawn.layers();
        let resolved = drawn.and_then(|d| folio_core::layout::resolve_backdrop(&d, size));
        let mut under: Vec<_> = grid
            .iter()
            .flat_map(|grid| {
                let radii = self.boxed.radii(size, true, true);
                crate::office_shapes::background_grid(grid, size, radii, None, self.id)
            })
            .collect();
        let (fill, borders) = self.frame(size);
        // The box of an element that draws nothing else is still its to
        // draw.
        let boxed = fill.is_some() || !borders.is_empty();
        let lines = ruled::items(&self.ruled, laid, &self.slots);
        if resolved.is_none() && under.is_empty() && !boxed && lines.is_empty() {
            return None;
        }
        let mark = |shape: &folio_component::Shape, part: &str| {
            mark(shape, format!("{} {part}", self.name), self.id, &self.slots)
        };
        under.splice(0..0, fill.and_then(|s| mark(&s, "background")));
        under.extend(borders.iter().filter_map(|s| mark(s, "border")));
        let (resolved, origin) = resolved.unwrap_or_else(|| {
            (
                folio_core::layout::resolved::ResolvedDrawing::empty(),
                folio_component::Point::zero(),
            )
        });
        let fallback = self.id;
        let mut id = |span: Span, location: Location| {
            self.ids.get(&(span, location)).copied().unwrap_or(fallback)
        };
        let mut label = |_: &folio_core::layout::resolved::ResolvedLabel| None;
        let mut drawing = crate::office_shapes::drawing(
            &resolved,
            size,
            origin,
            &format!("{} backdrop", self.name),
            self.id,
            &mut crate::office_shapes::Names {
                id: &mut id,
                label: &mut label,
            },
        );
        drawing.items.splice(0..0, under);
        drawing.items.extend(lines);
        Some(match folio_ooxml::shapes::coverage(&drawing) {
            Ok(()) => Ok(Box::new(drawing)),
            Err(uncovered) => Err(folio_ooxml::shapes::Fallback {
                element: self.name.clone(),
                uncovered,
            }),
        })
    }

    /// A picture of it alone in the element's box, `laid`, at `frame`.
    fn picture(&self, laid: &Fragment, frame: Frame, render: &mut Render<'_>) -> Option<Shape> {
        let size = laid.size;
        let mut fragment = Fragment::new(size);
        let source = folio_core::span_map::source_ref(Span::detached());
        let mark = |fragment: &mut Fragment, shape| {
            let item = FragmentItem::shape(shape, source);
            fragment.push(folio_component::Point::zero(), item);
        };
        let (fill, borders) = self.frame(size);
        if let Some(fill) = fill {
            mark(&mut fragment, fill);
        }
        let (grid, drawn) = self.drawn.layers();
        if let Some(grid) = grid {
            let radii = self.boxed.radii(size, true, true);
            let lines = folio_core::layout::background_grid(&grid, size, radii);
            fragment.items.extend(lines);
        }
        for border in borders {
            mark(&mut fragment, border);
        }
        if let Some(drawn) = drawn {
            fragment
                .items
                .extend(folio_core::layout::backdrop_items(&drawn, size));
        }
        for (_, lines) in ruled::shapes(&self.ruled, laid) {
            mark(&mut fragment, lines);
        }
        let image = render.export(&fragment, "")?;
        Some(Shape::Picture {
            frame,
            picture: DeckPicture {
                image,
                width: frame.width,
                height: frame.height,
                alt: String::new(),
                provenance: self.id,
                clip: None,
            },
        })
    }

    /// Its shapes, or where it cannot be shapes its picture, reported, at
    /// `frame` for the element's box, `laid`.
    fn placed(&self, laid: &Fragment, frame: Frame, render: &mut Render<'_>) -> Option<Shape> {
        ruled::note(&self.ruled, laid, render);
        match self.shapes(laid)? {
            Ok(drawing) => Some(Shape::Drawing { frame, drawing }),
            Err(fallback) => {
                render.pictures.push(fallback);
                self.picture(laid, frame, render)
            }
        }
    }
}

/// A shape of a backdrop, in the coordinates of its box, its colours those of
/// the theme's `slots` where they are one's.
fn mark(
    shape: &folio_component::Shape,
    name: String,
    id: ProvenanceId,
    slots: &[(ColorSlot, Rgb)],
) -> Option<folio_ooxml::shapes::Item> {
    let scheme = |color: &mut folio_ooxml::shapes::Rgba| {
        let slot = slots.iter().find(|(_, c)| *c == color.rgb);
        color.slot = slot.map(|(slot, _)| *slot);
    };
    let at = |p: folio_component::Point| (emu(p.x), emu(p.y));
    let mut shape = crate::office_shapes::mark_shape(shape, name, id, &at)?;
    shape.fill.iter_mut().for_each(scheme);
    shape.line.iter_mut().for_each(|l| scheme(&mut l.color));
    Some(folio_ooxml::shapes::Item::Shape(shape))
}

/// The header of a [`Grouped`] element.
struct GroupHeader {
    /// Its text and look.
    text: BoxedText,
    look: Look,
    /// The boxes its blocks draw.
    inner: Vec<InnerBox>,
    /// The cells of its rows, where it draws boxes.
    cells: Vec<RowCell>,
    /// Whether it, or a block in it, keeps a space in place of its content
    /// (SPEC §6.3), so that it takes room without text.
    keeps_space: bool,
    /// Where its text starts down the slide for its first line to stand
    /// where layout sets it.
    top: Option<i64>,
}

impl GroupHeader {
    /// The block of its first paragraph.
    fn owner(&self) -> Option<Location> {
        let first = |cell: &&RowCell| cell.before == 0;
        let mut above = self.cells.iter().take_while(first);
        above
            .find_map(|cell| cell.text.owners.first())
            .or(self.text.owners.first())
            .or_else(|| self.cells.iter().find_map(|c| c.text.owners.first()))
            .copied()
    }
}

/// What [`FreeKind::Group`] holds.
struct Grouped {
    /// What the element is, which names the group.
    name: String,
    /// The header; `None` for a block in the margin without one.
    header: Option<GroupHeader>,
    /// The body's text and the element's look.
    text: BoxedText,
    look: Look,
    /// The boxes that blocks of the body draw, and the cells of its rows
    /// where it has some (#2061).
    inner: Vec<InnerBox>,
    cells: Vec<RowCell>,
    /// Where its text starts down the slide for its first line to stand
    /// where layout sets it.
    top: Option<i64>,
    /// The element's backdrop, behind its panels.
    backdrop: Option<Backdrop>,
    /// The blocks in it whose ruled lines it draws, behind its text.
    ruled: Vec<ruled::Ruled>,
    /// The slots `@export theme` maps, as which they are written.
    slots: Rc<[(ColorSlot, Rgb)]>,
}

impl Grouped {
    /// The blocks that hold its text, its header's too.
    fn owners(&self) -> impl Iterator<Item = Location> + '_ {
        let head = self.header.iter().flat_map(|header| {
            // One without boxes stands by its first line.
            let first = header.owner().filter(|_| header.inner.is_empty());
            let boxed = !header.inner.is_empty();
            let all = header.text.all_owners(&header.cells);
            first.into_iter().chain(all.filter(move |_| boxed))
        });
        self.text.all_owners(&self.cells).chain(head)
    }
}

/// How a block's box looks: its background, borders and padding, in EMU.
#[derive(Debug, Clone, Default)]
struct Look {
    fill: Option<Color>,
    /// Top, right, bottom, left.
    borders: [Option<folio_ooxml::deck::Outline>; 4],
    /// How far in its text starts, its borders and padding: left, top,
    /// right, bottom.
    padding: [i64; 4],
    /// The radii of its corners (`border-radius`, SPEC §7.2).
    radius: [folio_core::layout::Radius; 4],
}

impl Look {
    /// The look of a block's box, its colours as they show over `under`,
    /// the opaque colour beneath it.
    fn of(props: &Properties, block: &TextBlock, under: Rgb) -> Self {
        Self::styled(props, &block.style, block.span, under)
    }

    /// A translucent colour as it shows over `under`, so that the text on
    /// it reads as it does in the PDF; `None` for a transparent one.
    fn solid(paint: &folio_component::Paint, under: Rgb) -> Option<Color> {
        match paint {
            folio_component::Paint::Solid(c) if c.a == 0 => None,
            folio_component::Paint::Solid(c) => {
                let a = u32::from(c.a);
                let over = |v: u8, u: u8| {
                    ((u32::from(v) * a + u32::from(u) * (255 - a) + 127) / 255) as u8
                };
                Some(Color::Rgb(Rgb(
                    over(c.r, under.0),
                    over(c.g, under.1),
                    over(c.b, under.2),
                )))
            }
        }
    }

    /// A border or rule as PowerPoint's outline.
    fn outline(
        side: &Option<folio_component::Stroke>,
        under: Rgb,
    ) -> Option<folio_ooxml::deck::Outline> {
        let s = side.as_ref()?;
        // A dash pattern as PowerPoint's nearest: dots where the dashes are
        // no longer than the line is wide.
        let dash = s.dash.as_ref().map(|d| match d.array.first() {
            Some(on) if *on <= s.thickness => folio_ooxml::deck::LineDash::Dot,
            _ => folio_ooxml::deck::LineDash::Dash,
        });
        Some(folio_ooxml::deck::Outline {
            color: Self::solid(&s.paint, under)?,
            width: emu(s.thickness),
            dash,
        })
    }

    /// The look of a box in `style`, as [`Look::of`].
    fn styled(props: &Properties, style: &ComputedStyle, span: Span, under: Rgb) -> Self {
        let boxed = folio_core::layout::BlockBox::for_office(style, props, span);
        let solid = |paint: &folio_component::Paint| Self::solid(paint, under);
        let outline = |side: &Option<folio_component::Stroke>| Self::outline(side, under);
        let b = &boxed.border;
        let p = &boxed.padding;
        // A border takes up its width inside the box, before the padding.
        let inside = |side: &Option<folio_component::Stroke>, pad: Abs| {
            emu(pad) + side.as_ref().map_or(0, |s| emu(s.thickness))
        };
        Self {
            fill: boxed.background.as_ref().and_then(solid),
            borders: [
                outline(&b.top),
                outline(&b.right),
                outline(&b.bottom),
                outline(&b.left),
            ],
            padding: [
                inside(&b.left, p.left),
                inside(&b.top, p.top),
                inside(&b.right, p.right),
                inside(&b.bottom, p.bottom),
            ],
            radius: boxed.radius,
        }
    }

    /// The radii of its corners on a box `frame` large, in points, fitted
    /// to it (SPEC §7.2): a ratio of the box's shorter side.
    fn radii(&self, frame: Frame) -> folio_draw::Radii {
        let pt = |v: i64| v as f64 / EMU_PER_PT;
        let (w, h) = (pt(frame.width), pt(frame.height));
        if self.radius.iter().all(folio_core::layout::Radius::is_zero) {
            return [0.0; 4];
        }
        let side = Abs::pt(w.min(h).max(0.0));
        let r = self.radius.map(|r| r.resolve(side).to_pt());
        folio_draw::fit_radii(w, h, r)
    }

    /// Whether it has a fill or a border.
    fn draws(&self) -> bool {
        self.fill.is_some() || self.borders.iter().any(Option::is_some)
    }

    /// The look without its fill and borders.
    fn bare(&self) -> Self {
        Self {
            fill: None,
            borders: [None; 4],
            ..self.clone()
        }
    }

    /// The panels of this look at `frame` with its text, as [`Self::panel`]
    /// gives one: a second for the text where a marker hangs out of the box.
    fn text_panels(
        &self,
        frame: Frame,
        above: Option<i64>,
        body: TextBody,
        lines: &mut Vec<folio_ooxml::deck::Line>,
    ) -> Vec<folio_ooxml::deck::Panel> {
        if hangs_out(&body) == 0 || !self.draws() {
            return vec![self.panel(frame, above, body, lines)];
        }
        let own = self.panel(frame, None, TextBody::default(), lines);
        vec![own, self.bare().panel(frame, above, body, lines)]
    }

    /// A panel of this look at `frame`, with its text, which starts
    /// `above` from its top where that is given (below a header that
    /// stands inside its padding); borders that are not alike on all four
    /// sides are lines along its edges.
    fn panel(
        &self,
        frame: Frame,
        above: Option<i64>,
        mut body: TextBody,
        lines: &mut Vec<folio_ooxml::deck::Line>,
    ) -> folio_ooxml::deck::Panel {
        let [top, right, bottom, left] = self.borders;
        let whole = (top.is_some() && [right, bottom, left].iter().all(|s| *s == top))
            .then_some(top)
            .flatten();
        let radii = self.radii(frame);
        let rounded = !folio_draw::is_square(&radii);
        // Rounded corners with borders that are not alike: each run of
        // sides stroked alike a line along the middle of its border, round
        // the corners as layout draws it (SPEC §7.2).
        if whole.is_none() && rounded {
            use folio_ooxml::shapes::Segment;
            let pt = |v: i64| v as f64 / EMU_PER_PT;
            let to_emu = |p: folio_draw::Point| {
                (
                    frame.x + (p.x * EMU_PER_PT).round() as i64,
                    frame.y + (p.y * EMU_PER_PT).round() as i64,
                )
            };
            let sides = self.borders.map(|o| o.map(|o| (pt(o.width), o)));
            let sides = [0, 1, 2, 3].map(|i| sides[i].as_ref().map(|(w, o)| (*w, o)));
            for (path, i) in
                folio_draw::border_paths(pt(frame.width), pt(frame.height), radii, sides)
            {
                let Some(outline) = self.borders[i] else {
                    continue;
                };
                let mut segments = Vec::new();
                for el in path.elements() {
                    segments.push(match *el {
                        folio_draw::PathEl::MoveTo(p) => Segment::Move(to_emu(p)),
                        folio_draw::PathEl::LineTo(p) => Segment::Line(to_emu(p)),
                        folio_draw::PathEl::CurveTo(a, b, c) => {
                            Segment::Cubic(to_emu(a), to_emu(b), to_emu(c))
                        }
                        folio_draw::PathEl::QuadTo(_, p) => Segment::Line(to_emu(p)),
                        folio_draw::PathEl::ClosePath => Segment::Close,
                    });
                }
                let ends = |s: &Segment| match *s {
                    Segment::Move(p) | Segment::Line(p) | Segment::Cubic(_, _, p) => Some(p),
                    Segment::Close => None,
                };
                let from = segments
                    .first()
                    .and_then(ends)
                    .unwrap_or((frame.x, frame.y));
                let to = segments.iter().rev().find_map(ends).unwrap_or(from);
                lines.push(folio_ooxml::deck::Line {
                    from,
                    to,
                    outline,
                    path: segments,
                });
            }
        }
        // Layout draws a border inside the box and PowerPoint centres a
        // line on its path: each line runs half its width inside the edge.
        if whole.is_none() && !rounded {
            let (x0, y0) = (frame.x, frame.y);
            let (x1, y1) = (frame.x + frame.width, frame.y + frame.height);
            let half = |o: &folio_ooxml::deck::Outline| o.width / 2;
            for (i, side) in [top, right, bottom, left].into_iter().enumerate() {
                let Some(outline) = side else {
                    continue;
                };
                let h = half(&outline);
                let (from, to) = match i {
                    0 => ((x0, y0 + h), (x1, y0 + h)),
                    1 => ((x1 - h, y0), (x1 - h, y1)),
                    2 => ((x0, y1 - h), (x1, y1 - h)),
                    _ => ((x0 + h, y0), (x0 + h, y1)),
                };
                lines.push(folio_ooxml::deck::Line {
                    from,
                    to,
                    outline,
                    path: Vec::new(),
                });
            }
        }
        // A whole outline: the shape drawn half its width inside the box,
        // its insets that much smaller.
        let half = whole.map_or(0, |o| o.width / 2);
        let mut frame = Frame {
            x: frame.x + half,
            y: frame.y + half,
            width: (frame.width - 2 * half).max(0),
            height: (frame.height - 2 * half).max(0),
        };
        let [l, t, r, b] = self.padding;
        let inset = |v: i64| (v - half).max(0);
        // The shape's outline runs along the middle of the border, so its
        // corners are rounded by the radius less half the border.
        let radii = radii.map(|r| ((r * EMU_PER_PT).round() as i64 - half).max(0));
        let mut left = inset(l);
        // Its text starts before it where a marker hangs out of it: its
        // shape does where it draws nothing, and the marker stays inside
        // where it does ([`Self::text_panels`] sets them apart).
        let past = hangs_out(&body);
        if past > 0 {
            match self.fill.is_none() && whole.is_none() {
                true => (frame.x, frame.width) = (frame.x - past, frame.width + past),
                false => left = (left - past).max(0),
            }
            for paragraph in &mut body.paragraphs {
                paragraph.inset.0 += past;
            }
        }
        folio_ooxml::deck::Panel {
            frame,
            fill: self.fill,
            outline: whole,
            radii,
            // What its first line has above the text may be over its box.
            insets: [
                left,
                above.map_or(inset(t), |above| above - half),
                inset(r),
                inset(b),
            ],
            body,
            master_text: false,
        }
    }
}

/// How far out of the box a text starts the marker of its first line hangs:
/// that of a list item that starts with the box, which layout sets before it
/// (#2061).
fn hangs_out(body: &TextBody) -> i64 {
    let past = |p: &Paragraph| p.hang.map_or(0, |(start, gutter)| gutter - start);
    (body.paragraphs.iter().map(past).max()).map_or(0, |past| past.max(0))
}

/// What makes a deck's dynamic elements of its blocks.
struct DynamicHost<'c, 'a, 'f> {
    cx: &'c mut Cx<'a>,
    fonts: &'f ThemeFonts,
}

impl dynamic::Host for DynamicHost<'_, '_, '_> {
    fn id(&mut self, span: Span, location: Location) -> ProvenanceId {
        self.cx.id(span, location)
    }

    fn drawing(
        &mut self,
        object: &folio_core::text::TextObject,
        drawing: &folio_core::text::TextDrawing,
    ) -> dynamic::DrawingParts {
        let id = self.cx.id(object.span, object.location);
        // A step that changes it lays its slide out anew, as any drawing.
        self.cx.changes |= self.cx.step_changes(drawing);
        let native = self
            .cx
            .native(object, drawing, id, String::new(), self.fonts);
        (native.ids, native.labels)
    }

    fn pieces(&mut self, paragraph: usize) -> Option<Vec<folio_ooxml::shapes::Piece>> {
        self.cx.label_pieces(paragraph, self.fonts)
    }
}

impl<'a> Cx<'a> {
    /// How the instance at `location` of a component's element is written
    /// (SPEC §3.5): its target mapping, or for one its component maps
    /// itself without output of its own, the fallback it declares.
    fn mapping(&self, location: &Location) -> Option<Mapping> {
        let fallback = self.fallbacks.get(location).copied();
        fallback.or_else(|| self.mappings.and_then(|m| m.get(location)))
    }

    fn id(&mut self, span: Span, location: Location) -> ProvenanceId {
        // The same source as the last run's is the same id, so that runs
        // formatted alike join.
        if self.provenance.last() != Some(&(span, location)) {
            self.provenance.push((span, location));
        }
        ProvenanceId(self.provenance.len() as u32 - 1)
    }

    /// Notes a piece of text a run holds that names `source` as a whole,
    /// such as a formula's reading or a component's text
    /// ([`Made::pieces`]); a detached source stands for text that names no
    /// node, which the leak check counts as not shown.
    fn piece(&mut self, source: Span, location: Location, text: &str) {
        self.pieces.push(Piece {
            source,
            location,
            within: 0..usize::MAX,
            exact: false,
            text: text.into(),
        });
    }

    /// Those of `of` that are an element, hold it or are in it: the elements
    /// whose restyling may be a change of it.
    fn related(&self, element: Location, of: &[Location]) -> Vec<Location> {
        let within = |inner: Location, outer: Location| {
            let mut at = Some(inner);
            // A tree, so the walk ends at the root; bounded all the same.
            for _ in 0..=self.parents.len() {
                match at {
                    Some(here) if native::same_element(here, outer) => return true,
                    Some(here) => at = self.parents.get(&here).copied(),
                    None => return false,
                }
            }
            false
        };
        of.iter()
            .copied()
            .filter(|&at| within(element, at) || within(at, element))
            .collect()
    }

    /// The name of the element at `location`, for the export report.
    fn element_name(&self, location: Location) -> Option<String> {
        fn walk(node: &folio_core::style::StyledNode, out: &mut HashMap<Location, String>) {
            if let folio_core::style::NodeName::Element(name) = &node.name
                && node.location != Location::DETACHED
            {
                out.entry(node.location).or_insert_with(|| name.to_string());
            }
            for child in &node.children {
                walk(child, out);
            }
        }
        self.names
            .get_or_init(|| {
                let mut out = HashMap::new();
                walk(self.styled_root, &mut out);
                out
            })
            .get(&location)
            .cloned()
    }

    /// The style of the element at `location` on the step being written:
    /// its style on it where a `:step` rule restyles it or what it
    /// inherits (SPEC §10.4), else `style`, as the text stage set it.
    fn step_style<'s>(&'s self, location: Location, style: &'s ComputedStyle) -> &'s ComputedStyle {
        self.step
            .as_ref()
            .and_then(|step| step.restyled.get(&location))
            .unwrap_or(style)
    }

    /// Whether a formula is bold on the step being written (SPEC §8.2,
    /// D-2056-1): by its style there, in which a bold alert has its weight.
    fn math_bold(&self, math: &folio_core::text::TextMath) -> bool {
        let restyled = (self.step.as_ref()).and_then(|step| step.restyled.get(&math.location));
        restyled.map_or(math.settings.bold, |style| {
            folio_core::text::math_weight(&math.formula, style, self.props)
                .unwrap_or_else(|| run_style(self.props, style).bold == Some(true))
        })
    }

    /// The marker or trailer of the element at `location` whose text is in
    /// `style`, by its place below the element: `None` for its other text,
    /// and where they have the look of its element.
    fn part_of(&self, location: Location, style: &ComputedStyle) -> Option<EcoString> {
        let parts = self.part_styles.get_or_init(|| {
            let mut out = HashMap::new();
            part_styles(self.styled_root, "", &mut out);
            out
        });
        let mut parts = parts.get(&location)?.iter();
        let (path, _) = parts.find(|(_, part)| part == style)?;
        Some(path.clone())
    }

    /// How text of `location` in `style` is set on the step being written.
    /// At a moment, text of a part of its template keeps the part's own
    /// style, in the colour the element's states give where it has the
    /// element's.
    fn step_text(&self, location: Location, style: &ComputedStyle) -> TextStyle {
        if let Some(step) = &self.step
            && let Some(path) = self.part_of(location, style)
        {
            // A part's style is its own: the step's where a rule restyles
            // the part or what it inherits.
            let part = step.parts.get(&(location, path));
            return run_style(self.props, part.unwrap_or(style));
        }
        let now = run_style(self.props, self.step_style(location, style));
        let moment = self.step.as_ref().is_some_and(|step| step.moment);
        let Some(block) = self.blocks.get(&location).filter(|_| moment) else {
            return now;
        };
        if block.style == *style {
            return now;
        }
        let mut own = run_style(self.props, style);
        if own.color == run_style(self.props, &block.style).color {
            own.color = now.color;
        }
        own
    }

    /// The look of a block's box ([`Look::of`]) on the step being written.
    fn look_of(&self, block: &TextBlock, under: Rgb) -> Look {
        match block.part {
            Some(_) => Look::of(self.props, block, under),
            None => {
                let style = self.step_style(block.location, &block.style);
                Look::styled(self.props, style, block.span, under)
            }
        }
    }

    /// The family a run in `style` is written in, where Folio knows it:
    /// the master's title font for a template's part set as the title, the
    /// template's own where the run names no font of its own on a
    /// template, else the run's font or the one it takes from `base`.
    fn written_family(
        &self,
        style: &TextStyle,
        base: &TextStyle,
        fonts: &ThemeFonts,
    ) -> Option<String> {
        match &self.title_font {
            Some(family) => family.clone(),
            None if self.on_template && diff(style, base).font.is_none() => None,
            None => fonts.family(merge(style, base).font.as_ref()),
        }
    }

    /// The space above paragraph `index` of `block`, in hundredths of a
    /// point, where it starts the trailer below its element's content
    /// (SPEC §5.1, D-2054-1), whose element's own space is another.
    fn trailer_space(&self, block: &TextBlock, index: usize) -> Option<u32> {
        let trailer = (block.part.as_ref())
            .is_some_and(|part| part.as_str() == folio_core::style::TRAILER_PART);
        if !trailer
            || !matches!(block.children.first(), Some(TextFlow::Paragraph(i)) if *i == index)
        {
            return None;
        }
        let space = block
            .style
            .value(self.props, self.props.builtin("space-before"));
        Some(match space {
            Some(Value::Length(space)) => (space.to_pt() * 100.0).round().max(0.0) as u32,
            _ => 0,
        })
    }

    /// What the marker of a list item, set in `style`, has beyond `text`,
    /// the look of its paragraph's first run, on the step being written
    /// (SPEC §4.5, D-2050-1), as PowerPoint's bullet or number takes it.
    /// Its weight, slant and capitals are the text's there, and it has no
    /// tracking or shift, so where they differ, the export report says so.
    fn marker_look(
        &mut self,
        item: &TextBlock,
        style: &ComputedStyle,
        text: Option<&TextStyle>,
        fonts: &ThemeFonts,
    ) -> MarkerLook {
        // Without a rule for it, it follows its text, as PowerPoint has it.
        if *style == item.style {
            return MarkerLook::default();
        }
        let own = run_style(self.props, self.step_style(item.location, &item.style));
        let own = fonts.refer(&own);
        let text = text.map_or_else(|| own.clone(), |text| merge(text, &own));
        let marker = fonts.refer(&self.step_text(item.location, style));
        let set = |on: Option<bool>| on == Some(true);
        if set(marker.bold) != set(text.bold)
            || set(marker.italic) != set(text.italic)
            || set(marker.caps) != set(text.caps)
            || crate::docx::differ(
                self.props,
                style,
                &item.style,
                &["tracking", "features", "baseline-shift"],
            )
        {
            self.leaves_out("marker", item);
        }
        let size = match (marker.size, text.size) {
            (Some(own), Some(of)) if own != of && of > 0 => {
                Some(((u64::from(own) * 100 + u64::from(of) / 2) / u64::from(of)).min(400) as u32)
            }
            _ => None,
        };
        MarkerLook {
            color: marker.color.filter(|_| marker.color != text.color),
            size,
            font: marker.font.filter(|font| text.font.as_ref() != Some(font)),
        }
    }

    /// Notes a run of `text` that a step sets in `style` where the text
    /// stage set it in `plain`, which needs a face the text stage did not
    /// set it in: another family, or bold or italic where it was not
    /// ([`Made::stepped`]). Runs of the same family, weight and style
    /// share one entry.
    fn stepped(
        &mut self,
        style: &TextStyle,
        plain: &TextStyle,
        base: &TextStyle,
        text: &str,
        at: Span,
        fonts: &ThemeFonts,
    ) {
        let bold = merge(style, base).bold == Some(true);
        let italic = merge(style, base).italic == Some(true);
        // A title part's run is written in the master's title font,
        // whatever font a step gives it.
        let font = self.title_font.is_none() && style.font != plain.font;
        if !font
            && bold == (merge(plain, base).bold == Some(true))
            && italic == (merge(plain, base).italic == Some(true))
        {
            return;
        }
        let Some(family) = self.written_family(style, base, fonts) else {
            return;
        };
        let met = |e: &crate::docx::embed::Extra| {
            e.family == family && e.bold == bold && e.italic == italic
        };
        if !self.stepped.iter().any(met) {
            self.stepped.push(crate::docx::embed::Extra {
                family,
                bold,
                italic,
                text: text.to_owned(),
                span: Some(at),
            });
        }
    }

    /// What the step being written shows of the element at `location`:
    /// everything, without a step. Text after a pause in its paragraph is
    /// hidden by its place ([`Self::paused_from`]).
    fn shown(&self, location: Location) -> Shown {
        let Some(step) = &self.step else {
            return Shown::Visible(None);
        };
        let mut alert = None;
        let mut at = Some(location);
        let mut hidden = self.hiding > 0;
        // Up the tree: an element is not there, or hidden, with what holds
        // it; the nearest alert emphasises it.
        // A tree, so the walk ends at the root; bounded all the same.
        for _ in 0..=self.parents.len() {
            let Some(here) = at else { break };
            if step.absent.contains(&here) {
                return Shown::Absent;
            }
            hidden |= step.hidden.contains(&here);
            if alert.is_none()
                && let Some(effect) = step.alerted.get(&here)
            {
                alert = Some(effect.clone());
            }
            at = self.parents.get(&here).copied();
        }
        if hidden {
            Shown::Hidden
        } else {
            Shown::Visible(alert.flatten())
        }
    }

    /// Where in a paragraph's text the step being written starts hiding
    /// what follows a pause it has not reached (SPEC §10.1): the place the
    /// text stage recorded for the first such pause in the paragraph.
    fn paused_from(&self, paragraph: &CollectedParagraph) -> Option<usize> {
        after_pauses(paragraph, &self.step.as_ref()?.pauses)
    }

    /// Where what follows a pause is not there, not even its space
    /// ([`StepView::cut`]).
    fn cut_from(&self, paragraph: &CollectedParagraph) -> Option<usize> {
        after_pauses(paragraph, &self.step.as_ref()?.cut)
    }

    /// The speaker notes of note elements, a paragraph each, as plain
    /// text, in `font`, the theme's body font where Folio knows it: a
    /// quantity's powers raised.
    fn notes(
        &mut self,
        elements: &HashMap<Location, &Element>,
        locations: &[Location],
        font: Option<&str>,
    ) -> TextBody {
        let mut notes = TextBody::default();
        for location in locations {
            if let Some(element) = elements.get(location).copied() {
                let id = self.id(element.span, element.location);
                // A `#speaker`'s blocks are a paragraph each (D-1014-4);
                // another note element is one.
                let mut texts = Vec::new();
                if folio_core::model::is_speaker(&element.name) {
                    for (name, value) in element.fields.iter() {
                        if let folio_core::eval::Value::Content(content) = value {
                            let at = TextPlace::new(element.location, name);
                            self.note_blocks(content, &at, font, &mut texts);
                        }
                    }
                } else {
                    let mut text = NoteText::default();
                    self.plain_text(element, None, font, &mut text);
                    texts.push(text);
                }
                for text in texts {
                    let pieces = text.trimmed();
                    if !pieces.is_empty() {
                        let text: String = pieces.iter().map(|(t, _)| t.as_str()).collect();
                        self.piece(element.span, element.location, &text);
                        self.piece(Span::detached(), Location::DETACHED, "");
                        let runs = pieces
                            .into_iter()
                            .map(|(text, raised)| DeckRun {
                                text,
                                style: TextStyle {
                                    baseline: raised.then_some(SUPERSCRIPT),
                                    ..TextStyle::default()
                                },
                                provenance: id,
                            })
                            .collect();
                        notes.paragraphs.push(Paragraph::new(runs));
                    }
                }
            }
        }
        notes
    }

    /// The text of blocks of speaker notes, a [`NoteText`] for each block
    /// that holds no blocks, such as a paragraph, a heading or a list's
    /// item, and one for each run of inline content between blocks. A
    /// block that holds blocks gives those of each of its content fields,
    /// and one for each of its content fields that holds none, such as a
    /// figure's caption or a term's name.
    fn note_blocks(
        &self,
        content: &Content,
        at: &TextPlace<'_>,
        font: Option<&str>,
        out: &mut Vec<NoteText>,
    ) {
        let holds_blocks = |content: &Content| {
            content
                .nodes()
                .iter()
                .any(|n| matches!(n, Node::Element(e) if folio_core::model::is_block(e.kind)))
        };
        let mut inline = NoteText::default();
        for node in folio_core::eval::read_nodes(content.nodes()) {
            match node {
                Node::Element(element) if folio_core::model::is_block(element.kind) => {
                    out.push(std::mem::take(&mut inline));
                    let fields = || {
                        element
                            .fields
                            .iter()
                            .filter_map(|(name, value)| match value {
                                folio_core::eval::Value::Content(content) => Some((name, content)),
                                _ => None,
                            })
                    };
                    if fields().any(|(_, content)| holds_blocks(content)) {
                        for (name, content) in fields() {
                            let at = at.inside(element.location, name);
                            if holds_blocks(content) {
                                self.note_blocks(content, &at, font, out);
                            } else {
                                let mut text = NoteText::default();
                                self.plain_content(content, &at, font, &mut text);
                                out.push(text);
                            }
                        }
                    } else {
                        let mut text = NoteText::default();
                        self.plain_text(element, Some(at), font, &mut text);
                        out.push(text);
                    }
                }
                _ => self.plain_node(node, at, font, &mut inline),
            }
        }
        out.push(inline);
    }

    /// The text of an element's content fields, with spaces and line
    /// breaks, for speaker notes in `font`. Values that are not content,
    /// such as lists, hold no text a note shows.
    fn plain_text(
        &self,
        element: &Element,
        at: Option<&TextPlace<'_>>,
        font: Option<&str>,
        out: &mut NoteText,
    ) {
        // A formula is what an inline formula on a slide is: a quantity
        // alone its text (D-969-1), anything else its reading.
        if element.name.namespace.is_none()
            && element.name.name.as_str() == "math"
            && let Some(folio_core::eval::Value::Math(formula)) = element.field("tree")
        {
            out.object();
            match lone_quantity(formula) {
                Some(quantity) => {
                    let pieces =
                        self.quantity_pieces(quantity, &self.number, font, &TextStyle::default());
                    for (text, raised) in pieces {
                        out.push(&text, raised);
                    }
                }
                None => out.push(&formula.reading(&self.number), false),
            }
            return;
        }
        let (mark, line) = folio_core::eval::enter(&mut out.marks, element);
        out.mark(mark);
        let mut first = true;
        for (name, value) in element.fields.iter() {
            if let folio_core::eval::Value::Content(content) = value {
                // Another field's text starts anew.
                if !std::mem::take(&mut first) {
                    out.end();
                }
                let within = match at {
                    Some(at) => at.inside(element.location, name),
                    None => TextPlace::new(element.location, name),
                };
                self.plain_content(content, &within, font, out);
            }
        }
        let mark = folio_core::eval::leave(&mut out.marks, element, line);
        out.mark(mark);
    }

    fn plain_content(
        &self,
        content: &Content,
        at: &TextPlace<'_>,
        font: Option<&str>,
        out: &mut NoteText,
    ) {
        for node in folio_core::eval::read_nodes(content.nodes()) {
            self.plain_node(node, at, font, out);
        }
    }

    fn plain_node(&self, node: &Node, at: &TextPlace<'_>, font: Option<&str>, out: &mut NoteText) {
        match node {
            Node::Text { text, .. } => out.text(text),
            Node::Space(_) => out.text(" "),
            Node::Linebreak(_) | Node::Parbreak(_) => out.text("\n"),
            Node::Quote { double, .. } => {
                let quotes = languages(self.db, self.build).quotes(at);
                out.quote(quotes, *double);
            }
            Node::Element(element) => self.plain_text(element, Some(at), font, out),
            Node::Slot(slot) => self.plain_content(&slot.body, at, font, out),
            _ => {}
        }
    }

    /// A quantity's text as runs set it, in pieces, each raised or not
    /// (D-969-1, #975): its powers raised in ordinary digits, and its
    /// narrow no-break spaces ordinary no-break spaces unless the face of
    /// `family` in `style` is a pinned one known to have them, so that
    /// PowerPoint sets neither in another font.
    fn quantity_pieces(
        &self,
        quantity: &folio_math::MathCall,
        number: &folio_math::NumberFormat,
        family: Option<&str>,
        style: &TextStyle,
    ) -> Vec<(String, bool)> {
        const NARROW: &str = "\u{202F}";
        // The face PowerPoint sets the run in: it knows bold and italic
        // alone, so it picks among the regular, bold, italic and bold
        // italic faces, which `select` finds, pinned faces first.
        let narrow = family.is_some_and(|family| {
            let variant = folio_fonts::FontVariant {
                weight: if style.bold == Some(true) { 700 } else { 400 },
                style: if style.italic == Some(true) {
                    folio_fonts::FontStyle::Italic
                } else {
                    folio_fonts::FontStyle::Normal
                },
                ..folio_fonts::FontVariant::NORMAL
            };
            // Only a face the project pins decides, so that the output
            // does not depend on the machine's fonts (SPEC §2.4).
            self.faces
                .select(family, variant)
                .map(|i| &self.faces.faces()[i])
                .filter(|face| face.pin != folio_core::fonts::Pin::Unpinned)
                .and_then(|face| face.font())
                .is_some_and(|font| font.has_char('\u{202F}'))
        });
        quantity
            .plain_pieces(number)
            .unwrap_or_default()
            .into_iter()
            .map(|piece| {
                let text = if narrow {
                    piece.text.to_string()
                } else {
                    piece.text.replace(NARROW, "\u{a0}").to_string()
                };
                (text, piece.raised)
            })
            .collect()
    }

    fn warn_once(&mut self, key: &'static str, span: Span, message: EcoString) {
        if self.warned.insert(key) {
            diag::report(self.db, Diagnostic::warning(span, message));
        }
    }

    /// The paragraphs of a block, at a list depth, into a text body;
    /// tables and images into `free`.
    #[allow(clippy::too_many_arguments)]
    fn block(
        &mut self,
        block: &'a TextBlock,
        base: &TextStyle,
        fonts: &ThemeFonts,
        depth: u8,
        body: &mut TextBody,
        free: &mut Vec<Free>,
        lists: bool,
    ) {
        if let Some(marks) = &mut self.marks_in {
            marks.push((body.paragraphs.len(), Mark::Start(block_id(block))));
        }
        self.block_content(block, base, fonts, depth, body, free, lists);
        if let Some(marks) = &mut self.marks_in {
            marks.push((body.paragraphs.len(), Mark::End(block_id(block))));
        }
    }

    /// [`Self::block`], but for its marks in a header.
    #[allow(clippy::too_many_arguments)]
    fn block_content(
        &mut self,
        block: &'a TextBlock,
        base: &TextStyle,
        fonts: &ThemeFonts,
        depth: u8,
        body: &mut TextBody,
        free: &mut Vec<Free>,
        lists: bool,
    ) {
        // What the step being written shows of the block (SPEC §10.1):
        // nothing, or its space without its content.
        let hides = block.part.is_none()
            && match self.shown(block.location) {
                Shown::Absent => {
                    self.away.push(block.location);
                    return;
                }
                Shown::Hidden => true,
                Shown::Visible(_) => false,
            };
        if hides {
            self.hiding += 1;
        }
        // A column set of the slide's body, or a block that spans one
        // (SPEC §13.2): PowerPoint sets a text body in columns, all of it
        // or none.
        let columns = self.columns;
        if self.owners.is_some() && !self.grouping {
            // One column where layout sets it as one (D-1344-3).
            let own = crate::docx::columns_of(self.props, &block.style)
                .filter(|_| !self.one_column.set(block));
            if let Some(own) = own {
                if columns.is_none() {
                    self.columns = Some(own);
                    self.set_span.get_or_insert(block.span);
                    self.in_order |= crate::docx::fills_in_order(self.props, &block.style);
                }
            } else if columns.is_some()
                // A float takes no `column-span` (D-1127-1 = C).
                && !block.float
                && crate::docx::spans_columns(self.props, &block.style)
                // In a set of one column there are none to span.
                && !(self.enclosing_blocks.iter().rev())
                    .find(|b| crate::docx::columns_of(self.props, &b.style).is_some())
                    .is_some_and(|b| self.one_column.set(b))
            {
                self.columns = None;
            }
        }
        self.enclosing.push(block.location);
        self.enclosing_blocks.push(block);
        self.enclosing_names.push(block.element.to_string());
        self.plain_enters(block);
        self.block_inner(block, base, fonts, depth, body, free, lists);
        self.plain_leaves(block, body, free);
        self.enclosing_names.pop();
        self.enclosing_blocks.pop();
        self.enclosing.pop();
        self.columns = columns;
        if hides {
            self.hiding -= 1;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn block_inner(
        &mut self,
        block: &'a TextBlock,
        base: &TextStyle,
        fonts: &ThemeFonts,
        depth: u8,
        body: &mut TextBody,
        free: &mut Vec<Free>,
        lists: bool,
    ) {
        // A part's own grid: a slide sets the text of an element's parts
        // together, and no shape stands behind one alone.
        if block.part.is_some()
            && block.backdrop.is_some()
            && self.hiding == 0
            && self.plain.is_none()
        {
            self.backdrop_left_out(block);
        }
        // The template part that is the slide's title.
        if self
            .title_part
            .is_some_and(|title| std::ptr::eq(title, block))
        {
            return;
        }
        if self.plain.is_some() && self.plain_block(block, base, fonts, (depth, lists), body, free)
        {
            return;
        }
        if self.grouping && is_row(block) && self.row_cells.is_some() {
            // A row beside boxes: each cell's text by itself, set in its
            // cell.
            let paragraphs = body.paragraphs.len();
            for child in &block.children {
                let TextFlow::Block(cell) = child else {
                    continue;
                };
                let mut body = TextBody::default();
                let outer = self.marks_in.replace(Vec::new());
                let before = self.grouped.as_ref().map_or(0, Vec::len);
                self.block(cell, base, fonts, depth, &mut body, free, lists);
                let marks = std::mem::replace(&mut self.marks_in, outer).unwrap_or_default();
                let owners = self.grouped.as_mut().map(|g| g.split_off(before));
                if let Some(cells) = &mut self.row_cells {
                    cells.push(RowCell {
                        block: block_id(cell),
                        path: Vec::new(),
                        text: BoxedText {
                            body,
                            marks,
                            owners: owners.unwrap_or_default(),
                            ..BoxedText::default()
                        },
                        before: paragraphs,
                    });
                }
            }
            return;
        }
        if self.grouping && is_row(block) {
            // A template's row in grouped shapes: its cells' text on one
            // line, a space between them.
            let mut line: Option<Paragraph> = None;
            let before = self.grouped.as_ref().map_or(0, Vec::len);
            for child in &block.children {
                let TextFlow::Block(cell) = child else {
                    continue;
                };
                let mut cell_body = TextBody::default();
                self.block(cell, base, fonts, depth, &mut cell_body, free, lists);
                for paragraph in cell_body.paragraphs {
                    match &mut line {
                        None => line = Some(paragraph),
                        Some(line) => {
                            if let Some(last) = line.runs.last().cloned() {
                                // A space between cells, hidden where both
                                // sides are, that names no node.
                                let next = paragraph.runs.first();
                                let hidden =
                                    last.style.hidden && next.is_none_or(|r| r.style.hidden);
                                let provenance = self.id(Span::detached(), Location::DETACHED);
                                line.runs.push(DeckRun {
                                    text: " ".into(),
                                    style: TextStyle {
                                        hidden,
                                        baseline: None,
                                        spacing: None,
                                        ..last.style
                                    },
                                    provenance,
                                });
                            }
                            line.hidden &= paragraph.hidden;
                            line.runs.extend(paragraph.runs);
                        }
                    }
                }
            }
            // The line stands where layout sets the first cell's text.
            let mut owner = block.location;
            if let Some(grouped) = &mut self.grouped {
                owner = grouped.get(before).copied().unwrap_or(owner);
                grouped.truncate(before);
            }
            if let Some(line) = line {
                self.push(body, line, owner);
            }
            return;
        }
        let left_out = block.part.is_none() && self.skip.contains(&block.location);
        // In the margin (SPEC §7.6), where nothing holds it: beside the
        // text, whatever it is written as.
        let in_margin = !left_out
            && block.part.is_none()
            && block.margin
            && self.owners.is_some()
            && !self.in_cell
            // An easy-to-edit slide has it as text at its foot.
            && self.plain.is_none();
        if in_margin {
            self.beside.insert(block.location);
        }
        let placed = free.len();
        if !left_out && let Some(TableRole::Grid { header_rows }) = &block.table {
            // Its cells are no text of the header it stands in.
            let header = (self.marks_in.take(), self.row_cells.take());
            // As shapes, where a table cannot hold it (SPEC §11.3).
            if self.hiding == 0
                && let Some(holds) = self.as_shapes(block)
            {
                self.grid_shapes(block, *header_rows, holds, fonts, free);
                (self.marks_in, self.row_cells) = header;
                if in_margin {
                    self.beside
                        .extend(free[placed..].iter().map(|f| f.location));
                }
                return;
            }
            if block.part.is_none() && block.backdrop.is_some() && self.hiding == 0 {
                self.backdrop_left_out(block);
            }
            self.room_left_out(block);
            self.rules_left_out(block);
            // A hidden table keeps its place by being left off the slide.
            if self.hiding > 0 {
                self.away.push(block.location);
            } else {
                let (table, cells) = self.table(block, *header_rows, fonts);
                free.push(Free {
                    location: block.location,
                    kind: FreeKind::Table(table, cells),
                });
            }
            (self.marks_in, self.row_cells) = header;
            return;
        }
        if left_out {
            if self.pictures.contains(&block.location) {
                for child in &block.children {
                    if let TextFlow::Block(part) = child
                        && part.part.is_some()
                    {
                        self.block(part, base, fonts, depth, body, free, lists);
                    }
                }
            }
            return;
        }
        // A run-in element is text of the paragraph it starts (SPEC §7.2),
        // whatever its component's own output is.
        if block.run_in.is_some() {
            return;
        }
        // A component's own output for the instance, in place of its
        // content (D-92-1).
        if block.part.is_none()
            && !in_margin
            && let Some(blocks) = self.exports.and_then(|e| e.get(&block.location))
        {
            self.room_left_out(block);
            self.export_blocks(blocks, block, base, fonts, depth, body, free, lists);
            // The trailer below what the element holds is no part of what
            // its component writes (SPEC §5.1, D-2054-1).
            if let Some(TextFlow::Block(last)) = block.children.last()
                && last.location == block.location
                && (last.part.as_ref())
                    .is_some_and(|part| part.as_str() == folio_core::style::TRAILER_PART)
            {
                self.block(last, base, fonts, depth, body, free, lists);
            }
            return;
        }
        // The fallbacks the target mappings chose (SPEC §3.5): a picture of
        // the element as Folio lays it out, or a placeholder that names it.
        // Its text and its template's export are its blocks, below.
        match self.mapping(&block.location) {
            Some(Mapping::Picture) if block.part.is_none() => {
                if self.hiding > 0 {
                    self.away.push(block.location);
                    return;
                }
                if self.step.as_ref().is_some_and(|step| step.moment) {
                    self.changes |= self.step_changes_block(block);
                }
                let provenance = self.id(block.span, block.location);
                free.push(Free {
                    location: block.location,
                    kind: FreeKind::Laid {
                        alt: block.element.to_string(),
                        provenance,
                        math: None,
                    },
                });
                // What stands in the margin beside it is outside the
                // picture.
                if !in_margin {
                    self.beside_picture(block, base, fonts, body, free);
                }
                return;
            }
            Some(Mapping::Placeholder) if block.part.is_none() && !in_margin => {
                self.named(block, body);
                return;
            }
            _ => {}
        }
        // A note or block in the margin: a shape where layout sets it
        // (SPEC §7.6, #966), with a header where its template gives it one.
        // In a table's cell, inside a grouped element or in the title it is
        // text, as what holds it is.
        if in_margin {
            if self.hiding > 0 {
                self.away.push(block.location);
                return;
            }
            let at = free.len();
            let header = self.grouped_header(block);
            let kind = self.group(block, header, fonts, free);
            free.insert(
                at,
                Free {
                    location: block.location,
                    kind,
                },
            );
            self.beside.extend(free[at..].iter().map(|f| f.location));
            return;
        }
        // An element its package draws: shapes of its first state, which its
        // other states play over (SPEC §10.5). Only on the slide, as a group
        // is.
        if block.part.is_none()
            && self.owners.is_some()
            && !self.grouping
            && self.shaped.contains(&block.location)
        {
            if self.hiding > 0 {
                self.away.push(block.location);
                return;
            }
            self.changes |= self.step_changes_block(block);
            let (props, collected) = (self.props, self.collected);
            let hidden = self.hidden_at_start.clone();
            let mut host = DynamicHost { cx: self, fonts };
            let dynamic = Rc::new(Dynamic::of(props, collected, block, &hidden, &mut host));
            // As the slide's own steps have it: its moments keep it so.
            if !self.step.as_ref().is_some_and(|step| step.moment) {
                self.dynamics.insert(block.location, dynamic.clone());
            }
            free.push(Free {
                location: block.location,
                kind: FreeKind::Dynamic(dynamic),
            });
            // What stands in the margin beside it is no part of it.
            self.beside_picture(block, base, fonts, body, free);
            return;
        }
        // An element shown with a template of a header and a body: grouped
        // shapes (SPEC §5.3).
        if block.part.is_none()
            && self.plain.is_none()
            // Only on the slide: in a table cell, which holds text only,
            // and inside another group, its text.
            && self.owners.is_some()
            && let Some(header) = self.grouped_as(block)
        {
            if self.hiding > 0 {
                self.away.push(block.location);
            } else {
                // The group is drawn below what it holds that is placed
                // on its own (a picture, a table, another group).
                let at = free.len();
                let kind = self.group(block, header, fonts, free);
                free.insert(
                    at,
                    Free {
                        location: block.location,
                        kind,
                    },
                );
            }
            return;
        }
        // Any other element's backdrop: shapes behind the placeholder or
        // text box that holds its text (SPEC §11.3).
        // So is the box it draws itself.
        let under = self.under;
        let on_slide = block.part.is_none() && self.owners.is_some() && self.plain.is_none();
        // And the ruled lines of its answer space (SPEC §6.3), its parts'
        // with them.
        let ruled = match block.part {
            None if self.plain.is_none() => self.ruled(block),
            _ => Vec::new(),
        };
        let draws_lines = on_slide && !ruled.is_empty();
        let held = match on_slide {
            true => Vec::new(),
            false => ruled.clone(),
        };
        let own_box = on_slide
            && !matches!(block.table, Some(TableRole::Cell(_)))
            && !self.box_of(block).is_slide()
            && self.boxed_ever(block)
            || on_slide && (draws_lines || self.ruled_ever(block));
        if own_box || (on_slide && block.backdrop.is_some()) {
            // On a step that hides it too, so that its text stands in the
            // same place on every step.
            self.behind += 1;
            self.around.insert(block.location);
        }
        let backdrop = match &block.backdrop {
            _ if self.hiding > 0 => None,
            Some(_) if on_slide => self.backdrop(block),
            _ if draws_lines || own_box && self.boxed(block).is_some() => {
                let nothing = folio_core::text::TextBackdrop {
                    items: Default::default(),
                    slice: true,
                };
                Some(self.backdrop_of(block, std::sync::Arc::new(nothing)))
            }
            _ => None,
        };
        if let Some(mut backdrop) = backdrop {
            self.draws_lines(&ruled);
            if !ruled.is_empty() {
                let ids = self.ruled_boxes.entry(block.location).or_default();
                ids.extend(ruled.iter().map(ruled::Ruled::id));
            }
            backdrop.ruled = ruled;
            if matches!(
                block.style.value(self.props, self.props.builtin("width")),
                Some(Value::Keyword(k)) if k.as_str() == "fit-content"
            ) {
                self.fitted.insert(block.location);
            }
            // What it holds shows over its colour.
            self.under = backdrop.fill.unwrap_or(under);
            free.push(Free {
                location: block.location,
                kind: FreeKind::Backdrop(Box::new(backdrop)),
            });
        } else if block.part.is_none()
            && self.owners.is_none()
            && self.hiding == 0
            && block.backdrop.is_some()
            && self.plain.is_none()
        {
            // In a table's cell, inside a grouped element or in the
            // title, where its text is the cell's, the group's or the
            // title placeholder's.
            self.backdrop_left_out(block);
        } else {
            self.box_left_out(block);
        }
        if self.plain.is_none() {
            self.room_waits(block);
        }
        // A grouped element draws the lines of what it holds behind its
        // text.
        if block.part.is_none()
            && !on_slide
            && self.hiding == 0
            && let Some(lines) = &mut self.group_lines
        {
            lines.extend(held.iter().cloned());
            self.draws_lines(&held);
        }
        self.rules_left_out(block);
        let element = block.element.name.as_str();
        // One aligned in the body's box leaves the levels of the lists
        // around it (D-1646-1).
        // So does one whose box holds a text of its own (#2061).
        let apart = self.inner_drawn.contains(&block_id(block));
        let depth = match apart || folio_core::layout::in_body(block, self.props) {
            true => 0,
            false => depth,
        };
        let item = block.part.is_none()
            && lists
            && matches!(element, "list-item" | "enum-item" | "term-item");
        if item {
            // The item's first paragraph, wherever it is in the item, takes
            // its marker as PowerPoint's bullet or number.
            let bullet = match element {
                "enum-item" => self.number(block),
                "list-item" => Bullet::Inherit,
                _ => Bullet::None,
            };
            // The marker leaves the text where PowerPoint sets one itself.
            let marker = self
                .resolution
                .marker(block.location)
                .filter(|m| m.part.is_none() && bullet != Bullet::None)
                .map(|m| m.text.clone());
            self.pending = Some((bullet, depth, marker));
        }
        let child_depth = if item { depth + 1 } else { depth };
        for child in &block.children {
            match child {
                TextFlow::Paragraph(index) => {
                    let paragraph = &self.collected.paragraphs[*index];
                    let (bullet, level, strip) = match self.pending.take() {
                        Some((bullet, level, marker)) => (bullet, level, marker),
                        // Prose, or a later paragraph of an item: unmarked,
                        // at the item's level.
                        None => (Bullet::None, depth.saturating_sub(1), None),
                    };
                    // In a box with a text of its own (#2061), only what is
                    // in there with it moves it in. The marker of an item
                    // around the box hangs from the box, and one in the line
                    // stays in the text.
                    let enclosing = &self.enclosing_blocks;
                    let boxed = |b: &&TextBlock| self.inner_drawn.contains(&block_id(b));
                    let inside = enclosing.iter().rposition(boxed).map_or(0, |at| at + 1);
                    let listed = |b: &&TextBlock| {
                        let element = b.element.name.as_str();
                        b.part.is_none()
                            && matches!(element, "list-item" | "enum-item" | "term-item")
                    };
                    let outside = inside > 0 && !enclosing[inside..].iter().any(listed);
                    let (bullet, level, strip) = match outside && bullet != Bullet::None {
                        true if paragraph.hang.is_none() => (Bullet::None, 0, None),
                        true => (bullet, 0, strip),
                        false => (bullet, level, strip),
                    };
                    self.first_paragraphs
                        .entry(block.location)
                        .or_insert((*index, block));
                    if let Some(marker) = &strip {
                        self.markers.insert(block.location, marker.as_str().into());
                    }
                    let before = free.len();
                    let runs = self.runs(paragraph, base, fonts, strip.as_deref(), free);
                    let item = self.enclosing_blocks.iter().rev().copied().find(|b| {
                        b.part.is_none()
                            && matches!(b.element.name.as_str(), "list-item" | "enum-item")
                    });
                    let look = match (item, paragraph.segments.first(), &strip) {
                        (Some(item), Some(segment), Some(marker))
                            if paragraph.paragraph.text.starts_with(marker.as_str()) =>
                        {
                            let first = runs.first().map(|run| merge(&run.style, base));
                            self.marker_look(item, &segment.style, first.as_ref(), fonts)
                        }
                        _ => MarkerLook::default(),
                    };
                    let around = self.enclosing.iter().rev().nth(1).copied();
                    let drawn = (paragraph.objects.iter())
                        .map(|o| o.location)
                        .filter(|l| self.drawn.contains(l));
                    for location in free[before..].iter().map(|f| f.location).chain(drawn) {
                        self.opened.insert(location, [Some(block.location), around]);
                    }
                    let math = std::mem::take(&mut self.inline_math);
                    // The margin notes anchored in it, each a shape of its
                    // own.
                    self.margin_notes(paragraph, base, fonts, body, free);
                    let hang = paragraph.hang.map(|h| {
                        let blocks = self.enclosing_blocks[inside..].iter().copied();
                        let start = crate::docx::hanging_start(self.props, blocks);
                        // Out of its box, which takes it in ([`Look::panel`]).
                        let least = if outside { Abs::zero() } else { h.gutter };
                        (emu(start.max(least)), emu(h.gutter))
                    });
                    // PowerPoint's own list indents, in an easy-to-edit file.
                    let hang = hang.filter(|_| self.plain.is_none() || bullet == Bullet::None);
                    if hang.is_some() {
                        let inset = self.list_inset(block.location);
                        self.list_insets.entry(block.location).or_insert(inset);
                    }
                    // A marker that stays text hangs with the tab that
                    // takes its text to where the lines after it start,
                    // in place of the no-break space that ends it.
                    let mut runs = runs;
                    if let Some(h) = paragraph.hang
                        && bullet == Bullet::None
                    {
                        tab_after_marker(&mut runs, h.end);
                    }
                    // A paragraph whose text a step hides hides its marker.
                    let hidden = self.hiding > 0
                        || ((!runs.is_empty() || !math.is_empty())
                            && runs.iter().all(|r| r.style.hidden)
                            && math.iter().all(|m| m.style.hidden));
                    if !runs.is_empty() || !math.is_empty() || bullet != Bullet::None {
                        let paragraph = Paragraph {
                            runs,
                            level,
                            bullet,
                            marker: look,
                            align: None,
                            hidden,
                            math,
                            tabs: Vec::new(),
                            space_before: None,
                            own_space: self.trailer_space(block, *index),
                            inset: (0, 0),
                            line_spacing: None,
                            line_percent: None,
                            level_hang: {
                                let size = match self.on_template {
                                    // Its master's levels are its own.
                                    true => run_style(self.props, &block.style).size,
                                    false => base.size,
                                };
                                // Prose is at no level of an easy-to-edit
                                // file's lists.
                                size.filter(|_| self.plain.is_none() || depth > 0)
                                    .map(|size| folio_ooxml::deck::level_hang(level, size))
                            },
                            // A hanging marker (SPEC §4.5): the text where
                            // Folio starts it in its list, the first line
                            // its gutter before.
                            hang,
                        };
                        self.push(body, paragraph, block.location);
                    }
                }
                TextFlow::Block(child) => {
                    self.block(child, base, fonts, child_depth, body, free, lists);
                }
            }
        }
        self.under = under;
        if item {
            // An item without a paragraph leaves no marker waiting.
            self.pending = None;
        }
        // A display formula of the block: a picture of its box.
        if block.part.is_none()
            && let Some(math) = self.formulas.display(block.location)
            && (self.hiding == 0 || self.plain.is_some())
        {
            let provenance = self.id(math.span, math.location);
            let style = self.step_style(block.location, &block.style);
            let style = fonts.refer(&run_style(self.props, style));
            let text = folio_ooxml::omml::fits(&math.formula)
                .then(|| self.display_math(math, &style, provenance));
            let body = match text {
                Some(text) if self.plain.is_some() => {
                    self.plain_math(text, math, body);
                    return;
                }
                body => body,
            };
            if self.hiding > 0 {
                self.away.push(math.location);
                return;
            }
            if body.is_none() {
                self.warn_once(
                    "math-too-large-display",
                    math.span,
                    "a formula too large for PowerPoint's equations is a picture".into(),
                );
            }
            free.push(Free {
                location: math.location,
                kind: FreeKind::Laid {
                    alt: math.formula.reading(&math.settings.number),
                    provenance,
                    math: body.map(Box::new),
                },
            });
        }
    }

    /// The paragraphs of a display formula as Office Math (SPEC §8.3), in
    /// the colour of `style` and the formula's size: one, centred, or a
    /// numbered one centred at a tab with its number flush right after
    /// another, and a line numbered on its own a paragraph of its own.
    /// The tabs are placed once the text box's width is known
    /// ([`math_tabs`]).
    fn display_math(
        &self,
        math: &folio_core::text::TextMath,
        style: &TextStyle,
        provenance: ProvenanceId,
    ) -> TextBody {
        let reading = math.formula.reading(&math.settings.number);
        let size = (math.settings.size.to_pt() * 100.0)
            .round()
            .clamp(100.0, 400_000.0) as u32;
        let style = TextStyle {
            size: Some(size),
            color: style.color,
            ..TextStyle::default()
        };
        let bold = self.math_bold(math);
        let number = |line: Option<u32>| {
            let target = folio_core::resolve::Target {
                location: math.location,
                line,
            };
            self.resolution.number(target)?.number.clone()
        };
        let inline = |line: Option<usize>, paragraph: bool| InlineMath {
            at: 0,
            math: folio_ooxml::omml::Math {
                paragraph,
                bold,
                ..omml(math, line, true, provenance)
            },
            style: style.clone(),
            fallback: reading.clone(),
        };
        let numbered = |line: Option<usize>, text: &str| {
            let tab = |text: String| DeckRun {
                text,
                style: style.clone(),
                provenance,
            };
            Paragraph {
                runs: vec![tab("\t".into()), tab(format!("\t{text}"))],
                math: vec![InlineMath {
                    at: 1,
                    ..inline(line, false)
                }],
                tabs: vec![
                    (0, folio_ooxml::deck::Align::Center),
                    (0, folio_ooxml::deck::Align::End),
                ],
                ..Paragraph::new(Vec::new())
            }
        };
        let centred = |line: Option<usize>, paragraph: bool| Paragraph {
            math: vec![inline(line, paragraph)],
            align: Some(folio_ooxml::deck::Align::Center),
            ..Paragraph::new(Vec::new())
        };
        let lines: Vec<Option<EcoString>> = (0..math.formula.lines().len())
            .map(|i| number(u32::try_from(i).ok()))
            .collect();
        let paragraphs = if lines.iter().any(Option::is_some) {
            lines
                .iter()
                .enumerate()
                .map(|(i, text)| match text {
                    Some(text) => numbered(Some(i), text),
                    None => centred(Some(i), true),
                })
                .collect()
        } else if let Some(text) = number(None) {
            vec![numbered(None, &text)]
        } else {
            vec![centred(None, true)]
        };
        TextBody {
            paragraphs,
            // PowerPoint keeps room inside a text box and above a formula,
            // which would set it below its laid-out box; in the middle of
            // the box, as much of that room is above it as below (#1756).
            anchor: Some(folio_ooxml::deck::Anchor::Middle),
            ..TextBody::default()
        }
    }

    /// A drawing with `export-as: native`: the provenance of its
    /// primitives and its labels' text, which layout places.
    fn native(
        &mut self,
        object: &folio_core::text::TextObject,
        drawing: &folio_core::text::TextDrawing,
        id: ProvenanceId,
        alt: String,
        fonts: &ThemeFonts,
    ) -> Native {
        let mut ids = HashMap::new();
        let mut paragraphs = Vec::new();
        let unshown = self.unshown(drawing);
        for item in &drawing.items {
            let key = (item.span, item.location);
            ids.insert(key, self.id(item.span, item.location));
            paragraphs.extend(item.label.as_ref().map(|l| l.paragraph));
            if let folio_core::text::DrawKind::Axis { ticks, .. } = &item.kind {
                paragraphs.extend(ticks.iter().filter_map(|(_, p)| *p));
            }
        }
        let labels = paragraphs
            .into_iter()
            .map(|p| (p, self.label_pieces(p, fonts)))
            .collect();
        Native {
            name: object.element.name.to_string(),
            alt,
            id,
            ids,
            labels,
            unshown,
            missing: None,
            share: 1.0,
        }
    }

    /// The box that stands for an object's image, where its file does not
    /// exist.
    fn missing(
        &mut self,
        object: &folio_core::text::TextObject,
        fonts: &ThemeFonts,
    ) -> Option<Native> {
        let (image, placeholder) = (object.image.as_ref()?, object.placeholder.as_ref()?);
        let id = self.id(object.span, object.location);
        // A step restyles the image and not its part: its words keep their
        // own look, as on the PDF's step page.
        let step = self.step.take();
        let pieces = self
            .label_pieces(placeholder.paragraph, fonts)
            .unwrap_or_default();
        self.step = step;
        let text = folio_core::layout::BoxText::new(
            self.render.db,
            self.render.build,
            self.props,
            placeholder.paragraph,
        );
        let missing = crate::missing::Missing::new(
            self.props,
            image,
            &placeholder.style,
            object.span,
            (pieces, text),
            id,
        );
        Some(Native {
            name: object.element.name.to_string(),
            alt: missing.alt.clone(),
            id,
            ids: HashMap::new(),
            labels: HashMap::new(),
            unshown: HashSet::new(),
            missing: Some(missing),
            share: 1.0,
        })
    }

    /// The primitives of a drawing, by node and instance, that the step
    /// being written emphasises or restyles, itself or through what holds
    /// it (SPEC §10.2, §10.4).
    fn restyled_items(&self, drawing: &folio_core::text::TextDrawing) -> HashSet<(Span, Location)> {
        let Some(step) = &self.step else {
            return HashSet::new();
        };
        if step.restyled.is_empty() && step.alerted.is_empty() {
            return HashSet::new();
        }
        drawing
            .items
            .iter()
            .filter(|item| {
                let mut at = Some(item.location);
                for _ in 0..=self.parents.len() {
                    let Some(here) = at else { break };
                    if step.restyled.contains_key(&here) || step.alerted.contains_key(&here) {
                        return true;
                    }
                    at = self.parents.get(&here).copied();
                }
                false
            })
            .map(|item| (item.span, item.location))
            .collect()
    }

    /// Whether the step being written changes a drawing.
    fn step_changes(&self, drawing: &folio_core::text::TextDrawing) -> bool {
        self.step.is_some()
            && (!self.unshown(drawing).is_empty()
                || !self.restyled_items(drawing).is_empty()
                || self.label_changes(drawing))
    }

    /// Whether the step being written restyles, emphasises, leaves out or
    /// hides a block, or one inside it, or text in them.
    fn step_changes_block(&self, block: &TextBlock) -> bool {
        let Some(step) = &self.step else {
            return false;
        };
        let changed = |location: Location| {
            step.restyled.contains_key(&location)
                || !matches!(self.shown(location), Shown::Visible(None))
        };
        changed(block.location)
            || block.children.iter().any(|child| match child {
                TextFlow::Block(child) => self.step_changes_block(child),
                TextFlow::Paragraph(index) => self
                    .collected
                    .paragraphs
                    .get(*index)
                    .is_some_and(|p| p.sources.iter().any(|s| changed(s.location))),
            })
    }

    /// Whether the step being written leaves out or hides some of a
    /// drawing's labels' text, a formula or image in it included.
    fn label_changes(&self, drawing: &folio_core::text::TextDrawing) -> bool {
        let unshown = |location: Location| {
            location != Location::DETACHED && !matches!(self.shown(location), Shown::Visible(_))
        };
        drawing
            .items
            .iter()
            .flat_map(|item| {
                let ticks = match &item.kind {
                    folio_core::text::DrawKind::Axis { ticks, .. } => {
                        ticks.iter().filter_map(|(_, p)| *p).collect()
                    }
                    _ => Vec::new(),
                };
                item.label.iter().map(|l| l.paragraph).chain(ticks)
            })
            .filter_map(|p| self.collected.paragraphs.get(p))
            .any(|paragraph| {
                paragraph.sources.iter().any(|s| unshown(s.location))
                    || paragraph.objects.iter().any(|o| unshown(o.location))
            })
    }

    /// The primitives of a drawing, by node and instance, that the step
    /// being written leaves out or hides (SPEC §10.4), as its PDF step page
    /// leaves them out.
    fn unshown(&self, drawing: &folio_core::text::TextDrawing) -> HashSet<(Span, Location)> {
        let hidden = |location: Location| !matches!(self.shown(location), Shown::Visible(_));
        let items = drawing
            .items
            .iter()
            .filter(|item| hidden(item.location))
            .map(|item| (item.span, item.location));
        // And the frame of a legend the step does not show, which layout
        // draws as a primitive of the legend's group.
        let legends = drawing
            .items
            .iter()
            .filter_map(|item| item.legend.as_ref())
            .filter(|slot| hidden(slot.legend.location))
            .map(|slot| (slot.legend.span, slot.legend.location));
        items.chain(legends).collect()
    }

    /// A label's paragraph as the shapes writer's runs and formulas, each
    /// in its look; `None` for one that holds what a text box cannot, such
    /// as an image.
    fn label_pieces(
        &mut self,
        index: usize,
        fonts: &ThemeFonts,
    ) -> Option<Vec<folio_ooxml::shapes::Piece>> {
        use folio_ooxml::shapes::{Look, Piece};
        let paragraph = self.collected.paragraphs.get(index)?;
        // A picture, shown or hidden on this step, keeps the label a
        // picture too, with no room kept for it in text (D-1642-3).
        if paragraph.objects.iter().any(|o| o.image.is_some()) {
            return None;
        }
        let full = run_style(self.props, &paragraph.style);
        let mut placed = Vec::new();
        // The formulas the paragraph that holds the drawing has collected
        // so far stay its own.
        let outer = std::mem::take(&mut self.inline_math);
        let runs = self.runs(paragraph, &TextStyle::default(), fonts, None, &mut placed);
        let math = std::mem::replace(&mut self.inline_math, outer);
        if !placed.is_empty() {
            return None;
        }
        let look = |style: &TextStyle| {
            let font = style.font.as_ref().or(full.font.as_ref());
            Look {
                font: fonts.family(font).unwrap_or_else(|| fonts.minor.clone()),
                size: style.size.or(full.size).unwrap_or(1800),
                color: match style.color.or(full.color) {
                    Some(Color::Rgb(rgb)) => rgb,
                    _ => Rgb(0, 0, 0),
                },
                bold: style.bold.or(full.bold).unwrap_or(false),
                italic: style.italic.or(full.italic).unwrap_or(false),
                caps: style.caps.or(full.caps).unwrap_or(false),
                baseline: style.baseline.or(full.baseline).unwrap_or(0),
                spacing: style.spacing.unwrap_or(0),
                hidden: style.hidden,
            }
        };
        let mut pieces = Vec::new();
        let mut formulas = math.into_iter().peekable();
        // What the step hides keeps its place in the label's box and shows
        // nothing (SPEC §10.4), as body text a step hides does (#1262).
        for (i, run) in runs.iter().enumerate() {
            while let Some(m) = formulas.next_if(|m| m.at <= i) {
                pieces.push(Piece::Math {
                    look: look(&m.style),
                    math: m.math,
                    fallback: m.fallback,
                });
            }
            pieces.push(Piece::Run {
                text: run.text.clone(),
                look: look(&run.style),
                provenance: run.provenance,
            });
        }
        for m in formulas {
            pieces.push(Piece::Math {
                look: look(&m.style),
                math: m.math,
                fallback: m.fallback,
            });
        }
        Some(pieces)
    }

    /// Warns, once per build, of a backdrop left out of the deck: a
    /// table's own, or an element's in a table's cell, inside a grouped
    /// element or in the slide's title, where PowerPoint holds its text in
    /// a cell, a group's shape or the title placeholder.
    fn backdrop_left_out(&mut self, block: &TextBlock) {
        self.warn_once(
            "backdrop-left-out",
            block.span,
            "PowerPoint holds this element's text where no backdrop can go (a table, a \
             table's cell, an element written as grouped shapes or a part of one, or the slide's \
             title), so its backdrop or grid is left out of the PowerPoint file"
                .into(),
        );
    }

    /// An element's backdrop, with the provenance of what it draws.
    fn backdrop(&mut self, block: &TextBlock) -> Option<Backdrop> {
        let drawn = block.backdrop.clone()?;
        let graphics = folio_core::style::GroupId::GRAPHICS;
        let style = self.step_style(block.location, &block.style);
        let group = style.group(graphics).clone();
        if !self.step.as_ref().is_some_and(|step| step.moment) {
            self.graphics.insert(block.location, group);
        } else if self.graphics.get(&block.location) != Some(&group) {
            self.redrawn.insert(block.location);
        }
        Some(self.backdrop_of(block, drawn))
    }

    /// `drawn`, the backdrop of an element or nothing, over its own box.
    fn backdrop_of(
        &mut self,
        block: &TextBlock,
        drawn: std::sync::Arc<folio_core::text::TextBackdrop>,
    ) -> Backdrop {
        let id = self.id(block.span, block.location);
        let ids = drawn
            .items
            .iter()
            .map(|item| {
                let key = (item.span, item.location);
                (key, self.id(item.span, item.location))
            })
            .collect();
        // The element's colour, as the step shows it, lies under it, over
        // the slide's.
        let style = self.step_style(block.location, &block.style);
        let fill = match Look::styled(self.props, style, block.span, self.under).fill {
            Some(Color::Rgb(rgb)) => Some(rgb),
            _ => None,
        };
        Backdrop {
            drawn,
            name: block.element.name.to_string(),
            id,
            ids,
            boxed: Box::new(folio_core::layout::BlockBox::of(
                style,
                self.props,
                block.span,
                Abs::zero(),
                Abs::zero(),
            )),
            fill,
            slots: self.slots.clone(),
            corners: None,
            ruled: Vec::new(),
            relined: ruled::holds_relined(block, &self.relined),
        }
    }

    /// Whether a block's own box shows on some step or moment of its slide,
    /// so that its text is set the same way on all of them.
    fn boxed_ever(&self, block: &TextBlock) -> bool {
        self.boxed(block).is_some()
            || self.boxed_steps.contains(&block.location)
            || self.boxed_in_style(block, &block.style).is_some()
    }

    /// Whether a block's own box shows, by its background or a border, and
    /// which of the two it is.
    fn boxed(&self, block: &TextBlock) -> Option<&'static str> {
        self.boxed_in_style(block, self.step_style(block.location, &block.style))
    }

    /// [`Self::boxed`] of the block in a style.
    fn boxed_in_style(&self, block: &TextBlock, style: &ComputedStyle) -> Option<&'static str> {
        let look = Look::styled(self.props, style, block.span, self.under);
        match look.fill {
            Some(_) => Some("background"),
            None => look.borders.iter().any(Option::is_some).then_some("border"),
        }
    }

    /// Notes for the export report that a block's box is not drawn: one of
    /// a template's parts, or of an element whose text a table's cell, a
    /// grouped element or the title holds.
    fn box_left_out(&mut self, block: &TextBlock) {
        let drawn = self.inner_drawn.contains(&block_id(block)) || block.table.is_some();
        if self.hiding == 0
            && !drawn
            && !self.box_of(block).is_slide()
            && let Some(property) = self.boxed(block)
            && self.boxes_left_out.insert(block.location)
        {
            let at = self.id(block.span, block.location);
            // A part of its template by the part's name, as a rule has it.
            let element = match &block.part {
                Some(part) => format!("{} {part}", block.element),
                None => block.element.to_string(),
            };
            self.render.unsupported.push((property, element, at));
        }
    }

    /// Notes for the export report that the box behind an element's text is
    /// not drawn, as its text is on another slide or page.
    fn leave_box(&mut self, location: Location) {
        let Some(block) = self.blocks.get(&location).copied() else {
            return;
        };
        if self.boxes_left_out.insert(location) {
            // Its ruled lines are reported by themselves.
            let lines = self.ruled_boxes.get(&location);
            let ruled = lines.is_some();
            self.lines_cut.extend(lines.into_iter().flatten().cloned());
            let other = (block.backdrop.is_some() || !ruled).then_some("backdrop");
            if let Some(property) = self.boxed(block).or(other) {
                let at = self.id(block.span, location);
                let element = block.element.to_string();
                self.render.unsupported.push((property, element, at));
            }
        }
    }

    /// Whether an item is a box behind the slide's text, which the text
    /// need not stand clear of. A drawing with a box of its own is none.
    fn holds_text(&self, item: &Free) -> bool {
        matches!(item.kind, FreeKind::Backdrop(_))
            || self
                .boxed_in
                .values()
                .any(|around| *around == item.location)
    }

    /// The header of an element's block that its template gives a header
    /// and a body, which goes to PowerPoint as grouped shapes; `None`
    /// where it has no header, the header is the slide's title, or the
    /// template places a grid, which goes as a table.
    fn grouped_header(&self, block: &'a TextBlock) -> Option<&'a TextBlock> {
        let header = block.children.iter().find_map(|c| match c {
            TextFlow::Block(b)
                if b.location == block.location
                    && b.part.as_ref().map(|p| p.as_str())
                        == Some(folio_core::style::HEADER_PART) =>
            {
                Some(b)
            }
            _ => None,
        })?;
        // The slide's title, the header or a part inside it, stays the
        // title, and the element is not grouped.
        (!self.holds_title(header) && !holds_grid(block)).then_some(header)
    }

    /// Whether an element goes to PowerPoint as grouped shapes, and then the
    /// header it has: one shown with a template of a header and a body, or
    /// with one that draws boxes around its text.
    fn grouped_as(&self, block: &'a TextBlock) -> Option<Option<&'a TextBlock>> {
        use folio_component::ExportClass;
        let mapping = self.mapping(&block.location);
        if matches!(
            mapping,
            None | Some(Mapping::Template(ExportClass::HeaderBody))
        ) && let Some(header) = self.grouped_header(block)
        {
            return Some(Some(header));
        }
        let own = matches!(mapping, None | Some(Mapping::Template(_)));
        (own && !self.box_of(block).is_slide() && self.boxes_text(block)).then_some(None)
    }

    /// Whether the slide's title is `block` or a part inside it.
    fn holds_title(&self, block: &TextBlock) -> bool {
        fn holds(block: &TextBlock, part: &TextBlock) -> bool {
            std::ptr::eq(block, part)
                || block.children.iter().any(|c| match c {
                    TextFlow::Block(b) => holds(b, part),
                    TextFlow::Paragraph(_) => false,
                })
        }
        self.title_part.is_some_and(|title| holds(block, title))
    }

    /// Whether an element's template draws a box around part of its text
    /// (`box(..)` with a background or a border), without a header or a
    /// grid: grouped shapes too, the box behind the text (#2061).
    fn boxes_text(&self, block: &TextBlock) -> bool {
        self.part_box(block).is_some() && !holds_grid(block) && !self.holds_title(block)
    }

    /// The first of the parts inside `block` that the template it comes
    /// from draws a box for, whichever step is shown.
    fn part_box<'b>(&self, block: &'b TextBlock) -> Option<&'b TextBlock> {
        block.children.iter().find_map(|child| match child {
            TextFlow::Block(b) if b.part.is_some() && b.run_in.is_none() => {
                let draws = b.table.is_none() && self.boxed_in_style(b, &b.style).is_some();
                match draws {
                    true => Some(b),
                    false => self.part_box(b),
                }
            }
            _ => None,
        })
    }

    /// Writes an element's placeholder: its name (SPEC §3.5).
    fn named(&mut self, block: &TextBlock, body: &mut TextBody) {
        let provenance = self.id(block.span, block.location);
        let text = format!("[{}]", block.element);
        self.piece(block.span, block.location, &text);
        self.piece(Span::detached(), Location::DETACHED, "");
        let paragraph = Paragraph::new(vec![DeckRun {
            text,
            style: TextStyle::default(),
            provenance,
        }]);
        self.push(body, paragraph, block.location);
    }

    /// Writes the margin notes anchored in a paragraph, each a shape of its
    /// own (SPEC §7.6).
    fn margin_notes(
        &mut self,
        paragraph: &CollectedParagraph,
        base: &TextStyle,
        fonts: &ThemeFonts,
        body: &mut TextBody,
        free: &mut Vec<Free>,
    ) {
        let collected = self.collected;
        let paused = self.paused_from(paragraph);
        for anchor in &paragraph.notes {
            // PowerPoint has no footnotes: an easy-to-edit slide has them at
            // its foot (SPEC §11.5), where another leaves them out.
            let foot = self.plain.is_some();
            let note = collected.notes.get(anchor.note);
            let Some(note) = note.filter(|n| n.margin || foot) else {
                continue;
            };
            if foot || (self.owners.is_some() && !self.in_cell) {
                // One after a pause waits for its step, as the text there
                // does.
                let waits = paused.is_some_and(|from| anchor.range.start >= from);
                self.hiding += u32::from(waits);
                match foot {
                    true => self.plain_note(note, base, fonts),
                    false => self.block(note, base, fonts, 0, body, free, true),
                }
                self.hiding -= u32::from(waits);
            } else {
                self.warn_once(
                    "note-left-out",
                    note.span,
                    "PowerPoint gets no margin note from inside a table, a title or a grouped \
                     element, so the slide leaves it out"
                        .into(),
                );
            }
        }
    }

    /// Writes what stands in the margin beside an element written as a
    /// picture, which the picture leaves out: the margin notes anchored in
    /// it, and the blocks in the margin it holds.
    fn beside_picture(
        &mut self,
        block: &'a TextBlock,
        base: &TextStyle,
        fonts: &ThemeFonts,
        body: &mut TextBody,
        free: &mut Vec<Free>,
    ) {
        for child in &block.children {
            match child {
                TextFlow::Paragraph(index) => {
                    let paragraph = &self.collected.paragraphs[*index];
                    self.margin_notes(paragraph, base, fonts, body, free);
                }
                TextFlow::Block(child) if child.margin => {
                    self.block(child, base, fonts, 0, body, free, true);
                }
                TextFlow::Block(child) => self.beside_picture(child, base, fonts, body, free),
            }
        }
    }

    /// Whether no block around a figure on its slide draws a box, holds its
    /// text in a shape of its own or is written as something else in its
    /// place, which its caption would leave.
    fn stands_free(&self, figure: &TextBlock) -> bool {
        let mut at = self.parents.get(&figure.location).copied();
        // A tree, so the walk ends at the root; bounded all the same.
        for _ in 0..=self.parents.len() {
            let Some(here) = at else { break };
            if let Some(block) = self.blocks.get(&here).copied() {
                if self.box_of(block).is_slide() {
                    break;
                }
                if block.table.is_some()
                    || block.backdrop.is_some()
                    || self.boxed_ever(block)
                    || self.grouped_header(block).is_some()
                    || self.grouped_as(block).is_some()
                    || self.shaped.contains(&here)
                    || self.exports.is_some_and(|e| e.get(&here).is_some())
                    || matches!(
                        self.mapping(&here),
                        Some(Mapping::Picture | Mapping::Placeholder)
                    )
                {
                    return false;
                }
            }
            at = self.parents.get(&here).copied();
        }
        true
    }

    /// Gives back the room of a placeholder's image in a line that holds an
    /// image no placeholder does ([`Self::roomless`]).
    fn keep_shared_rooms(&mut self, block: &TextBlock) {
        for child in &block.children {
            match child {
                TextFlow::Paragraph(index) => {
                    let objects = self.collected.paragraphs[*index].objects.iter();
                    let images: Vec<Location> = objects
                        .filter(|o| o.image.is_some())
                        .map(|o| o.location)
                        .collect();
                    if images.iter().any(|l| !self.roomless.contains(l)) {
                        self.roomless.retain(|l| !images.contains(l));
                    }
                }
                TextFlow::Block(child) => self.keep_shared_rooms(child),
            }
        }
    }

    /// The missing images of a block among those at `at`.
    fn missing_in(
        &self,
        block: &TextBlock,
        at: &HashSet<Location>,
    ) -> Vec<&'a folio_core::text::TextObject> {
        let mut out = Vec::new();
        for child in &block.children {
            match child {
                TextFlow::Paragraph(index) => {
                    let objects = self.collected.paragraphs[*index].objects.iter();
                    out.extend(
                        objects.filter(|o| o.placeholder.is_some() && at.contains(&o.location)),
                    );
                }
                TextFlow::Block(child) => out.extend(self.missing_in(child, at)),
            }
        }
        out
    }

    /// The images of a block that stand in a grid's cell, in it or around it
    /// (`inside`), which a table would leave out.
    fn cell_images(&self, block: &TextBlock, inside: bool, out: &mut HashSet<Location>) {
        let inside = inside || matches!(block.table, Some(TableRole::Cell(_)));
        for child in &block.children {
            match child {
                TextFlow::Paragraph(index) if inside => {
                    let objects = self.collected.paragraphs[*index].objects.iter();
                    out.extend(objects.filter(|o| o.image.is_some()).map(|o| o.location));
                }
                TextFlow::Paragraph(_) => {}
                TextFlow::Block(child) => self.cell_images(child, inside, out),
            }
        }
    }

    /// Whether the body writes what a block holds, not its component's own
    /// output, a picture of it or its name.
    fn writes_text(&self, block: &TextBlock) -> bool {
        self.exports
            .is_none_or(|e| e.get(&block.location).is_none())
            && !matches!(
                self.mapping(&block.location),
                Some(Mapping::Picture | Mapping::Placeholder)
            )
    }

    /// Whether a figure holds anything but images outside its parts, such
    /// as its caption: words beside an image, a formula, a drawing, in a
    /// grid's cells or not.
    /// A footnote's mark is not enough, as a slide gets no footnotes.
    fn holds_more(&self, figure: &TextBlock) -> bool {
        figure.children.iter().any(|child| match child {
            TextFlow::Paragraph(index) => {
                let paragraph = &self.collected.paragraphs[*index];
                let notes = &paragraph.notes;
                let marks = |at: usize| notes.iter().any(|n| n.range.contains(&at));
                let mut text = paragraph.paragraph.text.char_indices();
                text.any(|(at, c)| !c.is_whitespace() && c != folio_text::OBJECT && !marks(at))
                    // The box of a missing image, which no placeholder of a
                    // layout holds, stands with the text (#1341).
                    || (paragraph.objects.iter())
                        .any(|o| o.image.is_none() || o.placeholder.is_some())
                    || (notes.iter())
                        .any(|n| self.collected.notes.get(n.note).is_some_and(|n| n.margin))
            }
            TextFlow::Block(child) => {
                child.part.is_none()
                    && (child.margin
                        // The caption of a figure in this one.
                        || child.children.iter().any(|c| match c {
                            TextFlow::Block(c) => {
                                c.part.is_some() && holds_words(c, self.collected)
                            }
                            TextFlow::Paragraph(_) => false,
                        })
                        || self.holds_more(child)
                        || self.formulas.display(child.location).is_some())
            }
        })
    }

    /// Whether a block stands in one of `figures`.
    fn stands_in_one(&self, block: Location, figures: &[Location]) -> bool {
        // A tree, so the walk ends at the root; bounded all the same.
        std::iter::successors(self.parents.get(&block), |l| self.parents.get(l))
            .take(self.parents.len())
            .any(|l| figures.contains(l) && self.blocks.contains_key(l))
    }

    /// Whether a block stands in a grid's cell.
    fn stands_in_cell(&self, block: &TextBlock) -> bool {
        let mut at = self.parents.get(&block.location);
        // A tree, so the walk ends at the root; bounded all the same.
        for _ in 0..=self.parents.len() {
            let Some(here) = at else { break };
            let holds = self.blocks.get(here);
            if holds.is_some_and(|b| matches!(b.table, Some(TableRole::Cell(_)))) {
                return true;
            }
            at = self.parents.get(here);
        }
        false
    }

    /// The parts of a figure that are its caption, where they can stand in a
    /// text box of their own: paragraphs of text and formulas, without
    /// boxes, pictures or margin notes, which layout places on its own page.
    fn caption_of(&self, figure: &'a TextBlock) -> Vec<&'a TextBlock> {
        let parts: Vec<&TextBlock> = figure
            .children
            .iter()
            .filter_map(|child| match child {
                TextFlow::Block(part) if part.part.is_some() => Some(part),
                _ => None,
            })
            .filter(|part| holds_words(part, self.collected))
            .collect();
        // The figure leaves the text whole, so all it holds has to be here.
        let elsewhere = self.holds_more(figure);
        let plain = |part: &&TextBlock| {
            part.backdrop.is_none()
                && self.boxed_in_style(part, &part.style).is_none()
                && paragraphs_of(part).count() == part.children.len()
                && paragraphs_of(part).all(|index| {
                    let paragraph = &self.collected.paragraphs[index];
                    let mut notes = paragraph.notes.iter();
                    paragraph.boxes.is_empty()
                        && paragraph.objects.iter().all(|o| o.math.is_some())
                        && !notes.any(|n| {
                            let note = self.collected.notes.get(n.note);
                            note.is_some_and(|note| note.margin)
                        })
                })
        };
        match !elsewhere && parts.iter().all(plain) {
            true => parts,
            false => Vec::new(),
        }
    }

    /// The text of a figure's caption ([`Self::caption_of`]), formatted
    /// directly, as it is no placeholder's.
    fn caption(
        &mut self,
        parts: &[&'a TextBlock],
        fonts: &ThemeFonts,
        free: &mut Vec<Free>,
    ) -> TextBody {
        let owners = self.owners.take();
        let grouping = std::mem::replace(&mut self.grouping, true);
        let mut body = TextBody::default();
        for part in parts {
            self.block(
                part,
                &TextStyle::default(),
                fonts,
                0,
                &mut body,
                free,
                false,
            );
        }
        self.owners = owners;
        self.grouping = grouping;
        body
    }

    /// The grouped shapes of an element shown with a template of a header
    /// and a body: the header's text, and everything else the element
    /// holds as the body's, each formatted directly as a table cell's is.
    fn group(
        &mut self,
        block: &'a TextBlock,
        header: Option<&'a TextBlock>,
        fonts: &ThemeFonts,
        free: &mut Vec<Free>,
    ) -> FreeKind {
        // The element's box over the slide's background; its header over
        // the element's box.
        let grouping = std::mem::replace(&mut self.grouping, true);
        let own_lines = self.ruled(block);
        self.grouping = grouping;
        if self.hiding == 0 {
            self.draws_lines(&own_lines);
        }
        let group_lines = self.group_lines.replace(own_lines);
        let body_look = self.look_of(block, self.under);
        let under = match body_look.fill {
            Some(Color::Rgb(rgb)) => rgb,
            _ => self.under,
        };
        let header_look = header.map(|header| self.look_of(header, under));
        // The boxes of the header's own blocks that show (a template's
        // `box(..)` with its background, a badge's border), which its one
        // text box would leave out (#1689).
        let mut inner = Vec::new();
        if let Some((header, look)) = header.zip(header_look.as_ref()) {
            let header_under = match look.fill {
                Some(Color::Rgb(rgb)) => rgb,
                _ => under,
            };
            let mut path = vec![(header.location, 0)];
            // With those in the cells of a table there.
            let over = (header_under, true);
            self.inner_looks(header, None, &mut path, over, true, &mut inner);
            divided(&mut inner);
        }
        // And those of the blocks of its body (#2061), but where it is
        // written as something else.
        let export = self.exports.and_then(|e| e.get(&block.location));
        let named = matches!(self.mapping(&block.location), Some(Mapping::Placeholder));
        let mut body_inner = Vec::new();
        if export.is_none() && !named {
            let over = (under, true);
            self.inner_looks(block, header, &mut Vec::new(), over, false, &mut body_inner);
            divided(&mut body_inner);
        }
        let boxes = inner.iter().chain(&body_inner).map(|inner| inner.block);
        let own = header.into_iter().chain([block]).map(block_id);
        let drawn: HashSet<BlockId> = boxes.chain(own).collect();
        let drawn = std::mem::replace(&mut self.inner_drawn, drawn);
        let base = TextStyle::default();
        // The group's paragraphs are not the slide body's, and a list
        // item's marker waits for a paragraph of the body.
        let owners = self.owners.take();
        let pending = self.pending.take();
        let grouping = std::mem::replace(&mut self.grouping, true);
        let grouped = self.grouped.replace(Vec::new());
        // A row's cells are set apart where the text draws boxes inside it,
        // else its text is on one line.
        let apart = !body_inner.is_empty();
        let marks_in = std::mem::replace(&mut self.marks_in, apart.then(Vec::new));
        let row_cells = std::mem::replace(&mut self.row_cells, apart.then(Vec::new));
        let mut head = BoxedText::default();
        let mut body = TextBody::default();
        let mut head_cells = Vec::new();
        let placed = free.len();
        // Its component's own output (D-92-1), or its name where it has a
        // placeholder, in place of its content.
        if let Some(blocks) = export {
            self.export_blocks(blocks, block, &base, fonts, 0, &mut body, free, true);
        } else if named {
            self.named(block, &mut body);
        }
        for child in block.children.iter().filter(|_| export.is_none() && !named) {
            match child {
                TextFlow::Block(b) if header.is_some_and(|h| std::ptr::eq(b, h)) => {
                    let apart = !inner.is_empty();
                    let marks = std::mem::replace(&mut self.marks_in, apart.then(Vec::new));
                    let cells = std::mem::replace(&mut self.row_cells, apart.then(Vec::new));
                    let before = self.grouped.as_ref().map_or(0, Vec::len);
                    self.block(b, &base, fonts, 0, &mut head.body, free, true);
                    head.marks = std::mem::replace(&mut self.marks_in, marks).unwrap_or_default();
                    head_cells = std::mem::replace(&mut self.row_cells, cells).unwrap_or_default();
                    if let Some(grouped) = &mut self.grouped {
                        head.owners = grouped.split_off(before);
                    }
                }
                TextFlow::Block(b) => self.block(b, &base, fonts, 0, &mut body, free, true),
                TextFlow::Paragraph(index) => {
                    let paragraph = &self.collected.paragraphs[*index];
                    let runs = self.runs(paragraph, &base, fonts, None, free);
                    let math = std::mem::take(&mut self.inline_math);
                    if !runs.is_empty() || !math.is_empty() {
                        let hidden = runs.iter().all(|r| r.style.hidden)
                            && math.iter().all(|m| m.style.hidden);
                        let paragraph = Paragraph {
                            hidden,
                            math,
                            ..Paragraph::new(runs)
                        };
                        self.push(&mut body, paragraph, block.location);
                    }
                }
            }
        }
        self.owners = owners;
        self.pending = pending;
        self.grouping = grouping;
        let ruled = std::mem::replace(&mut self.group_lines, group_lines).unwrap_or_default();
        let owners = std::mem::replace(&mut self.grouped, grouped).unwrap_or_default();
        self.inner_drawn = drawn;
        let marks = std::mem::replace(&mut self.marks_in, marks_in).unwrap_or_default();
        let mut cells = std::mem::replace(&mut self.row_cells, row_cells).unwrap_or_default();
        self.find_cells(block, Vec::new(), &mut cells);
        let header = header
            .filter(|_| export.is_none() && !named)
            .zip(header_look)
            .map(|(header, look)| {
                self.find_cells(header, vec![(header.location, 0)], &mut head_cells);
                GroupHeader {
                    text: head,
                    look,
                    inner,
                    cells: head_cells,
                    keeps_space: self.keeps_space(header),
                    top: None,
                }
            });
        // Its text stands in a box taller than it as `align-content` says.
        let boxed = self.box_of(block);
        // Not where it holds what layout places, which would not move with
        // its text.
        // Text with boxes in it stands where layout has it, piece by piece.
        if boxed.min_height > Abs::zero()
            && anchor(boxed.align_content).is_some()
            && body_inner.is_empty()
        {
            if free.len() == placed {
                body.anchor = anchor(boxed.align_content);
            } else {
                self.room_left_out(block);
            }
        }
        FreeKind::Group(Box::new(Grouped {
            name: block.element.name.to_string(),
            header,
            text: BoxedText {
                body,
                marks,
                owners,
                ..BoxedText::default()
            },
            look: body_look,
            inner: body_inner,
            cells,
            top: None,
            backdrop: self.backdrop(block).map(|mut b| {
                b.boxed.border = Default::default();
                b
            }),
            ruled,
            slots: self.slots.clone(),
        }))
    }

    /// The blocks inside `block`, but for the `header`, that stand by
    /// themselves in its text: those that draw a box, the parts of a
    /// template that pad their text, and rows, with the way down to each by
    /// which its box is found in the element's ([`nested_box`]). Those in the
    /// cells of a table only where `tables` says so.
    fn inner_looks(
        &self,
        block: &TextBlock,
        header: Option<&TextBlock>,
        path: &mut Vec<Step>,
        (under, seen): (Rgb, bool),
        tables: bool,
        out: &mut Vec<InnerBox>,
    ) {
        for (i, child) in block.children.iter().enumerate() {
            let TextFlow::Block(b) = child else {
                continue;
            };
            if header.is_some_and(|header| std::ptr::eq(header, b)) {
                continue;
            }
            // What is no text of the group's: a table, a run-in element,
            // whose text is its paragraph's, and what goes as a picture, by
            // its component's own output or by name.
            let row = is_row(b);
            let own = b.part.is_none();
            let table = matches!(b.table, Some(TableRole::Grid { .. })) && !row;
            let other = (table && !tables)
                || b.run_in.is_some()
                || own && self.exports.is_some_and(|e| e.get(&b.location).is_some())
                || own
                    && matches!(
                        self.mapping(&b.location),
                        Some(Mapping::Picture | Mapping::Placeholder)
                    );
            if other {
                continue;
            }
            // Not what the step or variant leaves out, nor what is written
            // as a picture, which shows its own box. A block that `space`
            // keeps shows its box without its content (#1813).
            let space = self.space_of(b);
            let shown = match b.part {
                None => self.shown(b.location),
                Some(_) => Shown::Visible(None),
            };
            let away = matches!(shown, Shown::Absent)
                || (b.part.is_none() && self.skip.contains(&b.location))
                || space == Some(SpaceKind::Measure);
            if away {
                continue;
            }
            // One that is hidden with its space kept divides the text as it
            // does where it is shown, and draws nothing.
            let seen = seen && !matches!(shown, Shown::Hidden) && space != Some(SpaceKind::Hidden);
            let look = self.look_of(b, under);
            path.push(self.step(block, i, b));
            // A list item's box would part its text from its marker.
            let name = b.element.name.as_str();
            let item = own && matches!(name, "list-item" | "enum-item" | "term-item");
            let pads = !own && b.table.is_none() && look.padding.iter().any(|p| *p != 0);
            let divides = (look.draws() || pads) && !item;
            if divides || row {
                out.push(InnerBox {
                    path: path.clone(),
                    look: match seen {
                        true => look.clone(),
                        false => look.bare(),
                    },
                    block: block_id(b),
                    divides,
                });
            }
            let under = match look.fill {
                Some(Color::Rgb(rgb)) => rgb,
                _ => under,
            };
            self.inner_looks(b, None, path, (under, seen), tables, out);
            path.pop();
        }
    }

    /// The step from `block` to its child `b`, the `i`th.
    fn step(&self, block: &TextBlock, i: usize, b: &TextBlock) -> Step {
        let before = block.children.iter().take(i).map(|child| match child {
            TextFlow::Block(earlier) => self.boxes_at(earlier, b.location),
            _ => 0,
        });
        (b.location, before.sum())
    }

    /// How many boxes of `location` layout sets for `block`, outermost ones
    /// only.
    fn boxes_at(&self, block: &TextBlock, location: Location) -> usize {
        if block.part.is_none()
            && (matches!(self.shown(block.location), Shown::Absent)
                || self.skip.contains(&block.location))
        {
            return 0;
        }
        if block.location == location {
            let empty = block.children.is_empty()
                && !self.keeps_space(block)
                && self.box_of(block).min_height == Abs::zero();
            return usize::from(!empty);
        }
        let inside = block.children.iter().map(|child| match child {
            TextFlow::Block(b) => self.boxes_at(b, location),
            _ => 0,
        });
        inside.sum()
    }

    /// Finds the ways down to the `cells` inside `block`, which `path` leads
    /// to.
    fn find_cells(&self, block: &TextBlock, mut path: Vec<Step>, cells: &mut [RowCell]) {
        for cell in cells {
            let from = path.len();
            self.path_to(block, cell.block, &mut path);
            cell.path = path.clone();
            path.truncate(from);
        }
    }

    /// The way from `block` down to the block `target` inside it, added to
    /// `path`; whether there is one.
    fn path_to(&self, block: &TextBlock, target: BlockId, path: &mut Vec<Step>) -> bool {
        for (i, child) in block.children.iter().enumerate() {
            let TextFlow::Block(b) = child else {
                continue;
            };
            path.push(self.step(block, i, b));
            if block_id(b) == target || self.path_to(b, target, path) {
                return true;
            }
            path.pop();
        }
        false
    }

    /// What keeps the space of a block whose content is left out (SPEC
    /// §6.3); `None` where it shows its content.
    fn space_of(&self, block: &TextBlock) -> Option<SpaceKind> {
        self.collected
            .spaces
            .iter()
            .find(|s| s.location == block.location && s.part == block.part)
            .map(|s| s.kind)
    }

    /// Whether `block`, or a block in it, keeps a space in place of its
    /// content on the step.
    fn keeps_space(&self, block: &TextBlock) -> bool {
        if block.part.is_none()
            && (matches!(self.shown(block.location), Shown::Absent)
                || self.skip.contains(&block.location))
        {
            return false;
        }
        self.space_of(block)
            .is_some_and(|kind| kind != SpaceKind::Measure)
            || block
                .children
                .iter()
                .any(|child| matches!(child, TextFlow::Block(b) if self.keeps_space(b)))
    }

    /// Notes for the export report, once, that `property` of a block is not
    /// written.
    fn leaves_out(&mut self, property: &'static str, block: &TextBlock) {
        let at = self.id(block.span, block.location);
        let entry = (property, block.element.to_string(), at);
        if !self.render.unsupported.contains(&entry) {
            self.render.unsupported.push(entry);
        }
    }

    /// Notes for the export report that a block's `align-content` is left
    /// out (SPEC §11.3, D-1634-2): text a placeholder or a cell holds, a
    /// table and a component's own output stand in no box of the block's,
    /// so nothing holds the room its content is placed in.
    fn room_left_out(&mut self, block: &TextBlock) {
        if self.has_room(block) && self.left_out.insert(block.location) {
            let at = self.id(block.span, block.location);
            let element = block.element.to_string();
            self.render.unsupported.push(("align-content", element, at));
        }
    }

    /// Notes for the export report that a block's ruled lines (SPEC §6.3)
    /// are left out, whose room the slide keeps: those of a table, of a
    /// table's cell and of the slide's title.
    fn rules_left_out(&mut self, block: &TextBlock) {
        if self.hiding == 0
            && !(self.lines_drawn).contains_key(&(block.location, block.part.clone()))
            && self.is_ruled(block)
            && (self.lines_left_out).insert((block.location, block.part.clone()))
        {
            let at = self.id(block.span, block.location);
            let element = block.element.to_string();
            self.render.unsupported.push(("rule-lines", element, at));
        }
    }

    /// Whether a block is taller than its content and places it by
    /// `align-content`.
    fn has_room(&self, block: &TextBlock) -> bool {
        let boxed = self.box_of(block);
        self.hiding == 0
            && !matches!(block.table, Some(TableRole::Cell(_)))
            && !boxed.is_slide()
            && boxed.min_height > Abs::zero()
            && anchor(boxed.align_content).is_some()
    }

    /// As [`Self::room_left_out`], but for a block of the slide's text once
    /// it is known whether the text is set where layout sets it, which
    /// keeps the room ([`Self::report_rooms`]).
    fn room_waits(&mut self, block: &TextBlock) {
        if self.owners.is_none() || self.in_cell {
            self.room_left_out(block);
        } else if self.has_room(block) {
            let element = block.element.to_string();
            self.rooms.push((block.location, block.span, element));
        }
    }

    /// Notes the aligned blocks of the text just written: as set in place
    /// where the text is (`lined`), else as left out.
    fn report_rooms(&mut self, lined: bool) {
        for (location, span, element) in std::mem::take(&mut self.rooms) {
            if !self.left_out.insert(location) {
                continue;
            }
            let at = self.id(span, location);
            match lined {
                true => self.direct.push(folio_ooxml::docx::Direct {
                    property: "align-content".to_owned(),
                    element,
                    reason: folio_ooxml::report::DirectReason::FixedPlace,
                    at,
                }),
                false => self.render.unsupported.push(("align-content", element, at)),
            }
        }
    }

    /// The box of a block, its margins left out.
    fn box_of(&self, block: &TextBlock) -> folio_core::layout::BlockBox {
        folio_core::layout::BlockBox::of(
            &block.style,
            self.props,
            block.span,
            Abs::zero(),
            Abs::zero(),
        )
    }

    /// A component's output for the instance whose block is `owner`: its
    /// paragraphs and lists into the body, its tables and images placed
    /// where the instance's box is, and its parts as the instance's own.
    #[allow(clippy::too_many_arguments)]
    fn export_blocks(
        &mut self,
        blocks: &[ExportBlock],
        owner: &'a TextBlock,
        base: &TextStyle,
        fonts: &ThemeFonts,
        depth: u8,
        body: &mut TextBody,
        free: &mut Vec<Free>,
        lists: bool,
    ) {
        for block in blocks {
            match block {
                ExportBlock::Paragraph(inlines) => {
                    let mut runs = Vec::new();
                    let id = self.id(owner.span, owner.location);
                    export_runs(inlines, &TextStyle::default(), id, &mut runs);
                    for run in &runs {
                        self.piece(owner.span, owner.location, &run.text);
                    }
                    self.piece(Span::detached(), Location::DETACHED, "");
                    let (bullet, level) = match self.pending.take() {
                        Some((bullet, level, _)) => (bullet, level),
                        None => (Bullet::None, depth.saturating_sub(1)),
                    };
                    let paragraph = Paragraph {
                        runs,
                        level,
                        bullet,
                        ..Paragraph::new(Vec::new())
                    };
                    self.push(body, paragraph, owner.location);
                }
                ExportBlock::List { numbered, items } => {
                    for (i, item) in items.iter().enumerate() {
                        // PowerPoint numbers from 1 to 32,767; items past
                        // that are unmarked.
                        let bullet = match (*numbered, u32::try_from(i + 1)) {
                            (true, Ok(n)) if n <= 32_767 => Bullet::Number(n),
                            (true, _) => Bullet::None,
                            (false, _) => Bullet::Inherit,
                        };
                        self.pending = Some((bullet, depth, None));
                        self.export_blocks(item, owner, base, fonts, depth + 1, body, free, lists);
                        self.pending = None;
                    }
                }
                ExportBlock::Table { header_rows, rows } => {
                    // A list item's marker waits for a paragraph, not a cell,
                    // and the cells' paragraphs are not the body's.
                    let pending = self.pending.take();
                    let owners = self.owners.take();
                    let grouped = self.grouped.take();
                    let header = (self.marks_in.take(), self.row_cells.take());
                    let columns = rows.iter().map(|r| r.len()).max().unwrap_or(0).max(1);
                    let mut table_rows = Vec::with_capacity(rows.len());
                    for row in rows {
                        let mut cells = Vec::with_capacity(columns);
                        for i in 0..columns {
                            let mut cell = TextBody::default();
                            if let Some(blocks) = row.get(i) {
                                // A table or image in a cell is placed with
                                // the instance's other boxes.
                                self.export_blocks(
                                    blocks,
                                    owner,
                                    &TextStyle::default(),
                                    fonts,
                                    0,
                                    &mut cell,
                                    free,
                                    lists,
                                );
                            }
                            cells.push(TableCell::Cell {
                                body: cell,
                                colspan: 1,
                                rowspan: 1,
                                top: None,
                                bottom: None,
                                left: None,
                                right: None,
                            });
                        }
                        table_rows.push((370_840, cells));
                    }
                    let mut table = Table {
                        columns: vec![0; columns],
                        rows: table_rows,
                        header: *header_rows > 0,
                    };
                    grid::own_weight(&mut table);
                    free.push(Free {
                        location: owner.location,
                        kind: FreeKind::Table(table, grid::TableCells::default()),
                    });
                    self.pending = pending;
                    self.owners = owners;
                    self.grouped = grouped;
                    (self.marks_in, self.row_cells) = header;
                }
                ExportBlock::Image { image, alt } => {
                    // Read and checked as a document's own image is.
                    let Ok(loaded) = folio_core::image::read_image(image.bytes().clone()) else {
                        self.warn_once(
                            "export-image",
                            owner.span,
                            "an image a component gives for PowerPoint cannot be read, so it is \
                             left out"
                                .into(),
                        );
                        continue;
                    };
                    let text_image = folio_core::text::TextImage {
                        loaded,
                        width: Value::Auto,
                        alt: Some(alt.clone()),
                        fit: std::array::from_fn(|_| Value::Auto),
                    };
                    if let Some(picture) = self.picture(owner.span, owner.location, &text_image) {
                        free.push(Free {
                            location: owner.location,
                            kind: FreeKind::Picture(picture, None),
                        });
                    }
                }
                ExportBlock::Part(name) => {
                    let own = name.as_str() == folio_component::BODY;
                    for child in &owner.children {
                        match child {
                            TextFlow::Block(part)
                                if part.part.as_ref() == Some(name)
                                    || (own && part.part.is_none()) =>
                            {
                                self.block(part, base, fonts, depth, body, free, lists);
                            }
                            TextFlow::Paragraph(index) if own => {
                                self.first_paragraphs
                                    .entry(owner.location)
                                    .or_insert((*index, owner));
                                let paragraph = &self.collected.paragraphs[*index];
                                let runs = self.runs(paragraph, base, fonts, None, free);
                                let math = std::mem::take(&mut self.inline_math);
                                let (bullet, level) = match self.pending.take() {
                                    Some((bullet, level, _)) => (bullet, level),
                                    None => (Bullet::None, depth.saturating_sub(1)),
                                };
                                if !runs.is_empty() || !math.is_empty() || bullet != Bullet::None {
                                    let paragraph = Paragraph {
                                        runs,
                                        level,
                                        bullet,
                                        math,
                                        ..Paragraph::new(Vec::new())
                                    };
                                    self.push(body, paragraph, owner.location);
                                }
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// Adds a paragraph to a text body, noting, in the slide's body, the
    /// block whose box measures it.
    fn push(&mut self, body: &mut TextBody, paragraph: Paragraph, owner: Location) {
        let paragraph = self.plain_paragraph(paragraph, body.paragraphs.is_empty());
        body.paragraphs.push(Paragraph {
            align: paragraph.align.or_else(|| self.aligned()),
            ..paragraph
        });
        if let Some(owners) = &mut self.owners {
            owners.push(owner);
            self.owner_columns.push(self.columns);
            if let Some(around) = self
                .enclosing
                .iter()
                .rev()
                .find(|l| self.around.contains(l))
            {
                self.boxed_in.insert(owner, *around);
            }
        } else if let Some(grouped) = &mut self.grouped {
            grouped.push(owner);
            if self.title_insets.is_some() {
                let inset = self.block_insets();
                let insets = self.title_insets.iter_mut();
                insets.for_each(|insets| {
                    insets.entry(owner).or_insert(inset);
                });
            }
        }
    }

    /// How the paragraphs of the block being written are aligned, where not
    /// as the placeholder's text is. Folio does not know how a template
    /// aligns its text, so there only what differs from the document's says
    /// so.
    fn aligned(&self) -> Option<folio_ooxml::deck::Align> {
        let own = grid::alignment(self.props, &self.enclosing_blocks.last()?.style);
        let document = || grid::alignment(self.props, &self.styled_root.style);
        own.filter(|_| !self.on_template || own != document())
    }

    /// How far in the box of the element at `location`, the innermost being
    /// written, starts from the outermost list around it in its column, in
    /// EMU: a list that is a column set has its own padding outside its
    /// columns.
    fn list_inset(&self, location: Location) -> i64 {
        let blocks = &self.enclosing_blocks;
        let set = |b: &&TextBlock| crate::docx::columns_of(self.props, &b.style).is_some();
        let within = &blocks[blocks.iter().rposition(set).map_or(0, |at| at + 1)..];
        let start = crate::docx::hanging_start(self.props, within.iter().copied());
        // The element's own box holds its padding, and that of its
        // template's parts, which share its location.
        let own = within
            .iter()
            .filter(|b| b.location == location && b.run_in.is_none())
            .map(|b| crate::docx::content_start(self.props, b))
            .fold(Abs::zero(), |a, b| a + b);
        emu((start - own).max(Abs::zero()))
    }

    /// How far in from the sides of the outermost block being written the text
    /// of the innermost stands, in EMU, by the padding and borders of the
    /// blocks between: at its start, but for the indents of a list, which its
    /// items have of their own. A block aligned in the body's box leaves the
    /// blocks around it (D-1646-1).
    fn block_insets(&self) -> (i64, i64) {
        let body = |b: &&TextBlock| folio_core::layout::in_body(b, self.props);
        let from = self.enclosing_blocks.iter().rposition(body).unwrap_or(0);
        let blocks = self.enclosing_blocks[from..].iter().copied();
        let list = crate::docx::hanging_start(self.props, blocks.clone());
        let (mut start, mut end) = (Abs::zero(), 0);
        for block in blocks.filter(|b| b.run_in.is_none()) {
            start += crate::docx::content_start(self.props, block);
            let [.., right, _] = Look::of(self.props, block, Rgb(0xff, 0xff, 0xff)).padding;
            end += right;
        }
        (emu((start - list).max(Abs::zero())), end)
    }

    /// The columns of a slide's body (SPEC §13.2): those of the column set
    /// all its paragraphs stand in, else one, with a warning where a set
    /// holds only some of them.
    fn body_columns(&mut self) -> Option<folio_ooxml::deck::TextColumns> {
        let columns = std::mem::take(&mut self.owner_columns);
        let span = self.set_span.take();
        let first = *columns.first()?;
        if columns.iter().all(|c| *c == first) {
            return first.map(|c| folio_ooxml::deck::TextColumns {
                count: c.count,
                // Twentieths of a point to EMU.
                space: i64::from(c.space) * 635,
            });
        }
        if let Some(span) = span.filter(|_| columns.iter().any(Option::is_some)) {
            self.warn_once(
                "pptx-columns",
                span,
                "PowerPoint sets this slide's body in one column, as a column set holds only \
                 part of it: it sets a text body in columns whole or not at all"
                    .into(),
            );
        }
        None
    }

    /// The text of `blocks`, elements of a slide that stand in one area, in
    /// a text body, and the block of each of its paragraphs. What stands in
    /// other areas of the slide, and its `title`, are left out of it
    /// ([`Self::skip`]).
    fn text(
        &mut self,
        blocks: &[Location],
        title: Option<Location>,
        (base, fonts): (&TextStyle, &ThemeFonts),
        text: &mut TextBody,
        free: &mut Vec<Free>,
    ) -> Vec<Location> {
        self.owners = Some(Vec::new());
        self.owner_columns.clear();
        self.set_span = None;
        self.in_order = false;
        self.away.clear();
        for location in blocks {
            let Some(block) = self.blocks.get(location).copied() else {
                continue;
            };
            // Itself is not left out, but for the title and the parts of a
            // picture's block.
            let own = title != Some(*location)
                && !self.pictures.contains(location)
                && self.skip.remove(location);
            self.block(block, base, fonts, 0, text, free, true);
            if own {
                self.skip.insert(*location);
            }
        }
        text.columns = self.body_columns();
        text.grows = text.columns.is_some() && !std::mem::take(&mut self.in_order);
        self.owners.take().unwrap_or_default()
    }

    /// The number of an enum item: its marker's number, where it is one.
    /// The bullet of an enum item: PowerPoint's arabic numbers where the
    /// item's marker is one (`3.`), else none, and the marker stays in the
    /// text (`(a)`, `iv.`, `1.2.`), as Folio numbers it.
    fn number(&self, block: &TextBlock) -> Bullet {
        self.resolution
            .marker(block.location)
            .and_then(|m| {
                let number = m.text.trim().strip_suffix('.')?;
                if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                // PowerPoint numbers from 1 to 32,767; others stay text.
                number
                    .parse()
                    .ok()
                    .filter(|n| (1..=32_767).contains(n))
                    .map(Bullet::Number)
            })
            .unwrap_or(Bullet::None)
    }

    /// The images of a block's paragraphs, as pictures.
    fn images(&mut self, block: &TextBlock, out: &mut Vec<(Location, DeckPicture)>) {
        for child in &block.children {
            match child {
                TextFlow::Paragraph(index) => {
                    let paragraph = &self.collected.paragraphs[*index];
                    for object in &paragraph.objects {
                        if let Some(image) = &object.image
                            && object.placeholder.is_none()
                            && let Some(picture) = self.picture(object.span, object.location, image)
                        {
                            out.push((object.location, picture));
                        }
                    }
                }
                TextFlow::Block(child) => self.images(child, out),
            }
        }
    }

    fn picture(
        &mut self,
        span: Span,
        location: Location,
        image: &folio_core::text::TextImage,
    ) -> Option<DeckPicture> {
        let loaded = &image.loaded;
        let bytes = loaded.image.bytes().to_vec();
        let upright = loaded.image.orientation() == folio_component::Orientation::Normal;
        let stored = match loaded.image.format() {
            ImageFormat::Png => Image::Png(bytes),
            ImageFormat::Jpeg if upright => Image::Jpeg(bytes),
            other => match self.render.image(&loaded.image, loaded.size) {
                Some(image) => vector(image, &loaded.image),
                None => {
                    self.warn_once(
                        "image-format",
                        span,
                        eco_format!(
                            "this {} image cannot be converted for PowerPoint, so it is left out",
                            other.name()
                        ),
                    );
                    return None;
                }
            },
        };
        let id = self.id(span, location);
        // Its box's shape, as layout gives it (`aspect-ratio`), and how the
        // box crops and rounds it (#1633); the frame it is fitted to is
        // its laid-out box.
        let shape =
            folio_core::layout::image_size(image, loaded.size.width.max(Abs::pt(1.0)), Abs::zero());
        let crate::office_shapes::OfficePicture { size, clip, .. } =
            crate::office_shapes::picture_clip(image, shape);
        Some(DeckPicture {
            image: stored,
            width: emu(size.width),
            height: emu(size.height),
            alt: image.alt.as_deref().unwrap_or("").to_owned(),
            provenance: id,
            clip,
        })
    }

    /// The width a picture keeps in its line's text on a slide, as Folio's
    /// layout sizes it, where it stands among words (an icon, D-1642-3):
    /// `None` for a picture alone in its paragraph, such as a figure's, and
    /// for one sized by a share of the line or by its natural width that
    /// layout sets beside no words ([`widths_beside_words`]).
    fn in_text_width(
        &self,
        text: &str,
        at: Location,
        image: &folio_core::text::TextImage,
    ) -> Option<Abs> {
        if !has_words(text) {
            return None;
        }
        match &image.width {
            Value::Length(width) => Some(*width),
            _ => self.widths.get(&at).copied(),
        }
    }

    /// The runs of a paragraph, formatted as they differ from `base`;
    /// images go to `free` and inline formulas to [`Cx::inline_math`]. A list
    /// item's marker, which PowerPoint sets itself, is left out.
    fn runs(
        &mut self,
        paragraph: &CollectedParagraph,
        base: &TextStyle,
        fonts: &ThemeFonts,
        marker: Option<&str>,
        free: &mut Vec<Free>,
    ) -> Vec<DeckRun> {
        let text = paragraph.paragraph.text.as_str();
        let mut skip = match marker {
            Some(marker) if text.starts_with(marker) => marker.len(),
            Some(marker) if text.starts_with(marker.trim_end()) => marker.trim_end().len(),
            _ => 0,
        };
        // And the space after the marker, however it is written.
        if skip > 0 {
            let blank = text[skip..].len() - text[skip..].trim_start().len();
            // A horizontal space that starts the item stays (SPEC §4.2).
            let segments = paragraph.paragraph.segments.iter();
            let gap = segments
                .zip(&paragraph.segments)
                .find(|(segment, style)| style.gap.is_some() && segment.range.start >= skip)
                .map_or(text.len(), |(segment, _)| segment.range.start);
            skip = (skip + blank).min(gap);
        }
        // Where the text the step's unreached pauses hide starts, as the
        // text stage recorded the pauses' places (SPEC §10.1).
        let paused_from = self.paused_from(paragraph);
        let cut_from = self.cut_from(paragraph);
        // Raised and lowered text takes its paragraph's size, which
        // PowerPoint's superscript and subscript set smaller themselves,
        // as a unit's power is written (#1073).
        let paragraph_size = run_style(self.props, &paragraph.style).size;
        let raised_size = |style: &mut TextStyle| {
            if style.baseline.is_some_and(|b| b != 0) && paragraph_size.is_some() {
                style.size = paragraph_size;
            }
        };
        let (highlights, insets) = self.inline_boxes(paragraph, paused_from, free);
        let mut runs: Vec<DeckRun> = Vec::new();
        let mut seen_math: Vec<usize> = Vec::new();
        // The runs before the last formula, which no run after it joins.
        let mut barrier = 0usize;
        for (segment, style) in paragraph
            .paragraph
            .segments
            .iter()
            .zip(paragraph.segments.iter())
        {
            let range = segment.range.clone();
            let start = range.start.max(skip.min(range.end));
            if skip > range.start {
                skip = skip.max(range.start);
            }
            match &segment.kind {
                folio_text::SegmentKind::Object => {
                    for object in paragraph
                        .objects
                        .iter()
                        .filter(|o| o.at >= range.start && o.at < range.end)
                    {
                        // A step shows an object or not; what it hides
                        // keeps its place, as a shape left out does.
                        let mut shown = self.shown(object.location);
                        if paused_from.is_some_and(|at| object.at >= at) && shown != Shown::Absent {
                            shown = Shown::Hidden;
                        }
                        if cut_from.is_some_and(|at| object.at >= at) {
                            shown = Shown::Absent;
                        }
                        // A picture among words keeps its width in the line
                        // on the steps that hide it too (D-1642-3).
                        let in_text = object
                            .image
                            .as_ref()
                            .filter(|_| object.spacer.is_none())
                            .filter(|_| !self.roomless.contains(&object.location))
                            .and_then(|image| self.in_text_width(text, object.location, image))
                            // One too large for a line stands apart in an
                            // easy-to-edit file.
                            .filter(|_| self.plain.is_none() || self.plain_small(object));
                        if self.plain.is_some() && (object.spacer.is_some() || in_text.is_some()) {
                            self.plain_leaves_picture(object, shown);
                            continue;
                        }
                        if shown == Shown::Absent
                            || (object.math.is_none()
                                && in_text.is_none()
                                && shown == Shown::Hidden)
                        {
                            // What a step hides keeps its place, as on the
                            // steps that show it.
                            if shown == Shown::Hidden && object.image.is_some() {
                                self.away.push(object.location);
                            }
                            continue;
                        }
                        if let Some(spacer) = object.spacer {
                            // The space a dynamic element keeps after what
                            // it shows (SPEC §10.5): a no-break space whose
                            // spacing makes up the width, at the box's
                            // height where that is taller than its text.
                            let computed = self.step_style(object.location, &style.style);
                            let mut style = fonts.refer(&run_style(self.props, computed));
                            shown.apply(&mut style);
                            // The box stays on the line's baseline.
                            style.baseline = None;
                            let mut size = style.size.map_or(18.0, |s| f64::from(s) / 100.0);
                            let height = spacer.height.to_pt();
                            if height > size {
                                size = height;
                                style.size = Some((height * 100.0).round() as u32);
                            }
                            // A no-break space is about a quarter of an em
                            // wide in the faces PowerPoint offers.
                            let width = (spacer.width.to_pt() - size / 4.0).max(0.0);
                            style.spacing = Some((width * 100.0).round() as i32);
                            push_run_after(
                                &mut runs,
                                DeckRun {
                                    text: "\u{a0}".into(),
                                    style: diff(&style, base),
                                    provenance: self.id(object.span, object.location),
                                },
                                barrier,
                            );
                        } else if let Some(image) = &object.image {
                            // One already on the slide, in a placeholder or
                            // over a table's cell, only keeps its room.
                            let drawn = self.drawn.contains(&object.location);
                            let kind = if shown == Shown::Hidden || drawn {
                                None
                            } else if object.placeholder.is_some() {
                                self.missing(object, fonts)
                                    .map(|missing| FreeKind::Native(Box::new(missing)))
                            } else {
                                self.picture(object.span, object.location, image)
                                    .map(|picture| {
                                        FreeKind::Picture(picture, Some(Box::new(image.clone())))
                                    })
                            };
                            let placed = drawn || kind.is_some();
                            // The cell's text stands clear of it.
                            if drawn && self.in_cell && in_text.is_none() {
                                self.away.push(object.location);
                            }
                            free.extend(kind.map(|kind| Free {
                                location: object.location,
                                kind,
                            }));
                            if shown == Shown::Hidden || placed {
                                // A picture among words, such as an icon
                                // (SPEC §7.2, D-1642-3), stands over the text
                                // where Folio's layout sets it, as a run
                                // cannot hold it: a no-break space keeps its
                                // width in the line, as a dynamic element's
                                // box is kept above.
                                if let Some(width) = in_text {
                                    self.in_text.insert(object.location);
                                    self.in_text_spacers += 1;
                                    let computed = self.step_style(object.location, &style.style);
                                    let mut style = fonts.refer(&run_style(self.props, computed));
                                    shown.apply(&mut style);
                                    style.baseline = None;
                                    let size = style.size.map_or(18.0, |s| f64::from(s) / 100.0);
                                    let width = (width.to_pt() - size / 4.0).max(0.0);
                                    let mut spacing = (width * 100.0).round() as i32;
                                    // In an inline box, as the box's text: its
                                    // highlight behind the icon, and its side's
                                    // padding where the box ends at the icon.
                                    let (from, to) =
                                        (object.at, object.at + folio_text::OBJECT.len_utf8());
                                    if let Some((_, color)) = highlights
                                        .iter()
                                        .rev()
                                        .find(|(lit, _)| lit.start <= from && to <= lit.end)
                                    {
                                        style.highlight = Some(*color);
                                    }
                                    spacing += insets
                                        .iter()
                                        .filter(|(at, _)| *at == to)
                                        .map(|(_, inset)| *inset)
                                        .sum::<i32>();
                                    // A box that starts the paragraph at the
                                    // icon: a zero-width space takes its side.
                                    if runs.is_empty()
                                        && let Some((_, left)) =
                                            insets.iter().find(|(at, _)| *at == from)
                                    {
                                        let mut side = style.clone();
                                        side.highlight = None;
                                        side.spacing = Some(*left);
                                        runs.push(DeckRun {
                                            text: "\u{200B}".into(),
                                            style: diff(&side, base),
                                            provenance: self.id(object.span, object.location),
                                        });
                                    }
                                    style.spacing = Some(spacing);
                                    push_run_after(
                                        &mut runs,
                                        DeckRun {
                                            text: "\u{a0}".into(),
                                            style: diff(&style, base),
                                            provenance: self.id(object.span, object.location),
                                        },
                                        barrier,
                                    );
                                    if self
                                        .render
                                        .reported_boxes
                                        .insert((object.span, object.location))
                                    {
                                        let provenance = self.id(object.span, object.location);
                                        self.render
                                            .over_text
                                            .push((object.element.to_string(), provenance));
                                    }
                                }
                            }
                        } else if let Some(chunk) = object.math
                            && !seen_math.contains(&chunk.formula)
                        {
                            seen_math.push(chunk.formula);
                            let math = &self.collected.maths[chunk.formula];
                            let id = self.id(math.span, math.location);
                            // A quantity alone (`#qty`, `#num`, a control's
                            // value) is text, as it reads, upright and
                            // without a warning (D-969-1).
                            if let Some(quantity) = lone_quantity(&math.formula) {
                                let mut plain = fonts.refer(&run_style(self.props, &style.style));
                                let computed = self.step_style(math.location, &style.style);
                                let mut style = fonts.refer(&run_style(self.props, computed));
                                shown.apply(&mut style);
                                raised_size(&mut style);
                                // Set as written (D-1339-1): `mm` in
                                // capitals would be another unit.
                                style.caps = style.caps.and(Some(false));
                                // Bold by its `math-weight` in light text
                                // too (D-2056-1).
                                if math.settings.bold {
                                    plain.bold = Some(true);
                                }
                                if self.math_bold(math) {
                                    style.bold = Some(true);
                                }
                                let set = merge(&style, base);
                                let family = self.written_family(&style, base, fonts);
                                let pieces = self.quantity_pieces(
                                    quantity,
                                    &math.settings.number,
                                    family.as_deref(),
                                    &set,
                                );
                                let text: String = pieces.iter().map(|(t, _)| t.as_str()).collect();
                                if self.step.is_some() {
                                    self.stepped(&style, &plain, base, &text, math.span, fonts);
                                }
                                self.piece(math.span, math.location, &text);
                                for (text, raised) in pieces {
                                    let mut style = style.clone();
                                    // A power raised from the baseline of
                                    // the text around it.
                                    if raised {
                                        style.baseline =
                                            Some(style.baseline.unwrap_or(0) + SUPERSCRIPT);
                                    }
                                    push_run_after(
                                        &mut runs,
                                        DeckRun {
                                            text,
                                            style: diff(&style, base),
                                            provenance: id,
                                        },
                                        barrier,
                                    );
                                }
                                continue;
                            }
                            let style_of = &style.style;
                            let computed = self.step_style(math.location, &style.style);
                            let mut style = fonts.refer(&run_style(self.props, computed));
                            shown.apply(&mut style);
                            style.caps = style.caps.and(Some(false));
                            let reading = math.formula.reading(&math.settings.number);
                            self.piece(math.span, math.location, &reading);
                            if folio_ooxml::omml::fits(&math.formula) {
                                // As Office Math, in the text's size and
                                // colour (SPEC §8.3).
                                let set = merge(&style, base);
                                let bold = self.math_bold(math);
                                self.inline_math.push(InlineMath {
                                    at: runs.len(),
                                    math: folio_ooxml::omml::Math {
                                        bold,
                                        ..omml(math, None, false, id)
                                    },
                                    style: TextStyle {
                                        size: set.size,
                                        // Light in a bold placeholder.
                                        bold: (!bold && base.bold == Some(true)).then_some(false),
                                        color: style.color,
                                        hidden: style.hidden,
                                        ..TextStyle::default()
                                    },
                                    fallback: reading,
                                });
                                barrier = runs.len();
                                continue;
                            }
                            self.warn_once(
                                "math-too-large",
                                math.span,
                                "a formula too large for PowerPoint's equations is its reading"
                                    .into(),
                            );
                            style.italic = Some(true);
                            if self.step.is_some() {
                                let mut plain = fonts.refer(&run_style(self.props, style_of));
                                plain.italic = Some(true);
                                self.stepped(&style, &plain, base, &reading, math.span, fonts);
                            }
                            push_run_after(
                                &mut runs,
                                DeckRun {
                                    text: reading,
                                    style: diff(&style, base),
                                    provenance: id,
                                },
                                barrier,
                            );
                        } else if let Some(drawing) = &object.drawing {
                            // A picture of the drawing as layout sets it,
                            // or with `export-as: native` its shapes
                            // (SPEC §9.4).
                            let provenance = self.id(object.span, object.location);
                            let alt = drawing.alt.as_deref().unwrap_or("").to_owned();
                            // A step that changes it lays its slide out
                            // anew (#1269).
                            self.changes |= self.step_changes(drawing);
                            let kind = match drawing.native {
                                true => FreeKind::Native(Box::new(
                                    self.native(object, drawing, provenance, alt, fonts),
                                )),
                                false => FreeKind::Laid {
                                    alt,
                                    provenance,
                                    math: None,
                                },
                            };
                            free.push(Free {
                                location: object.location,
                                kind,
                            });
                        }
                    }
                }
                folio_text::SegmentKind::Text { case, .. } => {
                    if start >= range.end {
                        continue;
                    }
                    // The pieces of the segment by the source each is from:
                    // its instance, for provenance and for what a step
                    // shows of it.
                    let mut cuts: Vec<usize> = vec![start, range.end];
                    for source in &paragraph.sources {
                        for at in [source.range.start, source.range.end] {
                            if at > start && at < range.end {
                                cuts.push(at);
                            }
                        }
                    }
                    // And where the pauses hide from, which no source need
                    // start at.
                    for at in paused_from.into_iter().chain(cut_from) {
                        if at > start && at < range.end {
                            cuts.push(at);
                        }
                    }
                    // And where highlighted boxes start and end, and the
                    // last character before a box's side.
                    let before =
                        |at: usize| text[..at].char_indices().next_back().map_or(at, |(i, _)| i);
                    for at in highlights
                        .iter()
                        .flat_map(|(lit, _)| [lit.start, lit.end])
                        .chain(insets.iter().flat_map(|(at, _)| [before(*at), *at]))
                    {
                        if at > start && at < range.end {
                            cuts.push(at);
                        }
                    }
                    cuts.sort_unstable();
                    cuts.dedup();
                    for cut in cuts.windows(2) {
                        let (from, to) = (cut[0], cut[1]);
                        // A line that ends at a horizontal space drops it
                        // (SPEC §4.2).
                        if crate::office_shapes::dropped_gap(text, from..to, style) {
                            continue;
                        }
                        // PowerPoint sets capitals itself (`cap`), but has
                        // no small letters of its own: they are written so
                        // (D-1339-1), with
                        // the paragraph's text deciding where words end.
                        let lowered = *case == folio_text::Case::Lower;
                        let written = if lowered {
                            Cow::Owned(folio_text::case::transform_range(
                                text,
                                from..to,
                                *case,
                                segment.lang.as_ref(),
                            ))
                        } else {
                            Cow::Borrowed(&text[from..to])
                        };
                        let piece: String = written
                            .chars()
                            .filter(|c| *c != folio_text::OBJECT)
                            .map(|c| if c == '\u{2028}' { '\n' } else { c })
                            .collect();
                        // A hung trailer in a paragraph of its own starts
                        // with the gap that keeps it off the text.
                        let gap = paragraph.hung_from == Some(0) && from == 0;
                        let piece = match gap {
                            true => piece.trim_start_matches('\u{2003}').to_owned(),
                            false => piece,
                        };
                        if piece.is_empty() && !gap {
                            continue;
                        }
                        let source = paragraph
                            .sources
                            .iter()
                            .find(|s| s.range.start <= from && from < s.range.end);
                        // The innermost instance the text is in.
                        let location = source
                            .map(|s| s.location)
                            .filter(|l| *l != Location::DETACHED)
                            .unwrap_or(paragraph.location);
                        let mut shown = self.shown(location);
                        if shown == Shown::Absent || cut_from.is_some_and(|at| from >= at) {
                            continue;
                        }
                        if paused_from.is_some_and(|at| from >= at) {
                            shown = Shown::Hidden;
                        }
                        let id = self.id(paragraph.span, location);
                        // PowerPoint has no margin beside its text: a hung
                        // trailer stays in the placeholder (D-1343-1).
                        if paragraph.hung_from.is_some_and(|at| from <= at && at < to) {
                            let element = self
                                .element_name(location)
                                .or_else(|| self.enclosing_names.last().cloned())
                                .unwrap_or_default();
                            self.render
                                .unsupported
                                .push(("trailer-position", element, id));
                        }
                        if piece.is_empty() {
                            continue;
                        }
                        if lowered {
                            let element = self
                                .element_name(location)
                                .or_else(|| self.enclosing_names.last().cloned())
                                .unwrap_or_default();
                            self.direct.push(folio_ooxml::docx::Direct {
                                property: "text-transform".to_owned(),
                                element,
                                reason: folio_ooxml::report::DirectReason::FixedText,
                                at: id,
                            });
                        }
                        if let Some(source) = source {
                            let exact = source.within.len() == source.range.len();
                            let within = match exact {
                                true => {
                                    let at = source.within.start + (from - source.range.start);
                                    at..at + (to - from)
                                }
                                false => source.within.clone(),
                            };
                            self.pieces.push(Piece {
                                source: source.span,
                                location,
                                within,
                                exact,
                                text: piece.as_str().into(),
                            });
                        } else {
                            self.piece(Span::detached(), location, &piece);
                        }
                        // As the text stage set it, where a step may
                        // set it otherwise.
                        let plain = self
                            .step
                            .is_some()
                            .then(|| fonts.refer(&run_style(self.props, &style.style)));
                        let now = self.step_text(location, &style.style);
                        let segment_style = style;
                        let mut style = fonts.refer(&now);
                        shown.apply(&mut style);
                        raised_size(&mut style);
                        if let Some(plain) = plain {
                            let at = source.map_or(paragraph.span, |s| s.span);
                            self.stepped(&style, &plain, base, &piece, at, fonts);
                        }
                        // The innermost highlighted box around the text.
                        if let Some((_, color)) = highlights
                            .iter()
                            .rev()
                            .find(|(lit, _)| lit.start <= from && to <= lit.end)
                        {
                            style.highlight = Some(*color);
                        }
                        // A box's padding and border as the space after
                        // the character before its side, so that the text
                        // after it stands where layout sets it, at its
                        // shape's side.
                        let inset: i32 = insets
                            .iter()
                            .filter(|(at, _)| *at == to && before(to) == from)
                            .map(|(_, inset)| *inset)
                            .sum();
                        // A box that starts the paragraph's text has no
                        // character before it: a zero-width space takes
                        // its left side.
                        if runs.is_empty()
                            && let Some((_, left)) = insets.iter().find(|(at, _)| *at == from)
                        {
                            let mut side = style.clone();
                            side.highlight = None;
                            side.spacing = Some(side.spacing.unwrap_or(0) + left);
                            runs.push(DeckRun {
                                text: "\u{200B}".into(),
                                style: diff(&side, base),
                                provenance: id,
                            });
                        }
                        // A horizontal space is one space, as wide as it is
                        // by its character spacing (D-1345-4).
                        let size = style.size.map_or(18.0, |s| f64::from(s) / 100.0);
                        let spacing = crate::office_shapes::gap_spacing(
                            segment_style,
                            piece.chars().next(),
                            size,
                            self.faces,
                        );
                        if let Some(spacing) = spacing {
                            style.spacing = Some((spacing * 100.0).round() as i32);
                        }
                        if inset != 0 {
                            style.spacing = Some(style.spacing.unwrap_or(0) + inset);
                        }
                        let mut written = diff(&style, base);
                        // It says its size, so that the look a template or
                        // the master gives the text does not change it.
                        if spacing.is_some() {
                            written.size = style.size;
                        }
                        push_run_after(
                            &mut runs,
                            DeckRun {
                                text: piece,
                                style: written,
                                provenance: id,
                            },
                            barrier,
                        );
                    }
                }
            }
        }
        self.pieces.push(Piece {
            source: Span::detached(),
            location: Location::DETACHED,
            within: 0..0,
            exact: false,
            text: EcoString::new(),
        });
        // The formulas of the paragraph, which stand between its runs: the
        // runs are trimmed only at the paragraph's own start and end.
        let maths = &mut self.inline_math;
        // A paragraph that only spaces are left of, as where the `#only`
        // it held is not there, is no paragraph.
        let blank = |c: char| c.is_whitespace() && c != '\u{a0}';
        if maths.is_empty() && runs.iter().all(|r| r.text.trim_matches(blank).is_empty()) {
            runs.clear();
        }
        // Nor does a paragraph start with one.
        while maths.first().is_none_or(|m| m.at > 0)
            && let Some(first) = runs.first_mut()
        {
            // A no-break space stays: it keeps the room of a picture or a
            // dynamic element's box (D-1642-3).
            let trimmed = first.text.trim_start_matches(blank).to_owned();
            if trimmed.is_empty() {
                runs.remove(0);
                for math in maths.iter_mut() {
                    math.at -= 1;
                }
            } else {
                first.text = trimmed;
                break;
            }
        }
        // A footnote anchor's marker, where a note is not shown, leaves
        // trailing spaces; PowerPoint's text needs no trailing space.
        while maths.last().is_none_or(|m| m.at < runs.len())
            && let Some(last) = runs.last_mut()
        {
            let trimmed = last.text.trim_end_matches(blank).len();
            last.text.truncate(trimmed);
            if !last.text.is_empty() {
                break;
            }
            runs.pop();
        }
        runs
    }

    /// The boxes of a paragraph's inline elements (SPEC §7.2) as
    /// PowerPoint has them (D-1631-2): a box with a border is a shape
    /// behind the text where Folio's layout sets it, added to `free`; the
    /// fill of one without is the highlight of its runs, returned with the
    /// bytes it covers, outer boxes first. A run has no padding, so a
    /// highlight's is left out and reported; a shape's padding and border
    /// are returned as the space after the character that ends before
    /// each side, by where it ends, in hundredths of a point. A box whose
    /// text a step hides (after `paused_from`) is drawn on a later step.
    #[allow(clippy::type_complexity)]
    fn inline_boxes(
        &mut self,
        paragraph: &CollectedParagraph,
        paused_from: Option<usize>,
        free: &mut Vec<Free>,
    ) -> (Vec<(std::ops::Range<usize>, Color)>, Vec<(usize, i32)>) {
        let mut highlights = Vec::new();
        let mut insets = Vec::new();
        for inline in &paragraph.boxes {
            let shown = self.shown(inline.location);
            if shown == Shown::Absent {
                continue;
            }
            // Text a step hides keeps its place, its box's sides too, but
            // the box is drawn from the step that shows it.
            let hidden =
                shown == Shown::Hidden || paused_from.is_some_and(|at| inline.range.start >= at);
            let style = self.step_style(inline.location, &inline.style);
            let laid = folio_core::layout::BlockBox::for_office(style, self.props, inline.span);
            let border = [
                &laid.border.top,
                &laid.border.left,
                &laid.border.bottom,
                &laid.border.right,
            ]
            .into_iter()
            .flatten()
            .next()
            .filter(|_| self.plain.is_none());
            let fill = laid.background.as_ref();
            let provenance = self.id(inline.span, inline.location);
            let first = !hidden
                && self
                    .render
                    .reported_boxes
                    .insert((inline.span, inline.location));
            if first && !hidden && border.is_some() {
                self.render
                    .placed
                    .push((inline.element.to_string(), provenance));
            }
            if border.is_some() {
                let side = |padding: Abs, border: &Option<folio_component::Stroke>| {
                    let width = padding + border.as_ref().map_or(Abs::zero(), |s| s.thickness);
                    (width.to_pt() * 100.0).round() as i32
                };
                let (left, right) = (
                    side(laid.padding.left, &laid.border.left),
                    side(laid.padding.right, &laid.border.right),
                );
                if left != 0 {
                    insets.push((inline.range.start, left));
                }
                if right != 0 {
                    insets.push((inline.range.end, right));
                }
            }
            if hidden {
                continue;
            }
            match border {
                Some(stroke) => free.push(Free {
                    location: inline.location,
                    kind: FreeKind::Inline(Box::new(InlineShape {
                        name: format!("Folio: {}", inline.element.name),
                        source: folio_core::span_map::source_ref(inline.span),
                        fill: fill.map(crate::office_shapes::rgba),
                        line: crate::office_shapes::stroke_line(stroke),
                        provenance,
                    })),
                }),
                None => {
                    if let Some(folio_component::Paint::Solid(c)) = fill {
                        highlights.push((inline.range.clone(), rgb_color(*c)));
                        // Office Math in a slide's text takes no highlight.
                        let text = &paragraph.paragraph.text;
                        if first
                            && text
                                .get(inline.range.clone())
                                .is_some_and(|t| t.contains(folio_text::OBJECT))
                        {
                            self.render.unsupported.push((
                                "background",
                                "math".to_owned(),
                                provenance,
                            ));
                        }
                    }
                    let padding = laid.padding;
                    if first
                        && [padding.top, padding.right, padding.bottom, padding.left]
                            .into_iter()
                            .any(|p| p > Abs::zero())
                    {
                        self.render.unsupported.push((
                            "padding",
                            inline.element.to_string(),
                            provenance,
                        ));
                    }
                    // A highlight has square corners.
                    if first && laid.radius.iter().any(|r| !r.is_zero()) {
                        self.render.unsupported.push((
                            "border-radius",
                            inline.element.to_string(),
                            provenance,
                        ));
                    }
                }
            }
        }
        (highlights, insets)
    }

    /// A grid's cells in order, where each stands, and how many columns and
    /// rows the grid has.
    #[allow(clippy::type_complexity)]
    fn grid_cells(
        &self,
        block: &'a TextBlock,
    ) -> (
        Vec<&'a TextBlock>,
        Vec<folio_core::layout::Place>,
        usize,
        usize,
    ) {
        // Cells in order, placed row by row with their spans.
        let cells: Vec<&'a TextBlock> = block
            .children
            .iter()
            .filter_map(|c| match c {
                TextFlow::Block(b) if matches!(b.table, Some(TableRole::Cell(_))) => Some(b),
                _ => None,
            })
            .collect();
        // Columns and places as layout counts and places them (SPEC §7.4):
        // as many columns as `column-tracks` gives or the cells ask for,
        // cells at their explicit places, the others by auto-flow.
        use folio_core::text::{CellSpec, MAX_TRACKS};
        let specs: Vec<CellSpec> = cells
            .iter()
            .map(|c| match &c.table {
                Some(TableRole::Cell(spec)) => *spec,
                _ => CellSpec {
                    colspan: 1,
                    rowspan: 1,
                    column: None,
                    row: None,
                },
            })
            .collect();
        let font_size = match block
            .style
            .value(self.props, self.props.builtin("font-size"))
        {
            Some(Value::Length(size)) => *size,
            _ => Abs::pt(11.0),
        };
        let given = block
            .style
            .value(self.props, self.props.builtin("column-tracks"))
            .and_then(|v| folio_core::layout::parse_tracks(v, font_size, Abs::pt(1000.0)))
            .map_or(0, |tracks| tracks.len());
        let asked = specs
            .iter()
            .map(|s| s.column.unwrap_or(1).saturating_sub(1) + s.colspan.min(MAX_TRACKS))
            .max()
            .unwrap_or(1);
        let columns = given.max(asked).clamp(1, MAX_TRACKS);
        let (places, row_count) = folio_core::layout::place(&specs, columns);
        (cells, places, columns, row_count)
    }

    /// A grid as a table.
    fn table(
        &mut self,
        block: &'a TextBlock,
        header_rows: usize,
        fonts: &ThemeFonts,
    ) -> (Table, grid::TableCells) {
        let (cells, places, columns, row_count) = self.grid_cells(block);
        let mut grid: Vec<Vec<Option<TableCell>>> = vec![vec![None; columns]; row_count];
        let mut placed = Vec::with_capacity(cells.len());
        let outer = folio_core::layout::BlockBox::for_office(&block.style, self.props, block.span);
        let ruled = header_rows > 0
            && block
                .style
                .value(self.props, self.props.builtin("header-rule"))
                .and_then(folio_core::layout::stroke)
                .is_some();
        let headers = folio_core::style::headers(&places, header_rows).min(row_count);
        // Whether a cell of the last column draws lines or a fill there.
        let mut covered = false;
        let base = TextStyle::default();
        // A list item's marker waits for a paragraph, not a cell.
        let pending = self.pending.take();
        for (cell, place) in cells.iter().zip(&places) {
            let (row, col) = (place.row, place.column);
            // A cell placed where another already is cannot be merged in
            // PowerPoint's table: it is left out, with a warning.
            let taken = grid
                .iter()
                .skip(row)
                .take(place.rowspan)
                .any(|r| r.iter().skip(col).take(place.colspan).any(Option::is_some));
            if taken {
                diag::report(
                    self.db,
                    Diagnostic::warning(
                        cell.span,
                        "this cell is placed over another, which a PowerPoint table cannot \
                         hold, so it is left out",
                    )
                    .with_code("pptx-table-overlap"),
                );
                continue;
            }
            let mut body = TextBody {
                anchor: anchor(AlignContent::of(&cell.style, self.props).unwrap_or_default()),
                ..TextBody::default()
            };
            let mut free = Vec::new();
            // A cell's paragraphs are not the slide body's.
            let owners = self.owners.take();
            let grouped = self.grouped.replace(Vec::new());
            let grids = self.grids.len();
            let lines = self.group_lines.take();
            self.block(cell, &base, fonts, 0, &mut body, &mut free, true);
            self.group_lines = lines;
            self.owners = owners;
            let texts = std::mem::replace(&mut self.grouped, grouped).unwrap_or_default();
            if !free.is_empty() {
                // With the grids among what is left out.
                self.grids.truncate(grids);
                self.warn_once(
                    "table-cell-content",
                    cell.span,
                    "PowerPoint tables hold text only, so a table, picture or display \
                     formula in a table cell is left out; `pptx-grid: auto` or `shapes` \
                     writes the grid as shapes, which keep it"
                        .into(),
                );
            }
            for (r, places) in grid.iter_mut().enumerate().skip(row).take(place.rowspan) {
                for (c, slot) in places.iter_mut().enumerate().skip(col).take(place.colspan) {
                    *slot = Some(TableCell::Covered {
                        horizontal: c > col,
                        vertical: r > row,
                    });
                }
            }
            if let Some(slot) = grid.get_mut(row).and_then(|r| r.get_mut(col)) {
                *slot = Some(TableCell::Cell {
                    body,
                    colspan: place.colspan as u32,
                    rowspan: place.rowspan as u32,
                    top: None,
                    bottom: None,
                    left: None,
                    right: None,
                });
            }
            // The slide's pictures that stand over it (#1797).
            let mut images = HashSet::new();
            self.cell_images(cell, true, &mut images);
            let over = images.intersection(&self.over).copied().collect();
            let boxed =
                folio_core::layout::BlockBox::for_office(&cell.style, self.props, cell.span);
            let ends = col + place.colspan >= columns;
            // A line above or below it that gives way to the grid's own goes
            // on as that one does (D-1926-1).
            let tracks = (row_count, columns);
            let [top, _, bottom, _] =
                crate::office_shapes::meets(&outer.border, ruled, headers, tracks, place);
            let mut drawn = boxed.clone();
            drawn.border.top.take_if(|_| top);
            drawn.border.bottom.take_if(|_| bottom);
            covered |= ends && grid::reaches(&drawn);
            let border = |side: &Option<folio_component::Stroke>| {
                side.as_ref().map_or(Abs::zero(), |s| s.thickness)
            };
            placed.push(grid::TablePlace {
                row,
                col,
                ends,
                insets: (
                    boxed.padding.left + border(&boxed.border.left),
                    boxed.padding.right + border(&boxed.border.right),
                ),
                heads: (
                    boxed.padding.top + border(&boxed.border.top),
                    boxed.padding.bottom + border(&boxed.border.bottom),
                ),
                whole: None,
                stands: None,
                at: cell.location,
                owners: texts,
                over,
            });
        }
        self.pending = pending;
        let cells = grid::TableCells {
            places: placed,
            inset: outer.padding.right
                + (outer.border.right.as_ref()).map_or(Abs::zero(), |s| s.thickness),
            goes_on: !covered && (grid::reaches(&outer) || ruled),
            fitted: crate::office_shapes::ends_fitted(
                self.props,
                &block.style,
                columns,
                Abs::pt(1000.0),
            ),
        };
        let rows = grid
            .into_iter()
            .map(|cells| {
                (
                    370_840,
                    cells
                        .into_iter()
                        .map(|c| {
                            c.unwrap_or(TableCell::Cell {
                                body: TextBody::default(),
                                colspan: 1,
                                rowspan: 1,
                                top: None,
                                bottom: None,
                                left: None,
                                right: None,
                            })
                        })
                        .collect(),
                )
            })
            .collect();
        let mut table = Table {
            columns: vec![0; columns],
            rows,
            header: header_rows > 0,
        };
        grid::own_weight(&mut table);
        (table, cells)
    }
}

/// The runs of a component's inline output, in `style`: strong text bold,
/// emphasised text italic.
fn export_runs(
    inlines: &[ExportInline],
    style: &TextStyle,
    id: ProvenanceId,
    out: &mut Vec<DeckRun>,
) {
    for inline in inlines {
        match inline {
            ExportInline::Text(text) => push_run(
                out,
                DeckRun {
                    text: text.to_string(),
                    style: style.clone(),
                    provenance: id,
                },
            ),
            ExportInline::Strong(inner) => {
                let style = TextStyle {
                    bold: Some(true),
                    ..style.clone()
                };
                export_runs(inner, &style, id, out);
            }
            ExportInline::Emph(inner) => {
                let style = TextStyle {
                    italic: Some(true),
                    ..style.clone()
                };
                export_runs(inner, &style, id, out);
            }
            ExportInline::LineBreak => push_run(
                out,
                DeckRun {
                    text: "\n".to_owned(),
                    style: style.clone(),
                    provenance: id,
                },
            ),
            _ => {}
        }
    }
}

/// A display formula's paragraphs with their tabs placed: the middle and
/// the end of a text box's frame, inside its insets.
fn math_tabs(mut body: TextBody, frame: Frame) -> TextBody {
    // A text box's left and right insets: 0.1in each.
    let inner = (frame.width - 2 * 91_440).max(0);
    for paragraph in &mut body.paragraphs {
        if paragraph.tabs.len() == 2 {
            paragraph.tabs[0].0 = inner / 2;
            paragraph.tabs[1].0 = inner;
        }
    }
    body
}

/// A formula of the build as Office Math: only its line `line`, or all of
/// it, set as a display or in the line.
fn omml(
    math: &folio_core::text::TextMath,
    line: Option<usize>,
    display: bool,
    provenance: ProvenanceId,
) -> folio_ooxml::omml::Math {
    folio_ooxml::omml::Math {
        formula: math.formula.clone(),
        number: math.settings.number,
        vector: math.settings.vector,
        bold: math.settings.bold,
        line,
        display,
        // An inline formula in display style (SPEC §8.3, D-1333-3).
        enlarge: math
            .display_style()
            .then_some(folio_ooxml::omml::Enlarge::PowerPoint),
        upright_text: true,
        paragraph: false,
        provenance,
    }
}

/// Adds a run to a paragraph's runs, as [`push_run`] does, but joined to
/// none of the first `barrier`, which a formula follows.
fn push_run_after(runs: &mut Vec<DeckRun>, run: DeckRun, barrier: usize) {
    if runs.len() > barrier {
        push_run(runs, run);
    } else {
        runs.push(run);
    }
}

/// Adds a run, joining it to the last where they are formatted alike.
fn push_run(runs: &mut Vec<DeckRun>, run: DeckRun) {
    if let Some(last) = runs.last_mut()
        && last.style == run.style
        && last.provenance == run.provenance
    {
        last.text.push_str(&run.text);
        return;
    }
    runs.push(run);
}

/// Where layout puts boxes of element instances on the slides' pages:
/// each box's top-left corner on its page and its size, and the box.
type Boxes = HashMap<Location, BoxOf>;

/// The first box of an element instance: its corner, its size and what it
/// holds.
type BoxOf = (folio_component::Point, folio_component::Size, Fragment);

/// Every box of each element instance in [`Boxes`], with its page: an
/// instance broken across pages has one on each.
type Extent = Vec<(usize, Frame)>;

/// The extents of the element instances measured on a layout pass, and how
/// the first line of each stands in its first box.
#[derive(Debug, Default, Clone)]
struct Extents {
    boxes: HashMap<Location, Extent>,
    first_lines: HashMap<Location, FirstLine>,
    /// How far below the top of its first box the first line of each block is
    /// that has no text in it, such as a formula alone.
    lone: HashMap<Location, i64>,
    /// The blocks whose first line starts a column set of one column, which
    /// layout keeps the leading above it outside of (SPEC §3.3).
    unled: HashSet<Location>,
    /// The blocks whose last line ends a column set, which layout keeps the
    /// leading below it outside of too (SPEC §3.3).
    unled_below: HashSet<Location>,
    /// The left and right edges of the column set of one column each block
    /// in one stands in, in EMU.
    single: HashMap<Location, (i64, i64)>,
}

impl std::ops::Deref for Extents {
    type Target = HashMap<Location, Extent>;

    fn deref(&self) -> &Self::Target {
        &self.boxes
    }
}

/// The first line of a block's text on its first page, in EMU of layout's
/// page.
#[derive(Debug, Clone, Copy)]
struct FirstLine {
    /// Its page.
    page: usize,
    /// Its baseline, from the page's top.
    baseline: i64,
    /// How far below it the last baseline of its text on that page is.
    reach: i64,
    /// How many lines the text has there.
    lines: usize,
    /// Where its marker starts and where what follows the marker does,
    /// from the page's left, in an item whose marker PowerPoint sets.
    marker: Option<(i64, i64)>,
}

/// Where layout sets the pictures with points
/// of their own in their lines (SPEC §7.1), by their elements' locations.
type Raised = HashMap<Location, folio_core::layout::PlacedPicture>;

/// Those of a build.
fn raised(db: &dyn Db, build: Build<'_>) -> Raised {
    folio_core::layout::placed_pictures(db, build)
}

/// The baseline of the line that `item`, whose top is at `top`, is on,
/// where it is a picture in `raised`.
fn own_line(item: &FragmentItem, top: Abs, raised: &Raised) -> Option<Abs> {
    match item {
        FragmentItem::Image(image) => {
            let placed = raised.get(&image.location)?;
            // It may be a share of the width of its slide's area.
            let height = image.size.height;
            Some(top + height + placed.raise_at(height))
        }
        FragmentItem::Group(group) => {
            let placed = raised.get(&group.location())?;
            Some(top + group.size.height + placed.raise)
        }
        _ => None,
    }
}

/// The baselines of the lines of a fragment's own text, with the size of
/// the largest text on each, in points: a run is on the line of another
/// within half the size of the larger, as a raised or lowered one is.
fn text_lines(fragment: &Fragment) -> Vec<(f64, f64)> {
    let mut runs: Vec<(f64, f64)> = fragment
        .items
        .iter()
        .filter_map(|(at, item)| match item {
            FragmentItem::Text(run) => Some((at.y.to_pt(), run.size.to_pt())),
            _ => None,
        })
        .collect();
    // The largest first, whose baselines are their lines'.
    runs.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.total_cmp(&b.0)));
    let mut lines: Vec<(f64, f64)> = Vec::new();
    for (y, size) in runs {
        if !lines.iter().any(|(line, s)| (line - y).abs() < 0.5 * s) {
            lines.push((y, size));
        }
    }
    lines
}

/// How many lines a fragment's own text has ([`text_lines`]): an image or a
/// formula is on the line whose baseline its box holds, or, with a point of
/// its own, on the one layout sets it by. A line may hold only images and
/// formulas. A note, which layout sets past the block's foot, is on none.
fn line_count(fragment: &Fragment, raised: &Raised) -> usize {
    let mut objects: Vec<(f64, f64)> = Vec::new();
    for (at, item) in &fragment.items {
        let height = match item {
            FragmentItem::Image(image) => image.size.height,
            FragmentItem::Group(group) => group.size.height,
            _ => continue,
        };
        if at.y >= fragment.size.height {
            continue;
        }
        // As far as its line, which a raised or lowered one may not reach.
        let line = own_line(item, at.y, raised).unwrap_or(at.y);
        objects.push((at.y.min(line).to_pt(), (at.y + height).max(line).to_pt()));
    }
    let lines = text_lines(fragment);
    // An image stands on the baseline.
    let slack = 0.01;
    objects.retain(|(top, foot)| {
        !lines
            .iter()
            .any(|(line, _)| top - slack < *line && *line < foot + slack)
    });
    // Those of lines without text, which overlap where they share one.
    objects.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut alone = 0;
    let mut reached = f64::NEG_INFINITY;
    for (top, foot) in objects {
        if top >= reached - slack {
            alone += 1;
        }
        reached = reached.max(foot);
    }
    lines.len() + alone
}

/// The widths of the images sized by their lines, or by their natural
/// width, that layout sets beside words, by location: those words stand
/// beside them on the slide too (#1797). One that has its line to itself is
/// not among them, nor one on a slide that runs past its page, whose images
/// are made smaller above its text, nor one a step shows without something
/// else of its paragraph, which stands elsewhere there than where layout
/// sets it with all of it.
fn widths_beside_words(
    db: &dyn Db,
    build: Build<'_>,
    collected: &Collected,
    slides: &Slides,
    parents: &HashMap<Location, Location>,
    marker: impl Fn(Location) -> Option<EcoString>,
) -> HashMap<Location, Abs> {
    // What each step leaves out, with all it holds.
    let absent: Vec<HashSet<Location>> = slides
        .slides
        .iter()
        .flat_map(|slide| (1..=slide.last_step()).map(|step| slide.state(step).absent))
        .filter(|absent| !absent.is_empty())
        .map(|absent| absent.into_iter().collect())
        .collect();
    let left_out = |absent: &HashSet<Location>, at: Location| {
        std::iter::successors(Some(at), |l| parents.get(l).copied())
            .take(parents.len() + 1)
            .any(|l| absent.contains(&l))
    };
    let whole = |paragraph: &CollectedParagraph, image: Location| {
        absent.iter().all(|absent| {
            let mut rest = (paragraph.sources.iter().map(|source| source.location))
                .chain(paragraph.objects.iter().map(|object| object.location));
            left_out(absent, image) || !rest.any(|at| left_out(absent, at))
        })
    };
    let images: HashSet<Location> = collected
        .paragraphs
        .iter()
        .filter(|paragraph| has_words(&paragraph.paragraph.text))
        .flat_map(|paragraph| paragraph.objects.iter().map(move |o| (paragraph, o)))
        .filter(|(paragraph, object)| {
            let image = object.image.as_ref();
            image.is_some_and(|image| !matches!(image.width, Value::Length(_)))
                && whole(paragraph, object.location)
        })
        .map(|(_, object)| object.location)
        .collect();
    let mut out = HashMap::new();
    if images.is_empty() {
        return out;
    }
    let settled = folio_core::pipeline::settle(db, build).clone();
    let Some(pages) = folio_core::layout::pages(db, build.pass_of(db, settled)).as_ref() else {
        return out;
    };
    let starts = folio_core::layout::slide_starts(pages, slides);
    for (i, page) in pages.pages.iter().enumerate() {
        // The pages a slide has to itself.
        let starts_here = starts.contains(&Some(i));
        let ends_here = i + 1 == pages.pages.len() || starts.contains(&Some(i + 1));
        if starts_here && ends_here {
            beside_words(&page.fragment, &images, &marker, &mut Vec::new(), &mut out);
        }
    }
    out
}

/// Whether a text holds words, and not only images and spaces.
fn has_words(text: &str) -> bool {
    text.chars()
        .any(|c| c != folio_text::OBJECT && !c.is_whitespace())
}

/// Those of `images` in a fragment that stand beside words
/// ([`widths_beside_words`]), with their widths.
fn beside_words(
    fragment: &Fragment,
    images: &HashSet<Location>,
    marker: &impl Fn(Location) -> Option<EcoString>,
    around: &mut Vec<EcoString>,
    out: &mut HashMap<Location, Abs>,
) {
    // The markers its first line may take: its own and those of the items
    // it opens.
    let outer = around.len();
    around.extend(marker(fragment.location()));
    for (_, item) in &fragment.items {
        if let FragmentItem::Group(group) = item {
            beside_words(group, images, marker, around, out);
        }
    }
    let own: Vec<_> = fragment
        .items
        .iter()
        .filter_map(|(at, item)| {
            // Layout sets an image in a box of its own.
            let (location, size) = match item {
                FragmentItem::Image(image) => (image.location, image.size),
                FragmentItem::Group(group) => (group.location(), group.size),
                _ => return None,
            };
            let top = at.y.to_pt();
            let foot = top + size.height.to_pt();
            (images.contains(&location)).then_some((location, size.width, top, foot))
        })
        .collect();
    if own.is_empty() {
        around.truncate(outer);
        return;
    }
    // Not the markers of lists' items, which PowerPoint sets itself.
    let marks = |text: &str| {
        let mut rest = text;
        while let Some(after) = around.iter().find_map(|m| {
            let marker = Some(m.trim()).filter(|m| !m.is_empty())?;
            rest.strip_prefix(marker)
        }) {
            rest = after.trim_start();
        }
        rest.is_empty()
    };
    let words: Vec<(f64, f64)> = fragment
        .items
        .iter()
        .filter_map(|(at, item)| match item {
            FragmentItem::Text(run) => {
                let text = run.text.trim();
                (!marks(text)).then_some((at.y.to_pt(), run.size.to_pt()))
            }
            _ => None,
        })
        .collect();
    // An image stands on its line's baseline or, aligned to its text (SPEC
    // §7.2), a little above or below it, but beside the text's capitals.
    for (image, width, top, foot) in own {
        let beside = |(y, size): &(f64, f64)| top < *y && foot > y - 0.7 * size;
        if words.iter().any(beside) {
            out.insert(image, width);
        }
    }
    around.truncate(outer);
}

/// Where the first line of a fragment's own text starts, whose first
/// characters are `marker`, and where what follows the marker does: words,
/// a picture, a formula or a horizontal space, which starts a line as a
/// no-break space (SPEC §4.2) and is written in the text. `None` where its
/// text does not start with it.
fn after_marker(fragment: &Fragment, marker: &str, raised: &Raised) -> Option<(Abs, Abs)> {
    let line = fragment.first_baseline;
    let mut items: Vec<_> = fragment
        .items
        .iter()
        .filter(|(at, item)| match item {
            FragmentItem::Text(_) => at.y <= line + Abs::pt(0.01),
            FragmentItem::Image(_) | FragmentItem::Group(_) => match own_line(item, at.y, raised) {
                Some(own) => (own - line).to_pt().abs() < 0.01,
                None => at.y < line,
            },
            _ => false,
        })
        .collect();
    items.sort_by(|(a, _), (b, _)| a.x.to_pt().total_cmp(&b.x.to_pt()));
    let mut left = marker.trim_end();
    // The spaces that part it from the text, one where it names none.
    let mut parting = marker[left.len()..].chars().count().max(1);
    let mut start = None;
    let mut end = Abs::zero();
    for (at, item) in items {
        let FragmentItem::Text(run) = item else {
            match left.is_empty() {
                true => return Some((start?, at.x)),
                false => return None,
            }
        };
        start.get_or_insert(at.x);
        let mut x = at.x;
        for glyph in &run.glyphs {
            let text = run
                .text
                .get(glyph.range.start as usize..glyph.range.end as usize)?;
            if !left.is_empty() {
                left = left.strip_prefix(text)?;
            } else if !text.trim_start().is_empty() || (parting == 0 && text == "\u{a0}") {
                return Some((start?, x));
            } else {
                parting = parting.saturating_sub(1);
            }
            x += glyph.x_advance.at(run.size);
        }
        end = x;
    }
    // An item of a marker alone.
    left.is_empty().then_some((start?, end))
}

/// The boxes of the element instances in `wanted` on a build's pages, the
/// first of each (SPEC §11.3, D-92-2): the slides laid out as for PDF.
/// Also every box, with its page, of each instance in `measured`, and
/// where its own lines stand.
fn boxes(
    pages: &folio_core::layout::Pages,
    wanted: &HashSet<Location>,
    measured: &HashSet<Location>,
    marks: &Marks<'_>,
    raised: &Raised,
    scale: (f64, f64),
) -> (Boxes, Extents) {
    let Marks {
        markers,
        led,
        footed,
        columned,
    } = marks;
    type On = Vec<(
        Location,
        usize,
        folio_component::Point,
        folio_component::Size,
    )>;
    struct Walk<'w> {
        wanted: &'w HashSet<Location>,
        measured: &'w HashSet<Location>,
        markers: &'w HashMap<Location, EcoString>,
        raised: &'w Raised,
        out: Boxes,
        on: On,
        first_lines: HashMap<Location, FirstLine>,
        lone: HashMap<Location, i64>,
        led: &'w HashSet<Location>,
        footed: &'w HashSet<Location>,
        columned: &'w HashSet<Location>,
        /// The innermost column set, where it is one of one column: its
        /// element, its corner and its width.
        set: Option<(Location, folio_component::Point, Abs)>,
        /// The element of the outermost set around that has its columns.
        columns: Option<Location>,
        /// Whether a box there keeps the leading at the set's top.
        kept: bool,
        /// The foot of the innermost column set, of one column or more.
        foot: Option<Abs>,
        /// Whether a box in it keeps the leading at its foot.
        kept_below: bool,
        unled: HashSet<Location>,
        unled_below: HashSet<Location>,
        single: HashMap<Location, (i64, i64)>,
    }
    impl Walk<'_> {
        fn walk(&mut self, fragment: &Fragment, origin: folio_component::Point, page: usize) {
            let location = fragment.location();
            let outer = (self.set, self.columns, self.kept);
            let below = (self.foot, self.kept_below);
            if fragment.one_column || self.columned.contains(&location) {
                self.foot = Some(origin.y + fragment.size.height);
                self.kept_below = false;
            } else {
                self.kept_below |= self.footed.contains(&location);
            }
            if fragment.one_column {
                self.set = Some((location, origin, fragment.size.width));
                self.columns = self.columns.filter(|of| *of != location);
                self.kept = false;
            } else {
                // A set in it that has its columns.
                if self.columned.contains(&location) {
                    let own = self.set.is_some_and(|(set, ..)| set == location);
                    if !own {
                        self.set = None;
                        self.columns.get_or_insert(location);
                    }
                }
                self.kept |= self.led.contains(&location);
            }
            if let Some((_, corner, width)) = self.set
                && self.columns.is_none()
                && self.measured.contains(&location)
            {
                let edges = (emu(corner.x), emu(corner.x + width));
                self.single.entry(location).or_insert(edges);
            }
            if self.wanted.contains(&location) {
                self.out
                    .entry(location)
                    .or_insert_with(|| (origin, fragment.size, fragment.clone()));
            }
            if self.measured.contains(&location) {
                self.on.push((location, page, origin, fragment.size));
            }
            // The box that holds its lines itself, such as a caption's in
            // its figure's.
            let text = |(_, item): &(_, FragmentItem)| matches!(item, FragmentItem::Text(_));
            if self.measured.contains(&location) && fragment.items.iter().any(text) {
                let starts = |(_, corner, _): (_, folio_component::Point, _)| {
                    (corner.y - origin.y).to_pt().abs() < 0.01
                };
                if self.set.is_some_and(starts)
                    && !self.kept
                    && !self.first_lines.contains_key(&location)
                {
                    self.unled.insert(location);
                }
                let foot = origin.y + fragment.size.height;
                let ends = |set: Abs| (set - foot).to_pt().abs() < 0.01;
                // By the last of its boxes, as one of them may end a column
                // that it goes on from.
                match self.foot.is_some_and(ends) && !self.kept_below {
                    true => self.unled_below.insert(location),
                    false => self.unled_below.remove(&location),
                };
                self.first_lines.entry(location).or_insert_with(|| {
                    let marker = self.markers.get(&location);
                    let marker =
                        marker.and_then(|marker| after_marker(fragment, marker, self.raised));
                    FirstLine {
                        page,
                        baseline: emu(origin.y + fragment.first_baseline),
                        reach: emu(fragment.last_baseline - fragment.first_baseline),
                        lines: line_count(fragment, self.raised),
                        marker: marker.map(|(a, b)| (emu(origin.x + a), emu(origin.x + b))),
                    }
                });
            }
            if self.measured.contains(&location) && fragment.first_baseline != Abs::zero() {
                let down = emu(fragment.first_baseline);
                self.lone.entry(location).or_insert(down);
            }
            for (at, item) in &fragment.items {
                match item {
                    FragmentItem::Group(group) => self.walk(group, origin + *at, page),
                    FragmentItem::Image(image) => {
                        if self.wanted.contains(&image.location) {
                            self.out.entry(image.location).or_insert_with(|| {
                                let mut boxed = Fragment::new(image.size);
                                boxed
                                    .items
                                    .push((folio_component::Point::zero(), item.clone()));
                                (origin + *at, image.size, boxed)
                            });
                        }
                        if self.measured.contains(&image.location) {
                            self.on
                                .push((image.location, page, origin + *at, image.size));
                        }
                    }
                    _ => {}
                }
            }
            (self.set, self.columns, self.kept) = outer;
            (self.foot, self.kept_below) = below;
        }
    }
    let mut walk = Walk {
        wanted,
        measured,
        markers,
        raised,
        out: HashMap::new(),
        on: Vec::new(),
        first_lines: HashMap::new(),
        lone: HashMap::new(),
        led,
        footed,
        columned,
        set: None,
        columns: None,
        kept: false,
        foot: None,
        kept_below: false,
        unled: HashSet::new(),
        unled_below: HashSet::new(),
        single: HashMap::new(),
    };
    for (i, page) in pages.pages.iter().enumerate() {
        walk.walk(&page.fragment, folio_component::Point::zero(), i);
    }
    let Walk {
        mut out,
        on,
        first_lines,
        lone,
        unled,
        unled_below,
        single,
        ..
    } = walk;
    // On a slide of another size than layout's, at the same place in
    // proportion.
    let scaled = |origin: folio_component::Point, size: folio_component::Size| {
        (
            folio_component::Point::new(origin.x * scale.0, origin.y * scale.1),
            folio_component::Size::new(size.width * scale.0, size.height * scale.1),
        )
    };
    if scale != (1.0, 1.0) {
        for (origin, size, _) in out.values_mut() {
            (*origin, *size) = scaled(*origin, *size);
        }
    }
    let mut extents = Extents {
        first_lines,
        lone,
        unled,
        unled_below,
        single,
        ..Extents::default()
    };
    // Text is measured at its own size, which PowerPoint does not scale.
    for (location, page, origin, size) in on {
        extents
            .boxes
            .entry(location)
            .or_default()
            .push((page, frame_of(origin, size)));
    }
    (out, extents)
}

/// Where the innermost fragment of `location` inside `fragment` stands
/// from `at`, and its size; `None` where none inside it is of it.
fn innermost(
    fragment: &Fragment,
    location: Location,
    at: folio_component::Point,
) -> Option<(folio_component::Point, folio_component::Size)> {
    let inner = fragment.items.iter().find_map(|(offset, item)| match item {
        FragmentItem::Group(group) => innermost(group, location, at + *offset),
        _ => None,
    });
    inner.or_else(|| (fragment.location() == location).then_some((at, fragment.size)))
}

/// The drawings written as shapes, as layout resolved them, by location
/// and step: step 0 as the build resolves them, and on a slide a step of
/// which changes a drawing, each step's as that step's build resolves
/// them (#1262, #1269).
type Drawings =
    HashMap<(Location, u32), std::sync::Arc<folio_core::layout::resolved::ResolvedDrawing>>;

/// `stepped`, a drawing as a step's build resolves it, with each label
/// naming the paragraph of the build's own text (`collected`) that is the
/// same paragraph as the one it names in the step's (`step_text`): the
/// paragraph whose text, as the step shows it, its shapes write (#1269).
/// Paragraphs pair by their element instance and node, in order where
/// several share them; a label without a pair keeps its paragraph.
fn with_paragraphs_of(
    stepped: &folio_core::layout::resolved::ResolvedDrawing,
    step_text: &Collected,
    plain: &folio_core::layout::resolved::ResolvedDrawing,
    collected: &Collected,
) -> folio_core::layout::resolved::ResolvedDrawing {
    let key = |paragraph: &CollectedParagraph| (paragraph.location, paragraph.span);
    // The plain drawing's label paragraphs, by their key, in order.
    let mut paragraphs: HashMap<_, Vec<usize>> = HashMap::new();
    for label in &plain.labels {
        if let Some(paragraph) = collected.paragraphs.get(label.paragraph) {
            paragraphs
                .entry(key(paragraph))
                .or_default()
                .push(label.paragraph);
        }
    }
    let mut out = stepped.clone();
    let mut seen: HashMap<_, usize> = HashMap::new();
    for label in out.labels.make_mut() {
        let Some(paragraph) = step_text.paragraphs.get(label.paragraph) else {
            continue;
        };
        let n = seen.entry(key(paragraph)).or_default();
        if let Some(own) = paragraphs.get(&key(paragraph)).and_then(|p| p.get(*n)) {
            label.paragraph = *own;
        }
        *n += 1;
    }
    out
}

/// The steps of its source slide that each of `count` slides shows: as
/// the planner joined them or the parts of a split slide have them
/// (`joined`), else from `groups`, where a source slide's slides are one per
/// step, or in a sample's deck one per step for each part `slide-overflow`
/// splits it into.
fn shown_steps(
    groups: &[(usize, std::ops::Range<usize>, usize)],
    count: usize,
    joined: &HashMap<usize, std::ops::RangeInclusive<u32>>,
) -> Vec<std::ops::RangeInclusive<u32>> {
    let mut out = vec![1..=1; count];
    for (_, range, steps) in groups {
        let steps = (*steps).max(1);
        for (k, at) in range.clone().enumerate() {
            let Some(slot) = out.get_mut(at) else {
                continue;
            };
            *slot = match joined.get(&at) {
                Some(shown) => shown.clone(),
                None => {
                    let step = u32::try_from(k % steps + 1).unwrap_or(u32::MAX);
                    step..=step
                }
            };
        }
    }
    out
}

fn frame_of(origin: folio_component::Point, size: folio_component::Size) -> Frame {
    Frame {
        x: emu(origin.x),
        y: emu(origin.y),
        width: emu(size.width),
        height: emu(size.height),
    }
}

/// The box drawn behind an element's text on a step: as tall as its last
/// step makes it (`last`) where only its height differs, so that the steps
/// that fill it are one slide with clicks.
fn last_box<'b>(own: &'b BoxOf, last: Option<&'b BoxOf>) -> &'b BoxOf {
    let near = |a: Abs, b: Abs| (a - b).to_pt().abs() <= 1.0;
    last.filter(|last| {
        near(last.0.x, own.0.x) && near(last.0.y, own.0.y) && near(last.1.width, own.1.width)
    })
    .unwrap_or(own)
}

/// Places a slide's free content where Folio's layout of the slide puts it
/// (D-92-2); what layout has no box for goes in the slide's body area: in
/// the right half of it beside body text, else all of it, each item a
/// share of the height. A picture on a step's slide is of its box on the
/// step's page, where `stepped` has it (SPEC §10.4).
#[allow(clippy::too_many_arguments)]
fn place(
    slide: &mut DeckSlide,
    free: Vec<Free>,
    body: Frame,
    (boxes, stepped): (&Boxes, Option<&Boxes>),
    (drawings, step): (&Drawings, u32),
    (inline, page): (&InlineParts, Option<usize>),
    scale: (f64, f64),
    render: &mut Render<'_>,
) -> native::Placed {
    // The element each shape it adds shows, for the step planner.
    let mut placed = native::Placed::default();
    placed.shapes.resize(slide.shapes.len(), None);
    placed.behind.resize(slide.behind.len(), None);
    // A step's own boxes over the build's.
    let plain_boxes = boxes;
    let overlaid;
    let boxes = match stepped {
        Some(stepped) => {
            overlaid = boxes
                .iter()
                .chain(stepped.iter())
                .map(|(l, b)| (*l, b.clone()))
                .collect::<Boxes>();
            &overlaid
        }
        None => boxes,
    };
    // Backdrops stand behind their elements' boxes, sharing them with
    // nothing, only where layout set the element on the slide.
    let (backdrops, free): (Vec<Free>, Vec<Free>) = free
        .into_iter()
        .partition(|f| matches!(f.kind, FreeKind::Backdrop(_) | FreeKind::Inline(_)));
    let mut drawn_inline: HashSet<SourceRef> = HashSet::new();
    for item in backdrops {
        if let FreeKind::Backdrop(backdrop) = &item.kind
            && let Some((origin, size, fragment)) = boxes.get(&item.location).map(|own| {
                // Its own where a `:step` rule changes the lines in it.
                let last = last_box(own, plain_boxes.get(&item.location));
                if backdrop.relined { own } else { last }
            })
            && let Some(shape) = backdrop.placed(fragment, frame_of(*origin, *size), render)
        {
            slide.behind.push(shape);
        }
        // An inline box's parts on the slide's page, where its lines set
        // them (all of them on a step's own pages, `None`; none where the
        // slide's page is not known); once for content written twice,
        // whose parts share a node.
        if let FreeKind::Inline(boxed) = &item.kind
            && drawn_inline.insert(boxed.source)
        {
            slide.behind.extend(boxed.shapes(inline, page));
        }
        placed
            .behind
            .resize(slide.behind.len(), Some(item.location));
    }
    if free.is_empty() {
        return placed;
    }
    let area = if slide.body.is_some() {
        Frame {
            x: body.x + body.width / 2,
            width: body.width / 2,
            ..body
        }
    } else {
        body
    };
    // What stands in its element's whole box shares it with nothing.
    let n = free.iter().filter(|f| !f.whole()).count().max(1) as i64;
    let share = area.height / n;
    // Items that share one box, such as the tables and images a
    // component's output gives for one instance, split it into rows.
    let mut sharing: HashMap<Location, (usize, usize)> = HashMap::new();
    for item in free.iter().filter(|f| !f.whole()) {
        sharing.entry(item.location).or_insert((0, 0)).0 += 1;
    }
    let mut next = 0;
    for item in free {
        let i = next;
        next += usize::from(!item.whole());
        let location = item.location;
        placed.note(slide, Some(location));
        // What the build lays out but the step's pages do not, the step
        // hides or leaves out: not drawn.
        // A cell's text goes by its cell, which the step shows, not by the
        // block whose effects it takes, which it may hide.
        if !matches!(item.kind, FreeKind::Cells(_))
            && stepped.is_some_and(|stepped| !stepped.contains_key(&location))
            && plain_boxes.contains_key(&location)
        {
            continue;
        }
        match item.kind {
            FreeKind::Cells(cells) => {
                slide.shapes.extend(cells.placed(boxes, area));
                continue;
            }
            FreeKind::Over(mut backdrop) => {
                if let Some(corners) = backdrop.corners.take() {
                    corners.follow(boxes, &mut backdrop.boxed.radius);
                }
                if let Some((origin, size, fragment)) = boxes.get(&location) {
                    let frame = frame_of(*origin, *size);
                    let shape = backdrop.placed(fragment, frame, render);
                    slide.shapes.extend(shape);
                }
                continue;
            }
            FreeKind::OverInline(boxed) => {
                if drawn_inline.insert(boxed.source) {
                    slide.shapes.extend(boxed.shapes(inline, page));
                }
                continue;
            }
            _ => {}
        }
        let cell = Frame {
            y: area.y + share * i as i64,
            height: share,
            ..area
        };
        let laid = boxes.get(&item.location).map(|(origin, size, fragment)| {
            let frame = frame_of(*origin, *size);
            let (count, seen) = sharing.get_mut(&item.location).expect("counted above");
            let part = frame.height / *count as i64;
            let frame = Frame {
                y: frame.y + part * *seen as i64,
                height: part,
                ..frame
            };
            *seen += 1;
            (frame, *count == 1, fragment)
        });
        // A native drawing as its shapes where layout resolved it and they
        // express it; else, reported, as its picture.
        let kind = match item.kind {
            FreeKind::Dynamic(dynamic) => {
                let drawn: Drawn = dynamic
                    .drawings
                    .iter()
                    .filter_map(|at| {
                        let drawing = drawings
                            .get(&(*at, step))
                            .or_else(|| drawings.get(&(*at, 0)))?;
                        Some((*at, drawing.clone()))
                    })
                    .collect();
                let made = boxes.get(&location).map(|(origin, size, fragment)| {
                    (frame_of(*origin, *size), dynamic.drawing(fragment, &drawn))
                });
                match made {
                    Some((frame, Ok(drawing))) => {
                        // Trimmed to what it draws: its own box is as wide
                        // as its column.
                        if let Some(((x, y), drawing)) = drawing.trimmed() {
                            let scaled = |v: i64, by: f64| (v as f64 * by).round() as i64;
                            slide.shapes.push(Shape::Drawing {
                                frame: Frame {
                                    x: frame.x + scaled(x, scale.0),
                                    y: frame.y + scaled(y, scale.1),
                                    width: scaled(drawing.width, scale.0).max(1),
                                    height: scaled(drawing.height, scale.1).max(1),
                                },
                                drawing: Box::new(drawing),
                            });
                        }
                        continue;
                    }
                    outcome => {
                        if let Some((_, Err(fallback))) = outcome {
                            render.pictures.push(fallback);
                        }
                        FreeKind::Laid {
                            alt: dynamic.alt.clone(),
                            provenance: dynamic.id,
                            math: None,
                        }
                    }
                }
            }
            FreeKind::Native(native) => {
                // The drawing's own box: the innermost of its location, as
                // its block may share it, measured in the whole box, scaled
                // as the block's is.
                // The box of a missing image on a slide too full for its
                // pictures keeps a share of that.
                let share = native.share;
                let own = boxes.get(&location).map(|(origin, size, fragment)| {
                    let frame = frame_of(*origin, *size);
                    let (at, size) = innermost(fragment, location, folio_component::Point::zero())
                        .unwrap_or((folio_component::Point::zero(), fragment.size));
                    let size = folio_component::Size::new(size.width * share, size.height * share);
                    let frame = Frame {
                        x: frame.x + emu(at.x * share * scale.0),
                        y: frame.y + emu(at.y * share * scale.1),
                        width: emu(size.width * scale.0),
                        height: emu(size.height * scale.1),
                    };
                    (frame, size)
                });
                let plain = drawings.get(&(location, 0));
                let resolved = drawings.get(&(location, step)).or(plain);
                let shapes = match &native.missing {
                    Some(missing) => own.map(|(_, size)| {
                        missing
                            .drawing(size, render.db.layout_cache())
                            .map(Box::new)
                    }),
                    None => plain
                        .zip(resolved)
                        .map(|(plain, resolved)| native.shapes(plain, resolved)),
                };
                match (own, shapes) {
                    (Some((frame, _)), Some(Ok(drawing))) => {
                        slide.shapes.push(Shape::Drawing { frame, drawing });
                        continue;
                    }
                    // No box of its own and nothing to say for it: nothing.
                    (None, _) if native.alt.is_empty() => continue,
                    (_, outcome) => {
                        if let Some(Err(fallback)) = outcome {
                            render.pictures.push(fallback);
                        }
                        FreeKind::Laid {
                            alt: native.alt,
                            provenance: native.id,
                            math: None,
                        }
                    }
                }
            }
            kind => kind,
        };
        match kind {
            // Placed above.
            FreeKind::Backdrop(_)
            | FreeKind::Over(_)
            | FreeKind::OverInline(_)
            | FreeKind::Cells(_)
            | FreeKind::Inline(_) => {}
            // Made a picture above where not shapes.
            FreeKind::Native(_) | FreeKind::Dynamic(_) => {}
            FreeKind::Picture(mut picture, image) => {
                // Fitted to the box layout gives it, where `contain` makes it
                // smaller, at the place `object-position` gives it there.
                let mut placed_at = None;
                if let (Some(image), Some((frame, true, _))) = (&image, &laid) {
                    let size = folio_component::Size::new(
                        Abs::pt(frame.width as f64 / EMU_PER_PT),
                        Abs::pt(frame.height as f64 / EMU_PER_PT),
                    );
                    let fitted = crate::office_shapes::picture_clip(image, size);
                    picture.width = emu(fitted.size.width);
                    picture.height = emu(fitted.size.height);
                    picture.clip = fitted.clip;
                    placed_at = fitted.offset.map(|at| Frame {
                        x: frame.x + emu(at.x),
                        y: frame.y + emu(at.y),
                        width: picture.width,
                        height: picture.height,
                    });
                }
                let frame = match laid {
                    _ if placed_at.is_some() => placed_at.expect("a place"),
                    // A picture of another shape than its laid-out box, an
                    // image `contain` fits whole (#1633), centred in it.
                    Some((frame, true, _)) if !same_shape(&picture, frame) => {
                        folio_ooxml::deck::fit(&picture, frame)
                    }
                    Some((frame, true, _)) => frame,
                    Some((frame, false, _)) => folio_ooxml::deck::fit(&picture, frame),
                    None => folio_ooxml::deck::fit(&picture, cell),
                };
                slide.shapes.push(Shape::Picture { frame, picture });
            }
            FreeKind::Table(mut table, cells) => {
                let frame = match laid {
                    Some((frame, _, _)) => {
                        let width = grid::size_tracks(&mut table, &cells, frame, boxes, scale);
                        Frame { width, ..frame }
                    }
                    None => {
                        let columns = table.columns.len().max(1) as i64;
                        for width in &mut table.columns {
                            *width = cell.width / columns;
                        }
                        let rows = table.rows.len().max(1) as i64;
                        let height = (cell.height / rows).min(370_840);
                        for row in &mut table.rows {
                            row.0 = height;
                        }
                        Frame {
                            height: height * rows,
                            ..cell
                        }
                    }
                };
                slide.shapes.push(Shape::Table { frame, table });
            }
            FreeKind::Group(grouped) => {
                let Grouped {
                    name,
                    header,
                    text: body,
                    look: mut body_look,
                    inner: body_inner,
                    cells: body_cells,
                    top,
                    backdrop,
                    ruled,
                    slots,
                } = *grouped;
                // Behind its panels; where it cannot be shapes, its
                // picture behind the placeholders.
                let own = boxes.get(&location).map(|(_, _, fragment)| fragment);
                // The backdrop holds the element's fill, under what it
                // draws, which its panel over it would hide.
                if let Some(backdrop) = &backdrop
                    && own.is_some_and(|own| backdrop.shapes(own).is_some())
                {
                    body_look.fill = None;
                }
                let backdrop = match backdrop.zip(own) {
                    Some((b, own)) => match b.shapes(own) {
                        Some(Ok(drawing)) => Some(drawing),
                        Some(Err(fallback)) => {
                            render.pictures.push(fallback);
                            let frame = boxes.get(&location).map(|(o, s, _)| frame_of(*o, *s));
                            if let Some(picture) =
                                frame.and_then(|frame| b.picture(own, frame, render))
                            {
                                slide.behind.push(picture);
                            }
                            None
                        }
                        None => None,
                    },
                    None => None,
                };
                // The element's whole box, which it shares with nothing it
                // holds. The header's box is the first box of the element's
                // own that layout sets inside it (the header is set first);
                // without one, a quarter of the element's inside its border
                // and padding, and a header without text takes no room.
                let whole = boxes
                    .get(&location)
                    .map(|(origin, size, fragment)| (frame_of(*origin, *size), fragment));
                let keeps_space = header.as_ref().is_some_and(|h| h.keeps_space);
                let headed = keeps_space
                    || header
                        .as_ref()
                        .is_some_and(|h| !h.text.body.paragraphs.is_empty() || !h.cells.is_empty());
                let (frame, header_frame) = match whole {
                    Some((frame, fragment)) if headed => {
                        (
                            frame,
                            inner_box(fragment, location, folio_component::Point::zero())
                                // On a slide scaled to PowerPoint's sizes,
                                // scaled as the element's box is.
                                .map(|(at, size)| Frame {
                                    x: frame.x + emu(at.x * scale.0),
                                    y: frame.y + emu(at.y * scale.1),
                                    width: emu(size.width * scale.0),
                                    height: emu(size.height * scale.1),
                                })
                                .filter(|h| {
                                    h.x >= frame.x
                                        && h.y >= frame.y
                                        && (h.height < frame.height
                                            || keeps_space && h.height == frame.height)
                                        && h.x + h.width <= frame.x + frame.width
                                        && h.y + h.height <= frame.y + frame.height
                                }),
                        )
                    }
                    Some((frame, _)) => (frame, None),
                    None => (cell, None),
                };
                let header_frame = header_frame.unwrap_or_else(|| {
                    let [l, t, r, _] = body_look.padding;
                    Frame {
                        x: frame.x + l,
                        y: frame.y + t,
                        width: (frame.width - l - r).max(0),
                        height: match headed {
                            true => frame.height / 4,
                            false => 0,
                        },
                    }
                });
                let mut lines = Vec::new();
                let above = (header_frame.y + header_frame.height - frame.y).max(0);
                // Its text starts where its first line stands on layout's
                // baseline: in a box without much padding above its top, by
                // the room PowerPoint has above the text (#2007).
                let on_line = |top: i64, of: Frame| {
                    let down = top - of.y;
                    (down < of.height).then_some(down)
                };
                let above = top
                    .and_then(|top| on_line(top, frame))
                    .or(header.is_some().then_some(above));
                // The boxes inside the header and the body, between their own
                // boxes and their text, where layout sets them.
                let found = |path: &[Step]| {
                    let (_, _, fragment) = boxes.get(&location)?;
                    let (at, size) = nested_box(fragment, path)?;
                    Some(Frame {
                        x: frame.x + emu(at.x * scale.0),
                        y: frame.y + emu(at.y * scale.1),
                        width: emu(size.width * scale.0),
                        height: emu(size.height * scale.1),
                    })
                };
                let laid = Laid::new(body_inner, found);
                let mut panels = match laid.is_empty() && body_cells.is_empty() {
                    true => body_look.text_panels(frame, above, body.body, &mut lines),
                    false => {
                        let text = (body, body_cells);
                        let foot = headed.then_some(header_frame.y + header_frame.height);
                        laid.panels(&body_look, frame, foot, text, found, &mut lines)
                    }
                };
                if let Some(head) = header {
                    let laid = Laid::new(head.inner, found);
                    if laid.is_empty() && head.cells.is_empty() {
                        let above = head.top.and_then(|top| on_line(top, header_frame));
                        let text = head.text.body;
                        let look = &head.look;
                        panels.extend(look.text_panels(header_frame, above, text, &mut lines));
                    } else {
                        let text = (head.text, head.cells);
                        let at = header_frame;
                        panels.extend(laid.panels(&head.look, at, None, text, found, &mut lines));
                    }
                }
                let ruled = own
                    .and_then(|own| {
                        ruled::note(&ruled, own, render);
                        ruled::drawing(&ruled, own, &name, &slots)
                    })
                    .map(|drawing| (ruled::under_text(&mut panels), drawing));
                slide.shapes.push(Shape::Group {
                    frame,
                    name,
                    panels,
                    lines,
                    backdrop,
                    ruled,
                });
            }
            FreeKind::Laid {
                alt,
                provenance,
                math,
            } => {
                let (frame, shape) = match laid.and_then(|(frame, _, fragment)| {
                    render.export(fragment, &alt).map(|image| (frame, image))
                }) {
                    Some((frame, image)) => (
                        frame,
                        Shape::Picture {
                            frame,
                            picture: DeckPicture {
                                image,
                                width: frame.width,
                                height: frame.height,
                                alt,
                                provenance,
                                clip: None,
                            },
                        },
                    ),
                    None => (
                        cell,
                        Shape::Text {
                            frame: cell,
                            body: TextBody {
                                paragraphs: vec![Paragraph::new(vec![DeckRun {
                                    text: alt,
                                    style: TextStyle {
                                        italic: Some(true),
                                        ..TextStyle::default()
                                    },
                                    provenance,
                                }])],
                                ..TextBody::default()
                            },
                        },
                    ),
                };
                match math {
                    // A display formula, editable in PowerPoint, its picture
                    // where `a14:m` is not read (SPEC §8.3).
                    Some(body) => slide.shapes.push(Shape::Math {
                        frame,
                        body: math_tabs(*body, frame),
                        fallback: Box::new(shape),
                    }),
                    None => slide.shapes.push(shape),
                }
            }
        }
    }
    placed.note(slide, None);
    placed
}

/// Whether an element's template places a grid, not a row, which makes the
/// template's class a grid's. Only what the template places counts: the
/// element's own parts, not the elements in its slots.
fn holds_grid(block: &TextBlock) -> bool {
    block.children.iter().any(|c| match c {
        TextFlow::Block(b) if b.location == block.location && b.part.is_some() => {
            (matches!(b.table, Some(TableRole::Grid { .. })) && !is_row(b)) || holds_grid(b)
        }
        _ => false,
    })
}

/// Whether a block is a template's `row`, which the text stage sets as a
/// grid of one row.
fn is_row(block: &TextBlock) -> bool {
    matches!(block.table, Some(TableRole::Grid { .. }))
        && block.part.as_ref().is_some_and(|p| p.as_str() == "row")
}

/// The box of the block that `path` ends at inside `fragment`, from its
/// origin: each step found inside the box of the one before, so that a
/// template part that shares its element's location is found in its cell,
/// and among the boxes of its location there by its number.
fn nested_box(
    fragment: &Fragment,
    path: &[Step],
) -> Option<(folio_component::Point, folio_component::Size)> {
    fn find<'f>(
        fragment: &'f Fragment,
        location: Location,
        origin: folio_component::Point,
        out: &mut Vec<(folio_component::Point, &'f Fragment)>,
    ) {
        for (at, item) in &fragment.items {
            match item {
                FragmentItem::Group(group) if group.location() == location => {
                    out.push((origin + *at, group));
                }
                FragmentItem::Group(group) => find(group, location, origin + *at, out),
                _ => {}
            }
        }
    }
    let mut at = folio_component::Point::zero();
    let mut here = fragment;
    for (location, nth) in path {
        let mut boxes = Vec::new();
        find(here, *location, at, &mut boxes);
        (at, here) = *boxes.get(*nth).or(boxes.last())?;
    }
    Some((at, here.size))
}

/// The first box inside `fragment`, depth first, of the instance at
/// `location`, and where it is from the fragment's origin: the box of a
/// part of the element whose box `fragment` is.
fn inner_box(
    fragment: &Fragment,
    location: Location,
    origin: folio_component::Point,
) -> Option<(folio_component::Point, folio_component::Size)> {
    fragment.items.iter().find_map(|(at, item)| match item {
        FragmentItem::Group(group) if group.location() == location => {
            Some((origin + *at, group.size))
        }
        FragmentItem::Group(group) => inner_box(group, location, origin + *at),
        _ => None,
    })
}

/// Exports laid-out boxes and images as pictures (SPEC §9.4), in the
/// build's fonts: each face read the first time a glyph run names it, and
/// the fonts of text in SVG images only when one is drawn.
struct Render<'a> {
    db: &'a dyn Db,
    build: Build<'a>,
    fonts: &'a folio_core::fonts::Fonts,
    faces: Vec<OnceCell<Option<folio_fonts::Font>>>,
    svg: OnceCell<Option<std::sync::Arc<folio_render::fontdb::Database>>>,
    outlines: folio_render::Outlines,
    /// The boxes exported as pictures ([`Made::exported`]).
    exported: Vec<Fragment>,
    /// The backdrops written as pictures where they could not be shapes,
    /// for the export report.
    pictures: Vec<folio_ooxml::shapes::Fallback>,
    /// The inline boxes drawn as shapes, by element, for the export
    /// report.
    placed: Vec<(String, ProvenanceId)>,
    /// The pictures placed over a slide's text, such as icons (D-1642-3).
    over_text: Vec<(String, ProvenanceId)>,
    /// What PowerPoint cannot express: the property, its element and
    /// where, for the export report.
    unsupported: Vec<(&'static str, String, ProvenanceId)>,
    /// The blocks whose ruled lines a slide has.
    ruled: HashSet<ruled::RuledId>,
    /// The inline boxes and bold formulas reported, which each step's slide
    /// meets again.
    reported_boxes: HashSet<(Span, Location)>,
}

#[cfg(test)]
thread_local! {
    /// How many boxes [`export_box`] has exported on this thread, for the
    /// tests.
    pub(crate) static EXPORTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl<'a> Render<'a> {
    fn new(db: &'a dyn Db, build: Build<'a>) -> Self {
        let fonts = folio_core::fonts::fonts(db, build.project(db));
        db.layout_cache().exporting();
        Self {
            db,
            build,
            fonts,
            faces: (0..fonts.faces().len()).map(|_| OnceCell::new()).collect(),
            svg: OnceCell::new(),
            outlines: folio_render::Outlines::default(),
            exported: Vec::new(),
            pictures: Vec::new(),
            placed: Vec::new(),
            over_text: Vec::new(),
            unsupported: Vec::new(),
            ruled: HashSet::new(),
            reported_boxes: HashSet::new(),
        }
    }

    /// Exports a box, with its description.
    fn export(&mut self, fragment: &Fragment, alt: &str) -> Option<Image> {
        let image = self.svg_of(fragment, Some(alt))?;
        self.exported.push(fragment.clone());
        Some(image)
    }

    /// A box as an SVG drawing with a PNG fallback, and its description,
    /// through the world's export cache ([`export_box`]).
    fn svg_of(&mut self, fragment: &Fragment, alt: Option<&str>) -> Option<Image> {
        // The outlines cache leaves `self` while the fonts are borrowed.
        let mut outlines = std::mem::take(&mut self.outlines);
        let this = &*self;
        let image = export_box(
            this.db,
            fragment,
            alt,
            &RenderFonts(this),
            &|id| this.face(id).cloned(),
            &mut outlines,
        );
        self.outlines = outlines;
        image
    }

    /// The face of a font id, read the first time it is asked for: the
    /// face exports draw and are keyed by.
    fn face(&self, id: folio_component::FontId) -> Option<&folio_fonts::Font> {
        let index = usize::try_from(id.0).ok()?;
        self.faces
            .get(index)?
            .get_or_init(|| self.fonts.faces().get(index)?.font())
            .as_ref()
    }

    /// An image PowerPoint does not read as it is (WebP, GIF, SVG, PDF, or
    /// a JPEG to turn), drawn as an SVG drawing with a PNG fallback at its
    /// natural size, its SVG text in the project's fonts as in PDF.
    fn image(
        &mut self,
        image: &folio_component::Image,
        size: folio_component::Size,
    ) -> Option<Image> {
        use folio_component::{ImageBox, Point};
        let mut fragment = Fragment::new(size);
        fragment.items.push((
            Point::zero(),
            FragmentItem::Image(ImageBox::new(size, image.clone(), Location::DETACHED)),
        ));
        self.svg_of(&fragment, None)
    }
}

/// An image's picture for an Office file with the SVG drawing itself,
/// recoloured and written again, in place of the SVG of Folio's
/// rendering, where it has no text, keeping the rendering's PNG fallback
/// (SPEC §11.2, §11.3, #1642), so that Word and PowerPoint draw it as
/// vectors.
pub(crate) fn vector(exported: Image, image: &folio_component::Image) -> Image {
    match (exported, folio_core::image::office_svg(image)) {
        (Image::Svg { fallback, .. }, Some(svg)) => Image::Svg { svg, fallback },
        (exported, _) => exported,
    }
}

/// A box exported as a picture for an Office file (SPEC §9.4): an SVG
/// drawing with a PNG fallback, through the world's export cache, by the
/// box, its description, the export's options, the faces its glyph runs
/// name (`face`, which `fonts` draws) and, for a box with an SVG image,
/// the fonts of text in SVG images, which the export is given only then.
/// Both Office writers export through it.
pub(crate) fn export_box(
    db: &dyn Db,
    fragment: &Fragment,
    alt: Option<&str>,
    fonts: &dyn folio_render::Fonts,
    face: &dyn Fn(folio_component::FontId) -> Option<folio_fonts::Font>,
    outlines: &mut folio_render::Outlines,
) -> Option<Image> {
    use folio_core::layout::ExportKey;
    use std::sync::Arc;
    let options = folio_render::ExportOptions::default();
    // Every option is part of the key.
    let folio_render::ExportOptions { dpi, require_alt } = options;
    let svg = ExportKey::reads_svg_fonts(fragment).then(|| fonts.svg_fonts());
    let read = svg
        .clone()
        .map(|svg| svg.map(|fonts| fonts as Arc<dyn std::any::Any + Send + Sync>));
    let key = ExportKey {
        fragment: fragment.clone(),
        alt: alt.map(Into::into),
        options: (dpi.to_bits(), require_alt),
        faces: ExportKey::faces_named(fragment)
            .into_iter()
            .map(|id| (id, face(id)))
            .collect(),
    };
    let faces = key.faces.clone();
    let exported = db.layout_cache().export(key, read, || {
        #[cfg(test)]
        EXPORTS.with(|n| n.set(n.get() + 1));
        // The export reads the fonts of text in SVG images it is keyed by
        // and no others, so that a hit and a miss read the same queries.
        let fonts = Keyed {
            faces,
            svg: svg.flatten(),
        };
        let (svg, fallback) =
            folio_render::export_svg(fragment, alt, &fonts, outlines, &options).ok()?;
        let ahead = rayon::current_num_threads() > 1
            && fallback.pixels() <= MAX_AHEAD
            && !fallback.shows_image();
        let png: folio_core::layout::LaterBytes = if ahead {
            make_ahead(move || {
                fallback
                    .png(&fonts, &mut folio_render::Outlines::default())
                    .expect("a fallback of a size checked is written")
            })
        } else {
            let png = fallback.png(&fonts, outlines).ok()?;
            Arc::new(std::sync::LazyLock::new(Box::new(move || Ok(png))))
        };
        Some(Arc::new((svg, png)))
    });
    exported.map(|exported| Image::Svg {
        svg: exported.0.clone(),
        fallback: exported.1.clone().into(),
    })
}

/// The most pixels of a fallback made ahead, a little more than an A4 page
/// has at 300 dpi: larger ones are made at once by the writer itself, so
/// that their pixels are never in memory together. So is one that shows an
/// image, which may be decoded to far more pixels than its own: the writer
/// keeps the images it decoded, so one shown twice is decoded once. With one
/// thread every fallback is, which also keeps the work on the thread that
/// the instruction-count benchmarks measure.
const MAX_AHEAD: u64 = 10_000_000;

/// Bytes made on another thread of the caller's `rayon` pool while the
/// caller goes on (D-1907-2). `make` must be pure and wait for nothing, so
/// that whoever reads the bytes waits for work that goes on; a panic of its
/// is for them, with its message.
fn make_ahead(make: impl FnOnce() -> Vec<u8> + Send + 'static) -> folio_core::layout::LaterBytes {
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::{Arc, LazyLock};
    let later: folio_core::layout::LaterBytes = Arc::new(LazyLock::new(Box::new(move || {
        catch_unwind(AssertUnwindSafe(make))
            .map_err(|payload| crate::panic_message(&*payload).into())
    })));
    let ahead = later.clone();
    rayon::spawn(move || {
        LazyLock::force(&ahead);
    });
    later
}

/// The faces and the fonts of text in SVG images that an export is keyed
/// by ([`export_box`]).
struct Keyed {
    faces: Vec<(folio_component::FontId, Option<folio_fonts::Font>)>,
    svg: Option<std::sync::Arc<folio_render::fontdb::Database>>,
}

impl folio_render::Fonts for Keyed {
    fn font(&self, id: folio_component::FontId) -> Option<folio_render::FontBytes<'_>> {
        let at = self.faces.binary_search_by_key(&id, |(id, _)| *id).ok()?;
        let font = self.faces[at].1.as_ref()?;
        Some(folio_render::FontBytes {
            data: font.data(),
            index: font.index(),
        })
    }

    fn svg_fonts(&self) -> Option<std::sync::Arc<folio_render::fontdb::Database>> {
        self.svg.clone()
    }
}

/// The fonts of a [`Render`], as `folio-render` reads them.
struct RenderFonts<'r, 'a>(&'r Render<'a>);

impl folio_render::Fonts for RenderFonts<'_, '_> {
    fn font(&self, id: folio_component::FontId) -> Option<folio_render::FontBytes<'_>> {
        let font = self.0.face(id)?;
        Some(folio_render::FontBytes {
            data: font.data(),
            index: font.index(),
        })
    }

    fn svg_fonts(&self) -> Option<std::sync::Arc<folio_render::fontdb::Database>> {
        self.0
            .svg
            .get_or_init(|| {
                let fonts = crate::pipeline::build_svg_fonts(self.0.db, self.0.build);
                (!fonts.is_empty()).then(|| fonts.database())
            })
            .clone()
    }
}

mod backdrops;
mod boxed;
mod clock;
mod columns;
pub(crate) mod coverage;
mod flipbook;
mod furniture;
mod grid;
mod motion;
mod native;
mod parts;
mod plain;
mod refit;
mod ruled;
mod tall;
mod written;

/// The extra slides of live regions' samples (SPEC §10.6): a slide per
/// sample of a region whose `live-static` is `samples`, after the slides
/// of its slide's steps, each the slide from the deck of the build of that
/// sample, at the step its region is last visible on.
mod samples {
    use std::collections::HashMap;
    use std::ops::Range;

    use folio_core::db::{Build, Db};
    use folio_core::pipeline::slides::Slides;
    use folio_ooxml::deck::DeckSlide;
    use folio_syntax::Span;

    use super::{Location, Made};

    /// What a deck keeps of its slides besides them, which the sample
    /// slides join: their provenance, and what the leak check reads (SPEC
    /// §6.4).
    pub(super) struct Joined<'a> {
        pub provenance: &'a mut Vec<(Span, Location)>,
        pub exported: &'a mut Vec<folio_component::Fragment>,
        pub pieces: &'a mut Vec<super::Piece>,
        pub stepped: &'a mut Vec<crate::docx::embed::Extra>,
    }

    /// `fitted` with the sample slides of each of `slides` after the
    /// slides of its steps, `groups` and `joined` kept in step.
    pub(super) fn insert(
        db: &dyn Db,
        build: Build<'_>,
        slides: &Slides,
        fitted: Vec<DeckSlide>,
        groups: &mut Vec<(usize, Range<usize>, usize)>,
        joined: &mut Joined<'_>,
    ) -> Vec<DeckSlide> {
        if build.sample(db).is_some() {
            return fitted;
        }
        let pages: Vec<_> = slides
            .slides
            .iter()
            .map(|slide| folio_core::live::sample_pages(db, build, slide))
            .collect();
        if pages.iter().all(Vec::is_empty) {
            return fitted;
        }
        let mut decks: HashMap<u32, Option<Made>> = HashMap::new();
        let mut out = Vec::with_capacity(fitted.len());
        let mut regrouped = Vec::with_capacity(groups.len());
        let mut fitted: Vec<Option<DeckSlide>> = fitted.into_iter().map(Some).collect();
        for (group, range, steps) in groups.drain(..) {
            let start = out.len();
            out.extend(fitted[range].iter_mut().filter_map(Option::take));
            for page in pages.get(group).into_iter().flatten() {
                let made = decks.entry(page.sample).or_insert_with(|| {
                    let sampled = |slide: usize| {
                        let mut own = pages.get(slide).into_iter().flatten();
                        own.any(|own| own.sample == page.sample)
                    };
                    super::deck_of(db, build.with_sample(db, page.sample), &sampled)
                });
                let Some(made) = made else {
                    continue;
                };
                let Some((_, made_slides, made_steps)) =
                    made.groups.iter().find(|(g, ..)| *g == group)
                else {
                    continue;
                };
                // A slide too long for its body is split into parts, each a
                // slide per step of the sample's deck: the sample takes
                // every part at its step.
                let made_steps = (*made_steps).max(1);
                let at = page.step.map_or(0, |s| s as usize - 1).min(made_steps - 1);
                let len = made_slides.len();
                let parts = len.div_ceil(made_steps);
                let offset = u32::try_from(joined.provenance.len()).unwrap_or(u32::MAX);
                for part in 0..parts {
                    let index =
                        made_slides.start + (part * made_steps + at).min(len.saturating_sub(1));
                    let Some(slide) = made.deck.slides.get(index) else {
                        continue;
                    };
                    // One that shows nothing at the step has nothing of the
                    // sample.
                    if part > 0 && super::parts::blank(slide) {
                        continue;
                    }
                    let mut slide = slide.clone();
                    offset_slide(&mut slide, offset);
                    // A sample follows its slide's steps, so it plays no
                    // transition of its own (SPEC §11.3).
                    slide.transition = None;
                    out.push(slide);
                }
                joined.provenance.extend(made.provenance.iter().copied());
                joined.exported.extend(made.exported.iter().cloned());
                joined.pieces.extend(made.pieces.iter().cloned());
                joined.stepped.extend(made.stepped.iter().cloned());
            }
            regrouped.push((group, start..out.len(), steps));
        }
        *groups = regrouped;
        out
    }

    /// Moves the provenance ids of a slide by `offset`, as its deck's
    /// provenance follows the deck it joins.
    fn offset_slide(slide: &mut DeckSlide, offset: u32) {
        slide.provenances_mut(&mut |id| id.0 = id.0.saturating_add(offset));
    }
}

/// Whether a picture has its frame's shape, to within a thousandth.
fn same_shape(picture: &DeckPicture, frame: Frame) -> bool {
    let (pw, ph) = (i128::from(picture.width), i128::from(picture.height));
    let (fw, fh) = (i128::from(frame.width), i128::from(frame.height));
    if pw <= 0 || ph <= 0 || fw <= 0 || fh <= 0 {
        return true;
    }
    (pw * fh - ph * fw).abs() * 1000 <= pw * fh
}

/// Replaces the no-break space that ends a paragraph's hanging markers,
/// the last in its first `end` bytes, with a tab (SPEC §4.5).
fn tab_after_marker(runs: &mut [DeckRun], end: usize) {
    let mut seen = 0;
    let mut last = None;
    for (i, run) in runs.iter().enumerate() {
        for (at, c) in run.text.char_indices() {
            if seen + at >= end {
                break;
            }
            if c == folio_core::resolve::NBSP {
                last = Some((i, at));
            }
        }
        seen += run.text.len();
        if seen >= end {
            break;
        }
    }
    if let Some((i, at)) = last {
        runs[i]
            .text
            .replace_range(at..at + folio_core::resolve::NBSP.len_utf8(), "\t");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Target, World};

    /// A stylesheet that sets the document in `font`, but for the title,
    /// whose height places what is below it: a formula moved down its slide
    /// is laid out with other rounding, and so exported again.
    fn sheet(font: &str) -> String {
        format!("doc {{ font: \"{font}\"; }}\nheading {{ font: \"Source Serif 4\"; }}\n")
    }

    /// A deck of one slide of three steps: a formula, and an SVG image
    /// whose text is set in the project's fonts.
    fn world(font: &str) -> World {
        let mut world = World::new(
            "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
             compiler = \"0.0.0\"\nlang = \"en\"\nstyles = [\"main.fsty\"]\n\n\
             [variants.deck]\ntargets = [\"pptx\"]\n",
        )
        .unwrap();
        world
            .set_source(
                "main.fol",
                "#slide[\n= Motion\n\n$ v = u + a t $\n\n\
                 #image(\"label.svg\", alt: \"A label\")\n\n\
                 First. #pause Second. #pause Third.\n]\n",
            )
            .unwrap();
        world.set_source("main.fsty", &sheet(font)).unwrap();
        world
            .set_file(
                "label.svg",
                b"<svg xmlns='http://www.w3.org/2000/svg' width='80' height='20'>\
                  <text x='2' y='15'>Speed</text></svg>"
                    .to_vec(),
            )
            .unwrap();
        world.set_office_mode(folio_core::project::OfficeMode::MatchPdf);
        world
    }

    /// The deck of the world's build, and how many boxes its writer
    /// exported to make it.
    fn deck(world: &World) -> (Made, usize) {
        let db = world.db();
        let variant = folio_component::Name::new("deck").unwrap();
        let build = Build::new(db, world.project(), Target::Pptx, Some(variant));
        EXPORTS.with(|n| n.set(0));
        let made = crate::pipeline::pptx_made(db, build).clone().unwrap();
        (made, EXPORTS.with(|n| n.get()))
    }

    #[test]
    fn the_slides_of_a_slides_steps_export_each_picture_once() {
        let (made, exports) = deck(&world("Source Serif 4"));
        // The formula is on each of the slide's three step slides, and
        // exported for the first; so is the image.
        assert_eq!(made.deck.slides.len(), 3);
        assert_eq!(made.exported.len(), 3);
        assert_eq!(exports, 2);
    }

    #[test]
    fn an_edit_away_from_the_pictures_exports_none_again() {
        let mut world = world("Source Serif 4");
        let (before, _) = deck(&world);
        let main = "#slide[\n= Motion\n\n";
        world
            .edit_source("main.fol", main.len() - 2..main.len() - 2, " again")
            .unwrap();
        let (after, exports) = deck(&world);
        assert_ne!(before.deck, after.deck);
        assert_eq!(exports, 0);
    }

    #[test]
    fn the_fonts_of_text_in_svg_images_are_part_of_its_export() {
        let mut world = world("Source Serif 4");
        deck(&world);
        // The document's font is what text in SVG images falls back to
        // first (SPEC §11.1): the image is exported again, and only it.
        world
            .set_source("main.fsty", &sheet("Source Sans 3"))
            .unwrap();
        let (_, exports) = deck(&world);
        assert_eq!(exports, 1);
    }

    /// A nested grid and the picture in it are both laid out in the block
    /// that holds them: their room is counted once.
    #[test]
    fn what_is_laid_out_in_a_block_is_counted_once() {
        let frame = |y, height| Frame {
            x: 0,
            y,
            width: 10,
            height,
        };
        let at = Location::DETACHED;
        let laid = [
            (at, 0, frame(20, 60)),
            (at, 0, frame(30, 40)),
            (at, 0, frame(90, 30)),
            (at, 1, frame(0, 100)),
        ];
        assert_eq!(laid_within(&laid, 0, 10, 100), 70);
    }
}
