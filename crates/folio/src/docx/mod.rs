//! The DOCX target's Emit stage (SPEC §11.2): a build's step-styled tree,
//! as the text stage collects it, made into a document for
//! [`folio_ooxml::docx`]. Word lays the document out itself; Folio's
//! layout is only read for the pictures of what Word cannot draw.
//!
//! - **Body** ([`body`]): each paragraph of the text stage a paragraph,
//!   in the style its nearest block with an export name gives ([`styles`]),
//!   its runs in the character styles of their inline elements with export
//!   names, carrying only what they say beyond those styles. Generated
//!   text, such as numbers and markers, is the text stage's.
//! - **Styles and theme** ([`styles`]): `docDefaults` from the document's
//!   text, the style mapping of §11.2 (a main style per export name and a
//!   style based on it for each other computed style its paragraphs have;
//!   Word's headings and title restyled as Folio's stylesheets make them),
//!   and the theme's fonts and colours from the document's fonts and
//!   `@export theme`.
//! - **Tables** ([`tables`]): grids as Word tables in named table
//!   styles, their columns as wide as Folio's layout makes them and their
//!   header rows repeated.
//! - **Pictures** ([`drawing`]): images in the line; drawings and
//!   pictures of fallbacks as Folio lays them out, SVG with a PNG fallback
//!   (SPEC §9.4).
//! - **Formulas** (SPEC §8.3): Office Math that Word's equation editor
//!   edits ([`folio_ooxml::omml`]), an inline formula in the line and a
//!   display a paragraph of its block's style, a numbered one an equation
//!   array with each line's number after `#`, its value a `SEQ` field
//!   where it has one ([`math`], #1071); a formula that is one
//!   quantity alone is its text (D-969-1), and one too large for OMML a
//!   picture of its box or its reading, with a warning.
//! - **Dynamic content**: the tree holds its final state, static
//!   fallbacks and input captions already (SPEC §10).
//! - **Sections** ([`sections`]): each page master a section, with its
//!   headers and footers.
//! - **Floats** ([`drawing`]): text boxes anchored where layout places
//!   them, and `wrap` floats beside the text.
//!
//! - **Numbering** ([`numbering`]): headings, list items and the numbers
//!   render templates place as items of Word lists, with a list instance
//!   at each gap a numbering group leaves; figure numbers as `SEQ`
//!   fields ([`fields`]).
//! - **References and contents** ([`fields`]): labels as bookmarks,
//!   references as `REF`, `PAGEREF` and `HYPERLINK` fields to them, and
//!   outlines and figure lists as `TOC` fields, each caching Folio's text
//!   and page numbers.
//!
//! - **Notes** ([`notes`]): footnotes as Word's footnotes, and margin
//!   notes as text boxes in the margin beside their anchors' lines, or
//!   either as the other, as `docx-note` asks (D-110-1).
//!
//! - **Render templates** ([`templates`]): an element shown with one by
//!   its template's Office class (SPEC §5.3): its text in its style, a
//!   one-cell table for a header and a body, tables for grids, and a
//!   picture for graphic primitives and nested layouts.

mod backdrop;
mod body;
mod comments;
mod dotx;
mod drawing;
pub(crate) mod embed;
mod fields;
mod floats;
mod framing;
mod grid;
mod math;
mod notes;
mod numbering;
mod overlay;
mod page_backdrops;
mod plain;
mod rounded;
mod run_in;
mod runs;
mod sections;
mod styles;
mod tables;
mod templates;

/// The columns of a block or page (SPEC §13.2), which PPTX reads too.
pub(crate) use numbering::{content_start, differ, hanging_start};
pub(crate) use sections::{columns_of, fills_in_order, spans_columns};

use std::collections::{HashMap, HashSet};

use ecow::EcoString;
use folio_component::{Fragment, Location, Value};
use folio_core::db::{Build, Db};
use folio_core::diag::{self, Diagnostic};
use folio_core::eval::Element;
use folio_core::pipeline::{selected_root, step_styled};
use folio_core::project::OfficeMode;
use folio_core::text::{TextBlock, TextFlow, collect_text};
use folio_ooxml::docx::{Defaults, Docx, ParagraphFormat};
use folio_ooxml::provenance::ProvenanceId;
use folio_ooxml::theme::{ColorSlot, FontSlot, Rgb, Theme};
use folio_syntax::Span;

use crate::formulas::Formulas;
use crate::one_column::OneColumn;

use self::styles::{Mask, Styles, ThemeRefs};

/// A document and the element instance each provenance id names.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Made {
    pub docx: Docx,
    /// Each [`ProvenanceId`]'s source node and element instance.
    pub provenance: Vec<(Span, Location)>,
    /// The boxes of Folio's layout drawn as pictures, in order: drawings,
    /// formulas and fallbacks, for the leak check (SPEC §6.4, #114).
    pub exported: Vec<Fragment>,
}

/// Makes the document of a build of the DOCX target, or `None` when the
/// document could not be styled.
pub(crate) fn document(db: &dyn Db, build: Build<'_>) -> Option<Made> {
    let styled = step_styled(db, build)?;
    let collected = collect_text(db, build).as_ref()?;
    let editable = crate::pipeline::office_mode(db, build) == OfficeMode::Editable;
    // Run-in elements in paragraphs of their own again.
    let (split, parts) = run_in::split(collected, editable).unzip();
    let collected = split.as_ref().unwrap_or(collected);
    let root = selected_root(db, build)?;
    let props = &*styled.properties;

    // The theme: the document's font is the body font, its headings' the
    // heading font, and what the stylesheets map to the theme wins.
    let mut theme = Theme::default();
    theme.name = "Folio".into();
    let minor = styles::family(props, &styled.root.style);
    let headings = heading_levels(root, &collected.root);
    let major = first_heading(&collected.root, props, &headings, true)
        .or_else(|| first_heading(&collected.root, props, &headings, false))
        .and_then(|block| styles::family(props, &block.style))
        .or_else(|| minor.clone());
    if let Some(minor) = &minor {
        theme.set_font(FontSlot::Minor, minor);
    }
    if let Some(major) = &major {
        theme.set_font(FontSlot::Major, major);
    }
    let exported = &folio_core::style::cascade(db, build).theme;
    if let Some(major) = &exported.major_font {
        theme.set_font(FontSlot::Major, major);
    }
    if let Some(minor) = &exported.minor_font {
        theme.set_font(FontSlot::Minor, minor);
    }
    let mut colors: Vec<(ColorSlot, Rgb)> = exported
        .colors
        .iter()
        .filter_map(|(name, c)| Some((ColorSlot::from_name(name)?, Rgb(c.r, c.g, c.b))))
        .collect();
    colors.sort_by_key(|(slot, _)| *slot);
    for (slot, rgb) in &colors {
        theme.set_color(*slot, *rgb);
    }
    let refs = ThemeRefs {
        major: theme.font(FontSlot::Major).to_owned(),
        minor: theme.font(FontSlot::Minor).to_owned(),
        colors,
    };

    // The defaults: the document's own text.
    // The defaults: the document's own text, without what Word's
    // defaults say already (neither bold, italic nor capitals), and its paragraphs'
    // alignment.
    let mut run = styles::run_format(props, &styled.root.style, &refs);
    run.vert = None;
    run.bold = run.bold.filter(|b| *b);
    run.italic = run.italic.filter(|i| *i);
    run.caps = run.caps.filter(|c| *c);
    // Black is Word's automatic colour.
    if run.color == Some(folio_ooxml::docx::Color::Rgb(Rgb(0, 0, 0))) {
        run.color = None;
    }
    let faces = folio_core::fonts::fonts(db, build.project(db));
    let defaults = Defaults {
        run: run.or(&Defaults::default().run),
        paragraph: ParagraphFormat {
            // Word's paragraphs are set flush with the start by default.
            align: styles::paragraph_format(props, &styled.root.style)
                .align
                .filter(|a| *a != folio_ooxml::docx::Align::Start),
            // Its lines as high as Folio sets the document's own text; those
            // of an easy-to-edit document are its styles'.
            line: (!editable)
                .then(|| styles::line_height(props, &styled.root.style, faces).at_least()),
            ..ParagraphFormat::default()
        },
    };

    let page = sections::page_setup(styled);
    let mappings = folio_core::mapping::target_mappings(db, build).as_ref();
    let exports = folio_core::mapping::component_exports(db, build).as_ref();
    // A Word template's own styles are not linked to lists
    // ([`numbering::finish`]).
    let template = dotx::template(db, build, styled);
    let mut cx = Cx {
        db,
        build,
        props,
        collected,
        formulas: Formulas::new(&collected.maths),
        provenance: Vec::new(),
        warned: HashSet::new(),
        drafts: Vec::new(),
        styles: Styles::new(template.is_none()),
        inline: inline_nodes(&styled.root, props),
        masks: override_masks(root, db, build),
        defaults,
        refs,
        render: drawing::Render::new(db, build),
        mappings,
        exports,
        fallbacks: folio_core::mapping::fallbacks(db, build, mappings, exports),
        headings,
        spaces: collected
            .spaces
            .iter()
            .map(|s| ((s.location, s.part.clone()), s))
            .collect(),
        enclosing: Vec::new(),
        frame_floor: 0,
        faces,
        page,
        sections: sections::Tracker::new(styled),
        one_column: OneColumn::new(db, build),
        omitted: Vec::new(),
        reported_boxes: HashSet::new(),
        furniture_looks: Vec::new(),
        width: sections::body_width(styled),
        shifts: HashMap::new(),
        direct: Vec::new(),
        place: numbering::Place::default(),
        cell: (0, 0, styles::CellEdges::Kept),
        grid_cell: None,
        cells: 0,
        hang: body::Hang::Page,
        note_style: false,
        tables: tables::Tables::default(),
        templates: templates::State::default(),
        numbers: numbering::State::default(),
        fields: fields::State::new(folio_core::pipeline::resolution(db, build)),
        notes: notes::State::default(),
        comments: comments::State::new(db, build),
        grid: grid::Grid::default(),
        placed: None,
        aside: Vec::new(),
        paragraph_at: None,
        run_ins: run_in::State::new(parts.unwrap_or_default()),
        backdrops: Vec::new(),
        backgrounds: Default::default(),
        drawn: Default::default(),
        template_styles: (template.iter().filter_map(|t| t.dotx.styles.as_ref()))
            .flat_map(|s| &s.styles)
            .filter(|s| s.kind == folio_ooxml::docx::dotx::DotxStyleKind::Paragraph)
            .map(|s| s.name.to_lowercase())
            .collect(),
        lined: Default::default(),
        shifted: Default::default(),
        apart: Vec::new(),
        drawn_past: Vec::new(),
        displays: Default::default(),
        raised: Default::default(),
        framing: Default::default(),
        boxes: Default::default(),
        behind: Default::default(),
        flowing: Default::default(),
        fitted: Vec::new(),
        unfitted: Vec::new(),
        in_body: Vec::new(),
        tabs: Vec::new(),
        framed_mid: Default::default(),
        pictures: Vec::new(),
        from_pages: Vec::new(),
        shaped: folio_core::runtime::drawn(db, build),
        over: Vec::new(),
        fixed_lines: Vec::new(),
        plain: editable.then(Default::default),
    };
    let master = folio_core::layout::PageMaster::of(&styled.master(None, false, false).page, props);
    let step = master.grid.map(|g| g.step).filter(|_| !editable);
    grid::master(&mut cx, step);
    sections::begin(&mut cx, &collected.root);
    cx.block(&collected.root);
    cx.report_breaks(&collected.root, "break-cost");
    cx.report_breaks(&collected.root, "break-min-lines");
    fields::finish(&mut cx);

    // Between the passes over the whole body too.
    db.unwind_if_revision_cancelled();
    let made = sections::make(&mut cx, styled, template.as_ref());
    let (mut body, exported, mut styles, table_styles) = match editable {
        true => plain::finish(&mut cx),
        false => body::finish(&mut cx, template.as_ref().map(|t| &*t.dotx)),
    };
    let (mirrored, even_and_odd) = (made.mirrored, made.even_and_odd);
    let sections = sections::finish(&mut cx, made, &mut body, &styles);
    let numbering = numbering::finish(&mut cx, &mut body, &mut styles, template.is_some());
    let (title, subject) = crate::pipeline::doc_metadata(db, build);
    let mut docx = Docx {
        theme,
        language: language(db, build, styled),
        page,
        sections,
        mirrored,
        even_and_odd,
        defaults: cx.defaults.clone(),
        styles,
        table_styles,
        body,
        numbering,
        metadata: folio_ooxml::deck::Metadata {
            title: title.map(|t| t.to_string()),
            subject: subject.map(|s| s.to_string()),
        },
        direct: std::mem::take(&mut cx.direct),
        omitted: std::mem::take(&mut cx.omitted),
        pictures: std::mem::take(&mut cx.pictures),
        from_pages: std::mem::take(&mut cx.from_pages),
        fixed_lines: std::mem::take(&mut cx.fixed_lines),
        template,
        hyphenate: cx.styles.hyphenate(),
        ..Docx::default()
    };
    notes::finish(&mut cx, &mut docx);
    if !editable {
        notes::level(&cx, &mut docx);
    }
    std::mem::take(&mut cx.comments).finish(&mut docx);
    // Numbered displays in Word's form, once their fields are final.
    math::fold(&mut docx);
    // Paragraphs' own indents in framed styles, inset by the frame.
    if !editable {
        templates::inset_direct_indents(&mut docx, &cx.shifts);
    }
    docx.fonts = embed::office_fonts(db, build, &embed::furniture(&docx));
    Some(Made {
        docx,
        provenance: cx.provenance,
        exported,
    })
}

/// The language of the document's text: the root's `lang`, else the
/// manifest's.
fn language(db: &dyn Db, build: Build<'_>, styled: &folio_core::style::Styled) -> String {
    let props = &*styled.properties;
    if let Some(Value::Str(lang)) = styled.root.style.value(props, props.builtin("lang")) {
        return lang.to_string();
    }
    build.project(db).manifest(db).project.lang.v.to_string()
}

/// An element of the styled tree, for the runs in it.
#[derive(Debug)]
struct InlineNode {
    /// The element around it.
    parent: Option<Location>,
    /// Its name, for the export report.
    name: String,
    style: folio_core::style::ComputedStyle,
    /// Its own export name: `export-name` does not inherit.
    export: Option<String>,
}

/// The elements of the styled tree by location, with the element around
/// each: what a run's inline elements are, from the innermost one.
fn inline_nodes(
    root: &folio_core::style::StyledNode,
    props: &folio_core::style::Properties,
) -> HashMap<Location, InlineNode> {
    fn walk(
        node: &folio_core::style::StyledNode,
        parent: Option<Location>,
        props: &folio_core::style::Properties,
        out: &mut HashMap<Location, InlineNode>,
    ) {
        let mut inner = parent;
        if let folio_core::style::NodeName::Element(name) = &node.name
            && node.location != Location::DETACHED
        {
            out.entry(node.location).or_insert_with(|| InlineNode {
                parent,
                name: name.to_string(),
                style: node.style.clone(),
                export: styles::export_name(props, &node.style),
            });
            inner = Some(node.location);
        }
        for child in &node.children {
            walk(child, inner, props, out);
        }
    }
    let mut out = HashMap::new();
    walk(root, None, props, &mut out);
    out
}

/// The fields of a signature that content overrides set on each element
/// (SPEC §5.4): its `override` field's properties, a `styled` element's
/// own, and those of the scoped rules around it whose subject is its
/// element, each where it applies to the build. Formatting they give is
/// direct formatting, not styles.
fn override_masks(root: &Element, db: &dyn Db, build: Build<'_>) -> HashMap<Location, Mask> {
    use folio_core::eval::{Content, Node, Value as EvalValue};
    use folio_syntax::ast;

    struct Walk<'a> {
        db: &'a dyn Db,
        build: Build<'a>,
        variant: Option<String>,
        target: String,
        /// The scoped rules that apply where the walk is: each subject's
        /// element name (`None` for any) and the fields it sets.
        rules: Vec<(Option<String>, Mask)>,
        out: HashMap<Location, Mask>,
    }

    impl Walk<'_> {
        fn applies(&self, scope: Option<&str>) -> bool {
            scope.is_none_or(|s| Some(s) == self.variant.as_deref() || s == self.target)
        }

        fn element(&mut self, element: &Element) {
            let styled = element.name.namespace.is_none() && element.name.name.as_str() == "styled";
            let mut mask = 0;
            for (key, value) in element.fields.iter() {
                let (field, scope) = match key.split_once('@') {
                    Some((field, scope)) => (field, Some(scope)),
                    None => (key.as_str(), None),
                };
                if !self.applies(scope) {
                    continue;
                }
                if field == "override" {
                    if let EvalValue::Dict(dict) = value {
                        for (property, _) in dict.iter() {
                            mask |= styles::mask_of(property);
                        }
                    }
                } else if styled && field != "body" {
                    mask |= styles::mask_of(field);
                }
            }
            let name = element.name.name.as_str();
            let namespace = element.name.namespace.as_ref().map(|n| n.as_str());
            for (subject, fields) in &self.rules {
                if subject
                    .as_deref()
                    .is_none_or(|s| s == name || Some(s) == namespace)
                {
                    mask |= fields;
                }
            }
            if mask != 0 {
                *self.out.entry(element.location).or_default() |= mask;
            }
            // The scoped rules in its content apply inside it.
            let depth = self.rules.len();
            for (_, value) in element.fields.iter() {
                if let EvalValue::Content(content) = value {
                    self.rules_of(content);
                }
            }
            for (_, value) in element.fields.iter() {
                self.value(value);
            }
            self.rules.truncate(depth);
        }

        fn value(&mut self, value: &EvalValue) {
            // As the overrides report reads them: content fields only.
            if let EvalValue::Content(content) = value {
                self.content(content);
            }
        }

        fn content(&mut self, content: &Content) {
            for node in content.nodes() {
                match node {
                    Node::Element(element) => self.element(element),
                    Node::Slot(slot) => self.content(&slot.body),
                    _ => {}
                }
            }
        }

        fn rules_of(&mut self, content: &Content) {
            for node in content.nodes() {
                match node {
                    Node::Rule(syntax) => {
                        let Some(rule) = syntax.cast::<ast::ScopedRule<'_>>() else {
                            continue;
                        };
                        if !folio_core::variants::rule_applies(self.db, self.build, rule) {
                            continue;
                        }
                        let fields = rule
                            .declarations()
                            .filter(|d| d.namespace().is_none())
                            .fold(0, |m, d| m | styles::mask_of(d.property().get()));
                        if fields == 0 {
                            continue;
                        }
                        for selector in rule.selectors().iter() {
                            let subject = selector
                                .steps()
                                .last()
                                .and_then(|(_, c)| c.element())
                                .map(|n| n.get().to_string());
                            self.rules.push((subject, fields));
                        }
                    }
                    Node::Slot(slot) => self.rules_of(&slot.body),
                    _ => {}
                }
            }
        }
    }

    let mut walk = Walk {
        db,
        build,
        variant: build.variant(db).as_ref().map(|v| v.to_string()),
        target: build.target(db).to_string(),
        rules: Vec::new(),
        out: HashMap::new(),
    };
    walk.element(root);
    walk.out
}

/// The level of each heading of the document, from its `level` field.
fn heading_levels(root: &Element, text: &TextBlock) -> HashMap<Location, u8> {
    fn walk(block: &TextBlock, out: &mut HashSet<Location>) {
        if block.part.is_none()
            && block.element.namespace.is_none()
            && block.element.name.as_str() == "heading"
        {
            out.insert(block.location);
        }
        for child in &block.children {
            if let TextFlow::Block(child) = child {
                walk(child, out);
            }
        }
    }
    let mut wanted = HashSet::new();
    walk(text, &mut wanted);
    if wanted.is_empty() {
        return HashMap::new();
    }
    folio_core::mapping::elements_at(root, &wanted)
        .into_iter()
        .map(|element| {
            let level = match element.field("level") {
                Some(folio_core::eval::Value::Int(level)) => (*level).clamp(1, 9) as u8,
                _ => 1,
            };
            (element.location, level)
        })
        .collect()
}

/// The document's first heading's block, or with `headings` false its
/// title's, whose font is the theme's heading font.
fn first_heading<'a>(
    block: &'a TextBlock,
    props: &folio_core::style::Properties,
    levels: &HashMap<Location, u8>,
    headings: bool,
) -> Option<&'a TextBlock> {
    use folio_ooxml::docx::BuiltinStyle;
    match styles::block_style(props, block, levels) {
        Some(styles::StyleSource::Builtin(BuiltinStyle::Heading(_))) if headings => {
            return Some(block);
        }
        Some(styles::StyleSource::Builtin(BuiltinStyle::Title)) if !headings => {
            return Some(block);
        }
        _ => {}
    }
    block.children.iter().find_map(|child| match child {
        TextFlow::Block(child) => first_heading(child, props, levels, headings),
        TextFlow::Paragraph(_) => None,
    })
}

/// Warns once a build that its target does not write something yet, at
/// the target in the variant's `targets`.
fn warn_unsupported(db: &dyn Db, build: Build<'_>, message: &str) {
    crate::pipeline::unsupported(db, build, EcoString::from(message));
}

/// What making a document keeps track of.
struct Cx<'a> {
    db: &'a dyn Db,
    build: Build<'a>,
    props: &'a folio_core::style::Properties,
    collected: &'a folio_core::text::Collected,
    /// Its formulas by element instance.
    formulas: Formulas<'a>,
    /// The source node and instance of each provenance id.
    provenance: Vec<(Span, Location)>,
    warned: HashSet<&'static str>,
    /// The body's paragraphs, before the pictures of layout's boxes.
    drafts: Vec<body::Draft>,
    styles: Styles,
    /// The elements of the styled tree, for the inline elements of runs.
    inline: HashMap<Location, InlineNode>,
    /// The fields content overrides set, by element.
    masks: HashMap<Location, Mask>,
    defaults: Defaults,
    refs: ThemeRefs,
    render: drawing::Render<'a>,
    /// What each instance of a component's element becomes (SPEC §3.5).
    mappings: Option<&'a folio_core::mapping::TargetMappings>,
    /// The output components give for the instances they map to DOCX
    /// themselves.
    exports: Option<&'a folio_core::mapping::ComponentExports>,
    /// How the instances a component maps to DOCX itself without output
    /// of its own are written: their fallback ([`folio_core::mapping::fallbacks`]).
    fallbacks: HashMap<Location, folio_component::Mapping>,
    headings: HashMap<Location, u8>,
    /// The spaces of `hidden` and `space`, by instance and part.
    spaces: HashMap<(Location, Option<folio_component::Name>), &'a folio_core::text::TextSpace>,
    /// The blocks being written, outermost first.
    enclosing: Vec<&'a TextBlock>,
    /// The first of `enclosing` whose frame reaches what is written now:
    /// a float out of the flow leaves the frames around its anchor
    /// ([`templates::frame`]).
    frame_floor: usize,
    /// The faces the project can use, whose coverage chooses the spaces
    /// of a quantity's text.
    faces: &'a folio_core::fonts::Fonts,
    page: folio_ooxml::docx::PageSetup,
    /// What the walk records for sections.
    sections: sections::Tracker<'a>,
    /// The column sets that layout sets as one column.
    one_column: OneColumn<'a>,
    /// What Word cannot express, for the export report.
    omitted: Vec<folio_ooxml::docx::Omitted>,
    /// The boxes whose dropped padding or border is reported.
    reported_boxes: HashSet<(Span, Location)>,
    /// The looks of headers and footers given a style so far.
    furniture_looks: sections::Looks,
    /// The width between the margins, as layout has it.
    width: folio_component::Abs,
    /// How much further in from the end than its frame's side each style
    /// stands that does, by its id ([`styles::Made::shifts`]).
    shifts: HashMap<String, i32>,
    /// What is formatted directly, for the export report.
    direct: Vec<folio_ooxml::docx::Direct>,
    /// Where the blocks being written stand in what is around them.
    place: numbering::Place,
    /// The first of `enclosing` inside the Word table cell being written,
    /// which the blocks outside give no spaces or keeps, and that cell's
    /// number (both 0 outside tables), and how the spaces at its edges
    /// meet what is around them.
    cell: (usize, usize, styles::CellEdges),
    /// The cell of a grid that is written, whose Word cell has its look.
    grid_cell: Option<&'a TextBlock>,
    /// The Word table cells written so far.
    cells: usize,
    /// Where a trailer may hang past the end of what is written now.
    hang: body::Hang,
    /// Whether the blocks being written are a footnote's.
    note_style: bool,
    /// The tables written so far.
    tables: tables::Tables,
    /// What the export of render templates keeps track of.
    templates: templates::State,
    /// The lists and numbers written so far ([`numbering`]).
    numbers: numbering::State,
    /// The bookmarks and the fields that name them ([`fields`]).
    fields: fields::State,
    /// The footnotes and margin notes written so far ([`notes`]).
    notes: notes::State,
    /// The comments the build writes and which the walk has started
    /// ([`comments`]).
    comments: comments::State,
    /// What the baseline grid needs ([`grid`]).
    grid: grid::Grid<'a>,
    /// Where layout sets the pictures that stand by points of their own,
    /// once asked for ([`drawing::placed`]).
    placed: Option<HashMap<Location, folio_core::layout::PlacedPicture>>,
    /// The drafts of the pictures centred by their own centre, each with
    /// how far to the right of the middle it stands, in twentieths of a
    /// point ([`drawing::set_aside`]).
    aside: Vec<(usize, i32)>,
    /// The paragraph of the text stage written next, by index.
    paragraph_at: Option<usize>,
    /// The run-in elements and the paragraphs they run in to.
    run_ins: run_in::State<'a>,
    /// The elements with backdrops the walk wrote, which [`body::finish`]
    /// anchors behind their text ([`backdrop`]).
    backdrops: Vec<backdrop::Decorated<'a>>,
    /// The elements whose backdrop Word anchors, whose background is a
    /// shape at the back of the backdrop's group, not shading ([`backdrop`]).
    backgrounds: HashSet<Location>,
    /// The blocks whose frames shapes behind their text draw, as they hold
    /// a display formula or ruled lines ([`framing`]), by their instances and
    /// parts, with the first draft of each.
    drawn: HashMap<(Location, Option<folio_component::Name>), usize>,
    /// The names of the Word template's paragraph styles, in lower case,
    /// which stand for Folio's of the same name.
    template_styles: HashSet<String>,
    /// The drafts of the ruled lines that end a little earlier than those
    /// beside them ([`styles::SHIFT`]).
    apart: Vec<usize>,
    /// The drafts of templates' rules and of ruled lines with nothing over
    /// them, which stand in by what Word draws their rules past them
    /// (D-1924-1).
    drawn_past: Vec<usize>,
    /// Whether the last ruled line of each story so far ends that much
    /// earlier.
    shifted: HashMap<styles::Story, bool>,
    /// The drafts of the ruled lines of each block whose frame shapes draw,
    /// which has a slice's shapes anchored at them ([`backdrop`]).
    lined: HashMap<Location, std::ops::Range<usize>>,
    /// The display formulas, by the first draft each is written in.
    displays: HashMap<usize, Location>,
    /// The paragraphs of the body that backdrops are anchored at, which
    /// [`backdrop::settle`] places them by.
    raised: Vec<backdrop::Raised>,
    /// The rounded blocks written in text boxes of their own, whose
    /// paragraphs take no frame of theirs ([`rounded`]).
    framing: HashSet<Location>,
    /// The rounded blocks the walk writes in text boxes of their own, until
    /// it does ([`rounded`]).
    boxes: HashMap<Location, Box<rounded::Boxed>>,
    /// The rounded blocks whose corners are drawn behind their text, in a
    /// one-cell table without borders or fill ([`rounded`]).
    behind: HashSet<Location>,
    /// Those of them whose background Word draws, as it breaks them across
    /// pages ([`rounded`], #1755).
    flowing: HashMap<Location, Box<rounded::Flowing>>,
    /// The blocks that `width` makes narrower than their column, with the
    /// drafts of their paragraphs, which are indented to the box layout
    /// gives them ([`body::fit`]), inner blocks before the blocks around
    /// them (D-1632-1).
    fitted: Vec<body::Fitted>,
    /// The drafts of notes and floats, which leave the flow of the blocks
    /// around them and are not narrowed with them ([`body::fit`]).
    unfitted: Vec<std::ops::Range<usize>>,
    /// The drafts of each block that stands in the body's box (`align-box:
    /// body`, D-1646-1), which no sized block around it narrows.
    in_body: Vec<std::ops::Range<usize>>,
    /// The headers that `width` makes narrower than their element, a tab,
    /// by the element, the header, the table that frames them, whose
    /// header row is cut to the tab's width ([`tables::fit_tabs`]), and how
    /// the header's text is aligned.
    tabs: Vec<(Location, Location, usize, Option<folio_ooxml::docx::Align>)>,
    /// Where the body of each rounded block written with its header in a
    /// box of its own starts, by draft ([`rounded`]).
    framed_mid: HashMap<Location, usize>,
    /// The backdrops written as pictures where they could not be shapes,
    /// for the export report.
    pictures: Vec<folio_ooxml::shapes::Fallback>,
    /// The decorated blocks whose frames are placed from Folio's pages,
    /// for the export report (D-1241-1).
    from_pages: Vec<(String, ProvenanceId)>,
    /// The elements whose states follow a clock, such as a timer, written
    /// as they start ([`crate::dynamic`]).
    shaped: HashSet<Location>,
    /// The open blocks whose content is written over their ruled lines,
    /// innermost last ([`overlay`]).
    over: Vec<overlay::Over<'a>>,
    /// The elements so written, whose lines do not wrap in Word.
    fixed_lines: Vec<(String, ProvenanceId)>,
    /// What the walk of an easy-to-edit document keeps ([`plain`]); `None`
    /// for one that matches the PDF.
    plain: Option<Box<plain::State<'a>>>,
}

impl Cx<'_> {
    /// How the instance at `location` of a component's element is written
    /// (SPEC §3.5): its target mapping, or for one its component maps
    /// itself without output of its own, the fallback it declares.
    fn mapping(&self, location: &Location) -> Option<folio_component::Mapping> {
        self.fallbacks
            .get(location)
            .copied()
            .or_else(|| self.mappings.and_then(|m| m.get(location)))
    }

    /// The provenance id of a source node and instance.
    fn id(&mut self, span: Span, location: Location) -> ProvenanceId {
        // The same source as the last run's is the same id.
        if self.provenance.last() != Some(&(span, location)) {
            self.provenance.push((span, location));
        }
        ProvenanceId(self.provenance.len() as u32 - 1)
    }

    /// Reports an image `contain` fits whole as written without the room
    /// its box leaves around it (#1633): Word's picture is the image at its
    /// fitted size, so `object-position` and the box's own height are not
    /// kept.
    fn report_fitted(&mut self, at: ProvenanceId) {
        self.omitted.push(folio_ooxml::docx::Omitted {
            property: "object-fit".into(),
            element: "image".into(),
            at: Some(at),
        });
    }

    /// Reports `property`, the `break-cost` or `break-min-lines` of the blocks
    /// in `root` (SPEC §7.1), at the first of each element that has one: Word
    /// breaks pages itself, and has neither.
    fn report_breaks(&mut self, root: &TextBlock, property: &'static str) {
        let id = self.props.builtin(property);
        // One line on either side of a break is no more than none.
        let least = i64::from(property == "break-min-lines");
        let mut found: Vec<(String, &TextBlock)> = Vec::new();
        let mut open = vec![root];
        while let Some(block) = open.pop() {
            let costs = match block.style.value(self.props, id) {
                Some(Value::Int(n)) => *n > least,
                Some(Value::Number(n)) => n.get() > 0.0,
                _ => false,
            };
            if costs {
                let element = match &block.part {
                    Some(part) => format!("{} > {part}", block.element),
                    None => block.element.to_string(),
                };
                if !found.iter().any(|(e, _)| *e == element) {
                    found.push((element, block));
                }
            }
            open.extend(block.children.iter().rev().filter_map(|flow| match flow {
                TextFlow::Block(block) => Some(block),
                TextFlow::Paragraph(_) => None,
            }));
        }
        for (element, block) in found {
            let at = self.id(block.span, block.location);
            self.omitted.push(folio_ooxml::docx::Omitted {
                property: property.into(),
                element,
                at: Some(at),
            });
        }
    }

    /// Warns once a build, at `span`.
    fn warn_once(&mut self, key: &'static str, span: Span, message: &str) {
        if self.warned.insert(key) {
            diag::report(self.db, Diagnostic::warning(span, EcoString::from(message)));
        }
    }
}
