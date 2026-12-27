//! What both kinds of deck start from: the build's slides, the slide
//! masters and layouts, and the theme.

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};

use ecow::{EcoString, eco_format};
use folio_component::{Abs, Location, Value};
use folio_core::db::{Build, Db};
use folio_core::diag::{self, Diagnostic};
use folio_core::eval::Element;
use folio_core::layout::AlignContent;
use folio_core::pipeline::slides::{Slide, SlideMaster, SlideSheet, Slides};
use folio_core::pipeline::steps::StepStyles;
use folio_core::pipeline::{resolution, selected_root, sequence, step_styled};
use folio_core::style::{Properties, Styled};
use folio_core::text::{Collected, TextBlock, TextFlow, collect_text};
use folio_ooxml::deck::{Color, FontRef, Frame, Layout, Master, TextStyle};
use folio_ooxml::theme::{ColorSlot, FontSlot, Rgb, Theme};

use super::cx::{Cx, Render};
use super::extents::widths_beside_words;
use super::finish::mapped_slots;
use super::grid;
use super::placeholders::{
    background, layouts, margin_frames, placeholder_align, placeholder_style,
};
use super::styles::{ThemeFonts, body_master_plain, family, run_style};
use crate::formulas::Formulas;
use crate::office_shapes::emu;

/// What both kinds of deck start from: the build's slides, and the masters,
/// the layouts and the theme they are written on.
pub(super) struct Setup<'a> {
    pub styled: &'a Styled,
    pub root: &'a Element,
    pub sheet: &'a SlideSheet,
    /// The build's slides.
    pub slides: Slides,
    /// The deck's master and the others, with how each aligns its titles.
    pub master: Master,
    pub others: Vec<(EcoString, Master)>,
    pub title_aligns: Vec<folio_ooxml::deck::Align>,
    pub master_decl: Option<&'a SlideMaster>,
    /// The template the master names, whose master, theme, slide size and
    /// layouts the deck is written on.
    pub template: Option<(
        &'a folio_core::pipeline::slides::PptxTemplate,
        std::sync::Arc<folio_ooxml::template::Template>,
    )>,
    /// The layouts, and each one's place by its name.
    pub layouts: Vec<Layout>,
    pub layout_index: HashMap<EcoString, usize>,
    /// Without layouts, the frames of each master's title and body.
    pub frames: Vec<[Frame; 2]>,
    pub size: (i64, i64),
    pub scale: (f64, f64),
    pub theme: Theme,
    /// The colour slots the stylesheets map.
    pub mapped: Vec<(ColorSlot, Rgb)>,
    pub fonts: ThemeFonts,
    pub notes_font: Option<String>,
    /// The speaker notes' elements.
    pub note_elements: HashMap<Location, &'a Element>,
    pub step_styles: Option<std::sync::Arc<StepStyles>>,
}

/// Reads what a build's deck starts from, with what writes its content;
/// `None` when the document could not be styled.
pub(super) fn setup<'a>(db: &'a dyn Db, build: Build<'a>) -> Option<(Cx<'a>, Setup<'a>)> {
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
        None => fonts.refer(&body_style.over(&base)),
    };
    let title_master = fonts.refer(&title_style.over(&body_master_plain(&base)));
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
        title: title_master,
        title_align: None,
        layout_titles: Vec::new(),
        body: body_master,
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
            let slide_base = body.over(&body_style.over(&base));
            let align = |name| placeholder_align(props, other, name, root_size);
            title_aligns.push(align("title").or(align("body")).unwrap_or(text_align));
            others.push((
                other.name.clone(),
                Master {
                    name: other.name.to_string(),
                    background: background(other),
                    title: fonts.refer(&title.over(&body_master_plain(&slide_base))),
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

    // The steps of each slide (SPEC §10.1, §10.4), and each element's
    // parent, for what a step shows of what an element holds and what holds
    // a slide's picture.
    let step_styles = folio_core::pipeline::step_styles(db, build).clone();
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
    let setup = Setup {
        styled,
        root,
        sheet,
        slides,
        master,
        others,
        title_aligns,
        master_decl,
        template,
        layouts,
        layout_index,
        frames,
        size,
        scale,
        theme,
        mapped,
        fonts,
        notes_font,
        note_elements,
        step_styles,
    };
    Some((cx, setup))
}

/// The language of the document's text: the root's `lang`, else the
/// manifest's.
pub(super) fn lang(db: &dyn Db, build: Build<'_>, styled: &Styled, props: &Properties) -> String {
    if let Some(Value::Str(lang)) = styled.root.style.value(props, props.builtin("lang")) {
        return lang.to_string();
    }
    build.project(db).manifest(db).project.lang.v.to_string()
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
