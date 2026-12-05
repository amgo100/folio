//! The DOCX target's Emit stage (SPEC §11.2): a build's step-styled tree,
//! as the text stage collects it, made into a document for
//! [`folio_ooxml::docx`]. Word lays the document out itself; Folio's
//! layout is only read for the pictures of what Word cannot draw.
//!
//! - **Body** ([`body`]): each paragraph of the text stage a paragraph,
//!   in the style of its nearest block that gives one ([`styles`]), its
//!   runs carrying only what they say beyond it. Generated text, such as
//!   numbers, markers and references, is the text stage's.
//! - **Styles and theme** ([`styles`]): `docDefaults` from the document's
//!   text, one style per export name, Word's headings and title restyled
//!   as Folio's stylesheets make them, and the theme's fonts and colours
//!   from the document's fonts and `@export theme`.
//! - **Pictures** ([`drawing`]): images in the line; drawings, display
//!   formulas and pictures of fallbacks as Folio lays them out, SVG with a
//!   PNG fallback (SPEC §9.4).
//! - **Formulas**, until OMML (#109): as §11.3 has them in PPTX, a
//!   display formula a picture with its reading as its description, an
//!   inline formula its reading, with a warning once a build, and a
//!   formula that is one quantity alone its text (D-969-1).
//! - **Dynamic content**: the tree holds its final state, static
//!   fallbacks and input captions already (SPEC §10).
//! - **Sections** ([`sections`]): each page master a section, with its
//!   headers and footers.
//!
//! What later parts of M5 map is written in a simple form that opens in
//! Word, with a warning: lists' markers as text ([`numbering`], #107),
//! references as their text ([`fields`], #108), grids' cells as
//! paragraphs ([`tables`], #981), floats at their anchors (#982),
//! footnotes after the paragraph of their anchor ([`notes`], #110), and
//! render templates as the text of their pieces ([`templates`], #983).

mod body;
mod drawing;
mod fields;
mod notes;
mod numbering;
mod sections;
mod styles;
mod tables;
mod templates;

use std::collections::{HashMap, HashSet};

use ecow::EcoString;
use folio_component::{Fragment, Location, Value};
use folio_core::db::{Build, Db};
use folio_core::diag::{self, Diagnostic};
use folio_core::eval::Element;
use folio_core::pipeline::{selected_root, step_styled};
use folio_core::text::{TextBlock, TextFlow, collect_text};
use folio_ooxml::docx::{Defaults, Docx, ParagraphFormat};
use folio_ooxml::provenance::ProvenanceId;
use folio_ooxml::theme::{ColorSlot, FontSlot, Rgb, Theme};
use folio_syntax::Span;

use self::styles::{Styles, ThemeRefs};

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
    // defaults say already (neither bold nor italic), and its paragraphs'
    // alignment.
    let mut run = styles::run_format(props, &styled.root.style, &refs);
    run.vert = None;
    run.bold = run.bold.filter(|b| *b);
    run.italic = run.italic.filter(|i| *i);
    // Black is Word's automatic colour.
    if run.color == Some(folio_ooxml::docx::Color::Rgb(Rgb(0, 0, 0))) {
        run.color = None;
    }
    let defaults = Defaults {
        run: run.or(&Defaults::default().run),
        paragraph: ParagraphFormat {
            // Word's paragraphs are set flush with the start by default.
            align: styles::paragraph_format(props, &styled.root.style)
                .align
                .filter(|a| *a != folio_ooxml::docx::Align::Start),
            ..ParagraphFormat::default()
        },
    };

    let page = sections::page_setup(styled);
    let mut cx = Cx {
        db,
        build,
        props,
        collected,
        provenance: Vec::new(),
        warned: HashSet::new(),
        drafts: Vec::new(),
        styles: Styles::default(),
        defaults,
        refs,
        render: drawing::Render::new(db, build),
        mappings: folio_core::mapping::target_mappings(db, build).as_ref(),
        exports: folio_core::mapping::component_exports(db, build).as_ref(),
        headings,
        spaces: collected
            .spaces
            .iter()
            .map(|s| ((s.location, s.part.clone()), s))
            .collect(),
        enclosing: Vec::new(),
        faces: folio_core::fonts::fonts(db, build.project(db)),
        page,
        sections: sections::Tracker::default(),
        omitted: Vec::new(),
        furniture_looks: Vec::new(),
        width: folio_core::layout::PageMaster::of(&styled.page, props)
            .body
            .size
            .width,
        direct: Vec::new(),
        depth: 0,
        note_style: false,
    };
    cx.block(&collected.root);

    let made = sections::make(&mut cx, styled);
    let (body, exported) = body::finish(&mut cx);
    let (mirrored, even_and_odd) = (made.mirrored, made.even_and_odd);
    let sections = sections::finish(&cx, made, body.len());
    let (title, subject) = crate::pipeline::doc_metadata(db, build);
    let docx = Docx {
        theme,
        language: language(db, build, styled),
        page,
        sections,
        mirrored,
        even_and_odd,
        defaults: cx.defaults.clone(),
        styles: std::mem::take(&mut cx.styles.styles),
        body,
        metadata: folio_ooxml::deck::Metadata {
            title: title.map(|t| t.to_string()),
            subject: subject.map(|s| s.to_string()),
        },
        direct: std::mem::take(&mut cx.direct),
        omitted: std::mem::take(&mut cx.omitted),
    };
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
    /// The source node and instance of each provenance id.
    provenance: Vec<(Span, Location)>,
    warned: HashSet<&'static str>,
    /// The body's paragraphs, before the pictures of layout's boxes.
    drafts: Vec<body::Draft>,
    styles: Styles,
    defaults: Defaults,
    refs: ThemeRefs,
    render: drawing::Render<'a>,
    /// What each instance of a component's element becomes (SPEC §3.5).
    mappings: Option<&'a folio_core::mapping::TargetMappings>,
    /// The output components give for the instances they map to DOCX
    /// themselves.
    exports: Option<&'a folio_core::mapping::ComponentExports>,
    headings: HashMap<Location, u8>,
    /// The spaces of `hidden` and `answer-space`, by instance and part.
    spaces: HashMap<(Location, Option<folio_component::Name>), &'a folio_core::text::TextSpace>,
    /// The blocks being written, outermost first.
    enclosing: Vec<&'a TextBlock>,
    /// The faces the project can use, whose coverage chooses the spaces
    /// of a quantity's text.
    faces: &'a folio_core::fonts::Fonts,
    page: folio_ooxml::docx::PageSetup,
    /// What the walk records for sections.
    sections: sections::Tracker<'a>,
    /// What Word cannot express, for the export report.
    omitted: Vec<folio_ooxml::docx::Omitted>,
    /// The looks of headers and footers given a style so far.
    furniture_looks: sections::Looks,
    /// The width between the margins, as layout has it.
    width: folio_component::Abs,
    /// What is formatted directly, for the export report.
    direct: Vec<folio_ooxml::docx::Direct>,
    /// How deep in lists the blocks being written are.
    depth: u8,
    /// Whether the blocks being written are a footnote's.
    note_style: bool,
}

impl Cx<'_> {
    /// The provenance id of a source node and instance.
    fn id(&mut self, span: Span, location: Location) -> ProvenanceId {
        // The same source as the last run's is the same id.
        if self.provenance.last() != Some(&(span, location)) {
            self.provenance.push((span, location));
        }
        ProvenanceId(self.provenance.len() as u32 - 1)
    }

    /// Warns once a build, at `span`.
    fn warn_once(&mut self, key: &'static str, span: Span, message: &str) {
        if self.warned.insert(key) {
            diag::report(self.db, Diagnostic::warning(span, EcoString::from(message)));
        }
    }
}
